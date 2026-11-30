use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::{
    is_package_globals_id, Operation, Table as ClaimTable, TracedRow, GLOBALS_FAMILY,
};

use crate::world_rows::defaulted;
use crate::{
    game_areatrigger_teleport, game_class_level_stats, game_createinfo_action,
    game_createinfo_spell, game_graveyard, game_graveyard_zone, game_level_stats, game_spell,
    game_start_position,
};

use super::{insert_claimed, missing_reference, updated, ClaimOps};

pub(super) const OPS: ClaimOps = ClaimOps {
    name: GLOBALS_FAMILY,
    in_package_range,
    row_is_present,
    check_references: Some(check_references),
    clear_package_range,
    write_row,
    after_write: None,
};

fn check_references(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    for row in rows {
        match row.table() {
            ClaimTable::GraveyardZone => {
                let safe_loc_id = final_u32(ctx, row, "safe_loc_id")?;
                if safe_loc_id == 0 || ctx.db.game_graveyard().id().find(safe_loc_id).is_none() {
                    return Err(missing_reference(row, "safe_loc_id", safe_loc_id));
                }
            }
            ClaimTable::CreateinfoSpell => {
                let spell_id = final_u32(ctx, row, "spell_id")?;
                if spell_id == 0 || ctx.db.game_spell().spell_id().find(spell_id).is_none() {
                    return Err(missing_reference(row, "spell_id", spell_id));
                }
            }
            ClaimTable::ClassLevelStats
            | ClaimTable::LevelStats
            | ClaimTable::StartPosition
            | ClaimTable::AreatriggerTeleport
            | ClaimTable::CreateinfoAction => {}
            other => unreachable!("globals reference check received {other}"),
        }
    }
    Ok(())
}

fn final_u32(ctx: &ReducerContext, row: &TracedRow, field: &str) -> Result<u32, String> {
    super::final_u32(row, field, || {
        let id = row.row_id();
        match row.table() {
            ClaimTable::GraveyardZone => ctx
                .db
                .game_graveyard_zone()
                .row_id()
                .find(id)
                .map(|zone| zone.safe_loc_id),
            ClaimTable::CreateinfoSpell => ctx
                .db
                .game_createinfo_spell()
                .id()
                .find(id)
                .map(|grant| grant.spell_id),
            other => unreachable!("globals value lookup received {other}"),
        }
    })
}

const fn has_package_band(table: ClaimTable) -> bool {
    matches!(
        table,
        ClaimTable::GraveyardZone | ClaimTable::CreateinfoSpell | ClaimTable::CreateinfoAction
    )
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    let id = row.row_id();
    match row.table() {
        ClaimTable::ClassLevelStats => ctx
            .db
            .game_class_level_stats()
            .class_level()
            .find(id as u32)
            .is_some(),
        ClaimTable::LevelStats => ctx
            .db
            .game_level_stats()
            .race_class_level()
            .find(id as u32)
            .is_some(),
        ClaimTable::StartPosition => ctx
            .db
            .game_start_position()
            .race_class()
            .find(id as u16)
            .is_some(),
        ClaimTable::GraveyardZone => ctx.db.game_graveyard_zone().row_id().find(id).is_some(),
        ClaimTable::AreatriggerTeleport => ctx
            .db
            .game_areatrigger_teleport()
            .trigger_id()
            .find(id as u32)
            .is_some(),
        ClaimTable::CreateinfoSpell => ctx.db.game_createinfo_spell().id().find(id).is_some(),
        ClaimTable::CreateinfoAction => ctx.db.game_createinfo_action().row_id().find(id).is_some(),
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-globals row before the globals family's \
             dispatch runs, found {other}"
        ),
    }
}

fn in_package_range(row: &TracedRow) -> bool {
    has_package_band(row.table()) && is_package_globals_id(row.row_id())
}

fn clear_package_range(ctx: &ReducerContext) {
    let zones = ctx.db.game_graveyard_zone();
    let stale: Vec<u64> = zones
        .iter()
        .map(|row| row.row_id)
        .filter(|id| is_package_globals_id(*id))
        .collect();
    for row_id in stale {
        zones.row_id().delete(row_id);
    }

    let grants = ctx.db.game_createinfo_spell();
    let stale: Vec<u64> = grants
        .iter()
        .map(|row| row.id)
        .filter(|id| is_package_globals_id(*id))
        .collect();
    for id in stale {
        grants.id().delete(id);
    }

    let buttons = ctx.db.game_createinfo_action();
    let stale: Vec<u64> = buttons
        .iter()
        .map(|row| row.row_id)
        .filter(|id| is_package_globals_id(*id))
        .collect();
    for row_id in stale {
        buttons.row_id().delete(row_id);
    }
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    match row.operation() {
        Operation::Insert => insert_row(ctx, row),
        Operation::Update => update_row(ctx, row),
    }
}

fn insert_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let id = row.row_id();
    match row.table() {
        ClaimTable::GraveyardZone => {
            insert_claimed(&ctx.db.game_graveyard_zone(), row, &defaulted(id))?;
        }
        ClaimTable::CreateinfoSpell => {
            insert_claimed(&ctx.db.game_createinfo_spell(), row, &defaulted(id))?;
        }
        ClaimTable::CreateinfoAction => {
            insert_claimed(&ctx.db.game_createinfo_action(), row, &defaulted(id))?;
        }
        other => unreachable!(
            "`check_inventable` refuses every insert on `{other}` before a `Claim` can exist; see \
             `DeltaError::InsertNotSupported`"
        ),
    }
    Ok(())
}

fn update_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let id = row.row_id();
    match row.table() {
        ClaimTable::ClassLevelStats => {
            let curve = ctx.db.game_class_level_stats();
            let stored = curve.class_level().find(id as u32);
            curve.class_level().update(updated(row, stored)?);
        }
        ClaimTable::LevelStats => {
            let curve = ctx.db.game_level_stats();
            let stored = curve.race_class_level().find(id as u32);
            curve.race_class_level().update(updated(row, stored)?);
        }
        ClaimTable::StartPosition => {
            let positions = ctx.db.game_start_position();
            let stored = positions.race_class().find(id as u16);
            positions.race_class().update(updated(row, stored)?);
        }
        ClaimTable::GraveyardZone => {
            let zones = ctx.db.game_graveyard_zone();
            zones
                .row_id()
                .update(updated(row, zones.row_id().find(id))?);
        }
        ClaimTable::AreatriggerTeleport => {
            let portals = ctx.db.game_areatrigger_teleport();
            let stored = portals.trigger_id().find(id as u32);
            portals.trigger_id().update(updated(row, stored)?);
        }
        ClaimTable::CreateinfoSpell => {
            let grants = ctx.db.game_createinfo_spell();
            grants.id().update(updated(row, grants.id().find(id))?);
        }
        ClaimTable::CreateinfoAction => {
            let buttons = ctx.db.game_createinfo_action();
            buttons
                .row_id()
                .update(updated(row, buttons.row_id().find(id))?);
        }
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-globals row before the globals family's \
             dispatch runs, found {other}"
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{
        artifact, class_level_stats_claim, graveyard_zone_claim, plan, PACKAGE_GLOBALS,
        REAL_GRAVEYARD_ZONE,
    };
    use super::*;

    #[test]
    fn tuning_a_package_graveyard_zone_no_enabled_package_inserts_is_refused() {
        let plan = plan(&[artifact(
            "example.tuner",
            &graveyard_zone_claim(
                PACKAGE_GLOBALS,
                "update",
                r#"{"zone_id":{"type":"u32","value":40}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn tuning_a_real_graveyard_zone_row_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &graveyard_zone_claim(
                REAL_GRAVEYARD_ZONE,
                "update",
                r#"{"zone_id":{"type":"u32","value":40}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(!in_package_range(&plan.rows[0]));
    }

    #[test]
    fn a_stat_curve_row_is_never_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &class_level_stats_claim(
                1,
                10,
                "update",
                r#"{"base_health":{"type":"u32","value":120}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(!has_package_band(plan.rows[0].table()));
    }
}
