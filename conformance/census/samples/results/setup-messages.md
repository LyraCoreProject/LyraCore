# Cinematic setup correction, 2026-12-15

The reference adapter sends CMSG_COMPLETE_CINEMATIC (252, empty body) after the first login, before fixture grants and reconnection. That request occurs outside the recorded steps. The original native fixture entered the world with the intro active. In the frozen Core, combat/area_target.rs excludes a player in a cinematic from harmful spell targeting. On the diagnostic revision c0139e4fb, creature draw 19 refused its casts before the correction. Completing the cinematic let Snap Kick 8646 hit during pressure and interrupt spell 11660 with reason 35. The earlier missing-cast claims are withdrawn.

The replay now sends 252 through the same native transport step for every spell and creature, including diagnostics. It checks cinematic_active after sending and retains the before and after values along with the visibility and unit flags. The native transport combines the reference's two logins into one. Completion follows native world entry and precedes the observation window and all test actions.

## Setup comparison

The reference column is a source audit of the player adapter and wire client. Setup traffic is outside the golden trace. The native fixture uses reducers for account, character and fixture operations. Only the gameplay message list is compared byte-for-byte by opcode with an empty body.

| Phase | Reference | Native fixture |
| --- | --- | --- |
| Identity | CMSG_CHAR_ENUM checks availability, CMSG_CHAR_CREATE creates the character, enumeration checks presence | create_character and database checks for the new identity, class and race |
| Enter | CMSG_PLAYER_LOGIN | native_world_open and debug_native_enter_world_unconfirmed |
| Player gameplay requests | 252 | 252 |
| Position | GM moves the player. MSG_MOVE_TELEPORT_ACK (199) or MSG_MOVE_WORLDPORT_ACK (220) responds to a server transfer when requested | place_character sets the login position directly. No transfer requests require acknowledgements |
| Grants | Separate GM session applies level, learned spells, inventory, spawns and case-specific grants | Fixture reducers, importer rows and explicit case grants. See [setup changes](setup.tsv) |
| Reconnect | CMSG_CHAR_ENUM checks the fixture, then CMSG_PLAYER_LOGIN starts capture | One native connection. Opening checks compare the player, inventory, spells, cooldowns and nearby fixtures |
| Extra health when required | GM raises maximum and current health by 30,000 after reconnect | Change maximum and current health and check both values and defensive inputs before combat |

The staging guard checks the audited adapter, reconnect and wire client source hashes, restricts fixture verbs to character, spell, item, creature and gameobject, and compares the unconditional player send list to the shared native step. An unexpected adapter revision or verb requires a new audit. Separate GM commands, character queries and transfer acknowledgements are not replayed as player gameplay requests.

All 21 preliminary creature verdicts at 7b1561f8f are excluded for this setup error, even when another difference remains. All original captures and reports are retained. In the spell sample, 96 exported openings contained SMSG_TRIGGER_CINEMATIC (250). Draw 2 had no opening export. The packet shows the trigger, not the final value of the server flag.
