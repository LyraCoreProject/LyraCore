# World data import

This how-to covers the importer: how world content and client data reach a Realm's Shard, what each
pass checks, and what the seeded fixture contains. The everyday path is `./lyracore import`; the
[quickstart](./quickstart.md#getting-the-real-world) covers it. Use the commands below to run one
stage at a time or to inspect a dry run. Why the repository ships tools and no data is recorded in
[ADR 0001](./adr/0001-ship-tools-not-data.md),
[ADR 0003](./adr/0003-parse-world-data-never-execute.md) and
[ADR 0004](./adr/0004-import-world-data-from-vmangos.md). [Danger zones](./danger-zones.md) §2
lists the traps a content import can spring.

vmangos supplies world content, the server spell catalogue and seven replacements for client DBC
tables. The Operator's own 1.12.1 client supplies the remaining tables, terrain, navigation and
model geometry. `importer/scripts/pull-vmangos.py` fetches the SQLite snapshot into the ignored
`.import/` directory. LyraCore distributes neither source's data.

The globals pass imports `player_crit_per_agility` into `game_crit_per_agility`. It fills missing
levels by linear interpolation and requires positive rates at levels 1 and 60 for each class.
Melee crit uses the attacker's class and level, with level 60 rates above level 60. The demo
world seeds only warrior levels 1 and 60. **Existing Realms must reimport the globals family to
use the correct crit rates for every class and level.** Until a class/level rate exists, combat
and the Character sheet use the previous crit calculation: a 10% base plus
`agility / (level + 4)` percentage points, then aura and equipment bonuses. The Module logs a
warning once per Shard and records the first missing class and level in the private
`game_missing_crit_catalogue` table. This fallback preserves crit while the reimport is pending;
it does not provide the source-backed class rates.

The creatures pass stores the no-parry, no-block and no-defense flags in `game_creature_defense`,
and `immune_to_area` from vmangos `immunity_flags` bit 0x01 (`CREATURE_IMMUNITY_AOE`).
White melee reads these flags alongside facing, totem type, casting and stun state. Reimport the
creatures family to populate them on an existing Realm.
It also stores `mechanic_immune_mask` on `game_creature_template`, as vmangos stores it: bit
`mechanic - 1` per Spell.dbc mechanic ([mechanic numbering](./schema.md#mechanic-numbering)).
It stores `call_for_help_range` there too, the yards inside which a creature calls friendly
creatures for help; 0 turns the Call for Assistance and the Call for Help off. A negative range is a
`creatures.negative-call-for-help-range` finding and imports as 5, as vmangos loads it.
It stores `school_immune_mask` there too, bit `school` per spell school, as vmangos stores it.
It stores a template's rest state and behavior there as well: `mount_display_id`, the first four
spells of `auras` as `aura_1` to `aura_4` (a longer list is a `creatures.auras` finding),
`damage_school`, `immunity_flags` without the area bit, `spawn_spell_id`, `flags_extra` as
`extra_flags`, the `static_flags1` bits `NO_XP`, `UNKILLABLE`, `SESSILE`, `NO_AUTOMATIC_REGEN`,
`DESPAWN_INSTANTLY`, `NO_MELEE` and `IGNORE_COMBAT` as `static_flags`, and the `static_flags2` bit
`NO_CRUSHING_BLOWS` as `static_flags2`. A flag or immunity bit the Module does not read stays a
`creatures.static-behavior` or `creatures.template-behavior` finding, as does a `totem_spell_id`.
Each retained spawn stores its `wander_distance`, its respawn range (`spawntimesecsmin` as
`respawn_secs`, `spawntimesecsmax` as `respawn_max_secs`), its `spawn_flags`, and the rest state of
its `creature_addon` row at the highest patch the selected build has: `stand_state`,
`sheath_state`, `emote_state`, `mount_display_id` and four `auras`. A spawn with no addon row
stands with a sheathed melee weapon and takes its template's mount and Auras. The findings that
stay are `creatures.spawn-flags` (a flag other than `RANDOM_RESPAWN_TIME`),
`creatures.spawn-resources` (a health percent of 0 or less), `creatures.spawn-distance` (a
`visibility_mod`), `creatures.respawn-range` (a maximum below the minimum), `creatures.addon-state`
(a stand state or sheath state the client has no value for), `creatures.addon-display` and
`creatures.addon-equipment`. A spawn keeps its `health_percent` and `mana_percent` only when its
template has `NO_AUTOMATIC_REGEN`, as vmangos refills every other spawn; a warrior's mana percent
stays 100.
The pass also stores every `creature_display_info_addon` model's `combat_reach` at the selected
build in `game_display_combat_reach`, beside the display's CreatureDisplayInfo.dbc scale, which the
source reach is measured at. A model without a bounding radius is left out and keeps the default
1.5 yd, as `Unit::UpdateModelData` does. [Melee Reach](../CONTEXT.md#procs) scales the reach by the
unit's scale over the display's.

The globals pass imports selected `areatrigger_tavern` ids with `patch_min <= 10`. The Module
matches them to the imported `areatrigger_template` geometry for inn rest. Reimport replaces the
selected id set.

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
share global catalogues; spatial rows follow the selected World Import Scope.

The [migration censuses](../conformance/vmangos-port-census/README.md) compare production plans,
not observations of a Realm. The consumed floors
and their count-based rationale are in
[`vmangos-floors.md`](../importer/manifests/vmangos-floors.md). The
[Feature Ledger](../conformance/README.md) records known gaps,
including creatures whose behavior lives in vmangos C++ AI or has no source rows.

The vmangos globals Compatibility Manifest reports portal conditions that the Module cannot apply.
Those portals remain in the catalogue at current parity. The Module resolves graveyards from area
links first, then zone links when no area candidate meets its faction and destination checks. This
follows `GetClosestGraveYard` in [ObjectMgr.cpp at vmangos commit
464179081673cfd240f7ffe7f0daf96bca0b5a70](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/ObjectMgr.cpp#L7512-L7524).
The existing dungeon entrance and static fallbacks remain after the imported links.

`--dump <sqlite> --dbc <client Data> --dbc-diff` compares Spell and the seven other DBC replacements.
It reports shared fields, source-only fields, unmatched client columns, changed row and cell counts,
and bounded examples. The command only reads local files.

The `spell` vmangos family reads selected `spell_template` rows for spell headers, effects,
reagents and creature spell metadata. It keeps the existing effect translation and synthetic
markers. SpellCastTimes, SpellRange, SpellDuration and SpellRadius remain separate client tables.
The family also writes `game_form` and `game_form_spell` for the Forms that
`lyracore_shared::form::FORM_FACTS` declares, from the client's SpellShapeshiftForm.dbc and those
vmangos facts, including the conditions on Leader of the Pack and Heart of the Wild. It replaces
only those Forms and the Form Set rows below the Package Form Range, so a Package Form survives the
import. The Base Snapshot uses the same selected spell rows:

```bash
lyracore-importer --dump "$DUMP" --dbc "$CLIENT_DATA" \
  --spell-snapshot .import/base-snapshot.json
```

Package spell Deltas still apply after the base family import. Datascripts can load the complete
Snapshot even when a core synthetic effect uses slot 3. The Package API continues to accept slots
0 through 2; a Datascript that opens a spell with a core-only fourth slot is refused. At the pin,
this affects the Seal marker in `importer/src/spell_overrides.rs`.

Spells with `script_name` remain unsupported. Source `effectItemType` can hold a 64-bit spell-family mask,
as declared in [SpellEntry.h at the pinned vmangos commit](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/Spells/SpellEntry.h#L656).
The Module's existing modifier parameter retains its low 32 bits; the Compatibility Manifest
lists slots with higher bits. The extra coefficient, custom-flag and minimum-level columns carry
source spell behavior, as described below.

The `dbc` family replaces seven catalogues: faction, faction templates, areas, maps, taxi nodes,
skill abilities and area triggers. TaxiPath and TaxiPathNode remain separate client tables.
Taxi mount entries resolve through selected source creature templates and client CreatureDisplayInfo.
The import reports trigger cooldowns, conditions and scripts that the Module cannot represent.

Map has one named source exception. `map_template` supplies every gameplay column; the client's
`Map.dbc` supplies only `internal_name`, joined by map id, for WDT and ADT archive lookup. A missing
client row refuses the whole Map catalogue before any rows are replaced. Player limits, reset delays and ghost entrances are stored but do not
yet control gameplay. Other tables never mix vmangos and client columns.

The `creatures` and `casts` vmangos families use selected creature templates, spawn ranges,
entry choices, paths and spell lists. The creature plan preserves pool limits. Nested pools that
the current population model cannot express stay inactive and appear in the Compatibility Manifest.
Formations remain unsupported; the `events` family below ties spawns to Game Events.
Spawn choices use the consecutive nonzero slots in `id` through `id5`, stopping at the first zero,
as `ChooseCreatureId` does in [Creature.cpp at 4641790](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/Objects/Creature.cpp#L63-L76).
A zero `id` skips the spawn and records `creatures.spawn-entry-zero`.

The `casts` family imports each selected template's Spell List. `game_creature_spell_list` links
the template to its `creature_spells` row, and `game_creature_spell_list_slot` holds every slot
with its probability, target type and parameters, cast flags, first and repeat delays in
milliseconds, and script id. The import follows
[`ObjectMgr::LoadCreatureSpells`](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/ObjectMgr.cpp#L1950):
a probability of 0 or above 100 loads as 100, and a slot with a spell the World Source lacks,
with reversed delays or with select flags vmangos does not know is skipped. A list no selected
template names is not imported. A slot whose target type the Module does not resolve is imported
and never casts; the Compatibility Manifest lists it as `creatures.spell-slot-target`.
`creature_spells_scripts` is none of the [script tables](#script-tables) the Relay compiler
numbers, so no Relay Definition carries it: a slot with a script casts without it and is
listed as `creatures.spell-slot-script`. The family writes no row to `game_creature_cast` or
`game_creature_spell`: a row in one of them is an authored Flat Cast, which outranks the entry's
Spell List. It clears both tables except the rows of creatures from the Operator Template Range up. The Source Profile approves the slot columns, the nine cast
flag bits and the target types at the pin.

Creature health is rounded after the class-level health and template multiplier are multiplied.
Mana is the class-level mana times `mana_multiplier`, rounded, and the level row keeps the
class-level intellect and spirit. As `LoadCreatureClassLevelStats` does, a negative class-level
mana counts as positive and an intellect or spirit below 1 counts as 1. The
template keeps its first and last level's mana in `mana` and `max_level_mana`, and its source
`unit_class`, `civilian` and `racial_leader`.
Melee damage uses class-level damage, its multiplier and variance; armor uses class-level armor
and its multiplier. The importer stores every level in the template's range in
`game_creature_level_stats`. The Module uses those final values without its classic rank scaling.
The source's default rank rates are all one. Levels above the source stat range use the source's
linear extrapolation from level one to its highest level. Five unplaced level-zero templates at
the pin have no defined stat lookup and are omitted with findings. A placed level-zero template
stops the plan.

These rules follow `InitStatsForLevel` in
[Creature.cpp](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/Objects/Creature.cpp#L1791),
`LoadCreatureClassLevelStats` in
[ObjectMgr.cpp](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/ObjectMgr.cpp#L2090)
and the rank-rate defaults in
[World.cpp](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/World.cpp#L514).
The integer Module damage columns round the two derived damage bounds. Display rows retain source
weights and scales, resolving zero scales through CreatureDisplayInfo. Unit and client creature
type flags are derived from the source static flags. PC and NPC immunity bits are restored only
when a fully translated, unconditional spawn command list clears the bit. Random lists, aborting
commands, phase exclusions and conditional events cannot establish that clear. Other bits stay
unflagged and the Compatibility Manifest lists the template as `creatures.scripted-immunity`.
Only waypoint movement, type 2, emits paths. Trainer, vendor and gossip joins retain their
existing family ownership.

The cast plan joins `creature_template.spell_list_id` to `creature_spells`. It uses the first
available source spell as the primary cast and the existing rotation model for the remaining
spells. Slot probability, timing, target, flags and script detail remain unsupported. Accepted
EventAI summons and spell references extend the dependency closure.

The `pets` family loads what a Character's pet needs: `game_pet_create_spell` and
`game_pet_level_stats`. A creature's create spells are its `pet_spell_data` list at the client
build, through `creature_template.pet_spell_list_id`, else its `petcreateinfo_spell` row at the
patch, as vmangos `ObjectMgr::LoadPetCreateSpells` chooses. A create row's learn spell
(effect 36 or 57) is replaced by the spell it teaches, a spell the World Source lacks ends the
list and is counted as `pets.missing-spell`, and a creature without a first spell gets no row.
`game_pet_level_stats` takes each `pet_levelstats` row of level 1 to 255: health, mana, armor,
intellect and spirit. No Package claims either table, so the family has no Package stage.

The items import joins shared vendor offers through `creature_template.vendor_id` and removes
selected `forbidden_items` from vendor offers and creature loot. The unused `restores_power` flag is false for vmangos; food and drink behavior comes from item
on-use spells. Property Pool weights preserve four
decimal places with a common integer scale of 10,000. The Module uses relative weights.

Static WOW_PATCH conditions remove false offers and clear true conditions. Vendor offers retain
`incrtime` as `restock_seconds` and `itemflags` as `stock_flags`, including shared offers.
Offers with inconsistent zero values for `maxcount` and `incrtime` are omitted, as in
`ObjectMgr::IsVendorItemValid`. Runtime offer conditions remain unsupported and appear in the
Compatibility Manifest.
Existing Realms need one items reimport; see [vendor stock migration](danger-zones.md#vendor-stock-migration). The reader projects the
columns needed for narrow joins and spell checks, retaining the keys and fields needed for the
same patch/build selection. It never substitutes client spell fields into vmangos rows.

The loot family imports pickpocketing, skinning, chest and fishing tables after patch selection.
Creature loot stays in items and mail loot stays in quests. Forbidden items are removed before
reference expansion. vmangos zero-chance group members share the chance left by explicit members,
as described by `LootGroup::Roll` in [LootMgr.cpp at commit
464179081673cfd240f7ffe7f0daf96bca0b5a70](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/LootMgr.cpp#L1092-L1128).
Group-zero reference children roll independently. Each reference processes its selected group or
whole template `maxcount` times, with separate groups for each roll. Largest-remainder allocation
keeps each group's basis-point total equal to its intended share. An item row keeps its
`mincountOrRef`..`maxcount` stack range, and rows that `LootStoreItem::IsValid` rejects (a zero
`mincountOrRef`, or a `maxcount` below it) are skipped.
A creature or fishing loot row, or a reference those rows expand, whose condition is a
`CONDITION_ACTIVE_GAME_EVENT` keeps its event and reversed flag in `event_entry` and
`event_reversed`, and a group member with chance 0 keeps `equal_chance`; a reference's condition
passes to its items, and one whose item asks for another event fails the import. Other loot tables
keep no condition, so a reference that item loot reaches stays in the `loot.condition` count. Other
runtime conditions and quest-only skinning or fishing drops appear in the Compatibility Manifest.
Item-container and disenchant tables have no current world
import path; the manifest counts them as unsupported.

The gameobjects import selects template patches and spawn ranges, skips disabled spawns, and
translates source READY/ACTIVE states to the Module's closed/open states. A source ACTIVE chest
starts lootable because vmangos tracks its loot state separately from its animation state. Native packets convert
these back to the client's numbering. The authored gather entries (`GATHER_NODES` in
`importer/src/world_import.rs`) retain their skill and item rules; real type-25 fishing holes remain unsupported. Remaining spawn flags, animation, visibility,
respawn ranges and script names appear in the Compatibility Manifest. The import retains those
placements at current parity.

The `events` family reads `game_event`, `game_event_creature` and `game_event_gameobject` after
patch selection, as `GameEventMgr::LoadFromDB` does. Source times are read on the Realm Clock, in
UTC, and the zero date as 0. It links each spawn the creatures and gameobjects families keep, and
drops a link whose spawn they leave out. A top-level pool takes the first positive event among its
members, the lowest guid's lowest event: every creature pool member carries it instead of its own
positive events, and a GameObject pool rolls only while it runs. A negative event on a pooled
GameObject placement is counted as `events.pooled-absence` and not linked. An event the selection
leaves out gets a disabled row, as vmangos disables it, so its spawns stay hidden. Scripted events
(vmangos `hardcoded`) other than the Darkmoon Faire's, whose schedule the Module runs, appear in the
Compatibility Manifest as `events.scripted`. It also reads `game_event_quest`, keeping a quest's
first event and skipping event 0, and ties each `npc_vendor` or `npc_vendor_template` item whose
condition is a plain `CONDITION_ACTIVE_GAME_EVENT` to that event; the first offer of an item to a
creature decides, as the `items` family keeps it, after both leave out an offer with a stock limit
but no restock time, or the reverse. Those vendor items leave the `items.vendor-condition` finding.
It reads `game_event_creature_data` for the creature placements the creatures family keeps, skipping
event 0 and resolving `equipment_id` to its `creature_equip_template` items; an equipment, entry or
spell the World Source lacks becomes none, and a row left with nothing to change is dropped. A row's
model and an equipment entry with several item choices are not applied and appear as
`events.creature-display` and `events.equipment-choice`.
It reads `game_event_mail` and keeps a row whose event has a length above 0, whose race mask names
a playable race, whose quest is 0 or exists and whose sender is a creature template, as vmangos
does. vmangos reads the event as unsigned, so a negative (event stop) row names no event and is
dropped. The mail template is client data, so the Module checks it when it sends. The pinned World
Source has no rows.
A `creatures` or `gameobjects` import writes the `events` family with it. The Module rules are in
[Game events](schema.md#game-events).

Transports use selected build rows and template versions with the client's TaxiPath and
TaxiPathNode tables. `--go-models <client/Data> --dump <sqlite>` resolves door and
button meshes through the same template reader. The gameobjects census includes these two
companion catalogues, plus planned spawn counts for each consumed map floor.

The trainers family joins shared offers through `creature_template.trainer_id`. Shared offers
win when the same spell also appears on the creature's direct list. It keeps source wrapper spell
IDs and uses the selected wrapper's spell level when the offer has no required level. This follows
`LoadTrainers` in [ObjectMgr.cpp at the pinned commit](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/ObjectMgr.cpp#L10600-L10744).

vmangos profession offers come from its skill-step effects. Constant steps 1 through 4 grant
75 through 300 ranks, following [EffectLearnSkill at the same commit](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/Spells/SpellEffects.cpp#L2959-L2975).
Buying a profession offer grants both its skill cap and its resolved learned spell.
The import adds no synthetic profession offers. It keeps each offer's required skill and value.
Its manifest reports multiple learn targets and racial riding lines the Module cannot represent.

The quests family selects quest patches and relation ranges. Full profiles share the full quest
catalogue; other canonical profiles share the existing starter and instance catalogue. Giver
relations use the selected profile's enabled creature choices and GameObjects. Source exploration
or event flags add an event-credit requirement only when the same scoped import emits a translated
EventAI or script credit source for that quest, and no area-trigger objective already supplies it.
Otherwise normal imported objectives determine completion, except previously script-gated quests 2460
and 2608, which retain their gates even when the scene is unsupported. The Compatibility Manifest lists each
missing source under `quests.event-credit-without-source`; the event-credit ledger records the
refused SQL, absent dispatcher or C++ source reference. Only the `creature-ai` family replaces
`game_quest_event_requirement`; importing `quests` leaves that catalogue intact. The source flag meaning follows
[QuestSpecialFlags at the pin](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/QuestDef.h#L166-L167).

Reward mail uses `RewMailTemplateId`, `RewMailDelaySecs` and `RewMailMoney`. Sender zero retains the
Module's quest-ender sender rule. Used mail loot must be one unconditional item at 100% chance.
Each quest keeps `RewSpell` and `RewSpellCast` as `reward_spell` and `reward_spell_cast`. `RewXP`
supplies explicit rewards, following [Quest::XPValue at the pin](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/QuestDef.cpp#L180-L201).
The Module grants XP as that function does: `RewXP` in full up to five levels above the quest, then
80%, 60%, 40%, 20% and 10%; a quest with zero `RewXP` grants none. At level 60 it pays `RewMoneyMaxLevel`
and no XP, as [RewardQuest does](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L13136-L13141).
A negative `RewOrReqMoney` becomes `required_money`: the quest is incomplete until the Character holds
it, and the turn-in pays it. All five `RewRepFaction` and `RewRepValue` slots are kept.
Each quest keeps its required skill and value and its minimum and maximum reputation faction and
value.

The Compatibility Manifest also reports unavailable collect objectives, non-goober GameObject
targets, extra prerequisites, flags and reputation fields that the Module does not carry. It counts
each quest whose `StartScript` or `CompleteScript` the import does not keep
(`quests.start-script`, `quests.complete-script`) and each quest with such a script that a placed
GameObject gives (`quests.start-script-gameobject-giver`,
`quests.complete-script-gameobject-giver`); [script tables](#script-tables) has the rules.

`importer/src/source_selection.rs` owns patch 10 and build 5875 selection. Versioned tables keep the
greatest eligible patch or build per primary key, ordered by numeric key. Ranges include both
endpoints; patch-minimum-only and build-minimum-only tables have no upper bound. `skill_line_ability` requires build 5875. `forbidden_items` includes the
boundary in both directions. WOW_PATCH condition type 24 supports equality, at-least and at-most,
and refuses values outside patches 0 through 10 or comparison codes 0 through 2. The importer uses selected forbidden-item rows to remove vendor and loot entries.

The gossip reader resolves interleaved NPC text slots through `broadcast_text`, keeping gendered
strings and probabilities. It imports all source menus as profiles. At the pin, 13 script-command-84 targets exist in that catalogue. The command's meaning is
specified in [ScriptCommands.h at the pin](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/Maps/ScriptCommands.h#L316).
Accepted EventAI command lists can select these profiles. An option's script and a greeting's
script start as [script tables](#script-tables) describes; `game_gossip_script` names them.
Creature options use source NPC flag masks and menu-zero fallback, following
[Player::PrepareGossipMenu at the pin](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/Objects/Player.cpp#L11972-L12021).
Profile options cannot express those masks. Spawn-specific greetings,
confirmations, POIs, refused scripts and broadcast metadata are reported in the Compatibility Manifest. Payment and text
input options are unavailable because the Module cannot enforce those gates.

The native gossip handler follows positive submenu targets on gossip actions and evaluates the
new menu's conditions before it sends options. Talent reset requires a class trainer of the
Character's class and level 10 or above.
Greeting choice follows [the pinned source](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/Objects/Player.cpp#L12330-L12360).
The importer keeps each conditional greeting row in `game_gossip_greeting` (a creature's entry
menu) and `game_gossip_menu_profile_greeting` (a menu profile), and the last unconditional text in
`game_gossip_menu` and `game_gossip_menu_profile`; a menu with none uses `0xffffff`. At hello the
Module evaluates each conditional row's condition graph for the Character and shows the satisfied
row with the highest condition id, the earlier row on a tie; an unavailable condition never
satisfies. With no satisfied row it shows the unconditional text, as vmangos does.

`lyracore-shared::gossip::ConditionKind` owns runtime meanings and persistent encoding. Only the
importer translates source numbers into supported Boolean, quest, level, team, race/class and
Game Event kinds.
Patch predicates become constants at import time, with inversion preserved. Other kinds become an
unavailable sentinel. Unknown flags, missing references and unsupported predicates cannot become
eligible through inversion or OR. Existing condition rows retain their encoding.
See [Conditions.h at the pin](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/Conditions.h#L30-L138)
when extending the importer mapping, and add a named runtime kind before supporting a new meaning.

The forbidden-item rules follow [ObjectMgr.cpp at vmangos commit
464179081673cfd240f7ffe7f0daf96bca0b5a70](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/ObjectMgr.cpp#L10789).
WOW_PATCH follows [Conditions.cpp at the same commit](https://github.com/vmangos/core/blob/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/game/Conditions.cpp#L316).
The Rust implementation is independent. Tests cover selection boundaries, composite keys, duplicate
revisions, invalid ranges, each WOW_PATCH comparison and the read-only SQLite boundary.

## Fetching the vmangos snapshot

Run `python3 importer/scripts/pull-vmangos.py`. Its default output path resolves from the script
location to the checkout's ignored `.import/vmangos/`, regardless of the working directory. It reads
the current `db_latest` release through GitHub's API, resolves the commit in the SQLite asset name to
a full SHA, downloads that asset through the asset API, and checks GitHub's SHA-256 digest before
extraction. It reads only
`sqlite-dump/mangos.sqlite` from the zip. Other members are ignored, and a duplicate or symlink
SQLite member fails the fetch. The migrations query opens SQLite read-only with trusted schemas
disabled.

The CLI calls this standard-library Python script after consent. The notice identifies GPL-2.0
migrations from `vmangos/core` applied on top of base data from `brotalnia/database`, which has no
license file. The Operator supplies their client data. LyraCore does not redistribute either input.

`importer/scripts/vmangos.lock` records format version 1, the repository, accepted full commit, and
migration fingerprint. The fingerprint is the highest migration id plus the row count. File hashes
are download-integrity evidence, not snapshot acceptance. To accept a reviewed snapshot, run the
same script with `--accept-lock` and review the lock diff.

The archive and SQLite file stay under `.import/vmangos/<commit>-<digest-prefix>/`. The script writes
`.import/vmangos/current.json` with their paths, the actual commit, migration fingerprint, GitHub
digest and whether the accepted lock matches. For a changed commit, GitHub ancestry determines
whether the snapshot is newer, older or diverged from the previous lock. A changed migration
fingerprint at the same commit is reported without a direction. The lock stays unchanged unless
`--accept-lock` is supplied. Fetch does not evaluate the Source Profile. The importer checks the actual snapshot's column
contract and approved values before apply and records the supplied actual commit. If GitHub cannot compare an unreachable accepted commit and returns
404, `--accept-lock` can replace that lock after the archive and migrations checks pass.

Use the actual `sqlite_path` and `commit` from `current.json` as `--dump` and `--source-sha`.
Do not substitute the accepted lock commit. No downloaded data belongs in a commit or PR.

```bash
DUMP=$(python3 -c 'import json; print(json.load(open(".import/vmangos/current.json"))["sqlite_path"])')
SOURCE_SHA=$(python3 -c 'import json; print(json.load(open(".import/vmangos/current.json"))["commit"])')
export DUMP SOURCE_SHA
```

## Full source import

`--world-profile` selects the World Import Scope. `importer/manifests/world-profiles.json` defines
every profile: its bounded slices, whole maps, Deadmines route slice, forced creatures, primary map
and quest catalogue. Full-continent slices stop at ±17066.66 yards so inclusive cell indices stay
below 1024. `lyracore import` uses `alliance-single` on
`lyracore`; `full-world` imports every source map into one database. `full-eastern`,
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
navigation and the door and button collision models (`--go-models`). It does not pass `--packages`,
so it does not reapply Package Deltas, and the world import warns once per family:

```sh
WORLD_PROFILE=full-world DBC=/path/to/client/Data \
  DB=local-full-world SPACETIME_SERVER=http://127.0.0.1:3000 \
  bash importer/scripts/import-world.sh
```

Run a base import with play stopped. On a populated Shard the first creature-spawn call of a
reimport holds the Shard for about 3 s, because it despawns every live creature, and the first
creature-loot call for about 2 s; the batch paragraph below has the detail.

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
| `items` | Item templates from the Operator Template Range up, Package items included; loot and vendor rows that name such a creature or item | Every other item template, creature loot row, vendor offer and Property Pool weight | The stock of every vendor, an Operator NPC's included; seeded item templates and loot below the Operator Template Range | Package `update` claims on base item templates |
| Standalone DBC pass (`--dbc --taxi-mounts`) or the `dbc` part of a full import | `game_start_item` rows from id 1,000,000 up, which `globals` owns | Every row of the client catalogues: maps, factions, areas and area triggers, skills, auction houses, mail templates, race and class info, start items, graveyards, creature families, locks, durability, taxi nodes, paths and points, transports, and the Random Property and enchantment catalogue | The seed and fixture rows the Module writes into those tables (`seed.rs`, `seed/fixtures.rs`, `seed_compatibility_enchantments`); the pass writes the reserved taxi fixture and the compatibility enchantments again | – (no Package claims these tables) |
| `--family dbc` | Every other client catalogue | `game_faction`, `game_faction_template`, `game_area`, `game_area_trigger`, `game_skill_ability`, `game_map` and `game_taxi_node` | The seed and fixture rows in those seven tables, the reserved taxi nodes included, which this pass writes again | – |
| `--talents` | – | `game_talent_tab` and `game_talent` | The talents `seed_talents` writes | – |
| `globals` | `game_start_item` rows below id 1,000,000, which `dbc` owns | Every row of its tables | The seed and fixture rows in them, such as the seeded start position, crit rate, graveyard zone and createinfo spell | Package rows and claims: the Package Globals range is cleared with the rest |
| `creatures` | Creature templates from the Operator Template Range up, the Operator's and the Packages', with their defense, level stat, display and equipment rows. The import refuses to run when a kept display row's id is one it gives an imported display | Every other creature template, defense, level stat, display and equipment row, and every display combat reach, waypoint, population and population member | Every population selection, so each population rolls again; the Operator's patrol waypoints; Operator edits to source creatures' templates and displays, which the bound cannot tell from source rows. Every creature spawn and live creature: Operator-authored spawns, Operator moves of source spawns and Instance copies go, with every threat list and spawned vendor's stock. The source spawns load again with their respawn timers at now, or never on an Instance map, whose Instances copy them | Package `update` claims on source creature templates; Package spawns |
| `gameobjects` | – | Every gameobject template, trap, meeting stone, ritual, pool, pool member and pool link, and with `--dbc` every transport, which the DBC pass also loads from the same inputs | Operator edits to pool members, such as a moved herb node. Every gameobject, picked lock and pool copy: Operator-authored placements, Operator moves of source placements and Instance copies go. The static placements load again, each hidden when its Game Events hide it, and the pools roll again | Package gameobject templates, traps and placements, and Package `update` claims on source ones |
| `events` | – | Every Game Event, event link, event pool, event quest, event vendor item, event creature data and event mail row | Every Game Event status, so the next event pass brings every link to its state again | – (no Package writes them) |
| `spell` (`--spells`, or `--family spell`) | Spells from 50,000 up, the fixture, Operator and Package ones, with their effects, reagents, EventAI metadata, follow-ups and Form Sets; Form Set rows for Package Forms; Forms and spell groups the import does not name; every trainer offer outside 5,200,000–5,200,499 | Every spell below 50,000 with its effects, reagents, EventAI metadata, follow-ups and Form Sets; the Forms and spell groups it names, with their passives and rules; with `--trainer`, the curated offers 5,200,000–5,200,499 | The Operator's edit records of source spells (`game_operator_spell_source`) | Package `update` claims on source spells |
| `--spells --only` | Every spell it does not name, and the fishing markers of spells it does not name | The named spells and their rows, the Forms and spell groups it names, and with `--trainer` the curated offers | The Operator's edit records of the named spells | Package `update` claims on the named spells |
| `loot` | Pickpocket rows that name a creature or item from the Operator Template Range up, Operator-authored and Package rows included. The import refuses to run when such a row's id is one it numbers its own rows with, from 1 | Every other pickpocket row, and every skinning, gameobject, fishing and item loot row | Operator skinning loot is replaced: a skinning row is keyed by `skin_loot_id`, which names no creature, so the bound cannot tell it from a source row | Package loot rows the bound does not keep |
| `gossip` | Gossip menus, npc texts, text slots and options from `CURATED_RESERVED_ID_FLOOR` (1,000,000) up: the Fixture-Reserved band and the Package Gossip Range lie there | Every other gossip condition, menu, greeting, npc text, slot and option, every menu profile with its greetings and options, and every `game_gossip_script` row | – | Package menu profiles and their options, and Package `update` claims on source gossip rows |
| `quests` | – | Every quest template, text, flag, emote, objective, cast objective, reward, availability, prerequisite, giver relation, reward mail, mail loot and `game_quest_script` row | The quest rows `debug_seed_scenario_fixtures` writes (ids from 5,090,000) and those the reward-letter and choice-reward debug fixtures stage, until those reducers run again | Package quests and their rows |
| `trainers` | – | Every trainer offer | The spell family's curated offers (ids 5,200,000 up) and Operator-edited offers, until a spell import with `--trainer` writes the curated ones again; the offers `debug_seed_scenario_fixtures` writes (5,090,012 and 5,090,013) and those the playerbots Package's fixture writes directly (5,098,201 and 5,098,203), until those reducers run again | Package offers |
| `casts` | Flat Cast rows (`game_creature_cast`, `game_creature_spell`) of creatures from the Operator Template Range up, Operator-authored and Package ones included | Every `game_creature_spell_list` and `game_creature_spell_list_slot` row | Every other Flat Cast row: a Flat Cast row outranks its entry's Spell List, and an Operator edit on a source creature cannot be told from a leftover Flat Cast row | Package Flat Casts on source creatures |
| `spellmeta` | Proc events from spell id 50,000 up: the seeded fixture ones and those of Package spells | Every spell chain, learn, enchant proc rate, enchant charge and threat row and every other proc event | – | Package chains and learns |
| `creature-ai` | – | Every broadcast text, summon and quest event requirement | – | Package broadcast texts, summons and requirements |
| `pets` | – | Every pet create spell and level stat row | – | – (no Package writes them) |
| battlegrounds | – | Every battleground template, battlemaster, spawn, entrance and text row | – | – |
| `--go-models` | – | Every door and button collision model; each batch rebuilds every gameobject collider | – | – (no Package writes them) |

No Operator Content API writes a `dbc`, `globals`, `gossip`, `quests`, `spellmeta`, `creature-ai`,
`pets` or `events` table. A reimport clears Operator-edited trainer offers, Operator skinning loot,
Operator edits to gameobject pool members, and the Operator's edits to source creatures: their
templates, displays and Flat Casts. The `dbc` family owns the Random Property and
enchantment catalogue; the `items` family checks its Property Pool weights against the client's
catalogue and loads only the weights.

Run a base import with play stopped. One batch holds the Shard while it runs. The first
creature-loot batch clears 1.25 M rows and reloads its own, about 2 to 2.5 s. The first
creature-spawn batch of a reimport despawns every live creature and deletes every spawn, about 3 s
on a full-world Shard (measured 2026-12-02). The SQL `DELETE` and the packed spawn import before
`load_rows` held the Shard as long.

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
The Module selects an initial population from that metadata. Selections last until reimport or
Instance teardown; source pool rotation after deaths is not yet implemented. Groups with
world-state conditions remain dormant. A member's spawn shows or hides with its Game Events, see
[Game events](schema.md#game-events). Conditional squad positions with no
SQL entry choices remain inspectable source rows with entry zero and never become live entities.

Dungeon, raid and battleground source rows stay dormant in Instance zero. Creating a dungeon or
raid Instance copies its selected creatures and patrols into that Instance. The copies respawn
and are removed with the Instance. This supplies map populations; it does not supply missing
encounter scripts or raid lockouts. The [battlegrounds family](#battlegrounds-family) says which
of a battleground map's spawns its rules show and hide. Continent terrain covers the full client
grid; imported spawn coverage does not imply complete collision coverage for every interior.
Zone-wide creature speech requires imported terrain and area metadata to resolve its audience.
Reimport clears creature copies in existing Instances but keeps their Instance leases. Recreate
those Instances before play resumes.

The EventAI compatibility gate still applies to the full catalogue. A larger scope does not
approve dropped rules or unknown behavior. Existing smaller profiles retain their shared starting
quest catalogue and their local quest-giver relations.

## Battlegrounds family

`--family battlegrounds` reads what vmangos `BattleGroundMgr` loads and writes five tables through
the Row Loader; [Battlegrounds](schema.md#battlegrounds) describes them.

| Source table | Module table | Notes |
|---|---|---|
| `battleground_template` at the Source Profile's patch, `world_safe_locs_facing` | `game_battleground_template` | A type id other than 1, 2 or 3 is the finding `battleground_template_unknown_type`. `player_loot_id` is not imported. |
| `battlemaster_entry` | `game_battlemaster` | |
| `creature_battleground`, `gameobject_battleground`, `battleground_events`, `gameobject_template` | `game_battleground_spawn` | See below. |
| `areatrigger_bg_entrance` | `game_battleground_entrance` | |
| `broadcast_text` | `game_battleground_text` | Only the ids in `lyracore_shared::battleground::warsong::text`; a missing one is `battleground_text_missing`. |

A link row names a source spawn guid and a Battleground Event, its `event1` and `event2`. The
importer keeps a link as vmangos `LoadBattleEventIndexes` does: both events set, and a
`battleground_events` row for the spawn's map and events (`battleground_event_undescribed`
otherwise). It writes the identity the `creatures` or `gameobjects` family gives that spawn in the
same World Import Scope, so the family needs no order among them. A link whose spawn the scope
leaves out is `battleground_event_spawn_absent`.

A buff has no link row. The importer writes one row with event 255 for each kept GameObject spawn
on a battleground map whose template is a trap with a spell, radius 0 and cooldown 3, which is
how vmangos `GameObject::Update` tells a buff from the other traps there.

The family replaces all five tables on each import and stamps `battlegrounds` in
`game_import_meta`. No Package claims its rows, so it has no Package stage. Start positions and
graveyards are `game_graveyard` ids from the `dbc` family.

## Creature EventAI family

`--family creature-ai` compiles source rows into Module-owned native definitions. The Source Profile
is `vmangos-4641790`; its column and value contracts apply to every family. Run a report without
`--apply`:

```sh
./target/release/lyracore-importer \
  --dump "$DUMP" --source-sha "$SOURCE_SHA" --family creature-ai
```

The dry run prints the complete scoped Compatibility Manifest, including every unapproved result.
It records source, emitted instruction, normalized, excluded, and dropped counts separately. Event,
action, target, cast-flag, EventAI-flag, and dependency results remain grouped by source value and
reason. Dependency results retain the path from source rule and instruction slot to the referenced
catalogue value.

Apply checks the same plan before it returns work to the caller. Unapproved source values and
invalid dependencies refuse the family before its SQL or definition reducer calls. Approved source
values that the Module cannot express remain explicit unsupported findings.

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
is kept for migration safety and is not an evaluator boundary.

Each subject revision is derived from its normalized native definition. A creature compares its
durable revision on its next behavior visit. A mismatch clears that creature's phase, Ranged
Posture, and Rule State before evaluation, then stamps the new revision. Cleanup does not scan the
Shard, touch another creature, replay an edge event, or undo a committed one-shot outcome.
Unchanged definitions keep their revision and Rule State across scheduled Module calls.

The compiler supports speech, emote, cast, phase, flee, call-for-help, summon and Ranged Posture
instructions, plus the command-list controls described below. The unsupported ledger records
refused translations and behavior that vmangos keeps outside its database.

After import, `import-world.sh` verifies that native definition subjects are well formed and unique.
The Compatibility Manifest remains the authority for source values and dependency paths. Real-client
Verification should cover one source-backed rule and one creature with no native definition.

An import encodes every `load_rows` batch against the published Module and probes each table before
its first write, so a row the Module cannot hold refuses the run before it clears anything. Each
batch still commits on its own. Runtime constraints or a transport failure can leave a partial
import; stop play and rerun the same import before calling publish repair and resuming play.

## Client catalogues and Transports

The standalone DBC pass combines vmangos taxi nodes with client TaxiPath and TaxiPathNode through
the in-memory MPQ patch chain. It validates every endpoint/path reference and every
`(path, node_index)` ordinal, client id against the vanilla 1..=256 mask range, reserved wire-id
collisions, and negative delays before its first `load_rows` call. Apply is a recoverable
clear-and-reload: `game_taxi_node`, `game_taxi_path` and `game_taxi_path_node` each clear and
reload in their own transaction, in that order, with the imported rows and the reserved fixture.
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
   batch. A navigation cell is 1,564 bytes with an obstruction grid and 540 without, so 669 to
   1,938 cells a batch; a cell whose grid holds no obstruction stores an empty `obs`, as
   `game_nav_chunk` did. On a resumed generation the importer first reads the stored keys and
   skips them; the Module also skips a cell it already holds unchanged and refuses one that
   differs.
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
on. An import used to halt them on every batch.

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

| Lookup | Reads before | Reads after |
| --- | --- | --- |
| Height, area or liquid at a point | 1 primary-key find | 1 index find, plus the active terrain generation once per map per scope |
| Deep water at a point | 2 primary-key finds (the chunk and its deep-water row) | Same as height: deep water is a column of the cell |
| Walkability or obstruction of a cell | 1 primary-key find, plus 1 Navigation Coverage find while coverage is on | 1 index find, plus the coverage find, plus the active navigation generation once per map per scope |
| Without a scope | – | One more find per lookup: the active generation by map |

The movement update, the creature cycle, the melee pass and the Ground Area pass are scopes
(`geometry_generation::with_active_generations`, which `nav::with_cell_cache` enters); leg
planning, line of sight and route steps run inside them, and their nav cell cache already reads a
cell once per scope.

### Navigation Coverage

`prepare_vmap_nav_coverage` derives a vmap generation's Navigation Coverage from its staged
triangles and the terrain heights active when it runs, and skips a cell that already has coverage.
The vmap generation id is a digest of the model triangles only, so a terrain import that changes
heights leaves the same vmap generation active. A navigation activation changes nothing here:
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

### Costs

For one map:

| Step | Rows in one transaction | Bytes |
| --- | --- | --- |
| Append | ≤ 1,696 terrain or ≤ 1,938 navigation cells inserted | ≤ 1,046,528 BSATN |
| Activate | 2 generation rows and the navigation revision; a terrain activation also updates the map's coverage manifests | under 1 KB |
| Discard, terrain | Whole bands of 4 map columns until 6,000 cells are gone: at most 10,095 cells | ≤ 6.3 MB |
| Discard, navigation | Whole bands of 4 map columns until 2,500 cells are gone: at most 6,595 cells | ≤ 10.3 MB |
| Legacy sweep, terrain | 16,384 key probes in each legacy table | ≤ 10.1 MB of chunks (16 full columns) |
| Legacy sweep, navigation | 4,096 key probes | ≤ 6.4 MB (4 full columns) |

A full 64 by 64 tile grid is 1,048,576 cells, about 647 MB of terrain rows; a terrain generation
of that size takes 619 append calls and up to 175 discard calls. Navigation holds a row only for a
cell that is not plain walkable ground: a steep or holed terrain quad, or a model in reach.
Activation's cost does not grow with either. While a new generation stages, the map holds both,
so that kind's memory peaks at twice one map's rows. Measured on `starting-eastern` (map 0, 154
tiles, 29,796 cells): the clear-first terrain reducers took 1,242 calls carrying about 42.6 MB of
JSON; the terrain generation takes 18 append calls of 18.4 MB of BSATN (36.8 MB as hex), one stage
and one activation, and replacing it deletes the old generation in 5 discard calls.
Navigation on the same profile (24,557 rows, 1,314 with an obstruction grid): the clear-first
reducers took 1,050 calls carrying about 28.4 MB of JSON; the navigation generation takes 14
append calls of 14.6 MB of BSATN (29.2 MB as hex), one stage and one activation, and replacing it
deletes the old generation in 10 discard calls. The bytes stay about the same because the text
format left out the walk grid of a cell that is all walkable, and a generation row always holds
it.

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

- Items: a few dozen real ids so names, icons and tooltips render, such as 25 Worn Shortsword,
  6948 Hearthstone, 769 Chunk of Boar Meat and 2318 Light Leather. The starter-kit and
  profession-item blocks in `module/src/seed.rs` list them.
- Spells: about a dozen real ids used by the starter kit and profession recipes, such as 772 Rend
  and 133 Fireball.
- Gameobjects: the Goldshire gather-node demo, entries 1731 and 1732 (Copper and Tin Vein).
- Graveyards: five real Elwynn and Westfall world-safe-locations with their names and coordinates,
  in `module/src/seed.rs` and as fallback constants in `module/src/graveyard.rs`.
- The start position: the Northshire Valley coordinates where a new Human Warrior spawns.
- The taxi fixture: two reserved nodes, one one-way route with three points and a fare, and a
  nearby flight master. [Schema](./schema.md#7-the-seeded-fixture) gives its id rules.
- A few quest and NPC display strings used by the test fixtures.

Each row is typed by hand, from facts about the 1.12.1 client and the public game world, not copied
from a third-party database. Content at the scale of a world import, hundreds of creature
templates, quests or loot rows, exists only where an Operator ran `./lyracore import` against their
own client and dump.

## Starter aura families: provenance

`module/src/seed.rs`'s `seed_spell_groups` hand-authors the mutually exclusive aura families. This
records what its rows were checked against, because "hand-authored" is not the same as "unverified"
and the two must not be conflated.

**Reference source.** The Operator supplies build 5875 client archives. The importer reads
`DBFilesClient/Spell.dbc` in memory through `wow-mpq`. `importer/src/spell_dbc.rs` checks the 173-field,
692-byte layout for client comparisons. Server spell and enchantment effects use vmangos rows. Other DBC tables
still use `wow_dbc`. No client bytes enter the repository.

The Spell layout follows the pinned [SpellEntry definition](https://github.com/cmangos/mangos-classic/blob/8ec338a1704e7dcb1c0213eb7ed58f9231ade40f/src/game/Server/DBCStructure.h).
`wow_dbc` 0.3 omits column 21, InterruptFlags. Its named fields stay shifted through the effect arrays.
An extra field restores alignment at the localized name, column 120.

| Consumed fields | Build 5875 columns |
|---|---|
| ID, school, dispel, mechanic | 0, 1, 4, 5 |
| Attributes, AttributesEx1–4, stance mask | 6, 7..10, 11 |
| Explicit target flags | 13 |
| Required spell focus, cast time, recovery times | 15, 18, 19, 20 |
| Aura interrupt, Proc mask, chance, charges | 22, 24, 25, 26 |
| Maximum level, spell level, duration, power, cost, range, stack count | 27, 29, 30, 31, 32, 36, 39 |
| Reagents and counts, equipment class and masks | 42..49, 50..57, 58..60 |
| Effects, die sides, base dice, dice scaling, level scaling, base points | 61..63, 64..66, 67..69, 70..72, 73..75, 76..78 |
| Mechanics, target A, target B, radii, auras, amplitudes | 79..81, 82..84, 85..87, 88..90, 91..93, 94..96 |
| Multipliers, chain targets, item references, miscellaneous values, triggered spells, combo scaling | 97..99, 100..102, 103..105, 106..108, 109..111, 112..114 |
| Active icon | 118 |
| English name, family, complete 64-bit family mask | 120, 160, 161..162 |
| Damage class | 164 |

Spell import keeps magic hit testing, binary resistance, cannot-crit, always-hit and ignore-resistance
behavior in `cast_flags`. The magic hit flag comes from damage class 1, independently of effect kind.
Binary classification uses the original damage class, effects and aura types, before the effect
translation combines related aura types. It follows `Spells::IsBinary` in the
[pinned vmangos source](https://raw.githubusercontent.com/vmangos/core/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/SpellMgr.cpp).
Reimport the `spell` family to give existing Realms these flags.

Spell output retains its existing magnitude convention, base points plus one, and auxiliary-table
range, radius, duration and cast-time resolution. Item enchantments retain base points plus base dice.
The normalized input preserves all three slots and raw aura numbers. Unsupported effects remain
`E_SCRIPTED`, and unsupported item enchantment effects remain Stat Kind 0.

[Target definitions](https://github.com/cmangos/mangos-classic/blob/8ec338a1704e7dcb1c0213eb7ed58f9231ade40f/src/game/Spells/SpellTargetDefines.h)
define 6 as enemy and 21 and 57 as friendly units. The pinned
[target classification](https://github.com/cmangos/mangos-classic/blob/8ec338a1704e7dcb1c0213eb7ed58f9231ade40f/src/game/Spells/SpellTargets.cpp)
marks codes 9, 10, 17, 18, 22, 32, 39, 41 through 44, 46 through 50, 53, 55 and 63 as locations.
When a location in target A has a companion target B, target B decides the Module's unit routing.
Code 45 is a friendly chain unit and code 26 is a lock, so neither uses that rule. Code 0 means no
implicit target. For a `(0, 0)` pair, the importer uses compatible Spell header target flags, then
the source effect's default target. An unsupported effect keeps the scripted fallback. The importer
translates vanilla damage, movement and shapeshifting interrupt bits into the Module's compact
mask. Gouge's control and Stealth's speed penalty come from the third source effect. Their former
synthetic additions are removed. The Human Spirit maps directly to its percentage aura. Evocation
keeps its source spirit-regeneration aura in slot 0.
The authored seal marker remains because its Module behavior is not an equivalent DBC effect.
Recently Bandaged after a bandage, Weakened Soul after Power Word: Shield and Forbearance after a
bubble come from their vmangos script names as follow-up rows, not as synthetic effects
([follow-up casts](./schema.md#follow-up-casts)).

`importer/src/spell_overrides.rs` holds every per-spell correction: name-keyed rules apply to all
ranks of a spell, id-keyed rules to one spell. The binding corrections there map a summon event and
focus to the binding creature. They emit `E_SUMMON_HOSTILE`, retain the focus requirement and use a
360000 ms despawn delay. A changed spell shape does not receive this correction.

A name-keyed rule can give a spell's script effect the effect of the spell that the vmangos script
casts in its place, such as Flash of Light's heal 19993. The rule then adds that child spell's family
flags to the spell, so a spell modifier aimed at the child, such as Divine Favor or Improved Flash of
Light, changes the effect. Holy Light needs no child: the vmangos `spell_effect_mod` table makes its
script effect a heal, and `SpellModMgr::LoadSpellMods` sets Divine Favor's mask to `0x80202000`, so
the importer sets that mask too. The importer reads neither `spell_mod` nor `spell_effect_mod`.

Every World Import Profile loads the same full Spell catalogue. Publishing the Module alone does not
correct stored Spell rows; that needs the Spell reimport and the curated class-spell pass.

The shipped aura policy is authored Module behavior. The importer does not load source
`spell_group` or `spell_group_stack_rules` into it.

**Verified against the client (membership):** every id in all nine families, by spell name and rank
subtext. Corrections this produced:

| Family | Correction |
|---|---|
| Mark of the Wild | Rank 4 (`5234`) was missing from an otherwise complete 7-rank chain. |
| Paladin Blessings | Added Might rank 7 (`25291`), Wisdom rank 6 (`25290`), Sanctuary ranks 2-4 (`20912`/`20913`/`20914`), and the eight Greater Blessings (a Greater Blessing is the same buff as its single-target form). |
| Armor debuffs | Added Faerie Fire (Feral) ranks 1-4 (`16857`/`17390`/`17391`/`17392`), the druid's form-shifted cast of the same debuff. |
| Well Fed | Added the real food-buff ids alongside the sandbox's synthetic `50116`. |
| Fortitude, Battle Shout, Intellect, Spirit, Shadow Protection | No membership change. The existing ids matched the client. |

**Verified by reasoning over the client's own magnitudes (comparability):** `rank_is_comparable` was
`true` for eight of nine families and is now `true` only for Battle Shout, the sole family built from a
single rank chain. The client makes the bug concrete: Prayer of Fortitude rank 1 grants the same
stamina as Power Word: Fortitude rank 5, and rank 2 the same as rank 6, so comparing the two chains'
rank numbers would have refused a correct Prayer of Fortitude rank 2 in favour of a Power Word rank 6
of identical strength. Gift of the Wild ranks 1-2 sit at Mark of the Wild ranks 6-7 the same way. Those
families now compare effect magnitude, with an existing aura's stack count folded in.

**Unverified, and marked as such:**

- **Rule assignment per family.** `Spell.dbc` does not encode aura exclusivity; that lives in
  server-side data. The assignments (EXCLUSIVE_STRONGER everywhere except per-caster Blessings and
  latest-wins Well Fed) rest on observed 1.12.1 behaviour, not on a reference table.
- **Whether Blessing of Freedom, Protection, and Sacrifice share the Blessing exclusivity.** They are
  omitted rather than guessed at.
- **Expose Armor's magnitude**, which the client stores as a combo-point coefficient rather than a flat
  value. The policy tests use its 5-combo-point value.

The policy tests in `module/src/spell/stacking.rs` and `module/tests/aura_tick.rs` cover the families.

Spell catalogue imports carry source custom flags, minimum target levels and effect coefficients.
The additive Module schema defaults old rows to flags 0, minimum level 0, single-target key 0
and coefficient -1.
Package Deltas created before these columns remain valid. New Base Snapshots and Datascript
clones include them. A negative coefficient adds no spell power. The importer writes the vmangos
computed coefficient for direct and periodic damage and healing effects, so an authored spell must
set an explicit coefficient to scale with spell power.

Direct SQL INSERTs must supply `custom_flags`, `min_target_level`, `single_target_key` and
`bonus_coefficient` on their respective tables; SQL INSERT does not use migration defaults.

Rust Packages that construct these row types directly must supply all four appended fields.
The legacy fixture values are `custom_flags: 0`, `min_target_level: 0`, `single_target_key: 0`
and `bonus_coefficient: -1.0`. A Rust Package that constructs a `SpellGroup` must also supply
`power_rank: 0`, which keeps the group's amount-based ranking.

### Command lists in EventAI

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
SpacetimeDB classifies appended variants as a client-breaking schema change. A normal publish
acknowledges its pre-publish plan without deleting data; subscriptions then reconnect.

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

Weighted script choices use at most 100 slots. A zero slot means no script was chosen and follows
the command's failure policy. A provided target may be absent for commands such as speech and
starting another script. Commands that require a target still refuse an absent target. Casting
keeps triggered and interrupt-previous as separate options. Checked phase increments refuse an
increase past phase 31 instead of clamping it. The existing phase instruction keeps its behavior.

The depth, step and scheduled-work limits include translated control instructions and nested
script choices. These rules follow `ChooseScriptIdToStart`, `ScriptsProcess` and `TerminateScript`
at the pinned vmangos revision linked above.

The vmangos reader follows START_SCRIPT into `generic_scripts` and emits only the dependency
closure of accepted EventAI rules and of the quest and gossip scripts below. A refused child,
cycle or work budget drops its calling rule or script.
Delayed creature controls use the same phase, combat, aura and quest-credit operations as EventAI.
The manifest counts commands in all seven delayed-script tables and names each unsupported script.
`gameobject_scripts.id` is a spawn guid, as used by `GameObject::Use`, not a template entry.
Quest-end mail uses quest reward columns.

### Script tables

vmangos keeps delayed commands in seven tables: `generic_scripts`, `quest_start_scripts`,
`quest_end_scripts`, `gossip_scripts`, `event_scripts`, `creature_movement_scripts` and
`gameobject_scripts`. Each numbers its scripts on its own. One compiler turns every table into
Relay Definitions. A script's Relay Definition id holds its table's position in that list in the top
three bits and its own id below them (`ScriptTable::relay_id` in `lyracore-shared`), so a generic
script keeps its id, which is what START_SCRIPT and a summon's script name. An id above 536,870,911
has no Relay Definition id; the largest at the pin is 13,491,002.

The Module starts a script in four places, each with a creature as its source and the Character
as its target, as `Player::AddQuest`, `Player::RewardQuest`, `Player::OnGossipSelect` and
`Player::GetGossipTextId` do at vmangos
[`d9173eca`](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp):

- a quest's `StartScript` when a Character accepts the quest from a creature;
- its `CompleteScript` when a creature rewards it, before the reward spell;
- a gossip option's `action_script_id` when the Character chooses the option;
- a `gossip_menu` row's `script_id` when a menu opens with that row's greeting.

`event_scripts`, `creature_movement_scripts` and `gameobject_scripts` have no dispatcher, so the
manifest lists each of their scripts as `no-dispatcher`. A quest a GameObject gives, a shared quest
and a GameObject's gossip start no script either. vmangos starts none for a quest an item gives.
A `game_quest_script` row marks a quest whose event credit comes from its own acceptance script,
and the Module refuses to share that quest: its receiver could not complete it.

`game_quest_script` and `game_gossip_script` hold the references. The `quests` and `gossip`
families write a row only for a script the `creature-ai` catalogue carries, and that catalogue
carries a quest or gossip script only when a row of this import can start it from a creature: a
quest a creature placed in the import's scope starts or ends, or an option or greeting of a menu a
creature opens. Such a menu is an imported creature template's `gossip_menu_id`, menu 0 for default
options, or a submenu an option of those leads to. So a quest never waits for credit from a script
that cannot start. The three families share one compile. A `creature-ai` import writes the
`quests` and `gossip` families in the same run and replays their Package Deltas, so a quest event
requirement never names a script that no row starts. A `quests` or `gossip` import alone writes no
event requirement.

A script is kept whole or refused whole. A command, target type, flag or condition the compiler
does not translate refuses its script and every script that starts it, and the manifest names the
reason. A kept script runs each command at its delay in source order, by delay, priority, then
row. The request that starts a quest or gossip script only queues it: its first commands run from
the Relay Run schedule once the request has committed, as vmangos runs them at the map's next
update. A script an EventAI rule starts still runs its first commands at once. A failed command is
skipped, or ends the script when it carries abort-on-failure, as
[`Map::ScriptsProcess`](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Maps/Map.cpp#L2641-L2686)
does.

The compiler follows `Map::FindScriptFinalTargets` for who acts and on whom. It swaps source and
target for flag 1, finds the target the `target_type` names, swaps again for flag 2 and makes the
source its own target for flag 4. It translates target types 0 (the target given), 10 (the nearest
living creature of an entry in a radius), 11 (a creature spawn), 13 (the nearest GameObject of an
entry) and 14 (a GameObject spawn). A search starts from the creature the script started from, so a
swapped command that would search from the Character is refused. A spawn must be in the import's
scope, a creature template must be imported, and a pooled GameObject spawn is refused because its
Shard guid is its pool point's. Flag 16 (skip missing targets) and every command condition that is
not always true are refused.

Translated commands, by vmangos number, each with a creature acting: 0 talk, 1 emote, 3 move to
fixed coordinates, 4 modify flags (the gossip and quest-giver NPC flags, the two immune-to unit
flags), 7 quest explored, 8 personal kill credit, 10 summon creature, 14 remove aura, 15 cast spell,
18 despawn, 21 active object, 22 faction, 25 run, 26 attack start, 27 update entry, 28 stand state,
31 terminate script by a nearby creature, 35 turn to, 39 start script, 42 melee, 43 combat
movement, 44 phase and 59 react state. A command where a Character or a GameObject would act is
refused.

Where the Module does less than vmangos, the command still runs and the difference is fixed:

- Move (3) with `MOVE_PATHFINDING` follows a Route Path when navigation finds one that arrives at
  the point, which a Route Path can within 112 yd. Otherwise, and without the option, it walks one
  straight leg. So the move always ends at the point, as `MOVE_FORCE_DESTINATION` asks. A travel
  time sets the speed over the straight distance, as on vmangos, so a longer route takes longer.
  The creature's idle movement leaves the leg alone until it lands. `SF_MOVETO_FORCED` changes
  nothing, because the Module does not check whether a rooted or stunned creature can move.
  `SF_MOVETO_POINT_MOVEGEN` changes nothing either: no leg reports its arrival, so a nonzero point
  id is refused. Every other MoveOption is refused: straight path, fly, cyclic and falling.
- Summon (10) takes the timed `TempSummonType` values 1 to 4, 9 and 10, each with its rule from
  `TemporarySummon::Update`: whether its time runs down in combat, and whether it leaves at death
  or keeps its corpse. Where vmangos waits for the corpse to decay, the corpse stays the Module's
  60 s corpse time, or what is left of the summon's time when that is shorter, and then until no
  Loot Roll or withheld item waits on it. Types 5 to 8 and 11 are refused. A summon an EventAI rule
  makes itself names no type and keeps type 2's rule. `SF_SUMMONCREATURE_UNIQUE` and `UNIQUE_TEMP`
  count creatures of the entry around the summoner, the dead too for types 3 and 4, where the
  Module sees a dead creature only while its corpse lies. The summon's generic script starts with
  the summon as source. Null AI and an attack target other than the script's target are refused.
- Emote (1) plays an emote once through `SMSG_EMOTE`, and a state emote stays in the creature's
  `UNIT_NPC_EMOTESTATE`. Emote 0, which clears the state, is refused.
- Faction (22) lasts until the creature's next life for flags 0 and 1, where vmangos keeps a flag-0
  faction across a respawn, and until combat stops or the next life for flags 2 and 3. A flag that
  restores on reaching home is refused.
- Despawn (18) of the script's own source must be its last command to run; a later one refuses the
  script, because the Module removes the creature where vmangos keeps it unseen.
- Turn to (35) turns once toward the target or to the given orientation.

A script outlives its source's death: a command the dead creature can still run, such as talk,
runs, and one that needs a living creature fails. Once the corpse is removed every command that
names the source fails, where vmangos still runs talk and summons from the unseen creature. A
Relay Run ends when its source starts a new life; on vmangos the respawned creature continues the
script. A Character who leaves the map is a missing target, as on vmangos.

Creature speech chooses the text for the current display's gender, using
`creature_display_info_addon` at the selected build. Female and unspecified genders use nonempty
female text, otherwise male text, as in `ObjectMgr::GetBroadcastText` at the pinned revision.
EventAI and delayed speech share that rule. The display catalogue appends a zero-default gender
column. Missing model metadata and the source's separate
50% alternate-gender model choice remain Compatibility Manifest findings.


The vmangos encounter bindings use the pinned instance script fields. Kelris uses field 10,
Tomb of Seven uses 3, Alzzin uses 11, and Avatar uses 8. Razorfen ward keepers use field 1,
Shadowfang bosses use 2/3/4, Wailing Caverns uses 0/1/2/3/5, Ohgan uses 5, and Rajaxx uses 2.
Bindings carry reset, begin, fail and complete signals. Source state 0 means reset to the Module's
not-started state. Alzzin also supports the wall-breaking special signal.
The pinned Tomb rows use field 4, which belongs to Lyceum; those rows remain unsupported. Ohgan's
special state does not send Mandokir downstairs in this source, so it cannot use the classic signal.
Anacondra's special state remains unsupported. A binding does not
install an encounter Package handler.

These fields and effects were checked in the
[vmangos instance scripts at the pin](https://github.com/vmangos/core/tree/464179081673cfd240f7ffe7f0daf96bca0b5a70/src/scripts).
The importer accepts a binding when the creature has a selected spawn on the bound map.
Additional appearances on other maps do not change the binding. Rajaxx encounter notifications
are eligible only in map-509 Instances. His map-1 spawn line, map-509 spawn faction and evade yell
use source map predicates. Display-template dependencies come from each accepted command. Fixture identifiers remain unavailable as subjects, broadcasts and display dependencies.

The condition reader follows `Conditions.h` at the pinned source: 33 is map, 15 is level,
6 is team, 9 is quest-taken and 12 is an active Game Event, alone or reversed. State 0 accepts
active quests and state 1 requires incomplete objectives. Level and quest state 2 remain
unsupported.
Static conditions use 0 (always), 24 (patch), -1 (and), -2 (or), and -3 (not); these numbers also
match that header. Other flagged runtime conditions remain unsupported.

### The vmangos Source Profile

The importer uses `importer/manifests/vmangos-4641790.json`. Its column contract covers
consumed columns and the primary keys used for patch and build selection. Types use SQLite's
declared affinities. Checked row access still rejects incompatible values and numeric overflow.
Each table is checked before it is read, including empty tables. A missing column holds back reads
of that table; unrelated tables remain usable.

The profile approves event types, script commands, target types, condition types, and flag bits.
It checks command-specific flag fields separately, such as cast flags in command 15. Field-write
masks are checked per destination field, and threat-selection flags per target type. Movement
options and creature-group flags also have separate masks. Approved
values can still be unsupported by the Module; those receive Compatibility Manifest findings.
Unapproved values refuse dry run and apply with the table, column and values. Row counts compared
with the accepted snapshot are informational and appear in the Source Profile report.

Use the actual `commit` from fetch's `current.json` as `--source-sha`. vmangos apply requires a full
commit id and records it in `game_import_meta`; it does not substitute the accepted profile commit.
The profile accepts a changed snapshot when its column contract and approved values pass.

### NPC Guardians

`E_SUMMON_GUARDIANS` is limited to NPC casters, template-level creatures, a caster-centered
zero-radius destination. A caster with more than 15 Guardians of the summoned entry skips the cast;
otherwise the full amount is summoned. One template-level roll applies to every
Guardian in the cast. Guardians inherit their owner's faction.
They keep their own combat target, assist their owner and attack nearby hostile units. They may
continue fighting after the owner dies. Losing the owner or moving more than 120 yards from it ends
the summon. A positive spell duration counts down during combat; zero has no timer. Death leaves a
non-lootable corpse for 15 seconds. EventAI action 56 removes these Guardians by entry without
removing ordinary EventAI summons.

The summon expiry table appends `guardian_faction` with a typed `None` default. A Guardian's original
faction survives EventAI presentation changes and resets. Existing temporary summons
retain their timer, which restarts while engaged. These rules were derived from `SpellEffects.cpp`,
`Pet.cpp` and `PetAI.cpp` at vmangos `464179081673cfd240f7ffe7f0daf96bca0b5a70`.

The vmangos importer admits spell 5200 as this effect only while its source shape remains an NPC
Guardian summon at the caster's position with template levels and no secondary effect or script.
It checks the summoned template and adds it to scoped imports. VanCleef's force-cast flag on this
self-cast bypasses no additional Module admission rule; ordinary spell Gates still apply. Other
force casts remain unsupported.

Nearby EventAI and relay speech carries `broadcast_text.sound_id` into `SMSG_PLAY_SOUND`, sent to
observers of the speaker. Existing broadcast rows receive a zero default. Zone-wide broadcasts
with sound remain unsupported. Sound and text behavior follows `DoScriptText` and
`WorldObject::PlayDirectSound` at the same pinned vmangos revision.
