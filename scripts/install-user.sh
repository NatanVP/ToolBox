#!/usr/bin/env bash
# Instala o ToolBox para o usuário atual, sem root: compila em release, copia o binário para
# ~/.local/bin, cria as entradas do menu de apps e o plugin do KRunner, grava a configuração
# comentada (sem sobrescrever) e habilita a unidade systemd --user. Reexecutar atualiza o
# binário e reinicia o serviço.
#
# A unidade instalada é a do repositório. Se a sua cópia em ~/.config/systemd/user divergir
# (editada à mão), ela é preservada como `toolboxd.service.bak-AAAAMMDD-HHMMSS` com um aviso.
# Para customizar sem perder nada na próxima instalação, use um drop-in:
#   systemctl --user edit toolboxd.service
#
# Requisitos: KDE Plasma 6.3+ em Wayland, systemd, Rust 1.95+ e os cabeçalhos do PipeWire, do
# libxkbcommon e o libclang. Fora do KDE Wayland o script pede confirmação antes de seguir.
#
# Uso: scripts/install-user.sh [--no-start] [--yes]
#   --no-start  instala e habilita, mas não (re)inicia agora; começa no próximo login.
#   --yes       não pergunta nada (segue mesmo fora do KDE Plasma Wayland).
set -euo pipefail

# Versão mínima do Rust: a mesma de `rust-version` no Cargo.toml do workspace.
min_rust=1.95

start=1
assume_yes=0
for arg in "$@"; do
    case "$arg" in
        --no-start) start=0 ;;
        --yes) assume_yes=1 ;;
        -h | --help) sed -n '2,17p' "$0"; exit 0 ;;
        *) echo "argumento desconhecido: $arg" >&2; exit 2 ;;
    esac
done

if (( EUID == 0 )); then
    echo "não rode como root: o ToolBox é instalado só para o seu usuário" >&2
    exit 1
fi

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
# shellcheck source=install-common.sh
source "$repo/scripts/install-common.sh"

tb_check_session

for tool in cargo rustc jq pkg-config systemctl; do
    command -v "$tool" >/dev/null || { echo "falta o comando: $tool" >&2; exit 1; }
done

# Compara versões X.Y[.Z]: sucesso se $1 >= $2.
version_at_least() {
    local IFS=.
    local -a have want
    read -r -a have <<<"$1"
    read -r -a want <<<"$2"
    local i h w
    for i in 0 1 2; do
        h=${have[i]:-0} w=${want[i]:-0}
        h=${h%%[!0-9]*} w=${w%%[!0-9]*}
        ((10#${h:-0} > 10#${w:-0})) && return 0
        ((10#${h:-0} < 10#${w:-0})) && return 1
    done
    return 0
}
rust_version=$(rustc --version | awk '{print $2}')
if ! version_at_least "$rust_version" "$min_rust"; then
    echo "Rust $rust_version é antigo demais: o ToolBox precisa do $min_rust ou mais novo" >&2
    echo "atualize com 'rustup update stable' (ou instale pelo https://rustup.rs)" >&2
    exit 1
fi

if ! pkg-config --exists libpipewire-0.3; then
    echo "falta libpipewire-0.3 (cabeçalhos de desenvolvimento do PipeWire para pkg-config)" >&2
    exit 1
fi
if ! pkg-config --exists xkbcommon; then
    echo "falta xkbcommon (cabeçalhos de desenvolvimento do libxkbcommon para pkg-config)" >&2
    exit 1
fi
has_libclang() {
    if [[ -n ${LIBCLANG_PATH:-} ]]; then
        [[ -f $LIBCLANG_PATH ]] && return 0
        compgen -G "$LIBCLANG_PATH/libclang*.so*" >/dev/null && return 0
    fi
    if command -v ldconfig >/dev/null && ldconfig -p 2>/dev/null | grep -q 'libclang\.so'; then
        return 0
    fi
    compgen -G '/usr/lib*/libclang*.so*' >/dev/null \
        || compgen -G '/usr/lib/*/libclang*.so*' >/dev/null
}
if ! has_libclang; then
    echo "falta libclang (necessária para o bindgen do PipeWire; instale clang/libclang ou defina LIBCLANG_PATH)" >&2
    exit 1
fi

# Respeita CARGO_TARGET_DIR e build.target-dir: o cargo diz onde o binário vai parar.
target_dir=$(cargo metadata --format-version 1 --no-deps --manifest-path "$repo/Cargo.toml" \
    | jq -r .target_directory)
[[ -n $target_dir && $target_dir != null ]] || { echo "cargo metadata sem target_directory" >&2; exit 1; }

echo "==> compilando (release)"
cargo build --release --locked -p toolboxd -p toolbox-settings --manifest-path "$repo/Cargo.toml"

tb_install_binaries "$target_dir/release"
tb_install_entries "$repo/packaging/linux"
tb_update_icons install "$repo/packaging/linux/icons/hicolor"
tb_install_unit "$repo/packaging/linux"

# Só avisa: permissões de dispositivo são decisão do usuário (sem udev nem grupos aqui).
[[ -w /dev/uinput ]] || echo "aviso: /dev/uinput não é gravável por $(id -un); o clique curto e as teclas não funcionarão" >&2

if [[ $start -eq 1 ]]; then
    tb_start_service
fi
echo "se o KRunner já estava aberto, reinicie-o para achar o ToolBox: kquitapp6 krunner"
echo "pronto. Configuração: ${XDG_CONFIG_HOME:-$HOME/.config}/toolbox/config.toml"

# Os passos com sudo ou com outro programa ficam com a pessoa: este script não mexe em udev.
cat <<NEXT

Próximos passos:
  1. Libere o mouse e o /dev/uinput para a sua sessão (uma vez, com sudo):
       sudo install -Dm644 "$repo/packaging/linux/70-toolbox.rules" /etc/udev/rules.d/70-toolbox.rules
       sudo udevadm control --reload && sudo udevadm trigger
  2. Saia da sessão e entre de novo: a permissão vale a partir do próximo login.
  3. Para o ditado, instale o Handy 0.10.2+ (https://github.com/cjpais/Handy) com o comando
     'handy' no PATH, ou indique o caminho completo em [handy] binary no config.toml.
  4. Ligue o ToolBox ao Handy:     $bin_dir/toolboxd handy-hook install
  5. Opcional, reescrita com IA:   $bin_dir/toolboxd chatgpt login
  6. Confira tudo:                 $bin_dir/toolboxd doctor
NEXT
