//! instance_razorfen_kraul::SetData and OnObjectCreate.
use super::{get_encounter_state, key, living, set_object, upsert_state_row, ENCOUNTER_DONE};
use crate::creatures::{
    eventai::{
        self, movement, DefaultMovement, IdleMovementIntent, MovementOperation, PatrolIntent,
        RelayForcedMovement,
    },
    patrol::game_creature_script_waypoint,
};
use crate::encounter::EncounterSignal;
use crate::{game_creature_spawn, game_creature_waypoint, CreatureWaypoint, WorldEntity};
use spacetimedb::{ReducerContext, Table};

pub(super) const MAP: u32 = 47;
pub(super) const WARD: u32 = 21099;
pub(super) const AGATHELOS: u32 = key(MAP, 1);
pub(super) const KEEPER: u32 = 4625;

// Idle spawns have no automatic patrol. Materialize their default route only on
// the instance copy, whose waypoints are removed along with the instance.
fn ensure_route(ctx: &ReducerContext, unit: &WorldEntity) {
    let points = ctx.db.game_creature_waypoint();
    if points.by_creature().filter(unit.guid).next().is_some() {
        return;
    }
    let Some(spawn) = ctx.db.game_creature_spawn().guid().find(unit.guid) else {
        return;
    };
    let source = lyracore_shared::guid::creature_spawn_id(crate::creatures::source_of(&spawn));
    let paths = ctx.db.game_creature_script_waypoint();
    for owner in [(1u8, source), (2, unit.entry)] {
        let mut route: Vec<_> = paths.by_path().filter(owner).collect();
        if route.is_empty() {
            continue;
        }
        route.sort_by_key(|row| row.point);
        // Imports and instance copies assign explicit IDs outside the sequence.
        let last = points.iter().map(|point| point.id).max().unwrap_or(0);
        let Some(end) = last.checked_add(route.len() as u64) else {
            spacetimedb::log::error!("Agathelos waypoint IDs exhausted");
            return;
        };
        crate::creatures::patrol::forget_imported(ctx.timestamp);
        for (id, row) in (last + 1..=end).zip(route) {
            points.insert(CreatureWaypoint {
                id,
                creature_guid: unit.guid,
                x: row.x,
                y: row.y,
                z: row.z,
                wait_ms: row.wait_ms,
                orientation: row.orientation,
                wander_yd: row.wander_yd,
                script_id: row.script_id,
                source_point: row.point,
            });
        }
        break;
    }
}

fn run(ctx: &ReducerContext, unit: &WorldEntity) {
    ensure_route(ctx, unit);
    let patrol = MovementOperation::SetDefault(DefaultMovement {
        idle: IdleMovementIntent::Patrol(PatrolIntent { path_id: 0 }),
        always_replace: true,
    });
    let revision = eventai::current_definition_revision(ctx, unit.guid);
    if !movement::apply(ctx, unit.guid, revision, patrol)
        || movement::apply_relay_walking(ctx, unit.guid, RelayForcedMovement::Run).is_err()
    {
        spacetimedb::log::warn!("Agathelos {} could not start his patrol", unit.guid);
    }
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == 4422 && get_encounter_state(ctx, unit.instance_id, AGATHELOS) == ENCOUNTER_DONE
    {
        run(ctx, unit);
    }
}

fn release(state: u8, keeper_alive: impl FnOnce() -> bool) -> bool {
    state != ENCOUNTER_DONE && !keeper_alive()
}

fn keeper_completion(entry: u32, signal: EncounterSignal) -> bool {
    entry == KEEPER && signal == EncounterSignal::Complete
}

pub(crate) fn notify(
    ctx: &ReducerContext,
    source: &WorldEntity,
    signal: EncounterSignal,
) -> Result<(), String> {
    if !keeper_completion(source.entry, signal) {
        return Err(format!(
            "invalid Razorfen Kraul signal {signal:?} from {}",
            source.entry
        ));
    }
    // EventAI and the direct death hook can both report the same keeper.
    died(ctx, source);
    Ok(())
}

pub(super) fn died(ctx: &ReducerContext, keeper: &WorldEntity) {
    let state = get_encounter_state(ctx, keeper.instance_id, AGATHELOS);
    if release(state, || living(ctx, keeper, KEEPER).is_some()) {
        upsert_state_row(ctx, keeper.instance_id, AGATHELOS, ENCOUNTER_DONE, 0);
        set_object(ctx, keeper, WARD, true);
        if let Some(boss) = living(ctx, keeper, 4422) {
            run(ctx, &boss);
        }
    }
}

#[test]
fn only_the_last_keeper_releases_agathelos_once() {
    assert!(!release(0, || true));
    assert!(release(0, || false));
    assert!(!release(ENCOUNTER_DONE, || false));
    assert_eq!(super::gate(47, 21099), Some(AGATHELOS));
    assert_eq!(super::gate(48, 21099), None);
    assert_eq!(super::death_event(4625, || false), Some((MAP, AGATHELOS)));
}

#[test]
fn only_keeper_completion_can_trigger_the_ward_from_eventai() {
    use EncounterSignal::*;
    assert!(keeper_completion(4625, Complete));
    assert!(!keeper_completion(4422, Complete));
    for signal in [Begin, Fail, Reset, RecordTime] {
        assert!(!keeper_completion(4625, signal));
    }
}
