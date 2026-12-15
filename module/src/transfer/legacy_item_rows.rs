use std::collections::BTreeSet;

use spacetimedb::{Identity, SpacetimeType, Timestamp};

use super::TableRows;
use crate::creatures::pet_spell::{LegacyPetBar, PetBar};
use crate::creatures::pet_training::{LegacyPetState, PetState};
use crate::loot::LootMoney;
use crate::mail::Mail;
use crate::mail_escrow::MailEscrow;
use crate::pvp::PvpCountdownPause;
use crate::spell::spellbook::PlayerSpell;
use crate::spell::tables::SpellCd;
use crate::{BuybackEntry, HunterPet, ItemInstance};

const FORMATS: &[(&str, &str)] = &[
    ("game_player_spell", "game_player_spell@inactive-1"),
    ("game_spell_cd", "game_spell_cd@item-id-1"),
    ("game_loot_money", "game_loot_money@disenchant-1"),
    (
        "game_pvp_countdown_pause",
        "game_pvp_countdown_pause@in-enforced-zone-1",
    ),
    ("game_item_instance", "game_item_instance@bank-position-1"),
    ("game_item_dynflags", "game_item_dynflags@crafter-1"),
    ("game_mail_dynflags", "game_mail_dynflags@crafter-1"),
    (
        "game_character_buyback",
        "game_character_buyback@random-property-1",
    ),
    ("game_mail", "game_mail@letter-text-1"),
    ("game_mail_escrow", "game_mail_escrow@letter-text-1"),
    ("game_auction_hold", "game_auction_hold@letter-text-1"),
    ("game_hunter_pet", "game_hunter_pet@tame-spell-1"),
    ("game_pet_state", "game_pet_state@training-points-1"),
    ("game_pet_bar", "game_pet_bar@cooldowns-1"),
    ("game_aura", "game_aura@modifier-mask-1"),
    ("game_raid_lockout", "game_raid_lockout@host-1"),
];
const RANDOM_PROPERTY_ITEM_INSTANCE: &str = "game_item_instance@random-property-1";
const RANDOM_PROPERTY_MAIL: &str = "game_mail@random-property-1";
const MAIL_HEADER_MAIL: &str = "game_mail@mail-header-1";
const PRESENCE_HUNTER_PET: &str = "game_hunter_pet@presence-1";

// Older Modules refuse these payload tags before applying rows.
pub(super) fn mark_current(payload: &mut [TableRows]) {
    for entry in payload {
        if let Some((_, tagged)) = FORMATS.iter().find(|(table, _)| *table == entry.table) {
            entry.table = (*tagged).to_owned();
        }
    }
}

// Table defaults do not rewrite Escrow bytes; choose the old codec by tag, never by decode failure.
pub(super) fn prepare(payload: &[TableRows]) -> Result<Vec<TableRows>, String> {
    let mut seen = BTreeSet::new();
    let mut prepared = Vec::with_capacity(payload.len());
    for entry in payload {
        let mut entry = entry.clone();
        if let Some((table, _)) = FORMATS.iter().find(|(_, tagged)| *tagged == entry.table) {
            entry.table = (*table).to_owned();
        } else if entry.table == RANDOM_PROPERTY_MAIL {
            entry.rows = upgrade::<RandomPropertyMail, Mail>(&entry.rows)
                .map_err(|error| format!("table {}: {error}", entry.table))?;
            entry.table = "game_mail".to_owned();
        } else if entry.table == MAIL_HEADER_MAIL {
            entry.rows = upgrade::<MailHeaderMail, Mail>(&entry.rows)
                .map_err(|error| format!("table {}: {error}", entry.table))?;
            entry.table = "game_mail".to_owned();
        } else if entry.table == "game_hunter_pet@stable-slot-1" {
            entry.rows = upgrade::<StableHunterPet, HunterPet>(&entry.rows)
                .map_err(|error| format!("table {}: {error}", entry.table))?;
            entry.table = "game_hunter_pet".to_owned();
        } else if entry.table == PRESENCE_HUNTER_PET {
            entry.rows = upgrade::<PresenceHunterPet, HunterPet>(&entry.rows)
                .map_err(|error| format!("table {}: {error}", entry.table))?;
            entry.table = "game_hunter_pet".to_owned();
        } else if entry.table == "game_item_instance@item-text-1" {
            entry.rows = upgrade::<crate::items::StoredItem, ItemInstance>(&entry.rows)
                .map_err(|error| format!("table {}: {error}", entry.table))?;
            entry.table = "game_item_instance".to_owned();
        } else if entry.table == RANDOM_PROPERTY_ITEM_INSTANCE {
            entry.rows = upgrade::<RandomPropertyItemInstance, ItemInstance>(&entry.rows)
                .map_err(|error| format!("table {}: {error}", entry.table))?;
            entry.table = "game_item_instance".to_owned();
        } else {
            entry.rows = match entry.table.as_str() {
                "game_item_instance" => upgrade::<LegacyItemInstance, ItemInstance>(&entry.rows),
                "game_character_buyback" => {
                    upgrade::<LegacyBuybackEntry, BuybackEntry>(&entry.rows)
                }
                "game_item_dynflags" => {
                    upgrade::<LegacyItemFlags, crate::items::dynflags::ItemDynFlags>(&entry.rows)
                }
                "game_mail_dynflags" => {
                    upgrade::<LegacyMailFlags, crate::mail::MailDynFlags>(&entry.rows)
                }
                "game_mail" => upgrade::<LegacyMail, Mail>(&entry.rows),
                "game_mail_escrow" => upgrade::<RewardHeaderMailEscrow, MailEscrow>(&entry.rows),
                "game_pet_state" => upgrade::<LegacyPetState, PetState>(&entry.rows),
                "game_pet_bar" => upgrade::<LegacyPetBar, PetBar>(&entry.rows),
                "game_hunter_pet" => upgrade::<LegacyHunterPet, HunterPet>(&entry.rows),
                "game_raid_lockout" => {
                    upgrade::<LegacyRaidLockout, crate::raid_lockout::RaidLockout>(&entry.rows)
                }
                "game_aura" => {
                    upgrade::<crate::spell::tables::LegacyAura, crate::Aura>(&entry.rows)
                }
                "game_player_spell" => upgrade::<LegacyPlayerSpell, PlayerSpell>(&entry.rows),
                "game_spell_cd" => upgrade::<LegacySpellCd, SpellCd>(&entry.rows),
                "game_loot_money" => upgrade::<LegacyLootMoney, LootMoney>(&entry.rows),
                "game_pvp_countdown_pause" => {
                    upgrade::<LegacyPvpCountdownPause, PvpCountdownPause>(&entry.rows)
                }
                _ => Ok(entry.rows),
            }
            .map_err(|error| format!("table {}: {error}", entry.table))?;
        }
        if !seen.insert(entry.table.clone()) {
            return Err(format!("arriving payload repeats table {}", entry.table));
        }
        prepared.push(entry);
    }
    Ok(prepared)
}

fn upgrade<Old, Current>(bytes: &[u8]) -> Result<Vec<u8>, String>
where
    Old: for<'de> spacetimedb::sats::Deserialize<'de>,
    Current: From<Old> + spacetimedb::sats::Serialize,
{
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut remaining = bytes;
    let rows: Vec<Old> = spacetimedb::sats::bsatn::from_reader(&mut remaining)
        .map_err(|error| format!("cannot decode legacy item rows: {error}"))?;
    if !remaining.is_empty() {
        return Err("legacy item rows contain trailing bytes".to_owned());
    }
    let rows: Vec<Current> = rows.into_iter().map(Current::from).collect();
    spacetimedb::sats::bsatn::to_vec(&rows)
        .map_err(|error| format!("cannot encode upgraded item rows: {error}"))
}

// These exact row shapes decode already persisted Escrow bytes.
#[derive(SpacetimeType)]
struct LegacyPlayerSpell {
    id: u64,
    character_guid: u64,
    retired_identity: Identity,
    spell_id: u32,
}

impl From<LegacyPlayerSpell> for PlayerSpell {
    fn from(row: LegacyPlayerSpell) -> Self {
        Self {
            id: row.id,
            character_guid: row.character_guid,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            spell_id: row.spell_id,
            inactive: false,
        }
    }
}

#[derive(SpacetimeType)]
struct LegacySpellCd {
    id: u64,
    caster_guid: u64,
    spell_id: u32,
    ready_at: Timestamp,
    category: u32,
    category_ready_micros: i64,
}

impl From<LegacySpellCd> for SpellCd {
    fn from(row: LegacySpellCd) -> Self {
        Self {
            id: row.id,
            caster_guid: row.caster_guid,
            spell_id: row.spell_id,
            ready_at: row.ready_at,
            category: row.category,
            category_ready_micros: row.category_ready_micros,
            held_spell_ready_micros: 0,
            item_id: 0,
        }
    }
}

#[derive(SpacetimeType)]
struct LegacyLootMoney {
    source_guid: u64,
    owner_guid: u64,
    money: u32,
}

impl From<LegacyLootMoney> for LootMoney {
    fn from(row: LegacyLootMoney) -> Self {
        Self {
            source_guid: row.source_guid,
            owner_guid: row.owner_guid,
            money: row.money,
            disenchant: false,
        }
    }
}

#[derive(SpacetimeType)]
struct LegacyPvpCountdownPause {
    character_guid: u64,
    remaining_ms: u64,
}

impl From<LegacyPvpCountdownPause> for PvpCountdownPause {
    fn from(row: LegacyPvpCountdownPause) -> Self {
        Self {
            character_guid: row.character_guid,
            remaining_ms: row.remaining_ms,
            in_enforced_zone: false,
        }
    }
}

#[derive(SpacetimeType)]
struct LegacyRaidLockout {
    id: u64,
    character_guid: u64,
    map_id: u32,
    instance_id: u64,
    reset_at_micros: i64,
}

impl From<LegacyRaidLockout> for crate::raid_lockout::RaidLockout {
    fn from(row: LegacyRaidLockout) -> Self {
        Self {
            id: row.id,
            character_guid: row.character_guid,
            map_id: row.map_id,
            instance_id: row.instance_id,
            reset_at_micros: row.reset_at_micros,
            world: None,
        }
    }
}

#[derive(SpacetimeType)]
struct LegacyItemInstance {
    guid: u64,
    entry: u32,
    owner_identity: Identity,
    owner_guid: u64,
    slot: u8,
    stack_count: u32,
    durability: u32,
    created_at: Timestamp,
    enchant_id: u32,
    soulbound: bool,
}

impl From<LegacyItemInstance> for ItemInstance {
    fn from(row: LegacyItemInstance) -> Self {
        Self {
            guid: row.guid,
            entry: row.entry,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            owner_guid: row.owner_guid,
            slot: row.slot,
            stack_count: row.stack_count,
            durability: row.durability,
            created_at: row.created_at,
            enchant_id: row.enchant_id,
            soulbound: row.soulbound,
            random_property_id: 0,
            bank_position: 0,
            item_text_id: 0,
        }
    }
}

#[derive(SpacetimeType)]
struct RandomPropertyItemInstance {
    guid: u64,
    entry: u32,
    owner_identity: Identity,
    owner_guid: u64,
    slot: u8,
    stack_count: u32,
    durability: u32,
    created_at: Timestamp,
    enchant_id: u32,
    soulbound: bool,
    random_property_id: u32,
}

impl From<RandomPropertyItemInstance> for ItemInstance {
    fn from(row: RandomPropertyItemInstance) -> Self {
        Self {
            guid: row.guid,
            entry: row.entry,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            owner_guid: row.owner_guid,
            slot: row.slot,
            stack_count: row.stack_count,
            durability: row.durability,
            created_at: row.created_at,
            enchant_id: row.enchant_id,
            soulbound: row.soulbound,
            random_property_id: row.random_property_id,
            bank_position: 0,
            item_text_id: 0,
        }
    }
}

#[derive(SpacetimeType)]
struct LegacyBuybackEntry {
    id: u64,
    player_guid: u64,
    item_entry: u32,
    stack_count: u32,
    price: u32,
    soulbound: bool,
}

impl From<LegacyBuybackEntry> for BuybackEntry {
    fn from(row: LegacyBuybackEntry) -> Self {
        Self {
            id: row.id,
            player_guid: row.player_guid,
            item_entry: row.item_entry,
            stack_count: row.stack_count,
            price: row.price,
            soulbound: row.soulbound,
            random_property_id: 0,
        }
    }
}

#[derive(SpacetimeType)]
struct LegacyMail {
    id: u64,
    recipient_guid: u64,
    sender_guid: u64,
    subject: String,
    body: String,
    item_entry: u32,
    item_stack_count: u32,
    item_durability: u32,
    item_enchant_id: u32,
    item_soulbound: bool,
    money: u32,
    cod: u32,
    was_read: bool,
    created_at: Timestamp,
}

impl From<LegacyMail> for Mail {
    fn from(row: LegacyMail) -> Self {
        RandomPropertyMail {
            id: row.id,
            recipient_guid: row.recipient_guid,
            sender_guid: row.sender_guid,
            subject: row.subject,
            body: row.body,
            item_entry: row.item_entry,
            item_stack_count: row.item_stack_count,
            item_durability: row.item_durability,
            item_enchant_id: row.item_enchant_id,
            item_soulbound: row.item_soulbound,
            money: row.money,
            cod: row.cod,
            was_read: row.was_read,
            created_at: row.created_at,
            random_property_id: 0,
        }
        .into()
    }
}

#[derive(SpacetimeType)]
struct RandomPropertyMail {
    id: u64,
    recipient_guid: u64,
    sender_guid: u64,
    subject: String,
    body: String,
    item_entry: u32,
    item_stack_count: u32,
    item_durability: u32,
    item_enchant_id: u32,
    item_soulbound: bool,
    money: u32,
    cod: u32,
    was_read: bool,
    created_at: Timestamp,
    random_property_id: u32,
}

impl From<RandomPropertyMail> for Mail {
    fn from(row: RandomPropertyMail) -> Self {
        MailHeaderMail {
            id: row.id,
            recipient_guid: row.recipient_guid,
            sender_guid: row.sender_guid,
            subject: row.subject,
            body: row.body,
            item_entry: row.item_entry,
            item_stack_count: row.item_stack_count,
            item_durability: row.item_durability,
            item_enchant_id: row.item_enchant_id,
            item_soulbound: row.item_soulbound,
            money: row.money,
            cod: row.cod,
            was_read: row.was_read,
            created_at: row.created_at,
            random_property_id: row.random_property_id,
            sender_kind: 0,
            sender_entry: 0,
            check_flags: 0,
            mail_template_id: 0,
            deliver_micros: 0,
        }
        .into()
    }
}

#[derive(SpacetimeType)]
struct MailHeaderMail {
    id: u64,
    recipient_guid: u64,
    sender_guid: u64,
    subject: String,
    body: String,
    item_entry: u32,
    item_stack_count: u32,
    item_durability: u32,
    item_enchant_id: u32,
    item_soulbound: bool,
    money: u32,
    cod: u32,
    was_read: bool,
    created_at: Timestamp,
    random_property_id: u32,
    sender_kind: u8,
    sender_entry: u32,
    check_flags: u32,
    mail_template_id: u32,
    deliver_micros: i64,
}

impl From<MailHeaderMail> for Mail {
    fn from(row: MailHeaderMail) -> Self {
        Self {
            id: row.id,
            recipient_guid: row.recipient_guid,
            sender_guid: row.sender_guid,
            subject: row.subject,
            body: row.body,
            item_entry: row.item_entry,
            item_stack_count: row.item_stack_count,
            item_durability: row.item_durability,
            item_enchant_id: row.item_enchant_id,
            item_soulbound: row.item_soulbound,
            money: row.money,
            cod: row.cod,
            was_read: row.was_read,
            created_at: row.created_at,
            random_property_id: row.random_property_id,
            sender_kind: row.sender_kind,
            sender_entry: row.sender_entry,
            check_flags: row.check_flags,
            mail_template_id: row.mail_template_id,
            deliver_micros: row.deliver_micros,
            item_text_id: 0,
        }
    }
}

#[derive(SpacetimeType)]
struct RewardHeaderMailEscrow {
    escrow_id: u64,
    sender_guid: u64,
    recipient_guid: u64,
    subject: String,
    body: String,
    money: u32,
    postage: u32,
    created_micros: i64,
    delivered: bool,
    payout: bool,
    mail_id: u64,
    item_entry: u32,
    item_stack_count: u32,
    item_durability: u32,
    item_enchant_id: u32,
    item_soulbound: bool,
    cod: u32,
    random_property_id: u32,
    delivery_delay_secs: u32,
    sender_kind: u8,
    sender_entry: u32,
    mail_template_id: u32,
}

impl From<RewardHeaderMailEscrow> for MailEscrow {
    fn from(row: RewardHeaderMailEscrow) -> Self {
        Self {
            escrow_id: row.escrow_id,
            sender_guid: row.sender_guid,
            recipient_guid: row.recipient_guid,
            subject: row.subject,
            body: row.body,
            money: row.money,
            postage: row.postage,
            created_micros: row.created_micros,
            delivered: row.delivered,
            payout: row.payout,
            mail_id: row.mail_id,
            item_entry: row.item_entry,
            item_stack_count: row.item_stack_count,
            item_durability: row.item_durability,
            item_enchant_id: row.item_enchant_id,
            item_soulbound: row.item_soulbound,
            cod: row.cod,
            random_property_id: row.random_property_id,
            delivery_delay_secs: row.delivery_delay_secs,
            sender_kind: row.sender_kind,
            sender_entry: row.sender_entry,
            mail_template_id: row.mail_template_id,
            item_text_id: 0,
        }
    }
}

#[derive(SpacetimeType)]
struct LegacyHunterPet {
    pet_id: u64,
    owner_guid: u64,
    creature_entry: u32,
    creature_family: u32,
    name: String,
    rename_allowed: bool,
    level: u32,
    pet_xp: u32,
    loyalty_level: u8,
    loyalty_progress: u32,
    happiness: u32,
    created_at: Timestamp,
    care_updated_at: Timestamp,
    loyalty_updated_at: Timestamp,
    name_timestamp: u32,
}

// A pet that travelled before `presence` arrives dismissed with no model or vitals saved.
impl From<LegacyHunterPet> for HunterPet {
    fn from(row: LegacyHunterPet) -> Self {
        PresenceHunterPet {
            pet_id: row.pet_id,
            owner_guid: row.owner_guid,
            creature_entry: row.creature_entry,
            creature_family: row.creature_family,
            name: row.name,
            rename_allowed: row.rename_allowed,
            level: row.level,
            pet_xp: row.pet_xp,
            loyalty_level: row.loyalty_level,
            loyalty_progress: row.loyalty_progress,
            happiness: row.happiness,
            created_at: row.created_at,
            care_updated_at: row.care_updated_at,
            loyalty_updated_at: row.loyalty_updated_at,
            name_timestamp: row.name_timestamp,
            presence: 0,
            display_id: 0,
            saved_health: 0,
            saved_power: 0,
        }
        .into()
    }
}

#[derive(SpacetimeType)]
struct PresenceHunterPet {
    pet_id: u64,
    owner_guid: u64,
    creature_entry: u32,
    creature_family: u32,
    name: String,
    rename_allowed: bool,
    level: u32,
    pet_xp: u32,
    loyalty_level: u8,
    loyalty_progress: u32,
    happiness: u32,
    created_at: Timestamp,
    care_updated_at: Timestamp,
    loyalty_updated_at: Timestamp,
    name_timestamp: u32,
    presence: u8,
    display_id: u32,
    saved_health: u32,
    saved_power: u32,
}

// A source without stables had only a Current Pet.
impl From<PresenceHunterPet> for HunterPet {
    fn from(row: PresenceHunterPet) -> Self {
        Self {
            pet_id: row.pet_id,
            owner_guid: row.owner_guid,
            creature_entry: row.creature_entry,
            creature_family: row.creature_family,
            name: row.name,
            rename_allowed: row.rename_allowed,
            level: row.level,
            pet_xp: row.pet_xp,
            loyalty_level: row.loyalty_level,
            loyalty_progress: row.loyalty_progress,
            happiness: row.happiness,
            created_at: row.created_at,
            care_updated_at: row.care_updated_at,
            loyalty_updated_at: row.loyalty_updated_at,
            name_timestamp: row.name_timestamp,
            presence: row.presence,
            display_id: row.display_id,
            saved_health: row.saved_health,
            saved_power: row.saved_power,
            stable_slot: crate::creatures::hunter_pet::CURRENT_PET,
            tame_spell: 0,
        }
    }
}

#[derive(SpacetimeType)]
struct StableHunterPet {
    pet_id: u64,
    owner_guid: u64,
    creature_entry: u32,
    creature_family: u32,
    name: String,
    rename_allowed: bool,
    level: u32,
    pet_xp: u32,
    loyalty_level: u8,
    loyalty_progress: u32,
    happiness: u32,
    created_at: Timestamp,
    care_updated_at: Timestamp,
    loyalty_updated_at: Timestamp,
    name_timestamp: u32,
    presence: u8,
    display_id: u32,
    saved_health: u32,
    saved_power: u32,
    stable_slot: u8,
}

// The first stable format predates saved tame spells.
impl From<StableHunterPet> for HunterPet {
    fn from(row: StableHunterPet) -> Self {
        Self {
            pet_id: row.pet_id,
            owner_guid: row.owner_guid,
            creature_entry: row.creature_entry,
            creature_family: row.creature_family,
            name: row.name,
            rename_allowed: row.rename_allowed,
            level: row.level,
            pet_xp: row.pet_xp,
            loyalty_level: row.loyalty_level,
            loyalty_progress: row.loyalty_progress,
            happiness: row.happiness,
            created_at: row.created_at,
            care_updated_at: row.care_updated_at,
            loyalty_updated_at: row.loyalty_updated_at,
            name_timestamp: row.name_timestamp,
            presence: row.presence,
            display_id: row.display_id,
            saved_health: row.saved_health,
            saved_power: row.saved_power,
            stable_slot: row.stable_slot,
            tame_spell: 0,
        }
    }
}

#[cfg(test)]
#[path = "legacy_item_rows_tests.rs"]
mod tests;

#[derive(SpacetimeType)]
struct LegacyItemFlags {
    item_guid: u64,
    owner_guid: u64,
    unlocked: bool,
    wrapped_entry: u32,
    wrapped_unlocked: bool,
    gift_creator_guid: u64,
}

impl From<LegacyItemFlags> for crate::items::dynflags::ItemDynFlags {
    fn from(row: LegacyItemFlags) -> Self {
        Self {
            item_guid: row.item_guid,
            owner_guid: row.owner_guid,
            unlocked: row.unlocked,
            wrapped_entry: row.wrapped_entry,
            wrapped_unlocked: row.wrapped_unlocked,
            gift_creator_guid: row.gift_creator_guid,
            crafter_guid: 0,
        }
    }
}

#[derive(SpacetimeType)]
struct LegacyMailFlags {
    mail_id: u64,
    dynflags: crate::items::dynflags::StoredFlags,
}

impl From<LegacyMailFlags> for crate::mail::MailDynFlags {
    fn from(row: LegacyMailFlags) -> Self {
        Self {
            mail_id: row.mail_id,
            dynflags: row.dynflags,
            crafter_guid: 0,
        }
    }
}

#[test]
fn unsigned_escrow_gifts_keep_the_wrapper_without_implying_a_crafter() {
    use spacetimedb::sats::bsatn;
    let rows = bsatn::to_vec(&vec![LegacyItemFlags {
        item_guid: 5,
        owner_guid: 6,
        unlocked: false,
        wrapped_entry: 7,
        wrapped_unlocked: true,
        gift_creator_guid: 8,
    }])
    .unwrap();
    let mut payload = prepare(&[TableRows {
        table: "game_item_dynflags".into(),
        rows,
    }])
    .unwrap();
    let flags: Vec<crate::items::dynflags::ItemDynFlags> =
        bsatn::from_slice(&payload[0].rows).unwrap();
    assert_eq!((flags[0].gift_creator_guid, flags[0].crafter_guid), (8, 0));
    mark_current(&mut payload);
    assert_eq!(prepare(&payload).unwrap()[0].rows, payload[0].rows);
}
