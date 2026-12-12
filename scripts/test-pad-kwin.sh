#!/usr/bin/env bash
# Teste ao vivo do menu radial pelo controle (Leva 4, Task 8; Leva 5, Task 1: analógicos,
# menu aberto e atalhos). `PAD_LIVE_STAY_OPEN=1 scripts/test-pad-kwin.sh` roda o modo stay_open. Executar na raiz do repositório.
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
        # PAD_LIVE_STAY_OPEN=1 roda o roteiro do modo "manter o menu aberto ao soltar".
        if [[ -n ${PAD_LIVE_STAY_OPEN:-} ]]; then echo 'stay_open = true'; fi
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
    timeout --kill-after=3 90 dbus-run-session --config-file="$root/bus.conf" -- bash "$repo/scripts/test-pad-kwin.sh" --private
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
PATH="$root/bin" RUST_LOG=${PAD_RUST_LOG:-info,toolbox_linux::gamepad=debug,toolbox_linux::overlay=debug} \
    "$daemon" --no-devices >"$root/daemon.log" 2>&1 &
daemon_pid=$!
sleep 2
if ! kill -0 "$daemon_pid" 2>/dev/null; then
    tail -n 30 -- "$root/daemon.log"
    exit 1
fi
bash "$guard" --test-daemon "$daemon_pid"
status=0
# O controle virtual nasce, mas só começa a mandar eventos quando `$root/go` existir. Antes
# disso, confere no log que o daemon abriu exatamente um controle e que é o virtual.
rm -f "$root/go"
TOOLBOX_PAD_DAEMON_PID="$daemon_pid" TOOLBOX_PAD_GO="$root/go" TOOLBOX_PAD_MARKERS="$root/markers" \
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
if [[ -n ${PAD_FULL_LOG:-} ]]; then cp "$root/daemon.log" "$PAD_FULL_LOG"; fi
echo "--- log do daemon (só eventos de estado) ---"
grep -E "controle|menu do controle|abrindo|abertura|centro da tela|WARN|ERROR" "$root/daemon.log" | sed 's/\x1b\[[0-9;]*m//g' | cut -c1-200 | tail -n 60 || true
exit "$status"
