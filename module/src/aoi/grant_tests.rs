use super::*;

fn time(n: i64) -> Timestamp {
    Timestamp::from_micros_since_unix_epoch(n)
}

fn camera(guid: u64) -> AoiViewer {
    AoiViewer {
        guid,
        map_id: 0,
        instance_id: 0,
        cell: 1,
        is_ghost: false,
        focus: 0,
        remote: false,
    }
}

fn grant(viewer: u64, subject: u64) -> AoiGrant {
    AoiGrant {
        id: 1000 * viewer + subject,
        viewer_guid: viewer,
        layer: WORLD_ENTITY,
        entity_guid: subject,
        chest_active: None,
        elevator: false,
    }
}

#[derive(Default)]
struct Fake {
    grants: Vec<AoiGrant>,
    cameras: Vec<AoiViewer>,
}

impl Fake {
    fn viewer(&self, now: Timestamp) -> Rc<ByViewer> {
        let load = || {
            self.grants
                .iter()
                .filter(|g| g.viewer_guid == 1)
                .map(|g| ((g.layer, g.entity_guid), g.clone()))
                .collect()
        };
        GRANTS.with_borrow_mut(|rows| rows.by_viewer.read(now, 1, load, BTreeMap::len))
    }

    fn subject(&self, now: Timestamp) -> Rc<Vec<AoiGrant>> {
        let key = (WORLD_ENTITY, 1);
        let load = || {
            self.grants
                .iter()
                .filter(|g| (g.layer, g.entity_guid) == key)
                .cloned()
                .collect()
        };
        GRANTS.with_borrow_mut(|rows| rows.by_subject.read(now, key, load, Vec::len))
    }

    fn cameras(&self, now: Timestamp, instance: u64) -> Rc<Vec<AoiViewer>> {
        let load = || {
            self.cameras
                .iter()
                .filter(|v| v.instance_id == instance)
                .cloned()
                .collect()
        };
        GRANTS.with_borrow_mut(|rows| rows.cameras.read(now, (0, instance), load, Vec::len))
    }
}

fn warm() -> Fake {
    crate::outside_writes::lyracore_forget();
    let db = Fake {
        grants: vec![grant(3, 1), grant(1, 2), grant(1, 1)],
        cameras: vec![camera(1), camera(3)],
    };
    db.viewer(time(0));
    db.subject(time(0));
    db.cameras(time(0), 0);
    db
}

#[test]
fn an_insert_changes_the_viewers_ordered_list() {
    let mut db = warm();
    let row = grant(1, 3);
    row.changed(time(1));
    db.grants.push(row);
    let ids: Vec<_> = db.viewer(time(2)).values().map(|g| g.id).collect();
    assert_eq!(ids, [1001, 1002, 1003]);
}

#[test]
fn a_delete_changes_the_subjects_revoke_order() {
    let mut db = warm();
    let before = db.subject(time(1));
    assert_eq!(before.as_slice(), [grant(3, 1), grant(1, 1)]);
    db.grants.remove(0).changed(time(2));
    assert_eq!(db.subject(time(2)).as_slice(), [grant(1, 1)]);
}

#[test]
fn a_chest_update_is_visible_until_rollback() {
    let mut db = warm();
    let chest = AoiGrant {
        layer: GAME_OBJECT,
        ..grant(1, 4)
    };
    chest.changed(time(1));
    db.grants.push(chest);
    let before = db.viewer(time(2));
    let key = (GAME_OBJECT, 4);
    db.grants[3].chest_active = Some(true);
    db.grants[3].changed(time(3));
    assert_eq!(db.viewer(time(3))[&key].chest_active, Some(true));
    db.grants[3].chest_active = None;
    assert_eq!(db.viewer(time(3)), before);
    assert_eq!(db.viewer(time(-1)), before);
}

#[test]
fn a_new_camera_joins_its_partition() {
    let mut db = warm();
    let new = camera(4);
    new.changed(time(1), None);
    db.cameras.push(new);
    assert_eq!(db.cameras(time(2), 0).len(), 3);
}

#[test]
fn switching_instances_changes_both_camera_lists() {
    let mut db = warm();
    assert!(db.cameras(time(0), 7).is_empty());
    let old = db.cameras[0].clone();
    db.cameras[0].instance_id = 7;
    db.cameras[0].changed(time(1), Some(&old));
    assert_eq!(db.cameras(time(2), 0).as_slice(), [camera(3)]);
    assert_eq!(db.cameras(time(2), 7).as_slice(), [db.cameras[0].clone()]);
}

#[test]
fn a_deleted_camera_leaves_its_partition() {
    let mut db = warm();
    db.cameras.remove(1).changed(time(1), None);
    assert_eq!(db.cameras(time(2), 0).as_slice(), [camera(1)]);
}

#[test]
fn rollback_after_a_read_restores_both_directions_and_the_camera() {
    let db = warm();
    let before = db.subject(time(1));
    assert!(Rc::ptr_eq(&before, &db.subject(time(2))));
    for now in [time(2), time(2), time(-1)] {
        let empty = Fake::default();
        db.grants.iter().for_each(|g| g.changed(now));
        db.cameras.iter().for_each(|v| v.changed(now, None));
        assert!(empty.viewer(now).is_empty());
        assert!(empty.subject(now).is_empty());
        assert!(empty.cameras(now, 0).is_empty());
        assert_eq!(db.subject(now), before);
        assert_eq!(db.viewer(now).len(), 2);
        assert_eq!(db.cameras(now, 0).len(), 2);
    }
    assert_eq!(db.subject(time(-2)), before);
}

#[test]
fn a_bulk_clear_can_fail_and_its_timestamp_can_return() {
    let db = warm();
    held::forget(&ReducerContext::__dummy());
    let empty = Fake::default();
    assert!(empty.viewer(time(0)).is_empty());
    assert!(empty.subject(time(0)).is_empty());
    assert!(empty.cameras(time(0), 0).is_empty());
    assert_eq!(db.viewer(time(-1)).len(), 2);
    db.grants[2].changed(time(0));
    assert!(empty.viewer(time(1)).is_empty());
}

#[test]
fn an_outside_write_can_change_only_the_revoke_order() {
    let mut db = warm();
    db.grants.swap(0, 2);
    crate::outside_writes::lyracore_forget();
    assert_eq!(db.subject(time(0)).as_slice(), [grant(1, 1), grant(3, 1)]);
}

#[test]
fn a_host_without_notifications_gets_a_fresh_read_each_time() {
    assert!(!held::host_reports());
    let mut db = Fake::default();
    assert!(db.viewer(time(0)).is_empty());
    db.grants.push(grant(1, 2));
    assert_eq!(db.viewer(time(0)).len(), 1);
}

#[test]
fn evicting_a_write_does_not_keep_a_read_that_rolls_back() {
    let db = warm();
    for guid in 1..=MAX_KEYS as u64 + 1 {
        grant(guid, 1).changed(time(1));
    }
    assert!(Fake::default().viewer(time(1)).is_empty());
    assert_eq!(db.viewer(time(2)).len(), 2);
}
