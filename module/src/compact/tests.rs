use std::collections::BTreeSet;

use super::*;
use crate::helpers::tests::entity;

mod random;

const GUID: u64 = 0xF130_0000_0000_0007;

fn unit(guid: u64, instance: u64, x: f32) -> WorldEntity {
    WorldEntity {
        x,
        ..entity(guid, 0, instance, 0, 0)
    }
}

fn leg(guid: u64, from: f32, to: f32) -> CreatureSpline {
    CreatureSpline {
        dur_ms: 1_000,
        sx: from,
        dx: to,
        ..CreatureSpline::blank(guid)
    }
}

fn stand(world: &World, guid: u64) -> Option<(u32, Stand)> {
    let body = world.bodies[*world.numbers.get(&guid)? as usize];
    let stand = world.lanes.get(world.run(body.place, &body)?, body.slot);
    assert_eq!(stand.word.number(), world.numbers[&guid]);
    Some((body.block, stand))
}

/// As after a reader has read the other rows of each unit.
fn settled(world: &mut World) {
    for number in std::mem::take(&mut world.stale) {
        world.bodies[number as usize].state &= !Body::STALE;
        world.let_go(number);
    }
}

fn assert_empty(world: &World) {
    assert!(world.numbers.is_empty() && world.place_at.is_empty());
}

#[test]
fn a_unit_stands_in_the_block_of_its_row() {
    let mut world = World::default();
    let rows = [10., 90., 210.].map(|x| unit(GUID, 0, x));
    world.unit_written(None, Some(&rows[0]));
    let other = unit(GUID + 1, 0, 20.);
    world.unit_written(None, Some(&other));
    for step in rows.windows(2) {
        world.unit_written(Some(&step[0]), Some(&step[1]));
        let (block, stand) = stand(&world, GUID).unwrap();
        assert_eq!((block, stand.x), (block_at(step[1].x, 0.), step[1].x));
    }
    assert_eq!(stand(&world, GUID + 1).unwrap().1.x, 20.);
}

#[test]
fn a_unit_on_a_leg_stands_in_its_middle_until_the_leg_ends() {
    let mut world = World::default();
    let (row, leg) = (unit(GUID, 0, 40.), leg(GUID, 40., 60.));
    world.unit_written(None, Some(&row));
    world.leg_written(None, Some(&leg));
    let (_, walking) = stand(&world, GUID).unwrap();
    assert_eq!((walking.x, walking.word.reach_yd()), (50., 10.));
    assert!(walking.word.is(Word::WALKS));
    world.leg_written(Some(&leg), None);
    let (_, standing) = stand(&world, GUID).unwrap();
    assert_eq!((standing.x, standing.word.reach_yd()), (40., 0.));
}

#[test]
fn a_leg_counts_from_where_the_row_says_too() {
    let mut world = World::default();
    let (row, leg) = (unit(GUID, 0, 44.), leg(GUID, 20., 40.));
    world.unit_written(None, Some(&row));
    world.leg_written(None, Some(&leg));
    assert_eq!(stand(&world, GUID).unwrap().1.word.reach_yd(), 14.);
}

#[test]
fn a_long_leg_stands_in_the_wide_block_and_a_very_long_one_is_never_near_nor_far() {
    let mut world = World::default();
    let row = unit(GUID, 0, 0.);
    let legs = [100., 200.].map(|to| leg(GUID, 0., to));
    world.unit_written(None, Some(&row));
    world.leg_written(None, Some(&legs[0]));
    let (block, long) = stand(&world, GUID).unwrap();
    assert_eq!((block, long.x, long.word.reach_yd()), (WIDE, 50., 50.));
    world.leg_written(Some(&legs[0]), Some(&legs[1]));
    let (block, longer) = stand(&world, GUID).unwrap();
    assert!(block == WIDE && longer.x.is_nan() && longer.y.is_nan());
}

#[test]
fn an_undone_call_leaves_what_was_there_before() {
    let mut world = World::default();
    let (row, moved) = (unit(GUID, 0, 0.), unit(GUID, 3, 300.));
    let (leg, summoned) = (leg(GUID, 300., 310.), unit(GUID + 1, 3, 0.));
    world.unit_written(None, Some(&row));
    settled(&mut world);
    let before = (world.bodies[0], stand(&world, GUID));
    world.unit_written(Some(&row), Some(&moved));
    world.leg_written(None, Some(&leg));
    world.unit_written(None, Some(&summoned));
    world.unit_written(Some(&summoned), None);
    world.unit_written(None, Some(&summoned));
    // The store undoes table by table.
    world.unit_written(Some(&moved), Some(&row));
    world.unit_written(Some(&summoned), None);
    world.leg_written(Some(&leg), None);
    settled(&mut world);
    let after = world.bodies[world.numbers[&GUID] as usize];
    assert_eq!(world.numbers.len(), 1);
    assert_eq!(stand(&world, GUID), before.1);
    let unnumbered = |body: Body| Body {
        place: 0,
        block: 0,
        slot: 0,
        ..body
    };
    assert_eq!(unnumbered(after), unnumbered(before.0));
}

#[test]
fn nothing_is_left_of_an_instance_that_closed() {
    let mut world = World::default();
    let units: Vec<_> = (0..50).map(|n| unit(GUID + n, 9, 7. * n as f32)).collect();
    let leg = leg(GUID, 0., 10.);
    world.leg_written(None, Some(&leg));
    for unit in &units {
        world.unit_written(None, Some(unit));
    }
    settled(&mut world);
    for unit in &units {
        world.unit_written(Some(unit), None);
    }
    world.leg_written(Some(&leg), None);
    assert_empty(&world);
    let bodies = world.bodies.len();
    for unit in &units {
        world.unit_written(None, Some(unit));
    }
    assert_eq!(world.bodies.len(), bodies, "the numbers are used again");
}

#[test]
fn a_guid_that_comes_back_is_read_again() {
    let mut world = World::default();
    let row = unit(GUID, 0, 0.);
    world.unit_written(None, Some(&row));
    world.bodies[0].state |= Body::VEILED;
    settled(&mut world);
    world.unit_written(Some(&row), None);
    assert_empty(&world);
    world.unit_written(None, Some(&row));
    assert_eq!(world.stale, [0]);
    assert!(!world.bodies[0].is(Body::VEILED));
}

#[test]
fn a_straight_leg_takes_its_unit_where_the_rows_say() {
    let row = unit(GUID, 0, 40.);
    let bent = CreatureSpline {
        path: Some(crate::creatures::tick::CreaturePath {
            points: vec![crate::creatures::tick::CreaturePathPoint {
                x: 50.,
                y: 9.,
                z: 0.,
            }],
            navigation: crate::nav::NavigationInputs {
                imported_revision: None,
                navigation_enabled: false,
                collision_enabled: false,
                coverage_enabled: false,
                static_generation: None,
                coverage_generation: None,
            },
        }),
        ..leg(GUID, 40., 60.3)
    };
    let at = |row: &WorldEntity, leg: &CreatureSpline, now_micros| {
        let mut world = World::default();
        world.unit_written(None, Some(row));
        world.leg_written(None, Some(leg));
        let body = world.bodies[world.numbers[&GUID] as usize];
        world.legs[body.leg as usize].at(&body, now_micros)
    };
    let straight = leg(GUID, 40., 60.3);
    for now_micros in [0, 1, 333_333, 999_999, 1_000_000, 7_000_000] {
        let live = crate::world::position_on_leg(&row, Some(&straight), now_micros);
        assert_eq!(at(&row, &straight, now_micros), Some((live.x, live.y)));
        assert_eq!(at(&row, &bent, now_micros), None);
        assert_eq!(at(&unit(GUID, 3, 40.), &straight, now_micros), None);
    }
}

#[test]
fn only_its_leg_is_left_of_a_unit_that_is_gone() {
    let mut world = World::default();
    let row = unit(GUID, 0, 10.);
    world.unit_written(None, Some(&row));
    world.leg_written(None, Some(&leg(GUID, 10., 20.)));
    settled(&mut world);
    world.unit_written(Some(&row), None);
    let body = world.bodies[world.numbers[&GUID] as usize];
    let gone = Body {
        slot: body.slot,
        leg: body.leg,
        ..Body::new(GUID)
    };
    assert_eq!(body, gone);
    assert_ne!(body.leg, NONE);
}

#[test]
fn a_unit_asleep_stands_nowhere() {
    let mut world = World::default();
    let row = unit(GUID, 0, 0.);
    let mut asleep = unit(GUID, 0, 0.);
    asleep.sleep_in(crate::world::SLEEPING_LEADER);
    world.unit_written(None, Some(&row));
    world.unit_written(Some(&row), Some(&asleep));
    assert_eq!(stand(&world, GUID), None);
    world.unit_written(Some(&asleep), Some(&row));
    assert!(stand(&world, GUID).is_some());
}

fn edges(from: f32, to: f32) -> lanes::Edges {
    lanes::Edges {
        from: (from, 0.),
        to: (to, 0.),
        near: 100.,
        far: 101.,
        since: passes::now(),
    }
}

fn met(from: f32, to: f32, instance: u64) -> Vec<u64> {
    let edges = edges(from, to);
    let mut guids = Vec::new();
    scan::around((0, instance), edges, edges, |body, _| guids.push(body.guid));
    guids.sort_unstable();
    guids
}

#[test]
fn a_scan_meets_what_is_near_an_edge_in_every_block_of_its_own_map() {
    let mut world = World::default();
    let stands = [-150., -101., -40., 0., 60., 101., 150.];
    for (n, x) in stands.into_iter().enumerate() {
        world.unit_written(None, Some(&unit(GUID + n as u64, 0, x)));
    }
    world.unit_written(None, Some(&unit(GUID + 20, 5, 101.)));
    WORLD.set(Some(world));
    assert_eq!(met(0., 0.5, 0), [GUID + 1, GUID + 5]);
    assert_eq!(met(0., 0.5, 5), [GUID + 20]);
    assert!(met(0., 0.5, 6).is_empty());
    // The step to 50 yards loses one and finds one.
    assert_eq!(met(0., 50., 0), [GUID + 1, GUID + 5, GUID + 6]);
}

#[test]
fn a_scan_meets_a_long_leg_and_a_unit_with_its_own_range() {
    let mut world = World::default();
    let (walker, long) = (unit(GUID, 0, 130.), leg(GUID, 130., 60.));
    let far = WorldEntity {
        visibility_milliyards: 400_000,
        ..unit(GUID + 1, 0, 300.)
    };
    world.unit_written(None, Some(&walker));
    world.leg_written(None, Some(&long));
    world.unit_written(None, Some(&far));
    WORLD.set(Some(world));
    assert_eq!(met(0., 0.5, 0), [GUID, GUID + 1]);
    assert!(met(-500., -500.5, 0).is_empty());
}

/// What the first scan after `change` finds of units that stood near the eye before.
fn found_after(units: &[WorldEntity], change: impl FnOnce(&mut World)) -> (Vec<u64>, Vec<u64>) {
    let mut world = World::default();
    for unit in units {
        world.unit_written(None, Some(unit));
    }
    WORLD.set(Some(world));
    let step = edges(0., 5.);
    with(change);
    let mut met = Vec::new();
    let gone = scan::around((0, 0), step, step.never_near(), |body, _| {
        met.push(body.guid)
    });
    (met, gone.into_iter().map(|(_, guid)| guid).collect())
}

#[test]
fn a_block_knows_the_sides_it_was_made_of() {
    for sides in [(0, 0), (7, 8), (8, 7), (170, 171), (343, 343)] {
        assert_eq!(sides_of(block_of(sides.0, sides.1)), sides);
    }
}

#[test]
fn a_scan_names_a_corpse_that_is_gone_by_its_own_layer() {
    let mut world = World::default();
    for guid in [GUID, GUID + 1] {
        world.add_thing(guid, (0, 0), |body| Body {
            x: 20.,
            state: Body::EXISTS | Body::OBJECT | Body::CORPSE,
            ..body
        });
    }
    let number = world.numbers[&GUID];
    WORLD.set(Some(world));
    let step = edges(0., 5.);
    with(|world| world.put(number, None));
    let gone = scan::around((0, 0), step, step, |_, _| {});
    assert_eq!(gone, [(crate::aoi::CORPSE, GUID)]);
}

#[test]
fn a_scan_meets_a_unit_that_was_near_and_is_now_far_away() {
    let near = unit(GUID, 0, 20.);
    let (met, _) = found_after(std::slice::from_ref(&near), |world| {
        // A teleport writes the unit before it ends the leg.
        let leg = leg(GUID, 20., 30.);
        world.leg_written(None, Some(&leg));
        world.unit_written(Some(&near), Some(&unit(GUID, 0, 175.)));
        world.leg_written(Some(&leg), None);
    });
    assert!(met.contains(&GUID));
}

#[test]
fn a_scan_names_a_unit_that_was_near_and_stands_nowhere_on_the_map_now() {
    // The last one is the viewer, which stays.
    let near = [0, 1, 2].map(|n| unit(GUID + n, 0, 20.));
    let (met, gone) = found_after(&near, |world| {
        world.unit_written(Some(&near[0]), None);
        world.unit_written(Some(&near[1]), Some(&unit(GUID + 1, 3, 20.)));
    });
    assert_eq!((met, gone), (Vec::new(), vec![GUID + 1, GUID]));
}

#[test]
fn a_body_whose_own_pass_asked_every_viewer_is_not_met_again() {
    let [near, far] = [20., 175.].map(|x| [0, 1].map(|n| unit(GUID + n, 0, x)));
    let mut world = World::default();
    near.iter()
        .for_each(|unit| world.unit_written(None, Some(unit)));
    settled(&mut world);
    WORLD.set(Some(world));
    let step = edges(0., 5.);
    with(|world| {
        for (near, far) in near.iter().zip(&far) {
            world.unit_written(Some(near), Some(far));
        }
    });
    let met = || {
        let mut met = BTreeSet::new();
        scan::around((0, 0), step, step.never_near(), |body, _| {
            met.insert(body.guid);
        });
        met
    };
    assert_eq!(met(), BTreeSet::from([GUID, GUID + 1]));
    // The first one is not the last in the list.
    scan::tested(GUID, passes::now());
    assert_eq!(met(), BTreeSet::from([GUID + 1]));
    scan::tested(GUID + 1, passes::now());
    assert!(met().is_empty());
    assert_eq!(with(|world| world.left.len()), Some(1));
}

#[test]
fn a_body_that_moved_during_its_own_pass_is_met_again() {
    let [near, far] = [20., 175.].map(|x| unit(GUID, 0, x));
    let mut world = World::default();
    world.unit_written(None, Some(&near));
    settled(&mut world);
    WORLD.set(Some(world));
    let step = edges(0., 5.);
    let began = passes::now();
    with(|world| world.unit_written(Some(&near), Some(&far)));
    scan::tested(GUID, began);
    let mut met = Vec::new();
    scan::around((0, 0), step, step.never_near(), |body, _| {
        met.push(body.guid)
    });
    assert_eq!(met, [GUID]);
}

#[test]
fn a_viewer_that_stood_too_long_cannot_leave_anything_out() {
    let rows = [20., 120.].map(|x| unit(GUID, 0, x));
    found_after(&rows[..1], |world| {
        let began = passes::now();
        world.unit_written(Some(&rows[0]), Some(&rows[1]));
        for _ in 0..MOST_LEFT / 2 {
            world.unit_written(Some(&rows[1]), Some(&rows[0]));
            world.unit_written(Some(&rows[0]), Some(&rows[1]));
        }
        assert_eq!(world.left.len(), MOST_LEFT);
        assert!(world.left_unnamed > began && world.left_unnamed < passes::now());
    });
}

#[test]
fn a_body_whose_rows_cannot_be_read_stays_in_the_list() {
    let mut world = World::default();
    world.unit_written(None, Some(&unit(GUID, 0, 0.)));
    WORLD.set(Some(world));
    let patched = || read_stale(|_| panic!("a patched rule"));
    assert!(std::panic::catch_unwind(patched).is_err());
    let read = Cell::new(0);
    read_stale(|_| read.set(read.get() + 1));
    assert_eq!(read.get(), 1);
}

#[test]
fn a_body_too_many_makes_the_copy_unfit_and_does_not_panic() {
    let mut world = World {
        bodies: vec![Body::new(0); lanes::MOST_BODIES],
        ..World::default()
    };
    world.unit_written(None, Some(&unit(GUID, 0, 0.)));
    assert!(world.full && world.numbers.is_empty());
}

#[test]
fn a_scan_meets_a_thing_by_its_own_range() {
    let mut world = World::default();
    let object = |body| Body {
        x: 300.,
        own_sight_yd: 250.,
        state: Body::EXISTS | Body::OBJECT,
        ..body
    };
    world.add_thing(GUID, (0, 0), object);
    world.add_thing(GUID + 1, (0, 0), |body| Body {
        own_sight_yd: 40.,
        ..object(body)
    });
    WORLD.set(Some(world));
    assert!(met(40., 45., 0).is_empty(), "beyond it at both ends");
    assert_eq!(met(45., 55., 0), [GUID]);
    assert!(met(60., 70., 0).is_empty(), "within it at both ends");
    assert_eq!(
        met(195., 205., 0),
        [GUID + 1],
        "the range of the map is wider"
    );
}

#[test]
fn a_body_only_walked_when_nothing_but_its_place_changed_since_the_last_pass() {
    let rows = [0., 5., 10.].map(|x| unit(GUID, 0, x));
    let only_walked = || scan::own(GUID).unwrap().only_walked;
    let write = |before: &WorldEntity, after: &WorldEntity| {
        with(|world| world.unit_written(Some(before), Some(after)));
    };
    let mut world = World::default();
    world.unit_written(None, Some(&rows[0]));
    settled(&mut world);
    WORLD.set(Some(world));
    write(&rows[0], &rows[1]);
    assert!(!only_walked(), "no pass has tested it");
    scan::tested(GUID, passes::now());
    write(&rows[1], &rows[2]);
    assert!(only_walked());
    write(&rows[2], &rows[0]);
    assert!(!only_walked(), "it moved twice");
    scan::tested(GUID, passes::now());
    let mut turned = unit(GUID, 0, 0.);
    turned.orientation = 2.;
    write(&rows[0], &turned);
    write(&turned, &rows[1]);
    assert!(only_walked(), "a turn changes no sight");
    scan::tested(GUID, passes::now());
    let mut hidden = unit(GUID, 0, 10.);
    hidden.traits |= lyracore_shared::constants::creature_traits::FRIENDLY_ONLY;
    write(&rows[1], &hidden);
    assert!(!only_walked(), "it can hide now");
}

#[test]
fn a_pass_tests_a_body_only_as_the_rows_were_when_it_began() {
    let changed = || {
        with(|world| {
            let body = world.bodies[world.numbers[&GUID] as usize];
            let run = world.run(body.place, &body).unwrap();
            world.lanes.changed(run, body.slot)
        })
        .unwrap()
    };
    let row = unit(GUID, 0, 0.);
    let mut world = World::default();
    world.unit_written(None, Some(&row));
    settled(&mut world);
    WORLD.set(Some(world));
    let began = passes::now();
    scan::tested(GUID, began);
    assert_eq!(changed(), passes::TESTED);
    with(|world| world.unit_written(Some(&row), Some(&unit(GUID, 0, 5.))));
    scan::tested(GUID, began);
    assert_ne!(changed(), passes::TESTED);
    // An Aura that nobody has read yet can hide it.
    with(|world| world.mark(GUID, 0));
    scan::tested(GUID, passes::now());
    assert_ne!(changed(), passes::TESTED);
}

#[test]
fn a_body_is_read_again_after_the_call_that_wrote_its_aura_is_undone() {
    let mut world = World::default();
    world.unit_written(None, Some(&unit(GUID, 0, 20.)));
    settled(&mut world);
    WORLD.set(Some(world));
    let stale = || with(|world| std::mem::take(&mut world.stale).len());
    read_stale(|_| {});
    saved_row_written(None, Some(GUID), 0);
    assert_eq!(stale(), Some(1));
    with(|world| world.bodies[0].state &= !Body::STALE);
    saved_row_written(None, None, 0);
    assert_eq!(stale(), Some(1));
}
