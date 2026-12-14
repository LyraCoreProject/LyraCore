"""Import only assigned census recordings with the same runtime hashes as Argus."""
import hashlib
import json
import re
import subprocess

from generate import D, HERE
from report import digest, transaction


def receive():
    exchange = D / "exchange"
    branch = "results/cachyos"
    subprocess.run(["git", "fetch", "origin", branch], cwd=exchange, check=True)
    commit = subprocess.check_output(["git", "rev-parse", "FETCH_HEAD"], cwd=exchange, text=True).strip()

    def read(path):
        return subprocess.check_output(["git", "show", f"{commit}:{path}"], cwd=exchange)

    if read("reference.sha256") != (HERE / "reference.sha256").read_bytes():
        raise ValueError("Recorder executable or World DB differs from Argus")
    hashes = {}
    for line in read("traces.sha256").decode().splitlines():
        checksum, path = line.split()
        if hashes.setdefault(path, checksum) != checksum:
            raise ValueError(f"Conflicting checksums for {path}")
    pins = json.loads((D / "wire/adapters/vmangos/pins.json").read_text())
    added = 0
    for path, checksum in hashes.items():
        match = re.fullmatch(r"traces/(census_quest_([0-9]+)_collection)\.json", path)
        if not match:
            continue
        name, entry = match.groups()
        case = f"pack/{name}.toml"
        assigned = digest(exchange / case)
        if assigned != hashes[case] or digest(D / "cases" / f"{name}.toml") != assigned:
            raise ValueError(f"Scenario changed for {name}")
        dest = D / path
        if dest.exists():
            if digest(dest) != checksum:
                raise ValueError(f"Conflicting trace for {name}")
            continue
        raw = read(path)
        trace = json.loads(raw)
        header = trace["header"]
        origin = header["origin"]
        if (hashlib.sha256(raw).hexdigest() != checksum or header["scenario_sha256"] != assigned
                or header["scenario"] != name or origin["kind"] != "golden"
                or any(origin["provenance"][k] != pins[k] for k in ("source_commit", "database_commit", "binary_sha256"))
                or not transaction(trace["packets"], int(entry))):
            raise ValueError(f"Invalid census recording for {name}")
        pending = dest.with_suffix(".pending")
        pending.write_bytes(raw)
        pending.replace(dest)
        added += 1
    print(f"Imported {added} transactions from {commit}")


if __name__ == "__main__":
    receive()
