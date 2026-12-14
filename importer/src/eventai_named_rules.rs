//! World Source 46417908. Exercise the imported event and both script tables
//! together, including guards, encounter bindings and delayed child references.
use super::*;

fn rules(ids: &[u64]) -> String {
    rules_and_children(ids, &[])
}

fn rules_and_children(ids: &[u64], extra_scripts: &[u32]) -> String {
    translated(ids, extra_scripts.iter().copied())
}
fn translated(ids: &[u64], extra_scripts: impl Iterator<Item = u32>) -> String {
    let db = crate::world_source::fixture_sql("
CREATE TABLE creature_ai_events (
    id, creature_id, condition_id, event_type, event_inverse_phase_mask, event_chance, event_flags, event_param1, event_param2, event_param3, event_param4, action1_script, action2_script, action3_script);
INSERT INTO creature_ai_events VALUES
    (128401, 1284, 0, 4, 0, 100, 0, 0, 0, 0, 0, 128401, 0, 0),
    (1171102, 11711, 0, 4, 0, 100, 0, 0, 0, 0, 0, 1171102, 0, 0),
    (1383901, 13839, 0, 22, 0, 100, 1, 101, 0, 0, 0, 1383901, 0, 0),
    (1383902, 13839, 0, 22, 0, 100, 1, 78, 0, 0, 0, 1383902, 0, 0),
    (1383903, 13839, 0, 22, 0, 100, 1, 58, 0, 0, 0, 1383903, 0, 0),
    (1383904, 13839, 0, 22, 0, 100, 1, 84, 0, 0, 0, 1383904, 0, 0),
    (1383905, 13839, 0, 22, 0, 100, 1, 77, 0, 0, 0, 1383905, 0, 0),
    (1383906, 13839, 0, 22, 0, 100, 1, 22, 0, 0, 0, 1383905, 0, 0),
    (1383907, 13839, 0, 22, 0, 100, 1, 17, 0, 0, 0, 1383903, 0, 0),
    (231902, 2319, 0, 9, 0, 100, 1, 0, 5, 4000, 5000, 231902, 0, 0),
    (231903, 2319, 2319, 0, 0, 100, 1, 10, 50, 5000, 5000, 231903, 0, 0),
    (301775, 14390, 0, 1, 0, 100, 1, 20000, 40000, 20000, 40000, 301775, 0, 0),
    (351302, 3513, 0, 2, 0, 100, 1, 2, 1, 1000, 1000, 351302, 0, 0),
    (367103, 3671, 0, 7, 0, 100, 0, 0, 0, 0, 0, 367103, 0, 0),
    (367104, 3671, 0, 1, 0, 100, 0, 2000, 2000, 0, 0, 367104, 0, 0),
    (367105, 3671, 0, 6, 0, 100, 0, 0, 0, 0, 0, 367105, 0, 0),
    (518402, 5184, 0, 29, 0, 100, 0, 9, 1324, 0, 0, 518402, 0, 0),
    (571504, 5715, 0, 4, 0, 100, 0, 0, 0, 0, 0, 571504, 0, 0),
    (571505, 5715, 0, 6, 0, 100, 0, 0, 0, 0, 0, 571505, 0, 0),
    (571705, 5717, 0, 6, 0, 100, 0, 0, 0, 0, 0, 571705, 0, 0),
    (571706, 5717, 0, 4, 0, 100, 0, 10000, 12000, 15000, 20000, 571706, 0, 0),
    (849701, 8497, 0, 29, 0, 100, 0, 9, 1, 0, 0, 849701, 0, 0),
    (849702, 8497, 8512, 6, 0, 100, 0, 0, 0, 0, 0, 849702, 0, 0),
    (1139104, 11391, 0, 6, 0, 100, 0, 0, 0, 0, 0, 1139104, 0, 0),
    (1220101, 12201, 0, 6, 0, 100, 0, 0, 0, 0, 0, 1220101, 0, 0),
    (1223801, 12238, 0, 8, 0, 100, 0, 21896, -1, 0, 0, 1223801, 0, 0),
    (1234702, 12347, 187, 1, 0, 100, 1, 30000, 120000, 30000, 120000, 1234702, 0, 0),
    (1248101, 12481, 982, 10, 0, 50, 1, 2, 5, 60000, 60000, 1248101, 0, 0),
    (1572301, 15723, 70, 22, 0, 100, 1, 34, 0, 0, 0, 1572301, 0, 0),
    (1572302, 15723, 113, 22, 0, 100, 1, 58, 0, 0, 0, 1572302, 0, 0);
CREATE TABLE creature_ai_scripts (
    id, delay, priority, command, datalong, datalong2, datalong3, datalong4, target_param1, target_param2, target_type, data_flags, dataint, dataint2, dataint3, dataint4, x, y, z, o, condition_id);
INSERT INTO creature_ai_scripts VALUES
    (128401, 0, 0, 16, 5883, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1383901, 0, 0, 1, 3, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1383902, 0, 0, 1, 66, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1383903, 0, 0, 1, 2, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1383904, 0, 0, 1, 23, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1383905, 0, 0, 1, 25, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1171102, 0, 0, 16, 7339, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1171102, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (849702, 0, 0, 65, 8502, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (231902, 0, 0, 3, 2, 0, 133, 2, 0, 0, 0, 0, 0, 0, 0, 0, 10.0, 0.0, 0.0, 0.0, 0),
    (231902, 0, 0, 5, 0, 20815, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (231903, 0, 0, 20, 6, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (351302, 0, 0, 52, 1, 4294967295, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (367103, 0, 0, 37, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (367104, 0, 0, 37, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (367105, 0, 0, 37, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (571504, 0, 0, 14, 13540, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (571505, 0, 0, 37, 5, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (571705, 0, 0, 37, 5, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (571706, 0, 0, 15, 12492, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (849701, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4547, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (849701, 0, 0, 15, 12623, 0, 0, 0, 8440, 30, 10, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1234702, 0, 0, 81, 0, 0, 0, 0, 177784, 20, 13, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1234702, 0, 0, 3, 2, 0, 5, 2, 177784, 20, 13, 0, 0, 0, 0, 0, 2.0, 0.0, 0.0, 0.0, 0),
    (1139104, 0, 0, 37, 5, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1572301, 0, 0, 39, 26035, 0, 0, 0, 0, 0, 0, 0, 100, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1572301, 0, 0, 1, 94, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1572302, 0, 0, 15, 25947, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1572302, 0, 0, 1, 24, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1223801, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 8922, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1220101, 0, 0, 15, 21896, 2, 0, 0, 55352, 0, 11, 6, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1248101, 0, 0, 39, 1248101, 0, 0, 0, 0, 0, 0, 0, 100, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (518402, 0, 0, 18, 1, 300, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (301775, 0, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 1678805),
    (301775, 0, 1, 28, 1, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 1678805),
    (301775, 0, 1, 1, 7, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 1678805);
CREATE TABLE generic_scripts (
    id, delay, priority, command, datalong, datalong2, datalong3, datalong4, target_param1, target_param2, target_type, data_flags, dataint, dataint2, dataint3, dataint4, x, y, z, o, condition_id);
INSERT INTO generic_scripts VALUES
    (26035, 7, 0, 15, 26035, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1248101, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7900, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1248101, 0, 0, 1, 25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1248101, 4, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1248101, 8, 0, 1, 5, 0, 0, 0, 300993, 0, 11, 3, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1248101, 8, 0, 0, 0, 0, 0, 0, 300993, 0, 11, 3, 7901, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1248101, 10, 0, 1, 1, 0, 0, 0, 300993, 0, 11, 3, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (1248101, 13, 0, 1, 25, 0, 0, 0, 300993, 0, 11, 3, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (132401, 0, 3, 73, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (132401, 0, 11, 0, 0, 0, 0, 0, 303721, 0, 11, 2, 7325, 7340, 0, 0, 0.0, 0.0, 0.0, 0.0, 1000),
    (132401, 0, 12, 0, 0, 0, 0, 0, 303722, 0, 11, 2, 7324, 7341, 7342, 0, 0.0, 0.0, 0.0, 0.0, 1000),
    (132401, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8224, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (132401, 18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1759, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0);
CREATE TABLE quest_end_scripts AS SELECT * FROM generic_scripts WHERE 0;
INSERT INTO quest_end_scripts VALUES
    (970, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1459, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (970, 6, 0, 0, 2, 0, 0, 0, 21191, 0, 14, 2, 1460, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (4129, 0, 0, 4, 147, 6, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (4129, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5148, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (4129, 3, 0, 15, 15050, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (4129, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5149, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0),
    (4129, 12, 0, 4, 147, 6, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0, 0);
CREATE TABLE creature_spells_scripts AS SELECT * FROM generic_scripts WHERE 0;
INSERT INTO creature_spells_scripts VALUES
    (8646, 0, 0, 20, 19, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 12.0, 0.0, 0.0, 0.0, 2428);
");
    let mut data = tests::source();
    for table in [ScriptTable::QuestEnd, ScriptTable::CreatureSpell] {
        data.delayed.insert(
            table.source_table(),
            commands(&db, table.source_table()).unwrap(),
        );
    }
    data.world.gameobject_spawns.insert(21191, 0);
    data.spells.insert(15050);
    data.scripts = commands(&db, "creature_ai_scripts").unwrap();
    data.delayed
        .insert("generic_scripts", commands(&db, "generic_scripts").unwrap());
    data.spells
        .extend([20815, 13540, 12492, 12623, 21896, 25947, 26035]);
    data.world.creature_spawns.extend([
        (303721, 5184),
        (303722, 5184),
        (55352, 12238),
        (300993, 12480),
    ]);
    data.world.gameobject_templates.insert(177784);
    data.evaluable.extend([1000, 1678805, 2428]);
    for id in [70, 113, 187, 982, 2319, 8512] {
        data.predicates.insert(id, Some(format!("condition.{id}")));
    }
    for id in [
        1459, 1460, 5148, 5149, 7325, 7324, 7340, 7341, 7342, 8224, 1759, 4547, 8922, 7900, 7901,
    ] {
        data.broadcasts.insert(
            id,
            Broadcast {
                row: crate::load::Row::new(),
                supported: true,
            },
        );
    }
    let events = db
        .rows("creature_ai_events")
        .unwrap()
        .iter()
        .map(|row| Event::read(row).unwrap())
        .collect::<Vec<_>>();
    let mut templates = HashSet::from([8440, 12238, 5184, 12480]);
    templates.extend(events.iter().map(|event| u64::from(event.entry)));
    let scripts = delayed::Scripts::compile(&data, &templates);
    let mut rules = Vec::new();
    for id in ids {
        let event = events.iter().find(|e| e.id == *id).unwrap();
        let (rule, compiled) = data.compile_event(event, &templates, &scripts).unwrap();
        rules.push(rule);
        rules.extend(
            compiled
                .relays
                .iter()
                .map(|id| scripts.definitions[id].encode(*id)),
        );
    }
    for id in scripts.closure(extra_scripts).unwrap() {
        rules.push(scripts.definitions[&id].encode(id));
    }
    rules.join("\n")
}

#[test]
fn syndicate_wizard_keeps_distance_and_resumes_chase() {
    let rules = rules(&[231902, 231903]);
    assert!(rules.contains("point-move"), "{rules}");
    assert!(rules.contains("condition.2319"), "{rules}");
}

#[test]
fn miss_danna_stops_at_one_percent() {
    let rules = rules(&[351302]);
    assert!(rules.contains("lethal-floor-percent:1"), "{rules}");
}

#[test]
fn anacondra_notifies_the_caverns_on_reset_and_death() {
    let rules = rules(&[367103, 367104, 367105]);
    assert!(rules.contains("anacondra:reset"), "{rules}");
    assert!(rules.contains("anacondra:special"), "{rules}");
    assert!(rules.contains("anacondra:complete"), "{rules}");
}

#[test]
fn hendel_stops_combat_before_both_theramore_sentries_speak() {
    let rules = rules_and_children(&[518402], &[132401]);
    assert!(rules.contains("movement-inform:point:1324"));
    assert!(rules.contains("combat-stop"), "{rules}");
    assert!(rules.contains("7325"), "{rules}");
    assert!(rules.contains("7324"), "{rules}");
}

#[test]
fn hukku_ends_channeling_and_notifies_the_protectors() {
    let rules = rules(&[571504, 571505]);
    assert!(rules.contains("13540"), "{rules}");
    assert!(rules.contains("protectors:complete"), "{rules}");
}

#[test]
fn mijan_keeps_his_heal_and_protector_notification() {
    let rules = rules(&[571705, 571706]);
    assert!(rules.contains("12492"), "{rules}");
    assert!(rules.contains("protectors:complete"), "{rules}");
}

#[test]
fn nightmare_suppressor_announces_and_targets_the_shade() {
    let rules = rules(&[849701, 849702]);
    assert!(rules.contains("4547"), "{rules}");
    assert!(rules.contains("12623"), "{rules}");
    assert!(rules.contains("8440"), "{rules}");
    assert!(rules.contains("condition.8512"), "{rules}");
}

#[test]
fn vilebranch_speaker_death_signals_ohgan() {
    let rules = rules(&[1139104]);
    assert!(rules.contains("zul-gurub-ohgan:special"), "{rules}");
}

#[test]
fn zaetar_speaks_after_the_princess_releases_him() {
    let rules = rules(&[1220101, 1223801]);
    assert!(rules.contains("21896"), "{rules}");
    assert!(rules.contains("8922"), "{rules}");
}

#[test]
fn reef_crawler_moves_to_the_named_object_under_its_condition() {
    let rules = rules(&[1234702]);
    assert!(rules.contains("177784"), "{rules}");
    assert!(rules.contains("condition.187"), "{rules}");
    assert!(rules.contains("point-move"), "{rules}");
}

#[test]
fn justine_starts_the_timed_exchange_with_melris() {
    let rules = rules(&[1248101]);
    assert!(rules.contains("condition.982"), "{rules}");
    assert!(rules.contains("7900"), "{rules}");
    assert!(rules.contains("7901"), "{rules}");
    assert!(rules.contains("13000"), "{rules}");
}

#[test]
fn mountaineer_keeps_the_condition_on_each_posture_command() {
    let rules = rules(&[301775]);
    assert!(rules.contains("1678805.1678805.1678805"), "{rules}");
}

#[test]
fn reveler_answers_targeted_emotes_with_both_spells() {
    let rules = rules(&[1572301, 1572302]);
    assert!(rules.contains("25947"), "{rules}");
    assert!(rules.contains("26035"), "{rules}");
}

#[test]
fn delgren_and_the_soulgem_use_different_speakers() {
    let text = translated(&[], ScriptTable::QuestEnd.relay_id(970).into_iter());
    assert!(
        text.contains("1459")
            && text.contains("1460")
            && text.contains(&crate::world_import::go_guid(21191).to_string()),
        "{text}"
    );
}
#[test]
fn quintis_speaks_around_psychometry_and_restores_both_flags() {
    let text = translated(&[], ScriptTable::QuestEnd.relay_id(4129).into_iter());
    let mut rest = text.as_str();
    for phrase in [
        "modify-npc-flags:6:remove",
        "5148",
        "15050",
        "5149",
        "modify-npc-flags:6:add",
    ] {
        rest = rest
            .split_once(phrase)
            .unwrap_or_else(|| panic!("missing {phrase} in {text}"))
            .1;
    }
}
#[test]
fn outrunner_distances_after_a_successful_list_cast() {
    let text = translated(&[], ScriptTable::CreatureSpell.relay_id(8646).into_iter());
    assert!(
        text.contains("2428") && text.contains("distance-from-target:12:0"),
        "{text}"
    );
}

#[test]
fn sentinel_aynasha_plays_her_zone_sound_before_stopping_movement() {
    let script = rules(&[1171102]);
    let (_, after_sound) = script.split_once("play-sound:7339:2").unwrap();
    assert!(after_sound.contains("auto-attack:0"), "{script}");
}

#[test]
fn royal_dreadguards_respond_to_all_seven_targeted_emotes() {
    let script = rules(&[
        1383901, 1383902, 1383903, 1383904, 1383905, 1383906, 1383907,
    ]);
    assert!(script.contains("emote"), "{script}");
}

#[test]
fn benedictus_plays_the_archbishop_sound_on_aggro() {
    let script = rules(&[128401]);
    assert!(script.contains("play-sound:5883:0"), "{script}");
}
