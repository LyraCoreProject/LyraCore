# World data import

This how-to covers the importer: how world content and client data reach a Realm's Shard, what each
pass checks, and what the seeded fixture contains. The everyday path is `./lyracore import`; the
[Importing the world](./importing-the-world.md) covers it. Use the commands below to run one
stage at a time or to inspect a dry run. Why the repository ships tools and no data is recorded in
[ADR 0001](./adr/0001-ship-tools-not-data.md),
[ADR 0003](./adr/0003-parse-world-data-never-execute.md) and
[ADR 0004](./adr/0004-import-world-data-from-vmangos.md). [Danger zones](./danger-zones.md) §2
lists the traps a content import can spring.

vmangos supplies world content, the server spell catalogue and seven replacements for client DBC
tables. The Operator's own 1.12.1 client supplies the remaining tables, terrain, navigation and
model geometry. `importer/scripts/pull-vmangos.py` fetches the SQLite snapshot into the ignored
`.import/` directory. LyraCore distributes neither source's data.

Exact collision geometry has its own live-acceptance contract in
[`vmap-rollout.md`](./operations/vmap-rollout.md). Importing it never turns on collision. An
`--apply` run removes each imported map's discarded generations, before and after it activates the
new one, through repeated `remove_discarded_vmap_generation` calls. The dry run lists them.

## Reading the World Source

The importer opens SQLite read-only, disables trusted schemas, refuses views and virtual tables,
and reads named columns with checked types. Family builders check the Source Profile before they
emit a plan. The importer never executes source SQL or scripts.

`--family` selects one Import Family. Without it, `--dump <sqlite> --dbc <client Data>` builds the
combined import, including spells, the reference catalogues and every world family. Full profiles
share global catalogues; spatial rows follow the selected World Import Scope. Most
families need [the Realm's profile](#reimport-with-the-realms-profile) on every reimport.

A standalone `spellmeta` replacement also requires the client's Data directory. It reads
`Talent.dbc` so higher talent ranks inherit their first rank's proc mask. Use the same snapshot
and client as the full import. Omit `--apply` for a dry run.

```bash
lyracore-importer --server "$SERVER" --db "$DB" --dump "$DUMP" --dbc "$CLIENT_DATA" \
  --family spellmeta --source-sha "$SOURCE_SHA" --apply
```

The rules of each family are in `importer/src/world_import_*.rs`, `world_source.rs` and
`vmangos_profile.rs`. A dry run prints the Compatibility Manifest: every source value the Module
cannot express, with a finding code. The [migration censuses](https://github.com/LyraCoreProject/LyraCore/blob/c267656731ef94d2553cd42fe69f7e7dafbd090a/conformance/vmangos-port-census/README.md)
compare production plans, not observations of a Realm. The consumed floors are in
[`vmangos-floors.md`](../importer/manifests/vmangos-floors.md). The
[Feature Ledger](../conformance/README.md) records known gaps, including creatures whose behavior
lives in vmangos C++ AI or has no source rows.

`importer/src/source_selection.rs` owns patch 10 and build 5875 selection. It never substitutes
client spell fields into vmangos rows.

`--dump <sqlite> --dbc <client Data> --dbc-diff` compares Spell and the seven other DBC replacements.
It reports shared fields, source-only fields, unmatched client columns, changed row and cell counts,
and bounded examples. The command only reads local files.

The `spell` family also writes `game_form` and `game_form_spell` for the Forms that
`lyracore_shared::form::FORM_FACTS` declares. It replaces only those Forms and the Form Set rows
below the Package Form Range, so a Package Form survives the import. The Base Snapshot uses the
same selected spell rows:

```bash
lyracore-importer --dump "$DUMP" --dbc "$CLIENT_DATA" \
  --spell-snapshot .import/base-snapshot.json
```

Package spell Deltas still apply after the base family import. The Package API accepts spell
effect slots 0 through 2; a Datascript that opens a spell with a core-only fourth slot is refused.
Spells with `script_name` remain unsupported.

The `dbc` family replaces seven catalogues: faction, faction templates, areas, maps, taxi nodes,
skill abilities and area triggers. TaxiPath and TaxiPathNode remain separate client tables.
Map has one named source exception. `map_template` supplies every gameplay column; the client's
`Map.dbc` supplies only `internal_name`, joined by map id, for WDT and ADT archive lookup. A missing
client row refuses the whole Map catalogue before any rows are replaced. Other tables never mix
vmangos and client columns.

The `creatures` and `casts` families use selected creature templates, spawn ranges, entry choices,
paths and spell lists. Nested pools that the current population model cannot express stay inactive
and appear in the Compatibility Manifest.

A template keeps the `UNKILLABLE` trait only when it names no `script_name` and has no
`creature_ai_events` rows, because the Module runs no script that ends it.

The `casts` family imports each selected template's Spell List into `game_creature_spell_list`
and `game_creature_spell_list_slot`, as `ObjectMgr::LoadCreatureSpells` loads it. It also imports
slots for lists named by command 55 in the EventAI and seven Relay source tables, even when
no selected template uses them by default. The family writes
no row to `game_creature_cast` or `game_creature_spell`: a row in one of them is an authored Flat
Cast, which outranks the entry's Spell List. It clears both tables except the rows of creatures
from the Operator Template Range up.

The creature stat rules follow `InitStatsForLevel` and `LoadCreatureClassLevelStats` in vmangos.
The Module uses the stored `game_creature_level_stats` values without its classic rank scaling.
PC and NPC immunity bits are restored only when a fully translated, unconditional spawn command
list clears the bit; otherwise the Compatibility Manifest lists the template as
`creatures.scripted-immunity`.

The `pets` family loads `game_pet_create_spell`, `game_pet_level_stats`, `game_pet_name_part` and
`game_creature_charm_spell`, the last from each `creature_charm_spells` row at the patch with a
slot of 0 to 3 and an availability above 0 and at most 100, as `ObjectMgr::LoadCreatureCharmSpells`
reads them. No Package claims these tables, so the family has no Package stage.

The items import joins shared vendor offers through `creature_template.vendor_id` and removes
selected `forbidden_items` from vendor offers and creature loot. Offers with inconsistent zero
values for `maxcount` and `incrtime` are omitted, as in `ObjectMgr::IsVendorItemValid`. Runtime
offer conditions remain unsupported and appear in the Compatibility Manifest.

The loot family imports pickpocketing, skinning, chest and fishing tables after patch selection.
Creature loot stays in items and mail loot stays in quests. Forbidden items are removed before
reference expansion. Item-container and disenchant tables have no current world import path.

The gameobjects import translates source READY/ACTIVE states to the Module's closed/open states.
A source ACTIVE chest starts lootable because vmangos tracks its loot state separately from its
animation state. Real type-25 fishing holes remain unsupported.

The `events` family keeps out-of-patch Game Events disabled, so their links still gate spawns
and quests. It skips links to absent or zero-length events before choosing the first event for a
pool or quest. Only spawns retained by the creatures and gameobjects families receive links.
A `creatures` or `gameobjects` import writes the `events` family with it.
The Module rules are in [Game events](schema.md#game-events).

`--go-models <client/Data> --dump <sqlite>` resolves door, button and chest meshes through the same
template reader.

The trainers family joins shared offers through `creature_template.trainer_id`. Shared offers
win when the same spell also appears on the creature's direct list. A mount trainer that names a
`trainer_race` gets a `game_trainer_race` row. A profession trainer with a nonzero `trainer_spell` gets
a `game_trainer_prerequisite` row. Buying a profession offer
grants both its skill cap and its resolved learned spell; the import adds no synthetic profession
offers.

The quests family selects quest patches and relation ranges. Only the `creature-ai` family replaces
`game_quest_event_requirement`; importing `quests` leaves that catalogue intact. A source
exploration or event flag adds an event-credit requirement only when the same scoped import emits
a translated EventAI or script credit source for that quest, or when a quest complete spell that a
taming rod's channel (`spell_overrides::TAMING_ROD_CASTS`) or an item's use casts completes it, or
Arathi Basin credits it; the Compatibility Manifest lists each missing
source under `quests.event-credit-without-source`. The manifest lists a quest under
`quests.reward-spell-pays-late` if its reward spell gives a spell, skill, reputation, honor, Item or
quest credit in a projectile or through another spell that it casts, or an Item beside any other
effect, or if either spell has a script (`spell_scripts`): the Module takes the accepted cast for
the delivery. The XP rules follow `Quest::XPValue` in vmangos. The manifest counts each quest whose
`StartScript` or `CompleteScript` the import does not keep; [script tables](#script-tables) has the
rules.

The gossip reader imports all source menus as profiles. Accepted EventAI command lists can select
these profiles. Questgiver GameObjects use `data3` and goobers without a page use `data19`.
The Module reads both from the original template words in `game_gameobject_query`. GameObjects
ignore NPC flag masks and offer only gossip lines. The [script tables](#script-tables) section
describes how `game_gossip_script` starts each script. Coded options require a nonempty answer.
The 1.12.1 gossip menu carries no confirmation text or price, so the import
ignores `box_text`, `box_broadcast_text` and `box_money`, as vmangos shows none of them. At hello the Module shows the satisfied conditional greeting
row with the highest condition id, the earlier row on a tie; an unavailable condition never
satisfies.

`lyracore-shared::gossip::ConditionKind` owns runtime meanings and persistent encoding. Only the
importer translates source numbers into supported kinds. Other kinds become an unavailable
sentinel, which cannot become eligible through inversion or OR. Add a named runtime kind before
supporting a new meaning.

## Fetching the vmangos snapshot

After consent, `lyracore import` runs `python3 importer/scripts/pull-vmangos.py` with the project
output path and `--locked`, which fetches the snapshot that `vmangos.lock` names. See
[Which snapshot it uses](./importing-the-world.md#which-snapshot-it-uses) for the verified cache, local
copies and the date when GitHub deletes the snapshot.

For `lyracore import --latest`, the CLI leaves out `--locked`. The script then reads the current
`db_latest` release through GitHub's API, resolves the commit in the SQLite asset name to a full SHA,
downloads that asset through the asset API, and checks GitHub's SHA-256 digest before extraction.

The script reads only `sqlite-dump/mangos.sqlite` from the zip. Other members are ignored, and a duplicate or symlink
SQLite member fails the fetch. The migrations query opens SQLite read-only with trusted schemas
disabled.

Run directly, the script defaults to the checkout's ignored `.import/vmangos/`.

`importer/scripts/vmangos.lock` version 2 pins the repository, accepted commit, GitHub Actions
artifact ID and SHA-256, extracted SQLite SHA-256 and migration fingerprint. The fingerprint is
the highest migration ID and row count. To update the pin, follow
[Lock a newer world snapshot](./releasing.md#lock-a-newer-world-snapshot). The legacy
`--accept-lock` switch only writes version 1 locks.

The script writes `.import/vmangos/current.json` with the SQLite path, the actual commit and
whether the accepted lock matches. The CLI uses the report printed by its own fetch for
the entire import, even if a later fetch replaces the file. The importer evaluates the
Source Profile after the fetch.

Use the actual `sqlite_path` and `commit` from `current.json` as `--dump` and `--source-sha`.
Do not substitute the accepted lock commit. No downloaded data belongs in a commit or PR.

```bash
mapfile -t snapshot < <(python3 - <<'PYTHON'
import json
with open(".import/vmangos/current.json") as source:
    report = json.load(source)
print(report["sqlite_path"])
print(report["commit"])
PYTHON
)
export DUMP="${snapshot[0]:?missing SQLite path}" SOURCE_SHA="${snapshot[1]:?missing commit}"
```

## Full source import

`--world-profile` selects the World Import Scope. `importer/manifests/world-profiles.json` defines
every profile: its bounded slices, whole maps, Deadmines route slice, forced creatures, primary map
and quest catalogue. Full-continent slices stop at ±17066.66 yards so inclusive cell indices stay
below 1024. On one Shard, `lyracore import` uses `full-world` to import every source map into
one database. Use `--world-profile alliance-single` for the smaller Alliance import. `full-eastern`,
`full-kalimdor` and `full-instances` still parse; they are the legacy multi-Shard scopes. Each full profile imports
every creature definition and builds a shared quest catalogue from the full source. Runnable AI
follows the imported creature populations and their summon dependencies, and quest-giver relations
follow the imported spawns. Reimports replace each selected family; two runs do not combine
spatial scopes.

For a complete source import, supply the dump and client data together:

```sh
cargo run --release -p lyracore-importer -- \
  --dump "$DUMP" --source-sha "$SOURCE_SHA" --dbc /path/to/client/Data \
  --world-profile full-world
```

Each invocation runs one mode, such as `--terrain`, `--spells` or the default `--dump` import. Two
mode flags, or a flag the mode does not use, are refused.

This prints the plan. Add `--apply --server <local-node> --db <database>` to load it. Full profiles
load the client reference catalogues from the same dump and client inputs, including taxi mount
models. They do not require a separate `--taxi-mounts` argument. A complete import with `--dbc`
loads the full Spell catalogue before world content on every profile, because the Module refuses
EventAI relay definitions that name a missing spell. The script also loads talents, terrain,
navigation and the door, button and chest collision models (`--go-models`). It does not pass `--packages`,
so it does not reapply Package Deltas, and the world import warns once per family:

```sh
WORLD_PROFILE=full-world DBC=/path/to/client/Data \
  DB=local-full-world SPACETIME_SERVER=http://127.0.0.1:3000 \
  LYRACORE_SPACETIME_CONFIG_PATH=.lyracore/native-cli.toml \
  bash importer/scripts/import-world.sh
```

### Reimport with the Realm's profile

Pass the Realm's own World Import Profile with every reimport: `--world-profile full-world`, unless
its world was imported with another one. A family import clears the rows its family owns on the
whole Shard, then loads only what the scope selects. Without `--world-profile` or another spatial
flag, the importer selects map 0 within 180 yards of Northshire, so one `--family creatures --apply`
leaves a full world with the creatures around Northshire and no others. A smaller profile shrinks
the world to that profile in the same way. On a split Realm, use the profile of the Shard.

This applies to `creatures`, `gameobjects`, `events`, `items`, `loot`, `gossip`, `quests`,
`trainers`, `casts`, `creature-ai` and `battlegrounds`, and to `--terrain`, `--nav` and `--vmap`,
which replace each map they name. The `spell`, `spellmeta`, `dbc`, `globals` and `pets` families,
`--talents` and `--go-models` load the same rows with any profile.

`import-world.sh` takes the profile from `WORLD_PROFILE`. Without it the script selects a small
default slice, and stops before it writes when the database holds other maps.

### Before a base import

Run a base import with play stopped. On a populated Shard the first creature-spawn call of a
reimport despawns every live creature and holds the Shard while it runs.

The importer reaches the node over plain HTTP as the Operator and does not run the `spacetime` CLI.
`--server` takes an `http://<host>:<port>` URL or a server nickname saved in the SpacetimeDB CLI
configuration; it defaults to `local`. The importer reads the nickname and the Operator's
`spacetimedb_token` from the CLI configuration at `LYRACORE_SPACETIME_CONFIG_PATH`, or else
`$XDG_CONFIG_HOME/spacetime/cli.toml` (`~/.config/spacetime/cli.toml`). It refuses a configuration
without `spacetimedb_token`; point `LYRACORE_SPACETIME_CONFIG_PATH` at the Operator's configuration.
It refuses `https://`: reach a remote node through an SSH tunnel to its loopback listener. Each run
reads the published Module definition before its first write, and any reply other than 2xx fails
the run.

The `items`, `dbc`, `globals`, `loot`, `gossip`, `quests`, `trainers`, `casts`, `spellmeta`,
`creature-ai`, `pets`, `creatures`, `gameobjects`, `events`, `spell` and battlegrounds families and
the `--talents` and `--go-models` passes write their rows through the Module's `load_rows` reducer,
as [ADR 0011](./adr/0011-load-world-data-through-one-row-loader.md) step 5 set out. EventAI
definitions and pool rolls keep their own reducers. Gameobject placements load before the pool
rolls, and creature spawns after the EventAI definitions their spawn events run. A spawn row names
its runtime columns, its timers among them, as zero; the Module sets them as it loads. The importer
names each
column of a row and encodes it as BSATN against the published definition. A column it leaves out
takes its published default. Before its first write the importer encodes every batch and sends
each table an empty `insert`, which commits nothing. It refuses a Module without this importer's
`load_rows` or `LoadMode`, a table the Module does not load for the family, a column the published
table lacks and an omitted column without a default: publish the Module from the importer's
checkout, then rerun. A batch holds at most 1,046,528 bytes of rows, because the call route takes
JSON only and the rows travel as hex under the node's 2 MiB body limit.

Each batch is one transaction. A table's first batch deletes the rows its Import Family owns there,
then inserts. A `scoped` first batch deletes only the owned rows of the keys it lists, such as the
spells an `--only` import names or the Forms and spell groups a spell import writes. The Module holds those bounds and refuses a batch row outside them. Package replay
runs as the last stage of the import when `--packages` is given. A failure after a table's first
batch leaves it partly loaded; rerunning the same import clears it again and repairs it. What a
reimport of each family on `load_rows` does to the rows it does not import:

| Pass | Keeps | Replaces | Clears | Lost until Package replay |
| --- | --- | --- | --- | --- |
| `items` | Item templates from the Operator Template Range up, Package items included; loot and vendor rows that name such a creature or item | Every other item template, creature loot row, vendor offer, Property Pool weight, book page (`game_page_text`; a `next_page` that closes a loop imports as 0), wrapping paper and item set member | The stock of every vendor, an Operator NPC's included; seeded item templates and loot below the Operator Template Range | Package `update` claims on base item templates |
| Standalone DBC pass (`--dbc --taxi-mounts`) or the `dbc` part of a full import | `game_start_item` rows from id 1,000,000 up, which `globals` owns | Every row of the client catalogues: maps, factions, areas and area triggers, skills, auction houses, mail templates, race and class info, start items, graveyards, creature families, locks, durability, taxi nodes, paths and points, transports, the Random Property and enchantment catalogue, and the item set bonuses | The seed and fixture rows the Module writes into those tables (`seed.rs`, `seed/fixtures.rs`, `seed_compatibility_enchantments`); the pass writes the reserved taxi fixture and the compatibility enchantments again | – (no Package claims these tables) |
| `--family dbc` | Every other client catalogue | `game_faction`, `game_faction_template`, `game_area`, `game_area_trigger`, `game_skill_ability`, `game_map` and `game_taxi_node` | The seed and fixture rows in those seven tables, the reserved taxi nodes included, which this pass writes again | – |
| `--talents` | – | `game_talent_tab` and `game_talent` | The talents `seed_talents` writes | – |
| `globals` | `game_start_item` rows below id 1,000,000, which `dbc` owns | Every row of its tables | The seed and fixture rows in them, such as the seeded start position, crit rate, graveyard zone and createinfo spell | Package rows and claims: the Package Globals range is cleared with the rest |
| `creatures` | Creature templates from the Operator Template Range up, the Operator's and the Packages', with their defense, level stat, display and equipment rows. The import refuses to run when a kept display row's id is one it gives an imported display | Every other creature template, defense, level stat, display and equipment row, and every display combat reach, waypoint, formation, population and population member | Every population selection, so each population rolls again; the Operator's patrol waypoints; Operator edits to source creatures' templates and displays, which the bound cannot tell from source rows. Every creature spawn and live creature: Operator-authored spawns, Operator moves of source spawns and Instance copies go, with every threat list and spawned vendor's stock. The source spawns load again with their respawn timers at now, or never on an Instance map, whose Instances copy them | Package `update` claims on source creature templates; Package spawns |
| `gameobjects` | – | Every gameobject template, use requirement, trap, meeting stone, ritual, pool, pool member and pool link, and with `--dbc` every transport, which the DBC pass also loads from the same inputs | Operator edits to pool members, such as a moved herb node. Every gameobject, picked lock and pool copy: Operator-authored placements, Operator moves of source placements and Instance copies go. The static placements load again, each hidden when its Game Events hide it, and the pools roll again | Package gameobject templates, traps and placements, and Package `update` claims on source ones |
| `events` | – | Every Game Event, event link, event pool, event quest, event creature data and event mail row | Every Game Event status, so the next event pass brings every link to its state again | – (no Package writes them) |
| `spell` (`--spells`, or `--family spell`) | Spells from 50,000 up, the fixture, Operator and Package ones, with their effects, reagents, EventAI metadata, follow-ups and Form Sets; Form Set rows for Package Forms; Forms and spell groups the import does not name; every trainer offer outside 5,200,000–5,200,499 | Every spell below 50,000 with its effects, reagents, EventAI metadata, follow-ups and Form Sets; the Forms and spell groups it names, with their passives and rules; with `--trainer`, the curated offers 5,200,000–5,200,499 | The Operator's edit records of source spells (`game_operator_spell_source`) | Package `update` claims on source spells |
| `--spells --only` | Every spell it does not name, and the fishing markers of spells it does not name | The named spells and their rows, the Forms and spell groups it names, and with `--trainer` the curated offers | The Operator's edit records of the named spells | Package `update` claims on the named spells |
| `loot` | Pickpocket rows that name a creature or item from the Operator Template Range up, Operator-authored and Package rows included. The import refuses to run when such a row's id is one it numbers its own rows with, from 1 | Every other pickpocket row, and every skinning, gameobject, fishing and item loot row | Operator skinning loot is replaced: a skinning row is keyed by `skin_loot_id`, which names no creature, so the bound cannot tell it from a source row | Package loot rows the bound does not keep |
| `gossip` | Gossip menus, npc texts, text slots and options from `CURATED_RESERVED_ID_FLOOR` (1,000,000) up: the Fixture-Reserved band and the Package Gossip Range lie there | Every condition (every family's rows name them), and every other gossip menu, greeting, npc text, slot and option, every menu profile with its greetings and options, and every `game_gossip_script`, `game_gossip_option_detail` and `game_point_of_interest` row | – | Package menu profiles and their options, and Package `update` claims on source gossip rows |
| `quests` | – | Every quest template, text, flag, emote, objective, cast objective, reward, acceptance, availability, prerequisite, giver relation, reward mail, mail loot and `game_quest_script` row | The quest rows `debug_seed_scenario_fixtures` writes (ids from 5,090,000) and those the reward-letter and choice-reward debug fixtures stage, until those reducers run again | Package quests and their rows |
| `trainers` | – | Every trainer offer, mount trainer race and profession trainer prerequisite | The spell family's curated offers (ids 5,200,000 up) and Operator-edited offers, until a spell import with `--trainer` writes the curated ones again; the offers `debug_seed_scenario_fixtures` writes (5,090,012 and 5,090,013) and those the playerbots Package's fixture writes directly (5,098,201 and 5,098,203), until those reducers run again | Package offers |
| `casts` | Flat Cast rows (`game_creature_cast`, `game_creature_spell`) of creatures from the Operator Template Range up, Operator-authored and Package ones included | Every `game_creature_spell_list` and `game_creature_spell_list_slot` row | Every other Flat Cast row: a Flat Cast row outranks its entry's Spell List, and an Operator edit on a source creature cannot be told from a leftover Flat Cast row | Package Flat Casts on source creatures |
| `spellmeta` | Proc events from spell id 50,000 up: the seeded fixture ones and those of Package spells | Every spell chain, book successor, learn, enchant proc rate, enchant charge, target position, threat and cone row and every other proc event | – | Package chains and learns |
| `creature-ai` | – | Every broadcast text, summon and quest event requirement | – | Package broadcast texts, summons and requirements |
| `pets` | – | Every pet create spell and level stat row | – | – (no Package writes them) |
| battlegrounds | – | Every battleground template, battlemaster, spawn, entrance and text row | – | – |
| `--go-models` | – | Every door, button and chest collision model; each batch rebuilds every gameobject collider | – | – (no Package writes them) |

No Operator Content API writes a `dbc`, `globals`, `gossip`, `quests`, `spellmeta`, `creature-ai`,
`pets` or `events` table. A reimport clears Operator-edited trainer offers, Operator skinning loot,
Operator edits to gameobject pool members, and the Operator's edits to source creatures: their
templates, displays and Flat Casts. The `dbc` family owns the Random Property and
enchantment catalogue; the `items` family checks its Property Pool weights against the client's
catalogue and loads only the weights.

The script reads the profile's primary map with `--print-primary-map`. Without a profile on map 0,
it reads the default slice, forced creatures and Deadmines map from `--print-legacy-defaults`.
Before and after the import, the script compares the database's spatial maps with the maps that
`--print-scope-maps` reports for the same scope and source. Before the import it stops on any other
map unless `ALLOW_MAP_SWITCH=1` is set or the database is a fresh Shard. After the import any other
map fails the run. For
`full-world` that list follows the source, so it includes maps such as 269 and 451 that are not
in the profile's supported map list. Importing their rows does not make them ready for player entry.

All authored creature positions are retained, including nonselectable creatures and population
alternatives. Population metadata retains entry choices, count limits and chances; Game Event Links
come from the `events` family.
Creature pools retain supported count limits and chances. Nested or mixed memberships the Module
cannot express stay inactive with Compatibility Manifest findings.
The Module selects an initial population from that metadata. An open-world creature pool rolls a
place again as each member's corpse goes, and the winner comes up at that member's respawn time, so
the place moves among the pool's positions. Selections otherwise last until reimport, Instance
teardown or a [Game Event](schema.md#game-events) that moves them. Groups with world-state conditions remain dormant. A member's spawn shows or hides with its
Game Events, see [Game events](schema.md#game-events). Conditional squad positions with no SQL entry
choices remain inspectable source rows with entry zero and never become live entities.

Dungeon, raid and battleground source rows stay dormant in Instance zero. Creating a dungeon or
raid Instance copies its selected creatures and patrols into that Instance. The copies respawn
and are removed with the Instance. This supplies map populations; it does not supply missing
encounter scripts. The [battlegrounds family](#battlegrounds-family) says which
of a battleground map's spawns its rules show and hide. Continent terrain covers the full client
grid; imported spawn coverage does not imply complete collision coverage for every interior.
Zone-wide creature speech requires imported terrain and area metadata to resolve its audience.
Reimport clears creature copies in existing Instances but keeps their Instance leases. Recreate
those Instances before play resumes.

The EventAI compatibility gate still applies to the full catalogue. A larger scope does not
approve dropped rules or unknown behavior. Existing smaller profiles retain their shared starting
quest catalogue and their local quest-giver relations.

## Battlegrounds family

`--family battlegrounds` reads what vmangos `BattleGroundMgr` loads and writes six tables through
the Row Loader; [Battlegrounds](schema.md#battlegrounds) describes them.

The source tables are listed in `importer/src/world_import_battlegrounds.rs`. A battleground
type id other than 1, 2 or 3 is the finding `battleground_template_unknown_type`; a missing
broadcast text is `battleground_text_missing`. The family imports Warsong Gulch and Arathi Basin text ids, Alterac Valley herald and
armorer lines, and the server strings used in node announcements.

A link row names a source spawn guid and a Battleground Event, its `event1` and `event2`. The
importer keeps a link as vmangos `LoadBattleEventIndexes` does: both events set, and a
`battleground_events` row for the spawn's map and events (`battleground_event_undescribed`
otherwise). It writes the identity the `creatures` or `gameobjects` family gives that spawn in the
same World Import Scope, so the family needs no order among them. A link whose spawn the scope
leaves out is `battleground_event_spawn_absent`.

A buff has no link row. The importer writes one row with event 255 for each kept GameObject spawn
on a battleground map whose template is a trap with a spell, radius 0 and cooldown 3, which is
how vmangos `GameObject::Update` tells a buff from the other traps there. Arathi Basin has no buff
spawns: its rules make the fifteen buffs vmangos `BattleGroundAB::SetupBattleGround` adds.

For each nonzero `player_loot_id`, the family expands the selected `reference_loot_template`
through the same parser as creature loot.

The family replaces all six tables on each import and stamps `battlegrounds` in
`game_import_meta`. No Package claims its rows, so it has no Package stage. Start positions and
graveyards are `game_graveyard` ids from the `dbc` family.

## Creature EventAI family

`--family creature-ai` compiles source rows into Module-owned native definitions. The Source Profile
is `vmangos-1dfbc6b`; its column and value contracts apply to every family. Run a report without
`--apply`:

```sh
./target/release/lyracore-importer \
  --dump "$DUMP" --source-sha "$SOURCE_SHA" --family creature-ai \
  --world-profile "$WORLD_PROFILE"
```

The dry run prints the complete scoped Compatibility Manifest. Apply checks the same plan before
any SQL or definition reducer call. If a command has an unapproved value, the importer skips every
command with that script ID in the same table. The manifest reports unsupported scripts and the
events that cannot run because a script is unavailable. The [Source Profile](#the-vmangos-source-profile)
also reports which values caused the skips.

World Import Scope still controls compatibility claims. Positive subjects must name imported entry
templates. Negative subjects resolve through an imported spawn guid and become guid subjects.
Accepted summon dependencies enlarge the scope to a fixpoint. An out-of-scope rule is reported as
such and is not claimed as compatible.

One durable definition row owns one entry or guid subject. It contains source-ordered
`EventAiRule` values, and each rule contains an ordered `Vec<CreatureInstruction>`. The reader
resolves up to three command lists per source event. Native lists can contain more instructions. Entry
and guid definitions compose by source rule id, with entry order retained for an equal id.

The family replaces native definitions through the operator-only
`import_creature_ai_definitions` and `import_creature_ai_definitions_append` reducers. A
`creature-ai` import writes the `quests` and `gossip` families with it; [script
tables](#script-tables) says why. Broadcast text
and summon locations remain family-only SQL catalogues. The old flat `game_creature_ai_event` table
was removed.

Each subject revision is derived from its normalized native definition. A creature compares its
durable revision on its next behavior visit. A mismatch clears that creature's phase, Ranged
Posture, and Rule State before evaluation, then stamps the new revision. Cleanup does not scan the
Shard, touch another creature, replay an edge event, or undo a committed one-shot outcome.
Unchanged definitions keep their revision and Rule State across scheduled Module calls.

## Client catalogues and Transports

The standalone DBC pass combines vmangos taxi nodes with client TaxiPath and TaxiPathNode through
the in-memory MPQ patch chain. It validates every endpoint/path reference and every
`(path, node_index)` ordinal, client id against the vanilla 1..=256 mask range, reserved wire-id
collisions, and negative delays before its first `load_rows` call. Apply is a recoverable
clear-and-reload: `game_taxi_node`, `game_taxi_path`, `game_taxi_path_node` and
`game_taxi_path_transition` each clear and reload in their own transaction, in that order, with the
imported rows and the reserved fixture.
Between those transactions a reader sees new nodes with the old paths, then new paths with the old
points, so stop flights while the pass runs. A failure after the first of them leaves a partial
family, but `import-world.sh` stops on that failure and the next run clears each table again before
rebuilding it. No DBC bytes or generated catalogue artifact is written into the repository.

TaxiNodes mount fields name creature-template entries, despite the `wow_dbc` field name
`mount_creature_display_info`. The standalone DBC pass requires `--taxi-mounts <sqlite> --source-sha <actual commit>`
and resolves them through all selected creature templates, so import
order does not depend on which mount creatures have spawns in scope. The world import script
passes its existing `DUMP` input.

For each faction, a zero creature entry selects the other faction's entry before lookup. The node
also keeps whether the faction's own entry is nonzero (`own_mount_horde`, `own_mount_alliance`),
whether or not a display resolves, because the node-status query skips a node without the
Character's own team mount. A missing template, a template with no model, or a selected model
absent from `CreatureDisplayInfo` produces display zero and a warning. The Module then refuses that faction's flight before charging the fare.
An explicit missing entry does not fall back to the other faction. Invalid source fields fail
before the pass loads any DBC catalogue table.

`in_taxi_network` follows vmangos `sTaxiNodesMask` (`DBCStores.cpp:366-405`). The importer reads
the `spell_template` rows' `SPELL_EFFECT_SEND_TAXI` (123) misc values as spell path ids, and a node
is out of the network only when it has paths and every one is a spell path.

The catalogue stores the first nonzero model in the template's four model slots. This deterministic
choice omits the reference's random model and gender selection. The creature-entry lookup and
faction fallback follow [CMaNGOS Classic's taxi mount selection](https://github.com/cmangos/mangos-classic/blob/8ec338a1704e7dcb1c0213eb7ed58f9231ade40f/src/game/Globals/ObjectMgr.cpp#L6500-L6534).

The same pass builds the Transport catalogue, `game_transport`. Each row of the dump's `transports`
table names a type-15 `gameobject_template`. Its `data0`, `data1` and `data2` give the TaxiPath,
speed and acceleration, and `transports.period` gives the client's cycle in milliseconds. `map_id`
is the map of the path's first node. A missing template, a different GameObject type, a path
without imported points, or a zero speed, acceleration or period is omitted with a warning.

Stop play and disembark riders before replacing routes. A full World apply calls
`reconcile_world_transports` after loading the routes and taxi path nodes. It keeps unchanged
crossing deadlines, replaces stale ones and removes crossings for retired routes. If the reducer
refuses an occupied route or unusable timetable, keep play stopped. Earlier import batches are
already committed. Correct the input or passenger state and repeat the import before reopening.
For separate catalogue loads, call the reducer as Operator after both tables are complete.

Existing catalogues need the standalone DBC pass again with the same client and full dump. Updating
the binary alone does not repair stored displays. With flights stopped, an Operator can rebuild
them on the Shard with explicit targets:

```bash
cargo run --release -p lyracore-importer -- --server "$SPACETIME_SERVER" --db "$DB" \
  --dbc "$DBC" --taxi-mounts "$DUMP" --source-sha "$SOURCE_SHA"
# Review the dry run, then repeat with --apply during the import maintenance window.
```

This reloads all standalone DBC catalogues, including taxi nodes, paths and points. It preserves the
reserved taxi fixture. Flights already active retain their captured mount display until they end.

## Geometry Generations

`--terrain` and `--nav` stage each map's rows as a Geometry Generation, as `--vmap` does for
collision. `module/src/geometry_generation.rs` holds the lifecycle, `module/src/terrain.rs` and
`module/src/nav.rs` the rows. A generation has a kind code: 0 terrain, 1 navigation.

For scripted and random ground moves, `--nav` reads vmangos v6 Detour tiles from `mmaps/`
under the supplied data directory. Set `VMANGOS_MMAPS` to use a separate tile directory.
The importer reads `MMMXXYY.mmtile` files for the bounded slices, with the map number
followed by world X and Y grid indices. Without tiles the map uses the random-angle
fallback. On a map with tiles a failed random polygon lookup keeps the authored center.

Scripted point paths can cross steep ground unless the movement excludes steep slopes.
Random walks and attack rays skip the steep section of each cell. The Module reads both
the original cells and the extended format. Publish the matching Module before running
`--nav` again to populate steep polygons. Transport deck data is unchanged.

The walk grid holds one height for each point. It is the terrain, or the model floor that continues
from it, except in a raised city.

For each map in the World Import Scope, the importer:

1. Derives the generation id from a blake3 digest of the kind, the map, the source identity
   (`scope=<profile>`) and every cell in key order. A rerun with the same client data and profile
   resumes the same generation; different rows stage a new one.
2. Deletes the map's discarded generations of that kind, then calls `stage_geometry_generation`
   with the kind code, which records the expected cell count. A repeated stage of the same staging
   generation is accepted. The Module refuses a kind code it does not know.
3. Sends the cells to `append_terrain_cells` or `append_navigation_cells` as the BSATN of
   `Vec<TerrainCell>` or `Vec<NavigationCell>`, encoded by column name against the published
   table, in batches of at most 1,046,528 bytes. A terrain cell is 617 bytes, so 1,696 cells a
   batch. A navigation cell takes 1,568 bytes with an obstruction grid and 544 without,
   plus the variable-length polygon data. A cell with no obstruction stores an empty `obs`.
   On a resumed generation the importer first reads the stored keys and skips them.
   The Module also skips a cell it already holds unchanged and refuses one that differs.
4. Calls `activate_geometry_generation`. It refuses a generation that holds fewer cells than
   expected. Otherwise it marks the map's active generation of that kind discarded and this one
   active, and bumps the navigation revision once, in one transaction that writes three rows.
5. Calls `discard_geometry_generation` on the replaced generation until its row is gone, then
   deletes the map's legacy rows (below).

### What activation does to movement

Staging and appending change nothing that readers or moving units see. Each activation, of a
terrain or a navigation generation, bumps the navigation revision once. The revision is one
counter for the Shard, so every leg planned on a Route Path on any map sees its navigation inputs
change at its next advance pass: a creature halts where its client draws it, and a Character or a
bot on a leg halts at its stored point
([merged #1483](https://github.com/LyraCoreProject/LyraCore/pull/1483)). Each halt is one stop
leg, sent once; a unit halts once per activation it is walking a planned path through, and an
import of a profile with N maps activates N times. A leg with no waypoints is not checked and walks
on.

What moves a halted unit next is its own logic, which this change leaves as it was: a patrol
starts its next leg from its idle pass, a chasing creature steps again on its next chase step, and
a Package bot moves as its runner decides. A scripted move with pathfinding (`move:…:path`, vmangos
`SCRIPT_COMMAND_MOVE_TO`, `ScriptedMove` in `module/src/creatures/leg.rs`) does not: the script's
next command runs at its own delay, and the creature stays where it halted until the script moves
it again, so a quest or escort script's last move stops short of its point. A dynamic move with an
arrival relay walks a straight leg, which is not checked. Import with play stopped when quest
scripts may be running; a scripted move that plans again after a navigation change is a follow-up.

### Readers

Readers resolve the map's active generation of the kind, then find the cell by
`(generation_id, key)`. A map with no active generation of a kind reads that kind's legacy table:
`game_terrain_chunk` and `game_terrain_deep_water`, or `game_nav_chunk`, which a Shard imported
before Geometry Generations holds. After a generation activates, the importer deletes that map's
legacy rows of its kind: 64 `remove_legacy_terrain` calls of 16 columns, or 256
`remove_legacy_navigation` calls of 4 columns. [Legacy terrain](danger-zones.md#legacy-terrain)
and [legacy navigation](danger-zones.md#legacy-navigation) have the removal plans.

### Raised cities

A raised city stands far above terrain that nobody can reach. The navigation import decides for each
cell whether it is raised, and uses one ground for walking and for sight. A cell is raised when all of
this is true:

- No model comes within 10 yards above the terrain. A model that does shows that the terrain is in use.
- Model floors cover at least a fifth of the cell. Less is a lone platform.
- The cell belongs to a group of touching cells that meet the first two conditions, and at least two of
  them have flat terrain. Uneven terrain alone proves nothing: a mountain can also hang over a road.
  One flat cell can be a beach.

At each point of a raised cell, the ground is the floor on the largest surface: the one from which a
walker reaches the most floor in the whole city without a jump. So a street wins over the tunnel under
it, and neighbouring cells agree. If two floors at a point belong to the same surface, the lower one is
the ground: a street stays open under its overpass, but a cellar with stairs cuts the floor over it. A
canal bed under water joins no street, and it is the ground only where no larger surface lies over it. A
roof that is level with a neighbouring terrace joins that terrace. A face that looks down, or a floor
without standing room, is never the ground.

Steep terrain and terrain holes do not block a point that has a raised floor. Where no floor covers a
point, the terrain stays the ground and blocks as usual.

A Realm gets a change to this rule only from a new navigation import. The result depends on the import
slice, because `--box` can cut a city and make its surfaces smaller. Navigation Coverage derives each
cell alone and never raises one, so where it is enabled it can block a raised street.

### Navigation Coverage

`prepare_vmap_nav_coverage` derives a vmap generation's Navigation Coverage from its staged
triangles and the terrain heights active when it runs, and skips a cell that already has coverage.
The vmap generation id is a digest of the stored chunks: the model triangles and the
[format](schema.md#game_vmap_generation_chunk-modulesrcvmaprs) that packs them. A terrain import that
changes heights leaves the same vmap generation active. A navigation activation changes nothing here:
coverage reads no navigation row.

A terrain activation marks the coverage manifests of its map's verified and active vmap
generations incomplete, in the same transaction; a discarded generation's coverage is never read
and goes with its generation. Nothing else marks a manifest incomplete, so an incomplete manifest
means stale coverage. From then on readers merge no coverage on that map: walkability and
obstruction read the navigation generation alone, as they do with `nav_coverage_enabled` off.
`prepare_vmap_nav_coverage` and `finalize_vmap_nav_coverage` refuse stale coverage, so stale rows
can never be marked complete again. `clear_vmap_nav_coverage` deletes them in bounded calls and its
last call deletes the incomplete manifest; a preparation then starts as a first one does, with rows
and no manifest until it finalizes.

`lyracore-importer --vmap-prepare-coverage <id> --apply` clears stale coverage first, then derives
and finalizes every cell from the active heights. The terrain import runs it for each stale verified
or active vmap generation of the map after activation, so an interrupted refresh is finished by the
next terrain import of the map or by that command. Planned paths record whether coverage was
merged, so on such a map the activation halts them once and the coverage becoming complete again
halts them once more.

Do not run a coverage preparation and a terrain import of the same map at the same time. A
preparation that has not finalized has no manifest for the activation to mark, so its finalize
would mark complete cells derived partly from the replaced heights.

### Failures, partial imports and fixtures

A failed or interrupted run leaves the active generation in use. The next run of the same import
resumes. A run with other rows prints each other staging generation of the map with its cells and
size, up to about 650 MB for a full terrain map, and leaves it: it may be an import running now.
`lyracore-importer --discard-generation <id> --apply` deletes one in the same bounded batches and
refuses an active generation; [the rollout](operations/terrain-rollout.md#after-a-failure) has the
steps. An import of one map, such as a profile with one bounded slice, touches no other map.

Tests and Packages write terrain and navigation without an import through a map's fixture
generation ([schema](schema.md#terrain-and-navigation-modulesrcgeometry_generationrs-modulesrcterrainrs-modulesrcnavrs)).
It refuses while the Shard holds any imported generation or legacy row of its kind, on any map, so a
fixture never hides or changes what an import loaded on that Shard.

Before its first write the importer reads the published definition and refuses a Module without
`stage_geometry_generation`, `activate_geometry_generation`, `discard_geometry_generation`, the
kind's append and legacy removal reducers with this importer's parameter names, or without the
table columns it names. An importer from before Geometry Generations calls `import_terrain_chunks`
or `import_nav_chunks`, which the Module no longer has, so its first call fails and writes nothing.

## What the seeded fixture contains

`init` never reads a world-database dump, but not every id in the seeded fixture is invented. The
1.12.1 client renders items, spells and NPCs by numeric id against its own DBCs and item cache. A
fixture with fake ids would show blank tooltips, or collide with a real id that a later import
brings in. So the fixture reuses real vanilla ids and, for a few rows, real names and coordinates:

The items, spells, graveyards and start position are listed in `module/src/seed.rs`. Only a Module
built for tests adds the creatures, gameobjects and taxi fixture of `module/src/seed/test_world.rs`;
[Schema](./schema.md#7-the-seeded-fixture) gives the taxi id rules.

Each row is typed by hand, from facts about the 1.12.1 client and the public game world, not copied
from a third-party database. Content at the scale of a world import, hundreds of creature
templates, quests or loot rows, exists only where an Operator ran `./lyracore import` against their
own client and dump.

## Spell import and starter aura families

`importer/src/spell_dbc.rs` reads `DBFilesClient/Spell.dbc` in memory through `wow-mpq` and checks
the 173-field, 692-byte build-5875 layout. `wow_dbc` 0.3 omits column 21, InterruptFlags, so an
extra field restores alignment at the localized name, column 120. No client bytes enter the
repository. Spell output keeps its magnitude convention, base points plus one; unsupported effects
remain `E_SCRIPTED`. Reimport the `spell` family to give existing Realms new spell flags.

`importer/src/spell_overrides.rs` holds every per-spell correction: name-keyed rules apply to all
ranks of a spell, id-keyed rules to one spell. The binding corrections there map a summon event and
focus to the binding creature. They emit `E_SUMMON_HOSTILE`, retain the focus requirement and use a
360000 ms despawn delay. A changed spell shape does not receive this correction.

A name-keyed rule can give a spell's script effect the effect of the spell that the vmangos script
casts in its place, such as Flash of Light's heal 19993, and then adds the child's family flags so a
spell modifier aimed at the child changes the effect. Spell import applies `spell_mod` and
`spell_effect_mod` to the selected templates before deriving spell behavior and proc slots.
Effect indices 0 through 2 correspond to template slots 1 through 3. Overrides without a selected
template do not create spells. The spell editor starts from the effective values.

Every World Import Profile loads the same full Spell catalogue. Publishing the Module alone does not
correct stored Spell rows; that needs the Spell reimport and the curated class-spell pass.

The shipped aura policy is authored Module behavior. The importer does not load source
`spell_group` or `spell_group_stack_rules` into it.

**Unverified, and marked as such:**

- **Rule assignment per family.** `Spell.dbc` does not encode aura exclusivity; that lives in
  server-side data. The assignments (EXCLUSIVE_STRONGER everywhere except per-caster Blessings and
  latest-wins Well Fed) rest on observed 1.12.1 behaviour, not on a reference table.
- **Whether Blessing of Freedom, Protection, and Sacrifice share the Blessing exclusivity.** They are
  omitted rather than guessed at.
- **Expose Armor's magnitude**, which the client stores as a combo-point coefficient rather than a flat
  value. The policy tests use its 5-combo-point value.

Spell catalogue imports carry source custom flags, minimum target levels and effect coefficients.
The additive Module schema defaults old rows to flags 0, minimum level 0, single-target key 0
and coefficient -1.
Package Deltas created before these columns remain valid. New Base Snapshots and Datascript
clones include them. A negative coefficient adds no spell power. The importer writes the vmangos
computed coefficient for direct and periodic damage and healing effects, so an authored spell must
set an explicit coefficient to scale with spell power.

Direct SQL INSERTs and Rust Packages that construct rows directly must supply the appended fields.
SQL INSERT does not use migration defaults. The legacy fixture values on `game_spell` are
`custom_flags: 0`, `min_target_level: 0` and `single_target_key: 0`. On `game_spell_effect` they are
`bonus_coefficient: -1.0`, `equip_supported: false` and `modifier_mask_high: 0`. A modifier stores
the low 32 bits of `EffectItemType` in `p1` and the upper 32 in `modifier_mask_high`.

A Rust Package that constructs a `SpellGroup` must also supply
`power_rank: 0`, which keeps the group's amount-based ranking.

## Command lists in EventAI

The optional `game_creature_ai_script_policy.conditions` column holds one condition ID per
command. Zero skips the check. Existing policies default to no command checks. Reimport
creatures to compile newly supported scripts. Each check runs against the original source and
invoker or current victim after event selection, immediately before the command. A failed check
skips that command or stops its list when the command requests an abort.


The Module can keep up to three ordered command lists in a rule. Random selection chooses one
whole list. A failed command with abort-on-failure skips the rest of its list; other lists still
run. A check-result rule reopens after an aborted list, keeping effects already applied. The
not-casting policy checks the creature before it spends the opportunity. Event predicates use
the invoker, or the current opponent when there is no invoker. Map predicates check the creature
itself, including spawn and evade events without an invoker.

These policies follow `CreatureEventAI::ProcessEvent`, `ProcessAction` and
`Map::ScriptCommandStartDirect` in vmangos at
[`4641790`](https://github.com/vmangos/core/tree/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game).
The Rust implementation stores LyraCore policies, not source flag numbers. New persisted enum
variants follow the existing variants, so stored classic rules retain their discriminants.
Appended variants disconnect no client while the type keeps its size and alignment, and publishing
them deletes no data.

The published rule stores fieldless selection and execution enums. Command-list boundaries and
script event policies live in `game_creature_ai_script_policy`, keyed by definition revision and
source rule id. SpacetimeDB rejects adding payloads to the existing fieldless enums because their
stored size changes. This separate table preserves existing definitions on publish. An import
replaces definitions and their policies in one transaction; append batches preserve both. A script
rule with missing policy data cannot run.

Delayed command lists use relay definitions. A failure-policy instruction chooses whether later
commands continue after a refused command. The policy persists across scheduled steps. Aborting a
script ends pending runs with the same script id, source and selected target; already-started child
scripts with other ids keep running. Existing relay definitions retain their original failure
behavior because the appended `RelayRun.failure_policy` defaults to `None`.

The vmangos reader follows START_SCRIPT into `generic_scripts` and emits only the dependency
closure of accepted EventAI rules and the scripts described below. A refused child,
cycle or work budget drops its calling rule or script.
Delayed creature controls use the same phase, combat, aura and quest-credit operations as EventAI.
The manifest counts commands in all nine delayed-script tables and names each unsupported script.
`gameobject_scripts.id` is a spawn guid, as used by `GameObject::Use`, not a template entry.
Quest-end mail uses quest reward columns.

In EventAI and Relay scripts, command 55 selects the source creature's Spell List. The four `datalong`
ids and their `dataint` percentages form a single roll from 1 through 100. Zero ids and the
unassigned share clear the list. The importer refuses negative percentages, totals above 100,
and nonzero ids with zero weight or no loadable slots.

## Script tables

The importer reads delayed commands from nine vmangos tables. In order, they are
`generic_scripts`, `quest_start_scripts`,
`quest_end_scripts`, `gossip_scripts`, `event_scripts`, `creature_movement_scripts`,
`gameobject_scripts`, `areatrigger_scripts`, `spell_scripts` and `creature_spells_scripts`.
One compiler assigns the first seven tables three-bit tags and 29-bit script IDs. Area triggers
use tag 14 and 28-bit IDs. Spell and creature spell scripts use tags 30 and 31 with 27-bit IDs.
Generic scripts keep their IDs. Spell effect 77 starts the script with the caster and hit unit.

For creature interactions, the Module starts scripts with the creature as source and the Character
as its target, as `Player::AddQuest`, `Player::RewardQuest`, `Player::OnGossipSelect` and
`Player::GetGossipTextId` do at vmangos
[`d9173eca`](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp):

- a quest's `StartScript` when a Character accepts the quest from a creature;
- its `CompleteScript` when a creature rewards it, before the reward spell;
- a gossip option's `action_script_id` when the Character chooses the option;
- a `gossip_menu` row's `script_id` when a menu opens with that row's greeting.

For GameObject gossip, the object starts the greeting script with the Character as target.
The Character starts an option script with the object as target. A shared script must compile
to the same instructions for each starting pair.

The Module starts movement, object and event scripts as vmangos `WaypointMovementGenerator::OnArrived`,
`GameObject::Use`, `DoLootRelease` and `Spell::EffectSendEvent` do:

- a waypoint's `creature_movement_scripts` script when a patrol arrives there, from the creature
  to itself;
- a door's, button's, chest's or goober's `gameobject_scripts` script, keyed by its spawn guid,
  when a Character uses it, from the Character to the GameObject;
- the `event_scripts` script a goober's template names in place of that, a chest's when a
  Character empties it, and a SEND_EVENT spell's, from the caster to its spell focus.

An area trigger starts its `areatrigger_scripts` script with the entrant as both source and target.
As in vmangos `Map::StartAreaTriggerScript`, the script condition is checked before the timer starts.
The cooldown in seconds belongs to the trigger in that map instance. It applies even if the script
finds no nearby creature. Quest exploration, taverns and portals still work during the cooldown.

A goober opens its page or gossip before it checks the quest. It starts its use script only when
the required quest is incomplete. A
script started from a Character or a caster keeps only commands that need no creature to act:
Respawn GameObject and Open Door, which name their spawn, a summon, and commands whose target type
finds a creature to act. A quest a GameObject gives and a shared quest start no quest script.
vmangos starts none for a quest an item gives.
A `game_quest_script` row marks a quest whose event credit comes from its own acceptance script,
and the Module refuses to share that quest: its receiver could not complete it.

`game_quest_script` and `game_gossip_script` hold the references. The `quests` and `gossip`
families write a row only for a script the `creature-ai` catalogue carries, and that catalogue
retains scripts for quests that creatures in scope start or end and for menus that creatures
or GameObjects can open. Menu discovery follows submenu links and includes default options,
replacement menus and menus assigned by command 84. So a quest never waits for credit from a script
that cannot start. The three families share one compile. A `creature-ai` import writes the
`quests` and `gossip` families in the same run and replays their Package Deltas, so a quest event
requirement never names a script that no row starts. A `quests` or `gossip` import alone writes no
event requirement.

A script is kept whole or refused whole. A command, target type, flag or condition the compiler
does not translate refuses its script and every script that starts it, and the manifest names the
reason. A command whose condition the shared evaluator answers is kept behind a `skip-unless` step.
The step checks the condition on the source and target the command resolves to, and a failed
condition fails the command. A kept script runs each command at its delay in source order, by
delay, priority, then row. The request that starts a quest or gossip script only queues it: its
first commands run from the Relay Run schedule once the request has committed, as vmangos runs
them at the map's next update. A script an EventAI rule starts still runs its first commands at
once. A failed command is skipped, or ends the script when it carries abort-on-failure, as
[`Map::ScriptsProcess`](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Maps/Map.cpp#L2641-L2686)
does.

Command 3 samples its destination when the step runs. Type 1 adds world offsets to the target.
Type 2 measures X yards from the target’s edge toward the mover for a negative orientation and
in a random direction otherwise. Type 3 uses orientation as a random ground radius around XYZ.
Only point movement reports the authored point ID on landing. A forced move bypasses the root
and stun check. Reimport the creature AI catalogue to retain that flag on delayed moves.

A script outlives its source's death: a command the dead creature can still run, such as talk,
runs, and one that needs a living creature fails. Once the corpse is removed every command that
names the source fails, where vmangos still runs talk and summons from the unseen creature. A
Relay Run ends when its source starts a new life; on vmangos the respawned creature continues the
script. A Character who leaves the map is a missing target, as on vmangos.

## GameObject display bounds

The GameObject import matches `gameobject_template.displayId` to
`gameobject_display_info_addon.display_id`. It copies the unscaled local coordinates
`min_x` through `max_z` into the template's six `bound_*` fields. Templates without a
matching display use six zeros. Reimport the GameObject family to populate existing templates.

## The vmangos Source Profile

The importer uses `importer/manifests/vmangos-1dfbc6b.json`. Its column contract covers
consumed columns and the primary keys used for patch and build selection. Types use SQLite's
declared affinities. Checked row access still rejects incompatible values and numeric overflow.
Each table is checked before it is read, including empty tables. A missing column holds back reads
of that table; unrelated tables remain usable.

The profile approves event types, script commands, target types, condition types, and flag bits.
It checks command-specific flag fields separately, such as cast flags in command 15. Field-write
masks are checked per destination field, and threat-selection flags per target type. Movement
options and creature-group flags also have separate masks. Approved
values can still be unsupported by the Module; those receive Compatibility Manifest findings.
The Release importer skips a whole script or a single condition when it encounters an unapproved
value there. Unapproved values in other tables stop the import. Report those values with the
snapshot commit and import the locked snapshot. Missing tables, missing required columns and
changes to a required column's SQLite affinity still stop the import.

The Source Profile report groups `unapproved` findings by table, column and value. Each finding
counts occurrences in the snapshot and lists the affected script or condition IDs.
The final `World Source findings` line gives the snapshot commit, the number of distinct findings
and the affected tables. A dry run without `--source-sha` shows `unknown` for the commit.
Row counts compared with the accepted snapshot are informational.

Cargo runs in this repository (including CI), conformance imports and repository import scripts
set `LYRACORE_STRICT_SOURCE_PROFILE=1` to stop at the first profile rule with unapproved values.
The error includes the table, column, filters and values. To reproduce the Release default with
`cargo run`, set `LYRACORE_STRICT_SOURCE_PROFILE=0`. Diff and report commands keep all values
and still validate the schema.

## NPC Guardians

`E_SUMMON_GUARDIANS` is limited to NPC casters, template-level creatures and a caster-centered
zero-radius destination. A caster with more than 15 Guardians of the summoned entry skips the cast.
Losing the owner or moving more than 120 yards from it ends the summon. The vmangos importer admits
spell 5200 as this effect only while its source shape stays an NPC Guardian summon at the caster's
position with template levels and no secondary effect or script.

## EventAI cast flags

A compiled EventAI or Relay cast carries the vmangos `CastFlags` of command 15 that the World
Source uses: interrupt previous (1), triggered (2), force cast (4), aura not present (32) and target
casting (256). The importer refuses a cast with any other flag; no row uses one at the pin. vmangos
reads only datalong and datalong2 for command 15, so the importer ignores datalong3 and datalong4. A
cast of a spell that `spell_template` lacks is refused as `command:15:missing-spell`.

A creature's cast without force cast makes the checks of `Creature::TryToCast` that a Spell List
slot makes: it skips a harmful spell at a target immune to its school, a charm while one unit is on
its threat list, and a guardian summon while a guardian of that entry lives. A forced cast skips
them, and a Character's cast never makes them, as `Map::ScriptCommand_CastSpell` calls
`Unit::CastSpell` for a source that is not a creature.
