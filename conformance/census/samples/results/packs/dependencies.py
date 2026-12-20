"""Follow loot and spell dependencies against ONE revision's importer output.

Use unprefixed table names and integer keys. lookup(table, column, value) returns
row dictionaries. keep(table, row) merges by primary key into the staged pack.
"""
import json
from collections import deque
from pathlib import Path

# scripted_effect.rs, scripted_effect/custom.rs and shaman.rs
CHILDREN = {
    # spell/warlock.rs life_tap issues a custom cast even at full mana.
    **{rank: (31818,) for rank in (1454, 1455, 1456, 11687, 11688, 11689)},
    5229: (25503,), 20572: (23230, 23234), 12162: (12721,), 12850: (12721,),
    12868: (12721,), 12975: (12976,), 23725: (23782,), 19593: (5255,),
    20554: (26635,), 26296: (26635,), 26297: (26635,), 324: (26364,),
    325: (26365,), 905: (26366,), 945: (26367,), 8134: (26369,),
    10431: (26370,), 10432: (26363,),
}
KEY = {
    "creature_template": "entry", "skinning_loot": "id",
    "spell": "spell_id", "spell_effect": "id", "item_template": "entry",
    "item_loot": "id", "creature_loot": "id", "gameobject_loot": "id",
    "item_property_weight": "id", "item_random_property": "property_id",
    "item_enchantment": "id",
    "spell_chain": "spell_id", "spell_book_successor": "spell_id",
}


def children(spell, effects):
    yield from CHILDREN.get(spell, ())
    for effect in effects:
        if effect["trigger_spell"]:
            yield effect["trigger_spell"]
        if effect["p0_kind"] == 15 and effect["p0"] > 0:
            yield effect["p0"]
        # The flag aura on this seal stores a spell ID. Other flag auras also
        # use base_points for ordinary magnitudes.
        if spell == 20289 and effect["kind"] == 190:
            yield effect["base_points"]


def observed(paths):
    """Collect spell IDs across login and all actions on both reference runs."""
    for path in paths:
        for packet in json.loads(Path(path).read_bytes())["packets"]:
            if packet["opcode"] in (304, 305, 306, 336, 337, 377, 499, 588, 590, 591, 592, 635):
                value = packet["fields"].get("spell")
                if isinstance(value, dict):
                    value = value.get("value")
                if isinstance(value, int) and value > 0:
                    yield value


def expand(lookup, keep, *, spells=(), items=(), creatures=(), loot=(), references=()):
    """Return importer gaps separately. A failed lookup must raise.

    Include every staged spell in spells, including inactive and login grants.
    The closure loads definitions only. It never grants additional ranks.
    """
    queue = deque()
    seen = set()
    gaps = []

    def add(table, column, value, required=True):
        if value and value > 0:
            queue.append((table, column, value, required))

    for spell in set(spells).union(observed(references)):
        add("spell", "spell_id", spell)
    for entry in creatures:
        add("creature_template", "entry", entry)
    for entry in items:
        add("item_template", "entry", entry)
    for row in loot:
        add("item_template", "entry", row["item_entry"])
    while queue:
        table, column, value, required = queue.popleft()
        key = table, column, value
        if key in seen:
            continue
        seen.add(key)
        rows = list(lookup(*key))
        if required and not rows:
            gaps.append(key)
        for row in rows:
            if row[column] != value:
                raise ValueError(f"bad lookup for {key}")
            keep(table, row)
            if table == "creature_template":
                # Creature::SetDeathState tests the presence of skinning loot
                # even if the player never opens a skinning transaction.
                add("skinning_loot", "skin_loot_id", row["skin_loot_id"], False)
            elif table == "skinning_loot":
                add("item_template", "entry", row["item_entry"])
            elif table == "item_template":
                add("item_loot", "lootable_entry", value, False)
                add("item_property_weight", "pool_id", abs(row["random_property"]))
            elif table == "item_loot":
                add("item_template", "entry", row["item_entry"])
            elif table == "item_property_weight":
                add("item_random_property", "property_id", row["property_id"])
            elif table == "item_random_property":
                for i in (1, 2, 3):
                    add("item_enchantment", "enchant_id", row[f"enchant_id_{i}"])
            elif table == "item_enchantment":
                add("spell", "spell_id", row["spell_id"])
            elif table == "spell_chain":
                for key_name in ("prev_spell", "first_spell", "req_spell"):
                    add("spell", "spell_id", row[key_name])
            elif table == "spell_book_successor":
                add("spell", "spell_id", row["successor_spell_id"])
            elif table == "spell":
                # The importer exports direct spellbook links independently of
                # rank chains. Neither table has a row for every spell.
                add("spell_chain", "spell_id", value, False)
                add("spell_book_successor", "spell_id", value, False)
                effects = list(lookup("spell_effect", "spell_id", value))
                for effect in effects:
                    if effect["spell_id"] != value:
                        raise ValueError(f"bad effect lookup for {value}")
                    keep("spell_effect", effect)
                for child in children(value, effects):
                    add("spell", "spell_id", child)
    return gaps


def write_check(path, rows):
    """Write the expected primary keys BEFORE serializing rows for transport."""
    checks = {}
    for table, column in KEY.items():
        ids = sorted({int(row[column]) for row in rows.get(table, ())})
        if ids:
            checks[table] = [column, ids]
    if not checks:
        raise ValueError("no dependency rows in pack")
    Path(path).write_text(json.dumps(checks, sort_keys=True))
