//! Azshara's mob_mawsAI. EventAI owns the combat spells and phase changes.
use super::{leg, presentation, TickScope};
use crate::{combat, game_world_entity, spell, time, WorldEntity};
use spacetimedb::{table, ReducerContext, Table};

pub(super) const ENTRY: u32 = 15571;
const MONSTER: u32 = 14;
const TIMEOUT_MS: u64 = 30_000;
const PATROLLING: u64 = u64::MAX;

// azshara.cpp ronde[1..=14]. Point zero is unused.
#[allow(clippy::excessive_precision)]
const PATROL: [(f32, f32); 14] = [
    (3561.725098, -6647.203613),
    (3569.491211, -6601.534668),
    (3567.581787, -6601.534668),
    (3556.089844, -6580.337402),
    (3535.929199, -6566.029785),
    (3512.707275, -6560.118164),
    (3481.141113, -6564.093262),
    (3471.087158, -6577.640137),
    (3457.589844, -6601.105957),
    (3455.857666, -6626.840820),
    (3464.808838, -6650.078613),
    (3482.844238, -6667.317383),
    (3506.620361, -6675.020020),
    (3525.413330, -6673.905273),
];

#[table(
    accessor = game_maws,
    name = "volatile_game_maws",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct Maws {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub last_point: u32,
    pub run: bool,
}
crate::outside_table_catalog!(game_maws);

impl Maws {
    fn engage(&mut self, now: u64) -> bool {
        if self.due_ms != PATROLLING {
            return false;
        }
        self.due_ms = now + TIMEOUT_MS;
        true
    }

    fn damage_taken(&mut self, now: u64) {
        if self.due_ms != PATROLLING {
            self.due_ms = now + TIMEOUT_MS;
        }
    }

    fn resume(&mut self, faction: u32) {
        self.due_ms = PATROLLING;
        self.run = faction != MONSTER;
    }

    fn arrive(&mut self, point: u32) -> Option<u32> {
        if !(1..=14).contains(&point) {
            return None;
        }
        self.last_point = point;
        (self.due_ms == PATROLLING).then_some(point % 14 + 1)
    }

    fn patrol(&self, ctx: &ReducerContext, point: u32) {
        let (x, y) = PATROL[point as usize - 1];
        let movement = leg::ScriptedMove {
            to: (x, y, -7.5),
            run: self.run,
            travel_ms: 0,
            pathfinding: false,
            inform_point: Some(point),
        };
        if let Err(error) = movement.start(ctx, self.creature_guid) {
            spacetimedb::log::warn!("Maws waypoint {point}: {error}");
        }
    }
}

fn live(unit: &WorldEntity) -> bool {
    unit.entry == ENTRY && unit.map_id == 1 && !unit.dead
}

pub(super) fn spawn(ctx: &ReducerContext, unit: &WorldEntity) {
    if live(unit) {
        let row = ctx.db.game_maws().insert(Maws {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms: PATROLLING,
            last_point: 2,
            run: unit.faction_template != MONSTER,
        });
        row.patrol(ctx, row.last_point);
    }
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if !live(unit) {
        return;
    }
    let rows = ctx.db.game_maws();
    if let Some(mut row) = rows.creature_guid().find(unit.guid) {
        let next = row.arrive(point);
        let row = rows.creature_guid().update(row);
        if let Some(next) = next {
            if point == 14 && unit.faction_template != MONSTER {
                let _ = presentation::apply_relay_faction(ctx, unit.guid, MONSTER, false);
            }
            row.patrol(ctx, next);
        }
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if !live(unit) {
        return;
    }
    let rows = ctx.db.game_maws();
    if let Some(mut row) = rows.creature_guid().find(unit.guid) {
        if row.engage(time::now_ms(ctx)) {
            rows.creature_guid().update(row);
            let Some(mut mover) = ctx.db.game_world_entity().guid().find(unit.guid) else {
                return;
            };
            leg::stop(ctx, &mut mover);
            mover.leg_ends_ms = 0;
            mover.update(ctx);
        }
    }
}

pub(crate) fn damage_taken(ctx: &ReducerContext, unit: &WorldEntity) {
    if !live(unit) {
        return;
    }
    let rows = ctx.db.game_maws();
    if let Some(mut row) = rows.creature_guid().find(unit.guid) {
        row.damage_taken(time::now_ms(ctx));
        rows.creature_guid().update(row);
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_maws().creature_guid().delete(guid);
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry == ENTRY {
        forget(ctx, death.creature_guid);
    }
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if !live(unit) {
        return false;
    }
    let rows = ctx.db.game_maws();
    let Some(mut row) = rows.creature_guid().find(unit.guid) else {
        return false;
    };
    row.resume(unit.faction_template);
    let row = rows.creature_guid().update(row);
    spell::shed_auras(ctx, spell::auras_on(ctx, unit.guid).collect());
    row.patrol(ctx, row.last_point);
    true
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    // UpdateAI checks LeaveCombatTimer < diff, so equality still permits damage.
    let due: Vec<_> = ctx
        .db
        .game_maws()
        .by_due()
        .filter(..time::now_ms(ctx))
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for row in due {
        let guid = row.creature_guid;
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|unit| live(unit) && unit.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        // CombatStop and DeleteThreatList clear the tag and engagement without
        // healing Maws or sending him back to the buoy as a generic evade would.
        spell::interrupt_cast(ctx, guid);
        spell::break_channel(ctx, guid);
        combat::disengage(ctx, guid);
        reset(ctx, &unit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patrolling() -> Maws {
        Maws {
            creature_guid: 1,
            instance_id: 0,
            due_ms: PATROLLING,
            last_point: 2,
            run: true,
        }
    }

    #[test]
    fn only_incoming_damage_extends_an_existing_fight() {
        let mut row = patrolling();
        row.damage_taken(10);
        assert_eq!(row.due_ms, PATROLLING);
        assert!(row.engage(100));
        assert!(!row.engage(200));
        assert_eq!(row.due_ms, 30_100);
        row.damage_taken(30_100);
        assert_eq!(row.due_ms, 60_100);
    }

    #[test]
    fn combat_remembers_the_landing_without_starting_another_leg() {
        let mut row = patrolling();
        assert_eq!(row.arrive(2), Some(3));
        row.engage(100);
        assert_eq!(row.arrive(3), None);
        assert_eq!(row.arrive(0), None);
        assert_eq!(row.arrive(15), None);
        assert_eq!(row.last_point, 3);
        row.resume(MONSTER);
        assert!(!row.run);
        assert_eq!(row.due_ms, PATROLLING);
        assert_eq!(row.arrive(row.last_point), Some(4));
        assert_eq!(row.arrive(14), Some(1));
    }
}
