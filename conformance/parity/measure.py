from collections import Counter, defaultdict
import csv
from functools import cache
import hashlib
import json
import re
from statistics import mean
import tomllib

from common import HERE, ROOT, VM, DB, FIELDS, review


@cache
def lines(path):
    return path.read_text(errors="replace").splitlines()


def check_locations(base, value):
    for ref in value.replace(",", " ").split():
        name, _, numbers = ref.partition(":")
        path = base / name
        if not path.is_file():
            raise ValueError(ref)
        if numbers and not all(0 < int(n) <= len(lines(path)) for n in numbers.split("-")):
            raise ValueError(ref)


def read():
    ledger = {}
    for path in (ROOT / "conformance/features").rglob("*.toml"):
        entry = tomllib.loads(path.read_text())
        ledger[entry["id"]] = len(entry.get("known_gaps", []))
    result = {}
    for family in ("database", "rules", "packets", "scripts"):
        with (HERE / f"{family}.tsv").open() as source:
            rows = csv.DictReader(source, delimiter="\t")
            assert rows.fieldnames == FIELDS
            for row in rows:
                key = row["universe"], row["member"]
                assert key not in result and all(key) and row["rationale"], key
                assert row["status"] in {"implemented", "partial", "missing", "excluded"}
                assert not row["ledger"] or row["ledger"] in ledger, key
                row["weight"] = int(row["weight"])
                assert row["weight"] > 0
                check_locations(VM, row["vmangos"])
                check_locations(ROOT, row["lyra"])
                result[key] = row
    print(len(ledger), "Behaviors,", sum(ledger.values()), "known gaps")
    return result


def implementation_matches():
    keys = {("world_rule", "Random item property"), ("world_rule", "Threat switch thresholds")}
    for member, row in review("options").items():
        if row["status"] == "implemented" and not row["ledger"]:
            keys.add(("world_option", member))
    for member, row in review("replies").items():
        if row["decision"] == "implemented":
            keys.add(("server_replies", member))
    for member, row in review("database").items():
        if row["decision"] == "implemented":
            keys.add(("world_table", member))
    return keys


def measure(rows):
    with (HERE / "before.tsv").open() as source:
        before = {r["universe"]: (int(r["mapped_weight"]), int(r["weight"]))
                  for r in csv.DictReader(source, delimiter="\t")}
    evidence = implementation_matches()
    for key in evidence:
        assert rows[key]["status"] == "implemented" and not rows[key]["ledger"], key
    counts = defaultdict(Counter)
    unresolved = []
    for (name, member), row in rows.items():
        c = counts[name]
        state = row["status"]
        if state == "excluded":
            c["excluded"] += 1
            continue
        w = row["weight"]
        c["members"] += 1
        c["weight"] += w
        c[state] += w
        parent = ("world_table", member.partition(".")[0])
        if row["ledger"]:
            c["ledger"] += w
        elif (name, member) in evidence or (name == "world_column" and parent in evidence):
            assert state == "implemented", member
            c["evidence"] += w
        else:
            unresolved.append((name, member))
    assert before.keys() == counts.keys()
    scores = []
    print("| Universe | Before | Now | Mapped weight | Excluded | Strict | With partial |")
    print("|---|---:|---:|---:|---:|---:|---:|")
    for name, c in sorted(counts.items()):
        old, total = before[name]
        previous = f"{old / total:.2%}" if total else "n/a"
        weight = c["weight"]
        if not weight:
            print(f"| {name} | {previous} | n/a | 0/0 | {c['excluded']} | n/a | n/a |")
            continue
        mapped = c["ledger"] + c["evidence"]
        strict = c["implemented"] / weight
        partial = (c["implemented"] + c["partial"]) / weight
        scores.append((mapped / weight, strict, partial))
        print(f"| {name} | {previous} | {mapped / weight:.2%} | {mapped}/{weight} | "
              f"{c['excluded']} | {strict:.2%} | {partial:.2%} |")
    print(len(scores), "scored. Mapped, strict, with partial", *(f"{mean(s):.2%}" for s in zip(*scores)))
    print(sum(counts.values(), Counter()))
    print("Unmapped", unresolved)


def member_decisions(inventory, proposals):
    decisions = {}
    used = set()
    with (HERE / "members.tsv").open() as source:
        for row in csv.DictReader(source, delimiter="\t"):
            key = row["universe"], row["member"]
            assert key in inventory and key not in decisions, key
            state = row["disposition"]
            assert state in {"implemented", "existing", "proposed", "excluded"}
            decisions[key] = state
            assert row["evidence"] and bool(row["gaps"]) == (state == "proposed"), key
            citations(row["evidence"])
            if state == "proposed":
                for number in map(int, row["gaps"].split(",")):
                    assert 1 <= number <= len(proposals)
                    proposal = proposals[number - 1]
                    member = key[1].split()[-1].split(".")[-1]
                    assert member in proposal["evidence"] + proposal["description"], key
                    used.add(number)
    assert used == set(range(1, len(proposals) + 1))
    return decisions


def member_scores(inventory, proposals):
    decisions = member_decisions(inventory, proposals)
    counts = defaultdict(Counter)
    unmatched = []
    evidence = implementation_matches()
    for key, row in inventory.items():
        universe = key[0]
        if row["status"] == "excluded":
            continue
        decision = decisions.get(key)
        if universe.startswith("cpp_") or universe in {"script_command", "eventai_target", "spell_list_script"}:
            assert decision, key
        if decision == "excluded":
            continue
        weight = row["weight"]
        tally = counts[universe]
        tally["total"] += weight
        parent = ("world_table", key[1].partition(".")[0])
        mapped = bool(row["ledger"]) or key in evidence or (universe == "world_column" and parent in evidence)
        if mapped:
            tally["family"] += weight
        if not decision:
            if universe == "world_column":
                mapped = row["status"] == "implemented"
            if not mapped:
                unmatched.append(key)
                continue
        if decision != "proposed":
            tally["member"] += weight
        tally["reviewed"] += weight
    print("| Universe | With families | Individual now | If accepted | Individual weight now |")
    print("|---|---:|---:|---:|---:|")
    for name, c in sorted(counts.items()):
        total = c["total"]
        print(f"| {name} | {c['family']/total:.2%} | {c['member']/total:.2%} | "
              f"{c['reviewed']/total:.2%} | {c['member']}/{total} |")
    print("Mean", *(f"{mean(c[k]/c['total'] for c in counts.values()):.2%}"
                    for k in ("family", "member", "reviewed")))
    print("Member review", Counter(decisions.values()))
    print("Still unmapped after proposals", len(unmatched), unmatched)


def citations(evidence):
    for path, ranges in re.findall(r"([\w./-]+\.(?:cpp|h|rs|in|toml)):([\d,-]+)", evidence):
        for part in ranges.rstrip(",").split(","):
            check_locations(VM if path.startswith("src/") else ROOT, f"{path}:{part}")


def check_proposals(filename):
    proposals = tomllib.loads((HERE / filename).read_text())["gap"]
    seen = set()
    additions = defaultdict(list)
    for item in proposals:
        assert item.keys() == {"file", "description", "path", "symbol", "evidence"}
        path = ROOT / item["file"]
        assert path.is_relative_to(ROOT / "conformance/features")
        description = item["description"]
        assert description not in seen
        seen.add(description)
        text = (ROOT / item["path"]).read_text()
        assert all(part in text for part in item["symbol"].split("::"))
        assert item["evidence"].startswith("vmangos d9173eca ")
        citations(item["evidence"])
        additions[path].append({k: v for k, v in item.items() if k != "file"})
    for path, gaps in additions.items():
        original = path.read_text()
        entry = tomllib.loads(original)
        assert "requests" in entry and entry["id"] == path.stem
        assert not seen.intersection(g["description"] for g in entry.get("known_gaps", []))
        blocks = ["\n[[known_gaps]]\n" + "\n".join(f"{k} = {json.dumps(v)}" for k, v in gap.items())
                  for gap in gaps]
        appended = tomllib.loads(original + "\n".join(blocks))
        assert appended["known_gaps"] == entry.get("known_gaps", []) + gaps
    print(len(proposals), filename, "proposals checked in memory")
    return proposals


if __name__ == "__main__":
    inventory = read()
    measure(inventory)
    check_proposals("proposed-ledger.toml")
    member_scores(inventory, check_proposals("member-gaps.toml"))
    tree = hashlib.sha256()
    for path in sorted((VM / "src").rglob("*")):
        if path.is_file():
            tree.update(path.relative_to(VM).as_posix().encode() + b"\0")
            tree.update(hashlib.sha256(path.read_bytes()).digest())
    print("src", tree.hexdigest())
    with DB.open("rb") as source:
        print("sqlite", hashlib.file_digest(source, "sha256").hexdigest())
