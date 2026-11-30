use spacetimedb::{ReducerContext, Table};

use lyracore_package_delta::{
    is_package_loot_id, Operation, PrimaryKey, Table as ClaimTable, TracedRow, LOOT_FAMILY,
};

use crate::world_rows::defaulted;
use crate::{game_creature_template, game_gameobject_template, game_item_template};
use crate::{game_fishing_loot, game_gameobject_loot, game_pickpocket_loot, game_skinning_loot};

use super::{insert_claimed, missing_reference, updated, ClaimOps};

pub(super) const OPS: ClaimOps = ClaimOps {
    name: LOOT_FAMILY,
    in_package_range,
    row_is_present,
    check_references: Some(check_references),
    clear_package_range,
    write_row,
    after_write: None,
};

fn check_references(ctx: &ReducerContext, rows: &[TracedRow]) -> Result<(), String> {
    for row in rows {
        let item_entry = final_u32(ctx, row, "item_entry")?;
        if item_entry == 0
            || ctx
                .db
                .game_item_template()
                .entry()
                .find(item_entry)
                .is_none()
        {
            return Err(missing_reference(row, "item_entry", item_entry));
        }
        check_stack_range(ctx, row)?;

        match row.table() {
            ClaimTable::PickpocketLoot => {
                let creature_entry = final_u32(ctx, row, "creature_entry")?;
                if creature_entry == 0
                    || ctx
                        .db
                        .game_creature_template()
                        .entry()
                        .find(creature_entry)
                        .is_none()
                {
                    return Err(missing_reference(row, "creature_entry", creature_entry));
                }
            }
            ClaimTable::GameobjectLoot => {
                let loot_id = final_u32(ctx, row, "loot_id")?;
                let owned = loot_id != 0
                    && ctx
                        .db
                        .game_gameobject_template()
                        .iter()
                        .any(|template| template.type_id == 3 && template.data1 == loot_id);
                if !owned {
                    return Err(missing_reference(row, "loot_id", loot_id));
                }
            }
            ClaimTable::SkinningLoot => {
                let skin_loot_id = final_u32(ctx, row, "skin_loot_id")?;
                let owned = skin_loot_id != 0
                    && ctx
                        .db
                        .game_creature_template()
                        .iter()
                        .any(|template| template.skin_loot_id == skin_loot_id);
                if !owned {
                    return Err(missing_reference(row, "skin_loot_id", skin_loot_id));
                }
            }
            ClaimTable::FishingLoot => {
                let zone_id = final_u32(ctx, row, "zone_id")?;
                if zone_id == 0 {
                    return Err(missing_reference(row, "zone_id", zone_id));
                }
            }
            other => unreachable!("loot reference check received {other}"),
        }
    }
    Ok(())
}

// vmangos LootStoreItem::IsValid skips a row whose maxcount is below its mincountOrRef.
fn check_stack_range(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let min_count =
        if row.operation() == Operation::Insert && !row.fields().contains_key("min_count") {
            0
        } else {
            final_u32(ctx, row, "min_count")?
        };
    let count = final_u32(ctx, row, "count")?;
    if min_count > count {
        return Err(format!(
            "`{}` row {} needs min_count {min_count} <= count {count}",
            row.table(),
            row.key()
        ));
    }
    Ok(())
}

fn final_u32(ctx: &ReducerContext, row: &TracedRow, field: &str) -> Result<u32, String> {
    super::final_u32(row, field, || match row.table() {
        ClaimTable::PickpocketLoot => {
            ctx.db
                .game_pickpocket_loot()
                .id()
                .find(row.row_id())
                .map(|loot| match field {
                    "creature_entry" => loot.creature_entry,
                    "item_entry" => loot.item_entry,
                    "min_count" => loot.min_count,
                    "count" => loot.count,
                    _ => 0,
                })
        }
        ClaimTable::GameobjectLoot => {
            ctx.db
                .game_gameobject_loot()
                .id()
                .find(row.row_id())
                .map(|loot| match field {
                    "loot_id" => loot.loot_id,
                    "item_entry" => loot.item_entry,
                    "min_count" => loot.min_count,
                    "count" => loot.count,
                    _ => 0,
                })
        }
        ClaimTable::SkinningLoot => {
            ctx.db
                .game_skinning_loot()
                .id()
                .find(row.row_id())
                .map(|loot| match field {
                    "skin_loot_id" => loot.skin_loot_id,
                    "item_entry" => loot.item_entry,
                    "min_count" => loot.min_count,
                    "count" => loot.count,
                    _ => 0,
                })
        }
        ClaimTable::FishingLoot => ctx
            .db
            .game_fishing_loot()
            .id()
            .find(row.row_id())
            .map(|loot| match field {
                "zone_id" => loot.zone_id,
                "item_entry" => loot.item_entry,
                "min_count" => loot.min_count,
                "count" => loot.count,
                _ => 0,
            }),
        other => unreachable!("loot value lookup received {other}"),
    })
}

fn row_is_present(ctx: &ReducerContext, row: &TracedRow) -> bool {
    match row.table() {
        ClaimTable::PickpocketLoot => ctx
            .db
            .game_pickpocket_loot()
            .id()
            .find(row.row_id())
            .is_some(),
        ClaimTable::GameobjectLoot => ctx
            .db
            .game_gameobject_loot()
            .id()
            .find(row.row_id())
            .is_some(),
        ClaimTable::SkinningLoot => ctx
            .db
            .game_skinning_loot()
            .id()
            .find(row.row_id())
            .is_some(),
        ClaimTable::FishingLoot => ctx.db.game_fishing_loot().id().find(row.row_id()).is_some(),
        other => unreachable!(
            "`check_claims_belong_to` refuses a non-loot row before the loot family's dispatch \
             runs, found {other}"
        ),
    }
}

fn in_package_range(row: &TracedRow) -> bool {
    is_package_loot_id(row.row_id())
}

fn clear_package_range(ctx: &ReducerContext) {
    let pickpocket = ctx.db.game_pickpocket_loot();
    let stale_pickpocket: Vec<u64> = pickpocket
        .iter()
        .filter(|r| is_package_loot_id(r.id))
        .map(|r| r.id)
        .collect();
    for id in stale_pickpocket {
        pickpocket.id().delete(id);
    }

    let gameobject = ctx.db.game_gameobject_loot();
    let stale_gameobject: Vec<u64> = gameobject
        .iter()
        .filter(|r| is_package_loot_id(r.id))
        .map(|r| r.id)
        .collect();
    for id in stale_gameobject {
        gameobject.id().delete(id);
    }

    let skinning = ctx.db.game_skinning_loot();
    let stale_skinning: Vec<u64> = skinning
        .iter()
        .filter(|r| is_package_loot_id(r.id))
        .map(|r| r.id)
        .collect();
    for id in stale_skinning {
        skinning.id().delete(id);
    }

    let fishing = ctx.db.game_fishing_loot();
    let stale_fishing: Vec<u64> = fishing
        .iter()
        .filter(|r| is_package_loot_id(r.id))
        .map(|r| r.id)
        .collect();
    for id in stale_fishing {
        fishing.id().delete(id);
    }
}

fn write_row(ctx: &ReducerContext, row: &TracedRow) -> Result<(), String> {
    let id = id_of(row);
    match (row.table(), row.operation()) {
        (ClaimTable::PickpocketLoot, Operation::Insert) => {
            insert_claimed(&ctx.db.game_pickpocket_loot(), row, &defaulted(id))?;
        }
        (ClaimTable::PickpocketLoot, Operation::Update) => {
            let rows = ctx.db.game_pickpocket_loot();
            rows.id().update(updated(row, rows.id().find(id))?);
        }
        (ClaimTable::GameobjectLoot, Operation::Insert) => {
            insert_claimed(&ctx.db.game_gameobject_loot(), row, &defaulted(id))?;
        }
        (ClaimTable::GameobjectLoot, Operation::Update) => {
            let rows = ctx.db.game_gameobject_loot();
            rows.id().update(updated(row, rows.id().find(id))?);
        }
        (ClaimTable::SkinningLoot, Operation::Insert) => {
            insert_claimed(&ctx.db.game_skinning_loot(), row, &defaulted(id))?;
        }
        (ClaimTable::SkinningLoot, Operation::Update) => {
            let rows = ctx.db.game_skinning_loot();
            rows.id().update(updated(row, rows.id().find(id))?);
        }
        (ClaimTable::FishingLoot, Operation::Insert) => {
            insert_claimed(&ctx.db.game_fishing_loot(), row, &defaulted(id))?;
        }
        (ClaimTable::FishingLoot, Operation::Update) => {
            let rows = ctx.db.game_fishing_loot();
            rows.id().update(updated(row, rows.id().find(id))?);
        }
        (other, _) => unreachable!(
            "`check_claims_belong_to` refuses a non-loot row before the loot family's dispatch \
             runs, found {other}"
        ),
    }
    Ok(())
}

fn id_of(row: &TracedRow) -> u64 {
    match row.key() {
        PrimaryKey::PickpocketLoot { id }
        | PrimaryKey::GameobjectLoot { id }
        | PrimaryKey::SkinningLoot { id }
        | PrimaryKey::FishingLoot { id } => id,
        _ => unreachable!(
            "`check_claims_belong_to` refuses a non-loot row before the loot family's dispatch runs"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{
        artifact, pickpocket_loot_claim, plan, PACKAGE_LOOT, REAL_PICKPOCKET_LOOT,
    };
    use super::*;

    #[test]
    fn tuning_a_package_loot_row_no_enabled_package_inserts_is_refused() {
        let plan = plan(&[artifact(
            "example.tuner",
            &pickpocket_loot_claim(
                PACKAGE_LOOT,
                "update",
                r#"{"chance_bp":{"type":"u32","value":2500}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(in_package_range(&plan.rows[0]));
    }

    #[test]
    fn tuning_a_real_loot_row_is_not_an_uninvented_package_row() {
        let plan = plan(&[artifact(
            "example.tuner",
            &pickpocket_loot_claim(
                REAL_PICKPOCKET_LOOT,
                "update",
                r#"{"chance_bp":{"type":"u32","value":2500}}"#,
            ),
        )])
        .expect("plan builds");

        assert!(!in_package_range(&plan.rows[0]));
    }
}
