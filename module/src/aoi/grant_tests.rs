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
    fn viewer(&self) -> List<SubjectKey> {
        let mine = |g: &&AoiGrant| g.viewer_guid == 1;
        List::new(self.grants.iter().filter(mine).cloned())
    }

    fn subject(&self, now: Timestamp) -> Rc<List<u64>> {
        let key = (WORLD_ENTITY, 1);
        let mine = |g: &&AoiGrant| (g.layer, g.entity_guid) == key;
        let load = || List::new(self.grants.iter().filter(mine).cloned());
        GRANTS.with_borrow_mut(|rows| rows.by_subject.read(now, key, load, |list| list.rows.len()))
    }

    fn health_reads(&self, now: Timestamp) -> (Option<AoiViewer>, bool) {
        let camera = || self.cameras.iter().find(|v| v.guid == 1).cloned();
        let own = || self.grants.contains(&grant(1, 1));
        GRANTS.with_borrow_mut(|rows| {
            let viewer = rows.cameras.read(now, 1, camera, |_| 1);
            let granted = rows.self_grants.read(now, 1, own, |_| 1);
            (viewer.as_ref().clone(), *granted)
        })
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
        grants: vec![grant(3, 1), grant(1, 2), grant(1, 1)],
        cameras: vec![camera(1), camera(3)],
    };
    db.subject(time(0));
    db.strip(time(0), 0, 0);
    db
}

#[test]
fn raw_health_follows_camera_and_grant_changes_even_on_rollback() {
    let db = warm();
    let before = (Some(camera(1)), true);
    assert_eq!(db.health_reads(time(0)), before);
    let empty = Fake::default();
    db.grants[2].changed(time(1));
    db.cameras[0].changed(time(1), None);
    assert_eq!(empty.health_reads(time(1)), (None, false));
    assert_eq!(db.health_reads(time(1)), before);
    assert_eq!(db.health_reads(time(2)), before);
    crate::outside_writes::lyracore_forget();
    assert_eq!(empty.health_reads(time(3)), (None, false));
    db.grants[2].changed(time(4));
    db.cameras[0].changed(time(4), None);
    assert_eq!(db.health_reads(time(4)), before);
    assert_eq!(db.health_reads(time(5)), before);
    forget(time(6));
    assert_eq!(empty.health_reads(time(6)), (None, false));
}

#[test]
fn the_list_of_a_viewer_follows_its_own_writes() {
    let mut db = warm();
    let mut held = ViewerLists::default();
    let unread = || panic!("the list was read again");
    assert_eq!(*held.read(Some(4), 1, || db.viewer()), db.viewer());
    let mut revision = 4;
    let mut write = |held: &mut ViewerLists, grant: &AoiGrant, stays| {
        held.written([Some(revision), Some(revision + 1)], grant, stays);
        revision += 1;
        Some(revision)
    };
    for guid in [9, 3] {
        db.grants.push(grant(1, guid));
        let now = write(&mut held, &grant(1, guid), true);
        assert_eq!(*held.read(now, 1, unread), db.viewer());
    }
    let opened = AoiGrant {
        chest_active: Some(true),
        ..grant(1, 9)
    };
    let now = write(&mut held, &opened, true);
    let kept = held.read(now, 1, unread);
    assert_eq!(kept.rows[kept.find((WORLD_ENTITY, 9)).unwrap()], opened);
    write(&mut held, &opened, false);
    let now = write(&mut held, &grant(3, 9), true);
    db.grants.retain(|g| g.entity_guid != 9);
    assert_eq!(*held.read(now, 1, unread), db.viewer());
    assert_eq!(kept.rows.len(), 4, "a pass keeps the list it began with");
}

#[test]
fn a_foreign_write_or_an_undo_ends_the_lists_of_viewers() {
    let db = warm();
    let mut held = ViewerLists::default();
    let empty = || List::new(std::iter::empty());
    held.read(Some(1), 1, || db.viewer());
    assert!(held.read(Some(2), 1, empty).rows.is_empty());
    held.written([Some(2), Some(3)], &grant(1, 5), true);
    // The call fails, and its undo counts as one more change.
    assert_eq!(*held.read(Some(4), 1, || db.viewer()), db.viewer());
    held.written([Some(9), Some(10)], &grant(1, 5), true);
    assert_eq!(*held.read(Some(10), 1, || db.viewer()), db.viewer());
}

#[test]
fn a_host_that_holds_no_table_gets_a_fresh_list_each_time() {
    let db = warm();
    let mut held = ViewerLists::default();
    assert_eq!(held.read(None, 1, || db.viewer()).rows.len(), 2);
    held.written([None, None], &grant(1, 5), true);
    assert!(held
        .read(None, 1, || List::new(std::iter::empty()))
        .rows
        .is_empty());
}

#[test]
fn a_delete_changes_the_subjects_revoke_order() {
    let mut db = warm();
    let before = db.subject(time(1));
    assert_eq!(before.rows, [grant(3, 1), grant(1, 1)]);
    db.grants.remove(0).changed(time(2));
    assert_eq!(db.subject(time(2)).rows, [grant(1, 1)]);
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
    let mut db = Fake::default();
    assert!(db.subject(time(0)).rows.is_empty());
    db.grants.push(grant(3, 1));
    crate::outside_writes::lyracore_forget();
    GRANTS.with_borrow_mut(|rows| rows.unwatched = Some((0, 7)));
    assert!(!can_skip_subject((0, 7), || !db
        .subject(time(1))
        .rows
        .is_empty()));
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
fn rollback_after_a_read_restores_both_directions_and_the_camera() {
    let db = warm();
    let before = db.subject(time(1));
    assert!(Rc::ptr_eq(&before, &db.subject(time(2))));
    for now in [time(2), time(2), time(-1)] {
        let empty = Fake::default();
        db.grants.iter().for_each(|g| g.changed(now));
        db.cameras.iter().for_each(|v| v.changed(now, None));
        assert!(empty.subject(now).rows.is_empty());
        assert!(empty.strip(now, 0, 0).is_empty());
        assert_eq!(db.subject(now), before);
        assert_eq!(db.strip(now, 0, 0).len(), 2);
    }
    assert_eq!(db.subject(time(-2)), before);
}

#[test]
fn a_bulk_clear_can_fail_and_its_timestamp_can_return() {
    let db = warm();
    held::forget(&ReducerContext::__dummy());
    let empty = Fake::default();
    assert!(empty.subject(time(0)).rows.is_empty());
    assert!(empty.strip(time(0), 0, 0).is_empty());
    assert_eq!(db.subject(time(-1)).rows.len(), 2);
    db.grants[2].changed(time(0));
    assert!(empty.subject(time(1)).rows.is_empty());
}

#[test]
fn an_outside_write_can_change_only_the_revoke_order() {
    let mut db = warm();
    db.grants.swap(0, 2);
    crate::outside_writes::lyracore_forget();
    assert_eq!(db.subject(time(0)).rows, [grant(1, 1), grant(3, 1)]);
}

#[test]
fn a_host_without_notifications_gets_a_fresh_read_each_time() {
    assert!(!held::host_reports());
    let mut db = Fake::default();
    assert!(db.subject(time(0)).rows.is_empty());
    db.grants.push(grant(2, 1));
    assert_eq!(db.subject(time(0)).rows.len(), 1);
}

#[test]
fn evicting_a_write_does_not_keep_a_read_that_rolls_back() {
    let db = warm();
    for guid in 1..=MAX_KEYS as u64 + 1 {
        grant(1, guid).changed(time(1));
    }
    assert!(Fake::default().subject(time(1)).rows.is_empty());
    assert_eq!(db.subject(time(2)).rows.len(), 2);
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
    let objects = List::new([lift, chest.clone()].into_iter());
    let mut seen = Seen::nothing(&objects);
    seen.keep_elevators();
    assert_eq!(seen.all(), BTreeSet::from([(GAME_OBJECT, 2)]));
    assert_eq!(seen.gone().collect::<Vec<_>>(), [&chest]);
    assert!(seen.new.is_empty());
}

#[test]
fn a_pass_names_what_is_new_and_what_is_gone() {
    let rows = [grant(9, 1), grant(3, 1), grant(5, 1)];
    let list = List::<u64>::new(rows.clone().into_iter());
    let mut seen = Seen::nothing(&list);
    // A pass can name one key twice. That must not hide a Grant that is gone.
    for viewer in [3, 3, 8, 7, 8] {
        seen.add(viewer);
    }
    let gone: Vec<_> = seen.gone().collect();
    assert_eq!(gone, [&rows[0], &rows[2]], "in the order of the index");
    assert_eq!(seen.all(), BTreeSet::from([3, 7, 8]));
    assert_eq!(seen.new, BTreeSet::from([7, 8]));
}

#[test]
fn a_write_that_this_instance_did_not_make_drops_every_settled_pass() {
    let settled = Settled {
        eye: (0., 0.),
        radius: 0.4,
        clock: 1,
        unmasked: None,
    };
    let mut held = ViewerLists::default();
    held.settle(Some(5), 1, settled);
    // A Grant of this instance moves the revision, and a failed call or an edit by SQL moves it on.
    held.written([Some(5), Some(6)], &grant(1, 2), true);
    assert_eq!(held.take_settled(Some(6), 1), Some(settled));
    held.settle(Some(6), 1, settled);
    assert_eq!(held.take_settled(Some(7), 1), None);
}

#[test]
fn a_step_keeps_units_and_objects_and_asks_about_the_rest() {
    let of = |layer, subject| AoiGrant {
        layer,
        ..grant(1, subject)
    };
    let list = List::new(
        [
            of(WORLD_ENTITY, 2),
            of(GAME_OBJECT, 3),
            of(CORPSE, 4),
            of(DYNAMIC_OBJECT, 5),
        ]
        .into_iter(),
    );
    let mut seen = Seen::units_and_objects_of(&list);
    let gone = |seen: &Seen<_>| seen.gone().map(|g| g.entity_guid).collect::<Vec<_>>();
    assert_eq!(gone(&seen), [4, 5]);
    seen.set((GAME_OBJECT, 3), false);
    seen.set((CORPSE, 4), true);
    assert_eq!(gone(&seen), [3, 5]);
}
