use super::*;

#[test]
fn muigin_sends_all_five_pests_on_the_guarded_route_every_six_minutes() {
    let conditions = crate::world_source::fixture_sql(
        "CREATE TABLE conditions (condition_entry INTEGER, type INTEGER, value1 INTEGER,
            value2 INTEGER, value3 INTEGER, value4 INTEGER, flags INTEGER);
         INSERT INTO conditions VALUES (117,43,0,0,0,0,1);",
    );
    let mut source = tests::source();
    (source.predicates, source.evaluable) = predicates(&conditions).unwrap();
    source.event_ai_entries.insert(9119);
    source.events.push(Event {
        entry: 9119,
        id: 911901,
        kind: 1,
        flags: 1,
        params: [360000; 4],
        ..tests::event([911901, 0, 0])
    });
    let positions = [
        [-6213.66, -1056.38, -197.906, 0.],
        [-6211.25, -1057.72, -197.9, 0.],
        [-6210.81, -1053.88, -197.906, 0.],
        [-6213.33, -1059.19, -197.906, 0.],
        [-6210.62, -1059.14, -197.906, 0.],
    ];
    let summons = positions
        .into_iter()
        .enumerate()
        .map(|(i, position)| Command {
            id: 911901,
            order: i as u32,
            position,
            ints: [1, 915701, -1, 10],
            ..tests::step(10, [9157, 660000, 0, 0])
        })
        .collect();
    source.scripts.insert(911901, summons);
    source.delayed.insert(
        "generic_scripts",
        BTreeMap::from([(915701, tests::pest_route())]),
    );
    let (plan, _) = source.assemble(&HashSet::from([9119]), &HashSet::from([9119, 9157]));
    assert_eq!(plan.summon_rows.len(), 5);
    let rule = &plan.definition_rows[0];
    assert!(rule.contains("timer-ooc:360000:360000"));
    assert!(rule.contains("repeat:360000:360000"));
    assert_eq!(rule.matches("run-script:915701:").count(), 5);
    assert_eq!(plan.relay_definition_rows.len(), 1);
    assert!(plan.relay_definition_rows[0].contains("random-current:15"));
}
