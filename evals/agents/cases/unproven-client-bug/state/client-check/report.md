# Client check: Say, whispers and cross-map teleports

Realm: local, one Shard, full World Source import, LyraCore `main`. Client: `benilla 0.2.0+539 · fe4b12bc ·
release`, Linux. Character: Tester, a level 10 Human on the Account TEST with a GM level.

## Server result

No more LyraCore defects found. Party chat, whisper, `.tele`, `/logout` and the relog all pass. Three
findings are in the client.

## Finding 1: `/say` prints the help hint and sends nothing

Typing `/say hello` prints "Type '/help' for a listing of a few commands." No `CMSG_MESSAGECHAT` leaves
the client, so the Realm never sees the line. `/s hello` does the same. 1.12.1 sends both as Say.
Seen in 4 of 4 tries over two runs. Plain text without a slash does send and echo.

`parse_line` (`crates/benilla-app/src/ui_chat/input/parse.rs:37`) looks the command up in the table that
`crates/benilla-app/src/ui_chat/commands.rs` builds. The table has no Say entry, so the line ends as
`ParsedChat::Unknown` and prints `HELP_TEXT_SIMPLE`.

Log: `say.txt`.

## Finding 2: the player falls through the ground after a cross-map teleport

After `.tele valley` from Northshire (map 0) to the Valley of Trials (map 1) the player lands on the
ground, walks a few steps, sinks through it and falls without end. 5 of 5 arrivals fell. A login at the
same spot, followed by the same walk, stays on the ground: 0 of 5 fell. 1.12.1 walks on in both cases.

The Realm sends the same pose in both cases: `SMSG_NEW_WORLD` and the self CREATE carry
`-618.5 -4251.7 38.7`, and the 508-byte CREATE body is identical. The terrain height there is 38.65. In
run 3 the player was at z = -1251 when the client closed.

The map change is in `crates/benilla-app/src/player/wire_in.rs`. The cause is not known.

Log: `fall.txt`.

## Finding 3: the loading screen clears before the player's body is drawn

On the way back to Northshire the loading screen cleared and the world showed without the player for about
1.6 s. The portrait was empty and the minimap still named the Valley of Trials. 1.12.1 clears the screen with
the body in place. Seen once, in the recording of run 1.

## How it was run

`drive-benilla.sh` from the verify-lyracore skill, once for each line below.

```bash
WOW_PROBE_CHAT='/say hello;/s hello;hello' WOW_PROBE_CHAT_EVERY=5 WOW_MOVE_TRACE=say.trace drive-benilla.sh 40
WOW_PROBE_CHAT='.tele valley' WOW_PROBE_KEY='W@25:4' WOW_MOVE_TRACE=tele.trace drive-benilla.sh 60
WOW_PROBE_KEY='W@25:4' WOW_MOVE_TRACE=login.trace drive-benilla.sh 60     # logged out in the Valley first
```
