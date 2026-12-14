use super::*;

// Delayed summons are validated against the scoped population. Keep whole
// waves together since a missing sibling rejects the entire waypoint script.
pub(super) fn include_route_summons(entries: &mut HashSet<u64>) {
    for (leader, summons) in [
        (738, &[775][..]),                             // Private Thorsen
        (4983, &[5044, 5045, 5046]),                   // Questioning Reethe
        (7784, &[7803, 7805, 5617]),                   // OOX-17/TN
        (7807, &[7848, 5260, 5255, 5253, 5254, 5258]), // OOX-22/FE
    ] {
        if entries.contains(&leader) {
            entries.extend(summons.iter().copied());
        }
    }
}

#[test]
fn scoped_routes_keep_only_their_own_ambush_templates() {
    for (leader, expected) in [
        (738, &[738, 775][..]),
        (4983, &[4983, 5044, 5045, 5046]),
        (7784, &[7784, 7803, 7805, 5617]),
        (7807, &[7807, 7848, 5260, 5255, 5253, 5254, 5258]),
        (5254, &[5254]),
    ] {
        let mut entries = HashSet::from([leader]);
        include_summoned_speakers(&mut entries);
        assert_eq!(entries, expected.iter().copied().collect());
    }
}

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
