# Operate a native Realm

> Use the update procedure below only within one release line, such as from 0.1.0 to 0.1.1;
> [Changes inside a release line](danger-zones.md#changes-inside-a-release-line) says what a patch
> may change. 0.2 keeps the database of a 0.1 Realm, but the move has steps of its own. They come with 0.2,
> so do not use this procedure for it.

This runbook updates a deployed Realm. A Realm runs one Native Host and one Shard. The Host owns
the HTTP, logon and world listeners. The Module owns Accounts, gameplay, AOI and packet
construction.

These steps apply to an existing native deployment. A multi-Shard Realm needs a separate reviewed
data migration first; see [Multi-Shard Realms](migrating-to-native-host.md#multi-shard-realms). Read
[danger zones](danger-zones.md) before you change a schema or import content. Local
`./lyracore dev up` creates an isolated native data directory; it is not a production service
manager.

LyraCore 0.1 is not safe on the internet. Keep the HTTP port on `127.0.0.1` and reach it through an
SSH tunnel. Bind the logon and world ports to loopback or to a private network of people you trust.
If you start the Host yourself, always give `--listen-addr`: without it, the HTTP port listens on
every network. See [Security](./lan-play.md#security).

## Establish the target

Use a reviewed service unit and its configuration, or an Operator-supplied launch configuration.
Record these facts before a write:

- Host, checkout, current commit and intended commit.
- Native Host executable, service manager, data directory, key paths and log source.
- Explicit loopback HTTP URI and the one Shard name.
- `LYRACORE_NATIVE_DATABASE`, `LYRACORE_NATIVE_LOGON_ADDR` and `LYRACORE_NATIVE_WORLD_ADDR`.
- `LYRACORE_NATIVE_OPERATOR_TOKEN`, the path of the file with the Operator's token. The Host writes
  the file at its first start if there is none. Only the owner of that token can use the HTTP port, so
  nobody can publish to a Host without this variable or read from it. For a Realm that exists, the file
  must hold the token that published it before the Host starts. Otherwise the Host makes a new Operator,
  who does not own the Realm.
- Published `game_realm.address`, the private publisher configuration path and file permissions.
- Any other Realm on the machine, so its processes, ports and data stay outside the operation.

The process environment is observed state, not the source of the intended configuration. Do not
print the publisher token, private key, Account verifiers or Session keys. Keep credentials on the
target machine. `.lyracore/native-cli.toml` must contain the identity that owns this Shard and have
mode 0600. The CLI stores it during native startup. A managed deployment must retain that same
identity; an ambient `spacetime login` is not a substitute.

`./lyracore import`, `sql`, `account` and `character` accept a Host that a service manager runs only on
Linux, and only if it runs as the same user as the CLI. If they still refuse it after an earlier
`./lyracore dev up` in this checkout, run `./lyracore dev down` to clear that record.

Check the unit, executable, process start time and actual listening sockets. Query the explicit
node with the private configuration:

```bash
spacetime --config-path .lyracore/native-cli.toml list -s <http-uri>
spacetime --config-path .lyracore/native-cli.toml sql -s <http-uri> <shard> \
  "SELECT id, name, address FROM game_realm"
```

The HTTP port refuses a request from a web page unless a loopback address served the page. It also
refuses a request that names the Host by anything but `localhost`, a loopback address or the address
that `--listen-addr` gives. An SSH tunnel to the loopback port works.

A loopback world address works only for a local client or an SSH tunnel. A client on another machine
of your private network needs an advertised world address and listeners that it can reach there.
Stop if the configured Shard, process or node differs from the intended target.

## Prepare the update

Preserve tracked changes. Fetch the reviewed commit and fast-forward the deployment checkout, or
use a separate clean checkout when the existing branch cannot fast-forward. Record the complete
commit SHA and installed Package revisions. Do not reset a dirty checkout.

Run the repository checks for the changed paths, followed by `./lyracore preflight`. For native
request, delivery or Host changes, build the Module and run the native protocol checks on disposable
local instances:

```bash
cargo test -p lyracore-protocol
cargo test -p lyracore-module --lib --features=debug_reducers
python3 native-host/prepare-host.py --checkout .lyracore/native-host/SpacetimeDB --build
cargo build --locked --release --target wasm32-unknown-unknown \
  -p lyracore-module --features=debug_reducers
python3 native-host/check.py \
  --host .lyracore/native-host/SpacetimeDB/target/release/spacetimedb-standalone
./lyracore preflight
```

The native check also has the `admission-wait`, `recovery`, `slow-readers` and `accept-recovery`
checks. Name them after `--host` when the change affects those paths. They create their own
instances and must not be adapted to clear or seed a live Shard. Importer changes also require
`cargo test -p lyracore-importer`.

Preflight must complete the pinned toolchain checks, Module build, offline schema extraction and
RLS checks. A missing compiler or failed test blocks publication. Retain logs and exit statuses;
continue an existing build process rather than starting another copy.

## Prove recovery before publication

Take a consistent backup using the deployment's approved snapshot mechanism. For a filesystem
copy, stop the exact Native Host service, confirm that its process has exited, then copy its data
directory. Copy the matching executable, Module artifact, configuration and keys into a private
backup directory. Record artifact hashes and a bounded census of content and durable test state.
Restart the original service after the copy.

Restore into a different data directory and boot it on unused loopback ports. Verify its Shard,
content census and a fresh native world challenge. Stop that temporary instance afterwards.
Never open the same data directory from two Host processes. A backup that has not booted is not a
proven recovery path.

Restoring a backup can discard writes made after it. A production restore requires the Operator's
explicit decision about those writes. Publishing an older Module is not proof of schema rollback.
On a split Realm, restoring one Shard breaks its delivery streams to every Peer Shard; see
[Restoring a Shard of a split Realm](danger-zones.md#restoring-a-shard-of-a-split-realm).

## Publish and restart

Deploy through the pinned wrapper with the exact loopback node and Shard:

```bash
./lyracore publish --server <http-uri> <shard>
```

The native wrapper uses `.lyracore/native-cli.toml`. Port 3000 also requires the live Native Host
recorded by this checkout. A managed deployment on another port supplies its explicit approved
URI. `packages apply`, `dev watch` and `editor` always require the recorded Host. `sql`, `account`,
`character`, `import`, `dev check`, `dev smoke`, `packages config` and `packages disable` of a compiled
Package also accept [a Host that a service manager runs](#establish-the-target). For another Host, call SQL
and reducers with
`spacetime --config-path <native-cli.toml> sql|call --server <http-uri> <shard>`, and give the
importer the same file in `LYRACORE_SPACETIME_CONFIG_PATH`. The wrapper accepts no clear-publish path.
Keep the successful publication log and the published Module hash.

Read the change's migration requirements before reopening clients. For the AOI index migration,
call `debug_backfill_cell_ids` with the same publisher and node. Call `debug_repair_after_publish`
with that identity; [After every publish](danger-zones.md#after-every-publish) says what it
repairs. Do not call `claim_operator` to replace an owner on an existing Realm, install another
GUID range, or rerun world imports as an update shortcut.

If Host code changed, install the tested Native Host executable and restart only its identified
service. Preserve the data directory, keys, publisher identity, Shard and listener configuration.
Host and Module reducer arguments and delivery layouts must match. A change to that interface needs
a maintenance interval: keep native client listeners closed until the matching Module is published.
Do not run old and new Host binaries against the same data directory.

While a publish runs, a new player waits for up to 5 seconds and is then refused. Players in the world
stay. A first publish of a Module that the Host rejects in its trial registers nothing. If the publish
fails later, the database is registered but closed, and the game ports refuse everyone until you
publish that database again or delete it.

The Host opens every Shard when it starts, and its game ports accept players when all of them have
started. If one does not start, the Host stays up and logs `the game ports refuse every player until
these Shards are open`, with their names. A restart does not help, because the same Module fails on the
same rows. Publish a Module that starts; the ports admit players at once, without a restart. Until then
the Shard answers no SQL and no reducer, but `/v1/ping` shows that the Host is up, and this command
prints the Shard's log with the Operator's token:

```bash
spacetime --config-path .lyracore/native-cli.toml logs --server http://127.0.0.1:3000 lyracore
```

### Going back to 0.1.0

**To go back, restore a copy from before the update.** Everything that players did since then is lost.
Do not publish the 0.1.0 Module over the data of a later 0.1 Release. That Release has tables that
0.1.0 does not have, and SpacetimeDB refuses to drop a table that holds rows, so the publish fails.

- **After a successful `lyracore update` of a project folder,** the copy is in
  `.lyracore/backups/previous/`. It holds `native-data`, `native-jwt`, `native-owner-token` and
  `project.json`. It holds no Packages and no other files of the folder. The next successful update
  replaces it. To go back, stop the Realm, replace these four parts in `.lyracore/` with those of the
  copy, and start the Realm with the 0.1.0 Release, which must be installed.
- **If the update fails,** it puts the copy back itself. For an update that stopped halfway, follow
  [Return to the copy](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md#return-to-the-copy).
- **With a backup of your own,** follow [Restore a backup](quickstart-release.md#restore-a-backup) for a
  project folder, or [Prove recovery before publication](#prove-recovery-before-publication) for a
  deployment.

An Operator who builds an older Module that accepts the current schema can publish it over the data.
Then call `debug_repair_after_publish` on every Shard, which arms the creature, melee and Aura timers
that a [dozing Shard](schema.md#a-dozing-shard) had slowed or removed. After that, restart the Native
Host once. Until the restart, sleeping patrols are missing and some creatures do not pulse their Auras.

### What a restart ends

A Host start, and a restart of the Module after a panic, is a Shard Start
([ADR 0013](adr/0013-volatile-tables.md)). It ends every World Session and every battleground, and
each Character that was in the world leaves it as of its last save. Whatever a player gains, spends
or is owed is saved at once, and so is a death or a change of map. The position inside a map, health
and power are those of the last save.

The downtime costs the player nothing. Buffs, timed Items, temporary enchantments, timed quests, rest
and played time go on from the save, conjured Items stay, and nobody gets the Deserter debuff. A dead
Character is still dead, and can still use a Soulstone. A Character on its way to another map arrives
there at its next login. The world's own time runs on: auctions, mail, raid resets and spell
cooldowns.

The world starts again, as it does on vmangos:

- Every creature stands at its spawn with full health. One that was dead comes back at its respawn
  time and no sooner.
- Loot on a creature corpse is gone. An Item that a player had won but could not carry goes to them by
  mail. An open Loot Roll ends without a winner, and a duel ends.
- Instances are empty until a Character enters. The run is still theirs: killed bosses stay dead,
  finished encounters stay finished, and an encounter in progress has not begun. A partly looted
  dungeon chest is full again.
- Creatures and GameObjects that a spell or a script summoned are gone.
- Vendors have their full stock.
- World PvP is neutral again.
- A Game Event that an Operator started or stopped returns to its calendar. A scripted event keeps
  what the Operator set.
- Uptime and the peak player count count from zero.

## Move an existing Realm from classic-db to vmangos

Treat this as a world replacement during a maintenance interval. Publishing the Module preserves
Character state, but `lyracore import` replaces imported world content. Source spawn guids change.
A numeric spawn id can name a different creature or GameObject placement. Existing Package Spatial
Claims are stale and must be rebuilt against the new Import Revision, checking entry, map and
position. Package and Operator identifier ranges do not change.

Classic-only quest, item and credit ids can disappear. Before the update, compare the source census
with active Character quests, inventory and recorded credit on a restored copy. Decide how to
handle missing ids before reopening clients. This import supplies no automatic conversion for
those Character records. The unsupported behavior ledger lists the accepted quest and script gaps.

1. Follow the backup and restored-copy verification above. Record the old `game_import_meta`
   rows and Package revisions. Keep native client listeners closed during the replacement.
2. Move Characters out of Instances and let the existing Instances be removed through the
   [Instance lifecycle](instance-lifecycle.md). Confirm no old `game_instance` leases remain.
   Instances copy spawn rows and routes, so they must be recreated from the new import. A Module
   publish or spell-only Package apply does not rebuild them.
3. Publish the reviewed Module and call `debug_repair_after_publish` as described above.
4. Run `./lyracore import` with the intended profile and the Operator's client data. Complete all
   world families and `./lyracore import check` before applying Packages. Do not use
   `lyracore packages apply` as the source migration: it can reimport spells without replacing
   the world. Spell apply and its `--check` mode refuse world provenance that differs from the
   selected vmangos snapshot.
5. Rebuild the Package artifacts and Spatial Claims against the new Import Revision, then run
   `./lyracore packages apply --check` followed by `./lyracore packages apply`. Verify Package
   placement and behavior on the restored copy before repeating the procedure on the target.
6. Recreate Instances through fresh entry and verify Character reconnect, quests, inventory,
   credits and the imported content census. Reopen clients only after those checks pass.

## Edit a creature or Character in the World with SQL

A raw SQL edit of `game_world_entity`, `game_creature_spline` or `game_aura` can take up to 10
seconds to change who sees the unit. Even then, players see the change only when they or the unit
next move. Edits through the commands and the World Editor have no such delay.

## Find impossible movement

The Module trusts the client's movement, but it notices movement that is not possible in the game. For
each Character and kind of violation it logs one line a minute at most. To list the lines, read the
Module log of the Shard. On a split Realm, read the log of each World Shard:

```bash
spacetime --config-path .lyracore/native-cli.toml logs -s <http-uri> <shard> | grep 'movement violation'
```

A line looks like this. It comes about a minute after the first violation that it counts:

```text
movement violation: Character Runner (7), speed, 57 time(s) in a minute, largest 3.5 times the run speed, at map 1 (1629.4, -4373.4, 31.2)
```

The number after the name is the Character's guid. The place is where the largest violation ended.

A Shard logs at most 60 of these lines a minute. After such a minute, one more line gives the number that
it left out. Many Characters with the same kind at the same time are a sign of a fault in LyraCore.

| Kind | What the largest value means |
| --- | --- |
| `speed` | The speed, as a multiple of the speed that the Character may run |
| `teleport` | The distance that one movement crossed |
| `fall` | How much further the Character dropped than its fall time allows |
| `gravity flag` | All the movement flags, such as hover, slow fall or fly, that the client claimed without an Aura |
| `flight` | The height above the highest surface under the Character |
| `under world` | The depth below the terrain, with no surface under the Character |

The last two kinds need the
[movement height checks](operations/vmap-rollout.md#movement-height-checks), which are off by default.

**A line alone does not prove cheating.** A slow connection or a fault in LyraCore can cause one. Look for
a Character with many lines, watch it in the game, and read
[Ban an Account](#ban-an-account-or-end-its-session) before you act. The Module does not refuse the
movement. A flight path, a transport or a knock back gives no line for the speed that it causes, and a
Character of a GM Account gives no line at all.

## Ban an Account or end its Session

There is no ban command. Write the Account or Session row with SQL. Run these in the project folder
or the Source Checkout, with the Account name in capitals. The first one prints the id that the
others need:

```bash
lyracore sql "SELECT id FROM game_account WHERE username = 'NAME'"
lyracore sql "UPDATE game_account SET banned = true WHERE id = <id>"
```

A banned Account cannot log on: the Realm refuses it at the logon challenge, the first step. If you
set the ban after a client passed the challenge, the Realm refuses the proof that follows, with the
reply for a wrong password. A World Session that is already open also ends, as described below. To
unban, set `banned = false`.

To end the World Session without a ban, delete the Session instead; the player can log on again at
once:

```bash
lyracore sql "DELETE FROM game_session WHERE account_id = <id>"
```

`lyracore sql` writes to the live Realm at once and has no undo. It uses the Shard `lyracore` of the
local Realm. For a Shard with another name, use the private configuration as in
[Establish the target](#establish-the-target). On a split Realm, write to the Realm Shard, which
holds logon.

A live World Session ends without a restart. On a single Shard, and at Character selection on a
split Realm, the Gate refuses its next request and the Host closes it; a client sends a request at
least every 30 seconds. On a split Realm, a World Session in the world on a World Shard ends within
about 5 seconds, when the Realm Shard's revocation check sees the write. Do not write these rows
on a World Shard: the Realm Shard replaces its copies when it next sends the Account.
[Host, listeners and admission](architecture.md#host-listeners-and-admission) gives the rules.

## Limit the age of transaction logs

A Realm can log auction sales, mail with money or an Item, and trades. Each log is off until you set
`LogsDB.Transactions` to `true` for `auction`, `mail` or `trade`. The log of refused mail spam is always
on. All rows stay in memory and in each snapshot, and by default they stay for ever.

To delete old rows, set the number of days to keep. Call this on each Shard that has the log:

```bash
spacetime --config-path .lyracore/native-cli.toml call -s <http-uri> <shard> \
  set_package_config '"mail"' '"LogsDB.Transactions.KeepDays"' '"90"' true
```

| Package name | Key | Log |
| --- | --- | --- |
| `auction` | `LogsDB.Transactions.KeepDays` | `game_auction_sale` |
| `mail` | `LogsDB.Transactions.KeepDays` | `game_mail_transaction` |
| `mail` | `MailSpam.KeepDays` | `game_mail_spam_log` |
| `trade` | `LogsDB.Transactions.KeepDays` | `game_trade_transaction` |

The setting works without a restart. `0`, or a value that is not a whole number, keeps every row. The
Realm deletes at most 200 rows of each log a minute, so a large old log takes some days to shrink.
Deleted rows are gone: export the log first if you need it.

The age comes from the clock of the Host machine, so check that the clock is right before you set a number
of days. A clock that runs ahead deletes rows too early. After you set such a clock back, the rows from
that time have a date in the future. They stop the cleanup of their log until that date plus the number
of days. No row is lost by that, but the log grows.

Auction receipts need no setting. They go 30 days after the Listing's deadline. After the update that
brings this cleanup, `debug_repair_after_publish` must run once on each Shard, or the older receipts
stay ([Old records](schema.md#old-records)).

## Verify the result

Record the new PID, executable hash, start time, restart count and listener ownership. HTTP health
alone is insufficient. Check a fresh native world challenge, authenticated logon, Character
selection, world entry and a subsequent request. Use dedicated test Accounts. For user-visible
changes, record Benilla and inspect both the packets and committed state.

Compare the content census and durable Character, money and item state with the pre-update
record. During recovery tests, verify that fresh logins work, original items remain unique, and
World Session and AOI rows for lost connections are removed. Include any relevant migration calls
and their outcomes in the report.

Capacity evidence must state client count, activity, duration, world content, AOI density, latency
percentiles, resource use and unexpected Transport Losses. A movement throughput result alone is
not a concurrent-Character capacity claim. Report load generation limits separately from Realm
limits, including the per-address logon admission limit.

Leave the intended service running. Remove only the temporary processes and test state created by
the verification. Keep the backup, logs, recordings and exact revision information.
