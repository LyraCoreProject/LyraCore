"""Reconstruct the exact recording TOMLs. Never overwrite an existing file."""
import argparse
import csv
import hashlib
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent


def unpack(destination):
    recipes = json.loads((HERE / "recipes.json").read_bytes())
    destination.mkdir(parents=True, exist_ok=True)
    for sample in ("spells", "creatures"):
        with (HERE / f"{sample}.tsv").open() as table:
            for row in csv.DictReader(table, delimiter="\t"):
                key = row["scenario"]
                if not key.isidentifier():
                    raise ValueError(key)
                data = "".join(recipes["lines"][i] for i in recipes["recipes"][key]).encode()
                if hashlib.sha256(data).hexdigest() != row["recipe"]:
                    raise ValueError(f"recipe hash mismatch for {key}")
                with (destination / f"{key}.toml").open("xb") as out:
                    out.write(data)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    unpack(parser.parse_args().destination)
