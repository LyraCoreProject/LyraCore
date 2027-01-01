# The comments that hooks.rs really had until October 2026, for the parts that are still true.
python3 - <<'P'
from pathlib import Path
import re

HEAD = """
Notify-hook event catalog and Package tick-pass dispatch.

This is the runtime half of the Package extension points; the compile-time half is `build.rs`'s marker
scan (see the `game_hook` and `game_tick_pass` macros in `lib.rs`). Each core chokepoint calls exactly
ONE `fire_*` fn here, which iterates the generated per-event registry. Handlers are NOTIFY-ONLY: they
observe the payload and may act through the same reducer-internal fns core code uses (grant, damage,
spawn, ...), but there is no veto and no fold. Hooks cannot change a result.

Add a hook payload here, its row in `datascripts/runtime-scripts/events.json`, and its core dispatch
call. `build.rs` derives payload aliases, dispatch and registries.
"""
DOCS = {
    "DamageTakenPayload": """
A unit took real damage (`dmg > 0`, target survived). Fired from `break_auras_on_damage`, so it inherits
that helper's exact coverage: every melee-swing, direct-spell and DoT-tick damage path. `attacker_guid`
is the genuine MELEE assailant, or `0` when the damage path has no such concept (direct spell, DoT tick;
same convention as the helper itself). `periodic` marks a DoT tick.
""",
    "DeathPreventedPayload": """
A creature's lethal floor prevented its first death since protection was enabled. Fired after the
surviving health value and the notification latch are durable. Later protected hits remain quiet until
the floor is enabled again.
""",
    "CreatureSpawnPayload": """
A creature `game_world_entity` row was just inserted (world seed, respawn pass, debug spawn or pet
summon). The payload carries the row's identity and position snapshot; the row IS already in the table
when handlers run, so `ctx.db.game_world_entity()` lookups by `guid` see it.
""",
    "LevelupPayload": """
A player entity crossed a level threshold (once per level in a multi-level award). NOTE: fired from
inside `grant_xp`'s ding loop, where the caller persists the mutated entity row AFTER the loop, so
within the firing transaction the `game_world_entity` row may still show the pre-ding state. Read the
payload, not the table, for the new level.
""",
    "DeathPayload": """
A unit DIED. Fires for every death path: a creature killed via `combat::kill_creature` INCLUDING the pet
clean-despawn branch, and a PLAYER death at each of its sites. `killer_guid` identifies the unit that
caused the death, or `0` when the path has none. It is independent of reward ownership: Forced Death
names the creature itself but grants no kill reward. Fired after the death is written, so consumers
observe the post-death world.
""",
    "LootPayload": """
A unit LOOTED one item stack from a corpse or gameobject loot window (`loot::take::store_row` success;
the player reducer and `debug_take_loot` both route here). Money pickup is a separate path and does not
fire this.
""",
    "QuestAcceptPayload": """
A quest landed in a Character's log: the real accept (`quest::apply_accept_quest`, all Gates passed) or
the harness grant (`quest::grant_quest_unchecked` behind `debug_grant_quest`, Gates skipped). Both write
the same row shape, so consumers see one event either way.
""",
    "CreatureDeathPayload": """
A CREATURE died for real (the encounter kernel's death event), fired from `combat::kill_creature`'s
non-pet branch right after `on_death`, with the encounter-grade identity `on_death` lacks: the victim's
`entry` and `instance_id`, SNAPSHOTTED before the corpse row was mutated. Pet clean-despawns and player
deaths do NOT fire this (encounters key on wild creatures). Reward ownership is separate.
""",
    "GoUsedPayload": """
A unit successfully USED a gameobject, fired at `apply_use_gameobject`'s success exit, AFTER the type
dispatch wrote its effect (chest looted, door toggled, goober credited, inert no-op). Rejected uses (out
of range, already-looted chest) never fire. `instance_id` is the GO ROW's own, so handlers key state
checks AND primitives off it directly.
""",
}
prefix = lambda mark, text: "".join(f"{mark} {line}".rstrip() + "\n" for line in text.strip().splitlines())
path = Path("module/src/hooks.rs")
text = prefix("//!", HEAD) + "\n" + path.read_text()
for name, doc in DOCS.items():
    text, count = re.subn(rf"^pub struct {name} ", lambda found: prefix("///", doc) + found[0], text, flags=re.M)
    assert count == 1, name
path.write_text(text)
P
git commit -qam "docs(module): describe the hook payloads"
git push -q origin main
