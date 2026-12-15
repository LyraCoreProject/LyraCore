# Fresh quests at bc966a53a

The [verdicts](results.tsv) and [evidence](evidence.tsv) cover 100 of the 100 draws. 67 pass, 30 mismatch, 0 are ineligible, 3 remain blocked and 0 are pending. [Login checks](approval.tsv) found 41 differing skill lists and 18 differing inactive rage caps. All 18 are among the 41, so 41 characters had either login difference. The [setup corrections](README.md#replacement-object-correction) and [retained logs](logs.tsv) are separate from the score.

The observed pass fraction is 67/100 with a 95% Wilson interval of 57.3% to 75.4%. Identification bounds are 67% to 70%. The completed comparisons give 67/97 (69.1%), potentially biased by unresolved draws. 7 passes have unchecked rates (1178, 1092, 145, 954, 1029, 6762, 8343). The verdict notes identify each context.

Source locations are under `src/game` at vMaNGOS `d9173eca3ea08dd985c52dabbcc826898d1d0b77`. Each verdict records one decisive difference or the checks supporting the pass. Packet evidence uses SHA-256 of the first valid opening, outgoing request log, decoded responses and storage snapshot, both Tier 1 comparisons and the run log, in that order. The opening file ends before gameplay and its input count covers that interval only. The request log covers the rest. A dash indicates no artifact or no applicable mismatch field.

## Effect of the setup corrections

| Accounting | Pass | Mismatch | Blocked | Invalid setup | Pending |
| --- | ---: | ---: | ---: | ---: | ---: |
| First gameplay attempts, counting apparent failures | 66 | 31 | 3 | 0 | 0 |
| Before replacing invalid attempts | 66 | 28 | 3 | 3 | 0 |
| First valid comparisons | 67 | 30 | 3 | 0 | 0 |

The first row shows what an uncorrected tally would say. Three of those failures came from incomplete fixtures. Excluding the three invalid attempts gives 66 passes in 94 conclusive comparisons. The [attempt ledger](corrections.tsv) preserves the raw hashes. The separate diagnostic has no vote.

| Draw | First observation | Missing input | First valid result |
| ---: | --- | --- | --- |
| 17 | World session ended at reward | Missing replacement template, query and script-start rows. After restoring those rows, placement delays of 0/0 still suppressed 170 | Mismatch. With 3595/3595, 170 arrives but replacement faction is 0 instead of 35 |
| 51 | Cast refusal 94 with argument 1324 | The required spell focus placement was absent. The corrected seed also includes the terrain cells | Pass. Cast, object placement, credit and reward agree |
| 86 | No charm, completion or payment | The importer added the expiry path 19699 → 19685 → 19614. The pack lacked the last two spells and their effects | Mismatch. Pet bar, completion and payment arrived, but no 345 enabling control |
| 91 | Identified before any gameplay | Missing focus placements and terrain cells | Mismatch on the only attempt. Object position differs from the cast destination |

Draw 86 also stopped twice before gameplay. An opening swing changed health in one case and granted a Defense point in the other. The admission check verifies the original 199 health and Defense 1/50 at creation, identifies the single attack and checks the resulting health. A gain to 2/50 requires the corresponding skill update. The reference permits that gain in `Objects/Player.cpp:5341–5413`. The successful admission saw 12 damage and the point gain. No skills were reseeded.

## Repeated findings

| First decisive difference | Draws |
| --- | ---: |
| Damage 592 follows death 501 | 10 |
| Inactive energy tick outside the 100 ms window | 4 |
| Missing temporary item destruction on a stack merge | 4 |
| Learned reward skill in the wrong slot | 4 |

Eight other findings occurred once each. They concern object sound, replacement faction, giver movement, reoffered reward, gossip credit, early reward spell, charm control and summon position. No draw depended on finisher 18761.

See the [database audit](README.md#dependency-and-database-audit) for the scope and limitations of the post-comparison readbacks.

## Could the missing stance passive reverse the two packets?

No. In the eight warrior draws with immediate lethal hits, the first hit in each capture landed and killed the same mapped victim. Spell 21156 supplies a −20% threat modifier. At `bc966a53a`, `module/src/threat.rs:368–388` scales the threat amount. It does not change the rolled damage, the tap or the synchronous call order. The damage call enters death processing and emits 501 there (`module/src/combat/death.rs:290`). The impact log follows damage resolution (`module/src/spell/cast/impact.rs:761–787`). For comparison, `Spells/Spell.cpp:1429,1456` logs damage before applying it. The other stance-dependent possibility, a later change of aggro, cannot move a damage log ahead of the death of that same target on the same hit. The eight ordering verdicts stand. This argument does not resolve the multi-attacker draw.

## Draw 9 evidence note

The [packet comparison](packets/009.md) shows opcode 632 in one reference opening and in the Core offer window. The giver’s out-of-combat EventAI 361601 plays sound 6528 after 100–5000 ms and then every 40–90 seconds on both servers. The extra packet is probably legal ambient sound. Its attribution remains inferred because the saved Core observation lacks the body, including sound ID and source GUID. The mismatch stays in the score and no Core change follows. The [other packet comparisons](packets/) use three-digit draw numbers and the original first valid attempts.

## Placement and lifetime audit

Draw 17 used an isolated copy of entry 164888. The original debug spawn and the first repair set both placement delays to zero. The pinned importer emits 3595 seconds for both `game_gameobject.respawn_min_secs` and `respawn_max_secs` at World spawn 48844. The template’s `respawn_secs` is zero in both packs and the full export. The reference command omitted a delay, retaining the 25-second constructor default (`Objects/GameObject.cpp`, `Commands/ObjectCommands.cpp:411–462`). Both positive delays outlast the 500 ms reward window. The second repair keeps the isolated coordinates and applies the imported placement delays. The opening and the comparison check both placement fields and the template in the database.

I checked the 29 other mismatches against the fixture types, first divergent packets and timed World commands. None requires a placement timer correction for its verdict.

* Ten lethal hits diverge in synchronous damage and death order. The sound precedes any removal. Four energy ticks and four learned skill slots concern player state.
* Four stack merges concern a temporary **item** GUID. No missing destroy in those comparisons targets the loot container. The reward reoffer follows successful collection and credit. Its 120-second event timeout is outside the window.
* The giver’s movement flags and duration already differ on 221 at the start of motion. The scripted despawn runs at 11 seconds, beyond the 500 ms observation. The summon differs at creation, before expiry.
* The gossip credit, reward cast and charm control findings concern effects on actors still present at the first difference.

Both [reference captures and the corrected replay](packets/017.md) remove the item, award 560 XP, clear the quest, create the replacement and destroy the old giver. The remaining difference is opcode 169, field 20 on entry 164883. Both captures set faction 35. The Core CREATE omits it and no later update sets it. The importer and expanded pack both contain faction 35 in `game_gameobject_query`. The frozen rule requires matching gameplay fields on every affected object, including across batches. The score stays 67/30/3 with a different cause for draw 17.
