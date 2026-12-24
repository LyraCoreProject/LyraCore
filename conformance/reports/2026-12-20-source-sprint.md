# Second source review · 20 December 2026

Nine source findings and one regression led to code changes. All ten await
gameplay verification. The only open entry in the [Feature Ledger](../features)
concerns the last movement packet for escort 938. Both servers start the leg immediately. We have no
source evidence for adding a delay.

## What changed

References use [vMaNGOS d9173eca](https://github.com/vmangos/core/tree/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src).
The left column uses paths below its `src/game`, except script filenames under
`src/scripts/eastern_kingdoms`. The middle column describes LyraCore before
the batch at `976be4e88`, relative to `module/src`. The right links to the
implementation introduced in `88cd4f061`.

| Reference behavior | Earlier LyraCore behavior | Implementation and remaining check |
| --- | --- | --- |
| Blackwing Lair saves the Scepter champion and remaining time. `instance_blackwing_lair.cpp:830–841,899–907`, `boss_victor_nefarius.cpp:104–112,587–594` | `instance.rs:1439–1447,1972,2015` and `encounter/dungeons/notifications.rs:62–68,559–578` discarded the run and pending actions on unload. | [Save the run and arm one next step](../../module/src/encounter/dungeons/notifications.rs). Check champion eligibility on return. Core saves exact time at unload. The reference can resume an earlier checkpoint. |
| Nefarius retains the two drake colors. `instance_blackwing_lair.cpp:229–230,830–841,899–907`, `boss_victor_nefarius.cpp:201–214` | `creatures/blackwing.rs:148` cleared the roll and `creatures/blackwing/victor.rs:78–82,165–167` could roll again. | [Restore the roll with the boss idle](../../module/src/instance/blackwing_lair.rs). Check actual wave colors on a later pull. Old saves lack this information. |
| Startup processes the overdue mail backlog. `World.cpp:1740`, `ObjectMgr.cpp:6987–7009,7029–7043` | `items/vendor_stock.rs:11–46` omitted mail. `mail_timer.rs:171–200,340–364` normally swept five and skipped online recipients. | [Process overdue deliveries on a new runtime token](../../module/src/mail_timer.rs). Check delayed deliveries and stale session rows. A reconnect with the same token skips recovery. |
| GM mode freezes draining environmental timers while recovery continues. `Objects/Player.cpp:900–906,919–934,2634,2656`, `Objects/MirrorTimer.cpp:86–110` | `gm.rs:322–333`, `breath.rs:200–204,407–420`, `fatigue.rs:89–109` and `native/environment.rs:107` left clocks and client bars running. | [Preserve remaining time and damage pulse fractions](../../module/src/breath.rs) and [refresh the client bar](../../module/src/native/environment.rs). Check transitions in water and lava. Damage immunity alone does not freeze timers. |
| Assistance ends by restarting the attack on the current victim. `Movement/PointMovementGenerator.cpp:206–213`, `Movement/IdleMovementGenerator.cpp:67–88` | `creatures/assistance.rs:423–445` and `creatures/distraction.rs:132–167` treated the wait as ordinary idle facing. | [Consume the indexed wait once](../../module/src/creatures/distraction.rs) and [restart the attack](../../module/src/combat/engage.rs). Check victim switches and the next swing. Older waits lack the marker. |
| An active GameObject can keep a grid awake. `Maps/Map.cpp:498–512,1887–1923`, `Objects/GameObject.cpp:1021` | `combat/inactive_grid.rs:175–196` omitted the active placements known to `gameobject/environment.rs:129–159`. | [Check resident placements within the grid margin](../../module/src/combat/inactive_grid.rs). Check remote combat and vendor stock after the last active object leaves. |
| Mandokir enrages after Ohgan dies. `boss_mandokir.cpp:192,241–250,658–663` | `creatures/mandokir.rs:112–165,362–417` tracked revives without a pending Enrage. | [Retry a refused Enrage independently of revives](../../module/src/creatures/mandokir.rs). Check simultaneous kills and a second pull. |
| Corrupted totems root, gain Avoidance, buff allies or use Fire Nova. Nefarian can trigger Windfury after a ready melee attack. `boss_nefarian.cpp:378–381,398–425,433–555` | `creatures/brood_afflictions.rs:13–24` rolled health. `spell/cast/scripted_effect/summon.rs:84–87` and `combat/swing.rs:804–834` lacked the full lifecycle and proc. | [Update totems and clear buffs on death](../../module/src/creatures/brood_afflictions.rs), [roll Windfury once](../../module/src/creatures/nefarian.rs). Check imported summons, overlapping buffs and Fire Nova removal. Root refresh uses a one-second pulse. |

The focused [Judgement of Justice regression](../../module/tests/paladin_judgements.rs)
also caught a fleeing creature moving after a root landed. In vMaNGOS,
`Objects/Unit.cpp:7187–7203,9077–9100` stops interruptible motion immediately,
while `Movement/FleeingMovementGenerator.cpp:213–230` pauses the timer. In
LyraCore at `88cd4f061`, `creatures/tick/mod.rs:628–650` paused the clock but
left the current leg to the movement update. The [landing handler](../../module/src/creatures/tick/mod.rs)
now [stops the leg where the creature is drawn](../../module/src/creatures/leg.rs)
in `ea7fa9aa9`. Forced and finished legs are exempt. The original assertion
also sampled the creature 50 ms after cast, potentially before impact.
See `Spells/Spell.cpp:829–857` and [batch selection](../../module/src/spell/cast/impact.rs).
In `fbea1841e` the test requires the root to land within one 400 ms batch,
then checks position and the paused deadline for the full eight seconds.

Following the outgoing packet inventory uncovered one more difference.
When script command 58 clears all pet cooldowns,
`Maps/ScriptCommands.cpp:1746–1752`, `Objects/Pet.cpp:2332–2337`,
`Objects/Player.cpp:20992–20997` and `Server/Packets/Spell.cpp:284–292`
send the owner the pet GUID. LyraCore at `ea7fa9aa9` returned after clearing
the timers in `spell/cast/cooldown.rs:667–690`. In `5e0b9f9b2`, the
[reset](../../module/src/spell/cast/cooldown.rs) sends an
[owner notification](../../module/src/native/pet.rs). The existing
[pet button regression](../../module/tests/pet_spells.rs) checks the server
timer, recipient, packet count and GUID.

The Blackwing scripts are in `burning_steppes/blackwing_lair`. Mandokir is
in `stranglethorn_vale/zulgurub`. The [earlier ledger review](2026-12-20-ledger.md)
records five previous fixes, the escort question and the two deliberate rules.
Skill-only doors and locked buttons still require an unlock. Fully looted
zero-delay raid chests without restock stay gone through unload until reset.
Positive delays still allow instance respawns.

## Regression results

Formatting passed. The [fast run](https://github.com/LyraCoreProject/LyraCore/actions/runs/50639056247)
passed 6,806 tests with 66 ignored by the importer suite. The focused runs
passed 136 distinct checks across 12 suites, counting each check once using
its latest result. The [movement and recovery run](https://github.com/LyraCoreProject/LyraCore/actions/runs/50638643116)
had one failure. The [Judgement rerun](https://github.com/LyraCoreProject/LyraCore/actions/runs/50640203225)
passed all nine after the timing correction. The [pet and script run](https://github.com/LyraCoreProject/LyraCore/actions/runs/50639042813)
passed all 46 pet checks and the selected script check. These runs span
successive revisions. No parity comparison ran.

## What the inventory covers

The [original file review](2026-12-12-source-review.tsv) screened 993 source
files using representative rules. The [follow-up index](2026-12-20-sources.tsv)
accounts for its 50 unresolved files. Each row names a consumer or explains
the boundary and identifies what remains uncertain. Rows can share a consumer.

The [mapping inventory](2026-12-20-mapping.tsv) retains the following separate
populations from the [December review](2026-12-12-source-review.md).

| Population | Rows | What remains to establish |
| --- | ---: | --- |
| Candidate outgoing packet names | 350 | Trigger, recipient, ordering and fields. This includes all candidates to avoid inferring which packet a recording exercised. |
| World tables | 101 | Which imported values reach gameplay and which are ignored. |
| Configuration groups | 34 | Effective defaults and build gates at each consumer. |
| Save and recovery families | 17 | Interruption, transfer, restart and rollback behavior. |
| Client data files | 16 | Field meaning and effects on the active patch. |
| Aura groups | 9 | Branches covering 74 previously unresolved numeric occurrences. |

A lead locates code to inspect. Packet leads include names, numeric opcodes,
declarations, imports and inline tests. For the two compressed packet names
the links point to the ordinary writers, and for chat restriction the link
points to a related refusal. Compression and the reachability of that notice
remain open. The account digest uses the name ACCOUNT_DATA_TIMES in Core.
World table leads use the first matching importer identifier. Other leads
include manual starting points. A dash means no lead was recorded. Neither a string match nor its absence decides gameplay behavior.
Of the 527 rows, 51 still lack a Core lead. These include 25 world tables,
12 client files, 12 configuration groups, one save family and one aura group.
The rows overlap and cannot serve as a completion percentage.

The four unresolved spell-effect IDs now have concrete paths. Compare
`Spells/SpellEffects.cpp:421–451,606–614,856–870` and `Objects/Player.cpp:12226`
with [Warsong pickup and return](../../module/src/battleground/warsong.rs)
for 23383/23384, [scripted effects](../../module/src/spell/cast/scripted_effect.rs)
for 27517 and [spirit healer interaction](../../module/src/native/gossip.rs)
and [the confirmation packet](../../module/src/native/death.rs) for 17251. Packet order
and rejection paths remain unverified. Firestone ranks still depend on active
spell data. Compare `Spells/SpellAuras.cpp:1148–1182` with
[import](../../importer/src/spell.rs) and [aura ticks](../../module/src/spell/scheduler.rs).

This review covers selected consumers. The earlier 18,805 candidate definitions
include inactive and unparsed code. We have no exhaustive function-level
comparison. Asset generation, historical migrations, older patches, security
internals and optional operator tooling remain outside the gameplay review.
No score, verification status or merge condition changed.
