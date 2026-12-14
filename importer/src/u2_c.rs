use super::*;
use crate::load::Value;

#[test]
fn all_four_reservists_assist_angerforge_and_require_him_alive() {
    let source = crate::world_source::fixture_sql(
        "CREATE TABLE creature_linking (guid INTEGER, master_guid INTEGER, flag INTEGER);
         INSERT INTO creature_linking VALUES (45955,45954,1031),(45956,45954,1031),
            (45958,45954,1031),(45959,45954,1031);
         CREATE TABLE creature_linking_template (entry INTEGER, map INTEGER, master_entry INTEGER,
            flag INTEGER, search_range INTEGER);",
    );
    let spawns = [45954, 45955, 45956, 45958, 45959].map(|guid| {
        let entry = if guid == 45954 { 9033 } else { 8901 };
        (guid, entry, 0., 0., 0., 0., 0, 7200, 230)
    });
    let aggro = aggro_links(&source, &spawns).unwrap();
    let gates = spawn_links(&source, &spawns, &mut Findings::new()).unwrap();
    assert_eq!((aggro.rows.len(), gates.rows.len()), (4, 4));
    for (i, &(guid, ..)) in spawns[1..].iter().enumerate() {
        for row in [&aggro.rows[i], &gates.rows[i]] {
            assert_eq!(
                row.get("source_guid"),
                Some(&Value::Int(world_guid(8901, guid).into()))
            );
            assert_eq!(
                row.get("master_guid"),
                Some(&Value::Int(world_guid(9033, 45954).into()))
            );
        }
        let enabled = Some(&Value::Bool(true));
        assert_eq!(aggro.rows[i].get("on_master_aggro"), enabled);
        assert_eq!(aggro.rows[i].get("to_master_on_aggro"), enabled);
        assert_eq!(gates.rows[i].get("requires_ready"), enabled);
    }
}
