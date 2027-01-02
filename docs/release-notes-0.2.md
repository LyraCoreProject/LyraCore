# LyraCore 0.2 release notes: Transfusion

LyraCore is a World of Warcraft 1.12.1 server written in Rust on [SpacetimeDB](https://spacetimedb.com/).
You connect with an unmodified 1.12.1 client, build 5875.

0.2 is the speed release. In 0.1, the game rules ran as WebAssembly inside the database. In 0.2 they are a
native library that the server loads. The quests, spells, dungeons and battlegrounds are those of 0.1.

This is an early release for your own machine, or a home network of people you trust. Do not host a public
Realm with it. You can expect missing and wrong behavior.

- For a new Realm, follow [Run the Official Release](./quickstart-release.md).
- If you have a Realm of 0.1, follow [From 0.1 to 0.2](./updating.md#from-01-to-02). The Realm keeps its
  database.

LyraCore is not affiliated with, endorsed by or sponsored by Blizzard Entertainment, Inc. World of
Warcraft is a trademark of Blizzard Entertainment, Inc. LyraCore ships no game client and no game
files: you need your own 1.12.1 client.

## What is new in 0.2.0

### Less CPU

0.2 uses about a quarter of the CPU of 0.1.2 with 301 players spread over a continent, and about a third with all
of them in one place. The game rules are native code now, and the live world stays in memory. In the same test,
0.2 also needs less CPU than vMaNGOS, a mature 1.12 server written in C++.

These are simulated players who walk, turn and emote. We have not compared fights, spells or dungeons yet. Our
server still takes about three times the memory of vMaNGOS. [Speed](#speed) has all numbers and how we measured
them.

### Running a Realm

- After a crash, the Realm starts again by itself. If it crashes eight times in a row, it stays down and the log
  says where to look.
- A power cut during a save, or a damaged snapshot, no longer keeps a Realm closed in the cases that we know.
- The game rules now run with all rights of your user. Install only Releases and Packages from people you trust.
- From 0.2 on, an older version refuses a Realm whose data only a newer one can read, and changes nothing.

### Writing Packages

- `lyracore packages watch` is new. When you save a spell or a script of your Package, the change is usually in
  the running game in less than a second, and players stay online. The first spell that you save after a start
  takes a few seconds. The command needs no source code of LyraCore.
- If you write rules in Rust, a changed function is in the running game about half a second after you save. That
  number is for Linux.

### Update

From 0.1.2, run `lyracore update` in the project folder. Your Accounts, Characters and imported world stay. 0.1
cannot open the Realm afterwards, so read [the guide](./updating.md#from-01-to-02) first.

From 0.1.1, the same command moves you to 0.1.2. Run it again for 0.2.0. If you still run 0.1.0, [install the
newest Release](./quickstart-release.md#1-install) before that.

## Speed

With 301 players who move, 0.2 needs less CPU than vMaNGOS. We measured both servers on one machine, with the
same world, the same simulated players in the same places, and the same path data for creatures. The players
walk, turn and use emotes.

The table shows the CPU time of the whole server in milliseconds per second. 1,000 is one full core, and less
is better.

| 301 players | LyraCore 0.2 | vMaNGOS, default settings | vMaNGOS, pauses the continent without players |
| --- | ---: | ---: | ---: |
| Spread over one continent | 217 | 285 | 246 |
| All in one place | 256 | 518 | 475 |

Each number is the mean of two or three starts. In every row, the highest start of LyraCore was below the lowest
start of vMaNGOS.

We also compared 0.2 with 0.1.2 on the same machine, with three starts of each version in turn. This table has the
middle value of the three, in the same unit:

| 301 players | LyraCore 0.1.2 | LyraCore 0.2 |
| --- | ---: | ---: |
| Spread over one continent | 851 | 197 |
| Spread over one continent, with path data | 922 | 211 |
| All in one place | 809 | 247 |
| All in one place, with path data | 805 | 257 |

With the players spread out, 99 of 100 moves arrive within 23 ms, and 0.1.2 needed about 50. In one place 0.2 is a
little slower than 0.1.2, with 38 ms in place of 30. We want to [change
that](https://github.com/LyraCoreProject/LyraCore/issues/2379).

vMaNGOS needed about 250 ms in both cases.

In a second test with up to 1,000 players, LyraCore needed 687 ms per second spread out and 594 in one place. We
made one start for each. Every creature round ran on time, nobody was disconnected, and 99 of 100 moves arrived
within 42 ms and 64 ms.

What the numbers do not say:

- **Fights, spells, dungeons and battlegrounds** were not compared.
- **With 1,000 players spread out**, the two servers were close. One start is too few to say which one needs less
  CPU there.
- **A normal Realm does not have this path data.** Both servers used the movement maps (`mmaps`) that the tools of
  vMaNGOS make, for both continents. Your client has none, so `lyracore import` loads none unless you
  [add them](./data-ingestion.md#geometry-generations). Without them, a creature that wanders goes to a point at a
  random angle.
- **LyraCore uses more memory:** about 4.2 GB with the full world and path data, where vMaNGOS and its database use
  about 1.3 GB. Without the path data, as after a normal import, LyraCore used about 2.7 GB.
- **If a player turns right after a step**, LyraCore passes on only the newer of the two messages. It has the same
  position.
- **It was a development build of 0.2**, on 31 December 2026, with vMaNGOS commit `d9173eca3` and two cores of a
  rented server.

## If you run a Realm

- **`lyracore update` moves a 0.1 Realm to 0.2.** Accounts, Characters, the imported world, World Editor edits
  and Packages stay, and you need no new import. The command keeps a copy of the data from before the update.
  **Action:** read [the guide](./updating.md#from-01-to-02) first. It says what stops an update and what a
  Realm with a Custom Release needs.
- **0.1 cannot open the Realm after the update.** You can [go back to the copy](./updating.md#going-back). You
  then lose everything that players did since the update.
- **Do not delete `.lyracore/rules/`.** This new folder holds the library with the game rules that your Realm
  runs. Without it the Realm stays closed. A copy of the whole project folder contains it.
- **The game rules run with all rights of your user.** In 0.1, WebAssembly separated them from your files. Use
  only Releases and Packages from people you trust. [Security](../SECURITY.md) has more about this.
- **The Realm starts again by itself after a crash**, also without a systemd service. It does the same if one
  call hangs for two minutes. A Character can then be back at its
  [last save](./native-operations.md#what-a-restart-ends), usually at most a minute and a half earlier.
  After eight crashes in a row the Realm stays down, even on a full disk. Read
  [Crashes](./quickstart-release.md#crashes) to find the first error and start the Realm again.
  If you use the systemd service from 0.1.1 or 0.1.2,
  [add one line](./quickstart-release.md#change-the-service-from-011-or-012) to keep it from trying again.
- **A damaged snapshot no longer keeps a Realm closed.** In 0.1, a damaged snapshot or a kill during a
  snapshot could in rare cases make every later start fail, until somebody repaired the data by hand.
  ([#2330](https://github.com/LyraCoreProject/LyraCore/pull/2330),
  [#2336](https://github.com/LyraCoreProject/LyraCore/pull/2336),
  [#2346](https://github.com/LyraCoreProject/LyraCore/pull/2346))
- **The Realm can recover from an unfinished first save in a new log file.** In 0.1, a power cut or a
  full disk during that save could make every later start fail. If the Host can tell that the save never
  finished and no later save would be lost, it opens the Realm at the last complete save. Otherwise the
  Realm stays closed, and
  [its log says why](./troubleshooting.md#a-shard-stays-closed-because-of-a-damaged-save)
  ([#2382](https://github.com/LyraCoreProject/LyraCore/pull/2382)).

## If you play

- Your Character, its Items, mail and quests are as they were.
- You need no new client and no new addon.
- When two players are at exactly the same distance from a creature, it always chooses the same one. In 0.1 the
  choice depended on who had moved last. The same rule now holds for chain spells, traps, totems and creatures
  that choose a friend to heal. ([#2321](https://github.com/LyraCoreProject/LyraCore/pull/2321))

## If you develop, or write Packages

- **A publish logs everybody out.** It has the effects of [a restart](./native-operations.md#what-a-restart-ends).
  This also applies to `lyracore packages apply` if a Package with Rust is involved. In 0.1, players stayed in the
  world during a publish.
- **`lyracore dev watch` still changes the rules while you play.** On Linux x86_64, a changed function is in the
  game about half a second after you save. On macOS with Apple Silicon it takes a few seconds. Other changes
  build the whole Module. [Development reload](./development-reload.md) lists what it can load.
- **`lyracore packages disable` shows what goes.** For a Package with Rust, it lists the rows on each Shard
  before it asks. If the Realm has data and does not run, it refuses. In 0.1 it then moved only the folder, and
  the rows stayed.
  ([#2305](https://github.com/LyraCoreProject/LyraCore/pull/2305),
  [#2319](https://github.com/LyraCoreProject/LyraCore/pull/2319))
- **The Package API stays at version 5.** TypeScript scripts, spell changes and Lua script files build as in
  0.1. Lua script files and the older `@event` and `@id` directives go away in 0.3, so write new scripts in
  TypeScript.
- **Action** required for Custom Releases. Add `--version` to your build commands and scripts.
  Without it, the command stops before the build. For a checkout of 0.2.0, run
  `lyracore build --version 0.2.0+myname` so a later Release can update the Realm.
- **A Package with Rust needs a new build.** Include it in a [Custom Release of 0.2](./updating.md#a-custom-release).
- **The `--tuned` option makes faster rules.** It plays a load to the rules, and compiles them again for
  what they do most. The Official Release is built this way.
- **The first build needs about 6 GiB of free memory.** `wasm-opt` is no longer used, and the installer does not
  offer it any more.

## What you need

- Linux x86_64 with glibc 2.35 or newer, such as Ubuntu 22.04 or Debian 12. On Windows you can run the Linux
  Release in WSL2, but we have not tested that route yet. See the [Windows guide](./windows.md).
- OpenSSL 3 or newer and `ps` to start a Realm, and Python 3 for the world import.
- WebKitGTK 4.1, only if you use the World Editor. `lyracore editor` names the package if it is missing.
- Your own 1.12.1 client. LyraCore ships no game client and no game data.
- 20 GiB of free disk to start with. The installed Release takes about 420 MB of its own.
- 8 GiB of memory.
- To move a Realm from 0.1: free disk for a copy of its data, plus 2 GiB.

`lyracore import` takes the vMaNGOS snapshot of 1 January 2027 (commit `1dfbc6b`).
GitHub keeps it until 1 April 2027. The importer supports both versions of the final escorts in Wailing
Caverns and Gnomeregan. Your existing world stays in place when you update. You can also
[import a saved copy](./importing-the-world.md#keep-your-copy-of-the-snapshot) from 0.1.1 or 0.1.2.

To develop, you need the tools in [Requirements](./requirements.md).

## What does not work, or not yet

- **It is not verified against vMaNGOS.** We use vMaNGOS as the reference to find gaps, and we have
  not shown that the two behave alike. The [Feature Ledger](../conformance/README.md) records the
  gaps we know about, by system.
- **Dungeons and raids are uneven.** The import brings in the available instance content, but some
  encounters have no gameplay support yet. 0.3 is the release for dungeons and Packages.
- **There is no archive for macOS or Windows.** On macOS, you can run LyraCore from a
  [Source Checkout](./quickstart-source.md).
- **A 0.2 Realm that is already in play cannot take in old Characters.** `lyracore update` moves a whole 0.1
  Realm. It cannot add its Characters to another Realm. A Realm made with a build before 0.1.0 cannot move at
  all.
- **A Realm has one Shard.** Split Realms were not supported in 0.1, and their move to 0.2 is not tested.
  `lyracore update` does not refuse one: it converts every Shard and keeps the rows, but it repairs only the
  Shard `lyracore`. Do not update a split Realm that has players.
- **No command moves the Realm of a Source Checkout from 0.1 to 0.2.**
  [The guide](./updating.md#a-realm-in-a-source-checkout) says what to do instead.
- **A Realm of a `custom-` Release cannot move.** In 0.1, the build chose this name if you gave no
  version. In 0.2, you can still choose it with `--version custom-local`.
- **An Official Release refuses a Package with Rust code**, and `lyracore dev watch` does not run there. Both
  need a Source Checkout. A Package without Rust can add and change spells and add scripts. It cannot add or
  change quests, Items or creatures.
- **It is not safe for a public Realm.** A modified client can cheat its movement, because the server
  records impossible movement but does not refuse it. Several clients together can slow the Realm for
  everyone. Traffic is not encrypted beyond the client's own packet headers, so others on the network
  can read chat and mail. Never expose the HTTP, logon or world port to the internet. Read
  [Security](./lan-play.md#security) before you let another machine in.
- **Debug commands are compiled in.** They can change Characters and the world, and each one requires
  the Operator's identity. The HTTP port they use, 3000 unless you chose another one, listens on your
  own machine only. It refuses web pages on other sites. Only `/v1/ping`, `GET` requests for a Shard's
  names or identity and `OPTIONS` need no token. A Peer Shard calls with its own token.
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
  and we have not yet confirmed the cause.
- In Orgrimmar, a pet can lose its owner where a walkway crosses a street
  ([#2211](https://github.com/LyraCoreProject/LyraCore/issues/2211)).
- A creature that stands in a niche of a wall, or has to run a long way round, may not reach a player who
  stands against that wall. It then stays where it is.
- Holiday fireworks shows do not launch rockets.

The 0.1 notes say [where LyraCore differs from vMaNGOS on
purpose](./release-notes-0.1.md#where-lyracore-differs-from-vmangos-on-purpose). 0.2 changes nothing there.

## Licences

The licences are those of 0.1. [Run the Official Release](./quickstart-release.md#licences) lists them. If you
run a Realm for others, read the part about SpacetimeDB.

## Report a problem

Look in [Troubleshooting](./troubleshooting.md) first. If you use a coding agent, it can
[look for the cause and draft the report](../SUPPORT.md#let-your-coding-agent-look-into-it). Otherwise open a
[GitHub issue](https://github.com/LyraCoreProject/LyraCore/issues) with:

- the output of `lyracore --version` in the project folder, and whether the Realm came from 0.1;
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
