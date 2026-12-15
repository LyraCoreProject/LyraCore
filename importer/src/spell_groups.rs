use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;

use super::*;
use crate::load::{Row, TableLoad};

const FLASK_GROUP: u32 = 0x4000_0005;
const SAYGE_GROUP: u32 = 0x4000_0004;
const MAGIC_TAKEN_GROUP: u32 = 0x4000_0003;

/// The spell groups the selected spells' auras belong to, each load replacing only the groups it
/// names, so a seeded group it does not name survives. Without groups it writes no load.
pub(super) fn loads(
    source: &impl crate::dump::TableRows,
    spells: &[Spell],
    rows: &SpellRows,
) -> Result<Vec<TableLoad>> {
    let mut groups_written = Groups::default();
    // SpellMgr::GetSpellElixirSpecific treats both elixir bits together as a flask.
    let mut flasks = Vec::new();
    for row in source.rows("spell_elixir")?.iter() {
        if row.number::<u8>("mask")? & 3 == 3 {
            flasks.push((row.number::<u32>("entry")?, 0));
        }
    }
    if rows
        .effects
        .iter()
        .any(|effect| flasks.contains(&(effect.spell_id, 0)))
    {
        groups_written.add(FLASK_GROUP, 1, &flasks);
    }
    // SpellMgr::IsNoStackSpellDueToSpell groups the eight Dark Fortunes by
    // icon and visual from 1.8 onward. A partial import still needs every peer.
    let fortunes: Vec<_> = spells
        .iter()
        .filter(|s| s.family_name == 0 && s.icon_id == 1595 && s.visual_id == 7042)
        .map(|s| (s.id, 0))
        .collect();
    if !fortunes.is_empty()
        && rows
            .effects
            .iter()
            .any(|e| fortunes.contains(&(e.spell_id, 0)))
    {
        groups_written.add(SAYGE_GROUP, 1, &fortunes);
    }
    let selected: BTreeSet<_> = rows
        .effects
        .iter()
        .filter(|effect| {
            matches!(
                effect.kind,
                A_MOD_STAT
                    | A_MOD_DAMAGE_DONE_FLAT
                    | A_MOD_DAMAGE_TAKEN_FLAT
                    | A_MOD_SCHOOL_CRIT
                    | A_MOD_DAMAGE_DONE_PCT
                    | A_MOD_HEALING_TAKEN
            )
        })
        .map(|effect| effect.spell_id)
        .collect();
    // A stat scroll can bounce on a stronger member even when neither changes damage.
    let auras: BTreeSet<_> = rows
        .effects
        .iter()
        .filter(|effect| effect.kind & lyracore_shared::spell::taxonomy::KIND_AURA_BIT != 0)
        .map(|effect| effect.spell_id)
        .collect();
    if auras.is_empty() && selected.is_empty() {
        return Ok(groups_written.loads());
    }
    // SpellMgr::IsNoStackSpellDueToSpell compares family and all three effect
    // slots even when the icons differ (single and group buffs). Quest versions
    // can be absent from spell_group. Explicit SQL power chains take priority.
    let mut stat_buffs = BTreeMap::new();
    for spell in spells {
        if matches!(spell.family_name, 0 | 13)
            || spell.attributes & 0xc0 != 0
            || spell.effect != [6, 0, 0]
            || spell.effect_aura != [29, 0, 0]
            || spell_is_negative(spell)
        {
            continue;
        }
        let key = (
            spell.family_name,
            spell.effect_item_type,
            spell.effect_misc_value,
        );
        stat_buffs.entry(key).or_insert_with(Vec::new).push(spell);
    }
    for peers in stat_buffs.values() {
        if peers.iter().any(|s| selected.contains(&s.id))
            && peers.iter().any(|s| s.icon_id != peers[0].icon_id)
        {
            let group = 0x5000_0000 | peers.iter().map(|s| s.id).min().unwrap();
            let members: Vec<_> = peers.iter().map(|s| (s.id, 0)).collect();
            groups_written.add(group, 1, &members);
        }
    }
    let memberships = source.rows("spell_group")?;
    let mut groups = BTreeSet::new();
    for row in memberships.iter() {
        if auras.contains(&row.number::<u32>("spell_id")?)
            || selected.contains(&row.number::<u32>("spell_id")?)
        {
            groups.insert(row.number::<u32>("group_id")?);
        }
    }
    let rules = source.rows("spell_group_stack_rules")?;
    for group in groups {
        let mut members = Vec::new();
        for row in memberships.iter() {
            if row.number::<u32>("group_id")? == group {
                members.push((
                    row.number::<u32>("spell_id")?,
                    row.number::<u32>("group_spell_id")?.saturating_add(1),
                ));
            }
        }
        let mut rule = 0;
        for row in rules.iter() {
            if row.number::<u32>("group_id")? == group {
                rule = row.number::<u8>("stack_rule")?;
            }
        }
        if rule == 3 || members.iter().any(|(spell, _)| selected.contains(spell)) {
            // Group 1062 lists 9884 at both positions 5 and 6. Stacking groups
            // ignore rank, but the Module keys a membership by (group, spell).
            members.sort_unstable();
            if rule == 0 {
                members.dedup_by_key(|(spell, _)| *spell);
            } else {
                anyhow::ensure!(
                    !members.windows(2).any(|pair| pair[0].0 == pair[1].0),
                    "spell group {group} has conflicting ranks for one spell"
                );
            }
            groups_written.add(group, rule, &members);
        }
    }
    let magic_taken: Vec<_> = spells
        .iter()
        .filter(|spell| {
            spell.family_name == 3
                && spell.effect == [6, 6, 0]
                && spell.effect_aura == [14, 115, 0]
                && spell.effect_misc_value == [126, 126, 0]
                && spell.effect_item_type == [0, 0, 0]
        })
        .map(|spell| (spell.id, 0))
        .collect();
    if magic_taken
        .iter()
        .any(|(spell, _)| selected.contains(spell))
    {
        groups_written.add(MAGIC_TAKEN_GROUP, 1, &magic_taken);
    }
    Ok(groups_written.loads())
}

#[derive(Default)]
struct Groups {
    ids: Vec<u64>,
    members: Vec<Row>,
    rules: Vec<Row>,
}

impl Groups {
    fn add(&mut self, group: u32, rule: u8, members: &[(u32, u32)]) {
        self.ids.push(u64::from(group));
        for (spell, power_rank) in members {
            self.members.push(
                Row::new()
                    .with("id", (u64::from(group) << 32) | u64::from(*spell))
                    .with("group_id", group)
                    .with("spell_id", *spell)
                    .with("power_rank", *power_rank),
            );
        }
        self.rules.push(
            Row::new()
                .with("group_id", group)
                .with("rule", rule)
                .with("rank_is_comparable", false),
        );
    }

    fn loads(self) -> Vec<TableLoad> {
        if self.ids.is_empty() {
            return Vec::new();
        }
        let family = lyracore_package_delta::SPELL_FAMILY;
        vec![
            TableLoad::scoped(family, "game_spell_group", self.members, self.ids.clone()),
            TableLoad::scoped(family, "game_spell_group_rule", self.rules, self.ids),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn importing_one_flask_makes_every_flask_mutually_exclusive() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_elixir(entry INTEGER PRIMARY KEY, mask INTEGER, build_min INTEGER, build_max INTEGER);
             INSERT INTO spell_elixir VALUES (17624,3,0,5875),(17626,3,0,5875),(673,0,0,5875),(1,3,0,5000);");
        let rows = SpellRows {
            effects: vec![blank_effect(17624, 0)],
            ..Default::default()
        };
        let plan = loads(&source, &[], &rows).unwrap();
        let members = crate::load::loaded_text(&plan, "game_spell_group");
        assert_eq!(members.len(), 2);
        assert!(members.iter().any(|row| row.contains("spell_id=17626,")));
        assert_eq!(
            crate::load::loaded_text(&plan, "game_spell_group_rule"),
            ["group_id=1073741829,rule=1,rank_is_comparable=false"]
        );
    }

    #[test]
    fn one_sayge_stat_buff_imports_the_whole_exclusive_fortune_group() {
        let source = crate::world_source::fixture_sql("CREATE TABLE spell_elixir(entry INTEGER PRIMARY KEY, mask INTEGER, build_min INTEGER, build_max INTEGER)");
        let mut spells = [
            23735, 23736, 23737, 23738, 23766, 23767, 23768, 23769, 19307,
        ]
        .map(|id| Spell {
            id,
            icon_id: 1595,
            visual_id: 7042,
            ..Default::default()
        });
        spells[8].visual_id = 12; // Crystal of Zin-Malor shares the icon.
        let mut rows = SpellRows {
            effects: vec![blank_effect(23735, 0)],
            ..Default::default()
        };
        let plan = loads(&source, &spells, &rows).unwrap();
        assert_eq!(
            crate::load::loaded_text(&plan, "game_spell_group_rule"),
            ["group_id=1073741828,rule=1,rank_is_comparable=false"]
        );
        let members = crate::load::loaded_text(&plan, "game_spell_group");
        assert_eq!(members.len(), 8);
        for spell in &spells[..8] {
            assert!(members
                .iter()
                .any(|row| row.contains(&format!("spell_id={},", spell.id))));
        }
        rows.effects[0].spell_id = 19307;
        assert!(loads(&source, &spells, &rows).unwrap().is_empty());
    }

    #[test]
    fn quest_fortitude_excludes_prayer_even_without_a_sql_group() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_elixir(entry INTEGER PRIMARY KEY, mask INTEGER, build_min INTEGER, build_max INTEGER);
             CREATE TABLE spell_group (group_id INTEGER, group_spell_id INTEGER, spell_id INTEGER,
                 build_min INTEGER, build_max INTEGER, PRIMARY KEY (group_id, group_spell_id, spell_id));
             CREATE TABLE spell_group_stack_rules (group_id INTEGER, build INTEGER, stack_rule INTEGER, PRIMARY KEY (group_id, build));");
        let spells =
            [(23948, 685, 2), (21562, 1669, 2), (14752, 187, 4)].map(|(id, icon_id, stat)| Spell {
                id,
                icon_id,
                family_name: 6,
                effect: [6, 0, 0],
                effect_aura: [29, 0, 0],
                effect_misc_value: [stat, 0, 0],
                ..Default::default()
            });
        let rows = SpellRows {
            effects: vec![GameSpellEffect {
                kind: A_MOD_STAT,
                ..blank_effect(23948, 0)
            }],
            ..Default::default()
        };
        let plan = loads(&source, &spells, &rows).unwrap();
        let members = crate::load::loaded_text(&plan, "game_spell_group");
        assert_eq!(members.len(), 2);
        for id in [23948, 21562] {
            assert!(members
                .iter()
                .any(|row| row.contains(&format!("spell_id={id},"))));
        }
    }

    #[test]
    fn the_import_rewrites_only_the_source_groups_it_names() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_elixir(entry INTEGER PRIMARY KEY, mask INTEGER, build_min INTEGER, build_max INTEGER); CREATE TABLE spell_group (group_id INTEGER, group_spell_id INTEGER, spell_id INTEGER,
                 build_min INTEGER, build_max INTEGER,
                 PRIMARY KEY (group_id, group_spell_id, spell_id));
             INSERT INTO spell_group VALUES (1007, 0, 20911, 0, 5875), (1007, 1, 25899, 0, 5875);
             CREATE TABLE spell_group_stack_rules (group_id INTEGER, build INTEGER, stack_rule INTEGER,
                 PRIMARY KEY (group_id, build));
             INSERT INTO spell_group_stack_rules VALUES (1007, 0, 1);",
        );
        let rows = SpellRows {
            effects: [20911, 25899]
                .map(|spell| GameSpellEffect {
                    kind: A_MOD_DAMAGE_TAKEN_FLAT,
                    ..blank_effect(spell, 0)
                })
                .into(),
            ..Default::default()
        };
        let loads = loads(&source, &[], &rows).unwrap();
        assert_eq!(
            loads
                .iter()
                .map(|load| (load.table, load.scope.clone()))
                .collect::<Vec<_>>(),
            [
                ("game_spell_group", Some(vec![1007])),
                ("game_spell_group_rule", Some(vec![1007]))
            ]
        );
        assert_eq!(
            crate::load::loaded_text(&loads, "game_spell_group_rule"),
            ["group_id=1007,rule=1,rank_is_comparable=false"]
        );
    }

    #[test]
    fn repeated_positions_in_a_stacking_group_emit_one_membership() {
        let source = |rule: u8| {
            crate::world_source::fixture_sql(&format!(
            "CREATE TABLE spell_elixir(entry INTEGER PRIMARY KEY, mask INTEGER, build_min INTEGER, build_max INTEGER);
             CREATE TABLE spell_group(group_id INTEGER, group_spell_id INTEGER, spell_id INTEGER, build_min INTEGER, build_max INTEGER, PRIMARY KEY (group_id, group_spell_id, spell_id));
             INSERT INTO spell_group VALUES (1062,5,9884,0,5875), (1062,6,9884,0,5875);
             CREATE TABLE spell_group_stack_rules(group_id INTEGER, build INTEGER, stack_rule INTEGER, PRIMARY KEY (group_id, build));
             INSERT INTO spell_group_stack_rules VALUES (1062,0,{rule});",
        ))
        };
        let rows = SpellRows {
            effects: vec![GameSpellEffect {
                kind: A_MOD_STAT,
                ..blank_effect(9884, 0)
            }],
            ..Default::default()
        };
        let plan = loads(&source(0), &[], &rows).unwrap();
        assert_eq!(
            crate::load::loaded_text(&plan, "game_spell_group"),
            ["id=4561255278236,group_id=1062,spell_id=9884,power_rank=6"]
        );
        assert!(loads(&source(3), &[], &rows).is_err());
    }

    #[test]
    fn a_strength_scroll_loads_stronger_peers_without_importing_their_spells() {
        let source = crate::world_source::fixture_sql(
            "CREATE TABLE spell_elixir(entry INTEGER PRIMARY KEY, mask INTEGER, build_min INTEGER, build_max INTEGER);
             CREATE TABLE spell_group(group_id INTEGER, group_spell_id INTEGER, spell_id INTEGER, build_min INTEGER, build_max INTEGER, PRIMARY KEY (group_id, group_spell_id, spell_id));
             INSERT INTO spell_group VALUES (1017,0,8118,0,5875),(1017,1,8119,0,5875);
             CREATE TABLE spell_group_stack_rules(group_id INTEGER, build INTEGER, stack_rule INTEGER, PRIMARY KEY(group_id,build));
             INSERT INTO spell_group_stack_rules VALUES(1017,0,3);"
        );
        let rows = SpellRows {
            effects: vec![GameSpellEffect {
                kind: lyracore_shared::spell::taxonomy::A_MOD_STAT,
                ..blank_effect(8118, 0)
            }],
            ..Default::default()
        };
        let plan = loads(&source, &[], &rows).unwrap();
        let members = crate::load::loaded_text(&plan, "game_spell_group");
        assert_eq!(members.len(), 2);
        assert!(members
            .iter()
            .any(|row| row.contains("spell_id=8119,power_rank=2")));
    }
}
