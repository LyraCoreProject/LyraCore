# Active mover protocol for future samples

Freeze this opening in each new sample's rules before the first draw. The sample 1 scores, captures and rules stay unchanged.

1. Enter the world and receive the player's own CREATE (kind 2 or 3). On each such arrival send CMSG_SET_ACTIVE_MOVER (618 / 0x026a) with the full nonzero little-endian player GUID, eight bytes without a packed mask. Send it before cinematic completion (252), grants or actions. Apply this on the initial login and after reconnecting. The native fixture has one combined login.
2. On SMSG_NEW_WORLD acknowledge the world port as usual and send 618 on the new self CREATE. A near teleport gets its usual teleport acknowledgement. Its position update alone does not trigger 618. Other units and player value updates never count as arrival.
3. Retain login and opening packets separately from action replies. Apply and acknowledge each forced change immediately with the current player position and movement state. The movement orders below are part of the opening protocol throughout the session.

In the 1.12 client map, objectlayer/players.md identifies the self CREATE path 0x5debe0 → 0x5dea50. ui/gameui.md identifies control restoration at 0x4958a0, the GUID read at 0x4958c3 and the call at 0x4958d1. objectlayer/unitmovement.md follows 0x6006e0 to send at 0x6007ae. The trigger is arrival, including recreated players following a world port. The map gives no separate near-teleport trigger.

Use [install.py](install.py) once per fresh disposable checkout. Run `python3 install.py wire PATH_TO_RECORDER` after the recorder's adapter patches, before building it. Run `python3 install.py core PATH_TO_CORE` after generating the test transport, before compiling tests. Both consume [active_mover.rs](active_mover.rs) and [movement.rs](movement.rs). Keep sample 1 diagnostics on the original opening unless paired explicitly with a new reference. Do not apply this installation to a shared harness pin.

## Evidence

The recorder is an authenticated socket session. It lacks the bot object assigned by PlayerBotMgr.cpp:464–465. Player.h:1728,1985 distinguishes being a bot from controlling one's mover. MovementHandler.cpp:890 records the client's mover. Unit.cpp:6940–6951 and 7152–7290 select the movement path. Frozen Core already handles 618 in native/world.rs:1149 and native/motion_permit.rs:92–116.

A separate diagnostic recording of sample 1 spell 63 used recorder dc846e1489e94487084000d8e893c35abc3118c4 with the census adapter and the first 618-only installation. The recipe added permission to observe 226. Both captures passed the repeat check. The original first and repeat sent 766 at 2947 and 3021 ms. The new first and repeat sent 226 at 2932 and 2941 ms, both with counter 0. All four speeds were 14.0 and all four included 366, which remains a separate question. The Core installation has not run on the replay lane.

## Sample 1 inventory

The [inventory](movers.tsv) uses the character GUID in each header and checks the entire saved packet list including login. It covers both recordings for 98 spells and 100 creatures, plus the 85 saved object and 45 saved quest traces. It identifies exposure to a control-dependent branch, not proof of a changed packet except for spell 63. No matching player packets appeared in the saved object or quest traces. Missing captures give no evidence. The subsequent 618-only rerecordings are superseded. Do not use them as comparison inputs.

The speed opcodes 766, 767 and 768 correspond to force changes 226, 228 and 230. Root and unroot 794 and 772 correspond to 232 and 234. Non-player GUIDs are listed separately to avoid attributing a summon or NPC speed change to player control.

## Forced changes and immediate replies

The client map for 1.12.1 identifies the controller dispatcher at 0x603f90 → 0x602780 in objectlayer/unitmovement.md. It reads a packed GUID and u32 counter. The replies below use decimal opcodes. Send only for this player's own GUID. Do not answer a relayed or spline update.

| Change | Server → client reply | Tail after movement status |
| --- | --- | --- |
| Run, run back | 226 → 227, 228 → 229 | speed |
| Walk | 730 → 731 | speed |
| Swim, swim back | 230 → 231, 732 → 733 | speed |
| Turn rate | 734 → 735 | rate |
| Root, unroot | 232 → 233, 234 → 235 | none |
| Water walk, land walk | 222 → 720, 223 → 720 | 1.0, 0.0 |
| Feather fall, normal fall | 242 → 719, 243 → 719 | 1.0, 0.0 |
| Hover on, off | 244 → 246, 245 → 246 | 1.0, 0.0 |
| Knockback | 239 → 240 | none |
| Near teleport | 199 → 199 | special body below |

The client emits a raw little-endian u64 GUID, the echoed u32 counter, movement status and any listed f32 tail. The status starts with u32 flags and client time in ms, then x, y, z and orientation as f32 values. Retain the optional transport, swimming pitch, fall time, jump and spline elevation fields in client order. Use the login or new-world location until the player sends a movement update or is teleported. This recorder tracks reported positions. It does not simulate a trajectory between reports.

* collision/events.md tags 20–25 and 29–36, collision/walkmode.md and collision/replay.md give the speed, mode and root pairs. The emitter at 0x600860 uses 0x6009b0 to decide which nine replies carry the trailing float. Toggle values are floats, including water walking.
* collision/knockback.md describes the 0x6179c0 launch. Set the falling bit and insert the four incoming floats in order 4, 1, 2, 3 into the jump part of the status, preserving the vertical speed sign.
* collision/teleport.md and objectlayer/moveemitter.md at 0x60e25a give the exception. Apply the destination first, then send just the raw GUID, counter and client time. No movement status follows. The existing world port handshake remains separate.

Earlier 618-only recordings lacked these acknowledgements. In particular, creature 94 sent 232, then 794 after the acknowledgement deadline, then 234 and 772. Unit.cpp:6636–6681 and 6722–6730 explain the delayed enforcement. Those packets describe an unresponsive client and do not establish a Core discrepancy.

### Proof on the reference server

| Draw | First | Repeat | Replies sent by adapter | Timeout 794 or 772 |
| --- | --- | --- | --- | --- |
| Spell 63 | 226 at cast +2926 ms | 226 at cast +3021 ms | 227 echoing counter 0 both times | Neither |
| Creature 94 | 232 at pressure +5643 ms, 234 at loot +623 ms | 232 at pressure +4518 ms, 234 at death +1536 ms | 233 echoing 0 and 235 echoing 1 in both | Neither |

Spell 63 passed the repeat comparator. Creature 94 had 63 rule differences and zero data differences across the entire encounter. Its two independent root and unroot sequences both prove the acknowledgement behavior. Neither reference is evidence of the Core hook working. The native installation passed source staging and parsing. The next combined build must prove it on 63 first.

Use a fresh checkout for the updated installer. Its movement handler replaces the earlier 618-only setup. It processes orders during login and during actions and suppresses duplicate replies from the runner by opcode, GUID and counter. Force packets use the same code in both transports. The recorder's decoder also accepts 228 as a speed packet. No pinned harness revision is changed.
