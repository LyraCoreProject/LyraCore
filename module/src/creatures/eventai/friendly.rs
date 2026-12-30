//! ScriptMgr::GetTargetByType and Unit's friendly searches (vMaNGOS d9173eca).
use super::combat::{distance_sq, pick};
use super::engine::EventAiWorld;
use super::loader::parse_u32;
use super::{
    CastInstruction, EventAiUnit, EventContext, InstructionTarget, SpellCasterRole, SpellTargetRole,
};
use lyracore_shared::guid::creature_spawn_id;

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct FriendlyTarget {
    pub search: FriendlySearch,
    pub radius_yd: u32,
    pub exclude_provided: bool,
    pub swap_initial: bool,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum FriendlySearch {
    Random,
    Injured(u32),
    MissingBuff(u32),
    CrowdControlled,
    NearestPlayer,
}

pub(super) fn parse(encoded: &str) -> Result<FriendlyTarget, String> {
    let invalid = || format!("invalid friendly selector: {encoded}");
    let swapped = encoded.strip_prefix("swap.");
    let mut parts = swapped.unwrap_or(encoded).split('.');
    let kind = parse_u32(parts.next().ok_or_else(invalid)?)?;
    let radius_yd = parse_u32(parts.next().ok_or_else(invalid)?)?;
    let argument = parse_u32(parts.next().ok_or_else(invalid)?)?;
    if parts.next().is_some() {
        return Err(invalid());
    }
    let search = match kind {
        16 => FriendlySearch::Random,
        17 | 18 => FriendlySearch::Injured(if argument == 0 { 50 } else { argument }),
        19 | 20 => FriendlySearch::MissingBuff(argument),
        21 => FriendlySearch::CrowdControlled,
        27 => FriendlySearch::NearestPlayer,
        _ => return Err(invalid()),
    };
    Ok(FriendlyTarget {
        search,
        radius_yd,
        swap_initial: swapped.is_some(),
        exclude_provided: matches!(kind, 18 | 20) || (kind == 16 && argument != 0),
    })
}

// Map::FindScriptFinalTargets swaps the initial pair before searching and
// applies the final swap and self flags before testing the command condition.
pub(super) fn cast_context(
    context: &EventContext,
    target: InstructionTarget,
) -> Option<EventContext> {
    if !matches!(target, InstructionTarget::Friendly(search) if search.swap_initial) {
        return Some(*context);
    }
    Some(EventContext {
        creature_guid: context
            .event_target_guid
            .or(context.invoker_guid)
            .or(context.current_target_guid)?,
        event_target_guid: Some(context.creature_guid),
        ..*context
    })
}

pub(super) fn guard_pair(cast: &CastInstruction, actor: u64, selected: u64) -> (u64, u64) {
    if !matches!(cast.target, InstructionTarget::Friendly(_)) {
        return (actor, selected);
    }
    let source = match cast.caster_role {
        SpellCasterRole::Actor => actor,
        SpellCasterRole::Selected => selected,
    };
    let subject = match cast.target_role {
        SpellTargetRole::Caster => source,
        SpellTargetRole::Actor => actor,
        _ => selected,
    };
    (source, subject)
}

pub(super) fn select<W: EventAiWorld>(
    world: &W,
    actor: &EventAiUnit,
    provided: Option<u64>,
    selector: FriendlyTarget,
    cast: Option<&CastInstruction>,
    choice: u64,
) -> Option<u64> {
    let mut radius = selector.radius_yd;
    if radius == 0 {
        radius = cast
            .and_then(|cast| world.eventai_spell_range(cast.spell_id))
            .unwrap_or(0);
    }
    if radius == 0 && selector.search != FriendlySearch::NearestPlayer {
        radius = 30;
    }
    let except = if selector.exclude_provided {
        provided
    } else {
        None
    };
    match selector.search {
        FriendlySearch::MissingBuff(spell) => grid_candidate(world, actor, radius, |unit| {
            Some(unit.guid) != except
                && world.eventai_is_engaged(unit.guid)
                && !world.eventai_has_aura(unit.guid, spell)
        }),
        FriendlySearch::CrowdControlled => grid_candidate(world, actor, radius, |unit| {
            world.eventai_is_engaged(unit.guid) && world.eventai_is_crowd_controlled(unit.guid, 0)
        }),
        FriendlySearch::Injured(percent) => {
            let reach = radius as f32 + world.eventai_bounding_radius(actor.guid)?;
            // FindLowestHpFriendlyUnit returns the first match, even if a later
            // candidate is missing more health. With a victim there is no grid fallback.
            let qualifies = |unit: &EventAiUnit| {
                Some(unit.guid) != except
                    && unit.max_health != 0
                    && 100.0 - unit.health as f32 * 100.0 / unit.max_health as f32 > percent as f32
                    && friendly(world, actor, unit)
                    && selectable_in_range(world, actor, unit, reach)
            };
            if let Some(victim) = world.eventai_victim(actor.guid) {
                return world
                    .eventai_hostile_references(victim)
                    .into_iter()
                    .filter_map(|guid| world.eventai_unit(guid))
                    .find(qualifies)
                    .map(|unit| unit.guid);
            }
            visitors(actor, reach, |radius| {
                world.eventai_units_near(actor, radius)
            })
            .find(|unit| qualifies(unit) && world.eventai_is_engaged(unit.guid))
            .map(|unit| unit.guid)
        }
        FriendlySearch::Random => {
            let reach = radius as f32 + world.eventai_bounding_radius(actor.guid)?;
            let targets: Vec<_> = visitors(actor, reach, |radius| {
                world.eventai_units_near(actor, radius)
            })
            .filter(|unit| {
                Some(unit.guid) != except
                    && friendly(world, actor, unit)
                    && selectable_in_range(world, actor, unit, reach)
                    && world.eventai_is_engaged(unit.guid)
                    && world.eventai_line_of_sight(actor, unit)
            })
            .map(|unit| unit.guid)
            .collect();
            pick(choice, &targets)
        }
        FriendlySearch::NearestPlayer => {
            let source_radius = world.eventai_bounding_radius(actor.guid)?;
            let mut limit = if radius == 0 { 9999.0 } else { radius as f32 };
            let mut nearest = None;
            for player in visitors(actor, radius as f32 + source_radius, |range| {
                world.eventai_players_near(actor, range)
            }) {
                if !player.is_player
                    || player.guid == actor.guid
                    || !friendly(world, actor, &player)
                {
                    continue;
                }
                let Some(bounds) = world.eventai_bounding_radius(player.guid) else {
                    continue;
                };
                let distance = distance_sq(actor, &player).sqrt();
                if distance < limit + source_radius + bounds {
                    nearest = Some(player.guid);
                    limit = (distance - source_radius - bounds).max(0.0);
                }
            }
            nearest
        }
    }
}

fn friendly<W: EventAiWorld>(world: &W, actor: &EventAiUnit, unit: &EventAiUnit) -> bool {
    actor.guid == unit.guid
        || world.eventai_factions_friendly(actor.faction_template, unit.faction_template)
}

fn selectable_in_range<W: EventAiWorld>(
    world: &W,
    actor: &EventAiUnit,
    unit: &EventAiUnit,
    reach: f32,
) -> bool {
    !unit.dead
        && unit.map_id == actor.map_id
        && unit.instance_id == actor.instance_id
        && world.eventai_selectable(unit.guid)
        && world
            .eventai_bounding_radius(unit.guid)
            .is_some_and(|bounds| distance_sq(actor, unit) < (reach + bounds).powi(2))
}

pub(super) fn grid_candidate<W: EventAiWorld>(
    world: &W,
    actor: &EventAiUnit,
    radius: u32,
    predicate: impl Fn(&EventAiUnit) -> bool,
) -> Option<u64> {
    let reach = radius as f32 + world.eventai_bounding_radius(actor.guid)?;
    visitors(actor, reach, |radius| {
        world.eventai_units_near(actor, radius)
    })
    .find(|unit| {
        !unit.is_player
            && unit.owner_guid == 0
            && (actor.guid == unit.guid
                || !world.eventai_factions_hostile(actor.faction_template, unit.faction_template))
            && selectable_in_range(world, actor, unit, reach)
            && predicate(unit)
    })
    .map(|unit| unit.guid)
}

// Cell::Visit uses the source grid's 16 cells per axis. ComputeCellPair swaps
// world x and y. Query whole intersecting cells before testing bounding radii.
const GRID: f32 = lyracore_shared::terrain::ADT_SIZE;
const CELL: f32 = GRID / 16.0;

fn cell(x: f32, y: f32) -> (i32, i32) {
    let index = |v: f32| ((f64::from(v) / f64::from(CELL) + 512.0) as i32).clamp(0, 1023);
    (index(y), index(x))
}

pub(super) fn visitors(
    actor: &EventAiUnit,
    reach: f32,
    nearby: impl FnOnce(f32) -> Vec<EventAiUnit>,
) -> impl Iterator<Item = EventAiUnit> {
    ordered_visitors(
        actor.x,
        actor.y,
        reach,
        nearby(reach.min(GRID) + CELL),
        |unit| {
            (
                unit.guid,
                unit.x,
                unit.y,
                unit.is_player || unit.owner_guid != 0,
                unit.is_player,
            )
        },
    )
}

pub(super) fn ordered_visitors<T>(
    cx: f32,
    cy: f32,
    reach: f32,
    nearby: Vec<T>,
    position: impl Fn(&T) -> (u64, f32, f32, bool, bool),
) -> impl Iterator<Item = T> {
    let radius = reach.min(GRID);
    let origin = cell(cx, cy);
    let (left, bottom) = cell(cx - radius, cy - radius);
    let (right, top) = cell(cx + radius, cy + radius);
    let mut units: Vec<_> = nearby
        .into_iter()
        .filter_map(|unit| {
            let (guid, ux, uy, world_object, is_player) = position(&unit);
            let (x, y) = cell(ux, uy);
            if !(left..=right).contains(&x) || !(bottom..=top).contains(&y) {
                return None;
            }
            let order = if right - left > 4 && top - bottom > 4 {
                // VisitCircle walks the central strip, then alternating left/right
                // cells from the top down, shortening each successive strip.
                let shift = ((right - left) as f32 * 0.3 - 0.5).ceil() as i32;
                let step = (left + shift - x).max(x - (right - shift));
                if step <= 0 {
                    (0, x, y)
                } else if y < bottom + step || y > top - step {
                    return None;
                } else {
                    (step, -y, i32::from(x > right - shift))
                }
            } else {
                (i32::from((x, y) != origin), x, y)
            };
            // VisitAllObjects finishes the grid before world objects. GridReference inserts
            // at the front and LoadHelper loads by rising spawn id, so the newest comes first.
            let newest = std::cmp::Reverse((creature_spawn_id(guid), guid));
            Some(((world_object, order, !is_player, newest), unit))
        })
        .collect();
    units.sort_unstable_by_key(|(key, _)| *key);
    units.into_iter().map(|(_, unit)| unit)
}
