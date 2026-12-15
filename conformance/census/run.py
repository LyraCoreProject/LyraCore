"""Resume recording, replay verified quest transactions, or start a nightly run."""
import argparse
import hashlib
import fcntl
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
import os
import re
import shutil
import subprocess
import sys
import time
import tomllib

from generate import D, HERE, db
from replay import BIN, CORE
from report import digest, read, reference, report
from capacity import invoke, lock, resources
from bulk import combine, prepare_adapter


def isolate(name):
    # An interrupted Reference Server can retain aggressive spawns at the previous login.
    path = D / "cases" / f"{name}.toml"
    if (D / "traces" / f"{name}.json").exists():
        return
    with (D / "locations.tsv").open("a+") as registry:
        fcntl.flock(registry, fcntl.LOCK_EX)
        registry.seek(0)
        slots = dict(line.split() for line in registry)
        if name not in slots:
            slots[name] = len(slots) + 4
            registry.write(f"{name}\t{slots[name]}\n")
        slot = int(slots[name])
    if slot >= 900:
        raise ValueError("No unused quest fixture locations")
    x, y = 16000 - 300 * (slot % 30), 16500 - 300 * (slot // 30)
    text = path.read_text()
    moved, count = re.subn(r"at = \{ map = 1, x = [\d.]+, y = [\d.]+, z = 500.0,",
                           f"at = {{ map = 1, x = {x}.0, y = {y}.0, z = 500.0,", text)
    if count != 1:
        raise ValueError(f"Missing quest player position in {name}")
    if moved != text:
        path.write_text(moved)


def group_cases(todo, size):
    groups = {}
    for name in todo:
        if not name.endswith("_delivery"):
            yield name
            continue
        data = tomllib.loads((D / "cases" / f"{name}.toml").read_text())
        player = data["fixtures"][0]
        group = player["race"], (player["level"] - 1) // 5
        entry = int(name.split("_")[2])
        exclusive = db.execute("SELECT ExclusiveGroup FROM quest_template WHERE entry=? AND patch<=10 ORDER BY patch DESC LIMIT 1", (entry,)).fetchone()
        if exclusive and exclusive[0] > 0:
            yield name
            continue
        groups.setdefault(group, []).append(entry)
    for group in groups.values():
        for i in range(0, len(group), size):
            members = group[i:i+size]
            if len(members) == 1:
                yield f"census_quest_{members[0]}_delivery"
            else:
                yield combine(members)


def rejected_cases(batch, messages):
    rejected = {name for name in batch if f"FAIL scenarios/{name}.toml" in messages}
    # Single-case record-checked omits the per-scenario summary on rejection.
    if len(batch) == 1 and ("Reference Server observations do not satisfy the scenario" in messages
                            or "repeat differs under scenario Equivalence Rules" in messages
                            or "Error: fixture spawn did not appear" in messages):
        rejected.add(batch[0])
    return rejected


def split_chain(name, messages):
    members = [int(q) for q in name.split("_")[2:]]
    rejected = {int(q) for q in re.findall(r'"checkpoint": "q(\d+)_', messages)}
    survivors = [q for q in members if q not in rejected]
    if len(survivors) == len(members):
        middle = len(members) // 2
        groups = [members[:middle], members[middle:]]
    else:
        groups = [survivors]
        for q in rejected.intersection(members):
            case = D / "cases" / f"census_quest_{q}_delivery.toml"
            (D / "recordings" / f"{case.stem}.{digest(case)}").write_text(name)
    return [combine(g) if len(g) > 1 else f"census_quest_{g[0]}_delivery" for g in groups if g]


def record(count, lanes, size, family):
    with lock("record"):
        log = D / "recordings"
        log.mkdir(exist_ok=True)
        prepare_adapter()
        seen = set()
        for f in (D / "traces").glob("census_chain_*.json"):
            entries = reference(f.stem)[-1]
            if entries:
                seen.update(entries.split(","))
        ids = ["census_quest_2158_choice_0", "census_quest_2158_choice_1"]
        ids.extend(r["id"] for r in read("delivery.tsv") if r["members"] not in seen)
        if family == "collection":
            ids = [r["id"] for r in read("collection.tsv")]
        todo = []
        for name in ids:
            if (D / "exchange/pack" / f"{name}.toml").exists():
                continue
            if name in os.getenv("CENSUS_IN_FLIGHT", "").split():
                continue
            isolate(name)
            tag = digest(D / "cases" / f"{name}.toml")
            if (D / "traces" / f"{name}.json").exists():
                reference(name)
            elif not (log / f"{name}.{tag}").exists():
                todo.append(name)

        def worker(batch):
            retry = []
            for name in batch:
                isolate(name)
                shutil.copy2(D / "cases" / f"{name}.toml", D / "wire/scenarios")
            path = log / f"{time.time_ns()}.log"
            while True:
                rc = invoke([BIN / "argus-record", D / "wire", D / "traces", *batch], path)
                if rc != 75:
                    break
                batch = [n for n in batch if not (D / "traces" / f"{n}.json").exists()]
                if not batch:
                    return
                path = log / f"{time.time_ns()}.log"
            messages = path.read_text()
            rejected = rejected_cases(batch, messages)
            verified = 0
            for name in batch:
                if (D / "traces" / f"{name}.json").exists():
                    reference(name)
                    verified += 1
                elif name in rejected:
                    if name.startswith("census_chain_"):
                        retry.extend(split_chain(name, messages))
                    tag = digest(D / "cases" / f"{name}.toml")
                    (log / f"{name}.{tag}").write_text(path.name)
            print(path.name, verified, "verified of", len(batch), flush=True)
            if rc and not verified and not rejected:
                raise SystemExit("Argus transport failed. Check " + str(path))
            if retry:
                worker(retry)

        with ThreadPoolExecutor(max_workers=lanes) as pool:
            pending = list(group_cases(todo[:count], size))
            batches = [pending[i:i+8] for i in range(0, len(pending), 8)]
            list(pool.map(worker, batches))


def pinned_revision():
    pin = D / "replay.revision"
    if pin.exists() and time.time() - pin.stat().st_mtime < 3 * 3600:
        revision = pin.read_text().strip()
        if re.fullmatch(r"[0-9a-f]{40}", revision):
            return revision
    branch = "implementation/unified-gameplay"
    ref = f"refs/remotes/origin/{branch}"
    subprocess.run(["git", "fetch", "origin", f"+refs/heads/{branch}:{ref}"], cwd=CORE, check=True)
    revision = subprocess.check_output(["git", "rev-parse", ref], cwd=CORE, text=True).strip()
    pin.write_text(revision)
    return revision


def replay():
    with lock("replay"):
        revision = pinned_revision()
        subprocess.run(["git", "restore", "conformance/run", "module/tests/conformance/tier1.rs"], cwd=CORE, check=True)
        subprocess.run(["git", "switch", "--detach", revision], cwd=CORE, check=True)
        print("Pinned Core", revision, flush=True)
        recipe = hashlib.sha256(b"".join((HERE / f).read_bytes() for f in ("seed.py", "replay.py", "build.sh"))).hexdigest()[:10]
        run = D / "runs" / (datetime.now(timezone.utc).strftime("%Y%m%d") + "-" + revision[:12] + "-" + recipe)
        run.mkdir(exist_ok=True, parents=True)
        (run / "revision").write_text(revision)
        ids = []
        packed = set()
        for f in sorted((D / "traces").glob("census_*.json")):
            member = reference(f.stem)[-1]
            if not member or str(member) in packed:
                continue
            if f.stem.startswith("census_chain_"):
                packed.update(member.split(","))
            if not (run / f.name).exists():
                ids.append(f.stem)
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
    parser.add_argument("--family", choices=["delivery", "collection"], default="delivery")
    parser.add_argument("--count", type=int, default=8)
    parser.add_argument("--lanes", type=int, choices=range(1, 7), default=1)
    parser.add_argument("--pack", type=int, choices=range(1, 11), default=3)
    args = parser.parse_args()
    resources()
    os.environ.setdefault("ARGUS_TIER1_JOBS", "1")
    if args.action == "record":
        record(args.count, args.lanes, args.pack, args.family)
    else:
        replay()
