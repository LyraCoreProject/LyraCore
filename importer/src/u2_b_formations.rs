use super::*;

#[test]
fn razormane_hunters_do_not_follow_or_assist_themselves() {
    // CreatureGroup::AddMember returns before accumulating flags for the leader.
    let source = crate::world_source::fixture_sql(
        "CREATE TABLE creature_groups (leader_guid INTEGER, member_guid INTEGER, dist REAL, angle REAL, flags INTEGER);
         INSERT INTO creature_groups VALUES (20301,20301,0,0,3),(20302,20302,0,0,3);",
    );
    let spawns = [20301, 20302].map(|id| (id, 3265, 0., 0., 0., 0., 2, 413, 1));
    let load = formations(&source, &spawns, &mut Findings::new()).unwrap();
    assert_eq!(load.rows.len(), 2);
    for row in load.rows {
        assert_eq!(row.get("source_guid"), row.get("leader_guid"));
        assert_eq!(row.get("options"), Some(&crate::load::Value::Int(0)));
        assert_eq!(
            row.get("respawn_in_formation"),
            Some(&crate::load::Value::Bool(false))
        );
    }
}
