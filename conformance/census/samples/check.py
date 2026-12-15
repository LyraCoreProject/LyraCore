"""Offline integrity checks in addition to wire-client's schema validation."""
import csv
import hashlib
import tomllib

from draw import ROOT, draw


def verify(family):
    folder = ROOT / family
    order = draw(family)
    assert order == list(map(int, (folder / f"{family}.txt").read_text().split()))
    with (folder / "cases.tsv").open() as source:
        rows = list(csv.DictReader(source, delimiter="\t"))
    assert [int(r["entry"]) for r in rows] == order
    assert len(list((folder / "cases").glob("*.toml"))) == len(order) == 100
    for index, row in enumerate(rows, 1):
        entry = int(row["entry"])
        assert index == int(row["order"])
        name = f"census_{family[:-1]}_{index:03}_{entry}"
        assert row["scenario"] == name
        path = folder / "cases" / f"{name}.toml"
        case = tomllib.loads(path.read_text())
        assert case["schema_version"] == 3 and case["id"] == name
        fixtures = case["fixtures"]
        assert sum(f["verb"] == "character" for f in fixtures) == 1
        steps = {s["id"]: s for s in case["steps"]}
        if family == "creatures":
            assert any(f["verb"] == "creature" and f["entry"] == entry for f in fixtures)
            assert {"aggro", "death", "loot", "release"} <= steps.keys()
            assert steps["loot"]["send"]["opcode"] == "CMSG_LOOT"
            checks = steps["death"]["checkpoint"]["expect"]
            assert any(c["opcode"] == 815 for c in checks)
            assert any(c["opcode"] == 464 for c in checks) == (row["xp"] == "kill")
        else:
            assert any(s.startswith("refuse_") and steps[s]["checkpoint"]["expect"] for s in steps)
            action = steps["cast"]
            if row["source"] == "item":
                assert action["send"]["opcode"] == "CMSG_USE_ITEM"
                assert any(f["verb"] == "item" and f["entry"] == int(row["source_id"]) for f in fixtures)
            assert any(c["path"] == ["spell"] and c["value"]["value"] == entry
                       for c in action["checkpoint"]["expect"])
            observed = sum(step["checkpoint"]["window_ms"] for key, step in steps.items()
                           if key == "cast" or key.startswith("expiry_"))
            assert observed >= int(row["observation_ms"])
        print(hashlib.sha256(path.read_bytes()).hexdigest(), path.relative_to(ROOT), sep="  ")


if __name__ == "__main__":
    for family in ("spells", "creatures"):
        verify(family)
