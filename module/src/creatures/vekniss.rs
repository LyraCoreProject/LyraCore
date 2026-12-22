//! Vekniss Guardian, vmangos d9173eca boss_sartura.cpp mob_vekniss_guardianAI: the strange
//! noise eight spawns emit after aggro, and the call for help below a quarter of health.
use super::{ahnqiraj::cast, TickScope};
use crate::{
    combat, encounter::dungeons::dialogue, game_creature_spawn, game_world_entity,
    spell::CreatureSpellStartMode::Direct, time, world, WorldEntity,
};
use spacetimedb::{table, ReducerContext, Table};

const ENTRY: u32 = 15233;
const TEMPLE: u32 = 531;
const IMPALE: u32 = 26025;
const EMIT: u32 = 10755;
/// The spawns whose Aggro starts the emote timer.
const EMITTERS: [u32; 8] = [87595, 87671, 87610, 87611, 87618, 87627, 87628, 87641];
const EMIT_DELAY_MS: u64 = 2500;
const ASSIST_YD: f32 = 45.0;

#[table(
    accessor = game_vekniss,
    name = "volatile_game_vekniss",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct Vekniss {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    /// When the emote is due; 0 for none.
    pub emote_due_ms: u64,
    pub called_for_help: bool,
}
crate::outside_table_catalog!(game_vekniss);

fn guardian(unit: &WorldEntity) -> bool {
    unit.entry == ENTRY && unit.map_id == TEMPLE && unit.instance_id != 0 && !unit.is_player()
}

fn emitter(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    let Some(spawn) = ctx.db.game_creature_spawn().guid().find(unit.guid) else {
        return false;
    };
    let source = super::source_of(&spawn);
    EMITTERS
        .iter()
        .any(|&id| lyracore_package_delta::packed_creature_spawn_guid(ENTRY, id) == source)
}

/// `UpdateAI` runs the timer with `timer < diff`.
fn emote_due(now: u64) -> u64 {
    now + EMIT_DELAY_MS + 1
}

/// `GetHealthPercent() < 25.0f`, read before the incoming hit lands.
fn calls_for_help(health: u32, max_health: u32) -> bool {
    u64::from(health) * 100 < u64::from(max_health) * 25
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if !guardian(unit) || unit.dead {
        return;
    }
    let due = if emitter(ctx, unit) {
        emote_due(time::now_ms(ctx))
    } else {
        0
    };
    let rows = ctx.db.game_vekniss();
    match rows.creature_guid().find(unit.guid) {
        Some(mut row) => {
            if due != 0 {
                row.emote_due_ms = due;
                rows.creature_guid().update(row);
            }
        }
        None => {
            rows.insert(Vekniss {
                creature_guid: unit.guid,
                instance_id: unit.instance_id,
                emote_due_ms: due,
                called_for_help: false,
            });
        }
    }
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_vekniss().creature_guid().delete(guid);
}

/// Reset clears the call for help and the emote timer.
pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == ENTRY {
        forget(ctx, unit.guid);
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry == ENTRY {
        forget(ctx, death.creature_guid);
    }
}

/// Living guardians within 45 yards in line of sight, as `ImpaleAssist` reaches them.
fn helpers(ctx: &ReducerContext, unit: &WorldEntity) -> Vec<u64> {
    let at = world::position(ctx, unit);
    let radius = combat::reach::bounding_radius(ctx, unit);
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(ENTRY)
        .filter(|other| {
            other.guid != unit.guid
                && !other.dead
                && crate::helpers::in_same_partition(other, unit.map_id, unit.instance_id)
        })
        .filter(|other| {
            let there = world::position(ctx, other);
            let reach = ASSIST_YD + radius + combat::reach::bounding_radius(ctx, other);
            at.dist_sq(&there) < reach * reach
                && crate::nav::has_los(
                    ctx,
                    unit.map_id,
                    unit.instance_id,
                    (at.x, at.y, at.z),
                    (there.x, there.y, there.z),
                )
        })
        .map(|other| other.guid)
        .collect()
}

/// `DamageTaken`: once per Reset below a quarter of health a guardian calls the others; one
/// that finds none impales on its own.
pub(crate) fn damage_taken(ctx: &ReducerContext, unit: &WorldEntity) {
    if !guardian(unit) || !calls_for_help(unit.health, unit.max_health) {
        return;
    }
    let rows = ctx.db.game_vekniss();
    let mut row = rows.creature_guid().find(unit.guid).unwrap_or(Vekniss {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        emote_due_ms: 0,
        called_for_help: false,
    });
    if row.called_for_help {
        return;
    }
    row.called_for_help = true;
    if rows.creature_guid().find(unit.guid).is_some() {
        rows.creature_guid().update(row);
    } else {
        rows.insert(row);
    }
    let assistants = helpers(ctx, unit);
    if assistants.is_empty() {
        cast(ctx, unit, IMPALE, unit.guid, Direct);
        return;
    }
    let to = world::position(ctx, unit);
    for guid in assistants {
        let Some(helper) = ctx.db.game_world_entity().guid().find(guid) else {
            continue;
        };
        let speed = crate::modifiers::creature_run_speed(ctx, &helper);
        let speed = crate::modifiers::effective_move_speed(ctx, guid, speed);
        let distance = world::position(ctx, &helper).dist_sq(&to).sqrt();
        let Some(charge) = assist((to.x, to.y, to.z), distance, speed) else {
            continue;
        };
        if charge.start(ctx, guid).is_ok() {
            crate::native::chat::script_sound(
                ctx,
                guid,
                3330,
                super::eventai::SoundPlayback::Distance(None),
            );
        }
    }
}

fn assist(to: (f32, f32, f32), distance: f32, speed: f32) -> Option<super::leg::ScriptedMove> {
    (speed > 0.0).then(|| super::leg::ScriptedMove {
        to,
        run: true,
        travel_ms: ((distance * 1000.0 / (2.5 * speed)) as u32).max(1),
        pathfinding: true,
        inform_point: Some(1),
    })
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if guardian(unit) && !unit.dead && point == 1 {
        cast(ctx, unit, IMPALE, unit.guid, Direct);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_vekniss();
    let due: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(1u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    for mut row in due {
        if row.emote_due_ms == 0 || now < row.emote_due_ms {
            continue;
        }
        let guid = row.creature_guid;
        row.emote_due_ms = 0;
        rows.creature_guid().update(row);
        // UpdateAI only counts down for a guardian with a victim.
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| guardian(&unit) && !unit.dead)
        {
            dialogue::say_by_guid(ctx, guid, EMIT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assist_runs_at_two_and_a_half_times_speed_and_reports_the_impale_point() {
        let to = (12., 14., 16.);
        assert!(assist(to, 35., 0.).is_none());
        let leg = assist(to, 35., 7.).unwrap();
        assert_eq!(
            (leg.to, leg.travel_ms, leg.inform_point),
            (to, 2000, Some(1))
        );
        assert!(leg.run && leg.pathfinding);
        assert_eq!(assist(to, 0., 7.).unwrap().travel_ms, 1);
    }

    #[test]
    fn guardians_call_for_help_strictly_below_a_quarter_of_health() {
        assert!(!calls_for_help(25, 100));
        assert!(calls_for_help(24, 100));
        assert!(!calls_for_help(2500, 10000));
        assert!(calls_for_help(2499, 10000));
    }

    #[test]
    fn the_emote_follows_aggro_after_two_and_a_half_seconds() {
        assert_eq!(emote_due(1000), 3501);
    }

    #[test]
    fn only_eight_temple_spawns_emit() {
        assert_eq!(EMITTERS.len(), 8);
        let mut unit = WorldEntity::blank(1, TEMPLE, 7, [0.0; 4]);
        unit.entry = ENTRY;
        assert!(guardian(&unit));
        unit.instance_id = 0;
        assert!(!guardian(&unit));
    }
}
