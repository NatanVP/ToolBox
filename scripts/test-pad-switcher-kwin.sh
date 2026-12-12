#!/usr/bin/env bash
# Teste ao vivo do Alt+Tab radial pelo controle (Leva 7, Task 3). Executar na raiz do repositório.
# Duas janelas de teste (kwrite) no KWin isolado; o clique do analógico direito (R3) do controle virtual, segurado,
# abre o seletor; o analógico direito escolhe na hora, o esquerdo destaca e A confirma, B e
# soltar sem destaque cancelam. O resultado vem do log do daemon (janelas focadas pelo seletor).
# PAD_LIVE_CLOSE=1: X fecha a janela destacada (o seletor segue aberto com a lista nova), B sai
# sem escolher, e fechar a última fecha o seletor; PAD_LIVE_THUMBNAILS=1 usa as miniaturas.
#
# Usa D-Bus privado, KWin virtual, HOME/XDG próprios e toolboxd sem captura de mouse e teclado.
# O controle uinput fica visível no evdev da sessão. A pré-verificação exige que cada daemon
# em execução reconheça o prefixo reservado, e confere a identidade do daemon de teste.
set -euo pipefail
cd -P -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
repo=$PWD
guard="$repo/scripts/check-input-fixture-guard.sh"
daemon="$repo/target/debug/toolboxd"
export CARGO_BUILD_JOBS=2
if [[ ${1:-} != --private ]]; then
    bash "$guard"
    cargo build -p toolboxd --bin toolboxd --target-dir "$repo/target"
    cargo build -p toolbox-linux --example pad_live --target-dir "$repo/target"
    bash "$guard" --worktree-binary
    root=$(mktemp -d "$PWD/.kwin-pad.XXXXXX")
    trap 'rm -rf -- "$root"' EXIT
    install -d -m700 "$root"/{run,config,data,cache,state,tmp,markers}
    export XDG_RUNTIME_DIR="$root/run" XDG_CONFIG_HOME="$root/config" HOME="$root"
    export XDG_DATA_HOME="$root/data" XDG_CACHE_HOME="$root/cache"
    export XDG_STATE_HOME="$root/state" TMPDIR="$root/tmp"
    export XDG_DATA_DIRS=/usr/local/share:/usr/share XDG_CONFIG_DIRS=/etc/xdg
    export TOOLBOX_PAD_ROOT="$root" TOOLBOX_ISOLATED_KWIN=1
    # O KWin e o D-Bus privados não isolam o evdev: o controle real do usuário pode estar
    # conectado. O daemon só abre o controle com este nome exato (o virtual que o roteiro cria),
    # e o roteiro só manda eventos depois de conferir isso no log (ver mais abaixo).
    # O prefixo reservado e a pré-verificação protegem os outros daemons da sessão.
    export TOOLBOX_PAD_NAME="ToolBox Test Pad $$-$RANDOM$RANDOM"
    export TOOLBOX_PAD_ONLY_NAME="$TOOLBOX_PAD_NAME"
    export DBUS_SYSTEM_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/no-system-bus"
    export QT_QPA_PLATFORMTHEME=generic QT_FORCE_STDERR_LOGGING=1 KWIN_WAYLAND_NO_PERMISSION_CHECKS=1
    unset DISPLAY WAYLAND_SOCKET WAYLAND_DISPLAY SESSION_MANAGER
    cat >"$root/bus.conf" <<BUS
<busconfig>
  <type>session</type>
  <listen>unix:path=$XDG_RUNTIME_DIR/pad-bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
BUS
    # Menu de teste: quatro itens (cima, direita, baixo, esquerda) que criam marcadores.
    mkdir -p "$root/config/toolbox"
    {
        echo '[input]'
        echo 'long_press_ms = 250'
        echo '[gamepad]'
        echo 'enabled = true'
        # Nunca o Guide (316): o Steam abre o Big Picture com ele. R3 (BTN_THUMBR, 318) não é global.
        echo 'switcher = 318'
        # PAD_LIVE_STAY_OPEN=1 roda o roteiro do modo "manter o menu aberto ao soltar".
        if [[ -n ${PAD_LIVE_STAY_OPEN:-} ]]; then echo 'stay_open = true'; fi
        # O Alt+Tab do controle segue o estilo do botão lateral: miniaturas, se pedido.
        if [[ -n ${PAD_LIVE_THUMBNAILS:-} ]]; then
            echo '[buttons.forward]'
            echo 'type = "action"'
            echo 'action = { type = "keys", combo = "Alt+Tab" }'
            echo 'window_switcher = "radial_thumbnails"'
        fi
        # Atalhos de botão: X (307) no item 0, LT (312) no 2 e Y (308) no 3.
        shortcut=(307 "" 312 308)
        for n in 0 1 2 3; do
            echo '[[menu.items]]'
            echo "label = \"Item $n\""
            if [[ -n ${shortcut[n]} ]]; then echo "pad_button = ${shortcut[n]}"; fi
            echo "action = { type = \"launch\", command = [\"touch\", \"$root/markers/m$n\"] }"
        done
    } >"$root/config/toolbox/config.toml"
    ulimit -c 0
    timeout --kill-after=3 90 dbus-run-session --config-file="$root/bus.conf" -- bash "$repo/scripts/test-pad-switcher-kwin.sh" --private
    exit
fi
[[ "$TOOLBOX_PAD_ROOT" == "$(dirname "$XDG_RUNTIME_DIR")" &&
   "${DBUS_SESSION_BUS_ADDRESS%%,*}" == "unix:path=$XDG_RUNTIME_DIR/pad-bus" ]]
root=$TOOLBOX_PAD_ROOT
bash "$guard" --worktree-binary
kwin_pid=
daemon_pid=
finish() {
    for pid in "$daemon_pid" "$kwin_pid"; do
        if [[ -n $pid ]]; then kill "$pid" 2>/dev/null || true; fi
    done
    wait || true
}
trap finish EXIT
wait_for() {
    for _ in {1..100}; do
        if "$@"; then return; fi
        sleep 0.05
    done
    return 1
}
kwin_wayland --virtual --width 1280 --height 720 --no-lockscreen --no-global-shortcuts \
    --socket pad-wl >"$root/kwin.log" 2>&1 &
kwin_pid=$!
wait_for test -S "$XDG_RUNTIME_DIR/pad-wl"
export WAYLAND_DISPLAY=pad-wl
# PATH só com `touch`: sem `systemd-run` as ações `launch` saem direto do daemon (o barramento
# privado não tem o gerenciador de serviços do usuário).
mkdir -p "$root/bin"
ln -s "$(command -v touch)" "$root/bin/touch"
PATH="$root/bin" RUST_LOG=${PAD_RUST_LOG:-info,toolboxd=debug,toolbox_linux::gamepad=debug,toolbox_linux::overlay=debug} \
    "$daemon" --no-devices >"$root/daemon.log" 2>&1 &
daemon_pid=$!
sleep 2
if ! kill -0 "$daemon_pid" 2>/dev/null; then
    tail -n 30 -- "$root/daemon.log"
    exit 1
fi
bash "$guard" --test-daemon "$daemon_pid"
status=0
started=$(date +"%Y-%m-%d %H:%M:%S")
# Duas janelas de teste no KWin isolado (precisam existir antes do seletor abrir).
export QT_QPA_PLATFORM=wayland
# Dois apps diferentes (o `kwrite` não tem opção de segunda instância).
kwrite "$root/janela-1.txt" >"$root/kwrite-1.log" 2>&1 &
window_pids=($!)
kcalc >"$root/kwrite-2.log" 2>&1 &
window_pids+=($!)
sleep 4
# O controle virtual nasce, mas só começa a mandar eventos quando `$root/go` existir. Antes
# disso, confere no log que o daemon abriu exatamente um controle e que é o virtual.
rm -f "$root/go"
if [[ -n ${PAD_LIVE_CLOSE:-} ]]; then scenario=PAD_LIVE_SWITCHER_CLOSE; else scenario=PAD_LIVE_SWITCHER; fi
env "$scenario=1" TOOLBOX_PAD_DAEMON_PID="$daemon_pid" TOOLBOX_PAD_GO="$root/go" TOOLBOX_PAD_MARKERS="$root/markers" \
    "$repo/target/debug/examples/pad_live" &
live_pid=$!
connected() {
    sed 's/\x1b\[[0-9;]*m//g' "$root/daemon.log" | grep "controle conectado"
}
if ! wait_for bash -c "sed 's/\x1b\[[0-9;]*m//g' '$root/daemon.log' | grep -qF 'dispositivo=$TOOLBOX_PAD_NAME'"; then
    echo "o daemon não abriu o controle virtual do roteiro; nada foi enviado" >&2
    kill "$live_pid" 2>/dev/null || true
    exit 1
fi
sleep 1 # dá tempo de qualquer outro controle aparecer no log antes de conferir
if [[ $(connected | wc -l) -ne 1 ]] || ! connected | grep -qF "dispositivo=$TOOLBOX_PAD_NAME"; then
    echo "O daemon abriu um controle que não é o virtual do roteiro; abortando sem enviar eventos:" >&2
    connected >&2
    kill "$live_pid" 2>/dev/null || true
    exit 1
fi
echo "seleção conferida: o daemon abriu só o controle virtual do roteiro"
touch "$root/go"
wait "$live_pid" || status=$?
# O roteiro (pad_live, PAD_LIVE_SWITCHER) só manda os eventos; aqui se confere o efeito pelo log
# do daemon, por gesto: toque curto no R3 (nada abre), soltar sem destaque (abre e cancela),
# direito (abre e foca), esquerdo + B (abre e cancela), esquerdo + A (abre e foca).
clean_log() { sed 's/\x1b\[[0-9;]*m//g' "$root/daemon.log"; }
opened=$(clean_log | grep -c "abertura solicitada" || true)
focused=$(clean_log | grep -c "janela focada pelo seletor radial" || true)
if [[ -n ${PAD_LIVE_CLOSE:-} ]]; then
    # Dois seletores abertos; cada um fecha uma janela pelo X; nada é focado; a primeira vez o
    # seletor recebe a lista nova (segue aberto) e a segunda, vazia, fecha o seletor.
    closed=$(clean_log | grep -c "janela fechada pelo seletor" || true)
    renewed=$(clean_log | grep -c "seletor com a lista nova" || true)
    alive=0
    for pid in "${window_pids[@]}"; do
        if kill -0 "$pid" 2>/dev/null; then alive=$((alive + 1)); fi
    done
    echo "aberturas=$opened fechadas=$closed listas_novas=$renewed focadas=$focused janelas_vivas=$alive"
    if [[ $opened -eq 2 && $closed -eq 2 && $renewed -eq 1 && $focused -eq 0 && $alive -eq 0 ]]; then
        echo "PASS X fechou as duas janelas de teste, o seletor seguiu aberto com a lista nova, B saiu sem escolher"
    else
        echo "FAIL fechar pelo controle não saiu como esperado" >&2
        status=1
    fi
elif [[ $opened -ne 4 ]]; then
    echo "FAIL esperava 4 aberturas do seletor (o toque curto não abre), vieram $opened" >&2
    status=1
fi
if [[ -z ${PAD_LIVE_CLOSE:-} && $focused -ne 2 ]]; then
    echo "FAIL esperava 2 janelas focadas (direito e A; cancelamentos não focam), vieram $focused" >&2
    status=1
fi
if [[ -z ${PAD_LIVE_CLOSE:-} && $opened -eq 4 && $focused -eq 2 ]]; then
    echo "PASS 4 aberturas, 2 janelas focadas; toque curto e cancelamentos não focaram nada"
fi
# Os WARN esperados no KWin isolado: o do `--no-devices`, a bandeja (sem StatusNotifierWatcher)
# e o logind indisponível; qualquer outro WARN/ERROR (inclusive o watchdog
# soltando o controle) reprova.
unexpected=$(clean_log | grep -E "WARN|ERROR" | grep -vF -- "--no-devices: sem captura do mouse" \
    | grep -vF "StatusNotifierWatcher" | grep -vF 'source="logind"' || true)
if [[ -n $unexpected ]]; then
    echo "FAIL o log do daemon tem WARN/ERROR inesperado:" >&2
    echo "$unexpected" | cut -c1-200 >&2
    status=1
fi
# O controle de teste nunca pode ter sido aberto pelo toolboxd real da sessão.
if journalctl --user -u toolboxd --since "$started" --no-pager 2>/dev/null | grep -qF "$TOOLBOX_PAD_NAME"; then
    echo "FAIL o toolboxd real registrou o controle de teste" >&2
    status=1
fi
if [[ -n ${PAD_FULL_LOG:-} ]]; then
    cp "$root/daemon.log" "$PAD_FULL_LOG"
    cat "$root"/kwrite-*.log "$root/kwin.log" >"$PAD_FULL_LOG.janelas" 2>/dev/null || true
fi
echo "--- log do daemon (só eventos de estado) ---"
clean_log | grep -E "controle|menu do controle|abrindo|abertura|centro da tela|focada|fechada|fechar|lista nova|WARN|ERROR" | cut -c1-200 | tail -n 60 || true
exit "$status"
