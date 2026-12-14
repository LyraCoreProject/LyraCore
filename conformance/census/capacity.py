"""Admit Argus work from current available RAM and shed it before the reserve."""
from contextlib import contextmanager
import fcntl
import os
from pathlib import Path
import shutil
import subprocess
import time

D = Path.home() / ".cache/lyracore-scratch/census"


def resources():
    info = Path("/proc/meminfo").read_text().split("MemAvailable:")[1]
    if int(info.split()[0]) < 3 * 1024**2 or shutil.disk_usage("/home").free < 60 * 1024**3:
        raise SystemExit("STOP. Available RAM below 3 GiB or /home below 60 GiB free.")


def available():
    result = subprocess.run(
        ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=4", os.getenv("CENSUS_REMOTE") or (D / "remote-private").read_text().strip(),
         "grep MemAvailable /proc/meminfo"], capture_output=True, timeout=10, check=True)
    return int(result.stdout.split()[1]) // 1024


@contextmanager
def lock(lane):
    with (D / f"{lane}.lock").open("a") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def invoke(command, log, minimum=8192):
    # Stagger admission so two launchers cannot both spend the same free memory.
    with (D / "admit.lock").open("a+") as gate:
        while True:
            resources()
            fcntl.flock(gate, fcntl.LOCK_EX)
            gate.seek(0)
            if time.time() - float(gate.read() or 0) > 75 and available() >= minimum:
                break
            fcntl.flock(gate, fcntl.LOCK_UN)
            time.sleep(10)
        gate.seek(0)
        gate.truncate()
        gate.write(str(time.time()))
        gate.flush()
    with log.open("w") as stream:
        process = subprocess.Popen(command, stdout=stream, stderr=subprocess.STDOUT, cwd=D)
        try:
            while process.poll() is None:
                resources()
                memory = available()
                latest = log.read_text().splitlines()[-1:]
                queued = latest and "waiting for one of" in latest[0]
                if memory < 5120 and not queued:
                    print("Argus reserve reached at", memory, "MiB", flush=True)
                    return 75
                time.sleep(2)
        finally:
            if process.poll() is None:
                process.terminate()
            process.wait()
    return process.returncode
