"""Compile the patch 10 World Source into standalone schema 3 scenarios."""
from collections import defaultdict, Counter, deque
import csv
import hashlib
from pathlib import Path
import sys
import tomllib

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "parity"))
from common import connect

D = Path.home() / ".cache/lyracore-scratch/census"
OUT = D / "cases"
OUT.mkdir(exist_ok=True)
db = connect()
rows = []


def prefix(level=60, items=(), spells=(), at=(1, 16000, 16500, 500)):
    world, x, y, z = at
    text = f'''[opening]
window_ms = 1000

[rules]
time_tolerance_ms = 100
wall_clock_tolerance_ms = 2000

[[fixtures]]
verb = "character"
name = "Censustest"
race = "human"
class = "mage"
level = {level}
at = {{ map = {world}, x = {x}.0, y = {y}.0, z = {z}.0, orientation = 0.0 }}
'''
    for item, count in items:
        text += f'\n[[fixtures]]\nverb = "item"\nid = "item_{item}"\nentry = {item}\ncount = {count}\n'
    for spell in spells:
        text += f'\n[[fixtures]]\nverb = "spell"\nspell_id = {spell}\n'
    return text


def spawn(entry, kind="creature", role="npc", offset=2):
    return f'\n[[fixtures]]\nverb = "{kind}"\nid = "{role}"\nentry = {entry}\noffset = {offset}.0\n'


def step(key, opcode, replies, args="", target="npc", ms=500, check=None, values=False):
    fields = [f'opcode = "CMSG_{opcode}"']
    if target:
        fields.append(f'target = {{ fixture = "{target}" }}')
    if args:
        fields.append(args)
    result = f'\n[[steps]]\nid = "{key}"\nsend = {{ {", ".join(fields)} }}\n[steps.checkpoint]\nwindow_ms = {ms}\nreplies = {replies}\n'
    if values:
        result += 'broadcasts = [{ opcode = 169, stream = "values" }]\n'
    if check:
        op, field, value = check
        result += f'expect = [{{ opcode = {op}, path = ["{field}"], value = {{ type = "unsigned", value = {value} }}, count = 1 }}]\n'
    return result


def emit(family, key, body, members, priority=0, tags=""):
    name = f"census_{family}_{key}"
    text = f'schema_version = 3\nid = "{name}"\nbehavior = "{family}"\n\n' + body
    save(name, text, members, priority, tags)


def save(name, text, members, priority, tags):
    assert tomllib.loads(text)["id"] == name
    path = OUT / f"{name}.toml"
    if (D / "traces" / f"{name}.json").exists():
        text = path.read_text()
    else:
        path.write_text(text)
    rows.append((name, name.split("_")[1], str(members), priority, tags, hashlib.sha256(text.encode()).hexdigest()))


def queries():
    entries = [r[0] for r in db.execute("SELECT DISTINCT entry FROM quest_template WHERE patch<=10 ORDER BY entry")]
    for i in range(0, len(entries), 64):
        batch = entries[i:i+64]
        body = prefix()
        for q in batch:
            body += step(f"read_{q}", "QUEST_QUERY", [93], f"entry = {q}", None, 250, (93, "entry", q))
        emit("query", batch[0], body, ",".join(map(str, batch)), 20)


def latest(table, columns, version="patch", pin=10):
    return db.execute(f"""SELECT {columns} FROM {table} JOIN
        (SELECT entry AS key_id, MAX({version}) AS last_version FROM {table}
         WHERE {version}<={pin} GROUP BY entry)
        ON entry=key_id AND {version}=last_version ORDER BY entry""")


def quests():
    relations = {}
    for table in ("questrelation", "involvedrelation"):
        links = {}
        for kind in ("creature", "gameobject"):
            for q, entry in db.execute(f"SELECT quest,id FROM {kind}_{table} WHERE 10 BETWEEN patch_min AND patch_max ORDER BY quest,id"):
                links.setdefault(q, (entry, kind))
        relations[table] = links
    columns = "entry,MinLevel,ReqCreatureOrGOId1,SpecialFlags," + ",".join(
        f"ReqItemId{i},ReqItemCount{i}" for i in range(1, 5))
    for q, level, kill, flags, *needs in latest("quest_template", columns):
        start = relations["questrelation"].get(q)
        end = relations["involvedrelation"].get(q)
        if not start and not end:
            blocked.append(("quest", q, "No creature or GameObject relation at patch 10"))
            continue
        items = [(i, n) for i, n in zip(needs[::2], needs[1::2]) if i and n]
        body = prefix(max(1, min(60, level)), items)
        if not start:
            body += f'\n[[fixtures]]\nverb = "quest"\nentry = {q}\nstate = "incomplete"\n'
        if start:
            body += spawn(*start)
        if end and end != start:
            body += spawn(*end, "finish", -2)
        args = f"entry = {q}"
        if start:
            body += step("accept", "QUESTGIVER_ACCEPT_QUEST", [382], args, values=True)
        if end:
            role = "npc" if start == end else "finish"
            reply = 395 if kill or items or flags & 2 else 397
            body += step("complete", "QUESTGIVER_COMPLETE_QUEST", [395, 397], args, role,
                         check=(reply, "entry", q), values=True)
            body += step("request", "QUESTGIVER_REQUEST_REWARD", [397], args, role, values=True)
            body += step("reward", "QUESTGIVER_CHOOSE_REWARD", [401, 382, 358], args + ", choice = 0", role, values=True)
        emit("quest", q, body, q, 100 if q in {2158, 433, 7} else 2, "objective" if kill else "delivery")


def creatures(creature):
    with (HERE.parent / "parity/members.tsv").open() as source:
        focus = {(r["universe"], int(r["member"].split()[0])) for r in csv.DictReader(source, delimiter="\t")
                 if r["disposition"] == "proposed" and r["universe"] in ("script_command", "eventai_target")}
    commands = defaultdict(set)
    for script, cmd, target in db.execute("SELECT id,command,target_type FROM creature_ai_scripts"):
        commands[script].update({("script_command", cmd), ("eventai_target", target)})
    bindings = defaultdict(set)
    for entry, *actions in db.execute("SELECT creature_id,action1_script,action2_script,action3_script FROM creature_ai_events"):
        for script in actions:
            if script:
                bindings[entry].update(commands[script])
    for entry, (ai, script, menu, loot) in creature.items():
        if ai != "EventAI" and not script and entry not in bindings:
            continue
        hits = bindings[entry] & focus
        tags = ",".join(f"{k}={v}" for k, v in sorted(hits))
        priority = 30 + 10 * len(hits) + (20 if ("script_command", 15) in hits else 0)
        body = prefix(spells=[5]) + spawn(entry)
        body += step("aggro", "ATTACKSWING", [323], ms=1200, values=True)
        body += step("kill", "CAST_SPELL", [305, 304, 306], "spell_id = 5", ms=1300,
                     check=(305, "spell", 5), values=True)
        body += step("loot", "LOOT", [352], check=(352, "loot_type", 1), values=True)
        emit("attack", entry, body, entry, priority, tags)
        if loot:
            corpse = prefix(at=(1, 15600, 16600, 200)) + spawn(entry, "creature_corpse")
            emit("loot", entry, corpse + step("open", "LOOT", [352], check=(352, "loot_type", 1), values=True),
                 entry, 5, tags)


def gossip(creature):
    roots = {}
    for entry, (_, _, menu, _) in creature.items():
        if menu:
            roots.setdefault(menu, (entry, []))
    edges = defaultdict(list)
    for menu, idx, child in db.execute("SELECT menu_id,id,action_menu_id FROM gossip_menu_option WHERE action_menu_id>0 ORDER BY menu_id,id"):
        edges[menu].append((idx, child))
    todo = deque(roots)
    while todo:
        menu = todo.popleft()
        entry, path = roots[menu]
        for idx, child in edges[menu]:
            if child not in roots:
                roots[child] = entry, path + [(idx, child)]
                todo.append(child)
    texts = dict(db.execute("SELECT entry,text_id FROM gossip_menu ORDER BY condition_id DESC,text_id DESC"))
    for menu in sorted(texts):
        if menu not in roots:
            blocked.append(("gossip", menu, "No creature path through gossip_menu_option"))
            continue
        entry, path = roots[menu]
        body = prefix() + spawn(entry)
        root = creature[entry][2]
        body += step("hello", "GOSSIP_HELLO", [381], check=(381, "text_id", texts.get(root, 0)))
        for depth, (idx, child) in enumerate(path):
            body += step(f"select_{depth}", "GOSSIP_SELECT_OPTION", [381], f"index = {idx}",
                         check=(381, "text_id", texts.get(child, 0)))
        emit("gossip", f"menu_{menu}", body, menu, 12 if path else 15, f"npc={entry}")


def spells():
    trainers = set()
    for table in ("npc_trainer", "npc_trainer_template"):
        trainers.update(row[0] for row in db.execute(f"SELECT DISTINCT spell FROM {table} WHERE 5875 BETWEEN build_min AND build_max"))
    learned = set()
    for entry, *effects in latest("spell_template", "entry,effect1,effectTriggerSpell1,effect2,effectTriggerSpell2,effect3,effectTriggerSpell3", "build", 5875):
        if entry in trainers:
            taught = [s for e, s in zip(effects[::2], effects[1::2]) if e == 36 and s]
            learned.update(taught or [entry])
            trainers.remove(entry)
    for spell in sorted(learned | trainers):
        body = prefix(spells=[spell]) + spawn(38)
        body += step("cast", "CAST_SPELL", [305, 304, 306], f"spell_id = {spell}", ms=4000,
                     check=(305, "spell", spell), values=True)
        emit("cast", spell, body, spell, 25)


def objects():
    types = {}
    for entry, kind in latest("gameobject_template", "entry,type"):
        types.setdefault(kind, entry)
    for kind, entry in sorted(types.items()):
        if kind == 7:
            entry = 2413
        body = prefix(at=(449, 16000, 14300, 500)) + spawn(entry, "gameobject")
        body += step("use", "GAMEOBJ_USE", [], ms=1000)
        emit("object", kind, body, entry, 28, f"type={kind}")


def controls():
    scenarios = D / "wire/scenarios"
    for source in ("gameobject_chair", "quest_completion", "loot_dig_rat", "gossip_mathredis", "gossip_menu"):
        name = f"census_{source}_control" if source != "gossip_menu" else "census_gossip_10445"
        text = (scenarios / f"{source}.toml").read_text().replace(f'id = "{source}"', f'id = "{name}"', 1)
        if source == "gossip_menu":
            text = text.split("# The text")[0]
        save(name, text, source, 200, "control")


def write(name, header, data):
    with (D / name).open("w") as stream:
        table = csv.writer(stream, delimiter="\t", lineterminator="\n")
        table.writerow(header.split())
        table.writerows(data)


blocked = []
if __name__ == "__main__":
    creature = {entry: rest for entry, *rest in latest("creature_template", "entry,ai_name,script_name,gossip_menu_id,loot_id")}
    controls()
    queries()
    quests()
    creatures(creature)
    gossip(creature)
    spells()
    objects()
    assert len({r[0] for r in rows}) == len(rows)
    write("manifest.tsv", "id family members priority tags sha256", sorted(rows, key=lambda r: (-r[3], r[0])))
    write("blocked.tsv", "family member reason", blocked)
    print(len(rows), Counter(r[1] for r in rows), "blocked", Counter(r[0] for r in blocked))
