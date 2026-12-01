use crate::dbc;
use crate::load::{Row, TableLoad};
use anyhow::{bail, Context, Result};
use std::collections::HashSet;
use wow_dbc::vanilla_tables::{
    durability_costs::DurabilityCosts, durability_quality::DurabilityQuality,
};
use wow_dbc::DbcTable;
use wow_mpq::PatchChain;

pub(crate) fn catalogue(chain: &mut PatchChain) -> Result<[TableLoad; 2]> {
    Ok([
        costs(&dbc::read_table::<DurabilityCosts>(chain)?)?,
        qualities(&dbc::read_table::<DurabilityQuality>(chain)?)?,
    ])
}

// Each item level owns 32 ids; DurabilityCosts.dbc has 29 columns.
const COLUMNS_PER_LEVEL: u32 = 32;

fn costs(table: &DurabilityCosts) -> Result<TableLoad> {
    if table.rows().is_empty() {
        bail!("DurabilityCosts.dbc contains no rows");
    }
    let mut seen_levels = HashSet::new();
    let mut rows = Vec::new();
    for row in table.rows() {
        let item_level = row.id.id;
        if !seen_levels.insert(item_level) {
            bail!("DurabilityCosts.dbc contains duplicate item level {item_level}");
        }
        for (multiplier_id, cost) in row
            .weapon_subclass_cost
            .iter()
            .chain(&row.armour_subclass_cost)
            .enumerate()
        {
            let cost = u32::try_from(*cost).with_context(|| {
                format!("DurabilityCosts.dbc item level {item_level} has a negative cost")
            })?;
            let id = item_level * COLUMNS_PER_LEVEL + multiplier_id as u32;
            rows.push((
                id,
                Row::new()
                    .with("id", id)
                    .with("item_level", item_level)
                    .with("multiplier_id", multiplier_id)
                    .with("cost", cost),
            ));
        }
    }
    rows.sort_unstable_by_key(|(id, _)| *id);
    Ok(dbc::catalogue(
        "game_durability_cost",
        rows.into_iter().map(|(_, row)| row).collect(),
    ))
}

fn qualities(table: &DurabilityQuality) -> Result<TableLoad> {
    if table.rows().is_empty() {
        bail!("DurabilityQuality.dbc contains no rows");
    }
    let mut seen_ids = HashSet::new();
    let mut rows = Vec::new();
    for row in table.rows() {
        let id = row.id.id;
        if !seen_ids.insert(id) {
            bail!("DurabilityQuality.dbc contains duplicate id {id}");
        }
        if !row.data.is_finite() || row.data < 0.0 {
            bail!(
                "DurabilityQuality.dbc row {id} has an invalid modifier {}",
                row.data
            );
        }
        rows.push((id, Row::new().with("id", id).with("quality_mod", row.data)));
    }
    rows.sort_unstable_by_key(|(id, _)| *id);
    Ok(dbc::catalogue(
        "game_durability_quality",
        rows.into_iter().map(|(_, row)| row).collect(),
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{costs, qualities};
    use wow_dbc::vanilla_tables::durability_costs::{
        DurabilityCosts, DurabilityCostsKey, DurabilityCostsRow,
    };
    use wow_dbc::vanilla_tables::durability_quality::{
        DurabilityQuality, DurabilityQualityKey, DurabilityQualityRow,
    };

    fn cost_row(item_level: u32, weapon_axe: i32, armor_plate: i32) -> DurabilityCostsRow {
        let mut weapon_subclass_cost = [0; 21];
        weapon_subclass_cost[1] = weapon_axe;
        let mut armour_subclass_cost = [0; 8];
        armour_subclass_cost[4] = armor_plate;
        DurabilityCostsRow {
            id: DurabilityCostsKey::new(item_level),
            weapon_subclass_cost,
            armour_subclass_cost,
        }
    }

    fn quality_row(id: u32, data: f32) -> DurabilityQualityRow {
        DurabilityQualityRow {
            id: DurabilityQualityKey::new(id),
            data,
        }
    }

    #[test]
    fn cost_rows_number_weapon_subclasses_then_armor_subclasses_and_keep_zeros() {
        let load = costs(&DurabilityCosts {
            rows: vec![cost_row(2, 7, 11)],
        })
        .unwrap();
        let rows = load.text();
        assert_eq!((load.family, load.table), ("dbc", "game_durability_cost"));
        assert_eq!(rows.len(), 29);
        assert_eq!(rows[0], "id=64,item_level=2,multiplier_id=0,cost=0");
        assert_eq!(rows[1], "id=65,item_level=2,multiplier_id=1,cost=7");
        assert_eq!(rows[25], "id=89,item_level=2,multiplier_id=25,cost=11");
        assert_eq!(rows[28], "id=92,item_level=2,multiplier_id=28,cost=0");
    }

    #[test]
    fn cost_rows_come_out_in_item_level_order_and_reject_bad_tables() {
        let ascending = costs(&DurabilityCosts {
            rows: vec![cost_row(1, 1, 1), cost_row(9, 1, 1)],
        })
        .unwrap();
        let descending = costs(&DurabilityCosts {
            rows: vec![cost_row(9, 1, 1), cost_row(1, 1, 1)],
        })
        .unwrap();
        assert_eq!(ascending, descending);
        for (rows, reason) in [
            (vec![], "DurabilityCosts.dbc contains no rows"),
            (
                vec![cost_row(3, 1, 1), cost_row(3, 2, 2)],
                "DurabilityCosts.dbc contains duplicate item level 3",
            ),
            (
                vec![cost_row(4, -1, 1)],
                "DurabilityCosts.dbc item level 4 has a negative cost",
            ),
        ] {
            assert_eq!(
                costs(&DurabilityCosts { rows }).unwrap_err().to_string(),
                reason
            );
        }
    }

    #[test]
    fn quality_rows_write_float_literals_in_id_order_and_reject_bad_tables() {
        let load = qualities(&DurabilityQuality {
            rows: vec![quality_row(4, 1.0), quality_row(2, 0.5)],
        })
        .unwrap();
        assert_eq!(load.text(), ["id=2,quality_mod=0.5", "id=4,quality_mod=1"]);
        for (rows, reason) in [
            (vec![], "DurabilityQuality.dbc contains no rows"),
            (
                vec![quality_row(2, 1.0), quality_row(2, 2.0)],
                "DurabilityQuality.dbc contains duplicate id 2",
            ),
            (
                vec![quality_row(2, -1.0)],
                "DurabilityQuality.dbc row 2 has an invalid modifier -1",
            ),
        ] {
            assert_eq!(
                qualities(&DurabilityQuality { rows })
                    .unwrap_err()
                    .to_string(),
                reason
            );
        }
    }

    pub(crate) fn sample_loads() -> Vec<crate::load::TableLoad> {
        vec![
            costs(&DurabilityCosts {
                rows: vec![cost_row(2, 7, 11)],
            })
            .unwrap(),
            qualities(&DurabilityQuality {
                rows: vec![quality_row(2, 0.5)],
            })
            .unwrap(),
        ]
    }
}
