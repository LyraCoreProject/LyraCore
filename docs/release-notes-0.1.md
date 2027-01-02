# LyraCore 0.1 release notes

LyraCore is a World of Warcraft 1.12.1 server written in Rust on
[SpacetimeDB](https://spacetimedb.com/). 0.1 is its first bundled binary Release: one archive with
everything a Realm needs, so you install no compiler and no database. You connect with an unmodified
1.12.1 client, build 5875.

This is an early release for your own machine, or a home network of people you trust. Do not host a public
Realm with it. You can expect missing and wrong behavior. A Realm can move to a later 0.1 release
and then to [0.2](./release-notes-0.2.md), and keeps its database.

To install it, follow [Run the Official Release](./quickstart-release.md).

LyraCore is not affiliated with, endorsed by or sponsored by Blizzard Entertainment, Inc. World of
Warcraft is a trademark of Blizzard Entertainment, Inc. LyraCore ships no game client and no game
files: you need your own 1.12.1 client.

## What is new in 0.1.2

### In the game

- Crowds cost far less server time. We put 301 moving players in one place on a two-core server, and the
  creatures around them still acted at full speed.
- Charge works beside walls and on low ledges. In 0.1.1 it said "No path" at most of those spots. It also
  starts your attack when you arrive.
- Pets keep up with you in Stormwind instead of running into walls. Most of this needs [a new import of the
  world](./updating.md#optional-import-again-for-pets-in-cities). Orgrimmar is better too, but pets still
  fall behind on [some of its streets](https://github.com/LyraCoreProject/LyraCore/issues/2211).
- Creatures no longer stop halfway along a patrol and stay there.
- Creatures that fly now patrol in the air. Some of them used to walk on the ground below their route.
- Raids reset on time. In 0.1.1, every restart of the Realm postponed the reset.
- You enter the world faster on a slow line. At 50 kbit/s, entering Stormwind takes about 2.4 seconds. It
  took 5.7.

### If you run a Realm

- A crash during a start could leave 0.1.1 unable to start ever again. 0.1.2 cleans up and starts. It also
  starts when the newest snapshot is damaged.
- Only the Operator can use the HTTP port. In 0.1.1, any program or user on the same machine could read
  Characters, mail and nearby chat through it. If a program of your own uses the port, or your own service
  starts the Host, [read this before you update](./updating.md#from-011-to-012).
- `lyracore start --vpn ADDRESS` runs the Realm on a VPN address, such as one from Tailscale.

[All changes in 0.1.2](#all-changes-in-012) has the rest.

### Update

From 0.1.1, run `lyracore update` in the project folder. Your Accounts, Characters and imported world stay.

If you still run 0.1.0, [install 0.1.2 first](./quickstart-release.md#1-install) and then run the same
command. Do it before 10 January 2027. On that day, patrols and wandering creatures in 0.1.0 can stop moving
until you restart the Realm. If systemd runs your Realm, [replace its
service](./quickstart-release.md#replace-the-service-from-010) too.

## What is new in 0.1.1

To move a Realm from 0.1.0, follow [Updating a Realm](./updating.md#from-010-to-011). Accounts,
Characters and the imported world stay.

- `lyracore update` moves a Realm to a later 0.1 release, and puts the data back if that fails.
- With nobody online, a full world uses 5.5 ms of processor time in each second instead of 387 ms.
- The last escorts in Wailing Caverns and Gnomeregan work again. A Realm with the broken world snapshot
  needs [a new
  import](./importing-the-world.md#an-escort-in-wailing-caverns-or-gnomeregan-does-not-start).
- With the new systemd service, a Realm starts again after a crash.
- `lyracore status` and the log warn before the disk is full, and the Host deletes old Module logs.
- `lyracore account create` refuses a name that exists. In 0.1.0 it replaced the password without a
  warning.
- A start keeps the name, type and time zone that you gave the Realm.
- A newly installed Release no longer stops your other Realms from starting.

[All changes in 0.1.1](#all-changes-in-011) has the full list.

### Speed

Measured on an 8-core server with the full world. The figures are the processor time that the Host uses
in each second.

| Players | 0.1.0 | 0.1.1 |
| --- | --- | --- |
| Nobody online | 387 ms | 5.5 ms |
| One player who stands still | 448 ms | 81 ms |
| 20 players who move | 546 ms | 163 ms |

With nobody online, patrols and other creatures stand still. They continue when a player comes near.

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

In 0.1.1 and 0.1.2, `lyracore import` takes the vMaNGOS snapshot of 26 November 2026, which GitHub
keeps until 24 February 2027. In 0.1.0 it took the newest snapshot, which `lyracore import --latest`
still does. On 0.1, newer snapshots can break the last escorts in Wailing Caverns and Gnomeregan.
If yours do not start,
[import the world again](./importing-the-world.md#an-escort-in-wailing-caverns-or-gnomeregan-does-not-start).
[Importing the world](./importing-the-world.md#keep-your-copy-of-the-snapshot) explains how to keep the
snapshot for later. [0.2](./release-notes-0.2.md) supports both escorts with the snapshot of
1 January 2027 (`1dfbc6b`), available until 1 April 2027.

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

Write scripts in TypeScript. Lua script files still build in 0.1 and will be removed in 0.3.

The Release contains the [World Editor](./world-editor.md). With `lyracore editor` you can edit
spawns, items, creatures and spells on your running Realm. A new `lyracore import` removes most of
those edits.

## What does not work, or not yet

- **It is not verified against vMaNGOS.** We use vMaNGOS as the reference to find gaps, and we have
  not shown that the two behave alike. The [Feature Ledger](../conformance/README.md) records the
  gaps we know about, by system.
- **Dungeons and raids are uneven.** The import brings in the available instance content, but some
  encounters have no gameplay support yet.
- **An update goes one step at a time.** [Updating a Realm](./updating.md) has the steps. A Realm made with
  a build before 0.1.0 cannot be carried over. `lyracore update` moves the Realm to the last 0.1 release
  first and then offers [0.2](./updating.md#from-01-to-02). The Realm keeps its database.
- **A Realm has one Shard.** Split Realms, with several Shards, are not supported in 0.1.
- **It is not safe for a public Realm.** A modified client can cheat its movement, because the Module
  records impossible movement but does not refuse it. Several clients together can slow the Realm for
  everyone. Traffic is not encrypted beyond the client's own packet headers, so others on the network
  can read chat and mail. Never expose the HTTP, logon or world port to the internet. Read
  [Security](./lan-play.md#security) before you let another machine in.
- **Debug commands are compiled in.** They can change Characters and the world, and each one requires
  the Operator's identity. The HTTP port they use, 3000 unless you chose another one, listens on your
  own machine only. It refuses web pages on other sites, and every request without the Operator's token.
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
- **The player limit is not known.** In our largest test, 301 players moved in one place on a server with
  two cores. Creatures decided at full speed, and the slowest 5% of replies took 46 to 92 ms. We have not
  tested as many people who fight, trade and group.
- In Orgrimmar, a pet can lose its owner where a walkway crosses a street
  ([#2211](https://github.com/LyraCoreProject/LyraCore/issues/2211)).
- A creature that stands in a niche of a wall, or has to run a long way round, may not reach a player who
  stands against that wall. It then stays where it is.
- Pets that follow running owners cost much server time, above all in Stormwind
  ([#2051](https://github.com/LyraCoreProject/LyraCore/issues/2051)). 0.1.2 improves this in open country,
  and only a little in Stormwind.
- Party and raid Auras in a full raid take a noticeable part of one processor core
  ([#2053](https://github.com/LyraCoreProject/LyraCore/issues/2053)).
- Holiday fireworks shows do not launch rockets.

## What a restart does

On a full world, a restart of 0.1.0 took about 11 seconds to rebuild the world and place about 50,770
creatures. 0.1.1 needs about 2 seconds less for this. On 0.1.0, players could connect between 24 and 51
seconds after the process started.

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
18 ms in our measurements. The Host keeps the two newest and removes older history itself. It
deletes daily Module logs after 14 days. The [disk policy](./operations/disk-policy.md) says how to keep
all history. Snapshots on the same disk are not backups, so keep your own.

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

Look in [Troubleshooting](./troubleshooting.md) first. If you use a coding agent, it can
[look for the cause and draft the report](../SUPPORT.md#let-your-coding-agent-look-into-it). Otherwise open a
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

## All changes in 0.1.2

This list has every change from 0.1.1 that a player, an Operator or a Package author can notice. Entries
marked **Action** need a step from you. [Updating a Realm](./updating.md#from-011-to-012) has those
steps.

### Game fixes

- Pets keep up with their owners in Stormwind. In 0.1.1 they ran into walls and fell far behind. In
  Orgrimmar they keep up on more streets than before, but [not on
  all](https://github.com/LyraCoreProject/LyraCore/issues/2211). **Action:** most of this needs a new
  import, which is optional. After it, Charge found a path at all eight city walls that we tried.
  ([#2196](https://github.com/LyraCoreProject/LyraCore/pull/2196))
- Warriors can Charge targets that stand beside a wall or on a low ledge, and creatures reach a player there
  more often. In 0.1.1 Charge said "No path" at most of them.
  ([#2223](https://github.com/LyraCoreProject/LyraCore/pull/2223),
  [#2231](https://github.com/LyraCoreProject/LyraCore/pull/2231))
- Charge, Intercept and Feral Charge start the attack when you arrive, if you still have the target
  selected. In 0.1.1 you had to start it yourself.
  ([#2239](https://github.com/LyraCoreProject/LyraCore/pull/2239))
- A Character knows the flight points of its race's capital from the start. A Character that already exists
  gets the missing ones at its next login. In 0.1.1 you had to visit each flight master first.
  ([#2222](https://github.com/LyraCoreProject/LyraCore/pull/2222))
- You can log out right after login. In 0.1.1 the server could refuse until you moved, as if you were in
  the air. ([#2221](https://github.com/LyraCoreProject/LyraCore/pull/2221))
- In the last escort of Wailing Caverns, the creatures that appear attack the Disciple of Naralex. In 0.1.1
  some of them stood beside the Disciple and did nothing.
  ([#2221](https://github.com/LyraCoreProject/LyraCore/pull/2221))
- Weapon abilities that you cast, such as Backstab, keep the fraction of a hit through their percentage and
  the damage bonuses. In 0.1.1 they did slightly less damage on average.
  ([#2225](https://github.com/LyraCoreProject/LyraCore/pull/2225))
- A creature that another creature attacks fights back, unless it is passive. In 0.1.1 it stood still,
  so creatures that you escort were safer than they should be.
  ([#2201](https://github.com/LyraCoreProject/LyraCore/pull/2201))
- Raids reset on time after a restart of the Realm. In 0.1.1 each restart postponed the reset, and a boss
  kill after the missed time showed no saved raid. If a reset is overdue, the first start of 0.1.2 runs
  it. ([#2240](https://github.com/LyraCoreProject/LyraCore/pull/2240))
- Creatures that walk a route no longer stop for ever in the middle of it. In 0.1.1 a route with a point more
  than 40 yards away, or a point above or below the ground, could end that way.
  ([#2282](https://github.com/LyraCoreProject/LyraCore/pull/2282))
- Flying creatures follow their patrol routes in the air, even when you first see them halfway through
  a climb. In 0.1.1 they could walk on the ground below their route.
  ([#2283](https://github.com/LyraCoreProject/LyraCore/issues/2283))
- A creature that leaves a patrol while nobody is near it can be seen again. In 0.1.1 it could stay
  asleep after a script or an import removed it from the group.
  ([#2365](https://github.com/LyraCoreProject/LyraCore/pull/2365))
- With two damage over time spells on one target, neither ticks up to a second late any more. The end of an
  Aura and the end of a quest channel are on time too. ([#2276](https://github.com/LyraCoreProject/LyraCore/pull/2276))
- Other players no longer see you turn back to your old direction for a moment when you start to run and turn
  at once. In 0.1.1 your turn could reach them before your first step. In a test with 301 players in one
  place, about 11 of a million movement packets arrived that way.
  ([#2298](https://github.com/LyraCoreProject/LyraCore/pull/2298))

### Speed

- Many players on one Realm cost much less server time, above all in one place. With 301 moving players in one
  place on a server with two cores, creatures now decide at full speed, and the slowest 5% of replies take
  46 to 92 ms. Before the last three of these changes, replies took 219 to 264 ms, and creatures decided up
  to 30% less often. ([#2259](https://github.com/LyraCoreProject/LyraCore/pull/2259),
  [#2262](https://github.com/LyraCoreProject/LyraCore/pull/2262),
  [#2264](https://github.com/LyraCoreProject/LyraCore/pull/2264),
  [#2265](https://github.com/LyraCoreProject/LyraCore/pull/2265))
- Combat, spells, kills, loot, quests, groups, login and new dungeon copies read the database far less. A new
  dungeon copy that we measured takes about a quarter less server time.
  ([#2269](https://github.com/LyraCoreProject/LyraCore/pull/2269),
  [#2271](https://github.com/LyraCoreProject/LyraCore/pull/2271),
  [#2272](https://github.com/LyraCoreProject/LyraCore/pull/2272),
  [#2273](https://github.com/LyraCoreProject/LyraCore/pull/2273),
  [#2274](https://github.com/LyraCoreProject/LyraCore/pull/2274),
  [#2275](https://github.com/LyraCoreProject/LyraCore/pull/2275),
  [#2277](https://github.com/LyraCoreProject/LyraCore/pull/2277))
- A player who moves no longer makes the server write to the disk each time. Characters are saved as before.
  ([#2268](https://github.com/LyraCoreProject/LyraCore/pull/2268))
- Pets that follow running players cost less server time. With 20 pets, the follow checks take about half
  the time in Elwynn Forest and 8% less in Stormwind. The clients near them receive fewer movement packets.
  ([#2238](https://github.com/LyraCoreProject/LyraCore/pull/2238))

### Connections

- Entering the world on a slow line is faster, because the Host now compresses what it sends about the
  objects around you. At 50 kbit/s, entering Stormwind takes about 2.4 seconds instead of 5.7. On a fast
  line you notice no difference. ([#1976](https://github.com/LyraCoreProject/LyraCore/pull/1976))
- One client that floods the Realm no longer slows the other players. The Realm slows down an Account that
  sends far more than the original client, and the log names it. [The limits](./lan-play.md#logon-and-world-ports-3724-and-8085) are well above
  what we measured in normal play. ([#2224](https://github.com/LyraCoreProject/LyraCore/pull/2224))
- One address can hold 100 connections to the world port, and open five more a second. Players behind one
  router share this limit. ([#2224](https://github.com/LyraCoreProject/LyraCore/pull/2224))

### Running a Realm

- If the Host stops while it writes a snapshot of the control database, the next start removes the
  unfinished file. In 0.1.1 that file could stop every later start. A failed start now releases the
  Shard's lock. The Host can set a damaged snapshot aside even if it has done so before for the same
  transaction. It also keeps a finished snapshot when it is asked for a second one of the same
  transaction. In 0.1.1 it wrote that snapshot again, and a crash at that moment left only the older one.
  ([#2334](https://github.com/LyraCoreProject/LyraCore/issues/2334),
  [#2335](https://github.com/LyraCoreProject/LyraCore/issues/2335),
  [#2346](https://github.com/LyraCoreProject/LyraCore/pull/2346))
- We changed the plan for 0.2: a 0.1 Realm can move to it and keeps its database. The notes of 0.1.1 said
  that such a Realm cannot move. Until 0.2 is out, there is nothing for you to do.
- 0.2 will make the server faster. Dungeons and raids as Packages, and Packages that add items, creatures and
  quests, come in 0.3. Lua script files go away in 0.3, one version later than the notes of 0.1.0 said.
- When 0.2 is out, `lyracore update` offers it after the last 0.1 release, and downloads it only if you type
  `yes` or pass `--yes`. Without a terminal it names 0.2 and changes nothing, so a script that updates your
  Realm goes on working. ([lyracore-cli#153](https://github.com/LyraCoreProject/lyracore-cli/pull/153))
- `lyracore start --vpn ADDRESS` runs a Realm on a VPN address in `100.64.0.0/10`, such as Tailscale's.
  `--lan` still refuses that range. An address that the machine does not have now gives a clear error. See
  [Play over a VPN](./lan-play.md#play-over-a-vpn).
  ([lyracore-cli#150](https://github.com/LyraCoreProject/lyracore-cli/pull/150))
- `lyracore triage` prints what a coding agent or a bug report needs to find a problem: versions, the
  machine, Packages, status and logs. It only reads and sends nothing. It hides addresses, tokens and
  home folders, but not the names of Accounts and Characters.
  ([lyracore-cli#136](https://github.com/LyraCoreProject/lyracore-cli/pull/136))
- `lyracore start` can no longer undo an update. In 0.1.1, a `start` that waited while `lyracore update` ran
  went on with the old version, and could put the old game rules into the updated Realm. Now it stops and
  names the version that the folder runs, and the next `start` works.
  ([lyracore-cli#158](https://github.com/LyraCoreProject/lyracore-cli/pull/158))
- If the file with the Operator's token is gone, `lyracore start` and `lyracore update` now refuse before they
  change anything. If they find another copy, they print the command that brings the file back. If the copies
  hold different tokens, they name all copies and leave the choice to you. In 0.1.1 they could replace the last
  copy, and nobody could publish to that Realm any more.
  ([lyracore-cli#159](https://github.com/LyraCoreProject/lyracore-cli/pull/159),
  [#160](https://github.com/LyraCoreProject/lyracore-cli/pull/160))
- `lyracore update` no longer runs beside the first `lyracore start` of a Realm, and a Custom Release can
  install Packages with hooks. ([lyracore-cli#159](https://github.com/LyraCoreProject/lyracore-cli/pull/159))
- An edit of the world with `lyracore sql` shows at the next move of a player. In 0.1.1 it could take up to
  ten seconds. ([#2260](https://github.com/LyraCoreProject/LyraCore/pull/2260))
- The HTTP port answers only the Operator. In 0.1.1, programs and other users on the same machine could
  read Characters, mail and nearby chat through it. **Action:** a program of your own that uses the port
  must [send the Operator's token](./troubleshooting.md#a-command-says-only-the-operator-may-use-this-port).
  ([#2202](https://github.com/LyraCoreProject/LyraCore/pull/2202))
- **Action:** if you run the Host from your own service, [give it the Operator's token
  first](./updating.md#you-run-the-host-from-your-own-service). Otherwise it refuses everyone.
  ([#2202](https://github.com/LyraCoreProject/LyraCore/pull/2202))

## All changes in 0.1.1

This list has every change from 0.1.0 that a player, an Operator or a Package author can notice. Entries
marked **Action** need a step from you. [Updating a Realm](./updating.md#from-010-to-011) has those
steps.

### Game fixes

- In the Gnomeregan escort, Blastmaster Emi Shortfuse no longer dies in their own first explosion, so the
  event can be finished. The explosions now happen in the tunnels and kill everything there, players
  included. An imported Realm needs no new import for this.
  ([#2184](https://github.com/LyraCoreProject/LyraCore/pull/2184))
- Coarse Dynamite and Mortar Shot spells that have a fixed blast point in the world data now use that
  point. In 0.1.0 they exploded around the caster. Nobody has tried these spells in play yet.
  ([#2184](https://github.com/LyraCoreProject/LyraCore/pull/2184))
- A Character without a weapon hits for the base damage that its character sheet uses. In 0.1.0 unarmed
  hits did about half a point more on average.
  ([#2087](https://github.com/LyraCoreProject/LyraCore/pull/2087))
- Main hand hits of a Character keep the fraction of the attack power bonus. In 0.1.0 they did up to one
  point less than the character sheet shows. Strikes with a percentage, such as Backstab, and hits on
  armored targets [still average slightly low](https://github.com/LyraCoreProject/LyraCore/issues/2204).
  ([#2199](https://github.com/LyraCoreProject/LyraCore/pull/2199))
- After a turn-in, the quest giver opens the next quest only if the Character can take it. In 0.1.0 the
  window could open for a Character below the minimum level, and the server then refused Accept.
  ([#2197](https://github.com/LyraCoreProject/LyraCore/pull/2197))
- A totem that a spell summons has no base chance to dodge, parry or block. In 0.1.0 some totems had the
  5% of a normal creature. ([#2086](https://github.com/LyraCoreProject/LyraCore/pull/2086))
- Lady Sylvanas keeps her distance for five seconds after Fade. In 0.1.0 she went back to melee almost at
  once. ([#2088](https://github.com/LyraCoreProject/LyraCore/pull/2088))
- In the Scourge Invasion, a camp keeps the type that it chose. In 0.1.0 it chose a new one about every
  15 seconds. The hits on a necropolis are also counted again.
  ([#2088](https://github.com/LyraCoreProject/LyraCore/pull/2088))
- After the Ring of Law in Blackrock Depths, the Arena Spoils chest stays for one minute. In 0.1.0 it
  disappeared after five seconds. ([#2085](https://github.com/LyraCoreProject/LyraCore/pull/2085))
- A new run of a dungeon or raid has every object of the imported world. In 0.1.0, chairs, books, lifts, altars
  and signs were missing, and Mr. Smite in the Deadmines had no chest to run to. A run that exists during
  the update gets them after its next reset. Nobody has used the lifts, altars and fishing places in play yet.
  ([#2208](https://github.com/LyraCoreProject/LyraCore/pull/2208))
- When the server refuses a master loot award from a chest, the reply now names the chest by the ID that
  the client knows. In 0.1.0 the client could not match the reply to the chest.
  ([#2131](https://github.com/LyraCoreProject/LyraCore/pull/2131))

### World and creatures

- Patrols, wandering creatures and formations no longer stop when a clock counter in the server starts
  again from zero, about every 50 days. The pause of a creature that a player talks to is corrected too.
  In 0.1.0 such a creature could [stand
  still](./troubleshooting.md#patrols-and-wandering-creatures-stand-still) until a restart. The next time
  is 10 January 2027. ([#2176](https://github.com/LyraCoreProject/LyraCore/pull/2176))
- When no Character has been in the world for 60 seconds, creatures finish their current walk and then
  stand still. They continue when a Character enters. Mail, auctions, Game Events, transports and raid
  resets keep their normal times. A respawn can come up to four seconds late while the world is empty.
  ([#2118](https://github.com/LyraCoreProject/LyraCore/pull/2118))
- An open-world patrol sleeps while no player, companion or camera is near. When somebody comes near, it
  stands where its timetable puts it and walks on. A sleeping patrol starts no fights with other
  creatures. In 0.1.0 all patrols ran all the time.
  ([#2109](https://github.com/LyraCoreProject/LyraCore/pull/2109))
- Fire Shield, Disease Cloud and similar harmful pulses of a creature pause while nobody is near. They
  continue within a second when a player arrives, and missed pulses are not dealt.
  ([#2111](https://github.com/LyraCoreProject/LyraCore/pull/2111))
- Hidden quest objects no longer keep the creatures around them awake, for example in Booty Bay. A
  visitor can find a guard at another point of its round.
  ([#2070](https://github.com/LyraCoreProject/LyraCore/pull/2070))
- A creature in a formation that finds no path to its place waits up to three seconds before it searches
  again. In 0.1.0 it searched twice a second.
  ([#2124](https://github.com/LyraCoreProject/LyraCore/pull/2124))
- Creatures plan their routes around the true position of leaning trees, rocks and buildings. In 0.1.0
  navigation ignored the tilt. **Action:** this takes effect after a new import, which is optional.
  ([#2089](https://github.com/LyraCoreProject/LyraCore/pull/2089))

### Connections

- When a client goes silent, the server ends its connection 90 seconds after the last packet from the
  client. In 0.1.0 a player whose link died in a busy place could stay online for minutes. The Character
  then stays in the world for up to two more minutes, as in 0.1.0.
  ([#2120](https://github.com/LyraCoreProject/LyraCore/pull/2120))
- A client has five minutes to load a world, and a client in the Login Queue has no such limit.
  ([#2120](https://github.com/LyraCoreProject/LyraCore/pull/2120))
- Characters that enter the world at the same time now enter one after another, so the players who are
  already there feel less delay. With 50 clients that reconnected at once on an 8-core server with a full
  world, the longest wait fell from about 1.5 s to 0.05 s.
  ([#2120](https://github.com/LyraCoreProject/LyraCore/pull/2120))

### Performance

[Speed](#speed) has the effect of all changes together. The figures below come from separate tests of
single changes, all with a full world on an 8-core server unless the entry says otherwise. Do not add
them up.

#### Play

- The largest part of the gain comes from creatures that stop their work while nobody can see them.
  ([#2118](https://github.com/LyraCoreProject/LyraCore/pull/2118),
  [#2109](https://github.com/LyraCoreProject/LyraCore/pull/2109),
  [#2111](https://github.com/LyraCoreProject/LyraCore/pull/2111),
  [#1974](https://github.com/LyraCoreProject/LyraCore/pull/1974),
  [#2070](https://github.com/LyraCoreProject/LyraCore/pull/2070))
- Movement in a crowd costs less. With 61 scripted players together, one movement took 1.3 to 1.5 ms of
  server time where it took 4.2 to 4.5 ms before.
  ([#1989](https://github.com/LyraCoreProject/LyraCore/pull/1989))
- The server passes on the movement of other players sooner. With 20 moving players, the median delay
  fell from about 10 ms to 5 ms. ([#2132](https://github.com/LyraCoreProject/LyraCore/pull/2132))
- A search in a large auction house is faster. With 20,000 auctions, one page took 25 to 36 ms where it
  took 52 to 76 ms before. With 1,000 auctions there is no clear difference.
  ([#1977](https://github.com/LyraCoreProject/LyraCore/pull/1977))
- A whisper, an invitation, a friend request or a letter finds its target through an index. With 5,000
  Characters on the Realm, the search took 9 ms before and takes less than 0.01 ms now.
  ([#1978](https://github.com/LyraCoreProject/LyraCore/pull/1978))
- A level 60 Character with 3,000 finished quests and 51 talent points enters the world with 15 ms of
  server work. In 0.1.0 it took 31 ms. ([#2113](https://github.com/LyraCoreProject/LyraCore/pull/2113))
- Party and raid Auras cost less. For a raid of 40 Paladins with five Auras, the work fell from about 185
  to 120 ms in each second. ([#2153](https://github.com/LyraCoreProject/LyraCore/pull/2153))
- Path searches, creature scripts and idle creatures need fewer steps and database reads. In a benchmark,
  one long path search took 1.16 ms where it took 1.77 ms before.
  ([#1965](https://github.com/LyraCoreProject/LyraCore/pull/1965),
  [#2123](https://github.com/LyraCoreProject/LyraCore/pull/2123),
  [#1958](https://github.com/LyraCoreProject/LyraCore/pull/1958))

#### Server and start

- The server reads database rows faster. The work of all game logic fell by about 12% with nobody online
  and by about 10% with 20 players. ([#1979](https://github.com/LyraCoreProject/LyraCore/pull/1979))
- The server program is built with link-time optimisation, which makes game logic about 5% faster.
  ([#1980](https://github.com/LyraCoreProject/LyraCore/pull/1980),
  [cli#147](https://github.com/LyraCoreProject/lyracore-cli/pull/147))
- The server's own background tasks sleep when they have nothing to do. With no game logic running, the
  process used 1.5 ms in each second where it used about 12.6 ms before.
  ([#2132](https://github.com/LyraCoreProject/LyraCore/pull/2132))
- A start with an empty disk cache, as after a reboot, is faster, because the server reads its snapshot
  files in parallel. On two cores, a start took about 26 s where it took about 62 s before.
  ([#1960](https://github.com/LyraCoreProject/LyraCore/pull/1960))
- Each start reads the column names of the database once. This saves about 2.5 s.
  ([#1963](https://github.com/LyraCoreProject/LyraCore/pull/1963))
- A start places all creatures in about 8 s. In 0.1.0 it took about 10 s.
  ([#2127](https://github.com/LyraCoreProject/LyraCore/pull/2127))

### Updates and Releases

- `lyracore update` in a project folder moves a Realm to a later 0.1 Release. In 0.1.0 each new Release
  needed a new Realm and a new import. **Action:** a Realm on 0.1.0 needs the 0.1.1 installer first.
  ([#2119](https://github.com/LyraCoreProject/LyraCore/pull/2119),
  [cli#143](https://github.com/LyraCoreProject/lyracore-cli/pull/143))
- The update copies the Realm's data before it changes anything, and it puts the copy back if a step
  fails. An update that a power failure interrupts continues when you run the command again.
  ([cli#143](https://github.com/LyraCoreProject/lyracore-cli/pull/143),
  [cli#148](https://github.com/LyraCoreProject/lyracore-cli/pull/148))
- The copy stays in `.lyracore/backups/previous/` until the next successful update. To [go back to
  0.1.0](./updating.md#go-back-to-the-copy), you must restore such a copy. You then lose
  everything that happened after the update.
  ([#2118](https://github.com/LyraCoreProject/LyraCore/pull/2118),
  [cli#143](https://github.com/LyraCoreProject/lyracore-cli/pull/143))
- From 0.1.1, `lyracore update` also downloads the newest 0.1 Release and checks its SHA-256. `--check`
  shows the steps and changes nothing. `--version` selects a Release.
  ([cli#145](https://github.com/LyraCoreProject/lyracore-cli/pull/145))
- `lyracore update --check` also says how much free disk the update needs, and fails if the disk has less.
  ([cli#151](https://github.com/LyraCoreProject/lyracore-cli/pull/151))
- `lyracore update` refuses to run as a user who does not own the project folder, such as root.
  ([cli#148](https://github.com/LyraCoreProject/lyracore-cli/pull/148))
- Each project folder runs with its own Release until you update that folder. In 0.1.0 the installation
  of another Release stopped every existing project folder from starting.
  ([cli#144](https://github.com/LyraCoreProject/lyracore-cli/pull/144))
- If another Release is installed, the installer now says how to move an existing Realm.
  ([#2119](https://github.com/LyraCoreProject/LyraCore/pull/2119))
- Every later 0.1 release must accept a Realm from any earlier 0.1 release, without a new import. This
  rule is now part of the project's documents.
  ([#2107](https://github.com/LyraCoreProject/LyraCore/pull/2107))

### Running a Realm

#### Start and stop

- `lyracore start --foreground` stays until the server ends and reports a crash to the service manager.
  With the new systemd service, a Realm starts again after a crash, at most five times in an hour. In
  0.1.0 systemd showed a crashed Realm as active. **Action:** [replace the service
  file](./quickstart-release.md#replace-the-service-from-010).
  ([#2114](https://github.com/LyraCoreProject/LyraCore/pull/2114),
  [cli#142](https://github.com/LyraCoreProject/lyracore-cli/pull/142))
- A start keeps the name, type and time zone that you gave the Realm. In 0.1.0 each start set them back
  to "LyraCore", PvE and time zone 1. ([#2114](https://github.com/LyraCoreProject/LyraCore/pull/2114),
  [cli#139](https://github.com/LyraCoreProject/lyracore-cli/pull/139))
- `lyracore stop` and `lyracore status` recognise the Realm in a terminal with another time zone or
  language. After a reboot, a reused process number no longer blocks `lyracore start`.
  ([cli#138](https://github.com/LyraCoreProject/lyracore-cli/pull/138))
- The five previous console logs are kept, as `spacetime.log.1` to `spacetime.log.5`. 0.1.0 kept one.
  ([cli#142](https://github.com/LyraCoreProject/lyracore-cli/pull/142))
- A rare fault could stop one of the Realm's repeating timers until the next restart. This is fixed.
  ([#2099](https://github.com/LyraCoreProject/LyraCore/pull/2099))

#### Accounts

- `lyracore account create` refuses a name that exists. In 0.1.0 it replaced the password of that Account
  without a warning. ([#2114](https://github.com/LyraCoreProject/LyraCore/pull/2114),
  [cli#140](https://github.com/LyraCoreProject/lyracore-cli/pull/140))
- The new command `lyracore account password NAME` sets a new password and refuses an unknown name.
  **Action:** change scripts that used `account create` for this.
  ([#2114](https://github.com/LyraCoreProject/LyraCore/pull/2114),
  [cli#140](https://github.com/LyraCoreProject/lyracore-cli/pull/140))

#### Disk and logs

- The server log and `lyracore status` warn when the disk becomes too full for the next snapshots. In
  0.1.0 the Realm stopped without a warning.
  ([#2115](https://github.com/LyraCoreProject/LyraCore/pull/2115),
  [cli#146](https://github.com/LyraCoreProject/lyracore-cli/pull/146),
  [cli#149](https://github.com/LyraCoreProject/lyracore-cli/pull/149))
- The server deletes Module logs after 14 days and always keeps the three newest. In 0.1.0 they stayed
  for ever, and a Realm with a few test clients wrote about 380 MB a day. `LYRACORE_MODULE_LOG_DAYS` sets
  another number of days. ([#2115](https://github.com/LyraCoreProject/LyraCore/pull/2115))
- The Module no longer writes a debug line for Auras about once a second.
  ([#2115](https://github.com/LyraCoreProject/LyraCore/pull/2115))
- The server deletes unfinished snapshots that are older than the newest complete one. It names newer
  ones in the log. ([#2115](https://github.com/LyraCoreProject/LyraCore/pull/2115))
- The disk policy has tested steps to [recover from a full
  disk](./operations/disk-policy.md#recover-from-a-full-disk).
  ([#2115](https://github.com/LyraCoreProject/LyraCore/pull/2115),
  [#2185](https://github.com/LyraCoreProject/LyraCore/pull/2185))
- An auction receipt is deleted 30 days after the deadline of its auction, if the auction is closed. In
  0.1.0 receipts stayed for ever. ([#2116](https://github.com/LyraCoreProject/LyraCore/pull/2116))
- You can set how many days to keep the transaction logs of auctions, mail and trades, and the log of
  refused mail spam. [Without a setting](./native-operations.md#limit-the-age-of-transaction-logs), they
  keep every row, as in 0.1.0. ([#2116](https://github.com/LyraCoreProject/LyraCore/pull/2116))

#### Watching the Realm

- `lyracore` commands that use the Realm, such as `sql`, `account` and `import`, refuse a program on the
  HTTP port that is not the project's own Host. On Linux they also accept [a Host that a service of your
  own runs](./native-operations.md#establish-the-target), if it runs as your user.
  ([cli#152](https://github.com/LyraCoreProject/lyracore-cli/pull/152))
- The Module log names each Character whose movement is not possible in the game, with the kind, the
  count and the place. It writes at most one line a minute for each Character and kind. The Realm does
  not refuse the movement, and [a line alone does not prove
  cheating](./native-operations.md#find-impossible-movement).
  ([#2117](https://github.com/LyraCoreProject/LyraCore/pull/2117))
- A raw SQL edit of a unit, its walk or its Auras can take up to 10 seconds to change who sees the unit.
  Commands and the World Editor have no such delay.
  ([#1989](https://github.com/LyraCoreProject/LyraCore/pull/1989))
- After you rename a Character with raw SQL, the server finds it by its old name until the next start or
  repair. ([#1978](https://github.com/LyraCoreProject/LyraCore/pull/1978))
- The values at `/v1/metrics` can be 100 ms older than in 0.1.0.
  ([#2132](https://github.com/LyraCoreProject/LyraCore/pull/2132))

#### Guides

- The LAN guide says [how a few players can start a
  battleground](./lan-play.md#battlegrounds-with-a-small-group).
  ([#2110](https://github.com/LyraCoreProject/LyraCore/pull/2110))
- The Character migration guide now says that a vMaNGOS Character brings its oldest open GM ticket.
  ([#2131](https://github.com/LyraCoreProject/LyraCore/pull/2131))

### World import

- `lyracore import` takes the vMaNGOS snapshot of 26 November 2026, which this version was tested with.
  0.1.0 took the newest snapshot, and newer ones break the last escorts in Wailing Caverns and
  Gnomeregan. **Action:** a Realm with a broken escort needs a new import.
  ([#2112](https://github.com/LyraCoreProject/LyraCore/pull/2112),
  [cli#141](https://github.com/LyraCoreProject/lyracore-cli/pull/141))
- `lyracore import --latest` takes the newest snapshot, which is not tested. `--pinned` is still accepted
  and changes nothing. ([cli#141](https://github.com/LyraCoreProject/lyracore-cli/pull/141))
- Compared with the snapshot that `--pinned` selected in 0.1.0, the Deadmines and Ragefire Chasm have
  changed most: fight timings, patrols and linked groups.
  ([#2112](https://github.com/LyraCoreProject/LyraCore/pull/2112))
- GitHub deletes the tested snapshot on 24 February 2027. Your first import keeps a copy, and
  `LYRACORE_VMANGOS_SQLITE` uses it in another project folder without an extra option.
  ([#2112](https://github.com/LyraCoreProject/LyraCore/pull/2112),
  [cli#141](https://github.com/LyraCoreProject/lyracore-cli/pull/141))
- If a snapshot is gone, damaged or the wrong one, the error says what to do.
  ([#2112](https://github.com/LyraCoreProject/LyraCore/pull/2112))
- The collision stage is faster. On one server it took 190 s for 37 maps, where it took 583 s and 609 s
  before. ([#1964](https://github.com/LyraCoreProject/LyraCore/pull/1964))
- The importer needs less memory. Its peak fell from 3,399 MB to 1,840 MB in the content stage of a full
  import, which took 61 s instead of 55 to 56 s.
  ([#1957](https://github.com/LyraCoreProject/LyraCore/pull/1957))
- The collision data of a full world is about 690 MB smaller: 243 MB of row data instead of 932 MB. On a
  Realm that 0.1.1 imports first, the Host used 1.9 GB of memory. On a Realm from 0.1.0 it used 2.7 GB, and
  2.6 GB after a new import. **Action:** the smaller data needs a new import, which is optional. If your
  Realm uses Navigation Coverage, also run the commands that the import prints.
  ([#2126](https://github.com/LyraCoreProject/LyraCore/pull/2126))
- If an earlier collision import did not finish, the importer names it and prints the command that
  discards it. ([#2126](https://github.com/LyraCoreProject/LyraCore/pull/2126))
- The import no longer needs the `sha256sum` program. It also no longer warns that it skips lock types
  that it does import. ([#2131](https://github.com/LyraCoreProject/LyraCore/pull/2131))

### World Editor

- `lyracore editor` opens a project that belongs to this Realm. The editor creates it at the first start
  and opens it again each time. In 0.1.0 you had to choose a project, or you could get an old one with
  another client. ([#1941](https://github.com/LyraCoreProject/LyraCore/pull/1941),
  [cli#132](https://github.com/LyraCoreProject/lyracore-cli/pull/132),
  [Meld#18](https://github.com/LyraCoreProject/Meld/pull/18))
- The maps that you save go into the folder `editor/` of the project folder. In a Source Checkout this is
  `.lyracore/editor-project/`. ([#1941](https://github.com/LyraCoreProject/LyraCore/pull/1941),
  [cli#132](https://github.com/LyraCoreProject/lyracore-cli/pull/132))
- The editor refuses a project that uses a different client than the Realm.
  ([#1941](https://github.com/LyraCoreProject/LyraCore/pull/1941),
  [Meld#18](https://github.com/LyraCoreProject/Meld/pull/18))

### Packages

The Official Packages have the same content as in 0.1.0.

- A Package can change which spells trigger an imported proc. In 0.1.0 a claim on `family_flags` of
  `game_spell_proc_event` was accepted and had no effect. The claim now applies to every effect of the
  spell. ([#2090](https://github.com/LyraCoreProject/LyraCore/pull/2090))
- A Script Artifact with an unsupported version is refused with a message that names the kind of file and
  both versions. In 0.1.0 the message called it a Package Delta.
  ([#2131](https://github.com/LyraCoreProject/LyraCore/pull/2131))
- A missing or mistyped follow-up column is refused by its name. In 0.1.0 the message was "spell 0 is
  outside the Package spell range". ([#2131](https://github.com/LyraCoreProject/LyraCore/pull/2131))
- Package Teardown treats `my-package` and `my_package` as the same Package. In 0.1.0 it found the
  settings and Characters only under the exact spelling.
  ([#2131](https://github.com/LyraCoreProject/LyraCore/pull/2131))
- **Rust Packages:** a `game_tick_pass!` runs every four seconds while no Character is in the world, and
  every 500 ms otherwise. Measure time with the clock and do not count passes.
  ([#2118](https://github.com/LyraCoreProject/LyraCore/pull/2118))
- **Rust Packages:** a search by cell does not find a [sleeping
  patrol](./package-api.md#sleeping-patrols). A Character that a Package controls wakes no patrol after
  it has stood still for 30 seconds out of combat.
  ([#2109](https://github.com/LyraCoreProject/LyraCore/pull/2109))
- **Rust Packages:** run the Package API lint with `cargo test -p lyracore-source-scan --test
  package_api_lint`. It no longer builds the Module.
  ([#1956](https://github.com/LyraCoreProject/LyraCore/pull/1956))
- **Rust Packages:** `debug_set_vmap_enabled` works on a fresh Realm, so test fixtures can use it. In
  0.1.0 it always refused there. ([#2134](https://github.com/LyraCoreProject/LyraCore/pull/2134))

### Building from source

These entries concern only a Source Checkout.

- `./lyracore publish` and `./lyracore preflight` no longer compile a test build of the Module first.
  ([#1966](https://github.com/LyraCoreProject/LyraCore/pull/1966))
- Dev builds keep only line tables as debug information. In one test, the build folder of the importer
  and shared tests fell from 3,300 MB to 2,178 MB. Set `CARGO_PROFILE_DEV_DEBUG=full` to use a debugger.
  ([#1967](https://github.com/LyraCoreProject/LyraCore/pull/1967))
- A rebuild of the Native Host takes longer because of link-time optimisation. Set
  `CARGO_PROFILE_RELEASE_LTO=false` while you edit Host code.
  ([#1980](https://github.com/LyraCoreProject/LyraCore/pull/1980))
- On a Realm with several Shards, a guild or party message sent just before a logout reaches the other
  members. 0.1 does not support such Realms, and a Realm with one Shard did not have this fault.
  ([#2122](https://github.com/LyraCoreProject/LyraCore/pull/2122))
