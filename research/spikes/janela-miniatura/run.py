#!/usr/bin/env python3
"""Compila e mede o spike em um KWin, D-Bus e PipeWire exclusivos do teste."""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import shlex
import signal
import statistics
import subprocess
import sys
import tempfile
import time

from verify import verify

HERE = Path(__file__).resolve().parent
PROTOCOL = ("https://raw.githubusercontent.com/KDE/plasma-wayland-protocols/"
            "18afc45c092857e998c890afce1e7e71f808d819/src/protocols/"
            "zkde-screencast-unstable-v1.xml")
HZ = os.sysconf("SC_CLK_TCK")


def run(*args, timeout=6):
    return subprocess.check_output(args, text=True, timeout=timeout).strip()


def wait_for(predicate, description, timeout=5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(0.025)
    raise RuntimeError(f"tempo esgotado: {description}")


def compile_client(tmp):
    xml = tmp / "screencast.xml"
    subprocess.run(["curl", "-fsSL", "--max-time", "15", "-o", xml, PROTOCOL], check=True)
    header = tmp / "screencast-client.h"
    code = tmp / "screencast-protocol.c"
    run("wayland-scanner", "client-header", xml, header)
    run("wayland-scanner", "private-code", xml, code)
    flags = shlex.split(run("pkg-config", "--cflags", "--libs", "wayland-client",
                            "gstreamer-app-1.0", "gstreamer-video-1.0"))
    run("cc", "-Wall", "-Wextra", "-Werror", "-O2", "-pthread", "-I", tmp,
        HERE / "capture.c", code, "-o", tmp / "capture", *flags)


def spawn(stack, log, *args):
    proc = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
    stack.callback(stop, proc)
    return proc


def stop(proc):
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(2)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def kwin_call(path, method, *args):
    return run("qdbus6", "org.kde.KWin", path, method, *args, timeout=3)


def windows(tmp, log_path, fixture, stage, action="", *, count=8):
    script = tmp / "state.js"
    script.write_text(f"""
        const ws = workspace.windowList().filter(w => w.pid === {fixture.pid} && w.normalWindow);
        ws.sort((a,b) => Number(a.caption.split(" ").pop()) - Number(b.caption.split(" ").pop()));
        if (ws.length === {count} && workspace.screens.length === 2) {{
            {action}
            console.warn("JANELA_{stage} " + JSON.stringify(ws.map(w => ({{
                id: String(w.internalId),
                minimized: w.minimized,
                output: w.output.name,
                here: w.desktops.includes(workspace.currentDesktopForScreen(w.output))
            }}))));
        }}
    """)
    name = f"toolbox-spike-{stage}"
    number = kwin_call("/Scripting", "org.kde.kwin.Scripting.loadScript", script, name)
    if int(number) < 0:
        raise RuntimeError(f"não carregou script {stage}")
    try:
        kwin_call(f"/Scripting/Script{number}", "org.kde.kwin.Script.run")

        def payload():
            match = re.search(rf"JANELA_{stage} (\[.*\])", log_path.read_text(errors="replace"))
            return json.loads(match[1]) if match else None

        return wait_for(payload, f"oito janelas e dois monitores em {stage}")
    finally:
        kwin_call("/Scripting", "org.kde.kwin.Scripting.unloadScript", name)


def ticks(proc):
    fields = Path(f"/proc/{proc.pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(fields[11]) + int(fields[12])


def mem_kib(proc):
    fields = Path(f"/proc/{proc.pid}/status").read_text()
    return int(re.search(r"^VmRSS:\s+(\d+)", fields, re.M)[1])


def measure(procs, activity, case):
    start = time.monotonic()
    before = {name: (ticks(proc), mem_kib(proc)) for name, proc in procs.items()}
    peaks = {name: stat[1] for name, stat in before.items()}
    monitor = activity()
    while True:
        for name, proc in procs.items():
            peaks[name] = max(peaks[name], mem_kib(proc))
        if monitor():
            break
        time.sleep(0.1)
    duration = time.monotonic() - start
    for name, proc in procs.items():
        cpu = 100 * (ticks(proc) - before[name][0]) / HZ / duration
        print(f"system case={case} proc={name} cpu_pct={cpu:.2f} "
              f"rss_before_kib={before[name][1]} rss_peak_kib={peaks[name]} duration_s={duration:.2f}")


def capture(stack, tmp, procs, lines, case, state, indices, duration=0, repetitions=1):
    samples = []
    for rep in range(repetitions):
        result = tmp / "capture.txt"
        with result.open("w") as log:
            client = None

            def start():
                nonlocal client
                client = spawn(stack, log, tmp / "capture", case, str(duration),
                               *(f"{i}:{state[i]['id']}" for i in indices))
                return lambda: client.poll() is not None

            measure(procs, start, case)
        if client is None or client.returncode != 0:
            print(result.read_text(), end="")
            raise RuntimeError(f"{case}: cliente falhou")
        output = result.read_text()
        print(output, end="")
        samples.extend(output.splitlines())
        serials = {int(n) for n in re.findall(r" serial=(\d+)", output)} - {0}
        if any(" valid=0 " in line for line in output.splitlines()) or len(serials) != len(indices):
            raise RuntimeError(f"{case}: falha no quadro ou na criação do stream")

        def streams_gone():
            graph = json.loads(run("pw-dump", timeout=3))
            live = {int(obj.get("info", {}).get("props", {}).get("object.serial", 0))
                    for obj in graph}
            return not serials.intersection(live)

        wait_for(streams_gone, f"remoção dos nós PipeWire de {case}")
        print(f"close case={case} nodes_removed={len(serials)}")
        if rep == 0:
            lines.extend(output.splitlines())
    times = [float(n) for n in re.findall(r" first_ms=([.0-9]+)", "\n".join(samples))]
    if not times:
        raise RuntimeError(f"{case}: cliente não produziu métricas")
    print(f"summary case={case} n={len(times)} min_ms={min(times):.2f} "
          f"p50_ms={statistics.median(times):.2f} max_ms={max(times):.2f}")


def isolated_session(tmp, stack, kwin_log, width=1920, height=1080, count=8):
    runtime = tmp / "r"
    config = tmp / "c"
    data = tmp / "d"
    cache = tmp / "h"
    state = tmp / "st"
    for path in (runtime, config, data / "applications", cache, state):
        path.mkdir(mode=0o700, parents=True)
    (config / "kwinrc").write_text("[Desktops]\nNumber=2\n")
    os.environ.update(XDG_RUNTIME_DIR=str(runtime), SPIKE_RUNTIME=str(runtime),
                      XDG_CONFIG_HOME=str(config), XDG_DATA_HOME=str(data),
                      XDG_CACHE_HOME=str(cache), XDG_STATE_HOME=str(state), SPIKE_WINDOWS=str(count),
                      XDG_DATA_DIRS="/usr/local/share:/usr/share", XDG_CONFIG_DIRS="/etc/xdg",
                      WAYLAND_DISPLAY="spike-wl",
                      PIPEWIRE_REMOTE="pipewire-0", PIPEWIRE_RUNTIME_DIR=str(runtime),
                      QT_QPA_PLATFORM="wayland", QT_QPA_PLATFORMTHEME="generic",
                      QT_FORCE_STDERR_LOGGING="1", QT_LOGGING_RULES="js.warning=true",
                      DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={runtime / 'no-system-bus'}",
                      LC_ALL="C.UTF-8")
    for var in ("DISPLAY", "WAYLAND_SOCKET", "KWIN_WAYLAND_NO_PERMISSION_CHECKS",
                "LISTEN_FDS", "LISTEN_PID", "PIPEWIRE_CONFIG_DIR", "WIREPLUMBER_CONFIG_DIR",
                "KWIN_DRM_DEVICES", "KWIN_FORCE_SW_CURSOR", "LIBGL_ALWAYS_SOFTWARE"):
        os.environ.pop(var, None)
    if len(os.fsencode(runtime / "pipewire-0")) >= 108:
        raise RuntimeError("caminho grande demais para socket Unix")
    logs = stack.enter_context((tmp / "services.log").open("w"))
    pipewire = spawn(stack, logs, "pipewire")
    wait_for((runtime / "pipewire-0").is_socket, "PipeWire privado")
    wireplumber = spawn(stack, logs, "wireplumber", "--profile=policy")
    kwin = spawn(stack, stack.enter_context(kwin_log.open("w")),
                 "kwin_wayland", "--virtual", "--width", str(width), "--height", str(height),
                 "--output-count", "2", "--no-lockscreen", "--no-global-shortcuts",
                 "--no-kactivities", "--socket", "spike-wl")
    wait_for((runtime / "spike-wl").is_socket, "Wayland virtual")
    fixture = spawn(stack, logs, sys.executable, HERE / "fixture.py")
    ready = tmp / "fixture-ready"
    wait_for(ready.is_file, "superfícies sintéticas pintadas")
    time.sleep(0.5)

    return pipewire, wireplumber, kwin, fixture, data


def bench(tmp, stack, kwin_log):
    pipewire, wireplumber, kwin, fixture, data = isolated_session(tmp, stack, kwin_log)
    normal = windows(tmp, kwin_log, fixture, "normal", """
        ws.forEach((w, i) => {
            const out = workspace.screens[i < 4 ? 0 : 1];
            if (w.output !== out) workspace.sendClientToScreen(w, out);
            const r = w.frameGeometry;
            const screen = out.geometry;
            r.x = screen.x + (i % 2) * 955;
            r.y = screen.y + (Math.floor(i / 2) % 2) * 530;
            w.frameGeometry = r;
        });
        workspace.activeWindow = ws[0];
    """)
    assert all(w["here"] and not w["minimized"] for w in normal)
    assert len({w["output"] for w in normal}) == 2

    procs = {"kwin": kwin, "pipewire": pipewire, "wireplumber": wireplumber}
    lines = []
    capture(stack, tmp, procs, lines, "sem-desktop", normal, [0])
    (data / "applications" / "org.toolbox.spike.thumbnail.desktop").write_text(
        f"[Desktop Entry]\nType=Application\nName=ToolBox Spike\n"
        f'Exec="{tmp / "capture"}"\n'
        "X-KDE-Wayland-Interfaces=zkde_screencast_unstable_v1\n")
    run("kbuildsycoca6", "--noincremental")
    capture(stack, tmp, procs, lines, "com-desktop", normal, [0])

    special = windows(tmp, kwin_log, fixture, "estados", """
        ws[1].minimized = true;
        ws[2].desktops = [workspace.desktops[1]];
    """)
    assert normal[1]["id"] == special[1]["id"] and special[1]["minimized"]
    assert normal[2]["id"] == special[2]["id"] and not special[2]["here"]
    assert special[3]["output"] != special[4]["output"] and special[4]["here"]
    print("states minimized=true other_desktop=true other_output=true")
    for case, index in (("minimizada", 1), ("outro-desktop", 2), ("outro-monitor", 4)):
        capture(stack, tmp, procs, lines, case, special, [index], 1000)
    assert windows(tmp, kwin_log, fixture, "conferir") == special

    restored = windows(tmp, kwin_log, fixture, "restaurar", """
        ws[1].minimized = false;
        ws[2].desktops = [workspace.currentDesktopForScreen(ws[2].output)];
    """)
    assert restored == normal
    idle = time.monotonic() + 5
    measure(procs, lambda: lambda: time.monotonic() >= idle, "sem-stream")
    capture(stack, tmp, procs, lines, "oito-uma-vez", restored, range(8), repetitions=5)
    capture(stack, tmp, procs, lines, "oito-continuas", restored, range(8), 5000, repetitions=3)
    info = kwin_call("/KWin", "org.kde.KWin.supportInformation")
    driver = re.search(r"^OpenGL renderer string:\s*(.+)$", info, re.M)
    print(f"renderer={driver[1] if driver else 'indisponível no log'}")
    verify(lines)


def bench_product(tmp, stack, kwin_log, binary, width, height):
    count = 22
    _, wireplumber, _, fixture, data = isolated_session(tmp, stack, kwin_log, width, height, count=count)
    before = windows(tmp, kwin_log, fixture, "p2_antes", """
        workspace.sendClientToScreen(ws[0], workspace.screens[0]);
        workspace.sendClientToScreen(ws[20], workspace.screens[1]);
        workspace.activeWindow = ws[0];
    """, count=count)
    assert before[0]["output"] != before[20]["output"]
    (data / "applications" / "org.toolbox.p2-test.desktop").write_text(
        f"[Desktop Entry]\nType=Application\nName=ToolBox P2 Test\n"
        f'Exec="{binary}"\n'
        "X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2\n")
    run("kbuildsycoca6", "--noincremental")
    os.environ.update(TOOLBOX_P2_RUNTIME=str(tmp), TOOLBOX_P2_WIREPLUMBER=str(wireplumber.pid),
                      TOOLBOX_P2_SIZE=f"{width}x{height}")
    subprocess.run([binary, "live_thumbnails_isolated", "--ignored", "--nocapture"],
                   check=True, timeout=75)
    after = windows(tmp, kwin_log, fixture, "p2_depois", count=count)
    assert before[20]["id"] == after[20]["id"]
    assert before[0]["output"] == after[20]["output"]
    print(f"P2 {width}x{height} janela da segunda página veio para o monitor do mouse")


def private_bus(tmp, product):
    kwin_log = tmp / "kwin.log"
    try:
        with ExitStack() as stack:
            if product:
                bench_product(tmp, stack, kwin_log, product[0], *map(int, product[1:]))
            else:
                bench(tmp, stack, kwin_log)
    except Exception:
        for log in (kwin_log, tmp / "services.log"):
            if log.exists():
                print(log.name, "\n", "\n".join(log.read_text(errors="replace").splitlines()[-25:]),
                      file=sys.stderr)
        raise


def main():
    if os.getuid() == 0:
        sys.exit("Execute como usuário comum.")
    if len(sys.argv) in (3, 6) and sys.argv[1] == "--private-bus":
        tmp = Path(sys.argv[2]).resolve()
        bus_address = os.environ.get("DBUS_SESSION_BUS_ADDRESS", "").split(",", 1)[0]
        if tmp.parent != HERE or not tmp.name.startswith(".run-") or (
            bus_address != f"unix:path={tmp / 'b'}"
        ):
            sys.exit("O barramento D-Bus precisa pertencer ao diretório privado do spike.")
        private_bus(tmp, sys.argv[3:])
        return
    if len(sys.argv) in (3, 5) and sys.argv[1] == "--product":
        binary = str(Path(sys.argv[2]).resolve(strict=True))
        dimensions = sys.argv[3:] or ["1920", "1080"]
        execute([binary, *dimensions])
    elif len(sys.argv) == 1:
        execute([])
    else:
        sys.exit("Uso: run.py [--product BINÁRIO [LARGURA ALTURA]]")


def execute(product):
    with tempfile.TemporaryDirectory(prefix=".run-", dir=HERE) as directory:
        tmp = Path(directory)
        if not product:
            compile_client(tmp)
        bus = tmp / "bus.conf"
        bus.write_text(f"""<busconfig>
          <type>session</type>
          <listen>unix:path={tmp / "b"}</listen>
          <auth>EXTERNAL</auth>
          <policy context="default">
            <allow send_destination="*"/>
            <allow receive_sender="*"/>
            <allow own="*"/>
          </policy>
        </busconfig>""")
        subprocess.run(["dbus-run-session", f"--config-file={bus}", "--",
                        "timeout", "--kill-after=5s", "90s",
                        sys.executable, "-u", __file__, "--private-bus", tmp, *product], check=True)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit("Tempo limite do spike."))
    main()
