# Schema

This page is a map of the data model, not a copy of it. Every table is a Rust `#[table]` struct in
`module/src/**`, or in a Package compiled into the same Module. Where this page and the code
disagree, the code wins. Read a struct for its columns; this page records what the struct cannot
say: invariants, why a column exists and ordering rules.

[`architecture.md`](./architecture.md) explains how the tables fit into the runtime.
[`danger-zones.md`](./danger-zones.md) §1.2 is the authority for migrations.

## 1. Conventions

- **Naming.** Core tables take the `game_` prefix; Package tables take `pkg_<name>_`. External gtker
  crates keep their `wow_` names.
- **Catalog.** `module/build.rs` re-exports each Core table under `crate::tables` and the crate
  root. A table Packages must not rely on goes in `crate::outside_table_catalog!(..)` in its
  declaring file; [`module-build.md`](./module-build.md) has the rules.
- **Visibility.** `public` means any connection can subscribe to the table. Without it the table is
  private, and only the Shard's owner can read it. The Native Host connects in process as that
  owner.
- **RLS.** The Module declares no `#[client_visibility_filter]`; §4 says why. `module/Cargo.toml`
  keeps SpacetimeDB's `unstable` feature, because the attribute needs it.
- **Migration discipline.** Every table grows by END-appending a column with an explicitly typed
  `#[default(...)]`. Ordering-sensitive data uses explicit sequence or timestamp columns, never
  auto-inc ordering.
- **Retired columns.** SpacetimeDB 2.14 cannot remove a column, and its table macro names the stored
  column after the Rust field, so a retired column keeps its field name. Every `owner_identity`
  column, and each column that copied it, is retired: new rows write
  `crate::tables::RETIRED_OWNER_IDENTITY` and nothing reads it. `retired_owner_identity_tripwire` in
  `crates/lyracore-source-scan/src/tripwires.rs` names them and refuses any other use of their field names.
  `game_party_character.identity` is retired by convention only, because its name is too generic to
  scan.

`game_npc_text_slot` stores the broadcast language and three pairs of emote delays and IDs.
Existing rows default to zero. Reimport `gossip` after publishing to populate them and to
recover closing options. Both option tables store source menu -1 as `u32::MAX`. Zero keeps
the current menu open.

`game_native_player.gossip_root_menu_id` is the root of the open gossip menu, 0 for the creature
entry menu. Submenu selections keep this root so a Runtime Script menu replacement invalidates the
open menu.

`game_native_world_connection.proven` holds the Account name and Session key the connection's world
proof covers. World authentication and Handoff adoption write it after they verify the proof, and
the Gate refuses an authenticated connection without one. The Host does not decode this table.

`game_native_player.latency_ms` holds the last in-world ping's round trip in
milliseconds. New sessions start at zero. Charge caps the sum of latency,
movement age and batching delay at 1,500 ms.

`game_native_player.teleport_started_micros` records when a native teleport began, for the near
teleport timeout. World ports do not use this timeout.

The `game_directory_clock` row carries the greatest observed directory revision across World Shards.
See [Character Transfer](character-transfer.md) for the ledger and Handoff ordering.

`game_character_profile` is a private directory projection. Its revision orders name and faction
facts and deletion tombstones independently of delivery order. World Shards send their changes in
[Peer Calls](architecture.md#peer-calls) of the Character profiles kind. A World Shard keeps each
deletion it reported in the private `game_unconfirmed_deletion` until its Realm Shard accepts it,
for its next full report; the Realm Shard sends profiles to World Shards as [Peer
Reports](architecture.md#peer-reports). See [contacts across World
Shards](architecture.md#contacts-across-world-shards).

`game_creature_level_stats` holds final health, damage, armor and mana by template and level, and
Agility for armor plus Intellect and Spirit for mana regeneration in combat. Strength, Agility
and the class-level melee and ranged attack powers determine how stat and attack power Auras
scale weapon damage. Rows without attack power support only percent changes until reimport.
Percentage spell costs use `base_health` and `base_mana` before template multipliers. Older sources without these
columns use the unscaled class pools. `game_creature_display`
holds weighted display choices by template. A template stat change takes precedence over level rows
when its endpoint values no longer match the imported endpoints. The presence of level rows for an
entry preserves the imported stat convention even after an edit changes the template endpoints;
edited values never acquire classic rank multipliers. An authored display or scale change likewise
takes precedence over the imported display choices. vmangos imports replace the level rows with
selected source class-level stats. `game_display_combat_reach` holds combat reach, bounding radius, native scale and collision height by display id,
filled by the creatures import. `game_creature_equipment` holds a template's weighted virtual
equipment choices, as main hand, off hand and ranged item entries, from vmangos
`creature_equip_template` through `creature_template.equipment_id`. The creatures import makes an
item the World Source lacks or no hand holds no item, and keeps a choice of weight 0, which is never
chosen. `game_encounter_equip` holds what each creature in the world shows: the three item displays
and the item entries they came from. A creature takes a choice by weight as it enters the world, or
none, unless its event data gives it equipment (vmangos `Creature::LoadDefaultEquipment`); it
chooses again when it takes another template in place, when its event equipment comes off and when a
relay's `set-equipment` resets it. While a transform Aura holds a creature, it shows a choice of
the transform template's equipment, or none, and takes one of its own again as the Aura ends. A
template whose choices all weigh 0 keeps what the creature shows, as vmangos
`Creature::LoadEquipment` does. A script, Package or Operator `equip_swap` replaces what it shows,
until one of those choices replaces it again. The CREATE of a creature carries the virtual items,
each item's display with its class, subclass, inventory type and sheath; a change is sent to its
viewers as a values update. A creature whose template has the `WIELDS_LOOT` trait (vmangos
`CAN_WIELD_LOOT`) rolls its body loot whenever it takes its own template's equipment, and shows the
weapons, shield and ranged weapon of that roll over it. The private `game_creature_wielded_loot`
keeps the roll until the creature's death hands it out in place of a new roll; a pickpocket
discards it, so that death rolls again, and the creature's teardown deletes it. A relay's
`set-equipment` reset and the end of a transform show the template's equipment without a roll.

EventAI keeps the published rule's policy enums fieldless. The private
`game_creature_ai_script_policy` table holds command-list boundaries and event admission policies,
keyed by definition revision and source rule id. Imports replace rules and policies together. See
[command lists](data-ingestion.md#command-lists-in-eventai) for execution and failure rules.

`game_character_quest_log` holds 20 quest entries per Character; zero denotes an empty slot. An
absent row projects legacy quests in quest-id order. The next quest mutation saves these positions
before changing the log. New quests use the first free slot; swaps move positions and abandon leaves
a hole. Reconnect and Character Transfer retain the row. Runtime paths that want the quest log read
it through `by_character_active`, so they skip the rewarded history. The quest timer pass reads
`game_character_quest` through its `by_active_deadline` index. A row's `rewarded` describes the
current attempt. While a Character is on a rewarded repeatable quest again, the private
`game_character_quest_retake` row keeps its reward record for prerequisites.

`game_quest_flags` holds the source `QuestFlags` bits returned in quest queries; absence means zero.
A Package sets a quest's flags with a `game_quest_flags` claim ([Package
API](package-api.md#package-identifier-ranges)); an authored template with no claim has zero flags.
These stored bits do not implement the gameplay rules for every flag; the import Compatibility
Manifest continues to report that gap.

`game_quest_share` holds each Character's Quest Share: the sharer and quest offered to it, by a push
or by the sharer's accept of a party-accept quest. A newer offer from a party accept replaces the
row. A row ends when the receiver accepts any quest, fails to accept one, or declines, when its
confirm finds the log or bags full, and when either Character logs out, transfers or is removed from
the Group; it stops counting once the two Characters are not in one Group. A refused accept or
confirm commits the end of the row, and leaves the quest log and bags unchanged. Only a quest whose
`game_quest_flags` row has the shareable bit can be pushed.

`game_quest_availability` and `game_quest_prerequisite` hold the source quest availability rules. An
availability row holds a quest's signed `ExclusiveGroup` and its `MaxLevel`; absence means neither.
Prerequisite rows hold the predecessors vmangos adds beyond a positive `PrevQuestId`: a negative
`PrevQuestId` and each quest whose `NextQuestId` names the quest, with `must_be_active` for a
negative link. `prev_quest_id` keeps the positive `PrevQuestId`, so Packages can still set one.

`game_quest_acceptance` holds a row for each quest with any of four rules. `auto_complete`
(`Method` 0) makes the giver and ender mark the quest as complete before it is taken. An odd
`Method` sets `disabled`, so an item can show the quest details but the Character cannot accept it.
`start_spell` (`SrcSpell`) is cast on the Character at acceptance. `breadcrumb_for`
(`BreadcrumbForQuestId`) names a target the Character must be able to take. The import follows
these links beyond the selected givers and clears links missing from the source. A target closes
while a breadcrumb to it, direct or through other breadcrumbs, is in the log unrewarded.

`game_quest_script` and `game_gossip_script` hold the source scripts a creature starts. A quest's
row holds its `StartScript` and `CompleteScript`, 0 for none, and `start_script_credits`: the
acceptance script gives the quest's own event credit, so the quest cannot be shared. A gossip row
holds one script and whose it is: `scope` is a `gossip_script_scope` from `lyracore-shared`, which
makes `owner` a `game_gossip_option` row, a `game_gossip_menu_profile_option` row, a creature entry
or a menu id, and `text_id` is the greeting that starts a greeting's script. A row exists only for a
script whose Relay Definition the `creature-ai` catalogue carries, and the Module finds that
definition by the script's table and id; a row without one starts nothing. [Script
tables](data-ingestion.md#script-tables) has the rules.

`game_point_of_interest` holds the source map flags, and `game_gossip_option_detail` what an option
has beyond its row, keyed like a gossip script by `scope` and `owner`: the point that choosing a
plain gossip option marks, and the label a female Character reads. The female label applies only
while the option still reads `male_text`, so a Package `update` of the text shows to everyone.

`game_quest_template.reward_spell` is the source `RewSpell`, which the quest details, offer-reward
and quest-query packets show. A turn-in casts `reward_spell_cast`, or `reward_spell` when that is 0,
as a triggered cast on the Character after its other rewards and the turn-in hook, as vmangos
`Player::RewardQuest` does. A creature ender casts a spell with an `E_LEARN_SPELL` or
`E_CREATE_ITEM` effect or an effect whose imported target is `T_TARGET_ALLY`; otherwise the
Character casts it. vmangos checks the raw implicit target for 21 or 25, so for a few spells the
caster differs (the `reward_spell_caster`
[deviation](../conformance/features/quests/quest_reward.toml)).

The turn-in writes the spell to `game_quest_reward_spell` (`module/src/quest/reward_spell.rs`), and
the transaction of the accepted cast deletes the row. Until then the spell is owed, whatever comes
before the end of the cast time: a logout, a death or a restart. Each world entry casts what is still
owed on the Character. If the bags cannot take every Item that the spell creates, the Items go by
mail instead of the cast. The import reports a reward spell for which this is not enough
([data ingestion](data-ingestion.md), `quests.reward-spell-pays-late`). The table is Character-owned,
and a Transfer carries it.

A login also casts the `reward_spell_cast` of each rewarded quest that still teaches the Character
something. The Module keeps the set of quests with a `reward_spell_cast` in memory
(`module/src/quest/reward_casts.rs`). Each `load_rows` call of the quest family and each apply of
quest Packages clears the set. A login also reads the set again when the quest import stamp in
`game_import_meta`, the apply time of the quest Packages in `game_package_import` or the number of
quests differs from the last read, and after a write by SQL. A Native Host that is older than the
Module does not report a SQL `UPDATE`. A first `reward_spell_cast` that such an `UPDATE` gives a
stored quest then takes effect at the next import, apply or restart.

An `E_LEARN_SPELL` effect teaches a Character target its `trigger_spell` and that spell's dependent
spells, and teaches any other target nothing, as vmangos `Spell::EffectLearnSpell` does. A
grimoire's learn effect aims at the caster's pet, so it imports as `E_SCRIPTED` and teaches nothing.
An `E_CREATE_ITEM` effect that a creature casts on a Character fills that Character's bags. Every
item use first checks the item's class and race masks, its required skill and rank, its required
spell, its required honor rank, its required level and its required reputation rank, as vmangos
`Player::CanUseItem` does. An item's use and equip read the highest Honor Rank the Character has
held, and a vendor's sale the rank it holds now ([Honor](#honor-modulesrchonor)).

### The three migration rules that have bitten

1. **A default must be END-appended and explicitly typed.** A bare `#[default(0)]` on a `u64` column
   encodes as a 4-byte i32, and the publish migration rejects it (`data too short for u64`). Write
   `#[default(0u64)]`.
2. **`#[default(...)]` cannot default a `String`** (`error[E0493]`). Put new string data in a new
   table; see [danger zones](./danger-zones.md) §1 item 6.
3. **Native reducer arguments are a binary contract.** The Native Host passes them as BSATN with no
   field names. Change both sides together and run the native protocol check.

`game_operator_spell_source` is a private table keyed by spell id. It retains the editable source
fields committed with an Operator spell edit. See [spell edits](operator-content-api.md#spell-edits)
for replacement and import rules.

Manual Instance resets travel as Peer Calls of the Instance kind, and reset state uses
`game_instance.reset_requested`. See [Instance lifecycle](instance-lifecycle.md#manual-resets).

A `game_instance.holder_guid` of 0 means a run without a holder.

A `game_instance_binding.world` of `None` uses the default map owner; new bindings record their
hosting Shard explicitly. Transfer carries this column with the binding. See the [allocation
upgrade](instance-lifecycle.md#upgrade-an-existing-realm) before enabling multiple hosts for
existing leases.

`game_raid_lockout`, `game_instance_save` and `game_raid_reset_schedule` are private. A lockout's
and a save's `reset_at_micros` is the Raid Reset that ends it; rows past it are ignored until the
reset deletes them. See [Raid lockouts](instance-lifecycle.md#raid-lockouts).

## 2. Inventory

`game_item_aura` associates a runtime Aura with the Item that applied it. Aura deletion deletes
the association. Equipment changes reconcile these rows through `ItemInstance`; world entry,
resurrection and form changes use the same reconciliation. World entry also restores passive
effects for a ghost. Hidden passive effects use slot 255
and do not consume a client Aura slot. The association and its derived Auras do not travel in
Character Transfer. Finite equip Auras use `game_item_aura_expiry` to expire at their deadline,
independent of the general Aura sweep. World entry rebuilds them from equipment. Spell cooldowns
travel separately in `game_spell_cd` and keep their absolute deadlines and source Item entry
(`item_id`, zero for a spellbook cast or a pre-upgrade timer).

`game_spell.cooldown_ms` retains the longer of RecoveryTime and CategoryRecoveryTime for
cooldown resets. Reimport `spell` after publishing to populate `recovery_ms`. When category
recovery masks the spell timer, older rows assume category-only recovery until reimport.

The five `game_item_template.spellcategory_*` fields override category admission for an Item cast.
`game_spell_cd.category` identifies the shared category owner; `category_ready_micros` keeps its
absolute deadline. `game_pending_cast.cooldown_category` preserves an Item's override, including
zero, through cast completion. `game_pending_cast.cast_item_guid` names the Item that started a
cast; zero means no cast item. A channel whose Item is destroyed, sold, traded, mailed or auctioned
sets it, and an `item_target_guid` naming the same Item, to zero and runs on, as vmangos
`ClearCastItem` does. The five `game_item_template.spellcharges_*` fields hold vmangos
`SpellCharges`: zero is unlimited, and a negative count is expendable. After the cast's
`SMSG_SPELL_GO` and effects, the cast spends a charge, and an expendable spell's last charge uses up
one Item. The item query carries these charges, and `ITEM_FIELD_SPELL_CHARGES` carries the charges
an Item has left. A use with none left answers `SPELL_FAILED_NO_CHARGES_REMAIN`.

Two shapes recur:

- **Catalogue tables**: `game_item_template`, `game_spell`, `game_spell_effect`,
  `game_creature_template`, `game_quest_*`, `game_faction*`, the three `game_taxi_*` tables and
  other DBC-derived reference data. Only the importer writes them.
- **Event tables**: transient outbound signals that a row diff cannot carry, such as a movement
  Relay's animation opcode. The Module inserts them inside the transaction that caused them. The
  `*_live` tables are SpacetimeDB event tables and keep no rows; other event tables are reaped
  about one second later by their owning module's `sweep_expired`, which `gc.rs` runs. See [Native Relay events](./danger-zones.md#native-relay-events).
  Nothing writes `game_breath_relay_event` or `game_addon_message`, whose Relays go straight to the
  native sender, or `game_rest_state_event`. The reaper empties rows left from an earlier release.

## 3. Tables with rules the struct cannot show

### Character selection routing (`module/src/native/directory.rs`)

`game_map_owner` has one World Shard per map. On the Realm Shard it routes creation; on each World
Shard it bounds creation and world entry. `game_character_start_map` holds only the Realm Shard's
race/class start-map routing facts.

`game_character_directory` contains live guid, Account and World Shard entries.
`game_character_directory_version` retains each guid's latest source revision after deletion.
Both belong to the Realm Shard and do not follow a Character-owned delete sweep. Revisions come
from the source World Shard's reducer timestamp; a source cannot replace a different owner.

`game_pending_selection` holds one request per connection with its deadline and expected World
Shards. It is removed on completion, failure or connection close. The same row holds a Character
login until its Handoff, and the 30-second deadline of a Handoff row that waits for adoption.
`game_selection_result` carries correlated replies and directory changes.

`game_world_session_end` is the private Realm outbox to `idc_end_world_session` on a World Shard.
`game_world_session_end_retry` is a private scheduled Realm table with at most one row per Account.
It holds the 90-second bound that Login Queue tickets of the Account wait for the away World Session
to end, and fires at that bound. `game_world_session_owed_end` is a private scheduled Realm table
with at most one row per connection. It holds an end the Realm Shard owes a World Shard and fires
every 30 seconds to send it again when the earlier send has its answer. See [the admission
rules](architecture.md#host-listeners-and-admission) and [the deploy
order](danger-zones.md#world-session-end-migration).

`game_away_revocation_check` is a private scheduled Realm table with at most one row. It runs every
5 seconds while `game_native_away` has a row and owes the end of each away World Session whose
Account is banned or gone or whose Session is gone. See
[the revocation rules](architecture.md#host-listeners-and-admission).

`arrival`, on `game_native_away` and `game_world_session_owed_end`, stamps each arrival of a World
Session on a World Shard, and `sent`, on `game_world_session_owed_end`, is the id of the `game_world_session_end` send whose answer
counts. `game_native_handed_off` holds one row per connection whose Handoff marker this Shard wrote,
until the connection closes here or this Shard adopts it again.

`game_local_character_name` indexes lowercased names by Character GUID on the Shard holding the
Character. Creation, rename and every lookup of a Character by name read this index, including
Characters in escrow. A lookup then keeps the names that differ only in ASCII case and applies the
Transfer Gate. When the row counts of the index and `game_character` differ, the next check or lookup
rebuilds the index from the local Characters; `debug_repair_after_publish` always does. After a rename
by SQL, call that repair, or the Shard still finds the Character by its old name only. Transfer
rebuilds the destination entry from the arriving Character and removes the source entry on deletion.

`game_character_name` is a private Realm table keyed by the lowercased name. A pending row has guid
zero. Its selection id is nonzero for native creation and zero for Package creation; a completed row
has its Character guid and selection id zero. The Account and World identify the creator. Confirmed
deletion releases the row. It stays on the Realm through Transfer and selection expiry.
`game_character_names_ready` records World Shards whose complete name report committed.
`game_character_name_report` retains the current report revision, expected batch count and accepted
batch indexes until that World becomes ready. See the [upgrade
procedure](architecture.md#upgrade-character-name-reservations).

### Peer Calls (`module/src/native/peer_call.rs`)

`game_peer_call` is the private outbox of [Peer Calls](architecture.md#peer-calls): a target, a kind
number, the BSATN payload of that kind and the count of earlier failed sends. The host deletes a row
once its result commits. `game_peer_call_retry` is private and scheduled; it holds a call that waits
to resend. A Shard without a Shard role writes neither.

`game_peer_report` is the private outbox of [Peer Reports](architecture.md#peer-reports).
`game_peer_report_key` holds one row per Peer Shard and changed key, the scheduled
`game_peer_report_due` one row per Peer Shard with keys or Group events to receive or a report in
flight, and the scheduled `game_peer_report_replay` one row per World Shard that receives every key.
`game_peer_report_group_event`, declared in `native/realm_party.rs`, keeps each Group event of a
Realm Shard until every waiting World Shard accepted it or it expired. On a World Shard,
`game_peer_report_seen_event` holds the newest Group event applied from each Realm Shard, and
`game_character_fact_report` and `game_character_guild_fact_report` hold the latest unsent Group
presence and guild facts of each Character. A Shard without a Shard role writes none of them. The
`facts` column nests `PartyCharacter`, `GuildFacts` and `PackagePartyAuthority`, so a field added to
any of them changes that column's type and needs a migration as well as a new Peer Report kind.

### Package Character creation (`module/src/native/package_creation.rs`)

`game_package_character_request` retains each World's Package request and its Pending, Created or
Refused result until the Package consumes it. It has at most 64 rows per Package per Shard. Request,
grant, created-profile and completion messages travel as [Peer Calls](architecture.md#peer-calls).
It is private. Request ids are local to the requesting World. A grant failure rolls back World
creation before its Realm callback releases the pending name. Package Account allocation on the
Realm includes both directory entries and pending reservations. See [the Package
contract](package-api.md#asynchronous-package-character-creation) for result consumption and upgrade
obligations.

### Package relocation (`module/src/native/package_relocation.rs`)

`game_package_relocation` retains the source request, entrance and authority snapshot, and result.
It is Shard-owned: source Character cleanup must not discard the completion that the Package polls.
`game_package_arrival` holds the exact Transfer and source that may release an imported body. It is
deleted with successful release. Import, Moved and Release travel as Peer Calls of kind 13. Both
tables are private. See [Package relocation ordering](character-transfer.md#package-relocation).

### World Session Transfers (`module/src/native/transfer.rs`)

A World Session's Import, Moved and Release travel as Peer Calls of kind 13 since ADR 0010 step
4.3. `game_native_transfer`, `game_native_transfer_moved`, `game_native_transfer_release` and the
retry tables `game_native_transfer_moved_retry` and `game_native_transfer_release_retry` only drain
rows queued before it; nothing new writes them. See [Character Transfer](character-transfer.md).

### Stuck Transfers (`module/src/native/transfer.rs`)

`game_transfer_departure` holds, on a Transfer's source, its target and Character, and for a World
Session the connection, origin and the directory revision its Import carried, for a Package the
crossing its Import carried, when it was written, and when the Operator last asked its target. It
is written with the source fence (`game_transfer_out`), and the ledger deletes it wherever it
deletes that fence.
`game_transfer_refusal` holds, on a target, each Transfer it told its source it never imported, and
refuses that Transfer's Import for good. Both are private. See
[a stuck Transfer](character-transfer.md#a-stuck-transfer).

### Package Groups (`module/src/native/realm_party/package.rs`)

`game_package_party_authority`, declared in `native/package_actor.rs`, is a private table on the
World and Realm. It retains the Character guid, World, authority revision and active state. Body and
consent changes advance the revision on the owning World; the Realm keeps it after presence becomes
inactive to fence delayed commands. A Package command travels with its authority as a Peer Call of
the Party kind; opcode zero in `game_realm_party_command` carries one queued before that. A zero
connection alone does not grant Group or guild authority. The Realm also requires Package Account
ownership and the current Character directory owner. See [the Package
contract](package-api.md#session-less-action-consent) for upgrade and completion obligations.

`game_package_party_refresh` is a private scheduled table with at most one row per World. It
refreshes statistics for active Package Group members every five seconds, keeping their authority
revisions unchanged. The statistics travel as Character facts in Peer Reports. The timer removes
itself when no active Package Group members remain.

### Package guilds (`module/src/native/package_guild.rs`)

World requests and Realm invitation projections travel as Peer Calls.
`game_package_guild_invitation` retains one current invitation or cleared revision per Character on
its World. Cleared rows survive Character removal to prevent a delayed delivery from restoring an
old invitation. It is private. `game_package_party_authority` fences both Group and guild actions.
See [the Package contract](package-api.md#sessionless-guild-membership) for explicit acceptance,
asynchronous completion and the presence report required after an upgrade.

### Realm communication (`module/src/native/realm_communication.rs`)

Requests, queries and answers travel as Peer Calls of the Communication kind in `game_peer_call`.
`game_world_delivery` is an IDC outbox. `game_realm_query` joins replies from the configured World
Shards and expires after 15 seconds; `game_realm_query_tally` counts the World Shards that answered
a query and the matches they counted but did not list. It retains the sender’s mute duration until
whisper lookup finishes. A row in `game_staff_accept_whispers` means the staff Character accepts
whispers. The Realm saves changes immediately and applies `GM.WhisperingTo` on login. Turning
acceptance off clears `game_staff_whisper_reply`, which indexes the Characters a staff member has
whispered during this World Session. The Realm keeps those permissions through World transfers
and clears them when the staff session ends. `game_realm_delivery` holds a reply batch for
one Account, Character and connection, with a 15-second expiry; `game_realm_delivery_retry`
schedules another attempt only after a refused IDC. Successful delivery removes the pending batch.
`game_realm_fan_out` holds a [Fan-out](../CONTEXT.md#chat) for one World Shard until it expires 15
seconds after it was sent; one a recipient in transit may need stays, marked `answered`, until
then, about 8 MB of them at most per World Shard (`game_realm_fan_out_lane.kept`), and
`game_realm_fan_out_reaper` deletes expired rows once a second while any exist.
`game_world_fan_out` is its IDC outbox, and `game_realm_fan_out_retry` schedules another attempt
after a refused IDC. `game_realm_fan_out_lane` counts, per World Shard, the Fan-outs without a
result and the lines dropped while 1,000 waited. `game_realm_handed_back` keeps a handed-back line
until the recipient arrives somewhere after the line was sent; `recheck_handed_back` looks again
each second. On a World Shard, `game_world_released_connection` records for 15 seconds a
connection a Transfer released, and `game_world_parked_line` holds a [Parked
Line](../CONTEXT.md#chat) for one Character, at most 32 lines and 32 KB, each deleted after the
Handoff's 30-second wait by `expire_parked_line`. The Fan-out tables are new and private, so the
publish disconnects no client.
These tables belong to the Realm communication flow and do not follow Character Transfer or deletion
sweeps. See [Realm routing](architecture.md#durable-state-and-extension-points) for the snapshot and
delivery limits.

### Map catalogue (`module/src/config.rs`)

`game_map` stores selected vmangos `map_template` rows. `internal_name` alone comes from the
client's `Map.dbc`, joined by map id, and names the WDT/ADT archive directory. Missing client maps
refuse the import. The gameplay fields are `map_type`, `linked_zone`, `parent`, `name`,
`player_limit`, `reset_delay`, and `ghost_entrance_map/x/y`. A ghost map of -1 means no entrance.
Instance admission reads `player_limit` and the Raid Reset reads `reset_delay`. Ghost routing
does not yet consume the ghost fields.

### Tavern AreaTriggers (`module/src/config.rs`)

`game_tavern_area_trigger` holds the selected vmangos `areatrigger_tavern` ids. Each id resolves
through `game_area_trigger` for its map and three-dimensional volume. Inn rest applies only inside a
selected trigger; a missing geometry row cannot grant rest.

### Taxi catalogue (`module/src/taxi/catalogue.rs`)

`game_taxi_node` comes from vmangos `taxi_nodes`. `game_taxi_path` and `game_taxi_path_node` come
from the Operator's `TaxiPath.dbc` and `TaxiPathNode.dbc`. `game_taxi_path_transition` comes from
vmangos `taxi_path_transitions` and moves the point where a multi-leg flight leaves one path for the
next. A node's `id` is its storage key and
`client_node_id` is its unique wire id in the client's fixed 256-bit taxi mask. Imported nodes use
their source id for both; reserved fixtures keep 509xxxx storage ids with bounded synthetic wire
ids. Paths are directed edges with their fare in copper; the reverse direction exists only when the
DBC has a second row. Path nodes keep explicit `(path_id, node_index)` order. `flags` stays the
DBC's signed `int32` container so every raw bit survives, and `delay_ms` holds the DBC's seconds in
milliseconds. The importer validates references, wire-id bounds and collisions, and duplicate
ordinals before it writes. It replaces nodes first, paths second and path nodes last, so a
successful rerun removes stale geometry. `own_mount_horde` and `own_mount_alliance` record whether
the source node names a mount for that team itself. The mount displays fill an empty team slot from
the other team for flight, so only these flags tell the teams apart. `in_taxi_network` is false only
for a node that has paths and every one is a spell path (`SPELL_EFFECT_SEND_TAXI`). The node-status
query, the taxi menu and the learn step share one lookup, as vmangos `GetNearestTaxiNode` does: the
nearest node on the creature's map that is in the network and has the Character's own team flag,
however far.

The globals import loads `game_cinematic_waypoint` by sequence and elapsed milliseconds.
During playback, `game_cinematic_camera` samples the path once a second for its connection.
The interest grid follows the camera while the Character stays at its starting position.

### Transports (`module/src/transport/mod.rs`)

The client catalogue loads `game_transport_animation` by elevator entry and elapsed milliseconds.
`game_elevator_passenger` keeps each rider’s relative pose on a specific GameObject.
Elevators and ships share the carry schedule. An elevator uses its spawn guid as the schedule key.

`game_transport` is a public catalogue with one row per imported route. A Transport's position is
a function of the Realm Clock and its timetable, so no row stores it. `period_ms` is the client's
cycle from the world database, and `map_id` is the map of the route's first node. `game_transport_crossing` is private and holds the current map of each route
that crosses maps. Its one-shot schedule fires at the next map change and arms the one after it.
`game_transport_passenger` is private and holds one row per Passenger with its offset on the
Transport. Leaving the Transport, a teleport other than its Transport's map crossing, or leaving
the world deletes the row.
`game_saved_passenger` holds the transport entry and relative pose that a living rider had at its
[last save](#game_character-modulesrccharacterrs). Login puts the rider back there. For a static elevator, `elevator_guid` identifies the specific spawn on the character's saved map
and instance. Zero preserves the existing ship lookup. An unavailable or changed saved lift sends
the rider home. Temporary lifts have no durable identity and do not resume after logout.
The row travels with the Character if the ship moved to a different Shard while the rider was offline.
The appended spawn GUID defaults to zero for old rows. Drain pending transfers and update all
Shards together because a serialized passenger row also carries this new field.
`game_transport_just_boarded` marks a rider until the first skipped-time refresh, subsequent
onboard movement or departure. Both tables are private and keyed by Character guid.
`game_transport_carry_schedule` has one 500 ms schedule per Transport with Passengers; it deletes
itself when none remain.
`game_transport_boarding` is private and holds, per Character, the ground point it stood on before
it last boarded a Transport from off it: the map, position and orientation of its previous
movement. A crossing to another Shard that refuses the Passenger, or a World Port turned back for
its size, puts it there. Boarding again from aboard deletes the row, and the Character falls back
to a graveyard of its team. Character deletion removes it; it does not travel in a Transfer.

### Taxi flights (`module/src/taxi.rs`)

`game_character_taxi_node` is private, durable taxi progression: one row per known node, by storage
id. A node query, or a gossip menu with the taxi option, teaches the nearest qualifying node and
announces it; the taxi menu opens only on a known node. A status query only reads.

`game_active_taxi_flight` has at most one row per Character, because `character_guid` is its
primary key. A successful activation creates the row in the same transaction that deducts the
fare, so a duplicate activation sees the row before it can charge again. `fare_modifier` is the
reputation and Honor Rank price modifier of the flight master's faction; each later leg pays by it.
The Module queues the activation reply before it arms the flight schedule.
`game_taxi_flight_schedule` is the route clock:
one row per flyer, an interval that each firing rewrites with its wait to the next due tick. A
firing moves the flyer to its place on the route, then waits for the first 100 ms tick that lands,
enters a route point, moves the flyer to another AOI cell, or takes it past its AOI viewer's
hysteresis margin. With none of those within a second, it waits a second, for the zone and rest
check vmangos runs each second. So the stored position trails the flight by at most a second,
32 yd. A firing that fails leaves the row unchanged, so it fires again after the same wait. The
public `game_taxi_passenger_spline` row carries the remaining route to the owner
and AOI observers, and is refreshed when the passenger changes AOI cell or route point. The active
flight also records its takeoff position, so a new viewer's CREATE carries the original spline path
with elapsed time even after the passenger has crossed a cell boundary.

A multi-hop flight keeps its first leg in `path_id` and each later leg in a row of the private
`game_taxi_flight_leg` table, ordered by `leg_index`. `destination_node_id` is the final node.
Activation debits only the first leg's fare. The route clock pays each later leg as the flyer
enters it. `current_leg_index` is the leg the flyer is on; that leg and every earlier one are
paid. A login resume rewrites the row to its current leg and deletes the leg rows, because vmangos
saves only that leg.

### `game_fall_peak` (`module/src/world.rs`)

Private, keyed by Character GUID. A jump or fall records its highest accepted Z, including movement
heartbeats too small to update the world pose. Landing consumes the peak. Swimming, Hover, Slow Fall,
a knockback acknowledgement, teleport or leaving the world clears it. This state stays on its Shard.
A landing needs a preceding FALLING_FAR report and at least 1229 ms of fall time. The drop in yards
determines damage, with Safe Fall subtracted before physical damage taken modifiers and the health cap.

### `game_world_entity` (`module/src/world.rs`)

`movement_received_micros` records when the server accepted the last movement.
Zero means there is no receipt to age. The client clock remains in `last_move_ms`.

Public. One row per Character in the world and per spawned creature. Login creates it; disconnect
deletes it. It is the visibility source and the descriptor source for `SMSG_UPDATE_OBJECT`.

- `by_cell`, `(map_id, instance_id, cell)`, is the one spatial index. `cell` is
  `grid_cell_id(grid_x, grid_y)`, so a lookup per cell, a read of one partition by its
  `(map_id, instance_id)` prefix and AOI all use it. `instance_id` is in the key because an
  Instance is its own spatial partition. The table has no map-only, grid or entry-per-cell index:
  each index adds an entry change to every row update.

Never `.iter()` this table or the other spatial tables; see [danger zones](./danger-zones.md) §1.7.
`game_creature_spline` carries the same grid and cell keys. `game_gameobject`'s grid key has three
columns, without `instance_id`. `animation_progress` holds the placement's vmangos `animprogress`
for client updates, including zero. New placements default to 100.
World placements and pool members retain `spawn_flags`. The `by_spawn_flags`
index lets resident active placements wake nearby creatures without a player. In the open world a
hidden placement wakes them only while a scene shows it.
`game_creature_ai_state.active_object` keeps a creature itself awake. Only with `wakes_cells` does it
also wake the creatures around it. A script's activation sets both, a spawn in the open world only
the first. A group whose own acts only show leaves the flag while no player is near. Its members then
sleep: a route's leader keeps the cell `i64::MIN` and its followers `i64::MIN + 1`, so no lookup by
cell finds them. `world::position` places them by the leader's timetable, from `wp_target`, the next
waypoint, and `leg_ends_ms`, the time it leaves the one before. A writer of a unit it found by guid
wakes the group first, which `WorldEntity::update` does by itself.
The update skips placements outside the current instance scope. Disabled objects wait for a script load. Random respawn multiplies the delay by 90 to 110
percent before dynamic respawn scales it down above 2,500 active sessions.
`game_gameobject.respawn_min_secs` and `respawn_max_secs` hold a
source spawn's respawn range (0 and 0: the spawn takes its template's `respawn_secs`). AOI grants a
`despawned` object to no viewer, and use, lock picking and loot refuse it. A looted chest or a
gathered node stays despawned until it respawns. A chest's `game_corpse_loot_eligible` rows name the
Characters who opened it since it rolled its loot; a quest row one of them can take keeps the chest
from despawning at a Loot Release.

`game_creature_damage_origin` tracks damage from players, their controlled units and the
creature itself separately from all other damage. Direct hits and periodic ticks contribute
before the kill. Leaving combat, death and despawn clear the counters. Above 35% the player share
scales kill experience. At 35% or less the killing Character alone receives reputation, honor
and quest credit, with no experience or loot. A creator-loot summon keeps its creator's rights.
Raid corpses always use a full share.

A creature corpse whose kill paid a Group keeps one `game_corpse_kill_group` row: the Group and the
kill's looter. `record_corpse_kill` writes the tagger as the looter, and `apply_group_loot_rules`
names the round-robin turn or the master looter in its place; under free-for-all, or with fewer than
two eligible Characters, the tagger stays. `corpse_access` reads the row with the eligibility rows.
The corpse's loot teardown deletes it. A World Shard reads Group membership from its own
`game_group_member` rows.

`game_corpse_loot.won` marks an Item that a Loot Roll gave to `reserved_for`, who has not taken it,
because the winner's bags were full or the winner was out of the world. Whatever clears the Loot
Source first mails such an Item to the winner, from the creature or GameObject and with the Item's
name as the subject. vmangos deletes it with the corpse.

A creature's death writes its respawn time to `game_creature_spawn.respawn_at` and nowhere else.
Until the corpse goes, `despawn_at` is set too, and the respawn pass leaves a spawn whose creature
lies dead to the decay pass. `game_creature_corpse_timer` holds only how long the corpse lies. A
script that removes a creature writes a time only if vmangos would save one. So a future `respawn_at`
means that the creature is dead or removed, and a removed creature without one returns at a restart.

`mount_display_id` carries `UNIT_FIELD_MOUNTDISPLAYID` for both mounted mechanics, and the Module
decides which one owns it:

- **Taxi flight** owns the field for the whole flight. Activation writes the faction mount display
  and sets `UNIT_FLAG_TAXI_FLIGHT` in `unit_flags`; landing clears both. The pair goes out in one
  partial VALUES mask without `OBJECT_FIELD_TYPE`. Route progress belongs to the active-flight row,
  never to `game_creature_spline`. That row, not the flag, decides whether a Character is in flight.
- **Land mount** owns it the rest of the time, as a projection. The `A_MOUNTED` aura row is the
  mounted state, and `mount::recompute_mount` derives `mount_display_id` and `run_speed_mult_bp`
  from the current aura set. Every aura removal path ends in that one recompute. A land mount never
  sets `UNIT_FLAG_TAXI_FLIGHT`, and both mount entry points refuse a Character in flight.

`run_speed_mult_bp` holds the effective multiplier from the shared move-speed fold while a land
mount is active (16000 for a nominal 60% mount). A change becomes `SMSG_FORCE_RUN_SPEED_CHANGE`.

A creature's rest state is what it shows outside combat: stand state, sheath, state emote, mount
and the Auras of up to four spells. `game_creature_spawn` names a spawn's own and
`game_creature_template` the mount and Auras a spawn takes when it names none.
`creatures/rest.rs` owns it: a creature takes it as it spawns, loses its stand state, emote state
and mount as it enters combat, and takes it back when its fight ends and it arrives home. A pet has
none, and a rest spell that holds no Aura is not cast. A creature that takes another template in
place takes that template's Auras only when its spawn has no addon or authored rest state.
Reimport `creatures` to record even empty addons in `game_creature_spawn.has_addon`. The default
mount still comes from the original template.

Reimport `creatures` to populate `game_creature_template.totem_spell_id` and select TotemAI.
Existing rows default to zero. A totem takes its spell when it spawns. A timed attack keeps
its victim in `game_active_totem` until despawn. Passive spells use the Aura schedule.

Reimport `creatures` to populate `game_creature_template.leash_range`. A positive range limits
how far the creature can travel from combat start even in a dungeon. Zero disables this limit.
Reimport `creatures` to populate `game_creature_template.xp_multiplier` (default 1) for kill
experience and the creator-loot trait for wild summons.
The `creatures` import reads `speed_walk` and `speed_run` into `walk_speed_rate` and
`run_speed_rate` on both `game_creature_template` and `game_display_combat_reach`.
Mount and transformed displays take precedence over the template. A zero template walk rate
uses the native display or the default 2.5 yards per second. Multi-point walks keep their
launch speed on `game_creature_spline` to reproduce segment deadlines during a display change.
The same import sets the
no-threat-list trait used by taunts. Existing threat rows start with zero `temporary_threat`.
A taunt Aura records its temporary increase there so later threat gains survive expiry.

`game_creature_template.traits` holds the vmangos creature flags the Module reads, as
`constants::creature_traits` bits. A creature's `game_world_entity` row copies the `ON_UNIT` bits
and the template's damage school (`melee_school`), so a swing or a regeneration reads no template.
See the [creature rest state migration](danger-zones.md#creature-rest-state-migration).

`power` and `max_power` are the shown pool, whose power type is `unit_bytes_0` byte 3. While a Form
shows a pool of another power type, `reserve_power_type`, `reserve_power` and `reserve_max_power`
hold the unit's own pool, the Reserve Pool; `reserve_power_type` 255 means the unit holds none.
`world::power_pool` keeps the pair consistent. A change to either pool, or to the power type, goes
out in one partial VALUES mask to the owner and peers, as vmangos marks every `UNIT_FIELD_POWERn`
and `MAXPOWERn` public. A Character's CREATE carries both pools; a creature's CREATE carries the
non-zero words of both, as vmangos `Object::_SetCreateBits` writes only non-zero fields. A save
writes the own pool to `game_character.power` and a Form's pool to `form_power`
([saved vitals](#saved-vitals)). When neither pool holds energy, `hidden_energy` supplies
the Character's public energy value on CREATE and subsequent updates. Spell costs, energizes
and energize ticks reach their shown or reserved pool. Energizes skip a pool with a max of 0. A
Character's cost in a power type it holds in neither pool is refused with `NoPower`, as vmangos
`Spell::CheckPower` does. Any other unit pays a cost from a pool it holds with a max above 0, down
to 0, and pays nothing in a power type it lacks (`WorldEntity::pays_cost_in`). A short pool refuses
a creature that is not a pet only for mana, and a pet for any pool it holds
(`WorldEntity::refuses_short_cost_in`), so a creature in a stance casts a rage spell at 0 rage. A
cost in health (power type 254, vmangos `POWER_HEALTH`) is paid from health by any caster and
refused with `CasterAuraState` when health is at or below it. A cast an item starts pays no cost and
is never refused for one. Resurrection, corpse reclaim and the GM heal set every pool the unit holds
by its power type; a resurrect request sets mana by its percentage, energy full and rage to 0.

Hunter pets keep a durable identity in `game_hunter_pet`. A materialized pet is an ordinary owned
`game_world_entity`, classified by `game_live_pet_kind`; summoned demons have no Hunter identity or
care state. Taming retires the wild entity and arms its authored `game_creature_spawn` for a later
respawn, so the spawn point never moves into the pet identity. Tame, Call Pet, Revive Pet and world
entry build the live pet from the durable row through one builder: Revive Pet at its effect's
percent of maximum health, the others with the saved health, or at full health when none is
saved. Every build gives the pet full focus.

In `game_hunter_pet`, `presence` is 1 while the pet is out, including across logout and Transfer, so
world entry rebuilds it; 0 after a dismiss, a spirit release or the owner's death, so only Call Pet
brings it back; 2 once it dies, so only Revive Pet does. Abandon, and a summon with a creature entry
over a live Hunter pet, delete the row. `display_id` is the pet's model; 0 until the first build,
which stores the model it chose. `saved_health` holds the pet's health at its last save while it
lived; 0 means none is saved. `saved_power` is retired: nothing writes or reads it. A Transfer
carries all four columns.

`game_hunter_pet.stable_slot` is 0 for the owner's Current Pet, otherwise the stable slot, 1 or 2,
that holds it. A stabled pet keeps its row, so its level, XP, name, loyalty and happiness wait
unchanged; care stops while it is not out, and world entry never builds it. A new tame takes its
`pet_id` from the GUID Range; the client sees the low 32 bits as the pet number.
`game_character_stable` (`module/src/creatures/stable.rs`) holds the slots one Character has bought,
by `character_guid`; no row means none. It is private and Character-owned, and a Transfer carries
it.

`game_current_summon` (`module/src/creatures/current_summon.rs`) holds the permanent summon a
Character has, such as a Warlock's demon: its entry, spell, model, level, health and power at the
last save. World entry builds it again, and a Warlock's character screen shows it. The death or
dismissal of the summon deletes the row; a temporary summon in its place does not, as vmangos
`UnsummonPetTemporaryIfAny` keeps the pet number.

Every save of a Character saves its living pet too, and so does every departure of the pet. A pet's
Auras go when it leaves the world. `game_hunter_pet_aura`
(`module/src/creatures/hunter_pet_aura.rs`) keeps the Auras of the pet's last save, one row per
Aura, by `owner_guid` and `pet_id`, which is 0 for the current summon. vmangos `Pet::_SaveAuras`
chooses them: no passive, channelled, stealth or pet area Aura, no area Aura copy and no
single-target Aura another unit cast. `aura` holds the BSATN `Aura` row, followed by the cast item's
GUID for an Aura from an item, and `saved_at` the time of the save. The
next build of the pet restores and deletes them: a positive Aura's times move on by the time away,
and a negative one keeps its times and the cadence of its ticks, so it is gone if it ran out. A row
that no longer decodes after `game_aura` gains a column is dropped with a warning. Stabling a live pet, abandon
and Character deletion delete its rows, and a Transfer carries them. See the
[Hunter pet Aura migration](danger-zones.md#hunter-pet-aura-migration).

`game_pet_bar` (`module/src/creatures/pet_spell.rs`) holds one row per pet a Character has had out:
the ten bar buttons and the spells the pet knows, each packed as `action | state << 24` in the form
SMSG_PET_SPELLS carries. A Hunter pet's row is found by `hunter_pet_id`, so it follows the pet
through dismissal, stabling and a Transfer and is deleted with the pet. A summoned pet's row has
`hunter_pet_id` 0 and is found by its owner and `creature_entry`, as vmangos keeps one
`character_pet` row per demon. The Shard keeps the last world GUID in `game_pet_world_guid` for corpse
commands and cooldowns. A Hunter pet's GUID packs HIGHGUID_PET, the low 24 bits of its saved
pet number and a fresh 24-bit world counter. A summoned pet can use the original owner key on
its first build and takes a fresh serial on each later build. Before changing keys the Module saves active `game_spell_cd` deadlines on
the bar marked `last_out` and clears the old rows. The incoming pet restores its own deadlines.
The world GUID stays local to the Shard and is deleted with the Character. `game_pet_create_spell` and
`game_pet_level_stats` (`module/src/creatures/catalogue.rs`) are imported by the `pets` family: the
spells a pet of an entry knows at its first build, and a pet's health, mana, armor, five stats and,
for a summoned pet, swing by entry and level, keyed `entry << 8 | level`; every Hunter pet reads
entry 1. A Hunter pet's focus and a summoned pet's mana are the pet's shown pool on
`game_world_entity`.

`game_pet_state` (`module/src/creatures/pet_training.rs`) holds a pet's react state and last
untraining, found as its `game_pet_bar` row is. It is Character-owned: deleting the Character or the
Hunter pet deletes it, and a Transfer carries it with fresh keys. A Hunter pet keeps its signed
training balance, level and loyalty at the last adjustment. Migration preserves the source
balance. Older rows without a balance use the bar until the first adjustment. The `pets` family imports `game_pet_teach_spell` and `game_pet_owner_aura`
(`catalogue.rs`).

### Forms (`module/src/form/`)

A Form is data composed from building blocks the Module defines in Rust. `game_form` holds one row
per Form, keyed by its own `form_id`, and `game_form_spell` holds the passive spells the Form
grants. The `spell` import writes them for the 1.12 player Forms: the warrior stances, Cat, Bear,
Dire Bear, Travel, Aquatic and Moonkin Form, Ghost Wolf, Shadowform and Stealth. A new Form needs
rows, not Rust: a Package adds one through its Package Delta, at a `form_id` in the Package Form
Range (`docs/package-api.md`).

A `game_form_spell` row can put two conditions on its passive, as vmangos
`HandleShapeshiftBoosts` does for the feral Forms. A rank line is a spell and the later ranks of
its talent or spell chain. A nonzero `required_spell` gives the passive only to a unit that knows a
spell of its rank line: Cat, Bear and Dire Bear Form give Leader of the Pack 24932 to a druid who
knows 17007. Its party Aura reaches the druid's Subgroup through the [area Aura](#area-auras) pass,
and a druid who holds another druid's copy gets its own Aura in place of the copy. A nonzero
`amount_spell` gives the passive only to a unit holding an Aura of its rank line, and the passive's
first effect holds the amount of that Aura's lowest effect unconverted, as vmangos
`CastCustomSpell` passes `m_amount`: Cat Form gives Heart of the Wild 24900 and the bear Forms 24899
at the amount of the druid's Heart of the Wild rank (17003 to 24894, 4 to 20 percent). Zero is no
condition. Every Form Projection, world entry included, places such a passive again when the amount
it holds is not the amount its source gives. A talent rank learned in the Form starts no
projection, so it shows at the next Form entry or world entry, as in vmangos.

Imported Forms keep the ids of the 1.12 client's `SpellShapeshiftForm.dbc`, and the `spell` import
replaces only the Forms it writes. A Package Form sits in a band no import reaches, so a reimport
leaves it, its passives and its Form Set rows in place.

- **Power rule.** `power_type` names the pool the Form shows and `power_on_entry` is a
  `lyracore_shared::form::PowerOnEntry` code: keep, zero, or keep up to the unit's
  `A_FORM_POWER_RETAINED` amount (Tactical Mastery for the warrior stances). A Form whose pool is
  not the unit's own holds the own pool as the Reserve Pool and shows its pool from empty, as
  vmangos `Unit::SetPowerType` does; the rule then runs on the shown pool. Leaving the Form ends its
  pool and shows the own pool again. `power_type` `lyracore_shared::form::OWN_POOL` (255) shows the
  unit's own pool, whatever its power type, as vmangos `Player::InitDataForForm` does in every Form
  but Cat and the bears: a rogue keeps energy in Stealth, and a druid shows mana in Travel, Aquatic
  and Moonkin Form. A nonzero
  `entry_chance_spell` is cast on entry at the percent chance of the unit's best
  `A_FORM_ENTRY_CHANCE` Aura whose spell's Form Set requires the Form, as Furor gives Cat Form
  energy and the bear Forms rage. Such a spell must carry
  `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED`: otherwise its passive is bound to those Forms, ends
  when the unit leaves one and is not yet back when the next entry reads the chance. A Package plan
  that breaks this rule is refused. Such a passive is held, and castable, in any Form.
- **Combat profile.** `natural_attack_ms` zero keeps the weapon profile. Otherwise the unit sets its
  weapons aside: both hands swing every `natural_attack_ms` for level-based damage, weapon skill is
  the level cap, a druid has no ranged attack power and weapon-bound spell bonuses stop. With
  `attack_power_from_agility`, a druid's melee attack power adds Agility, as in Cat Form; the
  druid's Predatory Strikes adds to it with natural attacks.
- **Lifecycle.** `default_for_class` puts a unit of that class with no Form into the Form at world
  entry, through the Aura of `spell_id`. An Aura survives death by its spell's attributes, the
  same rule as every other Aura, so the druid Forms end at death. `clears_snares` ends the unit's
  roots and movement slows when it enters or leaves the Form, as vmangos Shapeshift Form Effect 9033
  does: a root with any mechanic, and a slow whose mechanics a shapeshift does not keep (stun, daze,
  fear and the other crowd control in vmangos `MECHANIC_NOT_REMOVED_BY_SHAPESHIFT`).
- **Spell rules.** `acts_as_shapeshifted` decides whether spells treat the unit as shifted. The
  1.12 form spells are `SPELL_ATTR_NOT_SHAPESHIFT`, so a druid in one feral Form cannot cast
  another: the client sends `CMSG_CANCEL_AURA` for the current Form first, and the same request is
  how it leaves a Form. A spell's Form Set can exclude a Form whatever `acts_as_shapeshifted` says,
  as the Holy spells exclude Shadowform, and require one, as Ambush and the other openers require
  Stealth.
- **Mounting.** A Form that acts as shapeshifted, or sets `blocks_mounting`, refuses mount spells
  and taxis, as vmangos `Unit::IsInDisallowedMountForm` does. Moonkin Form needs the column: spells
  treat it as unshifted, yet it blocks mounting.
- **Model.** `alliance_display_id`, `horde_display_id` and `display_scale` give the unit's model
  and scale in the Form, as vmangos `GetShapeshiftDisplayInfo` does: a Character of the Horde takes
  the Horde model, every other unit the Alliance one, and a model of 0 keeps the unit's own. A
  transform Aura wins over the Form's model and shows at its creature's scale, and the Form's model
  and scale return when it ends; leaving the Form restores the unit's native model and scale. A
  Character's base scale is its native display's and a creature's is its template's, and a model's
  scale multiplies it.
  Combat reach follows the shown scale, as vmangos `Unit::UpdateModelData` does. The stances, Shadowform and Stealth have no model.
- **1.12 client presentation.** `client_form` is the form byte the 1.12 client reads from
  `UNIT_FIELD_BYTES_1`. It is a projection, never the Form's identity, so a Form a client does not
  know can name a byte it does. A Package Form's byte is its fallback on the 1.12 client, and the
  Module never reads a byte back as that Form: a byte names only the Form whose id it is.

`game_spell_form` holds the Forms a spell requires, or excludes when `excluded`. Its rows are the
spell's Form Set, so a Form id above the 1.12 client's 32-bit `Stances` mask can gate a spell. The
importer, Package spell rows and Operator spell edits write rows for Forms 1 to 32 from the DBC
masks, which `game_spell.form_mask` and `form_exclude` keep verbatim; rows for higher Form ids stay.
The one exception is Furor, whose `form_mask` the importer extends with Cat, Bear and Dire Bear to
scope its entry chance.
A Package names its own Forms in a spell's Form Set with `game_spell_form` rows.
`game_spell.stances` is no longer read.

A unit's only Form state is its one `A_SHAPESHIFT` Aura, whose `eff_p0` is the `form_id`. The
Aura's events drive the Form:

- **Apply** (`form::entered`): the unit leaves any other Form, the Form's pool is shown and the
  power rule runs.
- **Refresh** (`form::refreshed`): as vmangos removes and reapplies the modifier, the unit's
  Form-bound Auras end, then the Form is entered again, power rule included.
- **Removal** (`form::exited`): the unit's own Auras that need a Form end, as in vmangos
  `HandleShapeshiftBoosts`. A unit left in no Form gets the shapeshift effect's `trigger_spell`;
  Nefarian's Berserk 23397 ends into Berserker Stance this way. Breaking stealth ends every Aura of
  the stealth spell, so Stealth's Form and slow end with its `A_STEALTH` Aura.

The Aura change then projects once: `form::project_form` re-derives the client form byte, the shown
pool, the passives the Form brings and the equipment that depends on the Form. The passives are the
Form's `game_form_spell` rows whose conditions the unit meets and every known passive whose Form
Set requires a Form with a `game_form` row, such as Defiance or Sharpened Claws. A passive whose
Form Set names only Forms without a row, such as Tree Form, keeps the Aura its learning applied.
The projection removes only Auras the unit cast itself; equipment Auras stay with the equipment
reconcile. A spell
with `CAST_FLAG_LOCKS_FORM`, Berserk among them, refuses every shapeshift cast while its Aura is
held.

Every Character body that enters the world runs the same projection, and one with no shapeshift Aura
enters its class's default Form, whether it came from login, a Package or a sessionless action.
Publish repair projects too, and puts a unit with no shapeshift Aura into the Form its client form
byte shows, or else its class default; a dead or ghost unit enters no Form its death would end.
`WorldEntity.stance` is a retired column: nothing reads it.

### `game_character` (`module/src/character.rs`)

Public. It exists whether or not the Character is online, so an offline Character costs no live
world machinery.

A **save** copies the whole unit to this row, with the seat on a Transport and the living pet, and
stamps `saved_at_micros`. A change to the unit's money, XP, level, bank slots, death or ghost state,
zone or rest saves in the same transaction (`owned` and `WorldEntity::write`), so a crash never takes
those back ([ADR 0013](adr/0013-volatile-tables.md) §6). A login, a teleport and a landing save too.
Everything else on the unit, such as position, health and power, is as old as the last save: the
periodic one, a logout request, the departure or a Shard Stop. Time that the row has credited, such as
rest, ends at `saved_at_micros`, so whatever credits more must save. A new `game_world_entity` column fails
`every_unit_column_of_a_character_is_owned_saved_or_derived` until someone decides which kind it is,
and a function that writes some of the saved columns itself fails
`only_the_save_copies_a_part_of_a_unit_to_its_character`.

`rest_state` records the client rest-state byte. Login seeds it from normal and rested XP.
WorldPort keeps the existing state, so hysteresis lasts through map changes in one World Session.

`game_character.hide_equipment_flags` keeps `PLAYER_FLAGS_HIDE_HELM` and `PLAYER_FLAGS_HIDE_CLOAK`
across logout, WorldPort and Transfer. `CMSG_TOGGLE_HELM` and `CMSG_TOGGLE_CLOAK` flip the live bit on
`game_world_entity.player_flags`, as vmangos `HandleShowingHelmOpcode` does, and every viewer gets the
new `PLAYER_FLAGS` in a VALUES update. At release, `game_corpse` copies the owner's guild, the two
flags and `CORPSE_FIELD_ITEM` (display id, with the inventory type in the top byte, for each of the 19
equipment slots) into the CREATE, as vmangos `Player::CreateCorpse` does. Bones keep the guild and
drop the flags and items, as `Map::RemoveCorpses` does.

`game_character.pvp_flagged` and `pvp_desired` keep the PvP Flag and `PVP_DESIRED` across logout and
Transfer, as vmangos `CHARACTER_FLAG_PVP_ENABLED` and `CHARACTER_FLAG_PVP_DESIRED` do. World entry
restores both. Login starts a fresh 5-minute countdown, as vmangos `Player::LoadFromDB` calls
`UpdatePvP(true)`. `game_pvp_flag_timer` runs the countdown. A far teleport that takes the Character
out of the world, or a Transfer, replaces it with a `game_pvp_countdown_pause` row that holds the
time left, and the arrival resumes it, as vmangos counts the flag down only for a Player in the
world. The pause crosses a Transfer, and a login drops it. A taxi take-off drops the flag and its
countdown unless `PVP_DESIRED` is set.

#### Saved vitals

Each save takes health, the own pool (`power`) and the Form's pool
(`form_power`, 0 without one). The Form value returns only when `form_power_type` matches
the shown pool. Older rows default to 255 and discard the untyped value on entry. The Character
also saves energy independently in `hidden_energy`. World entry restores vitals after Auras and
gear set each max, so a Form grant on entry cannot replace the saved value. vmangos
`Player::LoadFromDB` restores every power last. A row with `health` 0 was never saved from the
world. Rogues start with full energy and other classes start with zero. All start with zero rage
and full base health and mana. Gear and Auras can raise those maxima. A saved Character that
enters short of a max regenerates on the first tick. See the
[Form pool persistence migration](danger-zones.md#form-pool-persistence-migration).

#### Drunk value

A Character's live Drunk Value is bits 1 to 15 of `player_bytes_3` on its `game_world_entity` row;
bit 0 is its gender, so the value is even and at most 65534, as vmangos saves it. A change reaches
every viewer as a `PLAYER_BYTES_3` VALUES update, and the 1.12 client draws the drunk tier, the
screen blur and the "You feel tipsy" lines from it.
`game_character.drunk_value` keeps the value while the Character is offline.

An `E_INEBRIATE` effect adds 256 per effect point, up to 65534, as vmangos `Spell::EffectInebriate`
does. It affects only Characters. `game_drunk_sobering` holds one timer for each drunk Character in
the world. The breath tick reads it every second and takes 256 every 10 seconds, as vmangos
`Player::HandleSobering` does. A cross-map WorldPort keeps the timer while the entity is away; a
logout or login drops it. Another drink keeps the running timer. Death sets the value to zero.
A login, but not a WorldPort, scales the stored value down in a straight line to zero over the 15
minutes since logout, as vmangos `Player::LoadFromDB` does; with no logout time it keeps the value.

The 1.12 client slurs a drunk Character's own chat, so the server sends say and yell text unchanged.
vmangos has no `SMSG_CROSSED_INEBRIATION_THRESHOLD`; that packet arrived after 1.12. vmangos also
lets a drunk Character see units with invisibility type 6; LyraCore has no invisibility yet.

### Reputation gains (`module/src/reputation.rs`)

`game_creature_onkill_reputation` holds each creature entry's `creature_onkill_reputation` row, from
the `globals` Import Family. A team award's parent faction is resolved at import, because
`game_faction` keeps no parent. A creature death reads one row by entry, and nothing more when the
entry has none.

A kill pays the Loot Tag's recipients and, for a Group kill, its dead members whose body or Corpse
is in loot reward reach (`DeathEntitlement::fallen`). A Group is paid only with a living member in
reach, or with its tagger in reach alive or dead. A Group payment reads only the creature's Shard, so
a member whose ghost has moved to another Shard gets nothing, though its Corpse stays.
A solo tagger on another World Shard receives its reward through Peer Call 16.

`game_reputation_spillover` holds each `reputation_spillover_template` row, from the `globals`
Import Family: up to four related factions, each with a rate and the highest rank at which it still
takes a share. A kill, a quest or a spell that changes a faction with a row first changes each
related faction by the change times the rate, cut toward zero, if the Character's rank there before
the change allows it; the share is not itself spilled over. A kill's team faction and
`debug_grant_reputation` spill nothing. `game_quest_no_spillover` holds `RewRepSpilloverMask` for a
quest with a nonzero mask, from the `quests` family: bit `n` keeps reward `n + 1` from spilling
over. A change reads one template by faction, and a quest turn-in one mask by quest.

### Honor (`module/src/honor/`)

`game_character_honor` holds one row for each Character with any honor: its rank points, the
highest Honor Rank it has held, last week's standing, kills and honor, its lifetime kills up to the
last closed Honor Week, and the counters of the open week, of today and of yesterday. vmangos keeps
one `character_honor_cp` record per kill and counts them by date at each `HonorMgr::Update`;
LyraCore keeps the counts, which gives the same Honor tab from one row per Character. `day` dates
the `today_*` and `yesterday_*` columns. A read on a later day moves today's counts to yesterday's,
or drops them after two days, without a write, so no pass has to touch every row at midnight.
`today_victims` counts today's honorable kills per victim Character and empties with the day.
`week_start_day` dates the `week_*` columns. A Character's lifetime kills are the stored count plus
the open week's.

The rank byte follows vmangos `HonorMgr::CalculateRank`: 0 below the first rank point, 5 below
2000, then one rank per 5000 rank points up to 18. vmangos stops rank points at 0, so no Character
holds the dishonorable ranks 1 to 4. The rank held now rides in byte 3 of `player_bytes_3` on
`game_world_entity`, so every viewer reads it from CREATE and from the `PLAYER_BYTES_3` VALUES
update. The owner alone gets `PLAYER_FIELD_SESSION_KILLS` to `PLAYER_FIELD_BYTES2` and the highest
rank in byte 3 of `PLAYER_FIELD_BYTES`, in its CREATE and after each change. That word also holds
the combo points, so the combo point update and the honor update each write both bytes.

`game_honor_damage` is vmangos `m_damageTakenHistory`: one row per Character victim with the damage
each attacking Character dealt, itself or through a unit it owns, and the damage of every other
unit under guid 0. A hit and the tick of a periodic Aura both count, as both pass through vmangos
`Unit::DealDamage`. Damage after 60 s without any starts the row afresh. A full logout clears
the victim's row. At death, `Player::RewardHonorOnDeath` rewards living enemies in the same map
Instance within loot reward range. This reaches across a raid map and otherwise extends 74 yards
horizontally beyond both bounding radii. A lone enemy earns its part of the damage. A Group's
part is split evenly among its eligible members, whoever dealt it, times the experience rate
of that count. Inside a battleground the Group is the attacker's Battleground Raid, as vmangos
`Player::GetGroup` answers there. One kill is worth `GetHonorGain`: 188.3 times a coefficient for the killer's level
band, the experience factor of the level difference, e^(0.05331 x the victim's visual rank) and
one tenth less for each earlier kill of that victim today. A share below 1 honor is no kill. A
victim with Honorless Target, or one grey to the killer, pays that killer nothing. A teleport,
WorldPort or taxi landing that leaves a living Character in a PvP-enforced area casts Honorless
Target 2479 on it (`pvp::landed`), and so does accepting a Character's resurrection. A spell leap
(`world::leap`) and an ordinary login skip this cast. A refused dungeon login takes a World Port
to the go-back trigger or fallback, and the destination checks for Honorless Target.

`honor::award_bonus` is vmangos `HonorMgr::Add` with `BONUS`: honor that joins today's and the
week's honor, counts no kill and names no victim in `SMSG_PVP_CREDIT`. A battleground calls it for
a capture and a win.

A creature with kill credit pays through `honor::creature_killed`, as `Player::RewardHonor` does.
Killing a civilian counts as a Dishonorable Kill if it is grey to the killer, has a zero
`xp_multiplier`, or a script disabled rewards for that life. The kill costs
`DishonorableKillPoints` of the killer's level at once and counts in the week.
A `racial_leader` template is an honorable kill worth 488. A Loot Tag with no Group
pays its online Character across the Realm, dead or alive, unless that Character
has joined a Group since. If the tagger is offline and its original Group is gone, the killing
Character and its current Group take the rewards. `SMSG_PVP_CREDIT` carries each kill's honor,
negative for a Dishonorable Kill.

`game_honor_roll_schedule` is one interval row that fires `roll_honor` every minute, as vmangos
`HonorMaintenancer::CheckMaintenanceDay` looks at the day once a minute. A firing returns at once
unless the configured local day differs from the row's `rolled_day`. The roll ends by writing
the new day to the row. The row is an interval and not a one-shot that re-arms itself: SpacetimeDB
2.14 deletes a fired one-shot row even when the reducer traps
([Taxi route clock migration](danger-zones.md#taxi-route-clock-migration)), which would end every
later roll. A trapped roll leaves `rolled_day` as it was and runs again a minute later. A row armed
anew has `rolled_day` 0, so its first firing rolls.

A roll closes the Honor Week of every row whose `week_start_day` lies before the current week's
maintenance day (Wednesday by default). As in `HonorMaintenancer::DoMaintenance`, the open week
becomes last week and its kills join the lifetime counts. With the default settings,
Characters with at least 15 honorable kills in the week stand by week honor, one pool per team.
Equal scores earn equal points and take consecutive places. LyraCore uses GUID order for ties,
whose order vmangos leaves unspecified. A fifth of the old rank points decays, a net loss
is halved and capped at 2500, and the Character's level caps the result. A Character below 15 kills
only decays, and a row that missed several weeks decays once for each. The roll then sends every
Character with a World Session its Honor tab for the new day; vmangos shows it at the Player's next
save.

On a split Realm, the default World's calendar and settings govern the weekly pass.
`game_honor_round` on the Realm tracks the participating Worlds and which pages remain.
Each World drains Transfers of participating Characters and records its readiness in
`game_honor_snapshot`. Once all are ready, each World rotates its counters and sends its
scores in pages of up to 1024 Characters. Even an empty World sends one page. The Realm stores
the pages in `game_honor_scores` until all have arrived, then ranks the combined pool and
queues awards and City Protector titles in the same transaction that removes the pages.
Each World applies each award page once, preserves new kills and rank losses since the snapshot,
and lets participating Characters transfer again after the last page arrives.
`game_character_honor` crosses with its Character; `game_honor_damage` does not.

LyraCore leaves vmangos in three results, recorded as Deliberate Deviations in
`conformance/features/pvp/pvp_flags_and_honor.toml`.

### Accounts and Sessions (`module/src/auth.rs`, `module/src/account_ownership.rs`)

All private. `game_account` holds the SRP6 salt and verifier, never a password, and the Account's
Alpha Test Tools authority and GM level. `game_character.gm_level` is legacy:
`debug_repair_after_publish` moves a nonzero value onto the Account and zeroes it. New Accounts copy
`game_alpha_test_tools_enrollment`, which starts enabled; changing enrollment never changes an
existing Account. `game_session` holds the SRP6
session key K. A row is valid for one hour from its logon (`expires_at`): world authentication
refuses an expired row like an absent one, and `reap_sessions` deletes expired rows every five
minutes. `game_operator` is a singleton holding the one Operator identity, captured by
`claim_operator`.

The Operator can record verified email status with `set_account_verified(account_id, verified)`.
The private `game_verified_account` table stores only verified Account IDs. Set the status on
each World that hosts the Account, including shadow Accounts. Verification does not travel with
a Character transfer. `set_restrict_unverified_accounts(true)` enables trial limits on that
Shard for ordinary Accounts without a verification row. It defaults to off.

The Operator can enable consecutive-play limits with `set_limit_play_time(true)`.
The private `game_account_play_time` table retains an Account’s in-world time on the current
Shard across breaks shorter than five hours. Disabling limits clears the history and play flags.
The default is off.

Module tests and the native check still open Account Claims in `game_account_claim`. Operator
reducers that act for a Character take a `SessionActor`; a null ownership refuses a Character with
an active Account Claim.

### Character Migration (`module/src/character_migration.rs`)

Private. `game_character_migration` is keyed by `<Migration Source label>/<source guid>` and names
the Character guid that the migration created. It is classified as not Character-owned: deleting the
Character keeps the row, so a rerun of the migration does not recreate the Character. See
[Character Migration](./character-migration.md).

`game_mail_migration` is private, keyed by `<label>/<source mail id>/<source item guid>`, and names
the Mail it created. Deleting the Mail keeps the row.
`game_preference_migration` records the source label, owner and section in a private key so a
rerun leaves later edits and erasures intact.
`game_contact_migration` is private and keyed by the owner's `<label>/<source guid>`. It marks a
contact list as applied, so removed contacts stay removed after a rerun.
`game_guild_migration` is private, keyed by `<label>/<source guild id>`, and names the Guild it
founded.

### Chat (`module/src/chat.rs`, `module/src/realm_chat.rs`, `module/src/channel.rs`)

`game_chat_event_live` is the event row for one say, yell, `/e` or creature line. The chat handler
selects listeners in range. Only `apply_send_chat` (a Character) and `apply_send_chat_to` (EventAI)
write it, and a Character's line passes the language Gate first.

`game_realm_chat_event` (private event) is one Realm Chat Line: party, raid, raid leader, raid
warning, guild, officer, channel or whisper, with its whole recipient list, Chat Kind, language,
chat tag and an `ignorable` flag. A whisper writes several rows: the line, the sender's echo, and
an Auto-Reply or "is ignoring you" line when one applies. `realm_chat::emit` is its only writer. An
addon-language line keeps its payload untrimmed.

`game_character_away` (`module/src/away.rs`) holds the Auto-Reply of a Character with an Away
Status. The `PLAYER_FLAGS` bit on the live entity is what observers see; both change in one
transaction, and login clears them.

`game_character_client_state` (`module/src/client_state.rs`) is what a client chose for a Character and
keeps across logins: the ammunition ranged attacks spend (`PLAYER_AMMO_ID`), the action bar toggles
(byte 2 of `PLAYER_FIELD_BYTES`) and the reputation factions marked inactive. A Character with none
has no row, and Transfer carries it. `game_account_tutorial` (`module/src/tutorial.rs`) holds the
Account's eight tutorial words on the Realm Shard.

`game_account_data` and `game_character_account_data` (`module/src/account_data.rs`) hold the
account data a client saves with CMSG_UPDATE_ACCOUNT_DATA, as the uncompressed text of each section:
the global settings, bindings and macros (types 0, 2 and 4) per Account, the others per Character.
Transfer carries the Character's row. On a split Realm the World Session inherits the Realm's
global sections and tutorial words on entry and carries them through Transfer. Peer Call 69 writes
changes back. `game_pending_preferences` tracks the last write or Realm Chat Line per connection so
the end of the World Session waits for it. At selection, the Realm uses `game_native_recent_logout`
to route late Character sections to their World until the next authenticated selection request.

`game_chat_channel` is one Chat Channel, keyed by team and lowercase name, with the creator's
spelling, owner, password and flags. `game_chat_channel_member` is one Channel Membership; its `id`
is join order. `game_chat_channel_ban` holds bans, and `game_chat_channel_notice_event` is one
Channel Notice with its recipients. `realm_channel_op` runs every channel op from an op byte. The
last member to leave deletes the channel with its password and bans.

### GM tickets (`module/src/native/ticket.rs`)

`game_gm_survey` holds each post-support survey a Character submits. Nothing deletes a row. The
Operator reads it with `spacetime sql`.

`game_gm_ticket` is the one ticket of a Character, open or completed. A closed or abandoned ticket
has no row. Transfer carries it and Character deletion removes it. `game_gm_ticket_system` is the
queue of one World Shard: whether it takes tickets, from which level, and when it last changed. No
row means open to every level.

Each Shard has its own queue. The Operator reads it and answers on the Shard that holds the
Character:

```sh
spacetime --config-path .lyracore/native-cli.toml sql -s http://127.0.0.1:3000 <shard> \
  'SELECT character_guid, ticket_number, category, message, answer FROM game_gm_ticket'
spacetime --config-path .lyracore/native-cli.toml call -s http://127.0.0.1:3000 <shard> complete_gm_ticket '"<name>"' '"<answer>"'
spacetime --config-path .lyracore/native-cli.toml call -s http://127.0.0.1:3000 <shard> close_gm_ticket '"<name>"'
spacetime --config-path .lyracore/native-cli.toml call -s http://127.0.0.1:3000 <shard> set_gm_ticket_system <enabled> <min level>
```

`complete_gm_ticket` leaves the ticket in the Character's ticket window with the answer, which can
be empty, until the Character deletes it or submits another. `close_gm_ticket` removes it without
an answer.

### Buyback (`module/src/items/buyback.rs`)

`game_buyback_item` holds a sold Item's complete instance and any paused Temporary Enchantment.
It is private. The Item has no `game_item_instance` row while it is in buyback, so slot lookup,
equipment, storage, uniqueness, quests, item use, trade, Mail, Auctions, bank access, durability
and repair cannot treat it as inventory. GUID allocation and Transfer import check both tables
for collisions. Letter Copy grant retries also check buyback to avoid a duplicate copy. A full
sale keeps the GUID; a partial sale creates a new stack with the reference
clone rules. Restoration keeps that GUID unless the stack merges completely into existing stacks.
Merging keeps the destination stack's property and binding. Buyback sends no item receipt.
Sale and restoration write ordinary Item rows through named `ItemInstance` methods with their own
delivery. A sale removes equipped armor and resistance bonuses from the client's fields. It pauses
Temporary Enchantments instead of forgetting them. It does not close a Guild Charter's Petition:
the Reference Server removes the Item from inventory without destroying it.

`game_buyback_state` stores the login time and current slot. Slots 69 through 80 retain their
positions when another slot is bought back. A full ring selects the oldest timestamp, with ties
going to the lowest slot. The timestamp field is 108000 plus whole seconds since login. It is a
client field and does not drive an expiry timer, as in the pinned Reference Server. Eviction
destroys the Item and releases its Item Text. Temporary Enchantments retain their remaining duration and
charges until restoration.

Logout and Transport Loss discard buyback. Every fresh login also clears it before building the
client view, including after a crash with no previous live body or World Session. Character deletion
and Package Teardown clear it, including teardown of a Character whose body is already absent.
Both buyback tables travel in the Character Transfer manifest. A Handoff or World Port preserves
the same World Session: ring positions, prices, timestamps, `login_at`, `current_slot`, complete
Items and paused Temporary Enchantments stay intact and replay on arrival. Buyback Items still
have no ordinary inventory row. Import checks GUID collisions across both tables and the whole
arriving payload. Item Text travels with its
references and receives local ids; the source deletion sweep releases each buyback reference once
and sends no destroy delivery for transported Items. Fresh login discards transported buyback,
including after a sessionless Transfer; Package relocation clears it while making its source dormant.

### Mail (`module/src/mail.rs`, `mail_timer.rs`, `mail_text.rs`)

`mail::store_letter` allocates Mail ids for new and arriving letters. It also reserves ids for
imported Item Text, so text and future letters cannot collide. The header columns carry what the
1.12 inbox reads: `sender_kind` (the vanilla `MailMessageType`: 0 Character, 2 Auction, 3 Creature,
4 Gameobject), `sender_entry` (the auction house id, or the creature or gameobject entry),
`check_flags` (the `MailCheckMask` bits except READ, which stays `was_read`), `mail_template_id` and
`deliver_micros` (when the recipient can first see the Mail). Every default is a real value: a
legacy row is a Character mail with no stored flags, visible since creation.

`check_flags` also holds server-only bits above the five vanilla ones
(`lyracore_shared::mail::CLIENT_CHECK_MASK`), and the codec never sends them. 0x20 is
`CHECK_FLAG_LETTER_GRANTED`, so the next free server-only bit is 0x40. `item_text_id` on
`game_mail` is the attached Plain Letter's text id; its default 0 means an attachment with no text.
Expiry is not a column: `lyracore_shared::mail::expires_at_secs` derives it from creation, delivery
and the cash on delivery price.

A mailbox gives one stack for each letter, so `insert_letter`, which sends everything that the
Module mails by itself, puts what is over a stack in further letters.

`game_mail_timer` holds each Mail's one Mail Timer, unique by `mail_id`. `insert_letter` arms it at
the delivery instant of an undelivered Mail and at the expiry of every other Mail. At expiry it
returns a Character's Mail that still carries an item, in place, and deletes every other Mail with
its copper. `game_mail_arrival` is the Mail Arrival event, reaped by the event GC.

`game_mail_read_deadline` holds the expiry limit set when a recipient reads Mail. The earlier
of the original expiry and three days after reading applies. The deadline follows the Mail on
Transfer and is removed on return or deletion. Older rows without a deadline retain their
original expiry until the recipient marks them read. Update all destination World Shards before
resuming Transfers. Older destinations reject payloads containing a read deadline.

`game_mail_item_guid` reserves the GUID of an Item sent by a Character or an Auction House
until collection or removal. For an Item from inventory, `game_detached_item` holds the original
instance and any paused temporary enchantment. Both rows follow the Mail on return, Transfer and
peer delivery. Collection restores the Item to inventory and resumes its enchantment. A stack
that merges in full uses the destination stack's GUID. Older attachments and generated rewards
without a recorded GUID receive one when stored in a new stack.

`game_mail_dynflags` holds the `game_item_dynflags` state of an attached Item: a picked lock or a
gift's contents. The row goes when the Item is taken or the Mail is removed. A Transfer adds it to
the payload only when a departing Mail has one, and a Mail Parcel carries it in its own variant.

`game_item_text` is a Letter Copy's durable text, keyed by its mail id narrowed to u32.
New copies store the sender in `creator_guid`. Existing letters default to zero.
Character Transfers carry the creator in `game_item_text_v2` and still read older
text rows. Upgrade both Shards before sending a Character with copied letters.

`mail_text::apply_copy_text` sets the COPIED bit and files the row in one reducer, so a Mail and
its item text always agree. The row outlives the Mail. Its END-appended `letters` counts the Plain
Letters that can carry it: each copy adds one, and `mail_text::drop_letter_text` takes one away
when a Mail is deleted with the letter attached or when a Character is deleted. The row goes at 0.
The default `u32::MAX` marks a row filed before the count existed, and such a row is never
deleted. The count can be too high, never too low. Destroying a Letter Copy or discarding it from
buyback releases its reference. A sale retains the reference until the Item is restored or discarded.
`game_item_instance.item_text_id` is 0 for every item that is not a copied letter, and
every item snapshot (mail, trade, auction) keeps it.

A letter and its attachment text travel between Shards as a Peer Call of the Mail kind in
`game_peer_call`. `game_mail_forward_retry` retains every parcel that was not accepted and routes it
again, resolving the recipient's current World on the Realm. Both are private and survive Character
logout, deletion and Transfer. Resident inboxes use `game_mail`.

`game_mail_escrow` holds legacy cross-Shard Mail value. Only Character Transfer still writes it,
carrying the rows a source Shard holds. World Session mail between Shards travels as Peer Calls,
and a Reward Letter inserts or forwards its Mail directly (`module/src/mail_reward.rs`).

### Item slots (`module/src/items/tables.rs`)

`game_item_instance` has two owner indexes. `by_owner_guid` lists every Item a Character owns, and
Packages read it. `by_owner_slot`, `(owner_guid, slot)`, finds the Item in one slot
(`item_in_slot`) and the Items in a slot range (`items_in_slots`): the equipment slots 0 to 18
(`equipped_items`), the bag slots, a bag's contents, or the backpack and bags for ammunition. A
walk that keeps only some slots seeks them instead of reading every Item the Character owns.

#### Bag content slots

An Item in an equipped bag keeps a flat `u8` slot from `lyracore_shared::item::bag_content_slot`.
Each bag in equipment slots 19 to 22 has three indexed runs in `game_item_instance.by_owner_slot`.

| Bag position | Bag 19 | Bag 20 | Bag 21 | Bag 22 |
| --- | --- | --- | --- | --- |
| 0 to 17 | 120–137 | 138–155 | 156–173 | 174–191 |
| 18 to 31 | 192–205 | 206–219 | 220–233 | 234–247 |
| 32 to 35 | 69–72 | 73–76 | 77–80 | 113–116 |

The six bank bags use slots 63 to 68. The appended `bank_position` column defaults to zero
for every existing row and for the bags themselves. Contents share the bag slot and store
the client position plus one (1 to 36). The address is `(owner_guid, slot, bank_position)`.
The existing `by_owner_slot` index limits a lookup to one bag and its contents, at most 37
rows. Use `ItemInstance::address` and `item_in_slot` to distinguish rows in this range.
The nested buyback item retains its previous shape. Transfer tag
`game_item_instance@bank-position-1` carries the new column and older payloads decode with zero.

The three carried runs keep their original addresses.
Walk a bag through `bag_content_runs` or sort by `bag_content_parts` to preserve position order.
Slots 69 to 80 in `game_buyback_item` belong to a separate table. Only buyback writes the
corresponding vendor fields on the player. Bag contents always use the bag GUID and position
on the wire. Slot 255 remains the unaddressed sentinel. See
[Large bag migration](danger-zones.md#large-bag-migration) before transferring a Character or
rolling back.

`game_page_text` is the World Source `page_text` table: one page of a book, plaque or letter, with
the page that follows it. A query follows `next_page` until it reaches 0 or a page it already sent,
and a page the table lacks reads "Item page missing.".

The `game_item_template.by_start_quest` index maps a Quest to the Items that start it.
When abandonment replaces a consumed starter, the Module chooses the lowest entry if
the catalogue has duplicate starters. This gives a stable result across Shards.

`game_item_template.duration_secs` holds the initial lifetime from `item_template.duration`.
Mail refuses an attachment with a nonzero lifetime, including a wrapped item whose original
template has a lifetime. Existing templates default to zero until the next items import.
The Module does not count down or expire these items.

`game_item_wrapper` is `item_template.wrapped_gift`: the gift entry a wrapping paper makes. A paper
also needs the template flag 0x200, which its gift entry carries too. A nonzero
`game_item_template.wrapped_gift` overrides the imported mapping for Operator and Package edits.

`game_item_set_item` is `item_template.set_id`, and `game_item_set_bonus` holds each `ItemSet.dbc`
bonus spell with its Item count and the set's required skill. A set bonus is an Aura its wearer
casts with no source Item. Each qualifying set keeps its own copy of a shared passive bonus.
`items/set_bonus.rs` recounts the worn Items, broken ones included, at
each equip change, Form change, death, resurrection, world entry and repair, and the Aura ends when
the unit leaves the world; no count is stored. A passive equal to a bonus spell that a GM or Package
teaches is shed at the next recount. A Package or Operator item cannot join a set.

### Repair cost (`module/src/items/tables.rs`)

`game_durability_cost` holds `DurabilityCosts.dbc` as one row per item level and multiplier column:
column 0..=20 is a weapon subclass and 21..=28 is an armor subclass. The key `id` is `item_level *
32 + multiplier_id`. `game_durability_quality` holds `DurabilityQuality.dbc`; an item quality reads
row `(quality + 1) * 2`. Only the importer writes both.

### Auctions (`module/src/auction.rs`)

`game_auction_house` is the public `AuctionHouse.dbc` catalogue. It resolves an auctioneer's house
and economic policy through its imported faction. The Listing in `game_auction` keeps the Item
GUID, display fields and policy from listing time. The GUID identifies the seller's Item in
`game_detached_item`. The listing operation id identifies its flags in `game_auction_dynflags`.
Only the Mail with the Item takes its GUID and flags. The Auction House bot reserves a GUID when
it creates a Listing and has no prior inventory row.
`game_auction_operation_receipt` makes a repeated sell request idempotent and keeps the snapshot for
expiry; [Old records](#old-records) says when it goes. `game_auction_expiry` is a private one-shot schedule at the listing's original deadline; it
returns an unbid item or settles a winning bid, then does nothing when replayed. Native requests
create no `game_auction_hold` or `game_auction_bid_hold` rows. Those are legacy Gateway rows.
Listings and bids survive Character deletion. Settlement skips mail and notices for deleted recipients.

Every mail a bid, buyout, expiry, Cancellation or refused listing sends is an Auction Mail:
`MailSender::AuctionHouse(house)`, `checked = COPIED`, and a machine subject
(`{item_entry}:0:{action}`) that the client turns into its own text. Private
`game_auction_notice` is the matching live packet: one row per outbid, won, sold, expired, new-bid
or removed notice, inserted in the same transaction as its mail and reaped by the event GC.

In a sharded Realm, `game_auction` and its authoritative receipts and expiries live on the Realm.
World receipts retain accepted sell identities for repeated packets; they do not own a Listing.
`game_auction_transaction` is private World state keyed by operation id and indexed by Character. It
retains the request, reserved copper and eventual outcome until settlement completes. Requests and
answers travel as Peer Calls of the Auction kind in `game_peer_call`. `game_auction_retry` schedules
refunds that still need purse space. `game_auction_deletion` fences late Auction requests until a
pending Character deletion finishes. `game_auction_browse` is private World state keyed by
connection: the one list request a World Session has in flight, deleted when its page or failure
arrives and swept after 30 s. The failure contracts are in [Auctions across World
Shards](architecture.md#auctions-across-world-shards).

### Old records

`module/src/record_cleanup.rs` deletes old rows from five tables that nothing else shrinks:

| Table | A row goes |
| --- | --- |
| `game_auction_operation_receipt` | 30 days after the Listing's deadline, if the Listing is closed |
| `game_auction_sale` | At the age that the Operator sets |
| `game_mail_transaction` | At the age that the Operator sets |
| `game_mail_spam_log` | At the age that the Operator sets |
| `game_trade_transaction` | At the age that the Operator sets |

Without a setting, a log row stays for ever.
[Limit the age of transaction logs](native-operations.md#limit-the-age-of-transaction-logs) has the
settings.

Once a minute, each table gets one walk. It looks up at most 200 ids, oldest first, and stops at the
first row that is too young, so a table loses at most 288,000 rows a day. `game_record_cleanup` keeps
the id where the next walk starts. The walk finds each id by primary key. It does not scan a range with
`take`, because the Host reads the whole range of an index scan before the Module sees the first row.

A receipt's key is an operation id. The receipts of a Realm Shard have ids from the GUID ranges of several
World Shards, so the key does not give their age. `game_auction_receipt_order` numbers the receipts in the
order in which the Shard stored them, and the walk follows it. `debug_repair_after_publish` adds the
receipts that a Shard stored before this table existed. Until it runs, those receipts stay.

**A wrong clock.** The age is the time on the Host's clock less the time in the row. While the clock runs
ahead, the walk deletes rows too early. Those rows are gone. A row that the Shard stored in that time
keeps its later time, and the walk waits at it, so that row and all rows after it stay until the right
clock passes that time plus the age. The walk does not step over such a row, because it counts on every
row being at its cursor or above it.

**Why 30 days is safe.** A receipt has two uses. An open Listing needs it to settle, so the receipt of an
open Listing stays at any age. The other use is a sell request that arrives again:

- A client can send its sell packet twice in one World Session, seconds apart. While the Listing is open,
  the receipt answers with the same Listing. When it is closed, the request is refused, because the Item
  is no longer in the seller's bags. That refusal is the same with and without a receipt.
- The Host sends a Peer Call again until the target answers, also after a restart of either Shard. The
  target knows the last sequence that it applied on that lane and does not run the reducer again. The
  Module never sends a sell request again itself: a request that fails is refunded. So the receipt is only
  a second guard here, and a repeat can be as late as the longest Host outage: hours, or days at most.
- The Realm Shard's answer can come late or twice. The World Shard applies it only to an open
  `game_auction_transaction`, not by its receipt.
- A backup is a recovery path for a split Realm only if every Shard comes from one quiet point without
  waiting outbox rows, so a restored outbox brings no old request.

### Guilds (`module/src/guild/`)

`game_guild` is one Guild: its name, a unique lower-case `name_key`, the leader, the team fixed at
founding, the MOTD, the info text and the emblem. `game_guild_rank` holds its five to ten Guild
Ranks with their Rank Rights. `game_guild_member` is keyed by Character guid, so a Character is in
at most one Guild; each row keeps a name snapshot. `game_guild_event` is an event table where
`recipient_guid == 0` goes to every online member and a nonzero value addresses one Character.
`game_guild_invite` is one pending offer per target Character, cleared on a reply, joining a Guild,
logout or disband. `game_guild_invite_history` keeps the invitation positions in each Guild’s last
100 logged actions so a decline reaches the first matching inviter. Disband clears the history.
`game_guild_petition` is one open Petition, at most one per owner, tied to its Guild Charter item
guid. `game_guild_petition_signature` is keyed by `petition_signature_key(petition_id, slot)` for
slots 0 to 8. Turn-in deletes both and founds the Guild in the same transaction. These rows are
Realm-owned in a split topology. `game_guild_petition_sequence` keeps its highest allocated
petition id, including after a petition closes. The typed `GuildOp` gets each new variant at the
end, because BSATN encodes a variant by its position.

PLAYER_GUILDID and PLAYER_GUILDRANK are not stored. The Module projects them from
`game_guild_member`. With a Realm Shard, guilds, ranks, memberships and invitations are
Realm-owned; World Shards hold guild, rank and membership projections. `game_guild_sequence`
keeps the highest allocated Realm guild id, including after disband.

`game_guild_character` holds current connection facts, roster fields and private ignore snapshots on
the Realm. Presence reports include stored roster fields for offline members.
`game_guild_projection` retains guild revisions and disband records.
`game_guild_membership_projection` retains each membership's own revision and optional member row; a
missing member is a deletion record, not permission to restore an older roster. These records
survive Transfer. Guild commands travel as Peer Calls of the Guild kind in `game_peer_call`. Guilds
and memberships reach World Shards as [Peer Reports](architecture.md#peer-reports). See [Guilds
across World Shards](architecture.md#guilds-across-world-shards).

`game_guild_transaction` records one unsettled World request per Character, the id its call carries
(`call_id`), operation, debited copper and optional result. `game_guild_transaction_retry` schedules
remaining-refund retries. Transfer and deletion refuse while this state exists; it never travels in
a Character export. Successful settlement deletes it.

### Riding (`module/src/skill.rs`, `module/src/skilldata.rs`, `module/src/trainer.rs`)

Riding is an ordinary skill line, 762, with 75 (Apprentice) and 150 (Journeyman) tiers. The mount
item's `required_skill` is the riding Gate, an old racial line included. The mount cast asks no
skill: client data links only the four class mount spells to a skill line. `module/src/mount.rs`
holds where a mount is refused: indoors, some maps and areas, and most of a ship or zeppelin.

`game_trainer_spell.learn_skill_line` names a profession, a weapon line or riding, and
`learn_skill_cap` carries the tier the purchase grants. A riding offering's `spell_id` is a marker
with no `Spell.dbc` row, so the purchase confirmation does not echo it as a learned spell. The
trainer NPC declares itself with `trainer_type::MOUNTS`.

### Trainer greetings and authored restrictions

The `trainers` family replaces the private `game_trainer_greeting` table on each import.
Entry zero holds server string 51. A trainer-specific `npc_trainer_greeting` row takes precedence,
including an empty greeting. Native sessions use the default text.

An Operator or Package can set `game_creature_template.trainer_spell` for a profession trainer
or `trainer_race` for a mount trainer. A nonzero value overrides the corresponding imported row
below. Zero restores the imported restriction, or opens the trainer if there is none.

### Profession trainer prerequisites

The `trainers` family owns the private `game_trainer_prerequisite` table. Each row maps a trainer
entry to the specialization spell required by `creature_template.trainer_spell`. The learner must
know that spell to see the training option, browse the list or buy. A direct request without it
shows gossip text 11031. A purchase also answers Unavailable.

### Race-named mount trainers

`game_trainer_race` holds the race a mount trainer names, from `creature_template.trainer_race`, one
row per trainer entry. The `trainers` Import Family owns it whole; no Package or Operator writes it,
and it is no Package catalogue table. A mount trainer without a row or override serves every race. A trainer
that names a race serves that race, and a Character of any race that is Exalted with the trainer's
faction template. The refusal is the class refusal's: no gossip option, no list, a buy answers
Unavailable. vmangos picks the text it shows from `trainer_class`, which every mount trainer leaves
0, so it shows none. A split Realm needs nothing more: a Shard that imports the offers imports the
race with them, and the standing is the Character's own.

### Riding conversion

A login that finds no Riding skill row converts what the Character holds, as vmangos does: an old
racial line (148, 149, 150, 152, 533, 553, 554, 713) or a class mount spell (13819, 5784) gives
Riding 75 with spell 33388, or Riding 150 with spell 33391 when the Character also knows 23214 or
23161 or holds an item that asks for Riding 150 anywhere in its bags, bank or equipment. Each old line is
dropped as an unlearn drops it, with its spells. It reads one index of skill rows for a Character that already has Riding.

### Trainer offering gates (`module/src/trainer.rs`)

An offer whose first taught spell is closed to the Character's race, class or level, found through
`game_skill_ability.by_spell` and `game_skill_availability`, is not in the list, and its buy answers
`NotEnoughSkill`.

`game_trainer_spell.required_skill` and `required_skill_value` carry the vmangos `reqskill` and
`reqskillvalue`. An offer with a `required_skill` is red, and its buy refused, while the Character's
base skill in that line is below the value. The base skill is the stored value plus the permanent
bonus from `A_MOD_SKILL` Auras, as vmangos `GetSkillValueBase` counts it; a temporary bonus does not
count. A Character holds at most two primary professions
(`lyracore_shared::trainer::PRIMARY_PROFESSION_LINES`). The first rank of a primary profession is
the offer with `learn_skill_cap` 75. The list sends it green with no learn button, and the buy is
refused, once two primary skill rows exist. The count is derived from `game_player_skill`;
`PLAYER_CHARACTER_POINTS2` carries the free count to the client. An offer with no skill line,
whose learned spell has a `game_spell_chain.req_spell`, is red, and its buy refused, until the
Character knows that exact spell; a higher rank of it does not stand in. vmangos reads the chain
for every offer, but a skill-line offer buys with `spell_id` and lists with
`resolve_learn_target`, so widening the check needs those lined up first. The list sends `[req_spell, prev_spell, 0]` as the required spells, or
`[prev_spell, 0, 0]` when there is no `req_spell`. Every gate refusal, the primary profession limit
and an already known offer included, is sent as `NotEnoughSkill`, as vmangos does; only a buy
without the money answers `NotEnoughMoney`.

### Proc data (`module/src/spell/tables.rs`)

A Proc is an aura that fires off a combat event. Its rules live in three places: two are static
data the importer writes, the third is a per-aura snapshot.

`game_spell` carries the selected vmangos `spell_template` fields: `proc_flags`, the vanilla
`procFlags` bitmask with no translation table, `proc_chance` (a whole percent) and `proc_charges` (0 means unlimited).

`game_spell_proc_event` carries the source proc-event overlay: `ppm_rate`,
`icd_ms`, `proc_ex` (the hit result that fires it, or `PROC_EX_TRIGGER_ALWAYS`), the `school_mask`, `family_name` and
`family_flags` filter on triggering spells, a `proc_flags` override and a `custom_chance`. It is
keyed by spell id, private, and absent for most spells; an absent row means "use the header's
values". A higher rank without its own row takes its first rank's row through `game_spell_chain`. The `spellmeta` dump family loads it, and its clear stops at the reserved synthetic id
floor so the seeded Proc fixtures keep their overlay rows.

`game_enchant_proc_rate` (`module/src/spell/chance_on_hit.rs`) carries the vmangos
`spell_proc_item_enchant` rate: the procs-per-minute of an enchantment's Chance on Hit spell, keyed
by its first rank. Higher ranks take the first rank's rate through `game_spell_chain`. It is private. The `spellmeta` dump family loads it, and packages cannot claim it.

`game_spell_enchant_charges` (`module/src/items/temporary_enchantment.rs`) carries the vmangos
`spell_enchant_charges` count: the charges a temporary enchantment spell puts on its item. An absent
row means no charge limit. It is private. The `spellmeta` dump family loads it, and packages cannot
claim it.

`game_spell_book_successor` (`module/src/spell/tables.rs`) carries the 5875 client's SkillLineAbility
forward link, which vmangos reads with `GetSpellBookSuccessorSpellId`: the spell that takes
`spell_id`'s place in the spellbook. A known spell is inactive while its successor is known. The
Module stores no flag: an inactive spell stays in `game_player_spell`, so trainers, talents and
prerequisites still count it as known, and it is left out of `SMSG_INITIAL_SPELLS` and its cast is
refused. An inactive passive holds no Aura: learning its successor ends it, and world entry, which
gives every other known passive its Aura again, skips it. It is private. The `spellmeta` dump
family loads it, and packages cannot claim it.

`game_spell_area` (`module/src/spell/tables.rs`) retains the spellmeta location alternatives,
aura requirements and autocast flags from `spell_area`. Mount casts and dismounts check the
current area and its parent zone. Reimport spellmeta when deploying this table.

`game_spell_cone` (`module/src/spell/tables.rs`) carries the vmangos `spell_cone` row: the width
in degrees of a `T_CONE_ENEMY` spell, behind the caster when negative. A cone without a row is 60
degrees wide. `turn_degrees` turns the cone counterclockwise from the caster's facing: the importer
gives the eight Shadow Bolt Whirl spells vmangos's 120 degree arcs, turned in 45 degree steps, in
place of their `spell_cone` rows. It is private. The `spellmeta` dump family loads it, and packages cannot claim it.

`game_spell_target_position` (`module/src/spell/tables.rs`) carries the vmangos
`spell_target_position` row: the map and point of a spell aimed at TARGET_LOCATION_DATABASE (17).
A [Ground Area](#ground-areas) with `T_GROUND_AREA_AT_TARGET_POSITION` is placed there, and an
`E_TELEPORT_UNITS` effect (effect 5 with target B 17 or pair 17/7) moves a unit to the stored
point and orientation. Only Characters can change maps. The table is private.
The `spellmeta` dump family loads it, and packages cannot claim it.

`game_spell_threat` (`module/src/spell/tables.rs`) carries the vmangos `spell_threat` row: a spell's flat
`threat`, the `multiplier` on its damage and heal threat, and the `inverse_effect_mask` of effect
indexes whose targets skip the flat threat. A rank without its own row takes its first rank's row
through `game_spell_chain`; a later rank's own row with no flat threat is ignored, as in vmangos. A
harmful spell adds the flat threat to each creature it lands on. A helpful spell splits it among the
creatures fighting each target, as heal threat is split. A spell with both kinds of effect adds
none. It is private. The `spellmeta` dump family loads it, and packages cannot claim it.

`game_temporary_enchantment` (`module/src/items/temporary_enchantment.rs`) holds one Temporary
Enchantment per item with `item_guid`, `enchant_id`, `expires_at`, `duration_ms` and `charges` (0 means no limit).
The item field `duration_ms` stays fixed between application and removal. Resuming after buyback
or offline time sets it to the remaining duration. The tooltip timer uses `expires_at`, following
[Player::UpdateEnchantTime](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L11619)
and [Item::SetEnchantment](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Item.cpp#L1028).
This private table schedules deletion at `expires_at`. Replacing the enchantment,
spending the last charge or deleting the item deletes the row earlier.

`game_item_spell_charges` (`module/src/items/spell_charges.rs`) holds the item spell charges one
Item has spent, by `item_guid` with its `owner_guid`. No row means the Item holds its template
charges. Only an Item that cannot stack keeps a row, as vmangos stores charges only on such an
Item. It is private and Character-owned; deleting the Item deletes it.

`game_item_dynflags` (`module/src/items/dynflags.rs`) holds what an Item's `ITEM_FIELD_FLAGS` adds
to its binding: that it was picked open, or that it is a gift, with the entry inside and who wrapped
it. No row means neither. A gift is the same Item under its gift entry until it is opened. Trade,
buyback, Mail and the Auction House keep this state; only a trade renames the wrapper, to the giver.

`game_gameobject_requirement` maps each restricted placement to a creature or object spawn.
The `gameobjects` import replaces these rows. Use checks resolve both placements in the
current Instance. A living guard or an inactive object blocks use while present.

`game_go_collider.cell` indexes small models by their origin. Rays always include cell zero
for oversized models and rows from before the index was added. Reimport `--go-models` to
load chest geometry and rebuild the index. An opened or restocking chest lets rays through.

`game_gameobject_query` (`module/src/gameobject.rs`) stores the icon and 24 signed data words
for each imported GameObject template. The `gameobjects` family populates this private table.
Until reimport, queries reconstruct the available words from gameplay fields and use an empty icon.

`game_gameobject_ritual` (`module/src/gameobject.rs`) holds a type-18 template's vmangos
summoning-ritual data: the participants it needs, the spell its owner then casts, the channel spell
of the other participants, and whether it persists and needs grouped participants. The
`gameobjects` dump family loads it. `module/src/summoning_ritual.rs` keeps the live state in private
tables: `game_summoning_ritual` (one placed object, its owner, the owner's selected summon target
and its phase), `game_summoning_ritual_participant` (one channel per Character),
`game_summoning_ritual_schedule` and `game_summon_offer` (one pending Summon Offer per target).

`game_aura` carries the frozen profile: `proc_flags`, `proc_chance`, `proc_ppm`, `proc_ex`,
`proc_school_mask`, `proc_family_name`, `proc_family_flags`, `proc_charges`, `proc_icd_ms`,
`proc_ready_micros`. `spell::proc::freeze_profile` folds header and overlay together once, at
apply, for every Aura, so the proc pass reads one row. The overlay wins where both carry a value;
charges come from the header, plus the caster's `SPELLMOD_CHARGES` modifiers. `proc_charges` and `proc_ready_micros` are mutable. The proc pass
treats the effect rows of one spell from one caster and one item as one Aura Holder: one roll, and one charge spent
for all its rows, whether a Proc fired or an Aura such as Inner Fire only counted the event. A
refresh freezes the other columns again and refills charges, and leaves a running cooldown alone.
That is why `debug_repair_after_publish` freezes profiles again: an Aura applied before its profile
was frozen reads as "never procs, no charges", and a permanent self-buff never refreshes on its
own.

### Area Auras

`game_spell.cast_flags` retains party and pet area-aura origins as `CAST_FLAG_AREA_AURA`, and pet
origins (effect 119) also as `CAST_FLAG_PET_AREA_AURA`. Their translated target can be self, so
slot visibility must use these flags instead of inferring the source effect from the target.
Ordinary passives use slot 255; visual passives, recipient area auras and totem auras can use
visible slots. Repair applies the same rule to stored cast auras.

The caster's own Aura of such a spell is the source. Two private tables in
`module/src/spell/area_aura.rs` hold the links: `game_area_aura_source` lists the source Aura ids
and `game_area_aura_copy` maps each copy to its source. The Aura insert and delete paths keep both
current. Each area Aura pass, `tick_ground_areas` ten times a second while a source is awake or a
Ground Area exists, follows vmangos `AreaAura::Update`:

- A party Aura reaches the living members of the owner's Subgroup within the effect radius, and
  their pets. It skips a dead member, a member in a Duel with someone else, an unfriendly one, and
  a PvP-flagged one when the caster is not flagged; a skipped member's pet is skipped too. With no
  Group it reaches the owner and the caster's pet. The party Aura of a caster that no Character
  owns reaches living members of its creature group and their summons within the radius. Without
  a creature group it reaches units of its faction template. Both include the caster's owner and
  pet in range. Copies skip the Subgroup check.
- A pet Aura reaches only its caster's owner.
- A party Aura member gets the highest rank at most ten levels above their own
  (`SelectAuraRankForLevel`). The caster's rank passes on the caster's amount; a lower rank takes
  that rank's base points.
- A family is one spell chain, or one spell name for ranks with no chain, such as the totem Auras.
  It is ordered by chain rank, then spell level. A unit that holds its own Aura of the family, or a
  copy at least as strong, gets no copy. A stronger copy replaces a weaker one.
- A copy keeps the caster's guid and the source's expiry, and follows the source when it is
  refreshed. It goes when its unit leaves the radius or the Subgroup, or the caster stops being
  friendly to it. A party Aura's copy on the caster's owner or pet skips the Subgroup check.
  Deleting the source deletes its copies at once, and the pass removes a copy whose source is gone.
  A copy that finds the unit's Aura slots full is dropped without a cast failure.
- A source whose caster has left the world stops being a source and its copies go. Any unit's world
  entry, and a refresh of the Aura, records it again, so a Character's own Aura spreads again after
  login. A pet leaves the world without its Auras. A Character Transfer moves the sources and leaves
  the copies behind.
- A source whose caster no Character owns gives out no copies while the creature tick leaves the
  caster asleep, as vmangos updates no unit in an inactive cell. Its copies stay on sleeping units,
  and the pass still checks a copy on an awake one. The first pass after the creature tick wakes the
  caster brings all copies up to date. When every source is asleep the pass stops, and the creature
  tick starts it again: see [Sleeping Auras](#sleeping-auras).
- A totem's own party Aura holds no amount, as vmangos gives it `SPELL_AURA_NONE`; its copies take
  the effect's base points.

Any Aura's same-name removal of another rank keeps a passive Aura of another spell chain, such as a
racial resistance beside a totem's resistance copy (vmangos `RemoveNoStackAurasDueToAuraHolder`).
It also keeps another caster's rank of the same spell chain when the incoming spell has a periodic
damage Aura, so two casters' ranks of one damage-over-time spell tick side by side. An unrelated
spell of the same name, such as a "Poison" of another chain, still removes the older Aura.

### Ground Areas

A source effect 27 (`SPELL_EFFECT_PERSISTENT_AREA_AURA`) imports as its Aura effect with the target
`T_GROUND_AREA` (15), `T_GROUND_AREA_AT_CASTER` (16) or, for source target 17,
`T_GROUND_AREA_AT_TARGET_POSITION` (17). When the cast lands, each such effect places one Ground
Area: a `game_ground_area` row and its DynamicObject, as vmangos `Spell::EffectPersistentAA` creates
one object for each effect. A `T_GROUND_AREA_AT_TARGET_POSITION` area goes on its spell's
`game_spell_target_position` point when that row names the caster's map. Otherwise a ground point
wins; else a `T_GROUND_AREA` or `T_GROUND_AREA_AT_TARGET_POSITION` area goes on the cast's target
and a `T_GROUND_AREA_AT_CASTER` area on the caster. Its periodic trigger (aura 23) imports as
`A_PERIODIC_SELF_TRIGGER`, channel or not.
The area lasts the spell's duration; a spell with no duration, or a permanent one, places none.
`amount` holds level-scaled points. Each entrant rolls its die and takes bonuses on entry. `school_mask`,
`period_ms` and `next_tick_micros` are unread. A row of the kind `E_PERSISTENT_AREA`, from before
the publish repair rewrites it, is read as the periodic damage Aura it stands for, with the target
`T_GROUND_AREA_AT_CASTER` for `T_SELF` and `T_GROUND_AREA` for any other.

`module/src/spell/ground_area.rs` holds the rules, which follow vmangos `DynamicObject::Update`,
`DynamicObjectUpdater::VisitHelper` and `PersistentAreaAura::Update`. Two private tables serve it:
`game_ground_area_aura` maps each Aura an area gave to that area, and `game_ground_area_pass` holds
the time of the last pass while an area exists. The pass runs every 100 ms while an area exists, the
interval of the vmangos map update, and the cast runs it once for the area it places. It runs
inside the vmap query cache and the nav cell cache, as the melee pass does:

- The area gives its Aura to each living unit inside its radius that the target rules admit and
  that holds no Aura of this effect from this caster. Two areas of one caster and effect share
  that Aura, and it goes with the area that gave it. A visit of an area that did not give it, of a
  spell that is not channelled, raises its end to that area's when that is later. The radius is
  modified at cast time includes the unit's bounding radius. A non-channelled spell gives each
  entrant its full Aura duration. The area still removes the Aura when it ends. A harmful area
  never reaches its own caster.
- `game_ground_area_visit` records when each area last visited each unit that it did not find
  immune. An area visits a unit again only more than 2 s after that, as vmangos
  `DynamicObject::NeedsRefresh` does, and forgets the unit when the unit loses the Aura the area
  gave.
- Target rules: a harmful area, one whose spell is negative, reaches the units `area_may_harm`
  admits. A helpful area reaches the units `area_may_help` admits, which include its caster. No
  area reaches a creature that is immune to area spells (a totem, or
  `game_creature_defense.immune_to_area`) or that returns home, and none reaches a Character in
  godmode other than the caster's own Character. A Character's area reaches only a unit in line
  of sight of the area's centre; a creature's area ignores line of sight.
- A harmful area enters combat with a unit when it gives the Aura, and again every 2 s while the
  unit stays, unless the spell has `SPELL_ATTR_EX_NO_THREAT`, `THREAT_ONLY_ON_MISS`,
  `SPELL_ATTR_EX2_NO_INITIAL_THREAT` or `NOT_AN_ACTION`. A unit that is immune to the spell's
  school or mechanic enters combat the same way and gets no Aura.
- A unit outside the radius loses the Aura at the next pass. The Aura also goes when the area
  ends: at its expiry, when its caster's channel ends, or when its caster changes map or Instance
  or leaves the world.
- The Aura ticks as any Aura does, with the caster's guid, so its SMSG_PERIODICAURALOG, threat,
  combat entry and damage-break rules are those of a periodic Aura. The Ground Area pass ticks
  and ends the Auras that areas hold, and `tick_auras` skips them. An Aura of an area that is not
  channelled ticks one period after the unit gets it. A channelled area's Aura ticks in step with
  the channel, so its last tick falls on the channel's end. An area past its expiry ends only
  when no Aura it holds owes a tick, so a unit inside from cast to end takes every tick. For an
  area that is not channelled this is the Deliberate Deviation `a_ground_area_keeps_its_last_tick`
  in `conformance/features/spells/cast_and_interrupt.toml`: vmangos loses that last tick.
- A spell with `SPELL_ATTR_EX3_NO_AVOIDANCE` (Explosive Trap Effect) gives its Aura only as the
  area lands. That Aura stays on a unit that leaves, and when the area ends early it runs out as
  any Aura does.
- An area does not give its Aura while that would remove an Aura another area gave: the same
  effect from a caster it cannot coexist with, or another rank of the spell that is not lower. So
  the higher rank of two overlapping areas stays on a unit, as in vmangos. Periodic damage of two
  ranks of one spell chain from two casters coexists on a unit, for a Ground Area and for any
  other Aura, as vmangos `RemoveNoStackAurasDueToAuraHolder` allows.
- A spell whose casters share one stacking Aura (`ALLOW_STACK_BETWEEN_CASTER`) gets no stack from
  a second caster's area. No 1.12 Ground Area spell has that flag.
- An `A_PERIODIC_SELF_TRIGGER` Aura ticks in the same pass: at each tick the unit holding it casts
  the effect's `trigger_spell` at itself as a Triggered Cast, as vmangos `Aura::TriggerSpell` does
  for a persistent area Aura.
- An effect whose kind is not an Aura, or is a channel's `A_PERIODIC_TRIGGER`, places the area and
  its DynamicObject and gives nothing. An area with radius 0 gives nothing, as in vmangos.
- The DynamicObject of Flare (1543) goes out with `DYNAMICOBJECT_BYTES` 0x10 and twice the area's
  radius, as vmangos `DynamicObject::Create` sends it; every other one with bytes 1 and the radius.

A Character Transfer leaves an area's Aura behind, and the pass sheds it. An area, its caster and
the units inside are on the Shard that holds the map, so a split Realm needs no Peer Call.

### Hunter Traps

A source effect 104 (`SPELL_EFFECT_SUMMON_OBJECT_SLOT1`) imports as `E_PLACE_TRAP`, with the
GameObject entry in `p0`. It places a Hunter Trap: a type 6 object 2 yd ahead of the caster, short
of the first wall, and a private `game_hunter_trap` row that names its owner, object and expiry.
An owner holds one trap, so a new one removes the old, as vmangos `m_ObjectSlot[0]` does. The trap
expires after its placing spell's duration.

`module/src/hunter_trap.rs` holds the rules, which follow vmangos `GameObject::Update` for a trap
with an owner. `spring_hunter_traps` runs every 100 ms while a trap stands, inside the vmap query
cache and the nav cell cache, and reads nothing once the last trap goes. Each pass, for each trap:

- A trap past its expiry goes, and so does one whose owner has left the world or the trap's map
  or Instance.
- The trap springs on the nearest unit whose edge is within 2.5 yd of the trap's edge, a third of
  that for a totem, as vmangos `HunterTrapTargetSelectorCheck` finds it. The unit is alive, the
  owner may harm it, and it is in combat or hostile to the owner. A Character's trap springs on a
  Character, or a unit a Character controls, only while the owner is flagged for PvP or duels it.
- The owner casts the template's `game_gameobject_trap.spell_id` at that unit as a Triggered Cast
  from a trap, dead or alive. An effect of that spell that is not single-target centres on the
  trap and reaches only units in sight of the trap. The trap then goes: every Hunter Trap template
  has one charge.
- The spell's hits raise Procs only for a fire trap effect or Frost Trap Aura, as vmangos
  `Spell::prepareDataForTriggerSystem` allows a spell a GameObject casts. Its hits that deal no
  damage raise `PROC_FLAG_ON_TRAP_ACTIVATION`, which Entrapment reads.

A placed trap is stealthed, as every Hunter Trap template sets `data9`, which is not imported; its
object guid in `HUNTER_TRAP_BAND` marks it. An AOI viewer hostile to the owner holds no Grant for
it unless an Aura of the viewer is aura 19 with misc value 3, Detect Traps, as vmangos
`GameObject::IsVisibleForInState` hides it; a trap whose owner is gone hides from every viewer.
Gaining or losing that Aura, a Duel's start or end, and a Character write that changes godmode,
faction or FFA PvP decide the placed traps again for that Character as a viewer, and its own trap
for every viewer, as vmangos decides at the next visibility update. A stealthed or invisible unit still springs a trap, as vmangos `CanSeeInWorld` compares only
world masks.

A trap and its owner are on the Shard that holds the map, so a split Realm needs no Peer Call.

### GameObject use settings

The `gameobjects` import stores per-template use settings in `game_gameobject_script_start`.
Existing rows default to chest level zero, mounted use disabled, no named callback, no
linked trap, no goober spell or page and no party restriction. Spellcasters store the spell and charge
limit in template `data0` and `data1`. Reimport `gameobjects` to populate these fields. Refresh
creature templates, quest requirements and EventAI scripts alongside them for summons,
event credit and callbacks.

A goober's `page_id` comes from `data7`. The client reads it from the template query when
the use notification names the object. Type 29 stores its eight event slots from `data4`
through `data11` in `game_gameobject_capture_point`. Reimport `gameobjects` for both.

Linked traps use `game_gameobject.by_template_scope` to search the same map and Instance.
The nearest spent trap blocks activation of a farther one. The private `game_gameobject_uses`
table tracks partial use counts by placement GUID for multi-charge traps, spellcasters, the Sandworm
Base and the first use of Anub’Rekhan’s door. A missing row means zero uses. Reimport `gameobjects` for trap charges and named
interactions. Existing placements start with no recorded uses.

### Creature pools

Each imported pool has a `game_creature_population` row. The `by_parent` index lists the children
of a population. Each child carries its own limit and its chance in the parent roll in basis points.
An Instance rolls children before direct members and caches all winning assignments under the root
population and Instance. A selected child uses one parent slot, including when its own roll misses.
A member leaving at decay or taming rolls its place again in that Instance. A nested member
releases its pack for a parent roll. The winning pack inherits the member's respawn deadline.

### GameObject pools

`module/src/gameobject.rs` keeps vmangos pools of GameObject placements. `game_gameobject_pool`
holds a pool's limit, `max_active`. `game_gameobject_pool_member` holds one placement, a point,
with its template, position, rotation, animation progress and respawn range.
`game_gameobject_pool_link` holds vmangos
`pool_pool`: a pool's parent (0 for a top-level pool), its weight among the parent's child pools,
and the map of its top-level pool. Every imported pool has a link row; an Instance of that map rolls
the top-level ones. A pool without a link row, such as the pool `init` seeds, is a top-level pool
that rolls only in the open world. Imported points take the id `2^40 | source guid`.

The importer converts member chances to weights. With a limit of 1, each explicit chance takes
its share of a 100 percent roll in order. Entries without a chance split the remainder equally.
With any other limit every entry is equally likely. A child link stores its original `chance_bp`
so a sibling roll can skip a held child while counting its share. The link also stores the share
that no member wins, `member_miss_bp`. A roll in that share leaves the child empty. Reimport
`gameobjects` to populate these fields. A top-level pool with only explicit chances that miss a
whole roll never spawns, as vmangos `CheckPool` decides, and the importer writes no row for it.
Children and direct members share the limit, with children rolling first. The importer requires
each pooled placement to start ready (state 0), as every one in the pinned World Source does.

The importer rolls the open-world pools through `arm_pools`, grouped so one call brings up at most
250 objects; `arm_all_pools` rolls them all in one call and refuses more than 250 top-level pools.

An open-world member that is up has an object at guid `POOL_TAG | point`. In an Instance it has an
object at `POOL_TAG | GO_COPY_BAND | copy_id` and a `game_gameobject_pool_copy` row naming its
Instance and point. `create_instance` rolls the top-level pools of its map and teardown forgets
their copy rows. When a gathered node or timed chest leaves its pool, a top-level pool rolls
a replacement and a child pool hands its place to another child pool of its parent, leaving the used
place empty when no sibling wins. A `game_gameobject_pool_selection` row holds each selected child
in its scope even when it has no object. Reloading a root or removing an Instance clears its selections.
A replacement appears after its own delay, immediately if zero. In both the open world and an
Instance, a normally spawned chest with a positive placement delay rotates its pool on depletion
or respawns in place outside a pool. Scaling keeps at least one second. A depleted chest with a
zero base delay stays gone in place and does not rotate its pool. In a saved raid, taking the
last item or copper from such a chest reserves that placement until raid reset, including
across unloads. The save identifies the placement and template so a different chest cannot
inherit the claim. Empty rolls, partial claims, timeouts and hidden objects alone do not
establish depletion. Older saves have no recorded claims. Publish repair starts a fresh
wait for legacy depleted instance chests missing a positive timer. Summons and dedicated
restock timers follow their own rules.

### Summoned GameObject spawns

A World Source spawn with a negative `spawntimesecsmin` shows only while a script summons it.
`game_gameobject_summoned_spawn` names it by guid. It loads despawned with no respawn time, the
hidden state Game Events use, and an Instance copies it hidden. A Respawn GameObject command shows
it and sets `respawn_at_micros` to when it hides again. When it hides, or when it is looted, it
goes back to waiting with no respawn time. `game_gameobject_copy` maps an Instance copy to the
world spawn it was made from, so a command that names a spawn finds the copy.

Disabled placements with nonnegative spawn times have `load_only` set. Load GameObject Spawn
(command 82) reveals them without a lifetime. With a negative spawn time, the placement keeps
the disabled spawn flag and `load_only` is false. Command 82 loads it hidden, then command 9
can show it for a limited time. Loading a resident object preserves its state and deadline.

Older exports lost the negative sign on disabled placements. Reimport World gameobject
metadata, placements and scripts together and recreate existing instance copies to recover it.

### Conditions

`game_gossip_condition` holds every vmangos `conditions` row. It keeps its gossip-era name:
SpacetimeDB 2.14 renames no table, so a new name would drop the old table at the publish.
`crates/lyracore-shared/src/condition.rs` evaluates it for every caller. A missing reference, a
cycle, an unknown kind, a bad operand or a missing subject leaves the condition unavailable, and
every caller treats an unavailable condition as failed. `condition_id` 0 always holds. The `gossip` family writes the table, so the other families' conditions read
nothing until it is imported.

| Caller | Target | Source | Checked |
| --- | --- | --- | --- |
| Gossip option, greeting | the Character | the gossip NPC | at the menu and the click |
| Loot row | each looter | the corpse, chest or creature; none for an item or fishing | at the roll if grouped, then at the fill, view and take |
| Vendor offer | the Character | the vendor | at the list and the purchase |
| Quest `condition_id` | the Character | none | at the mark, the offer and the acceptance |
| AreaTrigger teleport | the Character | the Character | at entry |
| EventAI script event | the invoker, else the victim, else none | the creature | before the rule runs |

A Character whose Account has a GM level sees every vendor offer and passes every AreaTrigger
condition, as vmangos `IsGameMaster`.

A grouped loot row follows vmangos `LootStoreItem::AllowedForTeam` at the roll: a root Team
condition must name the loot owner's team, and a condition that reads no Character must hold with
no target, or the member weighs nothing. Only body loot has an owner, the team of its looters. A
chest, gathering node, skinning, fishing, item or pickpocket fill has none, as vmangos
`TEAM_CROSSFACTION`: every Team condition passes the roll and equal-chance members are picked
without their conditions. An ungrouped row is not checked at the roll. The import
skips a reference row whose condition reads a Character, as vmangos `LoadLootTable` does, and gives
a reference's condition to each item of it. Shared ordinary drops retain `condition_id`
even when every looter passes or fails at the kill. Each view and take checks the current looter
as the target, as in vmangos `LootItem::AllowedForPlayer`. Personal and quest drops record claims
at fill and check the condition again on collection. A chest checks each opener.

Script command 54 writes an unsigned value to `game_saved_variable` by `variable_id`.
Condition 11 reads the same value across every map and instance on the Shard. An absent key
reads as zero. The pinned World Source has no initial `variables` rows. The table belongs to
gameplay and survives content replacement.

Condition 31 reads the source unit's gameplay flags or NPC flags before viewer-specific
projection. Condition 44 uses the same directional reaction as combat assistance, from the
target toward the source. Condition 32 compares the authored operand with the last reached
waypoint number, using zero when there is no waypoint. Condition 13 uses the most recent
failed path in the creature's spell list state during pursuit. Its result is approximate
because that state is absent for some creatures and the failure expires after one pass.

### Game events

`module/src/game_events.rs` runs vmangos Game Events for spawns, creature data, quests, vendor
items, mail and the conditions that ask for one, as `GameEventMgr` does.
`game_event` holds each event's calendar: `start_secs` and `end_secs` on the Realm Clock, and every
`occurrence_mins` the event runs for `length_mins`. `scripted` marks a vmangos `hardcoded` event,
which its script runs instead of the calendar, and `disabled` an event vmangos disables or leaves
out of patch 1.12. The importer ignores links and quests for absent or zero-length events.
`game_event_link` holds a Game Event Link: a creature spawn's source guid, a world GameObject's
guid or, for a pooled placement tied to an event's absence, its pool point's guid; its event; and
`while_inactive` for a negative vmangos id. `game_event_pool` names a top-level GameObject pool that
rolls only while its event runs. `game_event_quest` ties a quest to its event.
`game_event_creature_data` holds a vmangos `game_event_creature_data` row: the template, display,
three virtual equipment item entries and the start and end spells a creature spawn's source guid takes
for its event, each 0 when the row leaves it as it is. For a choice of sets, `equipment_choices`
stores each weight and its three item entries as four little-endian unsigned 32-bit words. The
creature draws one complete set when it equips the event items. `game_event_mail` holds a vmangos
`game_event_mail` row, `game_event_started` each event this Shard has started and not yet
stopped, and `game_event_mailing` the letters of one event start still to send. No Package claims
or reads these tables, so they stay out of the table catalogue.

Command 53 applies a start or stop immediately through `game_event_override`. Its
`until_next_pass` flag lets the next calendar pass clear script commands while retaining
Operator holds. Overwrite also changes the event's start and, if expired, its end.

An event is running while the Realm Clock is inside its start and end and within its length of the
latest occurrence. A yearly event shorter than a year skips each 29 February since its start, so it
comes back on its calendar date; see the deliberate deviations in
`conformance/features/world/game_events.toml`. The Darkmoon Faire's events follow vmangos
`DarkmoonFaire`: on the Realm Clock's UTC date the Faire opens on each month's first Monday for
seven days, in Elwynn in even months and Mulgore in odd ones, and its building event runs on the up
to three days of the same month before that Monday. Every other scripted event stays stopped. A
disabled or zero-length event, and one no row defines, is unscheduled: neither its spawns nor its
absence spawns show, except a pool member tied to its absence. An Operator can only start or stop
an event of positive length. An Operator's `debug_event_start` or `debug_event_stop` holds on one
Shard until `debug_event_clear` hands the event back to its calendar.

A spawn shows when, of its links, one plain link's event runs (if it has any) and every
`while_inactive` link's event is stopped. A spawn without links always shows.

`tick_game_events` runs once a minute. For each event whose state differs from its
`game_event_status` row, it sets that row to the new state and starts again from the first link,
so a state change part way through takes back what the old state already did. It then walks the
event's links, then its pools, in id order from the row's cursors, and brings each spawn to the
state through the normal paths. A hidden creature spawn leaves through `despawn_creature_entity`
with both timers off, together with its population and Instance copies. A shown one whose respawn
is off respawns on the next creature pass, unless its population leaves it out or a population copy
stands in for it. A hidden GameObject is despawned with no respawn time and shows again in its own
state, a chest or gather node unused. A pass makes at most 500 changes; each pending event gets an
equal share first and the rest goes to them in entry order, so one large event holds no other
back. The cursors keep the place for the next pass. The Operator verbs run the same pass at once.

After its pools the pass walks the event's creature data rows with a third cursor. It does this
for running events and for stops. An initially inactive event casts no end spells. The started
marker survives an import and distinguishes a stop from an already inactive event. The pass
brings each creature of the row's spawn and its copies to the data it wears now
(`module/src/creatures/event_data.rs`). A creature wears the rows of its running events: the
first template, first display and first equipment named in source guid then event order, and the
start spell of each. An event display overrides the template model for both the native and visible
display. A valid alternate gender has an equal chance to appear at the primary display's scale.
When the last display override ends, the creature rolls its current template's model again.
A changed template is taken in place, as vmangos `Creature::UpdateEntry` takes it, with
a newly chosen model and the same share of its health and its new template's equipment.
The equipment shows through `game_encounter_equip`; when no running row names one, the stopped
event's equipment comes off for the creature's template equipment. Equipment something else gave
the creature stays, unless the event also changes its template: a template change takes the new
template's equipment, as vmangos `Creature::UpdateEntry` does, so it replaces script or Package
equipment too. As the event starts its row's start spell is cast
on the creature, triggered. As it stops, that spell's auras come off unless another running event
shares the start spell, and the end spell is cast. A corpse changes template, display and equipment in
place, keeping zero health and its despawn time. `insert_creature_entity` gives each creature
entering the world the data its spawn wears, the template, display and equipment before insertion and
the start spells after, so a respawn or an Instance copy comes in its event's data. See the
deliberate deviations in `conformance/features/world/game_events.toml`.

A pooled member whose `while_inactive` event runs is out of every roll of its pool. Only a running
event excludes it: one tied to the absence of an unscheduled event shows and rolls like any other.
When the event starts it leaves at once and another member takes its place, a creature at once and
a GameObject after its respawn delay; the place stays empty when the roll gives it to no member.
When the event stops, the member can take an empty place, and a full pool keeps its members. A
creature pool also rolls a place again as each member's corpse goes, and the winner comes
up at that member's respawn time, so a returned member can win a place back. A creature pool tied to
an event has no event pool row: its members carry the event's links, and the stop that hides one of
them takes the whole pool down and drops its open-world selection, so the next start rolls it
afresh. A running Instance keeps its selection.

Every path that brings a spawn up asks the same question: the creature respawn pass, the GameObject
respawn timer, import and Package insert claims, pool rolls (`arm_pools`, `arm_all_pools` and an
Instance's rolls), Instance creation and the post-publish chest stamp. A new Instance copies a
creature hidden with its respawn off and leaves out a hidden GameObject; a running Instance's
creature copies follow their source, its GameObject copies keep what they had at creation. A
despawned door or button has no collider.

A quest tied to an event is offered only while the event runs, as vmangos `Quest::IsActive`: its
givers show no mark and list no entry for it, start or end. An accept that meets every other
requirement is refused with only the gossip close; a failed requirement sends its own message
first, as vmangos `Player::CanTakeQuest` checks the event last. A Character who took it keeps it
in the log when the event ends, and a turn-in request at its ender still rewards it, as in
vmangos. It reads the event's state at the moment of the request, not the minute pass.

A vmangos `CONDITION_ACTIVE_GAME_EVENT` holds while its event runs, as vmangos
`GameEventMgr::IsActiveEvent`, and reversed while it does not, including while the event is
unscheduled; an Operator hold counts. Every [condition](#conditions) caller reads it as kind 12,
alone or inside a compound condition, at the moment of its check; a vendor offer of an event is so
left out of the list and refused while the event does not run. A refused ungrouped loot row still
draws its chance and drops nothing. In a group, as vmangos `LootGroup::Roll`, a refused member
weighs nothing, and the members with `equal_chance` (vmangos chance 0, stored as their share of
what the explicit chances leave) share equally what the group holds beyond its allowed explicit
chances; a group with every member allowed rolls its stored chances. An EventAI rule whose event
condition is `event.N` or `not-event.N` checks the event, whoever invoked it.

Each pass first follows every event's start, as vmangos `ApplyNewEvent` does. An event that runs
and is not in `game_event_started` is recorded there, and each of its `game_event_mail` rows is
queued in `game_event_mailing`, which copies the row's values. A Character created after the start
gets no letter: a guid in the Shard's own range counts only up to its guid high water at the start,
and a guid from another range, which a Transfer brought, up to the highest guid the Shard held.
Each pass sends at most `CHANGES_PER_PASS` letters of the queue, oldest mailing first, in guid
order, to every Character the Shard holds whose race is in the row's mask and, when the row names
a quest, whose reward of that quest is recorded; a mailing leaves the queue after its last
Character, and a stop leaves queued letters to go out, as vmangos `MassMailMgr` does. The queue
is a table, so a restart keeps it. The letter comes from the sender creature with the mail
template's id, body and item, at once and marked returned so it cannot be returned,
as vmangos `MassMailMgr` sends it. A missing mail template or item template sends nothing and logs
the row. An event that stops, or that becomes disabled or zero length, leaves `game_event_started`,
so its next start mails again, as vmangos `EnableEvent` stops an event it disables. A stop sends no
mail, as vmangos drops its negative rows. An event that no `game_event` row defines, such as one an
import has deleted and not yet written again, is not followed, so an import mails no one again.
Each Shard mails the Characters it holds, except one still arriving by Transfer: the Shard it
leaves sends that letter and mail routing takes it to the new home. On a split Realm a Character
so gets one letter from its own World Shard; the known gaps in
`conformance/features/world/game_events.toml` say when it can get two or none.

Before the `events` family is imported no link exists, and a creature population member's
`event_ids` keep a member with a positive event out of its population's selection, as they did
before Game Events. Once links exist, the first selection of a population whose member still holds
a positive `event_ids` is dropped and those ids are cleared, so the population rolls again under the
links.

### Battlegrounds

`module/src/battleground/tables.rs` holds every battleground table. All are private, and no Package
claims or reads them, so they stay out of the table catalogue.
[Battlegrounds](instance-lifecycle.md#battlegrounds) describes how they are used.

The `battlegrounds` Import Family owns six of them and loads them through the Row Loader:

- `game_battleground_template`: one battleground type, keyed by vmangos `BattleGroundTypeId` in
  `kind`. `alliance_start_loc` and `horde_start_loc` are `game_graveyard` ids; `alliance_start_o`
  and `horde_start_o` are the facings vmangos keeps in `world_safe_locs_facing`. The four win and
  lose spells name the Marks of Honor a battle's end gives: the Module reads the item and count
  from each spell's create-item effect instead of casting it. `player_loot_id` preserves the patch's
  player corpse loot template for Alterac Valley. Existing rows default to zero until the next
  `battlegrounds` import.
- `game_battleground_loot` holds the expanded reference drops selected by `player_loot_id`.
  Removing an enemy insignia turns the body into bones and rolls these drops and the victim's
  level-based money once. Later openers share what remains.
- `game_battlemaster`: the battleground type a creature entry is a battlemaster of.
- `game_battleground_spawn`: one authored spawn that a Battleground Event shows and hides. `spawn`
  is the instance-zero identity the `creatures` or `gameobjects` family gave the spawn, and
  `is_gameobject` says which family. Event 253 holds the ghost gates and 254 the doors on every
  map, and 255 marks a buff, which no Battleground Event shows or hides; the other numbers belong
  to the map's rules. A buff's spell and reach come from its `game_gameobject_trap` row.
- `game_battleground_entrance`: an AreaTrigger outside a battleground that offers its queue.
  `team` is faction 469 or 67, and the exit pose is where a Character that queued there returns.
- `game_battleground_text`: the `broadcast_text` lines the rules send, by their source ids.

The other tables are runtime state and belong to the Shard:

- `game_battleground_entry_point` records the exit coordinates of the last portal a Character
  entered. Joining a queue replaces them with the queue's return coordinates. A portal join
  checks this point within 50 yards plus the Character's bounding radius. The point survives
  logout while a queue place remains.
- `game_battleground_queue_group` is one Battleground Queue entry, a Character alone or the
  members of one Group. A queue is the entries of one `kind` and `bracket`, served in `id` order.
  `invited_instance` is 0 while the entry waits. An invited entry holds its places in that
  battleground until `invite_expires_micros`; nothing stores a count of invited Characters.
- `game_battleground_queue_player` is a Character's place in one queue, with the pose it returns
  to. A Character holds at most one row per `kind` and three in all, one per `queue_slot`.
  `offline_since_micros` is nonzero while the Character holds no World Session.
  On remote acceptance, `admitted_from`, `admitted_connection` and `admitted_until_micros` bind
  the seat to the source World Session through the World Port deadline.
- `game_battleground_wait` keeps the last ten waits of one side of one queue. `key` is
  `kind << 16 | bracket << 8 | side`.
- `game_battleground` is a battleground in play, keyed by its Instance. `status` moves from
  `WAIT_JOIN` through `IN_PROGRESS` to `WAIT_LEAVE` and never back. `prepared_micros` is 0 until
  the first Character stands inside. `client_instance` is the number the client lists, the lowest
  one free for the type and bracket.
- `game_battleground_player` is a Character an invitation admitted, with its scoreboard row. A
  Character has at most one row. `entered` is false until its client has loaded the map; only
  entered rows count as members of the side's Battleground Raid. `raid_id` names that temporary
  `game_group` and `raid_slot` records subgroup and assistant status. A row and a
  `game_battleground_queue_player` row never share a `queue_slot` for one Character.
- `game_battleground_opening` names the GameObject of a banner cast or the corpse GUID of
  an insignia cast, keyed by the caster, until the `game_pending_cast` row `scheduled_id`
  completes. A cancelled cast leaves its row until the caster's next opening or the battleground
  goes.
- `game_battleground_score` is one scoreboard row as it stood at the end, which MSG_PVP_LOG_DATA
  shows from then on. The rows go with their battleground.
- `game_battleground_object` names the Instance copy of each `game_battleground_spawn` row, and
  each GameObject the rules make themselves: Arathi Basin's fifteen buffs, bound as event 255 with
  their node as `variant`. `by_event` and `by_copy` serve the lookups by event and by GameObject.
- `game_warsong_flag` is one flag of a Warsong Gulch battleground, keyed by
  `instance_id * 2 + side`. Exactly one of these holds: the flag stands at its base, `carrier`
  names a Character, `dropped` names its GameObject on the ground, or `due_micros` says when a
  captured flag respawns. The dropped GameObject's identity is `1 << 43 | key` in the GameObject
  low field, a band nothing else allocates.
- `game_arathi_basin` is one Arathi Basin battleground's progress toward its next resource tick,
  bonus honor and reputation for each side. `game_battleground.alliance_score` and `horde_score`
  hold the resources.
- `game_arathi_node` is one node of an Arathi Basin battleground, keyed by `instance_id * 8 + node`.
  `state` is the node's Battleground Event variant: 0 neutral, 1 and 2 contested by the Alliance
  and the Horde, 3 and 4 occupied by them. `previous` is the state before; `capture_due_micros` is
  when a contested node becomes its side's. A buff's identity is `1 << 42 | instance_id * 16 + slot`
  in the GameObject low field, a band nothing else allocates.

`game_battleground_entry_point`, `game_battleground_queue_player`, `game_battleground_player`,
`game_battleground_opening` and `game_battleground_score` are Character-owned. Deleting a Character
clears its entry point and removes it from its queues, its battleground and the final scoreboard.
These rows stay on their Shard. The match host preserves queue places around both Transfer
sweeps, including the invitation consumed by an arriving Character. The Realm's deletion report
removes a deleted Character's remaining places on a remote host. See
[Battlegrounds](instance-lifecycle.md#battlegrounds).

### Global cooldowns (`module/src/spell/tables.rs`)

`game_spell.gcd_ms` and `gcd_category` are the source `StartRecoveryTime` and
`StartRecoveryCategory`. A caster has one global cooldown per category, as vmangos `AddGCD` keeps
one. A cast starts one in its spell's category when `gcd_ms` is non-zero, and the Gate refuses a
cast only while its own category's cooldown runs. Most spells with a global cooldown are in
category 133 and most spells without one in category 0, so the latter can be cast during a
category 133 cooldown. Cancelling a timed cast clears only its category.

`game_global_cooldown` holds one row per caster and category, keyed by `by_caster_category`. It is
public and transient: a row lingers after `ready_at` and is overwritten by the next cooldown in its
category. Packages claim `gcd_category`; a Package Delta without it gives a new spell category 0.

`queued_melee_spell` identifies a preparing NPC or pet strike. For a timed cast, `pending_cast_id`
records its local scheduled ID instead. Cancellation can release only the matching preparation's
cooldown. Replacing a deadline replaces both markers. Consuming a strike clears its marker and
keeps the cooldown. Existing rows keep their deadlines and default missing markers to zero.
Character transfers retain the four original fields and restore both markers as zero.

### Aura interrupt bits

`game_spell.aura_interrupt` keeps the vmangos `AuraInterruptFlags` the Module acts on, renumbered.
A spell's Auras end on a unit when the event of one of its bits happens to that unit. An Aura
applied in the same Durable Request survives.

| Bit | vmangos flag | The Aura ends when |
|---|---|---|
| 0 | `DAMAGE_CANCELS` 0x2 | the unit takes damage |
| 1 | `MOVING_CANCELS` 0x8 | the unit moves |
| 2 | `SHAPESHIFTING_CANCELS` 0x8000 | the unit enters a Form |
| 3 | `MOUNT_CANCELS` 0x20000 | an `A_MOUNTED` Aura lands on the unit, or the Character takes off on a taxi |
| 4 | `LEAVE_WORLD_CANCELS` 0x80000 | the unit leaves its map or Instance, or the world |
| 5 | `STEALTH_INVIS_CANCELS` 0x100000 | a stealth, invisibility or Feign Death Aura lands on the unit |
| 6 | `INVULNERABILITY_BUFF_CANCELS` 0x200000 | a helpful school immunity Aura lands on a Character, or an unattackable Aura on any unit |
| 7 | `INTERACTING_CANCELS` 0x400 | the Character uses an NPC |
| 8 | `ACTION_CANCELS` 0x4 | the unit begins a cast that is not triggered, of another spell; a stealth-safe spell spares Auras of dispel type stealth, and one with `SPELL_ATTR_EX2_ALLOW_WHILE_INVISIBLE` those of dispel type invisibility |
| 9 | `HOSTILE_ACTION_RECEIVED_CANCELS` 0x1 | a unit not friendly to it launches a travelling spell at it, hit or miss, or lands a spell on it that deals damage |
| 10 | `ATTACKING_CANCELS` 0x1000 | the unit completes a cast that is not triggered, of another spell whose first effect aims at enemies (`CAST_FLAG_AIMS_AT_ENEMIES`), with the stealth and invisibility exceptions of bit 8 |
| 11 | `ACTION_CANCELS_LATE` 0x10000 | the unit completes a cast that is not triggered, of another spell, with the same exceptions |
| 12 | `ANIM_CANCELS` 0x20 | the Character makes an allowed stand state request, even for its current posture |
| 13 | `STANDING_CANCELS` 0x40000 | the Character stands up by request or after damage |
| 14 | `LOOTING_CANCELS` 0x800 | the Character directly uses an interactive GameObject |
| 15 | `ITEM_USE_CANCELS` 0x2000 | the Character uses an item, before each on-use slot's cast, whether or not the cast succeeds; a spell with `SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED` spares stealth Auras |

An allowed stand state request also ends a channel whose `channel_interrupt_flags` holds 0x20.
Reimport `spell` with `--dbc` to populate bits 12 through 15 on existing Shards. Older rows keep their
previous flags.

Using an NPC also ends a channel whose `channel_interrupt_flags` holds 0x400. It happens on the
requests whose vmangos handler does it: gossip hello and option, quest giver hello, vendor list,
repair, trainer list and buy, innkeeper bind, spirit healer, tabard designer, battlemaster hello and
the Stable Master's. Buying, selling, the bank, the auction house and the taxi map do neither.

The Warsong Gulch flag spells carry bits 3 to 6, so a carrier that mounts, stealths, turns
invisible, feigns death, gains Divine Shield or Ice Block, or leaves the map loses the flag Aura, and
the flag drops because its Aura left.

A unit that holds a bit 6 Aura is immune to a spell that grants a school immunity and whose first
effect aims at an ally, so Blessing of Protection on a carrier is refused, the carrier's own cast
included. Divine Intervention carries `SPELL_ATTR_NO_IMMUNITIES` and lands.

A taxi take-off also ends stealth and Feign Death, whatever their bits.

### Interrupt flags

`game_spell.interrupt_flags`, `channel_interrupt_flags` and `prevention_type` are the source
`InterruptFlags`, `ChannelInterruptFlags` and `PreventionType`, kept verbatim. The Module reads these
bits, as vmangos `Unit::DealDamage` and `Spell::EffectInterruptCast` do:

- A direct hit on a Character cancels its cast in progress when `interrupt_flags` holds 0x10, and
  otherwise pushes it back when it holds 0x02: by 1000 ms, then 200 ms less for each later hit,
  down to 200 ms, but never to more time left than the cast's full cast time. A creature's cast is
  never pushed back.
- A hit that a shield absorbs whole cancels a Character's cast or channel whose `interrupt_flags`
  holds 0x10, and pushes back or shortens nothing.
- Falling, drowning and fatigue damage push back or cancel a cast and cancel a channel as a direct
  hit does, but never shorten a channel.
- A direct hit on a Character from another unit shortens its channel when `channel_interrupt_flags`
  holds 0x4000: by 1000 ms, then 200 ms less for each later hit, down to 200 ms. The channel's
  Auras and Ground Areas end that much sooner, each Aura's next tick moves so the last one falls on
  the new end, and the channel ends when no time remains. Without 0x4000, a hit on any unit cancels its
  channel when the flags hold 0x02.
- An interrupt effect stops only a spell whose `prevention_type` is 1 (silence): a cast whose
  `interrupt_flags` holds 0x02, or a channel whose `channel_interrupt_flags` holds 0x04.

Periodic damage, including the tick of a Ground Area's Aura, neither pushes back nor shortens
anything.

The defaults, 2, 4 and 1, keep the behaviour from before the columns existed: damage pushes back a
cast and leaves a channel running, and an interrupt effect stops every cast and channel. A row
written before the reimport, a test fixture and a Package Delta that omit the fields keep that
behaviour, so none becomes uninterruptible. Packages claim all three columns.

A cast's resist chance against a pushback or a channel delay is its `SPELLMOD_NOT_LOSE_CASTING_TIME`
modifiers plus the amounts of its `SPELL_AURA_RESIST_PUSHBACK` Auras, such as Concentration Aura.
`game_pending_cast.cast_time_ms` holds the full cast time that caps a pushback.

`game_triggered_channel` records the spell ID for a caster whose channel was triggered, including
a Summoning Ritual helper's visual. A channel-only cancel leaves that spell alone. This private
table starts empty. Every channel launch replaces or clears the caster's marker, so a marker
left after expiry cannot protect a later direct cast of the same spell.

`game_channel_delay` holds one private row per caster: the channel's spell, its end after the last
delay, and the number of delays. Breaking or ending the channel deletes the row. A row left by a
channel that ran out is harmless: a channel that no longer ends at that time starts again from no
delays, and the next delay overwrites the row.

`game_creature_script_follow` holds one private row per creature that script command 20 told to
follow a unit: the target, the offset from both model edges and the angle from the target's facing.
It starts empty. Another idle, random or waypoint motion, a return home, the end of combat, the
creature's death or despawn and the target leaving the map delete the row.

`game_generic_launch` holds one private row per caster whose last non-triggered, non-channelled
cast is still travelling: its spell and the `game_pending_spell_impact` rows it scheduled. It stands
for the vmangos generic cast slot in `SPELL_STATE_DELAYED`, which only script command 5 with
`withDelayed` can cancel. The next generic cast, a landed last impact or leaving the world clears it.

### Area target cap

`game_spell.max_affected_targets` is the source `MaxAffectedTargets`, kept verbatim. An instant
area effect of a spell with a nonzero value reaches at most that many units. The cast's target is
always kept and the rest are picked at random, as vmangos `Spell::SetTargetMap` does. Every
effect, capped or not, selects its units once, when the cast lands and before any effect runs, as
vmangos `FillTargetMap` fills a cast's target map once; it later reaches only those units, so a
picked unit that dies is not replaced and a unit that walks in is not added. One draw per cast
ranks the units, so effects that select the same units keep the same ones. A chain
effect stops at its jump count instead. A Ground Area has no cap, as vmangos
`DynamicObject::Update` has none.

The effect targets that select units in an area:

- `T_AREA_ENEMY` (4): units the caster may attack, by vmangos `IsValidAttackTarget`.
- `T_AREA_ALLY` (5, targets 29 and 31): units friendly to the caster, as vmangos
  `SPELL_TARGETS_FRIENDLY`, with the caster's owner and the owner's other units.
- `T_CHAIN_ENEMY` (6, target 6 with a jump count above 1): the cast's target, then each time the
  nearest unit the caster may attack within 10 yd. A jump count of 0 or 1 hits the target alone. A
  queued strike such as Cleave keeps `T_TARGET_ENEMY` and its chain count, and its swing strikes
  the victim and the chain units.
- `T_PARTY_AREA` (9) and `T_RAID_AREA` (10): the caster's subgroup or whole raid and their pets,
  measured from the caster, as vmangos `FillRaidOrPartyTargets`. The members come from the
  Character that controls the caster; without one, from the caster's owner, or the caster itself
  when it has no owner. Without a Group, that one unit and its pet. A party area includes the
  caster and a raid area does not.
- `T_AREA_NOT_HOSTILE` (11, target 30 and helpful targets 7 and 8): every unit not hostile to the
  caster.
- `T_TARGET_SUBGROUP` (12, target 37): the selected Character's Subgroup and their pets, measured
  from that Character, with the party area's level and hostility gates. A selected pet stands for
  its owner, and a pet caster uses its own owner. Without a Group, that Character and its pet.
- `T_CHAIN_ALLY` (13, target 45): the selected unit, then each time the injured friendly unit
  within 10 yd of the last one and in its line of sight that vmangos `ChainHealingOrder` ranks
  first: a member of the last unit's Group before any other unit, the most injured first. The jumps
  come from units near the caster, within the radius plus 10 yd per jump. A jump count of 0 or 1
  hits the selected unit alone, as Healing Wave does.
- `T_TARGET_GROUP_CLASS` (14, target 61): the members of the selected Character's whole Group that
  share its class, measured from that Character, that the caster is not hostile to. Without a
  Group, the selected unit alone.
- `T_CONE_ENEMY` (18, targets 24 and 54): units the caster may attack within the radius of the
  caster and inside the cone its `game_spell_cone` row draws around its facing.
- `T_AREA_ENEMY_AT_CASTER` (19, target 36): units the caster may attack within the radius of the
  caster, whatever unit the cast names.

Targets 4, 5, 11, 18 and 19 skip a unit the caster has no line of sight to, unless the spell has
`SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT`: one ray for each unit that passes the other checks. The
attack rule of targets 4, 6, 18 and 19 skips a Character in godmode, where vmangos skips a game
master.

For these three targets the radius is the effect's radius, or the spell's maximum range when the
effect has none, as vmangos `SetTargetMap`. Chain Heal has no radius, so its jumps come from units
within 40 + 10 yd per jump of the caster. A Subgroup spell cast by a creature that no unit owns
reaches nobody.

An area wider than 100 grid cells (a radius above about 225 yd, up to 50,000 yd in the source
data) reads its partition through the `(map_id, instance_id)` prefix of `by_cell` instead of one
lookup per cell.

The default, 0, means no cap. A row written before the reimport, a test fixture and a Package Delta
that omit the field reach every unit the area selects, as vmangos does for a spell without the
field. Packages claim the column.

### Spell modifiers

A spell modifier is an `A_SPELLMOD_FLAT` or `A_SPELLMOD_PCT` Aura row. `eff_p0` is the vmangos
`SpellModOp`. The importer splits the 64-bit family mask between the low word in `p1` and
`modifier_mask_high`. An Aura freezes these as `eff_p1` (read as unsigned) and `modifier_mask_high`.
The row changes a spell of the same family that shares a bit of that mask, unless the spell has
`SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS`. Client modifier updates use bit indices 0 through 63.

Equipment keeps modifier operations below vmangos `MAX_SPELLMOD` (29). A zero mask matches
no spell. Operations 13, 25 and 26 have no named consumer in the pinned source. Threat uses
operation 2 before the unit threat multiplier. Operation 15 changes only the extra critical
damage. Operation 19 changes the periodic interval, and operation 23 changes casting and attack
haste. After each successful chain hit, operation 20 scales the next jump factor. The Module
uses the build 5875 chain factors, with a default of one for other spells.

A crit chance modifier (`SPELLMOD_CRITICAL_CHANCE`) changes the crit chance of a spell damage, heal
or weapon roll in percent, as the last step of vmangos `Unit::GetSpellCritChance`: the chance plus
the flat modifiers, scaled by the percent modifiers, and never below 0. A weapon roll applies it to
the crit band after the weapon skill bonus and truncates the result to basis points. A Spell that
cannot crit, or that has no damage class and is no potion, reads no crit chance modifier.

The base value decides whether a modifier changes it, as vmangos `Player::ApplySpellMod` and
`SpellEntry::GetCastTime` do:

- A percent modifier does not change a zero base.
- No cast-time modifier changes a zero cast time.
- A cast-time modifier of −100% or less does not change a cast time of 10 seconds or more.
  Otherwise it makes the cast instant, whatever the other cast-time modifiers are.

A spell modifier Aura Holder with charges is spent by casts, not by the proc pass. vmangos
`Aura::HandleAddModifier` gives no charges to the modifier of a spell with more than one stack. A
cast uses each charged row that changes one of its values, and a row of any other op whose family
mask covers it. When the cast resolves, after its effects, each Holder it used loses one charge,
and its last charge removes it. A refused or interrupted cast spends nothing. A queued strike
spends its charges when its swing pays. The cast uses these rows:

- A cost row, only when the cast pays a power cost. It reads the cost after the school flat
  amount of [school power cost Auras](#school-power-cost-auras).
- A cast-time row, only when it was on the caster when the cast began.
  `game_pending_cast.began_at_micros` holds that time for a timed cast.
- No flat cast-time row when a −100% cast-time modifier made the cast instant. In 1.11, Nature's
  Grace stopped being spent by a cast that Nature's Swiftness made instant.
- A crit chance row, only when the Spell's crit roll reads it. A Spell whose effects deal or heal
  nothing keeps it for the next Spell that can crit.

### Spell base cost

Before school and spell modifiers, add `cost_per_level * (rank / 5 - base_level)` to
`game_spell.cost`. A Character uses the effective skill of the first SkillLineAbility by ID
or zero without a matching skill. Other units use their level as rank. A nonzero `max_level`
caps the quotient. Keep the difference signed through the modifiers.

Add `cost_percentage` percent of class-level base mana or health before Intellect or Stamina,
truncating fractional points. Other power types use the named pool maximum. Creatures and
Characters missing class-level stats use pool maxima for mana and health too. The drain-all
flag bypasses these calculations.

### School power cost Auras

`A_MOD_POWER_COST_FLAT` (0xD8, aura 73) and `A_MOD_POWER_COST_PCT` (0xD9, aura 72) change what a
spell costs its caster in any power type. `eff_p0` is the source school mask. A spell reads only
the rows whose mask holds the first school of its own mask, as vmangos `GetFirstSchoolInMask`, so
a fire and frost spell uses its fire rows. vmangos `Spell::CalculatePowerCost` sets the order: the
summed flat amounts add to the base cost, the cost spell modifiers apply to that signed sum, and
the summed percent amounts then scale it in single precision, truncated and never below 0. A flat
amount that takes the base below 0 leaves the spell free unless the spell modifiers add more than
that deficit: a cost of 100 under Insight's -500 and a +500 modifier costs 100. A percent cost
modifier skips a base of 0, and its charge stays.

A charged row, as on Insight, is spent by the proc pass, not by the cost: vmangos
`HandleModPowerCostSchoolAuraProc` counts a spell with nonzero `cost` or `cost_percentage` whose mask meets the
row's mask. Equipment does not apply these kinds; no Item at patch 10 has an equip spell with them.

The Character's own CREATE and an Aura change send `UNIT_FIELD_POWER_COST_MODIFIER` (fields 173 to
179, the flat total by school) and `UNIT_FIELD_POWER_COST_MULTIPLIER` (fields 180 to 186, the
percent total by school divided by 100). The client multiplies a cost by 1 plus the multiplier, so
both default to 0 and a CREATE carries only the nonzero fields.

### Periodic ticks

A periodic damage, heal, energize, trigger or self-trigger Aura ticks on the first 100 ms map update
at or after its due time, as vmangos `Aura::Update` does on its map update (`MapUpdateInterval`
100). The next tick keeps the due time's cadence, not the update's. `game_periodic_tick_schedule`
holds at most one row, on the map update of the earliest tick owed (a tick due no later than its
Aura's end, outside a Ground Area): an Aura write that sets a sooner `next_tick_micros` brings it
forward, and each firing deals every tick due, then arms the next. The wake fires at most 10 times a
second however many Auras tick. A firing reads `game_aura.by_next_tick` from the earliest due time
it holds to now, then on to the next owed tick. Once no owed tick is left, it fires at most once
more and is gone. The tick due at an Aura's end lands on that end's map update, so a dispel,
refresh, death, Transfer or new cast after it cannot lose the tick. The table holds no Character's
rows.

The Aura pass, `game_aura_schedule` once a second, sheds expired Auras, runs
channel range checks and charm heartbeats, and deals any periodic tick still overdue, as after the
publish that adds the wake. A Ground Area's Auras tick in the Ground Area pass.

### Sleeping Auras

Once a second the Aura pass compares the cell of each creature that has a ticking Aura of its own
with the awake cells: those that the creature tick runs, and those that a Character sees through a
remote camera (`module/src/spell/sleep.rs`). An active object in a sleeping cell runs on, but its
pulses are held, because nobody sees them.

This pass and the area Aura pass take the cells that the last firing of the creature tick found, at
most 125 ms ago at its usual pace. They read the rows instead when no such firing ran in the last
500 ms, after a reload or a write from outside the Module, and while an Instance has a creature tick
of its own.

- **Held:** in a sleeping cell, `game_aura.next_tick_micros` becomes the negative of the due
  time. No timer reads it, and the Aura still ends on time.
- **Resumed:** in an awake cell the tick returns on its old beat, up to one second after the creature
  tick found the cell awake. Missed ticks are not dealt.
- **What is held:** an Aura that a creature without a Character owner cast on itself, if the spell it
  casts at each tick has only effects that strike enemies, or if its ticks do nothing, as on a
  channel at itself. A pulse that changes the creature itself, such as Phasing Stealth, goes on.
- **Area Auras:** if their pass has stopped, each firing of the creature tick starts it again when a
  source's caster, or a unit that holds a copy, is awake. So a caster that wakes spreads its Aura at
  most 225 ms later.

An older Module leaves a held tick alone. After a publish back to one without a Host restart, such a
creature does not pulse until it respawns. A timed Aura that casts a spell at each tick, and was held,
does not end before the respawn or the restart either.

### Channel per-second cost

Each payment adds `cost_per_second_per_level` times the caster’s current level to
`game_spell.cost_per_second` (Spell.dbc manaPerSecond), paid in the spell's
`power_type`. vmangos `SpellAuraHolder::Update` charges it once a second for each unit that holds
the spell's Auras. Health pays while it exceeds the cost and power while it covers it; otherwise the
channel ends, its Auras go and the caster gets `SPELL_FAILED_FIZZLE`.

A channel whose periodic effect ticks every 1,000 ms pays at that tick, once for each holder whose
Aura is a second old or more. Every 1.12 spell with the cost, each Health Funnel rank and
Reconstruct, ticks so, and pays on the map update after each whole second of the channel, as vmangos
does. Any other channel pays at each Aura pass that finds one of its Auras without a periodic effect
due, as a channel range check is: once a second, so its first charge lands 1 to 2 seconds after the
Aura, and a skipped pass loses its charge, as vmangos resets its timer to one second instead of
carrying the late time. A channel whose Auras all tick at another period pays nothing; no 1.12
spell is one. A dead holder pays nothing.

A spell with `SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS` (0x800), such as every Health Funnel rank,
pays once a charge while its Aura stays on its channel target, the caster for a self channel. This
is a Deliberate Deviation (`channel_target_pays_the_per_second_cost` in
`conformance/features/spells/cast_and_interrupt.toml`): vmangos pays for a holder only when that
unit targets the caster, which leaves Health Funnel unpaid when the Warlock targets the pet.

Only channels pay. vmangos charges every holder with a finite duration. The 1.12 spells outside a
channel with the cost either last forever, which vmangos never charges, or are the unused test spells
zzOLDEarthquake (424) and zzOLDEarthquake II (963), whose ground area Auras vmangos would charge.
Spell.dbc manaPerSecondPerLevel is 0 for every 1.12 spell, so it is not imported.

### Spell travel

`game_spell.speed_yps` is the source `speed` (Spell.dbc Speed) in yards per second, kept verbatim.
A spell with a speed reaches each target other than its caster after
`floor(max(distance, 5) / speed * 1000)` ms, as vmangos `Spell::AddUnitTarget` does. The distance is
3D, from caster to target at launch. These paths travel:

- Each unit the spell reaches after a flight gets one `game_pending_spell_impact` row. Its
  `E_DAMAGE` effects roll their damage and crit at launch, as vmangos `HandleDelayedSpellLaunch`
  does, and the row carries the damage; the cast's GO carries none. They also roll their resist
  and block at launch, which vmangos rolls at impact. This Deliberate Deviation keeps Roll
  Conformance stable.
  Every other effect except a Weapon Strike, Judgement or finisher strike also waits for the
  impact: `effect_mask` sets bit `1 << effect_index` for each, and `effect_N_points` holds the
  points it drew at launch. An effect with an index above 2 lands in the cast.
- An Auto Shot or wand Shoot reads the speed of its auto-repeat Spell row (Auto Shot 75 at 40, Shoot
  5019 at 20), and a cast ranged Weapon Strike reads its own (Throw 20, Multi-Shot 30, Aimed Shot
  40). Both land their damage through `game_ranged_impact_schedule`. A cast ranged Weapon Strike's
  other effects, such as a stun, land through `game_pending_spell_impact` at the same moment.

The default, 0, means no travel: the spell lands in its cast, as most melee abilities such as
Bloodthirst and Execute do, and a shot lands in the next scheduler batch. A row written before the
reimport, a test fixture and a Package Delta that omit the field do not travel. Packages claim the
column.

An impact lands as vmangos `CheckAtDelay` and `DoAllEffectOnTarget` land a delayed spell:

- A unit that is gone, or on another map or Instance than its caster, takes nothing.
- A dead unit takes every effect except its Auras, healing and damage, as vmangos refuses those on
  a dead unit. A target that dies in flight gets no Aura, and a travelling Resurrect still lands.
- A creature returning home, and a unit a harmful spell may no longer harm, evade: the caster gets
  `SMSG_SPELLLOGMISS` with `SPELL_MISS_EVADE` and nothing lands. vmangos sends that log for the
  unit it may no longer harm; for a creature returning home it sends the damage log and deals no
  damage.
- A unit that became immune to the whole spell in flight takes no effect. An impact that carries
  damage logs it as absorbed, all but the block. Only a harmful spell can draw the unit into
  combat. An effect whose mechanic it became immune to is dropped.
- For whole immunity and landed non-damaging fear, `can_trigger` and `secondary_target` preserve
  proc eligibility and target order from launch. Both default to false for older flights.
  Eligible casts raise one event per unit, with caster and target suppression applied separately.
- Otherwise the effects apply first, then the damage, as vmangos `DoSpellHitOnUnit` runs before the
  damage. The unit's creature AI then sees the hit, and the healing the effects did is logged as for
  every other unit a cast reaches.

The spell's table threat, PvP flag, weapon-roll reacts and Follow-up Casts happen at launch.

### Combo finishers (`module/src/combo.rs`)

A finisher is a Rogue or Druid spell whose `Spell.dbc` AttributesEx carries 0x0010_0000 or
0x0040_0000. The importer marks its `game_spell.cast_flags` with `CAST_FLAG_COMBO_FINISHER`.
A Character cannot cast one without combo points, on the target for an enemy-targeted finisher and
anywhere for Slice and Dice. A cast spends the points unless it misses its target.

`game_spell_effect.points_per_combo` is the DBC `EffectPointsPerComboPoint`. Each effect adds it
once per point the caster holds on the effect's target. `game_spell.max_duration_ms` is the DBC
maximum duration. A finisher's aura grows from `duration_ms` toward it by a fifth per point.
Physical finisher damage imports as `E_FINISHER_DAMAGE`. Eviscerate, Ferocious Bite, Rupture and Rip also add the 1.12
attack-power share that vmangos gives them. The Package API does not claim either new column.

### Melee attacks (`module/src/combat/engage.rs`, `module/src/combat/swing.rs`)

`tick_melee` resolves only a `game_melee_attack` row whose Swing Check, `swing_check_ms`, has
passed. After each pass it stamps the earliest time a hand is due, from the weapon delays and
haste at that moment, and at most 5 s ahead; a held Extra Attack or a due hand that could not
swing keeps the row due, so it retries on every tick. A check more than 5 s ahead can only have
been stamped before the Realm Clock stepped back, so it is due at once. A check that a step back
leaves less than 5 s ahead still waits for the clock, so such an attack can swing up to 5 s later
than before, when an attack whose last swing lay ahead of the new clock swung on the next tick.

A hand waits the interval it began with. When a hand swings, `swing_interval_ms` or
`offhand_swing_interval_ms` records its hasted interval at that moment, after the swing's procs,
so a haste, slow or Form change waits for the next swing, as a vmangos attack timer keeps the
length it was reset to (`ApplyAttackTimePercentMod` and `SetAttackTime` with `resetAttTime` false
for a Form). A restart stores the interval it begins in `game_swing_clock`, and a kept stamp keeps
its row's interval there; a 0 interval, as on a row from before the column, waits the current
one. Melee haste is `SPEED_SWING`, ranged haste `SPEED_RANGED_SWING`, ammo haste
`SPEED_AMMO_SWING` (only while the ranged weapon takes ammo) and an Aura of both
`SPEED_EVERY_SWING`, as vmangos aura 138, 140, 141 and 9 split them. A friendly or unharmable victim ends the attack at that check, as vmangos
`UpdateMeleeAttackingState` tests the victim only when an attack is ready.

A Disarm that lands on a Character outside a natural Form restarts its main hand, as vmangos
`SetAttackTime(BASE_ATTACK, BASE_ATTACK_TIME)` does. When the last Disarm ends, each hand that
holds a weapon restarts, Auto Shot included, as `Player::SetRegularAttackTime` does.

Writers keep the check honest. `MeleeAttack::insert` sets it to 0, and so does a change of target,
of a swing clock or between melee and Auto Shot through `MeleeAttack::update`. A weapon change,
including a weapon that breaks, a granted Extra Attack and a Character with an Auto Shot who
starts moving also bring it forward to the next tick, so a wand stops on the next tick as before.
A row written past these helpers keeps its stored check.

A Character's hand, Auto Shot included, may swing once its interval has passed since the later of
the row's stamp and its Swing Clock in the private `game_swing_clock`
(`module/src/combat/swing_clock.rs`). The row's melee stamps stay 0 until its attack first swings,
because retaliation and combat entry read two 0 stamps as an attack that has not fired.
`MeleeAttack::update` and `MeleeAttack::delete` keep the old stamps in `game_swing_clock` when a
Character's attack ends or changes target, or switches between melee and Auto Shot. A new attack
or target restarts the off hand there, and a usable weapon change in combat restarts its hand
there. An Auto Shot start stamps the row so that the first shot waits out the running or kept
ranged interval, and at least the 500 ms wind-up. The clock stores Realm Clock ms, so it does not
wrap; a stamp ahead of the clock predates a clock step back, is due, and is cleared at the next
write. A request at an attacker's current melee victim leaves the row as it is. The clock row stays
when the Character leaves the world: a logout or a dropped connection can come back inside a slow
weapon's interval, and an older stamp is simply due. Creatures and pets have no clock row: a pet acts on an Attack or
Follow order only on a 4 s sense tick, which is longer than a pet's swing.

### Creature spell lists

A Spell List is a vmangos `creature_spells` row. The public `game_creature_spell_list`
(`module/src/creatures/spawn.rs`) links a creature template to its list, and the public
`game_creature_spell_list_slot` holds one row per slot, keyed `list_id * 8 + slot - 1`, with the
slot's probability, target type and two parameters, cast flags, first and repeat delay ranges in
milliseconds, script id and SpellRange.dbc index. Reimport `casts` to populate `range_index` on
older slots. `lyracore_shared::creature_spell_list` names the flags and reads the
target. The `casts` import, Package Deltas and the Operator Content API write both tables. The private `game_creature_spell_list_state` (`module/src/creatures/spell_list.rs`)
holds a creature's active list, when its next pass is due, when each slot
may cast next, whether its main ranged spell holds it, and the cast-time spell it last started
with the time that cast ends.

EventAI or a Relay can set this row before or during combat. Command 55 chooses a list for
the source creature and resets its slot delays, even when it chooses the same list. A zero
list id disables the list. The current cast continues. Combat stop drops the row, restoring
the template default for the next Engagement.

A creature that no Character owns casts from its active list while it has a victim, unless
its entry has an authored Flat Cast: any `game_creature_cast` or `game_creature_spell` row. A
creature with such a row casts from those rows and holds at their range as it did before Spell
Lists, and runs no list. The `casts` Import Family writes neither Flat Cast table, so a row there
comes from the Operator Content API or a Package, and removing it returns the creature to its
list. A list creature's EventAI rules still run, as vmangos `CreatureEventAI::UpdateAI` runs both.
A Character's pet runs no list, as vmangos `PetAI` does not.

The pass (`module/src/creatures/cycle/spell_list.rs`) follows vmangos
`CreatureAI::UpdateSpellsList` and `DoSpellsListCasts`:

- Aggro and list replacement schedule an immediate pass. Each catalogue caster owns one
  `game_creature_spell_list_wake` row for the next 1,200 ms deadline. Movement ticks also
  check for overdue passes and distancing arrivals. Both paths read the same next deadline,
  so a movement tick and a scheduled wake cannot spend it twice. The slot timers, global
  cooldown, school lockout and cast end use the due time. A creature a whole interval
  behind runs its pass at the present time. Combat stop cancels the wake.
- The first pass rolls each slot's first delay. vmangos gives that pass a full interval of elapsed
  time, so a slot is ready 1,200 ms before its rolled delay and casts at the first pass from then.
  After a cast, or a failed chance roll, the slot is ready again after its rolled repeat delay.
- A pass takes the ready slots in slot order and starts at most one cast. A slot that neither
  interrupts nor is triggered stays ready while the creature casts or after another slot cast in
  the pass. A list cast that ended between the due time and the firing counts as in progress. A
  triggered slot casts beside another cast and does not end the pass.
- A ready slot takes the steps of vmangos `Creature::TryToCast` and `Spell::prepare` in order. It
  picks its target and passes its cast flags. A slot with `CF_INTERRUPT_PREVIOUS` then ends the
  cast or channel in progress, which also ends the global cooldown of a cast it cuts short, even
  when a later step refuses the slot. It passes every cast Gate of a creature cast start (range,
  power, line of sight, silence and other control, global cooldown, school lockout), rolls its
  probability, then casts. A stored probability of 0 or of 100 and above draws no roll.
- The spell's own cooldown is no Gate for a list cast, at its start or at the end of its cast
  time: vmangos `Spell::CheckCast` reads a cooldown for a player only, and the slot's repeat delay
  paces the spell. The cast still starts the cooldown.
- A slot without `CF_FORCE_CAST` is refused when the target is immune to the school of its
  harmful spell, or when the caster already has a guardian of the entry the spell summons. A
  slot with the flag skips both checks.
- A routing or feared creature leaves its slots and its hold as they are, as vmangos answers
  `SPELL_FAILED_FLEEING`. A slot with no target or a refused check stays ready for the next pass.

Targets follow vmangos `GetTargetByType` with the caster as the provided target: the caster (0),
the victim (1), the threat list by rank, chance or distance with the select flags of
`Creature::MeetsSelectAttackingRequirement` (2 to 7), the owner (8, 9) and friends within the
slot's radius, else the spell's range, else 30 yards: any (16), injured (17, 18), lacking an Aura
(19, 20) or charmed, frozen or unable to react (21). Types 19 to 21 search the creature grid,
which excludes Characters and Pets. Guardians count as Pets in both this search and
`SELECT_FLAG_PET`. Totems and charmed creatures do not become Pets through ownership.

Type 12 reads an Instance script key from the first parameter. Creature creation and explicit
script assignments record GUIDs in `game_instance_script_guid`. A stored GUID survives an
entry change and must still resolve in the caster's Instance. Existing runs without a stored
fixed key can resolve a unique matching entry. Uldaman fills guardian and warder slots in
creation order. Thekal checks living units feigning death in Lor'Khan, Zath, Thekal order.
Yeggeth draws from members of his group that entered combat. The draw stays inside the list
because the reference loop can advance past its end.

Threat targets follow vmangos `SpellEntry::IsTargetInRange`. Ordinary ranges include the minimum
and exclude the maximum, measured after subtracting both combat reaches. Combat range uses
horizontal Melee Reach. A self-only spell reaches through its first effect radius or, when it has
none, through any triggered spell. A GameObject target (13 to 15, 29) is never a unit,
so the slot never casts, as in vmangos. After a successful cast the Module starts the slot's
`creature_spells_scripts` Relay Definition with the caster and chosen target. Sandstalker's
Burrow uses its native handler, which also schedules the follow-up attack.

`CF_MAIN_RANGED_SPELL` gives a caster its movement. When the slot's cast starts, the creature
stops, faces its victim, and neither chases nor swings. When the cast is refused or its roll
fails, the creature chases and swings again until a later pass casts. Commands 42 and 43 can change
either switch independently until the next main ranged attempt. A failed attempt also enables
chasing for a sessile caster. A creature with list timers also stands
and faces its victim while it casts or channels a spell that moving would interrupt (the movement
interrupt flag, or the moving-cancels flag of a channel), as vmangos
`ChaseMovementGenerator::Update` stops for `IsNoMovementSpellCasted`. `CF_TARGET_UNREACHABLE`
casts only while the creature chases a victim outside its Melee Reach that it is rooted away from
or found no path to within the last interval.

The state row ends with the Engagement (`combat::disengage`), so death, evade and despawn clear
it and the next Engagement rolls the first delays again, as vmangos `OnCombatStop` resets the
list. A creature that takes another template in place starts the new template's list with fresh
delays. Every table here belongs to the Shard that simulates the creature, and a pass reads only
that Shard's rows, so a split Realm needs nothing more: each World Shard and Instance Shard
imports the `casts` family as it imports its other world data.

### Creature waypoints

`game_creature_waypoint` keeps each vmangos `creature_movement` point: `wait_ms`, the
`orientation` it turns to while it waits (100 keeps its facing), `wander_yd` and the
`creature_movement_scripts` `script_id` an arrival starts. The importer writes a special path's
intermediate points with `source_point` zero. An authored waypoint keeps its original
`source_point` across instance copies so EventAI trigger 29 sees the source number. A scripted
MovePoint carries `inform_point` on `game_creature_spline` until it lands. Replacing or stopping
the leg discards the callback. `game_creature_patrol` holds the waypoint a patroller
last reached, which is where it returns after combat. While wandering there it also keeps the
expiry time and the number of steps left before the next long rest.
A wait is a hold on `leg_ends_ms`, so a waiting patrol reads nothing.

The private `game_creature_formation` table maps each member's source spawn GUID to the
original leader's source spawn GUID, distance in yards, angle in radians and group options.
The `creatures` import combines options across retained members of each `creature_groups`
group. Only option 0x01 enables formation movement. On death, 0x40 informs the surviving
leader and 0x80 informs the other surviving members on the same map in the same Instance.
The leader has a membership row but never follows itself. Conditions 57 and 58 also read
stationary groups. Condition 58 excludes the caller when checking for other living members.

Reimport `creatures` to load shared aggro (0x02) and shared evade (0x04). The private
`game_creature_group_pursuit` table records only participants in a shared pursuit. A helper
joins when it takes the victim. Damage refreshes the participants' shared deadline while
each creature keeps its own leash position. Removing the attack clears that creature's
membership. This keeps separate pulls and separate Instance copies independent even when
they use the same formation data.

### Pet autocast

The private `game_pet_autocast` row holds a live pet's next deadline in Unix microseconds.
A one-shot `game_pet_cast_wake` calls the same visit as the creature cycle. The cycle still
visits overdue pets in its Instance scope in GUID order, independently of their movement slice.
The visit reads the current state because another cast may have interrupted the pet.

- Building the bar, editing it, interrupting a cast or taking a victim wakes the pet.
- A pending cast sets the next deadline to its completion. If the timer fires first, completion
  revisits the pet after releasing the pending cast. A pushback moves the deadline.
- The pet skips spells on individual, category or global cooldown and sleeps until the earliest
  usable deadline. With no spell enabled or only spells requiring a missing victim it parks at
  `u64::MAX` without a timer.
- One ready spell is drawn from the pet's caster stream. After an instant cast, a blocked spell
  or a temporary inability to act, the pet retries after 50 ms, the target world update period.
- Removing the pet discards its timer and autocast row.

A start, turn or stop schedules a `game_pet_follow_check` within 100 ms. During a straight
run the pet checks again up to 500 ms later, or up to one second later on legs of two seconds
or more. Short legs leave 100 ms before landing when possible. Reports share one check.
The optional `game_transport.deck_mesh` holds the display's Detour
polygons in deck coordinates, read from `goNNNN.mmtile` during dbc or gameobjects import.
With no model tile the pet follows a straight leg on the deck.

The autocast row caches `ally_guids` at build. The first friendly target search at or after
`allies_due_micros` refreshes the list and sets the next deadline ten seconds later. As in
`PetAI::UpdateAllies`, a non-raid party of unchanged size keeps its list. Life and location are
checked at cast time. Old rows with no list refresh on their first friendly target search.

An enemy must be a valid target and the pet's bar must be enabled. Without an attack order,
Passive pets, unflagged pets facing a PvP-flagged enemy and pets on Stay outside melee reach
skip the enemy, as do pets facing control that damage would break. Harmful spells need a victim.
Positive spells try the pet's victim, an attacker of the pet, the owner's victim or an attacker
of the owner, in that order. Only the first available enemy is tried before checking allies.
Fire Shield requires the recipient to have a victim or attacker. The importer marks icon 153
and instakill effects with `CAST_FLAG_PET_COMBAT_BUFF` for Tainted Blood and Sacrifice. Other
buffs wait for a victim when their longer spell or category cooldown exceeds their duration,
except Fire Shield. A flat damage bonus always waits on combat-capable buffs.

Pet orders act at the request (`creatures::pet::apply_pet_command`), as vmangos
`Unit::HandlePetCommand` and `HandlePetAction` do. Follow and the Passive reaction end the pet's
attack and interrupt its cast or channel (`call_off`); Passive also ends an attack order. An
Attack order on a unit the pet may attack gives the pet that victim at once and leaves a cast in
progress. Stay stops an unpossessed pet and saves its point, map and Instance in
`game_pet_command.stay`. Attack and reaction changes leave the point intact. Follow clears it
and starts the pet back to the owner. A pet on Stay returns to the saved point after combat or
displacement on the same map and Instance. Older Stay rows without a point hold in place.

The sense tick still chooses a pet's victim, stands it down, moves it and despawns it. A cast holds
back only the follow leg: a casting pet still takes a victim, stands down, which also interrupts its
cast, and is restaged to an owner on another map or Instance, which interrupts the cast too. Crowd
control holds back everything. The sense tick also gives a pet with no row its due time. The row
goes with the pet's entity (`despawn_creature_entity`, which a pet's death also reaches). It belongs
to the Shard that simulates the pet and is rebuilt with the pet after a Transfer, so nothing crosses
Shards.

### Charm

A charm or a possession (`module/src/spell/charm/`) is derived from Auras, as a Form is. An
`A_CONTROL` Aura of class `M_CHARM` holds the unit; the low byte of its `eff_p1` is the source aura:
6 a charm, 2 a possession, 128 Eyes of the Beast, and 177 a charm for Chains of Kel'Thuzad (28410)
alone. `game_charm` holds one row per held unit, keyed by `charmed_guid`: the charmer, the spell,
that source aura as `kind`, the faction template the unit returns to, and a charmed Character's
heartbeat draw. The row is written when the first such Aura lands and deleted when the last one
ends, when either unit dies or leaves the world, and with a deleted Character. It is not in the
Transfer manifest. A Character holds one charm, so a second one releases the first; a creature holds
any number.

While the row stands, `game_world_entity` of the held unit carries the charm:

- `faction_template` is the charmer's, except under Eyes of the Beast.
- A creature's `owner_guid` names its controller for combat and commands. The charm keeps the
  original owner in `summoner_guid` and restores it and `own_control_flags` on release. A Character
  keeps `owner_guid` 0. PvP, health, Loot Tag and area Aura rules read its charmer from `game_charm`
  whenever that table has rows. A Character's charm on a Character, as the Gnomish Mind Control
  Cap's, changes none of its flags, so no flag can stand in for that read. A creature's charm
  always names its charmer in `owner_guid`, so a creature with no owner reads nothing.
- `unit_flags` has `PLAYER_CONTROLLED` when the charmer is a Character, and lacks it on a Character
  a creature charmed. A Character's Hunter pet or summoned pet has the flag too, but its guid is
  in the Character pet GUID range. Any other creature with that flag and an owner is a
  Character's charm; no row is read to tell.
- `unit_flags` has `POSSESSED` under a possession.

A viewer's CREATE reads `game_charm` for `UNIT_FIELD_CHARM` and `UNIT_FIELD_CHARMEDBY`.
`UNIT_FIELD_SUMMONEDBY` keeps the original summoner, including under Eyes of the Beast.

A Character's charm of a creature has a Pet Bar in `game_charm.bar_buttons` and `bar_spells`,
built from the creature's `game_creature_charm_spell` rows; it goes with the row.
`game_creature_charm_spell` is imported by the `pets` family from `creature_charm_spells`: the
candidates of each of a creature's four charm slots, each with a floating-point percentage, a cooldown
range in seconds and `only_self_cast`, set when each implicit target A of the spell is the caster
or none. Each life keeps the same slot draw.

The pets family also imports the two lists of name parts per entry from `pet_name_generation`
into `game_pet_name_part`. A Warlock demon keeps its generated name and timestamp on its
owner's saved `game_pet_bar` row across dismissals and subsequent summons.

World updates compare a controlled Character’s heartbeat deadline. A charmed Character follows
its controller or chases a victim along a route. Its `bar_spells` holds the usable spell IDs from
its spellbook at landing. A successful cast sets `next_cast_ms` 1.5 seconds ahead.

Possession centres the viewer on the controlled unit until CMSG_FAR_SIGHT resets the view
(`camera_reset`) or the possession ends.

Under a possession the possessor's client moves the unit. `game_native_motion_permit.character_guid`
then names the possessed unit, so the Native Host relays the session's movement under that GUID.
`game_native_client_mover` holds the unit a client last named in CMSG_SET_ACTIVE_MOVER, and only
while that is not its own Character. A session without a permit moves a unit only when that client
mover is the unit the Module gave it, so a packet sent before the client took or gave back the
possessed unit moves nothing. The permit is withdrawn while the possessed unit is rooted, stunned,
polymorphed, feared or confused; a feared or confused one moves on its own and its possessor's
packets move nothing until that ends. See the [charm migration](danger-zones.md#charm-migration).

### `game_item_enchantment` (`module/src/items/properties.rs`)

One row per enchantment effect. `kind` is the Stat Kind: an append-only code for the effect's
contribution, independent of the client encoding. The importer keeps an unmapped effect as kind 0,
which contributes nothing. Amounts are flat points, except crit, hit, dodge, parry and block, which
use basis points, and regeneration, which uses points per five seconds. Spell power keeps a school
mask.

The codes are the constants in `crates/lyracore-shared/src/item_property.rs`. Kind 26, a combat
spell, is a Chance on Hit and no stat: `spell_id` is the spell, and `amount` is its percent chance
when `game_enchant_proc_rate` has no rate; zero means one proc per minute.

Each enchantment effect has key `(u64(enchant_id) << 8) | effect_index`. Indices reserve 64
positions per client enchantment slot, and a referenced spell's three subeffects each reserve eight
positions for expanded stats or schools. The index is `slot * 64 + subeffect * 8 + expansion`, from
0 through 191. Direct effects use subeffect zero and expansion zero. `spell_id` keeps the source
spell reference even when the Stat Kind is unknown.

Enchantment IDs 7745 and 7748 are authored compatibility entries, +3 Strength and +3 Stamina. They
keep existing stored item meanings and are not rows from the build 5875 catalogue. The importer
refuses a client catalogue that collides with either ID. The client receives 7745 as 823 and 7748
as 724, with the same Stat Kind and amount (`lyracore_shared::item_property`); the Module keeps the
stored ID.

### `game_vmap_generation` (`module/src/vmap.rs`)

One row per vmap generation of a map, with `state` staging 0, verified 1, active 2 or discarded 3.
Its chunks, receipts, indoor cells, Navigation Coverage rows and coverage manifest carry its id.
Queries read only the map's active generation. A discarded row means rows of that generation
remain; `remove_discarded_vmap_generation` and `discard_vmap_generation` delete them in bounded
batches, and a call that finds no other row left deletes the generation row
([superseded generations](./operations/vmap-rollout.md#superseded-generations)).

### `game_vmap_generation_chunk` (`module/src/vmap.rs`)

One row holds up to 444 triangles of one cell of a vmap generation. `shard_ordinal` orders the rows of
a cell. The first byte of `blob` is its format and the next four are the triangle count. Values are
little-endian. A class is a tag `u8` (0 WMO, 1 M2, 2 model liquid), a group id `u32` and the MOGP flags
`u32`, and a corner is three `f32`. `lyracore_shared::vmap::decode` reads both formats and gives the
same triangles, in the same order and with the same bits.

- Format 1, full corners: each triangle is a class and its three corners. The importer of 0.1.0 wrote it,
  and `game_go_model` still uses it.
- Format 2, shared corners: a `u32` corner count, the list of corners, each once and in the order of first
  use, then runs of triangles with one class. A run is the class, a `u16` triangle count and one code `u8`
  for each corner. Code 0 takes the next unused corner of the list. Codes 1 to 254 name a used corner,
  counted back from the next unused one. Code 255 is followed by a `u16` index into the list.

### Terrain and navigation (`module/src/geometry_generation.rs`, `module/src/terrain.rs`, `module/src/nav.rs`)

`game_geometry_generation` holds one row per terrain or navigation Geometry Generation of a map:
its `kind` (0 terrain, 1 navigation), `state` (0 staging, 1 active, 2 discarded), the cell count it expects and the count it
holds, the importer's manifest digest and its source identity. Both codes are `u8`, so a new kind
or state adds a code and changes no published type. At most one generation per map and kind is
active. An import's id is the start of its manifest digest, so the importer derives the same id
from the same rows. `game_terrain_cell` holds the cells, keyed by the btree
`(generation_id, key)` with `key` = `cell_key(map, cell_x, cell_y)`: 145 MCVT heights, the MCLQ
liquid level, the area id and separate deep-water and magma tile masks. `game_navigation_cell` holds navigation
cells under the same key: the lowest height, the walkability bits (`WALK_BYTES`) and the
obstruction grid, empty when nothing obstructs the cell. The optional `polygons` bytes are absent on
maps without a Detour mesh. Otherwise a version byte precedes whole polygons intersecting
the cell, including neighbour references and detail triangles for height queries. All three tables are private and outside
the table catalog; the importer reads them by SQL as the Operator, and Packages read them through
Core's height, area and route queries and the navigation fixture operations. Readers read only the
active generation;
[data ingestion](data-ingestion.md#geometry-generations) has the lifecycle and costs.

A fixture generation (source identity `fixture`, id `u64::MAX - (kind << 32 | map)`) holds the cells
`debug_put_terrain_cells`, `debug_put_navigation_cells`, `debug_raise_wall` and the
`package::fixture` terrain and navigation operations write. They write nowhere else, and refuse
while the Shard holds any imported generation or legacy row of their kind
([legacy terrain](danger-zones.md#legacy-terrain)). A terrain activation marks the map's
`game_vmap_nav_coverage_manifest` rows incomplete, so readers stop merging coverage built on the
old heights until it is derived again.

`game_terrain_chunk`, `game_nav_chunk` (both public, in the table catalog) and
`game_terrain_deep_water` are the legacy tables. A map without an active generation of their kind
still reads them; nothing but the `debug_put_legacy_terrain` and `debug_put_legacy_navigation` test
fixtures writes them ([legacy terrain](danger-zones.md#legacy-terrain),
[legacy navigation](danger-zones.md#legacy-navigation)).

### `game_vmap_liquid_cell` (`module/src/vmap.rs`)

Verification indexes each cell with a model liquid surface. Movement samples decode the mesh
only in these cells. Removing the generation also removes its liquid index.

### `game_vmap_indoor_cell` (`module/src/vmap.rs`)

This private index marks cells with an indoor WMO triangle or a WMO area
override. Generation verification builds the index while decoding chunks.
Removing the generation removes its markers. The floor probe still checks
the outdoor flag independently of the area's identity.

The importer looks up the WMO root, placement name set and group ID in
`WMOAreaTable.dbc`. For mapped groups, bit 31 of the v1 group word is set,
bits 16–30 hold the area ID and bits 0–15 hold the group ID. Liquid and floor
use the same word. Unmarked groups retain terrain area lookup. Existing
generations need a fresh geometry import to gain interior area IDs.

**A missing row means outdoors.** The indoor rule rests on that fail-open contract: vmap disabled,
no active generation, no marker row or no containing WMO group all read as outdoors. A generation
verified before this table existed has no rows, so indoor behaviour stays off there until the
generation is verified or imported again.

## 4. Row-level security

The Module declares no `#[client_visibility_filter]`.

An RLS filter applies only to a subscription made under a client identity. The Native Host
connects in process as the Shard owner, which bypasses RLS. The Module decides what each client
sees through AOI Grants and recipient selection; see [`architecture.md`](./architecture.md).

Two constraints bind any filter added later:

1. **RLS cannot express spatial scoping.** `:sender` is a static identity, so a filter cannot join
   on the caller's current position.
2. **Offline validation covers identifiers, not shapes.** `lyracore preflight` parses every
   `Filter::Sql` and fails on an unknown table or column. It cannot check the query shape:
   SpacetimeDB keeps this SQL as raw text during extraction, so a filter the node's RLS engine
   rejects fails `subscribe()` on its connection. A new filter shape needs live verification.

## 5. Scheduled tables

Scheduled reducers drive every periodic and deferred effect in the game. The scheduled tables are
the `scheduled(..)` attributes in `module/src`, each naming its reducer.

`init` inserts the interval rows (`arm_interval_schedules` in `module/src/seed.rs`). Other schedules
are armed by their own entry points, lazily and idempotently. Scheduled reducers check
`helpers::called_by_host`: the caller has the database's identity and no connection. So nothing
outside can drive them, not even a publisher who created the database under their own identity.

In a conformance build the virtual clock drives every scheduled table that is not marked
`virtual_clock_exempt!`. The build generates that registry; see
[Module build](./module-build.md).

`init` does not run again on an auto-migrating publish, so a schedule row can go stale.
`debug_repair_after_publish` arms the same interval schedules as `init`, from one list in
`module/src/seed.rs`. Call it after every publish; see
[After every publish](./danger-zones.md#after-every-publish).

Packages get a periodic hook without a table of their own: `game_tick_pass!` runs at the end of
each catch-all `tick_creatures` firing of slice 0, every 500 ms, after all core passes, and must
quantize itself for a slower cadence. In a [dozing Shard](#a-dozing-shard) it runs every 4 seconds.

<a id="a-dozing-shard"></a>
### A dozing Shard

A Shard dozes when no Character body has been in it for 60 seconds. A bot and a Character whose
connection dropped have a body, so they keep it awake.

In a dozing Shard the catch-all row of `game_creature_move_schedule` fires every 4 seconds, and
`game_melee_schedule` and `game_aura_schedule` have no row. The slow creature pass does only this:

- It ends the legs that are under way. After that, creatures stand still and do not fight.
- It runs the scripts that Core steps in this pass, so a scene plays on and leaves no backlog.
- It runs due work: respawns, corpse decay, regeneration, GameObject timers and scripts, and the
  Aura pass.
- It runs the Package tick passes.
- It asks again whether a Character is here, so a missed wake lasts at most 4 seconds.

So a respawn, a corpse's decay or a GameObject's reset can come up to 4 seconds late. Every other
timer keeps its pace: Mail, Auctions, Game Events, transports, raid resets, Instance removal, honor,
weather, item lifetimes, summon ends, relay scripts, Peer Calls and Character Transfer.

`module/src/doze.rs` holds the rule. `WorldEntity::register` ends the doze in the transaction that
places the Character, and the first creature pass follows within 125 ms.
`debug_repair_after_publish` ends it too. So does a respawn pass that fills its batch of 256, as after
an import into an empty world; spawns that something else blocks do not count. An empty Shard dozes
again 60 seconds later. At full pace a Shard looks for a Character once a second, so the doze starts 60
to 61 seconds after the last one left.

A change of pace deletes the timer row and inserts it with a new `scheduled_id`. **Never update a
repeating timer in place in a transaction that can fail:** after the rollback the timer stays silent
until a restart. A Shard whose creature pass has another interval, or that runs on the virtual clock of
a conformance build, never dozes.

## 6. Descriptor field indices

Every `SMSG_UPDATE_OBJECT` field index for build 5875, and the GUID fields of each object type, is a
hand-authored constant in module `idx` of `crates/lyracore-protocol/src/codec/update_mask.rs`, taken
from vmangos `UpdateFields_1_12_1.h`. `crates/lyracore-protocol/src/codec/update_object.rs` writes
every CREATE and VALUES block from those indices, and `world::encode` refuses an
`SMSG_UPDATE_OBJECT`. The generated `wow_world_messages` update-mask types expose only slot 0 of
each indexed descriptor array, so auras, quest-log counters and multi-field item descriptors cannot
go through them. The two rules that crash the client are in [danger zones](./danger-zones.md) §1.

## 7. The seeded fixture

`init` (`module/src/seed.rs`) seeds the realm row, a start position, graveyards, starter items and
spells, the config rows and the scheduled rows, all in one transaction, so a partial seed never
persists. A Module built with `package_test_fixture` or `conformance_test_fixture` also seeds what the
tests depend on: `module/src/seed/test_world.rs` holds the `TEST` Account, its Character `Tester`, and
the creatures and objects near the Human start. A Release has none of these.

- `game_realm.address` is seeded to `127.0.0.1:8085`. `./lyracore dev up` sets it for the local
  Realm, and `--lan` or `--vpn` sets another address of the machine. A deployment records and sets the
  advertised address itself; see [the native operations guide](./native-operations.md).
- auto_inc sequences sit behind imported explicit ids, so fixture rows use fixed reserved ids
  (509xxxx) with a delete first. [Danger zones](./danger-zones.md) §2 lists the reserved ranges.
- The taxi fixture reserves the 5090000+ storage namespace for two nodes, one directed route, three
  ordered points and a nearby `GOSSIP|TAXI` flight master. Its wire ids 255 and 256 fit the vanilla
  taxi mask and have their own unique index. They support headless protocol tests. An unmodified
  client has no map entries for them, so visual flights use imported nodes. An import removes them.

Real world content is not seeded. It comes from the importer; see
[`data-ingestion.md`](./data-ingestion.md).

## 8. Spell effect rules

### Equip aura support

`game_world_entity.sheet_ap_modifiers` and `sheet_ranged_ap_modifiers` cache the wire AP breakdown.
The low signed-16 half is the positive modifier and the high signed-16 half is the negative
modifier. The ranged base AP stays separate and exists for every Character, with or without a
launcher. Damage uses the signed total scaled by `1 + multiplier`, where `sheet_ap_multiplier` and
`sheet_ranged_ap_multiplier` hold the multiplier the client receives; both CREATE and VALUES retain
the individual modifier halves. `sheet_ap_base` and `sheet_ranged_ap` store the bits of a signed
base. Priests, mages and warlocks ignore ranged AP Auras, flat and percent.

`game_world_entity.swing_time_ms` and `off_hand_swing_time_ms` cache the public attack time
fields with swing speed Auras applied, each Aura's percent folded in turn as vmangos does (a creature's off hand equals its main hand). `recompute_sheet` refreshes
them after a weapon change, a Form change and any Aura of kind `A_MOD_SPEED` with a swing speed
kind; the viewer diff in `native/visibility.rs` sends the changed fields in one VALUES update.
`ranged_swing_time_ms` caches a Character's private UNIT_FIELD_RANGEDATTACKTIME with ranged haste
applied; only the owner's CREATE and VALUES carry it, and 0 leaves it unsent.

`game_item_aura` retains the exact BSATN source definition for each active derived aura. Repair
compares it with the current header and effect, so unchanged auras keep their identity and timing.
The source bytes stay local to the Shard and are excluded from Character records and Transfer.

`game_spell_effect.equip_supported` defaults to false. The spell importer enables only source
shapes whose units, selection and consumer have been audited. Existing and authored rows stay
inert on equip until reimport or an explicit supported claim. Thunderhorn cleansing and Sharp Dresser use triggered casts on equip, outside aura repair.
At patch 10 / build 5875, 2,645 Item entries name 640 equip spells. Of these, 2,643 entries
name 638 spells with the 52 aura types below; two entries name spells without an aura type. Counts
are distinct Item entries per type and overlap. Weapon-dependent crit uses the equipped weapon mask.
Self-targeted party effects (35) for stats, spell crit, damage, healing and mana regeneration
use the wearer's aura as the source. Removing the item removes its copies. Resource tracking
uses a one-based resource index in the owner's tracking mask. The owner's block, dodge and
parry fields store percentages before attack-specific restrictions and rounding. Healing scripts
4415 and 3736 add a quarter of the relic amount per Rejuvenation tick and the full amount
per Lesser Healing Wave respectively. Healing retains its
school mask in `A_MOD_HEALING`. This is a source-to-consumer audit, not a claim that every
spell or baseline combat calculation is complete.

Unsupported cast effects import as `A_INERT` (0xB9). They keep their Aura holder, icon, duration,
refresh, stack limit and dispel behavior; no numeric consumer reads this kind. This does not enable
those effects on equipment. Arcane Elixir, Greater Arcane Elixir and Ephemeral Power now add magic
damage; Curse of Weakness reduces physical weapon damage. Dampen and Amplify Magic modify incoming
spell damage and healing by school. They replace each other. The spell plan imports source stack
groups for school modifiers, including Arcane versus Greater Arcane Elixir.
`game_spell_group.power_rank` preserves each source group's stronger-spell order. Groups with zero
power ranks retain their existing magnitude comparisons. A cast checks every source group before it
removes conflicting auras; a refusal preserves the active spell. Aspect of the Hawk contributes only
its ranged AP to the separate ranged field. Unrestricted crit checks only the source equipment class
of -1; masks are ignored in that case, including Recklessness and Elixir of the Mongoose. Ranged AP
uses the class formula, and ranged damage retains its fraction on the wire. The sheet sends both
melee and ranged crit percentages, using each attack slot's weapon skill.

The importer computes missing damage and healing coefficients from the source cast time, channel
duration, direct/periodic split, area targets, extra effects and spell level. Explicit coefficients
already include level penalties. The pinned Reference uses no caster-level downranking factor.
Intellect contributes spell crit, not spell damage or healing. Damage-only bonuses do not increase
healing. Physical nonweapon spells such as Eviscerate use their source coefficients too. Area and
pet-area modifier shapes remain inert until their propagation is supported. Seal of Righteousness
uses its source weapon-speed base and 0.10 one-hand / 0.125 two-hand coefficient; the judgement
Dummy remains a holder. Physical flat damage enters each weapon slot once; weapon-restricted magic
bonuses do not become general spell power. Flat incoming magic damage and healing reductions cannot
remove more than half the spell's pre-mitigation amount. A [Ground Area](#ground-areas) takes the
caster's outgoing spell power at the cast, and each tick of its Aura applies the unit's incoming
modifiers. `game_ground_area.effect_id` names the effect whose Aura the area gives.
`game_ground_area.by_caster` finds the caster's channelled Ground Areas when its channel ends, and
all of its Ground Areas when it changes map or Instance or leaves the world. A Character or creature
that changes map or Instance or leaves the world also loses its travelling spells, through
`game_pending_spell_impact.by_caster`, and each single-target Aura it cast on another unit or
another unit cast on it, as vmangos `Unit::CleanupsBeforeDelete` and `Unit::RemoveFromWorld` do. A
single-target Aura is one whose spell carries the `SINGLE_TARGET_AURA` custom flag. vmangos ends the
travelling spells of a Character that changes map through `InterruptNonMeleeSpells` in
`Player::ExecuteTeleportFar`; dropping them also ends any older impact still in flight. The native
CREATE and aura VALUES send all seven signed positive/negative damage fields and float percent
multipliers. `game_item_template.damage_school` is the source `dmg_type1` index (0 is physical).
Wand attacks use that school for spell crit, ignore flat spell power, and retain the school on a
projectile already in flight. Damage display fields are derived from active auras and need no new
durable cache.

`game_world_entity.sheet_ranged_dmg_min_fraction` and `sheet_ranged_dmg_max_fraction` cache the
fractional parts of ranged damage, and `sheet_ranged_crit_bp` keeps ranged crit separate from melee
crit and refreshes when the ranged weapon skill changes.

`game_player_skill.current` stores earned progress without bonuses; `max_rank` stores the level
or profession cap. A new weapon, ranged, unarmed or defense skill starts at 1 with a cap of five
per level. Learning a spell grants its combat skill line when `game_skill_ability.acquire_method`
is 2, as a weapon master's wrapper spell does. Login and publish repair also add a known combat
skill that an existing Character never stored, including one from a starting spell it first learns
at that login; that row starts at the level cap, the value a missing row used to give. Existing
progress survives login and publish repair. Ranged skills also follow the level cap.
A landed weapon hit trains the skill of the weapon that made it: the ranged weapon for ranged
attacks and wand shots, the off-hand weapon for off-hand swings, otherwise the main hand or
unarmed. Neither weapon nor defense skill rises against a player-controlled opponent.
An empty or broken ranged weapon slot contributes zero attack skill; an empty main hand uses
unarmed. Feral forms use the level cap for melee skill.

`A_MOD_SKILL` retains signed skill points, the skill line in `p0`, and temporary (0) or permanent
(1) selection in `p1`. Source aura 30 supplies temporary bonuses; aura 98 supplies talent and
racial bonuses, including Human Sword and Mace Specialization. Active Auras supply both bonuses
without changing earned progress or granting unknown skills. Combat and skill delivery use the
same values. `PLAYER_SKILL_INFO` packs the signed temporary bonus in the low half and permanent
bonus in the high half, in both CREATE and VALUES. Equip removal, Aura expiry and repair update
these fields and weapon crit. Defense bonuses also reach white melee hit, avoidance, crit and
glancing calculations, including maximum defense against another Character. Skill requirements
for equipment, skinning, gathering and locks also include bonuses. The native fishing bobber
checks effective Fishing skill against the area minimum and uses it for the catch roll.
A successful catch rolls for a skill point using earned skill alone.
Flattened defense enchantments contribute to the temporary skill bonus. Combat and
`PLAYER_SKILL_INFO` use the same sum, including negative Auras, before effective skill clamps at zero.

| Source aura type | Items | Consumer or missing behavior | Equip result | Example spell |
| --- | ---: | --- | --- | ---: |
| 3 PeriodicDamage | 1 | periodic damage | Requires a period | 19307 |
| 4 Dummy | 12 | A_FLAG holder | Preserved for conditions, scripts and procs | 16372 |
| 8 PeriodicHeal | 8 | periodic healing | Requires a period | 5707 |
| 13 ModDamageDone | 928 | signed school damage; weapon-slot restrictions; spell coefficients | Includes the Atiesh party aura | 7685 |
| 14 ModDamageTaken | 2 | flat incoming damage by school; spell coefficients and half-damage floor | Correct | 5102 |
| 15 DamageShield | 10 | qualifying melee hits reflect school damage; SMSG_SPELLDAMAGESHIELD | Correct | 15438 |
| 17 ModStealthDetect | 8 | stealth detection | Enabled | 12418 |
| 19 ModInvisibilityDetection | 2 | invisibility detection | Enabled | 17623 |
| 22 ModResistance | 74 | resistance_bonus; flat school mask | Correct | 12956 |
| 23 PeriodicTriggerSpell | 9 | periodic child spell | Zero amplitude ticks on the map cadence. Scripts can supply a missing child | 758 |
| 29 ModStat | 1 | effective_stat and party aura copies | Enabled | 7363 |
| 30 ModSkill | 206 | signed skill points; combat, skill requirements and client bonuses | Includes native fishing success | 7515 |
| 31 ModIncreaseSpeed | 62 | unmounted run bonus and strongest slow | Enabled | 17625 |
| 42 ProcTriggerSpell | 52 | proc spell with source Item | Keeps the holder when neither metadata nor a script supplies a child | 4070 |
| 43 ProcTriggerDamage | 1 | proc damage | Enabled | 16550 |
| 45 TrackResources | 2 | owner tracking mask | Enabled | 4152 |
| 47 ModParryPercent | 28 | unrestricted parry chance | Attack table and owner sheet | 13665 |
| 49 ModDodgePercent | 89 | dodge chance | Attack table and owner sheet | 13669 |
| 51 ModBlockPercent | 24 | block chance | Attack table and owner sheet | 13674 |
| 52 ModCritPercent | 384 | effective_crit_bp / effective_ranged_crit_bp and both wire fields; percent to basis points | Checks weapon subclass and source item for restricted effects such as 9132 | 7597 |
| 54 ModHitChance | 192 | effective_miss_bp; percent to basis points | Correct | 15464 |
| 55 ModSpellHitChance | 76 | spell hit before binary resistance | Enabled | 23727 |
| 56 Transform | 7 | transform by creature entry or Orb of Deception script | Other entryless transforms keep the holder without changing display | 8299 |
| 57 ModSpellCritChance | 2 | spell_crit_bp; separate spell basis points | Includes the party aura | 23434 |
| 58 ModIncreaseSwimSpeed | 1 | swim bonus and strongest slow | Enabled | 8747 |
| 64 PeriodicManaLeech | 1 | mana drain and gain | Requires a period | 19307 |
| 71 ModSpellCritChanceSchool | 215 | spell crit by school; source percent units | Correct | 18382 |
| 77 MechanicImmunity | 4 | mechanic immunity | Enabled | 7219 |
| 82 WaterBreathing | 3 | underwater breathing | Enabled | 11789 |
| 85 ModPowerRegen | 345 | flat MP5 on two-second ticks, including during the five-second rule | Correct for mana | 18378 |
| 89 PeriodicDamagePercent | 1 | percent of current maximum health | Requires a period | 28347 |
| 99 ModAttackPower | 291 | melee_attack_power; signed flat AP | Correct | 9138 |
| 102 ModMeleeAttackPowerVersus | 40 | melee AP by creature mask | Enabled | 14097 |
| 107 AddFlatModifier | 50 | flat spell modifier | Operations 0 through 28, zero mask matches nothing | 18388 |
| 108 AddPctModifier | 16 | percent spell modifier | Operations 0 through 28, zero mask matches nothing | 23043 |
| 109 AddTargetTrigger | 2 | one roll per hit target | Missing child or mask leaves the holder without a cast | 17768 |
| 112 OverrideClassScripts | 6 | family-filtered healing and damage relics | Enabled | 27853 |
| 117 ModMechanicResistance | 5 | mechanic resistance | Enabled | 18985 |
| 123 ModTargetResistance | 30 | school penetration | Enabled | 25717 |
| 124 ModRangedAttackPower | 305 | class-specific ranged_sheet_values and ranged attacks; flat AP | Correct | 9138 |
| 130 ModMountedSpeedAlways | 1 | mounted speed multiplier | Enabled | 13587 |
| 131 ModRangedAttackPowerVersus | 39 | ranged AP by creature mask | Enabled | 14097 |
| 135 ModHealingDone | 1017 | healing_power; flat healing by school mask | Correct | 7678 |
| 138 ModMeleeHaste | 3 | melee swing speed | Enabled | 18065 |
| 139 ForceReaction | 1 | Ashbringer forced reputation | Enabled | 28282 |
| 140 ModRangedHaste | 1 | ranged swing speed | Enabled | 23674 |
| 141 ModRangedAmmoHaste | 21 | ranged swing speed with ammunition | Enabled | 14824 |
| 144 SafeFall | 2 | fall damage reduction | Enabled | 23409 |
| 154 ModStealthLevel | 5 | stealth level | Enabled | 17746 |
| 158 ModShieldBlockvalue | 21 | flat shield block value | Enabled | 22852 |
| 161 ModHealthRegenInCombat | 38 | flat HP5 in and out of combat, with health fraction carry | Correct | 12956 |
| 180 ModFlatSpellDamageVersus | 6 | spell power by creature mask | Enabled | 22849 |

The source handlers are in [SpellAuras.cpp](https://raw.githubusercontent.com/vmangos/core/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/SpellAuras.cpp).
School damage, melee and ranged AP, healing and crit distinctions also follow
[Unit.cpp](https://raw.githubusercontent.com/vmangos/core/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.cpp).
Cast Aura polarity also follows
[SpellEntry::IsPositiveEffect](https://raw.githubusercontent.com/vmangos/core/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/SpellEntry.cpp).
The class AP formulas and fractional damage follow
[StatSystem.cpp](https://raw.githubusercontent.com/vmangos/core/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/StatSystem.cpp).
Mana regeneration follows the two-second `Player::Regenerate` cadence in
[Player.cpp](https://raw.githubusercontent.com/vmangos/core/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp).

### Damage shields

`A_DAMAGE_SHIELD` (0xC0) retains the source amount. Main-hand and off-hand swings trigger
reflection when they deal damage or block. Weapon-proc spells trigger it when they deal damage.
Ranged attacks and other spells do not trigger reflection. The bearer receives damage and threat
credit. A reflected hit uses its own school and the shield packet, bypasses absorbs and partial
resistance, cannot crit, and cannot trigger another shield. The shield amount is not consumed.

For immunity Auras, `p1` retains the source aura id in its low byte and bit 0x100 when the source
immunity also blocks friendly effects. Reflection uses this distinction to choose a spell miss or
`SMSG_SPELLORDAMAGE_IMMUNE` before applying damage. A damage immunity always blocks the reflected
damage; a school immunity blocks it only when its source is helpful or carries bit 0x100. A creature
template's `school_immune_mask` blocks it too. White swings and queued strikes use the same damage
test for physical damage, and a ranged swing for its spell's school and its weapon's school: an
immune target takes no attack table roll and no damage, and the swing reports victim state 7 or the
spell miss Immune. A Spell takes the test with its school before its hit roll, as vmangos
`SpellHitResult` does, and the cast reports `SPELL_MISS_IMMUNE`; a refused harmful Spell still draws
its target, creature or Character, into combat. Only a harmful Spell on another unit meets the
template mask and damage immunity. A school immunity refuses a helpful Spell only when its source is
harmful or carries bit 0x100, and the cast refuses such a Spell before it charges its cost. A
periodic damage tick takes the test on every tick, and a Ground Area gives an immune unit no Aura. A Spell with
`SPELL_ATTR_NO_IMMUNITIES` or the ignore-restrictions attribute skips the test, and one with
`SPELL_ATTR_EX2_NO_SCHOOL_IMMUNITIES` skips school immunity Auras. A purging Spell also skips school
immunity unless it is harmful and targets another unit. Shield damage still lands when
the reflected swing ended a Duel.

### Environmental damage

Falling, drowning and fatigue damage reach vmangos `Unit::DealDamage` as `SELF_DAMAGE`, through
`Player::EnvironmentalDamage`. `deal_environmental_damage` in `module/src/combat/damage.rs` applies
it for all three, in this order:

1. A Character that is dead, in godmode or immune to physical damage (Divine Shield, Blessing of
   Protection, Ice Block) takes nothing: no packet, no stealth break and no reaction. The fall also
   sends no damage packet.
2. Any other Character loses stealth, even to 0 damage.
3. Damage that kills it kills it. Damage that leaves a duelist at 1 health ends the Duel, and the
   opponent wins.
4. A Character that lives breaks the Auras that damage breaks, and a cast is cancelled or pushed
   back as by a direct hit. A channel whose flags say damage cancels it ends; no channel is
   shortened.

### Health leech Auras

A `SPELL_AURA_PERIODIC_LEECH` (53) or `SPELL_AURA_PERIODIC_HEALTH_FUNNEL` (62) effect imports as
`A_PERIODIC_DAMAGE` with its `EffectMultipleValue` in `p1`, in hundredths (a value of zero or less imports as 100); percent damage (89) uses `p1` -1 and scales with current maximum health at each tick. Ordinary damage has
`p1` 0, and its Aura copies `p1` to `eff_p1`. A tick of such an Aura damages the target as any periodic
tick does, logs it as a `SpellCastEventKind::LeechLog` event (an `SMSG_SPELLNONMELEEDAMAGELOG` with the
periodic flag), heals the caster for the damage dealt times the multiple and adds half the amount gained
as heal threat. A player caster also gets a `LeechHealLog` event, an `SMSG_SPELLHEALLOG` that names the
caster as healer and victim, even for a heal of 0. A tick that kills the target heals only the health the
target had left. A dead caster does not tick, and a persistent-area leech still imports as a ground
area.

### Percent-of-maximum ticks

Food and drink Auras of type `SPELL_AURA_OBS_MOD_HEALTH` (20) and `SPELL_AURA_OBS_MOD_MANA` (21)
import as `A_PERIODIC_HEAL` and `A_PERIODIC_ENERGIZE` (mana) with `p1` `PERIODIC_PERCENT_OF_MAX` (1).
Each tick restores the Aura's amount as a percent of the unit's maximum health or mana; a percent
heal takes no healing bonus at apply. A drink with no amplitude ticks each second, as vmangos
`Aura::HandleAuraModTotalManaPercentRegen` sets. Their ticks log as
`SpellCastEventKind::PercentPeriodicLog`, an `SMSG_PERIODICAURALOG` that names aura 20 or 21.

### Resistance auras

`A_MOD_RESISTANCE` keeps the school mask in `p0` and the unit modifier layer in `p1`: 0 adds flat
resistance (source aura 22, vmangos `TOTAL_VALUE`), 1 adds to the base value (aura 83, `BASE_VALUE`)
2 is a percent of the base value (aura 142, `BASE_PCT`) and 3 is a percent of the whole value (aura
101, `TOTAL_PCT`), 4 is an exclusive flat resistance (aura 143, `HandleAuraModResistanceExclusive`)
and 5 is a percent of the Character's Intellect added to armor (aura 182,
`SPELL_AURA_MOD_RESISTANCE_OF_STAT_PERCENT`). `module/src/modifiers/resistance.rs`
resolves a school as vmangos `GetTotalResistanceValue` does: the base value (item template
resistance, creature template resistance and layer 1 Auras) times the base percents, plus flat Auras, item enchantment and
random property resistance and, for armor, agility, all times the total percents. Of the layer 4
Auras that name a school, only the strongest bonus and the strongest malus count, and they add
to the flat total beside layer 0. A Character's armor adds layer 5 amount percent of its
effective Intellect to the flat total, as `Player::UpdateArmor` does; other units and magic
schools take nothing from it, and a change to an Intellect Aura or an item's Intellect moves it.
A percent factor is `(100 + amount) / 100`, percents multiply, and -100 percent counts as -99.99.
A Character's armor adds 2 per point of effective Agility (item, Aura and base), a flat term which
no base percent multiplies, so a change to an Agility Aura or an item's Agility moves it; a creature's
`game_world_entity.armor` is its template armor, which a base percent multiplies. The client's buff
and malus fields of each school are floats. The Module replays the Auras that name the school, oldest
first (`applied_at`, then `id`), and records each layer 0, 3 or 4 Aura's change of the school total
(the total after adding it to the Auras applied before it, minus the total before, each floored at zero) under the buff field for
a positive amount and the malus field for a negative one, as vmangos `ApplyResistanceBuffModsMod`
does at apply time. The replay leaves out the Agility and Intellect armor, which vmangos adds only
inside `Player::UpdateArmor`, and a layer 1 or 2 Aura changes the total without recording. A total
percent Aura's change includes the flat Auras applied before it, and a flat Aura applied after it
records its amount times that percent, so the order moves a change between the two, not their sum. An exclusive Aura changes the total only
when it is the strongest of its sign so far. The Holy school total reads 0, as vmangos
`UpdateResistances` sets it, though its buff field still records the Aura.

The signed Fire, Nature, Frost, Shadow and Arcane values on `game_creature_defense` come
from the template. Only a negative template resistance permits a creature to be vulnerable
after Aura modifiers. A scripted resistance replaces the final value, including zero.

### Flag auras

An `A_FLAG` effect keeps its source aura id (`EffectApplyAuraName`) in `p1`, and its Aura copies it
to `eff_p1`. The Module reads these by that id:

- 149 `SPELL_AURA_RESIST_PUSHBACK`: [Interrupt flags](#interrupt-flags).
- 16 `MOD_STEALTH`, 18 `MOD_INVISIBILITY`, 66 `FEIGN_DEATH` and 93 `MOD_UNATTACKABLE`:
  [Aura interrupt bits](#aura-interrupt-bits). A spell hit from a unit not friendly to the holder
  ends every spell that holds a 16 Aura, Prowl, Shadowmeld and Vanish as well as an `A_STEALTH`
  Stealth, and every non-passive spell that holds an 18 Aura. A spell with
  `SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED` keeps the stealth, one with
  `SPELL_ATTR_EX2_ALLOW_WHILE_INVISIBLE` keeps the invisibility, and one with
  `SPELL_ATTR_EX2_NOT_AN_ACTION` keeps both.
- 19 `MOD_INVISIBILITY_DETECTION` with misc value 3 in `p0`, Detect Traps:
  [Hunter Traps](#hunter-traps).
- 92 `PREVENTS_FLEEING`: a fear on the unit neither moves nor holds it nor closes its loot window,
  and it does not flee at low health or for an EventAI flee. When the Aura ends, a fear it held
  closes the loot window.
- 105 `FEATHER_FALL`, 106 `HOVER` and 144 `SAFE_FALL`, at a landing: either of the first two
  prevents all fall damage, and the sum of the third's amounts, in yards, comes off the fall height.
- 156 `MOD_REPUTATION_GAIN` raises every reputation gain, never a loss, by its amount in percent,
  with the fraction of a point as the chance of one point more.
- 190 `MOD_FACTION_REPUTATION_GAIN` does the same for a kill's gain with the one faction in `p0`.

### Absorb auras

An `A_ABSORB` effect keeps its pool in the Aura's `amount_remaining` and its school mask in `p0`.
Its `p0_kind` says which absorb it is, and the Aura copies all three to `eff_p0`, `eff_p0_kind` and
`eff_p1`:

| Source aura | `p0_kind` | `p0` | `p1` |
| --- | --- | --- | --- |
| 69, `SPELL_AURA_SCHOOL_ABSORB` | `P_SCHOOL_MASK` | school mask | 0 |
| 97, `SPELL_AURA_MANA_SHIELD` | `P_MANA_SHIELD_MASK` | school mask | `EffectMultipleValue` in hundredths: 2.0 is 200 |

An absorb takes only damage whose school its mask covers. School absorbs take damage first, oldest
Aura first, then Mana Shields, as vmangos
[`Unit::CalculateDamageAbsorbAndResist`](https://raw.githubusercontent.com/vmangos/core/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.cpp)
orders them. A Mana Shield costs its `p1` multiple, after the target's `SPELLMOD_OP_MULTIPLE_VALUE`
modifiers, in mana per point absorbed. It rounds the affordable damage and the mana charge
independently, rounding up with probability equal to the fractional part. The charge is capped at
the remaining mana. A multiple of 0 makes the shield free. Its Aura ends when its pool reaches 0.
Weapon damage is physical. A Spell's
damage, and the tick of a Ground Area's Aura, carries the Spell's school.

### Mechanic numbering

A Spell's `mechanic` and an effect's `effect_mechanic` (zero names none) carry the Spell.dbc
mechanic, as vmangos `SharedDefines.h` numbers it: 5 is fear, 7 root, 12 stun, 17 polymorph. So does
an `A_IMMUNITY` row with `p0_kind` `P_MECHANIC`: aura 77 keeps its misc value, and aura 147 keeps
its mask, with the source aura id in the low byte of `p1`. An `A_CONTROL` row's `p0` is not a
Spell.dbc mechanic but a control class (`M_STUN`, `M_ROOT`, `M_FEAR`, `M_POLY`, `M_CHARM`), which
several mechanics share: it picks the unit's control state and its diminishing-returns category, and
no immunity reads it. Its `p1` keeps the source aura id (`EffectApplyAuraName`), and its Aura copies
it to `eff_p1`. `M_POLY` covers confuse, pacify and Gouge's stun, and holds the unit in place.
`M_CHARM` covers charm, possess, Eyes of the Beast and the area charm, and does not: the
[charm](#charm) moves the unit. The Module reads the source aura to release a Character's loot on a
confuse, charm, possess or stun but not on a pacify, as vmangos does.

A target is immune to a whole cast when it holds an immunity Aura that names the Spell's `mechanic`,
before the hit roll and before any effect runs, as vmangos `IsImmuneToSpell` decides. It is immune
to one effect of any kind when an Aura names the effect's `effect_mechanic`, whatever the hit roll,
as `IsImmuneToSpellEffect` decides when vmangos builds the target's effect mask: that effect is
dropped and the others still run. So Frostbolt's
damage lands on a unit immune to snare without its slow, and Kick's damage lands on one immune to
interrupt without its interrupt. The Aura's source Spell must have the other polarity, or its `p1`
must carry bit 0x100. A Spell is harmful when any effect aims at an enemy, and an effect is harmful
when it does, unless `SPELL_CUSTOM_POSITIVE` says otherwise. A Spell with `SPELL_ATTR_NO_IMMUNITIES`
(Attributes 0x20000000) skips the header mechanic, and one with the ignore-restrictions bit
(AttributesEx3 0x10000000) skips both. A unit is immune to its own cast too, as vmangos ignores `castOnSelf`.

A creature is also immune to a mechanic its template's `mechanic_immune_mask` names, with bit
`mechanic - 1` set, as vmangos `Creature::IsImmuneToSpell` decides for the header mechanic and
`IsImmuneToSpellEffect` for an effect's mechanic. The mask holds whatever the polarity,
and the same attribute bits skip it. It is the one immunity LyraCore implements that spares a
creature's own cast, as vmangos `castOnSelf` does. A live creature reads its template's mask, so a
changed template applies at once. An interrupt does not lock the schools of a creature whose
template names silence (9), as vmangos `Creature::LockOutSpells` does; it still stops the cast
unless the creature is immune to interrupt (26). An Aura that names silence does not skip the
lockout.

A target that holds an `A_FLAG` Aura of source aura 41 (`SPELL_AURA_DISPEL_IMMUNITY`) is immune to
a whole cast of a Spell that is not passive and whose `dispel_type` is the Aura's `eff_p0`, under
the same polarity rule, with `SPELL_ATTR_EX_IMMUNITY_TO_HOSTILE_AND_FRIENDLY_EFFECTS` (AttributesEx
0x10000) in place of bit 0x100. So Flare and Faerie Fire keep their unit from Stealth and
invisibility, and Stoneform keeps poison and disease spells off its unit.

A helpful spell aimed at a target that is immune to its header mechanic or dispel type is refused
when the cast starts, with `SPELL_FAILED_TARGET_AURASTATE`, so no item, power or cooldown is spent,
as vmangos `Spell::CheckCast` does. A cast that names no unit, item or ground point is checked
against its caster, as vmangos reads `TARGET_FLAG_SELF`. A harmful one is refused after it starts.

A cast that was refused whole on a target reports it as immune (`SpellMissInfo` Immune, for the
primary target): Immune when the header mechanic refused it, and Immune2 when only effect
mechanics masked every effect, even when the hit roll missed, as vmangos `WriteSpellGoTargets` does. It also runs the proc pass for that target with `PROC_EX_IMMUNE`,
which is how Fear Ward is used up: it fires on any spell whose header mechanic is fear, whatever
the result. A cast an aura started runs no such pass, a harmful item cast runs it, and a helpful spell raises no
proc event. A finisher refused whole keeps its combo points.

### Effect and state immunity

An effect immunity (aura 37) or a state immunity (aura 38) imports as an `A_IMMUNITY` row with
`p0_kind` `P_RAW`: `p0` is the Spell.dbc effect or aura type it names, and `p1` the source aura id.
An immunity naming the incoming effect or aura refuses it under the polarity rule of
[mechanic numbering](#mechanic-numbering), as vmangos `IsImmuneToSpellEffect` decides.
`source_effect` and `source_aura` in `module/src/spell/control.rs` read the source from the kind
or its `p1`. In particular, `E_SCRIPTED` keeps 91 for Threat All and `A_PERIODIC_ENERGIZE` keeps
24 for periodic energize. Minor Tremor therefore leaves percentage mana and mana drain alone.

A creature's template adds the immunities vmangos `Creature::InitEntry` gives its type: a mechanical
creature (9) refuses heals, periodic heals and periodic leeches, and with an elemental one (4) every
poison and disease. A creature immune to taunt refuses the `E_TAUNT` effect (Spell.dbc 114) and the
taunt Aura (11); an `E_THREAT` effect (63) still adds its threat.

### Taunt Auras

A taunt Aura (Spell.dbc aura 11) imports as an `A_FLAG` row with 11 in `p1`. When one lands on a
creature that can have a threat list (not a totem, and no Character owns or charms it),
`game_taunt_lock` forces the creature onto its caster until `forced_until_ms`, the Aura's end. When
it ends or its caster dies or leaves the map, the lock moves to the caster of the latest remaining
taunt Aura, or goes, and threat picks the victim again. The creature turns as soon as the Aura lands
or ends, as vmangos `Unit::TauntApply` does; a taunter's death waits for the creature's next Sense
tick. `E_TAUNT` (114) only raises the caster's threat; the taunt Aura its spells also carry forces
the victim.

### Knock back

`E_KNOCK_BACK` (Spell.dbc 98) keeps the horizontal speed in `p0` and the vertical speed in its
points, both in tenths of a yard per second. Only a Character with a world session flies: it gets
SMSG_MOVE_KNOCK_BACK, and `game_knock_back_flight` excuses its speed, not a teleport, until it
reports a landing, a swim or a root, or for 10 seconds. The original `climb_ms` column remains
unused for additive upgrades. A creature only loses its cast. The flight row
belongs to the World Shard that threw the Character. It is in `MANIFEST_EXCLUDE`, so Transfer blobs do
not change.

### Immunity purge

`game_spell.attributes_ex` is the verbatim Spell.dbc AttributesEx. A Spell with
`SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT` (0x8000) removes, when one of its immunity effects lands,
the Auras of its unit that the effect makes the unit immune to, as vmangos `Aura::HandleModMechanicImmunity`
and its siblings do. Every Aura of a matched Spell goes, whatever its effect. The immunity's own Spell
stays. Every Aura that lands runs the check, including a refresh, an area Aura copy and an equipped
item's Aura.

| Immunity effect | Removes Auras whose |
| --- | --- |
| Mechanic (77) or mechanic mask (147) | Spell `mechanic` or effect `effect_mechanic` is named; a Spell with `SPELL_ATTR_NO_IMMUNITIES` stays |
| School (39), on a helpful Spell only | Spell is harmful and its school is in the mask; a Spell with `SPELL_ATTR_NO_IMMUNITIES` stays |
| State (38) | source aura type is the type, as [effect and state immunity](#effect-and-state-immunity) reads it |
| Dispel (41) | Spell `dispel_type` is the type, or Magic, Curse, Disease or Poison for type 7 |

Mechanic immunity to bandage (16), shield (19), mount (21) or invulnerability (25) imports as
harmful. Divine Shield removes Weakened Soul because it covers Holy. Blessing of Protection covers
only physical damage and leaves it in place.

State and dispel purges spare no `SPELL_ATTR_NO_IMMUNITIES` Spell, as in vmangos.

A stun, fear or polymorph refuses every cast, except a Spell with the attribute whose mechanic, school
or dispel immunity covers each Aura that causes the state, as vmangos `Spell::CheckCasterAuras` does.
So a feared Undead can cast Will of the Forsaken, and a stunned one cannot.

### Friend or foe casts

An `E_CAST_FRIEND_OR_FOE` effect (0x30) makes a Trigger Child Cast of `trigger_spell` when its
selected target is the caster or a unit the caster may not harm, and of the spell in `p0`
(`P_SPELL_ID`) at any other target, as vmangos `PaladinHolyShockScript::OnEffectExecute` does. Its
target is `T_TARGET_ANY`. A spell with the effect needs its target in front of the caster unless
the target is a friend. Holy Shock's three ranks import this way; the spell import reads their
heal and damage spells from `FRIEND_OR_FOE_CASTS` (`importer/src/spell_overrides.rs`), and such a
spell is no `spells.script` finding. Each child cast resolves its own hit roll, crit, log and
spell modifier charges, so Divine Favor crits the child and not the parent.

### Seal Judgements

An `E_JUDGEMENT` effect under a Seal, a Paladin spell with a vmangos Seal family flag, ends the Seal
and makes a Trigger Child Cast at the target of the spell whose id the Seal's `effect_index` 2
holds in `base_points`: Judgement of Righteousness under Seal of Righteousness, Judgement of the
Crusader under Seal of the Crusader, the Judgement of Command dummy under Seal of Command. Without
such a Seal, or under a Seal whose third effect names no spell (Seal of Righteousness 20154), it does
nothing and the Seal stays. A caster holds one Seal at a time, so a new Seal ends the old one.
`A_SEAL` marks only Seal of Righteousness's per-swing holy damage. Judgement of Righteousness, a
magic Spell, raises the melee ability proc flags, as vmangos `Spell::DoAllEffectOnTarget` gives it.

Seal of Righteousness 21084 succeeds 20154 in the spellbook through `game_spell_book_successor`, as
every client SkillLineAbility forward link does. A Character that learns 21084 hears
`SMSG_SUPERCEDED_SPELL`, keeps 20154 in `game_player_spell` as an inactive spell, and its action
buttons on 20154 switch to 21084; one that already holds both has the buttons switched at login.

The Judgement of Command dummies import as an `E_TRIGGER` of the spell their base points name, and
their damage spells carry `CAST_FLAG_JUDGEMENT_OF_COMMAND`: half the base damage unless the target
holds a stun Aura (Gouge's, under the Polymorph mechanic, counts), then the spell damage bonuses of
a magic Spell and then those of a melee Spell, so the target's damage-taken Auras count twice.
`DATA_SCRIPTS` (`importer/src/spell_overrides.rs`) binds both by vmangos script name,
so neither is a `spells.script` finding.

### Follow-up casts

`game_spell_follow_up` names, for a spell, the spell its caster casts as a Follow-up Cast at each
unit the spell hits, as a vmangos spell script's `OnHit` or `OnAfterHit` does. LyraCore casts it
when the spell resolves, after its `SMSG_SPELL_GO`. vmangos casts it when the spell reaches the
unit, so a follow-up of a spell with travel time comes early here; no follow-up spell has travel
time. A unit the hit roll missed, or that refused every effect, gets none. A queued next-swing spell
makes none when it is queued.

A Follow-up Cast is a Triggered Cast. While one runs, no cast it leads to makes a Follow-up Cast,
whether through a trigger effect, a Proc or a Chance on Hit, so a pair such as A follows up with B
while B triggers A ends after one round. The guard holds only while the first Follow-up Cast and
the casts it leads to run, and is released when they return. A later cast, in the same Durable
Request or a later one such as a periodic tick of an Aura the follow-up applied, may follow up
again.

The spell import writes the rows from vmangos `spell_template.script_name`, by the script names in
`SCRIPT_FOLLOW_UPS` (`importer/src/spell_overrides.rs`); such a spell is no `spells.script`
finding. Each follow-up spell is an aura 77 immunity to its spell's header mechanic whose `p1`
carries bit 0x100, so the next such spell on that unit is refused at the cast-start gate with
`SPELL_FAILED_TARGET_AURASTATE`, and an item that casts it is kept:

| Script | Spells | Follow-up | Mechanic |
| --- | --- | --- | --- |
| `spell_paladin_bubble` | Divine Shield, Divine Protection, Blessing of Protection (7) | Forbearance (25771) | 25, invulnerability |
| `spell_first_aid` | First Aid (19, the bandages) | Recently Bandaged (11196) | 16, bandage |
| `spell_priest_power_word_shield` | Power Word: Shield (11 ranks) | Weakened Soul (6788) | 19, shield |

Lay on Hands has no mechanic and no script at build 5875, so it neither applies Forbearance nor is
refused by it.

A Package may claim the table; [the Package API](./package-api.md) gives the rule. The spell
import deletes and rewrites every row keyed by an imported spell, including a Package's row on
one, and the Package reapply restores the Package's rows. The import is a fixed SQL plan whose
statements commit one by one, so it cannot skip a row by what the Shard holds, while a Package
apply is one transaction: a Package row that collides with an import row is refused there and
nothing of that apply is written.

### Regeneration

`A_MOD_POWER_REGEN` (0xC1) stores mana per five seconds. Each Character keeps a two-second
timer. Each tick restores 20 energy even when hidden and removes 20 rage outside combat unless
regeneration is interrupted. Each power uses its own percentage modifiers. Mana adds MP5 to
class-specific spirit regeneration and truncates each tick. The five-second rule suppresses only
spirit regeneration. Aura 134 permits a
percentage of spirit while that rule is active. Aura 110 multiplies spirit, without multiplying
MP5. Evocation therefore uses its source spirit multiplier and casting allowance. Aura 85 on rage
(Anger Management) stays a periodic energize: vmangos adds 3/5 of the five-second amount every
3 s. Other non-mana aura 85 shapes import as inert, because vmangos gives them no effect. Energy
and rage decay keep their separate calculations.

`A_MOD_HEALTH_REGEN` (0xC2) stores HP5 that applies in and out of combat. `A_MOD_REGEN` (0xC3)
stores out-of-combat regeneration, with the source period in `p1` (zero defaults to 5,000 ms).
`A_MOD_HEALTH_REGEN_PCT` (0xC4) multiplies out-of-combat spirit regeneration. Existing
`A_COMBAT_HEALTH_REGEN_PCT` remains the percentage of spirit permitted in combat.
`A_MANA_REGEN_INTERRUPT` (0xC5) stores the casting allowance. Sitting multiplies spirit health
regeneration by 1.5; polymorph uses 10% maximum health per tick before HP5.

`game_character_regeneration` is a private Character-keyed row holding the fractional health gain
and next tick deadline. Full pools do not accumulate credit before a new deficit.
It starts empty, travels with the Character across Transfer, and resets on a fresh login.
Character deletion removes the row.
A creature regenerates mana as vmangos `Creature::RegenerateMana` does, on each 5 s step of the
world clock that falls in its regeneration pass. Out of combat, a creature that no Character owns
regains a third of its max mana. In combat, or when a Character owns it, it regains its
`Creature::UpdateManaRegen` rate: the per-second spirit rate of its template's `unit_class`
(`Unit::GetRegenMPPerSpirit`, which halves the class table), scaled by aura 110, plus MP5 over five
and `0.6 * sqrt(intellect) / 5`, all times five, with the fraction rounded up by chance. Paying mana stops that rate for five seconds, as the Character five-second rule does.
Spirit and intellect come from the creature's level row, with their Auras.

Regeneration range-scans the `by_next_tick` index for due deadlines and reads indexed Auras;
it adds no whole-table scan. A due row whose Character has nothing to regenerate, or is not in the
world, parks its deadline above every real time with its grid phase, and a new deficit or world
entry resumes that grid. The source mana rates have no dedicated 5875 update fields. Health
and power changes use the ordinary unit field updates.

### Classic Realm list

The Native Host refreshes Realm publications at startup. The first list request at
or after the next deadline refreshes the cache. Operators can use
`configure_realm_list(local_realm, refresh_seconds)` to refresh immediately and
select a new interval. The defaults are Realm 1 and 20 seconds. Zero keeps the
startup snapshot until reconfiguration or restart.

`configure_realm_publication(id, local_ip, prefix, builds, min_security)` selects
an alternate IPv4 endpoint on the configured subnet, retaining the public port.
An empty local IP disables that route. Include 5875 in the build list to admit
Classic clients. Unconfigured Realms accept 5875 at all security levels.

Character counts and security are live. The local Realm uses the Character
directory on a split deployment. For every other Realm, publish per-Account
counts and security through `set_external_realm_membership(account, realm, count, security)`.
Missing memberships have count and security zero.

### Built-in channel names

On first join, the server matches case-sensitive channel patterns in client table
order. The `channels` package accepts additional locale patterns in
`ChatChannels.<id>`, one pattern per line. The server removes the first `%s`
placeholder and searches for the remaining text anywhere in the name. Existing
channels retain their stored ID and speaking restrictions.

### Item discovery

Ordinary item queries and template updates hide undiscovered templates by default,
including on realms without a saved policy. On those realms, the first
`debug_repair_after_publish` indexes existing items and public sources and
saves the default. Later repairs skip this scan. An explicit
`set_item_discovery_restrictions(false)` keeps discovery unrestricted.
Calling `set_item_discovery_restrictions(true)` also indexes existing items and
public sources such as vendors, quests, starter outfits, crafted items and
reagents. Full world import refreshes the index. After a partial content update,
repeat the setting to index newly exposed sources. Discovery is per database.
Loot generation and inventory creation reveal items even when restrictions are
off. Staff and stationery queries bypass the restriction.
