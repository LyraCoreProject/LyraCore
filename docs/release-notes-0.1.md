# LyraCore 0.1 release notes

LyraCore is a World of Warcraft 1.12.1 server written in Rust on
[SpacetimeDB](https://spacetimedb.com/). 0.1 is its first bundled binary Release: one archive with
everything a Realm needs, so you install no compiler and no database. You connect with an unmodified
1.12.1 client, build 5875.

This is an early release for your own machine, or a home network of people you trust. Do not host a public
Realm with it. You can expect missing and wrong behavior. A Realm can move to a later 0.1 release, but
not to 0.2.

To install it, follow [Run the Official Release](./quickstart-release.md).

LyraCore is not affiliated with, endorsed by or sponsored by Blizzard Entertainment, Inc. World of
Warcraft is a trademark of Blizzard Entertainment, Inc. LyraCore ships no game client and no game
files: you need your own 1.12.1 client.

## What is new in 0.1.1

**Update before 10 January 2027.** On that day at 14:28 UTC a clock counter in the server starts again
from zero. On 0.1.0, patrols and wandering creatures can then stand still until you restart the Realm.
0.1.1 fixes this.

To move a Realm from 0.1.0, [install 0.1.1](./quickstart-release.md#1-install) and run `lyracore update` in
the project folder. Accounts, Characters and the imported world stay. The update first makes a copy of the
data. Restoring that copy is [the only way back](./native-operations.md#going-back-to-010) to 0.1.0.

### Running a Realm

- `lyracore update` moves a Realm to a later 0.1 release, and puts the data back if that fails.
- Each project folder keeps the Release that it was made with. A newly installed Release no longer stops
  your other Realms from starting.
- With the new [systemd service](./quickstart-release.md#replace-the-service-from-010), a Realm starts again
  after a crash. An existing service needs one change by hand.
- `lyracore status` and the log warn before the disk is full. The Host deletes old Module logs and
  unfinished snapshots itself. The [disk policy](./operations/disk-policy.md) has the steps to recover.
- Old auction receipts are deleted after 30 days. You can also set how many days to
  [keep the logs](./native-operations.md#limit-the-age-of-transaction-logs) of auctions, mail and trades.
- `lyracore account create` refuses a name that exists. In 0.1.0 it replaced the password without a warning.
- A start keeps the name, type and time zone that you gave the Realm. In 0.1.0 each start set them back.
- After a change of the time zone or a reboot, the CLI still recognises its own Realm.
- The log names Characters that move in a way the game does not allow, once a minute for each. The Realm
  does not refuse the movement.
- The [LAN guide](./lan-play.md#battlegrounds-with-a-small-group) says how a few players can start a
  battleground.

### Speed

Measured on an 8-core server with the full world. The figures are the processor time that the Host uses
in each second.

| Players | 0.1.0 | 0.1.1 |
| --- | --- | --- |
| Nobody online | 387 ms | 5.5 ms |
| One player who stands still | 448 ms | 81 ms |
| 20 players who move | 546 ms | 163 ms |

With nobody online, patrols and other creatures stand still. They continue when a player comes near.

- When 50 players reconnect at once, the longest wait of a player who stayed fell from about 1.5 s to
  0.05 s.
- A level 60 Character with 3,000 finished quests enters the world in 15 ms instead of 31 ms.
- A start of the Realm places all creatures in 8 s instead of 10 s.

Collision data takes about 690 MB less memory after a new `lyracore import`. An update alone does not
change it. A new import removes most edits that you made with the World Editor.

### Fixes in the game

- `lyracore import` uses a tested world snapshot, so the last escorts in Wailing Caverns and Gnomeregan
  work again. A Realm with the broken snapshot needs
  [a new import](./importing-the-world.md#an-escort-in-wailing-caverns-or-gnomeregan-does-not-start).
- In Gnomeregan, Blastmaster Emi Shortfuse no longer dies in their own explosion.
- Unarmed hits do the damage that the character sheet shows.
- Totems no longer dodge, parry or block.
- Lady Sylvanas keeps her distance for five seconds after Fade.
- After the Ring of Law in Blackrock Depths, the Arena Spoils chest stays for one minute instead of five
  seconds.
- A guild or party message sent just before a logout reaches the other members.
- A player whose connection dies leaves the world within 90 seconds.

### Packages

- A Package can change which spells trigger an imported proc.

## What you need

- Linux x86_64 with glibc 2.35 or newer, such as Ubuntu 22.04 or Debian 12. There is no macOS or
  Windows build. On Windows you can run the Linux Release in WSL2, but we have not tested that route
  yet. See the [Windows guide](./windows.md).
- OpenSSL 3 or newer and `ps` to start a Realm, and Python 3 for the world import.
- WebKitGTK 4.1, only if you use the World Editor. `lyracore editor` names the package if it is
  missing.
- Your own 1.12.1 client. LyraCore ships no game client and no game data.
- 20 GiB of free disk to start with. The installed Release takes about 390 MB of its own.
- 8 GiB of memory is enough, also during the import.
- About 15 minutes for the full import on 8 cores, and longer on fewer. It reads your client's
  `Data/` folder and downloads the vMaNGOS world database.

From 0.1.1, `lyracore import` takes the vMaNGOS snapshot of 26 November 2026, which GitHub keeps until
24 February 2027. In 0.1.0 it took the newest snapshot, which `lyracore import --latest` still does.
Newer snapshots break the last escorts in Wailing Caverns and Gnomeregan. If yours do not start,
[import the world again](./importing-the-world.md#an-escort-in-wailing-caverns-or-gnomeregan-does-not-start).
[Importing the world](./importing-the-world.md#keep-your-copy-of-the-snapshot) explains how to keep the
snapshot for later.

## What works

A script played twelve paths on a full imported world, against a release candidate. Later changes
touched the world import, the installer, the Package tools and the World Editor, not the rules of
play. The last candidate before the release then passed a shorter walk of three of these paths, with
78 steps and no failure. In the full walk's final runs 825 steps passed and none failed. For 178 of
those steps an Operator helped to set up the situation, for example with a teleport, a level or an
Item. Two steps in the Deadmines failed at their first attempt, after the Character died in a fight,
and passed when the script ran the path again.

| Path | What the script did |
| --- | --- |
| First session | Create a Character, enter the world, log out and come back |
| First level | Take, finish and turn in the first quests in Northshire; fight, loot and sell to a vendor |
| Race starts | Play a new Warrior of each race through a starting quest and up to level 2 |
| Class progression | Train a Warlock, spend and reset talents, command an Imp, reconnect |
| Two players | Group, share a quest, roll for loot, chat, form a guild, use a meeting stone |
| Travel and death | Bind at an inn, fly, take a zeppelin, use a Hearthstone, die and recover |
| Economy | Trade, send mail with and without cash on delivery, bid, buy out and cancel auctions |
| PvP | Duel, make an honorable kill, queue for and play battlegrounds |
| Dungeon and raid | Fight in the Deadmines, wipe and retry; kill two bosses in Zul'Gurub and keep the raid save |
| Object use | Click doors, chests, levers and other objects at landmarks |
| Support | Submit and answer a ticket, kick a player, ban and unban an Account |
| Permission sweep | Try staff actions from a normal Account and check that they are refused |

The script speaks the client's protocol and checks what the server sends back. It does not draw
anything, so it says nothing about how the game looks. It covers the classes, quests, bosses and
objects it visits and no others. An Operator's commands helped to kill the raid bosses, so that path
tests entry, saves and boss state, not raid difficulty. With fewer than 20 players on each side the
script only joins and leaves the queue for Alterac Valley.

You can add and change spells, and add scripts, with [Packages](../packages/README.md). A Package cannot
add or change quests, Items or creatures this way. Only Rust code in a Package can do more on the server, and the
Official Release refuses a Package that contains Rust code. For that you need a
[Source Checkout](./quickstart-source.md), which can build a Custom Release.

[Live reload](./development-reload.md) of Rust code also needs a Source Checkout. In the project
folder of a Release, `lyracore dev watch` is refused.

Write scripts in TypeScript. Lua script files still build in 0.1 and will be removed in 0.2.

The Release contains the [World Editor](./world-editor.md). With `lyracore editor` you can edit
spawns, items, creatures and spells on your running Realm. A new `lyracore import` removes most of
those edits.

## What does not work, or not yet

- **It is not verified against vMaNGOS.** We use vMaNGOS as the reference to find gaps, and we have
  not shown that the two behave alike. The [Feature Ledger](../conformance/README.md) records the
  gaps we know about, by system.
- **Dungeons and raids are uneven.** The import brings in the available instance content, but some
  encounters have no gameplay support yet.
- **You can update only inside 0.1.** From 0.1.1, `lyracore update` in the project folder moves a Realm
  to a later 0.1 release. From 0.1.0 it takes two steps:
  1. [Install the newest Release](./quickstart-release.md#1-install). The Realm can stay up.
  2. Run `lyracore update` in the project folder.

  Accounts, Characters and the imported world stay. If the update fails, it puts the data back.
  [Update the Realm](./quickstart-release.md#update-the-realm) has the details. A Realm made with a
  build before 0.1.0 cannot be carried over, and a 0.1 Realm cannot move to 0.2.
- **A Realm has one Shard.** Split Realms, with several Shards, are not supported in 0.1.
- **It is not safe for a public Realm.** A modified client can cheat its movement, because the Module
  records impossible movement but does not refuse it. One player can slow the Realm for everyone,
  because only logons and chat have limits. Traffic is not encrypted beyond the client's own
  packet headers, so others on the network can read chat and mail. Never expose the HTTP, logon or
  world port to the internet. Read [Security](./lan-play.md#security) before you let another machine
  in.
- **Debug commands are compiled in.** They can change Characters and the world, and each one requires
  the Operator's identity. The HTTP port they use, 3000 unless you chose another one, listens on your
  own machine only. It refuses web pages on other sites, and only the Operator can create a database
  through it. Other users of the same machine can still connect to it, so do not run a Realm on a
  machine you share with people you do not trust.
- **A new Account can use `.speed` and `.tele` unless you turn that off.** These Alpha Test Tools let
  any player run faster and teleport to a fixed list of outdoor places. A Realm setting, on at first,
  decides whether a new Account gets them. To create Accounts without them, run this in the project
  folder first:

  ```bash
  lyracore sql "UPDATE game_alpha_test_tools_enrollment SET enabled = false WHERE id = 0"
  ```

  This changes only Accounts that you create afterwards. Accounts that exist keep what they have. If
  you turn the setting on again, an Account created while it was off stays without the tools.

  To take the tools from every Account that exists, run:

  ```bash
  lyracore sql "UPDATE game_account SET alpha_test_tools = false WHERE alpha_test_tools = true"
  ```

  To take them from one Account, run these, with the Account name in capitals:

  ```bash
  lyracore sql "SELECT id FROM game_account WHERE username = 'NAME'"
  lyracore sql "UPDATE game_account SET alpha_test_tools = false WHERE id = <id>"
  ```

  Both changes work at once, also for players who are online. A speed that a player has already set
  can last until the Character logs out. An Account with GM level 1 or higher can use `.speed` and
  `.tele` even without the tools.
- **Staff commands need a GM level.** `lyracore character gm NAME true` sets the Account of the
  Character `NAME` to GM level 3, and `false` sets it to 0. Some commands need level 6, which you
  [set with SQL](./commands.md#set-another-gm-level). [Chat commands](./commands.md) lists the level
  that each command needs.
- **The World Editor window can stay blank.** We saw this on one Linux desktop: KDE on Wayland with
  an NVIDIA card and WebKitGTK 2.54.1. The window opens and shows nothing. The Realm is not affected,
  and we have not yet confirmed the cause. The same build draws correctly in our tests on Linux
  without an NVIDIA card, with WebKitGTK 2.54.1 and 2.54.5, on X11 and on Wayland.
- **The player limit is not measured.** Creature updates are scheduled every 125 ms. With 20 players
  moving and fighting on a full world they ran on schedule, and one update took 39 ms at the median
  and 64 ms at the 95th percentile. We have not tested more players than that.
- In Stormwind, a pet can stop at a wall and fall far behind its owner
  ([#2189](https://github.com/LyraCoreProject/LyraCore/issues/2189)).
- Holiday fireworks shows do not launch rockets.

## What a restart does

On a full world a restart takes about 11 seconds to rebuild the world and place about 50,770
creatures. Players could connect between 24 and 51 seconds after the process started.

**Characters keep what they own.** Money, Items, experience, quest progress and anything else a
player gains or spends is saved at once, and so is a death or a change of map. Position inside a
map, health and power are saved periodically. After a crash they return to the last save. The
first save comes 30 to 90 seconds after login and the next ones every minute. `lyracore stop` saves
everybody first. If the Host does not confirm that it saved every Character, the command says so, names
the log to read and exits with status 1.

The downtime costs a player nothing on buffs, timed Items, timed quests or rest. Auctions, mail, raid
resets and spell cooldowns keep running while the Realm is down.

**The world starts again from its spawn data.**

- Creatures stand at their spawns with full health. A dead creature stays dead until its respawn
  time.
- Loot on creature corpses is gone. If a player had won an Item and could not carry it, it arrives by
  mail. Open loot rolls end without a winner.
- Duels and battlegrounds end. Nobody gets the Deserter debuff.
- Every Instance is unloaded, and the next Character to enter loads it fresh. Killed bosses stay
  dead and finished encounters stay finished. An encounter in progress starts over, and a partly
  looted dungeon chest is full again.
- Summoned creatures and objects are gone, vendors have full stock and world PvP is neutral.
- A Game Event that you started or stopped by hand returns to its calendar. Scripted events keep what
  you set.
- Uptime and the peak player count start from zero.

[What a restart ends](./native-operations.md#what-a-restart-ends) has the full rules.

## Disk use and snapshots

Creature movement, fights and other simulation state now stay in memory. With nobody online, that cut
the history a full-world Realm writes from about 880 kB/s to about 68 kB/s.

The Host takes snapshots of the database while the Realm runs. Each one paused the Realm for 7 to
18 ms in our measurements. The Host keeps the two newest and removes older history itself, but not
the daily Module logs. The [disk policy](./operations/disk-policy.md) says how to keep all history.
Snapshots on the same disk are not backups, so keep your own.

## Where LyraCore differs from vMaNGOS on purpose

These are the deliberate differences a player or an Operator is most likely to notice. The Feature
Ledger lists all of them under `deliberate_deviations`.

- A quest's reward spell is delivered even if the player logs out, dies or the Realm restarts before
  its cast ends. An Item it creates that does not fit in the bags comes by mail.
- An Item that a player won in a loot roll but could not take is mailed when the corpse goes. When a
  Greed winner who is online has no room, the Item is free for every looter, as on vMaNGOS.
- A player can take a failed quest again without abandoning it first.
- A ghost can enter Blackrock Depths or Blackrock Spire to reach a corpse in Molten Core or Blackwing
  Lair.
- Raids reset at 04:00 UTC on a fixed calendar. Seven-day raids reset on Thursdays.
- Honor updates within a minute after midnight, UTC by default, without a restart.
- An equipped Item cannot be put up for auction. An Item that has used some of its charges cannot be
  mailed or auctioned.

## Licences

LyraCore's own programs and Module are under MIT or Apache 2.0, at your option. A Release also
contains the work of others:

- **SpacetimeDB 2.14, modified by LyraCore.** SpacetimeDB is under the
  [Business Source License 1.1](https://github.com/clockworklabs/SpacetimeDB/blob/v2.14.0/LICENSE.txt),
  which is not an open source licence. Its Additional Use Grant says:

  > You may make use of the Licensed Work provided your application or service uses the Licensed
  > Work with no more than one SpacetimeDB instance in production and provided that you do not use
  > the Licensed Work for a Database Service.
  >
  > A “Database Service” is a commercial offering that allows third parties (other than your
  > employees and contractors) to access the functionality of the Licensed Work by creating tables
  > whose schemas are controlled by such third parties.

  If you run a Realm for others, read the licence. A Release has it in
  `licenses/SpacetimeDB-LICENSE.txt`.
- **Bun and the World Editor (Meld).** Each is under its own licence.

The folder `licenses/` in a Release lists the Rust crates and npm packages by name and version. It
holds the licence texts of the native libraries and the World Editor's own notices, and says where
the source of the copyleft parts is. Bun is included as its upstream binary, with its own licence
file. We do not claim a complete list of what that binary contains.

The files [`native-host/*.patch`](../native-host) in this repository contain SpacetimeDB source,
which stays under the Business Source License. Three of them also contain Cranelift and Wasmtime
source, which stays under Apache 2.0 with the LLVM exception.

## Report a problem

Look in [Troubleshooting](./troubleshooting.md) first. Then open a
[GitHub issue](https://github.com/LyraCoreProject/LyraCore/issues) with:

- the Release version, which is part of the folder name under `~/.local/share/lyracore/releases/`;
- what you did, what you expected and what happened, with the exact error text;
- the output of `lyracore status` and the lines around the failure from `lyracore logs`;
- the World Profile you imported and the snapshot commit from `World Source findings`, if the
  problem is in the world;
- your Linux distribution, and the client build if a client was involved.

Remove passwords and anything else private from logs before you post them.

Report a security problem in a private message to a maintainer on the
[LyraCore Discord](https://discord.gg/Gakp3XF3D4), never in a public issue.
[`SECURITY.md`](../SECURITY.md) says what counts as one.
[Getting help](../SUPPORT.md) says what we support. LyraCore is maintained by a few people in their
spare time, so an answer can take a while.
