#!/usr/bin/env python3
"""Mede o spike egui: RSS máximo e final, CPU ociosa, primeiro quadro e Wayland nativo.

Abre a janela RUNS vezes, sempre com prazo (SPIKE_EXIT_MS) e com DISPLAY removido:
se abrir, abriu em Wayland. Amostra /proc/PID a cada 50 ms (só no script de medida).
Uso: python3 measure.py [binário]
"""
import os, re, subprocess, sys, time

BIN = sys.argv[1] if len(sys.argv) > 1 else "target/release/toolbox-settings-egui-spike"
RUNS = 5
EXIT_MS = 4000
TICK = os.sysconf("SC_CLK_TCK")


def rss_kib(pid):
    try:
        with open(f"/proc/{pid}/status") as f:
            for line in f:
                if line.startswith("VmRSS:"):
                    return int(line.split()[1])
    except OSError:
        return None


def pss_kib(pid):
    """PSS: páginas compartilhadas (Mesa, libc) divididas entre os processos que as usam."""
    try:
        with open(f"/proc/{pid}/smaps_rollup") as f:
            for line in f:
                if line.startswith("Pss:"):
                    return int(line.split()[1])
    except OSError:
        return None


def cpu_ticks(pid):
    try:
        with open(f"/proc/{pid}/stat") as f:
            fields = f.read().rsplit(")", 1)[1].split()
        return int(fields[11]) + int(fields[12])
    except OSError:
        return None


def wayland_fds(pid):
    """Conta sockets Unix do processo ligados ao socket do compositor (via /proc/net/unix)."""
    try:
        inodes = set()
        for fd in os.listdir(f"/proc/{pid}/fd"):
            target = os.readlink(f"/proc/{pid}/fd/{fd}")
            m = re.match(r"socket:\[(\d+)\]", target)
            if m:
                inodes.add(m.group(1))
        return len(inodes)
    except OSError:
        return -1


env = dict(os.environ, SPIKE_EXIT_MS=str(EXIT_MS))
env.pop("DISPLAY", None)
print(f"binário: {BIN} ({os.path.getsize(BIN)/1048576:.2f} MiB)  WAYLAND_DISPLAY={env.get('WAYLAND_DISPLAY')}  DISPLAY removido")
for run in range(1, RUNS + 1):
    t0 = time.monotonic()
    p = subprocess.Popen([BIN], env=env, stderr=subprocess.PIPE, text=True)
    peak = 0
    rss_idle = None
    pss_idle = None
    cpu_a = cpu_b = None
    socks = None
    while p.poll() is None:
        el = time.monotonic() - t0
        r = rss_kib(p.pid)
        if r:
            peak = max(peak, r)
        if cpu_a is None and el >= 1.5:
            cpu_a = (cpu_ticks(p.pid), time.monotonic())
            socks = wayland_fds(p.pid)
        if cpu_b is None and el >= 3.5:
            cpu_b = (cpu_ticks(p.pid), time.monotonic())
            rss_idle = r
            pss_idle = pss_kib(p.pid)
        if el > EXIT_MS / 1000 + 5:
            p.kill()
            break
        time.sleep(0.05)
    err = p.communicate()[1]
    frames = re.findall(r"quadro (\d) em ([\d.]+) ms", err)
    prev = re.findall(r"prévia em ([\d.]+) ms", err)
    idle = None
    if cpu_a and cpu_b and None not in (cpu_a[0], cpu_b[0]):
        idle = 100 * (cpu_b[0] - cpu_a[0]) / TICK / (cpu_b[1] - cpu_a[1])
    print(f"exec {run}: rc={p.returncode} quadros={frames} prévia={prev[:1]} ms "
          f"RSS pico={peak/1024:.1f} MiB ocioso={(rss_idle or 0)/1024:.1f} MiB PSS={(pss_idle or 0)/1024:.1f} MiB "
          f"CPU ociosa 1,5–3,5 s={idle:.2f}% sockets={socks}")
