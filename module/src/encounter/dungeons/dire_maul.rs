//! Dire Maul. A world port drops the entity before the relocation hook
//! and recreates it at login. Remember only players currently inside the run.
pub(crate) mod ritual;
pub(crate) mod tribute;

use super::*;
use crate::creatures::{eventai::mobility::SummonDespawn, place_temporary_summon, SummonLocation};
use crate::encounter::{EncounterSignal, ENCOUNTER_NOT_STARTED};
use spacetimedb::table;

pub(crate) const ALZZIN: u32 = key(DIRE_MAUL, 11);
pub(crate) const CRUMBLE_WALL: u32 = 177220;
pub(crate) const CORRUPT_VINE: u32 = 179502;
const FELVINE_SHARD: u32 = 179559;
const SPECIAL: u8 = 4;

// TYPE_SPEAK_ECORCEFER uses GO_DOOR_ALZZIN_IN if present. The delayed
// gossip command separately opens spawn 363231 (entry 176907).
pub(crate) fn ironbark(ctx: &ReducerContext, instance: u64) {
    use crate::game_gameobject_template;

    const DOOR: u32 = 181496;
    if let Some(door) = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((DOOR, DIRE_MAUL, instance))
        .find(|go| !go.despawned)
    {
        if let Some(template) = ctx.db.game_gameobject_template().entry().find(DOOR) {
            crate::gameobject::use_door_or_button(ctx, door, &template);
        }
    }
    upsert_state_row(ctx, instance, key(DIRE_MAUL, 5), ENCOUNTER_DONE, 0);
}

// instance_dire_maul::SetData(TYPE_ALZZIN). GetData returns the script value,
// while the encounter state uses LyraCore's numbering for DONE and FAIL.
fn alzzin_transition(previous: u8, signal: EncounterSignal) -> Option<(u8, u32)> {
    use EncounterSignal::*;
    let next = match signal {
        Reset => (ENCOUNTER_NOT_STARTED, 0),
        Begin => (ENCOUNTER_IN_PROGRESS, 1),
        Fail => (ENCOUNTER_FAILED, 2),
        Complete => (ENCOUNTER_DONE, 3),
        BreakAlzzinCrumbleWall => (SPECIAL, 4),
        _ => return None,
    };
    (previous != ENCOUNTER_DONE && previous != next.0).then_some(next)
}

pub(crate) fn notify(
    ctx: &ReducerContext,
    source: &crate::WorldEntity,
    signal: EncounterSignal,
) -> Result<(), String> {
    if source.entry != 11492 {
        return Err(format!(
            "unexpected Alzzin notification from {}",
            source.entry
        ));
    }
    alzzin_event(ctx, source.instance_id, signal);
    Ok(())
}

crate::game_hook!(on_creature_death, fn alzzin_died(ctx, payload) {
    if payload.entry == 11492 && crate::instance::run_is_live(ctx, payload.instance_id, DIRE_MAUL) {
        alzzin_event(ctx, payload.instance_id, EncounterSignal::Complete);
    }
});

fn alzzin_event(ctx: &ReducerContext, instance: u64, signal: EncounterSignal) {
    let previous = get_encounter_state(ctx, instance, ALZZIN);
    let Some((state, data)) = alzzin_transition(previous, signal) else {
        return;
    };
    upsert_state_row(ctx, instance, ALZZIN, state, data);
    match state {
        SPECIAL => set_object_in(ctx, DIRE_MAUL, instance, CRUMBLE_WALL, true),
        ENCOUNTER_DONE => {
            set_object_in(ctx, DIRE_MAUL, instance, CORRUPT_VINE, true);
            for shard in ctx
                .db
                .game_gameobject()
                .by_template_scope()
                .filter((FELVINE_SHARD, DIRE_MAUL, instance))
                .filter(|go| go.despawned)
            {
                let spawn = crate::gameobject::spawn_guid_of(ctx, &shard);
                if let Err(error) =
                    crate::gameobject::summon_from_relay(ctx, (DIRE_MAUL, instance), spawn, 60)
                {
                    spacetimedb::log::warn!("Felvine Shard {spawn}: {error}");
                }
            }
        }
        _ => {}
    }
}

#[test]
fn alzzin_breaks_the_wall_once_and_death_releases_shards_once() {
    use EncounterSignal::*;
    assert_eq!(
        alzzin_transition(ENCOUNTER_NOT_STARTED, BreakAlzzinCrumbleWall),
        Some((SPECIAL, 4))
    );
    assert_eq!(alzzin_transition(SPECIAL, BreakAlzzinCrumbleWall), None);
    assert_eq!(
        alzzin_transition(SPECIAL, Complete),
        Some((ENCOUNTER_DONE, 3))
    );
    assert_eq!(
        alzzin_transition(ENCOUNTER_NOT_STARTED, Complete),
        Some((ENCOUNTER_DONE, 3))
    );
    for signal in [Complete, BreakAlzzinCrumbleWall, Reset] {
        assert_eq!(alzzin_transition(ENCOUNTER_DONE, signal), None);
    }
}

#[test]
fn alzzin_preserves_script_values_across_failed_pulls() {
    use EncounterSignal::*;
    assert_eq!(
        alzzin_transition(ENCOUNTER_NOT_STARTED, Begin),
        Some((ENCOUNTER_IN_PROGRESS, 1))
    );
    assert_eq!(
        alzzin_transition(ENCOUNTER_IN_PROGRESS, Fail),
        Some((ENCOUNTER_FAILED, 2))
    );
    assert_eq!(
        alzzin_transition(ENCOUNTER_FAILED, Reset),
        Some((ENCOUNTER_NOT_STARTED, 0))
    );
    assert_eq!(alzzin_transition(ENCOUNTER_IN_PROGRESS, RecordTime), None);
}

pub(super) const MOLDAR: u32 = key(DIRE_MAUL, 10);
pub(crate) fn suit_used(ctx: &ReducerContext, instance: u64) {
    upsert_state_row(ctx, instance, key(DIRE_MAUL, 8), ENCOUNTER_DONE, 3);
}
pub(crate) fn trap_repaired(ctx: &ReducerContext, instance: u64) {
    upsert_state_row(ctx, instance, key(DIRE_MAUL, 7), ENCOUNTER_DONE, 3);
}

const INNER_KEY: u32 = 18268;
const KING_AURA: u32 = 22799;
pub(super) const CHORUSH: u32 = 14324;

#[table(accessor = game_dire_maul_visit, index(accessor = by_instance, btree(columns = [instance_id])))]
pub struct DireMaulVisit {
    #[primary_key]
    pub character_guid: u64,
    pub instance_id: u64,
}
crate::outside_table_catalog!(game_dire_maul_visit);

crate::character_owned!(delete, fn sweep_delete_game_dire_maul_visit(ctx, character_guid) {
    ctx.db.game_dire_maul_visit().character_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_dire_maul_visit());

fn transition(previous: u64, next: u64) -> (bool, bool) {
    (
        previous != 0 && previous != next,
        next != 0 && next != previous,
    )
}

fn visit(ctx: &ReducerContext, character_guid: u64, next: u64) {
    let visits = ctx.db.game_dire_maul_visit();
    let previous = visits
        .character_guid()
        .find(character_guid)
        .map_or(0, |v| v.instance_id);
    let (leave, enter) = transition(previous, next);
    if leave {
        visits.character_guid().delete(character_guid);
        crate::spell::strip_spell_auras(ctx, character_guid, &[KING_AURA]);
    }
    if enter {
        visits.insert(DireMaulVisit {
            character_guid,
            instance_id: next,
        });
        if get_encounter_state(ctx, next, MOLDAR) != ENCOUNTER_DONE
            && crate::items::item_count(ctx, character_guid, INNER_KEY) != 0
        {
            if let Err(error) = crate::items::remove_items(ctx, character_guid, INNER_KEY, 1) {
                spacetimedb::log::warn!("Dire Maul key on {character_guid}: {error}");
            }
        }
    }
}

pub(super) fn arrived(ctx: &ReducerContext, guid: u64, unit: Option<&WorldEntity>) {
    let next = unit
        .filter(|u| {
            u.map_id == DIRE_MAUL
                && u.instance_id != 0
                && crate::instance::run_is_live(ctx, u.instance_id, DIRE_MAUL)
        })
        .map_or(0, |u| u.instance_id);
    visit(ctx, guid, next);
}

crate::game_hook!(on_logout, fn leave_dire_maul(ctx, payload) {
    visit(ctx, payload.character_guid, 0);
});

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ritual::clear(ctx, instance);
    ctx.db.game_dire_maul_visit().by_instance().delete(instance);
}

pub(super) fn aggro(ctx: &ReducerContext, boss: &WorldEntity) {
    let text = match boss.entry {
        11501 => 9481,
        11489 => {
            let at = crate::world::position(ctx, boss);
            for tree in ctx.db.game_world_entity().by_entry().filter(11459u32) {
                if tree.instance_id == boss.instance_id
                    && tree.map_id == DIRE_MAUL
                    && !tree.dead
                    && at.dist_sq(&crate::world::position(ctx, &tree)) <= 1800.0 * 1800.0
                {
                    crate::creatures::eventai::start_zone_combat(ctx, tree.guid);
                }
            }
            11727
        }
        _ => return,
    };
    if let Some(speaker) = ctx.db.game_world_entity().guid().find(boss.guid) {
        dialogue::say(ctx, speaker, text);
    }
}

pub(crate) fn enrage(ctx: &ReducerContext, guid: u64, victim: u64) {
    if let Some(guard) = ctx.db.game_world_entity().guid().find(guid) {
        dialogue::say(ctx, guard, 9413);
        crate::creatures::call_for_help(ctx, guid, victim, Some(50.0));
    }
}

pub(crate) fn knock_away(ctx: &ReducerContext, caster: u64, target: u64) {
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .is_some_and(|unit| unit.map_id == DIRE_MAUL && matches!(unit.entry, 14321 | 14323 | 14326))
    {
        crate::threat::scale_selected_threat(
            ctx,
            crate::threat::ScaleSelectedThreat {
                creature_guid: caster,
                source_guid: target,
                percent: -50,
            },
        );
    }
}

pub(crate) fn check_observer(ctx: &ReducerContext, guid: u64, victim: u64) {
    let Some(king) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if king.map_id != DIRE_MAUL || king.instance_id == 0 || king.dead {
        return;
    }
    let partner = if king.entry == CHORUSH {
        11501
    } else {
        CHORUSH
    };
    if let Some(observer) = living(ctx, &king, partner).filter(|unit| !unit.in_combat()) {
        let _ = crate::combat::apply_start_attack(ctx, observer.guid, victim);
    }
}

pub(crate) fn invocation(
    boss: crate::world::Position,
    victim: crate::world::Position,
    radii: f32,
) -> Option<crate::world::Position> {
    (boss.dist_sq(&victim).sqrt() - radii > 7.0).then_some(crate::world::Position {
        z: boss.z + 1.0,
        orientation: victim.orientation,
        ..boss
    })
}

fn spirit_location(at: crate::world::Position) -> SummonLocation {
    SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: at.orientation,
        despawn: SummonDespawn::CorpseTimed,
        lifetime_ms: 60_000,
    }
}

pub(super) fn tendris_died(ctx: &ReducerContext, boss: &WorldEntity, killer: u64) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(killer) else {
        return;
    };
    if unit.map_id != boss.map_id || unit.instance_id != boss.instance_id {
        return;
    }
    let location = spirit_location(crate::world::position(ctx, &unit));
    if let Err(error) = place_temporary_summon(ctx, boss, 14566, location) {
        spacetimedb::log::warn!("Ancient Equine Spirit: {error}");
    }
}

pub(super) fn king_died(ctx: &ReducerContext, king: &WorldEntity) {
    match place_temporary_summon(
        ctx,
        king,
        tribute::MIZZLE,
        SummonLocation {
            x: 693.44,
            y: 480.806,
            z: 28.175,
            orientation: 0.02757,
            despawn: SummonDespawn::WithCorpse,
            lifetime_ms: 3_000_000,
        },
    ) {
        Ok(guid) => tribute::summoned(ctx, guid),
        Err(error) => spacetimedb::log::warn!("Mizzle the Crafty: {error}"),
    }
    let Some(observer) = living(ctx, king, CHORUSH) else {
        return;
    };
    if let Err(error) = apply_relay_faction(ctx, observer.guid, 35, false) {
        spacetimedb::log::warn!("Cho'Rush: {error}");
    }
    dialogue::after(ctx, &observer, 9472, 5);
}

#[test]
fn only_run_boundaries_change_the_key_or_kings_aura() {
    assert_eq!(transition(0, 0), (false, false));
    assert_eq!(transition(0, 42), (false, true));
    assert_eq!(transition(42, 42), (false, false));
    assert_eq!(transition(42, 43), (true, true));
    assert_eq!(transition(42, 0), (true, false));
}

#[test]
fn tendris_spirit_uses_the_killers_pose_and_a_corpse_timer() {
    let at = crate::world::Position {
        x: 12.0,
        y: -4.0,
        z: 2.0,
        orientation: 1.5,
    };
    let spirit = spirit_location(at);
    assert_eq!(
        [spirit.x, spirit.y, spirit.z, spirit.orientation],
        at.pose()
    );
    assert_eq!(spirit.despawn, SummonDespawn::CorpseTimed);
    assert_eq!(spirit.lifetime_ms, 60_000);
}

#[test]
fn tendris_invokes_beyond_seven_yards_of_surface_distance_and_keeps_victim_facing() {
    let boss = crate::world::Position {
        x: 12.0,
        y: -4.0,
        z: 2.0,
        orientation: 1.5,
    };
    let mut victim = crate::world::Position {
        x: 21.0,
        orientation: 0.3,
        ..boss
    };
    assert_eq!(invocation(boss, victim, 2.0), None);
    victim.z += 1.0;
    assert_eq!(
        invocation(boss, victim, 2.0).unwrap().pose(),
        [12.0, -4.0, 3.0, 0.3]
    );
}
