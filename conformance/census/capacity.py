"""Admit Argus work from current available RAM and shed it before the reserve."""
from contextlib import contextmanager
import fcntl
import os
from pathlib import Path
import re
import shutil
import subprocess
import time

D = Path.home() / ".cache/lyracore-scratch/census"


def resources():
    info = Path("/proc/meminfo").read_text().split("MemAvailable:")[1]
    if int(info.split()[0]) < 3 * 1024**2 or shutil.disk_usage("/home").free < 60 * 1024**3:
        raise SystemExit("STOP. Available RAM below 3 GiB or /home below 60 GiB free.")


def remote():
    return os.getenv("CENSUS_REMOTE") or (D / "remote-private").read_text().strip()


def preserve_verified(output, pid, names, destination):
    # The wrapper deletes its remote output on interruption. Copy only confirmed repeats.
    pattern = (r"repeat matches; Golden Trace written to /[^ ]+/argus-record/"
               rf"([0-9a-f]{{12}}/calls/[0-9T]+-{pid}-[0-9]+/out/(census_[a-z0-9_]+)\.json)$")
    for relative, name in re.findall(pattern, output, re.M):
        dest = Path(destination) / f"{name}.json"
        if name not in names or dest.exists():
            continue
        subprocess.run(["rsync", "-a", "-e", "ssh -o BatchMode=yes -o ConnectTimeout=4",
                        f"{remote()}:argus-record/{relative}", dest], capture_output=True, timeout=15)


def available():
    result = subprocess.run(
        ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=4", remote(),
         "grep MemAvailable /proc/meminfo"], capture_output=True, timeout=10, check=True)
    return int(result.stdout.split()[1]) // 1024


@contextmanager
def lock(lane):
    with (D / f"{lane}.lock").open("a") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def invoke(command, log, minimum=8192):
    # Stagger admission so two launchers cannot both spend the same free memory.
    replay = Path(command[0]).name != "argus-record"
    gate_path = "build-admit.lock" if replay else "admit.lock"
    with (D / gate_path).open("a+") as gate:
        while True:
            resources()
            fcntl.flock(gate, fcntl.LOCK_EX)
            gate.seek(0)
            if time.time() - float(gate.read() or 0) > (75 if replay else 35) and available() >= (6000 if replay else minimum):
                break
            fcntl.flock(gate, fcntl.LOCK_UN)
            time.sleep(10)
        gate.seek(0)
        gate.truncate()
        gate.write(str(time.time()))
        gate.flush()
    with log.open("w") as stream:
        if replay:
            return subprocess.run(command, stdout=stream, stderr=subprocess.STDOUT, cwd=D).returncode
        process = subprocess.Popen(command, stdout=stream, stderr=subprocess.STDOUT, cwd=D)
        try:
            while process.poll() is None:
                resources()
                memory = available()
                output = log.read_text()
                latest = output.splitlines()[-1:]
                queued = latest and ("waiting for one of" in latest[0] or
                                     "building vanilla-wire" in latest[0] or
                                     "waiting for recording memory" in latest[0])
                if memory < 5120 and not queued:
                    print("Argus reserve reached at", memory, "MiB", flush=True)
                    return 75
                preserve_verified(output, process.pid, command[3:], command[2])
                time.sleep(2)
        finally:
            if process.poll() is None:
                process.terminate()
            process.wait()
    return process.returncode
