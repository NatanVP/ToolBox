"""Bounded integration checks. Only unloads toolbox-spike-09 on failure."""
import json
import os
from pathlib import Path
import signal
import subprocess
import time

ROOT = Path(__file__).resolve().parent
BINARY = ROOT / "target/debug/toolbox-kwin-spike"


def loaded():
    result = subprocess.run(
        ["busctl", "--user", "call", "org.kde.KWin", "/Scripting",
         "org.kde.kwin.Scripting", "isScriptLoaded", "s", "toolbox-spike-09"],
        check=True, capture_output=True, text=True, timeout=3,
    )
    return result.stdout.strip() == "b true"


def start():
    proc = subprocess.Popen(
        ["timeout", "30", str(BINARY), "--wait"], cwd=ROOT,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    line = proc.stdout.readline()  # Outer timeout bounds startup too.
    if not line:
        raise RuntimeError("worker did not become ready")
    return proc, json.loads(line)


worker = None
try:
    worker, ready = start()
    assert loaded()
    duplicate = subprocess.run(
        ["timeout", "3", str(BINARY), "--wait"], cwd=ROOT,
        capture_output=True, text=True, timeout=5,
    )
    still_loaded = loaded()
    print(json.dumps({"duplicate_process_exit": duplicate.returncode,
                      "duplicate_process_error": duplicate.stderr.strip(),
                      "original_still_loaded": still_loaded}))
    assert duplicate.returncode not in (0, 124) and still_loaded
    began = time.monotonic()
    os.kill(ready["pid"], signal.SIGKILL)
    while loaded() and time.monotonic() - began < 3:
        time.sleep(0.01)
    elapsed = (time.monotonic() - began) * 1000
    _, stderr = worker.communicate(timeout=5)
    remains = loaded()
    print(json.dumps({"sigkill_exit": worker.returncode,
                      "script_remaining": remains,
                      "cleanup_observed_ms": elapsed,
                      "guardian": stderr.strip()}))
    assert not remains
    worker = None
    # Test the timeout path independently, using timeout's default SIGTERM.
    timed = subprocess.run(
        ["timeout", "2", str(BINARY), "--wait"], cwd=ROOT,
        capture_output=True, text=True, timeout=6,
    )
    remains = loaded()
    print(json.dumps({"timeout_exit": timed.returncode,
                      "script_remaining": remains,
                      "guardian": timed.stderr.strip()}))
    assert timed.returncode == 124 and not remains
finally:
    if worker is not None:
        worker.kill()
        worker.communicate(timeout=5)
    subprocess.run(
        ["busctl", "--user", "call", "org.kde.KWin", "/Scripting",
         "org.kde.kwin.Scripting", "unloadScript", "s", "toolbox-spike-09"],
        capture_output=True, timeout=3, check=False,
    )
