use std::collections::{BTreeMap, HashMap};

use anyhow::{bail, Context, Result};

use crate::plan::{MigratedPetAura, MigratedPetCooldown};
use crate::source::{ColumnType, Filter, Row, SourceDatabase, SourceKind};

use ColumnType::{Blob, Float, Integer, Text};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ban {
    Permanent,
    Until(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LegacyAccount {
    pub(crate) id: u64,
    pub(crate) username: String,
    // realmd keeps SRP6 values as big-endian hexadecimal.
    pub(crate) salt_hex: String,
    pub(crate) verifier_hex: String,
    pub(crate) gm_level: u8,
    pub(crate) ban: Option<Ban>,
    pub(crate) tutorials: Option<[u32; 8]>,
    pub(crate) sections: BTreeMap<u8, Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LegacyPosition {
    pub(crate) map: u32,
    pub(crate) zone: u32,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
    pub(crate) orientation: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LegacyItem {
    pub(crate) item_guid: u64,
    // Zero for an inventory slot, otherwise the item guid of the containing bag.
    pub(crate) bag_guid: u64,
    pub(crate) slot: u8,
    pub(crate) entry: u32,
    pub(crate) count: u32,
    pub(crate) flags: u32,
    pub(crate) enchantments: Vec<u32>,
    pub(crate) random_property_id: i64,
    pub(crate) durability: u32,
    pub(crate) text_id: u32,
    pub(crate) text: Option<String>,
    pub(crate) gift: Option<LegacyGift>,
}

/// What a wrapped Item holds, from its `character_gifts` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LegacyGift {
    pub(crate) entry: u32,
    pub(crate) flags: u32,
    pub(crate) creator: u64,
}

// MaNGOS ITEM_DYNFLAG_WRAPPED.
pub(crate) const WRAPPED_FLAG: u32 = 0x8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LegacyPet {
    pub(crate) id: u64,
    pub(crate) entry: u32,
    pub(crate) hunter: bool,
    pub(crate) slot: u32,
    pub(crate) name: String,
    pub(crate) renamed: bool,
    pub(crate) level: u32,
    pub(crate) xp: u32,
    pub(crate) loyalty: u8,
    pub(crate) loyalty_points: u32,
    pub(crate) training_points: i32,
    pub(crate) happiness: u32,
    /// Each `spell | active << 24`, as `pet_spell` holds them.
    pub(crate) spells: Vec<u32>,
    /// The ten saved bar buttons, each `action | state << 24`; empty when the saved bar is not ten.
    pub(crate) buttons: Vec<u32>,
    pub(crate) react: u8,
    /// What the pet's last untraining cost in copper, and when, in Unix seconds.
    pub(crate) untrain_cost: u32,
    pub(crate) untrained_at_secs: u64,
    pub(crate) saved_at_secs: u64,
    pub(crate) cooldowns: Vec<MigratedPetCooldown>,
    pub(crate) auras: Vec<MigratedPetAura>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LegacyGuildRank {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) rights: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LegacyGuildMember {
    pub(crate) guid: u64,
    pub(crate) rank: u32,
    pub(crate) public_note: String,
    pub(crate) officer_note: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LegacyGuild {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) leader: u64,
    pub(crate) emblem: [u32; 5],
    pub(crate) info: String,
    pub(crate) motd: String,
    pub(crate) ranks: Vec<LegacyGuildRank>,
    pub(crate) members: Vec<LegacyGuildMember>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LegacyLetter {
    pub(crate) id: u64,
    pub(crate) message_type: u8,
    pub(crate) mail_template_id: u32,
    pub(crate) sender: u64,
    pub(crate) subject: String,
    pub(crate) body: String,
    pub(crate) attachments: Vec<LegacyItem>,
    // mail_items rows whose item guid has no item_instance row.
    pub(crate) orphan_items: Vec<u64>,
    pub(crate) expire_secs: u64,
    pub(crate) deliver_secs: u64,
    pub(crate) money: u32,
    pub(crate) cod: u32,
    pub(crate) checked: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LegacySkill {
    pub(crate) skill: u32,
    pub(crate) value: u16,
    pub(crate) max: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LegacyReputation {
    pub(crate) faction: u32,
    pub(crate) standing: i32,
    pub(crate) flags: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LegacyAction {
    pub(crate) button: u8,
    pub(crate) action: u32,
    pub(crate) action_type: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LegacyQuest {
    pub(crate) quest: u32,
    pub(crate) status: u32,
    pub(crate) rewarded: bool,
    pub(crate) explored: bool,
    pub(crate) timer_secs: u64,
    pub(crate) mob_counts: [u32; 4],
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq)]
pub(crate) struct MigratedHonor {
    pub(crate) rank_points: f32,
    pub(crate) highest_rank: u8,
    pub(crate) standing: u32,
    pub(crate) last_week_honorable_kills: u32,
    pub(crate) last_week_honor: u32,
    pub(crate) stored_honorable_kills: u32,
    pub(crate) stored_dishonorable_kills: u32,
    pub(crate) days: Vec<MigratedHonorDay>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq)]
pub(crate) struct MigratedHonorDay {
    pub(crate) day: u32,
    pub(crate) honorable_kills: u32,
    pub(crate) dishonorable_kills: u32,
    pub(crate) honor: f32,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct MigratedVictim {
    pub(crate) day: u32,
    pub(crate) victim_source_guid: u64,
    pub(crate) kills: u32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MigratedTicket {
    pub(crate) category: u8,
    pub(crate) message: String,
    pub(crate) map_id: u32,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
    pub(crate) created_secs: u64,
    pub(crate) modified_secs: u64,
    pub(crate) completed: bool,
    pub(crate) response: String,
    pub(crate) comment: String,
    pub(crate) viewed: bool,
    pub(crate) escalation: u8,
    pub(crate) assigned_to: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LegacyCharacter {
    pub(crate) ticket: Option<MigratedTicket>,
    pub(crate) guid: u64,
    pub(crate) account: u64,
    pub(crate) name: String,
    pub(crate) race: u8,
    pub(crate) class: u8,
    pub(crate) gender: u8,
    pub(crate) skin: u8,
    pub(crate) face: u8,
    pub(crate) hair_style: u8,
    pub(crate) hair_color: u8,
    pub(crate) facial_hair: u8,
    pub(crate) level: u8,
    pub(crate) xp: u32,
    pub(crate) money: u32,
    pub(crate) position: LegacyPosition,
    pub(crate) on_transport: bool,
    pub(crate) online: bool,
    pub(crate) played_total_secs: u32,
    pub(crate) played_level_secs: u32,
    pub(crate) hidden_energy: u32,
    pub(crate) logout_secs: u64,
    pub(crate) logout_resting: bool,
    pub(crate) locked_for_transfer: bool,
    pub(crate) hide_equipment_flags: u32,
    pub(crate) pvp_flagged: bool,
    pub(crate) pvp_desired: bool,
    pub(crate) rest_bonus: f64,
    pub(crate) bank_bag_slots: u8,
    pub(crate) watched_faction: i64,
    pub(crate) ammo_id: u32,
    pub(crate) action_bars: u8,
    pub(crate) sections: BTreeMap<u8, Vec<u8>>,
    pub(crate) honor: MigratedHonor,
    pub(crate) victims: Vec<MigratedVictim>,
    pub(crate) taxi_mask: Vec<u32>,
    pub(crate) explored_zones: Vec<u32>,
    pub(crate) home: Option<LegacyPosition>,
    pub(crate) items: Vec<LegacyItem>,
    // Inventory rows whose item guid has no item_instance row at all.
    pub(crate) orphan_items: Vec<u64>,
    pub(crate) spells: Vec<u32>,
    pub(crate) skills: Vec<LegacySkill>,
    pub(crate) reputations: Vec<LegacyReputation>,
    pub(crate) actions: Vec<LegacyAction>,
    pub(crate) quests: Vec<LegacyQuest>,
    pub(crate) letters: Vec<LegacyLetter>,
    pub(crate) restorations: Vec<Restoration>,
    pub(crate) pets: Vec<LegacyPet>,
    pub(crate) contacts: Vec<LegacyContact>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LegacyContact {
    pub(crate) target: u64,
    pub(crate) flags: u32,
}

enum Appearance {
    Columns,
    // cmangos packs appearance and bank bag slots into the playerBytes descriptor fields.
    PlayerBytes,
}

enum CharacterFlags {
    // cmangos keeps the inn flag in its own column.
    LogoutResting,
    // vmangos keeps it in character_flags since its 2025-04-28 migration.
    CharacterFlags,
}

// vmangos CHARACTER_FLAG_* bits.
const CHARACTER_FLAG_RESTING: i64 = 0x2;
const CHARACTER_FLAG_LOCKED_FOR_TRANSFER: i64 = 0x4;
const CHARACTER_FLAG_PVP_ENABLED: i64 = 0x40;
const CHARACTER_FLAG_HIDE_HELM: i64 = 0x400;
const CHARACTER_FLAG_HIDE_CLOAK: i64 = 0x800;
const CHARACTER_FLAG_PVP_DESIRED: i64 = 0x1_0000;
const CHARACTER_FLAG_DELETED_BY_TRANSFER: i64 = 0x4_0000;

/// The saved state a source keeps in its Character flags.
#[derive(Default)]
struct SavedFlags {
    logout_resting: bool,
    locked_for_transfer: bool,
    hide_equipment_flags: u32,
    pvp_flagged: bool,
    pvp_desired: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Restoration {
    pub(crate) id: u32,
    pub(crate) recipient: u64,
    pub(crate) entry: u32,
    pub(crate) count: u32,
}

pub(crate) struct Dialect {
    deleted_items: bool,
    preferences: bool,
    honor: bool,
    appearance: Appearance,
    character_flags: CharacterFlags,
    taxi_mask: &'static str,
    played_total: &'static str,
    played_level: &'static str,
    transport_guid: &'static str,
    watched_faction: &'static str,
    ammo_id: &'static str,
    action_bars: &'static str,
    explored_zones: &'static str,
    inventory_item: &'static str,
    item_entry: &'static str,
    item_random_property: &'static str,
    item_text: &'static str,
    item_gift_creator: &'static str,
    gift_entry: &'static str,
    quest_mob_count: [&'static str; 4],
    ban_account: &'static str,
    ban_date: &'static str,
    ban_expiry: &'static str,
    mail_type: &'static str,
    mail_template: &'static str,
    mail_sender: &'static str,
    mail_receiver: &'static str,
    mail_text: &'static str,
    pet_saved_at: &'static str,
    pet_aura: [&'static str; 12],
    pet_owner: &'static str,
    pet_type: &'static str,
    pet_xp: &'static str,
    pet_loyalty_points: &'static str,
    pet_training_points: &'static str,
    pet_happiness: &'static str,
    pet_action_bar: &'static str,
    pet_react: &'static str,
    pet_untrain_cost: &'static str,
    pet_untrained_at: &'static str,
    guild_id: &'static str,
    guild_leader: &'static str,
    guild_emblem: [&'static str; 5],
    guild_member_notes: [&'static str; 2],
    guild_rank_id: &'static str,
    guild_rank_name: &'static str,
}

const VMANGOS: Dialect = Dialect {
    deleted_items: true,
    preferences: true,
    honor: true,
    appearance: Appearance::Columns,
    character_flags: CharacterFlags::CharacterFlags,
    taxi_mask: "known_taxi_mask",
    played_total: "played_time_total",
    played_level: "played_time_level",
    transport_guid: "transport_guid",
    watched_faction: "watched_faction",
    ammo_id: "ammo_id",
    action_bars: "action_bars",
    explored_zones: "explored_zones",
    inventory_item: "item_guid",
    item_entry: "item_id",
    item_random_property: "random_property_id",
    item_text: "text",
    item_gift_creator: "gift_creator_guid",
    gift_entry: "item_id",
    quest_mob_count: ["mob_count1", "mob_count2", "mob_count3", "mob_count4"],
    ban_account: "id",
    ban_date: "bandate",
    ban_expiry: "unbandate",
    mail_type: "message_type",
    mail_template: "mail_template_id",
    mail_sender: "sender_guid",
    mail_receiver: "receiver_guid",
    mail_text: "item_text_id",
    pet_saved_at: "save_time",
    pet_aura: [
        "caster_guid",
        "stacks",
        "charges",
        "base_points0",
        "base_points1",
        "base_points2",
        "periodic_time0",
        "periodic_time1",
        "periodic_time2",
        "max_duration",
        "duration",
        "effect_index_mask",
    ],
    pet_owner: "owner_guid",
    pet_type: "pet_type",
    pet_xp: "xp",
    pet_loyalty_points: "loyalty_points",
    pet_training_points: "training_points",
    pet_happiness: "current_happiness",
    pet_action_bar: "action_bar_data",
    pet_react: "react_state",
    pet_untrain_cost: "reset_talents_cost",
    pet_untrained_at: "reset_talents_time",
    guild_id: "guild_id",
    guild_leader: "leader_guid",
    guild_emblem: [
        "emblem_style",
        "emblem_color",
        "border_style",
        "border_color",
        "background_color",
    ],
    guild_member_notes: ["player_note", "officer_note"],
    guild_rank_id: "id",
    guild_rank_name: "name",
};

const CMANGOS: Dialect = Dialect {
    deleted_items: false,
    preferences: false,
    honor: false,
    appearance: Appearance::PlayerBytes,
    character_flags: CharacterFlags::LogoutResting,
    taxi_mask: "taximask",
    played_total: "totaltime",
    played_level: "leveltime",
    transport_guid: "transguid",
    watched_faction: "watchedFaction",
    ammo_id: "ammoId",
    action_bars: "actionBars",
    explored_zones: "exploredZones",
    inventory_item: "item",
    item_entry: "itemEntry",
    item_random_property: "randomPropertyId",
    item_text: "itemTextId",
    item_gift_creator: "giftCreatorGuid",
    gift_entry: "entry",
    quest_mob_count: ["mobcount1", "mobcount2", "mobcount3", "mobcount4"],
    ban_account: "account_id",
    ban_date: "banned_at",
    ban_expiry: "expires_at",
    mail_type: "messageType",
    mail_template: "mailTemplateId",
    mail_sender: "sender",
    mail_receiver: "receiver",
    mail_text: "itemTextId",
    pet_saved_at: "savetime",
    pet_aura: [
        "caster_guid",
        "stackcount",
        "remaincharges",
        "basepoints0",
        "basepoints1",
        "basepoints2",
        "periodictime0",
        "periodictime1",
        "periodictime2",
        "maxduration",
        "remaintime",
        "effIndexMask",
    ],
    pet_owner: "owner",
    pet_type: "PetType",
    pet_xp: "exp",
    pet_loyalty_points: "loyaltypoints",
    pet_training_points: "trainpoint",
    pet_happiness: "curhappiness",
    pet_action_bar: "abdata",
    pet_react: "Reactstate",
    pet_untrain_cost: "resettalents_cost",
    pet_untrained_at: "resettalents_time",
    guild_id: "guildid",
    guild_leader: "leaderguid",
    guild_emblem: [
        "EmblemStyle",
        "EmblemColor",
        "BorderStyle",
        "BorderColor",
        "BackgroundColor",
    ],
    guild_member_notes: ["pnote", "offnote"],
    guild_rank_id: "rid",
    guild_rank_name: "rname",
};

impl CharacterFlags {
    fn column(&self) -> &'static str {
        match self {
            Self::LogoutResting => "is_logout_resting",
            Self::CharacterFlags => "character_flags",
        }
    }

    // cmangos stores only the logout rest state here.
    fn read(&self, row: &Row) -> Result<SavedFlags> {
        let value = row.int(self.column())?;
        Ok(match self {
            Self::LogoutResting => SavedFlags {
                logout_resting: value != 0,
                ..SavedFlags::default()
            },
            Self::CharacterFlags => SavedFlags {
                logout_resting: value & CHARACTER_FLAG_RESTING != 0,
                locked_for_transfer: value
                    & (CHARACTER_FLAG_LOCKED_FOR_TRANSFER | CHARACTER_FLAG_DELETED_BY_TRANSFER)
                    != 0,
                hide_equipment_flags: (value
                    & (CHARACTER_FLAG_HIDE_HELM | CHARACTER_FLAG_HIDE_CLOAK))
                    as u32,
                pvp_flagged: value & CHARACTER_FLAG_PVP_ENABLED != 0,
                pvp_desired: value & CHARACTER_FLAG_PVP_DESIRED != 0,
            },
        })
    }
}

impl Dialect {
    pub(crate) fn of(kind: SourceKind) -> &'static Self {
        match kind {
            SourceKind::Vmangos => &VMANGOS,
            SourceKind::Cmangos => &CMANGOS,
        }
    }

    fn realmd_tables(&self) -> Vec<(&'static str, Vec<(&'static str, ColumnType)>)> {
        vec![
            (
                "account",
                vec![
                    ("id", Integer),
                    ("username", Text),
                    ("gmlevel", Integer),
                    ("v", Text),
                    ("s", Text),
                ],
            ),
            (
                "account_banned",
                vec![
                    (self.ban_account, Integer),
                    (self.ban_date, Integer),
                    (self.ban_expiry, Integer),
                    ("active", Integer),
                ],
            ),
        ]
    }

    fn character_columns(&self) -> Vec<(&'static str, ColumnType)> {
        let mut columns = vec![
            ("guid", Integer),
            ("account", Integer),
            ("name", Text),
            ("race", Integer),
            ("class", Integer),
            ("gender", Integer),
            ("level", Integer),
            ("xp", Integer),
            ("money", Integer),
            ("map", Integer),
            ("zone", Integer),
            ("position_x", Float),
            ("position_y", Float),
            ("position_z", Float),
            ("orientation", Float),
            (self.transport_guid, Integer),
            ("online", Integer),
            (self.played_total, Integer),
            (self.played_level, Integer),
            ("power4", Integer),
            ("logout_time", Integer),
            (self.character_flags.column(), Integer),
            ("rest_bonus", Float),
            (self.watched_faction, Integer),
            (self.ammo_id, Integer),
            (self.action_bars, Integer),
            (self.taxi_mask, Text),
            (self.explored_zones, Text),
        ];
        match self.appearance {
            Appearance::Columns => columns.extend([
                ("skin", Integer),
                ("face", Integer),
                ("hair_style", Integer),
                ("hair_color", Integer),
                ("facial_hair", Integer),
                ("bank_bag_slots", Integer),
            ]),
            Appearance::PlayerBytes => {
                columns.extend([("playerBytes", Integer), ("playerBytes2", Integer)])
            }
        }
        if self.honor {
            columns.extend([
                ("honor_rank_points", Float),
                ("honor_highest_rank", Integer),
                ("honor_standing", Integer),
                ("honor_last_week_hk", Integer),
                ("honor_last_week_cp", Float),
                ("honor_stored_hk", Integer),
                ("honor_stored_dk", Integer),
            ]);
        }
        columns
    }

    fn characters_tables(&self) -> Vec<(&'static str, Vec<(&'static str, ColumnType)>)> {
        let mut tables = vec![
            ("characters", self.character_columns()),
            (
                "character_homebind",
                vec![
                    ("guid", Integer),
                    ("map", Integer),
                    ("zone", Integer),
                    ("position_x", Float),
                    ("position_y", Float),
                    ("position_z", Float),
                ],
            ),
            (
                "character_inventory",
                vec![
                    ("guid", Integer),
                    ("bag", Integer),
                    ("slot", Integer),
                    (self.inventory_item, Integer),
                ],
            ),
            ("item_instance", self.item_instance_columns()),
            (
                "character_gifts",
                vec![
                    ("item_guid", Integer),
                    (self.gift_entry, Integer),
                    ("flags", Integer),
                ],
            ),
            (
                "character_spell",
                vec![("guid", Integer), ("spell", Integer), ("disabled", Integer)],
            ),
            (
                "character_skills",
                vec![
                    ("guid", Integer),
                    ("skill", Integer),
                    ("value", Integer),
                    ("max", Integer),
                ],
            ),
            (
                "character_reputation",
                vec![
                    ("guid", Integer),
                    ("faction", Integer),
                    ("standing", Integer),
                    ("flags", Integer),
                ],
            ),
            (
                "character_action",
                vec![
                    ("guid", Integer),
                    ("button", Integer),
                    ("action", Integer),
                    ("type", Integer),
                ],
            ),
            ("character_queststatus", self.quest_columns()),
            (
                "mail",
                vec![
                    ("id", Integer),
                    (self.mail_type, Integer),
                    (self.mail_template, Integer),
                    (self.mail_sender, Integer),
                    (self.mail_receiver, Integer),
                    ("subject", Text),
                    (self.mail_text, Integer),
                    ("expire_time", Integer),
                    ("deliver_time", Integer),
                    ("money", Integer),
                    ("cod", Integer),
                    ("checked", Integer),
                ],
            ),
            (
                "mail_items",
                vec![("mail_id", Integer), ("item_guid", Integer)],
            ),
            ("item_text", vec![("id", Integer), ("text", Text)]),
            ("character_pet", self.pet_columns()),
            (
                "pet_spell_cooldown",
                vec![("guid", Integer), ("spell", Integer), ("time", Integer)],
            ),
            (
                "pet_aura",
                [
                    ("guid", Integer),
                    ("spell", Integer),
                    ("item_guid", Integer),
                ]
                .into_iter()
                .chain(self.pet_aura.iter().enumerate().map(|(index, &name)| {
                    (
                        name,
                        if (3..6).contains(&index) && self.pet_saved_at == "save_time" {
                            Float
                        } else {
                            Integer
                        },
                    )
                }))
                .collect(),
            ),
            (
                "pet_spell",
                vec![("guid", Integer), ("spell", Integer), ("active", Integer)],
            ),
            (
                "character_social",
                vec![("guid", Integer), ("friend", Integer), ("flags", Integer)],
            ),
            ("guild", self.guild_columns()),
            (
                "guild_rank",
                vec![
                    (self.guild_id, Integer),
                    (self.guild_rank_id, Integer),
                    (self.guild_rank_name, Text),
                    ("rights", Integer),
                ],
            ),
            (
                "guild_member",
                vec![
                    (self.guild_id, Integer),
                    ("guid", Integer),
                    ("rank", Integer),
                    (self.guild_member_notes[0], Text),
                    (self.guild_member_notes[1], Text),
                ],
            ),
        ];
        if self.honor {
            tables.push((
                "character_honor_cp",
                vec![
                    ("guid", Integer),
                    ("date", Integer),
                    ("type", Integer),
                    ("cp", Float),
                    ("victim_type", Integer),
                    ("victim_id", Integer),
                ],
            ));
        }
        if self.preferences {
            tables.push(("gm_tickets", TICKET_COLUMNS.to_vec()));
            let mut columns = vec![("account", Integer)];
            columns.extend(TUTORIALS.map(|column| (column, Integer)));
            tables.push(("character_tutorial", columns));
            for (table, key) in [
                ("account_data", "account"),
                ("character_account_data", "guid"),
            ] {
                tables.push((
                    table,
                    vec![(key, Integer), ("type", Integer), ("data", Blob)],
                ));
            }
        }
        if self.deleted_items {
            tables.push((
                "character_deleted_items",
                vec![
                    ("id", Integer),
                    ("player_guid", Integer),
                    ("item_id", Integer),
                    ("stack_count", Integer),
                ],
            ));
        }
        tables
    }

    fn quest_columns(&self) -> Vec<(&'static str, ColumnType)> {
        let mut quest = vec![
            ("guid", Integer),
            ("quest", Integer),
            ("status", Integer),
            ("rewarded", Integer),
            ("explored", Integer),
            ("timer", Integer),
        ];
        quest.extend(self.quest_mob_count.iter().map(|column| (*column, Integer)));
        quest
    }

    fn item_instance_columns(&self) -> Vec<(&'static str, ColumnType)> {
        vec![
            ("guid", Integer),
            ("owner_guid", Integer),
            (self.item_entry, Integer),
            ("count", Integer),
            ("flags", Integer),
            ("enchantments", Text),
            (self.item_random_property, Integer),
            ("durability", Integer),
            (self.item_text, Integer),
            (self.item_gift_creator, Integer),
        ]
    }

    fn guild_columns(&self) -> Vec<(&'static str, ColumnType)> {
        let mut columns = vec![
            (self.guild_id, Integer),
            ("name", Text),
            (self.guild_leader, Integer),
            ("info", Text),
            ("motd", Text),
        ];
        columns.extend(self.guild_emblem.iter().map(|column| (*column, Integer)));
        columns
    }

    fn pet_columns(&self) -> Vec<(&'static str, ColumnType)> {
        vec![
            ("id", Integer),
            ("entry", Integer),
            (self.pet_owner, Integer),
            (self.pet_saved_at, Integer),
            (self.pet_type, Integer),
            ("level", Integer),
            (self.pet_xp, Integer),
            (self.pet_loyalty_points, Integer),
            (self.pet_training_points, Integer),
            ("loyalty", Integer),
            ("name", Text),
            ("renamed", Integer),
            ("slot", Integer),
            (self.pet_happiness, Integer),
            (self.pet_action_bar, Text),
            (self.pet_react, Integer),
            (self.pet_untrain_cost, Integer),
            (self.pet_untrained_at, Integer),
        ]
    }
}

// The Source Profile: every consumed column must exist with the expected type family.
fn check_profile(
    database: &mut dyn SourceDatabase,
    label: &str,
    tables: &[(&'static str, Vec<(&'static str, ColumnType)>)],
) -> Result<()> {
    let mut problems = Vec::new();
    for (table, columns) in tables {
        let found = database.column_types(table)?;
        for (column, expected) in columns {
            match found.get(*column) {
                Some(actual) if actual == expected => {}
                Some(actual) => {
                    problems.push(format!("{table}.{column} is {actual:?}, not {expected:?}"))
                }
                None => problems.push(format!("{table}.{column} is missing")),
            }
        }
    }
    if !problems.is_empty() {
        bail!(
            "the {label} database does not match the Source Profile: {}",
            problems.join("; ")
        );
    }
    Ok(())
}

pub(crate) fn read_accounts(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
    now_secs: u64,
) -> Result<Vec<LegacyAccount>> {
    let tables = dialect.realmd_tables();
    check_profile(database, "realmd", &tables)?;
    let mut bans: HashMap<u64, Ban> = HashMap::new();
    for row in database.select(
        "account_banned",
        &[
            dialect.ban_account,
            dialect.ban_date,
            dialect.ban_expiry,
            "active",
        ],
        Filter::All,
    )? {
        if row.int("active")? == 0 {
            continue;
        }
        let banned_at: u64 = row.number(dialect.ban_date)?;
        let expires_at: u64 = row.number(dialect.ban_expiry)?;
        let ban = if expires_at == banned_at {
            Ban::Permanent
        } else if expires_at > now_secs {
            Ban::Until(expires_at)
        } else {
            continue;
        };
        let account = row.number(dialect.ban_account)?;
        let stronger = match (bans.get(&account), &ban) {
            (Some(Ban::Permanent), _) => false,
            (Some(Ban::Until(old)), Ban::Until(new)) => new > old,
            _ => true,
        };
        if stronger {
            bans.insert(account, ban);
        }
    }
    database
        .select(
            "account",
            &["id", "username", "gmlevel", "v", "s"],
            Filter::All,
        )?
        .into_iter()
        .map(|row| {
            let id = row.number("id")?;
            Ok(LegacyAccount {
                id,
                username: row.text("username")?,
                salt_hex: row.text("s")?,
                verifier_hex: row.text("v")?,
                gm_level: row.number("gmlevel")?,
                ban: bans.remove(&id),
                tutorials: None,
                sections: BTreeMap::new(),
            })
        })
        .collect()
}

pub(crate) fn check_characters_profile(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
) -> Result<()> {
    check_profile(database, "characters", &dialect.characters_tables())
}

pub(crate) fn read_guilds(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
) -> Result<Vec<LegacyGuild>> {
    let columns: Vec<&str> = dialect
        .guild_columns()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let mut guilds = Vec::new();
    for row in database.select("guild", &columns, Filter::All)? {
        let id: u64 = row.number(dialect.guild_id)?;
        let by_guild = Filter::Equals(dialect.guild_id, id);
        // MaNGOS stores -1 for a Guild without a tabard; LyraCore founds Guilds with 0.
        let mut emblem = [0; 5];
        for (value, column) in emblem.iter_mut().zip(dialect.guild_emblem) {
            *value = u32::try_from(row.int(column)?).unwrap_or(0);
        }
        let mut ranks = database
            .select(
                "guild_rank",
                &[dialect.guild_rank_id, dialect.guild_rank_name, "rights"],
                by_guild,
            )?
            .into_iter()
            .map(|rank| {
                Ok(LegacyGuildRank {
                    id: rank.number(dialect.guild_rank_id)?,
                    name: rank.text(dialect.guild_rank_name)?,
                    rights: rank.number("rights")?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        ranks.sort_by_key(|rank| rank.id);
        let [public_note, officer_note] = dialect.guild_member_notes;
        let members = database
            .select(
                "guild_member",
                &["guid", "rank", public_note, officer_note],
                by_guild,
            )?
            .into_iter()
            .map(|member| {
                Ok(LegacyGuildMember {
                    guid: member.number("guid")?,
                    rank: member.number("rank")?,
                    public_note: member.text(public_note)?,
                    officer_note: member.text(officer_note)?,
                })
            })
            .collect::<Result<_>>()?;
        guilds.push(LegacyGuild {
            id,
            name: row.text("name")?,
            leader: row.number(dialect.guild_leader)?,
            emblem,
            info: row.text("info")?,
            motd: row.text("motd")?,
            ranks,
            members,
        });
    }
    Ok(guilds)
}

const TICKET_COLUMNS: &[(&str, ColumnType)] = &[
    ("guid", Integer),
    ("ticket_id", Integer),
    ("closed_by", Integer),
    ("ticket_type", Integer),
    ("message", Text),
    ("map", Integer),
    ("position_x", Float),
    ("position_y", Float),
    ("position_z", Float),
    ("create_time", Integer),
    ("last_modified_time", Integer),
    ("completed", Integer),
    ("response", Text),
    ("comment", Text),
    ("viewed", Integer),
    ("escalated", Integer),
    ("assigned_to", Integer),
];

fn open_ticket(db: &mut dyn SourceDatabase, guid: u64) -> Result<Option<MigratedTicket>> {
    let columns: Vec<_> = TICKET_COLUMNS.iter().map(|&(name, _)| name).collect();
    let mut open = BTreeMap::new();
    for row in db.select("gm_tickets", &columns, Filter::Equals("guid", guid))? {
        if row.int("closed_by")? == 0 {
            open.insert(row.int("ticket_id")?, row);
        }
    }
    // GetTicketByPlayer returns the first unclosed ticket, including an unread answer.
    let Some((_, row)) = open.pop_first() else {
        return Ok(None);
    };
    Ok(Some(MigratedTicket {
        category: row.number("ticket_type")?,
        message: row.text("message")?,
        map_id: row.number("map")?,
        x: row.float("position_x")? as f32,
        y: row.float("position_y")? as f32,
        z: row.float("position_z")? as f32,
        created_secs: row.number("create_time")?,
        modified_secs: row.number("last_modified_time")?,
        completed: row.int("completed")? != 0,
        response: row.text("response")?,
        comment: row.text("comment")?,
        viewed: row.int("viewed")? != 0,
        escalation: row.number("escalated")?,
        assigned_to: row.number("assigned_to")?,
    }))
}

const TUTORIALS: [&str; 8] = [
    "tut0", "tut1", "tut2", "tut3", "tut4", "tut5", "tut6", "tut7",
];

pub(crate) fn read_account_preferences(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
    accounts: &mut [LegacyAccount],
) -> Result<()> {
    if dialect.preferences {
        for account in accounts {
            let filter = Filter::Equals("account", account.id);
            if let Some(row) = database
                .select("character_tutorial", &TUTORIALS, filter)?
                .last()
            {
                let mut words = [0; 8];
                for (word, column) in words.iter_mut().zip(TUTORIALS) {
                    *word = row.number(column)?;
                }
                account.tutorials = Some(words);
            }
            account.sections = read_sections(database, filter, true)?;
        }
    }
    Ok(())
}

fn read_sections(
    database: &mut dyn SourceDatabase,
    filter: Filter,
    global: bool,
) -> Result<BTreeMap<u8, Vec<u8>>> {
    use lyracore_protocol::codec;
    let table = if global {
        "account_data"
    } else {
        "character_account_data"
    };
    let mut sections = BTreeMap::new();
    for row in database.select(table, &["type", "data"], filter)? {
        let Ok(kind) = u8::try_from(row.int("type")?) else {
            continue;
        };
        if kind < codec::ACCOUNT_DATA_TYPES && codec::is_account_wide(kind) == global {
            let data = row.blob("data")?;
            if !data.is_empty() {
                if data.len() > u16::MAX as usize {
                    bail!("{table} section {kind} exceeds the client limit");
                }
                sections.insert(kind, data.to_vec());
            }
        }
    }
    Ok(sections)
}

// Characters unlinked from their Account by a source deletion have account 0 and are skipped.
pub(crate) fn read_characters(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
    accounts: &[u64],
) -> Result<Vec<LegacyCharacter>> {
    let columns: Vec<&str> = dialect
        .character_columns()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let mut characters = Vec::new();
    for &account in accounts {
        for row in database.select("characters", &columns, Filter::Equals("account", account))? {
            let guid: u64 = row.number("guid")?;
            characters.push(
                read_character(database, dialect, &row)
                    .with_context(|| format!("read source Character {guid}"))?,
            );
        }
    }
    Ok(characters)
}

// Collapse the source log by day so even a busy battleground week fits one reducer call.
fn read_honor(
    database: &mut dyn SourceDatabase,
    row: &Row,
    by_guid: Filter,
) -> Result<(MigratedHonor, Vec<MigratedVictim>)> {
    let mut days = BTreeMap::new();
    let mut victims = BTreeMap::new();
    for record in database.select(
        "character_honor_cp",
        &["date", "type", "cp", "victim_type", "victim_id"],
        by_guid,
    )? {
        let day = record.number::<u32>("date")?;
        if record.number::<u8>("victim_type")? == lyracore_shared::constants::type_id::PLAYER {
            let victim = record.number::<u64>("victim_id")?;
            *victims.entry((day, victim)).or_insert(0u32) += 1;
        }
        let counts = days.entry(day).or_insert(MigratedHonorDay {
            day,
            ..Default::default()
        });
        match record.number::<u8>("type")? {
            2 => counts.dishonorable_kills += 1,
            kind => {
                counts.honorable_kills += u32::from(kind == 1);
                counts.honor += record.float("cp")? as f32;
            }
        }
    }
    let victims = victims
        .into_iter()
        .map(|((day, victim_source_guid), kills)| MigratedVictim {
            day,
            victim_source_guid,
            kills,
        })
        .collect();
    Ok((
        MigratedHonor {
            rank_points: row.float("honor_rank_points")? as f32,
            highest_rank: row.number("honor_highest_rank")?,
            standing: row.number("honor_standing")?,
            last_week_honorable_kills: row.number("honor_last_week_hk")?,
            last_week_honor: row.float("honor_last_week_cp")? as u32,
            stored_honorable_kills: row.number("honor_stored_hk")?,
            stored_dishonorable_kills: row.number("honor_stored_dk")?,
            days: days.into_values().collect(),
        },
        victims,
    ))
}

fn read_character(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
    row: &Row,
) -> Result<LegacyCharacter> {
    let guid: u64 = row.number("guid")?;
    let by_guid = Filter::Equals("guid", guid);
    let (skin, face, hair_style, hair_color, facial_hair, bank_bag_slots) = match dialect.appearance
    {
        Appearance::Columns => (
            row.number("skin")?,
            row.number("face")?,
            row.number("hair_style")?,
            row.number("hair_color")?,
            row.number("facial_hair")?,
            row.number("bank_bag_slots")?,
        ),
        Appearance::PlayerBytes => {
            let bytes = row.int("playerBytes")?.to_le_bytes();
            let bytes_2 = row.int("playerBytes2")?.to_le_bytes();
            (
                bytes[0], bytes[1], bytes[2], bytes[3], bytes_2[0], bytes_2[2],
            )
        }
    };
    let home = database
        .select(
            "character_homebind",
            &["map", "zone", "position_x", "position_y", "position_z"],
            by_guid,
        )?
        .first()
        .map(|home| -> Result<LegacyPosition> {
            Ok(LegacyPosition {
                map: home.number("map")?,
                zone: home.number("zone")?,
                x: home.float("position_x")? as f32,
                y: home.float("position_y")? as f32,
                z: home.float("position_z")? as f32,
                orientation: 0.0,
            })
        })
        .transpose()?;
    let saved_flags = dialect.character_flags.read(row)?;
    let (items, orphan_items) = read_items(database, dialect, guid)?;
    let (honor, victims) = if dialect.honor {
        read_honor(database, row, by_guid)?
    } else {
        Default::default()
    };
    // The plan preserves inventory order, including Items relocated on arrival.
    let item_guids: Vec<_> = items.iter().map(|item| item.item_guid).collect();
    Ok(LegacyCharacter {
        ticket: if dialect.preferences {
            open_ticket(database, guid)?
        } else {
            None
        },
        guid,
        account: row.number("account")?,
        name: row.text("name")?,
        race: row.number("race")?,
        class: row.number("class")?,
        gender: row.number("gender")?,
        skin,
        face,
        hair_style,
        hair_color,
        facial_hair,
        level: row.number("level")?,
        xp: row.number("xp")?,
        money: row.number("money")?,
        position: LegacyPosition {
            map: row.number("map")?,
            zone: row.number("zone")?,
            x: row.float("position_x")? as f32,
            y: row.float("position_y")? as f32,
            z: row.float("position_z")? as f32,
            orientation: row.float("orientation")? as f32,
        },
        on_transport: row.int(dialect.transport_guid)? != 0,
        online: row.int("online")? != 0,
        played_total_secs: row.number(dialect.played_total)?,
        played_level_secs: row.number(dialect.played_level)?,
        hidden_energy: row.number("power4")?,
        logout_secs: row.number("logout_time")?,
        logout_resting: saved_flags.logout_resting,
        locked_for_transfer: saved_flags.locked_for_transfer,
        hide_equipment_flags: saved_flags.hide_equipment_flags,
        pvp_flagged: saved_flags.pvp_flagged,
        pvp_desired: saved_flags.pvp_desired,
        rest_bonus: row.float("rest_bonus")?,
        bank_bag_slots,
        watched_faction: row.int(dialect.watched_faction)?,
        ammo_id: row.number(dialect.ammo_id)?,
        action_bars: row.number(dialect.action_bars)?,
        sections: if dialect.preferences {
            read_sections(database, by_guid, false)?
        } else {
            BTreeMap::new()
        },
        honor,
        victims,
        taxi_mask: row.words(dialect.taxi_mask)?,
        explored_zones: row.words(dialect.explored_zones)?,
        home,
        items,
        orphan_items,
        spells: database
            .select("character_spell", &["spell", "disabled"], by_guid)?
            .into_iter()
            .filter_map(|spell| match spell.int("disabled") {
                Ok(0) => Some(spell.number("spell")),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect::<Result<_>>()?,
        skills: database
            .select("character_skills", &["skill", "value", "max"], by_guid)?
            .into_iter()
            .map(|skill| {
                Ok(LegacySkill {
                    skill: skill.number("skill")?,
                    value: skill.number("value")?,
                    max: skill.number("max")?,
                })
            })
            .collect::<Result<_>>()?,
        reputations: database
            .select(
                "character_reputation",
                &["faction", "standing", "flags"],
                by_guid,
            )?
            .into_iter()
            .map(|reputation| {
                Ok(LegacyReputation {
                    faction: reputation.number("faction")?,
                    standing: reputation.number("standing")?,
                    flags: reputation.number("flags")?,
                })
            })
            .collect::<Result<_>>()?,
        actions: database
            .select("character_action", &["button", "action", "type"], by_guid)?
            .into_iter()
            .map(|action| {
                Ok(LegacyAction {
                    button: action.number("button")?,
                    action: action.number("action")?,
                    action_type: action.number("type")?,
                })
            })
            .collect::<Result<_>>()?,
        quests: read_quests(database, dialect, guid)?,
        letters: read_letters(database, dialect, guid)?,
        restorations: if dialect.deleted_items {
            database
                .select(
                    "character_deleted_items",
                    &["id", "item_id", "stack_count"],
                    Filter::Equals("player_guid", guid),
                )?
                .into_iter()
                .map(|row| {
                    Ok(Restoration {
                        id: row.number("id")?,
                        recipient: guid,
                        entry: row.number("item_id")?,
                        count: row.number::<u32>("stack_count")?.max(1),
                    })
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        },
        pets: read_pets(database, dialect, guid, &item_guids)?,
        contacts: database
            .select("character_social", &["friend", "flags"], by_guid)?
            .into_iter()
            .map(|contact| {
                Ok(LegacyContact {
                    target: contact.number("friend")?,
                    flags: contact.number("flags")?,
                })
            })
            .collect::<Result<_>>()?,
    })
}

// MaNGOS pet_type 1 is a Hunter pet; 0 is a summoned pet such as a Warlock demon.
const HUNTER_PET_TYPE: i64 = 1;

fn read_pets(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
    guid: u64,
    item_guids: &[u64],
) -> Result<Vec<LegacyPet>> {
    let columns: Vec<&str> = dialect
        .pet_columns()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let rows = database.select(
        "character_pet",
        &columns,
        Filter::Equals(dialect.pet_owner, guid),
    )?;
    let mut pets = Vec::new();
    for row in rows {
        let id: u64 = row.number("id")?;
        pets.push(LegacyPet {
            id,
            entry: row.number("entry")?,
            hunter: row.int(dialect.pet_type)? == HUNTER_PET_TYPE,
            slot: row.number("slot")?,
            name: row.text("name")?,
            renamed: row.int("renamed")? != 0,
            level: row.number("level")?,
            xp: row.number(dialect.pet_xp)?,
            loyalty: row.number("loyalty")?,
            loyalty_points: row.number(dialect.pet_loyalty_points)?,
            training_points: row.number(dialect.pet_training_points)?,
            happiness: row.number(dialect.pet_happiness)?,
            spells: database
                .select(
                    "pet_spell",
                    &["spell", "active"],
                    Filter::Equals("guid", id),
                )?
                .iter()
                .map(|spell| {
                    Ok(spell.number::<u32>("spell")? | (spell.number::<u32>("active")? << 24))
                })
                .collect::<Result<_>>()?,
            buttons: pet_buttons(&row.words(dialect.pet_action_bar).unwrap_or_default()),
            react: row.number(dialect.pet_react)?,
            untrain_cost: row.number(dialect.pet_untrain_cost)?,
            untrained_at_secs: row.number(dialect.pet_untrained_at)?,
            saved_at_secs: row.number(dialect.pet_saved_at)?,
            cooldowns: database
                .select(
                    "pet_spell_cooldown",
                    &["spell", "time"],
                    Filter::Equals("guid", id),
                )?
                .iter()
                .map(|cd| {
                    Ok(MigratedPetCooldown {
                        spell_id: cd.number("spell")?,
                        ready_at_secs: cd.number("time")?,
                    })
                })
                .collect::<Result<_>>()?,
            auras: read_pet_auras(database, dialect, id, item_guids)?,
        });
    }
    Ok(pets)
}

fn read_pet_auras(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
    id: u64,
    item_guids: &[u64],
) -> Result<Vec<MigratedPetAura>> {
    let names = dialect.pet_aura;
    let mut columns = names.to_vec();
    columns.extend(["spell", "item_guid"]);
    let mut auras = Vec::new();
    for row in database.select("pet_aura", &columns, Filter::Equals("guid", id))? {
        let mask = row.number::<u8>(names[11])?;
        let caster_guid = row.int(names[0])? as u64;
        // Pet::Create puts the durable pet number in the entry bits of HIGHGUID_PET.
        let self_cast = caster_guid >> 48 == 0xf140 && (caster_guid >> 24) & 0xff_ffff == id;
        let item = row.number::<u64>("item_guid")?;
        let cast_item = item_guids
            .iter()
            .position(|&guid| guid == item)
            .map_or(0, |i| i as u32 + 1);
        for index in 0..3 {
            if mask & (1 << index) == 0 {
                continue;
            }
            auras.push(MigratedPetAura {
                caster_guid,
                self_cast,
                cast_item,
                spell_id: row.number("spell")?,
                effect_index: index as u8,
                amount: row.float(names[3 + index])?.round() as i32,
                period_ms: row.number(names[6 + index])?,
                stacks: row.int(names[1])?.clamp(1, 255) as u8,
                charges: row.int(names[2])?.clamp(0, 255) as u8,
                max_duration_ms: row.number(names[9])?,
                duration_ms: row.number(names[10])?,
            });
        }
    }
    Ok(auras)
}

/// MaNGOS `CharmInfo::LoadPetActionBar`: ten `state action` pairs, or a new bar for anything else.
fn pet_buttons(words: &[u32]) -> Vec<u32> {
    if words.len() != 20 {
        return Vec::new();
    }
    words
        .chunks_exact(2)
        .map(|pair| (pair[1] & 0x00FF_FFFF) | ((pair[0] & 0xFF) << 24))
        .collect()
}

fn item_columns(dialect: &Dialect) -> [&'static str; 9] {
    [
        "guid",
        dialect.item_entry,
        "count",
        "flags",
        "enchantments",
        dialect.item_random_property,
        "durability",
        dialect.item_text,
        dialect.item_gift_creator,
    ]
}

fn legacy_item(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
    instance: &Row,
    bag_guid: u64,
    slot: u8,
) -> Result<LegacyItem> {
    let text_id = instance.number(dialect.item_text)?;
    Ok(LegacyItem {
        item_guid: instance.number("guid")?,
        bag_guid,
        slot,
        entry: instance.number(dialect.item_entry)?,
        count: instance.number("count")?,
        flags: instance.number("flags")?,
        enchantments: instance.words("enchantments")?,
        random_property_id: instance.int(dialect.item_random_property)?,
        durability: instance.number("durability")?,
        text_id,
        text: item_text(database, text_id)?,
        gift: item_gift(database, dialect, instance)?,
    })
}

fn item_gift(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
    instance: &Row,
) -> Result<Option<LegacyGift>> {
    let flags: u32 = instance.number("flags")?;
    if flags & WRAPPED_FLAG == 0 {
        return Ok(None);
    }
    let creator: u64 = instance.number(dialect.item_gift_creator)?;
    database
        .select(
            "character_gifts",
            &[dialect.gift_entry, "flags"],
            Filter::Equals("item_guid", instance.number("guid")?),
        )?
        .first()
        .map(|row| {
            Ok(LegacyGift {
                entry: row.number(dialect.gift_entry)?,
                flags: row.number("flags")?,
                creator,
            })
        })
        .transpose()
}

fn item_text(database: &mut dyn SourceDatabase, text_id: u32) -> Result<Option<String>> {
    if text_id == 0 {
        return Ok(None);
    }
    database
        .select(
            "item_text",
            &["text"],
            Filter::Equals("id", u64::from(text_id)),
        )?
        .first()
        .map(|row| row.text("text"))
        .transpose()
}

fn read_letters(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
    guid: u64,
) -> Result<Vec<LegacyLetter>> {
    let mail = database.select(
        "mail",
        &[
            "id",
            dialect.mail_type,
            dialect.mail_template,
            dialect.mail_sender,
            "subject",
            dialect.mail_text,
            "expire_time",
            "deliver_time",
            "money",
            "cod",
            "checked",
        ],
        Filter::Equals(dialect.mail_receiver, guid),
    )?;
    let mut letters = Vec::new();
    for row in mail {
        let id: u64 = row.number("id")?;
        let mut attachments = Vec::new();
        let mut orphan_items = Vec::new();
        for attachment in
            database.select("mail_items", &["item_guid"], Filter::Equals("mail_id", id))?
        {
            let item_guid: u64 = attachment.number("item_guid")?;
            let instance = database
                .select(
                    "item_instance",
                    &item_columns(dialect),
                    Filter::Equals("guid", item_guid),
                )?
                .into_iter()
                .next();
            match instance {
                Some(instance) => {
                    attachments.push(legacy_item(database, dialect, &instance, 0, 0)?)
                }
                None => orphan_items.push(item_guid),
            }
        }
        letters.push(LegacyLetter {
            id,
            message_type: row.number(dialect.mail_type)?,
            mail_template_id: row.number(dialect.mail_template)?,
            sender: row.number(dialect.mail_sender)?,
            subject: row.text("subject")?,
            body: item_text(database, row.number(dialect.mail_text)?)?.unwrap_or_default(),
            attachments,
            orphan_items,
            expire_secs: row.number("expire_time")?,
            deliver_secs: row.number("deliver_time")?,
            money: row.number("money")?,
            cod: row.number("cod")?,
            checked: row.number("checked")?,
        });
    }
    Ok(letters)
}

// MaNGOS joins inventory to item_instance by item guid alone and skips a row without a match.
fn read_items(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
    guid: u64,
) -> Result<(Vec<LegacyItem>, Vec<u64>)> {
    let columns = item_columns(dialect);
    let instances: BTreeMap<u64, Row> = database
        .select(
            "item_instance",
            &columns,
            Filter::Equals("owner_guid", guid),
        )?
        .into_iter()
        .map(|row| Ok((row.number("guid")?, row)))
        .collect::<Result<_>>()?;
    let mut items = Vec::new();
    let mut orphans = Vec::new();
    for slot in database.select(
        "character_inventory",
        &["bag", "slot", dialect.inventory_item],
        Filter::Equals("guid", guid),
    )? {
        let item_guid: u64 = slot.number(dialect.inventory_item)?;
        let other_owner;
        let instance = match instances.get(&item_guid) {
            Some(instance) => instance,
            None => {
                other_owner = database
                    .select("item_instance", &columns, Filter::Equals("guid", item_guid))?
                    .into_iter()
                    .next();
                let Some(instance) = &other_owner else {
                    orphans.push(item_guid);
                    continue;
                };
                instance
            }
        };
        items.push(legacy_item(
            database,
            dialect,
            instance,
            slot.number("bag")?,
            slot.number("slot")?,
        )?);
    }
    Ok((items, orphans))
}

fn read_quests(
    database: &mut dyn SourceDatabase,
    dialect: &Dialect,
    guid: u64,
) -> Result<Vec<LegacyQuest>> {
    let mut columns = vec!["quest", "status", "rewarded", "explored", "timer"];
    columns.extend(dialect.quest_mob_count);
    database
        .select(
            "character_queststatus",
            &columns,
            Filter::Equals("guid", guid),
        )?
        .into_iter()
        .map(|quest| {
            let mut mob_counts = [0; 4];
            for (count, column) in mob_counts.iter_mut().zip(dialect.quest_mob_count) {
                *count = quest.number(column)?;
            }
            Ok(LegacyQuest {
                quest: quest.number("quest")?,
                status: quest.number("status")?,
                rewarded: quest.int("rewarded")? != 0,
                explored: quest.int("explored")? != 0,
                timer_secs: quest.number("timer")?,
                mob_counts,
            })
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::source::fake::FakeDatabase;
    use crate::source::Value;

    #[test]
    fn pet_migration_reads_only_its_deadlines_and_masked_aura_effects() {
        use Value::{Float, Int};
        let mut database = source(SourceKind::Vmangos);
        database.row(
            "character_pet",
            &[
                ("id", Int(8)),
                ("owner_guid", Int(3)),
                ("save_time", Int(100)),
            ],
        );
        for id in [8, 9] {
            database.row(
                "pet_spell_cooldown",
                &[("guid", Int(id)), ("spell", Int(123)), ("time", Int(155))],
            );
            database.row(
                "pet_aura",
                &[
                    ("guid", Int(id)),
                    ("caster_guid", Int(0xf140_0000_0800_0001u64 as i64)),
                    ("item_guid", Int(42)),
                    ("spell", Int(51)),
                    ("effect_index_mask", Int(5)),
                    ("base_points0", Float(-2.0)),
                    ("base_points2", Float(17.0)),
                    ("periodic_time2", Int(3000)),
                    ("duration", Int(4000)),
                ],
            );
        }
        let pet = read_pets(&mut database, Dialect::of(SourceKind::Vmangos), 3, &[5, 42])
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(pet.saved_at_secs, 100);
        assert_eq!(
            pet.cooldowns,
            vec![MigratedPetCooldown {
                spell_id: 123,
                ready_at_secs: 155
            }]
        );
        assert_eq!(pet.auras.len(), 2);
        assert_eq!(pet.auras[0].amount, -2);
        assert!(pet.auras[0].self_cast);
        assert_eq!(pet.auras[0].cast_item, 2);
        assert_eq!(pet.auras[0].caster_guid, 0xf140_0000_0800_0001);
        let last = pet.auras[1];
        assert_eq!(
            (
                last.effect_index,
                last.amount,
                last.period_ms,
                last.duration_ms
            ),
            (2, 17, 3000, 4000)
        );
    }

    #[test]
    fn migrating_an_open_ticket_keeps_the_unread_answer_and_skips_closed_history() {
        let mut db = source(SourceKind::Vmangos);
        for (id, owner, closed) in [(1, 4, -1), (2, 3, 0), (4, 4, 0), (3, 4, 0)] {
            db.row(
                "gm_tickets",
                &[
                    ("ticket_id", Value::Int(id)),
                    ("guid", Value::Int(owner)),
                    ("closed_by", Value::Int(closed)),
                    ("message", Value::Text(format!("case {id}"))),
                    ("completed", Value::Int(1)),
                    ("response", Value::Text("Resolved".into())),
                ],
            );
        }
        assert!(open_ticket(&mut db, 5).unwrap().is_none());
        let ticket = open_ticket(&mut db, 4).unwrap().unwrap();
        assert_eq!(ticket.message, "case 3");
        assert!(ticket.completed);
        assert_eq!(ticket.response, "Resolved");
    }

    #[test]
    fn vmangos_tutorials_follow_the_account_in_word_order() {
        let mut db = source(SourceKind::Vmangos);
        let dialect = Dialect::of(SourceKind::Vmangos);
        db.row("account", &[("id", Value::Int(17))]);
        db.row(
            "character_tutorial",
            &[("account", Value::Int(7)), ("tut0", Value::Int(3))],
        );
        db.row(
            "character_tutorial",
            &[
                ("account", Value::Int(17)),
                ("tut1", Value::Int(17)),
                ("tut7", Value::Int(0x8000_0000)),
            ],
        );
        let mut accounts = read_accounts(&mut db, dialect, 0).unwrap();
        read_account_preferences(&mut db, dialect, &mut accounts).unwrap();
        assert_eq!(
            accounts[0].tutorials,
            Some([0, 17, 0, 0, 0, 0, 0, 0x8000_0000])
        );
    }

    #[test]
    fn vmangos_sections_keep_binary_data_only_in_their_own_scope() {
        let mut db = source(SourceKind::Vmangos);
        let dialect = Dialect::of(SourceKind::Vmangos);
        db.row("account", &[("id", Value::Int(17))]);
        db.row(
            "characters",
            &[("account", Value::Int(17)), ("guid", Value::Int(42))],
        );
        for (table, key, id) in [
            ("account_data", "account", 17),
            ("character_account_data", "guid", 42),
        ] {
            for kind in [4, 5, 8, 256] {
                db.row(
                    table,
                    &[
                        (key, Value::Int(id)),
                        ("type", Value::Int(kind)),
                        ("data", Value::Blob(vec![0xff, 0, id as u8])),
                    ],
                );
            }
        }
        let mut accounts = read_accounts(&mut db, dialect, 0).unwrap();
        read_account_preferences(&mut db, dialect, &mut accounts).unwrap();
        let characters = read_characters(&mut db, dialect, &[17]).unwrap();
        assert_eq!(
            accounts[0].sections,
            BTreeMap::from([(4, vec![0xff, 0, 17])])
        );
        assert_eq!(
            characters[0].sections,
            BTreeMap::from([(5, vec![0xff, 0, 42])])
        );
    }

    #[test]
    fn a_saved_pet_bar_of_ten_pairs_packs_each_state_over_its_action() {
        let mut words = vec![7, 2, 6, 1, 6, 0, 0xC1, 17_253];
        words.extend([0; 12]);
        let buttons = pet_buttons(&words);
        assert_eq!(buttons.len(), 10);
        assert_eq!(
            &buttons[..4],
            &[2 | (7 << 24), 1 | (6 << 24), 6 << 24, 17_253 | (0xC1 << 24)]
        );
        assert!(pet_buttons(&words[..18]).is_empty());
    }

    pub(crate) fn source(kind: SourceKind) -> FakeDatabase {
        let dialect = Dialect::of(kind);
        let mut database = FakeDatabase::default();
        for (table, columns) in dialect
            .realmd_tables()
            .into_iter()
            .chain(dialect.characters_tables())
        {
            database.table(table, &columns);
        }
        database
    }

    #[test]
    fn a_missing_source_column_stops_the_read_with_its_name() {
        let mut database = FakeDatabase::default();
        database.table("account", &[("id", Integer), ("username", Text)]);
        let error = read_accounts(&mut database, Dialect::of(SourceKind::Vmangos), 0)
            .unwrap_err()
            .to_string();
        assert!(error.contains("account.gmlevel is missing"), "{error}");
        assert!(
            error.contains("account_banned.bandate is missing"),
            "{error}"
        );
    }

    #[test]
    fn active_unexpired_and_permanent_bans_carry_over() {
        let mut database = source(SourceKind::Vmangos);
        for id in 1..=4 {
            database.row("account", &[("id", Value::Int(id))]);
        }
        let ban = |id, bandate, unbandate, active| {
            vec![
                ("id", Value::Int(id)),
                ("bandate", Value::Int(bandate)),
                ("unbandate", Value::Int(unbandate)),
                ("active", Value::Int(active)),
            ]
        };
        database.row("account_banned", &ban(1, 100, 100, 1));
        database.row("account_banned", &ban(2, 100, 5000, 1));
        database.row("account_banned", &ban(3, 100, 500, 1));
        database.row("account_banned", &ban(4, 100, 100, 0));

        let bans: Vec<_> = read_accounts(&mut database, Dialect::of(SourceKind::Vmangos), 1000)
            .unwrap()
            .into_iter()
            .map(|account| account.ban)
            .collect();
        assert_eq!(
            bans,
            [Some(Ban::Permanent), Some(Ban::Until(5000)), None, None]
        );
    }

    #[test]
    fn cmangos_appearance_and_bank_slots_unpack_from_player_bytes() {
        let mut database = source(SourceKind::Cmangos);
        let player_bytes = i64::from(u32::from_le_bytes([1, 2, 3, 4]));
        let player_bytes_2 = i64::from(u32::from_le_bytes([5, 0, 6, 2]));
        database.row(
            "characters",
            &[
                ("guid", Value::Int(10)),
                ("account", Value::Int(1)),
                ("playerBytes", Value::Int(player_bytes)),
                ("playerBytes2", Value::Int(player_bytes_2)),
            ],
        );
        let character =
            &read_characters(&mut database, Dialect::of(SourceKind::Cmangos), &[1]).unwrap()[0];
        assert_eq!(
            (
                character.skin,
                character.face,
                character.hair_style,
                character.hair_color,
                character.facial_hair,
                character.bank_bag_slots
            ),
            (1, 2, 3, 4, 5, 6)
        );
    }

    #[test]
    fn vmangos_honor_groups_kills_and_bonus_by_day_without_reapplying_penalties() {
        let mut database = source(SourceKind::Vmangos);
        database.row(
            "characters",
            &[
                ("guid", Value::Int(10)),
                ("account", Value::Int(1)),
                ("honor_rank_points", Value::Float(4132.5)),
                ("honor_highest_rank", Value::Int(8)),
            ],
        );
        for (kind, points) in [(1, 5.5), (2, 20.0), (3, 8.5)] {
            database.row(
                "character_honor_cp",
                &[
                    ("guid", Value::Int(10)),
                    ("date", Value::Int(20000)),
                    ("type", Value::Int(kind)),
                    ("cp", Value::Float(points)),
                    ("victim_type", Value::Int(if kind == 1 { 4 } else { 3 })),
                    ("victim_id", Value::Int(51)),
                ],
            );
        }
        let characters =
            read_characters(&mut database, Dialect::of(SourceKind::Vmangos), &[1]).unwrap();
        assert_eq!(
            characters[0].victims,
            [MigratedVictim {
                day: 20000,
                victim_source_guid: 51,
                kills: 1
            }]
        );
        let honor = &characters[0].honor;
        assert_eq!((honor.rank_points, honor.highest_rank), (4132.5, 8));
        assert_eq!(honor.days.len(), 1);
        let day = &honor.days[0];
        assert_eq!(
            (
                day.day,
                day.honorable_kills,
                day.dishonorable_kills,
                day.honor
            ),
            (20000, 1, 1, 14.0)
        );
    }

    #[test]
    fn vmangos_rest_and_transfer_lock_come_from_character_flags() {
        let mut database = source(SourceKind::Vmangos);
        for (guid, flags) in [(10, 0x2), (11, 0x4), (12, 0x4_0000)] {
            database.row(
                "characters",
                &[
                    ("guid", Value::Int(guid)),
                    ("account", Value::Int(1)),
                    ("character_flags", Value::Int(flags)),
                ],
            );
        }
        let flags: Vec<_> = read_characters(&mut database, Dialect::of(SourceKind::Vmangos), &[1])
            .unwrap()
            .iter()
            .map(|character| (character.logout_resting, character.locked_for_transfer))
            .collect();
        assert_eq!(flags, [(true, false), (false, true), (false, true)]);
    }

    #[test]
    fn vmangos_hidden_helm_and_cloak_come_from_character_flags() {
        let mut database = source(SourceKind::Vmangos);
        for (guid, flags) in [(10, 0x400), (11, 0x800 | 0x2), (12, 0x2_0000 | 0x2000)] {
            database.row(
                "characters",
                &[
                    ("guid", Value::Int(guid)),
                    ("account", Value::Int(1)),
                    ("character_flags", Value::Int(flags)),
                ],
            );
        }
        let flags: Vec<_> = read_characters(&mut database, Dialect::of(SourceKind::Vmangos), &[1])
            .unwrap()
            .iter()
            .map(|character| character.hide_equipment_flags)
            .collect();
        assert_eq!(flags, [0x400, 0x800, 0]);
    }

    #[test]
    fn vmangos_pvp_flag_and_pvp_desired_come_from_character_flags() {
        let mut database = source(SourceKind::Vmangos);
        for (guid, flags) in [(10, 0x40), (11, 0x40 | 0x1_0000), (12, 0x200 | 0x2_0000)] {
            database.row(
                "characters",
                &[
                    ("guid", Value::Int(guid)),
                    ("account", Value::Int(1)),
                    ("character_flags", Value::Int(flags)),
                ],
            );
        }
        let flags: Vec<_> = read_characters(&mut database, Dialect::of(SourceKind::Vmangos), &[1])
            .unwrap()
            .iter()
            .map(|character| (character.pvp_flagged, character.pvp_desired))
            .collect();
        assert_eq!(flags, [(true, false), (true, true), (false, false)]);
    }

    #[test]
    fn pending_restorations_keep_the_source_row_and_default_empty_stacks_to_one() {
        let mut database = source(SourceKind::Vmangos);
        database.row(
            "characters",
            &[("guid", Value::Int(10)), ("account", Value::Int(1))],
        );
        for (id, owner, count) in [(5, 10, 0), (6, 20, 3), (7, 10, 4)] {
            database.row(
                "character_deleted_items",
                &[
                    ("id", Value::Int(id)),
                    ("player_guid", Value::Int(owner)),
                    ("item_id", Value::Int(2589)),
                    ("stack_count", Value::Int(count)),
                ],
            );
        }
        for _ in 0..2 {
            let characters =
                read_characters(&mut database, Dialect::of(SourceKind::Vmangos), &[1]).unwrap();
            assert_eq!(
                characters[0].restorations,
                [
                    Restoration {
                        id: 5,
                        recipient: 10,
                        entry: 2589,
                        count: 1
                    },
                    Restoration {
                        id: 7,
                        recipient: 10,
                        entry: 2589,
                        count: 4
                    },
                ]
            );
        }
    }

    #[test]
    fn an_item_instance_with_another_owner_still_arrives() {
        let mut database = source(SourceKind::Vmangos);
        database.row(
            "characters",
            &[("guid", Value::Int(10)), ("account", Value::Int(1))],
        );
        database.row(
            "character_inventory",
            &[
                ("guid", Value::Int(10)),
                ("slot", Value::Int(23)),
                ("item_guid", Value::Int(501)),
            ],
        );
        database.row(
            "item_instance",
            &[
                ("guid", Value::Int(501)),
                ("owner_guid", Value::Int(99)),
                ("item_id", Value::Int(2589)),
            ],
        );
        let character =
            &read_characters(&mut database, Dialect::of(SourceKind::Vmangos), &[1]).unwrap()[0];
        assert_eq!(character.items.len(), 1);
        assert!(character.orphan_items.is_empty());
    }

    #[test]
    fn an_inventory_row_without_its_item_instance_is_skipped() {
        let mut database = source(SourceKind::Vmangos);
        database.row(
            "characters",
            &[("guid", Value::Int(10)), ("account", Value::Int(1))],
        );
        database.row(
            "character_inventory",
            &[
                ("guid", Value::Int(10)),
                ("slot", Value::Int(23)),
                ("item_guid", Value::Int(777)),
            ],
        );
        let character =
            &read_characters(&mut database, Dialect::of(SourceKind::Vmangos), &[1]).unwrap()[0];
        assert!(character.items.is_empty());
        assert_eq!(character.orphan_items, [777]);
    }

    #[test]
    fn a_guild_without_a_tabard_reads_as_the_default_emblem() {
        let mut database = source(SourceKind::Vmangos);
        let mut row = vec![("guild_id", Value::Int(3))];
        row.extend(
            Dialect::of(SourceKind::Vmangos)
                .guild_emblem
                .iter()
                .map(|column| (*column, Value::Int(-1))),
        );
        database.row("guild", &row);
        let guilds = read_guilds(&mut database, Dialect::of(SourceKind::Vmangos)).unwrap();
        assert_eq!(guilds[0].emblem, [0; 5]);
    }

    #[test]
    fn an_inventory_row_joins_its_item_instance_and_bag() {
        let mut database = source(SourceKind::Vmangos);
        database.row(
            "characters",
            &[("guid", Value::Int(10)), ("account", Value::Int(1))],
        );
        database.row(
            "character_inventory",
            &[
                ("guid", Value::Int(10)),
                ("bag", Value::Int(500)),
                ("slot", Value::Int(3)),
                ("item_guid", Value::Int(501)),
            ],
        );
        database.row(
            "item_instance",
            &[
                ("guid", Value::Int(501)),
                ("owner_guid", Value::Int(10)),
                ("item_id", Value::Int(2589)),
                ("count", Value::Int(7)),
                ("flags", Value::Int(1)),
                ("enchantments", Value::Text("15 0 0 0 0 0".to_string())),
            ],
        );
        let character =
            &read_characters(&mut database, Dialect::of(SourceKind::Vmangos), &[1]).unwrap()[0];
        assert_eq!(
            character.items,
            [LegacyItem {
                item_guid: 501,
                bag_guid: 500,
                slot: 3,
                entry: 2589,
                count: 7,
                flags: 1,
                enchantments: vec![15, 0, 0, 0, 0, 0],
                random_property_id: 0,
                durability: 0,
                text_id: 0,
                text: None,
                gift: None,
            }]
        );
    }

    #[test]
    fn a_wrapped_item_reads_what_it_holds() {
        let mut database = source(SourceKind::Cmangos);
        database.row(
            "characters",
            &[("guid", Value::Int(10)), ("account", Value::Int(1))],
        );
        database.row(
            "character_inventory",
            &[
                ("guid", Value::Int(10)),
                ("slot", Value::Int(23)),
                ("item", Value::Int(501)),
            ],
        );
        database.row(
            "item_instance",
            &[
                ("guid", Value::Int(501)),
                ("owner_guid", Value::Int(10)),
                ("itemEntry", Value::Int(5043)),
                ("flags", Value::Int(i64::from(WRAPPED_FLAG))),
                ("giftCreatorGuid", Value::Int(11)),
            ],
        );
        database.row(
            "character_gifts",
            &[
                ("item_guid", Value::Int(501)),
                ("entry", Value::Int(2589)),
                ("flags", Value::Int(4)),
            ],
        );
        let character =
            &read_characters(&mut database, Dialect::of(SourceKind::Cmangos), &[1]).unwrap()[0];
        assert_eq!(
            character.items[0].gift,
            Some(LegacyGift {
                entry: 2589,
                flags: 4,
                creator: 11,
            })
        );
    }
}
