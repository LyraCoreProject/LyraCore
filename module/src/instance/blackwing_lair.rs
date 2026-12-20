//! vmangos d9173eca blackwing_lair.h and instance_blackwing_lair.cpp.
//! Bit positions are the persisted TYPE_* encounter numbers.

use spacetimedb::ReducerContext;

use crate::creatures::blackwing::{self, game_blackwing_wave, victor};
use crate::encounter::dungeons::notifications;

use super::{game_gameobject, game_instance, live_instance_for};
use crate::encounter::{
    get_encounter_state, set_encounter_state, ENCOUNTER_DONE, ENCOUNTER_FAILED,
    ENCOUNTER_IN_PROGRESS,
};
use crate::{game_world_entity, CreatureSpawn, GameObject, WorldEntity};

const MAP: u32 = 469;
const EGG: u32 = 177807;
const ORB: u32 = 177808;
const EGGS_COUNT: usize = 30;
const ENTRANCE: u32 = 176964;
const RAZORGORE: u8 = 1;
const VAELASTRASZ: u8 = 1 << 1;
const LASHLAYER: u8 = 1 << 2;
const FIREMAW: u8 = 1 << 3;
const EBONROC: u8 = 1 << 4;
const FLAMEGOR: u8 = 1 << 5;
const CHROMAGGUS: u8 = 1 << 6;
const NEFARIAN: u8 = 1 << 7;
const DRAKES: u8 = FIREMAW | EBONROC | FLAMEGOR;

// instance_blackwing_lair.cpp::Save/Load retains the roll, never a live pull.
#[derive(spacetimedb::SpacetimeType)]
pub struct BlackwingSave {
    drake_colors: Option<u8>,
    scepter: Option<notifications::SavedScepter>,
}

pub(super) fn snapshot(ctx: &ReducerContext, map: u32, instance: u64) -> Option<BlackwingSave> {
    if map != MAP {
        return None;
    }
    let drake_colors = victor::colors(ctx, instance);
    let scepter = notifications::save_scepter(ctx, instance);
    (drake_colors.is_some() || scepter.is_some()).then_some(BlackwingSave {
        drake_colors,
        scepter,
    })
}

impl BlackwingSave {
    pub(super) fn restore(self, ctx: &ReducerContext, instance: u64) {
        if let Some(colors) = self.drake_colors {
            victor::restore_colors(ctx, instance, colors);
        }
        if let Some(scepter) = self.scepter {
            scepter.restore(ctx, instance);
        }
    }
}

// SetData(DONE) reopens fight entrances too. OnObjectCreate only restores
// progression doors, including Chromaggus's already opened side door.
fn doors_on_death(killed: u8) -> &'static [u32] {
    match killed {
        RAZORGORE => &[ENTRANCE, 176965],
        VAELASTRASZ => &[176965, 179364],
        LASHLAYER => &[179365],
        CHROMAGGUS => &[179117],
        NEFARIAN => &[176966],
        _ => &[],
    }
}

fn opened_by(entry: u32) -> u8 {
    match entry {
        176965 => RAZORGORE,
        179364 => VAELASTRASZ,
        179365 => LASHLAYER,
        179116 | 179117 => CHROMAGGUS,
        _ => 0,
    }
}

// GetData addresses the eight bosses in TYPE_* order. Completed kills survive
// population eviction in the run mask, while attempts belong to the population.
const BOSSES: [u32; 8] = [12435, 13020, 12017, 11983, 14601, 11981, 14020, 11583];

fn boss(entry: u32) -> u8 {
    BOSSES
        .iter()
        .position(|&id| id == entry)
        .map_or(0, |index| 1 << index)
}

pub(crate) fn data(ctx: &ReducerContext, instance: u64, field: u32) -> Option<u32> {
    let entry = *BOSSES.get(field as usize)?;
    let run = live_instance_for(ctx, instance, MAP)?;
    let state = if run.blackwing_done & (1 << field) != 0 {
        ENCOUNTER_DONE
    } else {
        get_encounter_state(ctx, instance, entry)
    };
    Some(script_state(state))
}

// vmangos FAIL and DONE have the opposite numbering to the native states.
fn script_state(state: u8) -> u32 {
    match state {
        ENCOUNTER_FAILED => 2,
        ENCOUNTER_DONE => 3,
        state => u32::from(state),
    }
}

const MIND_EXHAUSTION: u32 = 23958;
const POSSESS: u32 = 19832;

fn take_control(
    destroyed: usize,
    exhausted: bool,
    possessed: bool,
    evading: bool,
    fighting: bool,
    mut cast: impl FnMut(u32) -> bool,
) -> bool {
    destroyed < EGGS_COUNT
        && !exhausted
        && !possessed
        && !evading
        && fighting
        && cast(MIND_EXHAUSTION)
        && cast(POSSESS)
}

// GOHello_go_orb_of_domination always consumes the use, even on a failed cast.
pub(crate) fn use_orb(ctx: &ReducerContext, orb: &GameObject, player: &WorldEntity) {
    if orb.map_id != MAP
        || live_instance_for(ctx, orb.instance_id, MAP)
            .is_none_or(|run| run.blackwing_done & RAZORGORE != 0)
    {
        return;
    }
    let find = |entry: u32| {
        ctx.db
            .game_world_entity()
            .by_entry()
            .filter(entry)
            .find(|u| !u.dead && u.map_id == MAP && u.instance_id == orb.instance_id)
    };
    let Some(boss) = find(BOSSES[0]) else { return };
    if !take_control(
        destroyed_eggs(ctx, orb.instance_id).count(),
        crate::spell::has_aura(ctx, player.guid, MIND_EXHAUSTION),
        crate::spell::charm::possessor_of(ctx, boss.guid).is_some(),
        crate::creatures::eventai::movement::returning_home(ctx, boss.guid),
        crate::combat::is_engaged(ctx, boss.guid),
        |spell| {
            let target = if spell == POSSESS {
                boss.guid
            } else {
                player.guid
            };
            crate::spell::cast_triggered(ctx, player.guid, spell, player.level as u8, target)
                .is_ok()
        },
    ) {
        return;
    }
    if let Some(trigger) = find(14453) {
        crate::threat::add_threat(ctx, boss.guid, trigger.guid, 100);
        crate::native::aura::channel_values(ctx, trigger.guid, Some(boss.guid), 23014);
    }
}

// go_egg_razAI::OnUse consumes the egg for any user. Keep the hidden copies
// until failure so each GUID contributes once and no timer brings it back.
pub(crate) fn use_egg(ctx: &ReducerContext, egg: &mut GameObject, user: &WorldEntity) -> bool {
    if egg.template_entry != EGG || egg.map_id != MAP || egg.instance_id == 0 {
        return false;
    }
    if live_instance_for(ctx, egg.instance_id, MAP)
        .is_some_and(|run| run.blackwing_done & RAZORGORE == 0)
    {
        egg.state = 1;
        egg.despawned = true;
        egg.respawn_at_micros = 0;
        // The caller persists this egg after the use callback.
        let last = destroyed_eggs(ctx, egg.instance_id).count() + 1 == EGGS_COUNT;
        let wave = last
            .then(|| {
                ctx.db
                    .game_blackwing_wave()
                    .instance_id()
                    .find(egg.instance_id)
            })
            .flatten();
        if user.entry == BOSSES[0] && !user.is_player() {
            razorgore_broke_egg(ctx, user, last);
        }
        if last {
            blackwing::retreat(ctx, egg.instance_id);
            if let Some(wave) = wave {
                blackwing::restore_razorgore(ctx, &wave);
            }
        }
    }
    true
}

// go_egg_razAI::OnUse: a possessed Razorgore sometimes boasts. Breaking the
// last egg strips his auras, which ends the possession, before Warming Flames.
const EGG_LINES: [u32; 3] = [9961, 9962, 9963];
pub(crate) const MAX_HEALTH_DURING_POSSESSION: u32 = 450_000;
const WARMING_FLAMES: u32 = 23040;

fn egg_line(roll: u32) -> Option<u32> {
    EGG_LINES.get(roll as usize).copied()
}

fn razorgore_broke_egg(ctx: &ReducerContext, razorgore: &WorldEntity, last: bool) {
    use spacetimedb::rand::Rng;
    if let Some(text) = egg_line(ctx.rng().gen_range(0..=5)) {
        crate::encounter::dungeons::dialogue::say_by_guid(ctx, razorgore.guid, text);
    }
    if !last {
        return;
    }
    let auras: Vec<_> = crate::spell::auras_on(ctx, razorgore.guid).collect();
    crate::spell::shed_auras(ctx, auras);
    if let Some(mut unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(razorgore.guid)
        .filter(|u| !u.dead && u.max_health != MAX_HEALTH_DURING_POSSESSION)
    {
        unit.max_health = MAX_HEALTH_DURING_POSSESSION;
        unit.health = unit.health.min(MAX_HEALTH_DURING_POSSESSION);
        let _ = unit.update(ctx);
    }
    if let Err(error) = crate::spell::cast_triggered(
        ctx,
        razorgore.guid,
        WARMING_FLAMES,
        razorgore.level as u8,
        razorgore.guid,
    ) {
        spacetimedb::log::warn!("Razorgore Warming Flames: {error}");
    }
}

// Load restores the raid lockout, but neither DATA_EGG nor an active pull.
pub(crate) fn restart(ctx: &ReducerContext) {
    for run in ctx.db.game_instance().by_map().filter(MAP) {
        let instance = run.instance_id;
        let state = get_encounter_state(ctx, instance, BOSSES[0]);
        if !restore_eggs_on_load(run.blackwing_done, state) {
            continue;
        }
        blackwing::stop_waves(ctx, instance);
        for egg in destroyed_eggs(ctx, instance) {
            crate::gameobject::respawn(ctx, egg);
        }
        if state == ENCOUNTER_IN_PROGRESS {
            record(
                ctx,
                instance,
                BOSSES[0],
                crate::encounter::ENCOUNTER_NOT_STARTED,
            );
            set_doors(ctx, instance, &[ENTRANCE], true);
        }
    }
}

fn restore_eggs_on_load(done: u8, state: u8) -> bool {
    done & RAZORGORE == 0 && state != ENCOUNTER_DONE
}

fn destroyed_eggs(ctx: &ReducerContext, instance_id: u64) -> impl Iterator<Item = GameObject> + '_ {
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((EGG, MAP, instance_id))
        .filter(|egg| egg.despawned && egg.state == 1 && egg.respawn_at_micros == 0)
}

fn set_doors(ctx: &ReducerContext, instance_id: u64, entries: &[u32], open: bool) {
    for &entry in entries {
        for mut door in
            ctx.db
                .game_gameobject()
                .by_template_scope()
                .filter((entry, MAP, instance_id))
        {
            door.state = u8::from(open);
            door.respawn_at_micros = 0;
            door.update(ctx);
        }
    }
}

fn record(ctx: &ReducerContext, instance: u64, entry: u32, state: u8) {
    set_encounter_state(ctx, instance, entry, state)
        .expect("boss entries are outside reserved IDs");
}

fn fail_razorgore(ctx: &ReducerContext, unit: &WorldEntity) {
    let instance = unit.instance_id;
    blackwing::stop_waves(ctx, instance);
    if unit.dead {
        // MortPhaseUn: each living player casts Explosion on themselves.
        for guid in super::players_in(ctx, MAP, instance) {
            let Some(player) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(guid)
                .filter(|p| !p.dead)
            else {
                continue;
            };
            if let Err(error) =
                crate::spell::cast_triggered(ctx, guid, 20038, player.level as u8, guid)
            {
                spacetimedb::log::warn!("Razorgore Explosion failed on {guid}: {error}");
            }
        }
    }
    record(ctx, instance, 12435, ENCOUNTER_FAILED);
    for egg in destroyed_eggs(ctx, instance) {
        crate::gameobject::respawn(ctx, egg);
    }
    set_doors(ctx, instance, &[ENTRANCE], true);
    if unit.dead {
        crate::creatures::tick::respawn_corpse(ctx, unit.guid);
    }
    if let Some(boss) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(unit.guid)
        .filter(|u| !u.dead)
    {
        blackwing::prepare_orb(ctx, &boss);
    }
    // SituationInitiale runs on both a premature kill and a return home.
    for entry in [12557u32, 14456, 12416, 12420, 12422] {
        for add in ctx.db.game_world_entity().by_entry().filter(entry) {
            if add.map_id != MAP || add.instance_id != instance {
                continue;
            }
            let distance = crate::world::distance_sq(ctx, unit, &add);
            if matches!(entry, 12557 | 14456) {
                if add.dead && distance <= 150.0 * 150.0 {
                    crate::creatures::tick::respawn_corpse(ctx, add.guid);
                }
            } else if distance <= 250.0 * 250.0 {
                crate::creatures::despawn_creature_entity(ctx, add.guid);
            }
        }
    }
}

fn pull_partner(entry: u32) -> Option<u32> {
    match entry {
        12557 | 14456 => Some(12435),
        12435 => Some(12557),
        _ => None,
    }
}

// Victor starts the final encounter. His temporary copy in Vaelastrasz's
// introduction is unrelated. Nefarian himself reopens the door on evade.
fn entrance(entry: u32) -> Option<u32> {
    match entry {
        12435 => Some(ENTRANCE),
        13020 => Some(176965),
        10162 => Some(176966),
        _ => None,
    }
}

pub(crate) fn evade(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id == MAP
        && unit.entry == 11583
        && unit.instance_id != 0
        && live_instance_for(ctx, unit.instance_id, MAP)
            .is_some_and(|run| run.blackwing_done & NEFARIAN == 0)
    {
        victor::evade(ctx, unit.instance_id);
        record(ctx, unit.instance_id, unit.entry, ENCOUNTER_FAILED);
        set_doors(ctx, unit.instance_id, &[176966], true);
    }
}

pub(crate) fn grethok(ctx: &ReducerContext, unit: &WorldEntity, state: u8) {
    if state == ENCOUNTER_IN_PROGRESS {
        combat(ctx, unit, true);
    } else if live_instance_for(ctx, unit.instance_id, MAP)
        .is_some_and(|run| run.blackwing_done & RAZORGORE == 0)
    {
        record(ctx, unit.instance_id, 12435, state);
        set_doors(ctx, unit.instance_id, &[ENTRANCE], true);
    }
}

fn encounter_entry(entry: u32, engaged: bool) -> Option<u32> {
    match entry {
        10162 => Some(11583),
        11583 => None,
        12557 | 14456 if engaged => Some(12435),
        _ => (boss(entry) != 0).then_some(entry),
    }
}

pub(crate) fn combat(ctx: &ReducerContext, unit: &WorldEntity, engaged: bool) {
    if unit.map_id != MAP || unit.instance_id == 0 {
        return;
    }
    let Some(entry) = encounter_entry(unit.entry, engaged) else {
        return;
    };
    if live_instance_for(ctx, unit.instance_id, MAP)
        .is_none_or(|run| run.blackwing_done & boss(entry) != 0)
        || (unit.entry == 10162 && !victor::permanent(ctx, unit))
    {
        return;
    }
    if unit.entry == 13020 && engaged {
        notifications::vael_engaged(ctx, unit.instance_id);
    }
    if unit.entry == 10162 {
        victor::combat(ctx, unit, engaged);
    }
    if !engaged && entry == 12435 {
        fail_razorgore(ctx, unit);
        return;
    }
    record(
        ctx,
        unit.instance_id,
        entry,
        if engaged {
            ENCOUNTER_IN_PROGRESS
        } else {
            ENCOUNTER_FAILED
        },
    );
    if let Some(door) = entrance(unit.entry) {
        set_doors(ctx, unit.instance_id, &[door], !engaged);
    }
    if !engaged {
        return;
    }
    let Some(partner) = pull_partner(unit.entry) else {
        return;
    };
    let units = ctx.db.game_world_entity();
    if let Some(other) = units
        .by_entry()
        .filter(partner)
        .find(|other| other.map_id == MAP && other.instance_id == unit.instance_id && !other.dead)
    {
        if !crate::combat::is_engaged(ctx, other.guid) {
            crate::creatures::eventai::start_zone_combat(ctx, other.guid);
        }
    }
    if unit.entry == 12435 {
        if destroyed_eggs(ctx, unit.instance_id).count() < EGGS_COUNT {
            blackwing::start_waves(ctx, unit);
        }
        crate::creatures::eventai::start_zone_combat(ctx, unit.guid);
    }
}

pub(crate) fn creature_died(ctx: &ReducerContext, map: u32, instance: u64, entry: u32, guid: u64) {
    if map != MAP || instance == 0 {
        return;
    }
    let killed = boss(entry);
    if killed == 0 {
        return;
    }
    let Some(mut run) = live_instance_for(ctx, instance, MAP) else {
        return;
    };
    if run.blackwing_done & killed != 0 {
        return;
    }
    if killed == RAZORGORE && destroyed_eggs(ctx, instance).count() < EGGS_COUNT {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
            fail_razorgore(ctx, &unit);
        }
        return;
    }
    if killed == NEFARIAN {
        notifications::nefarian_died(ctx, instance);
    }
    record(ctx, instance, entry, ENCOUNTER_DONE);
    run.blackwing_done |= killed;
    ctx.db.game_instance().instance_id().update(run);
    if killed == RAZORGORE {
        blackwing::stop_waves(ctx, instance);
        blackwing::release(ctx, instance);
    }
    set_doors(ctx, instance, doors_on_death(killed), true);
}

pub(crate) fn restore_object(ctx: &ReducerContext, object: &mut GameObject) {
    let hide = matches!(object.template_entry, EGG | ORB);
    let required = if hide {
        RAZORGORE
    } else {
        opened_by(object.template_entry)
    };
    if required != 0
        && object.map_id == MAP
        && object.instance_id != 0
        && live_instance_for(ctx, object.instance_id, MAP)
            .is_some_and(|run| run.blackwing_done & required != 0)
    {
        if hide || required == LASHLAYER {
            object.despawned = true;
        } else {
            object.state = 1;
        }
        object.respawn_at_micros = 0;
    }
}

// OnCreatureRespawn skips the suppression room after Lashlayer and the drakes'
// guards only after all three deaths. A kill never despawns living guards.
fn required_kills(entry: u32) -> u8 {
    match entry {
        12557 | 14456 => RAZORGORE,
        10162 => NEFARIAN,
        14022..=14025 | 12458 | 12463..=12465 | 12467 | 12468 => LASHLAYER,
        12459 | 12457 | 12460 | 13996 | 12461 => DRAKES,
        _ => boss(entry),
    }
}

fn defeated(done: u8, entry: u32) -> bool {
    let required = required_kills(entry);
    required != 0 && done & required == required
}

pub(crate) fn blocks_respawn(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    if spawn.map_id != MAP || spawn.instance_id == 0 {
        return false;
    }
    // The Vaelastrasz event summons a temporary copy of Lord Victor Nefarius.
    if spawn.entry == 10162 && spawn.source_guid == 0 {
        return false;
    }
    live_instance_for(ctx, spawn.instance_id, MAP)
        .is_some_and(|run| defeated(run.blackwing_done, spawn.entry))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_orb_requires_a_free_fighting_boss_and_successful_exhaustion_before_possession() {
        for (eggs, tired, held, evade, fight) in [
            (30, false, false, false, true),
            (29, true, false, false, true),
            (29, false, true, false, true),
            (29, false, false, true, true),
            (29, false, false, false, false),
        ] {
            assert!(!take_control(
                eggs,
                tired,
                held,
                evade,
                fight,
                |_| unreachable!()
            ));
        }
        for failure in [23958, 19832, 0] {
            let mut casts = Vec::new();
            let success = take_control(29, false, false, false, true, |spell| {
                casts.push(spell);
                spell != failure
            });
            assert_eq!(success, failure == 0);
            assert_eq!(
                casts,
                if failure == 23958 {
                    vec![23958]
                } else {
                    vec![23958, 19832]
                }
            );
        }
    }

    #[test]
    fn restart_restores_eggs_only_for_unfinished_razorgore() {
        assert!(restore_eggs_on_load(0, ENCOUNTER_IN_PROGRESS));
        assert!(restore_eggs_on_load(VAELASTRASZ, ENCOUNTER_FAILED));
        assert!(!restore_eggs_on_load(RAZORGORE, ENCOUNTER_IN_PROGRESS));
        assert!(!restore_eggs_on_load(0, ENCOUNTER_DONE));
    }

    #[test]
    fn razorgore_boasts_on_half_of_his_egg_breaks() {
        assert_eq!(
            (0..=5).map(egg_line).collect::<Vec<_>>(),
            [Some(9961), Some(9962), Some(9963), None, None, None]
        );
        assert_eq!(BOSSES[0], 12435);
        assert_eq!(MAX_HEALTH_DURING_POSSESSION, 450_000);
        assert_eq!(WARMING_FLAMES, 23040);
    }

    #[test]
    fn blackwing_doors_distinguish_death_from_creation() {
        assert_eq!(doors_on_death(boss(12435)), &[176964, 176965]);
        assert_eq!(doors_on_death(boss(13020)), &[176965, 179364]);
        assert_eq!(opened_by(176965), RAZORGORE);
        assert_eq!(opened_by(179364), VAELASTRASZ);
        assert_eq!(doors_on_death(boss(14020)), &[179117]);
        assert_eq!(opened_by(179116), CHROMAGGUS);
        assert_eq!(opened_by(179117), CHROMAGGUS);
        assert_eq!(doors_on_death(boss(11583)), &[176966]);
        for entry in [176964, 179115, 176966] {
            assert_eq!(opened_by(entry), 0);
        }
        assert_eq!(boss(10162), 0);
        assert!(defeated(boss(11583), 10162));
        assert!(!defeated(boss(13020), 10162));
        for entry in [12557, 14456] {
            assert!(defeated(RAZORGORE, entry));
            assert!(!defeated(VAELASTRASZ, entry));
        }
    }

    #[test]
    fn only_encounter_starters_control_their_entrances() {
        assert_eq!(entrance(12435), Some(176964));
        assert_eq!(entrance(13020), Some(176965));
        assert_eq!(entrance(10162), Some(176966));
        for entry in [11583, 12017, 11983, 14601, 11981, 14020] {
            assert_eq!(entrance(entry), None);
        }
    }

    #[test]
    fn blackwing_pulls_and_returns_use_the_boss_encounter() {
        assert_eq!(script_state(ENCOUNTER_IN_PROGRESS), 1);
        assert_eq!(script_state(ENCOUNTER_FAILED), 2);
        assert_eq!(script_state(ENCOUNTER_DONE), 3);
        for guard in [12557, 14456] {
            assert_eq!(pull_partner(guard), Some(12435));
            assert_eq!(encounter_entry(guard, true), Some(12435));
            assert_eq!(encounter_entry(guard, false), None);
        }
        assert_eq!(pull_partner(12435), Some(12557));
        for engaged in [true, false] {
            for boss in [12435, 13020, 12017, 11983, 14601, 11981, 14020] {
                assert_eq!(encounter_entry(boss, engaged), Some(boss));
            }
            assert_eq!(encounter_entry(10162, engaged), Some(11583));
            assert_eq!(encounter_entry(11583, engaged), None);
            assert_eq!(encounter_entry(12416, engaged), None);
        }
    }

    #[test]
    fn blackwing_guards_require_three_distinct_drakes() {
        for guard in [12459, 12457, 12460, 13996, 12461] {
            for missing in [11983, 14601, 11981] {
                let done = [12017, 11983, 14601, 11981, 11983]
                    .into_iter()
                    .filter(|entry| *entry != missing)
                    .fold(0, |done, entry| done | boss(entry));
                assert!(!defeated(done, guard));
                assert!(defeated(done | boss(missing), guard));
            }
        }
        assert!(defeated(boss(12017), 12468));
        assert!(!defeated(u8::MAX, 12466));
        assert!(defeated(FIREMAW, 11983));
        assert!(!defeated(FIREMAW, 14601));
    }
}
