use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::{is_package_item_id, Operation, PrimaryKey, TracedRow, ITEM_FAMILY};

use crate::game_item_template;
use crate::world_rows;

use super::{insert_claimed, updated, ClaimOps};

pub(super) const OPS: ClaimOps = ClaimOps {
    name: ITEM_FAMILY,
    in_package_range,
    row_is_present,
    check_references: None,
    clear_package_range,
    write_row,
    after_write: Some(check_wrappers),
};

// A gift may be inserted later in the same Package Delta.
fn check_wrappers(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    let items = ctx.db.game_item_template();
    for row in rows {
        let paper = items
            .entry()
            .find(entry_of(row))
            .ok_or("missing written item")?;
        crate::items::check_wrapper(&paper, |gift| items.entry().find(gift).is_some())?;
    }
    Ok(())
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    ctx.db
        .game_item_template()
        .entry()
        .find(entry_of(row))
        .is_some()
}

fn in_package_range(row: &TracedRow) -> bool {
    is_package_item_id(entry_of(row))
}

fn clear_package_range(ctx: &ReducerContext) {
    let items = ctx.db.game_item_template();
    let stale: Vec<u32> = items
        .iter()
        .filter(|item| is_package_item_id(item.entry))
        .map(|item| item.entry)
        .collect();
    for entry in stale {
        items.entry().delete(entry);
    }
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let items = ctx.db.game_item_template();
    let entry = entry_of(row);
    match row.operation() {
        Operation::Insert => {
            insert_claimed(&items, row, &world_rows::defaulted(entry))?;
        }
        Operation::Update => {
            items
                .entry()
                .update(updated(row, items.entry().find(entry))?);
        }
    }
    Ok(())
}

fn entry_of(row: &TracedRow) -> u32 {
    let PrimaryKey::Item { entry } = row.key() else {
        unreachable!("`check_claims_belong_to` refuses a non-item row before the items family's dispatch runs")
    };
    entry
}

#[cfg(test)]
mod tests {
    use super::super::claimed;
    use super::super::fixtures::{
        artifact, item_claim, plan, PACKAGE_ITEM, REAL_ITEM, WHOLE_ITEM_ROW,
    };
    use super::*;
    use crate::ItemTemplate;

    #[test]
    fn tuning_a_package_item_no_enabled_package_inserts_is_refused() {
        let plan = plan(&[artifact(
            "example.tuner",
            &item_claim(
                PACKAGE_ITEM,
                "update",
                r#"{"buy_price":{"type":"u32","value":100}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn tuning_a_base_item_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &item_claim(
                REAL_ITEM,
                "update",
                r#"{"buy_price":{"type":"u32","value":100}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(!in_package_range(&plan.rows[0]));
    }

    #[test]
    fn a_package_can_name_the_gift_its_paper_makes() {
        let fields = r#"{"item_flags":{"type":"u32","value":512},"wrapped_gift":{"type":"u32","value":5046}}"#;
        let plan = plan(&[artifact(
            "example.paper",
            &item_claim(REAL_ITEM, "update", fields),
        )])
        .unwrap();
        let paper: ItemTemplate =
            updated(&plan.rows[0], Some(ItemTemplate::blank(REAL_ITEM, "Paper"))).unwrap();
        assert_eq!(paper.wrapped_gift, 5046);
        assert!(crate::items::check_wrapper(&paper, |entry| entry == 5046).is_ok());
    }

    #[test]
    fn package_charges_and_use_requirements_reach_the_item_template() {
        use crate::items::spell_charges::{cast_item_use, CastItemUse};
        let fields = r#"{
            "spellid_1":{"type":"u32","value":133},
            "spellcharges_1":{"type":"i32","value":-2},
            "spellcharges_2":{"type":"i32","value":3},
            "spellcharges_3":{"type":"i32","value":4},
            "spellcharges_4":{"type":"i32","value":5},
            "spellcharges_5":{"type":"i32","value":6},
            "required_spell":{"type":"u32","value":116},
            "required_honor_rank":{"type":"u32","value":7}
        }"#;
        let plan = plan(&[artifact(
            "example.charges",
            &item_claim(REAL_ITEM, "update", fields),
        )])
        .unwrap();
        let item: ItemTemplate =
            updated(&plan.rows[0], Some(ItemTemplate::blank(REAL_ITEM, "Charm"))).unwrap();
        assert_eq!((item.required_spell, item.required_honor_rank), (116, 7));
        assert_eq!(
            [
                item.spellcharges_1,
                item.spellcharges_2,
                item.spellcharges_3,
                item.spellcharges_4,
                item.spellcharges_5
            ],
            [-2, 3, 4, 5, 6]
        );
        assert_eq!(cast_item_use(&item, 1), CastItemUse::UseUp);
    }

    #[test]
    fn an_inserted_item_carries_every_claimed_value_onto_the_row() {
        let plan = plan(&[artifact(
            "example.bolt",
            &item_claim(PACKAGE_ITEM, "insert", WHOLE_ITEM_ROW),
        )])
        .expect("plan builds");

        let item: ItemTemplate =
            claimed(&plan.rows[0], &world_rows::defaulted(PACKAGE_ITEM)).expect("row builds");

        assert_eq!(item.entry, PACKAGE_ITEM);
        assert_eq!(item.name, "Kindled Blade");
        assert_eq!(item.buy_price, 500);
        assert_eq!(item.allowed_class, 1503);
        assert!((item.damage_max - 9.0).abs() < f32::EPSILON);
    }
}
