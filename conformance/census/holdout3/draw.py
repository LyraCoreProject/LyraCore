"""Reproduce the third quest sample from the frozen second frame."""
import hashlib
from pathlib import Path

root = Path(__file__).parent
prior = root.parent / "fresh100"


def entries(file):
    return set(map(int, file.read_text().split()))


second = entries(prior / "quests.txt")
frame = entries(prior / "eligible.txt") - second
assert len(frame) == 2732
assert not frame & entries(root.parent / "baseline/solo100/quests.txt")
(root / "eligible.txt").write_text("".join(f"{n}\n" for n in sorted(frame)))
rows = (prior / "excluded.tsv").read_text().splitlines()
rows = [s + "\t0" for s in rows[1:]] + [f"{n}\t0\t0\t0\t0\t1" for n in second]
rows.sort(key=lambda row: int(row.split()[0]))
(root / "excluded.tsv").write_text("quest\tdeliberate\tsolo100\tno_turn_in\tunused\tsecond\n" + "\n".join(rows) + "\n")
seed = bytes.fromhex((root / "seed.txt").read_text())
assert len(seed) == 32


def rank(n):
    return hashlib.sha256(seed + n.to_bytes(4, "big")).digest(), n


(root / "quests.txt").write_text("".join(f"{n}\n" for n in sorted(frame, key=rank)[:100]))
