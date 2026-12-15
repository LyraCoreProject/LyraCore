# Frozen spell and creature samples

Read [the scoring rules](RULES.md) before recording. Use the order in each family's `cases.tsv` and take one standalone schema 3 file per row from `cases/`. Preserve the case ID through recording and replay. Use the isolated location allocator for concurrent recordings. Never replace a blocked case. Keep all traces and verdicts separate from this draw.

## Source frame

Use the read-only SQLite distribution of vMaNGOS world 4641790 (digest enforced in frames.py). Use the latest patch up to 10 or build up to 5875 per entry and the build 5875 skill lines. Exclusions are the union of the census harness 46d61732 and the current dc846e14 scenario directories, including fixtures, commands, spell expectations and item spell references. An ID gets one ticket regardless of number of sources or spawns. Each committed 256-bit system-random seed ranks IDs by SHA-256 of seed bytes followed by a four-byte big-endian ID, following baseline/solo100. The frame and ordered samples are frozen. Reproduce without a server with `python3 draw.py spells | diff - spells/spells.txt` and likewise for creatures.

### Spells

The frame uses the nine playable classes' talent school skill lines, active profession skill lines and the first on-use spell on each item with a patch source in loot, vendors, quests, starting gear or create-item effects. Prefer class, then profession, then the lowest item ID. Exclude passive, disabled, empty, over-level and explicitly obsolete/test entries, and hidden or teaching-only non-item casts. This is a static proxy for ordinary solo eligibility. Skill lines can still include trigger-only effects, and a world source does not prove availability. Keep any such draw in the denominator. See [counts](spells/counts.tsv).

For item cases, require the actual use effect from the named item. The unused effect slot must return inventory error 23 before the real use (SpellHandler.cpp:36–63 at d9173eca). Class refusals use an invalid target, seated cast or global cooldown. Crafting repeats with exhausted materials. Check spell GO, hit targets, health, aura transitions and resulting inventory against the trace. A finite duration extends the observation window through expiry, with time-query checkpoints above the harness limit. Duration -1 denotes persistence. SpellDuration and SpellCastTimes are from build 5875. Long windows can exceed recorder budgets.

Verify starting gear, ammo, backpack slots, class, profession skill points, location, focus, power and target conditions on both sides. Artisan spells set a ceiling and do not guarantee current skill. The schema cannot supply arbitrary skill values or every item target. Record missing prerequisites and unobserved effects as unresolved. No successful effect can be inferred from parsing or from a refusal.

## Offline validation

Set WORLD_DB to the pinned SQLite file. Run `python3 frames.py /path/to/46d6173/scenarios /path/to/dc846e1/scenarios`, then `python3 cases.py 20` for the first delivery. Compile validate.rs as a scratch Rust binary with wire-client as a path dependency at 46d61732c87048182ae510e374e860f533d19620. Pass the TOML files as arguments. It uses Scenario::parse and validate without either server.

### Creatures

The unit is a creature entry with a living outdoor spawn, including alternate IDs in slots 2–5. The filter uses the [pinned creature flags](https://github.com/vmangos/core/blob/d9173eca/src/game/Objects/CreatureDefines.h), rank, map, static groups and links, level, health multiplier and faction masks. [Counts](creatures/counts.tsv) are mutually exclusive in filter order. After removing unspawned entries, 258 raid-map, 720 dungeon-map and 230 other off-continent entries dropped out. A further 31 boss or raid, 783 elite or rare elite and 125 group-only or linked-only entries dropped out. Normal and rare ranks remain eligible through level 60 and twice normal health. The final frame has 2,245 candidates, 19 prior scenario exclusions and 2,226 tickets.

Solo killability is a source-based estimate. Ordinary outdoor neutral creatures can be attacked. Faction standing, event state, escorts and scripted invulnerability can still prevent a kill. Report these cases without replacement. The reference must allow a single player to engage the creature. A supplied finishing spell cannot establish eligibility on its own.

Each case uses a human warlock three levels above the template minimum, clamped to 4–59 to retain XP eligibility. Curse of Weakness initiates combat. Shadow Bolt adds pressure from level 6 except against critters. Observe through the opening spell-list and in-combat EventAI timers, then use the same Swallow Soul fixture finisher as kill_bogling. Require death and applicable kill XP, open the actual corpse and release it. Inspect the full contents, including empty loot, before release. Check no-XP cases for absence of XP. An early death or unavailable loot window can prevent recording. Do not reclassify a failed fixture as a mismatch.

The manifest identifies potential spell IDs, event IDs, script, loot ID and gold bounds. Resolve these against creature_spells, creature_ai_events, creature_ai_scripts, creature_loot_template and reference_loot_template. A listed spell may be conditional. Verify its actual eligible window before attributing absence. Report unobserved HP thresholds, phases and script branches separately. This measures one opening, kill and loot transaction per entry.

### Complete regeneration and checks

From this directory, after setting WORLD_DB and supplying the same scenario directories as above, run the following. The generators overwrite only their own sample family. Use a clean checkout to compare hashes.

```sh
python3 creature_frame.py /path/to/46d6173/scenarios /path/to/dc846e1/scenarios
python3 cases.py 100
python3 creature_cases.py
python3 check.py | diff - cases.sha256
sha256sum -c cases.sha256
```

Run the compiled validator against `spells/cases/*.toml creatures/cases/*.toml`. Both the census and dc846e14 parsers accept all 200 cases. The draw includes 30 class, 43 item and 27 profession spells. The two paladin child spells require the parent cast and the drawn effect. Eye for an Eye also requires an incoming spell critical. A failure to see the proc does not establish its rate. Cases that need explicit unit or object targets on UseItem or another party member can exceed schema 3. Keep their original IDs as unrecorded if they cannot run.
