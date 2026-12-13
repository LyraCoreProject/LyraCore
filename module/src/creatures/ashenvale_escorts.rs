//! Freedom to Ruul and Supplies to Auberdine (vMaNGOS ashenvale.cpp).
use super::{
    eventai::{mobility::SummonDespawn, RelayFlagOperation},
    ignatz::{game_ignatz_escort, say_to, IgnatzEscort, Route},
    presentation::{apply_relay_stand_state, apply_relay_unit_flags},
    SummonLocation,
};
use crate::{encounter::dungeons::dialogue::say_by_guid, WorldEntity};
use lyracore_shared::{constants::unit_flags::IMMUNE_TO_NPC, guid};
use spacetimedb::ReducerContext;
use std::f32::consts::{FRAC_PI_3, FRAC_PI_4};

pub(super) const RUUL: u32 = 12818;
pub(super) const FEERO: u32 = 4484;
const FREEDOM: u32 = 6482;
const SUPPLIES: u32 = 976;
const BEAR_AURA: u32 = 20514;
const ASSASSIN: u32 = 3879;
const SCOUT: u32 = 3893;
const ALIGAR: u32 = 3898;
const BALIZAR: u32 = 3899;
const CAEDAKAR: u32 = 3900;

// Both script_waypoint paths start at zero. Waits follow arrival.
const RUUL_PATH: Route = &[
    ((3347.25, -694.701, 159.926), 0),
    ((3341.53, -694.726, 161.125), 4000),
    ((3338.35, -686.088, 163.444), 0),
    ((3352.74, -677.722, 162.316), 0),
    ((3370.29, -669.367, 160.751), 0),
    ((3381.48, -659.449, 162.545), 0),
    ((3389.55, -648.5, 163.652), 0),
    ((3396.65, -641.509, 164.216), 0),
    ((3410.5, -634.3, 165.773), 0),
    ((3418.46, -631.792, 166.478), 0),
    ((3429.5, -631.589, 166.921), 0),
    ((3434.95, -629.245, 168.334), 0),
    ((3438.93, -618.503, 171.503), 0),
    ((3444.22, -609.294, 173.078), 1000),
    ((3460.51, -593.794, 174.342), 0),
    ((3480.28, -578.21, 176.652), 0),
    ((3492.91, -562.335, 181.396), 0),
    ((3495.23, -550.978, 184.652), 0),
    ((3496.25, -529.194, 188.172), 0),
    ((3497.62, -510.411, 188.345), 1000),
    ((3498.5, -497.788, 185.806), 0),
    ((3484.22, -489.718, 182.39), 4000),
    ((3388.87, -436.21, 151.419), 0),
    ((3330.16, -451.637, 151.683), 0),
    ((3284.42, -517.906, 154.202), 0),
    ((3232.97, -518.482, 147.866), 10000),
];

const FEERO_PATH: Route = &[
    ((3178.57, 188.52, 4.27), 0),
    ((3189.82, 198.56, 5.62), 0),
    ((3215.21, 185.78, 6.43), 0),
    ((3224.05, 183.08, 6.74), 0),
    ((3228.11, 194.97, 7.51), 0),
    ((3225.33, 201.78, 7.25), 0),
    ((3233.33, 226.88, 10.18), 0),
    ((3274.12, 225.83, 10.72), 0),
    ((3321.63, 209.82, 12.36), 0),
    ((3369.66, 226.21, 11.69), 0),
    ((3402.35, 227.2, 9.48), 0),
    ((3441.92, 224.75, 10.85), 0),
    ((3453.87, 220.31, 12.52), 0),
    ((3472.51, 213.68, 13.26), 0),
    ((3515.49, 212.96, 9.76), 5000),
    ((3516.21, 212.84, 9.52), 20000),
    ((3548.22, 217.12, 7.34), 0),
    ((3567.57, 219.43, 5.22), 0),
    ((3659.85, 209.68, 2.27), 0),
    ((3734.9, 177.64, 6.75), 0),
    ((3760.24, 162.51, 7.49), 5000),
    ((3761.58, 161.14, 7.37), 20000),
    ((3801.17, 129.87, 9.38), 0),
    ((3815.53, 118.53, 10.14), 0),
    ((3894.58, 44.88, 15.49), 0),
    ((3972.83, 0.42, 17.34), 0),
    ((4026.41, -7.63, 16.77), 0),
    ((4086.24, 12.32, 16.12), 0),
    ((4158.79, 50.67, 25.86), 0),
    ((4223.48, 99.52, 35.47), 5000),
    ((4224.28, 100.02, 35.49), 10000),
    ((4243.45, 117.44, 38.83), 0),
    ((4264.18, 134.22, 42.96), 0),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    match (entry, quest) {
        (RUUL, FREEDOM) => Some((RUUL_PATH, 33)),
        (FEERO, SUPPLIES) => Some((FEERO_PATH, 10)),
        _ => None,
    }
}

pub(super) fn spawn(ctx: &ReducerContext, actor: u64) {
    let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Add);
}

pub(super) fn start(ctx: &ReducerContext, unit: &WorldEntity, player: u64) {
    match unit.entry {
        RUUL => {
            // Ruul's template already supplies the bear aura at spawn.
            let _ = apply_relay_stand_state(ctx, unit.guid, 0);
        }
        FEERO => {
            say_to(ctx, unit.guid, 1292, player);
            let _ =
                apply_relay_unit_flags(ctx, unit.guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
        }
        _ => {}
    }
}

type Spawn = (u32, f32, f32, f32, f32);

#[allow(clippy::excessive_precision)]
const FIRST: &[Spawn] = &[
    (3922, 3449.218018, -587.825073, 174.978867, 4.714445),
    (3921, 3446.384521, -587.830872, 175.186279, 4.714445),
    (3926, 3444.218994, -587.835327, 175.380600, 4.714445),
];
#[allow(clippy::excessive_precision)]
const SECOND: &[Spawn] = &[
    (3922, 3508.344482, -492.024261, 186.929031, 4.145029),
    (3921, 3506.265625, -490.531006, 186.740128, 4.239277),
    (3926, 3503.682373, -489.393799, 186.629684, 4.349232),
];
const ELITES: &[Spawn] = &[
    (BALIZAR, 4243.12, 108.22, 38.12, 3.62),
    (ALIGAR, 4240.95, 114.04, 38.35, 3.56),
    (CAEDAKAR, 4235.78, 118.09, 38.08, 4.12),
];

#[derive(Debug, PartialEq)]
enum Cue {
    Furbolgs(&'static [Spawn]),
    Assassins,
    Scouts,
    Elites,
    Credit,
}

fn arrival(entry: u32, point: u8) -> Option<Cue> {
    match (entry, point) {
        (RUUL, 13) => Some(Cue::Furbolgs(FIRST)),
        (RUUL, 19) => Some(Cue::Furbolgs(SECOND)),
        (FEERO, 14) => Some(Cue::Assassins),
        (FEERO, 20) => Some(Cue::Scouts),
        (FEERO, 29) => Some(Cue::Elites),
        (RUUL, 25) | (FEERO, 30) => Some(Cue::Credit),
        _ => None,
    }
}

// GetNearPoint uses absolute angles and adds Feero's own radius.
fn formation(entry: u32, radius: f32) -> impl Iterator<Item = (f32, f32)> {
    let (count, distance, angle, step) = match entry {
        ASSASSIN => (4, 30., 1.25, FRAC_PI_4),
        SCOUT => (3, 15., 0.95, FRAC_PI_3),
        _ => unreachable!(),
    };
    (0..count).map(move |i| {
        let (sin, cos) = (angle - step * i as f32).sin_cos();
        ((distance + radius) * cos, (distance + radius) * sin)
    })
}

fn summon(ctx: &ReducerContext, unit: &WorldEntity, row: &mut IgnatzEscort, spawn: Spawn) {
    let (entry, x, y, z, orientation) = spawn;
    let location = SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: if unit.entry == RUUL { 25_000 } else { 20_000 },
        despawn: SummonDespawn::TimedOrDead,
    };
    let guid = match super::place_temporary_summon(ctx, unit, entry, location) {
        Ok(guid) => guid,
        Err(error) => {
            spacetimedb::log::warn!("Ashenvale escort ambusher {entry}: {error}");
            return;
        }
    };
    let target = if unit.entry == RUUL {
        unit.guid
    } else {
        match entry {
            SCOUT if row.remaining_summons == 1 => say_to(ctx, guid, 1309, unit.guid),
            BALIZAR => {
                say_by_guid(ctx, guid, 1313);
                row.summons = Some(vec![guid]);
            }
            _ => {}
        }
        row.remaining_summons += 1;
        row.player
    };
    crate::combat::arm_creature_engagement(ctx, guid, target, false);
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, row: &mut IgnatzEscort, point: u8) {
    match arrival(unit.entry, point) {
        Some(Cue::Furbolgs(wave)) => {
            for &spawn in wave {
                summon(ctx, unit, row, spawn);
            }
        }
        Some(cue @ (Cue::Assassins | Cue::Scouts)) => {
            let (entry, line) = if cue == Cue::Assassins {
                (ASSASSIN, 1372)
            } else {
                (SCOUT, 1373)
            };
            say_by_guid(ctx, unit.guid, line);
            let at = crate::world::position(ctx, unit);
            for (dx, dy) in formation(entry, crate::combat::reach::bounding_radius(ctx, unit)) {
                let (x, y) = (at.x + dx, at.y + dy);
                let z = crate::terrain::snap_z(ctx, unit.map_id, unit.instance_id, x, y, at.z);
                summon(ctx, unit, row, (entry, x, y, z, 0.));
            }
        }
        Some(Cue::Elites) => {
            say_by_guid(ctx, unit.guid, 1374);
            for &spawn in ELITES {
                summon(ctx, unit, row, spawn);
            }
        }
        Some(Cue::Credit) => {
            if unit.entry == RUUL {
                crate::spell::strip_spell_auras(ctx, unit.guid, &[BEAR_AURA]);
                say_by_guid(ctx, unit.guid, 8265);
            }
            crate::quest::group_event_happened(ctx, row.player, unit, row.quest);
        }
        None => {}
    }
}

fn feero(ctx: &ReducerContext, actor: u64) -> Option<IgnatzEscort> {
    ctx.db
        .game_ignatz_escort()
        .actor()
        .find(actor)
        .filter(|row| row.quest == SUPPLIES && row.life == super::current_life_seq(ctx, actor))
}

// Only the first attack from this escort's Balizar gets a reply. The packed
// template check keeps unrelated damage off the escort index.
crate::game_hook!(on_damage_taken, fn feero_attacked(ctx, payload) {
    if guid::low(payload.attacker_guid) >> 24 != u64::from(BALIZAR) {
        return;
    }
    let Some(mut row) = feero(ctx, payload.target_guid) else {
        return;
    };
    if row.summons.as_deref() == Some(&[payload.attacker_guid][..]) {
        row.summons = None;
        ctx.db.game_ignatz_escort().scheduled_id().update(row);
        say_by_guid(ctx, payload.target_guid, 1499);
    }
});

fn death(remaining: &mut u8, entry: u32) -> Option<u32> {
    let line = match entry {
        ASSASSIN => 1294,
        SCOUT => 1310,
        ALIGAR | BALIZAR | CAEDAKAR => 1315,
        _ => return None,
    };
    *remaining = remaining.checked_sub(1)?;
    (*remaining == 0).then_some(line)
}

// The count spans waves. Timed despawns never count as deaths.
pub(super) fn summon_died(ctx: &ReducerContext, actor: u64, entry: u32) {
    let Some(mut row) = feero(ctx, actor).filter(|row| row.remaining_summons > 0) else {
        return;
    };
    if let Some(line) = death(&mut row.remaining_summons, entry) {
        say_by_guid(ctx, actor, line);
    }
    ctx.db.game_ignatz_escort().scheduled_id().update(row);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues(entry: u32, path: Route) -> Vec<(usize, Cue, u32)> {
        path.iter()
            .enumerate()
            .filter_map(|(i, &(_, wait))| arrival(entry, i as u8).map(|cue| (i, cue, wait)))
            .collect()
    }

    #[test]
    fn ruul_faces_two_furbolg_trios_before_credit_at_25() {
        assert!(route(12818, 976).is_none());
        let (path, faction) = route(12818, 6482).unwrap();
        assert_eq!((path.len(), faction), (26, 33));
        assert_eq!(
            cues(RUUL, path),
            [
                (13, Cue::Furbolgs(FIRST), 1000),
                (19, Cue::Furbolgs(SECOND), 1000),
                (25, Cue::Credit, 10000),
            ]
        );
        for wave in [FIRST, SECOND] {
            assert_eq!(
                wave.iter().map(|s| s.0).collect::<Vec<_>>(),
                [3922, 3921, 3926]
            );
        }
        assert_eq!(path[25].0, (3232.97, -518.482, 147.866));
    }

    #[test]
    fn feero_credits_at_30_then_runs_two_more_legs() {
        assert!(route(4484, 6482).is_none());
        let (path, faction) = route(4484, 976).unwrap();
        assert_eq!((path.len(), faction), (33, 10));
        assert_eq!(
            cues(FEERO, path),
            [
                (14, Cue::Assassins, 5000),
                (20, Cue::Scouts, 5000),
                (29, Cue::Elites, 5000),
                (30, Cue::Credit, 10000),
            ]
        );
        assert_eq!((path[15].1, path[21].1), (20000, 20000));
        assert_eq!(path[32].0, (4264.18, 134.22, 42.96));
    }

    #[test]
    fn feero_uses_absolute_angles_and_adds_his_radius_to_each_wave() {
        for (entry, count, radius, start, step) in [
            (3879, 4, 30.5, 1.25, FRAC_PI_4),
            (3893, 3, 15.5, 0.95, FRAC_PI_3),
        ] {
            let offsets = formation(entry, 0.5).collect::<Vec<_>>();
            assert_eq!(offsets.len(), count);
            for (i, (x, y)) in offsets.into_iter().enumerate() {
                assert!((x.hypot(y) - radius).abs() < 0.00001);
                assert!((y.atan2(x) - (start - step * i as f32)).abs() < 0.00001);
            }
        }
        assert_eq!(
            ELITES.iter().map(|s| s.0).collect::<Vec<_>>(),
            [3899, 3898, 3900]
        );
    }

    #[test]
    fn feero_speaks_only_on_the_last_ambusher_death() {
        for (entry, count, line) in [
            (3879, 4, 1294),
            (3893, 3, 1310),
            (3898, 3, 1315),
            (3899, 3, 1315),
            (3900, 3, 1315),
        ] {
            let mut remaining = count;
            assert_eq!(death(&mut remaining, 3922), None);
            for _ in 1..count {
                assert_eq!(death(&mut remaining, entry), None);
            }
            assert_eq!(death(&mut remaining, entry), Some(line));
            assert_eq!(death(&mut remaining, entry), None);
        }
    }
}
