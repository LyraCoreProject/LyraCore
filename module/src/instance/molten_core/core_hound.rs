//! mob_core_houndAI, vmangos d9173eca molten_core.cpp:258-405.
use super::{reactions::cast, MAP};
use crate::creatures::spell_list::game_creature_spell_list_state;
use crate::spell::{self, CreatureSpellStartMode::Triggered};
use crate::{game_creature_spawn, game_melee_attack, game_world_entity, WorldEntity};
use lyracore_shared::constants::unit_dynamic_flags;
use spacetimedb::{table, ReducerContext, Table};

pub(super) const ENTRY: u32 = 11671;
const PACIFY: u32 = 19951;
const DELAY_MS: u64 = 10_000;

#[table(accessor = game_core_hound_revival, name = "volatile_game_core_hound_revival",
    index(accessor = by_due, btree(columns = [due_ms])))]
pub struct CoreHoundRevival {
    #[primary_key]
    pub creature_guid: u64,
    pub due_ms: u64,
}
crate::outside_table_catalog!(game_core_hound_revival);

pub(crate) fn feigning(unit: &WorldEntity) -> bool {
    unit.entry == ENTRY
        && unit.map_id == MAP
        && unit.dynamic_flags & unit_dynamic_flags::DEAD != 0
        && !unit.dead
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
}

fn has_victim(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .and_then(|attack| ctx.db.game_world_entity().guid().find(attack.target_guid))
        .is_some_and(|victim| !victim.dead && victim.health > 0)
}

fn should_fall(health: u32, damage: u32, has_victim: impl FnOnce() -> bool) -> bool {
    damage > health && has_victim()
}

pub(super) fn prevent_damage(ctx: &ReducerContext, unit: &WorldEntity, damage: u32) -> bool {
    if feigning(unit) {
        return true;
    }
    // DamageTaken tests strict overkill, not an exact killing blow.
    if !should_fall(unit.health, damage, || has_victim(ctx, unit.guid)) {
        return false;
    }
    let guid = unit.guid;
    spell::shed_auras(ctx, spell::auras_on(ctx, guid).collect());
    let Some(mut hound) = ctx.db.game_world_entity().guid().find(guid) else {
        return true;
    };
    crate::creatures::leg::stop(ctx, &mut hound);
    fall(&mut hound);
    let hound = hound.update(ctx);
    ctx.db.game_core_hound_revival().insert(CoreHoundRevival {
        creature_guid: guid,
        due_ms: crate::time::now_ms(ctx) + DELAY_MS,
    });
    cast(ctx, &hound, PACIFY, guid, Triggered);
    crate::encounter::dungeons::dialogue::say(ctx, hound, 7866);
    true
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_core_hound_revival()
        .creature_guid()
        .delete(guid)
}

pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != ENTRY {
        return;
    }
    if forget(ctx, unit.guid) && feigning(unit) {
        revive(ctx, unit.guid, None);
    }
}

fn revive(ctx: &ReducerContext, guid: u64, paused_ms: Option<u64>) {
    spell::spellbook::strip_spell_auras(ctx, guid, &[PACIFY]);
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    cast(ctx, &unit, 17683, guid, Triggered);
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    stand(&mut unit);
    unit.target_guid = 0;
    crate::combat::stop_attack_for(ctx, guid);
    let unit = unit.update(ctx);
    if let Some(paused_ms) = paused_ms {
        // Serrated Bite's countdown stops throughout fake death.
        let states = ctx.db.game_creature_spell_list_state();
        if let Some(mut state) = states.creature_guid().find(guid) {
            for ready in &mut state.slot_ready_ms {
                *ready = ready.saturating_add(paused_ms);
            }
            states.creature_guid().update(state);
        }
        cast(ctx, &unit, 19823, guid, Triggered);
        crate::encounter::dungeons::dialogue::say(ctx, unit, 7867);
        crate::creatures::cycle::reselect_victim(ctx, guid);
    }
}

fn sustains_pack(
    unit: &WorldEntity,
    peer: &WorldEntity,
    distance_sq: impl FnOnce() -> f32,
) -> bool {
    peer.map_id == MAP
        && peer.instance_id == unit.instance_id
        && peer.guid != unit.guid
        && !peer.dead
        && peer.health > 1
        && peer.in_combat()
        && distance_sq() <= 100.0 * 100.0
}

pub(crate) fn due(ctx: &ReducerContext) -> usize {
    let now = crate::time::now_ms(ctx);
    let timers = ctx.db.game_core_hound_revival();
    let units = ctx.db.game_world_entity();
    // UpdateAI checks the timer strictly before the end of the update.
    let due: Vec<_> = timers.by_due().filter(..now).collect();
    for timer in &due {
        let guid = timer.creature_guid;
        let Some(unit) = units.guid().find(guid).filter(feigning) else {
            forget(ctx, guid);
            continue;
        };
        if !has_victim(ctx, guid) {
            continue;
        }
        forget(ctx, guid);
        if units.by_entry().filter(ENTRY).any(|peer| {
            sustains_pack(&unit, &peer, || {
                crate::world::distance_sq(ctx, &unit, &peer)
            })
        }) {
            revive(ctx, guid, Some(DELAY_MS + (now - timer.due_ms)));
        } else if crate::combat::force_creature_death(ctx, guid) {
            // ForcedDespawn drops the corpse, preserving the death's respawn roll.
            let spawns = ctx.db.game_creature_spawn();
            if let Some(mut spawn) = spawns.guid().find(guid) {
                spawn.despawn_at = crate::time::now(ctx);
                spawns.guid().update(spawn);
            }
        }
    }
    due.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hound(guid: u64) -> WorldEntity {
        let mut unit = WorldEntity::blank(guid, MAP, 1, [0.0; 4]);
        unit.entry = ENTRY;
        unit.max_health = 500;
        unit.health = 500;
        unit.unit_flags |= lyracore_shared::constants::unit_flags::IN_COMBAT;
        unit
    }

    #[test]
    fn a_core_hound_feigns_only_on_overkill_with_a_victim() {
        assert!(!should_fall(50, 49, || panic!()));
        assert!(!should_fall(50, 50, || panic!()));
        assert!(!should_fall(50, 51, || false));
        assert!(should_fall(50, 51, || true));
    }

    #[test]
    fn only_a_fighting_hound_above_one_health_in_the_same_run_can_revive_the_pack() {
        let mut unit = hound(1);
        unit.unit_bytes_1 = 0x1200;
        unit.dynamic_flags = 1;
        fall(&mut unit);
        assert!(feigning(&unit));
        assert_eq!(unit.health, 1);
        let mut peer = hound(2);
        assert!(sustains_pack(&unit, &peer, || 100.0 * 100.0));
        assert!(!sustains_pack(&unit, &peer, || 10001.0));
        peer.instance_id += 1;
        assert!(!sustains_pack(&unit, &peer, || 100.0 * 100.0));
        peer.instance_id -= 1;
        peer.unit_flags = 0;
        assert!(!sustains_pack(&unit, &peer, || 100.0 * 100.0));
        peer.unit_flags |= lyracore_shared::constants::unit_flags::IN_COMBAT;
        fall(&mut peer);
        assert!(!sustains_pack(&unit, &peer, || 100.0 * 100.0));
        stand(&mut unit);
        assert!(!feigning(&unit));
        assert_eq!(
            (unit.health, unit.unit_bytes_1, unit.dynamic_flags),
            (500, 0x1200, 1)
        );
    }
}
