"""Draw once into a new private directory. Never print the selected entries."""
import hashlib
import os
import secrets
import sys
from pathlib import Path


def rank(entries, seed):
    if len(seed) != 32:
        raise ValueError("expected 256-bit seed")
    return sorted(entries, key=lambda i: (hashlib.sha256(seed + i.to_bytes(4, "big")).digest(), i))[:100]


def population(previous, family):
    source = previous / family
    eligible = list(map(int, (source / "eligible.txt").read_text().split()))
    used = set(map(int, (source / f"{family}.txt").read_text().split()))
    if len(used) != 100 or eligible != sorted(set(eligible)) or not used.issubset(eligible):
        raise ValueError("invalid frozen frame")
    return [n for n in eligible if n not in used]


def run(root, previous, verify):
    if not verify:
        root.mkdir(mode=0o700)
    for family in ("spells", "creatures"):
        entries = population(previous, family)
        if len(entries) < 100:
            raise ValueError("insufficient population")
        dest = root / family
        if not verify:
            dest.mkdir()
            with (dest / "seed.txt").open("x") as stream:
                stream.write(secrets.token_hex(32) + "\n")
        seed = bytes.fromhex((dest / "seed.txt").read_text())
        chosen = rank(entries, seed)
        for name, ids in (("eligible", entries), (family, chosen)):
            expected = "".join(f"{i}\n" for i in ids)
            path = dest / f"{name}.txt"
            if not verify:
                with path.open("x") as stream:
                    stream.write(expected)
            if path.read_text() != expected:
                raise ValueError("selection mismatch")
        print(family, len(entries), "eligible,", len(chosen), "selected")


if __name__ == "__main__":
    os.umask(0o077)
    if len(sys.argv) != 3 or sys.argv[1] not in ("create", "verify"):
        raise SystemExit("usage: draw.py {create,verify} PRIVATE_DIRECTORY")
    run(Path(sys.argv[2]), Path(__file__).resolve().parent.parent / "samples", sys.argv[1] == "verify")
