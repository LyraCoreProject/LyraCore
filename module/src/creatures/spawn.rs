use lyracore_shared::constants;
use spacetimedb::{table, ReducerContext, Table, Timestamp};

use crate::gossip::{
    game_creature_gossip_menu_override, game_gossip_menu_profile, CreatureGossipMenuOverride,
};
use crate::{game_world_entity, WorldEntity};

#[table(
    accessor = game_creature_template,
    public,

    index(accessor = by_aggro_range, btree(columns = [aggro_range]))
)]
pub struct CreatureTemplate {
    #[primary_key]
    pub entry: u32,
    pub name: String,
    pub subname: String,
    pub display_id: u32,
    pub level: u32,
    pub health: u32,
    pub faction_template: u32,
    pub npc_flags: u32,
    pub unit_flags: u32,
    pub creature_type: u8,
    pub creature_family: u8,
    pub type_flags: u32,
    pub rank: u8,
    pub scale: f32,
    pub base_attack_time_ms: u32,
    #[default(0)]
    pub money_min: u32,
    #[default(0)]
    pub money_max: u32,

    #[default(0)]
    pub max_level: u32,
    #[default(0)]
    pub max_level_health: u32,

    #[default(0)]
    pub aggro_range: u32,

    #[default(0)]
    pub damage_min: u32,
    #[default(0)]
    pub damage_max: u32,

    #[default(0)]
    pub armor: u32,

    #[default(0u32)]
    pub pickpocket_loot_id: u32,
    #[default(0u32)]
    pub skin_loot_id: u32,

    #[default(0u8)]
    pub trainer_type: u8,
    #[default(0u8)]
    pub trainer_class: u8,

    // vmangos `mechanic_immune_mask`: bit `mechanic - 1` per Spell.dbc mechanic.
    #[default(0u32)]
    pub mechanic_immune_mask: u32,

    // vmangos `call_for_help_range` in yards, `m_callForHelpDist(5.0f)` unless set; 0 turns calls
    // for assistance and help off.
    #[default(5.0)]
    pub call_for_help_range: f32,

    // vmangos `school_immune_mask`: bit `school` per spell school.
    #[default(0u32)]
    pub school_immune_mask: u32,

    #[default(0u32)]
    pub mana: u32,
    #[default(0u32)]
    pub max_level_mana: u32,

    // vmangos `unit_class`: 1 warrior, 2 paladin, 4 rogue or 8 mage.
    #[default(0u8)]
    pub unit_class: u8,

    // vmangos `civilian`: killing it when it yields no experience is a Dishonorable Kill.
    #[default(false)]
    pub civilian: bool,
    // vmangos `racial_leader`: killing it is an honorable kill worth 488 honor.
    #[default(false)]
    pub racial_leader: bool,

    // The mount a spawn of this entry rides unless its own row names one; 0 for none.
    #[default(0u32)]
    pub mount_display_id: u32,
    // vmangos `auras`: the spells whose Auras a spawn holds unless its own row names any.
    #[default(0u32)]
    pub aura_1: u32,
    #[default(0u32)]
    pub aura_2: u32,
    #[default(0u32)]
    pub aura_3: u32,
    #[default(0u32)]
    pub aura_4: u32,
    // vmangos `damage_school`: the school index of its melee.
    #[default(0u8)]
    pub damage_school: u8,
    // vmangos `immunity_flags` without the area bit: `constants::creature_immunity`.
    #[default(0u32)]
    pub immunity_flags: u32,
    // vmangos `spawn_spell_id`: the spell a creature casts on itself as it spawns.
    #[default(0u32)]
    pub spawn_spell_id: u32,
    // Behavior bits of `constants::creature_traits`.
    #[default(0u32)]
    pub traits: u32,
    #[default(1.0f32)]
    pub run_speed_rate: f32,
    #[default(0u32)]
    pub totem_spell_id: u32,
    // Zero inherits any restriction supplied by the trainers family.
    #[default(0u8)]
    pub trainer_race: u8,
    #[default(0u32)]
    pub trainer_spell: u32,
    /// Difference between the indexed whole-yard ceiling and detection_range.
    #[default(0.0f32)]
    pub aggro_shortfall: f32,
    #[default(0.0f32)]
    pub visibility_mod: f32,
    #[default(false)]
    pub combat_ping: bool,
    #[default(false)]
    pub force_raid_combat: bool,
    #[default(false)]
    pub calls_guards: bool,
    #[default(false)]
    pub training_dummy: bool,
    #[default(false)]
    pub creator_loot: bool,
    #[default(false)]
    pub no_owner_threat: bool,
    /// Creature::CanWalk, CanSwim and CanFly read ground, water and air respectively.
    #[default(3u8)]
    pub inhabit_type: u8,
    #[default(0u32)]
    pub extra_flags: u32,
    #[default(1.0f32)]
    pub xp_multiplier: f32,
    /// Independent combat-start leash in yards. Zero leaves only the normal threat area.
    #[default(0.0f32)]
    pub leash_range: f32,
    /// Creature::InitEntry uses this when no database spawn overrides it.
    #[default(0u8)]
    pub movement_type: u8,
    /// Zero inherits the native model's rate (Creature::GetBaseWalkSpeedRate).
    #[default(0.0f32)]
    pub walk_speed_rate: f32,
}

impl CreatureTemplate {
    pub(crate) fn detection_range(&self) -> f32 {
        let bound = self.aggro_range as f32;
        if bound > 1. && (0.0..1.0).contains(&self.aggro_shortfall) {
            bound - self.aggro_shortfall
        } else {
            bound
        }
    }

    pub(crate) fn blank(entry: u32, name: &str) -> Self {
        Self {
            name: name.to_string(),
            ..crate::world_rows::defaulted(entry)
        }
    }

    pub(super) fn apply_visibility(&self, entity: &mut WorldEntity, spawn: Option<&CreatureSpawn>) {
        let distance = spawn.map_or(0., |row| row.visibility_mod);
        let yards = if distance > 0. {
            distance
        } else {
            self.visibility_mod
        };
        entity.visibility_milliyards =
            (yards.min(lyracore_shared::terrain::ADT_SIZE) * 1000.).round() as u32;
        let fixed = lyracore_shared::movement_flags::FIXED_Z;
        if self.traits & constants::creature_traits::FLOATING != 0 {
            entity.movement_flags |= fixed;
        } else if entity.has_trait(constants::creature_traits::FLOATING) {
            entity.movement_flags &= !fixed;
        }
    }

    /// vmangos `InitializeReactState`: whether the creature attacks what only comes near.
    pub(crate) fn attacks_on_sight(&self) -> bool {
        self.traits & constants::creature_traits::IGNORES_SIGHT == 0
    }

    pub(crate) fn gives_kill_xp(&self) -> bool {
        let no_experience =
            constants::creature_traits::NO_KILL_XP | constants::creature_traits::ZERO_XP_MULTIPLIER;
        self.traits & no_experience == 0 && self.xp_multiplier != 0.0
    }
}

#[table(accessor = game_creature_family, public)]
pub struct CreatureFamily {
    #[primary_key]
    pub family_id: u32,
    pub name: String,
    /// The food types a pet of the family eats; a `dbc` import older than `skill_line` wrote
    /// CreatureFamily.dbc skillLine[0] here.
    pub pet_food_mask: i32,
    pub pet_talent_type: i32,
    pub category: i32,
    /// CreatureFamily.dbc skillLine[0], the skill line of the family's pet spells; zero until
    /// the `dbc` family is reimported.
    #[default(0u32)]
    pub skill_line: u32,
    // Zero minimum scale keeps the native model until CreatureFamily.dbc is reimported.
    #[default(0.0f32)]
    pub min_scale: f32,
    #[default(0u32)]
    pub min_scale_level: u32,
    #[default(0.0f32)]
    pub max_scale: f32,
    #[default(0u32)]
    pub max_scale_level: u32,
}

pub(crate) fn set_creature_gossip_menu(
    ctx: &ReducerContext,
    creature_guid: u64,
    menu_id: u32,
) -> Result<(), String> {
    let table = ctx.db.game_creature_gossip_menu_override();
    let creature = ctx
        .db
        .game_world_entity()
        .guid()
        .find(creature_guid)
        .filter(|entity| !entity.is_player() && !entity.dead)
        .ok_or_else(|| format!("gossip creature {creature_guid} is unavailable"))?;
    if menu_id != 0
        && ctx
            .db
            .game_gossip_menu_profile()
            .menu_id()
            .find(menu_id)
            .is_none()
    {
        return Err(format!("gossip menu profile {menu_id} is missing"));
    }
    let row = CreatureGossipMenuOverride {
        creature_guid,
        menu_id,
        map_id: creature.map_id,
        instance_id: creature.instance_id,
    };
    if table.creature_guid().find(creature_guid).is_some() {
        table.creature_guid().update(row);
    } else {
        table.insert(row);
    }
    Ok(())
}

pub(crate) fn clear_gossip_menu_override(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_gossip_menu_override()
        .creature_guid()
        .delete(creature_guid);
}

pub(crate) fn clear_gossip_menu_overrides_for_instance(ctx: &ReducerContext, instance_id: u64) {
    let table = ctx.db.game_creature_gossip_menu_override();
    for row in table.by_instance().filter(&instance_id).collect::<Vec<_>>() {
        table.creature_guid().delete(row.creature_guid);
    }
}

#[table(accessor = game_creature_cast, public)]
pub struct CreatureCast {
    #[primary_key]
    pub creature_entry: u32,
    pub spell_id: u32,
}

#[table(accessor = game_creature_spell, public, index(accessor = by_entry, btree(columns = [creature_entry])))]
pub struct CreatureSpell {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub creature_entry: u32,
    pub spell_id: u32,
    pub priority: u8,
    pub condition: u8,
    pub condition_value: u8,
}

pub mod cast_condition {
    pub const ALWAYS: u8 = 0;
    pub const SELF_HP_BELOW_PCT: u8 = 1;
    pub const TARGET_MISSING_AURA: u8 = 2;
    pub const SELF_MISSING_AURA: u8 = 3;
}

/// The Spell List a creature template casts from: vmangos `creature_template.spell_list_id`.
#[table(accessor = game_creature_spell_list, public)]
pub struct CreatureSpellList {
    #[primary_key]
    pub creature_entry: u32,
    pub list_id: u32,
}

/// One Spell List slot, 1 to 8; `lyracore_shared::creature_spell_list` reads its target and flags.
#[table(
    accessor = game_creature_spell_list_slot,
    public,
    index(accessor = by_list, btree(columns = [list_id]))
)]
#[derive(Clone)]
pub struct CreatureSpellListSlot {
    // `list_id * 8 + slot - 1`, as the importer writes it.
    #[primary_key]
    pub id: u64,
    pub list_id: u32,
    pub slot: u8,
    pub spell_id: u32,
    pub probability: u8,
    pub cast_target: u8,
    pub target_param_1: u32,
    pub target_param_2: u32,
    pub cast_flags: u16,
    pub initial_min_ms: u32,
    pub initial_max_ms: u32,
    pub repeat_min_ms: u32,
    pub repeat_max_ms: u32,
    // vmangos `creature_spells_scripts` id, started after a successful slot cast.
    pub script_id: u32,
    // SpellRange.dbc id. Older slots contain only the spell's maximum range.
    #[default(0u32)]
    pub range_index: u32,
}

#[table(accessor = game_creature_waypoint, public, index(accessor = by_creature, btree(columns = [creature_guid])))]
pub struct CreatureWaypoint {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub creature_guid: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// How long a patrol stays at the point; docs/schema.md#creature-waypoints has the rest.
    #[default(0u32)]
    pub wait_ms: u32,
    #[default(0.0f32)]
    pub orientation: f32,
    #[default(0.0f32)]
    pub wander_yd: f32,
    /// The `creature_movement_scripts` script an arrival starts; 0 for none.
    #[default(0u32)]
    pub script_id: u32,
    /// Source point number. Zero for intermediate special-path steps and unauthored points.
    #[default(0u32)]
    pub source_point: u32,
}

pub const MOVEMENT_IDLE: u8 = 0;
pub const MOVEMENT_RANDOM: u8 = 1;
// The importer keeps the source's waypoint movement type; only MOVEMENT_RANDOM wanders.
pub const MOVEMENT_WAYPOINT: u8 = 2;

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_normalize_spawn_timers(ctx: &ReducerContext, limit: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let spawns = ctx.db.game_creature_spawn();
    let entities = ctx.db.game_world_entity();
    let never = crate::time::timer_never(ctx);
    const MAX_BATCH: u32 = 16_384;
    let cap = if limit == 0 {
        MAX_BATCH
    } else {
        limit.min(MAX_BATCH)
    } as usize;

    let mut changed = 0usize;
    let pending: Vec<CreatureSpawn> = spawns
        .iter()
        .filter(|s| s.respawn_at <= crate::time::now(ctx) || s.despawn_at <= crate::time::now(ctx))
        .take(cap)
        .collect();
    for mut s in pending {
        let entity = entities.guid().find(s.guid);
        let alive = entity.as_ref().is_some_and(|e| !e.dead);
        let is_corpse = entity.map(|e| e.dead).unwrap_or(false);
        let mut touched = false;
        if alive && s.respawn_at <= crate::time::now(ctx) {
            s.respawn_at = never;
            touched = true;
        }
        if !is_corpse && s.despawn_at <= crate::time::now(ctx) {
            s.despawn_at = never;
            touched = true;
        }
        if touched {
            spawns.guid().update(s);
            changed += 1;
        }
    }
    spacetimedb::log::info!(
        "debug_normalize_spawn_timers: disarmed {changed} spawn row(s) (limit {limit}); \
         re-run until it reports 0"
    );
    Ok(())
}

#[table(accessor = game_creature_spawn_map, public)]
pub struct CreatureSpawnMap {
    #[primary_key]
    pub map_id: u32,
}

#[table(
    accessor = game_creature_spawn,
    public,
    index(accessor = by_respawn_at, btree(columns = [respawn_at])),
    index(accessor = by_despawn_at, btree(columns = [despawn_at])),
    index(accessor = by_entry_map, btree(columns = [entry, map_id])),
    index(accessor = by_source_guid, btree(columns = [source_guid])),
    index(accessor = by_instance, btree(columns = [instance_id])),
    index(accessor = by_map_instance, btree(columns = [map_id, instance_id]))
)]
#[derive(Clone)]
pub struct CreatureSpawn {
    #[primary_key]
    pub guid: u64,
    pub entry: u32,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub respawn_at: Timestamp,
    pub despawn_at: Timestamp,
    #[default(0)]
    pub movement_type: u8,

    #[default(0)]
    pub respawn_secs: u32,

    #[default(0u64)]
    pub life_seq: u64,
    #[default(0u64)]
    pub instance_id: u64,
    #[default(0u64)]
    pub source_guid: u64,

    // Yards a wandering spawn strays from its position; 0 takes `ai::WANDER_RADIUS`.
    #[default(0.0f32)]
    pub wander_distance: f32,
    // The longest respawn delay; each death rolls from `respawn_secs` to it, and 0 names no range.
    #[default(0u32)]
    pub respawn_max_secs: u32,
    // vmangos `spawn_flags`: `constants::creature_spawn_flags`.
    #[default(0u32)]
    pub spawn_flags: u32,
    // The share of its health and mana a new life starts with.
    #[default(100u8)]
    pub health_percent: u8,
    #[default(100u8)]
    pub mana_percent: u8,
    // vmangos `creature_addon`: what the spawn shows at rest, applied by `creatures/rest.rs`.
    #[default(0u8)]
    pub stand_state: u8,
    #[default(1u8)]
    pub sheath_state: u8,
    #[default(0u32)]
    pub emote_state: u32,
    // -1 rides the template's mount, 0 rides none.
    #[default(-1i32)]
    pub mount_display_id: i32,
    // The spells whose Auras the spawn holds in place of its template's.
    #[default(0u32)]
    pub aura_1: u32,
    #[default(0u32)]
    pub aura_2: u32,
    #[default(0u32)]
    pub aura_3: u32,
    #[default(0u32)]
    pub aura_4: u32,
    #[default(0.0f32)]
    pub visibility_mod: f32,
    // Even an all-default addon suppresses template reloads on UpdateEntry.
    #[default(false)]
    pub has_addon: bool,
}

impl CreatureSpawn {
    /// A spawn that stands idle and that neither respawn nor decay timers ever pick up.
    pub(crate) fn temporary(
        ctx: &ReducerContext,
        guid: u64,
        entry: u32,
        map_id: u32,
        instance_id: u64,
        [x, y, z, orientation]: [f32; 4],
    ) -> Self {
        CreatureSpawn {
            guid,
            entry,
            map_id,
            x,
            y,
            z,
            orientation,
            respawn_at: crate::time::timer_never(ctx),
            despawn_at: crate::time::timer_never(ctx),
            wander_distance: 5.0,
            movement_type: ctx
                .db
                .game_creature_template()
                .entry()
                .find(entry)
                .map_or(MOVEMENT_IDLE, |template| template.movement_type),
            instance_id,
            ..crate::world_rows::defaulted(guid)
        }
    }

    /// The spells whose Auras this spawn holds at rest: its own, else its template's.
    pub(crate) fn rest_auras(&self, template: &CreatureTemplate) -> [u32; 4] {
        let own = [self.aura_1, self.aura_2, self.aura_3, self.aura_4];
        if own != [0; 4] {
            return own;
        }
        [
            template.aura_1,
            template.aura_2,
            template.aura_3,
            template.aura_4,
        ]
    }

    /// Whether the spawn names a rest state, which stands for its vmangos `creature_addon` row.
    pub(crate) fn has_own_rest_state(&self) -> bool {
        self.has_addon
            || self.stand_state != 0
            || self.sheath_state != constants::sheath_state::MELEE
            || self.emote_state != 0
            || self.mount_display_id >= 0
            || [self.aura_1, self.aura_2, self.aura_3, self.aura_4] != [0; 4]
    }

    /// The mount this spawn rides at rest; 0 for none.
    pub(crate) fn rest_mount(&self, template: &CreatureTemplate) -> u32 {
        u32::try_from(self.mount_display_id).unwrap_or(template.mount_display_id)
    }

    /// Sets the one respawn delay an Operator names; a changed delay drops the spawn's range.
    pub(crate) fn set_respawn_secs(&mut self, respawn_secs: u32) {
        if self.respawn_secs != respawn_secs {
            self.respawn_max_secs = 0;
        }
        self.respawn_secs = respawn_secs;
    }

    pub(super) fn visibility_trait(&self) -> u32 {
        if self.spawn_flags & constants::creature_spawn_flags::NOT_VISIBLE != 0 {
            constants::creature_traits::INVISIBLE
        } else {
            0
        }
    }

    /// Creature::SetDeathState scales the randomized delay, leaving looted decay alone.
    pub(super) fn population_delay(&self, delay: u32, sessions: impl FnOnce() -> usize) -> u32 {
        if self.spawn_flags & constants::creature_spawn_flags::DYNAMIC_RESPAWN_TIME != 0 {
            let population = sessions();
            if population > 2500 {
                return (delay as f32 * (2500.0 / population as f32)) as u32;
            }
        }
        delay
    }

    /// A dead creature's spawn until it is due, whether or not the corpse still lies.
    pub(crate) fn respawn_pending(&self, ctx: &ReducerContext) -> bool {
        self.respawn_at > crate::time::now(ctx) && !crate::time::is_never(ctx, self.respawn_at)
    }

    /// Looted decay uses the range roll before RANDOM_RESPAWN_TIME adjusts the respawn.
    pub(crate) fn respawn_delays(&self, roll: u32, spread_roll: u32) -> (u32, u32) {
        let (min, max) = (self.respawn_secs, self.respawn_max_secs);
        let delay = if max > min {
            min + (u64::from(roll) % (u64::from(max - min) + 1)) as u32
        } else {
            min
        };
        if self.spawn_flags & constants::creature_spawn_flags::RANDOM_RESPAWN_TIME == 0 {
            return (delay, delay);
        }
        let percent = u64::from(90 + spread_roll % 21);
        let adjusted = u32::try_from(u64::from(delay) * percent / 100).unwrap_or(u32::MAX);
        (delay, adjusted)
    }
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn creature_spawn_evidence(
    ctx: &ReducerContext,
    entry: u32,
    map_id: u32,
    limit: usize,
) -> Vec<CreatureSpawn> {
    const MAX_RESULTS: usize = 128;
    ctx.db
        .game_creature_spawn()
        .by_entry_map()
        .filter((entry, map_id))
        .take(limit.min(MAX_RESULTS))
        .collect()
}

pub(crate) fn current_life_seq(ctx: &spacetimedb::ReducerContext, creature_guid: u64) -> u64 {
    if let Some(spawn) = ctx.db.game_creature_spawn().guid().find(creature_guid) {
        return spawn.life_seq;
    }
    crate::creatures::eventai::summon_life_seq(ctx, creature_guid)
}

pub(crate) fn rolled_creature_stats(
    min_level: u32,
    max_level: u32,
    min_health: u32,
    max_health: u32,
    rand: u32,
) -> (u32, u32) {
    if max_level <= min_level {
        return (min_level, min_health);
    }
    let span = max_level - min_level;
    let level = min_level + rand % (span + 1);
    let health = if max_health > min_health {
        min_health + (max_health - min_health) * (level - min_level) / span
    } else {
        min_health
    };
    (level, health)
}

/// The template's mana at `level`, from `mana` at its level to `max_level_mana` at its max level.
pub(crate) fn template_mana(tmpl: &CreatureTemplate, level: u32) -> u32 {
    rolled_creature_stats(
        tmpl.level,
        tmpl.max_level,
        tmpl.mana,
        tmpl.max_level_mana,
        level.saturating_sub(tmpl.level),
    )
    .1
}

fn rank_hp_multiplier_permille(rank: u8) -> u32 {
    match rank {
        0 => 1000,
        1 => 1500,
        2 => 2800,
        3 => 4000,
        4 => 1800,
        _ => 1000,
    }
}

pub(crate) fn scale_health_for_rank(base_health: u32, rank: u8) -> u32 {
    let permille = rank_hp_multiplier_permille(rank);
    ((base_health as u64 * permille as u64) / 1000).min(u32::MAX as u64) as u32
}

pub(crate) fn insert_creature_entity(ctx: &ReducerContext, entity: WorldEntity) {
    try_insert_creature_entity(ctx, entity);
}

pub(crate) fn try_insert_creature_entity(ctx: &ReducerContext, entity: WorldEntity) -> bool {
    insert_spawn(ctx, entity, true, None)
}

// Totem::Create has already adjusted the ground position for a swimming owner.
pub(super) fn insert_at_chosen_height(ctx: &ReducerContext, entity: WorldEntity) -> bool {
    insert_spawn(ctx, entity, false, None)
}

pub(super) fn insert_temporary(ctx: &ReducerContext, entity: WorldEntity, summoner: u64) -> bool {
    insert_spawn(ctx, entity, true, Some(summoner))
}

#[expect(
    clippy::disallowed_fields,
    reason = "a spawn places the row it inserts"
)]
fn insert_spawn(
    ctx: &ReducerContext,
    mut entity: WorldEntity,
    snap_to_floor: bool,
    summoner: Option<u64>,
) -> bool {
    if snap_to_floor {
        if let Some(floor) = crate::vmap::floor_z(
            ctx,
            entity.map_id,
            entity.instance_id,
            entity.x,
            entity.y,
            entity.z,
        ) {
            entity.z = entity.z.max(floor);
        }
    }
    let Some(worn) = super::event_data::wear_at_spawn(ctx, &mut entity) else {
        spacetimedb::log::warn!(
            "creature {} cannot spawn with a missing event display addon",
            entity.guid
        );
        return false;
    };
    super::regional_ai::prepare_summon(&mut entity);
    if entity.owner_guid == 0 && !entity.has_trait(constants::creature_traits::ALWAYS_RUN) {
        entity.movement_flags |= lyracore_shared::movement_flags::WALK_MODE;
    }
    // vmangos `Pet::InitStatsForLevel`: a 1.12 pet or guardian swings physical, whatever school its
    // template names.
    if entity.owner_guid != 0 {
        entity.melee_school = 0;
    }
    let payload = crate::hooks::CreatureSpawnPayload {
        guid: entity.guid,
        entry: entity.entry,
        x: entity.x,
        y: entity.y,
        z: entity.z,
    };
    super::presentation::wear_default_equipment(
        ctx,
        &entity,
        super::event_data::worn_equipment(ctx, &worn),
    );
    crate::areatrigger::named::timed::prepare_murkdeep(&mut entity);
    if entity.entry == super::chicken::ENTRY {
        entity.npc_flags &= !lyracore_shared::constants::npc_flags::QUESTGIVER;
    }
    super::spirit_shade::prepare(ctx, &entity);
    super::malfurion::prepare(ctx, &mut entity);
    if entity.entry == 7527 {
        entity.traits |= constants::creature_traits::SESSILE | constants::creature_traits::NO_MELEE;
    }
    super::minion_casts::prepare(ctx, &entity);
    super::shahram::prepare(ctx, &mut entity);
    super::brood_afflictions::prepare(ctx, &mut entity);
    super::target_dummy::prepare(&mut entity);
    crate::game_events::war_effort::prepare_collector(ctx, &mut entity);
    let entity = if let Some(actor) = summoner {
        let Some(entered) = entity.insert_with_notice(ctx, |guid| {
            super::cycle::temporary_arrived(ctx, actor, guid);
        }) else {
            return false;
        };
        entered
    } else {
        entity.insert(ctx)
    };
    crate::battleground::guide_spawned(ctx, &entity);
    if entity.dead {
        crate::loot::wielded::equip_corpse(ctx, &entity);
    }
    super::rest::settle_at_spawn(ctx, &entity);
    super::riggle::on_spawn(ctx, &entity);
    super::malfurion::on_spawn(ctx, &entity);
    super::jeevee::on_spawn(ctx, &entity);
    super::clockwork::on_spawn(ctx, &entity);
    super::target_dummy::on_spawn(ctx, &entity);
    super::event_data::cast_at_spawn(ctx, payload.guid, &worn);
    // Fire after insertion because handlers may resolve the creature by guid.
    crate::hooks::fire_on_creature_spawn(ctx, &payload);
    if payload.entry == super::plains_vision::ENTRY {
        super::plains_vision::start(ctx, payload.guid);
    }
    super::festival::on_spawn(ctx, payload.guid, payload.entry);
    true
}

fn starting_pool(full: u32, percent: u8) -> u32 {
    (u64::from(full) * u64::from(percent.min(100)) / 100) as u32
}

pub(crate) fn build_creature_entity(
    ctx: &ReducerContext,
    spawn: &CreatureSpawn,
    tmpl: &CreatureTemplate,
    rand: u32,
    instance_id: u64,
) -> WorldEntity {
    let mut entity = build_creature_from_template(spawn, tmpl, rand, instance_id);
    // RandomMovementGenerator::Initialize waits one second before the first walk.
    if spawn.movement_type == MOVEMENT_RANDOM {
        entity.leg_ends_ms = crate::time::now_ms_u32(ctx).wrapping_add(1000);
    }
    // Only the catalogue says which rest spells leave an Aura.
    entity.take_rest(spawn, tmpl, |spell_id| {
        super::rest::holds_aura(ctx, spell_id)
    });
    if let Some(stats) = super::catalogue::level_stats(ctx, tmpl, entity.level) {
        entity.max_health = stats.health;
        entity.armor = stats.armor;
        entity.agility = stats.agility;
        entity.init_creature_power(stats.mana, false);
    }
    if !entity.dead {
        entity.health = starting_pool(entity.max_health, spawn.health_percent).max(1);
    }
    entity.power = starting_pool(entity.power, spawn.mana_percent);
    let (display_id, scale, gender) =
        super::catalogue::spawn_display(ctx, tmpl, Some(super::source_of(spawn)));
    entity.unit_bytes_0 = creature_bytes(tmpl.unit_class, gender, entity.power_type());
    entity.display_id = display_id;
    entity.native_display_id = display_id;
    entity.scale_x = scale;
    entity
}

pub(super) fn creature_bytes(class: u8, gender: u8, power: u8) -> u32 {
    // Older imported templates default to class zero.
    lyracore_shared::packing::unit_bytes_0(0, class.max(1), gender, power)
}

pub(crate) fn build_creature_from_template(
    spawn: &CreatureSpawn,
    tmpl: &CreatureTemplate,
    rand: u32,
    instance_id: u64,
) -> WorldEntity {
    let (level, rolled_health) = rolled_creature_stats(
        tmpl.level,
        tmpl.max_level,
        tmpl.health,
        tmpl.max_level_health,
        rand,
    );
    let health = scale_health_for_rank(rolled_health, tmpl.rank);
    let mana = template_mana(tmpl, level);
    let mut entity = WorldEntity {
        type_mask: constants::type_mask::CREATURE,
        entry: spawn.entry,
        scale_x: tmpl.scale,
        health,
        max_health: health,
        level,
        faction_template: tmpl.faction_template,
        unit_bytes_0: creature_bytes(tmpl.unit_class, 0, 0),
        // Creature::UpdateEntry sets UNIT_BYTE2_FLAG_AURAS in the misc byte.
        // The spawn addon sets the sheath independently in byte zero.
        unit_bytes_2: 0x10 << 8,
        display_id: tmpl.display_id,
        native_display_id: tmpl.display_id,
        unit_flags: tmpl.unit_flags,
        base_attack_time_ms: tmpl.base_attack_time_ms,
        swing_time_ms: tmpl.base_attack_time_ms,
        off_hand_swing_time_ms: tmpl.base_attack_time_ms,
        ranged_swing_time_ms: 0,
        npc_flags: tmpl.npc_flags,
        armor: tmpl.armor,
        melee_school: tmpl.damage_school,
        traits: (tmpl.traits & constants::creature_traits::ON_UNIT) | spawn.visibility_trait(),
        ..WorldEntity::blank(
            spawn.guid,
            spawn.map_id,
            instance_id,
            [spawn.x, spawn.y, spawn.z, spawn.orientation],
        )
    };
    entity.init_creature_power(mana, false);
    if spawn.spawn_flags & constants::creature_spawn_flags::DEAD != 0 {
        // A default corpse has no death event, loot roll or decay deadline.
        entity.dead = true;
        entity.health = 0;
    }
    tmpl.apply_visibility(&mut entity, Some(spawn));
    entity.take_rest(spawn, tmpl, |spell_id| spell_id != 0);
    entity
}

/// A row names its runtime columns as zero; `docs/data-ingestion.md` says what a clear removes.
pub(crate) fn load_spawns(
    ctx: &ReducerContext,
    mode: crate::world_rows::LoadMode,
    bytes: &[u8],
) -> Result<(), String> {
    use crate::world_rows::LoadMode;
    let rows: Vec<CreatureSpawn> =
        crate::world_rows::decode_rows(bytes).map_err(|e| format!("`game_creature_spawn`: {e}"))?;
    if let Some(row) = rows.iter().find(|row| {
        row.respawn_at != Timestamp::UNIX_EPOCH
            || row.despawn_at != Timestamp::UNIX_EPOCH
            || row.life_seq != 0
            || row.source_guid != 0
            || row.instance_id != 0
    }) {
        return Err(format!(
            "`game_creature_spawn` row {}: a world spawn names its runtime columns as zero",
            row.guid
        ));
    }
    match mode {
        LoadMode::Clear if rows.is_empty() => {
            return Err("`game_creature_spawn`: the import names no spawn".to_string())
        }
        LoadMode::Clear => clear_world_spawns(ctx)?,
        LoadMode::Insert => {}
        LoadMode::Scoped(_) => return Err("`game_creature_spawn` takes no scoped load".to_string()),
    }
    let now = crate::time::now(ctx);
    let spawns = ctx.db.game_creature_spawn();
    let maps = ctx.db.game_creature_spawn_map();
    for mut spawn in rows {
        let (guid, map_id) = (spawn.guid, spawn.map_id);
        spawn.respawn_at = if spawn.spawn_flags & constants::creature_spawn_flags::DISABLED != 0
            || lyracore_shared::instance::has_instance_population(map_id)
        {
            crate::time::timer_never(ctx)
        } else {
            now
        };
        spawn.despawn_at = crate::time::timer_never(ctx);
        spawns
            .try_insert(spawn)
            .map_err(|e| format!("`game_creature_spawn` row {guid}: {e}"))?;
        if maps.map_id().find(map_id).is_none() {
            maps.insert(CreatureSpawnMap { map_id });
        }
    }
    Ok(())
}

fn clear_world_spawns(ctx: &ReducerContext) -> Result<(), String> {
    super::population::check_definitions(ctx)?;
    super::population::clear_all(ctx);
    super::patrol::clear_groups(ctx, 0);
    let entities = ctx.db.game_world_entity();
    let spawns = ctx.db.game_creature_spawn();

    let creature_guids: Vec<u64> = entities
        .iter()
        .filter(|e| e.type_mask == constants::type_mask::CREATURE)
        .map(|e| e.guid)
        .collect();
    for g in creature_guids {
        crate::creatures::despawn_creature_entity(ctx, g);
    }
    let spawn_guids: Vec<_> = spawns.iter().map(|s| (s.guid, s.source_guid)).collect();
    for (guid, source_guid) in spawn_guids {
        if source_guid != 0 {
            crate::instance::remove_spawn_waypoints(ctx, guid);
        }
        crate::items::vendor_stock::forget(ctx, guid);
        spawns.guid().delete(guid);
    }
    crate::threat::clear_all(ctx);

    let maps = ctx.db.game_creature_spawn_map();
    for map in maps.iter().collect::<Vec<_>>() {
        maps.map_id().delete(map.map_id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creature_aura_flag_survives_each_spawn_sheath() {
        let mut spawn: CreatureSpawn = crate::world_rows::defaulted(7);
        let template = CreatureTemplate::blank(1, "Fighter");
        for (sheath, packed) in [(0, 4096), (1, 4097), (2, 4098)] {
            spawn.sheath_state = sheath;
            let unit = build_creature_from_template(&spawn, &template, 0, 0);
            assert_eq!(unit.unit_bytes_2, packed);
        }
    }

    #[test]
    fn dead_spawn_starts_as_a_corpse_with_the_spawn_sight_override() {
        let mut spawn: CreatureSpawn = crate::world_rows::defaulted(7);
        spawn.spawn_flags = constants::creature_spawn_flags::DEAD;
        spawn.visibility_mod = 100.;
        let mut template = CreatureTemplate::blank(1, "Faulk");
        template.level = 8;
        template.health = 200;
        template.traits = constants::creature_traits::FLOATING;
        template.visibility_mod = 200.;
        let corpse = build_creature_from_template(&spawn, &template, 0, 0);
        assert!(corpse.dead);
        assert_eq!((corpse.health, corpse.max_health), (0, 200));
        assert_eq!(corpse.visibility_milliyards, 100_000);
        assert_ne!(
            corpse.movement_flags & lyracore_shared::movement_flags::FIXED_Z,
            0
        );
    }

    #[test]
    fn only_pets_keep_the_initial_rage_or_energy_maximum() {
        use lyracore_shared::packing::power_type::{ENERGY, MANA, RAGE};
        let spawn = crate::world_rows::defaulted(7);
        for (class, kind, max) in [(4, ENERGY, 100), (1, RAGE, 1000), (8, RAGE, 1000)] {
            let template = super::CreatureTemplate {
                unit_class: class,
                ..super::CreatureTemplate::blank(1, "Fighter")
            };
            let mut unit = super::build_creature_from_template(&spawn, &template, 0, 0);
            assert_eq!(
                (unit.power_type(), unit.power, unit.max_power),
                (kind, 0, 0)
            );
            unit.gain_power(kind, 15);
            assert_eq!(unit.power, 0);
            assert!(!unit.pays_cost_in(kind));
            unit.init_creature_power(0, true);
            assert_eq!(unit.max_power, max);
            unit.gain_power(kind, 15);
            assert!(unit.pays_cost_in(kind));
            assert!(!unit.refuses_short_cost_in(kind));
            unit.spend_power(kind, 20);
            assert_eq!(unit.power, 0);
            unit.init_creature_power(80, false);
            assert_eq!(
                (unit.power_type(), unit.power, unit.max_power),
                (MANA, 80, 80)
            );
        }
    }

    #[test]
    fn creature_class_and_gender_do_not_overwrite_the_power_type() {
        for class in [1, 2, 4, 8] {
            assert_eq!(
                super::creature_bytes(class, 1, 3),
                0x0301_0000 | (u32::from(class) << 8)
            );
        }
        assert_eq!(super::creature_bytes(0, 0, 0), 0x100);
    }

    #[test]
    fn a_template_that_ignores_sight_attacks_nothing_on_sight() {
        use lyracore_shared::constants::creature_traits::{IGNORES_SIGHT, NO_KILL_XP};
        let template = |traits| super::CreatureTemplate {
            traits,
            ..super::CreatureTemplate::blank(1, "Watcher")
        };
        assert!(template(0).attacks_on_sight() && template(NO_KILL_XP).attacks_on_sight());
        assert!(!template(IGNORES_SIGHT).attacks_on_sight());
    }

    #[test]
    fn level_roll_respects_range_and_interpolates_health() {
        assert_eq!(rolled_creature_stats(3, 0, 42, 0, 12345), (3, 42));
        assert_eq!(rolled_creature_stats(3, 3, 42, 60, 999), (3, 42));
        for rand in 0..50u32 {
            let (lvl, _) = rolled_creature_stats(1, 3, 40, 80, rand);
            assert!(
                (1..=3).contains(&lvl),
                "level {lvl} out of [1,3] for rand {rand}"
            );
        }
        assert_eq!(rolled_creature_stats(1, 3, 40, 80, 0).0, 1);
        assert_eq!(rolled_creature_stats(1, 3, 40, 80, 2).0, 3);
        assert_eq!(rolled_creature_stats(1, 3, 40, 80, 0), (1, 40));
        assert_eq!(rolled_creature_stats(1, 3, 40, 80, 1), (2, 60));
        assert_eq!(rolled_creature_stats(1, 3, 40, 80, 2), (3, 80));
        assert_eq!(rolled_creature_stats(1, 3, 50, 0, 2), (3, 50));
    }

    #[test]
    fn rank_scales_health_and_rank0_is_identity() {
        for base in [0u32, 1, 42, 1000, 250_000, u32::MAX] {
            assert_eq!(
                scale_health_for_rank(base, 0),
                base,
                "rank-0 must be identity for base {base}"
            );
        }
        assert_eq!(scale_health_for_rank(100, 1), 150);
        assert_eq!(scale_health_for_rank(100, 2), 280);
        assert_eq!(scale_health_for_rank(100, 3), 400);
        assert_eq!(scale_health_for_rank(100, 4), 180);
        assert_eq!(scale_health_for_rank(42, 1), 63);
        assert_eq!(scale_health_for_rank(100, 7), 100);
        assert_eq!(scale_health_for_rank(100, 255), 100);
        assert_eq!(rank_hp_multiplier_permille(0), 1000);
        assert!(rank_hp_multiplier_permille(1) > rank_hp_multiplier_permille(0));
        assert!(rank_hp_multiplier_permille(3) > rank_hp_multiplier_permille(1));
        assert_eq!(scale_health_for_rank(u32::MAX, 1), u32::MAX);
        assert_eq!(scale_health_for_rank(u32::MAX, 2), u32::MAX);
        assert_eq!(scale_health_for_rank(u32::MAX, 3), u32::MAX);
        assert_eq!(scale_health_for_rank(u32::MAX, 4), u32::MAX);
        assert_eq!(scale_health_for_rank(2_000_000_000, 1), 3_000_000_000);
        assert_eq!(scale_health_for_rank(1_000_000_000, 2), 2_800_000_000);
        assert_eq!(scale_health_for_rank(1_000_000_000, 3), 4_000_000_000);
        assert_eq!(scale_health_for_rank(2_000_000_000, 4), 3_600_000_000);
    }
}
