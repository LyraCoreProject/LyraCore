// Build-5875 object_type_id byte in update blocks.
pub mod type_id {
    pub const OBJECT: u8 = 0;
    pub const ITEM: u8 = 1;
    pub const CONTAINER: u8 = 2;
    pub const UNIT: u8 = 3;
    pub const PLAYER: u8 = 4;
    pub const GAMEOBJECT: u8 = 5;
    pub const DYNAMICOBJECT: u8 = 6;
    pub const CORPSE: u8 = 7;
}

// OBJECT_FIELD_TYPE contains 1 << TypeId for every inherited type.
pub mod type_mask {
    use super::type_id;
    pub const OBJECT: u32 = 1 << type_id::OBJECT;
    pub const UNIT: u32 = 1 << type_id::UNIT;
    pub const PLAYER_BIT: u32 = 1 << type_id::PLAYER;
    pub const PLAYER: u32 = OBJECT | UNIT | PLAYER_BIT;
    pub const CREATURE: u32 = OBJECT | UNIT;
}

/// Hunter pet power cap from vmangos Unit::GetCreatePowers.
pub const MAX_HUNTER_PET_HAPPINESS: u32 = 1_050_000;

pub mod unit_dynamic_flags {
    pub const LOOTABLE: u32 = 0x0001;
    pub const TAPPED: u32 = 0x0004;
    // Viewer-relative bit; never store it on game_world_entity.
    pub const TAPPED_BY_PLAYER: u32 = 0x0008;
    // This bit means feign death; real corpses use UNIT_FIELD_HEALTH = 0.
    pub const DEAD: u32 = 0x0020;
}

pub mod player_flags {
    pub const GROUP_LEADER: u32 = 0x0001;
    pub const AFK: u32 = 0x0002;
    pub const DND: u32 = 0x0004;
    pub const GM: u32 = 0x0008;

    pub const GHOST: u32 = 0x0010;
    pub const RESTING: u32 = 0x0020;
    pub const FFA_PVP: u32 = 0x0080;
    pub const CONTESTED_PVP: u32 = 0x0100;
    pub const PVP_DESIRED: u32 = 0x0200;
    pub const HIDE_HELM: u32 = 0x0400;
    pub const HIDE_CLOAK: u32 = 0x0800;
    pub const PARTIAL_PLAY_TIME: u32 = 0x1000;
    pub const NO_PLAY_TIME: u32 = 0x2000;
    pub const HIDE_EQUIPMENT: u32 = HIDE_HELM | HIDE_CLOAK;
}

pub mod npc_flags {
    pub const GOSSIP: u32 = 0x0000_0001;
    pub const QUESTGIVER: u32 = 0x0000_0002;
    // Vanilla VENDOR is 0x4; later expansions use a different numbering.
    pub const VENDOR: u32 = 0x0000_0004;
    pub const TAXI: u32 = 0x0000_0008;
    pub const TRAINER: u32 = 0x0000_0010;
    pub const SPIRITHEALER: u32 = 0x0000_0020;
    pub const SPIRITGUIDE: u32 = 0x0000_0040;
    // Vanilla INNKEEPER is 0x80.
    pub const INNKEEPER: u32 = 0x0000_0080;
    pub const BANKER: u32 = 0x0000_0100;
    pub const PETITIONER: u32 = 0x0000_0200;
    pub const TABARDDESIGNER: u32 = 0x0000_0400;
    pub const BATTLEMASTER: u32 = 0x0000_0800;
    pub const AUCTIONEER: u32 = 0x0000_1000;
    pub const STABLEMASTER: u32 = 0x0000_2000;
    // Vanilla REPAIR is 0x4000; 0x1000 is AUCTIONEER.
    pub const REPAIR: u32 = 0x0000_4000;
    // ScriptCommand_ModifyFlags on UNIT_NPC_FLAGS, including quest reward scripts.
    pub const SCRIPT_NPC_FLAGS: u32 = GOSSIP | QUESTGIVER | VENDOR | TRAINER;
}

pub mod go_type {
    pub const DOOR: u8 = 0;
    pub const BUTTON: u8 = 1;
    pub const QUESTGIVER: u8 = 2;
    pub const CHEST: u8 = 3;
    pub const GENERIC: u8 = 5;
    pub const TRAP: u8 = 6;
    pub const CHAIR: u8 = 7;
    pub const TEXT: u8 = 9;
    pub const GOOBER: u8 = 10;
    pub const ELEVATOR: u8 = 11;
    pub const CAMERA: u8 = 13;
    pub const MO_TRANSPORT: u8 = 15;
    pub const SUMMONING_RITUAL: u8 = 18;
    pub const AUCTION_HOUSE: u8 = 20;
    pub const SPELLCASTER: u8 = 22;
    // Meeting Stones send CMSG_MEETINGSTONE_JOIN, not CMSG_GAMEOBJ_USE.
    pub const MEETINGSTONE: u8 = 23;
    pub const FLAG_STAND: u8 = 24;
    pub const FISHING_NODE: u8 = 17;
    pub const FISHING_HOLE: u8 = 25;
    // Legacy imports and fixtures mark gathering chests with type 25 and a skill line.
    pub const GATHER: u8 = 25;
    pub const FLAG_DROP: u8 = 26;
    pub const CAPTURE_POINT: u8 = 29;
}

// Door, button and goober templates store raw 16.16 auto-close time in data0 and
// these type-specific activation settings in data1.
pub mod go_activation {
    pub const DESPAWN: u32 = 1;
    pub const CONSUMABLE: u32 = 2;
    pub const CUSTOM_ANIM: u32 = 4;
    pub const START_OPEN: u32 = 8;
}

// Build 5875 stores visibility flags in byte 3 of UNIT_FIELD_BYTES_1.
pub mod unit_vis_flags {
    pub const GHOST: u32 = 0x0100_0000;
    pub const CREEP: u32 = 0x0200_0000;
}

// UNIT_FIELD_BYTES_2 byte 0 is sheath state; item_template.sheath is the stow location.
pub mod sheath_state {
    pub const UNARMED: u8 = 0;
    pub const MELEE: u8 = 1;
    pub const RANGED: u8 = 2;

    pub fn is_valid(state: u8) -> bool {
        matches!(state, UNARMED | MELEE | RANGED)
    }

    pub fn packed_with(unit_bytes_2: u32, state: u8) -> u32 {
        (unit_bytes_2 & 0xFFFF_FF00) | state as u32
    }
}

/// CreatureFlagsExtra bits consumed independently of the packed unit traits.
pub mod creature_extra {
    pub const NO_UNREACHABLE_EVADE: u32 = 0x0000_0008;
    pub const NO_MOVEMENT_PAUSE: u32 = 0x0000_0020;
    pub const NO_TARGET: u32 = 0x0002_0000;
    pub const CAN_ASSIST: u32 = 0x0008_0000;
    pub const MASK: u32 = NO_UNREACHABLE_EVADE | NO_MOVEMENT_PAUSE | NO_TARGET | CAN_ASSIST;
}

/// A creature template's `traits`: behavior bits the Module defines. The importer maps World Source
/// flags onto them.
pub mod creature_traits {
    pub const UNKILLABLE: u32 = 1 << 0;
    pub const SESSILE: u32 = 1 << 1;
    pub const NO_REGENERATION: u32 = 1 << 2;
    pub const DESPAWNS_INSTANTLY: u32 = 1 << 3;
    pub const NO_MELEE: u32 = 1 << 4;
    pub const NO_CRUSHING_BLOWS: u32 = 1 << 5;
    pub const KEEPS_POSITIVE_AURAS: u32 = 1 << 6;
    pub const NO_KILL_XP: u32 = 1 << 7;
    pub const IGNORES_SIGHT: u32 = 1 << 8;
    pub const APPEARS_DEAD: u32 = 1 << 9;
    /// A unit row only: the creature has a rest state to take back at home.
    pub const RESTS: u32 = 1 << 10;
    /// vmangos `xp_multiplier` 0: the kill gives no experience, so a civilian is a Dishonorable Kill.
    pub const ZERO_XP_MULTIPLIER: u32 = 1 << 11;
    /// vmangos `LOCK_TAPPERS_TO_RAID_ON_DEATH`: its death in a raid gives a Raid Lockout.
    pub const LOCKS_RAID: u32 = 1 << 12;
    /// vmangos `CAN_WIELD_LOOT`: the creature rolls its loot as it takes its equipment, shows the
    /// weapons it rolled and drops that loot at death.
    pub const WIELDS_LOOT: u32 = 1 << 13;
    /// vmangos inhabit_type includes INHABIT_AIR.
    pub const CAN_FLY: u32 = 1 << 14;
    /// NO_AGGRO or a disabled detection range prevents pulls but permits stealth alerts.
    pub const NO_PROXIMITY: u32 = 1 << 15;
    /// vmangos `CREATURE_FLAG_EXTRA_NO_LEASH_EVADE`: no target's distance makes it evade.
    pub const NO_LEASH_EVADE: u32 = 1 << 16;
    /// vmangos `CREATURE_FLAG_EXTRA_ALWAYS_RUN`: it runs where its idle movement would walk.
    pub const ALWAYS_RUN: u32 = 1 << 17;
    /// vmangos `CREATURE_FLAG_EXTRA_INVISIBLE`: no Character ever sees it, as a trigger.
    pub const INVISIBLE: u32 = 1 << 18;
    /// vmangos `Creature::InitializeReactState`: NO_TARGET, static IGNORE_COMBAT or INVISIBLE
    /// starts each life REACT_PASSIVE, so it neither pulls nor fights back until a script says so.
    pub const PASSIVE: u32 = 1 << 19;
    pub const FRIENDLY_ONLY: u32 = 1 << 20;
    pub const FLOATING: u32 = 1 << 21;
    pub const PVP_PROXIMITY_ONLY: u32 = 1 << 22;
    /// A kill on an instanceable map reaches the entire instance.
    pub const CORPSE_RAID: u32 = 1 << 23;
    /// CREATURE_FLAG_EXTRA_GUARD also controls the death alert independently of AI selection.
    pub const GUARD: u32 = 1 << 24;
    pub const GUARD_AI: u32 = 1 << 25;
    pub const NO_THREAT_LIST: u32 = 1 << 26;
    pub const TOTEM_AI: u32 = 1 << 27;
    pub const NO_BACKING: u32 = 1 << 28;
    pub const NO_ASSIST: u32 = 1 << 29;
    pub const NO_WOUNDED_SLOWDOWN: u32 = 1 << 30;
    pub const ALWAYS_CRUSH: u32 = 1 << 31;
    /// The template bits a creature copies onto its unit row.
    pub const ON_UNIT: u32 = UNKILLABLE
        | FRIENDLY_ONLY
        | FLOATING
        | PVP_PROXIMITY_ONLY
        | NO_ASSIST
        | NO_BACKING
        | NO_THREAT_LIST
        | SESSILE
        | NO_REGENERATION
        | DESPAWNS_INSTANTLY
        | NO_MELEE
        | NO_CRUSHING_BLOWS
        | ALWAYS_CRUSH
        | KEEPS_POSITIVE_AURAS
        | WIELDS_LOOT
        | NO_LEASH_EVADE
        | ALWAYS_RUN
        | INVISIBLE
        | PASSIVE;
}

/// The vmangos `CreatureImmunityFlags` bits the Module reads from a template's `immunity_flags`.
pub mod creature_immunity {
    pub const TAUNT: u32 = 0x02;
    pub const MOD_STAT: u32 = 0x04;
    pub const MOD_CAST_SPEED: u32 = 0x08;
    pub const DISEASE: u32 = 0x10;
    pub const POISON: u32 = 0x20;
    pub const CURSE: u32 = 0x40;
}

/// The vmangos `SpawnFlags` bits the Module reads from a spawn's `spawn_flags`.
pub mod creature_spawn_flags {
    pub const DISABLED: u32 = 0x02;
    pub const ACTIVE: u32 = 0x01;
    pub const RANDOM_RESPAWN_TIME: u32 = 0x04;
    pub const DYNAMIC_RESPAWN_TIME: u32 = 0x08;
    pub const FORCE_DYNAMIC_ELITE: u32 = 0x10;
    pub const EVADE_OUT_HOME_AREA: u32 = 0x20;
    pub const NOT_VISIBLE: u32 = 0x40;
    pub const DEAD: u32 = 0x80;
}

pub mod emote {
    // Emotes.dbc of build 5875: the rows whose EmoteSpecProc is 1 or 2.
    const STATES: [u32; 25] = [
        10, 12, 13, 26, 27, 28, 29, 30, 64, 65, 68, 69, 93, 133, 173, 193, 214, 233, 234, 313, 333,
        353, 373, 375, 376,
    ];

    // The other nonzero Emotes.dbc rows in build 5875 have EmoteSpecProc 0.
    // Later protocol enums include extra IDs that this client cannot play.
    pub fn is_one_shot(emote_id: u32) -> bool {
        matches!(emote_id,
            1..=7 | 11 | 14..=25 | 33..=39 | 43..=45 | 48 | 50..=51 | 53..=54 |
            60..=61 | 66 | 70..=71 | 92 | 94 | 113 | 153 | 213 | 253..=254 |
            273..=275 | 293 | 374)
    }

    /// An emote a unit holds in UNIT_NPC_EMOTESTATE until another replaces it.
    pub fn is_state(emote_id: u32) -> bool {
        STATES.contains(&emote_id)
    }
}

pub mod unit_flags {
    pub const SKINNABLE: u32 = 0x0400_0000;
    pub const SPAWNING: u32 = 0x0000_0002;
    pub const REMOVE_CLIENT_CONTROL: u32 = 0x0000_0004;
    pub const PLAYER_CONTROLLED: u32 = 0x0000_0008;
    // vmangos d9173eca UnitDefines.h, exposed to the client by UnitIsPlusMob.
    pub const PLUS_MOB: u32 = 0x0000_0040;
    pub const NOT_ATTACKABLE_1: u32 = 0x0000_0080;
    pub const IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
    pub const IMMUNE_TO_NPC: u32 = 0x0000_0200;
    /// vmangos `UNIT_FLAG_LOOTING`: a Character with a corpse's Loot Window open.
    pub const LOOTING: u32 = 0x0000_0400;
    pub const PVP: u32 = 0x0000_1000;
    pub const DISARMED: u32 = 0x0020_0000;
    pub const SILENCED: u32 = 0x0000_2000;
    pub const PACIFIED: u32 = 0x0002_0000;
    pub const STUNNED: u32 = 0x0004_0000;
    pub const NOT_SELECTABLE: u32 = 0x0200_0000;
    /// vmangos `UNIT_FLAG_POSSESSED`: a Character's client moves the unit.
    pub const POSSESSED: u32 = 0x0100_0000;
    pub const IN_COMBAT: u32 = 0x0008_0000;
    pub const TAXI_FLIGHT: u32 = 0x0010_0000;

    /// Command 4 can override spawning, rank, attack protection, both immunities, pacification, stun and selection.
    pub const SCRIPT_UNIT_FLAGS: u32 = SPAWNING
        | PLUS_MOB
        | NOT_ATTACKABLE_1
        | IMMUNE_TO_PLAYER
        | IMMUNE_TO_NPC
        | PACIFIED
        | STUNNED
        | NOT_SELECTABLE;
}

pub mod tracer_spell {
    pub const SPELL_ID: u32 = 6673;
    pub const AURA_SLOTS: u8 = 48; // Total UNIT_FIELD_AURA slots.
                                   // Slots 0..32 render buffs; slots 32..48 render debuffs.
    pub const BUFF_SLOT_COUNT: u8 = 32;
    pub const AURA_FLAGS: u8 = 0x09;
}

pub mod starter_item {
    pub const ENTRY: u32 = 25;
    // Vanilla inventory slots: equipment 0..18, bags 19..22, backpack 23..38.
    pub const BACKPACK_SLOT_0: u8 = 23;
    pub const MAINHAND_SLOT: u8 = 15;
    pub const CLASS_WEAPON: u8 = 2;
    pub const SUBCLASS_SWORD_1H: u8 = 7;
    pub const QUALITY_POOR: u8 = 0;
    pub const INVTYPE_WEAPON_MAINHAND: u8 = 21;
    pub const ITEM_LEVEL: u8 = 2;
    pub const REQUIRED_LEVEL: u8 = 1;
    pub const MAX_DURABILITY: u32 = 20;
    pub const BUY_PRICE: u32 = 35; // Copper.
    pub const SELL_PRICE: u32 = 7; // Copper.
    pub const DISPLAY_ID: u32 = 1542;
    pub const DAMAGE_MIN: f32 = 1.0;
    pub const DAMAGE_MAX: f32 = 3.0;
    pub const DELAY_MS: u32 = 1900;

    pub const HEARTHSTONE_ENTRY: u32 = 6948;
    // Last backpack slot avoids the class outfit, which fills upward from slot 23.
    pub const HEARTHSTONE_SLOT: u8 = 38;
}

pub mod dual_wield {
    pub const SPELL_ID: u32 = 674;
}

// The learned passive grants proficiency; the trainer wrapper only teaches it.
pub mod armor_proficiency {
    pub const PLATE_PASSIVE_SPELL_ID: u32 = 750;
    pub const PLATE_TRAINER_SPELL_ID: u32 = 7109;
    pub const MAIL_PASSIVE_SPELL_ID: u32 = 8737;
    pub const MAIL_TRAINER_SPELL_ID: u32 = 8738;
}

// Movement speeds are in yards per second; vanilla has no flight speed fields.
pub mod speeds {
    pub const WALK: f32 = 2.5;
    pub const RUN: f32 = 7.0;
    pub const CHARGE: f32 = 25.0;
    pub const RUN_BACK: f32 = 4.5;
    pub const SWIM: f32 = 4.722_222;
    pub const SWIM_BACK: f32 = 2.5;
    pub const TURN_RATE: f32 = 3.141_594;
}

pub mod start_human_warrior {
    pub const RACE: u8 = 1;
    pub const CLASS: u8 = 1;
    pub const MAP_ID: u32 = 0;
    pub const ZONE_ID: u32 = 12;
    pub const X: f32 = -8949.95;
    pub const Y: f32 = -132.493;
    pub const Z: f32 = 83.5312;
    pub const ORIENTATION: f32 = 0.0;
}

// Taxi node ids are one-based bit positions in a fixed eight-word mask.
pub mod taxi_protocol {
    pub const NODE_MASK_WORDS: u32 = 8;
    pub const CLIENT_NODE_ID_MIN: u32 = 1;
    pub const CLIENT_NODE_ID_MAX: u32 = NODE_MASK_WORDS * u32::BITS;
    pub const REPLY_STATUS: u8 = 1;
    pub const REPLY_OPEN: u8 = 2;
    pub const REPLY_ACTIVATE: u8 = 3;
    pub const REPLY_NEW_PATH: u8 = 4;

    // Activation results match vanilla ActivateTaxiReply discriminants.
    pub const ACTIVATE_OK: u8 = 0;
    pub const ACTIVATE_UNSPECIFIED_SERVER_ERROR: u8 = 1;
    pub const ACTIVATE_NO_SUCH_PATH: u8 = 2;
    pub const ACTIVATE_NOT_ENOUGH_MONEY: u8 = 3;
    pub const ACTIVATE_TOO_FAR_AWAY: u8 = 4;
    pub const ACTIVATE_NO_VENDOR_NEARBY: u8 = 5;
    pub const ACTIVATE_NOT_VISITED: u8 = 6;
    pub const ACTIVATE_PLAYER_BUSY: u8 = 7;
    pub const ACTIVATE_PLAYER_ALREADY_MOUNTED: u8 = 8;
    pub const ACTIVATE_PLAYER_SHAPE_SHIFTED: u8 = 9;
    pub const ACTIVATE_PLAYER_MOVING: u8 = 10;
    pub const ACTIVATE_SAME_NODE: u8 = 11;
    pub const ACTIVATE_NOT_STANDING: u8 = 12;
}

// Reserved storage ids survive DBC import; client ids must fit the vanilla taxi mask.
pub mod taxi_fixture {
    pub const STORAGE_ID_FLOOR: u32 = 5_090_000;

    pub const SOURCE_NODE_STORAGE_ID: u32 = 5_090_100;
    pub const DESTINATION_NODE_STORAGE_ID: u32 = 5_090_101;
    pub const PATH_ID: u32 = 5_090_102;
    pub const POINT_IDS: [u32; 3] = [5_090_103, 5_090_104, 5_090_105];

    pub const SOURCE_CLIENT_NODE_ID: u32 = super::taxi_protocol::CLIENT_NODE_ID_MAX - 1;
    pub const DESTINATION_CLIENT_NODE_ID: u32 = super::taxi_protocol::CLIENT_NODE_ID_MAX;

    pub const MAP_ID: u32 = super::start_human_warrior::MAP_ID;
    pub const SOURCE_X: f32 = super::start_human_warrior::X + 5.0;
    pub const SOURCE_Y: f32 = super::start_human_warrior::Y - 5.0;
    pub const SOURCE_Z: f32 = super::start_human_warrior::Z;
    pub const DESTINATION_X: f32 = SOURCE_X + 60.0;
    pub const DESTINATION_Y: f32 = SOURCE_Y;
    pub const DESTINATION_Z: f32 = SOURCE_Z;
    pub const MIDPOINT_X: f32 = SOURCE_X + 30.0;
    pub const MIDPOINT_Y: f32 = SOURCE_Y;
    pub const MIDPOINT_Z: f32 = SOURCE_Z + 12.0;

    pub const SOURCE_NAME: &str = "Northshire Test Flight";
    pub const DESTINATION_NAME: &str = "Northshire Test Landing";
    pub const FARE: u32 = 25;
    // TaxiNodes.dbc stores the Horde display id before the Alliance display id.
    pub const MOUNT_DISPLAY_HORDE: u32 = 295;
    pub const MOUNT_DISPLAY_ALLIANCE: u32 = 1147;

    pub const FLIGHT_MASTER_ENTRY: u32 = 51_006;
    pub const FLIGHT_MASTER_GUID: u64 = crate::guid::creature(FLIGHT_MASTER_ENTRY, 1);
}

pub mod gossip_option {
    /// Signed action_menu_id -1 in the source. Zero keeps the current menu open.
    pub const CLOSE_MENU: u32 = u32::MAX;
    pub const GOSSIP: u32 = 1;
    pub const QUESTGIVER: u32 = 2;
    pub const VENDOR: u32 = 3;
    pub const TAXI: u32 = 4;
    pub const TRAINER: u32 = 5;
    pub const SPIRITHEALER: u32 = 6;
    pub const SPIRITGUIDE: u32 = 7;
    pub const INNKEEPER: u32 = 8;
    pub const BANKER: u32 = 9;
    pub const PETITIONER: u32 = 10;
    pub const TABARDDESIGNER: u32 = 11;
    pub const BATTLEFIELD: u32 = 12;
    pub const AUCTIONEER: u32 = 13;
    pub const STABLEPET: u32 = 14;
    pub const ARMORER: u32 = 15;
    // The dump encodes talent reset as GOSSIP; the importer reclassifies its option text.
    pub const UNLEARNTALENTS: u32 = 16;
    pub const UNLEARNPETSKILLS: u32 = 17;
}

pub const MIN_TALENT_LEVEL: u8 = 10;

// Persisted encodings: retain values 0–3 when adding condition kinds.
pub mod gossip_condition {
    pub const NONE: u32 = 0;
    /// An active quest: value2 is 0 for either state, 1 incomplete, or 2 complete.
    pub const QUEST_TAKEN: u32 = 1;
    pub const QUEST_REWARDED: u32 = 2;
    /// An explicitly unavailable option, including unsupported inline source conditions.
    pub const NEVER: u32 = 3;
    /// value1 is the level; value2 is 0 equal, 1 at least, or 2 at most.
    pub const LEVEL: u32 = 4;
    /// value1 is the source team id, 469 Alliance or 67 Horde.
    pub const TEAM: u32 = 5;
    /// value1 and value2 are race and class masks; a zero mask is unrestricted.
    pub const RACE_CLASS: u32 = 6;
    /// value1 names a retained source row in game_gossip_condition.
    pub const REFERENCE: u32 = 7;
    pub const QUEST_NONE: u32 = 8;
    /// A gossip line with an empty NPC mask. Only objects offer it, subject to condition value1.
    pub const GAMEOBJECT: u32 = 9;
}

/// `game_realm.realm_type` values, as vmangos `RealmType` numbers them.
pub mod realm_type {
    pub const PVP: u32 = 1;
    pub const RP: u32 = 6;
    pub const RP_PVP: u32 = 8;
    pub const FFA_PVP: u32 = 16;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_type_mask_is_0x19() {
        assert_eq!(type_mask::PLAYER, 0x19);
    }

    #[test]
    fn packing_a_sheath_state_preserves_the_other_three_bytes() {
        let neighbours = 0xAB_CD_EF_00_u32;
        assert_eq!(
            sheath_state::packed_with(neighbours, sheath_state::MELEE),
            0xAB_CD_EF_01
        );
        assert_eq!(
            sheath_state::packed_with(0xAB_CD_EF_02, sheath_state::UNARMED),
            0xAB_CD_EF_00
        );
    }

    #[test]
    fn creature_type_mask_is_0x9() {
        assert_eq!(type_mask::CREATURE, 0x9);
    }

    #[test]
    fn gossip_option_actions_are_distinct() {
        use gossip_option::*;
        let mut codes = [
            GOSSIP,
            QUESTGIVER,
            BANKER,
            VENDOR,
            TAXI,
            TRAINER,
            SPIRITHEALER,
            INNKEEPER,
        ];
        codes.sort_unstable();
        assert_eq!(
            codes.windows(2).filter(|w| w[0] == w[1]).count(),
            0,
            "gossip_option action codes must not collide"
        );
        assert_eq!(
            (
                GOSSIP,
                QUESTGIVER,
                VENDOR,
                TAXI,
                TRAINER,
                SPIRITHEALER,
                INNKEEPER,
                BANKER
            ),
            (1, 2, 3, 4, 5, 6, 8, 9)
        );
    }

    #[test]
    fn a_state_emote_is_one_emotes_dbc_marks_as_held() {
        // EMOTE_STATE_DANCE and EMOTE_STATE_WORK hold; EMOTE_ONESHOT_CHEER plays once.
        assert!(emote::is_state(10) && emote::is_state(233));
        assert!(!emote::is_state(4) && !emote::is_state(0));
        assert!(emote::is_one_shot(4) && emote::is_one_shot(374));
        for id in [0, 8, 233, 376, 377, u32::MAX] {
            assert!(!emote::is_one_shot(id));
        }
        assert_eq!((1..=376).filter(|&id| emote::is_one_shot(id)).count(), 52);
    }

    // Imported `game_gossip_condition.kind` rows store these values.
    #[test]
    fn gossip_condition_keeps_existing_persisted_values() {
        assert_eq!(
            (
                gossip_condition::NONE,
                gossip_condition::QUEST_TAKEN,
                gossip_condition::QUEST_REWARDED,
                gossip_condition::NEVER
            ),
            (0, 1, 2, 3),
        );
    }
}

/// Fields with independent translations in the World Source.
pub mod localized_text {
    pub const CREATURE: u32 = 1;
    pub const SUBNAME: u32 = 2;
    pub const GAMEOBJECT: u32 = 3;
    pub const ITEM: u32 = 4;
    pub const DESCRIPTION: u32 = 5;
    pub const AREA: u32 = 6;
    pub const MALE: u32 = 7;
    pub const FEMALE: u32 = 8;
    pub const TITLE: u32 = 9;
    pub const DETAILS: u32 = 10;
    pub const OBJECTIVES: u32 = 11;
    pub const OFFER: u32 = 12;
    pub const REQUEST: u32 = 13;
    pub const END: u32 = 14;
    pub const LABEL1: u32 = 15;
    pub const LABEL2: u32 = 16;
    pub const LABEL3: u32 = 17;
    pub const LABEL4: u32 = 18;
    pub const PAGE: u32 = 19;
    pub const POI: u32 = 20;
    pub const TRAINER: u32 = 21;
    pub const SYSTEM: u32 = 22;
    pub const GREETING_CREATURE: u32 = 23;
    pub const GREETING_OBJECT: u32 = 24;
    pub const PROPERTY_SUFFIX: u32 = 26;
    pub const SYSTEM_DEFAULT: u32 = 27;
    pub const SPELL_NAME: u32 = 28;
    pub const GOSSIP: u32 = 25;

    // ObjectMgr::LoadGossipMenuItemsLocales uses MAKE_PAIR32(menu_id, id).
    pub fn gossip_option(menu: u16, slot: u16) -> u32 {
        u32::from(menu) | (u32::from(slot) << 16)
    }

    pub fn key(field: u32, entry: u32) -> u64 {
        (u64::from(field) << 32) | u64::from(entry)
    }
}
