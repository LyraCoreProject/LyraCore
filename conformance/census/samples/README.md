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
