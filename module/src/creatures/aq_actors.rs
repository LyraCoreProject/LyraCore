//! vmangos d9173eca boss_fankriss, boss_bug_trio, boss_cthun and world_event_wareffort.
//! These clocks can run without a melee victim, including during birth and submerge.
use super::{
    cycle,
    eventai::{
        self,
        mobility::{self, SummonDespawn},
        movement,
    },
    leg, place_temporary_summon, spell_list, SummonLocation, TickScope,
};
use crate::{
    combat::{
        self,
        reach::{bounding_radius, in_melee_reach, MeleeBody},
    },
    game_aura, game_melee_attack, game_world_entity,
    spell::{
        self,
        CreatureSpellStartMode::{Direct, Triggered},
    },
    threat, time, world, WorldEntity,
};
use spacetimedb::{table, ReducerContext, Table};
use spell_list::game_creature_spell_list_state;

const HATCHLING: u32 = 15962;
const CRYSTAL: u32 = 15769;
const BUGS: [u32; 3] = [15511, 15543, 15544];
const CLAW: u32 = 15725;
const GIANT_CLAW: u32 = 15728;
const EYE: u32 = 15726;
const GIANT_EYE: u32 = 15334;
const FLESH: u32 = 15802;
const SMALL_PORTAL: u32 = 15904;
const GIANT_PORTAL: u32 = 15910;

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum AqPhase {
    Waiting,
    Devouring,
    Detecting,
    Birth,
    Active,
    Submerging,
    Buried,
    Portal,
}

#[table(
    accessor = game_aq_actor,
    name = "volatile_game_aq_actor",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct AqActor {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub phase: AqPhase,
    pub due_ms: u64,
    pub last_ms: u64,
    /// Tentacles own their portal. A portal points back to its owner for visibility.
    pub portal_guid: u64,
    pub target_guid: u64,
    pub orientation: f32,
    pub remaining_ms: u64,
    pub cast_ms: u64,
}
crate::outside_table_catalog!(game_aq_actor);

impl AqActor {
    fn new(unit: &WorldEntity, phase: AqPhase, now: u64, delay: u64) -> Self {
        Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            phase,
            due_ms: now + delay,
            last_ms: now,
            portal_guid: 0,
            target_guid: 0,
            orientation: crate::world::Position::stored(unit).orientation,
            remaining_ms: 0,
            cast_ms: 0,
        }
    }
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_aq_actor();
    if let Some(row) = rows.creature_guid().find(guid) {
        rows.creature_guid().delete(guid);
        if row.portal_guid != 0 && row.phase != AqPhase::Portal {
            let _ = mobility::force_despawn(ctx, row.portal_guid, 0);
        }
    }
}

fn temple(unit: &WorldEntity) -> bool {
    unit.map_id == 531 && unit.instance_id != 0 && !unit.is_player()
}
fn tentacle(entry: u32) -> bool {
    matches!(entry, CLAW | GIANT_CLAW | EYE | GIANT_EYE | FLESH)
}
fn portal(entry: u32) -> Option<(u32, u32)> {
    match entry {
        CLAW | EYE => Some((SMALL_PORTAL, 26139)),
        GIANT_CLAW | GIANT_EYE => Some((GIANT_PORTAL, 26478)),
        _ => None,
    }
}

pub(crate) fn may_hide(unit: &WorldEntity) -> bool {
    temple(unit) && matches!(unit.entry, CLAW | GIANT_CLAW | SMALL_PORTAL | GIANT_PORTAL)
}

pub(crate) fn hidden(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if !may_hide(unit) {
        return false;
    }
    let rows = ctx.db.game_aq_actor();
    rows.creature_guid().find(unit.guid).is_some_and(|r| {
        if r.phase == AqPhase::Portal {
            rows.creature_guid()
                .find(r.portal_guid)
                .is_some_and(|owner| owner.phase == AqPhase::Buried)
        } else {
            r.phase == AqPhase::Buried
        }
    })
}

pub(crate) fn holds(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if unit.entry == CRYSTAL && !unit.is_player() {
        return true;
    }
    if !temple(unit) {
        return false;
    }
    if matches!(unit.entry, SMALL_PORTAL | GIANT_PORTAL) {
        return true;
    }
    (tentacle(unit.entry) || unit.entry == HATCHLING || BUGS.contains(&unit.entry))
        && ctx
            .db
            .game_aq_actor()
            .creature_guid()
            .find(unit.guid)
            .is_some_and(|r| r.phase != AqPhase::Active)
}

pub(super) fn manages_target(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    (temple(unit) && tentacle(unit.entry)) || holds(ctx, unit)
}

fn players(ctx: &ReducerContext, unit: &WorldEntity) -> Vec<WorldEntity> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(0u32)
        .filter(|p| {
            p.is_player()
                && !p.dead
                && !p.godmode
                && p.map_id == unit.map_id
                && p.instance_id == unit.instance_id
                && !crate::auth::is_game_master(ctx, p.guid)
        })
        .collect()
}

fn zone(ctx: &ReducerContext, unit: &WorldEntity) {
    let list = players(ctx, unit);
    for p in &list {
        if combat::may_harm(ctx, unit, p) {
            threat::engage_without_threat(ctx, unit.guid, p.guid);
            if let Some(pet) = super::pet_of(ctx, p.guid)
                .filter(|pet| !pet.dead && combat::may_harm(ctx, unit, pet))
            {
                threat::engage_without_threat(ctx, unit.guid, pet.guid);
            }
        }
    }
}

fn clear_threat(ctx: &ReducerContext, guid: u64) {
    threat::scale_all_threat(
        ctx,
        threat::ScaleAllThreat {
            creature_guid: guid,
            percent: -100,
        },
    );
}

fn victim(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    ctx.db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .map(|r| r.target_guid)
}

fn heal(ctx: &ReducerContext, guid: u64) {
    if let Some(mut u) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| !u.dead && u.health != u.max_health)
    {
        u.health = u.max_health;
        u.update(ctx);
    }
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.dead || unit.is_player() || (unit.entry != CRYSTAL && !temple(unit)) {
        return;
    }
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_aq_actor();
    if unit.entry == CRYSTAL {
        forget(ctx, unit.guid);
        super::ruins::chase(ctx, unit.guid, false);
        let mut row = AqActor::new(unit, AqPhase::Detecting, now, 0);
        row.remaining_ms = 2000;
        row.cast_ms = 1000;
        rows.insert(row);
        return;
    }
    if BUGS.contains(&unit.entry) {
        forget(ctx, unit.guid);
        return;
    }
    if unit.entry == HATCHLING {
        forget(ctx, unit.guid);
        rows.insert(hatchling(now, unit));
        return;
    }
    if !tentacle(unit.entry) {
        return;
    }
    super::ruins::chase(ctx, unit.guid, false);
    movement::apply(
        ctx,
        unit.guid,
        eventai::current_definition_revision(ctx, unit.guid),
        eventai::MovementOperation::SetImmobilized(eventai::ImmobilizationInstruction {
            enabled: true,
            combat_only: false,
        }),
    );
    let mut row = AqActor::new(unit, AqPhase::Active, now, 0);
    if let Some(old) = rows.creature_guid().find(unit.guid) {
        row.portal_guid = old.portal_guid;
        row.orientation = old.orientation;
        rows.creature_guid().delete(unit.guid);
    }
    if let Some((entry, _)) = portal(unit.entry) {
        row.phase = AqPhase::Birth;
        if row.portal_guid == 0 {
            let at = world::position(ctx, unit);
            let loc = SummonLocation {
                x: at.x,
                y: at.y,
                z: portal_height(ctx, unit, entry),
                orientation: 0.,
                lifetime_ms: 500,
                despawn: SummonDespawn::CorpseTimed,
            };
            if let Ok(guid) = place_temporary_summon(ctx, unit, entry, loc) {
                row.portal_guid = guid;
                if let Some(p) = ctx.db.game_world_entity().guid().find(guid) {
                    super::ruins::chase(ctx, guid, false);
                    let mut link = AqActor::new(&p, AqPhase::Portal, now, u64::MAX - now);
                    link.portal_guid = unit.guid;
                    rows.insert(link);
                    zone(ctx, &p);
                }
            }
        }
    }
    if matches!(unit.entry, CLAW | GIANT_CLAW) {
        heal(ctx, unit.guid);
        spell_list::end_engagement(ctx, unit.guid);
    }
    rows.insert(row);
    zone(ctx, unit);
    combat::stop_attack_for(ctx, unit.guid);
}

fn hatchling(now: u64, unit: &WorldEntity) -> AqActor {
    AqActor::new(unit, AqPhase::Waiting, now, 2500)
}

fn nearest(targets: impl Iterator<Item = (u64, f32)>) -> Option<u64> {
    targets
        .filter(|(_, d)| *d <= 200.)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|t| t.0)
}

pub(crate) fn waiting(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    unit.entry == HATCHLING
        && temple(unit)
        && ctx
            .db
            .game_aq_actor()
            .creature_guid()
            .find(unit.guid)
            .is_some()
}

pub(crate) fn attacked(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == HATCHLING
        && temple(unit)
        && ctx.db.game_aq_actor().creature_guid().delete(unit.guid)
    {
        zone(ctx, unit);
    }
}

fn hatch(ctx: &ReducerContext, unit: &WorldEntity) {
    forget(ctx, unit.guid);
    zone(ctx, unit);
    let edge = bounding_radius(ctx, unit);
    let targets = threat::ranked(ctx, unit.guid)
        .into_iter()
        .filter_map(|(id, _)| ctx.db.game_world_entity().guid().find(id))
        .filter(|p| !p.dead && combat::may_harm(ctx, unit, p))
        .map(|p| {
            (
                p.guid,
                (world::distance_sq(ctx, unit, &p).sqrt() - edge - bounding_radius(ctx, &p))
                    .max(0.),
            )
        });
    if let Some(target) = nearest(targets) {
        threat::credit_threat(ctx, unit.guid, target, 1);
        combat::arm_creature_engagement(ctx, unit.guid, target, false);
    }
}

fn pause_rotation(ctx: &ReducerContext, guid: u64, elapsed: u64, only_hamstring: bool) {
    let states = ctx.db.game_creature_spell_list_state();
    if let Some(mut state) = states.creature_guid().find(guid).filter(|s| s.list_id == 0) {
        let count = if only_hamstring {
            1
        } else {
            state.slot_ready_ms.len()
        };
        for due in state.slot_ready_ms.iter_mut().take(count) {
            *due = due.saturating_add(elapsed);
        }
        state.next_pass_ms = state.next_pass_ms.saturating_add(elapsed);
        states.creature_guid().update(state);
    }
}

pub(super) fn corpse_removed(ctx: &ReducerContext, guid: u64) {
    if let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.dead && temple(u) && BUGS.contains(&u.entry))
    {
        crate::encounter::dungeons::dialogue::say(ctx, unit, 11115);
    }
}

fn devourer(dead: &WorldEntity, other: &WorldEntity) -> bool {
    temple(other)
        && other.instance_id == dead.instance_id
        && !other.dead
        && other.entry != dead.entry
        && BUGS.contains(&other.entry)
}

pub(crate) fn devour(ctx: &ReducerContext, dead: &WorldEntity) -> bool {
    if !BUGS.contains(&dead.entry) || !temple(dead) {
        return false;
    }
    let mut eating = false;
    let now = time::now_ms(ctx);
    let at = world::position(ctx, dead);
    for entry in BUGS {
        for mut other in ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(entry)
            .filter(|u| devourer(dead, u))
        {
            eating = true;
            let mut row = AqActor::new(&other, AqPhase::Devouring, now, 4001);
            row.target_guid = victim(ctx, other.guid).unwrap_or(other.target_guid);
            let guid = other.guid;
            // A second death during the sprint restarts the four-second wait.
            if let Some(previous) = ctx.db.game_aq_actor().creature_guid().find(guid) {
                pause_rotation(ctx, guid, now.saturating_sub(previous.last_ms), false);
            }
            forget(ctx, other.guid);
            ctx.db.game_aq_actor().insert(row);
            let distance = world::position(ctx, &other).dist_sq(&at).sqrt();
            let speed = crate::modifiers::creature_run_speed(ctx, &other) * 2.7;
            other.target_guid = 0;
            other.update(ctx);
            let _ = leg::ScriptedMove {
                to: (at.x, at.y, at.z),
                run: true,
                travel_ms: ((1000. * distance / speed) as u32).max(1),
                pathfinding: true,
                inform_point: Some(1),
            }
            .start(ctx, guid);
        }
    }
    if eating {
        crate::loot::tag::clear(ctx, dead.guid);
    }
    eating
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if tentacle(death.entry)
        || BUGS.contains(&death.entry)
        || matches!(death.entry, HATCHLING | CRYSTAL)
    {
        forget(ctx, death.creature_guid);
    }
}

fn crystal_check(players: usize, remaining: u64, diff: u64) -> Option<bool> {
    (remaining < diff).then_some(players > 1)
}

fn whispers(zone: u32) -> u32 {
    match zone {
        17 => 26259,
        400 => 26258,
        405 => 26195,
        357 | 440 | 490 => 26197,
        _ => 26198,
    }
}

fn crystal(ctx: &ReducerContext, unit: &WorldEntity, row: &mut AqActor, diff: u64) -> bool {
    use crate::game_spell;
    let near: Vec<_> = players(ctx, unit)
        .into_iter()
        .filter(|p| {
            world::distance_sq(ctx, unit, p)
                < (55. + bounding_radius(ctx, unit) + bounding_radius(ctx, p)).powi(2)
        })
        .collect();
    if near.is_empty() && !combat::is_engaged(ctx, unit.guid) {
        row.due_ms = row.last_ms + 250;
        return true;
    }
    if let Some(aggro) = crystal_check(near.len(), row.remaining_ms, diff) {
        if !aggro {
            eventai::edges::script_evade(ctx, unit.guid, false);
            return false;
        }
        for p in &near {
            threat::engage_without_threat(ctx, unit.guid, p.guid);
        }
        row.remaining_ms = 2000;
    } else {
        row.remaining_ms -= diff;
    }
    if near.len() < 2 {
        return true;
    }
    let ranked = threat::ranked(ctx, unit.guid);
    let Some(&(first, _)) = ranked.first() else {
        return true;
    };
    if victim(ctx, unit.guid).is_none() {
        cycle::direct_attack(ctx, unit.guid, first);
    }
    let sheep = spell::charm::charm_of(ctx, unit.guid).is_some_and(|charm| {
        ctx.db
            .game_aura()
            .by_target()
            .filter(charm.charmed_guid)
            .any(|a| {
                ctx.db
                    .game_spell()
                    .spell_id()
                    .find(a.spell_id)
                    .is_some_and(|s| s.mechanic == 17)
            })
    });
    if row.cast_ms < diff || sheep {
        let target = ranked[ctx.random::<u32>() as usize % ranked.len()].0;
        let at = world::position(ctx, unit);
        let spell_id =
            whispers(crate::terrain::zone_id_at(ctx, unit.map_id, at.x, at.y).unwrap_or(0));
        if !spell::has_aura(ctx, target, spell_id)
            && super::ahnqiraj::direct(ctx, unit, spell_id, target)
        {
            row.cast_ms = 20000;
        }
    } else {
        row.cast_ms -= diff;
    }
    true
}

fn height(base: f32, samples: impl Iterator<Item = f32>) -> f32 {
    let mut high = base;
    let mut sum = 0.;
    for z in samples.filter(|z| (*z - base).abs() < 0.5) {
        high = high.max(z);
        sum += z - base;
    }
    if sum > 0. {
        high
    } else {
        base
    }
}

fn portal_height(ctx: &ReducerContext, unit: &WorldEntity, entry: u32) -> f32 {
    let at = world::position(ctx, unit);
    let radius = if entry == GIANT_PORTAL { 8. } else { 3. };
    height(
        at.z,
        (0..8).filter_map(|i| {
            let (dy, dx) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
            crate::vmap::floor_z(
                ctx,
                unit.map_id,
                unit.instance_id,
                at.x + radius * dx,
                at.y + radius * dy,
                at.z,
            )
        }),
    )
}

fn relocate(ctx: &ReducerContext, mut unit: WorldEntity, x: f32, y: f32, z: f32) {
    unit.place(x, y, z, world::MoveClock::Unchanged)
        .unexplored();
    unit.turn(0.);
    leg::park_facing(ctx, &unit, 0.);
    unit.update(ctx);
}

// AddPlayerToStomach applies Digestive Acid on entry and removes it on exit.
// The spell is the observable stomach marker in the Module.
fn outside(ctx: &ReducerContext, list: &[WorldEntity]) -> Option<u64> {
    let ids: Vec<_> = list
        .iter()
        .filter(|p| combat::is_engaged(ctx, p.guid) && !spell::has_aura(ctx, p.guid, 26476))
        .map(|p| p.guid)
        .collect();
    (!ids.is_empty()).then(|| ids[ctx.random::<u32>() as usize % ids.len()])
}

fn idle_orientation(entry: u32, orientation: f32) -> Option<f32> {
    (entry == FLESH).then_some(orientation)
}

fn melee(ctx: &ReducerContext, unit: &WorldEntity, row: &AqActor, now: u64) -> bool {
    if spell::is_non_melee_spell_casting(ctx, unit.guid) {
        return true;
    }
    let body = MeleeBody::of(ctx, unit);
    let reachable = |id: u64| {
        ctx.db.game_world_entity().guid().find(id).is_some_and(|p| {
            !p.dead
                && combat::may_harm(ctx, unit, &p)
                && in_melee_reach(&body, &MeleeBody::of(ctx, &p))
        })
    };
    let old = victim(ctx, unit.guid);
    let forced = threat::forced_target(ctx, unit.guid, now);
    for id in [old, forced]
        .into_iter()
        .flatten()
        .filter(|id| !reachable(*id))
    {
        threat::scale_selected_threat(
            ctx,
            threat::ScaleSelectedThreat {
                creature_guid: unit.guid,
                source_guid: id,
                percent: -100,
            },
        );
    }
    let target = forced.filter(|id| reachable(*id)).or_else(|| {
        threat::ranked(ctx, unit.guid)
            .into_iter()
            .map(|(id, _)| id)
            .find(|id| reachable(*id))
    });
    if let Some(id) = target {
        if !spell::is_action_blocked(ctx, unit.guid) {
            if old != Some(id) || unit.target_guid != id {
                cycle::direct_attack(ctx, unit.guid, id);
            }
            let _ = movement::apply_relay_facing(ctx, unit.guid, Some(id));
        }
        return true;
    }
    if old.is_some() {
        combat::stop_attack_for(ctx, unit.guid);
    }
    if unit.target_guid != 0 {
        if let Some(mut actor) = ctx.db.game_world_entity().guid().find(unit.guid) {
            actor.target_guid = 0;
            actor.update(ctx);
        }
    }
    if let Some(facing) = idle_orientation(unit.entry, row.orientation)
        .filter(|f| *f != crate::world::position(ctx, unit).orientation)
    {
        let _ = movement::apply_relay_orientation(ctx, unit.guid, facing);
    }
    false
}

fn claw_timers(entry: u32, now: u64, mut roll: impl FnMut() -> u32) -> Vec<u64> {
    let mut timers = vec![now + 2000];
    if entry == GIANT_CLAW {
        timers.extend((0..2).map(|_| now + 6000 + u64::from(roll() % 6001)));
    }
    timers
}

// The two giant-claw cooldowns count down even before a melee target
// arrives. Hamstring alone pauses while the claw cannot reach anyone.
fn begin_claw(ctx: &ReducerContext, unit: &WorldEntity, now: u64) {
    let states = ctx.db.game_creature_spell_list_state();
    states.creature_guid().delete(unit.guid);
    states.insert(spell_list::CreatureSpellListState {
        creature_guid: unit.guid,
        list_id: 0,
        next_pass_ms: now,
        slot_ready_ms: claw_timers(unit.entry, now, || ctx.random()),
        holds_position: false,
        holds_melee: false,
        movement_released: false,
        victim_unreachable_ms: 0,
        cast_spell_id: 0,
        cast_ends_ms: 0,
    });
}

fn eye(entry: u32) -> Option<(u32, u64)> {
    match entry {
        EYE => Some((26143, 1500)),
        GIANT_EYE => Some((26134, 2501)),
        _ => None,
    }
}

fn claw_phase(phase: AqPhase, remaining: u64, diff: u64, contact: bool) -> (AqPhase, u64) {
    match phase {
        AqPhase::Active if contact => (phase, 5000),
        AqPhase::Active if remaining < diff => (AqPhase::Submerging, 1000),
        AqPhase::Submerging if remaining < diff => (AqPhase::Buried, 1000),
        _ => (phase, remaining.saturating_sub(diff)),
    }
}

fn tentacle_tick(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    row: &mut AqActor,
    now: u64,
    diff: u64,
) -> bool {
    let guid = unit.guid;
    if unit.entry == FLESH {
        melee(ctx, unit, row, now);
        return true;
    }
    let list = players(ctx, unit);
    if list.is_empty() {
        if mobility::is_temporary_summon(ctx, guid) {
            let _ = mobility::force_despawn(ctx, guid, 0);
            return false;
        }
        if row.portal_guid != 0 {
            let _ = mobility::force_despawn(ctx, row.portal_guid, 0);
            row.portal_guid = 0;
        }
        return true;
    }
    if row.phase == AqPhase::Birth {
        if row.remaining_ms == 0 {
            if let Some((_, rupture)) = portal(unit.entry) {
                super::ahnqiraj::cast(ctx, unit, rupture, guid, Triggered);
                super::ahnqiraj::cast(ctx, unit, 26262, guid, Direct);
            }
            row.remaining_ms = 3000;
            return true;
        }
        if row.remaining_ms > diff {
            row.remaining_ms -= diff;
            return true;
        }
        row.phase = AqPhase::Active;
        row.remaining_ms = 5000;
        if matches!(unit.entry, CLAW | GIANT_CLAW) {
            begin_claw(ctx, unit, now);
        }
    }
    if let Some((spell_id, delay)) = eye(unit.entry) {
        row.cast_ms = row.cast_ms.saturating_sub(diff);
        if spell::is_non_melee_spell_casting(ctx, guid) {
            if row.target_guid != 0 && spell::has_aura(ctx, row.target_guid, 26476) {
                spell::interrupt_cast(ctx, guid);
                spell::break_channel(ctx, guid);
                if unit.entry == GIANT_EYE {
                    row.cast_ms = 0;
                }
            }
            return true;
        }
        row.target_guid = 0;
        if row.cast_ms == 0 {
            if let Some(id) =
                outside(ctx, &list).filter(|id| super::ahnqiraj::direct(ctx, unit, spell_id, *id))
            {
                row.target_guid = id;
                row.cast_ms = delay;
                let _ = movement::apply_relay_facing(ctx, guid, Some(id));
                if let Some(mut actor) = ctx.db.game_world_entity().guid().find(guid) {
                    actor.target_guid = id;
                    actor.update(ctx);
                }
                return true;
            }
        }
        melee(ctx, unit, row, now);
        return true;
    }
    if row.phase == AqPhase::Buried && row.remaining_ms < diff {
        if let Some(target) =
            outside(ctx, &list).and_then(|id| ctx.db.game_world_entity().guid().find(id))
        {
            let at = world::position(ctx, &target);
            let angle = ctx.random::<u32>() as f32 / u32::MAX as f32 * std::f32::consts::TAU;
            let radius = ctx.random::<u32>() as f32 / u32::MAX as f32 * 0.5;
            let x = at.x + radius * angle.cos();
            let y = at.y + radius * angle.sin();
            let z = crate::vmap::floor_z(ctx, unit.map_id, unit.instance_id, x, y, at.z)
                .unwrap_or(at.z);
            let units = ctx.db.game_world_entity();
            if let Some(claw) = units.guid().find(guid) {
                relocate(ctx, claw, x, y, z);
            }
            if let Some(claw) = units.guid().find(guid) {
                if let Some(p) = units.guid().find(row.portal_guid) {
                    let h = portal_height(ctx, &claw, p.entry);
                    relocate(ctx, p, x, y, h);
                }
                clear_threat(ctx, guid);
                spell::strip_spell_auras(ctx, guid, &[26234, 21859]);
                reset(ctx, &claw);
                return false;
            }
        }
        return true;
    }
    let contact = row.phase == AqPhase::Active && melee(ctx, unit, row, now);
    if row.phase == AqPhase::Active && !contact {
        pause_rotation(ctx, guid, diff, true);
    }
    let (phase, remaining) = claw_phase(row.phase, row.remaining_ms, diff, contact);
    if phase == AqPhase::Submerging && phase != row.phase {
        super::ahnqiraj::cast(ctx, unit, 26234, guid, Direct);
    }
    row.phase = phase;
    row.remaining_ms = remaining;
    true
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_aq_actor();
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| !u.dead && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        let diff = now.saturating_sub(row.last_ms);
        row.last_ms = now;
        match row.phase {
            AqPhase::Waiting => {
                hatch(ctx, &unit);
                continue;
            }
            AqPhase::Devouring => {
                forget(ctx, guid);
                pause_rotation(ctx, guid, diff, false);
                clear_threat(ctx, guid);
                heal(ctx, guid);
                let id = victim(ctx, guid).unwrap_or(row.target_guid);
                if ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(id)
                    .is_some_and(|target| !target.dead && combat::may_harm(ctx, &unit, &target))
                {
                    cycle::direct_attack(ctx, guid, id);
                }
                continue;
            }
            AqPhase::Detecting => {
                if !crystal(ctx, &unit, &mut row, diff) {
                    continue;
                }
            }
            AqPhase::Portal => continue,
            _ => {
                if !tentacle_tick(ctx, &unit, &mut row, now, diff) {
                    continue;
                }
            }
        }
        if rows.creature_guid().find(guid).is_some() {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(entry: u32) -> WorldEntity {
        let mut unit = WorldEntity::blank(10, 531, 7, [0.; 4]);
        unit.entry = entry;
        unit
    }

    #[test]
    fn giant_eye_uses_nature_rupture_and_repeats_beam_after_strict_cooldown() {
        assert_eq!(portal(GIANT_EYE), Some((15910, 26478)));
        assert_eq!(eye(GIANT_EYE), Some((26134, 2501)));
        assert_eq!(height(4., [4.25, 4.125, 6., 3.5].into_iter()), 4.25);
        assert_eq!(height(4., [4.125, 3.75].into_iter()), 4.);
    }

    #[test]
    fn small_claw_resets_evade_on_contact_and_has_only_hamstring() {
        assert_eq!(portal(CLAW), Some((15904, 26139)));
        assert_eq!(claw_timers(CLAW, 100, || panic!()), [2100]);
        assert_eq!(
            claw_phase(AqPhase::Active, 1, 200, true),
            (AqPhase::Active, 5000)
        );
        assert_eq!(
            claw_phase(AqPhase::Active, 5000, 5000, false),
            (AqPhase::Active, 0)
        );
        assert_eq!(
            claw_phase(AqPhase::Active, 0, 1, false),
            (AqPhase::Submerging, 1000)
        );
    }

    #[test]
    fn eye_channels_mind_flay_with_a_resist_retry_delay() {
        assert_eq!(portal(EYE), Some((15904, 26139)));
        assert_eq!(eye(EYE), Some((26143, 1500)));
        assert_eq!(eye(CLAW), None);
    }

    #[test]
    fn crystal_requires_two_players_and_uses_the_zone_strength() {
        assert_eq!(crystal_check(2, 2000, 2000), None);
        assert_eq!(crystal_check(1, 0, 1), Some(false));
        assert_eq!(crystal_check(2, 0, 1), Some(true));
        assert_eq!(
            [17, 400, 405, 357, 440, 490, 1377, 0].map(whispers),
            [26259, 26258, 26195, 26197, 26197, 26197, 26198, 26198]
        );
    }

    #[test]
    fn flesh_has_no_portal_and_recovers_its_original_facing_without_a_victim() {
        assert!(tentacle(FLESH));
        assert_eq!(portal(FLESH), None);
        assert_eq!(idle_orientation(FLESH, 2.5), Some(2.5));
        for entry in [CLAW, GIANT_CLAW, EYE, GIANT_EYE] {
            assert_eq!(idle_orientation(entry, 2.5), None);
        }
    }

    #[test]
    fn only_living_trio_peers_in_the_same_temple_can_devour_the_corpse() {
        let dead = actor(15511);
        assert!(!devourer(&dead, &dead));
        for entry in [15543, 15544] {
            let mut other = actor(entry);
            assert!(devourer(&dead, &other));
            other.dead = true;
            assert!(!devourer(&dead, &other));
            other.dead = false;
            other.instance_id += 1;
            assert!(!devourer(&dead, &other));
        }
        assert!(!devourer(&dead, &actor(HATCHLING)));
    }

    #[test]
    fn giant_claw_buries_after_the_visual_and_rerolls_both_attacks_at_rebirth() {
        assert_eq!(portal(GIANT_CLAW), Some((15910, 26478)));
        assert_eq!(
            claw_phase(AqPhase::Submerging, 1000, 1000, false),
            (AqPhase::Submerging, 0)
        );
        assert_eq!(
            claw_phase(AqPhase::Submerging, 0, 1, false),
            (AqPhase::Buried, 1000)
        );
        assert_eq!(
            claw_phase(AqPhase::Buried, 1000, 500, false),
            (AqPhase::Buried, 500)
        );
        let mut rolls = [6000, 0, 0, 6000].into_iter();
        assert_eq!(
            claw_timers(GIANT_CLAW, 3000, || rolls.next().unwrap()),
            [5000, 15000, 9000]
        );
        assert_eq!(
            claw_timers(GIANT_CLAW, 13000, || rolls.next().unwrap()),
            [15000, 19000, 25000]
        );
    }

    #[test]
    fn hatchling_waits_two_and_a_half_seconds_and_chooses_the_nearest_enemy_in_range() {
        let timer = hatchling(900, &actor(HATCHLING));
        assert_eq!(timer.due_ms, 3400);
        assert_eq!(timer.phase, AqPhase::Waiting);
        assert_eq!(
            nearest([(1, 201.), (2, 200.), (3, 2.)].into_iter()),
            Some(3)
        );
        assert_eq!(nearest([(1, 200.)].into_iter()), Some(1));
        assert_eq!(nearest([(1, 200.01)].into_iter()), None);
    }
}
