//! Scholomance encounter state and ScriptedAI callbacks from vMaNGOS d9173eca.
use super::*;
use crate::creatures::{
    eventai::mobility::{game_creature_ai_summon_origin, SummonDespawn},
    leg, place_temporary_summon, SummonLocation,
};
use crate::encounter::ENCOUNTER_NOT_STARTED;
use crate::{game_spell_effect, spell};
use lyracore_shared::constants::{unit_dynamic_flags, unit_flags::NOT_SELECTABLE};
use spacetimedb::{rand::Rng, table};

pub(super) const MAP: u32 = 289;
const GANDLING: u32 = key(MAP, 0);
// scholomance.h fields 1..6: Theolen, Malicia, Illucia, Alexei, Polkelt, Ravenian.
const FACULTY: [u32; 6] = [11261, 10505, 10502, 10504, 10901, 10507];

pub(super) const UNSTABLE_CORPSE: u32 = 10480;
const REANIMATED_CORPSE: u32 = 10481;
pub(super) const JANDICE: u32 = 10503;
const ILLUSION: u32 = 11439;
pub(crate) const HIDDEN_MS: u64 = 3000;
const DARK_PLAGUE: u32 = 12038;

fn needs_plague(entry: u32, present: impl FnOnce(u32) -> bool) -> bool {
    matches!(entry, UNSTABLE_CORPSE | REANIMATED_CORPSE) && !present(DARK_PLAGUE)
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if needs_plague(unit.entry, |id| spell::has_aura(ctx, unit.guid, id)) {
        let _ = spell::cast_triggered(ctx, unit.guid, DARK_PLAGUE, unit.level as u8, unit.guid);
    }
}

#[table(accessor = game_scholomance_phase, name = "volatile_game_scholomance_phase",
    index(accessor = by_due, btree(columns = [due_ms])))]
pub struct ScholomancePhase {
    #[primary_key]
    pub creature_guid: u64,
    pub due_ms: u64,
    // Only Jandice keeps a row after waking, to count damage across hits.
    pub damage: u32,
}
crate::outside_table_catalog!(game_scholomance_phase);

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_scholomance_phase().creature_guid().delete(guid);
}

fn pause(ctx: &ReducerContext, unit: &mut WorldEntity, delay: u64) {
    leg::stop(ctx, unit);
    forget(ctx, unit.guid);
    ctx.db.game_scholomance_phase().insert(ScholomancePhase {
        creature_guid: unit.guid,
        due_ms: crate::time::now_ms(ctx) + delay,
        damage: 0,
    });
}

pub(crate) fn hidden(unit: &WorldEntity) -> bool {
    unit.map_id == MAP
        && unit.instance_id != 0
        && unit.entry == JANDICE
        && unit.unit_flags & NOT_SELECTABLE != 0
}

pub(crate) fn paused(unit: &WorldEntity) -> bool {
    hidden(unit)
        || (unit.map_id == MAP
            && unit.instance_id != 0
            && unit.entry == REANIMATED_CORPSE
            && unit.dynamic_flags & unit_dynamic_flags::DEAD != 0
            && !unit.dead)
}

pub(crate) fn illusion_immunity(unit: &WorldEntity, school: u8) -> bool {
    unit.entry == ILLUSION && unit.map_id == MAP && unit.instance_id != 0 && school & 0x7e != 0
}

pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id != MAP || unit.instance_id == 0 {
        return;
    }
    match unit.entry {
        REANIMATED_CORPSE => {
            forget(ctx, unit.guid);
            if paused(unit) {
                if let Some(mut actor) = ctx.db.game_world_entity().guid().find(unit.guid) {
                    stand(&mut actor);
                    actor.update(ctx);
                }
            }
            let revision = crate::creatures::current_definition_revision(ctx, unit.guid);
            crate::combat::set_lethal_damage_floor(ctx, unit.guid, revision.value, true);
        }
        JANDICE => {
            forget(ctx, unit.guid);
            if hidden(unit) {
                if let Some(actor) = ctx.db.game_world_entity().guid().find(unit.guid) {
                    reveal(ctx, actor);
                }
            }
        }
        // Ras casts Frost Armor independently of his two-second combat timer.
        10508 => {
            let _ = spell::cast_triggered(ctx, unit.guid, 18100, unit.level as u8, unit.guid);
        }
        _ => {}
    }
}

fn fall(unit: &mut WorldEntity) {
    unit.health = 1;
    unit.unit_bytes_1 = (unit.unit_bytes_1 & !0xff) | 7;
    unit.dynamic_flags |= unit_dynamic_flags::DEAD;
}

fn stand(unit: &mut WorldEntity) {
    unit.health = unit.max_health;
    unit.unit_bytes_1 &= !0xff;
    unit.dynamic_flags &= !unit_dynamic_flags::DEAD;
    unit.target_guid = 0;
}

// The lethal floor emits once per reset, even if hit repeatedly at one health.
crate::game_hook!(on_death_prevented, fn reanimated_corpse_falls(ctx, payload) {
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(payload.creature_guid) else { return; };
    if unit.entry == REANIMATED_CORPSE && unit.map_id == MAP && unit.instance_id != 0 && !unit.dead {
        pause(ctx, &mut unit, 10000);
        fall(&mut unit);
        unit.update(ctx);
    }
});

fn revive(ctx: &ReducerContext, unit: &WorldEntity) {
    let guid = unit.guid;
    let _ = spell::cast_triggered(ctx, guid, 17683, unit.level as u8, guid);
    crate::combat::clear_lethal_damage_floor(ctx, guid);
    crate::combat::stop_attack_for(ctx, guid);
    if let Some(mut actor) = ctx.db.game_world_entity().guid().find(guid) {
        stand(&mut actor);
        actor.update(ctx);
        crate::creatures::cycle::reselect_victim(ctx, guid);
    }
}

pub(crate) fn due(ctx: &ReducerContext) -> usize {
    let phases = ctx.db.game_scholomance_phase();
    let due: Vec<_> = phases
        .by_due()
        .filter(..=crate::time::now_ms(ctx))
        .collect();
    let count = due.len();
    for mut phase in due {
        let guid = phase.creature_guid;
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| !u.dead && paused(u))
        else {
            forget(ctx, guid);
            continue;
        };
        if unit.entry == JANDICE {
            phase.due_ms = u64::MAX;
            phases.creature_guid().update(phase);
            reveal(ctx, unit);
            crate::creatures::cycle::reselect_victim(ctx, guid);
        } else {
            forget(ctx, guid);
            revive(ctx, &unit);
        }
    }
    count
}

fn reveal(ctx: &ReducerContext, mut unit: WorldEntity) -> WorldEntity {
    unit.faction_template = 14;
    unit.unit_flags &= !NOT_SELECTABLE;
    let unit = unit.update(ctx);
    crate::aoi::refresh_entity(ctx, unit.guid);
    unit
}

fn illusion_location((x, y, z): (f32, f32, f32), angle: f32, radius: f32) -> SummonLocation {
    SummonLocation {
        x: x + radius * angle.cos(),
        y: y + radius * angle.sin(),
        z,
        orientation: (angle + std::f32::consts::PI) % std::f32::consts::TAU,
        lifetime_ms: 60000,
        despawn: SummonDespawn::TimedOrCorpse,
    }
}

pub(crate) fn split(ctx: &ReducerContext, guid: u64, victim: u64) {
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if unit.entry != JANDICE || unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return;
    }
    // Invisible_Timer < diff, whereas the corpse rises at equality.
    pause(ctx, &mut unit, HIDDEN_MS + 1);
    unit.faction_template = 35;
    unit.unit_flags |= NOT_SELECTABLE;
    let unit = unit.update(ctx);
    crate::aoi::refresh_entity(ctx, guid);
    let center = crate::world::position(ctx, &unit).point();
    let attackers = crate::threat::ranked(ctx, guid);
    for target in illusion_targets(&attackers, victim, |n| ctx.rng().gen_range(0..n)) {
        let mut at = illusion_location(
            center,
            ctx.rng().gen_range(0.0..std::f32::consts::TAU),
            ctx.rng().gen_range(0.0..10.0),
        );
        at.z = crate::terrain::walking_z(ctx, MAP, unit.instance_id, at.x, at.y, at.z, at.z);
        match place_temporary_summon(ctx, &unit, ILLUSION, at) {
            Ok(add) => {
                crate::combat::arm_creature_engagement(ctx, add, target, true);
            }
            Err(error) => spacetimedb::log::warn!("Jandice illusion: {error}"),
        }
    }
}

fn illusion_targets(
    attackers: &[(u64, i64)],
    victim: u64,
    mut roll: impl FnMut(usize) -> usize,
) -> [u64; 10] {
    if attackers.is_empty() {
        return [victim; 10];
    }
    std::array::from_fn(|_| attackers[roll(attackers.len())].0)
}

fn dismiss(ctx: &ReducerContext, boss: &WorldEntity) {
    let origins = ctx.db.game_creature_ai_summon_origin();
    for illusion in ctx.db.game_world_entity().by_entry().filter(ILLUSION) {
        if illusion.instance_id == boss.instance_id
            && origins
                .creature_guid()
                .find(illusion.guid)
                .is_some_and(|origin| origin.summoner_guid == boss.guid)
        {
            crate::creatures::despawn_creature_entity(ctx, illusion.guid);
        }
    }
}

impl ScholomancePhase {
    fn breaks_illusions(&mut self, amount: u32) -> bool {
        self.damage = self.damage.saturating_add(amount);
        self.damage > 500
    }
}

pub(crate) fn damage(ctx: &ReducerContext, unit: &WorldEntity, amount: u32) {
    if unit.entry != JANDICE || unit.map_id != MAP || unit.instance_id == 0 || hidden(unit) {
        return;
    }
    let phases = ctx.db.game_scholomance_phase();
    if let Some(mut phase) = phases.creature_guid().find(unit.guid) {
        if phase.breaks_illusions(amount) {
            forget(ctx, unit.guid);
            dismiss(ctx, unit);
        } else {
            phases.creature_guid().update(phase);
        }
    }
}

pub(super) fn death_cast(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if !crate::instance::run_is_live(ctx, death.instance_id, MAP) {
        return;
    }
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(death.creature_guid) else {
        return;
    };
    let request = death_spell(unit.entry, unit.guid, unit.level as u8);
    if unit.entry == JANDICE {
        forget(ctx, unit.guid);
        dismiss(ctx, &unit);
        if hidden(&unit) {
            unit = reveal(ctx, unit);
        }
    }
    if spell::start_creature_spell(ctx, request).is_ok() && unit.entry == JANDICE {
        drop_journal(ctx, &unit);
    }
}

// Patch 1.9+ spell 26096, effect 76 (wild object), target 32 (front left).
fn drop_journal(ctx: &ReducerContext, unit: &WorldEntity) {
    let Some(effect) = ctx.db.game_spell_effect().id().find(26096u64 << 2) else {
        return;
    };
    let mut at = crate::world::position(ctx, unit);
    let angle = at.orientation + std::f32::consts::FRAC_PI_4;
    at.x += effect.radius_yd * angle.cos();
    at.y += effect.radius_yd * angle.sin();
    at.z = crate::terrain::walking_z(ctx, MAP, unit.instance_id, at.x, at.y, at.z, at.z);
    let journal = ObjectSummon {
        entry: 180794,
        seconds: 0,
        x_bits: 0,
        y_bits: 0,
        z_bits: 0,
        orientation_bits: 0,
    };
    if let Err(error) = journal.place_at(ctx, (MAP, unit.instance_id), at, 0, [0.; 4]) {
        spacetimedb::log::warn!("Jandice journal: {error}");
    }
}

fn death_spell(entry: u32, guid: u64, level: u8) -> spell::CreatureSpellStart {
    spell::CreatureSpellStart {
        caster_guid: guid,
        caster_level: level,
        spell_id: if entry == JANDICE { 26096 } else { 17689 },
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
    let burst = death_spell(UNSTABLE_CORPSE, 42, 57);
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
        open_gates(ctx, unit);
    } else {
        restore(ctx, unit);
    }
}

pub(super) fn open_gates(ctx: &ReducerContext, unit: &WorldEntity) {
    for door in [177375, 177377, 177376, 177372, 177373, 177371] {
        set_object(ctx, unit, door, true);
    }
}

// SetData always rechecks the six faculty deaths, even for a Scryer
// GameObject. A player entering an empty instance also runs restore.
pub(crate) fn darkreaver(ctx: &ReducerContext, instance: u64, state: u8) {
    upsert_state_row(ctx, instance, key(MAP, 15), state, 0);
    if let Some(player) = ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((MAP, instance))
        .filter(WorldEntity::is_player)
        .min_by_key(|u| u.guid)
    {
        restore(ctx, &player);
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
    upsert_state_row(ctx, instance, GANDLING, 4, 0);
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

#[test]
fn reanimation_keeps_the_unit_alive_and_preserves_unrelated_pose_bits() {
    let mut unit = WorldEntity::blank(42, MAP, 1, [0.; 4]);
    unit.entry = REANIMATED_CORPSE;
    unit.health = 50;
    unit.max_health = 150;
    unit.unit_bytes_1 = 0x1200;
    unit.dynamic_flags = 1;
    unit.target_guid = 99;
    fall(&mut unit);
    assert!(paused(&unit));
    assert!(!hidden(&unit));
    assert!(!unit.dead);
    assert_eq!((unit.health, unit.unit_bytes_1), (1, 0x1207));
    stand(&mut unit);
    assert!(!paused(&unit));
    assert_eq!(
        (
            unit.health,
            unit.unit_bytes_1,
            unit.dynamic_flags,
            unit.target_guid
        ),
        (150, 0x1200, 1, 0)
    );
}

#[test]
fn illusions_break_only_above_five_hundred_damage_and_resist_magic_only() {
    let mut phase = ScholomancePhase {
        creature_guid: 42,
        due_ms: u64::MAX,
        damage: 0,
    };
    assert!(!phase.breaks_illusions(499));
    assert!(!phase.breaks_illusions(1));
    assert!(phase.breaks_illusions(1));
    let mut unit = WorldEntity::blank(42, MAP, 1, [10., 8., 6., 0.]);
    unit.entry = JANDICE;
    unit.unit_flags |= NOT_SELECTABLE;
    assert!(hidden(&unit) && paused(&unit));
    assert!(!illusion_immunity(&unit, 0x7e));
    let at = illusion_location((10., 8., 6.), 0., 10.);
    assert_eq!((at.x, at.y, at.z), (20., 8., 6.));
    assert_eq!(at.orientation, std::f32::consts::PI);
    assert_eq!(at.lifetime_ms, 60000);
    assert_eq!(at.despawn, SummonDespawn::TimedOrCorpse);
    unit.entry = ILLUSION;
    assert!(!paused(&unit));
    assert!(!illusion_immunity(&unit, 1));
    for school in 1..=6 {
        assert!(illusion_immunity(&unit, 1 << school));
    }
    unit.instance_id = 0;
    assert!(!illusion_immunity(&unit, 2));
}

#[test]
fn jandice_triggers_drop_journal_from_her_corpse() {
    let request = death_spell(JANDICE, 42, 61);
    assert_eq!(request.spell_id, 26096);
    assert_eq!(request.mode, spell::CreatureSpellStartMode::Triggered);
    assert_eq!(request.target, spell::CreatureSpellTarget::Unit(42));
    assert_eq!(
        request.admission,
        spell::CreatureSpellCasterAdmission::DeadCreatureCallback
    );
}

#[test]
fn a_wave_draws_ten_attackers_with_replacement_including_the_victim() {
    let mut picks = [0, 1, 1, 0, 0, 1, 0, 0, 1, 0].into_iter();
    assert_eq!(
        illusion_targets(&[(42, 300), (55, 120)], 42, |n| {
            assert_eq!(n, 2);
            picks.next().unwrap()
        }),
        [42, 55, 55, 42, 42, 55, 42, 42, 55, 42]
    );
    assert_eq!(illusion_targets(&[], 42, |_| panic!()), [42; 10]);
}
