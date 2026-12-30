mod priority;
mod warrior;

use crate::creatures::twins;
use crate::spell::proc::DAMAGE_CLASS_MAGIC;
use crate::spell::source_behavior;
use lyracore_protocol::codec::ExecuteLog;
use lyracore_shared::constants::tracer_spell;
use lyracore_shared::spell::taxonomy::{
    E_ADD_HONOR, E_CAST_FRIEND_OR_FOE, E_DISMISS_PET, E_DRAIN_HAPPINESS, E_DRAIN_MANA, E_INSTAKILL,
    E_KNOCK_BACK, E_QUEST_COMPLETE, E_REPUTATION, E_REVIVE_PET, E_TELEPORT_UNITS, E_THREAT,
    P_FLAT_MANA, SPELL_FAMILY_POTION, T_AREA_ENEMY_AT_CASTER, T_CONE_ENEMY,
};
use lyracore_shared::spell_custom as custom;

use spacetimedb::{log, ReducerContext, Table, TimeDuration, Timestamp};

use crate::game_item_instance;
use crate::{game_character, game_world_entity, WorldEntity};

use crate::spell::tables::{
    game_spell_cone, game_spell_target_position, SpellTargetPosition, SPELL_ATTR_DO_NOT_DISPLAY,
    SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT, SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS,
    SPELL_ATTR_EX3_ONLY_ON_PLAYER,
};
use crate::spell::*;

use crate::skilldata::game_skill_ability;

use crate::script_binding::game_script;
use crate::{
    game_aura, game_spell, game_spell_chain, game_spell_effect, game_spell_reagent, Aura,
    ResurrectRequest, Spell, SpellCastEvent, SpellEffect,
};

#[derive(Clone, Copy, Default)]
pub(crate) enum ItemGrantOutcome {
    #[default]
    None,
    Granted,
    Refused,
}

#[derive(Default)]
pub(crate) struct EffectHit {
    pub execute: Vec<ExecuteLog>,
    pub item: ItemGrantOutcome,
    pub dealt: u32,
    pub resisted: u32,
    pub absorbed: u32,
    pub blocked: u32,
    pub crit: bool,
    pub healed: Option<u32>,
    pub energized: u32,
    pub power_type: u8,
}
impl EffectHit {
    fn logged(entry: ExecuteLog) -> Self {
        Self {
            execute: vec![entry],
            ..Self::default()
        }
    }
    fn target(effect: u32, guid: u64) -> Self {
        Self::logged(ExecuteLog::Target { effect, guid })
    }
    fn none() -> Self {
        Self::default()
    }
    fn dmg(dealt: u32, absorbed: u32) -> Self {
        Self {
            dealt,
            absorbed,
            ..Self::default()
        }
    }
}

/// An absent target counts as equal level.
pub(crate) fn spell_misses(
    ctx: &ReducerContext,
    caster_guid: u64,
    caster_level: u8,
    target_guid: u64,
    spell: &Spell,
) -> bool {
    if spell.cast_flags & CAST_FLAG_IGNORE_RESISTANCES != 0 {
        return false;
    }
    let target = crate::pass::unit(ctx, target_guid);
    // SpellCaster::MagicSpellHitResult skips the miss roll. Partial
    // resistance during damage resolution is a separate calculation.
    if target.as_deref().is_some_and(|unit| {
        !unit.is_player()
            && crate::combat::reads::defense(ctx, unit.entry)
                .is_some_and(|row| row.no_spell_defense)
    }) {
        return false;
    }
    let level = u32::from(caster_level);
    let caster = crate::pass::unit(ctx, caster_guid);
    let (caster_level, target_level) =
        crate::spell::resist::opponent_levels(ctx, caster.as_deref(), level, target.as_deref());
    let target_is_character = target.as_deref().is_some_and(|target| target.is_player());
    let binary_resistance = if spell.cast_flags & CAST_FLAG_BINARY != 0 {
        crate::spell::rolls::resistance_chance(
            crate::spell::resist::resistance_against(
                ctx,
                caster_guid,
                target.as_deref(),
                spell.school_mask,
            ),
            level,
            caster_level,
            target_level,
            target_is_character,
            false,
        )
    } else {
        0.0
    };
    let miss = if spell.cast_flags & CAST_FLAG_ALWAYS_HIT != 0 {
        0
    } else if let Some((unit, caster)) = target
        .as_ref()
        .filter(|unit| !unit.is_player())
        .zip(caster.as_deref())
    {
        crate::spell::resist::creature_magic_miss(
            ctx,
            caster,
            unit,
            spell,
            caster_level,
            target_level,
            binary_resistance,
        )
    } else {
        let mechanic = if spell.mechanic == 0 {
            0
        } else {
            crate::spell::control::mechanic_resistance_percent(
                spell.mechanic,
                auras_on(ctx, target_guid),
            )
        };
        crate::spell::rolls::magic_miss_with_mechanic(
            caster_level,
            target_level,
            target_is_character,
            binary_resistance,
            mechanic - crate::spell::bonuses::spell_hit_percent(ctx, caster_guid),
        )
    };
    crate::spell::rolls::integer_roll(ctx, target_guid, 10_000) < miss
}

/// Unit::IsEffectResist rolls whole percentages only for a distinct mechanic.
pub(super) fn effect_resisted(
    ctx: &ReducerContext,
    target: u64,
    hdr: &Spell,
    effect: &SpellEffect,
) -> bool {
    let mechanic = effect.effect_mechanic;
    mechanic != 0
        && mechanic != hdr.mechanic
        && i64::from(integer_roll(ctx, target, 99))
            < crate::spell::control::mechanic_resistance_percent(mechanic, auras_on(ctx, target))
}

pub(crate) fn recipe_reagents(ctx: &ReducerContext, spell_id: u32) -> Vec<(u32, u32)> {
    ctx.db
        .game_spell_reagent()
        .by_spell()
        .filter(&spell_id)
        .map(|r| (r.item_entry, r.count))
        .collect()
}

fn recipe_skill(ctx: &ReducerContext, spell_id: u32) -> Option<(u32, u32, u32)> {
    ctx.db
        .game_skill_ability()
        .by_spell()
        .filter(spell_id)
        .find(|a| crate::skill::is_profession_line(a.skill_line))
        .map(|a| (a.skill_line, a.green.max(0) as u32, a.gray.max(0) as u32))
}

pub(crate) fn gain_recipe_skill(ctx: &ReducerContext, caster_guid: u64, spell_id: u32) {
    if let Some((line, yellow, gray)) = recipe_skill(ctx, spell_id) {
        crate::skill::gain_crafting_skill(ctx, caster_guid, line, yellow, gray);
    }
}

const MELEE_PBAOE_RADIUS_YD: f32 = 8.0;

fn aoe_keep(
    d2: f32,
    r2: f32,
    want_enemy: bool,
    is_caster: bool,
    harmed: bool,
    helped: bool,
) -> bool {
    if d2 > r2 {
        return false;
    }
    if want_enemy {
        !is_caster && harmed
    } else {
        is_caster || helped
    }
}

/// OnSetTargetMap runs before a chain replaces the target limit with its jump count.
pub(super) fn affected_target_cap(
    max_affected_targets: u32,
    e: &SpellEffect,
    draw: impl FnOnce() -> u32,
) -> Option<usize> {
    if matches!(e.target, T_CHAIN_ENEMY | T_CHAIN_ALLY) {
        return Some(chain_length(e.chain_targets));
    }
    let limit = match e.spell_id {
        802 | 804 | 23138 | 24781 => 1,
        10258 => 2,
        25676 | 25754 => 6,
        26457 | 26559 => 12,
        28796 => 10,
        28542 => 7 + draw() % 4,
        _ => max_affected_targets,
    };
    (limit != 0).then_some(limit as usize)
}

pub(super) fn drain_mana_eligible(power_type: u8, power: u32, max: u32) -> bool {
    power_type == lyracore_shared::packing::power_type::MANA
        && max != 0
        && u64::from(power) * 100 >= u64::from(max)
}

pub(super) fn nearest_targets(
    mut hits: Vec<u64>,
    cap: usize,
    mut distance_sq: impl FnMut(u64) -> f32,
) -> Vec<u64> {
    // Stable ordering preserves the incoming order of equidistant units. Squared distances
    // are nonnegative, so their float bits sort in the same order without rounding to yards.
    if hits.len() > cap {
        hits.sort_by_cached_key(|&guid| distance_sq(guid).to_bits());
        hits.truncate(cap);
    }
    hits
}

/// Keeps `cap` random units of `hits` and always `kept`; one `seed` keeps the same units each call.
fn keep_affected_targets(mut hits: Vec<u64>, cap: usize, kept: u64, seed: u32) -> Vec<u64> {
    if hits.len() <= cap {
        return hits;
    }
    let mut ranked = hits.clone();
    ranked.sort_by_key(|&guid| (guid != kept, affected_target_rank(guid, seed)));
    ranked.truncate(cap);
    hits.retain(|guid| ranked.contains(guid));
    hits
}

/// One draw per cast for its capped effects, so effects with the same units keep the same few.
#[derive(Default)]
pub(super) struct CappedPicks {
    seed: Option<u32>,
}

impl CappedPicks {
    /// `hits` cut to `cap`, ranked by the cast's one draw.
    pub(super) fn pick(
        &mut self,
        hits: Vec<u64>,
        cap: usize,
        kept: u64,
        draw: impl FnOnce() -> u32,
    ) -> Vec<u64> {
        if hits.len() <= cap {
            return hits;
        }
        let seed = *self.seed.get_or_insert_with(draw);
        keep_affected_targets(hits, cap, kept, seed)
    }
}

// The SplitMix64 finalizer, so the rank of one guid tells nothing about another's.
fn affected_target_rank(guid: u64, seed: u32) -> u64 {
    let mut z = guid ^ u64::from(seed).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

pub(crate) fn helps_units(target: u8) -> bool {
    matches!(
        target,
        T_TARGET_ALLY
            | T_AREA_ALLY
            | T_AREA_NOT_HOSTILE
            | T_PARTY_AREA
            | T_RAID_AREA
            | T_TARGET_SUBGROUP
            | T_CHAIN_ALLY
            | T_TARGET_GROUP_CLASS
    )
}

pub(crate) fn faction_target_violation(
    hits_enemy: bool,
    hits_ally: bool,
    friendly: bool,
    hostile: bool,
) -> Option<&'static str> {
    if hits_enemy && friendly {
        return Some("enemies");
    }
    if hits_ally && hostile {
        return Some("allies");
    }
    None
}

// Both Symbol of Life rows are SPELL_TARGET_TYPE_DEAD. CheckScriptTargeting
// and NearestUnitFitConditionInCombatRangeCheck require Creature::IsCorpse()
// even when a living creature has UNIT_DYNFLAG_DEAD (vmangos d9173eca).
fn scripted_state_matches(spell: u32, unit: &WorldEntity) -> bool {
    if spell == 8593 {
        unit.dead && !unit.is_player()
    } else {
        !unit.dead
    }
}

// Build 5875 spell_script_target rows for creatures without conditions.
// Spell::CheckScriptTargeting prefers a valid explicit unit over the nearest one.
fn scripted_creature(
    ctx: &ReducerContext,
    caster: u64,
    explicit: u64,
    entries: &[u32],
    spell: &Spell,
) -> Option<u64> {
    let units = ctx.db.game_world_entity();
    let caster = units.guid().find(caster)?;
    let reach = crate::combat::reach::combat_reach(ctx, &caster);
    let range = spell.range_yd as f32;
    let by_entry = units.by_entry();
    let candidates = entries.iter().flat_map(|&entry| by_entry.filter(entry));
    candidates
        .filter(|unit| {
            scripted_state_matches(spell.spell_id, unit)
                && crate::helpers::in_same_partition(unit, caster.map_id, caster.instance_id)
        })
        .filter_map(|unit| {
            let distance = crate::world::distance_sq(ctx, &caster, &unit);
            let limit = if unit.guid == explicit {
                range
                    + crate::combat::reach::bounding_radius(ctx, &caster)
                    + crate::combat::reach::bounding_radius(ctx, &unit)
            } else {
                range + reach + crate::combat::reach::combat_reach(ctx, &unit)
            };
            (distance < limit * limit).then_some((
                unit.guid != explicit,
                distance.to_bits(),
                unit.guid,
            ))
        })
        .min()
        .map(|(_, _, guid)| guid)
}

pub(super) fn nearby_script_target(
    ctx: &ReducerContext,
    caster: u64,
    explicit: u64,
    spell: &Spell,
) -> Option<u64> {
    let entry = match spell.spell_id {
        9455 => 2163,
        14806 => 9157,
        19773 => 12018,
        21794 => 10981,
        21866 => 10990,
        23015 => 12396,
        _ => return None,
    };
    scripted_creature(ctx, caster, explicit, &[entry], spell)
}

// Spell::SetTargetMap removes close Shadow Storm targets before the random cap.
// IsWithinDist compares strictly and includes both bounding radii.
fn inside_shadow_storm(spell: u32, distance_sq: f32, radii: impl FnOnce() -> f32) -> bool {
    matches!(spell, 14297 | 26546 | 26555) && distance_sq < (25.0 + radii()).powi(2)
}

#[test]
fn shadow_storm_keeps_the_boundary_and_outer_ring() {
    for spell in [14297, 26546, 26555] {
        let close = |distance: f32| inside_shadow_storm(spell, distance.powi(2), || 1.5 + 0.5);
        assert!(close(26.99));
        assert!(!close(27.0));
        assert!(!close(27.01));
    }
    assert!(!inside_shadow_storm(1, 0., || unreachable!()));
}

// DeathFromBelowCannonFireScript::OnCheckTarget. A charmed creature stores its charmer as owner.
fn cannon_target_allowed(spell: u32, player: bool, player_owner: impl FnOnce() -> bool) -> bool {
    spell != 4170 || !(player || player_owner())
}

// TARGET_UNIT_CASTER_MASTER uses the charmer before the owner and has
// no fallback to the caster when neither exists.
fn caster_master(charmer: Option<u64>, owner: u64) -> Option<u64> {
    charmer.or((owner != 0).then_some(owner))
}

fn area_leeway(mode: u8, player: bool, movement: u32) -> f32 {
    if player
        && matches!(mode, 15 | 20 | 24)
        && (crate::combat::reach::moving_without_walking(movement)
            || movement & lyracore_shared::movement_flags::JUMPING != 0)
    {
        crate::combat::reach::LEEWAY_BONUS_YD
    } else {
        0.0
    }
}

pub(super) fn area_mode(ctx: &ReducerContext, e: &SpellEffect) -> u8 {
    use crate::spell::tables::game_spell_area_mode;
    crate::combat::reads::value(
        e.id,
        |c| &mut c.area_modes,
        || {
            ctx.db
                .game_spell_area_mode()
                .id()
                .find(e.id)
                .map_or(0, |row| row.mode)
        },
    )
}

// Spell::CheckTarget applies this to other players after the target cap.
pub(super) fn gm_allows_spell(_ctx: &ReducerContext, unit: &WorldEntity, hdr: &Spell) -> bool {
    !unit.is_player() || player_accepts_spell(unit, unit.gm_invisible, hdr.negative())
}

fn player_accepts_spell(unit: &WorldEntity, invisible: bool, harmful: bool) -> bool {
    !invisible
        && (!harmful || unit.player_flags & lyracore_shared::constants::player_flags::GM == 0)
}

fn script_includes_caster(mode: u8, is_caster: bool) -> bool {
    mode == 8 || !is_caster
}

pub(super) fn script_match(
    rows: &[crate::spell::tables::SpellScriptTarget],
    index: u8,
    unit: &WorldEntity,
) -> bool {
    rows.iter()
        .find(|row| row.inverse_effect_mask & (1 << index) == 0 && row.target_entry == unit.entry)
        .is_some_and(|row| match row.target_type {
            1 | 3 => !unit.dead,
            2 => !unit.is_player() && unit.dead,
            _ => false,
        })
}

// TARGET_ENUM_GAMEOBJECTS_SCRIPT_AOE_AT_DEST_LOC visits all matching objects.
// Only the single-object lookup evaluates a script target condition.
pub(super) fn activation_targets(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    e: &SpellEffect,
    dest: Option<(f32, f32, f32)>,
) -> Vec<crate::GameObject> {
    if area_mode(ctx, e) != 52 {
        return activation_target(ctx, caster, spell, e)
            .into_iter()
            .collect();
    }
    activation_area(
        ctx,
        caster.map_id,
        caster.instance_id,
        spell.max_affected_targets,
        e,
        dest.unwrap_or_else(|| crate::world::position(ctx, caster).point()),
    )
}

pub(super) fn activation_area(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    limit: u32,
    e: &SpellEffect,
    (x, y, z): (f32, f32, f32),
) -> Vec<crate::GameObject> {
    use crate::game_gameobject;
    use crate::spell::tables::game_spell_script_target;
    let objects = ctx.db.game_gameobject();
    let candidates = ctx
        .db
        .game_spell_script_target()
        .by_spell()
        .filter(e.spell_id)
        .filter(|row| row.target_type == 0 && row.inverse_effect_mask & (1 << e.effect_index) == 0)
        .flat_map(|row| {
            objects
                .by_template_scope()
                .filter((row.target_entry, map, instance))
        })
        .filter(|go| {
            !go.despawned
                && (go.x - x).powi(2) + (go.y - y).powi(2) + (go.z - z).powi(2)
                    <= e.radius_yd.powi(2)
        });
    unique_objects(candidates, limit, |go| go.guid).collect()
}

// Spell::AddGOTarget counts each GUID once per effect in encounter order.
// Object targets do not use the random unit-target cap.
fn unique_objects<T>(
    objects: impl Iterator<Item = T>,
    limit: u32,
    guid: impl Fn(&T) -> u64,
) -> impl Iterator<Item = T> {
    let mut seen = std::collections::HashSet::new();
    objects
        .filter(move |go| seen.insert(guid(go)))
        .take(if limit == 0 {
            usize::MAX
        } else {
            limit as usize
        })
}

pub(super) fn activation_target(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    e: &SpellEffect,
) -> Option<crate::gameobject::GameObject> {
    use crate::condition::{Check, Party};
    use crate::game_gameobject;
    use crate::spell::tables::game_spell_script_target;
    let at = crate::world::position(ctx, caster);
    let rows = ctx.db.game_spell_script_target();
    let objects = ctx.db.game_gameobject();
    let candidates = rows
        .by_spell()
        .filter(spell.spell_id)
        .filter(|row| row.target_type == 0 && row.inverse_effect_mask & (1 << e.effect_index) == 0)
        .flat_map(|row| {
            objects
                .by_template_scope()
                .filter((row.target_entry, caster.map_id, caster.instance_id))
                .filter(move |go| {
                    !go.despawned
                        && Check::new(ctx)
                            .target(Party::Object(go.guid))
                            .source(Party::Unit(caster.guid))
                            .holds(row.condition_id)
                })
        });
    crate::gameobject::nearest_object(candidates, [at.x, at.y, at.z], spell.range_yd as f32)
}

pub(super) fn script_corpse(ctx: &ReducerContext, e: &SpellEffect, guid: u64) -> bool {
    use crate::spell::tables::game_spell_script_target;
    if !matches!(area_mode(ctx, e), 7 | 8) {
        return false;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.dead)
    else {
        return false;
    };
    let rows: Vec<_> = ctx
        .db
        .game_spell_script_target()
        .by_spell()
        .filter(e.spell_id)
        .collect();
    script_match(&rows, e.effect_index, &unit)
}

fn modified_area(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    e: &SpellEffect,
    hdr: &Spell,
    mode: u8,
) -> f32 {
    let radius = crate::spell::area_aura::cast_radius(ctx, caster, hdr, area_radius(e));
    radius + area_leeway(mode, caster.is_player(), caster.movement_flags)
}

pub(super) fn area_reach(ctx: &ReducerContext, unit: &WorldEntity, radius: f32) -> f32 {
    if crate::pvp::affecting_character(ctx, unit).is_some() {
        radius
    } else {
        radius + crate::combat::reach::combat_reach(ctx, unit)
    }
}

/// vmangos centres a damaging script area (targets 17 and 8) on the Spell's `spell_target_position`.
/// The import keeps only the 8. Spell 24593 has a position too, but its area is not at target 17
/// and does no damage.
fn stored_center(
    mode: u8,
    kind: u8,
    map: u32,
    stored: impl FnOnce() -> Option<SpellTargetPosition>,
) -> Option<(f32, f32, f32)> {
    if mode == 7 || !matches!(kind, E_DAMAGE | E_INSTAKILL) {
        return None;
    }
    stored()
        .filter(|at| at.map_id == map)
        .map(|at| (at.x, at.y, at.z))
}

/// `sight_from_dest` checks an area's line of sight from `dest`, as vmangos does from the trap
/// that casts a Hunter Trap's spell.
#[expect(
    clippy::too_many_lines,
    reason = "Keep implicit target selection together by target mode"
)]
pub(crate) fn select_targets(
    ctx: &ReducerContext,
    caster_guid: u64,
    explicit: u64,
    e: &SpellEffect,
    dest: Option<(f32, f32, f32)>,
    hdr: &Spell,
    selection: Selection,
) -> Vec<u64> {
    // A Ground Area reaches its units through its own pass: see `spell::ground_area`.
    if crate::spell::ground_area::places_area(e) {
        return Vec::new();
    }
    if e.spell_id == 6497 && e.effect_index == 0 {
        // Feed Sarilus Effect is the periodic heal cast by his servant.
        let entities = ctx.db.game_world_entity();
        let charmer = crate::spell::charm::held(ctx, caster_guid).map(|c| c.charmer_guid);
        return entities
            .guid()
            .find(caster_guid)
            .and_then(|caster| caster_master(charmer, caster.owner_guid))
            .and_then(|guid| entities.guid().find(guid))
            .filter(|master| !master.dead && !master.is_flying())
            .map(|master| master.guid)
            .into_iter()
            .collect();
    }
    // Tower Capture Test enumerates eligible players itself. Run that script
    // once, even when the imported friendly area contains several allies.
    if e.spell_id == 30882 && e.effect_index == 0 {
        return vec![caster_guid];
    }
    // Hand-authored fixtures and older packages have no implicit mode. Imported
    // effects always use the database rows, including an intentionally empty list.
    let legacy = super::scripted_effect::source_area(e.spell_id, e.effect_index);
    let mode = area_mode(ctx, e);
    if matches!(mode, 7 | 8) || (mode == 0 && legacy.is_some()) {
        use crate::spell::tables::game_spell_script_target;
        use lyracore_shared::spell::taxonomy::{E_SUMMON_HOSTILE, E_SUMMON_OBJECT};
        if mode == 8
            && (matches!(e.kind, E_SUMMON_HOSTILE | E_SUMMON_OBJECT)
                || (e.kind == E_SCRIPTED
                    && matches!(e.p1, 41 | 42 | 76 | 112)
                    && e.target == T_SELF))
        {
            return vec![caster_guid];
        }
        let Ok(caster) = crate::helpers::live_entity(ctx, caster_guid) else {
            return Vec::new();
        };
        let rows: Vec<_> = ctx
            .db
            .game_spell_script_target()
            .by_spell()
            .filter(e.spell_id)
            .collect();
        let source = crate::world::position(ctx, &caster);
        let origin = dest
            .filter(|_| selection.sight_from_dest)
            .unwrap_or(source.point());
        let mut center = source;
        let stored = stored_center(mode, e.kind, caster.map_id, || {
            ctx.db
                .game_spell_target_position()
                .spell_id()
                .find(e.spell_id)
        });
        (center.x, center.y, center.z) = if let Some(point) = stored {
            point
        } else if mode == 8 {
            dest.or_else(|| {
                ctx.db
                    .game_world_entity()
                    .guid()
                    .find(explicit)
                    .map(|unit| crate::world::position(ctx, &unit).point())
            })
            .unwrap_or(origin)
        } else {
            origin
        };
        let radius = modified_area(ctx, &caster, e, hdr, mode);
        let mut hits: Vec<_> = crate::helpers::area_candidates(
            ctx,
            caster.map_id,
            caster.instance_id,
            center.x,
            center.y,
            radius + lyracore_shared::spatial::GRID_CELL_SIZE,
        )
        .into_iter()
        .filter(|u| script_includes_caster(mode, u.guid == caster_guid))
        .filter(|u| {
            if !rows.is_empty() {
                return script_match(&rows, e.effect_index, u);
            }
            if mode == 0 {
                return !u.dead
                    && legacy
                        .is_some_and(|entries| entries.is_empty() || entries.contains(&u.entry));
            }
            mode == 7
                || (!u.dead
                    && if hdr.negative() {
                        crate::combat::spell_targetable(ctx, &caster, u, true)
                    } else {
                        crate::combat::flags_allow_help(ctx, &caster, u)
                    })
        })
        .filter(|u| {
            let at = crate::world::position(ctx, u);
            at.dist_sq(&center) <= area_reach(ctx, u, radius).powi(2)
                && !crate::combat::immune_to_area(ctx, u)
                && caster_sees(ctx, &caster, origin, u, at, hdr)
        })
        .map(|u| u.guid)
        .collect();
        hits.sort_unstable();
        return hits;
    }
    if e.target == lyracore_shared::spell::taxonomy::T_SCRIPTED {
        // Spell::SetTargetMap has no default unit for TRADE_SKILL (47).
        // A companion SKILL (118) selects the caster independently.
        if e.kind == E_SCRIPTED && e.p1 == 47 {
            return Vec::new();
        }
        if e.kind == A_FLAG && e.p1 == 86 {
            use crate::spell::tables::game_spell_script_target;
            let entries: Vec<_> = ctx
                .db
                .game_spell_script_target()
                .by_spell()
                .filter(e.spell_id)
                .filter(|row| {
                    row.target_type == 1 && row.inverse_effect_mask & (1 << e.effect_index) == 0
                })
                .map(|row| row.target_entry)
                .collect();
            return scripted_creature(ctx, caster_guid, explicit, &entries, hdr)
                .into_iter()
                .collect();
        }
        if matches!(e.kind, E_THREAT | E_INSTAKILL) {
            // Build 5875 TARGET_UNIT_SCRIPT_NEAR_CASTER. An absent row
            // (including Dirk's poison) selects nothing.
            return nearby_script_target(ctx, caster_guid, explicit, hdr)
                .into_iter()
                .collect();
        }
        // A targetless event runs once, with no unit passed to the script.
        // Raze Attack instead has a spell_script_target below.
        if crate::spell::send_event::targetless(e) {
            return vec![caster_guid];
        }
        // Both the heal and energize effects share the same scripted recipient.
        if let Some(entry) = crate::encounter::dungeons::scarlet_monastery::spell_target(e.spell_id)
        {
            return scripted_creature(ctx, caster_guid, explicit, &[entry], hdr)
                .into_iter()
                .collect();
        }
    }
    if e.effect_index == 0 && e.target == lyracore_shared::spell::taxonomy::T_SCRIPTED {
        let entries: &[u32] = match e.spell_id {
            8283 => &[4781],
            8593 => &[6172, 6177],
            14813 => &[9545, 9547, 9554, 14871, 14878, 15429],
            16032 => &[6557],
            9439 => &[2164],
            9712 => &[2726],
            10259 => &[7077, 7309],
            12347 => &[8442],             // Raze Attack (event 3124)
            12709 => &[6218, 6219, 6220], // Collecting Fallout
            14250 => &[crate::creatures::grark::ENTRY],
            15591 => &[9999], // Revive Ringo
            17536 => &[11218],
            17190 => &[10508], // Ras Frostwhisper
            23019 => &[12396], // Crystal Prison
            24322 | 24323 => &[14834],
            24731 => &[15218],
            24804 => &[14888],
            27892 | 27893 | 27928 | 27929 | 27935 | 27936 => &[16137], // Gothik anchors
            28032 => &[16136],
            28056 => &[16172],
            28281 | 28366 => &[16386],
            28326 => &[16136, 16172],
            28365 => &[16398],
            28367 => &[16401],
            32061 => &[17689, 17690, 17696, 17698],
            _ => &[],
        };
        if !entries.is_empty() {
            return scripted_creature(ctx, caster_guid, explicit, entries, hdr)
                .into_iter()
                .collect();
        }
    }
    // Intimidating Shout stuns the selected victim separately from its caster-centred fear.
    if e.spell_id == 5246 && e.effect_index != 0 {
        let mut nearby = enemies_around_caster(ctx, caster_guid, e, hdr, mode);
        nearby.retain(|&guid| guid != explicit);
        return nearby;
    }
    let one = if explicit == 0 { caster_guid } else { explicit };
    match e.target {
        T_SELF => vec![caster_guid],
        T_CASTER_PET => caster_pet_guid(ctx, caster_guid).into_iter().collect(),
        T_TARGET_ENEMY | T_TARGET_ALLY | T_TARGET_ANY => {
            selected_unit(ctx, caster_guid, one).into_iter().collect()
        }
        T_PARTY_AREA | T_RAID_AREA => {
            let Some(caster) = crate::pass::unit(ctx, caster_guid) else {
                return Vec::new();
            };
            let raid = e.target == T_RAID_AREA;
            let area = PartyArea {
                raid,
                radius: modified_area(ctx, &caster, e, hdr, mode),
                selected: caster.guid,
                by_level: selection.by_level,
            };
            party_area_targets(ctx, &caster, &area, hdr)
        }
        T_TARGET_SUBGROUP | T_CHAIN_ALLY | T_TARGET_GROUP_CLASS => {
            selected_unit_targets(ctx, caster_guid, one, e, hdr, selection)
        }
        T_CONE_ENEMY | T_AREA_ENEMY_AT_CASTER => {
            enemies_around_caster(ctx, caster_guid, e, hdr, mode)
        }
        T_AREA_ENEMY | T_AREA_ALLY | T_AREA_NOT_HOSTILE | T_CHAIN_ENEMY => {
            let Some(caster) = crate::pass::unit(ctx, caster_guid) else {
                return vec![one];
            };
            // Each step in Onyxia's directional breath has its own TARGET_LOCATION_DATABASE.
            let dest = if caster.map_id == 249 && caster.entry == 10184 && e.target == T_AREA_ENEMY
            {
                crate::spell::ground_area::target_position(ctx, e.spell_id, caster.map_id).or(dest)
            } else {
                dest
            };
            // vmangos gathers a chain with `IsWithinDistInMap`, which adds both bounding radii.
            const CHAIN_FROM_CASTER: u32 = 0x1000;
            let base_radius = modified_area(ctx, &caster, e, hdr, mode);
            let from_caster = mode == 15
                || (mode == 30 && !selection.sight_from_dest)
                || (e.target == T_CHAIN_ENEMY && hdr.attributes_ex_2 & CHAIN_FROM_CASTER != 0);
            let dest = dest.filter(|_| !from_caster && e.target != T_CHAIN_ENEMY);
            let mut anchor_radius = 0.0;
            let (a_map, a_inst, ax, ay, az) = if let Some((dx, dy, dz)) = dest {
                (caster.map_id, caster.instance_id, dx, dy, dz)
            } else {
                let anchor_guid =
                    if from_caster || mode == 30 || explicit == 0 || explicit == caster_guid {
                        caster_guid
                    } else {
                        explicit
                    };
                let Some(anchor) = crate::pass::unit(ctx, anchor_guid) else {
                    return vec![one];
                };
                let at = crate::world::position(ctx, &anchor);
                if e.target == T_CHAIN_ENEMY {
                    anchor_radius = crate::combat::reach::bounding_radius(ctx, &anchor);
                }
                (anchor.map_id, anchor.instance_id, at.x, at.y, at.z)
            };
            let radius = if e.target == T_CHAIN_ENEMY {
                crate::spell::area_aura::cast_radius(ctx, &caster, hdr, enemy_chain_reach(e, hdr))
            } else {
                crate::spell::grobbulus::poison_radius(ctx, caster_guid, e.spell_id, base_radius)
            };
            let want_enemy = matches!(e.target, T_AREA_ENEMY | T_CHAIN_ENEMY);
            let attack = want_enemy.then(|| crate::combat::AreaAttack::new(ctx, &caster));
            let seen_from = (e.target != T_CHAIN_ENEMY).then(|| match dest {
                Some(at) if selection.sight_from_dest => at,
                _ => crate::world::position(ctx, &caster).point(),
            });

            let units: Vec<_> = crate::helpers::area_candidates(
                ctx,
                a_map,
                a_inst,
                ax,
                ay,
                radius + lyracore_shared::spatial::GRID_CELL_SIZE,
            )
            .into_iter()
            .filter(|c| !c.dead)
            .filter(|c| {
                let at = crate::world::position(ctx, c);
                let (dx, dy, dz) = (at.x - ax, at.y - ay, at.z - az);
                let d2 = dx * dx + dy * dy + dz * dz;
                let reach_sq = if e.target == T_CHAIN_ENEMY {
                    (radius + anchor_radius + crate::combat::reach::bounding_radius(ctx, c)).powi(2)
                } else {
                    area_reach(ctx, c, radius).powi(2)
                };
                if d2 > reach_sq
                    || inside_shadow_storm(e.spell_id, d2, || {
                        crate::combat::reach::bounding_radius(ctx, &caster)
                            + crate::combat::reach::bounding_radius(ctx, c)
                    })
                    || !cannon_target_allowed(e.spell_id, c.is_player(), || {
                        crate::pvp::affecting_character(ctx, c).is_some()
                    })
                {
                    return false;
                }
                if !want_enemy
                    && (!crate::combat::flags_allow_help(ctx, &caster, c)
                        || crate::combat::immune_to_area(ctx, c))
                {
                    return false;
                }
                let (harmed, helped) = if let Some(attack) = &attack {
                    let visible = e.target != T_CHAIN_ENEMY
                        || (c.detectable_at(crate::time::now_ms(ctx))
                            && !crate::aoi::hidden_from_viewers(ctx, c)
                            && crate::aoi::AoiViewer::of(ctx, &caster)
                                .sees_entity(ctx, &crate::aoi::Subject::of(c)));
                    (visible && attack.may_harm(c, false), false)
                } else {
                    let helped = if e.target == T_AREA_NOT_HOSTILE && mode != 30 {
                        crate::combat::may_help(ctx, &caster, c)
                    } else {
                        crate::combat::area_may_help(ctx, &caster, c)
                    };
                    (false, helped)
                };
                aoe_keep(
                    d2,
                    reach_sq,
                    want_enemy,
                    c.guid == caster_guid,
                    harmed,
                    helped,
                ) && seen_from.is_none_or(|from| caster_sees(ctx, &caster, from, c, at, hdr))
            })
            .collect();

            if e.target == T_CHAIN_ENEMY {
                let Some(first) = selected_unit(ctx, caster_guid, explicit)
                    .filter(|&first| first != caster_guid)
                    .and_then(|first| crate::pass::unit(ctx, first))
                else {
                    return Vec::new();
                };
                return enemy_chain_targets(ctx, &first, &units, e, hdr);
            }
            let mut hits: Vec<u64> = units.iter().map(|c| c.guid).collect();
            // Missing faction data can make the caster appear unfriendly to itself.
            if !want_enemy
                && !hits.contains(&caster_guid)
                && crate::combat::flags_allow_help(ctx, &caster, &caster)
            {
                hits.push(caster_guid);
            }
            hits.sort_unstable();
            // Falling back to the explicit target on an empty enemy AoE would damage the caster.
            hits
        }
        _ => vec![one],
    }
}

// vmangos `SpellMgr::GetSpellCone` for a spell without a `spell_cone` row.
const DEFAULT_CONE_DEGREES: i16 = 60;

/// vmangos `FillAreaTargets` with `PUSH_IN_CONE` (targets 24 and 54) or `PUSH_SELF_CENTER` (36).
fn enemies_around_caster(
    ctx: &ReducerContext,
    caster_guid: u64,
    e: &SpellEffect,
    hdr: &Spell,
    mode: u8,
) -> Vec<u64> {
    let Some(caster) = crate::pass::unit(ctx, caster_guid) else {
        return Vec::new();
    };
    let from = crate::world::Position::for_cast(ctx, &caster);
    let radius = modified_area(ctx, &caster, e, hdr, mode);
    let cone = (e.target == T_CONE_ENEMY).then(|| {
        ctx.db
            .game_spell_cone()
            .spell_id()
            .find(hdr.spell_id)
            .map_or((DEFAULT_CONE_DEGREES, 0), |cone| {
                (cone.cone_degrees, cone.turn_degrees)
            })
    });
    let attack = crate::combat::AreaAttack::new(ctx, &caster);
    let mut hits: Vec<_> = crate::helpers::area_candidates(
        ctx,
        caster.map_id,
        caster.instance_id,
        from.x,
        from.y,
        radius + lyracore_shared::spatial::GRID_CELL_SIZE,
    )
    .into_iter()
    .filter(|unit| !unit.dead && unit.guid != caster_guid)
    .filter(|unit| {
        let at = crate::world::position(ctx, unit);
        from.dist_sq(&at) <= area_reach(ctx, unit, radius).powi(2)
            && cone.is_none_or(|(degrees, turn)| {
                let facing = from.orientation + f32::from(turn).to_radians();
                in_cone(facing, (at.x - from.x, at.y - from.y), degrees)
            })
            && attack.may_harm(unit, e.target == T_AREA_ENEMY_AT_CASTER)
            && caster_sees(ctx, &caster, from.point(), unit, at, hdr)
    })
    .map(|unit| unit.guid)
    .collect();
    hits.sort_unstable();
    hits
}

/// vmangos `PUSH_IN_CONE`: a positive width is centred ahead of the caster, a negative one behind.
fn in_cone(orientation: f32, (dx, dy): (f32, f32), degrees: i16) -> bool {
    let arc = f32::from(degrees).to_radians();
    match degrees.signum() {
        1 => crate::geometry::in_arc(orientation, (dx, dy), arc),
        -1 => !crate::geometry::in_arc(orientation, (dx, dy), std::f32::consts::TAU + arc),
        _ => false,
    }
}

/// vmangos `SpellNotifierCreatureAndPlayer`: an area reaches only a unit its caster sees.
fn caster_sees(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    from: (f32, f32, f32),
    unit: &WorldEntity,
    at: crate::world::Position,
    hdr: &Spell,
) -> bool {
    unit.guid == caster.guid
        || hdr.attributes_ex_2 & SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT != 0
        || crate::nav::unit_los(ctx, caster, from, unit.guid, at.point())
}

/// The units past `victim` that a firing queued strike's target 6 chain reaches, in jump order.
pub(crate) fn queued_strike_chain(
    ctx: &ReducerContext,
    attacker_guid: u64,
    victim_guid: u64,
    strike: &Spell,
) -> Vec<u64> {
    // The importer keeps a queued strike at T_TARGET_ENEMY; its row still carries the chain.
    let Some(chain) = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&strike.spell_id)
        .find(|e| e.kind == E_NEXT_SWING && e.chain_targets > 1)
    else {
        return Vec::new();
    };
    let chain = SpellEffect {
        target: T_CHAIN_ENEMY,
        chain_targets: crate::spell::spell_modifier::jump_targets(
            ctx,
            attacker_guid,
            strike,
            chain.chain_targets,
        ),
        ..chain
    };
    select_targets(
        ctx,
        attacker_guid,
        victim_guid,
        &chain,
        None,
        strike,
        Selection::default(),
    )
    .into_iter()
    .filter(|&unit| unit != victim_guid)
    .collect()
}

/// The caster's live pet, which vmangos target 5 reaches.
fn caster_pet_guid(ctx: &ReducerContext, caster_guid: u64) -> Option<u64> {
    let caster = ctx.db.game_world_entity().guid().find(caster_guid)?;
    crate::creatures::caster_pet(ctx, &caster)
        .filter(|pet| !pet.dead)
        .map(|pet| pet.guid)
}

/// The cast's selected unit, unless it rides a taxi.
fn selected_unit(ctx: &ReducerContext, caster_guid: u64, selected: u64) -> Option<u64> {
    let flying = selected != caster_guid
        && crate::pass::unit(ctx, selected).is_some_and(|target| target.is_flying());
    (!flying).then_some(selected)
}

/// vmangos `SetTargetMap` targets 37, 45 and 61: units gathered around the selected unit.
fn selected_unit_targets(
    ctx: &ReducerContext,
    caster_guid: u64,
    one: u64,
    e: &SpellEffect,
    hdr: &Spell,
    selection: Selection,
) -> Vec<u64> {
    let entities = ctx.db.game_world_entity();
    let (Some(caster), Some(selected)) = (
        entities.guid().find(caster_guid),
        selected_unit(ctx, caster_guid, one).and_then(|guid| entities.guid().find(guid)),
    ) else {
        return Vec::new();
    };
    match e.target {
        T_TARGET_SUBGROUP => {
            let area = PartyArea {
                raid: false,
                radius: selected_unit_radius(e, hdr),
                selected: selected.guid,
                by_level: selection.by_level,
            };
            subgroup_targets(ctx, &caster, &selected, &area, hdr)
        }
        T_CHAIN_ALLY => friendly_chain_targets(ctx, &caster, &selected, e, hdr),
        _ => group_class_targets(ctx, &caster, &selected, selected_unit_radius(e, hdr))
            .into_iter()
            .filter(|&guid| {
                entities.guid().find(guid).is_some_and(|unit| {
                    helps_by_check_target(
                        ctx,
                        &caster,
                        &unit,
                        selected.guid,
                        selection.by_level,
                        hdr,
                    )
                })
            })
            .collect(),
    }
}

/// vmangos `SetTargetMap`: the effect's radius, else the spell's maximum range.
fn selected_unit_radius(e: &SpellEffect, hdr: &Spell) -> f32 {
    if e.radius_yd > 0.0 {
        e.radius_yd
    } else {
        hdr.range_yd as f32
    }
}

// WorldObject::IsWithinDistInMap uses both bounding radii and a strict 3D limit.
fn within_group_spell(
    ctx: &ReducerContext,
    center: &WorldEntity,
    unit: &WorldEntity,
    radius: f32,
) -> bool {
    use crate::combat::reach::bounding_radius;
    crate::helpers::in_same_partition(unit, center.map_id, center.instance_id)
        && group_spell_reaches(
            crate::world::distance_sq(ctx, center, unit),
            radius,
            bounding_radius(ctx, center),
            bounding_radius(ctx, unit),
        )
}

fn group_spell_reaches(distance_sq: f32, radius: f32, center: f32, unit: f32) -> bool {
    let limit = radius + (center + unit);
    distance_sq < limit * limit
}

/// vmangos `SetTargetMap` target 37, `TARGET_UNIT_FRIEND_AND_PARTY`. An owned caster takes itself
/// and its owner's Subgroup, measured from the owner. A Character takes the Subgroup of the
/// Character it selected, or of its selected pet's owner, measured from that Character. Without
/// a Group, an owned caster takes its owner in range, and a Character the selected Character and
/// that Character's pet in range of the caster.
fn subgroup_targets(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    selected: &WorldEntity,
    area: &PartyArea,
    hdr: &Spell,
) -> Vec<u64> {
    let entities = ctx.db.game_world_entity();
    let owner = Some(caster.owner_guid)
        .filter(|&guid| guid != 0)
        .and_then(|guid| entities.guid().find(guid));
    let center_guid = match &owner {
        Some(owner) if owner.is_player() => Some(owner.guid),
        None if caster.is_player() && selected.is_player() => Some(selected.guid),
        None if caster.is_player() && crate::creatures::pet_power::is_character_pet(selected) => {
            Some(selected.owner_guid)
        }
        _ => None,
    };
    let center = center_guid.and_then(|guid| entities.guid().find(guid));
    let within =
        |from: &WorldEntity, unit: &WorldEntity| within_group_spell(ctx, from, unit, area.radius);
    let helps = |unit: &WorldEntity| {
        !unit.dead && helps_by_check_target(ctx, caster, unit, area.selected, area.by_level, hdr)
    };
    let mut hits: Vec<u64> = owner.iter().map(|_| caster.guid).collect();
    let group = center
        .as_ref()
        .and_then(|center| crate::group::active_group_of(ctx, center.guid));
    match (center, group) {
        (Some(center), Some(own)) => {
            let subgroup = crate::group::raid_slot_of(&own).subgroup();
            for member in crate::group::members_of(ctx, own.group_id)
                .into_iter()
                .filter(|m| crate::group::raid_slot_of(m).subgroup() == subgroup)
                .filter_map(|m| entities.guid().find(m.character_guid))
            {
                if member.level + 10 < u32::from(hdr.spell_level)
                    || crate::combat::reaction_to(ctx, caster, &member) <= 1
                {
                    continue;
                }
                let pet = crate::creatures::pet_of(ctx, member.guid);
                for unit in std::iter::once(member).chain(pet) {
                    if within(&center, &unit) && (unit.guid == caster.guid || helps(&unit)) {
                        hits.push(unit.guid);
                    }
                }
            }
        }
        (_, None) if owner.is_some() => {
            if let Some(owner) = owner.filter(|owner| within(caster, owner) && helps(owner)) {
                hits.push(owner.guid);
            }
        }
        (Some(center), None) => {
            let pet = crate::creatures::pet_of(ctx, center.guid);
            if helps(&center) || center.guid == caster.guid {
                hits.push(center.guid);
            }
            if let Some(pet) = pet.filter(|pet| within(caster, pet) && helps(pet)) {
                hits.push(pet.guid);
            }
        }
        _ => {}
    }
    let mut seen = std::collections::HashSet::new();
    hits.retain(|guid| seen.insert(*guid));
    hits
}

pub(super) fn area_radius(e: &SpellEffect) -> f32 {
    if e.radius_yd > 0.0 {
        e.radius_yd
    } else {
        MELEE_PBAOE_RADIUS_YD
    }
}

/// vmangos `FillRaidOrPartyTargets`: the caster's Subgroup or raid and their pets near it.
fn party_area_targets(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    area: &PartyArea,
    hdr: &Spell,
) -> Vec<u64> {
    let center = caster;
    // vmangos `GetCharmerOrOwnerPlayerOrPlayerItself`, else `GetCharmerOrOwnerOrSelf`.
    let master = crate::pvp::affecting_character(ctx, center).map_or(
        if center.owner_guid != 0 {
            center.owner_guid
        } else {
            center.guid
        },
        |character| character.guid,
    );
    let group = crate::group::active_group_of(ctx, master);
    let members: Vec<u64> = match &group {
        Some(own) => {
            let subgroup = crate::group::raid_slot_of(own).subgroup();
            crate::group::members_of(ctx, own.group_id)
                .into_iter()
                .filter(|m| area.raid || crate::group::raid_slot_of(m).subgroup() == subgroup)
                .map(|m| m.character_guid)
                .collect()
        }
        None => vec![master],
    };
    let entities = ctx.db.game_world_entity();
    let mut hits = Vec::new();
    for member in members
        .into_iter()
        .filter_map(|guid| entities.guid().find(guid))
    {
        // vmangos `FillRaidOrPartyTargets` passes over a member more than ten levels below the
        // spell, and its pet with it.
        if group.is_some() && member.level + 10 < u32::from(hdr.spell_level) {
            continue;
        }
        if crate::combat::reaction_to(ctx, caster, &member) <= 1 {
            continue;
        }
        let pet = crate::creatures::pet_of(ctx, member.guid);
        for unit in std::iter::once(member).chain(pet) {
            let reached = if unit.guid == caster.guid {
                !area.raid
            } else {
                !unit.dead
                    && within_group_spell(ctx, center, &unit, area.radius)
                    && helps_by_check_target(ctx, caster, &unit, area.selected, area.by_level, hdr)
            };
            if reached {
                hits.push(unit.guid);
            }
        }
    }
    hits
}

/// How a cast picks its units beyond its effect's target kind.
#[derive(Clone, Copy, Default)]
pub(crate) struct Selection {
    /// Checks an area's line of sight from its destination, as vmangos does from a trap.
    pub(crate) sight_from_dest: bool,
    /// A cast neither triggered nor from an item, so a Character's helpful spell passes over a
    /// unit whose level takes another rank.
    pub(crate) by_level: bool,
}

/// A party, raid or Subgroup area around a unit.
struct PartyArea {
    raid: bool,
    radius: f32,
    /// The cast's selected unit, which vmangos never passes over for its rank.
    selected: u64,
    by_level: bool,
}

/// vmangos `Spell::CheckTarget` for a helpful spell on a unit other than its caster: a
/// Character's cast passes over a unit other than the selected one whose level takes another
/// rank.
fn helps_by_check_target(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    unit: &WorldEntity,
    selected: u64,
    by_level: bool,
    hdr: &Spell,
) -> bool {
    if !hdr.negative() && !crate::combat::flags_allow_help(ctx, caster, unit) {
        return false;
    }
    if unit.guid == caster.guid || hdr.negative() {
        return true;
    }
    if by_level
        && caster.is_player()
        && unit.guid != selected
        && takes_another_rank(ctx, hdr, unit.level)
    {
        return false;
    }
    crate::combat::engage::pvp_permits_help(ctx, caster, unit)
}

/// vmangos `SelectAuraRankForLevel` picks a lower rank than `hdr` for a unit of `level`: a ranked
/// spell that is not passive and gives an Aura, more than ten levels above the unit.
fn takes_another_rank(ctx: &ReducerContext, hdr: &Spell, level: u32) -> bool {
    level + 10 < u32::from(hdr.spell_level)
        && hdr.attributes & crate::spell::SPELL_ATTR_PASSIVE == 0
        && ctx
            .db
            .game_spell_chain()
            .spell_id()
            .find(hdr.spell_id)
            .is_some()
        && ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(&hdr.spell_id)
            .any(|effect| effect.kind & lyracore_shared::spell::taxonomy::KIND_AURA_BIT != 0)
}

/// vmangos target 61: the selected Character's Group members of its class, or that unit alone.
fn group_class_targets(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    selected: &WorldEntity,
    radius: f32,
) -> Vec<u64> {
    let Some(group_id) = character_group(ctx, selected) else {
        return vec![selected.guid];
    };
    let entities = ctx.db.game_world_entity();
    crate::group::members_of(ctx, group_id)
        .into_iter()
        .filter_map(|member| entities.guid().find(member.character_guid))
        .filter(|member| {
            !member.dead
                && member.class() == selected.class()
                && within_group_spell(ctx, selected, member, radius)
                && crate::combat::relation(ctx, caster, member) != crate::combat::Relation::Hostile
        })
        .map(|member| member.guid)
        .collect()
}

fn character_group(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
    if !unit.is_player() {
        return None;
    }
    crate::group::active_group_of(ctx, unit.guid).map(|member| member.group_id)
}

/// vmangos target 45: the selected unit, then the injured friendly units by `ChainHealingOrder`.
fn friendly_chain_targets(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    selected: &WorldEntity,
    e: &SpellEffect,
    hdr: &Spell,
) -> Vec<u64> {
    let count = chain_length(e.chain_targets);
    if count == 1 {
        return vec![selected.guid];
    }
    // vmangos gathers jumps within this reach of the caster, not of the target.
    let reach = selected_unit_radius(e, hdr) + count as f32 * CHAIN_JUMP_YD;
    let link = |unit: &WorldEntity| ChainUnit {
        guid: unit.guid,
        at: crate::world::position(ctx, unit).point(),
        radius: crate::combat::reach::bounding_radius(ctx, unit),
        group: character_group(ctx, unit),
        missing_health: i64::from(unit.max_health.saturating_sub(unit.health)),
        player: unit.is_player(),
    };
    let caster_at = crate::world::position(ctx, caster);
    let injured: Vec<ChainUnit> = crate::helpers::area_candidates(
        ctx,
        caster.map_id,
        caster.instance_id,
        caster_at.x,
        caster_at.y,
        reach,
    )
    .into_iter()
    .filter(|c| {
        !c.dead
            && c.health < c.max_health
            && crate::world::position(ctx, c).dist_sq(&caster_at) <= reach * reach
            && (c.guid == caster.guid
                || (crate::combat::may_help(ctx, caster, c)
                    && crate::combat::area_may_help(ctx, caster, c)))
    })
    .map(|c| link(&c))
    .collect();
    let checks_los = hdr.attributes_ex_2 & SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT == 0;
    let sees = |from: &ChainUnit, to: &ChainUnit| !checks_los || from.sees(ctx, to);
    chain_jumps(link(selected), injured, count, sees, chain_healing_rank)
}

/// vmangos target 6 gathers within `radius` for a melee spell, else `radius` plus 10 yd a jump.
fn enemy_chain_reach(e: &SpellEffect, hdr: &Spell) -> f32 {
    let radius = selected_unit_radius(e, hdr);
    if hdr.damage_class == crate::spell::proc::DAMAGE_CLASS_MELEE {
        radius
    } else {
        radius + chain_length(e.chain_targets) as f32 * CHAIN_JUMP_YD
    }
}

/// vmangos target 6: the selected unit, then the nearest units it and each link can see.
fn enemy_chain_targets(
    ctx: &ReducerContext,
    first: &WorldEntity,
    units: &[std::rc::Rc<WorldEntity>],
    e: &SpellEffect,
    hdr: &Spell,
) -> Vec<u64> {
    let link = |unit: &WorldEntity| ChainUnit {
        player: unit.is_player(),
        radius: crate::combat::reach::bounding_radius(ctx, unit),
        ..ChainUnit::at(unit.guid, crate::world::position(ctx, unit).point())
    };
    let checks_los = hdr.attributes_ex_2 & SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT == 0;
    let only_players = hdr.attributes_ex_3 & SPELL_ATTR_EX3_ONLY_ON_PLAYER != 0;
    let may_jump = |from: &ChainUnit, to: &ChainUnit| {
        chain_may_jump(to, only_players, || !checks_los || from.sees(ctx, to))
    };
    chain_jumps(
        link(first),
        units.iter().map(|unit| link(unit)).collect(),
        chain_length(e.chain_targets),
        may_jump,
        chain_distance_sq,
    )
}

fn chain_may_jump(to: &ChainUnit, only_players: bool, sees: impl FnOnce() -> bool) -> bool {
    (!only_players || to.player) && sees()
}

/// One unit a chain may jump to; `group` is a Character's Group.
#[derive(Clone, Copy)]
struct ChainUnit {
    guid: u64,
    at: (f32, f32, f32),
    /// vmangos `GetObjectBoundingRadius`, which each jump's reach adds.
    radius: f32,
    group: Option<u64>,
    missing_health: i64,
    player: bool,
}

impl ChainUnit {
    fn sees(&self, ctx: &ReducerContext, to: &Self) -> bool {
        crate::pass::unit(ctx, self.guid)
            .is_some_and(|source| crate::nav::unit_los(ctx, &source, self.at, to.guid, to.at))
    }

    fn at(guid: u64, at: (f32, f32, f32)) -> Self {
        Self {
            guid,
            at,
            radius: 0.0,
            group: None,
            missing_health: 0,
            player: false,
        }
    }
}

/// vmangos `IsWithinDist`: a jump reaches `CHAIN_JUMP_YD` past both units' bounding radii.
fn within_jump(from: &ChainUnit, to: &ChainUnit) -> bool {
    let reach = CHAIN_JUMP_YD + from.radius + to.radius;
    chain_distance_sq(from, to) <= reach * reach
}

/// vmangos `ChainHealingHash`: the last unit's Group first, then the most injured first.
fn chain_healing_rank(last: &ChainUnit, next: &ChainUnit) -> i64 {
    let same_group = last.group.is_some() && last.group == next.group;
    let tier = if same_group { 20_000 } else { 40_000 };
    tier - next.missing_health
}

fn chain_distance_sq(from: &ChainUnit, to: &ChainUnit) -> f32 {
    (to.at.0 - from.at.0).powi(2) + (to.at.1 - from.at.1).powi(2) + (to.at.2 - from.at.2).powi(2)
}

// vmangos CHAIN_SPELL_JUMP_RADIUS: a chain jumps at most this far from the last unit it hit.
const CHAIN_JUMP_YD: f32 = 10.0;

/// vmangos `EffectChainTarget` 0 or 1 hits the cast's target alone.
fn chain_length(chain_targets: u8) -> usize {
    usize::from(chain_targets.max(1))
}

/// vmangos `SetTargetMap` for a chain: the cast's target, then each time the first unit by `order`.
fn chain_jumps<K: PartialOrd>(
    first: ChainUnit,
    mut units: Vec<ChainUnit>,
    count: usize,
    may_jump: impl Fn(&ChainUnit, &ChainUnit) -> bool,
    order: impl Fn(&ChainUnit, &ChainUnit) -> K,
) -> Vec<u64> {
    units.retain(|unit| unit.guid != first.guid);
    let mut chain = vec![first.guid];
    let mut last = first;
    while chain.len() < count {
        let mut in_reach: Vec<(usize, K)> = units
            .iter()
            .enumerate()
            .filter(|&(_, unit)| within_jump(&last, unit))
            .map(|(i, unit)| (i, order(&last, unit)))
            .collect();
        in_reach.sort_unstable_by(|a, b| {
            a.1.partial_cmp(&b.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(units[a.0].guid.cmp(&units[b.0].guid))
        });
        let next = in_reach
            .into_iter()
            .find(|&(i, _)| may_jump(&last, &units[i]));
        let Some((next, _)) = next else {
            break;
        };
        last = units.remove(next);
        chain.push(last.guid);
    }
    chain
}

// EffectEnchantHeldItem selects each recipient's main hand, even for a totem pulse.
fn enchant_held_item(
    ctx: &ReducerContext,
    e: &SpellEffect,
    caster: u64,
    recipient: u64,
    duration_ms: u32,
) {
    if !ctx
        .db
        .game_world_entity()
        .guid()
        .find(recipient)
        .is_some_and(|unit| unit.is_player())
    {
        return;
    }
    let Some(item) = crate::items::item_in_slot(ctx, recipient, crate::items::equip_slot::MAINHAND)
    else {
        return;
    };
    let enchant_id = e.p0.max(0) as u32;
    let existing = crate::items::temporary_enchant_id(ctx, item.guid);
    if (existing != 0 && existing != enchant_id) || !crate::items::is_known_enchant(ctx, enchant_id)
    {
        return;
    }
    let duration = match (e.base_points, duration_ms) {
        (0, 0) => 10_000,
        (0, ms) => ms,
        (seconds, _) => (seconds as u32).saturating_mul(1000),
    };
    crate::items::temporary_enchantment::enchant_from(
        ctx, caster, &item, e.spell_id, enchant_id, duration,
    );
}

fn enchant_item_temporarily(
    ctx: &ReducerContext,
    e: &SpellEffect,
    caster_guid: u64,
    item_target: Option<u64>,
    seconds: i32,
) {
    let Some(item) = item_target
        .and_then(|guid| ctx.db.game_item_instance().guid().find(guid))
        .filter(|item| item.owner_guid == caster_guid)
    else {
        log::info!(
            "spell {} temporary enchantment has no item target",
            e.spell_id
        );
        return;
    };
    let enchant_id = e.p0.max(0) as u32;
    if !crate::items::is_known_enchant(ctx, enchant_id) {
        log::info!(
            "spell {} names unknown temporary enchantment {enchant_id}",
            e.spell_id
        );
        return;
    }
    let duration_ms = u32::try_from(seconds).unwrap_or(0).saturating_mul(1000);
    crate::items::enchant_item_temporarily(ctx, &item, e.spell_id, enchant_id, duration_ms);
}

// SpellAuraHolder starts these trinket buffs at the template's full stack count.
fn initial_stacks(spell: u32, max_stacks: u8) -> u8 {
    match spell {
        24575 | 24659 | 24662 | 26464 => max_stacks.max(1),
        _ => 1,
    }
}

fn keeps_tick(spell: u32, max_stacks: u8, period: u32, old_period: u32, due: i64) -> bool {
    (max_stacks > 1 || immediate_periodic(spell)) && period == old_period && due != 0
}

fn stack_amount(
    old: i32,
    incoming: i32,
    changed: bool,
    other_caster: bool,
    recalculate: impl FnOnce() -> Option<i32>,
) -> i32 {
    if !other_caster {
        incoming
    } else if changed {
        recalculate().unwrap_or(old)
    } else {
        old
    }
}

fn next_stacks(current: u8, max_stacks: u8) -> u8 {
    current.max(1).saturating_add(1).min(max_stacks.max(1))
}

pub(crate) fn aura_has_visible_slot(
    ctx: &ReducerContext,
    header: &Spell,
    caster_guid: u64,
    target_guid: u64,
) -> bool {
    use lyracore_shared::spell::taxonomy::CAST_FLAG_AREA_AURA;

    if !header.equip_passive() {
        return true;
    }
    if header.cast_flags & CAST_FLAG_AREA_AURA != 0 {
        if caster_guid != target_guid {
            return true;
        }
    } else if header.visual_id != 0 {
        return true;
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(caster_guid)
        .is_some_and(|caster| caster.owner_guid != 0 && crate::combat::is_totem(ctx, &caster))
}

/// vmangos `SpellAuraHolder::SetAuraFlag`: the bit of this row's effect index, and cancelable on a
/// positive Aura without `SPELL_ATTR_NO_AURA_CANCEL`. The client slot joins the bits of its rows.
pub(crate) fn aura_flags(hdr: &Spell, effect_index: u8) -> u8 {
    const CANCELABLE: u8 = 0x01;
    const NO_AURA_CANCEL: u32 = 0x8000_0000;
    let effect = match effect_index {
        0 => 0x08,
        1 => 0x04,
        2 => 0x02,
        _ => 0,
    };
    let cancelable = !hdr.negative() && hdr.attributes & NO_AURA_CANCEL == 0;
    effect | if cancelable { CANCELABLE } else { 0 }
}

// The 1.12 client chooses buff or debuff frames by slot index rather than aura flags.
fn pick_aura_slot(
    existing: &[(u8, u32)],
    spell_id: u32,
    is_negative: bool,
    buff_slot_count: u8,
    slot_count: u8,
) -> Option<u8> {
    let mut range = if is_negative {
        buff_slot_count..slot_count
    } else {
        0..buff_slot_count
    };
    if let Some(&(slot, _)) = existing
        .iter()
        .find(|(slot, sp)| *sp == spell_id && range.contains(slot))
    {
        return Some(slot);
    }
    range.find(|s| !existing.iter().any(|(es, _)| es == s))
}

// vmangos GetSpellSpecific and IsSingleFromSpellSpecificPerTarget.
// Always-on item tracking (e.g. 4152) is not a selected tracker.
fn selected_tracker(spell: &Spell) -> bool {
    const ALLOW_WHILE_MOUNTED: u32 = 0x0100_0000;
    const NO_AUTOCAST_AI: u32 = 0x0002_0000;
    spell.attributes & ALLOW_WHILE_MOUNTED != 0 || spell.attributes_ex & NO_AUTOCAST_AI != 0
}

fn tracking_effect(kind: u8, source: i32) -> bool {
    kind == crate::spell::A_FLAG && matches!(source, 44 | 45 | 151)
}

#[test]
fn only_selected_creature_resource_and_hidden_trackers_exclude_each_other() {
    let mut spell = Spell::blank(4152, "Detect Gems");
    spell.attributes = 262208;
    spell.attributes_ex = 268435456;
    assert!(!selected_tracker(&spell));
    spell.attributes = 151257104;
    assert!(selected_tracker(&spell));
    spell.attributes = 0;
    spell.attributes_ex = 0x20000;
    assert!(selected_tracker(&spell));
    for source in [44, 45, 151] {
        assert!(tracking_effect(crate::spell::A_FLAG, source));
    }
    assert!(!tracking_effect(crate::spell::A_FLAG, 17));
}

fn displace_auras(
    ctx: &ReducerContext,
    target_guid: u64,
    spell_ids: &std::collections::HashSet<u32>,
) {
    if spell_ids.is_empty() {
        return;
    }
    let auras = ctx.db.game_aura();
    let displaced = auras
        .by_target()
        .filter(&target_guid)
        .filter(|a| spell_ids.contains(&a.spell_id))
        .collect();
    shed_auras(ctx, displaced);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn aura_apply(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    caster_guid: u64,
    target_guid: u64,
    cast_target_guid: u64,
    level: u8,
    points: i32,
    source_item: u64,
) {
    let amount = aura_points(ctx, e, hdr, caster_guid, target_guid, points);
    aura_apply_amount(
        ctx,
        e,
        hdr,
        caster_guid,
        target_guid,
        cast_target_guid,
        level,
        amount,
        source_item,
        (false, false),
        None,
    );
}

/// As `aura_apply`, with `amount` already the Aura's final amount, which no scaling converts again.
#[allow(clippy::too_many_arguments)]
pub(crate) fn aura_apply_amount(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    caster_guid: u64,
    target_guid: u64,
    cast_target_guid: u64,
    level: u8,
    amount: i32,
    source_item: u64,
    (triggered, aura_triggered): (bool, bool),
    dr: Option<stacking::DrHit>,
) {
    let points = crate::spell::area_aura::own_points(ctx, hdr, caster_guid, target_guid, amount);
    let duration_ms = if hdr.cast_flags & CAST_FLAG_COMBO_FINISHER != 0 {
        let combo = crate::combo::held_points(ctx, caster_guid);
        crate::combo::finisher_duration_ms(hdr.duration_ms, hdr.max_duration_ms, combo)
    } else {
        hdr.duration_ms
    };

    let duration_ms =
        crate::spell::spell_modifier::aura_duration(ctx, caster_guid, hdr, duration_ms);
    let duration_ms = match dr {
        Some(hit) => {
            let Some(ms) = hit.duration(duration_ms) else {
                return;
            };
            ms
        }
        None => duration_ms,
    };
    let expires = aura_expiry(ctx, duration_ms);
    let placement = AuraPlacement {
        caster_guid,
        target_guid,
        cast_target_guid,
        level,
        points,
        source_item,
        expires,
        relays_overflow: true,
        triggered,
        aura_triggered,
    };
    place_aura_with_dr(ctx, e, hdr, &placement, dr, false);
}

fn aura_expiry(ctx: &ReducerContext, duration_ms: u32) -> Timestamp {
    let now = crate::time::now(ctx);
    // DBC duration -1 imports as u32::MAX; i64::MAX is the permanent expiry.
    if duration_ms == u32::MAX {
        Timestamp::from_micros_since_unix_epoch(i64::MAX)
    } else {
        now.checked_add(TimeDuration::from_micros((duration_ms as i64) * 1000))
            .unwrap_or(now)
    }
}

fn garrote_damage(family: u8, mask: u64, points: i32, attack_power: impl FnOnce() -> f32) -> f32 {
    if family == lyracore_shared::spell::taxonomy::SPELL_FAMILY_ROGUE && mask & 0x100 != 0 {
        points as f32 + attack_power() * 0.03
    } else {
        points as f32
    }
}

#[test]
fn garrote_adds_three_percent_attack_power_without_changing_rupture() {
    assert_eq!(garrote_damage(8, 0x100, 20, || 350.), 30.5);
    assert_eq!(garrote_damage(8, 0x100000, 20, || 350.), 20.);
    assert_eq!(garrote_damage(3, 0x100, 20, || 350.), 20.);
}

/// An Aura's amount after its source-specific scaling, before any duration or placement rule.
pub(crate) fn aura_points(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    caster_guid: u64,
    target_guid: u64,
    points: i32,
) -> i32 {
    if e.spell_id == 13493 && e.kind == A_PERIODIC_DAMAGE {
        return 100 + crate::spell::rolls::integer_roll(ctx, caster_guid, 400) as i32;
    }
    let points =
        super::judgement::light_bonus_points(ctx, hdr, e.effect_index, caster_guid, points);
    let points = if e.p0_kind == lyracore_shared::spell::taxonomy::P_COMBAT_PERCENT {
        points.saturating_mul(100)
    } else {
        points
    };
    let points = if e.p0_kind == P_PCT_MAX_POWER {
        let max_power = ctx
            .db
            .game_world_entity()
            .guid()
            .find(caster_guid)
            .map(|c| c.max_power)
            .unwrap_or(0);
        ((max_power as i64) * (points as i64) / 100) as i32
    } else {
        points
    };
    if e.kind == lyracore_shared::spell::taxonomy::A_REFLECT_SCHOOL {
        // HandleReflectSpellsSchool snapshots the ward talent when the aura is applied.
        return crate::spell::spell_modified_value(
            ctx,
            caster_guid,
            lyracore_shared::spell::taxonomy::SPELLMOD_OP_RESIST_MISS_CHANCE,
            hdr,
            points.max(0) as u32,
        ) as i32;
    }
    // SpellDamageBonusDone skips Ignite because its triggering crit already includes caster bonuses.
    if hdr.spell_id == crate::spell::proc::IGNITE {
        return points;
    }
    if e.kind == A_PERIODIC_DAMAGE && e.p1 == -1 {
        return points;
    }
    // vmangos `Aura::HandleAuraModTotalHealthPercentRegen` adds no healing bonus to a percent heal.
    let percent_heal = e.kind == A_PERIODIC_HEAL
        && e.p1 == lyracore_shared::spell::taxonomy::PERIODIC_PERCENT_OF_MAX;
    match e.kind {
        A_PERIODIC_DAMAGE => {
            // Aura::CalculateDotDamage adds Garrote's attack power even at zero combo points.
            let damage = garrote_damage(hdr.family_name, hdr.family_flags, points, || {
                ctx.db
                    .game_world_entity()
                    .guid()
                    .find(caster_guid)
                    .map_or(0., |caster| crate::combat::melee_attack_power(ctx, &caster))
            });
            bonuses::spell_damage_done_float(ctx, hdr, e, caster_guid, target_guid, damage, true)
                as i32
        }
        A_PERIODIC_HEAL if !percent_heal => {
            bonuses::healing_done(ctx, hdr, e, caster_guid, points) as i32
        }
        A_ABSORB if e.bonus_coefficient > 0.0 && hdr.custom_flags & custom::FIXED_DAMAGE == 0 => {
            let power = if hdr.family_name == 6 && hdr.family_flags & 1 != 0 {
                healing_power(ctx, caster_guid, hdr.school_mask)
            } else {
                spell_power(ctx, caster_guid, hdr.school_mask)
            };
            bonuses::round_damage(
                ctx,
                target_guid,
                points as f32 + power as f32 * e.bonus_coefficient,
            )
        }
        _ => points,
    }
}

/// Where and how long one Aura lands; `points` is its final amount.
pub(crate) struct AuraPlacement {
    pub(crate) caster_guid: u64,
    pub(crate) target_guid: u64,
    pub(crate) cast_target_guid: u64,
    pub(crate) level: u8,
    pub(crate) points: i32,
    pub(crate) source_item: u64,
    pub(crate) expires: Timestamp,
    // vmangos drops an area Aura copy quietly when the unit's slots are full.
    pub(crate) relays_overflow: bool,
    pub(crate) triggered: bool,
    pub(crate) aura_triggered: bool,
}

/// vmangos `Spell::GetChannelTarget`: a channel whose first effect aims at the caster's pet is
/// channelled at the pet.
fn channel_target_guid(
    ctx: &ReducerContext,
    hdr: &Spell,
    caster_guid: u64,
    cast_target_guid: u64,
) -> u64 {
    let first_aims_at_pet = hdr.cast_flags & CAST_FLAG_CHANNELED != 0
        && ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(&hdr.spell_id)
            .any(|effect| effect.effect_index == 0 && effect.target == T_CASTER_PET);
    first_aims_at_pet
        .then(|| caster_pet_guid(ctx, caster_guid))
        .flatten()
        .unwrap_or(cast_target_guid)
}

// SpellMgr::IsRankSpellDueToSpell also recognizes NPC copies absent from
// spell_chain. Both first effects here apply MOD_STAT. The packed single-target
// key retains SpellIconID in its low word even for spells without that limit.
fn same_stat_rank_family(a: &Spell, b: &Spell) -> bool {
    a.family_name != 0
        && a.family_name == b.family_name
        && a.family_flags == b.family_flags
        && a.visual_id == b.visual_id
        && a.single_target_key as u32 > 1
        && a.single_target_key as u32 == b.single_target_key as u32
}

/// Whether an Aura of `hdr` removes `aura` as another rank (docs/schema.md#area-auras).
pub(crate) fn displaces_other_rank(
    ctx: &ReducerContext,
    hdr: &Spell,
    caster_guid: u64,
    aura: &Aura,
) -> bool {
    if aura.spell_id == hdr.spell_id
        || hdr.name.is_empty()
        || crate::spell::scripted_aura::companions(aura.spell_id, hdr.spell_id)
    {
        return false;
    }
    let same_chain =
        crate::spell::first_rank(ctx, aura.spell_id) == crate::spell::first_rank(ctx, hdr.spell_id);
    let same_name = ctx
        .db
        .game_spell()
        .spell_id()
        .find(aura.spell_id)
        .is_some_and(|other| {
            other.name == hdr.name
                && (other.attributes & (SPELL_ATTR_PASSIVE | SPELL_ATTR_DO_NOT_DISPLAY) == 0
                    || same_chain)
        });
    same_name
        && !keeps_other_casters_rank(aura.caster_guid != caster_guid, same_chain, || {
            ctx.db
                .game_spell_effect()
                .by_spell()
                .filter(&hdr.spell_id)
                .any(|effect| effect.kind == A_PERIODIC_DAMAGE)
        })
}

/// vmangos keeps another caster's rank of one chain when the incoming spell has periodic damage.
fn keeps_other_casters_rank(
    other_caster: bool,
    same_chain: bool,
    has_periodic_damage: impl FnOnce() -> bool,
) -> bool {
    other_caster && same_chain && has_periodic_damage()
}

/// The Aura's `eff_p1`: a trigger Aura freezes its effect's `trigger_spell` there.
pub(crate) fn frozen_eff_p1(e: &SpellEffect) -> i32 {
    if matches!(
        e.kind,
        A_PERIODIC_TRIGGER | A_PERIODIC_SELF_TRIGGER | A_PROC_TRIGGER
    ) {
        e.trigger_spell as i32
    } else {
        e.p1
    }
}

// Aura::CalculatePeriodic starts these timers at zero. A refresh preserves
// the running timer for the same exceptions instead of adding a fresh period.
fn immediate_periodic(spell_id: u32) -> bool {
    matches!(
        spell_id,
        // SpellAuras.cpp:8086. All six periodic Stoneclaw holders (visual 0, icon 689).
        5728 | 6397..=6399 | 10425 | 10426 |
        6474 | 8145 | 8167 | 8172 | 8179 | 8515 | 10609 | 10612 | 13797 | 14298
            ..=14301 | 23184 | 25041
    )
}

pub(crate) fn first_tick_micros(spell_id: u32, kind: u8, p1: i32, now: i64, period_ms: u32) -> i64 {
    if period_ms == 0 {
        0
    } else if kind == A_PERIODIC_ENERGIZE && p1 == crate::spell::control::AURA_MOD_POWER_REGEN {
        // HandleModPowerRegen sets this independently of the repeating period.
        now.saturating_add(5_000_000)
    } else if immediate_periodic(spell_id) {
        now.max(1) // zero is reserved for auras without a timer
    } else {
        now.saturating_add(i64::from(period_ms) * 1000)
    }
}

/// Puts or refreshes one Aura; false when stacking or a full slot bar refuses it.
#[allow(clippy::too_many_lines)]
pub(crate) fn place_aura(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    placement: &AuraPlacement,
) -> bool {
    place_aura_with_dr(ctx, e, hdr, placement, None, false)
}

/// A second qualifying set grants its own passive holder, with no cast Item.
pub(crate) fn apply_set_effect(
    ctx: &ReducerContext,
    hdr: &Spell,
    e: &SpellEffect,
    wearer: &crate::WorldEntity,
) {
    let guid = wearer.guid;
    let amount = aura_points(ctx, e, hdr, guid, guid, e.base_points);
    let expires = aura_expiry(
        ctx,
        if hdr.duration_ms == 0 {
            u32::MAX
        } else {
            hdr.duration_ms
        },
    );
    let placement = AuraPlacement {
        caster_guid: guid,
        target_guid: guid,
        cast_target_guid: guid,
        level: wearer.level as u8,
        points: crate::spell::area_aura::own_points(ctx, hdr, guid, guid, amount),
        source_item: 0,
        expires,
        relays_overflow: true,
        triggered: false,
        aura_triggered: false,
    };
    place_aura_with_dr(ctx, e, hdr, &placement, None, hdr.equip_passive());
}

fn place_aura_with_dr(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    placement: &AuraPlacement,
    dr: Option<stacking::DrHit>,
    fresh_set_holder: bool,
) -> bool {
    let place =
        |ctx: &ReducerContext| insert_aura_with_dr(ctx, e, hdr, placement, dr, fresh_set_holder);
    if !tracking_effect(e.kind, e.p1) || !selected_tracker(hdr) {
        return place(ctx);
    }
    let target_guid = placement.target_guid;
    let auras = ctx.db.game_aura();
    let previous: std::collections::HashSet<_> = auras
        .by_target()
        .filter(&target_guid)
        .filter(|a| a.spell_id != hdr.spell_id && tracking_effect(a.eff_kind, a.eff_p1))
        .filter(|a| {
            ctx.db
                .game_spell()
                .spell_id()
                .find(a.spell_id)
                .is_some_and(|spell| selected_tracker(&spell))
        })
        .map(|a| a.spell_id)
        .collect();
    if previous.is_empty() {
        return place(ctx);
    }
    // Drop the entire holder, including Track Hidden's detection bonus. Project
    // the tracking mask once the replacement owns its slot, never between holders.
    let displaced = auras
        .by_target()
        .filter(&target_guid)
        .filter(|a| previous.contains(&a.spell_id))
        .collect();
    crate::spell::tables::shed(ctx, displaced, crate::spell::tables::Shed::ReplacingTracker);
    let applied = place(ctx);
    // Creature/resource trackers refresh the sheet on application. Hidden
    // tracking and a refused replacement still need to clear the old mask.
    if !applied || e.p1 == 151 {
        crate::spell::recompute_sheet(ctx, target_guid);
    }
    applied
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep diminishing returns and aura replacement callbacks in application order"
)]
fn insert_aura_with_dr(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    placement: &AuraPlacement,
    dr: Option<stacking::DrHit>,
    fresh_set_holder: bool,
) -> bool {
    let &AuraPlacement {
        caster_guid,
        target_guid,
        cast_target_guid,
        level,
        points,
        source_item,
        expires,
        relays_overflow,
        triggered,
        aura_triggered,
    } = placement;
    let now = crate::time::now(ctx);
    // Channels without periodic effects still need the indexed cadence for range checks.
    let period_ms = if let Some(ms) =
        crate::spell::scripted_aura::period(hdr.spell_id, e.kind, e.effect_index)
    {
        ms
    } else if e.period_ms == 0 && hdr.cast_flags & CAST_FLAG_CHANNELED != 0 {
        100
    } else {
        crate::spell::spell_modifier::activation_time(ctx, caster_guid, hdr, e.period_ms)
    };
    let next_tick_micros = first_tick_micros(
        hdr.spell_id,
        e.kind,
        e.p1,
        now.to_micros_since_unix_epoch(),
        period_ms,
    );

    // Recasting the same mount must preserve sibling effects from this cast.
    if e.kind == A_MOUNTED
        && crate::mount::active_mount_spell(ctx, target_guid)
            .is_some_and(|active| active != hdr.spell_id)
    {
        crate::mount::dismount(ctx, target_guid);
    }
    let auras = ctx.db.game_aura();
    if super::judgement::is_seal(hdr) {
        let other_seal_spell_ids: std::collections::HashSet<u32> = auras
            .by_target()
            .filter(&target_guid)
            .map(|a| a.spell_id)
            .filter(|&spell_id| {
                spell_id != hdr.spell_id
                    && ctx
                        .db
                        .game_spell()
                        .spell_id()
                        .find(spell_id)
                        .is_some_and(|other| super::judgement::is_seal(&other))
            })
            .collect();
        displace_auras(ctx, target_guid, &other_seal_spell_ids);
    }
    // Compare the first common effect's base points, before talent modifiers
    // and before removing any weaker holders. A refused aura still hits.
    let mut other_ranks = Vec::new();
    if !hdr.name.is_empty()
        && !crate::ghost::is_ghost_spell(hdr.spell_id)
        && !(source_item != 0 && hdr.equip_passive())
    {
        for held in auras
            .by_target()
            .filter(&target_guid)
            .filter(|a| a.spell_id != hdr.spell_id)
        {
            if e.kind == A_MOD_STAT
                && e.effect_index == 0
                && held.eff_kind == A_MOD_STAT
                && !hdr.equip_passive()
                && ctx
                    .db
                    .game_spell()
                    .spell_id()
                    .find(held.spell_id)
                    .is_some_and(|other| {
                        same_stat_rank_family(hdr, &other)
                            || crate::spell::first_rank(ctx, hdr.spell_id)
                                == crate::spell::first_rank(ctx, held.spell_id)
                    })
            {
                if let Some(old) = ctx
                    .db
                    .game_spell_effect()
                    .id()
                    .find(held.effect_id)
                    .filter(|old| old.effect_index == 0)
                {
                    if old.base_points.unsigned_abs() > e.base_points.unsigned_abs() {
                        return false;
                    }
                    other_ranks.push(held);
                    continue;
                }
            }
            if displaces_other_rank(ctx, hdr, caster_guid, &held) {
                other_ranks.push(held);
            }
        }
    }
    let coexist = source_behavior::aura_casters_coexist(hdr, e.kind);
    let cross_caster_stack = source_behavior::stacks_across_casters(hdr);
    if !coexist && !cross_caster_stack && !(source_item != 0 && hdr.equip_passive()) {
        let replaced = auras
            .by_target()
            .filter(&target_guid)
            .filter(|a| {
                a.effect_id == e.id
                    && (a.caster_guid != caster_guid
                        || ((source_item != 0 || !hdr.equip_passive())
                            && a.item_guid(ctx) != source_item))
            })
            .collect();
        shed_auras(ctx, replaced);
    }
    let mut existing = auras.by_target().filter(&target_guid).find(|a| {
        !fresh_set_holder
            && a.effect_id == e.id
            && a.item_guid(ctx) == source_item
            && (cross_caster_stack || a.caster_guid == caster_guid)
    });
    if existing.as_ref().is_some_and(|aura| {
        (aura.eff_kind, aura.eff_p0, aura.eff_p0_kind) != (e.kind, e.p0, e.p0_kind)
    }) {
        shed_auras(ctx, existing.take().into_iter().collect());
    }
    let amount_remaining = match e.kind {
        A_ABSORB => points.max(0),
        A_PERIODIC_DAMAGE => crate::spell::scheduler::progressive_ticks(hdr),
        _ => 0,
    };
    let channel_target =
        if e.kind == A_PERIODIC_TRIGGER || hdr.cast_flags & CAST_FLAG_CHANNELED != 0 {
            channel_target_guid(ctx, hdr, caster_guid, cast_target_guid)
        } else {
            0
        };
    let eff_p1 = if hdr.spell_id == 29266
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(target_guid)
            .is_some_and(|unit| !unit.is_player())
    {
        // The permanent dummy aura grants the same state as SPELL_AURA_FEIGN_DEATH.
        66
    } else {
        crate::spell::presentation::scripted_display(ctx, target_guid, e)
            .unwrap_or_else(|| frozen_eff_p1(e))
    };
    // Refreshing refills proc charges but preserves any running internal cooldown.
    let proc = crate::spell::proc::freeze_profile(ctx, hdr, caster_guid, e.effect_index);
    let refreshing = existing.is_some();
    let mut defer_form_slot = false;
    let aura_id = if let Some(mut a) = existing {
        let stacks = next_stacks(a.stacks, hdr.max_stacks);
        // SetStackAmount recomputes a shared stack with the original holder's caster.
        a.amount = stack_amount(
            a.amount,
            points,
            stacks != a.stacks,
            a.caster_guid != caster_guid,
            || {
                let caster = ctx.db.game_world_entity().guid().find(a.caster_guid)?;
                let draw = if e.die_sides > 1 {
                    crate::conformance_rolls::draw(
                        ctx,
                        crate::conformance_rolls::RollStream::Caster(caster.guid),
                    )
                } else {
                    0
                };
                let base = effect_amount(
                    e.base_points,
                    e.die_sides,
                    e.per_level,
                    hdr.effect_level_delta(caster.level),
                    draw,
                );
                let amount = aura_points(ctx, e, hdr, caster.guid, target_guid, base);
                Some(crate::spell::area_aura::own_points(
                    ctx,
                    hdr,
                    caster.guid,
                    target_guid,
                    amount,
                ))
            },
        );
        a.stacks = stacks;
        let same_deadline = a.expires_at == expires;
        a.expires_at = expires;
        a.amount_remaining = if e.kind == A_ABSORB {
            a.amount.max(0)
        } else {
            amount_remaining
        };
        if !keeps_tick(
            hdr.spell_id,
            hdr.max_stacks,
            period_ms,
            a.period_ms,
            a.next_tick_micros,
        ) {
            a.next_tick_micros = next_tick_micros;
        }
        a.period_ms = period_ms;
        a.applied_at = now;
        a.eff_p1 = eff_p1;
        a.modifier_mask_high = e.modifier_mask_high;
        a.channel_target = channel_target;
        a.proc_flags = proc.flags;
        a.proc_chance = proc.chance;
        a.proc_ppm = proc.ppm;
        a.proc_ex = proc.proc_ex;
        a.proc_school_mask = proc.school_mask;
        a.proc_family_name = proc.family_name;
        a.proc_family_flags = proc.family_flags;
        a.proc_charges = proc.charges;
        a.proc_icd_ms = proc.icd_ms;
        let a = a.update(ctx);
        if same_deadline {
            crate::native::aura::recast_duration(ctx, &a);
        }
        crate::spell::area_aura::record_source(ctx, &a);
        a.id
    } else {
        // Evictions must free aura slots before this insert chooses one.
        if !(source_item != 0 && hdr.equip_passive())
            && !crate::spell::stacking::apply_group_conflict(
                ctx,
                hdr.spell_id,
                caster_guid,
                target_guid,
                crate::spell::stacking::rank_of(ctx, hdr.spell_id),
                points.saturating_abs(),
            )
        {
            return false;
        }
        // Unit::RemoveNoStackAurasDueToAuraHolder permits one Paladin Aura per
        // caster. Removing its source also removes its party copies and armor.
        if crate::spell::area_aura::paladin_aura(hdr) {
            let previous = auras
                .by_target()
                .filter(&target_guid)
                .filter(|a| a.caster_guid == caster_guid && a.spell_id != hdr.spell_id)
                .filter(|a| {
                    ctx.db
                        .game_spell()
                        .spell_id()
                        .find(a.spell_id)
                        .is_some_and(|spell| crate::spell::area_aura::paladin_aura(&spell))
                })
                .collect();
            shed_auras(ctx, previous);
        }
        // A group may have removed the same ranks. Do not shed their effects twice.
        other_ranks.retain(|a| auras.id().find(a.id).is_some());
        shed_auras(ctx, other_ranks);
        let existing: Vec<(u8, u32)> = auras
            .by_target()
            .filter(&target_guid)
            .map(|a| {
                (
                    a.slot,
                    if coexist && a.caster_guid != caster_guid && a.spell_id == hdr.spell_id {
                        u32::MAX
                    } else {
                        a.spell_id
                    },
                )
            })
            .collect();
        let visible = aura_has_visible_slot(ctx, hdr, caster_guid, target_guid);
        let Some(slot) = (if !visible {
            Some(u8::MAX)
        } else {
            pick_aura_slot(
                &existing,
                hdr.spell_id,
                hdr.negative(),
                tracer_spell::BUFF_SLOT_COUNT,
                tracer_spell::AURA_SLOTS,
            )
            .or_else(|| priority::make_room(ctx, hdr, placement))
        }) else {
            if relays_overflow {
                log::info!(
                    "aura slot overflow: all {} slots on {target_guid} full — dropping spell {} (loud: relayed to caster {caster_guid})",
                    tracer_spell::AURA_SLOTS,
                    hdr.spell_id
                );
                crate::SpellCastEvent::insert(
                    ctx,
                    SpellCastEvent {
                        is_interrupted: true,
                        ..SpellCastEvent::signal(
                            ctx,
                            caster_guid,
                            hdr.spell_id,
                            SpellCastEventKind::Interrupt,
                        )
                    },
                );
            }
            return false;
        };
        // Unit::AddSpellAuraHolder applies the form (including Furor) before
        // _AddSpellAuraHolder chooses the visible slot. The form must already be
        // queryable while its entry spell checks the active power type.
        defer_form_slot = e.kind == lyracore_shared::spell::taxonomy::A_SHAPESHIFT
            && visible
            && !existing.iter().any(|&(_, id)| id == hdr.spell_id);
        Aura {
            id: 0,
            target_guid,
            caster_guid,
            spell_id: hdr.spell_id,
            slot: if defer_form_slot { u8::MAX } else { slot },
            level,
            flags: aura_flags(hdr, e.effect_index),
            applied_at: now,
            expires_at: expires,
            effect_id: e.id,
            eff_kind: e.kind,
            amount: points,
            eff_p0: e.p0,
            eff_p0_kind: e.p0_kind,
            eff_p1,
            period_ms,
            amount_remaining,
            stacks: initial_stacks(hdr.spell_id, hdr.max_stacks),
            next_tick_micros,
            channel_target,
            enters_combat: e.enters_combat,
            proc_flags: proc.flags,
            proc_chance: proc.chance,
            proc_ppm: proc.ppm,
            proc_ex: proc.proc_ex,
            proc_school_mask: proc.school_mask,
            proc_family_name: proc.family_name,
            proc_family_flags: proc.family_flags,
            proc_charges: proc.charges,
            proc_icd_ms: proc.icd_ms,
            proc_ready_micros: 0,
            modifier_mask_high: e.modifier_mask_high,
        }
        .insert_from_item(ctx, source_item)
        .id
    };
    if !refreshing && triggered && hdr.negative() {
        use crate::spell::tables::{game_triggered_debuff, TriggeredDebuff};
        ctx.db
            .game_triggered_debuff()
            .insert(TriggeredDebuff { aura_id });
    }
    let _holder =
        super::depth::ActiveHolder::enter(ctx.timestamp, target_guid, caster_guid, hdr.spell_id);
    if hdr.aura_interrupt & crate::spell::control::BREAK_ON_STANDING != 0 {
        crate::world::sit_for_aura(ctx, target_guid);
    }
    if let Some(hit) = dr {
        hit.placed(ctx, aura_id);
    } else if refreshing {
        stacking::dr_window_on_removal(ctx, aura_id);
    }
    if e.kind == lyracore_shared::spell::taxonomy::A_FLAG {
        crate::spell::scripted_aura::applied(ctx, hdr.spell_id, caster_guid, target_guid);
        if e.p1 == 192 && e.p0 > 0 && !crate::spell::has_aura(ctx, target_guid, e.p0 as u32) {
            crate::spell::apply_spell_auras(ctx, e.p0 as u32, target_guid, level, 1);
        }
    }
    if e.effect_index == 0 {
        crate::spell::scripted_aura::linked_on_land(ctx, hdr, e, caster_guid, target_guid, points);
    }
    if hdr.spell_id == 23603 && e.effect_index == 1 {
        crate::spell::presentation::wild_polymorph(ctx, target_guid);
    }
    // Discombobulate dismounts only after the transform has successfully landed.
    if hdr.spell_id == 4060 && e.effect_index == 0 {
        crate::mount::dismount(ctx, target_guid);
    }
    crate::spell::immunity_purge::purge_on_land(ctx, hdr, e, target_guid);
    crate::spell::break_auras_on_aura_landed(ctx, hdr, e, target_guid, aura_id);
    crate::creatures::tick::end_rout_on_landing(ctx, e, target_guid);
    if e.kind == lyracore_shared::spell::taxonomy::A_SHAPESHIFT {
        let form_id = e.p0.max(0) as u32;
        if refreshing {
            crate::form::refreshed(ctx, target_guid, hdr.spell_id, form_id);
        } else {
            crate::form::entered(ctx, target_guid, hdr.spell_id, form_id);
            if defer_form_slot {
                if let Some(mut form) = auras.id().find(aura_id) {
                    let occupied: Vec<_> = auras
                        .by_target()
                        .filter(&target_guid)
                        .map(|a| (a.slot, a.spell_id))
                        .collect();
                    if let Some(slot) = pick_aura_slot(
                        &occupied,
                        hdr.spell_id,
                        hdr.negative(),
                        tracer_spell::BUFF_SLOT_COUNT,
                        tracer_spell::AURA_SLOTS,
                    ) {
                        form.slot = slot;
                        form.update(ctx);
                    }
                }
            }
        }
    }

    source_behavior::finish_aura_apply(ctx, hdr, caster_guid, target_guid);

    crate::spell::AuraProjections::for_effect(hdr.spell_id, e.kind, e.p0, eff_p1)
        .with_delta(hdr.spell_id, eff_p1, if refreshing { 0 } else { points })
        .refresh(ctx, target_guid);

    if !refreshing && crate::spell::temporary_health(hdr.spell_id, e.kind) {
        crate::spell::scripted_aura::health_gained(ctx, target_guid, hdr.spell_id, points);
    }

    if hdr.negative()
        && super::resolve::spell_starts_combat(hdr, crate::spell::CAST_MISS_NONE, aura_triggered)
        && !crate::spell::charm::is_charm_effect(e)
    {
        let entities = ctx.db.game_world_entity();
        if let (Some(caster), Some(target)) = (
            entities.guid().find(caster_guid),
            entities.guid().find(target_guid),
        ) {
            if crate::combat::answers_attack(ctx, &caster, &target)
                && !crate::combat::is_friendly_to(ctx, &caster, &target)
            {
                if !caster.is_player() {
                    crate::spell::arm_spell_retaliation(ctx, caster_guid, target_guid);
                }
                // vmangos `AddThreat(caster)` lists the caster without threat of its own.
                crate::threat::add_threat(ctx, target_guid, caster_guid, 0);
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
#[expect(
    clippy::too_many_lines,
    reason = "Keep effect dispatch together with shared hit state"
)]
pub(crate) fn apply_effect(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    (immediate_caster, caster_guid): (u64, u64),
    target_guid: u64,
    cast_target_guid: u64,
    level: u8,
    points: i32,
    dest: Option<(f32, f32, f32)>,
    (triggered, can_trigger, aura_triggered): (bool, bool, bool),
    dr: &mut stacking::DrHits,
    weapon_crit: Option<bool>,
    item_target: Option<u64>,
    cast_item: Option<u64>,
    secondary_target: bool,
    reflected: bool,
) -> EffectHit {
    use lyracore_shared::spell::taxonomy::EffectKind;

    if e.effect_index == 0 {
        match e.spell_id {
            2687 => crate::combat::enter_combat(ctx, target_guid),
            29313 => {
                let _ = super::script_cooldown(ctx, immediate_caster, 0, None);
            }
            456 | 2765 | 1509 | 18139 | 6147 | 2763 | 20114 | 24675 | 20115 | 24676 => {
                crate::gm::staff_spell(ctx, immediate_caster, e.spell_id)
            }
            _ => {}
        }
    }
    crate::spell::raid_scripts::execute(
        ctx,
        e.spell_id,
        e.effect_index,
        immediate_caster,
        target_guid,
    );
    if e.effect_index == 0 && crate::spell::warlock::conflagrate(e.spell_id) {
        crate::spell::warlock::consume_immolate(ctx, caster_guid, target_guid);
    }
    let guardian_cast = crate::creatures::guardian::GuardianCast {
        triggered,
        item: cast_item,
    };
    let mut scripted = EffectHit::default();
    if super::scripted_effect::apply(
        ctx,
        e,
        (immediate_caster, caster_guid),
        target_guid,
        level,
        cast_item,
        item_target,
        points,
        dest,
        &mut scripted.execute,
    ) || super::scripted_effect::template_summon(
        ctx,
        e,
        (immediate_caster, caster_guid, cast_target_guid),
        guardian_cast,
        points,
        dest,
        &mut scripted.execute,
    ) {
        return scripted;
    }
    let kind = match EffectKind::try_from(e.kind) {
        Ok(kind) => kind,
        // Preserve authored high-bit codes as inert auras when no handler exists.
        Err(raw) if raw & KIND_AURA_BIT != 0 => {
            return apply_aura_effect(
                ctx,
                e,
                hdr,
                caster_guid,
                target_guid,
                cast_target_guid,
                level,
                points,
                cast_item,
                (triggered, aura_triggered),
                dr,
            );
        }
        Err(raw) => {
            log::info!(
                "spell {} effect kind 0x{raw:02x} not implemented (graceful no-op)",
                e.spell_id
            );
            return EffectHit::none();
        }
    };
    match kind {
        // Ground areas are placed once before unit selection.
        EffectKind::AddFarsight => EffectHit::none(),
        EffectKind::PlaceTrap => {
            crate::hunter_trap::place(ctx, caster_guid, hdr, e, dest, Some(e.p1 as u8))
                .map_or_else(EffectHit::none, |guid| {
                    EffectHit::target(104 + e.p1 as u32, guid)
                })
        }
        EffectKind::SummonObject if crate::hunter_trap::is_trap(ctx, e.p0 as u32) => {
            crate::hunter_trap::place(ctx, caster_guid, hdr, e, dest, None)
                .map_or_else(EffectHit::none, |guid| EffectHit::target(50, guid))
        }
        EffectKind::SummonPossessed => {
            if e.p0 > 0 {
                crate::spell::charm::possessed::create(ctx, caster_guid, e, dest);
            }
            EffectHit::none()
        }
        EffectKind::SummonCritter => crate::creatures::mini_pet::summon(
            ctx,
            caster_guid,
            e,
            hdr.first_unit_target == 32 || dest.is_some(),
        )
        .map_or_else(EffectHit::none, |guid| EffectHit::target(97, guid)),
        EffectKind::SummonTotem => {
            match crate::creatures::eventai::mobility::summon_totem(
                ctx,
                caster_guid,
                hdr,
                e,
                points,
            ) {
                Ok(guid) => EffectHit::target(if e.p1 == 4 { 74 } else { 87 + e.p1 as u32 }, guid),
                Err(error) => {
                    spacetimedb::log::warn!("totem summon refused: {error}");
                    EffectHit::none()
                }
            }
        }
        EffectKind::SummonGuardians => {
            match crate::creatures::guardian::summon(
                ctx,
                caster_guid,
                hdr,
                e,
                points,
                dest,
                guardian_cast,
            ) {
                Ok(guids) => EffectHit {
                    execute: guids
                        .into_iter()
                        .map(|guid| ExecuteLog::Target { effect: 42, guid })
                        .collect(),
                    ..EffectHit::default()
                },
                Err(error) => {
                    spacetimedb::log::warn!("guardian summon refused: {error}");
                    EffectHit::none()
                }
            }
        }
        EffectKind::SummonHostile => {
            match crate::creatures::summon_hostile(ctx, caster_guid, hdr, e) {
                // Binding summons are scripted by EffectSendEvent, not EffectSummonWild.
                Ok(_) if matches!(hdr.spell_id, 7728 | 8674) => EffectHit::none(),
                Ok(guid) => EffectHit::target(41, guid),
                Err(error) => {
                    spacetimedb::log::warn!("hostile summon refused: {error}");
                    EffectHit::none()
                }
            }
        }
        EffectKind::Distract => {
            if dest.is_some_and(|point| {
                crate::creatures::distraction::distract(ctx, target_guid, point, points)
            }) {
                return EffectHit::target(69, target_guid);
            }
            EffectHit::none()
        }
        EffectKind::AddExtraAttacks => {
            if crate::combat::grant_extra_attacks(ctx, target_guid, points) {
                EffectHit::logged(ExecuteLog::ExtraAttacks {
                    guid: target_guid,
                    count: points as u32,
                })
            } else {
                EffectHit::none()
            }
        }
        EffectKind::Duel => {
            if e.p0_kind == P_GAMEOBJECT_ENTRY {
                crate::duel::request_duel(ctx, caster_guid, target_guid, e.p0.max(0) as u32);
            }
            EffectHit::none()
        }
        EffectKind::Damage
        | EffectKind::PowerBurn
        | EffectKind::WeaponStrike
        | EffectKind::Judgement
        | EffectKind::FinisherDamage => apply_damage_effect(
            ctx,
            e,
            hdr,
            caster_guid,
            target_guid,
            points,
            triggered,
            weapon_crit,
            secondary_target,
            reflected,
        ),
        EffectKind::Heal
        | EffectKind::HealMaxHealth
        | EffectKind::Energize
        | EffectKind::ConvertResource
        | EffectKind::DrainMana
        | EffectKind::DrainHappiness
        | EffectKind::AddCombo => apply_restore_effect(
            ctx,
            e,
            hdr,
            (caster_guid, target_guid),
            points,
            can_trigger,
            weapon_crit,
        ),
        EffectKind::Taunt | EffectKind::Threat | EffectKind::Interrupt | EffectKind::NextSwing => {
            apply_threat_effect(ctx, e, hdr, caster_guid, target_guid, points)
        }
        EffectKind::Charge
        | EffectKind::Blink
        | EffectKind::RecallHome
        | EffectKind::TeleportUnits
        | EffectKind::Dismount
        | EffectKind::KnockBack => {
            apply_reposition_effect(ctx, e, caster_guid, target_guid, points, dest)
        }
        // A row from before the publish repair, which `spell::ground_area` reads as its Aura.
        EffectKind::PersistentArea => EffectHit::none(),
        EffectKind::CreateItem | EffectKind::Pickpocket => {
            apply_inventory_effect(ctx, e, caster_guid, target_guid, points)
        }
        EffectKind::SendEvent => {
            crate::spell::send_event::send(ctx, caster_guid, cast_target_guid, target_guid, e);
            EffectHit::none()
        }
        EffectKind::Resurrect
        | EffectKind::SummonPet
        | EffectKind::RevivePet
        | EffectKind::DismissPet
        | EffectKind::TameCreature
        | EffectKind::SummonObject
        | EffectKind::SummonPlayer
        | EffectKind::LearnSpell
        | EffectKind::QuestComplete
        | EffectKind::AddHonor
        | EffectKind::Reputation => {
            apply_character_effect(ctx, e, hdr, caster_guid, target_guid, points, dest)
        }
        // Learning sets skills. The attack table reads Parry and Block from the active spellbook.
        EffectKind::SetStance | EffectKind::Skill | EffectKind::Parry | EffectKind::Block => {
            EffectHit::none()
        }
        EffectKind::Scripted if matches!(e.p1, 5 | 29 | 43) => {
            teleport_relative(ctx, e, immediate_caster, target_guid, dest);
            EffectHit::none()
        }
        EffectKind::Scripted if e.p1 == 7 => {
            if let Some(unit) = ctx.db.game_world_entity().guid().find(target_guid) {
                crate::breath::fire_damage(
                    ctx,
                    &unit,
                    points.max(0) as u32,
                    lyracore_protocol::messages::vanilla::EnvironmentalDamageType::Fire,
                );
            }
            EffectHit::none()
        }
        EffectKind::Scripted if e.p1 == 34 => {
            if let Some(item) = cast_item.filter(|_| e.p0 > 0) {
                crate::items::change_cast_item(ctx, caster_guid, item, e.p0 as u32);
            }
            EffectHit::none()
        }
        EffectKind::Scripted if e.p1 == 75 => apply_heal(
            ctx,
            hdr,
            e,
            (caster_guid, target_guid),
            points,
            false,
            Some(false),
        ),
        EffectKind::Scripted if e.p1 == 95 => {
            let _ = crate::professions::open_skinning(ctx, caster_guid, target_guid);
            EffectHit::none()
        }
        EffectKind::Scripted if e.p1 == 86 => {
            if let Some(caster) = ctx.db.game_world_entity().guid().find(immediate_caster) {
                for object in activation_targets(ctx, &caster, hdr, e, dest) {
                    crate::gameobject::activate_by_spell(ctx, caster.guid, &object, e.p0);
                }
            }
            EffectHit::none()
        }
        EffectKind::Scripted if e.p1 == 111 => {
            if !ctx
                .db
                .game_world_entity()
                .guid()
                .find(target_guid)
                .is_some_and(|unit| unit.is_player())
            {
                return EffectHit::none();
            }
            crate::items::damage_durability(ctx, target_guid, e.p0, points).map_or_else(
                EffectHit::none,
                |item| {
                    EffectHit::logged(ExecuteLog::DurabilityDamage {
                        guid: target_guid,
                        item,
                    })
                },
            )
        }
        EffectKind::Scripted if e.p1 == 123 => {
            if e.p0 > 0
                && ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(target_guid)
                    .is_some_and(|unit| unit.is_player())
            {
                crate::taxi::script_flight(ctx, target_guid, e.p0 as u32);
            }
            EffectHit::none()
        }
        EffectKind::Scripted if e.p1 == 125 => {
            if crate::gameobject::is_gameobject_guid(immediate_caster) {
                return EffectHit::none();
            }
            crate::threat::scale_selected_threat(
                ctx,
                crate::threat::ScaleSelectedThreat {
                    creature_guid: target_guid,
                    source_guid: immediate_caster,
                    percent: points,
                },
            );
            EffectHit::target(125, target_guid)
        }
        EffectKind::InstaKill
        | EffectKind::Trigger
        | EffectKind::Scripted
        | EffectKind::CastFriendOrFoe => {
            apply_delegating_effect(ctx, e, (immediate_caster, caster_guid), target_guid, level)
        }
        EffectKind::SelfResurrect => {
            log::info!(
                "spell {} self-resurrect effect has no cast path (no-op)",
                e.spell_id
            );
            EffectHit::none()
        }
        EffectKind::Dispel => apply_dispel(
            ctx,
            e,
            hdr,
            (caster_guid, target_guid),
            level,
            points,
            reflected,
        ),
        EffectKind::Sanctuary => {
            crate::spell::sanctuary::apply(ctx, hdr, target_guid);
            EffectHit::target(79, target_guid)
        }
        EffectKind::EnchantHeldItem => {
            enchant_held_item(ctx, e, immediate_caster, target_guid, hdr.duration_ms);
            EffectHit::none()
        }
        EffectKind::EnchantItemTemporary => {
            enchant_item_temporarily(ctx, e, caster_guid, item_target, points);
            EffectHit::none()
        }
        // vmangos selects no unit for an Inebriate effect without an implicit target.
        EffectKind::Inebriate if e.target == lyracore_shared::spell::taxonomy::T_SCRIPTED => {
            EffectHit::none()
        }
        EffectKind::Inebriate => {
            crate::drunk::inebriate(ctx, target_guid, points);
            EffectHit::none()
        }
        // Item targets are applied once in run_spell_effects, outside the unit loop.
        EffectKind::EnchantItem | EffectKind::Disenchant => EffectHit::none(),
        EffectKind::Fish | EffectKind::OpenLock | EffectKind::FeedPet => {
            log::info!(
                "spell {} effect kind 0x{:02x} has no cast path (no-op)",
                e.spell_id,
                e.kind
            );
            EffectHit::none()
        }
        EffectKind::AuraPeriodicDamage
        | EffectKind::AuraPeriodicHeal
        | EffectKind::AuraPeriodicEnergize
        | EffectKind::AuraPeriodicTrigger
        | EffectKind::AuraPeriodicSelfTrigger
        | EffectKind::AuraModStat
        | EffectKind::AuraModResistance
        | EffectKind::AuraAbsorb
        | EffectKind::AuraModDamageDoneFlat
        | EffectKind::AuraModDamageTakenFlat
        | EffectKind::AuraModAttackDamageTaken
        | EffectKind::AuraModSchoolCrit
        | EffectKind::AuraModDamageDonePct
        | EffectKind::AuraModHealingTaken
        | EffectKind::AuraModPowerCostFlat
        | EffectKind::AuraModPowerCostPct
        | EffectKind::AuraReflectSchool
        | EffectKind::AuraSplitDamageFlat
        | EffectKind::AuraInert
        | EffectKind::AuraModSkill
        | EffectKind::AuraModHealing
        | EffectKind::AuraModCombat
        | EffectKind::AuraModSpeed
        | EffectKind::AuraModHealthPower
        | EffectKind::AuraModDamageTaken
        | EffectKind::AuraSeal
        | EffectKind::AuraStealth
        | EffectKind::AuraCombatHealthRegenPct
        | EffectKind::AuraModStatPct
        | EffectKind::AuraProcTrigger
        | EffectKind::AuraSpellmodFlat
        | EffectKind::AuraSpellmodPct
        | EffectKind::AuraDisarm
        | EffectKind::AuraRetaliate
        | EffectKind::AuraShapeshift
        | EffectKind::AuraFormPowerRetained
        | EffectKind::AuraFormEntryChance
        | EffectKind::AuraControl
        | EffectKind::AuraImmunity
        | EffectKind::AuraModDetectRange
        | EffectKind::AuraMounted
        | EffectKind::AuraProcDamage
        | EffectKind::AuraSelfResurrect
        | EffectKind::AuraTransform
        | EffectKind::AuraModPowerRegenPct
        | EffectKind::AuraDamageShield
        | EffectKind::AuraModPowerRegen
        | EffectKind::AuraModHealthRegen
        | EffectKind::AuraModRegen
        | EffectKind::AuraModHealthRegenPct
        | EffectKind::AuraManaRegenInterrupt
        | EffectKind::AuraFlag => apply_aura_effect(
            ctx,
            e,
            hdr,
            caster_guid,
            target_guid,
            cast_target_guid,
            level,
            points,
            cast_item,
            (triggered, aura_triggered),
            dr,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_aura_effect(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    caster_guid: u64,
    target_guid: u64,
    cast_target_guid: u64,
    level: u8,
    points: i32,
    cast_item: Option<u64>,
    origin: (bool, bool),
    dr: &mut stacking::DrHits,
) -> EffectHit {
    let hit = dr.on_aura(ctx, caster_guid, target_guid);
    let amount = aura_points(ctx, e, hdr, caster_guid, target_guid, points);
    aura_apply_amount(
        ctx,
        e,
        hdr,
        caster_guid,
        target_guid,
        cast_target_guid,
        level,
        amount,
        cast_item
            .filter(|_| {
                hdr.spell_id == 11826
                    || lyracore_shared::guid::high(target_guid) == lyracore_shared::guid::PET
            })
            .unwrap_or(0),
        origin,
        hit,
    );
    // Check action blocking after placement so the new control aura participates.
    if e.kind == A_CONTROL
        && !(lyracore_shared::guid::is_unit(target_guid) && control::is_stun_effect(e.p1))
        && is_action_blocked(ctx, target_guid)
    {
        break_channel(ctx, target_guid);
    }
    EffectHit::none()
}

/// `secondary_target` marks a unit after the first that the cast reached.
fn hit_of(
    ctx: &ReducerContext,
    hdr: &Spell,
    triggered: bool,
    source: crate::combat::HitSource,
    crit: bool,
    secondary_target: bool,
    reflected: bool,
) -> crate::combat::Hit {
    let mut hit = crate::combat::Hit::spell(
        if triggered {
            crate::combat::HitSource::Triggered
        } else {
            source
        },
        hdr.spell_id,
        crit,
    );
    hit.secondary_target = secondary_target;
    hit.reflected = reflected;
    if !triggered {
        return hit;
    }
    let raising_spell = super::depth::TriggerLink::innermost_raising_spell(ctx.timestamp);
    let hit = hit.raised_by_spell(raising_spell);
    if super::depth::TriggerLink::innermost_raised_by_proc(ctx.timestamp) {
        hit.raised_by_proc()
    } else {
        hit
    }
}

fn direct_spell_crit_chance(
    ctx: &ReducerContext,
    hdr: &Spell,
    caster_guid: u64,
    target_guid: u64,
) -> f32 {
    match hdr.damage_class {
        2 | 3 => {
            let (Some(caster), Some(target)) = (
                crate::pass::unit(ctx, caster_guid),
                crate::pass::unit(ctx, target_guid),
            ) else {
                return 0.0;
            };
            let attack_type = if hdr.damage_class == 3 {
                crate::combat::AttackType::Ranged
            } else {
                crate::combat::AttackType::Melee
            };
            crate::combat::attack_table_for(
                ctx,
                &caster,
                &target,
                attack_type,
                Some(crate::combat::DeliveredSpell::cast(hdr)),
                crate::combat::target_faces(ctx, &caster, &target),
            )
            .crit as f32
                / 100.0
        }
        _ => nonweapon_crit_chance(hdr, || {
            if hdr.school_mask & RESIST_ARMOR != 0 {
                0.0
            } else {
                magic_crit_chance(ctx, hdr, caster_guid)
                    + bonuses::target_crit_bonus(ctx, hdr, caster_guid, target_guid)
            }
        })
        .map_or(0.0, |chance| {
            crate::spell::modified_crit_chance(ctx, caster_guid, hdr, chance)
        }),
    }
}

// Unit::GetSpellCritChance returns before spell modifiers for damage class NONE.
// Potions get a fixed base chance before the damage class switch.
fn nonweapon_crit_chance(hdr: &Spell, magic: impl FnOnce() -> f32) -> Option<f32> {
    if hdr.family_name == SPELL_FAMILY_POTION {
        Some(10.0)
    } else if hdr.damage_class == DAMAGE_CLASS_MAGIC {
        Some(magic())
    } else {
        None
    }
}

fn magic_crit_chance(ctx: &ReducerContext, hdr: &Spell, caster_guid: u64) -> f32 {
    spell_crit_chance(ctx, caster_guid)
        + bonuses::school_crit(ctx, caster_guid, 1 << school_index(hdr.school_mask))
}

/// A landed hit's crit: its weapon roll's, else its own Caster draw, as vmangos `AddUnitTarget`.
pub(super) fn landed_crit(
    ctx: &ReducerContext,
    hdr: &Spell,
    caster_guid: u64,
    target_guid: u64,
    weapon_crit: Option<bool>,
) -> bool {
    let crit = weapon_crit.unwrap_or_else(|| {
        let draw = crate::conformance_rolls::draw(
            ctx,
            crate::conformance_rolls::RollStream::Caster(caster_guid),
        );
        let chance = direct_spell_crit_chance(ctx, hdr, caster_guid, target_guid);
        hdr.cast_flags & CAST_FLAG_CANNOT_CRIT == 0
            && crate::spell::rolls::chance_succeeds(chance, draw)
    });
    crit && hdr.attributes_ex_3 & SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS == 0
}

/// A spell damage effect's crit, resist and block. A travelling spell rolls all three at launch;
/// read `resist_and_block_at_launch` in `conformance/features/spells/spell_cast_kinds.toml`.
#[derive(Clone, Copy, Default)]
pub(super) struct SpellDamageRoll {
    pub is_crit: bool,
    pub after_resist: i32,
    pub resisted: u32,
    pub blocked: u32,
}

impl SpellDamageRoll {
    // Spell::DoAllEffectOnTarget snapshots originalDamage before CalculateAbsorbResistBlock.
    // Missiles already store these three parts across launch and impact.
    pub(super) fn attribute_damage(&self, mut hit: crate::combat::Hit) -> crate::combat::Hit {
        hit.original_spell_damage = (self.after_resist.max(0) as u32)
            .saturating_add(self.resisted)
            .saturating_add(self.blocked);
        hit
    }

    /// vmangos deals spell damage only when it is non-zero before block, absorb and resist.
    pub(super) fn deals_damage(&self) -> bool {
        self.after_resist > 0 || self.resisted > 0 || self.blocked > 0
    }
}

pub(in crate::spell) fn roll_spell_damage(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    caster_guid: u64,
    target_guid: u64,
    points: i32,
    weapon_crit: Option<bool>,
) -> (bool, u32, source_behavior::MitigationRoll) {
    let points = warrior::damage(
        ctx,
        e.spell_id,
        e.effect_index,
        caster_guid,
        target_guid,
        points,
    );
    let points = match super::encounter::damage_points(
        e.spell_id,
        e.effect_index,
        points,
        |id| crate::spell::has_aura(ctx, target_guid, id),
        || {
            let unit = crate::pass::unit(ctx, target_guid)?;
            Some((unit.health, unit.max_health))
        },
    ) {
        Some(0) => return Default::default(),
        Some(adjusted) => adjusted,
        None => super::judgement::base_points_against(ctx, hdr, target_guid, points),
    };
    let scaled = bonuses::spell_damage_done_float(
        ctx,
        hdr,
        e,
        caster_guid,
        target_guid,
        points as f32,
        false,
    );
    let is_crit = landed_crit(ctx, hdr, caster_guid, target_guid, weapon_crit);
    let scaled = bonuses::spell_damage_taken(ctx, hdr, e, caster_guid, target_guid, scaled, 1);
    let scaled = bonuses::scripted_melee_bonuses(ctx, hdr, e, caster_guid, target_guid, scaled);
    let crit_scaled = if is_crit {
        crate::spell::critical_damage(ctx, caster_guid, hdr, scaled as u32) as f32
            * bonuses::CreatureBonus::of(ctx, caster_guid, target_guid).crit_multiplier
    } else {
        scaled
    };
    let (damage, mitigation) =
        source_behavior::mitigate_spell(ctx, hdr, caster_guid, target_guid, crit_scaled);
    (is_crit, damage, mitigation)
}

#[allow(clippy::too_many_arguments)]
fn apply_damage_effect(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    caster_guid: u64,
    target_guid: u64,
    points: i32,
    triggered: bool,
    weapon_crit: Option<bool>,
    secondary_target: bool,
    reflected: bool,
) -> EffectHit {
    match e.kind {
        E_POWER_BURN => {
            let Some(burn) = burn_mana(ctx, target_guid, points, e.p1) else {
                return EffectHit::none();
            };
            let damage = bonuses::spell_damage_done_float(
                ctx,
                hdr,
                e,
                caster_guid,
                target_guid,
                burn as f32,
                false,
            );
            let damage =
                bonuses::spell_damage_taken(ctx, hdr, e, caster_guid, target_guid, damage, 1);
            let (dealt, absorbed) = crate::combat::deal_damage(
                ctx,
                caster_guid,
                target_guid,
                bonuses::round_damage(ctx, target_guid, damage),
                crate::spell::damage_school_mask(hdr.school_mask),
                hit_of(
                    ctx,
                    hdr,
                    triggered,
                    crate::combat::HitSource::Spell,
                    false,
                    secondary_target,
                    reflected,
                ),
            );
            EffectHit::dmg(dealt, absorbed)
        }
        E_DAMAGE | E_FINISHER_DAMAGE => {
            if e.spell_id == 25373 {
                consume_leech(ctx, hdr, e, target_guid, points);
            } else {
                leech_to_caster(ctx, hdr, e, caster_guid, target_guid, points);
            }
            super::execute::on_damage(ctx, caster_guid, e);
            let points = super::druid::bite_points(ctx, caster_guid, e, points);
            let (is_crit, damage, mitigation) =
                roll_spell_damage(ctx, e, hdr, caster_guid, target_guid, points, weapon_crit);
            let source_behavior::SpellMitigation {
                after_resist,
                resisted,
                blocked,
            } = mitigation.apply(damage);
            let roll = SpellDamageRoll {
                is_crit,
                after_resist,
                resisted,
                blocked,
            };
            let (dealt, absorbed) = if roll.deals_damage() {
                crate::combat::deal_blocked_spell_damage(
                    ctx,
                    caster_guid,
                    target_guid,
                    roll.after_resist,
                    roll.blocked,
                    crate::spell::damage_school_mask(hdr.school_mask),
                    roll.attribute_damage(hit_of(
                        ctx,
                        hdr,
                        triggered,
                        // vmangos `prepareDataForTriggerSystem` gives a melee Spell its melee flags.
                        if e.kind == E_FINISHER_DAMAGE
                            || hdr.damage_class == crate::spell::proc::DAMAGE_CLASS_MELEE
                            || super::judgement::is_judgement_of_righteousness(hdr)
                        {
                            crate::combat::HitSource::MeleeSpell
                        } else {
                            crate::combat::HitSource::Spell
                        },
                        roll.is_crit,
                        secondary_target,
                        reflected,
                    )),
                )
            } else {
                (0, 0)
            };
            EffectHit {
                dealt,
                resisted: roll.resisted,
                absorbed,
                blocked: roll.blocked,
                crit: roll.is_crit,
                ..EffectHit::default()
            }
        }
        E_WEAPON_STRIKE => {
            let (Some(caster), Some(target)) = (
                crate::pass::unit(ctx, caster_guid),
                crate::pass::unit(ctx, target_guid),
            ) else {
                return EffectHit::none();
            };
            let strike = crate::combat::WeaponStrike {
                bonus: points,
                percent: e.p0.max(0) as u32,
                normalized: e.p1 & 1 != 0,
                flat_percent: e.p1 & 2 != 0
                    && !caster.is_player()
                    && !crate::creatures::presentation::has_weapon(ctx, caster_guid, false),
                ranged: hdr.attributes & SPELL_ATTR_USES_RANGED_SLOT != 0,
            };
            let strike_crit = landed_crit(ctx, hdr, caster_guid, target_guid, weapon_crit);
            let dmg = crate::combat::weapon_strike_spell_damage(
                ctx,
                &caster,
                &target,
                strike,
                hdr,
                strike_crit,
            );
            if strike.ranged && target_guid != caster_guid {
                // The impact emits the damage log, so this GO carries no damage.
                crate::combat::launch_ranged_strike(ctx, &caster, &target, dmg, hdr, strike_crit);
                return EffectHit::none();
            }
            let (dmg, blocked) = if target_guid == caster_guid {
                (dmg, 0)
            } else {
                crate::combat::block_cast_spell(
                    ctx,
                    &caster,
                    &target,
                    hdr,
                    crate::combat::AttackType::Melee,
                    dmg,
                )
            };
            let (dealt, absorbed) = crate::combat::deal_blocked_spell_damage(
                ctx,
                caster_guid,
                target_guid,
                dmg as i32,
                blocked,
                crate::spell::damage_school_mask(hdr.school_mask),
                hit_of(
                    ctx,
                    hdr,
                    triggered,
                    crate::combat::HitSource::MeleeSpell,
                    strike_crit,
                    secondary_target,
                    reflected,
                ),
            );
            EffectHit {
                blocked,
                crit: strike_crit,
                ..EffectHit::dmg(dealt, absorbed)
            }
        }
        E_JUDGEMENT => {
            super::judgement::cast_seal_judgement(ctx, caster_guid, target_guid);
            EffectHit::none()
        }
        _ => EffectHit::none(),
    }
}

fn apply_restore_effect(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    (caster_guid, target_guid): (u64, u64),
    points: i32,
    can_trigger: bool,
    cast_crit: Option<bool>,
) -> EffectHit {
    match e.kind {
        E_HEAL | E_HEAL_MAX_HEALTH => apply_heal(
            ctx,
            hdr,
            e,
            (caster_guid, target_guid),
            points,
            can_trigger,
            cast_crit,
        ),
        E_ENERGIZE => energize(ctx, e, caster_guid, target_guid, points, |_, _| {}),
        E_CONVERT_RESOURCE if crate::spell::warlock::is_life_tap(e.spell_id) => {
            if e.effect_index == 0 {
                crate::spell::warlock::life_tap(ctx, caster_guid, hdr, e, points);
            }
            EffectHit::none()
        }
        E_CONVERT_RESOURCE => {
            convert_health_to_power(ctx, caster_guid, points);
            EffectHit::none()
        }
        E_DRAIN_MANA => drain_mana(ctx, hdr, e, caster_guid, target_guid, points),
        E_DRAIN_HAPPINESS => drain_happiness(ctx, hdr, e, caster_guid, target_guid, points),
        E_ADD_COMBO => {
            crate::combo::add_combo_point(ctx, caster_guid, target_guid, points);
            EffectHit::none()
        }
        _ => EffectHit::none(),
    }
}

fn apply_dispel(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    (caster_guid, target_guid): (u64, u64),
    level: u8,
    points: i32,
    reflected: bool,
) -> EffectHit {
    let (removed, failed) =
        dispel_target(ctx, caster_guid, target_guid, hdr, e.p0, points, reflected);
    if removed > 0 && e.effect_index == 0 {
        crate::spell::warlock::successful_dispel(ctx, caster_guid, level, e.spell_id);
    }
    crate::native::aura::dispel_log(ctx, caster_guid, target_guid, failed, false);
    log::info!(
        "dispel (cat {}) on {target_guid} removed {removed} stack(s)",
        e.p0
    );
    EffectHit::target(38, target_guid)
}

/// vmangos `Spell::EffectPowerDrain` for happiness: the amount takes the spell damage bonuses.
fn drain_happiness(
    ctx: &ReducerContext,
    hdr: &Spell,
    e: &SpellEffect,
    caster_guid: u64,
    target_guid: u64,
    points: i32,
) -> EffectHit {
    if points < 0 {
        return EffectHit::none();
    }
    let amount = bonuses::spell_damage_done_float(
        ctx,
        hdr,
        e,
        caster_guid,
        target_guid,
        points as f32,
        false,
    );
    let amount = bonuses::spell_damage_taken(ctx, hdr, e, caster_guid, target_guid, amount, 1);
    let amount = bonuses::round_damage(ctx, target_guid, amount);
    let Some(amount) = crate::creatures::drain_pet_happiness(ctx, target_guid, amount) else {
        return EffectHit::none();
    };
    EffectHit::logged(ExecuteLog::PowerDrain {
        guid: target_guid,
        amount,
        power: lyracore_shared::packing::power_type::HAPPINESS,
        multiplier: 0.0,
    })
}

fn mana_return(drained: u32, multiplier: i32, flat: i32, pct: i32) -> f32 {
    let base = if multiplier == 0 {
        1.
    } else {
        multiplier as f32 / 100.
    };
    drained as f32 * (base + flat as f32) * (100. + pct as f32) / 100.
}

// Mana Drain Trigger uses a separate energize spell. Effect 8 also
// restores the drained mana to the caster unless draining itself.
fn drain_mana(
    ctx: &ReducerContext,
    hdr: &Spell,
    e: &SpellEffect,
    caster: u64,
    target: u64,
    points: i32,
) -> EffectHit {
    if points < 0 {
        return EffectHit::none();
    }
    let damage =
        bonuses::spell_damage_done_float(ctx, hdr, e, caster, target, points as f32, false);
    let damage = bonuses::spell_damage_taken(ctx, hdr, e, caster, target, damage, 1);
    let Some(drained) = burn_mana(ctx, target, damage as i32, 100) else {
        return EffectHit::none();
    };
    let mut multiplier = 0.0;
    if target != caster {
        let (flat, pct) = crate::spell::spell_mod(ctx, caster, 27, hdr);
        multiplier = mana_return(1, e.p1, flat, pct);
        if let Some(mut unit) = ctx.db.game_world_entity().guid().find(caster) {
            let gain = bonuses::round_damage(ctx, caster, mana_return(drained, e.p1, flat, pct));
            unit.gain_power(
                lyracore_shared::packing::power_type::MANA,
                gain.max(0) as u32,
            );
            unit.update(ctx);
        }
    }
    EffectHit::logged(ExecuteLog::PowerDrain {
        guid: target,
        amount: drained,
        power: lyracore_shared::packing::power_type::MANA,
        multiplier,
    })
}

fn apply_threat_effect(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    caster_guid: u64,
    target_guid: u64,
    points: i32,
) -> EffectHit {
    match e.kind {
        E_TAUNT => {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(target_guid)
                .map(|t| !t.is_player())
                .unwrap_or(false)
            {
                if crate::threat::taunt(ctx, target_guid, caster_guid) {
                    crate::native::summon::cast_refused(
                        ctx,
                        caster_guid,
                        e.spell_id,
                        CastRefusalReason::Unreported,
                    );
                } else {
                    return EffectHit::target(114, target_guid);
                }
            }
            EffectHit::none()
        }
        E_THREAT => {
            let entities = ctx.db.game_world_entity();
            if entities
                .guid()
                .find(caster_guid)
                .is_some_and(|caster| !caster.dead)
                && entities
                    .guid()
                    .find(target_guid)
                    .is_some_and(|target| crate::threat::can_have_threat_list(ctx, &target))
            {
                crate::threat::add_effect_threat(
                    ctx,
                    target_guid,
                    caster_guid,
                    crate::spell::modified_threat(ctx, caster_guid, hdr, points as f32),
                    hdr.school_mask,
                    hdr.attributes_ex & crate::spell::tables::SPELL_ATTR_EX_NO_THREAT == 0,
                );
                return EffectHit::target(63, target_guid);
            }
            EffectHit::none()
        }
        E_INTERRUPT => EffectHit {
            execute: interrupt_cast_and_lock(ctx, target_guid, hdr.duration_ms)
                .into_iter()
                .map(|spell| ExecuteLog::Interrupt {
                    guid: target_guid,
                    spell,
                })
                .collect(),
            ..EffectHit::default()
        },
        E_NEXT_SWING => {
            // Vanilla charges a queued strike when its swing fires, including a miss.
            crate::combat::queued_strike::queue(ctx, caster_guid, e.spell_id);
            EffectHit::none()
        }
        _ => EffectHit::none(),
    }
}

fn apply_reposition_effect(
    ctx: &ReducerContext,
    e: &SpellEffect,
    caster_guid: u64,
    target_guid: u64,
    points: i32,
    dest: Option<(f32, f32, f32)>,
) -> EffectHit {
    match e.kind {
        E_KNOCK_BACK => {
            crate::spell::knock_back::knock_back(ctx, caster_guid, target_guid, e, points, dest);
            EffectHit::none()
        }
        // Charge starts at launch even on a miss.
        E_CHARGE => EffectHit::none(),
        E_BLINK => {
            if !crate::creatures::u2_e::noth::blink(ctx, caster_guid, e.spell_id, e.radius_yd) {
                blink_forward(ctx, caster_guid, e.radius_yd);
            }
            EffectHit::none()
        }
        E_RECALL_HOME => {
            if let Err(refusal) = crate::character::recall_to_home(ctx, caster_guid) {
                spacetimedb::log::info!("recall: {caster_guid} stays put: {refusal}");
            }
            EffectHit::none()
        }
        E_TELEPORT_UNITS => {
            teleport_to_spell_position(ctx, e.spell_id, target_guid);
            EffectHit::none()
        }
        E_DISMOUNT => {
            // Older imports only encoded mount dispels, with no parameter.
            if matches!(e.p0, 0 | 21) {
                crate::mount::dismount(ctx, target_guid);
            }
            crate::spell::immunity_purge::dispel_mechanic(
                ctx,
                target_guid,
                if e.p0 == 0 { 21 } else { e.p0 },
            );
            EffectHit::target(108, target_guid)
        }
        _ => EffectHit::none(),
    }
}

/// vmangos `Spell::EffectTeleportUnits` allows only players to change maps.
fn teleport_relative(
    ctx: &ReducerContext,
    e: &SpellEffect,
    caster: u64,
    target: u64,
    dest: Option<(f32, f32, f32)>,
) {
    let units = ctx.db.game_world_entity();
    let (Some(source), Some(mut victim)) = (units.guid().find(caster), units.guid().find(target))
    else {
        return;
    };
    if crate::taxi::is_in_flight(ctx, target) {
        return;
    }
    let origin = crate::world::position(ctx, &source);
    let point = super::scripted_effect::destination(ctx, e, caster, target, dest).flatten();
    let (x, y, z) = match point {
        Some(point) => point,
        None if e.p1 == 43 => {
            let distance = e.radius_yd
                + crate::combat::reach::bounding_radius(ctx, &source)
                + crate::combat::reach::bounding_radius(ctx, &victim);
            let (x, y) = blink_dest(origin.x, origin.y, origin.orientation, distance);
            (x, y, origin.z)
        }
        None => return,
    };
    let facing = if e.p1 == 43 {
        ((y - origin.y).atan2(x - origin.x) - std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU)
    } else {
        crate::world::position(ctx, &victim).orientation
    };
    if victim.is_player() {
        let _ = crate::world::leap(
            ctx,
            target,
            victim.map_id,
            victim.instance_id,
            [x, y, z, facing],
        );
    } else {
        victim.leg_ends_ms = 0;
        victim.turn(facing);
        victim
            .place(x, y, z, crate::world::MoveClock::Unchanged)
            .unexplored();
        crate::creatures::leg::park_facing(ctx, &victim.update(ctx), facing);
    }
}

fn teleport_to_spell_position(ctx: &ReducerContext, spell_id: u32, target_guid: u64) {
    let Some(to) = ctx
        .db
        .game_spell_target_position()
        .spell_id()
        .find(spell_id)
    else {
        log::info!("spell {spell_id} E_TELEPORT_UNITS has no target position");
        return;
    };
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(target_guid) else {
        return;
    };
    if !unit.is_player() {
        if unit.map_id == to.map_id {
            unit.leg_ends_ms = 0;
            unit.turn(to.orientation);
            unit.place(to.x, to.y, to.z, crate::world::MoveClock::Unchanged)
                .unexplored();
            crate::creatures::leg::park_facing(ctx, &unit.update(ctx), to.orientation);
        }
        return;
    }
    if crate::taxi::is_in_flight(ctx, target_guid) {
        return;
    }
    let pose = [to.x, to.y, to.z, to.orientation];
    let moved = if to.map_id == unit.map_id {
        crate::world::leap(ctx, target_guid, unit.map_id, unit.instance_id, pose)
    } else {
        crate::world::teleport(ctx, target_guid, to.map_id, 0, pose)
    };
    if let Err(refusal) = moved {
        log::info!("spell {spell_id} teleport: {target_guid} stays put: {refusal}");
    }
}

/// vmangos `Spell::DoCreateItem`: another caster's cast fills the bags of the Character it targets.
fn apply_inventory_effect(
    ctx: &ReducerContext,
    e: &SpellEffect,
    caster_guid: u64,
    target_guid: u64,
    points: i32,
) -> EffectHit {
    match e.kind {
        E_CREATE_ITEM => {
            let product = crate::spell::warlock::product(ctx, target_guid, e);
            let result = ctx
                .db
                .game_world_entity()
                .guid()
                .find(target_guid)
                .filter(|unit| unit.is_player())
                .ok_or_else(|| {
                    crate::actor::ActionRefusal::from(
                        "create item requires a player target".to_string(),
                    )
                })
                .and_then(|_| {
                    let mut plan = crate::items::ItemStoragePlan::read(ctx, target_guid);
                    plan.create_item(ctx, product, points)?;
                    plan.commit_with_source(ctx, crate::items::ItemPush::SPELL_CREATED)
                });
            super::resolve::crafted_item_hit(e.spell_id, result)
        }
        E_PICKPOCKET => {
            crate::loot::pick_pocket(ctx, caster_guid, target_guid);
            EffectHit::none()
        }
        _ => EffectHit::none(),
    }
}

fn cooldown_reset(effect: &SpellEffect) -> Option<impl Fn(&Spell) -> bool> {
    use lyracore_shared::spell::taxonomy::SPELL_FAMILY_ROGUE;

    const SPELL_FAMILY_MAGE: u8 = 3;
    const SPELL_FAMILY_HUNTER: u8 = 9;
    const FROST: u8 = 0x10;
    const PREPARATION: u32 = 14185;
    const COLD_SNAP: u32 = 12472;
    const READINESS: u32 = 23989;
    const REFOCUS: u32 = 24531;
    // SpellClassMask.h: Arcane Shot, Multi-Shot, Volley and Aimed Shot.
    const REFOCUS_SHOTS: u64 = (1 << 11) | (1 << 12) | (1 << 13) | (1 << 17);
    let eligible: fn(&Spell) -> bool = match (effect.spell_id, effect.effect_index) {
        (PREPARATION, _) => |spell| spell.family_name == SPELL_FAMILY_ROGUE,
        (COLD_SNAP, 0) => {
            |spell| spell.family_name == SPELL_FAMILY_MAGE && spell.school_mask & FROST != 0
        }
        (REFOCUS, 0) => |spell| {
            spell.family_name == SPELL_FAMILY_HUNTER
                && spell.spell_id != REFOCUS
                && spell.family_flags & REFOCUS_SHOTS != 0
        },
        (READINESS, 0) => {
            |spell| spell.family_name == SPELL_FAMILY_HUNTER && spell.spell_id != READINESS
        }
        _ => return None,
    };
    // The importer stores vmangos GetRecoveryTime() in cooldown_ms.
    Some(move |spell: &Spell| spell.cooldown_ms > 0 && eligible(spell))
}

// vmangos Player::RemoveSomeCooldown clears each matching timer on the caster's client too.
fn reset_cooldowns(ctx: &ReducerContext, caster: u64, effect: &SpellEffect) {
    use crate::game_spell_cd;

    let Some(matches) = cooldown_reset(effect) else {
        return;
    };
    if !ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .is_some_and(|unit| unit.is_player())
    {
        return;
    }
    let cooldowns = ctx.db.game_spell_cd();
    for row in cooldowns.by_caster().filter(&caster).collect::<Vec<_>>() {
        if ctx
            .db
            .game_spell()
            .spell_id()
            .find(row.spell_id)
            .as_ref()
            .is_some_and(&matches)
        {
            cooldowns.id().delete(row.id);
            crate::native::spell::clear_cooldown(ctx, caster, row.spell_id);
        }
    }
}

/// vmangos RogueVanishScript replaces effect 1, leaving the temporary buff in effect 0.
fn vanish(ctx: &ReducerContext, target: u64) {
    use crate::game_spell_cd;
    use lyracore_shared::spell::taxonomy::SPELL_FAMILY_ROGUE;

    control::purge_for_vanish(ctx, target);
    let Some(player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .filter(|u| u.is_player())
    else {
        return;
    };
    // Player::CastHighestStealthRank reads only ranks still shown in the spellbook.
    let spells = ctx.db.game_spell();
    let Some(stealth) = active_spells(ctx, target)
        .into_iter()
        .filter_map(|id| spells.spell_id().find(id))
        .find(|s| s.family_name == SPELL_FAMILY_ROGUE && s.family_flags & 0x0040_0000 != 0)
    else {
        return;
    };
    let id = stealth.spell_id;
    let effects: Vec<_> = ctx.db.game_spell_effect().by_spell().filter(id).collect();
    if control::is_immune_to_spell(ctx, target, target, &stealth, &effects) {
        return;
    }
    if !crate::items::equip::spell_ready(ctx, target, id, stealth.category) {
        let cooldowns = ctx.db.game_spell_cd();
        if let Some(row) = cooldowns
            .by_caster()
            .filter(target)
            .find(|row| row.spell_id == id)
        {
            cooldowns.id().delete(row.id);
            crate::native::spell::clear_cooldown(ctx, target, id);
        }
    }
    let request = CastRequest::new(target, id, player.level as u8, target);
    if let Err(err) = super::resolve::resolve_trigger_cast(ctx, &request) {
        log::info!("Vanish could not trigger Stealth {id}: {err}");
    }
}

fn tonk_distance(distance_sq: f32, radii: f32) -> Option<f32> {
    let gap = (distance_sq.sqrt() - radii).max(0.0);
    (gap < 5.0).then_some(gap)
}

fn control_tonk(ctx: &ReducerContext, caster: u64, level: u8) {
    use crate::creatures::eventai::{movement::apply_relay_walking, RelayForcedMovement};
    use lyracore_shared::movement_flags::WALK_MODE;

    let units = ctx.db.game_world_entity();
    let Some(source) = units.guid().find(caster) else {
        return;
    };
    let radius = crate::combat::reach::bounding_radius(ctx, &source);
    let nearest = units
        .by_entry()
        .filter(15328u32)
        .filter(|u| {
            !u.dead && crate::helpers::in_same_partition(u, source.map_id, source.instance_id)
        })
        .filter_map(|u| {
            let gap = tonk_distance(
                crate::world::distance_sq(ctx, &source, &u),
                radius + crate::combat::reach::bounding_radius(ctx, &u),
            )?;
            Some((gap.to_bits(), u.guid))
        })
        .min();
    let Some((_, guid)) = nearest else { return };
    if let Err(err) = apply_relay_walking(ctx, guid, RelayForcedMovement::Run) {
        log::info!("RC Tank Control could not change running mode for {guid}: {err}");
    }
    if let Some(mut tonk) = units
        .guid()
        .find(guid)
        .filter(|u| u.movement_flags & WALK_MODE != 0)
    {
        tonk.movement_flags &= !WALK_MODE;
        tonk.update(ctx);
        crate::native::charm::walk_mode(ctx, guid, false);
    }
    if let Err(err) = super::cast_triggered(ctx, caster, 24937, level, guid) {
        log::info!("RC Tank Control could not possess {guid}: {err}");
    }
}

fn apply_delegating_effect(
    ctx: &ReducerContext,
    e: &SpellEffect,
    (immediate_caster, caster_guid): (u64, u64),
    target_guid: u64,
    level: u8,
) -> EffectHit {
    match e.kind {
        E_TRIGGER => {
            if matches!(e.spell_id, 1856 | 1857 | 27617)
                && e.effect_index == 1
                && e.trigger_spell == 18461
            {
                vanish(ctx, target_guid);
            } else if e.trigger_spell != 0 && e.trigger_spell != e.spell_id {
                if let Err(err) = super::resolve::resolve_trigger_cast(
                    ctx,
                    &CastRequest::new(caster_guid, e.trigger_spell, level, target_guid),
                ) {
                    log::info!(
                        "spell {} triggered {} which did not resolve: {}",
                        e.spell_id,
                        e.trigger_spell,
                        err
                    );
                }
            }
            EffectHit::none()
        }
        E_INSTAKILL | E_SCRIPTED
            if e.spell_id == 18788 && e.effect_index == 0 && e.target == T_CASTER_PET =>
        {
            crate::spell::warlock::sacrifice(ctx, caster_guid, target_guid, level);
            EffectHit::none()
        }
        E_SCRIPTED if e.spell_id == 3488 && caster_guid == target_guid => {
            crate::creatures::regional_ai::resurrection(ctx, caster_guid, e.effect_index);
            EffectHit::none()
        }
        // DeathFromBelowCannonFireScript::OnCheckTarget filters the area above.
        // Spell::EffectInstaKill deals the target's remaining health as final damage.
        E_INSTAKILL | E_SCRIPTED
            if e.kind == E_INSTAKILL
                || (e.spell_id == 4170 && e.effect_index == 0 && e.target == T_AREA_ENEMY) =>
        {
            if let Some(unit) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(target_guid)
                .filter(|unit| {
                    !unit.dead
                        && cannon_target_allowed(e.spell_id, unit.is_player(), || {
                            crate::pvp::affecting_character(ctx, unit).is_some()
                        })
                })
            {
                crate::native::spell::instant_kill(ctx, caster_guid, target_guid, e.spell_id);
                let damage = crate::combat::final_damage(ctx, target_guid, unit.health);
                let hit = crate::combat::Hit::instant_kill(e.spell_id);
                crate::combat::apply_hit(ctx, caster_guid, target_guid, damage, hit);
            }
            EffectHit::none()
        }
        E_SCRIPTED if e.p1 == 46 => {
            crate::creatures::rest::finish_spawn(ctx, target_guid);
            EffectHit::none()
        }
        E_SCRIPTED if e.spell_id == 20178 && e.effect_index == 0 => {
            crate::combat::swing::reckoning(ctx, target_guid);
            EffectHit::none()
        }
        E_SCRIPTED if matches!(e.spell_id, 4050 | 23853) => {
            super::cooldown::scripted(ctx, e.spell_id, caster_guid, target_guid);
            EffectHit::none()
        }
        E_SCRIPTED if e.spell_id == 24936 && e.effect_index == 0 => {
            control_tonk(ctx, caster_guid, level);
            EffectHit::none()
        }
        E_SCRIPTED if lyracore_shared::trainer::teaches_pet(e.kind, e.target) => {
            if e.trigger_spell != 0 {
                crate::creatures::pet_training::teach(ctx, target_guid, e.trigger_spell);
            } else {
                crate::creatures::pet_training::change_pet_aura(ctx, caster_guid, e.spell_id, true);
            }
            EffectHit::none()
        }
        // WarriorWrathScript::OnEffectExecute grants the one-charge cost modifier.
        E_SCRIPTED if e.spell_id == 21977 && e.effect_index == 0 => {
            if let Err(err) = super::cast_triggered(ctx, caster_guid, 21887, level, target_guid) {
                log::info!("Warrior’s Wrath could not grant 21887 to {target_guid}: {err}");
            }
            EffectHit::none()
        }
        E_SCRIPTED if crate::quest::smokey::explosives(e) => {
            crate::quest::smokey::detonate(ctx, caster_guid);
            EffectHit::none()
        }
        E_SCRIPTED => {
            reset_cooldowns(ctx, caster_guid, e);
            // vMaNGOS d9173eca Spell::EffectScriptEffect reaches ScriptsStart only
            // after the named handlers, with m_caster and the hit unit.
            if e.p1 == 77 && target_guid != 0 {
                crate::creatures::start_script(
                    ctx,
                    lyracore_shared::eventai::ScriptTable::Spell,
                    e.spell_id,
                    immediate_caster,
                    target_guid,
                );
            }
            if e.script_id != 0 {
                // An earlier effect can change or remove this script after the cast Gates ran.
                if let Some(script) = ctx.db.game_script().script_id().find(e.script_id) {
                    if script.enabled {
                        let event = crate::runtime_script::ScriptEvent {
                            name: format!("spell_effect:{}:{}", e.spell_id, e.effect_index),
                            actor: crate::runtime_script::EntityView::read(ctx, caster_guid),
                            target: crate::runtime_script::EntityView::read(ctx, target_guid),
                            ..crate::runtime_script::ScriptEvent::default()
                        };
                        crate::runtime_script::invoke_by_identity(
                            ctx,
                            crate::runtime_script::RuntimeScript {
                                name: &script.name,
                                source: &script.source,
                            },
                            &event,
                        );
                    }
                }
            }
            EffectHit::none()
        }
        E_CAST_FRIEND_OR_FOE => {
            super::friend_or_foe::apply(ctx, e, caster_guid, target_guid, level);
            EffectHit::none()
        }
        _ => EffectHit::none(),
    }
}

fn resurrection_hit(offered: bool, flat: bool, target: u64) -> EffectHit {
    if offered {
        EffectHit::target(if flat { 113 } else { 18 }, target)
    } else {
        EffectHit::none()
    }
}

fn apply_character_effect(
    ctx: &ReducerContext,
    e: &SpellEffect,
    hdr: &Spell,
    caster_guid: u64,
    target_guid: u64,
    points: i32,
    dest: Option<(f32, f32, f32)>,
) -> EffectHit {
    match e.kind {
        E_RESURRECT => {
            if let Some(t) = ctx.db.game_world_entity().guid().find(target_guid) {
                if t.dead && !t.is_player() && e.p0_kind == P_FLAT_MANA {
                    crate::creatures::hunter_pet::resurrect_pet(
                        ctx,
                        t,
                        caster_guid,
                        points.max(1) as u32,
                    );
                    return EffectHit::none();
                }
                if t.dead && t.is_player() {
                    let caster_name = ctx
                        .db
                        .game_character()
                        .guid()
                        .find(caster_guid)
                        .map(|c| c.name)
                        .unwrap_or_default();
                    let (health, mana) = if e.p0_kind == P_FLAT_MANA {
                        (points.max(1) as u32, e.p0.max(0) as u32)
                    } else {
                        resurrection_percent(&t, points)
                    };
                    let site = ctx
                        .db
                        .game_world_entity()
                        .guid()
                        .find(caster_guid)
                        .filter(WorldEntity::is_player)
                        .map(|caster| {
                            let at = crate::world::position(ctx, &caster);
                            crate::spell::tables::ResurrectionSite {
                                map_id: caster.map_id,
                                instance_id: caster.instance_id,
                                x: at.x,
                                y: at.y,
                                z: at.z,
                                orientation: at.orientation,
                            }
                        });
                    let offered = ResurrectRequest {
                        site,
                        health,
                        mana,
                        target_guid,
                        target_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                        caster_guid,
                        caster_name,
                        points,
                        created_at: crate::time::now(ctx),
                    }
                    .insert(ctx);
                    return resurrection_hit(offered, e.p0_kind == P_FLAT_MANA, target_guid);
                }
            }
            EffectHit::none()
        }
        E_SUMMON_PET => {
            // Call Pet (883) is SPELL_EFFECT_SUMMON_PET with no creature entry.
            match e.p0.max(0) as u32 {
                0 => crate::creatures::call_hunter_pet(ctx, caster_guid),
                entry => crate::creatures::summon_pet(ctx, caster_guid, entry, e.spell_id),
            }
            crate::creatures::pet_of(ctx, caster_guid)
                .filter(|pet| !pet.dead && (e.p0 == 0 || pet.entry == e.p0 as u32))
                .map_or_else(EffectHit::none, |pet| EffectHit::target(56, pet.guid))
        }
        E_REVIVE_PET => {
            crate::creatures::revive_hunter_pet(ctx, caster_guid, points);
            EffectHit::none()
        }
        E_DISMISS_PET => {
            let Some(pet) = crate::creatures::pet_of(ctx, caster_guid).filter(|pet| !pet.dead)
            else {
                return EffectHit::none();
            };
            crate::creatures::dismiss_live_pet(ctx, caster_guid);
            EffectHit::target(102, pet.guid)
        }
        E_TAME_CREATURE => {
            crate::creatures::tame_effect(ctx, caster_guid, target_guid, e.spell_id);
            EffectHit::none()
        }
        E_SUMMON_OBJECT if e.spell_id == crate::pvp::silithyst::DROP && e.p0 == 181597 => {
            crate::pvp::silithyst::place_mound(ctx, caster_guid, hdr.duration_ms)
                .map_or_else(EffectHit::none, |guid| EffectHit::target(76, guid))
        }
        E_SUMMON_OBJECT
            if matches!(
                (e.spell_id, e.p0),
                (19588, 177746) | (26392, 180876 | 180877)
            ) || matches!(e.p0, 180851 | 180854..=180858 | 180860..=180865) =>
        {
            let seconds = hdr.duration_ms / 1_000;
            if seconds > 0 {
                let visual = crate::gameobject::script::ObjectSummon {
                    entry: e.p0 as u32,
                    seconds,
                    x_bits: 0,
                    y_bits: 0,
                    z_bits: 0,
                    orientation_bits: 0,
                };
                // Wild traps have no owner. Their self-targeted spells must
                // run on the player who entered the trap, even after Omen despawns.
                let placed = if e.spell_id == 26392 {
                    crate::helpers::live_entity(ctx, caster_guid).and_then(|unit| {
                        visual
                            .place_at(
                                ctx,
                                (unit.map_id, unit.instance_id),
                                crate::world::position(ctx, &unit),
                                0,
                                [0.0; 4],
                            )
                            .map(|go| crate::gameobject::script::client_id(ctx, &go))
                    })
                } else {
                    visual.place_for_cast(ctx, caster_guid)
                };
                match placed {
                    Ok(guid) => return EffectHit::target(76, guid),
                    Err(error) => spacetimedb::log::warn!("object summon failed: {error}"),
                }
            }
            EffectHit::none()
        }
        E_SUMMON_OBJECT => {
            super::scripted_effect::destination(ctx, e, caster_guid, target_guid, dest)
                .and_then(|point| crate::summoning_ritual::place(ctx, caster_guid, hdr, e, point))
                .map_or_else(EffectHit::none, |guid| EffectHit::target(50, guid))
        }
        E_SUMMON_PLAYER => {
            crate::summoning_ritual::summon_to_caster(ctx, caster_guid, target_guid);
            EffectHit::none()
        }
        E_LEARN_SPELL => {
            crate::spell::learn_from_effect(ctx, target_guid, e.trigger_spell);
            EffectHit::none()
        }
        E_QUEST_COMPLETE => {
            // vmangos `Spell::EffectQuestComplete`; a unit without the quest in its log has no row.
            crate::quest::event_happened(ctx, target_guid, e.p0.max(0) as u32);
            EffectHit::none()
        }
        E_ADD_HONOR => {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(target_guid)
                .is_some_and(|unit| unit.is_player())
            {
                crate::honor::award_bonus(ctx, target_guid, points.max(0) as u32);
            }
            EffectHit::none()
        }
        E_REPUTATION => {
            crate::reputation::reward_spell(ctx, target_guid, e.p0.max(0) as u32, points);
            EffectHit::none()
        }
        _ => EffectHit::none(),
    }
}

fn apply_heal(
    ctx: &ReducerContext,
    hdr: &Spell,
    e: &SpellEffect,
    (caster_guid, target_guid): (u64, u64),
    points: i32,
    can_trigger: bool,
    cast_crit: Option<bool>,
) -> EffectHit {
    let Some(target) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target_guid)
        .filter(|t| !t.dead)
    else {
        return EffectHit::none();
    };
    if let Some(child) = bonuses::scripted_heal_child(hdr) {
        // EffectScriptEffect sends the triggered GO before heal procs or health changes.
        let launch = crate::SpellCastEvent {
            target_guid,
            ..crate::SpellCastEvent::signal(
                ctx,
                caster_guid,
                child,
                crate::spell::SpellCastEventKind::Go,
            )
        };
        crate::native::spell::cast_launch(
            ctx,
            &launch,
            None,
            &[(target_guid, 0)],
            true,
            crate::spell::CAST_MISS_NONE,
        );
    }
    let maximum = e.kind == E_HEAL_MAX_HEALTH;
    let fixed = !maximum
        && (hdr.custom_flags & custom::FIXED_DAMAGE != 0
            || hdr.attributes_ex_3 & SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS != 0);
    let scaled = if maximum {
        // EffectHealMaxHealth takes only percentage modifiers, even on a magic spell.
        let health = ctx
            .db
            .game_world_entity()
            .guid()
            .find(caster_guid)
            .map_or(target.max_health, |caster| caster.max_health);
        health as f32 * bonuses::flag_multiplier(ctx, caster_guid, 136)
    } else {
        let Some(points) = super::druid::heal_points(ctx, target_guid, e, points) else {
            return EffectHit::none();
        };
        bonuses::healing_done(ctx, hdr, e, caster_guid, points)
    };
    let scaled = bonuses::healing_taken(ctx, hdr, e, target_guid, scaled, 1);
    let crit = cast_crit.unwrap_or_else(|| {
        let chance = nonweapon_crit_chance(hdr, || magic_crit_chance(ctx, hdr, caster_guid))
            .map_or(0.0, |chance| {
                crate::spell::modified_crit_chance(ctx, caster_guid, hdr, chance)
            });
        let draw = crate::conformance_rolls::draw(
            ctx,
            crate::conformance_rolls::RollStream::Caster(caster_guid),
        );
        hdr.cast_flags & CAST_FLAG_CANNOT_CRIT == 0
            && crate::spell::rolls::chance_succeeds(chance, draw)
    }) && !fixed;
    // Ordinary heals enter DoAllEffectOnTarget only for nonzero m_healing.
    // Mechanical repairs call DealHeal directly and truncate its argument.
    let mechanical = e.kind == E_SCRIPTED;
    if !mechanical && scaled <= 0.0 {
        return EffectHit::none();
    }
    let scaled = if mechanical {
        scaled as i32
    } else if crit {
        let base = scaled as i32;
        let bonus = apply_spell_crit(base, true) - base;
        base + (bonus as f32
            * bonuses::CreatureBonus::of(ctx, caster_guid, target_guid).crit_multiplier)
            as i32
    } else {
        bonuses::round_damage(ctx, target_guid, scaled)
    };
    if can_trigger {
        crate::spell::proc::direct_heal(ctx, caster_guid, target_guid, hdr, crit, scaled);
    }
    // Spell::DoAllEffectOnTarget procs and logs the roll. DealHeal returns
    // only the health gained for threat, including zero on a full target.
    let gain = heal_unit(ctx, target_guid, scaled);
    // EffectHealMechanical calls DealHeal outside the normal spell hit pass.
    if !mechanical {
        crate::threat::add_spell_heal_threat(
            ctx,
            caster_guid,
            target_guid,
            gain,
            hdr.spell_id,
            crate::threat::HealDelivery::Direct,
        );
    }
    EffectHit {
        healed: Some(scaled.max(0) as u32),
        crit,
        ..EffectHit::default()
    }
}

// SpellEffects.cpp EffectHealthLeech heals the casting holder before the
// original caster deals damage. Build 5875 gives 25373 a multiple of two.
fn consume_heal(damage: f32, health: u32) -> f32 {
    damage.clamp(0.0, health as f32) * 2.0
}

/// The caster's heal from vmangos `Spell::EffectHealthLeech`: the damage after spell bonuses,
/// capped at the target's health and before any mitigation, times the multiple.
fn health_leech_heal(damage: f32, target_health: u32, multiple: f32) -> f32 {
    (damage.max(0.0) as u32).min(target_health) as f32 * multiple
}

/// An `E_DAMAGE` row from SPELL_EFFECT_HEALTH_LEECH heals a living caster when it reaches a living
/// target; `p1` is the multiple in hundredths. The damage itself stays with the damage effect.
pub(super) fn leech_to_caster(
    ctx: &ReducerContext,
    hdr: &Spell,
    effect: &SpellEffect,
    caster_guid: u64,
    target_guid: u64,
    points: i32,
) {
    if effect.kind != E_DAMAGE || effect.p1 <= 0 || points < 0 {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let (Some(caster), Some(target)) = (
        entities.guid().find(caster_guid).filter(|u| !u.dead),
        entities.guid().find(target_guid).filter(|u| !u.dead),
    ) else {
        return;
    };
    let damage = bonuses::spell_damage_done_float(
        ctx,
        hdr,
        effect,
        caster_guid,
        target_guid,
        points as f32,
        false,
    );
    let damage = bonuses::spell_damage_taken(ctx, hdr, effect, caster_guid, target_guid, damage, 1);
    let multiple = crate::spell::leech::effect_multiple(
        ctx,
        hdr.spell_id,
        caster_guid,
        effect.p1 as f32 / 100.0,
    );
    let heal = bonuses::round_damage(
        ctx,
        caster_guid,
        health_leech_heal(damage, target.health, multiple),
    );
    heal_unit(ctx, caster_guid, heal);
    // SpellCaster::DealHeal logs the heal when the caster or the healed unit is a Character.
    if caster.is_player() {
        SpellCastEvent::insert(
            ctx,
            SpellCastEvent {
                healed: heal.max(0) as u32,
                ..SpellCastEvent::tick_log(
                    ctx,
                    caster_guid,
                    hdr.spell_id,
                    &caster,
                    SpellCastEventKind::LeechHealLog,
                )
            },
        );
    }
}

fn consume_leech(
    ctx: &ReducerContext,
    hdr: &Spell,
    effect: &SpellEffect,
    holder: u64,
    points: i32,
) {
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(holder)
        .filter(|u| !u.dead)
    else {
        return;
    };
    let damage =
        bonuses::spell_damage_done_float(ctx, hdr, effect, holder, holder, points as f32, false);
    let damage = bonuses::spell_damage_taken(ctx, hdr, effect, holder, holder, damage, 1);
    let heal = bonuses::round_damage(ctx, holder, consume_heal(damage, unit.health));
    heal_unit(ctx, holder, heal);
    if unit.is_player() {
        SpellCastEvent::insert(
            ctx,
            SpellCastEvent {
                healed: heal as u32,
                ..SpellCastEvent::tick_log(
                    ctx,
                    holder,
                    hdr.spell_id,
                    &unit,
                    SpellCastEventKind::LeechHealLog,
                )
            },
        );
    }
}

pub(crate) fn apply_direct_heal(
    ctx: &ReducerContext,
    healer_guid: u64,
    target_guid: u64,
    basis: i32,
) -> u32 {
    let effective = heal_unit(ctx, target_guid, basis);
    crate::threat::add_heal_threat(ctx, healer_guid, target_guid, effective);
    effective
}

fn heal_unit(ctx: &ReducerContext, target_guid: u64, basis: i32) -> u32 {
    let Some(mut t) = ctx.db.game_world_entity().guid().find(target_guid) else {
        return 0;
    };
    if matches!(t.entry, 16136 | 16172) && !t.is_player() {
        return 0;
    }
    let before = t.health;
    twins::mirror(ctx, &t, twins::Change::Heal(basis.max(0) as u32), None);
    t.health = healed_value(t.health, t.max_health, basis);
    let effective = t.health.saturating_sub(before);
    t.update(ctx);
    effective
}

fn convert_health_to_power(ctx: &ReducerContext, caster_guid: u64, amount: i32) {
    let amount = amount.max(0) as u32;
    if let Some(mut c) = ctx.db.game_world_entity().guid().find(caster_guid) {
        let drain = amount.min(c.health.saturating_sub(1));
        c.health -= drain;
        c.power = energized_value(c.power, c.max_power, drain as i32);
        c.update(ctx);
    }
}

/// EnergizeBySpell reports the full grant before the power update. Immediate casts
/// carry it on their cast event, while missiles send one packet per effect here.
pub(super) fn energize(
    ctx: &ReducerContext,
    e: &SpellEffect,
    caster_guid: u64,
    target_guid: u64,
    points: i32,
    log: impl FnOnce(u8, u32),
) -> EffectHit {
    let mut hit = EffectHit::none();
    if let Some(mut unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target_guid)
        .filter(|unit| !unit.dead)
    {
        if let (Some(pool), Ok(amount)) =
            (unit.energized_pool(e.p0_kind, e.p0), u32::try_from(points))
        {
            log(pool.power_type, amount);
            unit.gain_power(pool.power_type, amount);
            hit.energized = amount;
            hit.power_type = pool.power_type;
            unit.update(ctx);
        }
    }
    if e.enters_combat {
        crate::combat::enter_combat(ctx, caster_guid);
    }
    hit
}

pub(super) fn burn_mana(ctx: &ReducerContext, target: u64, points: i32, ratio: i32) -> Option<u32> {
    let mut unit = ctx.db.game_world_entity().guid().find(target)?;
    if unit.dead || (unit.unit_bytes_0 >> 24) as u8 != lyracore_shared::packing::power_type::MANA {
        return None;
    }
    let drained = mana_burn_drain(unit.power, points);
    if drained == 0 {
        return None;
    }
    unit.power -= drained;
    unit.update(ctx);
    Some(mana_burn_damage(drained, ratio))
}

fn mana_burn_drain(power: u32, points: i32) -> u32 {
    (points.max(0) as u32).min(power)
}

// ratio_bp is a percent despite its name; Mana Burn imports 0.5 as 50.
fn mana_burn_damage(drained: u32, ratio_bp: i32) -> u32 {
    let ratio_bp = if ratio_bp <= 0 { 100 } else { ratio_bp as u32 };
    (drained as u64 * ratio_bp as u64 / 100) as u32
}

fn stop_at_reach(
    start: (f32, f32, f32),
    path: &mut Vec<(f32, f32, f32)>,
    target: (f32, f32, f32),
    reach: f32,
    clear: impl Fn((f32, f32, f32)) -> bool,
) {
    use lyracore_shared::movement_path::distance;
    let mut previous = start;
    for i in 0..path.len() {
        let (x, y, z) = path[i];
        if distance(path[i], target) < reach {
            // Intersect the checked segment with the reach sphere, even on a turn.
            let (dx, dy, dz) = (previous.0 - x, previous.1 - y, previous.2 - z);
            let (rx, ry, rz) = (target.0 - x, target.1 - y, target.2 - z);
            let length_sq = dx * dx + dy * dy + dz * dz;
            let dot = rx * dx + ry * dy + rz * dz;
            let inside = reach * reach - (rx * rx + ry * ry + rz * rz);
            let t = if length_sq > 0. {
                ((dot + (dot * dot + length_sq * inside).max(0.).sqrt()) / length_sq).min(1.)
            } else {
                1.
            };
            let stop = (x + dx * t, y + dy * t, z + dz * t);
            if clear(stop) {
                path[i] = stop;
                path.truncate(i + 1);
                return;
            }
        }
        previous = path[i];
    }
}

fn blink_dest(x: f32, y: f32, orientation: f32, yd: f32) -> (f32, f32) {
    (x + orientation.cos() * yd, y + orientation.sin() * yd)
}

// One-yard clearance keeps the caster collision radius outside the hit plane.
const BLINK_CLEARANCE_YD: f32 = 1.0;

pub(crate) fn blink_forward(ctx: &ReducerContext, caster_guid: u64, dist_yd: f32) {
    let Some(caster) = ctx.db.game_world_entity().guid().find(caster_guid) else {
        return;
    };
    // The teleport halts any leg, so the blink starts where the caster is.
    let from = crate::world::position(ctx, &caster);
    let (fx, fy) = blink_dest(from.x, from.y, from.orientation, dist_yd);
    let a = [from.x, from.y, from.z];
    let b = [fx, fy, from.z];
    let mut yd = match crate::vmap::collision_ray(ctx, caster.map_id, caster.instance_id, a, b) {
        Some(hit) => {
            let dx = hit[0] - from.x;
            let dy = hit[1] - from.y;
            (dx * dx + dy * dy).sqrt() - BLINK_CLEARANCE_YD
        }
        None => dist_yd,
    };
    while yd > 0.0 {
        let (nx, ny) = blink_dest(from.x, from.y, from.orientation, yd);
        if crate::vmap::vmap_enabled(ctx, caster.map_id)
            || crate::nav::has_los(
                ctx,
                caster.map_id,
                caster.instance_id,
                from.point(),
                (nx, ny, from.z),
            )
        {
            let pose = [nx, ny, from.z, from.orientation];
            let (map_id, instance_id) = (caster.map_id, caster.instance_id);
            if let Err(refusal) = crate::world::leap(ctx, caster_guid, map_id, instance_id, pose) {
                spacetimedb::log::info!("blink: {caster_guid} stays put: {refusal}");
            }
            return;
        }
        yd -= 2.0;
    }
}

pub(super) fn charge_to_target(
    ctx: &ReducerContext,
    caster_guid: u64,
    target_guid: u64,
    spell: &Spell,
    effects: &[SpellEffect],
    batching: bool,
) {
    use crate::combat::reach::{self, MeleeBody};
    use lyracore_shared::movement_path::{distance, length};
    const CANCELS_AUTO_ATTACK_COMBAT: u32 = 0x0010_0000;
    let entities = ctx.db.game_world_entity();
    let (Some(mut caster), Some(target)) = (
        entities.guid().find(caster_guid),
        entities.guid().find(target_guid),
    ) else {
        return;
    };
    let from = crate::world::position(ctx, &caster).point();
    let to = crate::world::position(ctx, &target).point();
    if caster.is_player() {
        let gap = distance(from, to)
            - reach::bounding_radius(ctx, &caster)
            - reach::bounding_radius(ctx, &target);
        crate::combat::swing_clock::delay_charge(ctx, &caster, gap);
    }
    let attack = target_guid != caster_guid
        && crate::spell::spell_is_harmful(spell, effects)
        && spell.attributes & CANCELS_AUTO_ATTACK_COMBAT == 0;
    let a = MeleeBody::of(ctx, &caster);
    let b = MeleeBody::of(ctx, &target);
    if reach::in_melee_reach(&a, &b) {
        if attack && (!caster.is_player() || caster.target_guid == target_guid) {
            let _ = crate::combat::engage::start_melee_attack(ctx, caster_guid, target_guid);
        }
        return;
    }
    // The attack clock uses the current gap. Only the route leads a moving player.
    let projected = if target.is_player()
        && target.movement_flags & lyracore_shared::movement_flags::MASK_MOVING != 0
    {
        let latency = crate::native::world_session(ctx, target_guid).map_or(0, |p| p.latency_ms);
        let batch = if batching {
            (super::impact::batch_delay_micros(
                crate::time::now_micros(ctx),
                caster_guid == target_guid,
                false,
                false,
            ) / 1000) as u32
        } else {
            0
        };
        crate::creatures::cycle::charge_projection(ctx, &target, to, latency.saturating_add(batch))
    } else {
        to
    };
    let (to, mut route) = crate::nav::charge_movement(to, projected, |aim| {
        crate::nav::charge_path(ctx, caster.map_id, caster.instance_id, from, aim)
    });
    if route.points.is_empty() || route.step.status == crate::nav::RouteStatus::Blocked {
        return;
    }
    let reach = reach::standing_reach_yd(a.combat_reach, b.combat_reach) - 0.5;
    stop_at_reach(from, &mut route.points, to, reach, |stop| {
        crate::nav::clear_contact(ctx, caster.map_id, caster.instance_id, to, stop)
    });
    let base = crate::modifiers::base_run_speed(ctx, caster_guid);
    let speed = (4.0 * crate::modifiers::effective_move_speed(ctx, caster_guid, base)).min(24.0);
    if speed <= 0.0 {
        return;
    }
    let duration = (length(from, &route.points) * 1000.0 / speed) as u32;
    let mut course =
        crate::creatures::leg::path_course(ctx, caster.map_id, &route.points, duration, true)
            .held_until_landed(true);
    if attack {
        course.charge_victim = target_guid;
    }
    if crate::creatures::leg::begin(ctx, &mut caster, course) {
        caster.turn((to.1 - from.1).atan2(to.0 - from.0));
        caster.update(ctx);
    }
}

pub(crate) fn resurrection_percent(target: &WorldEntity, points: i32) -> (u32, u32) {
    let amount =
        |max: u32| (u64::from(max) * points.max(0) as u64 / 100).min(u64::from(u32::MAX)) as u32;
    let mana = target.pool(lyracore_shared::packing::power_type::MANA);
    (
        amount(target.max_health).max(1),
        mana.map_or(0, |pool| amount(pool.max)),
    )
}

#[cfg(test)]
mod effect_handler_tests {
    #[test]
    fn a_damaging_script_area_is_centred_on_the_stored_position_of_its_map() {
        use crate::spell::tables::SpellTargetPosition;
        use lyracore_shared::spell::taxonomy::{E_DAMAGE, E_INSTAKILL, E_SCRIPTED};
        let center = |mode, kind, map| {
            super::stored_center(mode, kind, map, || {
                Some(SpellTargetPosition {
                    spell_id: 12159,
                    map_id: 90,
                    x: -562.7,
                    y: -121.674,
                    z: -150.862,
                    orientation: 0.0,
                })
            })
        };
        let tunnel = Some((-562.7, -121.674, -150.862));
        assert_eq!(center(8, E_INSTAKILL, 90), tunnel);
        assert_eq!(center(8, E_DAMAGE, 90), tunnel);
        assert_eq!(center(8, E_INSTAKILL, 0), None);
        assert_eq!(center(8, E_SCRIPTED, 90), None);
        assert_eq!(center(7, E_DAMAGE, 90), None);
        assert_eq!(super::stored_center(8, E_DAMAGE, 90, || None), None);
        assert_eq!(
            super::super::scripted_effect::source_area(17278, 0),
            Some([11054].as_slice())
        );
    }

    #[test]
    fn gm_visibility_blocks_help_and_harm_while_damage_immunity_does_not_hide_a_player() {
        let mut player = crate::helpers::tests::entity(1, 0, 0, 341, 341);
        player.type_mask = lyracore_shared::constants::type_mask::PLAYER;
        player.godmode = true;
        for harmful in [false, true] {
            assert!(super::player_accepts_spell(&player, false, harmful));
            assert!(!super::player_accepts_spell(&player, true, harmful));
        }
        player.player_flags |= lyracore_shared::constants::player_flags::GM;
        assert!(super::player_accepts_spell(&player, false, false));
        assert!(!super::player_accepts_spell(&player, false, true));
    }

    #[test]
    fn script_area_masks_select_live_units_corpses_and_players_per_effect() {
        assert!(!super::script_includes_caster(7, true));
        assert!(super::script_includes_caster(8, true));
        assert!(super::script_includes_caster(7, false));
        let row = |target_type, target_entry, inverse_effect_mask| {
            crate::spell::tables::SpellScriptTarget {
                id: 1,
                spell_id: 1,
                target_type,
                target_entry,
                inverse_effect_mask,
                condition_id: 0,
            }
        };
        let rows = [row(1, 7, 1), row(2, 7, 2), row(3, 0, 4), row(0, 8, 0)];
        let mut unit = crate::helpers::tests::entity(1, 0, 0, 341, 341);
        unit.entry = 7;
        assert!(!super::script_match(&rows, 0, &unit));
        assert!(super::script_match(&rows, 1, &unit));
        unit.dead = true;
        assert!(super::script_match(&rows, 0, &unit));
        assert!(!super::script_match(&rows, 1, &unit));
        unit.dead = false;
        unit.entry = 8;
        assert!(!super::script_match(&rows, 0, &unit));
        unit.entry = 0;
        unit.type_mask |= lyracore_shared::constants::type_mask::PLAYER_BIT;
        assert!(super::script_match(&rows, 0, &unit));
        assert!(!super::script_match(&rows, 2, &unit));
    }

    #[test]
    fn symbol_of_life_requires_a_creature_corpse_even_in_the_dead_pose() {
        for entry in [6172, 6177] {
            let mut unit = crate::helpers::tests::entity(1, 0, 0, 341, 341);
            unit.entry = entry;
            unit.unit_bytes_1 = 7;
            unit.dynamic_flags = lyracore_shared::constants::unit_dynamic_flags::DEAD;
            assert!(!super::scripted_state_matches(8593, &unit));
            assert!(super::scripted_state_matches(8283, &unit));
            unit.dead = true;
            unit.health = 0;
            assert!(super::scripted_state_matches(8593, &unit));
            assert!(!super::scripted_state_matches(8283, &unit));
            unit.type_mask |= lyracore_shared::constants::type_mask::PLAYER_BIT;
            assert!(!super::scripted_state_matches(8593, &unit));
        }
    }

    #[test]
    fn feed_sarilus_prefers_the_charmer_and_never_falls_back_to_self() {
        assert_eq!(super::caster_master(None, 0), None);
        assert_eq!(super::caster_master(None, 7), Some(7));
        assert_eq!(super::caster_master(Some(42), 7), Some(42));
    }

    #[test]
    fn a_health_leech_heals_its_multiple_of_the_damage_capped_at_the_targets_health() {
        // Death Coil 6789 heals its caster the damage it rolls; a target with less health caps it.
        assert_eq!(super::health_leech_heal(286.7, 1000, 1.0), 286.0);
        assert_eq!(super::health_leech_heal(286.0, 100, 1.0), 100.0);
        // Blood Leech 11898 heals three times the damage; a negative roll heals nothing.
        assert_eq!(super::health_leech_heal(15.0, 1000, 3.0), 45.0);
        assert_eq!(super::health_leech_heal(-5.0, 1000, 3.0), 0.0);
    }

    #[test]
    fn consume_leech_caps_overkill_before_doubling_the_holders_heal() {
        assert_eq!(super::consume_heal(10.0, 90), 20.0);
        assert_eq!(super::consume_heal(10.0, 4), 8.0);
        assert_eq!(super::consume_heal(0.0, 10), 0.0);
    }

    #[test]
    fn class_zero_fire_damage_skips_spell_crit_and_its_modifiers() {
        let mut hdr = super::Spell::blank(4050, "Explosive Sheep");
        hdr.school_mask = 4;
        hdr.damage_class = 0;
        assert_eq!(super::nonweapon_crit_chance(&hdr, || 100.0), None);
        hdr.family_name = super::SPELL_FAMILY_POTION;
        assert_eq!(super::nonweapon_crit_chance(&hdr, || 100.0), Some(10.0));
        hdr.family_name = 0;
        hdr.damage_class = super::DAMAGE_CLASS_MAGIC;
        assert_eq!(super::nonweapon_crit_chance(&hdr, || 100.0), Some(100.0));
    }

    #[test]
    fn spell_procs_keep_damage_before_block_resist_and_absorb() {
        let roll = super::SpellDamageRoll {
            is_crit: true,
            after_resist: 70,
            resisted: 20,
            blocked: 10,
        };
        let hit = crate::combat::Hit::spell(crate::combat::HitSource::Spell, 133, true);
        assert_eq!(roll.attribute_damage(hit).original_spell_damage, 100);
    }

    #[test]
    fn stoneclaw_is_due_on_the_first_update_in_every_rank() {
        for id in [5728, 6397, 6398, 6399, 10425, 10426] {
            assert_eq!(super::first_tick_micros(id, 0, 0, 5000, 2000), 5000);
        }
        assert_eq!(super::first_tick_micros(6393, 0, 0, 5000, 2000), 2_005_000);
    }

    #[test]
    fn immolation_trap_is_due_on_the_first_pass_in_every_rank() {
        for id in [13797, 14298, 14299, 14300, 14301] {
            assert_eq!(super::first_tick_micros(id, 0, 0, 5000, 3000), 5000);
            assert_eq!(super::first_tick_micros(id, 0, 0, 5000, 0), 0);
        }
        assert_eq!(super::first_tick_micros(14302, 0, 0, 5000, 3000), 3_005_000);
    }

    #[test]
    fn refocus_resets_only_the_four_hunter_shot_families_with_recovery() {
        let reset = super::cooldown_reset(&super::SpellEffect::blank(24531, 0)).unwrap();
        assert!(super::cooldown_reset(&super::SpellEffect::blank(24531, 1)).is_none());
        let mut spell = super::Spell {
            family_name: 9,
            cooldown_ms: 6000,
            ..super::Spell::blank(3044, "Arcane Shot")
        };
        for flags in [0x800, 0x1000, 0x2000, 0x20000, 0x20800] {
            spell.family_flags = flags;
            assert!(reset(&spell));
        }
        spell.family_flags = 0x10000;
        assert!(!reset(&spell));
        spell.family_flags = 0x800;
        spell.family_name = 3;
        assert!(!reset(&spell));
        spell.family_name = 9;
        spell.cooldown_ms = 0;
        assert!(!reset(&spell));
        spell.cooldown_ms = 6000;
        spell.spell_id = 24531;
        assert!(!reset(&spell));
    }

    #[test]
    fn readiness_skips_itself_and_only_runs_on_the_first_effect() {
        let reset = super::cooldown_reset(&super::SpellEffect::blank(23989, 0)).unwrap();
        let mut spell = super::Spell {
            family_name: 9,
            cooldown_ms: 300_000,
            ..super::Spell::blank(23989, "Readiness")
        };
        assert!(!reset(&spell));
        spell.spell_id = 5384;
        assert!(reset(&spell));
        spell.cooldown_ms = 0;
        assert!(!reset(&spell));
        for id in [23989, 12472] {
            assert!(super::cooldown_reset(&super::SpellEffect::blank(id, 1)).is_none());
        }
    }

    #[test]
    fn duplicate_resurrection_offers_log_no_effect_for_either_spell_kind() {
        for (flat, effect) in [(false, 18), (true, 113)] {
            assert!(super::resurrection_hit(false, flat, 7).execute.is_empty());
            assert_eq!(
                super::resurrection_hit(true, flat, 7).execute,
                [super::ExecuteLog::Target { effect, guid: 7 }]
            );
        }
    }

    #[test]
    fn resurrection_percent_floors_health_only_and_uses_wide_multiplication() {
        let mut target = crate::helpers::tests::entity(7, 0, 0, 0, 0);
        target.max_health = u32::MAX;
        assert_eq!(super::resurrection_percent(&target, 70).0, 3_006_477_106);
        assert_eq!(super::resurrection_percent(&target, 0), (1, 0));
    }

    #[test]
    fn mana_drain_defaults_to_one_and_modifies_the_return_after_capping() {
        assert_eq!(super::mana_return(8, 0, 0, 0), 8.);
        assert_eq!(super::mana_return(8, 50, 0, 0), 4.);
        assert_eq!(super::mana_return(8, 200, 0, 25), 20.);
    }
    #[test]
    fn mana_burn_drain_caps_at_current_power() {
        assert_eq!(super::mana_burn_drain(204, 100), 100);
        assert_eq!(super::mana_burn_drain(40, 100), 40);
        assert_eq!(super::mana_burn_drain(0, 100), 0);
    }

    #[test]
    fn mana_burn_damage_applies_the_ratio_and_floors() {
        assert_eq!(super::mana_burn_damage(100, 50), 50);
        assert_eq!(super::mana_burn_damage(41, 50), 20);
        assert_eq!(super::mana_burn_damage(0, 50), 0);
    }

    #[test]
    fn mana_burn_damage_defaults_missing_ratio_to_1to1() {
        assert_eq!(super::mana_burn_damage(100, 0), 100);
        assert_eq!(super::mana_burn_damage(100, -5), 100);
    }

    #[test]
    fn charge_stops_short_of_the_target() {
        let mut path = vec![(0., 5., 0.), (8., 5., 0.), (10., 5., 0.)];
        super::stop_at_reach((0., 0., 0.), &mut path, (10., 5., 0.), 4.5, |_| true);
        assert_eq!(path, [(0., 5., 0.), (5.5, 5., 0.)]);
    }

    #[test]
    fn charge_stays_on_the_last_clear_segment_when_approaching_beside_a_wall() {
        let mut path = vec![(5., 3., 0.), (10., 3., 0.)];
        super::stop_at_reach((0., 3., 0.), &mut path, (10., 0., 0.), 5., |_| true);
        assert_eq!(path, [(5., 3., 0.), (6., 3., 0.)]);
    }

    #[test]
    fn blink_lands_the_full_distance_forward_along_facing() {
        let (x, y) = super::blink_dest(0.0, 0.0, 0.0, 20.0);
        assert!((x - 20.0).abs() < 0.01 && y.abs() < 0.01);
        let (x, y) = super::blink_dest(0.0, 0.0, std::f32::consts::FRAC_PI_2, 20.0);
        assert!(x.abs() < 0.01 && (y - 20.0).abs() < 0.01);
        let (x, y) = super::blink_dest(5.0, 3.0, std::f32::consts::PI, 20.0);
        assert!((x - -15.0).abs() < 0.01 && (y - 3.0).abs() < 0.01);
    }

    #[test]
    fn trinket_auras_start_full_and_ordinary_auras_start_at_one() {
        for (id, cap) in [(24575, 10), (24659, 12), (24662, 20), (26464, 10)] {
            assert_eq!(super::initial_stacks(id, cap), cap);
        }
        assert_eq!(super::initial_stacks(1, 10), 1);
        assert_eq!(super::initial_stacks(24575, 0), 1);
    }

    #[test]
    fn rc_tank_control_measures_five_yards_between_bounding_radii() {
        assert_eq!(super::tonk_distance(36.0, 1.0), None);
        assert_eq!(super::tonk_distance(36.0, 1.5), Some(4.5));
        assert_eq!(super::tonk_distance(1.0, 2.0), Some(0.0));
    }

    #[test]
    fn cannon_ball_spares_players_and_their_owned_or_charmed_units() {
        assert!(!super::cannon_target_allowed(4170, true, || false));
        assert!(!super::cannon_target_allowed(4170, false, || true));
        assert!(super::cannon_target_allowed(4170, false, || false));
        assert!(super::cannon_target_allowed(4171, true, || true));
    }

    #[test]
    fn stacking_refresh_keeps_the_pending_tick_even_at_the_stack_cap() {
        assert!(super::keeps_tick(2818, 5, 3000, 3000, 123));
        assert!(!super::keeps_tick(2818, 5, 3000, 2000, 123));
        assert!(!super::keeps_tick(2818, 5, 3000, 3000, 0));
        assert!(!super::keeps_tick(172, 1, 3000, 3000, 123));
    }

    #[test]
    fn shared_stack_growth_recalculates_only_with_the_original_caster() {
        assert_eq!(super::stack_amount(10, 20, true, true, || Some(13)), 13);
        assert_eq!(super::stack_amount(10, 20, true, true, || None), 10);
        assert_eq!(super::stack_amount(10, 20, false, true, || panic!()), 10);
        assert_eq!(super::stack_amount(10, 20, true, false, || panic!()), 20);
    }

    #[test]
    fn next_stacks_increments_and_caps_and_is_noop_for_non_stacking() {
        assert_eq!(super::next_stacks(1, 5), 2);
        assert_eq!(super::next_stacks(4, 5), 5);
        assert_eq!(super::next_stacks(5, 5), 5);
        assert_eq!(super::next_stacks(1, 0), 1);
        assert_eq!(super::next_stacks(1, 1), 1);
        assert_eq!(super::next_stacks(0, 5), 2);
        assert_eq!(super::next_stacks(0, 0), 1);
        assert_eq!(super::next_stacks(u8::MAX, u8::MAX), u8::MAX);
    }

    #[test]
    fn only_moving_player_source_areas_party_and_forward_cones_gain_leeway() {
        use super::area_leeway;
        use lyracore_shared::movement_flags::{FORWARD, JUMPING, WALK_MODE};
        for mode in [15, 20, 24] {
            assert_eq!(area_leeway(mode, true, FORWARD), 2.66);
            assert_eq!(area_leeway(mode, true, JUMPING), 2.66);
            assert_eq!(area_leeway(mode, true, FORWARD | WALK_MODE), 0.0);
            assert_eq!(area_leeway(mode, false, FORWARD), 0.0);
        }
        for mode in [16, 30, 36, 54] {
            assert_eq!(area_leeway(mode, true, FORWARD), 0.0);
        }
    }

    #[test]
    fn group_spells_reach_across_both_unit_radii_but_exclude_the_boundary() {
        let reaches = |distance: f32| super::group_spell_reaches(distance.powi(2), 30.0, 0.5, 1.5);
        assert!(reaches(31.75));
        assert!(!reaches(32.0));
        assert!(!reaches(32.25));
    }

    #[test]
    fn aoe_keep_in_radius_and_faction() {
        let r2 = 8.0f32 * 8.0;
        assert!(super::aoe_keep(36.0, r2, true, false, true, false));
        assert!(!super::aoe_keep(100.0, r2, true, false, true, false));
        assert!(!super::aoe_keep(4.0, r2, true, true, true, false));
        assert!(!super::aoe_keep(4.0, r2, true, false, false, true));
        assert!(!super::aoe_keep(4.0, r2, true, false, false, false));
        assert!(super::aoe_keep(36.0, r2, false, false, false, true));
        assert!(super::aoe_keep(4.0, r2, false, true, false, false));
        assert!(!super::aoe_keep(4.0, r2, false, false, true, false));
        assert!(!super::aoe_keep(100.0, r2, false, false, false, true));
    }

    #[test]
    fn a_cone_spans_its_width_ahead_and_a_negative_width_behind() {
        // Cone of Cold has no spell_cone row (60 degrees); Tail Sweep 15847 has -120.
        let at = |degrees: f32| {
            let angle = degrees.to_radians();
            (angle.cos() * 5.0, angle.sin() * 5.0)
        };
        assert!(super::in_cone(0.0, at(25.0), 60));
        assert!(!super::in_cone(0.0, at(35.0), 60));
        assert!(!super::in_cone(0.0, at(180.0), 60));
        assert!(super::in_cone(0.0, at(170.0), -120));
        assert!(super::in_cone(0.0, at(-125.0), -120));
        assert!(!super::in_cone(0.0, at(110.0), -120));
        assert!(!super::in_cone(0.0, at(0.0), -120));
        assert!(!super::in_cone(0.0, at(0.0), 0));
    }

    #[test]
    fn a_capped_area_keeps_its_cap_and_always_the_casts_target() {
        let hits: Vec<u64> = (1..=25).collect();
        for seed in [0, 1, 7, 0xDEAD_BEEF, u32::MAX] {
            let kept = super::keep_affected_targets(hits.clone(), 3, 19, seed);
            assert_eq!(kept.len(), 3, "seed {seed}");
            assert!(kept.contains(&19), "seed {seed}");
        }
    }

    #[test]
    fn a_capped_area_does_not_always_keep_the_same_units() {
        let hits: Vec<u64> = (1..=25).collect();
        let picks: std::collections::BTreeSet<Vec<u64>> = (0..20)
            .map(|seed| super::keep_affected_targets(hits.clone(), 2, 0, seed))
            .collect();
        assert!(picks.len() > 1, "{picks:?}");
    }

    #[test]
    fn one_cast_keeps_the_same_units_when_another_unit_drops_out() {
        let hits: Vec<u64> = (100..120).collect();
        let first = super::keep_affected_targets(hits.clone(), 4, 0, 42);
        let dropped = hits.iter().find(|guid| !first.contains(guid)).copied();
        let rest: Vec<u64> = hits.into_iter().filter(|&g| Some(g) != dropped).collect();
        assert_eq!(super::keep_affected_targets(rest, 4, 0, 42), first);
    }

    #[test]
    fn every_capped_effect_of_a_cast_keeps_the_same_units() {
        let mut picks = super::CappedPicks::default();
        let first = picks.pick(vec![11, 12], 1, 0, || 7);
        assert_eq!(first.len(), 1);
        assert_eq!(picks.pick(vec![11, 12], 1, 0, || 99), first);
    }

    #[test]
    fn a_capped_effect_within_its_cap_keeps_every_unit() {
        let mut picks = super::CappedPicks::default();
        assert_eq!(picks.pick(vec![1, 2], 3, 0, || 0), vec![1, 2]);
    }

    fn nearest_chain(first: (u64, f32), units: &[(u64, f32)], count: usize) -> Vec<u64> {
        let unit = |&(guid, x): &(u64, f32)| super::ChainUnit::at(guid, (x, 0.0, 0.0));
        let units = units.iter().map(unit).collect();
        super::chain_jumps(
            unit(&first),
            units,
            count,
            |_, _| true,
            super::chain_distance_sq,
        )
    }

    fn injured(guid: u64, x: f32, group: Option<u64>, missing_health: i64) -> super::ChainUnit {
        super::ChainUnit {
            group,
            missing_health,
            ..super::ChainUnit::at(guid, (x, 0.0, 0.0))
        }
    }

    fn healing_chain(
        first: super::ChainUnit,
        units: Vec<super::ChainUnit>,
        count: usize,
    ) -> Vec<u64> {
        super::chain_jumps(first, units, count, |_, _| true, super::chain_healing_rank)
    }

    #[test]
    fn a_chain_jumps_ten_yards_past_both_units_bounding_radii() {
        let large = |guid: u64, x: f32| super::ChainUnit {
            radius: 3.0,
            ..super::ChainUnit::at(guid, (x, 0.0, 0.0))
        };
        let units = vec![large(2, 15.5), large(3, 32.0)];
        assert_eq!(
            super::chain_jumps(
                large(1, 0.0),
                units,
                3,
                |_, _| true,
                super::chain_distance_sq
            ),
            vec![1, 2],
            "16 yd between centers is within 10 yd past two 3 yd radii; 16.5 yd is not"
        );
    }

    #[test]
    fn a_chain_jumps_from_its_target_to_the_nearest_unit_within_ten_yards() {
        let units = [(1, 0.0), (2, 9.0), (3, 4.0), (4, 30.0)];
        assert_eq!(nearest_chain((1, 0.0), &units, 2), vec![1, 3]);
        assert_eq!(nearest_chain((1, 0.0), &units, 10), vec![1, 3, 2]);
    }

    #[test]
    fn a_chain_jumps_to_the_lower_guid_of_two_equally_near_units_in_any_row_order() {
        for units in [[(2, 5.0), (3, -5.0)], [(3, -5.0), (2, 5.0)]] {
            assert_eq!(nearest_chain((1, 0.0), &units, 2), vec![1, 2]);
        }
    }

    #[test]
    fn a_chain_starts_at_its_target_even_when_the_area_rule_skips_it() {
        assert_eq!(
            nearest_chain((7, 0.0), &[(2, 9.0), (3, 4.0)], 3),
            vec![7, 3, 2]
        );
    }

    #[test]
    fn a_chain_without_a_jump_count_hits_its_target_alone() {
        assert_eq!(super::chain_length(0), 1);
        assert_eq!(super::chain_length(1), 1);
        assert_eq!(super::chain_length(3), 3);
        assert_eq!(
            nearest_chain((1, 0.0), &[(2, 1.0)], super::chain_length(0)),
            vec![1]
        );
    }

    #[test]
    fn a_healing_chain_jumps_to_the_last_units_group_before_a_more_injured_outsider() {
        let target = injured(1, 0.0, Some(9), 100);
        let mate = injured(2, 8.0, Some(9), 10);
        let outsider = injured(3, 2.0, None, 5_000);
        assert_eq!(healing_chain(target, vec![outsider, mate], 2), vec![1, 2]);
    }

    #[test]
    fn a_healing_chain_jumps_to_the_most_injured_unit_not_the_nearest() {
        let target = injured(1, 0.0, None, 100);
        let scratched = injured(2, 1.0, None, 10);
        let wounded = injured(3, 9.0, None, 900);
        assert_eq!(
            healing_chain(target, vec![scratched, wounded], 3),
            vec![1, 3, 2]
        );
    }

    #[test]
    fn a_healing_chain_ranks_each_jump_from_the_unit_it_last_healed() {
        let target = injured(1, 0.0, None, 100);
        let first_mate = injured(2, 5.0, Some(4), 950);
        let outsider = injured(3, 9.0, None, 900);
        let second_mate = injured(5, 12.0, Some(4), 10);
        assert_eq!(
            healing_chain(target, vec![first_mate, outsider, second_mate], 3),
            vec![1, 2, 5],
            "the second jump prefers the first mate's Group over the more injured outsider"
        );
    }

    #[test]
    fn a_healing_chain_skips_a_unit_it_may_not_jump_to() {
        let target = injured(1, 0.0, None, 100);
        let hidden = injured(2, 3.0, None, 900);
        let beyond_every_link = injured(3, 17.0, None, 900);
        let seen = injured(4, 6.0, None, 10);
        let chain = super::chain_jumps(
            target,
            vec![hidden, beyond_every_link, seen],
            3,
            |_, next| next.guid != hidden.guid,
            super::chain_healing_rank,
        );
        assert_eq!(chain, vec![1, 4]);
    }

    fn enemy_chain(
        units: &[(u64, f32, bool)],
        only_players: bool,
        wall_between: (u64, u64),
    ) -> Vec<u64> {
        let unit = |&(guid, x, player): &(u64, f32, bool)| super::ChainUnit {
            player,
            ..super::ChainUnit::at(guid, (x, 0.0, 0.0))
        };
        super::chain_jumps(
            unit(&units[0]),
            units[1..].iter().map(unit).collect(),
            units.len(),
            |from, to| {
                super::chain_may_jump(to, only_players, || (from.guid, to.guid) != wall_between)
            },
            super::chain_distance_sq,
        )
    }

    #[test]
    fn an_enemy_chain_skips_a_unit_the_last_link_cannot_see() {
        let units = [(1, 0.0, false), (2, 3.0, false), (3, 6.0, false)];
        assert_eq!(enemy_chain(&units, false, (1, 2)), vec![1, 3, 2]);
        assert_eq!(enemy_chain(&units, false, (9, 9)), vec![1, 2, 3]);
    }

    #[test]
    fn an_enemy_chain_that_only_hits_players_skips_a_creature() {
        let units = [(1, 0.0, false), (2, 3.0, false), (3, 6.0, true)];
        assert_eq!(enemy_chain(&units, true, (9, 9)), vec![1, 3]);
        assert_eq!(enemy_chain(&units, false, (9, 9)), vec![1, 2, 3]);
    }

    #[test]
    fn a_melee_enemy_chain_gathers_within_its_reach_and_any_other_chain_ten_yards_more_a_jump() {
        let chain = super::SpellEffect {
            target: super::T_CHAIN_ENEMY,
            radius_yd: 5.0,
            chain_targets: 3,
            ..super::SpellEffect::blank(1, 0)
        };
        let melee = super::Spell {
            damage_class: crate::spell::proc::DAMAGE_CLASS_MELEE,
            ..super::Spell::blank(1, "Cleave")
        };
        assert_eq!(super::enemy_chain_reach(&chain, &melee), 5.0);
        let ranged_melee = super::Spell {
            range_yd: 5,
            ..melee
        };
        let no_radius = super::SpellEffect {
            radius_yd: 0.0,
            ..chain
        };
        assert_eq!(super::enemy_chain_reach(&no_radius, &ranged_melee), 5.0);
        assert_eq!(
            super::enemy_chain_reach(&chain, &super::Spell::blank(2, "Chain")),
            35.0
        );
    }

    #[test]
    fn an_area_within_its_cap_keeps_every_unit_in_order() {
        let objects = |cap| {
            super::unique_objects([9, 9, 3, 5].into_iter(), cap, |id| *id).collect::<Vec<_>>()
        };
        assert_eq!(objects(0), [9, 3, 5]);
        assert_eq!(objects(2), [9, 3]);
        let hits = vec![9, 3, 5];
        assert_eq!(super::keep_affected_targets(hits.clone(), 3, 5, 1), hits);
    }

    #[test]
    fn two_casters_ranks_of_one_periodic_damage_chain_coexist_and_unrelated_spells_do_not() {
        // Two Warlocks' Corruption ranks.
        assert!(super::keeps_other_casters_rank(true, true, || true));
        // "Poison" of two chains, one caster's own other rank, and a chain with no periodic damage.
        assert!(!super::keeps_other_casters_rank(true, false, || true));
        assert!(!super::keeps_other_casters_rank(false, true, || true));
        assert!(!super::keeps_other_casters_rank(true, true, || false));
    }

    #[test]
    fn aq_drain_requires_an_active_mana_pool_at_one_percent_or_more() {
        use lyracore_shared::packing::power_type::{MANA, RAGE};
        assert!(!super::drain_mana_eligible(RAGE, 100, 100));
        assert!(!super::drain_mana_eligible(MANA, 0, 0));
        assert!(!super::drain_mana_eligible(MANA, 10, 1001));
        assert!(super::drain_mana_eligible(MANA, 10, 1000));
        assert!(super::drain_mana_eligible(MANA, u32::MAX, u32::MAX));
    }

    #[test]
    fn scripted_area_limits_draw_only_for_life_drain_and_keep_nearest_ties_stable() {
        for (id, cap) in [
            (23138, 1),
            (24781, 1),
            (10258, 2),
            (25676, 6),
            (25754, 6),
            (26457, 12),
            (26559, 12),
            (28796, 10),
            (802, 1),
            (804, 1),
        ] {
            let effect = super::SpellEffect::blank(id, 0);
            assert_eq!(
                super::affected_target_cap(0, &effect, || unreachable!()),
                Some(cap)
            );
        }
        let drain = super::SpellEffect::blank(28542, 0);
        for roll in 0..4 {
            assert_eq!(
                super::affected_target_cap(0, &drain, || roll),
                Some(7 + roll as usize)
            );
        }
        assert_eq!(
            super::nearest_targets(vec![1, 4, 3, 2], 2, |id| match id {
                1 => 100.0,
                3 => 1.0,
                _ => 9.0,
            }),
            vec![3, 4]
        );
        assert_eq!(
            super::nearest_targets(vec![4, 3], 2, |_| unreachable!()),
            vec![4, 3]
        );
    }

    #[test]
    fn chains_override_the_normal_spell_limit() {
        let area = super::SpellEffect {
            target: super::T_AREA_ENEMY,
            ..super::SpellEffect::blank(1, 0)
        };
        let chain = super::SpellEffect {
            target: super::T_CHAIN_ENEMY,
            chain_targets: 3,
            ..super::SpellEffect::blank(1, 0)
        };
        assert_eq!(
            super::affected_target_cap(0, &area, || unreachable!()),
            None
        );
        assert_eq!(
            super::affected_target_cap(5, &area, || unreachable!()),
            Some(5)
        );
        assert_eq!(
            super::affected_target_cap(5, &chain, || unreachable!()),
            Some(3)
        );
    }

    #[test]
    fn aura_slot_is_per_spell_so_a_multi_effect_buff_is_one_icon() {
        assert_eq!(super::pick_aura_slot(&[], 687, false, 32, 48), Some(0));
        assert_eq!(
            super::pick_aura_slot(&[(0, 687)], 687, false, 32, 48),
            Some(0)
        );
        assert_eq!(
            super::pick_aura_slot(&[(0, 687)], 25, false, 32, 48),
            Some(1)
        );
        assert_eq!(
            super::pick_aura_slot(&[(0, 10), (2, 11)], 12, false, 32, 48),
            Some(1)
        );
        let full: Vec<(u8, u32)> = (0u8..3).map(|s| (s, s as u32 + 100)).collect();
        assert_eq!(super::pick_aura_slot(&full, 999, false, 3, 4), None);
        assert_eq!(super::pick_aura_slot(&full, 101, false, 3, 4), Some(1));
    }

    #[test]
    fn a_hidden_holder_does_not_hide_a_visible_holder_of_the_same_spell() {
        assert_eq!(
            super::pick_aura_slot(&[(255, 20598)], 20598, false, 32, 48),
            Some(0)
        );
    }

    #[test]
    fn debuffs_take_the_upper_range_of_aura_slots_buffs_the_lower_range() {
        assert_eq!(super::pick_aura_slot(&[], 6673, false, 32, 48), Some(0));
        assert_eq!(super::pick_aura_slot(&[], 20511, true, 32, 48), Some(32));
        assert_eq!(
            super::pick_aura_slot(&[(32, 20511)], 6673, false, 32, 48),
            Some(0)
        );
        assert_eq!(
            super::pick_aura_slot(&[(0, 6673), (32, 20511)], 12345, true, 32, 48),
            Some(33)
        );
        let buffs_full: Vec<(u8, u32)> = (0u8..32).map(|s| (s, s as u32 + 1)).collect();
        assert_eq!(super::pick_aura_slot(&buffs_full, 999, false, 32, 48), None);
        assert_eq!(
            super::pick_aura_slot(&buffs_full, 999, true, 32, 48),
            Some(32)
        );
        assert_eq!(
            super::pick_aura_slot(&[(32, 20511)], 20511, true, 32, 48),
            Some(32)
        );
    }

    #[test]
    fn sixteen_debuffs_leave_only_matching_slots_before_eviction() {
        let debuffs_full: Vec<(u8, u32)> =
            (32u8..48).map(|slot| (slot, slot as u32 + 1000)).collect();
        assert_eq!(debuffs_full.len(), 16);
        assert_eq!(
            super::pick_aura_slot(&debuffs_full, 9999, true, 32, 48),
            None
        );
        for &(slot, spell_id) in &debuffs_full {
            assert_eq!(
                super::pick_aura_slot(&debuffs_full, spell_id, true, 32, 48),
                Some(slot)
            );
        }
    }

    #[test]
    fn thirty_two_buffs_leave_only_matching_slots_before_eviction() {
        let buffs_full: Vec<(u8, u32)> = (0u8..32).map(|slot| (slot, slot as u32 + 2000)).collect();
        assert_eq!(buffs_full.len(), 32);
        assert_eq!(
            super::pick_aura_slot(&buffs_full, 8888, false, 32, 48),
            None
        );
        for &(slot, spell_id) in &buffs_full {
            assert_eq!(
                super::pick_aura_slot(&buffs_full, spell_id, false, 32, 48),
                Some(slot)
            );
        }
    }

    #[test]
    fn buff_and_debuff_ranges_are_independent_when_full() {
        let buffs_full: Vec<(u8, u32)> = (0u8..32).map(|slot| (slot, slot as u32 + 2000)).collect();
        let debuffs_full: Vec<(u8, u32)> =
            (32u8..48).map(|slot| (slot, slot as u32 + 1000)).collect();
        assert_eq!(
            super::pick_aura_slot(&buffs_full, 9999, true, 32, 48),
            Some(32)
        );
        assert_eq!(
            super::pick_aura_slot(&debuffs_full, 8888, false, 32, 48),
            Some(0)
        );

        let both_full: Vec<(u8, u32)> = buffs_full
            .iter()
            .chain(debuffs_full.iter())
            .copied()
            .collect();
        assert_eq!(super::pick_aura_slot(&both_full, 9999, true, 32, 48), None);
        assert_eq!(super::pick_aura_slot(&both_full, 8888, false, 32, 48), None);
    }

    #[test]
    fn is_profession_line_covers_the_13_and_excludes_combat_lines() {
        use crate::skill::{is_profession_line, skill_line::*};
        for line in [
            COOKING,
            FIRST_AID,
            TAILORING,
            LEATHERWORKING,
            BLACKSMITHING,
            ENGINEERING,
            ALCHEMY,
            ENCHANTING,
            MINING,
            HERBALISM,
            SKINNING,
            FISHING,
        ] {
            assert!(
                is_profession_line(line),
                "profession line {line} must count"
            );
        }
        for line in [SWORD_1H, AXE_2H, DEFENSE, 237u32, 0] {
            assert!(
                !is_profession_line(line),
                "non-profession line {line} must NOT count"
            );
        }
    }

    #[test]
    fn faction_gate_blocks_only_the_two_exploit_cases() {
        assert_eq!(
            super::faction_target_violation(true, false, true, false),
            Some("enemies")
        );
        assert_eq!(
            super::faction_target_violation(false, true, false, true),
            Some("allies")
        );
        assert_eq!(
            super::faction_target_violation(true, false, false, true),
            None
        );
        assert_eq!(
            super::faction_target_violation(false, true, true, false),
            None
        );
        assert_eq!(
            super::faction_target_violation(true, false, false, false),
            None
        );
        assert_eq!(
            super::faction_target_violation(false, true, false, false),
            None
        );
        assert_eq!(
            super::faction_target_violation(false, false, true, true),
            None
        );
    }
}
