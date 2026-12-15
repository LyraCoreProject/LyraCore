"""Reproduce the ordered sample from the frozen frame and seed."""
import hashlib
from pathlib import Path

root = Path(__file__).resolve().parent
seed = bytes.fromhex((root / "seed.txt").read_text())
eligible = set(map(int, (root / "eligible.txt").read_text().split()))
excluded = set(map(int, (root / "excluded.txt").read_text().split()))
assert len(eligible) == 3078 and len(excluded) == 208 and eligible.isdisjoint(excluded)


def rank(quest):
    return hashlib.sha256(seed + quest.to_bytes(4, "big")).digest(), quest


for quest in sorted(eligible, key=rank)[:100]:
    print(quest)
