#!/usr/bin/env bash
# Instala o ToolBox a partir do pacote do release (ToolBox-<versão>-linux-x86_64.tar.gz), sem
# compilar nada e sem root: copia os binários prontos para ~/.local/bin, cria as entradas do
# menu de apps e o plugin do KRunner, grava a configuração comentada (sem sobrescrever) e
# habilita a unidade systemd --user. Reexecutar atualiza os binários e reinicia o serviço.
#
# Antes, confere a sessão (KDE Plasma Wayland), detecta a distro e lista os pacotes de
# execução que faltam; só instala com sudo, e só a regra udev, depois de perguntar.
#
# Uso: ./install-release.sh [--yes] [--no-deps] [--no-start]
#   --yes       não pergunta nada: segue fora do KDE, instala os pacotes e a regra udev.
#   --no-deps   não confere nem instala pacotes da distro.
#   --no-start  instala e habilita, mas não (re)inicia agora; começa no próximo login.
set -euo pipefail

assume_yes=0
deps=1
start=1
for arg in "$@"; do
    case "$arg" in
        --yes) assume_yes=1 ;;
        --no-deps) deps=0 ;;
        --no-start) start=0 ;;
        -h | --help) sed -n '2,13p' "$0"; exit 0 ;;
        *) echo "argumento desconhecido: $arg" >&2; exit 2 ;;
    esac
done

if (( EUID == 0 )); then
    echo "não rode como root: rode como seu usuário; o script pede sudo quando precisar" >&2
    exit 1
fi

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=install-common.sh
source "$here/install-common.sh"

packaging="$here/packaging/linux"
if [[ ! -x $here/bin/toolboxd || ! -f $packaging/$unit ]]; then
    echo "rode o install-release.sh de dentro da pasta extraída do release (com bin/ e packaging/)" >&2
    echo "para instalar compilando do código, use scripts/install-user.sh" >&2
    exit 1
fi

tb_check_session
command -v systemctl >/dev/null || { echo "falta o systemd (comando systemctl)" >&2; exit 1; }

os_release=/etc/os-release

# Família da distro pelo ID e ID_LIKE do os-release: pacman, apt, dnf ou vazio.
detect_manager() {
    [[ -r $os_release ]] || return 0
    local id like word
    id=$(sed -n 's/^ID=//p' "$os_release" | tr -d '"' | head -n1)
    like=$(sed -n 's/^ID_LIKE=//p' "$os_release" | tr -d '"' | head -n1)
    for word in $id $like; do
        case "$word" in
            arch | cachyos | manjaro | endeavouros) echo pacman; return ;;
            debian | ubuntu) echo apt; return ;;
            fedora) echo dnf; return ;;
        esac
    done
}

# Pacotes de execução por família. Nomes das distros atuais; podem mudar entre versões.
# pipewire, parec e o servidor Pulse dele (nível do microfone), libxkbcommon (teclado do clipboard), xdg-utils (login
# do ChatGPT), Spectacle (captura), Tesseract com português e inglês (OCR) e o KWallet
# (Secret Service: tokens do ChatGPT).
packages_for() {
    case "$1" in
        pacman) echo pipewire pipewire-pulse libpulse libxkbcommon xdg-utils spectacle tesseract tesseract-data-por tesseract-data-eng kwallet ;;
        apt) echo pipewire pipewire-pulse pulseaudio-utils libxkbcommon0 xdg-utils kde-spectacle tesseract-ocr tesseract-ocr-por tesseract-ocr-eng kwalletmanager ;;
        dnf) echo pipewire pipewire-pulseaudio pulseaudio-utils libxkbcommon xdg-utils spectacle tesseract tesseract-langpack-por tesseract-langpack-eng kf6-kwallet ;;
    esac
}

# Imprime, um por linha, os pacotes de $2… que não estão instalados (gerenciador $1).
missing_packages() {
    local manager=$1 pkg
    shift
    case "$manager" in
        # -T devolve só as dependências não satisfeitas (considera os "provides").
        pacman) pacman -T "$@" || true ;;
        apt)
            for pkg in "$@"; do
                [[ $(dpkg-query -W -f='${db:Status-Abbrev}' "$pkg" 2>/dev/null) == ii* ]] || echo "$pkg"
            done
            ;;
        dnf)
            for pkg in "$@"; do
                rpm -q "$pkg" >/dev/null 2>&1 || echo "$pkg"
            done
            ;;
    esac
}

# O `pulseaudio` e o servidor Pulse do PipeWire não convivem: quem já o tem fica com ele, senão
# o gerenciador recusaria o conflito e a instalação pararia.
has_pulseaudio() {
    case "$1" in
        pacman) pacman -T pulseaudio >/dev/null 2>&1 ;;
        apt) [[ $(dpkg-query -W -f='${db:Status-Abbrev}' pulseaudio 2>/dev/null) == ii* ]] ;;
        dnf) rpm -q pulseaudio >/dev/null 2>&1 ;;
    esac
}

install_dependencies() {
    local manager
    manager=$(detect_manager)
    if [[ -z $manager ]]; then
        echo "aviso: distro não reconhecida em $os_release; confira à mão: PipeWire, libxkbcommon," >&2
        echo "aviso: xdg-utils, Spectacle, Tesseract (por, eng) e KWallet (veja o README)" >&2
        return 0
    fi
    local -a wanted missing install
    read -r -a wanted <<<"$(packages_for "$manager")"
    if has_pulseaudio "$manager"; then
        local pkg
        local -a kept=()
        for pkg in "${wanted[@]}"; do
            [[ $pkg == pipewire-pulse* ]] || kept+=("$pkg")
        done
        wanted=("${kept[@]}")
    fi
    mapfile -t missing < <(missing_packages "$manager" "${wanted[@]}")
    if [[ ${#missing[@]} -eq 0 ]]; then
        echo "==> pacotes de execução: todos instalados"
        return 0
    fi
    case "$manager" in
        pacman) install=(pacman -S --needed) ;;
        apt) install=(apt-get install) ;;
        dnf) install=(dnf install) ;;
    esac
    if [[ $assume_yes -eq 1 ]]; then
        case "$manager" in
            pacman) install+=(--noconfirm) ;;
            *) install+=(-y) ;;
        esac
    fi
    echo "==> faltam pacotes de execução: ${missing[*]}"
    echo "    comando: sudo ${install[*]} ${missing[*]}"
    if tb_confirm "Instalar esses pacotes agora com sudo?"; then
        sudo "${install[@]}" "${missing[@]}"
    else
        echo "aviso: pacotes não instalados; sem eles, captura, OCR, ditado ou login podem falhar" >&2
    fi
}

if [[ $deps -eq 1 ]]; then
    install_dependencies
else
    echo "==> pacotes da distro: pulados (--no-deps)"
fi

tb_install_binaries "$here/bin"
tb_install_entries "$packaging"
tb_update_icons install "$packaging/icons/hicolor"
tb_install_unit "$packaging"

# Regra udev: dá ao usuário da sessão ativa acesso aos mouses e ao /dev/uinput (teclados não).
tb_update_udev install "$packaging/70-toolbox.rules"

if [[ $start -eq 1 ]]; then
    tb_start_service
fi
echo "se o KRunner já estava aberto, reinicie-o para achar o ToolBox: kquitapp6 krunner"
echo "pronto. Configuração: $config_home/toolbox/config.toml"

cat <<NEXT

Próximos passos:
  1. Saia da sessão e entre de novo: a permissão do mouse vale a partir do próximo login.
  2. Abra "ToolBox — Configurações" no menu de apps (ou $bin_dir/toolbox-settings): na
     primeira vez ela abre em Primeiros passos, que confere tudo e diz o que falta.
  3. Para o ditado, instale o Handy 0.10.2+ (https://github.com/cjpais/Handy) e ligue-o ao
     ToolBox:                      $bin_dir/toolboxd handy-hook install
  4. Opcional, reescrita com IA:   $bin_dir/toolboxd chatgpt login
  5. Confira pelo terminal:        $bin_dir/toolboxd doctor
Para atualizar: baixe o release novo, extraia e rode o ./install-release.sh dele.
Para remover: ./uninstall-release.sh (a configuração fica; --purge apaga).
NEXT
