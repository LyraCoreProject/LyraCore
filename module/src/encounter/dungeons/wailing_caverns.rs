//! instance_wailing_caverns::SetData. The four Fanglords can die in any order.
pub(crate) mod escort;

use super::{dialogue, get_encounter_state, key, living, upsert_state_row, ENCOUNTER_DONE};
use crate::encounter::{
    get_encounter_data, EncounterSignal, ENCOUNTER_FAILED, ENCOUNTER_IN_PROGRESS,
    ENCOUNTER_NOT_STARTED,
};
use crate::{game_creature_spawn, game_creature_template, game_world_entity, WorldEntity};
use spacetimedb::{ReducerContext, TimeDuration};

pub(super) const MAP: u32 = 43;
const LORDS: [u32; 4] = [3671, 3669, 3670, 3673];
const DISCIPLE: u32 = key(MAP, 4);
const SPECIAL: u32 = 4;
const MUTANUS: u32 = key(MAP, 5);

pub(super) fn encounter(entry: u32) -> Option<u32> {
    if entry == 3654 {
        return Some(MUTANUS);
    }
    LORDS
        .iter()
        .position(|&lord| lord == entry)
        .map(|i| key(MAP, i as u32))
}

fn notification(entry: u32, signal: EncounterSignal) -> Result<(u32, u8), String> {
    let id = encounter(entry).ok_or_else(|| format!("invalid Wailing Caverns source {entry}"))?;
    let state = match signal {
        EncounterSignal::Special if entry == 3671 => SPECIAL as u8,
        EncounterSignal::Reset => ENCOUNTER_NOT_STARTED,
        EncounterSignal::Begin => ENCOUNTER_IN_PROGRESS,
        EncounterSignal::Fail => ENCOUNTER_FAILED,
        EncounterSignal::Complete => ENCOUNTER_DONE,
        _ => return Err(format!("invalid Wailing Caverns signal {signal:?}")),
    };
    Ok((id, state))
}

pub(crate) fn notify(
    ctx: &ReducerContext,
    source: &WorldEntity,
    signal: EncounterSignal,
) -> Result<(), String> {
    let (id, state) = notification(source.entry, signal)?;
    if signal == EncounterSignal::Special && !source.dead {
        let at = crate::world::position(ctx, source);
        let nearest = ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(3840u32)
            .filter(|u| {
                u.map_id == MAP && u.instance_id == source.instance_id && !u.dead && !u.is_player()
            })
            .filter_map(|unit| {
                let p = crate::world::position(ctx, &unit);
                let d = (p.x - at.x).powi(2) + (p.y - at.y).powi(2) + (p.z - at.z).powi(2);
                (d <= 25.).then_some((d, unit.guid))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        if let Some((_, guid)) = nearest {
            crate::creatures::eventai::mobility::force_despawn(ctx, guid, 0)?;
        }
    }
    if state == ENCOUNTER_DONE {
        died(ctx, source, id);
    } else {
        upsert_state_row(ctx, source.instance_id, id, state, 0);
    }
    Ok(())
}

fn nightmare(entry: u32, kind: u8, faction: u32, dead: bool, empty: impl FnOnce() -> bool) -> bool {
    entry != 3653 && kind != crate::spell::CRITTER_TYPE && faction != 35 && (!dead || empty())
}

fn end_nightmare(ctx: &ReducerContext, instance: u64) {
    // Use the original template faction, before any temporary combat overrides.
    let victims: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((MAP, instance))
        .filter(|unit| !unit.is_player() && unit.owner_guid == 0)
        .filter(|unit| {
            ctx.db
                .game_creature_template()
                .entry()
                .find(unit.entry)
                .is_some_and(|t| {
                    nightmare(
                        unit.entry,
                        t.creature_type,
                        t.faction_template,
                        unit.dead,
                        || crate::loot::corpse_is_looted(ctx, unit.guid, unit.money),
                    )
                })
        })
        .map(|unit| (unit.guid, unit.dead))
        .collect();
    let spawns = ctx.db.game_creature_spawn();
    let now = crate::time::now(ctx);
    for (guid, dead) in victims {
        let Some(mut spawn) = spawns.guid().find(guid) else {
            crate::creatures::despawn_creature_entity(ctx, guid);
            continue;
        };
        if dead {
            // Let the next decay pass keep the original respawn roll and finish
            // dispatching Mutanus's death before his corpse disappears.
            spawn.despawn_at = now;
        } else {
            crate::creatures::despawn_creature_entity(ctx, guid);
            let (_, delay) = spawn.respawn_delays(ctx.random(), ctx.random());
            spawn.despawn_at = crate::time::timer_never(ctx);
            spawn.respawn_at = now
                .checked_add(TimeDuration::from_micros(i64::from(delay) * 1_000_000))
                .unwrap_or_else(|| crate::time::timer_never(ctx));
        }
        spawns.guid().update(spawn);
    }
}

fn disciple_menu(ctx: &ReducerContext, guid: u64) {
    if let Err(error) = crate::creatures::set_creature_gossip_menu(ctx, guid, 202) {
        spacetimedb::log::warn!("Disciple of Naralex: {error}");
    }
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == 3678 && get_encounter_data(ctx, unit.instance_id, DISCIPLE) == SPECIAL {
        disciple_menu(ctx, unit.guid);
    }
}

fn lord_events(id: u32, done: impl Fn(u32) -> bool) -> (bool, bool) {
    let first = id != key(MAP, 3) && (0..3).filter(|&i| done(key(MAP, i))).count() == 1;
    (first, (0..4).all(|i| done(key(MAP, i))))
}

pub(super) fn died(ctx: &ReducerContext, boss: &WorldEntity, id: u32) {
    let instance = boss.instance_id;
    let done = |field| get_encounter_state(ctx, instance, field) == ENCOUNTER_DONE;
    if done(id) {
        return;
    }
    upsert_state_row(ctx, instance, id, ENCOUNTER_DONE, 0);
    if id == MUTANUS {
        end_nightmare(ctx, instance);
        return;
    }
    let (first, ready) = lord_events(id, done);
    if first {
        if let Some(serpentis) = living(ctx, boss, 3673) {
            dialogue::say(ctx, serpentis, 2102);
        }
    }
    if ready && get_encounter_data(ctx, instance, DISCIPLE) == 0 {
        // SPECIAL is raw instance data, outside the four package states.
        upsert_state_row(ctx, instance, DISCIPLE, ENCOUNTER_NOT_STARTED, SPECIAL);
        if let Some(disciple) = living(ctx, boss, 3678) {
            disciple_menu(ctx, disciple.guid);
            dialogue::say(ctx, disciple, 2101);
        }
    }
}

#[test]
fn nightmare_spares_kresh_druids_critters_and_unlooted_corpses() {
    for (entry, kind, faction) in [
        (3653, 1, 14),
        (3678, 7, 35),
        (1, crate::spell::CRITTER_TYPE, 14),
    ] {
        assert!(!nightmare(entry, kind, faction, false, || true));
    }
    assert!(nightmare(3671, 7, 14, false, || panic!()));
    assert!(nightmare(3671, 7, 14, true, || true));
    assert!(!nightmare(3654, 1, 14, true, || false));
    assert_eq!(encounter(3654), Some(MUTANUS));
    assert_eq!(encounter(3678), None);
}

#[test]
fn serpentis_warns_once_and_the_disciple_waits_for_all_four_lords() {
    let mut dead = Vec::new();
    for (entry, expected) in [
        (3670, (true, false)),
        (3673, (false, false)),
        (3671, (false, false)),
        (3669, (false, true)),
    ] {
        let id = encounter(entry).unwrap();
        dead.push(id);
        assert_eq!(lord_events(id, |field| dead.contains(&field)), expected);
    }
}

#[test]
fn eventai_tracks_each_boss_in_the_same_field_as_direct_death() {
    use EncounterSignal::*;
    for (entry, field) in [(3671, 0), (3669, 1), (3670, 2), (3673, 3), (3654, 5)] {
        let id = key(MAP, field);
        assert_eq!(super::death_event(entry, || false), Some((MAP, id)));
        for (signal, state) in [
            (Begin, ENCOUNTER_IN_PROGRESS),
            (Fail, ENCOUNTER_FAILED),
            (Reset, ENCOUNTER_NOT_STARTED),
            (Complete, ENCOUNTER_DONE),
        ] {
            assert_eq!(notification(entry, signal), Ok((id, state)));
        }
    }
    assert!(notification(3678, Complete).is_err());
    assert!(notification(3671, RecordTime).is_err());
}
