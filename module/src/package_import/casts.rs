use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::ids::PackageRange;
use lyracore_package_delta::{
    is_fixture_reserved_creature_id, is_package_cast_id, DeltaError, Operation, PrimaryKey,
    Table as ClaimTable, TracedRow, CAST_FAMILY,
};

use crate::world_rows::defaulted;
use crate::{game_creature_cast, game_creature_spell};
use crate::{game_creature_template, game_spell};

use super::{insert_claimed, missing_reference, updated, ClaimOps};

pub(super) const OPS: ClaimOps = ClaimOps {
    name: CAST_FAMILY,
    in_package_range,
    row_is_present,
    check_references: Some(check_references),
    clear_package_range,
    write_row,
    after_write: None,
};

fn check_references(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    for row in rows {
        if row.table() == ClaimTable::CreatureSpell {
            check_creature_spell_target(ctx, row)?;
        }

        let spell_id = final_u32(ctx, row, "spell_id")?;
        if spell_id == 0 || ctx.db.game_spell().spell_id().find(spell_id).is_none() {
            return Err(missing_reference(row, "spell_id", spell_id));
        }
    }
    Ok(())
}

fn check_creature_spell_target(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let current = ctx
        .db
        .game_creature_spell()
        .id()
        .find(row.row_id())
        .map(|spell| spell.creature_entry);
    let final_entry = final_u32(ctx, row, "creature_entry")?;

    for entry in current.into_iter().chain([final_entry]) {
        if is_fixture_reserved_creature_id(entry) {
            return Err(fixture_creature_reference(row, entry));
        }
    }

    if final_entry == 0
        || ctx
            .db
            .game_creature_template()
            .entry()
            .find(final_entry)
            .is_none()
    {
        return Err(missing_reference(row, "creature_entry", final_entry));
    }
    Ok(())
}

fn final_u32(ctx: &ReducerContext, row: &TracedRow, field: &str) -> Result<u32, String> {
    super::final_u32(row, field, || match row.table() {
        ClaimTable::CreatureCast => ctx
            .db
            .game_creature_cast()
            .creature_entry()
            .find(creature_entry_of(row))
            .map(|cast| match field {
                "spell_id" => cast.spell_id,
                _ => 0,
            }),
        ClaimTable::CreatureSpell => {
            ctx.db
                .game_creature_spell()
                .id()
                .find(row.row_id())
                .map(|spell| match field {
                    "creature_entry" => spell.creature_entry,
                    "spell_id" => spell.spell_id,
                    _ => 0,
                })
        }
        other => unreachable!("cast value lookup received {other}"),
    })
}

fn fixture_creature_reference(row: &TracedRow, entry: u32) -> String {
    format!(
        "`{}` row {} references {}",
        row.table(),
        row.key(),
        DeltaError::IdFixtureReserved {
            range: PackageRange::Creature,
            id: u64::from(entry),
        }
    )
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    match row.table() {
        ClaimTable::CreatureCast => ctx
            .db
            .game_creature_cast()
            .creature_entry()
            .find(creature_entry_of(row))
            .is_some(),
        ClaimTable::CreatureSpell => ctx
            .db
            .game_creature_spell()
            .id()
            .find(row.row_id())
            .is_some(),
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-cast row before the casts family's dispatch \
             runs, found {other}"
        ),
    }
}

fn in_package_range(row: &TracedRow) -> bool {
    row.table() == ClaimTable::CreatureSpell && is_package_cast_id(row.row_id())
}

fn clear_package_range(ctx: &ReducerContext) {
    let spells = ctx.db.game_creature_spell();
    let stale: Vec<u64> = spells
        .iter()
        .filter(|s| is_package_cast_id(s.id))
        .map(|s| s.id)
        .collect();
    for id in stale {
        spells.id().delete(id);
    }
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    match (row.table(), row.operation()) {
        (ClaimTable::CreatureCast, Operation::Update) => {
            let casts = ctx.db.game_creature_cast();
            let stored = casts.creature_entry().find(creature_entry_of(row));
            casts.creature_entry().update(updated(row, stored)?);
        }
        (ClaimTable::CreatureCast, Operation::Insert) => unreachable!(
            "`check_inventable` refuses every insert on `game_creature_cast` before a `Claim` \
             can exist; see `DeltaError::InsertNotSupported`"
        ),
        (ClaimTable::CreatureSpell, Operation::Insert) => {
            insert_claimed(&ctx.db.game_creature_spell(), row, &defaulted(id_of(row)))?;
        }
        (ClaimTable::CreatureSpell, Operation::Update) => {
            let spells = ctx.db.game_creature_spell();
            spells
                .id()
                .update(updated(row, spells.id().find(id_of(row)))?);
        }
        (other, _) => unreachable!(
            "`check_claims_belong_to` refuses a non-cast row before the casts family's dispatch \
             runs, found {other}"
        ),
    }
    Ok(())
}

fn creature_entry_of(row: &TracedRow) -> u32 {
    let PrimaryKey::CreatureCast { creature_entry } = row.key() else {
        unreachable!(
            "`check_claims_belong_to` refuses a non-cast row before the casts family's dispatch runs"
        )
    };
    creature_entry
}

fn id_of(row: &TracedRow) -> u64 {
    match row.key() {
        PrimaryKey::CreatureSpell { id } => id,
        _ => unreachable!(
            "`check_claims_belong_to` refuses a non-cast row before the casts family's dispatch runs"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{
        artifact, creature_spell_claim, plan, PACKAGE_CREATURE_SPELL, REAL_CREATURE_SPELL,
    };
    use super::*;

    #[test]
    fn tuning_a_package_creature_spell_no_enabled_package_inserts_is_refused() {
        let plan = plan(&[artifact(
            "example.tuner",
            &creature_spell_claim(
                PACKAGE_CREATURE_SPELL,
                "update",
                r#"{"priority":{"type":"u8","value":5}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn tuning_a_real_creature_spell_row_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &creature_spell_claim(
                REAL_CREATURE_SPELL,
                "update",
                r#"{"priority":{"type":"u8","value":5}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(!in_package_range(&plan.rows[0]));
    }
}
