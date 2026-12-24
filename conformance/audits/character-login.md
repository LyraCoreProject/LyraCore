# Character login at d9173eca, build 5875

| Reference | Client result | Core path |
| --- | --- | --- |
| Player.cpp 208–209, 14963–14981, 19275–19291 and SpellEffects.cpp 2304–2320 | Each new proficiency bit sends 295 with its accumulated class mask during spell loading. | codec/item.rs login_proficiencies uses the 28 build spell grants. The captured warrior received nine packets. Their bodies were unavailable. |
| CharacterHandler.cpp 520–574, World.cpp 487 | 566, 521, friends 103, ignores 107, MOTD 150, conditional guild and corpse notices | native/world.rs send_login_sequence and native/social.rs login_lists. The default greeting includes the patch announcement. Local guild greetings and the reclaim delay use the login connection before the spellbook. Resurrection offers replay after entry. |
| Player.cpp 19107–19194 and CharacterHandler.cpp 574–605 | 542, 341, 253, 298, 297, 290, 66, second 297, first-login cinematic if enabled, then map entry | codec/entity.rs login_sequence_messages. World ports skip login-only state. |
| Player.cpp 4150–4186, 14637–14696, 15048–15071 | Equipment and inventory blocks before self in one update. Race, class, gender, appearance, faction, display, level, flags, health, powers and their maxima come from saved and recomputed state. | native/world.rs player_descriptor, native/view.rs entity and codec/entity.rs build_unit_create_object. Passenger transport precedes rider. |
| Player.cpp 16858–16907, 20539–20619 and CharacterHandler.cpp 101 | Skill triplets follow saved traversal, with no SQL ordering guarantee. | native/book.rs uses creation grants and learned rows, modelling the captured libstdc++ layout. Both 13 and 14 line sequences reproduced. Other database plans may differ. |
| Player.cpp 14963–15071, StatSystem.cpp 80–178, 309–663 | Apply passives and equipment before deriving five stats, resistances, attack power, damage ranges, avoidance and crit. | character.rs, spell/effects.rs and native/world.rs. The level 60 human fixture lacked 20598, which multiplies 45 Spirit by 1.05 before truncation. |
| Player.cpp 6089–6174, 1487–1497 | Exploration uses the raw area flag even when linked zone supplies the name. | native/progression.rs sends saved words. The replay completed the cinematic on empty terrain after teleport, unlike the reference. Bit zero is valid. |
| CharacterHandler.cpp 605–685 | Post-map world states, corpse recovery, ghost form when dead, pet restore and stand correction | native/world.rs replay_features and native/death.rs. The owner descriptor adds quest slots, XP, rest, money, inventory links, talents, professions, combat bonuses, costs, honor, duel, tracking, ammo and release state. |

## First entry and return

[The matrix](login-matrix.tsv) covers 40 starting race and class pairs in World playercreateinfo. It lists the start map and zone, cinematic sequence and expected 295 count. Each class_masks entry contains an item class and its cumulative mask in first-login grant order. The 28 effect 60 tuples match build 5875 spell_template. Player.cpp 5728–5765 and 20611–20613 grant linked abilities as each skill is learned, then use the loaded skill map on return.

Player.cpp 16252–16268 saves base health and the active pool. Lines 15062–15071 restore those values after racial bonuses change the maxima. Hidden energy starts empty and fills on ordinary regeneration ticks. Lines 3717–3721 and 3746–3753 recast the default stance on spellbook load. Lines 7465–7511 and 7212–7214 apply weapon delay before triggered equipment spells. The login CREATE shows the weapon delay before the quiver haste update.

Record before CMSG_PLAYER_LOGIN (61). On a new character expect 250 with the race sequence before self CREATE. After self CREATE send 618 with the eight-byte player GUID, then empty 252 to complete the cinematic. Allow at least one whole second of played time to accrue and log out fully. Log in again with the same GUID and send 618 after self CREATE. The return should omit 250. CharacterHandler.cpp 577–584 checks total played time, Player.cpp 1265–1274 accrues seconds and MiscHandler.cpp 914 handles 252.

Run `python3 conformance/audits/login_decode.py TRACE` on each harness JSON or raw JSONL sidecar. Keep packet order and both reference runs. Use the harness for CREATEs and the sidecar for missing packet fields. A missing sparse CREATE word reads as zero.

## Returning quest fixtures

The 32 disclosed practice logins at `967b36056` cover six race and class pairs. The patch 10 greeting matches the recorded SHA-256. All 25 unmapped positions emitted stale 706 and 756 on that build. The seven positions with terrain resolved correctly. GridMap.cpp 1308–1315 and Player.cpp 6586–6607 require a resolved zone before sending either packet. The PvP bit in field 46 depends on the realm type as well as the zone. These fixtures need GameType 1 and the elapsed setup time for timed items. Recheck on a build containing `27c7227c0` before counting matches.
