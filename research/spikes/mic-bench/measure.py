#!/usr/bin/env python3
"""Mede metadados; descarta PCM em memória sem escrever áudio em arquivo."""
import os
import selectors
import subprocess
import time
import statistics
from pathlib import Path

ROOT = Path(__file__).resolve().parent
COMMANDS = {
    'pw-record': ['pw-record', '--raw', '--format=s16', '--rate=16000', '--channels=1', '--latency=30ms', '-'],
    'parec': ['parec', '--raw', '--format=s16le', '--rate=16000', '--channels=1', '--latency-msec=30', '--process-time-msec=30'],
    'pipewire-rs': [str(ROOT / 'target/release/toolbox-mic-bench')],
}
for name, command in COMMANDS.items():
    for trial in range(3):
        started = time.monotonic()
        child = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        selector = selectors.DefaultSelector()
        selector.register(child.stdout, selectors.EVENT_READ)
        first = None
        times = []
        pending = bytearray()
        rss = ticks = 0
        try:
            while time.monotonic() - started < 5:
                for key, _ in selector.select(0.2):
                    data = os.read(key.fd, 4096)
                    if not data:
                        raise RuntimeError(f'{name}: saída encerrada')
                    if name == 'pipewire-rs':
                        if first is None:
                            first = float(data.decode().strip().split('=')[1])
                    else:
                        pending.extend(data)
                        while len(pending) >= 960:
                            del pending[:960]
                            now = time.monotonic()
                            if first is None:
                                first = (now - started) * 1000
                            times.append(now)
                status = Path(f'/proc/{child.pid}/status').read_text()
                rss = max(rss, int(next(line for line in status.splitlines() if line.startswith('VmRSS:')).split()[1]))
                stat = Path(f'/proc/{child.pid}/stat').read_text().split()
                ticks = int(stat[13]) + int(stat[14])
        finally:
            child.kill()
            child.wait()
            selector.close()
            child.stdout.close()
        elapsed = time.monotonic() - started
        intervals = [(b-a)*1000 for a,b in zip(times,times[1:])]
        cadence = statistics.median(intervals) if intervals else None
        p95 = sorted(intervals)[int(0.95 * (len(intervals)-1))] if intervals else None
        print(f'{name} trial={trial+1} RSS_KiB={rss} CPU_percent={ticks/os.sysconf("SC_CLK_TCK")/elapsed*100:.3f} first_ms={first} median_window_ms={cadence} p95_window_ms={p95}', flush=True)
