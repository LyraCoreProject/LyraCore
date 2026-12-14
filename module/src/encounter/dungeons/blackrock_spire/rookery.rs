//! Father Flame and UBRSFreezeRookeryEggScript in vmangos instance_blackrock_spire.cpp.
use super::super::{
    get_encounter_state, key,
    notifications::{arm, InstanceAction},
    upsert_state_row, ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS,
};
use super::MAP;
use crate::creatures::{
    eventai::mobility::{place_object_summon, SummonDespawn},
    SummonLocation,
};
use crate::{game_gameobject, game_world_entity};
use spacetimedb::ReducerContext;

pub(crate) fn freezes_egg(spell: u32) -> bool {
    matches!(spell, 15748 | 16028)
}

fn replace<T>(
    spell: u32,
    index: u8,
    target: impl FnOnce() -> Option<(T, bool)>,
    activate: impl FnOnce(T),
) -> bool {
    if index != 0 || !freezes_egg(spell) {
        return false;
    }
    let Some((egg, ready)) = target() else {
        return false;
    };
    if ready {
        activate(egg);
    }
    true
}

pub(crate) fn freeze(
    ctx: &ReducerContext,
    caster: u64,
    spell: u32,
    index: u8,
    target: Option<u64>,
) -> bool {
    replace(
        spell,
        index,
        || {
            let guid = target.filter(|&guid| crate::gameobject::is_gameobject_guid(guid))?;
            let egg = crate::gameobject::usable_go(ctx, caster, guid).ok()?;
            Some((egg, !crate::gameobject::door_or_button_active(ctx, guid)))
        },
        |(egg, template)| crate::gameobject::use_alternative_door_or_button(ctx, egg, &template),
    )
}

const EVENT: u32 = key(MAP, 6);
const HATCHER: u32 = 10683;
const GUARDIAN: u32 = 10258;
const SOLAKAR: u32 = 10264;

pub(crate) fn start(ctx: &ReducerContext, instance: u64) {
    if instance == 0
        || matches!(
            get_encounter_state(ctx, instance, EVENT),
            ENCOUNTER_IN_PROGRESS | ENCOUNTER_DONE
        )
        || !ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(10363u32)
            .any(|boss| boss.map_id == MAP && boss.instance_id == instance && !boss.dead)
    {
        return;
    }
    upsert_state_row(ctx, instance, EVENT, ENCOUNTER_IN_PROGRESS, 0);
    arm(ctx, instance, InstanceAction::Rookery(0), 5000);
}

fn wave_entries(wave: u8, roll: impl FnOnce() -> u32) -> &'static [u32] {
    match wave {
        0 => &[HATCHER, HATCHER],
        1..=4 => match roll() % 3 {
            0 => &[GUARDIAN, GUARDIAN],
            1 => &[HATCHER, HATCHER],
            _ => &[GUARDIAN, HATCHER],
        },
        _ => &[SOLAKAR],
    }
}

pub(crate) fn advance(ctx: &ReducerContext, instance: u64, wave: u8) {
    if get_encounter_state(ctx, instance, EVENT) != ENCOUNTER_IN_PROGRESS {
        return;
    }
    let Some(flame) = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((175245u32, MAP, instance))
        .next()
    else {
        return;
    };
    for (i, &entry) in wave_entries(wave, || ctx.random()).iter().enumerate() {
        let [x, y, z, orientation] = if entry == SOLAKAR {
            [43.7685, -259.82, 91.6483, 0.0]
        } else if i == 0 {
            [55.232_34, -265.751_28, 93.883, 5.0]
        } else {
            [60.011_333, -263.914_7, 94.022, 5.0]
        };
        let at = SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 3_600_000,
            despawn: SummonDespawn::WithCorpse,
        };
        if let Ok(guid) = place_object_summon(ctx, &flame, entry, at) {
            if wave == 0 && i == 0 {
                super::super::dialogue::say_by_guid(ctx, guid, 5538);
            }
        }
    }
    if wave == 5 {
        upsert_state_row(ctx, instance, EVENT, ENCOUNTER_DONE, 0);
    } else {
        arm(
            ctx,
            instance,
            InstanceAction::Rookery(wave + 1),
            30_000 + i64::from(ctx.random::<u32>() % 10_001),
        );
    }
}

#[test]
fn father_flame_opens_with_hatchers_then_four_pairs_before_solakar() {
    assert_eq!(wave_entries(0, || unreachable!()), [10683, 10683]);
    for wave in 1..=4 {
        assert_eq!(wave_entries(wave, || 0), [10258, 10258]);
        assert_eq!(wave_entries(wave, || 1), [10683, 10683]);
        assert_eq!(wave_entries(wave, || 2), [10258, 10683]);
    }
    assert_eq!(wave_entries(5, || unreachable!()), [10264]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_freezes_replace_only_effect_zero_even_when_the_egg_is_active() {
        for spell in [15748, 16028] {
            let mut activated = None;
            assert!(replace(
                spell,
                0,
                || Some((9, true)),
                |egg| activated = Some(egg)
            ));
            assert_eq!(activated, Some(9));
            assert!(replace(spell, 0, || Some((9, false)), |_| panic!()));
            assert!(!replace(spell, 1, || Some((9, true)), |_| panic!()));
            assert!(!replace(spell, 0, || None, |_: u64| panic!()));
        }
        assert!(!replace(15749, 0, || Some((9, true)), |_| panic!()));
    }
}
