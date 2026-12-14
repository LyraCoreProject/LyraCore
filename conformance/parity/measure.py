from collections import Counter, defaultdict
import csv
from functools import cache
import hashlib
import json
from math import ceil
from pathlib import Path
import re
from statistics import mean
import tomllib

from common import HERE, ROOT, VM, DB, FIELDS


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
                result[key] = dict(row, file=family + ".tsv")
    print(len(ledger), "Behaviors,", sum(ledger.values()), "known gaps")
    return result


def measure(rows):
    counts = defaultdict(Counter)
    for row in rows.values():
        c = counts[row["universe"]]
        state = row["status"]
        c[state] += 1
        if state != "excluded":
            c["weight"] += row["weight"]
            c["unmapped"] += not row["ledger"]
            c["mapped_weight"] += row["weight"] if row["ledger"] else 0
            c[state + "_weight"] += row["weight"]
    print("| Universe | Implemented | Partial | Missing | Excluded | Unmapped | Weight | Strict | With partial | To 95% |")
    print("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
    scores = []
    for name, c in sorted(counts.items()):
        weight = c["weight"]
        prefix = [name, *(c[k] for k in ("implemented", "partial", "missing", "excluded", "unmapped", "weight"))]
        tail = ["n/a"] * 3
        if weight:
            done = c["implemented_weight"]
            score = done / weight, (done + c["partial_weight"]) / weight, c["mapped_weight"] / weight
            scores.append(score)
            tail = [f"{score[0]:.2%}", f"{score[1]:.2%}", max(0, ceil(weight * 95 / 100) - done)]
        print("| " + " | ".join(map(str, prefix + tail)) + " |")
    print("Scored", len(scores), "strict, with partial, mapped", *(f"{mean(s):.2%}" for s in zip(*scores)))
    print(len(rows), "members", sum(counts.values(), Counter()))


SCOPES = {
    "world_table": ("source_inputs", "The importer preserves the World Source fields used by each named loader."),
    "server_replies": ("reply_delivery", "The same action delivers the expected reply to the same recipients in order."),
    "world_option": ("realm_options", "Each supported Realm setting controls the same gameplay outcome at its default and boundaries."),
    "chat_command": ("chat_command_access", "A chat command checks authority, chooses its target and reports the result to the caller."),
}


def group(row):
    u, name = row["universe"], row["member"]
    if u in ("world_table", "world_column"):
        return "world_table", name.split(".")[0], row["status"]
    if u == "server_replies":
        return u, row["lyra"].split(":")[0], row["status"]
    if u == "world_option":
        return u, ".".join(name.split(".")[:2 if name.startswith("Anticheat.") else 1]), row["status"]
    if u == "chat_command":
        return u, name.split()[0], row["status"]
    if u == "world_rule":
        return u, name, row["status"]
    raise ValueError(row)


def describe(category, key, state, members, row):
    names = ", ".join(n for _, n in members)
    if category == "world_table":
        columns = ", ".join(n.partition(".")[2] for u, n in members if u == "world_column")
        return f"{row['rationale']} Check {key} fields {columns} against the Reference Server."
    if category == "server_replies":
        finding = "A producer exists" if state == "implemented" else "The scan found no producer"
        return f"{finding} for {names}. Check the trigger, recipients, field values and order."
    if category == "world_option":
        return f"{names}. {row['rationale']} Check the default and a changed value."
    if category == "chat_command":
        finding = "No chat route found" if state == "missing" else "Only a related GM operation found"
        return f"{finding} for {names}. Check authority, targets and resulting state."
    return f"{key}. {row['rationale']} Record the boundary cases in a scenario."


def proposals(rows):
    groups = defaultdict(list)
    for member, row in rows.items():
        if row["status"] != "excluded" and not row["ledger"]:
            groups[group(row)].append(member)
    output = ["schema_version = 1"]
    behaviors = set()
    for (category, key, state), members in sorted(groups.items()):
        first = rows[members[0]]
        if category == "world_rule":
            behavior = key.lower().replace(" ", "_")
            scope = RULE_SCOPES[key]
        else:
            behavior, scope = SCOPES[category]
        if behavior not in behaviors:
            behaviors.add(behavior)
            output.extend(["", "[[behaviors]]", f'id = "{behavior}"', f'system = "{category}"',
                           "scope = " + json.dumps(scope)])
        ref = first["lyra"].split()[0].rstrip(",")
        path, number = ref.split(":")
        code = "\n".join(lines(ROOT / path)[:int(number.split("-")[0])])
        symbols = re.findall(r"^\s*(?:pub(?:\(crate\)|\(super\))? )?(?:async )?(?:fn|struct|enum|impl) (\w+)", code, re.M)
        note = describe(category, key, state, members, first)
        gap = dict(description=note, path=path, symbol=symbols[-1] if symbols else Path(path).stem,
                   evidence=f"{first['vmangos']} and {ref}. See conformance/parity/{first['file']} for each member.",
                   members=[f"{u}/{n}" for u, n in members])
        output.extend(["", "[[behaviors.known_gaps]]", *(f"{k} = {json.dumps(v)}" for k, v in gap.items())])
    content = "\n".join(output) + "\n"
    parsed = tomllib.loads(content)["behaviors"]
    claims = Counter(m for b in parsed for g in b["known_gaps"] for m in g["members"])
    expected = Counter(f"{u}/{n}" for (u, n), row in rows.items() if row["status"] != "excluded" and not row["ledger"])
    assert claims == expected and len(behaviors) == len(parsed)
    print(len(parsed), "proposed Behaviors,", len(groups), "gaps,", len(claims), "members")
    (HERE / "proposed-ledger.toml").write_text(content)


RULE_SCOPES = {
    "Instance wipe counts": "An Instance records each wipe against the creature and map.",
    "Movement speed checks": "Movement admission applies the selected speed policy to a Character.",
    "Path construction": "A creature routes around obstacles and handles an unreachable destination.",
    "Random item property": "New items select a property from their weighted pool.",
    "Static line of sight": "Static geometry blocks a ray according to the model filters.",
    "Threat switch thresholds": "The threat needed to replace the current victim depends on melee reach.",
}


if __name__ == "__main__":
    inventory = read()
    measure(inventory)
    proposals(inventory)
    tree = hashlib.sha256()
    for path in sorted((VM / "src").rglob("*")):
        if path.is_file():
            tree.update(path.relative_to(VM).as_posix().encode() + b"\0")
            tree.update(hashlib.sha256(path.read_bytes()).digest())
    print("src", tree.hexdigest())
    with DB.open("rb") as source:
        print("sqlite", hashlib.file_digest(source, "sha256").hexdigest())
