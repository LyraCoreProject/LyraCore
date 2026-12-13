//! Watcher Selkin runs out from Darkshire with Gelwin, Merant and Thayer.
use super::{game_stitches_watchman, mobility, watchmen};
use crate::creatures::patrol::{CreatureFormation, AGGRO_TOGETHER, EVADE_TOGETHER, FORMATION_MOVE};
use spacetimedb::ReducerContext;

pub(in crate::creatures) const ENTRY: u32 = 1100;

// script_waypoint 1100, indexed by point ID.
pub(super) const ROUTE: [(f32, f32, f32); 25] = [
    (-10618.2, -1185.35, 28.577),
    (-10653.7, -1192.26, 28.486),
    (-10689.5, -1186.75, 27.227),
    (-10746.6, -1152.2, 26.514),
    (-10771.4, -1127.0, 28.342),
    (-10780.4, -1105.5, 31.711),
    (-10789.7, -1069.27, 38.874),
    (-10802.8, -1037.89, 45.726),
    (-10807.5, -981.94, 55.335),
    (-10802.0, -957.14, 56.383),
    (-10794.5, -931.9, 55.991),
    (-10796.1, -912.86, 55.861),
    (-10811.0, -863.068, 55.8616),
    (-10828.9, -821.049, 56.0904),
    (-10868.6, -772.222, 55.6331),
    (-10898.4, -739.738, 55.345),
    (-10918.6, -706.129, 55.587),
    (-10934.6, -677.592, 55.604),
    (-10957.2, -648.819, 55.3365),
    (-10960.2, -628.713, 55.1653),
    (-10951.6, -602.768, 55.289),
    (-10928.4, -564.199, 54.0784),
    (-10915.6, -534.164, 53.903),
    (-10911.0, -496.998, 51.0605),
    (-10907.2, -374.86, 39.8722),
];

pub(super) fn next(point: u8) -> Option<(u8, u64)> {
    (usize::from(point) + 1 < ROUTE.len())
        .then(|| (point + 1, if point == 13 { 300_001 } else { 1 }))
}

fn slot(guid: u64, entry: u32, leader: u64) -> Option<CreatureFormation> {
    let wave = watchmen(39);
    let (_, x, y, _, facing) = *wave.iter().find(|w| w.0 == entry)?;
    let (_, lx, ly, _, _) = wave[0];
    let (distance, angle) = if entry == ENTRY {
        (0.0, 0.0)
    } else {
        // AddToFormation measures the bearing before anyone starts moving.
        (4.0, (y - ly).atan2(x - lx) - facing)
    };
    Some(CreatureFormation {
        source_guid: guid,
        leader_guid: leader,
        distance,
        angle,
        options: FORMATION_MOVE | AGGRO_TOGETHER | EVADE_TOGETHER,
        respawn_in_formation: false,
    })
}

pub(in crate::creatures) fn squad(
    ctx: &ReducerContext,
    guid: u64,
    entry: u32,
) -> Option<(CreatureFormation, Vec<u64>)> {
    let rows = ctx.db.game_stitches_watchman();
    let owner = rows.life().find(mobility::summon_life_seq(ctx, guid))?;
    let mut leader = None;
    let mut members = Vec::with_capacity(4);
    for row in rows.by_stitches().filter(owner.stitches) {
        // Dead watchmen can leave a reusable GUID behind until Stitches dies.
        if mobility::summon_life_seq(ctx, row.guid) != row.life {
            continue;
        }
        match crate::pass::unit(ctx, row.guid).map(|unit| unit.entry) {
            Some(ENTRY) => leader = Some(row.guid),
            Some(1098 | 1099 | 1101) => {}
            _ => continue,
        }
        members.push(row.guid);
    }
    Some((slot(guid, entry, leader?)?, members))
}

#[test]
fn waits_five_minutes_on_the_road_then_finishes_at_point_24() {
    assert_eq!(ROUTE[0], (-10618.2, -1185.35, 28.577));
    assert_eq!(ROUTE[13], (-10828.9, -821.049, 56.0904));
    for point in 0..24 {
        assert_eq!(
            next(point),
            Some((point + 1, if point == 13 { 300_001 } else { 1 }))
        );
    }
    assert_eq!(ROUTE[24], (-10907.2, -374.86, 39.8722));
    assert_eq!(next(24), None);
}

#[test]
fn three_watchers_keep_their_spawn_bearings_at_four_yards() {
    let wave = watchmen(39);
    assert_eq!(wave[0].0, ENTRY);
    assert_eq!(slot(1, ENTRY, 1).unwrap().distance, 0.0);
    assert!(slot(2, 1000, 1).is_none());
    for &(entry, x, y, _, facing) in &wave[1..] {
        let member = slot(2, entry, 1).unwrap();
        assert_eq!(member.leader_guid, 1);
        assert_eq!(
            member.options,
            FORMATION_MOVE | AGGRO_TOGETHER | EVADE_TOGETHER
        );
        assert_eq!(member.distance, 4.0);
        let (dx, dy) = (x - wave[0].1, y - wave[0].2);
        let (sin, cos) = (member.angle + facing).sin_cos();
        assert!((cos * dx + sin * dy - dx.hypot(dy)).abs() < 0.0001);
    }
}
