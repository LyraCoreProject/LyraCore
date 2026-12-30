//! Finished CREATEs of units and GameObjects: docs/architecture.md#held-creates.

use std::cell::RefCell;

use lyracore_protocol::codec::{HeldCreate, ObservedSpeed};
use rustc_hash::FxHashMap;
use spacetimedb::{ReducerContext, Table};

use crate::battleground::tables::{game_battleground_object, game_battleground_player};
use crate::combat::engage::game_melee_attack;
use crate::creatures::catalogue::{game_creature_display, game_display_combat_reach};
use crate::creatures::eventai::mobility::{
    game_creature_ai_summon_expiry, game_creature_ai_summon_origin,
};
use crate::creatures::eventai::tables::game_creature_ai_state;
use crate::creatures::spawn::game_creature_template;
use crate::duel::game_duel;
use crate::encounter::game_encounter_equip;
use crate::form::tables::game_form;
use crate::gameobject::fishing::game_fishing_channel;
use crate::gameobject::script::game_script_object_flags;
use crate::gameobject::{
    game_active_door_or_button, game_gameobject, game_gameobject_query,
    game_gameobject_summoned_spawn, game_gameobject_template,
};
use crate::group::game_group_member;
use crate::guild::game_guild_member;
use crate::items::equip_slot;
use crate::items::tables::{game_item_instance, game_item_query, game_item_template};
use crate::loot::tag::game_creature_quest_tap;
use crate::native::aura::game_native_channel_reset;
use crate::native::game_native_player;
use crate::pvp::game_contested_pvp_timer;
use crate::pvp::plaguelands::game_plaguelands_banner;
use crate::spell::charm::game_charm;
use crate::spell::tables::{game_aura, game_ground_area, game_pending_cast, game_spell};
use crate::transport::game_transport_passenger;
use crate::{game_world_entity, WorldEntity};

pub(crate) struct Held {
    pub(crate) create: HeldCreate,
    /// The entry of a GameObject that a quest of the viewer can activate.
    pub(crate) quest_object: Option<u32>,
}

impl Held {
    #[cfg(any(test, feature = "conformance_test_fixture"))]
    fn nothing(guid: u64) -> Self {
        use lyracore_protocol::codec::build_dynamicobject_create_object;
        let create = build_dynamicobject_create_object(guid, 0, 0, 0., 0., 0., 0.).held();
        Self {
            create: create.expect("an object that stands still"),
            quest_object: None,
        }
    }
}

struct Entry {
    /// Drops the CREATEs that a write to the table can change.
    watch: fn(&ReducerContext) -> bool,
    /// Writes a row about an object, to prove that `watch` tells of it.
    #[cfg(feature = "conformance_test_fixture")]
    probe: fn(&mut super::probe::Probe),
}

macro_rules! entry {
    ($table:ident, $written:expr $(, $name:expr)+) => {
        Entry {
            watch: |ctx| ctx.db.$table().on_write($written),
            #[cfg(feature = "conformance_test_fixture")]
            probe: |probe| {
                $(probe.row(probe.ctx.db.$table(), $name);)+
            },
        }
    };
}

macro_rules! about {
    ($table:ident.$key:ident) => {
        about!($table, |row| [row.$key, 0], |row, guid| row.$key = guid)
    };
    ($table:ident, $of:expr $(, $name:expr)+) => {
        entry!(
            $table,
            |before, after| written(before.map($of), after.map($of))
            $(, $name)+
        )
    };
}

/// A row that is often written for something that no CREATE shows.
macro_rules! shown {
    ($table:ident, $of:expr, $shown:expr, $name:expr) => {
        entry!(
            $table,
            |before, after| {
                if before.is_none() || after.is_none() || before.map($shown) != after.map($shown) {
                    written(before.map($of), after.map($of));
                }
            },
            $name
        )
    };
}

/// Imports and edits of content write it.
macro_rules! content {
    ($table:ident) => {
        entry!($table, |_, _| written(None, None), |_, _| ())
    };
}

/// The tables that can change a held CREATE. `visibility::Unit::is_same_for_all` says which units are held.
const TABLES: &[Entry] = &[
    entry!(game_world_entity, unit_written, |row, guid| row.guid = guid),
    // A channel shows at its caster.
    about!(
        game_aura,
        |row| [row.target_guid, row.caster_guid],
        |row, guid| row.target_guid = guid,
        |row, guid| row.caster_guid = guid
    ),
    about!(
        game_charm,
        |row| [row.charmer_guid, row.charmed_guid],
        |row, guid| row.charmer_guid = guid,
        |row, guid| row.charmed_guid = guid
    ),
    about!(
        game_duel,
        |row| [row.initiator_guid, row.challenged_guid],
        |row, guid| row.initiator_guid = guid,
        |row, guid| row.challenged_guid = guid
    ),
    about!(game_melee_attack.attacker_guid),
    about!(game_pending_cast.caster_guid),
    about!(game_transport_passenger.character_guid),
    about!(game_creature_quest_tap.creature_guid),
    about!(game_creature_ai_summon_origin.creature_guid),
    about!(game_creature_ai_summon_expiry.creature_guid),
    about!(game_encounter_equip.creature_guid),
    about!(game_battleground_object.copy),
    about!(game_battleground_player.character_guid),
    about!(game_group_member.character_guid),
    about!(game_guild_member.character_guid),
    about!(game_contested_pvp_timer.character_guid),
    about!(game_native_channel_reset.character_guid),
    about!(game_fishing_channel.owner_guid),
    about!(game_ground_area.caster_guid),
    about!(
        game_item_instance,
        |row| [
            if row.slot <= equip_slot::END {
                row.owner_guid
            } else {
                0
            },
            0
        ],
        |row, guid| row.owner_guid = guid
    ),
    shown!(
        game_creature_ai_state,
        |row| [row.creature_guid, 0],
        |row| row.channel_shard,
        |row, guid| row.creature_guid = guid
    ),
    shown!(
        game_native_player,
        |row| [row.character_guid, 0],
        |row| row.confirmed_speed(ObservedSpeed::Run).map(f32::to_bits),
        |row, guid| row.character_guid = guid
    ),
    about!(game_gameobject.guid),
    about!(game_script_object_flags.guid),
    about!(game_gameobject_summoned_spawn.guid),
    about!(game_active_door_or_button.guid),
    about!(game_plaguelands_banner.guid),
    content!(game_creature_template),
    content!(game_creature_display),
    content!(game_display_combat_reach),
    content!(game_item_template),
    content!(game_item_query),
    content!(game_spell),
    content!(game_form),
    content!(game_gameobject_template),
    content!(game_gameobject_query),
];

thread_local! {
    static HELD: RefCell<FxHashMap<u64, Held>> = RefCell::default();
}

/// `send` must not write to a table. It gets the CREATE of the object, if one is held.
pub(crate) fn with<T>(guid: u64, send: impl FnOnce(&Held) -> T) -> Option<T> {
    if !super::follows() {
        return None;
    }
    HELD.with_borrow(|held| held.get(&guid).map(send))
}

pub(crate) fn hold(guid: u64, create: Held) {
    if super::follows() {
        HELD.with_borrow_mut(|held| held.insert(guid, create));
    }
}

pub(super) fn watch(ctx: &ReducerContext) -> bool {
    TABLES.iter().all(|table| (table.watch)(ctx))
}

/// Drops the CREATEs of the objects that a row was about and is about now, or all if it names none.
fn written(before: Option<[u64; 2]>, after: Option<[u64; 2]>) {
    HELD.with_borrow_mut(|held| {
        if before.is_none() && after.is_none() {
            held.clear();
        }
        for guid in before
            .into_iter()
            .chain(after.filter(|_| before != after))
            .flatten()
        {
            if guid != 0 {
                held.remove(&guid);
            }
        }
    });
}

fn unit_written(before: Option<&WorldEntity>, after: Option<&WorldEntity>) {
    if crate::world::writes_only_the_place() {
        return;
    }
    if let (Some(before), Some(after)) = (before, after) {
        if shows_the_same(before, after) {
            return;
        }
    }
    let guid = |unit: &WorldEntity| [unit.guid, 0];
    written(before.map(guid), after.map(guid));
}

/// Whether both rows give the same CREATE to others. The sender reads the place itself.
fn shows_the_same(a: &WorldEntity, b: &WorldEntity) -> bool {
    macro_rules! same {
        // Without a branch for each field. Nearly always all are the same.
        ($($field:ident)+) => { $((a.$field == b.$field))&+ };
    }
    same!(health max_health power max_power target_guid unit_flags dynamic_flags aura_state dead
        unit_bytes_0 unit_bytes_1 unit_bytes_2 player_flags player_bytes player_bytes_2 player_bytes_3
        display_id native_display_id mount_display_id emote_state scale_x level faction_template
        npc_flags owner_guid entry type_mask map_id instance_id base_attack_time_ms run_speed_mult_bp
        hidden_energy reserve_power_type reserve_power reserve_max_power charm_pet_number
        charm_name_timestamp)
}

pub(crate) fn start_over() {
    HELD.take();
}

/// Fails with the writes that no watcher told of.
#[cfg(feature = "conformance_test_fixture")]
#[spacetimedb::reducer]
pub fn debug_probe_held_creates(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if !super::ready(ctx) {
        return Err("no CREATE is held here".into());
    }
    let silent = TABLES.iter().flat_map(|table| {
        let dropped = |guid| with(guid, |_| ()).is_none();
        super::probe::run(
            ctx,
            table.probe,
            |guid| hold(guid, Held::nothing(guid)),
            dropped,
        )
    });
    super::probe::verdict(silent.collect())
}

#[cfg(test)]
mod tests {
    use spacetimedb::sats::algebraic_value::ser::value_serialize;
    use spacetimedb::sats::{bsatn, AlgebraicType, AlgebraicValue};
    use spacetimedb::spacetimedb_lib::db::raw_def::v9::RawModuleDefV9Builder;

    use super::*;

    /// No CREATE for others shows these columns, or its sender reads them itself. A new column
    /// belongs here or in `shows_the_same`.
    const KEEP_THE_CREATE: &str = "
        guid owner_identity account_id x y z orientation grid_x grid_y last_move_ms xp
        next_level_xp money strength agility stamina intellect spirit armor leg_ends_ms wp_target
        movement_flags combat_until_ms pickpocketed next_swing_spell overpower_until_ms
        revenge_until_ms stance skinned mana_regen_paused_until_ms death_expire_micros godmode
        resting cell sheet_str_bonus sheet_agi_bonus sheet_sta_bonus sheet_int_bonus
        sheet_spi_bonus sheet_ap_base sheet_ap_mods sheet_dmg_min sheet_dmg_max sheet_crit_bp
        bank_bag_slots zone_id sheet_ranged_ap sheet_ranged_dmg_min sheet_ranged_dmg_max
        regeneration_pending combat_active simulation_indexed sheet_ap_modifiers
        sheet_ranged_ap_modifiers sheet_ranged_dmg_min_fraction sheet_ranged_dmg_max_fraction
        sheet_ranged_crit_bp sheet_ap_multiplier sheet_ranged_ap_multiplier swing_time_ms
        off_hand_swing_time_ms melee_school traits ranged_swing_time_ms defense_target
        hunter_parry_target hunter_parry_until_ms visibility_milliyards gm_chat gm_invisible
        no_kill_reward undetectable_until_ms world_entry_micros redemption_killer
        sheet_track_resources sheet_block_pct sheet_dodge_pct sheet_parry_pct
        sheet_dmg_min_fraction sheet_dmg_max_fraction sheet_track_creatures sheet_scaled_stats
        sheet_crit_pct sheet_ranged_crit_pct mana_regen_channel sheet_details
        main_hand_base_cleared movement_received_micros
    ";

    fn hold(guid: u64) {
        HELD.with_borrow_mut(|held| held.insert(guid, Held::nothing(guid)));
    }

    fn held() -> Vec<u64> {
        let mut held: Vec<_> = HELD.with_borrow(|held| held.keys().copied().collect());
        held.sort();
        held
    }

    #[test]
    fn a_written_row_drops_the_creates_of_its_old_and_its_new_object() {
        [7, 8, 9].into_iter().for_each(hold);
        written(Some([7, 0]), Some([8, 0]));
        assert_eq!(held(), [9]);
    }

    #[test]
    fn a_write_that_names_no_row_drops_every_create() {
        [7, 8].into_iter().for_each(hold);
        written(None, None);
        assert!(held().is_empty());
    }

    #[test]
    fn a_step_keeps_the_create_of_its_unit_and_a_wound_drops_it() {
        let mut unit = WorldEntity::blank(7, 0, 0, [0.; 4]);
        unit.health = 10;
        hold(7);
        let mut after = unit.clone();
        (after.x, after.cell, after.movement_flags) = (3., 4, 1);
        unit_written(Some(&unit), Some(&after));
        assert_eq!(held(), [7]);
        after.health = 9;
        unit_written(Some(&unit), Some(&after));
        assert!(held().is_empty());
        hold(7);
        unit_written(Some(&unit), None);
        assert!(held().is_empty());
    }

    #[test]
    fn a_change_of_every_other_column_drops_the_create() {
        let mut types = RawModuleDefV9Builder::new();
        let AlgebraicType::Ref(row) = types.add_type::<WorldEntity>() else {
            unreachable!("a row type has a name")
        };
        let columns = types.typespace()[row].as_product().unwrap();
        let unit = WorldEntity::blank(7, 0, 0, [0.; 4]);
        let (bytes, values) = (bsatn::to_vec(&unit).unwrap(), value_serialize(&unit));
        let mut start = 0;
        let mut kept = Vec::new();
        for (column, value) in columns
            .elements
            .iter()
            .zip(&values.as_product().unwrap().elements)
        {
            // Another first byte is another value of each type but an Option.
            let mut after = bytes.clone();
            after[start] ^= 1;
            start += bsatn::to_len(value).unwrap();
            let is_option = matches!(value, AlgebraicValue::Sum(_));
            if is_option || shows_the_same(&unit, &bsatn::from_slice(&after).unwrap()) {
                kept.push(column.name().unwrap().to_string());
            }
        }
        let expected: Vec<_> = KEEP_THE_CREATE.split_whitespace().collect();
        assert_eq!(kept, expected);
    }
}
