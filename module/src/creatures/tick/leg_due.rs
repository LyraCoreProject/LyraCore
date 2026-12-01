use spacetimedb::{table, ReducerContext, Table};

use super::{game_creature_spline, CreatureSpline};

/// When the advance pass next looks at a unit's leg; one row per `game_creature_spline` row.
/// Read docs/adr/0012-narrow-unit-rows.md §4 before changing when a leg is due.
#[table(
    accessor = game_creature_leg_due,
    index(accessor = by_due, btree(columns = [due_micros]))
)]
pub struct CreatureLegDue {
    #[primary_key]
    pub guid: u64,
    pub instance_id: u64,
    pub due_micros: u64,
}

crate::outside_table_catalog!(game_creature_leg_due);

/// A new or replaced leg is due at its first firing.
pub(super) fn stamp(ctx: &ReducerContext, leg: &CreatureSpline) {
    let row = CreatureLegDue {
        guid: leg.guid,
        instance_id: leg.instance_id,
        due_micros: leg.start_micros,
    };
    let due = ctx.db.game_creature_leg_due();
    if due.guid().find(leg.guid).is_some() {
        due.guid().update(row);
    } else {
        due.insert(row);
    }
}

/// The due rows whose time has come, of every slice and Instance; the caller keeps its own.
pub(crate) fn due_at(ctx: &ReducerContext, now_micros: u64) -> Vec<CreatureLegDue> {
    ctx.db
        .game_creature_leg_due()
        .by_due()
        .filter(..=now_micros)
        .collect()
}

/// Moves the leg's next look to `due_micros`.
pub(crate) fn postpone(ctx: &ReducerContext, guid: u64, due_micros: u64) {
    let due = ctx.db.game_creature_leg_due();
    if let Some(mut row) = due.guid().find(guid) {
        if row.due_micros != due_micros {
            row.due_micros = due_micros;
            due.guid().update(row);
        }
    }
}

/// Makes the unit's leg due now, for a change the advance pass must act on at its next firing.
pub(crate) fn look_now(ctx: &ReducerContext, guid: u64) {
    let now_micros = crate::time::now_micros(ctx);
    let due = ctx.db.game_creature_leg_due();
    if let Some(mut row) = due.guid().find(guid) {
        if row.due_micros > now_micros {
            row.due_micros = now_micros;
            due.guid().update(row);
        }
    }
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_creature_leg_due().guid().delete(guid);
}

/// Makes every leg without a due row due now; the rows that exist at publish have none.
pub(crate) fn repair(ctx: &ReducerContext) -> u64 {
    let due = ctx.db.game_creature_leg_due();
    let missing: Vec<CreatureLegDue> = ctx
        .db
        .game_creature_spline()
        .iter()
        .filter(|leg| due.guid().find(leg.guid).is_none())
        .map(|leg| CreatureLegDue {
            guid: leg.guid,
            instance_id: leg.instance_id,
            due_micros: leg.start_micros,
        })
        .collect();
    let repaired = missing.len() as u64;
    for row in missing {
        due.insert(row);
    }
    repaired
}
