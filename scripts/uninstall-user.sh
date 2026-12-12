#!/usr/bin/env bash
# Desfaz scripts/install-user.sh: para e desabilita o serviço, remove a unidade e o binário.
# A configuração (~/.config/toolbox) e o histórico salvo (~/.local/share/toolbox) são mantidos,
# a menos que se passe --purge.
#
# Uso: scripts/uninstall-user.sh [--purge]
set -euo pipefail

purge=0
for arg in "$@"; do
    case "$arg" in
        --purge) purge=1 ;;
        -h | --help) sed -n '2,4p' "$0"; exit 0 ;;
        *) echo "argumento desconhecido: $arg" >&2; exit 2 ;;
    esac
done

if (( EUID == 0 )); then
    echo "não rode como root: o ToolBox foi instalado só para o seu usuário" >&2
    exit 1
fi

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
# shellcheck source=install-common.sh
source "$repo/scripts/install-common.sh"

tb_uninstall "$purge"
echo "pronto."
