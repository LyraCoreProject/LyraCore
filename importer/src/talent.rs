use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use wow_dbc::vanilla_tables::talent::Talent as DbcTalent;
use wow_dbc::vanilla_tables::talent_tab::TalentTab as DbcTalentTab;
use wow_dbc::DbcTable;

use crate::dbc::{catalogue, open_chain, read_table};
use crate::load::{Row, TableLoad};
use crate::shard::Shard;

fn map_talent_tabs(tabs: &DbcTalentTab) -> TableLoad {
    let rows: Vec<Row> = tabs
        .rows()
        .iter()
        .map(|r| {
            Row::new()
                .with("tab_id", r.id.id)
                .with("name", r.name.en_gb.as_str())
                .with("class_mask", r.class_mask.id)
                .with("race_mask", r.race_mask.id)
                .with("order_index", r.order_index)
        })
        .collect();
    catalogue("game_talent_tab", rows)
}

fn map_talents(talents: &DbcTalent, order_map: &HashMap<u32, u8>) -> TableLoad {
    let rows: Vec<Row> = talents
        .rows()
        .iter()
        .map(|r| {
            let tree_id = order_map.get(&r.tab.id).copied().unwrap_or(0);
            let tier = r.tier.max(0) as u32;
            let column = r.column_index.max(0);
            // The DBC has nine rank slots, but vanilla talents and durable rows use at most five.
            let max_rank = (r.spell_rank.iter().filter(|&&s| s != 0).count() as u8).min(5);
            let required_talent_rank = r.prereq_ranks[0].max(0) as u8;
            Row::new()
                .with("talent_id", r.id.id)
                .with("name", format!("Talent {}", r.id.id))
                .with("tree_id", tree_id)
                .with("tier", tier)
                .with("column", column)
                .with("max_rank", max_rank)
                .with("spell_id", r.spell_rank[0])
                .with("required_talent_id", r.prereq_talents[0])
                .with("required_points_in_tree", tier * 5)
                .with("grant_spell_id", 0)
                .with("tab_id", r.tab.id)
                .with("rank_spell_2", r.spell_rank[1])
                .with("rank_spell_3", r.spell_rank[2])
                .with("rank_spell_4", r.spell_rank[3])
                .with("rank_spell_5", r.spell_rank[4])
                .with("required_talent_rank", required_talent_rank)
                .with("required_spell_id", r.required_spell.id)
        })
        .collect();
    catalogue("game_talent", rows)
}

#[derive(Default)]
struct Coverage {
    tabs: usize,
    talents: usize,
    classes: usize,
}

fn print_coverage(cov: &Coverage) {
    println!(
        "\ntalents: {} tabs, {} talents across {} classes",
        cov.tabs, cov.talents, cov.classes
    );
    if cov.tabs != 27 {
        println!(
            "  WARNING: expected 27 talent tabs (9 classes × 3 tabs), got {}",
            cov.tabs
        );
    }
    if cov.classes != 9 {
        println!("  WARNING: expected 9 classes, got {}", cov.classes);
    }
}

pub fn run_talents(data_dir: &str, apply: bool, shard: &Shard) -> Result<()> {
    let dir = Path::new(data_dir);
    let mut chain = open_chain(dir)?;
    eprintln!("talents: opened MPQ chain from {}", dir.display());

    let tabs: DbcTalentTab = read_table(&mut chain)?;
    let talents: DbcTalent = read_table(&mut chain)?;
    eprintln!(
        "talents: parsed TalentTab({}) + Talent({})",
        tabs.rows().len(),
        talents.rows().len()
    );

    let order_map: HashMap<u32, u8> = tabs
        .rows()
        .iter()
        .map(|r| (r.id.id, r.order_index as u8))
        .collect();
    let classes: HashSet<u32> = tabs.rows().iter().map(|r| r.class_mask.id).collect();

    let loads = [map_talent_tabs(&tabs), map_talents(&talents, &order_map)];
    let cov = Coverage {
        tabs: loads[0].rows.len(),
        talents: loads[1].rows.len(),
        classes: classes.len(),
    };

    if apply {
        let batches = shard.prepare_loads(&loads)?;
        shard.load(&batches)?;
        eprintln!(
            "talents: loaded {} tabs + {} talents into game_talent_tab/game_talent.",
            cov.tabs, cov.talents
        );
    } else {
        println!(
            "-- DRY RUN: {} talent tabs and {} talents (clear+reload game_talent_tab + game_talent), write NOTHING.",
            cov.tabs, cov.talents
        );
        eprintln!("talents: dry-run — re-run with --apply to load.");
    }

    print_coverage(&cov);
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use wow_dbc::vanilla_tables::chr_classes::ChrClassesKey;
    use wow_dbc::vanilla_tables::chr_races::ChrRacesKey;
    use wow_dbc::vanilla_tables::spell::SpellKey;
    use wow_dbc::vanilla_tables::spell_icon::SpellIconKey;
    use wow_dbc::vanilla_tables::talent::{TalentKey, TalentRow};
    use wow_dbc::vanilla_tables::talent_tab::{TalentTabKey, TalentTabRow};
    use wow_dbc::LocalizedString;

    fn tab_row(
        id: u32,
        name: &str,
        class_mask: u32,
        race_mask: u32,
        order_index: u32,
    ) -> TalentTabRow {
        TalentTabRow {
            id: TalentTabKey::new(id),
            name: LocalizedString {
                en_gb: name.to_string(),
                ..Default::default()
            },
            spell_icon: SpellIconKey::new(0),
            race_mask: ChrRacesKey::new(race_mask),
            class_mask: ChrClassesKey::new(class_mask),
            order_index,
            background_file: String::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn talent_row(
        id: u32,
        tab: u32,
        tier: i32,
        column_index: i32,
        spell_rank: [u32; 9],
        prereq_talents: [u32; 3],
        prereq_ranks: [i32; 3],
        required_spell: u32,
    ) -> TalentRow {
        TalentRow {
            id: TalentKey::new(id),
            tab: TalentTabKey::new(tab),
            tier,
            column_index,
            spell_rank,
            prereq_talents,
            prereq_ranks,
            flags: 0,
            required_spell: SpellKey::new(required_spell),
        }
    }

    #[test]
    fn talent_tabs_map_order_index_and_escape_names() {
        let tabs = DbcTalentTab {
            rows: vec![
                tab_row(161, "Arms", 1, 0, 0),
                tab_row(162, "Fury", 1, 0, 1),
                tab_row(163, "O'Ryan's Tab", 1, 0, 2),
            ],
        };
        let load = map_talent_tabs(&tabs);
        assert_eq!((load.family, load.table), ("dbc", "game_talent_tab"));
        assert_eq!(
            load.text(),
            [
                "tab_id=161,name='Arms',class_mask=1,race_mask=0,order_index=0",
                "tab_id=162,name='Fury',class_mask=1,race_mask=0,order_index=1",
                "tab_id=163,name='O''Ryan''s Tab',class_mask=1,race_mask=0,order_index=2",
            ]
        );
    }

    #[test]
    fn talents_map_two_rank_with_prereq_and_tab_order() {
        let order_map: HashMap<u32, u8> = [(161u32, 0u8)].into_iter().collect();
        let talents = DbcTalent {
            rows: vec![talent_row(
                100,
                161,
                1,
                0,
                [5001, 5002, 0, 0, 0, 0, 0, 0, 0],
                [99, 0, 0],
                [2, 0, 0],
                0,
            )],
        };
        let load = map_talents(&talents, &order_map);
        assert_eq!((load.family, load.table), ("dbc", "game_talent"));
        assert_eq!(
            load.text(),
            ["talent_id=100,name='Talent 100',tree_id=0,tier=1,column=0,max_rank=2,spell_id=5001,required_talent_id=99,required_points_in_tree=5,grant_spell_id=0,tab_id=161,rank_spell_2=5002,rank_spell_3=0,rank_spell_4=0,rank_spell_5=0,required_talent_rank=2,required_spell_id=0"]
        );
    }

    #[test]
    fn talents_map_missing_tab_falls_back_to_tree_zero() {
        let order_map: HashMap<u32, u8> = HashMap::new();
        let talents = DbcTalent {
            rows: vec![talent_row(
                1,
                999,
                0,
                0,
                [42, 0, 0, 0, 0, 0, 0, 0, 0],
                [0, 0, 0],
                [0, 0, 0],
                0,
            )],
        };
        assert_eq!(
            map_talents(&talents, &order_map).text(),
            ["talent_id=1,name='Talent 1',tree_id=0,tier=0,column=0,max_rank=1,spell_id=42,required_talent_id=0,required_points_in_tree=0,grant_spell_id=0,tab_id=999,rank_spell_2=0,rank_spell_3=0,rank_spell_4=0,rank_spell_5=0,required_talent_rank=0,required_spell_id=0"]
        );
    }

    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        let order_map = HashMap::from([(161u32, 0u8)]);
        vec![
            map_talent_tabs(&DbcTalentTab {
                rows: vec![tab_row(161, "Arms", 1, 0, 0)],
            }),
            map_talents(
                &DbcTalent {
                    rows: vec![talent_row(
                        100,
                        161,
                        1,
                        0,
                        [5001, 5002, 0, 0, 0, 0, 0, 0, 0],
                        [99, 0, 0],
                        [2, 0, 0],
                        0,
                    )],
                },
                &order_map,
            ),
        ]
    }
}
