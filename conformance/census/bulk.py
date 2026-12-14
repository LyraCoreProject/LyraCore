"""Group compatible quest transactions into one schema 3 login."""
from pathlib import Path
import re
import subprocess
import tomllib

from generate import D, OUT, spawn


def prepare_adapter():
    root = D / "wire"
    adapter = Path("adapters/vmangos/fixture.rs")
    rust = subprocess.check_output(["git", "show", f"HEAD:{adapter}"], cwd=root, text=True)
    head, drain = rust.split("pub(super) fn drain(gm:", 1)
    # Keep the longer drains for login and the player teleport.
    before, loop = head.split("            command(gm, position_command(at, *offset))?;\n            drain(gm, &mut client)?;\n            let before = client.seen_guids.clone();\n            command(gm, spawn_command", 1)
    before = before.rstrip() + """
            command(gm, position_command(at, *offset))?;
            drain_one(gm, Duration::from_millis(300))?;
            drain_one(&mut client, Duration::from_millis(100))?;
            let before = client.seen_guids.clone();
            command(gm, spawn_command"""
    (root / adapter).write_text(before + loop + "pub(super) fn drain(gm:" + drain)


def combine(entries):
    fixtures = {}
    actions = []
    level = 1
    races = set()
    for q in entries:
        text = (OUT / f"census_quest_{q}_delivery.toml").read_text()
        case = tomllib.loads(text)
        races.add(case["fixtures"][0]["race"])
        if len(races) > 1:
            raise ValueError("Mixed factions in a quest session")
        level = max(level, case["fixtures"][0]["level"])
        head = text.split('[[fixtures]]\nverb = "creature"')[0]
        steps = "[[steps]]" + text.split("[[steps]]", 1)[1].split("[[rules.data_fields]]")[0]
        for fixture in case["fixtures"][1:]:
            entry = fixture["entry"]
            role = fixtures.setdefault(entry, f"npc_{entry}")
            steps = steps.replace(f'fixture = "{fixture["id"]}"', f'fixture = "{role}"')
        before, turn_in = steps.split('id = "turn_in"', 1)
        steps = before + 'id = "turn_in"' + turn_in.replace("window_ms = 500", "window_ms = 1000")
        steps = steps.replace('id = "', f'id = "q{q}_')
        actions.append(steps)
    name = "census_chain_" + "_".join(map(str, entries))
    head = re.sub('id = "census_quest_[^"]+"', f'id = "{name}"', head)
    head = re.sub(r"level = \d+", f"level = {level}", head)
    body = head + "".join(spawn(entry, role=role) for entry, role in fixtures.items())
    body += "".join(actions) + "[[rules.data_fields]]" + text.split("[[rules.data_fields]]", 1)[1]
    assert len(tomllib.loads(body)["steps"]) == 3 * len(entries)
    if not (D / "traces" / f"{name}.json").exists():
        (OUT / f"{name}.toml").write_text(body)
    return name


if __name__ == "__main__":
    prepare_adapter()
    print(combine([783, 40, 85]))
