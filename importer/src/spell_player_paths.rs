use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::{
    derive_spell_rows, is_aura_effect, open_spell_tables, A_INERT, E_LEARN_SPELL, E_SCRIPTED,
};
use crate::dbc::{open_chain, read_table};
use crate::world_source::WorldSource;
use rusqlite::{Connection, OpenFlags};
use wow_dbc::vanilla_tables::{
    item_set::ItemSet, spell_item_enchantment::SpellItemEnchantment, talent::Talent,
};
use wow_dbc::DbcTable;

fn player_roots(db: &Connection, data: &Path) -> BTreeSet<u32> {
    let mut ids = BTreeSet::new();
    for sql in [
        "SELECT spell FROM playercreateinfo_spell WHERE 5875 BETWEEN build_min AND build_max",
        "SELECT spell FROM npc_trainer WHERE 5875 BETWEEN build_min AND build_max",
        "SELECT spell FROM npc_trainer_template WHERE 5875 BETWEEN build_min AND build_max",
        "SELECT entry, SpellID FROM spell_learn_spell WHERE 5875 BETWEEN build_min AND build_max",
        "SELECT spell_id FROM skill_line_ability WHERE build = 5875",
        "SELECT spell1,spell2,spell3,spell4 FROM petcreateinfo_spell WHERE 10 BETWEEN patch_min AND patch_max",
        "SELECT spell,aura FROM spell_pet_auras",
        "SELECT spell_id1,spell_id2,spell_id3,spell_id4 FROM pet_spell_data WHERE build <= 5875",
        "SELECT spellid_1,spellid_2,spellid_3,spellid_4,spellid_5 FROM item_template AS i WHERE patch=(SELECT max(patch) FROM item_template WHERE entry=i.entry AND patch<=10)",
        "SELECT RewSpell,RewSpellCast,SrcSpell FROM quest_template AS q WHERE patch=(SELECT max(patch) FROM quest_template WHERE entry=q.entry AND patch<=10)",
        "SELECT totem_spell_id FROM creature_template AS c WHERE patch=(SELECT max(patch) FROM creature_template WHERE entry=c.entry AND patch<=10)",
    ] {
        let mut query = db.prepare(sql).unwrap();
        let columns = query.column_count();
        let mut rows = query.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for col in 0..columns {
                if let Some(id) = row.get::<_,Option<i64>>(col).unwrap().and_then(|id|u32::try_from(id).ok()) {
                    ids.insert(id);
                }
            }
        }
    }
    let mut chain = open_chain(data).unwrap();
    for talent in read_table::<Talent>(&mut chain).unwrap().rows() {
        ids.extend(talent.spell_rank);
    }
    for set in read_table::<ItemSet>(&mut chain).unwrap().rows() {
        ids.extend(set.set_spell);
    }
    for enchant in read_table::<SpellItemEnchantment>(&mut chain)
        .unwrap()
        .rows()
    {
        for (kind, id) in enchant.enchantment_type.into_iter().zip(enchant.effect_arg) {
            if matches!(kind, 1 | 3) && id > 0 {
                ids.insert(id as u32);
            }
        }
    }
    ids.remove(&0);
    ids
}

fn world_roots(db: &Connection, _: &Path) -> BTreeSet<u32> {
    use lyracore_shared::eventai::ScriptTable;
    use rusqlite::types::ValueRef;

    // Include dormant lists and scripts. This checks potential casts independently
    // of whether a particular map, spawn or event is currently active.
    let mut ids = BTreeSet::new();
    let queries = [
        "SELECT spellId_1,spellId_2,spellId_3,spellId_4,spellId_5,spellId_6,spellId_7,spellId_8 FROM creature_spells",
        "SELECT spawn_spell_id,totem_spell_id,auras FROM creature_template AS c WHERE patch=(SELECT max(patch) FROM creature_template WHERE entry=c.entry AND patch<=10)",
        "SELECT auras FROM creature_addon AS a WHERE patch=(SELECT max(patch) FROM creature_addon WHERE guid=a.guid AND patch<=10)",
        "SELECT CASE type WHEN 6 THEN data3 WHEN 10 THEN data10 WHEN 18 THEN data1 WHEN 22 THEN data0 END,
                CASE type WHEN 18 THEN data2 END FROM gameobject_template AS g WHERE patch=(SELECT max(patch) FROM gameobject_template WHERE entry=g.entry AND patch<=10)",
    ];
    for sql in queries {
        let mut query = db.prepare(sql).unwrap();
        let columns = query.column_count();
        let mut rows = query.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for col in 0..columns {
                match row.get_ref(col).unwrap() {
                    ValueRef::Null => (),
                    ValueRef::Integer(n) => ids.extend(u32::try_from(n)),
                    ValueRef::Text(auras) => {
                        for id in std::str::from_utf8(auras).unwrap().split_whitespace() {
                            ids.insert(id.parse::<u32>().unwrap());
                        }
                    }
                    value => panic!("unexpected spell reference {value:?}"),
                }
            }
        }
    }
    for table in std::iter::once("creature_ai_scripts")
        .chain(ScriptTable::ALL.map(ScriptTable::source_table))
    {
        let mut query = db
            .prepare(&format!(
                "SELECT datalong FROM {table} WHERE command=15 AND datalong>0"
            ))
            .unwrap();
        ids.extend(
            query
                .query_map([], |row| row.get::<_, u32>(0))
                .unwrap()
                .map(Result::unwrap),
        );
    }
    ids.remove(&0);
    ids
}

fn reviewed(routes: &str) -> BTreeSet<String> {
    let mut approved = BTreeSet::new();
    for line in routes.lines() {
        let mut fields = line.splitn(3, '\t');
        let kind = fields.next().unwrap();
        let reason = fields.next().unwrap();
        assert!(!reason.is_empty());
        for slot in fields.next().unwrap().split_whitespace() {
            assert!(approved.insert(format!("{kind} {slot}")));
        }
    }
    approved
}

#[test]
#[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
fn player_spell_slots_have_a_handler_or_a_reviewed_route() {
    check_routes(player_roots, include_str!("player_spell_routes.txt"));
}

#[test]
#[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
fn world_spell_slots_have_a_handler_or_a_reviewed_route() {
    check_routes(world_roots, include_str!("world_spell_routes.txt"));
}

fn check_routes(roots: fn(&Connection, &Path) -> BTreeSet<u32>, routes: &str) {
    let path = std::env::var("LYRACORE_VMANGOS_SQLITE").unwrap();
    let data = std::env::var("LYRACORE_TEST_DBC").unwrap();
    let data = Path::new(&data);
    let source = WorldSource::open(Path::new(&path)).unwrap();
    let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut reachable = roots(&db, data);
    let (spells, _) = crate::vmangos_spell::read(&source).unwrap();
    let tables = open_spell_tables(data, spells).unwrap();
    let (rows, _, _) = derive_spell_rows(&tables, &[], &[]).unwrap();
    let effects = rows.resolved_effects();
    let mut children: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for spell in &tables.spells {
        children
            .entry(spell.id)
            .or_default()
            .extend(spell.effect_trigger_spell);
    }
    for row in effects.values() {
        let chain = children.entry(row.spell_id).or_default();
        chain.push(row.trigger_spell);
        if row.kind == E_LEARN_SPELL && row.p0 > 0 {
            chain.push(row.p0 as u32);
        }
    }
    for &(parent, child) in &rows.follow_ups {
        children.entry(parent).or_default().push(child);
    }
    let mut todo: Vec<_> = reachable.iter().copied().collect();
    while let Some(id) = todo.pop() {
        for &child in children.get(&id).into_iter().flatten() {
            if child != 0 && reachable.insert(child) {
                todo.push(child);
            }
        }
    }

    let mut approved = reviewed(routes);
    let mut missing = Vec::new();
    for spell in tables.spells.iter().filter(|s| reachable.contains(&s.id)) {
        for (slot, &effect) in spell.effect.iter().enumerate() {
            if effect == 0 {
                continue;
            }
            let key = lyracore_package_delta::packed_spell_effect_id(spell.id, slot as u8);
            // A generic scripted route needs the operand its handler consumes. Do not
            // approve individual spell IDs for those source effects.
            if let Some(row) = effects.get(&key) {
                use lyracore_shared::spell::taxonomy::{
                    A_FLAG, P_ENTRY, P_GAMEOBJECT_ENTRY, P_ITEM_ENTRY, T_SCRIPTED, T_SELF,
                    T_TARGET_ANY, T_TARGET_ENEMY,
                };
                if row.kind == A_FLAG && row.p1 == 86 {
                    assert!(
                        row.p0 > 0
                            && row.p0_kind == P_ITEM_ENTRY
                            && matches!(row.target, T_TARGET_ENEMY | T_SCRIPTED),
                        "death item {}.{slot}",
                        spell.id
                    );
                }
                // Pet training consumes the triggered spell, including the
                // six boar Charge ranks whose movement spell uses effect 96.
                if effect == 36
                    && lyracore_shared::trainer::teaches_pet(row.kind, row.target)
                    && row.trigger_spell != 0
                {
                    continue;
                }
                if row.kind == E_SCRIPTED && row.p1 == effect {
                    let handled = match effect {
                        5 | 43 => row.target == T_TARGET_ENEMY,
                        29 => row.target == T_SELF && row.radius_yd > 0.0,
                        111 => {
                            row.target == T_TARGET_ENEMY
                                && row.p0_kind == lyracore_shared::spell::taxonomy::P_RAW
                        }
                        123 => {
                            row.p0 > 0
                                && row.target == lyracore_shared::spell::taxonomy::T_TARGET_ALLY
                        }
                        7 => row.target == lyracore_shared::spell::taxonomy::T_AREA_ENEMY,
                        34 => row.target == T_SELF && row.p0 > 0 && row.p0_kind == P_ITEM_ENTRY,
                        28 | 41 | 42 | 112 => {
                            row.p0 > 0
                                && row.p0_kind == P_ENTRY
                                && matches!(row.target, T_SELF | T_TARGET_ENEMY)
                        }
                        75 => row.target == lyracore_shared::spell::taxonomy::T_TARGET_ALLY,
                        76 => {
                            row.target == T_SELF && row.p0 > 0 && row.p0_kind == P_GAMEOBJECT_ENTRY
                        }
                        86 => row.target == T_SELF && matches!(row.p0, 1..=5 | 8 | 12 | 15),
                        95 => row.target == T_TARGET_ANY,
                        _ => false,
                    };
                    let entry = format!("e{effect}/script {}.{slot}", spell.id);
                    if handled && !approved.contains(&entry) {
                        continue;
                    }
                }
            }
            let route = match effects.get(&key).map(|row| row.kind) {
                Some(A_INERT) => "inert",
                Some(E_SCRIPTED) => "script",
                None => "dropped",
                _ => continue,
            };
            let kind = if is_aura_effect(effect) {
                format!("a{}", spell.effect_aura[slot])
            } else {
                format!("e{effect}")
            };
            let entry = format!("{kind}/{route} {}.{slot}", spell.id);
            if !approved.remove(&entry) {
                missing.push(format!("{entry} {}", spell.name));
            }
        }
    }
    assert!(
        missing.is_empty() && approved.is_empty(),
        "Unreviewed reachable spell slots {missing:?}, stale exceptions {approved:?}"
    );
}
