# GameObject sample 2

Freeze these rules before drawing. Keep the draw, cases, both recordings, dependencies and reports on a separate private branch until the overseer releases them. Share only counts and mechanisms. The overseer will name one combined Core revision after recording. Until then, do not run Core on these cases.

## Eligibility and draw

Use the [patch 10 frame](../eligible.tsv) with SHA-256 `2534b0ae7feff2a4bcc291167f34d9bbf584277a8ee830d4da7d9cf9d21cdf7c` and exclude every entry in [sample 1](../cases.tsv), including blocked and ineligible entries. The World source is vMaNGOS database `464179081673cfd240f7ffe7f0daf96bca0b5a70` and the client build is 5875. Each distinct entry uses its latest template through patch 10, a nonempty name without a standalone “test” and an active patch 10 spawn. Spellcasters may instead have a summon effect 50 or 104–107 in either of the first two spell slots. Use the lowest eligible spawn GUID for context. Keep scripted, party, instance and event prerequisites. A missing harness binding cannot make a draw ineligible.

The 14 groups below give each recipe seven draws where available, then one extra to each of the eight largest remaining pools. Lock skill types 2 and 3 identify herbs and ore among type 3 objects.

| Group | Type | Draws | Required action and evidence |
| --- | ---: | ---: | --- |
| chair | 7 | 8 | Sit, check posture, teleport and discovery |
| chest | 3 | 8 | Open with the required spell or key, inspect loot, take an available drop and check persistence |
| trap | 6 | 8 | Activate through the source trigger, check target and effects |
| door | 0 | 8 | Operate, check state and applicable reset or linked effects |
| questgiver | 2 | 8 | Use an eligible offer or turn-in and verify the quest change |
| goober | 10 | 8 | Activate and verify its page, credit, spell or scripted effect and state |
| button | 1 | 8 | Activate, check state, linked action and applicable reset |
| mailbox | 19 | 8 | Send, list, read and return mail, check postage |
| herb | 3 | 7 | Gather with herbalism and check loot and inventory |
| ore | 3 | 7 | Mine with the required skill and tool and check loot and inventory |
| fishing | 25 | 7 | Fish with a bobber in the pool and verify loot |
| stone | 23 | 7 | Join the correct meeting stone queue and leave |
| spellcaster | 22 | 7 | Create or locate the object, use with required party and verify the cast and consequences |
| flag | 24 | 1 | Use the stand during the applicable battleground, verify carry and team state |

Generate a private 32-byte random seed once. Rank each group by ascending SHA-256 of the lowercase hex seed, group name and decimal entry separated by single tabs in UTF-8 with no trailing newline. Break ties by decimal entry. Take the first entries in table order. Commit the seed, eligible list, order, action and roll context before recording. Keep all 100. Never redraw or substitute.

## Opening and evidence

Use [packs/opening.md](https://github.com/LyraCoreProject/LyraCore/blob/57a24b62d24cc1daa0b7d386a18a880564313306/conformance/census/samples/results/packs/opening.md) at `57a24b62d24cc1daa0b7d386a18a880564313306`. Run its `install.py wire` once after applying adapters to a fresh recorder and `install.py core` once after staging a fresh test transport. Send 618 on self CREATE for login, reconnect and world port before other actions. Acknowledge all 16 forced movement orders with current movement state. Keep opening and acknowledgement evidence separate from action replies. Keep sample 1 unchanged.

Use two independent reference sessions. Save both traces and the scenario digest. Verify the intended action on both. Apply the [first replay protocol](../RULES.md) to every participant and affected object, including fields, costs, order, multiplicity and timing. Allow consistent GUID renaming and equivalent field batching. Immediate tolerance is 100 ms. For timed effects use 1% of duration bounded by 100 and 500 ms. A query, a spawn or a matching refusal alone cannot pass.

Use the selected template, active loot and recursive reference groups, conditions, exclusivity, drop counts, weights, random properties, enchantments and spell effects to establish allowed rolls before comparison. Both recordings may differ on legal rolls. Check consequences for the realized roll. Missing guaranteed results, impossible outcomes, incorrect consequences, crashes or refusals on valid actions fail. Ambiguous evidence stays unresolved. List unchecked rate contexts separately.

## Setup and scoring

Apply the [shared seed traversal](https://github.com/LyraCoreProject/LyraCore/blob/8ef0ada06f9a75c75dbc4b532f94111e0a4403db/conformance/census/samples/results/packs/README.md) to both references and all fixture, script, loot and spell dependencies until closure. Regenerate against the exact scoring importer. Report importer gaps separately. Read back expected primary keys before login. A missing expected key, wrong login state, invalid prerequisites or incomplete fixture is a setup error. Preserve each attempt. Correct only setup or tooling before a valid comparison. The first valid comparison is final. An absent World row in a complete import is distinct from an omitted seed.

Keep setup failures, unrecorded cases, ambiguous cases and proven ineligible draws separate. Only source evidence that the action is unavailable to players can establish ineligibility. Report all 14 groups, matches per draw, mismatches, unresolved counts, coverage, completed comparison rates, Wilson 95% intervals and bounds allowing unresolved draws to pass or fail. Mark the one flag as descriptive. Give the equal-group mean first and report passes per 100 separately. Neither estimates player traffic.
