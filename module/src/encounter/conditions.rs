//! Instance script fields used by vMaNGOS Conditions.cpp, types 18 and 34.
use super::{EncounterBinding, EncounterSignal, RESERVED_ENCOUNTER_ID_BIT};
use crate::{game_instance, game_world_entity, spell::tables::game_pending_cast};
use spacetimedb::ReducerContext;

fn field(binding: EncounterBinding) -> Option<u32> {
    use EncounterBinding::*;
    Some(match binding {
        BlackfathomDeepsKelris => 10,
        DireMaulAlzzin => 11,
        ShadowfangKeepCourtyard => 1,
        ShadowfangKeepRethilgore => 2,
        ShadowfangKeepFenrus => 3,
        ShadowfangKeepNandos => 4,
        ShadowfangKeepIntro => 5,
        BlackrockDepthsTombOfSeven => 3,
        BlackrockDepthsLyceum => 4,
        ZulGurubOhgan => 5,
        ZulGurubThekal => 6,
        ZulGurubDeathTime => 7,
        ZulGurubRezTime => 8,
        RuinsOfAhnQirajAndorov => 1,
        RuinsOfAhnQirajRajaxx => 2,
        StratholmeBaron => 5,
        StratholmeAurius => 7,
        ZulFarrakZumrah => 4,
        ScarletMonasteryMograine => 1,
        ZulFarrakAntusul => 5,
        _ => return None,
    })
}

pub(super) const fn key(map: u32, field: u32) -> u32 {
    RESERVED_ENCOUNTER_ID_BIT | (1 << 24) | (map << 8) | field
}

pub(super) fn record(
    ctx: &ReducerContext,
    instance: u64,
    binding: EncounterBinding,
    signal: EncounterSignal,
) -> bool {
    let Some(f) = field(binding) else {
        return false;
    };
    let map = binding.map_id();
    let value = match signal {
        EncounterSignal::Reset => 0,
        EncounterSignal::Begin => 1,
        EncounterSignal::Fail => 2,
        EncounterSignal::Complete => 3,
        EncounterSignal::RecordTime if map == 309 && matches!(f, 7 | 8) => {
            crate::time::now_secs(ctx) as u32
        }
        _ => return false,
    };
    // Keep raw script data in the payload. Package state uses a different numbering.
    super::upsert_state_row(
        ctx,
        instance,
        key(map, f),
        super::ENCOUNTER_NOT_STARTED,
        value,
    );
    true
}

pub(crate) fn set_jail_data(ctx: &ReducerContext, instance: u64, field: u32, value: u32) {
    debug_assert!((38..=41).contains(&field));
    super::upsert_state_row(
        ctx,
        instance,
        key(230, field),
        super::ENCOUNTER_NOT_STARTED,
        value,
    );
}

pub(crate) fn data(ctx: &ReducerContext, map: u32, instance: u64, f: u32) -> Option<u32> {
    if map == 249 {
        return crate::creatures::onyxia::data(ctx, instance, f);
    }
    if map == 469 {
        return crate::instance::blackwing_lair::data(ctx, instance, f);
    }
    if map == 429 && matches!(f, 6 | 15) {
        return super::dungeons::dire_maul::tribute::data(ctx, instance, f);
    }
    if (map == 230 && matches!(f, 38..=41))
        || (map == 229 && f == 0)
        || (map == 429 && f == 7)
        || (map == 43 && f == 4)
        || (map == 109 && matches!(f, 4 | 8 | 10))
        || (map == super::dungeons::scarlet_monastery::MAP && f == 2)
        || (map == super::dungeons::blackfathom::MAP && matches!(f, 11 | 12))
    {
        return (instance != 0 && crate::instance::run_is_live(ctx, instance, map))
            .then(|| super::get_encounter_data(ctx, instance, key(map, f)));
    }
    let binding = EncounterBinding::ALL
        .into_iter()
        .find(|&b| b.map_id() == map && field(b) == Some(f))?;
    if instance == 0
        || super::package_handler_for(binding, crate::GAME_ENCOUNTER_PACKAGES)
            .ok()?
            .is_some()
    {
        return None;
    }
    let current = ctx.db.game_instance().instance_id().find(instance)?;
    if current.map_id != map || current.reset_requested {
        return None;
    }
    let id = key(map, f);
    if matches!(map, 33 | 230) {
        return Some(match super::get_encounter_state(ctx, instance, id) {
            super::ENCOUNTER_DONE => 3,
            super::ENCOUNTER_FAILED => 2,
            state => u32::from(state),
        });
    }
    Some(super::get_encounter_data(ctx, instance, id))
}

fn ready(now: u64, death: u32, rez: u32) -> bool {
    now > u64::from(death.max(rez)) + 10
}

pub(crate) fn criteria(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    criterion: u32,
) -> Option<bool> {
    if map != 309 || !matches!(criterion, 1 | 2) {
        return None;
    }
    let death = data(ctx, map, instance, 7)?;
    if criterion == 2
        && !ready(
            crate::time::now_secs(ctx),
            death,
            data(ctx, map, instance, 8)?,
        )
    {
        return Some(false);
    }
    let mut found = false;
    for entry in [11347u32, 11348, 14509] {
        for unit in ctx.db.game_world_entity().by_entry().filter(entry) {
            if unit.is_player() || unit.map_id != map || unit.instance_id != instance {
                continue;
            }
            if criterion == 2
                && ctx
                    .db
                    .game_pending_cast()
                    .by_caster()
                    .filter(unit.guid)
                    .any(|cast| cast.spell_id == 24173)
            {
                return Some(false);
            }
            let feigning = unit.unit_bytes_1 & 0xff == 7;
            found |= !unit.dead && unit.health > 0 && feigning == (criterion == 2);
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thekal_waits_past_both_ten_second_deadlines() {
        assert!(!ready(111, 101, 100));
        assert!(!ready(111, 100, 101));
        assert!(ready(112, 101, 100));
        assert!(!ready(112, 100, 102));
    }
    #[test]
    fn instance_fields_are_unique_within_each_map() {
        let mut keys = std::collections::HashSet::new();
        for b in EncounterBinding::ALL {
            if let Some(f) = field(b) {
                assert!(keys.insert(key(b.map_id(), f)));
            }
        }
    }
}
