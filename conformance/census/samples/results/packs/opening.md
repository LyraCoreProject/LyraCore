# Active mover protocol for future samples

Freeze this opening in each new sample's rules before the first draw. The sample 1 scores, captures and rules stay unchanged.

1. Enter the world and receive the player's own CREATE (kind 2 or 3). On each such arrival send CMSG_SET_ACTIVE_MOVER (618 / 0x026a) with the full nonzero little-endian player GUID, eight bytes without a packed mask. Send it before cinematic completion (252), grants or actions. Apply this on the initial login and after reconnecting. The native fixture has one combined login.
2. On SMSG_NEW_WORLD acknowledge the world port as usual and send 618 on the new self CREATE. A near teleport gets its usual teleport acknowledgement. Its position update alone does not trigger 618. Other units and player value updates never count as arrival.
3. Retain login and opening packets separately from action replies. Record any movement acknowledgements separately. This change implements active mover selection only.

In the 1.12 client map, objectlayer/players.md identifies the self CREATE path 0x5debe0 → 0x5dea50. ui/gameui.md identifies control restoration at 0x4958a0, the GUID read at 0x4958c3 and the call at 0x4958d1. objectlayer/unitmovement.md follows 0x6006e0 to send at 0x6007ae. The trigger is arrival, including recreated players following a world port. The map gives no separate near-teleport trigger.

Use [install.py](install.py) once per fresh disposable checkout. Run `python3 install.py wire PATH_TO_RECORDER` after the recorder's adapter patches, before building it. Run `python3 install.py core PATH_TO_CORE` after generating the test transport, before compiling tests. Both consume [active_mover.rs](active_mover.rs). Keep sample 1 diagnostics on the original opening unless paired explicitly with a new reference. Do not apply this installation to a shared harness pin.

## Evidence

The recorder is an authenticated socket session. It lacks the bot object assigned by PlayerBotMgr.cpp:464–465. Player.h:1728,1985 distinguishes being a bot from controlling one's mover. MovementHandler.cpp:890 records the client's mover. Unit.cpp:6940–6951 and 7152–7290 select the movement path. Frozen Core already handles 618 in native/world.rs:1149 and native/motion_permit.rs:92–116.

A separate diagnostic recording of sample 1 spell 63 used recorder dc846e1489e94487084000d8e893c35abc3118c4 with the census adapter and this installation. The recipe added permission to observe 226. Both captures passed the repeat check. The original first and repeat sent 766 at 2947 and 3021 ms. The new first and repeat sent 226 at 2932 and 2941 ms, both with counter 0. All four speeds were 14.0 and all four included 366, which remains a separate question. The Core installation has not run on the replay lane.

## Sample 1 inventory

The [inventory](movers.tsv) uses the character GUID in each header and checks the entire saved packet list including login. It covers both recordings for 98 spells and 100 creatures, plus the 85 saved object and 45 saved quest traces. It identifies exposure to a control-dependent branch, not proof of a changed packet except for spell 63. No matching player packets appeared in the saved object or quest traces. Missing captures give no evidence. Nineteen affected draws exceed a handful, so only the requested proof was rerecorded.

The speed opcodes 766, 767 and 768 correspond to force changes 226, 228 and 230. Root and unroot 794 and 772 correspond to 232 and 234. Non-player GUIDs are listed separately to avoid attributing a summon or NPC speed change to player control.
