# Scripted checks in the original client, 28 December 2026

A script drove two unchanged build-5875 clients through 13 Behaviors. Nine scripts cover them. The final
version of each script ran at least five times on the Reference Server and five times on LyraCore. Every one
of these runs passed.

- **LyraCore:** Release 0.1.0, core commit `c267656731ef94d2553cd42fe69f7e7dafbd090a`.
- **Reference Server:** vmangos `d9173eca3ea08dd985c52dabbcc826898d1d0b77`.
- **Clients:** build 5875 under Wine, two Accounts, one Human Warrior each.

## How it works

A relay stands between the client and the server. It gives Lua commands to an addon and removes them from
the traffic, so the server sees only what the client sends. The scripts call the same Lua functions that
the client's windows call. They use a real mouse to open creatures and mailboxes.

A script checks the result in the receiving client: its interface, its messages, or the update fields that
it received. The packets of each run were also compared with the Behavior's ledger entry. On both servers,
the runs held every request and every reply that the entry lists.

## Results

| Behavior | What the script did |
|---|---|
| `actions/stand_state` | Sit, stand, sleep, kneel. The other Character receives each stand state. |
| `auctions/auction_house` | Post, list, bid, buy out and cancel an auction. The buyer, the bidder and the owner get their items and money by mail. |
| `channels/channel_membership` | Join, list, kick, ban, unban, invite and leave. A Character that was put out no longer reads the channel, and a banned one cannot join again. |
| `chat/chat_emotes` | A named emote (/wave), a text emote (/e), and the raw emote that the client sends by itself after a bid. |
| `groups/party_leadership` | Choose free for all, then a master looter, then hand over the lead. The other member sees each change. |
| `groups/raid_management` | Convert to a raid, move a member to another group, swap two members, promote an assistant, set a raid icon, run a ready check, ask for saved instances. |
| `inventory/equipment_display` | Hide and show the helm and the cloak. The other Character receives each change. |
| `mail/mail_delivery` | Send money, an item, an item with a price on delivery, and words only. Collect the money and the item, pay the price, copy the words into the bags, return a letter. |
| `mail/mailbox` | List, read and delete letters. The client asks for the next delivery time by itself. |
| `social/who_search` | Search by name, zone, class, race and level. A filter that matches finds the Character, and a class, race, level or guild that does not match hides it. Neither Character had a guild, so no guild filter matched. |
| `support/gm_tickets` | Ask for the ticket status. Submit, read and update a ticket, read it after a new login, delete it. |
| `trade/direct_trade` | Trade five cloth for money. Take an accept back and accept again. Cancel a trade: nothing changes hands. Trade with a Character that ignores the other or blocks trades: the client shows the refusal. |
| `world/time_and_played` | Ask for the time played. The answer holds the total and the time at this level. |

## Limits

- The checks ran on Release 0.1.0. They say nothing about a later change to these Behaviors.
- Set-up commands placed the Characters and gave them money and items.
- Both Characters are Human Warriors, so nothing here covers the other faction, races or classes.
- The channel, mail and auction checks used one language and one auction house.
- Known gaps and Deliberate Deviations in these entries stay as they are.
- The client drew about six pictures a second, so the checks do not judge animation or short delays.
