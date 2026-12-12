#!/usr/bin/env bash
# Desfaz o install-release.sh: para e desabilita o serviço, remove a unidade, os binários, as
# entradas do menu de apps, o KRunner e o hook do Handy. A configuração (~/.config/toolbox) e
# o histórico salvo (~/.local/share/toolbox) ficam, a menos que se passe --purge.
# A regra udev é compartilhada: use --remove-udev para pedir sua remoção com sudo.
# Os pacotes da distro ficam instalados.
#
# Uso: ./uninstall-release.sh [--purge] [--remove-udev] [--yes]
set -euo pipefail

purge=0
assume_yes=0
remove_udev=0
for arg in "$@"; do
    case "$arg" in
        --purge) purge=1 ;;
        --yes) assume_yes=1 ;;
        --remove-udev) remove_udev=1 ;;
        -h | --help) sed -n '2,8p' "$0"; exit 0 ;;
        *) echo "argumento desconhecido: $arg" >&2; exit 2 ;;
    esac
done

if (( EUID == 0 )); then
    echo "não rode como root: o ToolBox foi instalado só para o seu usuário" >&2
    exit 1
fi

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=install-common.sh
source "$here/install-common.sh"

tb_uninstall "$purge"

if [[ $remove_udev -eq 1 ]]; then
    tb_update_udev remove
fi
echo "pronto."
