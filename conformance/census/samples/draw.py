"""Reproduce an ordered draw from a frozen frame without a world database."""
import hashlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def draw(family):
    folder = ROOT / family
    seed = bytes.fromhex((folder / "seed.txt").read_text())
    eligible, excluded = [
        list(map(int, (folder / name).read_text().split()))
        for name in ("eligible.txt", "excluded.txt")
    ]
    assert len(seed) == 32 and len(eligible) >= 100
    assert eligible == sorted(set(eligible)) and set(eligible).isdisjoint(excluded)

    def rank(entry):
        return hashlib.sha256(seed + entry.to_bytes(4, "big")).digest(), entry

    return sorted(eligible, key=rank)[:100]


if __name__ == "__main__":
    import sys
    print(*draw(sys.argv[1]), sep="\n")
