#!/usr/bin/env bash
# Pré-verificação dos autotestes de entrada. Lê executáveis pelo /proc sem iniciar o daemon.

fixture_guard_executable() {
    local status
    if LC_ALL=C grep -c -a -F -- 'toolbox-fixture-guard-v1' "$1" >/dev/null 2>&1; then
        return 0
    else
        status=$?
    fi
    if [[ $status -eq 1 ]]; then
        echo "o toolboxd da sessão é antigo e leria o controle de teste; instale a versão nova primeiro ($1)" >&2
    else
        echo "não foi possível verificar o executável do toolboxd ($1); teste abortado" >&2
    fi
    return 1
}

fixture_guard_running_daemons() {
    local proc_root=$1 pids pid status
    if pids=$(pgrep -u "$UID" -x toolboxd); then
        while IFS= read -r pid; do
            if [[ ! $pid =~ ^[1-9][0-9]*$ ]]; then
                echo "PID inválido ao consultar os daemons da sessão; teste abortado" >&2
                return 1
            fi
            # Examina o inode em execução. O arquivo instalado pode ter sido trocado após o exec.
            fixture_guard_executable "$proc_root/$pid/exe" || return 1
        done <<< "$pids"
    else
        status=$?
        if [[ $status -ne 1 ]]; then
            echo "não foi possível consultar os daemons da sessão; teste abortado" >&2
            return 1
        fi
    fi
}

# O Steam lê todos os controles do sistema, inclusive os virtuais de teste: o Guide abre o Big
# Picture e A/B/D-pad navegam nele. Com o Steam aberto, nenhum controle de teste é criado.
fixture_guard_no_steam() {
    local status
    if pgrep -u "$UID" -x steam >/dev/null 2>&1; then
        echo "o Steam está aberto e leria o controle de teste (abre e navega no Big Picture); feche o Steam antes do teste" >&2
        return 1
    else
        status=$?
    fi
    if [[ $status -ne 1 ]]; then
        echo "não foi possível conferir se o Steam está aberto; teste abortado" >&2
        return 1
    fi
}

fixture_guard_worktree_binary() {
    if [[ $(readlink -e -- "$1") != "$1" ]]; then
        echo "o binário de teste precisa estar em $1 (binário da worktree)" >&2
        return 1
    fi
    fixture_guard_executable "$1"
}

fixture_guard_test_daemon() {
    fixture_guard_worktree_binary "$1" || return 1
    if [[ $(readlink -- "$2") != "$1" || ! "$2" -ef "$1" ]]; then
        echo "o toolboxd de teste não é o binário da worktree ($1); teste abortado" >&2
        return 1
    fi
    fixture_guard_executable "$2"
}

fixture_guard_main() {
    local root expected
    root=$(cd -P -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P) || return 1
    expected="$root/target/debug/toolboxd"
    fixture_guard_running_daemons /proc || return 1
    fixture_guard_no_steam || return 1
    if [[ $# -eq 0 ]]; then
        return 0
    elif [[ $# -eq 1 && $1 == --worktree-binary ]]; then
        fixture_guard_worktree_binary "$expected"
    elif [[ $# -eq 2 && $1 == --test-daemon && $2 =~ ^[1-9][0-9]*$ ]]; then
        fixture_guard_test_daemon "$expected" "/proc/$2/exe"
    else
        echo "pré-verificação inválida do toolboxd de teste" >&2
        return 1
    fi
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
    fixture_guard_main "$@"
fi
