use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::{is_package_trainer_id, Operation, TracedRow, TRAINER_FAMILY};

use crate::trainer::game_trainer_spell;
use crate::world_rows::defaulted;
use crate::{game_creature_template, game_spell};

use super::{insert_claimed, missing_reference, updated, ClaimOps};

// Profession offerings carry synthetic spell ids, so only class offerings join game_spell.
pub(super) const OPS: ClaimOps = ClaimOps {
    name: TRAINER_FAMILY,
    in_package_range,
    row_is_present,
    check_references: Some(check_references),
    clear_package_range,
    write_row,
    after_write: None,
};

fn check_references(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    for row in rows {
        let trainer_entry = final_u32(ctx, row, "trainer_entry")?;
        if trainer_entry == 0
            || ctx
                .db
                .game_creature_template()
                .entry()
                .find(trainer_entry)
                .is_none()
        {
            return Err(missing_reference(row, "trainer_entry", trainer_entry));
        }

        let learn_skill_line = final_u32(ctx, row, "learn_skill_line")?;
        if learn_skill_line == 0 {
            let spell_id = final_u32(ctx, row, "spell_id")?;
            if spell_id == 0 || ctx.db.game_spell().spell_id().find(spell_id).is_none() {
                return Err(missing_reference(row, "spell_id", spell_id));
            }
        }
    }
    Ok(())
}

fn final_u32(ctx: &ReducerContext, row: &TracedRow, field: &str) -> Result<u32, String> {
    super::final_u32(row, field, || {
        ctx.db
            .game_trainer_spell()
            .id()
            .find(row.row_id())
            .map(|trainer| match field {
                "trainer_entry" => trainer.trainer_entry,
                "spell_id" => trainer.spell_id,
                "learn_skill_line" => trainer.learn_skill_line,
                _ => 0,
            })
    })
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    ctx.db
        .game_trainer_spell()
        .id()
        .find(row.row_id())
        .is_some()
}

fn in_package_range(row: &TracedRow) -> bool {
    is_package_trainer_id(row.row_id())
}

fn clear_package_range(ctx: &ReducerContext) {
    let rows = ctx.db.game_trainer_spell();
    let stale: Vec<u64> = rows
        .iter()
        .filter(|row| is_package_trainer_id(row.id))
        .map(|row| row.id)
        .collect();
    for id in stale {
        rows.id().delete(id);
    }
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let trainers = ctx.db.game_trainer_spell();
    match row.operation() {
        Operation::Insert => {
            insert_claimed(&trainers, row, &defaulted(row.row_id()))?;
        }
        Operation::Update => {
            trainers
                .id()
                .update(updated(row, trainers.id().find(row.row_id()))?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{
        artifact, plan, trainer_spell_claim, PACKAGE_TRAINER_SPELL, REAL_TRAINER_SPELL,
    };
    use super::*;

    #[test]
    fn tuning_a_package_trainer_spell_no_enabled_package_inserts_is_refused() {
        let plan = plan(&[artifact(
            "example.tuner",
            &trainer_spell_claim(
                PACKAGE_TRAINER_SPELL,
                "update",
                r#"{"cost":{"type":"u32","value":100}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn tuning_a_real_trainer_spell_row_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &trainer_spell_claim(
                REAL_TRAINER_SPELL,
                "update",
                r#"{"cost":{"type":"u32","value":100}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(!in_package_range(&plan.rows[0]));
    }
}
