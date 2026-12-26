# Character Migration

A Character Migration copies Accounts and Characters from a vmangos or cmangos server, the
Migration Source, into a single-Shard Realm. [ADR 0009](./adr/0009-migrate-characters-from-mangos-servers.md)
records why the Module owns the translation. `module/src/character_migration.rs` holds the reducers,
and `migrator/` holds the tool that reads the source.

## Running a migration

`lyracore-migrator` reads the Migration Source and calls the reducers. It runs in two steps, so
you can read the report before anything changes. Build it in a [Source Checkout](./quickstart-source.md)
with `cargo build --locked --release -p lyracore-migrator`. The binary is
`target/release/lyracore-migrator`. It runs `spacetime` from your PATH. For a local Native Host,
set `LYRACORE_SPACETIME_CONFIG_PATH` to the path of the destination Realm's
[`.lyracore/native-cli.toml`](./local-realm.md#files-to-keep) for both steps.

1. Import the world into the Realm first. A plan only keeps content that the Shard's catalogues
   hold.
2. Stop the source server. A Character that is online at the source is refused. MaNGOS keeps many
   characters tables in MyISAM, which has no snapshots, so a running source can change rows while
   the tool reads them.
3. Give the tool a MySQL user that can only `SELECT` from realmd and characters. It reads each
   database in one transaction and never executes source SQL. Pass the URLs with
   `--realmd` and `--characters`, or in `LYRACORE_MIGRATION_REALMD_URL` and
   `LYRACORE_MIGRATION_CHARACTERS_URL` to keep the password off the command line.
4. Write the plan to a new file in the private, git-ignored `.lyracore/` directory.

   ```sh
   target/release/lyracore-migrator plan --source-kind vmangos --source old-realm \
     --server http://127.0.0.1:3000 --database lyracore --out .lyracore/migration-plan.json
   ```

   Use `--source-kind cmangos` for cmangos. Set the server and database to your destination.

   `--source` is the Migration Source label. Use the same label on every run against this source.
   `--account NAME` limits the plan to named Accounts and can repeat.
5. Read the findings. The tool prints them and stores them in the plan. `refused` means the Account
   or Character is not in the plan. `dropped` names source state the Shard does not hold, such as
   spells, quests, areas or taxi nodes that are not imported. `changed` names a value the
   migration changes, such as a Character that arrives at its home bind or a temporary ban that
   becomes permanent. `skipped` means the Character is already migrated. Fix refusals before you
   apply: a Character that does not migrate loses its place in what other Characters bring.
6. Apply the plan you reviewed to the same destination.

   ```sh
   target/release/lyracore-migrator apply --server http://127.0.0.1:3000 \
     --database lyracore .lyracore/migration-plan.json
   ```

   Each Character is one reducer call. A refusal is printed and the next Character continues.
   Fix the cause, write a new plan and apply it again. Migrated Characters are skipped. `apply`
   creates every Account in the plan before any Character, so an Account stays on the Shard when
   its Characters are refused.

The plan file holds each Account's SRP salt and verifier. The tool writes it as a new file that only
its owner can read; keep it as private as the realmd database. `apply` passes each reducer argument on the
`spacetime` command line, where other local users can read it while the call runs, so run it on a
host only Operators use. For a remote source, add `?require_ssl=true` to the MySQL URL.

The tool checks every column it reads against the Source Profile in `migrator/src/read.rs` and stops
with the column name on a mismatch. An older vmangos source must apply its migrations first.

## Reducers

The reducers are Operator-only and refuse on a Shard with a Shard role.

- `migrate_account(account)` creates an Account from a username, a 32-byte salt and a 32-byte
  verifier, both little-endian as the logon proof uses them. The username is normalized to upper
  case. An existing Account with the same name is reused only when salt and verifier match; a
  source ban then also bans it. Any other existing Account refuses the migration.
- `migrate_character(migration)` resolves the Account the same way, then writes one Character. Each
  call is one transaction. A refusal names the first bad value and leaves no Account, Character or
  record.
- `migrate_tutorials` and `migrate_account_data` apply the tutorial words and each saved section
  once after Character creation. The tool splits a section across two hex arguments to keep each
  below the command line limit. A rerun leaves subsequent client edits and erasures intact.
- `migrate_honor_victims` links repeat kills to migrated victims after Character creation.

`game_character_migration` is private and keyed by `<source>/<source guid>`. The source label is 1
to 64 ASCII letters, digits, hyphens or underscores. A second call with a recorded key returns
success and changes nothing. The record is not Character-owned: it outlives the Character, so a
rerun never brings back a Character that its player deleted.

## What arrives

| Source state | LyraCore result |
| --- | --- |
| Name, race, class, appearance | Refused on a name in use (case-insensitive), an invalid race and class pair or a full Account. |
| Level, XP, money, played time | Level 1 to 60. XP must stay below the next level; at the cap it is zero. |
| Position | Kept on a continent. A Character in an Instance map, or with no position, arrives at its home bind. |
| Home bind, rest | Kept. The last logout time and inn flag feed the normal offline rest at login. |
| Hidden helm and cloak | Kept from a vmangos source's `character_flags`. A cmangos source has none, so its Characters show both. A plan written before this field reads as nothing hidden. |
| PvP Flag, `/pvp` toggle | Kept from a vmangos source's `character_flags`. The first login starts a fresh 5-minute countdown. A cmangos source has none, so its Characters arrive unflagged. A plan written before these fields reads as unflagged. |
| Honor | vmangos rank points, highest rank, standing, stored kills and last week's totals arrive with daily contributions for the destination's current week and yesterday. Use the same time zone and maintenance day on both servers. After both Characters arrive, today’s repeat kills are linked to the migrated victim GUIDs in batches of up to 512. Older plans and cmangos sources start with no honor. |
| Items | Vanilla slots 0 to 68 and keyring slots 81 to 112 keep their address. |
| Bank bags, large bags | Purchased bank bags and equipped bags keep positions 0 to 35. Items past position 35 move to a free compatible bank or carried storage slot. A missing bag, an unpurchased bank bag slot or insufficient room refuses the Character. |
| Item state | Entry, stack, durability (capped at the template), permanent enchantment, random property and soulbound. A Letter Copy gets its own Item Text row. |
| Picked locks, wrapped gifts | Kept. A gift brings what its `character_gifts` row holds, with durability capped at that Item's template. A gift that arrives first reserves its wrapper’s destination GUID. The wrapper takes that GUID on arrival. A gift without a row arrives empty, with a finding. |
| Spells | Kept. A spell that is a talent rank becomes a talent row at its highest rank instead; world entry relearns the rank spell. Spent points cannot exceed the level's points. |
| Skills, action buttons | Kept. First login adds a missing combat skill at the level cap, as for any existing Character. Buttons are 0 to 119. |
| Ammunition, action bar toggles | The chosen ammunition (`ammo_id`) and the extra action bars (`action_bars`) are kept. |
| Tutorials and client settings | vmangos brings all eight tutorial words and the global settings, bindings and macros per Account, even without a Character. The other sections follow each migrated Character. Older plans and cmangos sources leave these preferences alone. |
| Reputation | Earned standing is added to the Character's base standing, the faction's Faction.dbc slot for its race and class, and the at-war and inactive flags are kept. The faction must have a reputation index. A faction that is neither visible nor away from its base stays behind and starts from its Faction.dbc default flags. |
| Quests | Rewarded quests and up to 20 quest log entries. A rewarded quest that cannot be repeated stays out of the log. Only a timed quest keeps its deadline. Kill and GameObject counters restart at zero, because the catalogue does not keep each objective's source slot; item objectives count the inventory as usual. |
| Hunter pet | The active Hunter pet keeps its creature, name, rename right, level, XP, loyalty and happiness (capped at 1,000,000). Its care clock starts at migration. Only a Hunter may bring one, and the creature must be an imported beast. Only the active pet migrates, so stabled pets are reported and stay behind. It keeps the spells this Realm has, with their autocast state, and its saved bar; a bar that is not ten buttons in known states arrives as a new bar, and a button for a spell the pet does not know arrives empty. It keeps its react state and the cost and time of its last untraining. It keeps running spell cooldowns and saved Aura effects for imported spells. Positive Auras pause while away and negative ones age from the source save time. A caster that cannot be resolved arrives as unknown. An Aura keeps its cast Item link when that Item travels in the Hunter's inventory. Summoned pets such as Warlock demons do not migrate. |
| Explored zones, taxi nodes | Explored bits map to areas by area bit. Taxi nodes map by `TaxiNodes.dbc` id. |

Every referenced item, spell, skill, faction, quest, area and taxi node must exist in the Shard's
catalogues, or the reducer refuses the Character. The tool drops unknown spells, skills, factions,
quests, explored areas and taxi nodes with a finding, and refuses a Character with an unknown Item.
Enchantment, random property and action button ids are copied without a check; an id the Shard
does not know has no effect.

## Letters

`migrate_letter(letter)` puts one source Mail in the inbox of a migrated Character, as one
transaction. `apply` sends letters after every Character, so a letter from one migrated
Character to another names the migrated sender, also when the sender migrated in an earlier run
and still exists.
`apply` holds back a letter whose recipient or sender was refused in the same run; a later run
sends it. A letter whose sender is not migrated arrives with sender guid 0, and its expiry deletes
it instead of returning it. Auction house, creature and
GameObject senders keep their entry; other source message types are refused.

The letter keeps its subject, body, copper, cash on delivery price, mail template and check flags.
Its creation time is derived from the source expiry and its current cash on delivery price, so
it expires when it would have expired at the source, but never sooner than the full 3 or 30 days
after its delivery time. A short-lived source letter, such as an auction sale notice or a letter
with its own expiry delay, and a letter whose cash on delivery was already paid, get the full
lifetime from delivery. A cash on delivery letter needs a migrated sender
to receive the copper; the tool drops the price when the sender does not migrate. A pending delivery keeps its delivery time. Stationery follows the sender
kind. An attached Letter Copy gets its own Item Text row.

1.12 Mail carries one Item. A source Mail with more Items becomes one letter for each Item; the
letter with the lowest item guid keeps the copper and the cash on delivery price.
`game_mail_migration` records `<source>/<mail id>/<item guid>`, with item guid 0 for a letter
without an Item, so a rerun changes nothing. A refused letter leaves nothing behind. An attachment
whose `item_instance` row is missing is dropped with a finding.

After letters, `apply` calls `migrate_restoration` for pending Item restorations from vmangos
`character_deleted_items`. Each arrives by Mail with a stack between one and the template maximum.
The key `<source>/<row id>/restoration` prevents duplicate deliveries. An unknown Item stays pending
at the source and appears in the report. A refused recipient defers the restoration.

## Friends and ignores

`migrate_contacts(source, source_guid, contacts)` gives one migrated Character its friends and
ignores, once. `apply` sends contact lists after every letter. A target that is not a migrated
Character, for example one the reducer refused or one its player deleted, is skipped. The normal
contact rules apply: no self, no friend of the other faction, at most 50 friends and 25 ignores.
A contact that they refuse is skipped and the rest of the list arrives. `game_contact_migration`
records the owner's `<source>/<source guid>`, so a rerun does not add back a contact that its
player removed.

The tool keeps a contact only when its target is planned in this run or migrated in an earlier
one. It reports the other contacts, friends of the other faction and contacts over a cap. `apply`
holds back a list whose owner or target was refused in the same run; a later run sends it.

A list is applied once, so a contact whose target migrates in a later run with other `--account`
names is lost. Migrate Accounts whose Characters know each other in the same run.

## Guilds

`migrate_guild(guild)` founds one Guild of migrated Characters through the normal founding rules:
a valid and unused name, and a leader in no Guild. It then sets the message of the day, the
information text, the emblem and the source ranks, five to ten ids from 0 without gaps. Rank 0
gets every Rank Right, as MaNGOS gives it when it loads a Guild. Members join through the normal
membership path with their rank and notes; only the leader holds rank 0. A member that is not a
migrated Character, is on the other team or is already in a Guild is skipped; the leader must be a
migrated Character. `apply` sends Guilds last. `game_guild_migration` records
`<source>/<source guild id>`, so a rerun changes nothing. A refusal leaves no Guild.

The tool refuses a Guild whose leader does not migrate. It drops members that do not migrate or
are of the other faction, moves a member from a deleted rank to the lowest rank and a second
rank 0 member to rank 1, as MaNGOS does at load, and shortens text to the 1.12 limits, with a
finding for each. A Guild without a tabard arrives with the founding emblem. `apply` holds back a
Guild whose leader or member was refused in the same run. A member that migrates in a later run
with other `--account` names does not join. The guild event log does not migrate.

Health starts full and power starts at its class default at the first world entry. The Character
does not see the opening cinematic. GM levels, Auras, cooldowns, Instance bindings, Raid Lockouts,
temporary enchantments and item charges do not migrate. A vmangos Character brings its oldest open
GM ticket. Closed tickets and all cmangos tickets stay behind.
