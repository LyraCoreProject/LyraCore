//! vMaNGOS d9173eca go_stratholme_postbox (stratholme.cpp) and TYPE_POSTMASTER in
//! instance_stratholme.cpp. Each opened postbox brings three Undead Postmen. The second
//! opening readies Postmaster Malown and the third summons him.
use super::*;
use crate::creatures::eventai::mobility::{self, SummonDespawn};
use crate::creatures::SummonLocation;
use crate::encounter::EncounterSignal;
use spacetimedb::rand::Rng;

const MAP: u32 = 329;
const POSTMASTER: u32 = key(MAP, 9);
// The SPECIAL encounter state of the vmangos instance scripts.
const SPECIAL: u8 = 4;
const POSTMAN: u32 = 11142;
const SUMMON_POSTMASTER: u32 = 24627;
const POSTMAN_SPREAD: f32 = 6.0;

// instance_stratholme::SetData(TYPE_BARON). The death hook in
// instance::stratholme handles Ysida and the timed rescue separately.
fn baron_gates(signal: EncounterSignal, mut set: impl FnMut(u32, bool)) {
    let open = match signal {
        EncounterSignal::Begin => false,
        EncounterSignal::Fail | EncounterSignal::Complete => true,
        _ => return,
    };
    for entry in [175405, 175796, 175374] {
        set(entry, open);
    }
}

pub(crate) fn baron(ctx: &ReducerContext, source: &WorldEntity, signal: EncounterSignal) {
    baron_gates(signal, |entry, open| set_object(ctx, source, entry, open));
}

const UNFORGIVEN: u32 = key(MAP, 10);
const AMBUSH: [(u32, [f32; 4]); 5] = [
    (10516, [3719.82, -3426.25, 131.844, 3.3412]),
    (10387, [3715.85, -3428.25, 131.442, 3.57792]),
    (10387, [3714.14, -3423.75, 131.673, 3.61283]),
    (10387, [3721.93, -3429.88, 131.844, 3.33358]),
    (10387, [3718.09, -3432.27, 131.306, 4.3381]),
];

fn in_ambush(x: f32, y: f32, z: f32) -> bool {
    (x - 3712.607).powi(2) + (y + 3429.338).powi(2) + (z - 131.001).powi(2) < 100.
}

pub(crate) fn check_ambush(ctx: &ReducerContext, scope: &crate::creatures::TickScope) {
    for instance in crate::instance::runs_of_map(ctx, MAP) {
        if !scope.owns(instance, instance)
            || get_encounter_state(ctx, instance, UNFORGIVEN)
                != crate::encounter::ENCOUNTER_NOT_STARTED
            || !crate::instance::run_is_live(ctx, instance, MAP)
        {
            continue;
        }
        if !crate::helpers::area_candidates(ctx, MAP, instance, 3712.607, -3429.338, 10.)
            .into_iter()
            .any(|u| {
                if !u.is_player()
                    || u.dead
                    || u.godmode
                    || !crate::combat::targetable_by((0, false), (u.unit_flags, true))
                {
                    return false;
                }
                let at = crate::world::position(ctx, &u);
                in_ambush(at.x, at.y, at.z)
            })
        {
            continue;
        }
        upsert_state_row(ctx, instance, UNFORGIVEN, ENCOUNTER_DONE, 0);
        for (entry, [x, y, z, orientation]) in AMBUSH {
            if let Err(error) = mobility::place_delayed_summon(
                ctx,
                0,
                MAP,
                instance,
                entry,
                SummonLocation {
                    x,
                    y,
                    z,
                    orientation,
                    lifetime_ms: 3_600_000,
                    despawn: SummonDespawn::WithCorpse,
                },
            ) {
                spacetimedb::log::warn!("Unforgiven ambush {entry} in {instance}: {error}");
            }
        }
    }
}

fn postbox(entry: u32) -> bool {
    matches!(entry, 176346 | 176349..=176353)
}

/// What one opening does: the next state, the stored count and whether Malown comes.
/// Every opening that does anything also brings postmen. A finished run ignores them.
fn opening(state: u8, opened: u32) -> Option<(u8, u32, bool)> {
    match state {
        ENCOUNTER_DONE => None,
        SPECIAL => Some((ENCOUNTER_DONE, opened, true)),
        _ => {
            let opened = opened + 1;
            Some((
                if opened == 2 {
                    SPECIAL
                } else {
                    ENCOUNTER_IN_PROGRESS
                },
                opened,
                false,
            ))
        }
    }
}

/// GOOpen: the opener's lock spell has just used the postbox.
pub(crate) fn opened(ctx: &ReducerContext, opener: u64, entry: u32) {
    if !postbox(entry) {
        return;
    }
    let Some(player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(opener)
        .filter(|u| u.is_player() && u.map_id == MAP && u.instance_id != 0)
    else {
        return;
    };
    let instance = player.instance_id;
    if !crate::instance::run_is_live(ctx, instance, MAP) {
        return;
    }
    let state = get_encounter_state(ctx, instance, POSTMASTER);
    let opened = crate::encounter::get_encounter_data(ctx, instance, POSTMASTER);
    let Some((state, opened, malown)) = opening(state, opened) else {
        return;
    };
    if malown {
        if let Err(error) = crate::spell::cast_triggered(
            ctx,
            player.guid,
            SUMMON_POSTMASTER,
            player.level as u8,
            player.guid,
        ) {
            spacetimedb::log::warn!("Postmaster Malown in instance {instance}: {error}");
        }
    }
    upsert_state_row(ctx, instance, POSTMASTER, state, opened);
    let at = crate::world::position(ctx, &player);
    for _ in 0..3 {
        let angle = ctx.rng().gen_range(0.0..std::f32::consts::TAU);
        let distance = ctx.rng().gen_range(0.0..=POSTMAN_SPREAD);
        let x = at.x + distance * angle.cos();
        let y = at.y + distance * angle.sin();
        let z = crate::terrain::snap_z(ctx, MAP, instance, x, y, at.z);
        if let Err(error) = mobility::place_temporary_summon(
            ctx,
            &player,
            POSTMAN,
            SummonLocation {
                x,
                y,
                z,
                orientation: 0.0,
                lifetime_ms: 0,
                despawn: SummonDespawn::WithCorpse,
            },
        ) {
            spacetimedb::log::warn!("Undead Postman in instance {instance}: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unforgiven_ambush_is_a_strict_sphere_with_four_phantoms() {
        assert!(in_ambush(3712.607, -3429.338, 140.99));
        assert!(!in_ambush(3722.607, -3429.338, 131.001));
        assert!(!in_ambush(3712.607, -3429.338, 142.));
        assert_eq!(
            AMBUSH.map(|(entry, _)| entry),
            [10516, 10387, 10387, 10387, 10387]
        );
    }

    #[test]
    fn baron_locks_both_ziggurats_and_the_gauntlet_until_wipe_or_kill() {
        use EncounterSignal::*;
        for (signal, open) in [(Begin, false), (Fail, true), (Complete, true)] {
            let mut changes = Vec::new();
            baron_gates(signal, |entry, state| changes.push((entry, state)));
            assert_eq!(changes, [(175405, open), (175796, open), (175374, open)]);
        }
        baron_gates(Reset, |_, _| panic!());
    }

    #[test]
    fn the_third_postbox_summons_malown_and_later_ones_do_nothing() {
        let mut state = crate::encounter::ENCOUNTER_NOT_STARTED;
        let mut opened = 0;
        let mut summons = Vec::new();
        for _ in 0..5 {
            match opening(state, opened) {
                Some((next, count, malown)) => {
                    summons.push(malown);
                    (state, opened) = (next, count);
                }
                None => summons.push(false),
            }
        }
        assert_eq!(summons, [false, false, true, false, false]);
        assert_eq!((state, opened), (ENCOUNTER_DONE, 2));
        assert_eq!(opening(ENCOUNTER_IN_PROGRESS, 1), Some((SPECIAL, 2, false)));
        assert_eq!(opening(SPECIAL, 2), Some((ENCOUNTER_DONE, 2, true)));
        assert_eq!(opening(ENCOUNTER_DONE, 2), None);
        for entry in [176346, 176349, 176350, 176351, 176352, 176353] {
            assert!(postbox(entry));
        }
        // 176348 has no go_stratholme_postbox script.
        assert!(!postbox(176348));
        assert_eq!(POSTMASTER, key(329, 9));
        assert_ne!(POSTMASTER, key(329, 6));
    }
}
