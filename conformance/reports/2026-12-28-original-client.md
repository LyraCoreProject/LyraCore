# Scripted checks in the original client, 28 December 2026

A script drove two unchanged build-5875 clients through 13 Behaviors. 12 of them pass and are `verified`.
Raid management fails on LyraCore and stays `unverified`.

Nine scripts cover the 12 entries. Each passed five of five runs on LyraCore. On the Reference Server eight
passed five of five, and `letters.py` passed four of five. In the other run the Character stood too far from
the mailbox after a new login, so the script could not open it. The raid script passed five of five on the
Reference Server. On LyraCore it failed twice in the same step and was stopped.

- **LyraCore:** `main` at `b82d3b3657e1b7fba5cec614c39dc944f283fe31`, on the world data of Release 0.1.0.
- **Reference Server:** vmangos `d9173eca3ea08dd985c52dabbcc826898d1d0b77`.
- **Clients:** build 5875 under Wine, two Accounts, one Human Warrior each.

## How it works

A relay stands between the client and the server. It logs in for the client, gives Lua commands to an addon
and removes them from the traffic. It also asks the server for the names of creatures near the Character.
Everything else that the server receives comes from the client. The scripts call the same Lua functions
that the client's windows call. They use a real mouse to open creatures and mailboxes.

A script checks the result in the client that must show it: its interface, its messages, or the packets
that it received. After the runs, the packets were compared with the requests and replies that each entry
lists. On both servers none was missing. Most entries list no replies.

## Review

An agent that wrote neither the scripts nor the LyraCore code reviewed them. For each part of a scope, it
named the step that fails when LyraCore is wrong. The first review accepted four entries and found a part
without such a step in nine. The scripts got the missing steps, and the same reviewer read the new version.
The runs in this report are from after the last change.

## Results

| Behavior | Scripts | What the script did |
|---|---|---|
| `actions/stand_state` | `character.py` | Sit, stand, sleep, kneel. The other Character receives each stand state. |
| `auctions/auction_house` | `auction.py`, `bids.py` | Post, list, bid, buy out and cancel an auction. The buyer gets the item by mail. After a cancelled auction, the owner gets the item back and the bidder gets the exact bid back. |
| `channels/channel_membership` | `social.py` | Join, list, kick, ban, unban, invite and leave. The other member sees a Character join and leave. A Character that was put out no longer reads the channel, and a banned one cannot join again. |
| `chat/chat_emotes` | `social.py`, `bids.py` | A named emote (/wave), a text emote (/e), and the wave that the client sends by itself after a bid. The other Character receives each. |
| `groups/party_leadership` | `group.py` | Choose free for all, then one master looter, then the other, then hand over the lead. The other member sees each change and who the master looter is. |
| `groups/raid_management` | `raid.py` | Convert to a raid, move a member to another group, swap two members, promote an assistant, set a raid icon, answer "not ready" to a ready check. Then a boss dies, and the raid information must show the saved raid with its number and reset time. **This last step fails on LyraCore**, see below. |
| `inventory/equipment_display` | `character.py` | Change the preference to hide the helm and the cloak. The other Character receives each change. Neither Character wore a helm or a cloak. |
| `mail/mail_delivery` | `mail.py`, `letters.py` | Send money, an item, an item with a price on delivery, and words only. Collect the money and the item, pay the price, return a letter with its money. Copy the words into the bags and read the copy. |
| `mail/mailbox` | `mail.py`, `letters.py` | List, read and delete letters. After a new login the deleted letter is gone and the read letter is still read. The client shows new mail only while a letter is unread. |
| `social/who_search` | `social.py` | Search by name, zone, class, race, guild and level, with one search that finds the Character and one that does not for each filter except the name. The result shows its guild, level, race, class and zone. |
| `support/gm_tickets` | `ticket.py` | Ask for the ticket status. Submit, read and update a ticket, read it after a new login, delete it. |
| `trade/direct_trade` | `trade.py` | Trade five cloth for money. Take the cloth out of the offer and put it back. Take an accept back and accept again. Cancel a trade, and accept one that has no room in the bags: cloth and money stay where they were. Trade with a Character that ignores the other or blocks trades: the client shows the refusal. |
| `world/time_and_played` | `character.py` | Ask for the time played twice. The total and the time at this level both grow by the time between the two questions. The total goes on after a new login. |

## What fails on LyraCore

A Realm restart postpones the Raid Reset. The checked Realm had missed its reset time after several
restarts. The boss died, but the client's raid information stayed empty. The entry
`groups/raid_management` holds this as a known gap.

## Limits

- The checks say nothing about a later change to these Behaviors.
- Set-up commands placed the Characters, gave them money, items and levels, made the guild, and killed the
  boss. They also skipped the hour that a letter with an item waits. On the Reference Server the receiver
  enters the world again for that, and on LyraCore it does not.
- Both Characters are Human Warriors, so nothing here covers the other faction, races or classes.
- The channel, mail and auction checks used one language and one auction house. No step checks what a
  seller earns from a sale.
- Known gaps and Deliberate Deviations in these entries stay as they are.
- The client drew about six pictures a second, so the checks do not judge animation or short delays.
