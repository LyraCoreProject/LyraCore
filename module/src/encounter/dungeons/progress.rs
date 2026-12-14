//! Bosses whose instance data follows combat, evade and death directly.
//! More involved transitions (e.g. Horsemen, Gothik) own their own fields.
use super::*;

fn binding(entry: u32) -> Option<(u32, u32)> {
    Some(match entry {
        15263 => (AQ, 0),
        15516 => (AQ, 1),
        15510 => (AQ, 2),
        15509 => (AQ, 3),
        15275 | 15276 => (AQ, 4),
        15727 | 15589 => (AQ, 5),
        15511 | 15543 | 15544 => (AQ, 6),
        15299 => (AQ, 7),
        15517 => (AQ, 8),
        15956 => (533, 0),
        15953 => (533, 1),
        15952 => (533, 2),
        15954 => (533, 3),
        16011 => (533, 5),
        16061 => (533, 6),
        15931 => (533, 10),
        15932 => (533, 11),
        15928 => (533, 12),
        15990 => (533, 14),
        15348 => (509, 0),
        15370 => (509, 3),
        15340 => (509, 4),
        15369 => (509, 5),
        15339 => (509, 6),
        14834 => (309, 9),
        11380 => (309, 11),
        10439 => (329, 4),
        10436 => (329, 1),
        10437 => (329, 2),
        10438 => (329, 3),
        10506 => (289, 7),
        5709 => (109, 9),
        5710 => (109, 6),
        11490 => (429, 4),
        12098 => (409, 0),
        12056 => (409, 1),
        12264 => (409, 2),
        11988 => (409, 3),
        12057 => (409, 4),
        11982 => (409, 5),
        12259 => (409, 6),
        12118 => (409, 7),
        11502 => (409, 9),
        _ => return None,
    })
}

pub(super) fn combat(ctx: &ReducerContext, unit: &WorldEntity, engaged: bool) {
    let Some((map, field)) = binding(unit.entry) else {
        return;
    };
    if unit.entry == 10439
        && !unit.dead
        && unit.map_id == map
        && unit.instance_id != 0
        && crate::instance::run_is_live(ctx, unit.instance_id, map)
    {
        let signal = if engaged {
            crate::encounter::EncounterSignal::Begin
        } else {
            crate::encounter::EncounterSignal::Fail
        };
        if let Err(error) = notifications::apply(
            ctx,
            unit,
            crate::encounter::EncounterBinding::StratholmeRamstein,
            signal,
        ) {
            spacetimedb::log::warn!("Ramstein combat: {error}");
        }
        return;
    }
    if map == TEMPLE && engaged {
        return;
    }
    let instance = unit.instance_id;
    if map != unit.map_id
        || instance == 0
        || unit.dead
        || !crate::instance::run_is_live(ctx, instance, map)
    {
        return;
    }
    if unit.entry == 15263
        && !ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(unit.guid)
            .is_some_and(|s| s.source_guid != 0)
    {
        return;
    }
    let id = key(map, field);
    let previous = get_encounter_state(ctx, instance, id);
    if previous == ENCOUNTER_DONE || (previous == ENCOUNTER_IN_PROGRESS) == engaged {
        return;
    }
    if unit.entry == 15990 && !engaged {
        return naxxramas::kel_thuzad::reset(ctx, unit);
    }
    let state = if engaged {
        ENCOUNTER_IN_PROGRESS
    } else {
        ENCOUNTER_FAILED
    };
    upsert_state_row(ctx, instance, id, state, 0);
    if map == AQ && field == 4 && !engaged {
        set_object(ctx, unit, 180634, true);
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    let instance = death.instance_id;
    if death.entry == 10439 && crate::instance::run_is_live(ctx, instance, 329) {
        if let Some(boss) = ctx.db.game_world_entity().guid().find(death.creature_guid) {
            if let Err(error) = notifications::apply(
                ctx,
                &boss,
                crate::encounter::EncounterBinding::StratholmeRamstein,
                crate::encounter::EncounterSignal::Complete,
            ) {
                spacetimedb::log::warn!("Ramstein in {instance}: {error}");
            }
        }
        return;
    }
    // Only the body completes C'Thun. Existing death hooks handle the true
    // Prophet (excluding images), Huhuran, Noth and Kurinnaxx.
    if matches!(death.entry, 15589 | 15263 | 15509 | 15954 | 15348 | 5710) {
        return;
    }
    let Some((map, field)) = binding(death.entry) else {
        return;
    };
    if !crate::instance::run_is_live(ctx, instance, map) {
        return;
    }
    let id = key(map, field);
    if get_encounter_state(ctx, instance, id) == ENCOUNTER_DONE {
        return;
    }
    if map == AQ && field == 6 {
        let mask = crate::encounter::get_encounter_data(ctx, instance, id)
            | match death.entry {
                15511 => 1,
                15543 => 2,
                _ => 4,
            };
        if mask != 7 {
            upsert_state_row(ctx, instance, id, ENCOUNTER_IN_PROGRESS, mask);
            return;
        }
    }
    upsert_state_row(ctx, instance, id, ENCOUNTER_DONE, 0);
    if death.entry == 15990 {
        naxxramas::kel_thuzad::clear(ctx, instance);
        set_object_in(ctx, map, instance, 181228, true);
    }
    if map == AQ && field == 4 {
        for door in [180634, 180635] {
            set_object_in(ctx, map, instance, door, true);
        }
    }
}

#[test]
fn temple_criteria_share_fields_only_for_twins_cthun_and_the_bug_trio() {
    for (field, entries) in [
        &[15263][..],
        &[15516],
        &[15510],
        &[15509],
        &[15275, 15276],
        &[15589, 15727],
        &[15511, 15543, 15544],
        &[15299],
        &[15517],
    ]
    .into_iter()
    .enumerate()
    {
        for &entry in entries {
            assert_eq!(binding(entry), Some((531, field as u32)));
        }
    }
}
