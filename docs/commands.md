# Chat commands

This page lists every chat command that works and who can use it. Each one was sent to a Realm running
the 0.1.0 Release, and the replies quoted here are the ones it gave. 0.2 has the same commands.

- **Where to type:** in **Say**, starting with a single dot. Commands for every player also accept
  `!`, as in `!server info`. Alpha Test Tools and staff commands need the dot.
- **Arguments:** replace capitals with your values. Brackets mean optional. For `on/off`, type `on`
  or `off`. Keep the quotes around a Guild name.
- **GM levels:** each level includes the commands of the levels below it. The Operator gives them.
  `lyracore character gm NAME true` gives the Account of the Character `NAME` level 3, and `false`
  gives it level 0. [Create an account](./quickstart-release.md#5-create-an-account) says what
  level 3 allows. For any other level, see [Set another GM level](#set-another-gm-level).
- **Alpha Test Tools:** to turn them off, see the
  [release notes](./release-notes-0.2.md#what-does-not-work-or-not-yet).

## What `.commands` and `.help` show

`.commands` and `.help` print the vMaNGOS command table, filtered by your Account's GM level. That
table is not the list on this page:

- It names commands that LyraCore does not run. `.help account` lists `lock`, for example. In Say,
  `.account lock` replies `permission denied` at GM level 0 and `unknown command: .account` at GM
  level 3. `!account lock` replies `There is no such command`.
- It leaves out some commands that work, including `.speed` and `.tele`.
- It lists `kick` and `ban`, and LyraCore has no chat command for either. An Operator bans an Account or
  ends its session with SQL:
  [Ban an Account or end its Session](./native-operations.md#ban-an-account-or-end-its-session).

## Every player

| Command | Effect or reply |
| --- | --- |
| `.account` | Shows your Account's GM level. |
| `.account cleardata` | Clears saved client data. Replies `Saved account data cleared.` |
| `.commands` | Lists command names from the in-game help table. |
| `.help [TOPIC]` | Lists commands or looks up a topic. For example, `.help save` replies `There is no help for that command` even though `.save` works. |
| `.server info` | Shows the version, online and queued player counts, peak counts and uptime. |
| `.server motd` | Shows the message of the day. |
| `.gm ingame` | Lists visible staff online and whether they accept whispers. |
| `.wr [on/off]` | Shows or changes whether to block whispers from players outside your friends list. After a change, the new state appears followed by `Incorrect syntax.` Use `.wr` to confirm the change. |
| `.modify xprate RATE` | Sets your personal XP multiplier. The default Realm accepts only `1` below GM level 3. At level 3 or higher you can exceed that limit and change the selected online Character's rate. Clear your selection to change your own. |
| `.save` | Requests a save. Replies `Player saved.` |
| `.dismount` | Gets you off your mount. Otherwise replies `You are not mounted so you can't dismount.` |
| `.start` | Casts Stuck for 10 seconds to move you back to a safe spot. You may stay in place. |
| `.unstuck` | **Kills a living Character when the buff expires.** Requires Character level 10 or higher. The warning says that combat or casting cancels it. If unavailable, you see `You may not use the unstuck command at this time.` |

## Alpha Test Tools or GM level 1 and above

A new Account takes the Realm's setting for Alpha Test Tools, which starts on. With the tools off and
GM level 0, both commands reply `permission denied`. At GM level 1 or higher, both work even with the
tools off.

| Command | Effect or reply |
| --- | --- |
| `.speed MULTIPLIER` | Sets your movement speed. Values below `0.5` or above `10` stop at those limits. Use `.speed 1` for normal speed. |
| `.tele PLACE` | Moves you to an outdoor destination below, as in `.tele goldshire`. An unknown place such as `.tele nowhere` returns `unknown location: nowhere`. |

| Region | Values for `PLACE` |
| --- | --- |
| Elwynn Forest and Stormwind | `northshire`, `goldshire`, `stormwind` |
| Dun Morogh and Ironforge | `coldridge`, `kharanos`, `ironforge` |
| Teldrassil and Darnassus | `shadowglen`, `dolanaar`, `darnassus` |
| Westfall | `sentinel_hill` or `sentinelhill`, `westfall_coast` or `westfallcoast` |
| Durotar | `valley_of_trials`, `valleyoftrials` or `valley` |

## GM level 1 and above

| Command | Effect or reply |
| --- | --- |
| `.gm on/off` | Turns GM mode on or off for your Character. Your Account keeps its GM level. |
| `.gm visible on/off` | Hides your Character with `off` and shows it again with `on`. |
| `.god [on/off]` | Turns Godmode on or off. Omit the argument to toggle it. |
| `.whispers [on/off]` | Shows or changes whether you accept whispers from players. Players can see the setting with `.gm ingame`. |
| `.gps` | Shows your map number, X, Y, Z and orientation. |
| `.pos` | Same as `.gps`. |
| `.where` | Same as `.gps`. |
| `.level NUMBER` | Sets your Character's level from 1 to 60. A value of 99 gives level 60. |
| `.money COPPER` | Sets your total balance in copper. |
| `.additem ENTRY [COUNT]` | Puts an item in your bags by numeric item ID. The count defaults to 1 and is capped at 20. |
| `.heal` | Restores your health and power to full. |
| `.kill` | Kills the selected creature. Refusals include `no target selected` and `cannot kill a player`. |
| `.guild create [LEADER] "GUILD NAME"` | Creates a Guild led by the named online Character. Omit `LEADER` to use your selection or, with no selection, yourself. |
| `.xprate NUMBER` | Sets the XP multiplier **for the whole Realm**. Use a whole number from 1 to 20. |

## GM level 2 and above

For GM Tickets, `TICKET` means a ticket number or the submitting Character's name. Use a number
where the command says `NUMBER`. Examples of `CATEGORY` are `quest` and `item`.

| Command | Effect or reply |
| --- | --- |
| `.goname NAME` | Moves you to the named online Character. Targeting yourself gives `You can't teleport self to self!` |
| `.ticket list [CATEGORY]` | Lists open, unanswered tickets. |
| `.ticket onlinelist [CATEGORY]` | Lists unanswered tickets from players who are online. |
| `.ticket closedlist` | Lists closed tickets. |
| `.ticket TICKET` | Shows a ticket and marks it viewed. The display includes the staff comment and draft response. |
| `.ticket viewid NUMBER` | Views a ticket by number. |
| `.ticket viewname NAME` | Views a ticket by Character name. |
| `.ticket counter NUMBER` | Sets your place in the queue. Use `0` to start before the first ticket. |
| `.ticket next` | Views the next unanswered ticket. |
| `.ticket previous` | Views the previous unanswered ticket. |
| `.ticket reload NUMBER` | Requests a refresh. Replies `Ticket #1 added to reload list.` for ticket 1. |
| `.ticket notify on/off` | Changes your notification setting. At level 2 you see `Ticket notifications on.` but only level 3 and above receive notices. |
| `.ticket assign TICKET [STAFF]` | Assigns the ticket to you or to the named Character with GM level 2 or higher. |
| `.ticket unassign TICKET` | Removes the assignment. |
| `.ticket escalate TICKET` | Sends an unassigned ticket to the escalated list. |
| `.ticket comment TICKET TEXT` | Sets the staff comment on the ticket. |
| `.ticket response append TICKET TEXT` | Adds text to the draft answer without inserting a space or line break. |
| `.ticket response appendln TICKET TEXT` | Adds text followed by a line break to the draft answer. |
| `.ticket complete TICKET [TEXT]` | Adds any final text and delivers the answer in the player's ticket window. The ticket appears in the closed list once the player removes it. |
| `.ticket close TICKET` | Closes the ticket without sending an answer. |

## GM level 3 and above

| Command | Effect or reply |
| --- | --- |
| `.ticket escalatedlist [CATEGORY]` | Lists escalated tickets. |
| `.ticket response reset TICKET` | Clears the draft answer and keeps the staff comment. At level 2 this gives `Invalid ticket command.` |
| `.ticket delete NUMBER` | Permanently deletes a closed ticket. An open ticket gives `Close the ticket first.` |

## GM level 6 and above

`lyracore character gm` never gives level 6. The Operator sets it with SQL, as
[Set another GM level](#set-another-gm-level) shows.

| Command | Effect or reply |
| --- | --- |
| `.ticket togglesystem` | Switches ticket submissions off or on for the Realm. Replies `Tickets are now disabled` or `Tickets are now allowed`. |
| `.ticket reset` | **Deletes all closed tickets** and restarts numbering at 1. Requires an empty open queue. |

## Set another GM level

No `lyracore` command or chat command gives a level other than 3 or 0. The Operator writes the level
with SQL, in the project folder, with the Account name in capitals:

```bash
lyracore sql "UPDATE game_account SET gm_level = 6 WHERE username = 'NAME'"
```

`lyracore character gm NAME true` sets the Account back to level 3. To take GM commands away, use
`lyracore character gm NAME false`, not SQL. It also turns off GM mode and the other GM settings on
the Account's Characters.
