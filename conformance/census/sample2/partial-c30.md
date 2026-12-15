# COMBINED30 failed both gates at the early stop

On 2026-12-15 the overseer stopped scoring at 50 valid reference–candidate pairs of runs per population. A draw required two runs on each side. The planned denominator was 100 per population, with 93 passes required. Even if all seven unresolved spells and every remaining draw passed, spells could reach only 61 and creatures only 50. The three widespread defects had fixes in later builds. The reference also lacked navigation coverage. No later result changes this score.

| Population | Scored | Pass | Mismatch | Unresolved | Strict matches | Not scored |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Spells | 50 | 4 | 39 | 7 | 16 | 50 |
| Creatures | 50 | 0 | 50 | 0 | 0 | 50 |

The four passes were crafts. No roll probability was estimated. Strict counts require both indexed comparisons to clear the packet comparator. A strict match can still have a login defect. The source review includes login state and permits consistent GUID renaming. All 22 craft histories checked agreed on the product, changed slot and creator sequence after binding GUIDs.

These are **partial, failed results**. Reference readiness and the early stop preclude treating the scored subset as a representative 100-draw estimate. For context the descriptive 95% Wilson intervals are 3.2–18.8% for 4/50 spells and 3.7–21.6% for 4/43 decided spells. Creatures were 0/50, interval 0–7.1% on both bases. Seven unresolved spells already exceed the planned cap of five. The full-sample bounds are 4–61 and 0–50 passes out of 100. No unscored draw was awarded a result.

## Independent findings

Counts overlap. These comparisons continued after the first opening defect.

| Opening defect | Spells | Creatures | Evidence |
| --- | ---: | ---: | --- |
| Learned profession step | 31 | 0 | Both knew the Artisan spell and had 300/300. CREATE skill line high word was 4 on the reference and 0 on Core. Player.cpp 5537, 5778 and skill.rs learn_spell_skill. |
| Starting backpack order | 8 | 50 | The same starting stacks occupied different slots on both Core runs. Both reference runs agreed. No changed stack was a fixture grant. ObjectMgr.cpp 4607, 4665 and Player.cpp 541 preserve the loaded list. Core merged outfit entries before SQL rows. SQL does not promise a stable scan order across databases. This finding describes the pinned inputs. |
| Creature max rage | 3 | 43 | Ordinary NPC field 30 was absent or zero on the reference and 1000 on Core. Creature.cpp 619 recalculates stats. StatSystem.cpp 790–805 adds base power only for pets. |

The [practice summary correction](../samples/results/diagnostic/practice-ca879acbb/README.md) explains why the gate missed opening defects. The saved practice reports had the evidence. I omitted those reports from the action summary. The practice checker now counts opening differences separately.

Two spell contrasts warrant follow-up. A scripted heal sent a secondary GO and named that child on 336 in both reference runs. Core named the parent and omitted the secondary GO. Another GO had mask 66 and a destination on the reference, versus mask 2 and no destination on Core. The decoded GO showed one hit on both sides. A separate recipient-count contrast had zero versus one. In creature fights, four tap histories differed, two had extra attack-stop sequences, six differed in pushback message counts, and three differed in ability counts. These are investigation leads. Different legal combat branches can change counts.

**Navigation uncertainty** applies separately. The reference had a single tile. All 50 creature fights involved movement outside it. In 43 draws the opcode 221 sequence differed in kind, count or offset count across the indexed comparisons. Core had shorter sequences in 24, longer in one, and 18 varied between runs. No movement discrepancy alone decided a mismatch. Path legality was not established.

## Pack correction and exposure ledger

The first static readback checked the keys requested by each pack. It missed an entire dependency family outside the index. I added on-kill reputation, linked factions, spillover and reward-rate checks against the full export across all 200 packs. Seventeen creature packs needed additions. Five had already run. The initial attempts were archived as invalid with the original inputs and outputs. Only two corrected cases reached replay before the stop. Three earlier positions became ready in the meantime. All five original attempts were outside the score.

| Creature draw | Original two runs | After the common repair |
| --- | --- | --- |
| 19 | Invalid, omitted on-kill rows | Both replays sent 291 and 292. Mismatch at opening. |
| 36 | Invalid, omitted on-kill rows | Both replays sent 291 and 292. Mismatch at opening. |
| 45 | Invalid, omitted on-kill rows | Pack repaired, no replacement run. Exposed entry 4472. |
| 51 | Invalid, omitted on-kill rows | Pack repaired, no replacement run. Exposed entry 8558. |
| 65 | Invalid, omitted on-kill rows | Pack repaired, no replacement run. Exposed entry 8538. |

Additional exposed spells outside the score were draw 23 (5270), 25 (28611), 99 (5484) and 100 (8118). The first three completed both runs. Draw 100 completed one comparison and the second run was interrupted. All seven extra exposures are excluded from future hidden selection. No exposure was substituted into the stopped score.

The scored draws become practice. The private ledger preserves the original relative order of the 46 untouched spells and 47 untouched creatures. No new draw or recording was made for this report. Future practice with matching navigation and the new comparator is separate.

Core ca879acbbe44861c1dd1071e131730f452f45ec7 used shared Wasm SHA-256 d6f5d87d441482336c1eb3788bec7276a63a550255acd564755caecbc2b65fe6, built at 73c554d74 before two fixture-only changes. The World export manifest SHA-256 was 91485c9786f9712786ba3f511f48a9ef1f10ab8f8e1e8711e63d70606517a833. The stopped full import served only as a static key oracle. Each scoring run started with its own disposable database. Original and corrected captures remain private.
