# Partes comuns da instalação do ToolBox, carregadas (`source`) por install-user.sh (compila do
# código), install-release.sh (binários prontos do release) e pelos desinstaladores. Não é para
# ser executado sozinho.
#
# Quem carrega define antes:
#   assume_yes  1 para não perguntar nada (--yes)
# e recebe daqui os caminhos do usuário: bin_dir, config_home, data_home, unit_dir e unit.
# shellcheck shell=bash

bin_dir="$HOME/.local/bin"
config_home="${XDG_CONFIG_HOME:-$HOME/.config}"
data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
unit_dir="$config_home/systemd/user"
unit=toolboxd.service
binaries=(toolboxd toolbox-settings toolbox-studio)
entries=(toolbox.desktop toolbox-studio.desktop toolbox-settings.desktop)
udev_rule=/etc/udev/rules.d/70-toolbox.rules
# Soma da regra que este script aceita instalar (packaging/linux/70-toolbox.rules). Fica em
# memória desde o começo: trocar o arquivo depois não muda o que se confere.
udev_rule_sha256=3688d512709adc78add573a7ee7ef2e1ee75460f127eaea2693cd2f968726241
udev_pending="${XDG_STATE_HOME:-$HOME/.local/state}/toolbox/udev-reload-pending"

# Pergunta sim/não. Com --yes aceita; sem terminal recusa (nada de travar esperando).
tb_confirm() {
    [[ ${assume_yes:-0} -eq 1 ]] && return 0
    [[ -t 0 ]] || { echo "sem terminal para confirmar; rode de novo com --yes para seguir" >&2; return 1; }
    local answer
    read -r -p "$1 [s/N] " answer
    [[ $answer == [sSyY]* ]]
}

# O menu radial precisa do layer-shell e da ponte do KWin: só existem no KDE Plasma Wayland.
# Em outro ambiente o daemon sobe, mas não captura o mouse (o `toolboxd doctor` explica).
tb_check_session() {
    local desktop=${XDG_CURRENT_DESKTOP:-} session=${XDG_SESSION_TYPE:-}
    if [[ ${desktop^^} != *KDE* || $session != wayland ]]; then
        echo "aviso: o ToolBox foi feito para o KDE Plasma 6.3+ em Wayland." >&2
        echo "aviso: esta sessão é XDG_CURRENT_DESKTOP='${desktop:-?}', XDG_SESSION_TYPE='${session:-?}'." >&2
        echo "aviso: fora dele o menu radial não abre e o daemon não captura o mouse." >&2
        tb_confirm "Instalar mesmo assim?" || { echo "instalação cancelada" >&2; exit 1; }
    fi
}

# A recarga pode falhar depois de o arquivo mudar. O marcador do usuário fica até o
# udev recarregar e reaplicar as regras, inclusive se a execução for interrompida.
tb_update_udev() (
    local operation=$1 source=${2:-} change=1 lock_fd
    local verified=
    local -a command
    # Uma execução do mesmo usuário não pode apagar a recarga pendente de outra.
    mkdir -p -- "${udev_pending%/*}"
    exec {lock_fd}>"$udev_pending.lock"
    flock --exclusive "$lock_fd"
    if [[ $operation == install ]]; then
        # Instala os mesmos bytes conferidos: o arquivo do pacote não é reaberto depois.
        verified=$(mktemp)
        trap 'rm -f -- "$verified"' EXIT
        cat -- "$source" >"$verified"
        if ! sha256sum --check --status <<<"$udev_rule_sha256  $verified"; then
            echo "a regra udev em $source não confere com a deste instalador; baixe o pacote de novo" >&2
            return 1
        fi
        cmp -s -- "$verified" "$udev_rule" && change=0
        command=(install -Dm644 -- "$verified" "$udev_rule")
    else
        [[ -e $udev_rule || -L $udev_rule ]] || change=0
        command=(rm -f -- "$udev_rule")
    fi
    if [[ $change -eq 0 && ! -f $udev_pending ]]; then
        echo "==> regra udev já está no estado solicitado em $udev_rule"
        return 0
    fi

    if [[ $operation == remove ]]; then
        echo "aviso: a regra udev é compartilhada com outros usuários da máquina." >&2
    fi
    echo "==> regra udev do ToolBox. Comandos:"
    if [[ $change -eq 1 ]]; then
        # Mostra o arquivo do pacote, que continua lá para quem for rodar à mão; o sudo daqui
        # usa a cópia conferida.
        local shown=("${command[@]}")
        [[ $operation == install ]] && shown=(install -Dm644 -- "$source" "$udev_rule")
        printf '      sudo'
        printf ' %q' "${shown[@]}"
        printf '\n'
    fi
    echo "      sudo udevadm control --reload && sudo udevadm trigger"
    if [[ $operation == install ]]; then
        echo "aviso: a regra também permite que outros programas do seu usuário, na sessão ativa,"
        echo "aviso: criem teclados e mouses virtuais (pelo /dev/uinput) e enviem teclas e cliques."
        echo "aviso: a desinstalação padrão mantém a regra; para removê-la, use"
        echo "aviso: ./uninstall-release.sh --remove-udev."
    fi >&2
    if ! tb_confirm "Aplicar essas mudanças no udev com sudo?"; then
        if [[ -f $udev_pending ]]; then
            echo "aviso: a recarga anterior do udev ainda está pendente" >&2
            return 1
        fi
        echo "aviso: regra udev mantida; rode os comandos acima se precisar" >&2
        return 0
    fi

    touch -- "$udev_pending"
    if [[ $change -eq 1 ]]; then
        sudo "${command[@]}"
    fi
    sudo udevadm control --reload
    sudo udevadm trigger
    rm -f -- "$udev_pending"
)

# Copia os três binários de $1 para ~/.local/bin.
tb_install_binaries() {
    local from=$1 bin
    echo "==> instalando em $bin_dir"
    for bin in "${binaries[@]}"; do
        [[ -f $from/$bin ]] || { echo "falta o binário $from/$bin" >&2; exit 1; }
        install -Dm755 "$from/$bin" "$bin_dir/$bin"
    done
}

# Entradas do menu de apps e plugin do KRunner, a partir de packaging/linux ($1).
# Os caminhos vão absolutos: o Plasma pode não ter ~/.local/bin no PATH.
tb_install_entries() {
    local packaging=$1 entry
    echo "==> menu de apps e KRunner em $data_home"
    _tb_entry() {
        local content
        content=$(<"$packaging/$1")
        mkdir -p -- "$data_home/$2"
        printf '%s\n' "${content//@BINDIR@/"$bin_dir"}" >"$data_home/$2/$1"
    }
    for entry in "${entries[@]}"; do
        _tb_entry "$entry" applications
    done
    _tb_entry org.toolbox.krunner.desktop krunner/dbusplugins
}

# Copia ou remove só os ícones do ToolBox. Releases sem a pasta hicolor também são válidos.
tb_update_icons() {
    local operation=$1 source=$2 icon relative changed=0
    local destination="$data_home/icons/hicolor"
    for icon in "$source"/[0-9]*x[0-9]*/apps/toolbox.png "$source"/scalable/apps/toolbox.svg; do
        relative=${icon#"$source"/}
        if [[ $operation == install ]]; then
            [[ -f $icon ]] || continue
            install -Dm644 -- "$icon" "$destination/$relative"
        else
            [[ -f $icon || -L $icon ]] || continue
            rm -f -- "$icon"
        fi
        changed=1
    done

    if [[ $changed -eq 1 ]]; then
        # Um cache existente precisa incluir a alteração. Sem cache o tema consulta os arquivos.
        if command -v gtk-update-icon-cache >/dev/null && [[ -f $destination/icon-theme.cache ]]; then
            gtk-update-icon-cache -q -t -f "$destination" 2>/dev/null || true
        fi
        if command -v kbuildsycoca6 >/dev/null; then
            kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
        fi
    fi
}

# Configuração comentada (nunca sobrescreve) e a unidade systemd --user, habilitada.
# Se a cópia do usuário divergir (editada à mão), ela é preservada com um aviso.
tb_install_unit() {
    local packaging=$1 backup
    echo "==> configuração inicial"
    "$bin_dir/toolboxd" init-config

    echo "==> unidade $unit_dir/$unit"
    if [[ -e $unit_dir/$unit ]] && ! cmp -s "$packaging/$unit" "$unit_dir/$unit"; then
        backup="$unit_dir/$unit.bak-$(date +%Y%m%d-%H%M%S)"
        cp -p -- "$unit_dir/$unit" "$backup"
        echo "aviso: sua $unit era diferente da do ToolBox; cópia preservada em $backup" >&2
        echo "aviso: para customizar, use um drop-in (systemctl --user edit $unit)" >&2
    fi
    install -Dm644 "$packaging/$unit" "$unit_dir/$unit"
    systemctl --user daemon-reload
    systemctl --user enable "$unit"
}

# (Re)inicia o serviço se houver sessão gráfica; senão ele começa no próximo login.
tb_start_service() {
    if systemctl --user is-active --quiet graphical-session.target; then
        systemctl --user restart "$unit"
        echo "==> serviço iniciado: systemctl --user status $unit"
    else
        echo "==> sessão gráfica não detectada; o serviço inicia no próximo login"
    fi
}

# Desfaz a instalação: serviço, unidade, hook do Handy, binários, atalhos e KRunner. Com
# $1 = 1 apaga também a configuração e o histórico salvo.
tb_uninstall() {
    local purge=$1
    echo "==> parando e desabilitando $unit"
    # Parar solta o grab do mouse (SIGTERM; ver a unidade).
    systemctl --user disable --now "$unit" 2>/dev/null || true
    rm -f -- "$unit_dir/$unit"
    if ! systemctl --user daemon-reload; then
        echo "aviso: não foi possível recarregar as unidades do systemd --user" >&2
    fi
    systemctl --user reset-failed "$unit" 2>/dev/null || true

    # O hook do Handy é um link para este binário: sem ele, ficaria quebrado. O próprio
    # `handy-hook uninstall` só remove um link que aponte para este binário.
    if [[ -x "$bin_dir/toolboxd" ]]; then
        echo "==> removendo o hook do Handy (se instalado)"
        "$bin_dir/toolboxd" handy-hook uninstall || true
    fi

    echo "==> removendo os binários de $bin_dir"
    local bin entry
    for bin in "${binaries[@]}"; do
        rm -f -- "$bin_dir/$bin"
    done

    echo "==> removendo as entradas do menu de apps e o plugin do KRunner"
    for entry in "${entries[@]}"; do
        rm -f -- "$data_home/applications/$entry"
    done
    rm -f -- "$data_home/krunner/dbusplugins/org.toolbox.krunner.desktop"
    tb_update_icons remove "$data_home/icons/hicolor"

    if [[ $purge -eq 1 ]]; then
        echo "==> removendo $config_home/toolbox e $data_home/toolbox (histórico de clipboard)"
        rm -rf -- "$config_home/toolbox" "$data_home/toolbox"
    else
        echo "configuração mantida em $config_home/toolbox (use --purge para remover)"
    fi
}
