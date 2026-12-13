//! Scholomance encounter state and ScriptedAI callbacks from vMaNGOS d9173eca.
use super::*;
use crate::creatures::{eventai::mobility::SummonDespawn, place_temporary_summon, SummonLocation};
use crate::encounter::ENCOUNTER_NOT_STARTED;
use crate::spell;

pub(super) const MAP: u32 = 289;
const GANDLING: u32 = key(MAP, 0);
// scholomance.h fields 1..6: Theolen, Malicia, Illucia, Alexei, Polkelt, Ravenian.
const FACULTY: [u32; 6] = [11261, 10505, 10502, 10504, 10901, 10507];

pub(super) const UNSTABLE_CORPSE: u32 = 10480;
const REANIMATED_CORPSE: u32 = 10481;
const DARK_PLAGUE: u32 = 12038;

fn needs_plague(entry: u32, present: impl FnOnce(u32) -> bool) -> bool {
    matches!(entry, UNSTABLE_CORPSE | REANIMATED_CORPSE) && !present(DARK_PLAGUE)
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if needs_plague(unit.entry, |id| spell::has_aura(ctx, unit.guid, id)) {
        let _ = spell::cast_triggered(ctx, unit.guid, DARK_PLAGUE, unit.level as u8, unit.guid);
    }
}

// Ras casts Frost Armor on Reset independently of his two-second combat timer.
pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == 10508 && unit.map_id == MAP && unit.instance_id != 0 {
        let _ = spell::cast_triggered(ctx, unit.guid, 18100, unit.level as u8, unit.guid);
    }
}

pub(super) fn explode(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if !crate::instance::run_is_live(ctx, death.instance_id, MAP) {
        return;
    }
    let Some(unit) = ctx.db.game_world_entity().guid().find(death.creature_guid) else {
        return;
    };
    let _ = spell::start_creature_spell(ctx, disease_burst(unit.guid, unit.level as u8));
}

fn disease_burst(guid: u64, level: u8) -> spell::CreatureSpellStart {
    spell::CreatureSpellStart {
        caster_guid: guid,
        caster_level: level,
        spell_id: 17689,
        mode: spell::CreatureSpellStartMode::Triggered,
        target: spell::CreatureSpellTarget::Unit(guid),
        interrupt_previous: false,
        admission: spell::CreatureSpellCasterAdmission::DeadCreatureCallback,
    }
}

#[test]
fn corpses_apply_plague_once_and_disease_burst_targets_the_dead_caster() {
    for entry in [10480, 10481] {
        assert!(needs_plague(entry, |_| false));
        assert!(!needs_plague(entry, |id| id == 12038));
        assert_eq!(encounter(entry), None);
    }
    assert!(!needs_plague(10508, |_| panic!("unrelated aura lookup")));
    let burst = disease_burst(42, 57);
    assert_eq!(burst.spell_id, 17689);
    assert_eq!(burst.mode, spell::CreatureSpellStartMode::Triggered);
    assert_eq!(burst.target, spell::CreatureSpellTarget::Unit(42));
    assert_eq!(
        burst.admission,
        spell::CreatureSpellCasterAdmission::DeadCreatureCallback
    );
}

pub(super) fn encounter(entry: u32) -> Option<u32> {
    if entry == 1853 {
        return Some(GANDLING);
    }
    FACULTY
        .iter()
        .position(|&e| e == entry)
        .map(|i| key(MAP, i as u32 + 1))
}

fn ready(mut state: impl FnMut(u32) -> u8) -> bool {
    state(GANDLING) == ENCOUNTER_NOT_STARTED
        && (1..=6).all(|field| state(key(MAP, field)) == ENCOUNTER_DONE)
}

pub(super) fn died(ctx: &ReducerContext, unit: &WorldEntity, id: u32) {
    upsert_state_row(ctx, unit.instance_id, id, ENCOUNTER_DONE, 0);
    if id == GANDLING {
        for door in [177375, 177377, 177376, 177372, 177373, 177371] {
            set_object(ctx, unit, door, true);
        }
    } else {
        restore(ctx, unit);
    }
}

pub(super) fn restore(ctx: &ReducerContext, source: &WorldEntity) {
    let instance = source.instance_id;
    if !ready(|id| get_encounter_state(ctx, instance, id)) {
        return;
    }
    if living(ctx, source, 1853).is_none() {
        if let Err(error) = place_temporary_summon(
            ctx,
            source,
            1853,
            SummonLocation {
                x: 180.771,
                y: -5.4286,
                z: 75.5702,
                orientation: 1.29154,
                lifetime_ms: 0,
                despawn: SummonDespawn::WithCorpse,
            },
        ) {
            spacetimedb::log::warn!("Gandling in {instance}: {error}");
            return;
        }
    }
    upsert_state_row(ctx, instance, GANDLING, ENCOUNTER_IN_PROGRESS, 0);
}

#[test]
fn gandling_needs_all_six_distinct_deaths_and_an_unstarted_run() {
    for (index, entry) in FACULTY.into_iter().enumerate() {
        let missing = encounter(entry).unwrap();
        assert_eq!(missing, key(MAP, index as u32 + 1));
        assert!(!ready(|id| if id == GANDLING || id == missing {
            ENCOUNTER_NOT_STARTED
        } else {
            ENCOUNTER_DONE
        }));
    }
    for state in [
        ENCOUNTER_NOT_STARTED,
        ENCOUNTER_IN_PROGRESS,
        ENCOUNTER_FAILED,
        ENCOUNTER_DONE,
    ] {
        assert_eq!(
            ready(|id| if id == GANDLING {
                state
            } else {
                ENCOUNTER_DONE
            }),
            state == ENCOUNTER_NOT_STARTED
        );
    }
    assert_eq!(encounter(10506), None);
    assert_eq!(encounter(1853), Some(GANDLING));
}
