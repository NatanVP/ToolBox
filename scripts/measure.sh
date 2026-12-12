#!/usr/bin/env bash
# measure.sh — mede processos lendo só /proc e /sys, durante N segundos.
#
# Uso:
#   scripts/measure.sh [-d SEG] [-i SEG] [-c] [-j ARQ|-] [-q] ALVO...
#
#   ALVO   pid (número) ou nome do processo (comparado com /proc/<pid>/comm e com o
#          basename de argv[0]). Um nome pode casar vários processos: todos entram.
#   -d     duração da medição em segundos (padrão 60).
#   -i     intervalo de amostragem do RSS em segundos (padrão 1). A CPU, os wakeups e
#          a troca de contexto vêm da diferença entre o início e o fim, não das amostras.
#   -c     inclui os descendentes de cada alvo (ex.: os filhos do handy).
#   -j     grava também um JSON em ARQ (ou na saída padrão, com `-`).
#   -q     sem o resumo em texto (útil com `-j -`).
#
# Métricas por processo:
#   rss_kb       VmRSS no fim; rss_min/max_kb nas amostras.  hwm_kb = VmHWM (pico do kernel).
#   pss_kb       Pss de /proc/<pid>/smaps_rollup (início e fim; lido só 2 vezes, porque
#                percorrer os mapas custa caro ao processo medido).
#   cpu_pct      (utime+stime) / CLK_TCK / tempo decorrido, em % de UM núcleo.
#   wakeups_s    Δ do 3º campo de /proc/<pid>/task/*/schedstat (vezes em que alguma thread
#                ganhou a CPU) / s. Aproxima os despertares; threads que nasceram ou morreram
#                durante a medição distorcem um pouco.
#   vcsw_s       Δ de voluntary_ctxt_switches somado nas threads / s (bloqueou e acordou).
#   threads, fds contagem no fim.
#   vram_kb      soma de drm-memory-vram (ou drm-resident-vram) do fdinfo, sem repetir o
#                mesmo cliente DRM aberto em vários fds.
# E, para a máquina: mem_info_vram_used de cada placa em /sys/class/drm/card*/device, no
# início e no fim (útil para ver o Handy carregar/descarregar o modelo).
#
# Dependências: bash, coreutils e awk. Não precisa de root para processos do próprio usuário;
# de processos de outro usuário o kernel só mostra parte (PSS, fds, wakeups e VRAM saem 0).
# Não altera nada: só lê.

set -euo pipefail
shopt -s nullglob

DUR=60
INT=1
CHILDREN=0
JSON=""
QUIET=0

usage() {
    sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
    exit "${1:-0}"
}

while getopts ":d:i:cj:qh" opt; do
    case "$opt" in
        d) DUR=$OPTARG ;;
        i) INT=$OPTARG ;;
        c) CHILDREN=1 ;;
        j) JSON=$OPTARG ;;
        q) QUIET=1 ;;
        h) usage 0 ;;
        :) echo "measure.sh: -$OPTARG precisa de um valor" >&2; exit 2 ;;
        *) echo "measure.sh: opção inválida -$OPTARG" >&2; usage 2 ;;
    esac
done
shift $((OPTIND - 1))
[[ $# -ge 1 ]] || usage 2
[[ $DUR =~ ^[0-9]+$ && $DUR -ge 1 ]] || { echo "measure.sh: -d precisa ser inteiro >= 1" >&2; exit 2; }
[[ $INT =~ ^[0-9]+([.][0-9]+)?$ ]] || { echo "measure.sh: -i inválido" >&2; exit 2; }

HZ=$(getconf CLK_TCK 2>/dev/null || echo 100)
SELF=$$

# Tempo monotônico em segundos (com fração), de /proc/uptime.
now() { awk '{print $1}' /proc/uptime; }

# Lista "pid ppid" de todos os processos, só com builtins (sem um fork por processo). O comm
# pode ter espaços e parênteses: corta até o ÚLTIMO ") " antes de separar os campos.
ppid_table() {
    local f line ppid
    for f in /proc/[0-9]*/stat; do
        IFS= read -r line 2>/dev/null < "$f" || continue
        read -r _ ppid _ <<< "${line##*) }"
        printf '%s %s\n' "${line%% *}" "$ppid"
    done
}

# Pids que não entram na medição. "D": este script e tudo o que roda abaixo dele (sempre).
# "A": seus ancestrais, que só ficam de fora da expansão de -c (ex.: medir os filhos do
# terminal a partir do próprio terminal); pelo nome ou pelo pid eles podem ser medidos.
excluded_set() {
    awk -v self="$SELF" '
        { par[$1] = $2; kids[$2] = kids[$2] " " $1 }
        END {
            print self, "D"
            p = par[self]; while (p != "" && p != 0) { print p, "A"; p = par[p] }
            n = split(kids[self], q, " "); i = 1
            while (i <= n) { c = q[i++]; print c, "D"; m = split(kids[c], k, " "); for (j = 1; j <= m; j++) q[++n] = k[j] }
        }' <<< "$PPIDS"
}

# Pids cujo comm ou basename(argv[0]) é igual a $1.
find_by_name() {
    local name=$1 d pid comm argv0
    for d in /proc/[0-9]*; do
        pid=${d#/proc/}
        [[ ${EXCL[$pid]:-} == D ]] && continue
        IFS= read -r comm 2>/dev/null < "$d/comm" || continue
        argv0=""
        IFS= read -r -d '' argv0 2>/dev/null < "$d/cmdline" || true
        argv0=${argv0##*/}
        [[ $comm == "$name" || $argv0 == "$name" ]] && echo "$pid"
    done
    return 0
}

# Descendentes (recursivos) de $1, a partir da tabela em $PPIDS.
descendants() {
    awk -v root="$1" '
        { kids[$2] = kids[$2] " " $1 }
        END {
            n = split(kids[root], q, " "); i = 1
            while (i <= n) { p = q[i++]; print p; m = split(kids[p], k, " "); for (j = 1; j <= m; j++) q[++n] = k[j] }
        }' <<< "$PPIDS"
}

# Uma amostra completa de $1:
#   ticks rss_kb hwm_kb pss_kb threads fds pcount vcsw ivcsw vram_kb
# Imprime nada se o processo sumiu.
snapshot() {
    local pid=$1 d=/proc/$1 line ticks status pss pc cs vram fds
    IFS= read -r line 2>/dev/null < "$d/stat" || return 0
    ticks=$(awk '{print $12 + $13}' <<< "${line##*) }")
    status=$(awk '/^VmRSS:/{r=$2} /^VmHWM:/{h=$2} /^Threads:/{t=$2} END{print r+0, h+0, t+0}' "$d/status" 2>/dev/null) || return 0
    pss=$(awk '/^Pss:/{print $2; exit}' "$d/smaps_rollup" 2>/dev/null || true)
    pc=$(awk '{s += $3} END{print s+0}' "$d"/task/*/schedstat 2>/dev/null < /dev/null || echo 0)
    cs=$(awk '/^voluntary_ctxt_switches:/{v+=$2} /^nonvoluntary_ctxt_switches:/{n+=$2} END{print v+0, n+0}' \
        "$d"/task/*/status 2>/dev/null < /dev/null || echo "0 0")
    vram=$(awk '
        function kib(v, u) { return u == "MiB" ? v * 1024 : u == "GiB" ? v * 1048576 : (u == "" || u == "B") ? v / 1024 : v }
        FNR == 1 { id = ""; dev = "" }
        /^drm-pdev:/ { dev = $2 }
        /^drm-client-id:/ { id = $2 }
        /^drm-memory-vram:/ && id != "" { m[dev, id] = kib($2, $3) }
        /^drm-resident-vram:/ && id != "" { r[dev, id] = kib($2, $3) }
        END { for (k in m) t += m[k]; for (k in r) if (!(k in m)) t += r[k]; print t + 0 }' \
        "$d"/fdinfo/* 2>/dev/null < /dev/null || echo 0)
    fds=("$d"/fd/*)
    local rss hwm thr
    read -r rss hwm thr <<< "$status"
    printf '%s %s %s %s %s %s %s %s %s\n' "$ticks" "$rss" "$hwm" "${pss:-0}" "$thr" "${#fds[@]}" "$pc" "$cs" "$vram"
}

vram_cards() {
    local f card
    for f in /sys/class/drm/card*/device/mem_info_vram_used; do
        card=${f#/sys/class/drm/}; card=${card%%/*}
        printf '%s %s\n' "$card" "$(cat "$f" 2>/dev/null || echo 0)"
    done
}

# ---------------------------------------------------------------- alvos
PPIDS=$(ppid_table)
declare -A EXCL=()
while read -r x kind; do EXCL[$x]=$kind; done < <(excluded_set)
declare -a PIDS=()
for t in "$@"; do
    if [[ $t =~ ^[0-9]+$ ]]; then
        [[ -d /proc/$t ]] || { echo "measure.sh: pid $t não existe" >&2; exit 1; }
        found=$t
    else
        found=$(find_by_name "$t")
        [[ -n $found ]] || { echo "measure.sh: nenhum processo chamado '$t'" >&2; exit 1; }
    fi
    for p in $found; do
        PIDS+=("$p")
        if (( CHILDREN )); then
            while read -r c; do
                [[ -n $c && -z ${EXCL[$c]:-} ]] && PIDS+=("$c")
            done < <(descendants "$p")
        fi
    done
done
# Sem repetidos, na ordem em que apareceram.
mapfile -t PIDS < <(printf '%s\n' "${PIDS[@]}" | awk '!seen[$0]++')

declare -A NAME START RSSMIN RSSMAX END
for p in "${PIDS[@]}"; do
    NAME[$p]=$(cat "/proc/$p/comm" 2>/dev/null || echo "?")
    START[$p]=$(snapshot "$p")
    r=$(awk '{print $2}' <<< "${START[$p]}")
    RSSMIN[$p]=${r:-0}; RSSMAX[$p]=${r:-0}
done
VRAM0=$(vram_cards)
T0=$(now)

(( QUIET )) || printf 'Medindo %d processo(s) por %d s (amostra de RSS a cada %s s)...\n' "${#PIDS[@]}" "$DUR" "$INT" >&2

# ---------------------------------------------------------------- amostragem
END_AT=$(awk -v t="$T0" -v d="$DUR" 'BEGIN{print t + d}')
while :; do
    left=$(awk -v e="$END_AT" -v n="$(now)" 'BEGIN{l = e - n; printf "%.3f", (l > 0 ? l : 0)}')
    [[ $left == 0.000 ]] && break
    sleep "$(awk -v l="$left" -v i="$INT" 'BEGIN{printf "%.3f", (l < i ? l : i)}')"
    for p in "${PIDS[@]}"; do
        r=$(awk '/^VmRSS:/{print $2}' "/proc/$p/status" 2>/dev/null || true)
        [[ -n $r ]] || continue
        (( r < RSSMIN[$p] || RSSMIN[$p] == 0 )) && RSSMIN[$p]=$r
        (( r > RSSMAX[$p] )) && RSSMAX[$p]=$r
    done
done

for p in "${PIDS[@]}"; do END[$p]=$(snapshot "$p"); done
T1=$(now)
VRAM1=$(vram_cards)
ELAPSED=$(awk -v a="$T0" -v b="$T1" 'BEGIN{printf "%.2f", b - a}')

# ---------------------------------------------------------------- resultado
# Uma linha por processo, com tudo já calculado:
#   pid nome vivo rss rss_min rss_max hwm pss0 pss1 cpu_pct wakeups_s vcsw_s ivcsw_s threads fds vram_kb
ROWS=$(for p in "${PIDS[@]}"; do
    alive=1; [[ -n ${END[$p]} ]] || alive=0
    printf '%s %s %s %s %s %s | %s | %s\n' "$p" "${NAME[$p]// /_}" "$alive" "${RSSMIN[$p]}" "${RSSMAX[$p]}" "$HZ" \
        "${START[$p]:-0 0 0 0 0 0 0 0 0 0}" "${END[$p]:-0 0 0 0 0 0 0 0 0 0}"
done | awk -v el="$ELAPSED" -F' [|] ' '{
    split($1, h, " "); split($2, s, " "); split($3, e, " ")
    hz = h[6]; el = (el > 0 ? el : 1)
    cpu = (e[1] - s[1]) / hz / el * 100; if (cpu < 0) cpu = 0
    printf "%s %s %s %d %d %d %d %d %d %.2f %.1f %.1f %.1f %d %d %d\n",
        h[1], h[2], h[3], e[2], h[4], h[5], e[3], s[4], e[4], cpu,
        (e[7] - s[7]) / el, (e[8] - s[8]) / el, (e[9] - s[9]) / el, e[5], e[6], e[10]
}')

if (( ! QUIET )); then
    printf '\nDuração real: %s s   CLK_TCK: %s   Data: %s\n\n' "$ELAPSED" "$HZ" "$(date '+%F %T')"
    awk 'BEGIN {
            printf "%-8s %-16s %9s %9s %9s %9s %8s %9s %8s %7s %5s %9s\n",
                "PID", "NOME", "RSS MiB", "máx MiB", "PSS MiB", "HWM MiB", "CPU %", "wakeup/s", "vcsw/s", "threads", "fds", "VRAM MiB"
        }
        {
            nome = $2; if ($3 == 0) nome = nome "(morreu)"
            printf "%-8s %-16s %9.1f %9.1f %9.1f %9.1f %8.2f %9.1f %8.1f %7d %5d %9.1f\n",
                $1, nome, $4/1024, $6/1024, $9/1024, $7/1024, $10, $11, $12, $14, $15, $16/1024
            rss += $4; pss += $9; cpu += $10; wk += $11; vr += $16
        }
        END {
            if (NR > 1) printf "%-8s %-16s %9.1f %9s %9.1f %9s %8.2f %9.1f %8s %7s %5s %9.1f\n",
                "", "TOTAL", rss/1024, "", pss/1024, "", cpu, wk, "", "", "", vr/1024
        }' <<< "$ROWS"
    if [[ -n $VRAM0 ]]; then
        printf '\nVRAM da placa (mem_info_vram_used):\n'
        join <(sort <<< "$VRAM0") <(sort <<< "$VRAM1") |
            awk '{printf "  %-8s início %8.1f MiB   fim %8.1f MiB   Δ %+8.1f MiB\n", $1, $2/1048576, $3/1048576, ($3-$2)/1048576}'
    fi
fi

if [[ -n $JSON ]]; then
    json=$(
        {
            printf '{"duration_s":%s,"clk_tck":%s,"timestamp":"%s","processes":[' "$ELAPSED" "$HZ" "$(date -Iseconds)"
            awk '{
                gsub(/["\\]/, "_", $2)
                printf "%s{\"pid\":%s,\"name\":\"%s\",\"alive\":%s,\"rss_kb\":%s,\"rss_min_kb\":%s,\"rss_max_kb\":%s,\"hwm_kb\":%s,\"pss_start_kb\":%s,\"pss_kb\":%s,\"cpu_pct\":%s,\"wakeups_s\":%s,\"vcsw_s\":%s,\"ivcsw_s\":%s,\"threads\":%s,\"fds\":%s,\"vram_kb\":%s}",
                    (NR > 1 ? "," : ""), $1, $2, ($3 ? "true" : "false"), $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16
            }' <<< "$ROWS"
            printf '],"gpu":['
            if [[ -n $VRAM0 ]]; then
                join <(sort <<< "$VRAM0") <(sort <<< "$VRAM1") |
                    awk '{printf "%s{\"card\":\"%s\",\"vram_used_start_b\":%s,\"vram_used_end_b\":%s}", (NR > 1 ? "," : ""), $1, $2, $3}'
            fi
            printf ']}\n'
        }
    )
    if [[ $JSON == - ]]; then printf '%s\n' "$json"; else printf '%s\n' "$json" > "$JSON"; fi
fi
