//! instance_sunken_temple.cpp and creature_ai_scripts 570901, 571001-2.
//! The importer refuses these whole rules at their Set Instance Data command.
pub(crate) mod hakkar;

use super::*;
use crate::creatures::presentation::apply_relay_stand_state;
use crate::encounter::{EncounterSignal, ENCOUNTER_NOT_STARTED};
use crate::game_creature_template;

pub(super) const JAMMALAN: u32 = key(TEMPLE, 6);
const ERANIKUS: u32 = key(TEMPLE, 9);
const SLEEP: u8 = 3;
const STAND: u8 = 0;

const AVATAR: u32 = key(TEMPLE, 8);

// instance_sunken_temple.cpp SetData(TYPE_AVATAR) only stores the field.
// The ritual owns the waves, doors and cleanup. Conditions read the raw
// script value, whose FAIL and DONE numbers differ from our encounter states.
#[derive(Debug, PartialEq, Eq)]
struct AvatarState(u8, u32);

impl AvatarState {
    const BEGIN: Self = Self(ENCOUNTER_IN_PROGRESS, 1);
    const FAIL: Self = Self(ENCOUNTER_FAILED, 2);
    const COMPLETE: Self = Self(ENCOUNTER_DONE, 3);

    fn from_signal(signal: EncounterSignal) -> Result<Self, String> {
        match signal {
            EncounterSignal::Reset => Ok(Self(ENCOUNTER_NOT_STARTED, 0)),
            EncounterSignal::Begin => Ok(Self::BEGIN),
            EncounterSignal::Fail => Ok(Self::FAIL),
            EncounterSignal::Complete => Ok(Self::COMPLETE),
            _ => Err(format!("unsupported Avatar of Hakkar signal {signal:?}")),
        }
    }

    fn save(self, ctx: &ReducerContext, instance: u64) {
        upsert_state_row(ctx, instance, AVATAR, self.0, self.1);
    }
}

pub(crate) fn notify(
    ctx: &ReducerContext,
    source: &WorldEntity,
    signal: EncounterSignal,
) -> Result<(), String> {
    AvatarState::from_signal(signal)?.save(ctx, source.instance_id);
    Ok(())
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    let done = |id| get_encounter_state(ctx, unit.instance_id, id) == ENCOUNTER_DONE;
    match unit.entry {
        5710 | 5711 if done(PROTECTORS) => remove_immunity(ctx, unit.guid),
        5709 if !done(JAMMALAN) => {
            let _ = apply_relay_unit_flags(ctx, unit.guid, 0x100, RelayFlagOperation::Add);
            let _ = apply_relay_stand_state(ctx, unit.guid, SLEEP);
        }
        5709 | 5720 | 5721 => remove_immunity(ctx, unit.guid),
        _ => {}
    }
}

struct Rally {
    encounter: u32,
    entries: &'static [u32],
    range: f32,
    text: u32,
}

fn rally(entry: u32) -> Option<Rally> {
    match entry {
        5710 => Some(Rally {
            encounter: JAMMALAN,
            entries: &[5263, 5271, 5273],
            range: 150.0,
            text: 6217,
        }),
        5709 => Some(Rally {
            encounter: ERANIKUS,
            entries: &[5277, 5280, 8319, 5283],
            range: 300.0,
            text: 4703,
        }),
        _ => None,
    }
}

impl Rally {
    fn answers(
        &self,
        instance: u64,
        unit: &WorldEntity,
        distance_sq: impl FnOnce() -> f32,
        authored: impl FnOnce() -> bool,
    ) -> bool {
        unit.instance_id == instance
            && unit.map_id == TEMPLE
            && !unit.dead
            && distance_sq() <= self.range * self.range
            && authored()
    }
}

fn speak(ctx: &ReducerContext, guid: u64, text: u32) {
    if let Some(speaker) = ctx.db.game_world_entity().guid().find(guid) {
        dialogue::say(ctx, speaker, text);
    }
}

pub(super) fn aggro(ctx: &ReducerContext, boss: &WorldEntity) {
    if !crate::instance::run_is_live(ctx, boss.instance_id, TEMPLE) {
        return;
    }
    if boss.entry == 5721 {
        // The separate EventAI aggro rule 572102 speaks 4364.
        speak(ctx, boss.guid, 6220);
        return;
    }
    let Some(call) = rally(boss.entry) else {
        return;
    };
    if call.encounter == ERANIKUS {
        let _ = apply_relay_stand_state(ctx, boss.guid, STAND);
    }
    upsert_state_row(
        ctx,
        boss.instance_id,
        call.encounter,
        ENCOUNTER_IN_PROGRESS,
        0,
    );
    let at = crate::world::position(ctx, boss);
    for &entry in call.entries {
        for unit in ctx.db.game_world_entity().by_entry().filter(entry) {
            if call.answers(
                boss.instance_id,
                &unit,
                || at.dist_sq(&crate::world::position(ctx, &unit)),
                || {
                    ctx.db
                        .game_creature_spawn()
                        .guid()
                        .find(unit.guid)
                        .is_some_and(|s| s.source_guid != 0)
                },
            ) {
                crate::creatures::eventai::start_zone_combat(ctx, unit.guid);
            }
        }
    }
    if call.encounter == JAMMALAN {
        crate::spell::strip_spell_auras(ctx, boss.guid, &[13540]);
    }
    speak(ctx, boss.guid, call.text);
}

pub(super) fn release_dragons(ctx: &ReducerContext, boss: &WorldEntity) {
    if get_encounter_state(ctx, boss.instance_id, JAMMALAN) == ENCOUNTER_DONE {
        return;
    }
    upsert_state_row(ctx, boss.instance_id, JAMMALAN, ENCOUNTER_DONE, 0);
    // The Shade stays asleep until combat. The patrols already have copied
    // waypoints, but their dormant spawn rows have never entered the world.
    if let Some(shade) = living(ctx, boss, 5709) {
        remove_immunity(ctx, shade.guid);
    }
    for entry in [5721u32, 5720] {
        let Some(template) = ctx.db.game_creature_template().entry().find(entry) else {
            continue;
        };
        for spawn in ctx
            .db
            .game_creature_spawn()
            .by_entry_map()
            .filter((entry, TEMPLE))
        {
            if spawn.instance_id != boss.instance_id
                || spawn.source_guid == 0
                || ctx.db.game_world_entity().guid().find(spawn.guid).is_some()
                || !crate::game_events::spawn_shows(ctx, spawn.source_guid)
                || !crate::creatures::linking::can_spawn(ctx, &spawn)
            {
                continue;
            }
            let unit = crate::creatures::build_creature_entity(
                ctx,
                &spawn,
                &template,
                ctx.random(),
                boss.instance_id,
            );
            crate::creatures::insert_creature_entity(ctx, unit);
            if entry == 5721 {
                speak(ctx, spawn.guid, 4364);
            }
        }
    }
}

#[test]
fn only_jammalan_releases_both_patrols_and_the_shade_is_always_present() {
    assert_eq!(death_event(5710, || true), Some((109, JAMMALAN)));
    assert_eq!(death_event(5711, || true), None);
    for entry in [5720, 5721] {
        assert!(hidden_by(TEMPLE, entry, |id| id == PROTECTORS));
        assert!(!hidden_by(TEMPLE, entry, |id| id == JAMMALAN));
        assert!(!hidden_by(0, entry, |_| false));
    }
    assert!(!hidden_by(TEMPLE, 5709, |_| false));
}

#[test]
fn prophet_and_shade_call_distinct_groups_and_speak_their_aggro_lines() {
    let prophet = rally(5710).unwrap();
    let shade = rally(5709).unwrap();
    assert_eq!(
        (prophet.encounter, prophet.range, prophet.text),
        (key(109, 6), 150.0, 6217)
    );
    assert_eq!(prophet.entries, &[5263, 5271, 5273]);
    assert_eq!(
        (shade.encounter, shade.range, shade.text),
        (key(109, 9), 300.0, 4703)
    );
    assert_eq!(shade.entries, &[5277, 5280, 8319, 5283]);
    assert!(rally(5721).is_none());
}

#[test]
fn temple_rallies_exclude_summons_corpses_and_other_runs() {
    let mut unit = WorldEntity::blank(1, TEMPLE, 7, [0.0; 4]);
    let call = rally(5710).unwrap();
    assert!(call.answers(7, &unit, || 149.0 * 149.0, || true));
    assert!(!call.answers(7, &unit, || 151.0 * 151.0, || true));
    assert!(!call.answers(7, &unit, || 0.0, || false));
    assert!(!call.answers(8, &unit, || 0.0, || true));
    unit.dead = true;
    assert!(!call.answers(7, &unit, || 0.0, || true));
}

#[test]
fn avatar_notifications_keep_ritual_state_and_script_data_in_sync() {
    use EncounterSignal::*;
    assert_eq!(AVATAR, key(109, 8));
    for (signal, state, data) in [
        (Reset, ENCOUNTER_NOT_STARTED, 0),
        (Begin, ENCOUNTER_IN_PROGRESS, 1),
        (Fail, ENCOUNTER_FAILED, 2),
        (Complete, ENCOUNTER_DONE, 3),
    ] {
        assert_eq!(
            AvatarState::from_signal(signal),
            Ok(AvatarState(state, data))
        );
    }
    assert!(AvatarState::from_signal(InterruptAvatarSuppression).is_err());
    assert!(AvatarState::from_signal(RecordTime).is_err());
}
