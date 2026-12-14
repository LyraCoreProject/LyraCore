"""Resume recording, replay verified quest transactions, or start a nightly run."""
import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import fcntl
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

from generate import D, HERE
from replay import BIN, CORE
from report import digest, read, reference, report


def resources():
    info = Path("/proc/meminfo").read_text().split("MemAvailable:")[1]
    if int(info.split()[0]) < 3 * 1024**2 or shutil.disk_usage("/home").free < 60 * 1024**3:
        raise SystemExit("STOP. Available RAM below 3 GiB or /home below 60 GiB free.")


@contextmanager
def lock(lane):
    with (D / f"{lane}.lock").open("a") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def invoke(command, log):
    resources()
    with log.open("w") as stream:
        process = subprocess.Popen(command, stdout=stream, stderr=subprocess.STDOUT, cwd=D)
        try:
            while process.poll() is None:
                resources()
                time.sleep(5)
        finally:
            if process.poll() is None:
                process.terminate()
            process.wait()
    return process.returncode


def record(count):
    with lock("record"):
        log = D / "recordings"
        log.mkdir(exist_ok=True)
        ids = ["census_quest_2158_choice_0", "census_quest_2158_choice_1"]
        ids.extend(r["id"] for r in read("delivery.tsv"))
        todo = []
        for name in ids:
            if name in os.getenv("CENSUS_IN_FLIGHT", "").split():
                continue
            tag = digest(D / "cases" / f"{name}.toml")
            if (D / "traces" / f"{name}.json").exists():
                reference(name)
            elif not (log / f"{name}.{tag}").exists():
                todo.append(name)
        for start in range(0, min(len(todo), count), 8):
            batch = todo[start:min(start + 8, count)]
            for name in batch:
                shutil.copy2(D / "cases" / f"{name}.toml", D / "wire/scenarios")
            path = log / f"{time.time_ns()}.log"
            rc = invoke([BIN / "argus-record", D / "wire", D / "traces", *batch], path)
            messages = path.read_text()
            verified = 0
            for name in batch:
                if (D / "traces" / f"{name}.json").exists():
                    reference(name)
                    verified += 1
                elif f"FAIL scenarios/{name}.toml" in messages:
                    tag = digest(D / "cases" / f"{name}.toml")
                    (log / f"{name}.{tag}").write_text(path.name)
            print(path.name, verified, "verified of", len(batch), flush=True)
            if rc and not verified and "FAIL scenarios/" not in messages:
                raise SystemExit("Argus transport failed. Check " + str(path))


def replay(nightly):
    with lock("replay"):
        if nightly:
            subprocess.run(["git", "fetch", "origin", "implementation/unified-gameplay"], cwd=CORE, check=True)
            subprocess.run(["git", "restore", "conformance/run", "module/tests/conformance/tier1.rs"], cwd=CORE, check=True)
            subprocess.run(["git", "switch", "--detach", "origin/implementation/unified-gameplay"], cwd=CORE, check=True)
        revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=CORE, text=True).strip()
        run = D / "runs" / (datetime.now(timezone.utc).strftime("%Y%m%d") + "-" + revision[:12])
        run.mkdir(exist_ok=True, parents=True)
        (run / "revision").write_text(revision)
        ids = [f.stem for f in sorted((D / "traces").glob("census_quest_*.json"))
               if reference(f.stem)[-1] and not (run / f.name).exists()]
        for start in range(0, len(ids), 24):
            batch = ids[start:start+24]
            log = run / f"replay-{time.time_ns()}.log"
            rc = invoke([sys.executable, HERE / "replay.py", run, *batch], log)
            report(run)
            if rc and not any((run / f"{name}.json").exists() for name in batch):
                raise SystemExit("No completed comparisons. Check " + str(log))
        report(run)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["record", "replay", "nightly"])
    parser.add_argument("--count", type=int, default=8)
    args = parser.parse_args()
    resources()
    if args.action == "record":
        record(args.count)
    else:
        replay(args.action == "nightly")
