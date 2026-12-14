//! vmangos d9173eca molten_core.h and instance_molten_core.cpp. Bits follow
//! TYPE_* and DATA_* so a boss kill and its rune are distinct, per-run facts.

pub(crate) mod core_hound;
pub(crate) mod ragnaros;
pub(crate) mod reactions;

use spacetimedb::{log, ReducerContext};

use super::{game_gameobject, game_instance, live_instance_for};
use crate::creatures::{eventai::mobility::SummonDespawn, place_temporary_summon, SummonLocation};
use crate::spell::{CastGateRefusal, CastRefusalReason};
use crate::{CreatureSpawn, GameObject, WorldEntity};

const MAP: u32 = 409;
pub(crate) const DOUSE: u32 = 21358;
const FIRST_RUNE: u32 = 176951;
const FIRST_FIRE: u32 = 178187;
const RUNE_BOSSES: [u32; 7] = [12098, 12056, 12264, 11988, 12057, 11982, 12259];
const ALL_RUNES: u32 = 0x7f << 16;
const DOMO_SPAWNED: u32 = 1 << 23;
const MAJORDOMO: u32 = 1 << 8;
const RAGNAROS: u32 = 1 << 9;

fn boss(entry: u32) -> u32 {
    match entry {
        12118 => 1 << 7,
        11502 => RAGNAROS,
        // Majordomo surrenders when his adds die. His death never awards DONE.
        _ => RUNE_BOSSES
            .iter()
            .position(|&id| id == entry)
            .map_or(0, |i| 1 << i),
    }
}

pub(crate) fn creature_died(ctx: &ReducerContext, victim: &WorldEntity) {
    if victim.map_id != MAP || victim.instance_id == 0 {
        return;
    }
    ragnaros::reset(ctx, victim);
    let killed = boss(victim.entry);
    if killed == 0 {
        return;
    }
    if let Some(mut run) = live_instance_for(ctx, victim.instance_id, MAP)
        .filter(|run| run.molten_core_progress & killed == 0)
    {
        run.molten_core_progress |= killed;
        ctx.db.game_instance().instance_id().update(run);
    }
}

fn respawn_guard(entry: u32) -> u32 {
    match entry {
        11662 => boss(12098),
        11672 => boss(11988),
        11661 => boss(12259),
        12119 => boss(12118),
        11671 | 11673 => boss(11982),
        12057 | 12099 | 12101 => boss(12057),
        _ => 0,
    }
}

pub(crate) fn blocks_respawn(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    spawn.map_id == MAP
        && spawn.instance_id != 0
        && live_instance_for(ctx, spawn.instance_id, MAP)
            .is_some_and(|run| run.molten_core_progress & respawn_guard(spawn.entry) != 0)
}

fn index(entry: u32, first: u32) -> Option<u32> {
    entry
        .checked_sub(first)
        .filter(|&i| i < RUNE_BOSSES.len() as u32)
}

pub(crate) fn is_rune_object(map: u32, entry: u32) -> bool {
    is_rune(map, entry) || (map == MAP && index(entry, FIRST_FIRE).is_some())
}

pub(crate) fn restore(ctx: &ReducerContext, object: &mut GameObject) {
    if object.map_id != MAP || object.instance_id == 0 {
        return;
    }
    let fire = index(object.template_entry, FIRST_FIRE);
    let Some(i) = fire.or_else(|| index(object.template_entry, FIRST_RUNE)) else {
        return;
    };
    if live_instance_for(ctx, object.instance_id, MAP)
        .is_some_and(|run| run.molten_core_progress & (1 << (16 + i)) != 0)
    {
        object.respawn_at_micros = 0;
        if fire.is_some() {
            object.despawned = true;
        } else {
            object.state = 1;
        }
    }
}

pub(crate) fn check_douse(
    ctx: &ReducerContext,
    caster: u64,
    target: Option<u64>,
    item_entry: Option<u32>,
) -> Result<(), CastGateRefusal> {
    let invalid = || {
        CastGateRefusal::other(
            CastRefusalReason::BadTargets,
            "Quintessence requires a Molten Core rune",
        )
    };
    let valid_item = matches!(item_entry, Some(17333 | 22754));
    let (go, template) = crate::gameobject::usable_go(ctx, caster, target.ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    if !valid_item
        || template.lock_id != 1459
        || go.map_id != MAP
        || go.instance_id == 0
        || index(go.template_entry, FIRST_RUNE).is_none()
        || live_instance_for(ctx, go.instance_id, MAP).is_none()
    {
        return Err(invalid());
    }
    Ok(())
}

// GOHello_go_rune_MC checks the boss after the item cast has succeeded.
fn activate(progress: &mut u32, i: u32) -> bool {
    if *progress & (1 << i) == 0 {
        return false;
    }
    *progress |= 1 << (16 + i);
    if *progress & (ALL_RUNES | DOMO_SPAWNED | RAGNAROS) == ALL_RUNES {
        *progress |= DOMO_SPAWNED;
    }
    true
}

pub(crate) fn douse(ctx: &ReducerContext, caster: u64, target: u64) {
    // The cast gate already validated the key. A spell can use a NO_INTERACT object.
    if let Ok((go, _)) = crate::gameobject::usable_go(ctx, caster, target) {
        use_rune(ctx, caster, go);
    }
}

pub(crate) fn is_rune(map: u32, entry: u32) -> bool {
    map == MAP && index(entry, FIRST_RUNE).is_some()
}

pub(crate) fn use_rune(ctx: &ReducerContext, caster: u64, mut go: GameObject) {
    if go.map_id != MAP || go.instance_id == 0 {
        return;
    }
    let Some(i) = index(go.template_entry, FIRST_RUNE) else {
        return;
    };
    let Some(mut run) = live_instance_for(ctx, go.instance_id, MAP) else {
        return;
    };
    let before = run.molten_core_progress;
    if !activate(&mut run.molten_core_progress, i) {
        return;
    }
    let summon = (before ^ run.molten_core_progress) & DOMO_SPAWNED != 0;
    if before != run.molten_core_progress {
        ctx.db.game_instance().instance_id().update(run);
    }
    let nearest = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((FIRST_FIRE + i, MAP, go.instance_id))
        .filter(|fire| !fire.despawned)
        .map(|fire| {
            (
                (fire.x - go.x).powi(2) + (fire.y - go.y).powi(2) + (fire.z - go.z).powi(2),
                fire,
            )
        })
        .filter(|(distance, _)| *distance <= 400.0)
        .min_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, mut fire)) = nearest {
        // Keep the copy and its source link together until the Instance is removed.
        fire.despawned = true;
        fire.respawn_at_micros = 0;
        fire.update(ctx);
    }
    if summon {
        if let Err(error) = summon_majordomo(ctx, caster, before & MAJORDOMO != 0) {
            log::warn!("Molten Core {}: {error}", go.instance_id);
        }
    }
    go.state = 1;
    go.respawn_at_micros = 0;
    go.update(ctx);
}

// The saved encounter survives a host restart. DATA_DOMO_SPAWNED does not.
pub(crate) fn restart(ctx: &ReducerContext) {
    for mut run in ctx.db.game_instance().by_map().filter(MAP) {
        if run.molten_core_progress & DOMO_SPAWNED != 0 {
            ragnaros::clear_instance(ctx, run.instance_id);
            run.molten_core_progress &= !DOMO_SPAWNED;
            ctx.db.game_instance().instance_id().update(run);
        }
    }
}

fn surrender(progress: u32, guards: usize) -> Option<u32> {
    (guards == 0 && progress & (DOMO_SPAWNED | MAJORDOMO | RAGNAROS) == DOMO_SPAWNED)
        .then_some(progress | MAJORDOMO)
}

fn guard_count(ctx: &ReducerContext, domo: &WorldEntity, guards: usize) {
    let Some(mut run) = live_instance_for(ctx, domo.instance_id, MAP) else {
        return;
    };
    let Some(progress) = surrender(run.molten_core_progress, guards) else {
        return;
    };
    run.molten_core_progress = progress;
    ctx.db.game_instance().instance_id().update(run);
    for cache in ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((179703u32, MAP, domo.instance_id))
        .filter(|go| go.despawned)
    {
        let spawn = crate::gameobject::spawn_guid_of(ctx, &cache);
        let _ = crate::gameobject::summon_from_relay(ctx, (MAP, domo.instance_id), spawn, 3600);
    }
    ragnaros::surrender(ctx, domo);
    crate::combat::swing::evade_one(ctx, domo.guid);
}

const CHAMBER: SummonLocation = SummonLocation {
    x: 847.103,
    y: -816.153,
    z: -229.775,
    orientation: 4.344,
    lifetime_ms: 7_200_000,
    despawn: SummonDespawn::Timed,
};

fn summon_majordomo(ctx: &ReducerContext, caster: u64, defeated: bool) -> Result<(), String> {
    let player = crate::helpers::live_entity(ctx, caster)?;
    if defeated {
        let guid = place_temporary_summon(ctx, &player, 12018, CHAMBER)?;
        ragnaros::friendly(ctx, guid);
        ragnaros::offer_gossip(ctx, guid);
        return Ok(());
    }
    let guid = place_temporary_summon(
        ctx,
        &player,
        12018,
        SummonLocation {
            x: 758.089,
            y: -1176.71,
            z: -118.64,
            orientation: 3.12414,
            lifetime_ms: 7_200_000,
            despawn: SummonDespawn::Manual,
        },
    )?;
    let domo = crate::helpers::live_entity(ctx, guid)?;
    crate::encounter::dungeons::dialogue::say_by_guid(ctx, guid, 7566);
    // boss_majordomoAI::UpdateAI creates these on the first update.
    for (entry, x, y, z, orientation) in [
        (11664, 737.945, -1156.48, -118.945, 4.46804),
        (11664, 752.520, -1191.02, -118.218, 2.49582),
        (11664, 752.953, -1163.94, -118.869, 3.70010),
        (11664, 738.814, -1197.40, -118.018, 1.83260),
        (11663, 746.939, -1194.87, -118.016, 2.21657),
        (11663, 747.132, -1158.87, -118.897, 4.03171),
        (11663, 757.116, -1170.12, -118.793, 3.40339),
        (11663, 755.910, -1184.46, -118.449, 2.80998),
    ] {
        place_temporary_summon(
            ctx,
            &domo,
            entry,
            SummonLocation {
                x,
                y,
                z,
                orientation,
                lifetime_ms: 0,
                despawn: SummonDespawn::WithCorpse,
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_guard_unlocks_majordomos_chamber_after_restart() {
        let summoned = ALL_RUNES | DOMO_SPAWNED | 0x7f;
        assert_eq!(surrender(summoned, 1), None);
        let done = surrender(summoned, 0).unwrap();
        assert_eq!(surrender(done, 0), None);
        let mut loaded = done & !DOMO_SPAWNED;
        assert!(activate(&mut loaded, 0));
        assert_eq!(
            loaded & (DOMO_SPAWNED | MAJORDOMO),
            DOMO_SPAWNED | MAJORDOMO
        );
    }

    #[test]
    fn each_rune_needs_its_own_boss_and_only_the_last_summons() {
        let mut progress = boss(12118);
        for (rune, entry) in [
            (176956, 11982),
            (176951, 12098),
            (176957, 12259),
            (176955, 12057),
            (176953, 12264),
            (176954, 11988),
            (176952, 12056),
        ] {
            let i = index(rune, FIRST_RUNE).unwrap();
            let before = progress;
            assert!(!activate(&mut progress, i));
            assert_eq!(progress, before);
            progress |= boss(entry);
            assert!(activate(&mut progress, i));
            assert_eq!(progress & DOMO_SPAWNED != 0, rune == 176952);
            let done = progress;
            assert!(activate(&mut progress, i));
            assert_eq!(progress, done);
        }
        assert_eq!(progress & ALL_RUNES, ALL_RUNES);
        assert_eq!(boss(12018), 0);
    }

    #[test]
    fn ragnaros_blocks_the_summon_but_not_the_last_rune() {
        let mut progress = boss(11502);
        for (i, entry) in RUNE_BOSSES.into_iter().enumerate() {
            progress |= boss(entry);
            assert!(activate(&mut progress, i as u32));
        }
        assert_eq!(progress & (ALL_RUNES | DOMO_SPAWNED), ALL_RUNES);
        assert!(!is_rune_object(469, 178187));
        assert!(is_rune_object(409, 178193));
        assert!(!is_rune_object(409, 178194));
    }

    #[test]
    fn only_linked_respawns_stop_after_a_kill() {
        for (boss_entry, adds) in [
            (12098, &[11662][..]),
            (11988, &[11672]),
            (12259, &[11661]),
            (12118, &[12119]),
            (11982, &[11671, 11673]),
            (12057, &[12057, 12099, 12101]),
        ] {
            for &add in adds {
                assert_ne!(respawn_guard(add), 0);
                assert_eq!(respawn_guard(add), boss(boss_entry));
            }
        }
        assert_eq!(respawn_guard(11668), 0);
    }
}
