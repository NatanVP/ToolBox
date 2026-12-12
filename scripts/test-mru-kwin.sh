#!/usr/bin/env bash
# Executar na raiz do repositório. O barramento privado não ativa serviços do usuário.
set -euo pipefail
export CARGO_BUILD_JOBS=2
if [[ ${1:-} != --private ]]; then
    size=${1:?largura x altura}
    cargo test -p toolbox-linux --lib --no-run
    mru_root=$(mktemp -d "$PWD/.kwin-mru.XXXXXX")
    trap 'rm -rf -- "$mru_root"' EXIT
    install -d -m700 "$mru_root"/{run,config,data,cache,state,tmp}
    export XDG_RUNTIME_DIR="$mru_root/run" XDG_CONFIG_HOME="$mru_root/config"
    export XDG_DATA_HOME="$mru_root/data" XDG_CACHE_HOME="$mru_root/cache"
    export XDG_STATE_HOME="$mru_root/state" TMPDIR="$mru_root/tmp"
    export XDG_DATA_DIRS=/usr/local/share:/usr/share XDG_CONFIG_DIRS=/etc/xdg
    export TOOLBOX_MRU_RUNTIME="$XDG_RUNTIME_DIR" TOOLBOX_MRU_SIZE="$size"
    export DBUS_SYSTEM_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/no-system-bus"
    export SPIKE_RUNTIME="$XDG_RUNTIME_DIR" SPIKE_WINDOWS=4
    export PIPEWIRE_RUNTIME_DIR="$XDG_RUNTIME_DIR" PIPEWIRE_REMOTE=pipewire-0
    export QT_QPA_PLATFORMTHEME=generic QT_FORCE_STDERR_LOGGING=1
    unset DISPLAY WAYLAND_SOCKET WAYLAND_DISPLAY SESSION_MANAGER
    cat >"$mru_root/bus.conf" <<BUS
<busconfig>
  <type>session</type>
  <listen>unix:path=$XDG_RUNTIME_DIR/mru-bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
BUS
    ulimit -c 0
    timeout --kill-after=3 40 dbus-run-session --config-file="$mru_root/bus.conf" -- bash "$0" --private
    exit
fi
[[ "$TOOLBOX_MRU_RUNTIME" == "$XDG_RUNTIME_DIR" &&
   "${DBUS_SESSION_BUS_ADDRESS%%,*}" == "unix:path=$XDG_RUNTIME_DIR/mru-bus" &&
   -S "$XDG_RUNTIME_DIR/mru-bus" ]]
mru_width=${TOOLBOX_MRU_SIZE%x*}
mru_height=${TOOLBOX_MRU_SIZE#*x}
QT_QPA_PLATFORM=offscreen /usr/lib/kactivitymanagerd >"$XDG_RUNTIME_DIR/activities.log" 2>&1 &
mru_activities=$!
mru_kwin=
mru_fixture=
finish() {
    for mru_pid in "$mru_fixture" "$mru_kwin" "$mru_activities"; do
        if [[ -n $mru_pid ]]; then kill "$mru_pid" 2>/dev/null || true; fi
    done
    wait || true
}
trap finish EXIT
wait_for() {
    for mru_try in {1..100}; do
        if "$@"; then return; fi
        sleep 0.05
    done
    return 1
}
qactivity() { qdbus6 org.kde.ActivityManager /ActivityManager/Activities "$@"; }
if ! wait_for qactivity org.kde.ActivityManager.Activities.CurrentActivity >/dev/null 2>&1; then
    tail -n 50 -- "$XDG_RUNTIME_DIR/activities.log"
    exit 1
fi
TOOLBOX_MRU_OTHER_ACTIVITY=$(qactivity org.kde.ActivityManager.Activities.AddActivity 'Atividade sintética')
export TOOLBOX_MRU_OTHER_ACTIVITY
kwin_wayland --virtual --width "$mru_width" --height "$mru_height" --no-lockscreen \
    --no-global-shortcuts --socket mru-wl >"$XDG_RUNTIME_DIR/kwin.log" 2>&1 &
mru_kwin=$!
wait_for test -S "$XDG_RUNTIME_DIR/mru-wl"
export WAYLAND_DISPLAY=mru-wl QT_QPA_PLATFORM=wayland
python3 research/spikes/janela-miniatura/fixture.py >"$XDG_RUNTIME_DIR/fixture.log" 2>&1 &
mru_fixture=$!
wait_for test -f "$XDG_RUNTIME_DIR/../fixture-ready"
if ! cargo test -p toolbox-linux kwin::tests::live_mru_isolated -- --ignored --exact --nocapture; then
    tail -n 50 -- "$XDG_RUNTIME_DIR"/{activities,kwin,fixture}.log
    exit 1
fi
