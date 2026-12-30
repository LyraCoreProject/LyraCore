#![expect(
    clippy::disallowed_fields,
    reason = "the world module owns the stored position: placement and movement updates"
)]

use crate::ladder;
use lyracore_protocol::codec::ClientMovement;
use lyracore_shared::constants::sheath_state;
use lyracore_shared::movement_flags;
use lyracore_shared::spell::taxonomy::A_FLAG;
use spacetimedb::{table, Identity, ReducerContext, Table};

use crate::character::{persist_entity, RUN_SPEED_BP_1X};
use crate::compact::special;
use crate::game_character;
use crate::{game_ground_area, game_pending_spell_impact};

mod character_entity;
mod near_point;
mod placement;
mod plausibility;
mod position;
pub(crate) mod power_pool;
mod simulation;

pub(crate) use character_entity::{build_player_entity, character_faction, restore_vitals};
pub(crate) use near_point::near_point;
pub(crate) use placement::{MoveClock, SLEEPING_FOLLOWER, SLEEPING_LEADER};
pub(crate) use plausibility::{
    score_and_log_movement, MovementDelta, AURA_FEATHER_FALL, AURA_HOVER,
};
pub(crate) use position::{
    distance_sq, leg_in_flight, moving_leg, position, position_on_leg, Position,
};
pub(crate) use simulation::backfill_simulation;

#[table(accessor = game_world_state_name)]
pub struct WorldStateName {
    #[primary_key]
    pub variable_id: i32,
}

#[table(
    accessor = game_world_state,
    index(accessor = by_partition, btree(columns = [map_id, instance_id])),
    index(accessor = by_instance, btree(columns = [instance_id]))
)]
pub struct WorldState {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub map_id: u32,
    pub instance_id: u64,
    pub variable_id: i32,
    pub value: i32,
}

pub(crate) fn set_relay_world_state(
    ctx: &ReducerContext,
    source_guid: u64,
    variable_id: i32,
    value: i32,
) -> Result<(), String> {
    let source = ctx
        .db
        .game_world_entity()
        .guid()
        .find(source_guid)
        .ok_or_else(|| format!("world-state source {source_guid} is unavailable"))?;
    if ctx
        .db
        .game_world_state_name()
        .variable_id()
        .find(variable_id)
        .is_none()
    {
        return Err(format!("world-state variable {variable_id} is not named"));
    }
    let states = ctx.db.game_world_state();
    if let Some(mut row) = states
        .by_partition()
        .filter((source.map_id, source.instance_id))
        .find(|row| row.variable_id == variable_id)
    {
        row.value = value;
        states.id().update(row);
    } else {
        states.insert(WorldState {
            id: 0,
            map_id: source.map_id,
            instance_id: source.instance_id,
            variable_id,
            value,
        });
    }
    Ok(())
}

pub(crate) fn clear_relay_world_states_for_instance(ctx: &ReducerContext, instance_id: u64) {
    let states = ctx.db.game_world_state();
    for row in states
        .by_instance()
        .filter(&instance_id)
        .collect::<Vec<_>>()
    {
        states.id().delete(row.id);
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct SheetDetails {
    pub strength_penalty: i32,
    pub agility_penalty: i32,
    pub stamina_penalty: i32,
    pub intellect_penalty: i32,
    pub spirit_penalty: i32,
    pub offhand_min: f32,
    pub offhand_max: f32,
}

/// Totals when percentage auras scale the base as well as the displayed flat bonuses.
/// Spirit is already stored as its effective value.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct ScaledStats {
    pub strength: u32,
    pub agility: u32,
    pub stamina: u32,
    pub intellect: u32,
}

/// The scheduled sweep visits one GUID slice in each active cell. Keep this
/// narrow index separate so that moving inside a cell leaves it untouched.
#[table(
    accessor = game_creature_tick_cell,
    name = "volatile_game_creature_tick_cell",
    index(accessor = by_slice_cell, btree(columns = [map_id, slice, cell]))
)]
#[derive(PartialEq, Debug)]
pub struct CreatureTickCell {
    #[primary_key]
    pub creature_guid: u64,
    pub map_id: u32,
    pub slice: u32,
    pub cell: i64,
}

crate::outside_table_catalog!(game_creature_tick_cell);

impl CreatureTickCell {
    fn of(unit: &WorldEntity) -> Option<Self> {
        (unit.instance_id == 0 && !unit.is_player()).then(|| Self {
            creature_guid: unit.guid,
            map_id: unit.map_id,
            slice: crate::creatures::TickSlice::index_for(unit.guid),
            cell: unit.cell,
        })
    }

    fn sync(ctx: &ReducerContext, old: Option<&WorldEntity>, unit: &WorldEntity) {
        let before = old.and_then(Self::of);
        let after = Self::of(unit);
        let backfill = old.is_some_and(|u| !u.simulation_indexed);
        if before == after && !backfill {
            return;
        }
        let cells = ctx.db.game_creature_tick_cell();
        match after {
            Some(row) if before.is_some() && !backfill => {
                cells.creature_guid().update(row);
            }
            Some(row) => {
                // A simulation backfill or a respawn can follow a direct SQL edit.
                cells.creature_guid().insert_or_update(row);
            }
            None => {
                cells.creature_guid().delete(unit.guid);
            }
        }
    }
}

#[test]
fn creature_tick_cell_follows_partition_and_stored_cell_but_not_pose() {
    let mut unit = WorldEntity::blank(7, 0, 0, [0.; 4]);
    unit.place(0., 0., 0., MoveClock::Unchanged).unexplored();
    let first = CreatureTickCell::of(&unit).unwrap();
    assert!(crate::creatures::TickSlice::of_tick(3).owns(first.creature_guid));
    assert_eq!(first.slice, crate::creatures::TickSlice::of_tick(3).index);
    unit.place(0., 0., 4., MoveClock::At(2)).unexplored();
    assert_eq!(first, CreatureTickCell::of(&unit).unwrap());
    unit.place(500., 0., 4., MoveClock::At(3)).unexplored();
    let moved = CreatureTickCell::of(&unit).unwrap();
    assert_ne!(first.cell, moved.cell);
    unit.instance_id = 1;
    assert!(CreatureTickCell::of(&unit).is_none());
    unit.instance_id = 0;
    unit.type_mask |= lyracore_shared::constants::type_mask::PLAYER_BIT;
    assert!(CreatureTickCell::of(&unit).is_none());
}

#[derive(Clone, PartialEq)]
#[table(
    accessor = game_world_entity,
    name = "volatile_game_world_entity",
    public,
    index(accessor = by_cell, btree(columns = [map_id, instance_id, cell])),
    index(accessor = by_entry, btree(columns = [entry])),
    index(accessor = by_owner_guid, btree(columns = [owner_guid])),
    index(accessor = by_regeneration_pending, btree(columns = [regeneration_pending])),
    index(accessor = by_combat_active, btree(columns = [combat_active])),
    index(accessor = by_visibility, btree(columns = [map_id, instance_id, visibility_milliyards])),
    index(accessor = by_simulation_indexed, btree(columns = [simulation_indexed]))
)]
pub struct WorldEntity {
    #[primary_key]
    pub guid: u64,
    pub owner_identity: Identity,
    pub account_id: u64,

    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub grid_x: i32,
    pub grid_y: i32,
    pub last_move_ms: u32,

    pub type_mask: u32,
    pub entry: u32,
    pub scale_x: f32,

    pub health: u32,
    pub max_health: u32,
    pub power: u32,
    pub max_power: u32,
    pub level: u32,
    pub faction_template: u32,
    pub unit_bytes_0: u32,
    pub display_id: u32,
    pub native_display_id: u32,
    pub unit_flags: u32,
    pub base_attack_time_ms: u32,
    pub dynamic_flags: u32,
    pub dead: bool,

    pub player_bytes: u32,
    pub player_bytes_2: u32,
    pub player_bytes_3: u32,
    pub player_flags: u32,
    pub xp: u32,
    pub next_level_xp: u32,

    pub target_guid: u64,

    #[default(0)]
    pub money: u32,

    #[default(0)]
    pub unit_bytes_1: u32,

    #[default(0)]
    pub strength: u32,
    #[default(0)]
    pub agility: u32,
    #[default(0)]
    pub stamina: u32,
    #[default(0)]
    pub intellect: u32,
    #[default(0)]
    pub spirit: u32,

    #[default(0)]
    pub npc_flags: u32,

    #[default(0)]
    pub armor: u32,

    #[default(0)]
    pub leg_ends_ms: u32,
    #[default(0u64)]
    // Migration defaults must encode u64 as eight bytes; an untyped zero encodes four.
    pub wp_target: u64,
    #[default(0u32)]
    pub movement_flags: u32,
    #[default(0u64)]
    pub combat_until_ms: u64,
    #[default(false)]
    pub pickpocketed: bool,
    #[default(0)]
    pub next_swing_spell: u32,
    #[default(0u64)]
    pub overpower_until_ms: u64,
    #[default(0u64)]
    pub revenge_until_ms: u64,
    /// Retired: nothing reads it. A unit's Form is its shapeshift Aura (docs/schema.md "Forms").
    #[default(0)]
    pub stance: u8,
    #[default(0u64)]
    pub owner_guid: u64,
    #[default(false)]
    pub skinned: bool,
    #[default(0u64)]
    pub mana_regen_paused_until_ms: u64,
    #[default(0i64)]
    pub death_expire_micros: i64,

    #[default(0u64)]
    pub instance_id: u64,
    #[default(10000)]
    pub run_speed_mult_bp: u32,

    #[default(false)]
    pub godmode: bool,
    #[default(false)]
    pub resting: bool,
    #[default(0i64)]
    pub cell: i64,
    #[default(0)]
    pub sheet_str_bonus: i32,
    #[default(0)]
    pub sheet_agi_bonus: i32,
    #[default(0)]
    pub sheet_sta_bonus: i32,
    #[default(0)]
    pub sheet_int_bonus: i32,
    #[default(0)]
    pub sheet_spi_bonus: i32,
    /// The `i32` base attack power as its bits; a published column cannot change type in place.
    #[default(0)]
    pub sheet_ap_base: u32,
    #[default(0)]
    pub sheet_ap_mods: i32,
    #[default(0)]
    pub sheet_dmg_min: u32,
    #[default(0)]
    pub sheet_dmg_max: u32,
    #[default(0)]
    pub sheet_crit_bp: u32,
    #[default(0)]
    pub unit_bytes_2: u32,
    #[default(0)]
    pub bank_bag_slots: u8,
    #[default(0)]
    pub mount_display_id: u32,
    #[default(0)]
    pub zone_id: u32,
    /// The `i32` ranged base attack power as its bits, like `sheet_ap_base`.
    #[default(0)]
    pub sheet_ranged_ap: u32,
    #[default(0)]
    pub sheet_ranged_dmg_min: u32,
    #[default(0)]
    pub sheet_ranged_dmg_max: u32,
    #[default(false)]
    pub regeneration_pending: bool,
    #[default(false)]
    pub combat_active: bool,
    #[default(false)]
    pub simulation_indexed: bool,
    #[default(0u32)]
    pub sheet_ap_modifiers: u32,
    #[default(0u32)]
    pub sheet_ranged_ap_modifiers: u32,
    #[default(0.0f32)]
    pub sheet_ranged_dmg_min_fraction: f32,
    #[default(0.0f32)]
    pub sheet_ranged_dmg_max_fraction: f32,
    #[default(0u32)]
    pub sheet_ranged_crit_bp: u32,
    /// The Reserve Pool's power type; `power_pool::NO_RESERVE_POOL` when the unit holds none.
    #[default(255u8)]
    pub reserve_power_type: u8,
    #[default(0u32)]
    pub reserve_power: u32,
    #[default(0u32)]
    pub reserve_max_power: u32,
    /// UNIT_FIELD_ATTACK_POWER_MULTIPLIER: the percent Auras' product minus 1.
    #[default(0.0f32)]
    pub sheet_ap_multiplier: f32,
    #[default(0.0f32)]
    pub sheet_ranged_ap_multiplier: f32,
    /// UNIT_FIELD_BASEATTACKTIME as viewers read it, haste applied.
    #[default(0u32)]
    pub swing_time_ms: u32,
    /// The off-hand twin; a creature's off hand swings with its main hand.
    #[default(0u32)]
    pub off_hand_swing_time_ms: u32,
    /// UNIT_NPC_EMOTESTATE: the emote a unit holds until another replaces it.
    #[default(0u32)]
    pub emote_state: u32,
    /// SpellSchool index 0..=6 of a creature's melee damage; 0 is Physical.
    #[default(0u8)]
    pub melee_school: u8,
    /// A creature's `constants::creature_traits` bits; 0 on a Character.
    #[default(0u32)]
    pub traits: u32,
    /// A Character's UNIT_FIELD_RANGEDATTACKTIME, ranged haste applied; only its owner reads it.
    #[default(0u32)]
    pub ranged_swing_time_ms: u32,
    /// Hunter defense shares the Revenge deadline. A parry opens a separate window.
    #[default(0u64)]
    pub defense_target: u64,
    #[default(0u64)]
    pub hunter_parry_target: u64,
    #[default(0u64)]
    pub hunter_parry_until_ms: u64,
    /// Indexed visibility override. Zero uses ordinary cell grants.
    #[default(0u32)]
    pub visibility_milliyards: u32,
    #[default(false)]
    pub gm_chat: bool,
    #[default(false)]
    pub gm_invisible: bool,
    #[default(0u32)]
    pub aura_state: u32,
    #[default(false)]
    pub no_kill_reward: bool,
    #[default(0u64)]
    pub undetectable_until_ms: u64,
    // Heartbeat and pending proc windows keep running between interested auras.
    #[default(0i64)]
    pub world_entry_micros: i64,
    /// The fatal hit deferred while a priest is in Spirit of Redemption.
    #[default(None::<u64>)]
    pub redemption_killer: Option<u64>,
    /// Character energy while neither the shown nor reserved pool is energy.
    #[default(0u32)]
    pub hidden_energy: u32,
    #[default(0u32)]
    pub sheet_track_resources: u32,
    #[default(0.0f32)]
    pub sheet_block_pct: f32,
    #[default(0.0f32)]
    pub sheet_dodge_pct: f32,
    #[default(0.0f32)]
    pub sheet_parry_pct: f32,
    // Keep the published whole damage columns readable by older consumers.
    #[default(0.0f32)]
    pub sheet_dmg_min_fraction: f32,
    #[default(0.0f32)]
    pub sheet_dmg_max_fraction: f32,
    #[default(0u32)]
    pub sheet_track_creatures: u32,
    #[default(0u32)]
    pub charm_pet_number: u32,
    #[default(0u32)]
    pub charm_name_timestamp: u32,
    #[default(None::<ScaledStats>)]
    pub sheet_scaled_stats: Option<ScaledStats>,
    // StatSystem.cpp:531-587 writes percentages without rounding to basis points.
    #[default(0.0f32)]
    pub sheet_crit_pct: f32,
    #[default(0.0f32)]
    pub sheet_ranged_crit_pct: f32,
    #[default(0u32)]
    pub mana_regen_channel: u32,
    #[default(None::<SheetDetails>)]
    pub sheet_details: Option<SheetDetails>,
    // Unit starts with 1–2. Removing a weapon zeros those base values
    // until another weapon supplies damage or a new Unit is constructed.
    #[default(false)]
    pub main_hand_base_cleared: bool,
    // MovementInfo.stime uses server receipt time. last_move_ms is the client's clock.
    #[default(0u64)]
    pub movement_received_micros: u64,
}

impl WorldEntity {
    pub(crate) fn chat_tag(&self) -> u8 {
        if self.gm_chat {
            4
        } else {
            lyracore_shared::chat::chat_tag_for(self.player_flags)
        }
    }

    pub(crate) fn melee_school_mask(&self) -> u8 {
        1 << self.melee_school.min(6)
    }

    pub(crate) fn has_trait(&self, bit: u32) -> bool {
        self.traits & bit != 0
    }

    /// A unit at `pose` with every other column at its neutral value; builders override the rest.
    pub(crate) fn blank(guid: u64, map_id: u32, instance_id: u64, pose: [f32; 4]) -> Self {
        let [x, y, z, orientation] = pose;
        let mut entity = Self {
            guid,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            account_id: 0,
            map_id,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation,
            grid_x: 0,
            grid_y: 0,
            cell: 0,
            last_move_ms: 0,
            type_mask: 0,
            entry: 0,
            scale_x: 1.0,
            health: 0,
            max_health: 0,
            power: 0,
            max_power: 0,
            level: 0,
            faction_template: 0,
            unit_bytes_0: 0,
            display_id: 0,
            native_display_id: 0,
            unit_flags: 0,
            base_attack_time_ms: crate::combat::DEFAULT_ATTACK_TIME_MS,
            dynamic_flags: 0,
            dead: false,
            player_bytes: 0,
            player_bytes_2: 0,
            player_bytes_3: 0,
            player_flags: 0,
            xp: 0,
            next_level_xp: 0,
            target_guid: 0,
            money: 0,
            unit_bytes_1: 0,
            unit_bytes_2: 0,
            strength: 0,
            agility: 0,
            stamina: 0,
            intellect: 0,
            spirit: 0,
            npc_flags: 0,
            armor: 0,
            leg_ends_ms: 0,
            wp_target: 0,
            movement_flags: 0,
            combat_until_ms: 0,
            pickpocketed: false,
            next_swing_spell: 0,
            overpower_until_ms: 0,
            revenge_until_ms: 0,
            defense_target: 0,
            hunter_parry_target: 0,
            hunter_parry_until_ms: 0,
            gm_chat: false,
            gm_invisible: false,
            aura_state: 0,
            no_kill_reward: false,
            undetectable_until_ms: 0,
            world_entry_micros: 0,
            redemption_killer: None,
            hidden_energy: 0,
            sheet_track_creatures: 0,
            charm_pet_number: 0,
            charm_name_timestamp: 0,
            sheet_scaled_stats: None,
            sheet_crit_pct: 0.0,
            sheet_ranged_crit_pct: 0.0,
            mana_regen_channel: 0,
            sheet_details: None,
            main_hand_base_cleared: false,
            movement_received_micros: 0,
            sheet_track_resources: 0,
            sheet_block_pct: 0.0,
            sheet_dodge_pct: 0.0,
            sheet_parry_pct: 0.0,
            stance: 0,
            owner_guid: 0,
            skinned: false,
            mana_regen_paused_until_ms: 0,
            death_expire_micros: 0,
            instance_id,
            run_speed_mult_bp: RUN_SPEED_BP_1X,
            godmode: false,
            resting: false,
            sheet_str_bonus: 0,
            sheet_agi_bonus: 0,
            sheet_sta_bonus: 0,
            sheet_int_bonus: 0,
            sheet_spi_bonus: 0,
            sheet_ap_base: 0,
            sheet_ap_mods: 0,
            sheet_ap_modifiers: 0,
            sheet_ranged_ap_modifiers: 0,
            sheet_ranged_dmg_min_fraction: 0.0,
            sheet_ranged_dmg_max_fraction: 0.0,
            sheet_ranged_crit_bp: 0,
            sheet_ap_multiplier: 0.0,
            sheet_ranged_ap_multiplier: 0.0,
            swing_time_ms: 0,
            off_hand_swing_time_ms: 0,
            ranged_swing_time_ms: 0,
            emote_state: 0,
            melee_school: 0,
            traits: 0,
            visibility_milliyards: 0,
            reserve_power_type: power_pool::NO_RESERVE_POOL,
            reserve_power: 0,
            reserve_max_power: 0,
            sheet_dmg_min: 0,
            sheet_dmg_max: 0,
            sheet_dmg_min_fraction: 0.0,
            sheet_dmg_max_fraction: 0.0,
            sheet_crit_bp: 0,
            bank_bag_slots: 0,
            mount_display_id: 0,
            zone_id: 0,
            sheet_ranged_ap: 0,
            sheet_ranged_dmg_min: 0,
            sheet_ranged_dmg_max: 0,
            regeneration_pending: false,
            combat_active: false,
            simulation_indexed: false,
        };
        entity.place(x, y, z, MoveClock::Unchanged).unexplored();
        entity
    }

    pub(crate) fn is_player(&self) -> bool {
        self.type_mask & lyracore_shared::constants::type_mask::PLAYER_BIT != 0
    }

    /// vmangos `Unit::IsStandingUp`: the unit stands, or lies dead.
    pub(crate) fn is_standing_up(&self) -> bool {
        let state = self.unit_bytes_1 & STAND_STATE_MASK;
        state == STAND_STATE_STAND || state == STAND_STATE_DEAD
    }

    /// vmangos `GetSpellCritChance`: a creature crits with spells only when a player owns it.
    pub(crate) fn crits_with_spells(&self) -> bool {
        self.is_player() || self.has_character_owner()
    }

    pub(crate) fn has_character_owner(&self) -> bool {
        self.owner_guid != 0 && lyracore_shared::guid::high(self.owner_guid) == 0
    }

    pub(crate) fn race(&self) -> u8 {
        (self.unit_bytes_0 & 0xFF) as u8
    }

    pub(crate) fn class(&self) -> u8 {
        ((self.unit_bytes_0 >> 8) & 0xFF) as u8
    }

    /// The shapeshift form, byte 2 of `unit_bytes_1`.
    pub(crate) fn form(&self) -> u32 {
        self.unit_bytes_1 >> 16 & 0xff
    }

    /// The pool `power` holds (`lyracore_shared::packing::power_type`) — byte 3 of `unit_bytes_0`.
    pub(crate) fn power_type(&self) -> u8 {
        ((self.unit_bytes_0 >> 24) & 0xFF) as u8
    }
}

#[table(accessor = game_movement_violation, name = "volatile_game_movement_violation")]
pub struct MovementViolation {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub guid: u64,
    pub kind: u8,
    pub magnitude: f32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub created_at: spacetimedb::Timestamp,
}

#[table(accessor = game_teleport_event, name = "volatile_game_teleport_event", public)]
pub struct TeleportEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub recipient_identity: Identity,
    pub mover_guid: u64,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    #[default(0u64)]
    pub created_micros: u64,
    // Entity presence can lag Transfer; the Relay must use this authoritative cross-map flag.
    #[default(false)]
    pub cross_map: bool,
}

/// vmangos `HandleZoneUpdateOpcode`: settles the Character in the zone at its position. Movement
/// also resolves the zone when a Character changes floors inside a cell.
pub(crate) fn refresh_zone(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    let mut entity = crate::helpers::live_entity(ctx, character_guid)?;
    // A taxi flight tracks its own zones, and keeps a tavern's rest until it lands.
    if entity.is_flying() {
        return Ok(());
    }
    let at = position(ctx, &entity);
    if let Some(area) = crate::terrain::area_at_height(ctx, entity.map_id, at.x, at.y, at.z) {
        entity.zone_id = crate::terrain::zone_of(&area);
        crate::rest::check_rest_state(ctx, &mut entity, Some(&area));
        entity.update(ctx);
    }
    Ok(())
}

/// Moves a Character to `pose` and casts Honorless Target on one that lands alive in a PvP-enforced
/// area. A ghost bound for its corpse's map revives before the raid gate runs; any other
/// `teleport_gate` refusal leaves everything unchanged.
///
/// Use this for what vmangos moves with `TeleportTo`, including every map change. Use `leap` for
/// what it moves with `NearTeleportTo` on the same map, which casts no Honorless Target.
pub(crate) fn teleport(
    ctx: &ReducerContext,
    player_guid: u64,
    map_id: u32,
    instance_id: u64,
    pose: [f32; 4],
) -> Result<(), crate::actor::ActionRefusal> {
    let instance_id = crate::raid_lockout::own_run(ctx, player_guid, map_id, instance_id)?;
    // Another Shard's run may share this id, so only an arrival on this Shard takes a lockout.
    let local_save = instance_id != 0
        && crate::raid_lockout::save_of(ctx, map_id, instance_id).is_some()
        && crate::native::directory::transfer_destination(ctx, player_guid, map_id, instance_id)
            .is_none();
    battleground_gate(ctx, player_guid, map_id, instance_id)?;
    relocate(
        ctx,
        player_guid,
        map_id,
        instance_id,
        pose,
        None,
        Relocation::Teleport,
    )?;
    crate::pvp::landed(ctx, player_guid);
    // vmangos `DungeonMap::Add` binds an arrival after `CanEnter`, so a refused entry binds nothing.
    if local_save {
        crate::raid_lockout::lock_on_entry(ctx, player_guid, map_id, instance_id);
    }
    Ok(())
}

/// A remote match host authorized this World Port. It checks the invitation
/// again at import, where the queue and match rows live.
pub(crate) fn transfer_to_battleground(
    ctx: &ReducerContext,
    guid: u64,
    map: u32,
    instance: u64,
    pose: [f32; 4],
) -> Result<(), crate::actor::ActionRefusal> {
    if instance == 0
        || lyracore_shared::battleground::kind_of_map(map).is_none()
        || crate::native::directory::transfer_target(ctx, map) != Some(ctx.sender())
    {
        return Err(crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::Prerequisite,
            "only the remote battleground map owner may admit a Character",
        ));
    }
    relocate(ctx, guid, map, instance, pose, None, Relocation::Teleport)?;
    crate::pvp::landed(ctx, guid);
    Ok(())
}

/// A `teleport` that casts no Honorless Target, for a spell leap: vmangos `NearTeleportTo`.
pub(crate) fn leap(
    ctx: &ReducerContext,
    player_guid: u64,
    map_id: u32,
    instance_id: u64,
    pose: [f32; 4],
) -> Result<(), crate::actor::ActionRefusal> {
    battleground_gate(ctx, player_guid, map_id, instance_id)?;
    relocate(
        ctx,
        player_guid,
        map_id,
        instance_id,
        pose,
        None,
        Relocation::Leap,
    )
}

/// An Operator's teleport: it may stand on a battleground map without a place in a battleground.
#[cfg_attr(not(feature = "debug_reducers"), allow(dead_code))]
pub(crate) fn teleport_as_operator(
    ctx: &ReducerContext,
    player_guid: u64,
    map_id: u32,
    pose: [f32; 4],
) -> Result<(), crate::actor::ActionRefusal> {
    relocate(
        ctx,
        player_guid,
        map_id,
        0,
        pose,
        None,
        Relocation::Teleport,
    )?;
    crate::pvp::landed(ctx, player_guid);
    Ok(())
}

/// Carries a Passenger to `map_id` with its Transport; `pose` is its world pose there.
pub(crate) fn teleport_aboard(
    ctx: &ReducerContext,
    map_id: u32,
    pose: [f32; 4],
    aboard: crate::transport::Aboard,
) -> Result<(), crate::actor::ActionRefusal> {
    let guid = aboard.passenger.character_guid;
    relocate(ctx, guid, map_id, 0, pose, Some(aboard), Relocation::Leap)?;
    crate::pvp::landed(ctx, guid);
    Ok(())
}

/// The Gate `teleport` applies; call it first only to refuse before writes of your own.
pub(crate) fn teleport_gate(
    ctx: &ReducerContext,
    player_guid: u64,
    map_id: u32,
    instance_id: u64,
) -> Result<Option<Identity>, crate::actor::ActionRefusal> {
    let destination = travel_gate(ctx, player_guid, map_id, instance_id)?;
    raid_gate(ctx, player_guid, map_id)?;
    battleground_gate(ctx, player_guid, map_id, instance_id)?;
    Ok(destination)
}

fn battleground_gate(
    ctx: &ReducerContext,
    player_guid: u64,
    map_id: u32,
    instance_id: u64,
) -> Result<(), crate::actor::ActionRefusal> {
    if crate::battleground::entry_refused(ctx, player_guid, map_id, instance_id) {
        return Err(crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::Prerequisite,
            "a place in the battleground is required to enter this map",
        ));
    }
    Ok(())
}

fn travel_gate(
    ctx: &ReducerContext,
    player_guid: u64,
    map_id: u32,
    instance_id: u64,
) -> Result<Option<Identity>, crate::actor::ActionRefusal> {
    use crate::actor::{ActionRefusal, ActionRefusalKind};

    let destination =
        crate::native::directory::transfer_destination(ctx, player_guid, map_id, instance_id);
    let allowed = destination.map_or_else(
        || crate::native::directory::owns_map(ctx, map_id),
        |world| {
            crate::peer::is_peer(ctx, world) && crate::native::has_world_session(ctx, player_guid)
        },
    );
    if !allowed {
        return Err(ActionRefusal::new(
            ActionRefusalKind::OtherPartition,
            "destination requires a World Session Transfer or a locally owned map",
        ));
    }
    if destination.is_some() {
        too_large_gate(ctx, player_guid)?;
    }
    if crate::taxi::is_in_flight(ctx, player_guid) {
        return Err(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            "Character is in flight",
        ));
    }
    let entity = ctx
        .db
        .game_world_entity()
        .guid()
        .find(player_guid)
        .ok_or_else(|| {
            ActionRefusal::new(ActionRefusalKind::MissingActor, "Character is not in world")
        })?;
    if (destination.is_some() && crate::native::realm_result_pending(ctx, player_guid))
        || (entity.map_id != map_id && crate::native::payment_pending(ctx, player_guid))
    {
        return Err(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            "Character transaction is settling",
        ));
    }
    Ok(destination)
}

const TOO_LARGE_TO_MOVE: &str = "Character is too large to move to that Shard";

/// Refuses a Character too large to Transfer to another Shard, and tells it why once per
/// measurement.
pub(crate) fn too_large_gate(
    ctx: &ReducerContext,
    player_guid: u64,
) -> Result<(), crate::actor::ActionRefusal> {
    let measurement = crate::native::measure_transfer(ctx, player_guid);
    let Err(too_large) = measurement.verdict else {
        return Ok(());
    };
    if measurement.fresh {
        spacetimedb::log::warn!(
            "Character {player_guid} stays on this Shard, its Transfer refused: {too_large}"
        );
        crate::native::teleport::too_large_to_travel(ctx, player_guid);
    }
    Err(crate::actor::ActionRefusal::new(
        crate::actor::ActionRefusalKind::CannotAct,
        format!("{TOO_LARGE_TO_MOVE}: {too_large}"),
    ))
}

/// Whether `refusal` is the one `too_large_gate` gives.
pub(crate) fn is_too_large(refusal: &crate::actor::ActionRefusal) -> bool {
    refusal.detail.starts_with(TOO_LARGE_TO_MOVE)
}

fn raid_gate(
    ctx: &ReducerContext,
    player_guid: u64,
    map_id: u32,
) -> Result<(), crate::actor::ActionRefusal> {
    if crate::instance::raid_entry_refused(ctx, player_guid, map_id) {
        crate::native::instance::raid_group_required(ctx, player_guid);
        return Err(crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::Prerequisite,
            "a Raid is required to enter this map",
        ));
    }
    Ok(())
}

/// Ends the unit's spirit form, channel, cast, Ground Areas, travelling spells and single-target
/// Auras as it leaves its partition or the world, as vmangos `Unit::CleanupsBeforeDelete` and
/// `Unit::RemoveFromWorld` do.
pub(crate) fn end_spells_before_leaving(ctx: &ReducerContext, unit_guid: u64, world_port: bool) {
    crate::combat::death::finish_redemption(ctx, unit_guid);
    crate::spell::break_channel(ctx, unit_guid);
    let areas: Vec<crate::GroundArea> = ctx
        .db
        .game_ground_area()
        .by_caster()
        .filter(&unit_guid)
        .collect();
    for area in &areas {
        crate::spell::ground_area::end(ctx, area);
    }
    ctx.db
        .game_pending_spell_impact()
        .by_caster()
        .delete(unit_guid);
    crate::spell::release_generic_launch(ctx, unit_guid);
    crate::spell::shed_auras(
        ctx,
        crate::spell::source_behavior::single_target_auras_across(ctx, unit_guid),
    );
    crate::spell::break_auras_on_leaving(ctx, unit_guid, world_port);
    crate::spell::charm::left_world(ctx, unit_guid);
}

enum Relocation {
    Teleport,
    Leap,
    Chair(u32),
}

fn relocate(
    ctx: &ReducerContext,
    player_guid: u64,
    map_id: u32,
    instance_id: u64,
    [x, y, z, o]: [f32; 4],
    aboard: Option<crate::transport::Aboard>,
    mode: Relocation,
) -> Result<(), crate::actor::ActionRefusal> {
    let _reads = crate::pass::hold_reads();
    let _recipients = crate::native::hold_recipients();
    let keep_combat = !matches!(mode, Relocation::Teleport);
    let destination = travel_gate(ctx, player_guid, map_id, instance_id)?;
    crate::corpse::revive_ghost_bound_for_corpse_map(ctx, player_guid, map_id);
    raid_gate(ctx, player_guid, map_id)?;
    if destination.is_none() && instance_id != 0 {
        crate::instance::load_run(ctx, map_id, instance_id).map_err(|error| {
            crate::actor::ActionRefusal::new(crate::actor::ActionRefusalKind::CannotAct, error)
        })?;
    }
    let entities = ctx.db.game_world_entity();
    let departing = entities
        .guid()
        .find(player_guid)
        .expect("teleport Gate requires a live entity");
    crate::native::loot::close_window(ctx, player_guid);
    let cross_map = departing.map_id != map_id || destination.is_some();
    if cross_map || departing.instance_id != instance_id {
        end_spells_before_leaving(ctx, player_guid, true);
        crate::battleground::teleporting(ctx, player_guid, map_id, instance_id);
    } else if keep_combat {
        crate::spell::break_channel(ctx, player_guid);
    }
    if !cross_map && !keep_combat {
        // Player::TeleportTo without TELE_TO_NOT_LEAVE_COMBAT stops attacks
        // before the near teleport packet, leaving creature threat lists intact.
        crate::combat::engage::stop_combat(ctx, player_guid);
    }
    // Ending a cast or leaving a battleground can rewrite the entity row.
    let e = entities
        .guid()
        .find(player_guid)
        .expect("teleport Gate requires a live entity");
    let sessionless = crate::helpers::character_by_guid(ctx, player_guid)
        .is_some_and(|character| !character.online);
    let changes_partition = e.map_id != map_id || e.instance_id != instance_id;
    if changes_partition {
        clear_safe_position(ctx, player_guid);
        crate::duel::flee_by_teleport(ctx, player_guid);
        crate::trade::cancel_trade_for(ctx, player_guid);
        crate::summoning_ritual::character_left(ctx, player_guid);
    }
    clear_fall(ctx, player_guid);
    let departure = crate::native::teleport::begin(ctx, player_guid, cross_map);
    let was_aboard = crate::transport::passenger(ctx, player_guid).is_some();
    crate::transport::leave(ctx, player_guid);

    let destination_area = crate::terrain::area_at_height(ctx, map_id, x, y, z);

    // Player::TeleportTo temporarily unsummons the current pet on every far port.
    let port_pet = cross_map || changes_partition;
    if port_pet {
        crate::creatures::despawn_pets_on_departure(ctx, player_guid);
    }
    if cross_map {
        persist_entity(ctx, &e, false);
        crate::combat::disengage(ctx, player_guid);
        // native::teleport::changed sends the combat cancellation with TRANSFER_PENDING.
        crate::spell::break_stealth(ctx, player_guid);
    }
    if cross_map && !sessionless {
        crate::pvp::pause_countdown(ctx, player_guid);
        crate::WorldEntity::delete(ctx, player_guid);
    } else {
        let Some(mut e) = entities.guid().find(player_guid) else {
            return Ok(());
        };
        if changes_partition {
            crate::creatures::mini_pet::remove(ctx, player_guid);
        }
        e.map_id = map_id;
        e.place(x, y, z, MoveClock::Unchanged).unexplored();
        e.orientation = o;
        e.movement_flags = 0;
        // GameObject::Use queues NearTeleportTo before SetStandState. The state
        // reaches the client before the queued move and its exploration award.
        if let Relocation::Chair(height) = mode {
            const SIT_LOW_CHAIR: u32 = 4;
            let height = if height <= 2 { height } else { 0 };
            e.unit_bytes_1 = (e.unit_bytes_1 & !STAND_STATE_MASK) | (SIT_LOW_CHAIR + height);
        }
        e.instance_id = instance_id;
        if changes_partition {
            crate::instance::record_visit(ctx, &e);
        } else {
            crate::trade::check_trade_distance(ctx, &e);
        }
        if let Some(area) = &destination_area {
            e.zone_id = crate::terrain::zone_of(area);
            // vmangos runs the exploration check on near teleport, even within one grid cell.
            if !cross_map && !matches!(mode, Relocation::Chair(_)) && !e.dead && !e.is_flying() {
                crate::exploration::check_area_exploration(ctx, &mut e, area);
            }
        }
        if let Some(aboard) = &aboard {
            crate::transport::reboard(ctx, aboard.passenger.clone());
        } else if was_aboard {
            // The server placed it; `transport::ground_before` must not read this as ground.
            e.last_move_ms = 0;
            e.movement_received_micros = 0;
        }
        e.update(ctx);
    }

    if port_pet && (!cross_map || sessionless) {
        crate::creatures::restore_hunter_pet(ctx, player_guid);
        crate::creatures::current_summon::restore(ctx, player_guid);
    }
    crate::mount::check_area_auras(ctx, player_guid, map_id, [x, y, z], cross_map);

    if cross_map && !sessionless {
        // The departure has just saved the unit, which is gone. It arrives with nothing else changed.
        let chars = ctx.db.game_character();
        if let Some(mut c) = chars.guid().find(player_guid) {
            c.map_id = map_id;
            c.x = x;
            c.y = y;
            c.z = z;
            c.orientation = o;
            c.pending_instance_id = instance_id;
            if let Some(area) = &destination_area {
                c.zone_id = crate::terrain::zone_of(area);
            }
            chars.guid().update(c);
        }
    } else if let Some(arrived) = entities.guid().find(player_guid) {
        crate::character::checkpoint_entity(ctx, &arrived);
    }

    crate::creatures::leg::halt_at(ctx, player_guid, map_id, instance_id, (x, y, z));

    crate::hooks::fire_on_character_relocated(
        ctx,
        &crate::hooks::CharacterRelocatedPayload {
            character_guid: player_guid,
        },
    );

    let event = ctx.db.game_teleport_event().insert(TeleportEvent {
        id: 0,
        recipient_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        mover_guid: player_guid,
        map_id,
        x,
        y,
        z,
        orientation: o,
        created_micros: crate::time::now(ctx).to_micros_since_unix_epoch() as u64,
        cross_map,
    });
    crate::native::teleport::changed(ctx, &event, departure, aboard.as_ref());
    if let (Relocation::Chair(_), Some(area)) = (mode, destination_area) {
        if let Some(mut seated) = entities.guid().find(player_guid) {
            if !seated.dead && !seated.is_flying() {
                crate::exploration::check_area_exploration(ctx, &mut seated, &area);
                seated.update(ctx);
            }
        }
    }
    if cross_map && !sessionless {
        if let Some(aboard) = aboard {
            crate::transport::reboard(ctx, aboard.passenger);
        }
        crate::transport::save(ctx, player_guid, !e.dead);
    }

    if changes_partition {
        crate::instance::reconcile_instance_removal(ctx, player_guid);
    }
    Ok(())
}

pub(crate) const PERSIST_MAX_DRIFT_YD: f32 = 4.0;

pub(crate) fn snapshot_needs_persist(
    opcode: u16,
    grid_changed: bool,
    flags_changed: bool,
    state_changed: bool,
    drift_sq: f32,
) -> bool {
    opcode as u32 != lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT
        || grid_changed
        || flags_changed
        || state_changed
        || drift_sq > PERSIST_MAX_DRIFT_YD * PERSIST_MAX_DRIFT_YD
}

pub(crate) fn movement_is_accepted(
    last_move_ms: u32,
    move_time_ms: u32,
    x: f32,
    y: f32,
    z: f32,
    o: f32,
) -> bool {
    (move_time_ms == 0
        || last_move_ms == 0
        || (move_time_ms.wrapping_sub(last_move_ms) as i32) >= 0)
        && movement_flags::valid_position(x, y, z, o)
}

pub(crate) fn valid_movement(last_move_ms: u32, movement: &ClientMovement) -> bool {
    let info = movement.info();
    let (x, y, z) = (info.position.x, info.position.y, info.position.z);
    let (o, move_time_ms) = (info.orientation, info.timestamp);
    movement_is_accepted(last_move_ms, move_time_ms, x, y, z, o)
        && movement.transport().is_none_or(|transport| {
            let offset = &transport.position;
            offset.x.abs() <= 250.0
                && offset.y.abs() <= 250.0
                && offset.z.abs() <= 100.0
                && movement_flags::valid_position(
                    x + offset.x,
                    y + offset.y,
                    z + offset.z,
                    o + transport.orientation,
                )
        })
}

/// What the motion Relay sends observers; None when the Native Host already relayed it.
pub(crate) struct RelayedMotion<'a> {
    /// The MovementInfo, unchanged.
    pub body: &'a [u8],
    /// The Character whose client sent it: the mover, or the mover's possessor.
    pub sender_guid: u64,
}

pub(crate) fn apply_movement_update(
    ctx: &ReducerContext,
    mover: WorldEntity,
    opcode: u16,
    movement: &ClientMovement,
    relay_body: Option<RelayedMotion<'_>>,
) -> Result<(), String> {
    crate::compact::ready(ctx);
    crate::vmap::with_query_cache(|| {
        crate::nav::with_cell_cache(|| {
            apply_movement(ctx, mover, opcode, movement, relay_body, false)
        })
    })
}

/// A matched spline receipt ends server movement. Its final pose must be persisted
/// even when it arrives as a short heartbeat in the same tick as the launch.
pub(crate) fn complete_spline(
    ctx: &ReducerContext,
    mover: WorldEntity,
    opcode: u16,
    movement: &ClientMovement,
    relay: RelayedMotion<'_>,
) -> Result<(), String> {
    crate::vmap::with_query_cache(|| {
        crate::nav::with_cell_cache(|| {
            apply_movement(ctx, mover, opcode, movement, Some(relay), true)
        })
    })
}

fn ignores_report(
    ctx: &ReducerContext,
    mover: &WorldEntity,
    opcode: u16,
    movement: &ClientMovement,
    spline_done: bool,
    blocked: bool,
) -> bool {
    if mover.instance_id != 0 && crate::battleground::match_ended(ctx, mover.guid) {
        return true;
    }
    if !spline_done && crate::taxi::is_in_flight(ctx, mover.guid) {
        return true;
    }
    if mover.dead && mover.player_flags & lyracore_shared::constants::player_flags::GHOST == 0 {
        return true;
    }
    // vmangos drops a packet for a mover the server moves.
    if !spline_done
        && special::ask(ctx, mover.guid, special::AURA, || {
            crate::spell::charm::moves_on_its_own(ctx, mover)
        })
    {
        return true;
    }

    // Rooted landings still need fall damage; stop receipts and turning remain accepted.
    if movement.carries(movement_flags::STEERING)
        && opcode as u32 != lyracore_shared::opcodes::movement::MSG_MOVE_FALL_LAND
        && blocked
    {
        return true;
    }

    !spline_done && !valid_movement(mover.last_move_ms, movement)
}

fn apply_movement(
    ctx: &ReducerContext,
    mut mover: WorldEntity,
    opcode: u16,
    movement: &ClientMovement,
    relay_body: Option<RelayedMotion<'_>>,
    spline_done: bool,
) -> Result<(), String> {
    let info = movement.info();
    let (x, y, z) = (info.position.x, info.position.y, info.position.z);
    let (o, move_time_ms) = (info.orientation, info.timestamp);
    let _reads = crate::pass::hold_reads();
    let before = !ladder::cut(ladder::BEFORE);
    let after = !ladder::cut(ladder::AFTER);
    let blocked = before
        && special::ask(ctx, mover.guid, special::AURA, || {
            crate::spell::is_movement_blocked(ctx, mover.guid)
        });
    if before && ignores_report(ctx, &mover, opcode, movement, spline_done, blocked) {
        return Ok(());
    }

    let (old_x, old_y, old_z) = (mover.x, mover.y, mover.z);
    let old_move_ms = mover.last_move_ms;
    let (old_flags, old_resting, old_health) = (mover.movement_flags, mover.resting, mover.health);
    let old_pvp_state = (mover.unit_flags, mover.player_flags);

    // A zero client time keeps the stored clock, so only a new entity or a Passenger the server
    // moved has a zero clock.
    let clock = if move_time_ms == 0 {
        MoveClock::Unchanged
    } else {
        MoveClock::At(move_time_ms)
    };
    let reported = [x, y, z, o];
    let board = || {
        crate::transport::passenger_moved(
            ctx,
            &mover,
            crate::transport::ground_before(old_flags, old_move_ms, [old_x, old_y, old_z]),
            movement.transport(),
            reported,
        )
    };
    let carried = if !before {
        None
    } else if movement.transport().is_some() {
        board()
    } else {
        special::ask(ctx, mover.guid, special::PASSENGER, board)
    };
    // Never relay a rejected boarding as movement on a different or absent lift.
    if carried.is_none()
        && movement.transport().is_some_and(|t| {
            lyracore_shared::guid::high(t.guid.guid()) == lyracore_shared::guid::ELEVATOR
        })
    {
        return Ok(());
    }
    let [x, y, z, o] = carried.unwrap_or(reported);
    let crossing = mover.place(x, y, z, clock);
    mover.movement_received_micros = crate::time::now_micros(ctx);
    let turned = mover.orientation != o;
    mover.orientation = o;
    mover.movement_flags = movement_flags::corrected(movement.flags());
    if before {
        crate::native::movement_orders::remember(
            ctx,
            relay_body
                .as_ref()
                .map_or(mover.guid, |relay| relay.sender_guid),
            mover.guid,
            old_flags,
            movement,
        );
    }
    let rose = before && mover.rise_on_move(mover.movement_flags);
    let mover_guid = mover.guid;
    let map_id = mover.map_id;
    let fall_dmg = if before {
        update_fall(ctx, &mover, old_flags, opcode.into(), movement)
    } else {
        0
    };
    let relocated = (x, y, z) != (old_x, old_y, old_z);
    let unexplored = (mover.level, mover.xp, mover.zone_id);
    let sampled_area = if ladder::cut(ladder::AREA) {
        ladder::area_of(&mut mover);
        None
    } else {
        crossing.explore(ctx, &mut mover, relocated)
    };
    if ladder::cut(ladder::REST) {
        ladder::rest_of(&mut mover);
    } else if mover.is_player() && (move_time_ms / 1000 != old_move_ms / 1000) {
        let area = sampled_area.or_else(|| {
            crate::terrain::area_at_height(ctx, mover.map_id, mover.x, mover.y, mover.z)
        });
        if mover.dead {
            crate::pvp::update_area(ctx, &mut mover, area.as_deref());
        } else {
            crate::rest::check_rest_state(ctx, &mut mover, area.as_deref());
        }
    }
    ladder::note_mover(&mover);
    let check_environment = relocated
        || old_flags != mover.movement_flags
        || move_time_ms / 1000 != old_move_ms / 1000
        || old_move_ms == 0;
    let drift_sq = (x - old_x).powi(2) + (y - old_y).powi(2) + (z - old_z).powi(2);
    let delta = MovementDelta {
        opcode,
        old_x,
        old_y,
        old_z,
        x,
        y,
        z,
        old_move_ms,
        move_time_ms,
        old_flags,
        flags: mover.movement_flags,
        fall_time_ms: movement.fall_time_ms(),
    };
    let moved = delta.moved();
    // vmangos HandleInterruptsOnMovement drops a held emote.
    let ends_emote = moved && mover.emote_state != 0;
    if ends_emote {
        mover.emote_state = 0;
    }

    let in_void = mover.is_player() && z < -500.0 && !crate::auth::is_game_master(ctx, mover_guid);
    // The heartbeat write threshold can exceed a trap's entire trigger radius.
    let trap_nearby = !ladder::cut(ladder::TRAPS)
        && relocated && mover.is_player() && !mover.dead && crate::gameobject::approach(ctx, &mover);
    // Even a short heartbeat can move a combatant across melee reach.
    // Chase and swing checks read the stored pose on the next tick.
    let mover = if spline_done
        || (relocated && mover.in_combat())
        || trap_nearby
        || snapshot_needs_persist(
            opcode,
            crossing.changed() || unexplored != (mover.level, mover.xp, mover.zone_id),
            mover.movement_flags != old_flags,
            in_void
                || rose
                || ends_emote
                || mover.resting != old_resting
                || mover.health != old_health
                || (mover.unit_flags, mover.player_flags) != old_pvp_state,
            drift_sq,
        ) {
        if ladder::cut(ladder::UNIT) {
            mover
        } else if ladder::cut(ladder::HOOKS) {
            ladder::bare_update(ctx, mover)
        } else {
            mover.update(ctx)
        }
    } else {
        mover
    };
    // Water interrupts can dismount or change form. Publish the movement snapshot first
    // so it cannot overwrite the new display and speed projected by aura removal.
    if after && check_environment {
        crate::breath::update_environment(ctx, &mover);
    }
    // Releasing corpse loot clears UNIT_FLAG_LOOTING on the stored entity.
    if after && mover.is_player() && mover.movement_flags & movement_flags::MASK_MOVING != 0 {
        special::ask(ctx, mover_guid, special::LOOT, || {
            crate::native::loot::close_on_move(ctx, mover_guid);
        });
    }
    // After the entity write, which the damage and its reactions would otherwise overwrite.
    // A fall that deals 0 damage is no damage event in vmangos and keeps stealth.
    if fall_dmg > 0
        && crate::combat::deal_environmental_damage(
            ctx,
            mover_guid,
            fall_dmg,
            crate::native::environment::fall_damage,
        ) == crate::combat::EnvironmentalHit::Hurt
    {
        crate::combat::wear_for_environmental_damage(ctx, mover_guid, 1);
    }

    // Aura changes project onto the stored entity, so apply them after the snapshot write.
    if after && mover.is_player() && relocated {
        special::ask(ctx, mover_guid, special::TRADE, || {
            crate::trade::check_trade_distance(ctx, &mover);
        });
        let area_auras = special::AURA | special::OUTDOOR_PASSIVE;
        special::ask(ctx, mover_guid, area_auras, || {
            crate::mount::check_area_auras(ctx, mover_guid, map_id, [x, y, z], false);
        });
    }

    if after && moved {
        special::ask(ctx, mover_guid, special::CHANNELS, || {
            crate::spell::break_channel(ctx, mover_guid)
        });
    }
    // Use client flags: a late stop can change stored position without breaking Shadowmeld.
    if after && mover.movement_flags & movement_flags::MOVING != 0 {
        special::ask(ctx, mover_guid, special::AURA, || {
            crate::spell::break_auras_on_move(ctx, mover_guid);
        });
    }

    if after && moved && carried.is_none() {
        score_and_log_movement(ctx, &mover, &delta);
    }
    // After the score, which forgives the report that ends a server leg or a knock back.
    if after {
        special::ask(ctx, mover_guid, special::LEG, || {
            crate::creatures::leg::drop_finished(ctx, &mover);
        });
        special::ask(ctx, mover_guid, special::KNOCK_BACK, || {
            crate::spell::knock_back::landed(ctx, mover_guid, opcode, delta.flags);
        });
    }
    if after && moved {
        crate::battleground::moved(ctx, &mover, [old_x, old_y, old_z]);
    }

    if in_void {
        clear_safe_position(ctx, mover_guid);
        return fall_to_void(ctx, mover_guid);
    }

    if !ladder::cut(ladder::UNDERMAP) && mover.is_player() && check_undermap(ctx, &mover, blocked) {
        return Ok(());
    }

    if after && moved && mover.is_player() {
        special::ask(ctx, mover_guid, special::AURA, || {
            crate::creatures::cycle::stealth_relocated(ctx, &mover, old_flags);
        });
    }

    let changed_course = old_flags != mover.movement_flags
        || (turned && mover.movement_flags & movement_flags::MASK_MOVING != 0);
    if after && mover.is_player() && (moved || changed_course) {
        special::ask(ctx, mover_guid, special::PET, || {
            crate::creatures::pet::owner_moved(ctx, mover_guid, changed_course);
        });
    }
    if let Some(relay_body) = relay_body {
        crate::native::visibility::motion(ctx, mover_guid, opcode, &relay_body);
    }
    if ladder::cut(ladder::PACKETS) {
        ladder::send_recorded(ctx);
    }

    Ok(())
}

// HandleMoverRelocation checks the void independently of landing. DAMAGE_FALL_TO_VOID
// uses the fall damage log but incurs no durability loss.
fn fall_to_void(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    let player = crate::helpers::live_entity(ctx, guid)?;
    if !player.dead {
        let damage = if crate::battleground::participates(ctx, guid) {
            player.health
        } else {
            player.health / 2
        };
        if crate::combat::deal_environmental_damage(
            ctx,
            guid,
            damage,
            crate::native::environment::fall_damage,
        ) == crate::combat::EnvironmentalHit::Killed
        {
            return crate::ghost::do_repop(ctx, guid).map_err(String::from);
        }
    }
    crate::ghost::return_to_graveyard(ctx, &crate::helpers::live_entity(ctx, guid)?)
        .map_err(String::from)
}

/// A Character's CMSG_SETSHEATHED. vmangos `HandleSetSheathedOpcode` ends the channels and Auras
/// that sheathing cancels before it sets the state, even when the state is unchanged.
pub(crate) fn request_set_sheathed(
    ctx: &ReducerContext,
    actor: WorldEntity,
    state: u8,
) -> Result<(), crate::Refusal> {
    if !sheath_state::is_valid(state) {
        return Err(format!("invalid sheath state {state}").into());
    }
    crate::spell::interrupt_on_sheathing(ctx, actor.guid);
    let actor = ctx
        .db
        .game_world_entity()
        .guid()
        .find(actor.guid)
        .unwrap_or(actor);
    apply_set_sheathed(ctx, actor, state)
}

pub(crate) fn apply_set_sheathed(
    ctx: &ReducerContext,
    mut actor: WorldEntity,
    state: u8,
) -> Result<(), crate::Refusal> {
    if !sheath_state::is_valid(state) {
        return Err(format!("invalid sheath state {state}").into());
    }
    let packed = sheath_state::packed_with(actor.unit_bytes_2, state);
    if packed == actor.unit_bytes_2 {
        return Ok(());
    }
    actor.unit_bytes_2 = packed;
    actor.update(ctx);
    Ok(())
}

// The states a client may pick: stand, sit, sleep, kneel.
const PLAYER_STAND_STATES: [u8; 4] = [0, 1, 3, 8];
pub(crate) const UNIT_FLAG_PREVENT_ANIM: u32 = 0x2000_0000;

/// The stand state is the low byte of `unit_bytes_1`.
const STAND_STATE_MASK: u32 = 0xFF;
const STAND_STATE_STAND: u32 = 0;
const STAND_STATE_DEAD: u32 = 7;

// No alive check: the client sits a released ghost.
pub(crate) fn apply_set_stand_state(
    ctx: &ReducerContext,
    actor: WorldEntity,
    state: u8,
) -> Result<(), String> {
    if !PLAYER_STAND_STATES.contains(&state) {
        return Err(format!("invalid stand state {state}"));
    }
    if actor.unit_flags & UNIT_FLAG_PREVENT_ANIM != 0 {
        return Ok(());
    }
    // A repeated request still interrupts. Removing Auras can change the actor's flags.
    crate::spell::interrupt_on_animation(ctx, actor.guid);
    let actor = crate::helpers::live_entity(ctx, actor.guid)?;
    set_stand_state(ctx, actor, u32::from(state));
    Ok(())
}

pub(crate) fn sit_in_chair(
    ctx: &ReducerContext,
    guid: u64,
    map: u32,
    instance: u64,
    seat: [f32; 4],
    height: u32,
) -> Result<(), crate::actor::ActionRefusal> {
    battleground_gate(ctx, guid, map, instance)?;
    relocate(
        ctx,
        guid,
        map,
        instance,
        seat,
        None,
        Relocation::Chair(height),
    )
}

pub(crate) fn sit_for_aura(ctx: &ReducerContext, guid: u64) {
    if let Some(actor) = ctx.db.game_world_entity().guid().find(guid) {
        if !matches!(actor.unit_bytes_1 & STAND_STATE_MASK, 1 | 2 | 4..=6) {
            set_stand_state(ctx, actor, 1);
        }
    }
}

fn set_stand_state(ctx: &ReducerContext, mut actor: WorldEntity, state: u32) {
    let packed = (actor.unit_bytes_1 & !STAND_STATE_MASK) | state;
    if packed == actor.unit_bytes_1 {
        return;
    }
    actor.unit_bytes_1 = packed;
    let actor = actor.update(ctx);
    if actor.is_standing_up() {
        crate::spell::break_auras_on_standing(ctx, actor.guid);
    }
}

// The client does not stand itself when hit.
pub(crate) fn stand_up_on_damage(ctx: &ReducerContext, target_guid: u64) {
    let Some(target) = ctx.db.game_world_entity().guid().find(target_guid) else {
        return;
    };
    if !target.is_player() || target.mount_display_id != 0 || target.is_standing_up() {
        return;
    }
    set_stand_state(ctx, target, STAND_STATE_STAND);
}

pub(crate) fn sweep_expired(ctx: &ReducerContext) {
    crate::gc::reap_expired!(ctx, game_movement_violation, crate::EVENT_TTL_MICROS);
    plausibility::log_violations(ctx);
    let cutoff = crate::time::now(ctx).to_micros_since_unix_epoch() - crate::EVENT_TTL_MICROS;
    let teleports = ctx.db.game_teleport_event();
    let stale: Vec<u64> = teleports
        .iter()
        .filter(|event| (event.created_micros as i64) < cutoff)
        .map(|event| event.id)
        .collect();
    for id in stale {
        teleports.id().delete(id);
    }
}

pub(crate) const GRAVITY_YD_PER_S2: f32 = 19.29;

/// Player::SaveNoUndermapPosition keeps one point until recall or departure.
#[table(accessor = game_undermap_position, name = "volatile_game_undermap_position")]
pub struct UndermapPosition {
    #[primary_key]
    pub character_guid: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

crate::outside_table_catalog!(game_undermap_position);

crate::character_owned!(delete, fn sweep_delete_game_undermap_position(ctx, character_guid) {
    clear_safe_position(ctx, character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_undermap_position());

fn clear_safe_position(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_undermap_position()
        .character_guid()
        .delete(guid);
}

/// Spell::EffectStuck with the shipped CastUnstuck setting enabled.
pub(crate) fn unstuck(ctx: &ReducerContext, guid: u64) {
    let Some(player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|unit| unit.is_player())
    else {
        return;
    };
    if crate::taxi::is_in_flight(ctx, guid) {
        return;
    }
    if let Some(pose) = ctx
        .db
        .game_undermap_position()
        .character_guid()
        .find(guid)
        .and_then(|point| point.unstuck_pose())
    {
        if let Err(err) = teleport(ctx, guid, player.map_id, player.instance_id, pose) {
            spacetimedb::log::info!("Stuck could not move {guid}: {err}");
        }
    }
}

impl UndermapPosition {
    fn unstuck_pose(&self) -> Option<[f32; 4]> {
        // The row stores raw movement height. SaveNoUndermapPosition adds 3 + 2
        // yards and EffectStuck subtracts two, then adds 0.7.
        (self.x.abs() > 0.1 && self.y.abs() > 0.1).then_some([
            self.x,
            self.y,
            self.z + 3.0 + 0.7,
            0.0,
        ])
    }

    fn destination(&self, x: f32, y: f32, radius: f32) -> Option<[f32; 4]> {
        // GetDistance2d(Position) subtracts the mover's bounding radius.
        let distance = ((self.x - x).powi(2) + (self.y - y).powi(2)).sqrt() - radius;
        // HandleMoverRelocation adds three yards and SaveNoUndermapPosition adds two.
        (distance <= 100.0).then_some([self.x, self.y, self.z + 5.0, 0.0])
    }
}

fn below_map(map_id: u32, z: f32, height: Option<f32>) -> bool {
    (map_id == lyracore_shared::battleground::WARSONG_GULCH_MAP && z < 250.0)
        || height.is_some_and(|ground| z + 100.0 < ground)
}

fn check_undermap(ctx: &ReducerContext, mover: &WorldEntity, blocked: bool) -> bool {
    let guid = mover.guid;
    let positions = ctx.db.game_undermap_position();
    let (x, y, z) = (mover.x, mover.y, mover.z);
    if mover.movement_flags & movement_flags::FALLING_FAR == 0 {
        // Flight, fear and confusion already reject client movement above.
        if !blocked && mover.owner_guid == 0 {
            let point = UndermapPosition {
                character_guid: guid,
                x,
                y,
                z,
            };
            match positions.character_guid().find(guid) {
                None => {
                    positions.insert(point);
                }
                Some(old) if (old.x, old.y, old.z) != (x, y, z) => {
                    positions.character_guid().update(point);
                }
                Some(_) => {}
            }
        }
        return false;
    }

    let height = crate::terrain::ground_z(ctx, mover.map_id, x, y).map(|surface| {
        // The last model probe can find a floor up to two yards above the terrain.
        if z + 100.0 >= surface + 2.0 {
            return surface;
        }
        crate::vmap::underground_height(ctx, mover.map_id, x, y, z, surface).unwrap_or(surface)
    });
    if !below_map(mover.map_id, z, height) || crate::native::is_teleporting(ctx, guid) {
        return false;
    }
    let Some(point) = positions.character_guid().find(guid) else {
        return false;
    };
    // Even a point too far away is consumed by the attempt.
    clear_safe_position(ctx, guid);
    let Some(pose) = point.destination(x, y, crate::combat::reach::bounding_radius(ctx, mover))
    else {
        return false;
    };
    leap(ctx, guid, mover.map_id, mover.instance_id, pose).is_ok()
}

/// The highest accepted airborne sample, including heartbeats below the pose write threshold.
#[table(accessor = game_fall_peak, name = "volatile_game_fall_peak")]
pub struct FallPeak {
    #[primary_key]
    pub character_guid: u64,
    pub z: f32,
}

crate::outside_table_catalog!(game_fall_peak);

crate::character_owned!(delete, fn sweep_delete_game_fall_peak(ctx, character_guid) {
    clear_fall(ctx, character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_fall_peak());

fn clear_fall(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_fall_peak().character_guid().delete(guid);
}

// vmangos Player::HandleFall reads the preceding movement before UpdateFallInformationIfNeed.
fn update_fall(
    ctx: &ReducerContext,
    mover: &WorldEntity,
    old_flags: u32,
    opcode: u32,
    movement: &ClientMovement,
) -> u32 {
    use lyracore_shared::opcodes::movement::{
        MSG_MOVE_FALL_LAND, MSG_MOVE_KNOCK_BACK, MSG_MOVE_START_SWIM,
    };
    use movement_flags::{AIRBORNE, FALLING_FAR, HOVER, ON_TRANSPORT, SAFE_FALL};

    if !mover.is_player() {
        return 0;
    }
    let guid = mover.guid;
    let peaks = ctx.db.game_fall_peak();
    // Compare deck heights in the ship's frame. A change of frame discards the old peak.
    let changed_frame = (old_flags ^ mover.movement_flags) & ON_TRANSPORT != 0;
    let z = if movement.carries(ON_TRANSPORT) {
        let Some(tail) = movement.transport().filter(|tail| {
            crate::transport::passenger(ctx, guid).is_some_and(|passenger| {
                crate::transport::guid(passenger.transport_entry) == tail.guid.guid()
            })
        }) else {
            clear_fall(ctx, guid);
            return 0;
        };
        tail.position.z
    } else {
        mover.z
    };
    if opcode == MSG_MOVE_FALL_LAND
        && old_flags & FALLING_FAR != 0
        && !changed_frame
        && movement.fall_time_ms() >= 1_229
    {
        let Some(peak) = peaks.character_guid().find(guid) else {
            return 0;
        };
        clear_fall(ctx, guid);
        // vmangos uses zero as its unset fall start.
        if peak.z == 0.0 {
            return 0;
        }
        return landing_damage(ctx, mover, peak.z - z);
    }

    if matches!(
        opcode,
        MSG_MOVE_FALL_LAND | MSG_MOVE_START_SWIM | MSG_MOVE_KNOCK_BACK
    ) || !movement.carries(AIRBORNE)
        || movement.carries(HOVER | SAFE_FALL)
    {
        if old_flags & AIRBORNE != 0 {
            clear_fall(ctx, guid);
        }
        return 0;
    }

    let peak = FallPeak {
        character_guid: guid,
        z,
    };
    match peaks.character_guid().find(guid) {
        None => {
            peaks.insert(peak);
        }
        Some(old) if changed_frame || old.z == 0.0 || old.z < z || old_flags & AIRBORNE == 0 => {
            peaks.character_guid().update(peak);
        }
        Some(_) => {}
    }
    0
}

// vmangos AuraType SPELL_AURA_SAFE_FALL, kept in an A_FLAG effect's p1; the amount is in yards.
const AURA_SAFE_FALL: i32 = 144;
const SHORTEST_HURTING_FALL_YD: f32 = 14.57;

fn landing_damage(ctx: &ReducerContext, mover: &WorldEntity, height_yd: f32) -> u32 {
    if height_yd < SHORTEST_HURTING_FALL_YD
        || mover.dead
        || mover.godmode
        || crate::combat::immune_to_environmental_damage(ctx, mover)
    {
        return 0;
    }
    let mut safe_fall_yd = 0;
    for aura in crate::spell::auras_on(ctx, mover.guid).filter(|aura| aura.eff_kind == A_FLAG) {
        match aura.eff_p1 {
            plausibility::AURA_FEATHER_FALL | plausibility::AURA_HOVER => return 0,
            AURA_SAFE_FALL => {
                safe_fall_yd += crate::modifiers::stacked_amount(aura.amount, aura.stacks);
            }
            _ => {}
        }
    }
    let physical = crate::spell::bonuses::damage_taken_multiplier(ctx, mover.guid, 1);
    fall_damage(height_yd, mover.max_health, safe_fall_yd, physical)
}

fn fall_damage(height_yd: f32, max_health: u32, safe_fall_yd: i32, physical: f32) -> u32 {
    let perc = 0.018 * (height_yd - safe_fall_yd as f32) - 0.2426;
    if height_yd < SHORTEST_HURTING_FALL_YD || perc <= 0.0 {
        return 0;
    }
    ((perc * max_health as f32 * physical) as u32).min(max_health)
}

#[cfg(test)]
mod tests {
    use super::{fall_damage, snapshot_needs_persist, PERSIST_MAX_DRIFT_YD};

    const HEARTBEAT: u16 = lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT as u16;

    #[test]
    fn unstuck_requires_both_safe_coordinates_and_uses_the_spell_height() {
        let mut point = super::UndermapPosition {
            character_guid: 1,
            x: -10.0,
            y: 20.0,
            z: 100.0,
        };
        assert_eq!(point.unstuck_pose(), Some([-10.0, 20.0, 103.7, 0.0]));
        point.x = -0.1;
        assert_eq!(point.unstuck_pose(), None);
        point.x = 1.0;
        point.y = 0.1;
        assert_eq!(point.unstuck_pose(), None);
    }

    #[test]
    fn undermap_recall_checks_height_and_horizontal_range_before_returning_above_safety() {
        use lyracore_shared::battleground::WARSONG_GULCH_MAP;
        assert!(!super::below_map(0, 10.0, Some(110.0)));
        assert!(super::below_map(0, 9.99, Some(110.0)));
        assert!(!super::below_map(0, 249.0, None));
        assert!(!super::below_map(WARSONG_GULCH_MAP, 250.0, None));
        assert!(super::below_map(WARSONG_GULCH_MAP, 249.99, None));

        let point = super::UndermapPosition {
            character_guid: 1,
            x: 10.0,
            y: 20.0,
            z: 320.0,
        };
        assert_eq!(
            point.destination(10.0, 120.5, 0.5),
            Some([10.0, 20.0, 325.0, 0.0])
        );
        assert_eq!(point.destination(11.0, 120.5, 0.5), None);
    }

    #[test]
    fn fall_damage_curve() {
        // Player.cpp:20815-20865. Gate the original height before safe fall,
        // then apply physical modifiers before truncation and the health cap.
        for (yards, hp, safe, physical, expected) in [
            (14.56, 1000, 0, 1.0, 0),
            (14.57, 1000, 0, 1.0, 19),
            (21.7, 100, 0, 1.0, 14),
            (21.7, 1000, 0, 1.0, 148),
            (21.7, 100, 17, 1.0, 0),
            (30.47, 10000, 17, 1.0, 0),
            (30.49, 10000, 17, 1.0, 2),
            (38.6, 100, 0, 1.0, 45),
            (38.6, 100, 17, 1.0, 14),
            (69.03, 1000, 0, 1.0, 999),
            (69.04, 1000, 0, 1.0, 1000),
            (100.0, 100, 0, 0.5, 77),
            (100.0, 100, 0, 1.0, 100),
        ] {
            assert_eq!(
                fall_damage(yards, hp, safe, physical),
                expected,
                "fall of {yards} yards"
            );
        }
    }

    #[test]
    fn a_heartbeat_that_changed_nothing_observable_is_not_persisted() {
        assert!(!snapshot_needs_persist(HEARTBEAT, false, false, false, 0.0));
        assert!(!snapshot_needs_persist(
            HEARTBEAT,
            false,
            false,
            false,
            3.9 * 3.9
        ));
    }

    #[test]
    fn every_observable_change_forces_the_row_write() {
        assert!(
            snapshot_needs_persist(HEARTBEAT, true, false, false, 0.0),
            "grid cell (AOI)"
        );
        assert!(
            snapshot_needs_persist(HEARTBEAT, false, true, false, 0.0),
            "movement flags"
        );
        assert!(
            snapshot_needs_persist(HEARTBEAT, false, false, true, 0.0),
            "resting/health"
        );
        let facing = lyracore_shared::opcodes::movement::MSG_MOVE_SET_FACING as u16;
        assert!(
            snapshot_needs_persist(facing, false, false, false, 0.0),
            "non-heartbeat opcode"
        );
    }

    #[test]
    fn drift_past_the_bound_forces_the_row_write() {
        assert!(!snapshot_needs_persist(
            HEARTBEAT, false, false, false, 16.0
        ));
        assert!(snapshot_needs_persist(
            HEARTBEAT, false, false, false, 16.01
        ));
        const {
            assert!(
                PERSIST_MAX_DRIFT_YD <= 5.0,
                "drift must stay inside melee reach (5 yd)"
            )
        };
    }

    #[test]
    fn passenger_relay_preserves_the_deck_pose_and_rejects_out_of_bounds_offsets() {
        use lyracore_protocol::codec::{
            build_movement_relay_raw, passenger_movement_bytes, ClientMovement,
        };
        use lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT;
        let ship = crate::transport::guid(42);
        let mut clock = 0;
        let mut relay = |time, x, offset| {
            let body = passenger_movement_bytes(0, time, [x, 2.0, 3.0, 0.5], ship, offset);
            let movement = ClientMovement::decode(&body).unwrap();
            if !super::valid_movement(clock, &movement) {
                return false;
            }
            clock = movement.info().timestamp;
            let (opcode, packet) = build_movement_relay_raw(MSG_MOVE_HEARTBEAT, 7, &body).unwrap();
            assert_eq!(u32::from(opcode), MSG_MOVE_HEARTBEAT);
            assert_eq!(&packet[..2], &[1, 7]);
            assert_eq!(&packet[2..], body);
            let deck = movement.transport().unwrap();
            assert_eq!(deck.guid.guid(), ship);
            assert_eq!(
                [
                    deck.position.x,
                    deck.position.y,
                    deck.position.z,
                    deck.orientation
                ],
                offset
            );
            true
        };
        assert!(relay(1, 10.0, [4.0, -3.0, 2.0, 1.0]));
        for offset in [
            [250.1, 0.0, 0.0, 0.0],
            [0.0, -250.1, 0.0, 0.0],
            [0.0, 0.0, 100.1, 0.0],
            [0.0, 0.0, 0.0, f32::NAN],
        ] {
            assert!(!relay(2, 10.0, offset));
        }
        assert!(!relay(2, 17_066.0, [4.0, 0.0, 0.0, 0.0]));
        assert!(relay(2, 10.0, [-250.0, 250.0, -100.0, 1.0]));
    }

    #[test]
    fn movement_clock_wrap_accepts_new_packets_and_refuses_stale_ones() {
        let accepted = |last, next| super::movement_is_accepted(last, next, 0.0, 0.0, 0.0, 0.0);
        assert!(accepted(0, u32::MAX - 10));
        assert!(accepted(u32::MAX - 10, 20));
        assert!(!accepted(20, u32::MAX - 10));
        assert!(accepted(20, 20));
        assert!(!accepted(20, 19));
        assert!(accepted(20, 21));
    }

    #[test]
    fn movement_must_stay_within_the_map_even_at_finite_coordinates() {
        let accepted = |x, y, z, o| super::movement_is_accepted(10, 11, x, y, z, o);
        assert!(accepted(17_066.0, -17_066.0, 400_000.0, 12.56));
        assert!(!accepted(17_067.0, 0.0, 0.0, 0.0));
        assert!(!accepted(0.0, -17_067.0, 0.0, 0.0));
        assert!(!accepted(0.0, 0.0, -400_001.0, 0.0));
        assert!(!accepted(0.0, 0.0, 0.0, -12.57));
    }

    #[test]
    fn movement_with_a_non_finite_coordinate_is_refused() {
        assert!(super::movement_is_accepted(10, 11, 1.0, 2.0, 3.0, 0.5));
        assert!(!super::movement_is_accepted(
            10,
            11,
            f32::NAN,
            2.0,
            3.0,
            0.5
        ));
        assert!(!super::movement_is_accepted(
            10,
            11,
            1.0,
            f32::INFINITY,
            3.0,
            0.5
        ));
        assert!(!super::movement_is_accepted(
            10,
            11,
            1.0,
            2.0,
            f32::NEG_INFINITY,
            0.5
        ));
        assert!(!super::movement_is_accepted(
            10,
            11,
            1.0,
            2.0,
            3.0,
            f32::NAN
        ));
    }
}
