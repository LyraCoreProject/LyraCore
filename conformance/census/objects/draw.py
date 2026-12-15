"""Rank distinct patch 10 entries, conditioning on every requested recipe."""
import csv
import hashlib
from itertools import count
from pathlib import Path

ROOT = Path(__file__).resolve().parent
CORE = "982657f51b653dde65bbcadd2e6c515fc645ffd7"


def draw(rows, seed):
    recipes = set(rows.values())
    for attempt in count():
        prefix = seed + attempt.to_bytes(4, "big")

        def rank(entry):
            return hashlib.sha256(prefix + entry.to_bytes(4, "big")).digest()

        sample = sorted(rows, key=rank)[:100]
        if {rows[entry] for entry in sample} == recipes:
            return attempt, sample


if __name__ == "__main__":
    with (ROOT / "eligible.tsv").open() as file:
        entries = {int(r["entry"]): r["recipe"] for r in csv.DictReader(file, delimiter="\t")}
    index, selected = draw(entries, bytes.fromhex((ROOT / "seed.txt").read_text()))
    print("rank\tentry\trecipe\tattempt\tcore")
    for rank, entry in enumerate(selected, 1):
        print(rank, entry, entries[entry], index, CORE, sep="\t")
