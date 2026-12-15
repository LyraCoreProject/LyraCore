"""Rebuild the patch 10 ordinary frame and print the seeded draw in order."""
import csv
import hashlib
from pathlib import Path
import sqlite3
import sys

root = Path(__file__).resolve().parent
previous = root.parent / "baseline/solo100"


def ids(path):
    return set(map(int, path.read_text().split()))


def frame(path):
    db = sqlite3.connect(path.resolve().as_uri() + "?mode=ro&immutable=1", uri=True)
    ordinary = dict(db.execute("""
        SELECT q.entry, q.Title FROM quest_template q
        JOIN (SELECT entry, max(patch) patch FROM quest_template
              WHERE patch <= 10 GROUP BY entry) USING (entry, patch)
        WHERE q.Type NOT IN (1, 41, 62, 81) AND q.SuggestedPlayers <= 1
        ORDER BY q.entry
    """))
    old = ids(previous / "excluded.txt")
    first = ids(previous / "quests.txt")
    assert len(first) == 100 and len(old) == 208 and first.isdisjoint(old)
    assert set(ordinary) == ids(previous / "eligible.txt") | old
    ends = {r[0] for r in db.execute("""
        SELECT quest FROM creature_involvedrelation WHERE 10 BETWEEN patch_min AND patch_max
        UNION SELECT quest FROM gameobject_involvedrelation WHERE 10 BETWEEN patch_min AND patch_max
    """)}
    db.close()
    eligible = []
    with (root / "excluded.tsv").open("w") as stream:
        writer = csv.writer(stream, delimiter="\t", lineterminator="\n")
        writer.writerow(["quest", "deliberate", "solo100", "no_turn_in", "unused"])
        for entry, title in ordinary.items():
            flags = (entry in old, entry in first, entry not in ends, "<UNUSED>" in title.upper())
            if any(flags):
                writer.writerow([entry, *map(int, flags)])
            else:
                eligible.append(entry)
    (root / "eligible.txt").write_text("".join(f"{q}\n" for q in eligible))


if __name__ == "__main__":
    if len(sys.argv) == 2:
        frame(Path(sys.argv[1]))
    seed = bytes.fromhex((root / "seed.txt").read_text())
    eligible = ids(root / "eligible.txt")
    excluded = {int(r["quest"]) for r in csv.DictReader(
        (root / "excluded.tsv").read_text().splitlines(), delimiter="\t")}
    assert len(seed) == 32 and eligible.isdisjoint(excluded)
    assert eligible | excluded == ids(previous / "eligible.txt") | ids(previous / "excluded.txt")
    assert eligible.isdisjoint(ids(previous / "quests.txt") | ids(previous / "excluded.txt"))

    def rank(entry):
        return hashlib.sha256(seed + entry.to_bytes(4, "big")).digest(), entry

    for quest in sorted(eligible, key=rank)[:100]:
        print(quest)
