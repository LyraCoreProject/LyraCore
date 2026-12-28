//! Package spells must be applied before their metadata references are checked.

use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::{
    is_package_spell_id, is_package_spellmeta_id, Operation, Table as ClaimTable, TracedRow,
    SPELLMETA_FAMILY,
};

use crate::world_rows::defaulted;
use crate::{
    game_spell, game_spell_chain, game_spell_learn, game_spell_proc_event, SpellProcEvent,
};

use super::{insert_claimed, updated, ClaimOps};

pub(super) const OPS: ClaimOps = ClaimOps {
    name: SPELLMETA_FAMILY,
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
            ClaimTable::SpellChain => {
                check_spell(ctx, row, "spell_id", row.row_id() as u32)?;
                for field in ["prev_spell", "req_spell"] {
                    let spell_id = final_u32(ctx, row, field)?;
                    if spell_id != 0 {
                        check_spell(ctx, row, field, spell_id)?;
                    }
                }
                check_spell(ctx, row, "first_spell", final_u32(ctx, row, "first_spell")?)?;
            }
            ClaimTable::SpellLearn => {
                for field in ["parent_spell", "learn_spell"] {
                    check_spell(ctx, row, field, final_u32(ctx, row, field)?)?;
                }
            }
            ClaimTable::SpellProcEvent => {
                check_spell(ctx, row, "spell_id", row.row_id() as u32)?;
            }
            other => unreachable!("spell metadata reference check received {other}"),
        }
    }
    Ok(())
}

fn check_spell(
    ctx: &ReducerContext,
    row: &TracedRow,
    field: &str,
    spell_id: u32,
) -> Result<(), String> {
    if spell_id == 0 || ctx.db.game_spell().spell_id().find(spell_id).is_none() {
        return Err(format!(
            "`{}` row {} references missing {field} {spell_id}",
            row.table(),
            row.key()
        ));
    }
    Ok(())
}

fn final_u32(ctx: &ReducerContext, row: &TracedRow, field: &str) -> Result<u32, String> {
    super::final_u32(row, field, || {
        let id = row.row_id();
        match row.table() {
            ClaimTable::SpellChain => {
                ctx.db
                    .game_spell_chain()
                    .spell_id()
                    .find(id as u32)
                    .map(|chain| match field {
                        "prev_spell" => chain.prev_spell,
                        "first_spell" => chain.first_spell,
                        "req_spell" => chain.req_spell,
                        _ => 0,
                    })
            }
            ClaimTable::SpellLearn => {
                ctx.db
                    .game_spell_learn()
                    .id()
                    .find(id)
                    .map(|learn| match field {
                        "parent_spell" => learn.parent_spell,
                        "learn_spell" => learn.learn_spell,
                        _ => 0,
                    })
            }
            other => unreachable!("spell metadata value lookup received {other}"),
        }
    })
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    let id = row.row_id();
    match row.table() {
        ClaimTable::SpellChain => ctx
            .db
            .game_spell_chain()
            .spell_id()
            .find(id as u32)
            .is_some(),
        ClaimTable::SpellLearn => ctx.db.game_spell_learn().id().find(id).is_some(),
        ClaimTable::SpellProcEvent => ctx
            .db
            .game_spell_proc_event()
            .spell_id()
            .find(id as u32)
            .is_some(),
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-spellmeta row before the spellmeta family's \
             dispatch runs, found {other}"
        ),
    }
}

fn in_package_range(row: &TracedRow) -> bool {
    is_package_row(row.table(), row.row_id())
}

fn is_package_row(table: ClaimTable, id: u64) -> bool {
    match table {
        ClaimTable::SpellLearn => is_package_spellmeta_id(id),
        _ => u32::try_from(id).is_ok_and(is_package_spell_id),
    }
}

fn clear_package_range(ctx: &ReducerContext) {
    let chains = ctx.db.game_spell_chain();
    let stale: Vec<u32> = chains
        .iter()
        .map(|row| row.spell_id)
        .filter(|spell_id| is_package_spell_id(*spell_id))
        .collect();
    for spell_id in stale {
        chains.spell_id().delete(spell_id);
    }

    let dependents = ctx.db.game_spell_learn();
    let stale: Vec<u64> = dependents
        .iter()
        .map(|row| row.id)
        .filter(|id| is_package_spellmeta_id(*id))
        .collect();
    for id in stale {
        dependents.id().delete(id);
    }

    let overlays = ctx.db.game_spell_proc_event();
    let stale: Vec<u32> = overlays
        .iter()
        .map(|row| row.spell_id)
        .filter(|spell_id| is_package_spell_id(*spell_id))
        .collect();
    for spell_id in stale {
        overlays.spell_id().delete(spell_id);
    }
}

// The masks of an imported row are per effect. A claimed `family_flags` is for every effect.
fn updated_proc_event(
    row: &TracedRow,
    stored: Option<SpellProcEvent>,
) -> Result<SpellProcEvent, String> {
    let mut event = updated(row, stored)?;
    if row.fields().contains_key("family_flags") {
        event.effect_masks = false;
    }
    Ok(event)
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let id = row.row_id();
    match (row.table(), row.operation()) {
        (ClaimTable::SpellChain, Operation::Insert) => {
            insert_claimed(&ctx.db.game_spell_chain(), row, &defaulted(id as u32))?;
        }
        (ClaimTable::SpellChain, Operation::Update) => {
            let chains = ctx.db.game_spell_chain();
            let stored = chains.spell_id().find(id as u32);
            chains.spell_id().update(updated(row, stored)?);
        }
        (ClaimTable::SpellLearn, Operation::Insert) => {
            insert_claimed(&ctx.db.game_spell_learn(), row, &defaulted(id))?;
        }
        (ClaimTable::SpellLearn, Operation::Update) => {
            let dependents = ctx.db.game_spell_learn();
            dependents
                .id()
                .update(updated(row, dependents.id().find(id))?);
        }
        (ClaimTable::SpellProcEvent, Operation::Insert) => {
            insert_claimed(&ctx.db.game_spell_proc_event(), row, &defaulted(id as u32))?;
        }
        (ClaimTable::SpellProcEvent, Operation::Update) => {
            let overlays = ctx.db.game_spell_proc_event();
            let stored = overlays.spell_id().find(id as u32);
            overlays.spell_id().update(updated_proc_event(row, stored)?);
        }
        (other, _) => unreachable!(
            "`check_claims_belong_to` refuses a non-spellmeta row before the spellmeta family's \
             dispatch runs, found {other}"
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{
        artifact, plan, spell_chain_claim, spell_learn_claim, PACKAGE_SPELL, PACKAGE_SPELL_LEARN,
        REAL_SPELL, REAL_SPELL_LEARN,
    };
    use super::*;

    const A_RANK: &str = r#"{"rank":{"type":"u8","value":3}}"#;
    const A_LEARN: &str = r#"{"learn_spell":{"type":"u32","value":168}}"#;

    #[test]
    fn tuning_a_package_spells_rank_link_no_enabled_package_inserts_is_refused() {
        let plan = plan(&[artifact(
            "example.tuner",
            &spell_chain_claim(PACKAGE_SPELL, "update", A_RANK),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn tuning_a_real_spells_rank_link_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &spell_chain_claim(REAL_SPELL, "update", A_RANK),
        )])
        .expect("plan builds");

        assert!(!in_package_range(&plan.rows[0]));
    }

    #[test]
    fn the_dependent_table_reconciles_against_its_own_band_not_the_spell_band() {
        assert!(is_package_row(ClaimTable::SpellLearn, PACKAGE_SPELL_LEARN));
        assert!(!is_package_row(
            ClaimTable::SpellLearn,
            u64::from(PACKAGE_SPELL)
        ));
        assert!(is_package_row(
            ClaimTable::SpellChain,
            u64::from(PACKAGE_SPELL)
        ));
    }

    #[test]
    fn tuning_a_real_dependent_row_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &spell_learn_claim(REAL_SPELL_LEARN, "update", A_LEARN),
        )])
        .expect("plan builds");

        assert!(!in_package_range(&plan.rows[0]));
    }

    #[test]
    fn a_claim_on_the_proc_family_flags_replaces_the_mask_of_every_effect() {
        let update = |fields: &str| {
            let claim = format!(
                r#"{{"table":"game_spell_proc_event","key":{{"spell_id":{REAL_SPELL}}},"operation":"update","fields":{fields}}}"#
            );
            let plan = plan(&[artifact("example.tuner", &claim)]).expect("plan builds");
            let imported = SpellProcEvent {
                family_flags: 5,
                effect_masks: true,
                mask_0: 5,
                mask_1: 99,
                ..defaulted(REAL_SPELL)
            };
            let event = updated_proc_event(&plan.rows[0], Some(imported)).expect("row builds");
            (event.family_flags, event.icd_ms, event.effect_masks)
        };

        assert_eq!(
            update(r#"{"family_flags":{"type":"u64","value":"64"}}"#),
            (64, 0, false)
        );
        assert_eq!(
            update(r#"{"icd_ms":{"type":"u32","value":3000}}"#),
            (5, 3000, true)
        );
    }
}
