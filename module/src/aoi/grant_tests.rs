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
    cameras: Vec<AoiViewer>,
}

impl Fake {
    fn camera(&self, now: Timestamp) -> Option<AoiViewer> {
        let camera = || self.cameras.iter().find(|v| v.guid == 1).cloned();
        let viewer = GRANTS.with_borrow_mut(|rows| rows.cameras.read(now, 1, camera, |_| 1));
        viewer.as_ref().clone()
    }

    fn strip(&self, now: Timestamp, instance: u64, strip: i32) -> Rc<Vec<AoiViewer>> {
        let key = (0, instance, strip);
        let mine = |v: &&AoiViewer| v.strip() == key;
        let load = || self.cameras.iter().filter(mine).cloned().collect();
        GRANTS.with_borrow_mut(|rows| rows.strips.read(now, key, load, Vec::len))
    }
}

fn warm() -> Fake {
    crate::outside_writes::lyracore_forget();
    let db = Fake {
        cameras: vec![camera(1), camera(3)],
    };
    db.strip(time(0), 0, 0);
    db
}

#[test]
fn health_follows_the_camera_even_on_rollback() {
    let db = warm();
    let before = Some(camera(1));
    assert_eq!(db.camera(time(0)), before);
    let empty = Fake::default();
    db.cameras[0].changed(time(1), None);
    assert_eq!(empty.camera(time(1)), None);
    for now in [time(1), time(2)] {
        assert_eq!(db.camera(now), before);
    }
    crate::outside_writes::lyracore_forget();
    assert_eq!(empty.camera(time(3)), None);
    db.cameras[0].changed(time(4), None);
    for now in [time(4), time(5)] {
        assert_eq!(db.camera(now), before);
    }
    forget(time(6));
    assert_eq!(empty.camera(time(6)), None);
}

#[test]
fn a_caller_finds_a_grant_by_layer_and_guid() {
    let chest = AoiGrant {
        layer: GAME_OBJECT,
        chest_active: Some(true),
        ..grant(1, 2)
    };
    let list = [&chest, &grant(1, 9)].map(Held::new);
    let held: List<Held> = list.into_iter().collect();
    assert!(held.holds((WORLD_ENTITY, 9)) && !held.holds((WORLD_ENTITY, 2)));
    let at = held.place((GAME_OBJECT, 2)).unwrap();
    assert_eq!(held[at].row(1), chest);
}

#[test]
fn a_foreign_change_of_a_grant_ends_what_earlier_passes_settled() {
    let settled = Settled {
        eye: (0., 0.),
        radius: 0.4,
        clock: 1,
        unmasked: None,
        transports: None,
    };
    let mut passes = Passes::default();
    passes.settle(Some(4), 1, settled);
    assert_eq!(passes.take(Some(4), 1), Some(settled));
    passes.settle(Some(4), 1, settled);
    assert_eq!(passes.take(Some(5), 1), None);
    // WASM names no foreign change.
    passes.settle(None, 1, settled);
    assert_eq!(passes.take(None, 1), None);
}

#[test]
fn a_new_viewer_joins_its_column() {
    let mut db = warm();
    let new = camera(4);
    new.changed(time(1), None);
    db.cameras.push(new);
    assert_eq!(db.strip(time(2), 0, 0).len(), 3);
}

#[test]
fn an_outside_grant_needs_reconciliation_even_without_local_viewers() {
    GRANTS.with_borrow_mut(|rows| rows.unwatched = Some((0, 7)));
    assert!(!can_skip_subject((0, 7), || true));
    assert!(can_skip_subject((0, 7), || false));
    assert!(!can_skip_subject((0, 8), || panic!("unrelated partition")));
    start_over();
}

#[test]
fn a_camera_entering_a_new_instance_ends_the_empty_viewer_shortcut() {
    let mut viewer = camera(1);
    GRANTS.with_borrow_mut(|rows| rows.unwatched = Some((0, 7)));
    viewer.changed(time(1), None);
    assert_eq!(GRANTS.with_borrow(|rows| rows.unwatched), Some((0, 7)));
    let old = viewer.clone();
    viewer.instance_id = 7;
    viewer.changed(time(2), Some(&old));
    assert_eq!(GRANTS.with_borrow(|rows| rows.unwatched), None);
}

#[test]
fn switching_instances_changes_both_columns() {
    let mut db = warm();
    assert!(db.strip(time(0), 7, 0).is_empty());
    let old = db.cameras[0].clone();
    db.cameras[0].instance_id = 7;
    db.cameras[0].changed(time(1), Some(&old));
    assert_eq!(db.strip(time(2), 0, 0).as_slice(), [camera(3)]);
    assert_eq!(db.strip(time(2), 7, 0).as_slice(), [db.cameras[0].clone()]);
}

#[test]
fn a_deleted_viewer_leaves_its_column() {
    let mut db = warm();
    db.cameras.remove(1).changed(time(1), None);
    assert_eq!(db.strip(time(2), 0, 0).as_slice(), [camera(1)]);
}

#[test]
fn rollback_after_a_read_restores_the_cameras() {
    let db = warm();
    let before = db.strip(time(1), 0, 0);
    assert!(Rc::ptr_eq(&before, &db.strip(time(2), 0, 0)));
    for now in [time(2), time(2), time(-1)] {
        db.cameras.iter().for_each(|v| v.changed(now, None));
        assert!(Fake::default().strip(now, 0, 0).is_empty());
        assert_eq!(db.strip(now, 0, 0), before);
    }
    assert_eq!(db.strip(time(-2), 0, 0), before);
}

#[test]
fn a_bulk_clear_can_fail_and_its_timestamp_can_return() {
    let db = warm();
    held::forget(&ReducerContext::__dummy());
    let empty = Fake::default();
    assert!(empty.strip(time(0), 0, 0).is_empty());
    assert_eq!(db.strip(time(-1), 0, 0).len(), 2);
    db.cameras[0].changed(time(0), None);
    assert!(empty.strip(time(1), 0, 0).is_empty());
}

#[test]
fn a_host_without_notifications_gets_a_fresh_read_each_time() {
    assert!(!held::host_reports());
    let mut db = Fake::default();
    assert!(db.strip(time(0), 0, 0).is_empty());
    db.cameras.push(camera(2));
    assert_eq!(db.strip(time(0), 0, 0).len(), 1);
}

#[test]
fn evicting_a_write_does_not_keep_a_read_that_rolls_back() {
    let db = warm();
    for guid in 1..=MAX_KEYS as u64 + 1 {
        camera(guid).changed(time(1), None);
    }
    assert_eq!(Fake::default().camera(time(1)), None);
    assert_eq!(db.camera(time(2)), Some(camera(1)));
}

#[test]
fn a_viewer_that_crosses_strips_leaves_the_old_one() {
    let mut db = warm();
    assert!(db.strip(time(0), 0, 1).is_empty());
    let old = db.cameras[0].clone();
    db.cameras[0] = AoiViewer {
        cell: grid_cell_id(5, 1),
        ..old.clone()
    };
    db.cameras[0].changed(time(1), Some(&old));
    assert_eq!(db.strip(time(2), 0, 0).as_slice(), [camera(3)]);
    assert_eq!(db.strip(time(2), 0, 1).len(), 1);
}

#[test]
fn leaving_the_cell_keeps_the_elevator_but_loses_the_chest() {
    let lift = AoiGrant {
        layer: GAME_OBJECT,
        elevator: true,
        ..grant(1, 2)
    };
    let chest = AoiGrant {
        layer: GAME_OBJECT,
        ..grant(1, 3)
    };
    let objects: List<_> = [&lift, &chest].map(Held::new).into_iter().collect();
    let mut seen = Seen::nothing(&objects);
    seen.keep_elevators();
    assert_eq!(seen.all(), BTreeSet::from([(GAME_OBJECT, 2)]));
    assert_eq!(seen.gone(), [&Held::new(&chest)]);
    assert!(seen.new.is_empty());
}

#[test]
fn a_pass_names_what_is_new_and_what_is_gone() {
    let list: List<u64> = [9, 3, 5].into_iter().collect();
    let mut seen = Seen::nothing(&list);
    // A pass can name one key twice. That must not hide a Grant that is gone.
    for viewer in [3, 3, 8, 7, 8] {
        seen.add(viewer);
    }
    assert_eq!(seen.gone(), [&5, &9]);
    assert_eq!(seen.all(), BTreeSet::from([3, 7, 8]));
    assert_eq!(seen.new, BTreeSet::from([7, 8]));
}

#[test]
fn a_step_keeps_what_it_does_not_take_back() {
    let of = |(layer, subject)| {
        Held::new(&AoiGrant {
            layer,
            elevator: subject == 4,
            ..grant(1, subject)
        })
    };
    let list = [
        (WORLD_ENTITY, 2),
        (GAME_OBJECT, 3),
        (GAME_OBJECT, 4),
        (TRANSPORT, 5),
        (TRANSPORT, 6),
    ];
    let list = list.map(of).into_iter().collect();
    let mut seen = Seen::everything(&list);
    let gone = |seen: &Seen<Held>| Vec::from_iter(seen.gone().iter().map(|held| held.guid));
    assert!(gone(&seen).is_empty());
    seen.set((GAME_OBJECT, 4), false);
    seen.set((GAME_OBJECT, 3), false);
    assert_eq!(gone(&seen), [3, 4]);
    seen.keep_elevators();
    assert_eq!(gone(&seen), [3]);
    seen.lose_layer(TRANSPORT);
    seen.add((TRANSPORT, 6));
    assert_eq!(gone(&seen), [3, 5]);
}

#[test]
fn a_viewer_at_the_edge_of_sight_loses_a_walker_until_it_is_asked() {
    let list = [2, 3, 4].into_iter().collect();
    let unsettled = crate::aoi::Unsettled {
        edge: vec![3, 9],
        elsewhere: false,
    };
    let seen = unsettled.open(&ReducerContext::__dummy(), &list);
    assert_eq!(seen.gone(), [&3]);
}
