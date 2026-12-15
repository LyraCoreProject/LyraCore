"""Count opening differences per disclosed draw before considering an action-only gate."""
import argparse
import collections
import csv
import json
from pathlib import Path


def classify(change):
    name, *values = change
    if name == "skill":
        _, ref, core = values
        if ref and core and ref[0] != core[0] and ref[1:] == core[1:]:
            return f"skill step {ref[0]} to {core[0]}"
        return "skill membership" if not ref or not core else "skill value or bonus"
    if name == "inventory":
        _, ref, core = values
        if ref and core and ref[0] == core[0]:
            return "inventory stack or charges"
        return "inventory slot contents"
    if name == "field":
        return f"player field {values[0]}"
    if name == "target":
        return "target fields" if values[1] else "target binding"
    return name


def review(folder, output, expected):
    cases = collections.defaultdict(set)
    files = sorted(folder.glob("census_*.gate"))
    if len(files) != expected or not files:
        raise ValueError(f"expected {expected} opening reports, got {len(files)}")
    seen = set()
    for path in files:
        prefix, population, number, _ = path.stem.split("_")
        draw = int(number)
        if prefix != "census" or population not in ("spell", "creature") or draw in seen:
            raise ValueError("use one disclosed population with unique draws")
        seen.add(draw)
        for change in json.loads(path.read_bytes()):
            cases[classify(change)].add(draw)
    with output.open("w") as stream:
        writer = csv.writer(stream, delimiter="\t", lineterminator="\n")
        writer.writerow(["opening check", "count", "draws"])
        for check, draws in sorted(cases.items(), key=lambda pair: (-len(pair[1]), pair[0])):
            writer.writerow([check, len(draws), ",".join(map(str, sorted(draws)))])
    return any(len(draws) > 20 for draws in cases.values())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("expected", type=int)
    args = parser.parse_args()
    if review(args.folder, args.output, args.expected):
        raise SystemExit("hold for investigation of widespread opening differences")
