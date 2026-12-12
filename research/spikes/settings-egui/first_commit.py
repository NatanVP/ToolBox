#!/usr/bin/env python3
"""Tempo do exec até o primeiro wl_surface.attach+commit (primeiro quadro entregue ao
compositor), pelo WAYLAND_DEBUG. Só lê linhas de get_registry e de wl_surface; eventos
de teclado nunca são interpretados nem impressos. Uso: first_commit.py <binário> [execs]"""
import datetime, os, re, subprocess, sys, time

bin_, runs = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 5
env = dict(os.environ, WAYLAND_DEBUG="1", SPIKE_EXIT_MS="2500")
env.pop("DISPLAY", None)
LINE = re.compile(r"^\[(\d\d):(\d\d):(\d\d\.\d+)\]\s+(?:\{[^}]*\}\s+)?-> (wl_display#1\.get_registry|wl_surface#\d+\.attach\(wl_buffer|wl_surface#\d+\.commit)")
res = []
for run in range(1, runs + 1):
    # O WAYLAND_DEBUG carimba em UTC.
    t_exec = datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)
    p = subprocess.run(["timeout", "10", bin_], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, errors="replace")
    base = t_exec.replace(hour=0, minute=0, second=0, microsecond=0)
    reg = first = None
    attached = False
    for line in p.stderr.splitlines():
        m = LINE.match(line)
        if not m:
            continue
        t = base + datetime.timedelta(hours=int(m[1]), minutes=int(m[2]), seconds=float(m[3]))
        ms = (t - t_exec).total_seconds() * 1e3
        if "get_registry" in m[4] and reg is None:
            reg = ms
        elif "attach" in m[4]:
            attached = True
        elif "commit" in m[4] and attached and first is None:
            first = ms
    res.append(first)
    print(f"exec {run}: conexão Wayland {reg:.1f} ms, primeiro quadro entregue {first:.1f} ms após o exec")
ok = sorted(r for r in res if r is not None)
print(f"mediana {ok[len(ok)//2]:.1f} ms (min {ok[0]:.1f}, máx {ok[-1]:.1f})")
