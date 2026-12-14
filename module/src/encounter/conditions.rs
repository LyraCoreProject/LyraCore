//! Instance script fields used by vMaNGOS Conditions.cpp, types 18 and 34.
use super::{EncounterBinding, EncounterSignal, RESERVED_ENCOUNTER_ID_BIT};
use crate::{game_instance, game_world_entity, spell::tables::game_pending_cast};
use spacetimedb::ReducerContext;

fn field(binding: EncounterBinding) -> Option<u32> {
    use EncounterBinding::*;
    Some(match binding {
        ScholomanceGandling
        | MaraudonLarvaSpewer
        | BlackwingLairRazorgore
        | WailingCavernsAnacondra => 0,
        RazorfenDownsGong | RazorfenKraulWardKeepers | WailingCavernsCobrahn => 1,
        WailingCavernsPythas => 2,
        WailingCavernsSerpentis => 3,
        StratholmeRamstein => 4,
        WailingCavernsMutanus | SunkenTempleProtectors | MoltenCoreMagmadar => 5,
        DireMaulKreeg | SunkenTempleJammalan => 6,
        SunkenTempleEranikus => 9,
        BlackfathomDeepsShrineFour => return None,
        ScholomanceKirtonos | BlackrockSpireDrakkisath => 7,
        SunkenTempleAvatar => 8,
        BlackrockDepthsFlamelash => 43,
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
        ShadowfangKeepVoidwalker | BlackrockDepthsBarPatrons => return None,
    })
}

pub(super) const fn key(map: u32, field: u32) -> u32 {
    RESERVED_ENCOUNTER_ID_BIT | (1 << 24) | (map << 8) | field
}

/// DungeonMap::CanEnter asks the raid script, including its raw SetData fields.
/// Onyxia and Blackwing Lair only count IN_PROGRESS. Blackwing Lair excludes
/// the Vael intro and the scepter run. Zul'Gurub's death and rez times are clocks.
pub(crate) fn raid_fight(map: u32, id: u32, state: u8, payload: u32) -> bool {
    if map == 469 && (id == key(map, 8) || id == key(map, 9)) {
        return false;
    }
    if state == super::ENCOUNTER_IN_PROGRESS {
        return true;
    }
    if !matches!(map, 309 | 409 | 509 | 531 | 533) {
        return false;
    }
    let field = id & 0xff;
    state == 4
        || (id == key(map, field)
            && matches!((map, field), (309, 1..=6 | 10) | (509, 1..=2) | (409, 5))
            && matches!(payload, 1 | 4))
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
        EncounterSignal::Special | EncounterSignal::BreakAlzzinCrumbleWall => 4,
        EncounterSignal::MograineFell => 2,
        EncounterSignal::MograineRevived => 3,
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

pub(crate) fn vael_room(ctx: &ReducerContext, instance: u64) {
    super::upsert_state_row(ctx, instance, key(469, 8), super::ENCOUNTER_DONE, 3);
}

fn script_state(state: u8) -> u32 {
    match state {
        super::ENCOUNTER_DONE => 3,
        super::ENCOUNTER_FAILED => 2,
        state => u32::from(state),
    }
}

// Keep the native encounter state separate from counters, stage numbers and
// timestamps. In particular, SPECIAL is a valid value and not a failed pull.
fn native_field(map: u32, field: u32) -> bool {
    matches!((map, field),
        (33, 1..=5) | (43, 0..=3 | 5) | (47, 1) | (70, 0..=2) | (90, 0..=1)
        | (109, 6..=7 | 9) | (229, 1..=7) | (230, 0..=7 | 9 | 30..=32 | 34 | 43)
        | (289, 0..=15) | (309, 9 | 11..=12) | (329, 1..=4 | 6 | 8..=10)
        | (349, 0..=1) | (409, 0..=9) | (429, 0..=5 | 8..=10)
        | (509, 0 | 3..=6) | (531, 0..=9) | (533, 0..=14))
}

pub(crate) fn data(ctx: &ReducerContext, map: u32, instance: u64, f: u32) -> Option<u32> {
    let current = ctx.db.game_instance().instance_id().find(instance)?;
    if instance == 0
        || current.map_id != map
        || current.reset_requested
        || !super::dungeons::script_enabled(ctx, map)
    {
        return None;
    }
    if crate::GAME_ENCOUNTER_PACKAGES
        .iter()
        .any(|&(binding, _)| binding.map_id() == map && field(binding) == Some(f))
    {
        return Some(super::get_encounter_data(ctx, instance, key(map, f)));
    }
    let payload = |id| super::get_encounter_data(ctx, instance, id);
    let state = |id| script_state(super::get_encounter_state(ctx, instance, id));
    match (map, f) {
        (249, 0) => crate::creatures::onyxia::data(ctx, instance, f),
        (249, _) => Some(0),
        (469, 0..=7) => crate::instance::blackwing_lair::data(ctx, instance, f),
        (469, 9) => Some(super::dungeons::notifications::scepter_state(ctx, instance)),
        (429, 6 | 15) => super::dungeons::dire_maul::tribute::data(ctx, instance, f),
        (36, 1) => Some(state(16398)),
        (36, 5000) => Some(u32::from(state(17155) != 0)),
        (129, 1) => Some(payload(148917)),
        (289, 7) if state(175564) != 0 => Some(state(175564)),
        (289, 14) => Some(state(175167)),
        (309, 1) if state(180526) != 0 => Some(state(180526)),
        (329, 0) => Some(state(175357)),
        (409, 0..=9) if current.molten_core_progress & (1 << f) != 0 => Some(3),
        (409, 16..=22) => Some(3 * ((current.molten_core_progress >> f) & 1)),
        (43, 4)
        | (48, 10..=12)
        | (109, 4..=5 | 8 | 10)
        | (189, 1..=2)
        | (209, 1 | 4..=5)
        | (229, 0)
        | (230, 38..=41)
        | (309, 1..=8 | 10)
        | (329, 5 | 7)
        | (429, 7 | 9 | 11 | 13)
        | (469, 8)
        | (509, 1..=2 | 8) => Some(payload(key(map, f))),
        _ if native_field(map, f) => Some(state(key(map, f))),
        // GetData returns zero for unhandled keys. Never fold high bits of
        // arbitrary script fields into the map portion of an encounter key.
        (
            33 | 36 | 43 | 47 | 48 | 70 | 90 | 109 | 129 | 189 | 209 | 229 | 230 | 289 | 309 | 329
            | 349 | 409 | 429 | 469 | 509 | 531 | 533,
            _,
        ) => Some(0),
        _ => None,
    }
}

fn ready(now: u64, death: u32, rez: u32) -> bool {
    now > u64::from(death.max(rez)) + 10
}

pub(crate) fn criteria(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    criterion: u32,
    player: u64,
) -> Option<bool> {
    if !crate::instance::run_is_live(ctx, instance, map) {
        return None;
    }
    if map == 531 {
        return Some(criterion < 10 && data(ctx, map, instance, criterion)? == 3);
    }
    if map == 469 {
        return Some(super::dungeons::notifications::scepter_criterion(
            ctx, instance, player, criterion,
        ));
    }
    if map != 309 || !matches!(criterion, 1 | 2) {
        return Some(false);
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
    fn native_boss_fields_keep_script_fail_done_and_special_distinct() {
        for (map, fields) in [(43, 0..=3), (289, 0..=7), (531, 0..=9), (533, 0..=14)] {
            for field in fields {
                assert!(native_field(map, field));
            }
        }
        assert!(native_field(230, 9));
        assert!(native_field(429, 5));
        assert!(!native_field(329, 7));
        assert!(!native_field(43, 4));
        assert!(!native_field(309, 7));
        assert_eq!(script_state(super::super::ENCOUNTER_FAILED), 2);
        assert_eq!(script_state(super::super::ENCOUNTER_DONE), 3);
        assert_eq!(script_state(4), 4);
    }
    #[test]
    fn serpentis_notifications_use_native_field_three_for_aggro_and_evade() {
        let boss = EncounterBinding::WailingCavernsSerpentis;
        assert_eq!((boss.map_id(), field(boss)), (43, Some(3)));
        assert!(native_field(43, 3));
        assert_eq!(script_state(super::super::ENCOUNTER_IN_PROGRESS), 1);
        assert_eq!(script_state(super::super::ENCOUNTER_NOT_STARTED), 0);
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

    #[test]
    fn raid_entry_counts_special_and_scripted_fights_but_not_clocks_or_the_scepter_run() {
        for map in [309, 409, 509, 531, 533] {
            assert!(raid_fight(map, key(map, 0), 4, 0));
        }
        for map in [249, 469] {
            assert!(!raid_fight(map, 12435, 4, 0));
            assert!(raid_fight(
                map,
                12435,
                super::super::ENCOUNTER_IN_PROGRESS,
                0
            ));
        }
        assert!(raid_fight(309, key(309, 6), 0, 1));
        assert!(raid_fight(509, key(509, 2), 0, 4));
        assert!(!raid_fight(309, key(309, 7), 0, 1));
        assert!(!raid_fight(533, key(533, 1), 0, 4));
        assert!(!raid_fight(
            469,
            key(469, 9),
            super::super::ENCOUNTER_IN_PROGRESS,
            0
        ));
    }
}
