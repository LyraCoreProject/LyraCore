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
        5709 | 5720 | 5721 | 8580 => remove_immunity(ctx, unit.guid),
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
    if get_encounter_state(ctx, boss.instance_id, call.encounter) == ENCOUNTER_IN_PROGRESS {
        return;
    }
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
        for unit in dormant(ctx, boss.instance_id, entry) {
            let guid = unit.guid;
            crate::creatures::insert_creature_entity(ctx, unit);
            if entry == 5721 {
                speak(ctx, guid, 4364);
            }
        }
    }
}

fn dormant(ctx: &ReducerContext, instance: u64, entry: u32) -> Vec<WorldEntity> {
    let Some(template) = ctx.db.game_creature_template().entry().find(entry) else {
        return Vec::new();
    };
    ctx.db
        .game_creature_spawn()
        .by_entry_map()
        .filter((entry, TEMPLE))
        .filter(|spawn| {
            spawn.instance_id == instance
                && spawn.source_guid != 0
                && ctx.db.game_world_entity().guid().find(spawn.guid).is_none()
                && crate::game_events::spawn_shows(ctx, spawn.source_guid)
                && crate::creatures::linking::can_spawn(ctx, spawn)
        })
        .map(|spawn| {
            crate::creatures::build_creature_entity(ctx, &spawn, &template, ctx.random(), instance)
        })
        .collect()
}

// vMaNGOS d9173eca instance_sunken_temple.cpp:31-39,100-204,522-544.
// TYPE_SECRET_CIRCLE is the public condition. Keep progress in a private field.
pub(super) const CIRCLE: u32 = key(TEMPLE, 4);
const STATUES: u32 = key(TEMPLE, 0xfe);
const IDOL: u32 = 148838;

fn interactable(ctx: &ReducerContext, object: &GameObject, enabled: bool) {
    use crate::{game_gameobject_template, gameobject::script};
    if let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
    {
        let flags = script::flags(ctx, object.guid, template.flags);
        script::set_flags(
            ctx,
            object,
            if enabled { flags & !0x10 } else { flags | 0x10 },
        );
    }
}

pub(super) fn unlock_idol(ctx: &ReducerContext, instance: u64) {
    for idol in ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((IDOL, TEMPLE, instance))
    {
        interactable(ctx, &idol, true);
    }
}

fn show(ctx: &ReducerContext, object: &GameObject) {
    if object.despawned {
        let spawn = crate::gameobject::spawn_guid_of(ctx, object);
        let _ =
            crate::gameobject::summon_from_relay(ctx, (TEMPLE, object.instance_id), spawn, 3600);
    }
}

fn next_statue(count: u32, entry: u32) -> Option<u32> {
    (count < 6 && entry == 148830 + count).then_some(count + 1)
}

pub(crate) fn statue(ctx: &ReducerContext, instance: u64, entry: u32) {
    if get_encounter_state(ctx, instance, CIRCLE) == ENCOUNTER_DONE {
        return;
    }
    let objects = ctx.db.game_gameobject();
    let at = |kind: u32| objects.by_template_scope().filter((kind, TEMPLE, instance));
    let Some(stone) = at(entry).find(|go| !go.despawned) else {
        return;
    };
    let near = |kind| {
        at(kind)
            .filter_map(|go| {
                let d = (go.x - stone.x).hypot(go.y - stone.y).hypot(go.z - stone.z);
                (d < 5.0 + 2.0 * 0.389).then_some((d, go))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, go)| go)
    };
    let count = crate::encounter::get_encounter_data(ctx, instance, STATUES);
    upsert_state_row(ctx, instance, CIRCLE, ENCOUNTER_IN_PROGRESS, 1);
    let Some(next) = next_statue(count, entry) else {
        let trap = [177484, 177485, 148837][(ctx.random::<u32>() % 3) as usize];
        if let Some(object) = near(trap) {
            if let Some(boss) = dormant(ctx, instance, 8580).first() {
                crate::gameobject::use_scripted_trap(ctx, boss, object);
            }
        }
        return;
    };
    upsert_state_row(ctx, instance, STATUES, ENCOUNTER_IN_PROGRESS, next);
    interactable(ctx, &stone, false);
    if let Some(light) = near(148883) {
        show(ctx, &light);
    }
    if next == 6 {
        upsert_state_row(ctx, instance, CIRCLE, ENCOUNTER_DONE, 3);
        for idol in at(IDOL) {
            show(ctx, &idol);
            interactable(ctx, &idol, false);
        }
        for light in at(148937) {
            show(ctx, &light);
        }
        for unit in dormant(ctx, instance, 8580) {
            let guid = unit.guid;
            crate::creatures::insert_creature_entity(ctx, unit);
            speak(ctx, guid, 4485);
        }
    }
}

#[test]
fn the_six_statues_release_atalarion_only_in_order() {
    assert!(hidden_by(TEMPLE, 8580, |_| false));
    assert_eq!(next_statue(0, 148831), None);
    let mut count = 0;
    for entry in 148830..=148835 {
        count = next_statue(count, entry).unwrap();
        assert_eq!(next_statue(count, entry), None);
    }
    assert_eq!(count, 6);
    assert!(!hidden_by(TEMPLE, 8580, |id| id == CIRCLE));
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
