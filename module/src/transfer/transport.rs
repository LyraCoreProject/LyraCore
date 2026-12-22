use spacetimedb::{log, ReducerContext, SpacetimeType};

use super::TransferOut;
use crate::bridge::{
    game_party_command_issuer, game_party_command_receipt, PartyCommandIssuer, PartyCommandReceipt,
};
use crate::items::temporary_enchantment::{self, TemporaryEnchantment};
use crate::items::{item_guid_exists, BuybackItem, BuybackState};
use crate::{game_item_instance, ItemInstance};

#[path = "legacy_item_rows.rs"]
mod legacy_item_rows;

// Hot marks describe first-frame state; transported tables travel in one blob.
pub(crate) const HOT_TABLES: &[&str] = &[
    "game_item_instance",
    "game_player_action",
    "game_player_skill",
    "game_player_spell",
    "game_character_talent",
    "game_party_command_issuer",
    "game_party_command_receipt",
    "game_aura",
];

pub(crate) const MANIFEST_EXCLUDE: &[&str] = &[
    "game_transfer_out",
    "game_aoi_grant",
    "game_aoi_create_failure",
    "game_aoi_viewer",
    "game_native_player",
    "game_native_member_stats",
    "game_native_motion_permit",
    "game_knock_back_flight",
    "game_cthun_exit",
    "game_fall_peak",
    "game_undermap_position",
    "game_trap_approach",
    "game_gm_mode",
    "game_local_character_name",
    "game_charm",
    "game_pet_world_guid",
    "game_character_relocation",
    "game_combat_check_schedule",
    "game_transport_passenger",
    "game_transport_boarding",
    "game_transport_just_boarded",
];

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct ManifestEntry {
    pub table: String,
    pub hot: bool,
}

// Row-format suffixes make older Shards refuse fields they cannot preserve.
#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct TableRows {
    pub table: String,
    pub rows: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CommandIssuerImportRefusal {
    TooManyRows { count: usize },
    OwnerMismatch { expected: u64, actual: u64 },
    DestinationConflict { character_guid: u64 },
}

impl std::fmt::Display for CommandIssuerImportRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyRows { count } => {
                write!(
                    f,
                    "COMMAND_ISSUER_CARDINALITY: payload contains {count} rows"
                )
            }
            Self::OwnerMismatch { expected, actual } => write!(
                f,
                "COMMAND_ISSUER_OWNER_MISMATCH: expected Character {expected}, found {actual}"
            ),
            Self::DestinationConflict { character_guid } => write!(
                f,
                "COMMAND_ISSUER_CONFLICT: destination already has Character {character_guid}"
            ),
        }
    }
}

pub(crate) fn admit_command_issuer_import(
    character_guid: u64,
    rows: &[PartyCommandIssuer],
    destination_exists: bool,
) -> Result<(), CommandIssuerImportRefusal> {
    if rows.len() > 1 {
        return Err(CommandIssuerImportRefusal::TooManyRows { count: rows.len() });
    }
    if let Some(row) = rows.first() {
        if row.character_guid != character_guid {
            return Err(CommandIssuerImportRefusal::OwnerMismatch {
                expected: character_guid,
                actual: row.character_guid,
            });
        }
    }
    if destination_exists {
        return Err(CommandIssuerImportRefusal::DestinationConflict { character_guid });
    }
    Ok(())
}

pub enum RowIo<'a> {
    Export(&'a mut Vec<u8>, &'a mut Result<(), String>),
    Import(&'a [u8], &'a mut Result<(), String>),
}

// The import caller must clear existing rows before inserting this table's payload.
pub(crate) fn move_rows<C, R>(
    ctx: &C,
    io: &mut RowIo<'_>,
    export: impl FnOnce() -> Vec<R>,
    insert: impl Fn(&C, R),
) where
    R: spacetimedb::SpacetimeType
        + spacetimedb::sats::Serialize
        + for<'de> spacetimedb::sats::Deserialize<'de>,
{
    match io {
        RowIo::Export(out, outcome) => match encode_rows(export()) {
            Ok(bytes) => **out = bytes,
            Err(error) => {
                if outcome.is_ok() {
                    **outcome = Err(error);
                }
            }
        },
        RowIo::Import(bytes, outcome) => {
            for r in decode_rows::<R>(bytes, outcome) {
                insert(ctx, r);
            }
        }
    }
}

pub(crate) fn encode_rows<R>(rows: Vec<R>) -> Result<Vec<u8>, String>
where
    R: spacetimedb::SpacetimeType + spacetimedb::sats::Serialize,
{
    spacetimedb::sats::bsatn::to_vec(&rows).map_err(|e| format!("cannot serialize rows: {e}"))
}

pub(crate) fn decode_rows<R>(bytes: &[u8], outcome: &mut Result<(), String>) -> Vec<R>
where
    R: spacetimedb::SpacetimeType + for<'de> spacetimedb::sats::Deserialize<'de>,
{
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut remaining = bytes;
    match spacetimedb::sats::bsatn::from_reader::<Vec<R>>(&mut remaining) {
        Ok(rows) if remaining.is_empty() => rows,
        Ok(_) => {
            if outcome.is_ok() {
                *outcome = Err("arriving rows contain trailing bytes".to_owned());
            }
            Vec::new()
        }
        Err(e) => {
            if outcome.is_ok() {
                *outcome = Err(format!("cannot deserialize arriving rows: {e}"));
            }
            Vec::new()
        }
    }
}

pub(crate) fn not_transported(io: &mut RowIo<'_>) {
    match io {
        RowIo::Export(out, _) => out.clear(),
        RowIo::Import(..) => {}
    }
}

pub(crate) type TransportArm<'a, C> = (&'a str, fn(&C, u64, &mut RowIo<'_>));

pub(crate) fn export_rows_via<C>(
    ctx: &C,
    character_guid: u64,
    arms: &[TransportArm<'_, C>],
) -> Result<Vec<TableRows>, String> {
    let mut out = Vec::new();
    for (table, mover) in arms {
        if MANIFEST_EXCLUDE.contains(table) {
            continue;
        }
        let mut rows = Vec::new();
        let mut outcome = Ok(());
        mover(
            ctx,
            character_guid,
            &mut RowIo::Export(&mut rows, &mut outcome),
        );
        outcome.map_err(|e| format!("{table}: {e}"))?;
        out.push(TableRows {
            table: (*table).to_string(),
            rows,
        });
    }
    Ok(out)
}

// Optional item state follows the item GUID. Older blobs have no such entry.
const ENCHANTMENTS: &str = "game_temporary_enchantment";

fn append_enchantments(
    payload: &mut Vec<TableRows>,
    mut rows: Vec<TemporaryEnchantment>,
) -> Result<(), String> {
    if rows.is_empty() {
        return Ok(());
    }
    // The source scheduler may have parked this row while the player was offline.
    for row in &mut rows {
        row.scheduled_id = 0;
        row.scheduled_at = spacetimedb::ScheduleAt::Time(row.expires_at);
    }
    payload.push(TableRows {
        table: ENCHANTMENTS.into(),
        rows: encode_rows(rows)?,
    });
    Ok(())
}

fn take_enchantments(payload: &mut Vec<TableRows>) -> Result<Vec<TemporaryEnchantment>, String> {
    let Some(index) = payload.iter().position(|entry| entry.table == ENCHANTMENTS) else {
        return Ok(Vec::new());
    };
    let mut outcome = Ok(());
    let rows = decode_rows(&payload.remove(index).rows, &mut outcome);
    outcome?;
    Ok(rows)
}

pub(crate) fn export_rows(
    ctx: &ReducerContext,
    character_guid: u64,
) -> Result<Vec<TableRows>, String> {
    let mut payload = export_rows_via(ctx, character_guid, crate::CHARACTER_OWNED_TRANSFERS)?;
    let enchantments: Vec<_> = ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(character_guid)
        .filter_map(|item| crate::items::temporary_enchantment(ctx, item.guid))
        .collect();
    append_enchantments(&mut payload, enchantments)?;
    super::item_loot::export(ctx, character_guid, &mut payload)?;
    super::mail_text::export(ctx, &mut payload)?;
    super::mail_dynflags::export(ctx, &mut payload)?;
    legacy_item_rows::mark_current(&mut payload);
    Ok(payload)
}

pub(crate) fn import_rows_via<C>(
    ctx: &C,
    character_guid: u64,
    payload: &[TableRows],
    arms: &[TransportArm<'_, C>],
) -> Result<(), String> {
    // Check full payload coverage before applying any rows.
    let missing: Vec<&str> = arms
        .iter()
        .map(|(table, _)| *table)
        .filter(|table| !MANIFEST_EXCLUDE.contains(table))
        .filter(|table| !payload.iter().any(|entry| entry.table == *table))
        .collect();
    if !missing.is_empty() {
        log::error!(
            "transfer import: arriving payload is MISSING {} manifest table(s) for character \
             {character_guid}: {} — refusing the import so the source copy survives",
            missing.len(),
            missing.join(", ")
        );
        return Err(format!(
            "arriving payload does not carry manifest table(s) {} which this shard expects — \
             refusing a partial import",
            missing.join(", ")
        ));
    }
    for entry in payload {
        let Some((_, mover)) = arms.iter().find(|(t, _)| *t == entry.table) else {
            return Err(format!(
                "arriving payload names table {} which this shard has no transport arm for — \
                 refusing a partial import",
                entry.table
            ));
        };
        let mut outcome = Ok(());
        mover(
            ctx,
            character_guid,
            &mut RowIo::Import(&entry.rows, &mut outcome),
        );
        outcome.map_err(|e| format!("table {}: {e}", entry.table))?;
    }
    Ok(())
}

pub(crate) fn import_rows(
    ctx: &ReducerContext,
    character_guid: u64,
    payload: &[TableRows],
) -> Result<(), String> {
    let mut payload = legacy_item_rows::prepare(payload)?;
    super::mail_text::import(ctx, &mut payload)?;
    super::mail_dynflags::import(ctx, &mut payload)?;
    let mut guids = std::collections::BTreeSet::new();
    if let Some(entry) = payload
        .iter()
        .find(|entry| entry.table == "game_party_command_issuer")
    {
        let mut outcome = Ok(());
        let rows = decode_rows::<PartyCommandIssuer>(&entry.rows, &mut outcome);
        outcome?;
        admit_command_issuer_import(
            character_guid,
            &rows,
            ctx.db
                .game_party_command_issuer()
                .character_guid()
                .find(character_guid)
                .is_some(),
        )
        .map_err(|refusal| refusal.to_string())?;
    }
    if let Some(entry) = payload
        .iter()
        .find(|entry| entry.table == "game_item_instance")
    {
        let mut outcome = Ok(());
        let rows = decode_rows::<ItemInstance>(&entry.rows, &mut outcome);
        outcome?;
        for row in rows {
            if row.owner_guid != character_guid {
                return Err(format!(
                    "ITEM_GUID_OWNER_MISMATCH: item {} belongs to Character {}",
                    row.guid, row.owner_guid
                ));
            }
            if !guids.insert(row.guid) || item_guid_exists(ctx, row.guid) {
                return Err(format!(
                    "ITEM_GUID_CONFLICT: item {} for Character {character_guid}",
                    row.guid
                ));
            }
        }
    }
    admit_buyback_import(ctx, character_guid, &payload, &mut guids)?;
    if let Some(entry) = payload
        .iter()
        .find(|entry| entry.table == "game_party_command_receipt")
    {
        let mut outcome = Ok(());
        let rows = decode_rows::<PartyCommandReceipt>(&entry.rows, &mut outcome);
        outcome?;
        let current_count = ctx
            .db
            .game_party_command_receipt()
            .by_bot()
            .filter(&character_guid)
            .take(crate::bridge::RECEIPT_CAPACITY + 1)
            .count();
        if rows.len() > crate::bridge::RECEIPT_CAPACITY
            || current_count.saturating_add(rows.len()) > crate::bridge::RECEIPT_CAPACITY
        {
            return Err(format!(
                "COMMAND_RECEIPT_CAPACITY: Character {character_guid} has {current_count} local and {} arriving receipts",
                rows.len()
            ));
        }
        let mut keys = std::collections::BTreeSet::new();
        for row in rows {
            if row.bot_guid != character_guid {
                return Err(format!(
                    "COMMAND_RECEIPT_OWNER_MISMATCH: receipt {} belongs to Character {}",
                    row.receipt_key, row.bot_guid
                ));
            }
            if !keys.insert(row.receipt_key.clone())
                || ctx
                    .db
                    .game_party_command_receipt()
                    .receipt_key()
                    .find(&row.receipt_key)
                    .is_some()
            {
                return Err(format!(
                    "COMMAND_RECEIPT_KEY_CONFLICT: receipt {} for Character {character_guid}",
                    row.receipt_key
                ));
            }
        }
    }
    let enchantments = take_enchantments(&mut payload)?;
    let loot = super::item_loot::take(&mut payload);
    import_rows_via(
        ctx,
        character_guid,
        &payload,
        crate::CHARACTER_OWNED_TRANSFERS,
    )?;
    for row in enchantments {
        temporary_enchantment::restore_transferred(ctx, character_guid, row)?;
    }
    if let Some(loot) = loot {
        super::item_loot::import(ctx, character_guid, &guids, loot)?;
    }
    Ok(())
}

fn admit_buyback_import(
    ctx: &ReducerContext,
    character_guid: u64,
    payload: &[TableRows],
    guids: &mut std::collections::BTreeSet<u64>,
) -> Result<(), String> {
    let mut has_buyback = false;
    if let Some(entry) = payload
        .iter()
        .find(|entry| entry.table == "game_buyback_item")
    {
        let mut outcome = Ok(());
        let rows = decode_rows::<BuybackItem>(&entry.rows, &mut outcome);
        outcome?;
        let mut slots = std::collections::BTreeSet::new();
        for row in rows {
            has_buyback = true;
            if row.character_guid != character_guid
                || row.item.owner_guid != character_guid
                || row.item_guid != row.item.guid
                || row.item.slot != u8::MAX
                || !(69..81).contains(&row.slot)
                || !slots.insert(row.slot)
            {
                return Err(format!(
                    "BUYBACK_ITEM_INVALID: item {} for Character {character_guid}",
                    row.item_guid
                ));
            }
            if !guids.insert(row.item_guid) || item_guid_exists(ctx, row.item_guid) {
                return Err(format!(
                    "ITEM_GUID_CONFLICT: item {} for Character {character_guid}",
                    row.item_guid
                ));
            }
        }
    }
    if let Some(entry) = payload
        .iter()
        .find(|entry| entry.table == "game_buyback_state")
    {
        let mut outcome = Ok(());
        let states = decode_rows::<BuybackState>(&entry.rows, &mut outcome);
        outcome?;
        if states.len() > 1
            || (has_buyback && states.is_empty())
            || states.iter().any(|row| {
                row.character_guid != character_guid || !(69..81).contains(&row.current_slot)
            })
        {
            return Err(format!("BUYBACK_STATE_INVALID: Character {character_guid}"));
        }
    }
    Ok(())
}

#[derive(SpacetimeType, Clone, Debug, PartialEq)]
pub struct ExportBlob {
    pub transfer_id: u64,
    pub character_guid: u64,
    // Includes post-freeze credits absent from character_row.money.
    pub money: u32,
    pub manifest: Vec<ManifestEntry>,
    pub dest_map_id: u32,
    pub dest_instance_id: u64,
    pub dest_x: f32,
    pub dest_y: f32,
    pub dest_z: f32,
    pub dest_o: f32,
    pub character_row: Vec<u8>,
    pub payload: Vec<TableRows>,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub(crate) struct Destination {
    pub map_id: u32,
    pub instance_id: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub o: f32,
}

impl TransferOut {
    pub(crate) fn destination(&self) -> Destination {
        Destination {
            map_id: self.dest_map_id,
            instance_id: self.dest_instance_id,
            x: self.dest_x,
            y: self.dest_y,
            z: self.dest_z,
            o: self.dest_o,
        }
    }
}

impl ExportBlob {
    pub(crate) fn destination(&self) -> Destination {
        Destination {
            map_id: self.dest_map_id,
            instance_id: self.dest_instance_id,
            x: self.dest_x,
            y: self.dest_y,
            z: self.dest_z,
            o: self.dest_o,
        }
    }
}

impl crate::character::Character {
    pub(crate) fn relocate(&mut self, dest: Destination) {
        self.map_id = dest.map_id;
        self.pending_instance_id = dest.instance_id;
        self.x = dest.x;
        self.y = dest.y;
        self.z = dest.z;
        self.orientation = dest.o;
    }
}

pub(crate) fn decode_blob(transfer_id: u64, bytes: &[u8]) -> Result<ExportBlob, String> {
    spacetimedb::sats::bsatn::from_slice(bytes)
        .map_err(|e| format!("transfer {transfer_id}: corrupt export blob: {e}"))
}

// Defaults for older rows ending before `watched_faction_index`, `rest_state`, `drunk_value`,
// `hide_equipment_flags`, `pvp_flagged`, `pvp_desired`, `form_power`, `level_played_start_secs`,
// `last_respec_secs`, `rename_required`, the bind area and rest fraction, typed power pools, or
// `saved_at_micros`.
const CHARACTER_ROW_SUFFIX: [&[u8]; 13] = [
    &[0xFF, 0xFF, 0xFF, 0xFF],
    &[0],
    &[0, 0],
    &[0, 0, 0, 0],
    &[0],
    &[0],
    &[0, 0, 0, 0],
    &[0, 0, 0, 0],
    &[0; 8],
    &[0],
    &[0; 8],
    &[255, 0, 0, 0, 0],
    &[0; 8],
];

pub(crate) fn decode_character_row(
    transfer_id: u64,
    bytes: &[u8],
) -> Result<crate::character::Character, String> {
    let decode = |row: &[u8]| {
        let mut remaining = row;
        let character =
            spacetimedb::sats::bsatn::from_reader::<crate::character::Character>(&mut remaining)
                .map_err(|e| e.to_string())?;
        if remaining.is_empty() {
            Ok(character)
        } else {
            Err("trailing bytes".to_string())
        }
    };
    let current = decode(bytes);
    if current.is_ok() {
        return current;
    }
    for first_missing in (0..CHARACTER_ROW_SUFFIX.len()).rev() {
        let suffix = CHARACTER_ROW_SUFFIX[first_missing..].concat();
        let upgraded = [bytes, suffix.as_slice()].concat();
        if let Ok(character) = decode(&upgraded) {
            return Ok(character);
        }
    }
    current.map_err(|reason| {
        format!("transfer {transfer_id}: cannot decode the arriving character row: {reason}")
    })
}

// Keep each compatibility entry until every Shard can export that table.
pub(crate) const TRANSFER_TABLES_OLD_BLOBS_MAY_LACK: &[&str] = &[
    "game_auction_bid_hold",
    "game_auction_hold",
    "game_battleground_entry_point",
    "game_buyback_item",
    "game_buyback_state",
    "game_character_account_data",
    "game_character_away",
    "game_character_client_state",
    "game_character_death",
    "game_character_honor",
    "game_character_login_redirect",
    "game_character_quest_delivery",
    "game_character_quest_log",
    "game_character_quest_retake",
    "game_character_regeneration",
    "game_character_stable",
    "game_character_whisper_restriction",
    "game_character_xp_rate",
    "game_city_protector",
    "game_contested_pvp_timer",
    "game_corpse",
    "game_current_summon",
    "game_delayed_spell_action",
    "game_dire_maul_visit",
    "game_disconnected_character",
    "game_dreadsteed_ritual",
    "game_drunk_sobering",
    "game_elevator_passenger",
    "game_fatigue_state",
    "game_global_cooldown",
    "game_gm_ticket",
    "game_gm_ticket_cursor",
    "game_gm_ticket_listener",
    "game_gm_ticket_review",
    "game_group_join_reset",
    "game_group_target_icon",
    "game_group_transfer_roster",
    "game_guild_fee_hold",
    "game_havenfire",
    "game_honor_damage",
    "game_hunter_pet_aura",
    "game_instance_entry",
    "game_instance_removal",
    "game_item_dynflags",
    "game_item_lifetime",
    "game_item_spell_charges",
    "game_loot_money",
    "game_magma_state",
    "game_pet_bar",
    "game_pet_state",
    "game_pvp_countdown_pause",
    "game_quest_reward_spell",
    "game_quest_share",
    "game_raid_lockout",
    "game_reputation_session",
    "game_resurrect_request",
    "game_saved_passenger",
    "game_school_lockout",
    "game_spell_cd",
    "game_spirit_release_timer",
    "game_world_object_mask",
];

// The previous release still exports these with no rows; see docs/danger-zones.md#removing-a-table.
pub(crate) const TRANSFER_TABLES_DROPPED: &[&str] = &["game_duel_event", "game_mail_delivery"];

pub(crate) fn check_manifest(transfer_id: u64, arriving: &[ManifestEntry]) -> Result<(), String> {
    let arriving: Vec<ManifestEntry> = arriving
        .iter()
        .filter(|entry| !TRANSFER_TABLES_DROPPED.contains(&entry.table.as_str()))
        .cloned()
        .collect();
    let mine = manifest();
    let named = |table: &str| arriving.iter().any(|entry| entry.table == table);
    let expected: Vec<ManifestEntry> = mine
        .iter()
        .filter(|entry| {
            named(&entry.table)
                || !TRANSFER_TABLES_OLD_BLOBS_MAY_LACK.contains(&entry.table.as_str())
        })
        .cloned()
        .collect();
    if arriving != expected {
        return Err(format!(
            "transfer {transfer_id}: manifest mismatch — source exported {} character-owned tables, \
             this shard knows {}",
            arriving.len(),
            mine.len()
        ));
    }
    Ok(())
}

/// `Err` when the payload carries rows for a table this build dropped.
pub(crate) fn payload_for_this_build(
    arriving: &[ManifestEntry],
    payload: &[TableRows],
) -> Result<Vec<TableRows>, String> {
    let mut complete = Vec::with_capacity(payload.len());
    for entry in payload {
        if !TRANSFER_TABLES_DROPPED.contains(&entry.table.as_str()) {
            complete.push(entry.clone());
        } else if !entry.rows.is_empty() {
            return Err(format!(
                "arriving payload carries rows for {}, which this shard no longer declares",
                entry.table
            ));
        }
    }
    for table in TRANSFER_TABLES_OLD_BLOBS_MAY_LACK {
        if !arriving.iter().any(|entry| entry.table == *table)
            && !payload.iter().any(|entry| entry.table == *table)
        {
            complete.push(TableRows {
                table: (*table).to_owned(),
                rows: Vec::new(),
            });
        }
    }
    Ok(complete)
}

pub(crate) fn build_export_blob(
    transfer_id: u64,
    character: &crate::character::Character,
    dest: Destination,
    payload: Vec<TableRows>,
) -> Result<ExportBlob, String> {
    let character_row = spacetimedb::sats::bsatn::to_vec(&character)
        .map_err(|e| format!("transfer {transfer_id}: cannot serialize the character row: {e}"))?;
    Ok(ExportBlob {
        transfer_id,
        character_guid: character.guid,
        money: character.money,
        manifest: manifest(),
        dest_map_id: dest.map_id,
        dest_instance_id: dest.instance_id,
        dest_x: dest.x,
        dest_y: dest.y,
        dest_z: dest.z,
        dest_o: dest.o,
        character_row,
        payload,
    })
}

pub(crate) fn manifest() -> Vec<ManifestEntry> {
    crate::CHARACTER_OWNED_TABLES
        .iter()
        .filter(|t| !MANIFEST_EXCLUDE.contains(t))
        .map(|t| ManifestEntry {
            table: (*t).to_string(),
            hot: HOT_TABLES.contains(t),
        })
        .collect()
}

#[test]
fn a_transferred_temporary_enchantment_keeps_its_charges_and_absolute_deadline() {
    use spacetimedb::{ScheduleAt, Timestamp};
    let expires_at = Timestamp::from_micros_since_unix_epoch(9_500_000);
    let row = TemporaryEnchantment {
        scheduled_id: 91,
        scheduled_at: ScheduleAt::Time(Timestamp::from_micros_since_unix_epoch(99_000_000)),
        item_guid: 37,
        enchant_id: 8,
        expires_at,
        charges: 4,
        duration_ms: 60_000,
    };
    let mut payload = Vec::new();
    append_enchantments(&mut payload, vec![row]).unwrap();
    legacy_item_rows::mark_current(&mut payload);
    let mut payload = legacy_item_rows::prepare(&payload).unwrap();
    let rows = take_enchantments(&mut payload).unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.scheduled_id, 0);
    assert!(matches!(row.scheduled_at, ScheduleAt::Time(at) if at == expires_at));
    assert_eq!((row.item_guid, row.enchant_id, row.charges), (37, 8, 4));
    assert_eq!(row.duration_ms, 60_000);
    assert_eq!(
        row.remaining_ms(Timestamp::from_micros_since_unix_epoch(5_000_000)),
        4_500
    );
    assert!(payload.is_empty());
    assert!(take_enchantments(&mut payload).unwrap().is_empty());
}
