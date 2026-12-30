//! Burning Adrenaline, vmangos d9173eca boss_vaelastrasz.cpp:111–112,346–380.
use super::TickScope;
use crate::{game_melee_attack, game_threat, game_world_entity, spell, time, WorldEntity};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::packing::power_type;
use spacetimedb::{rand::seq::SliceRandom, table, ReducerContext, Table};

const MAP: u32 = 469;
const BOSS: u32 = 13020;
const ADRENALINE: u32 = 23620;
const CASTER_MS: u64 = 15000;
const TANK_MS: u64 = 45000;

#[table(
    accessor = game_vaelastrasz,
    name = "volatile_game_vaelastrasz",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct Vaelastrasz {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub caster_ms: u64,
    pub tank_ms: u64,
}
crate::outside_table_catalog!(game_vaelastrasz);

impl Vaelastrasz {
    fn new(creature_guid: u64, instance_id: u64, now: u64) -> Self {
        Self {
            creature_guid,
            instance_id,
            due_ms: now + CASTER_MS,
            caster_ms: now + CASTER_MS,
            tank_ms: now + TANK_MS,
        }
    }

    fn advance(&mut self, now: u64, caster: impl FnOnce(), tank: impl FnOnce() -> bool) {
        // Both checks use timer < uiDiff. A missed caster draw still consumes its turn.
        if self.caster_ms < now {
            caster();
            self.caster_ms = now + CASTER_MS;
        }
        // Recheck the aura after the mana draw, which can select the tank too.
        if self.tank_ms < now && tank() {
            self.tank_ms = now + TANK_MS;
        }
        self.due_ms = self.caster_ms.min(self.tank_ms);
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != BOSS || unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return;
    }
    let rows = ctx.db.game_vaelastrasz();
    if rows.creature_guid().find(unit.guid).is_none() {
        rows.insert(Vaelastrasz::new(
            unit.guid,
            unit.instance_id,
            time::now_ms(ctx),
        ));
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_vaelastrasz().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == BOSS {
        forget(ctx, unit.guid);
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry == BOSS {
        forget(ctx, death.creature_guid);
    }
}

fn mana_candidate<I: Iterator<Item = u64>>(
    unit: &WorldEntity,
    instance: u64,
    effects: impl FnOnce() -> I,
) -> bool {
    !unit.dead
        && unit.map_id == MAP
        && unit.instance_id == instance
        && unit.is_player()
        && unit.power_type() == power_type::MANA
        && !effects().any(|id| id == packed_spell_effect_id(ADRENALINE, 0))
}

fn self_cast(ctx: &ReducerContext, guid: u64, level: u8) {
    // Effect 2 belongs to the afflicted unit. Even a refused attempt spends the timer.
    let _ = spell::cast_triggered(ctx, guid, ADRENALINE, level, guid);
}

fn draw_caster(ctx: &ReducerContext, guid: u64, instance: u64) {
    let units = ctx.db.game_world_entity();
    let mut candidates: Vec<_> = ctx
        .db
        .game_threat()
        .by_creature()
        .filter(&guid)
        .filter_map(|row| units.guid().find(row.source_guid))
        .filter(|unit| {
            mana_candidate(unit, instance, || {
                spell::auras_on(ctx, unit.guid).map(|a| a.effect_id)
            })
        })
        .map(|unit| (unit.guid, unit.level as u8))
        .collect();
    candidates.sort_unstable();
    if let Some(&(target, level)) = candidates.choose(&mut ctx.rng()) {
        self_cast(ctx, target, level);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_vaelastrasz();
    let units = ctx.db.game_world_entity();
    let due: Vec<_> = rows
        .by_due()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let instance = row.instance_id;
        let living = |id: u64| {
            units
                .guid()
                .find(id)
                .filter(|u| !u.dead && u.map_id == MAP && u.instance_id == instance)
        };
        if living(guid).is_none_or(|u| u.entry != BOSS) {
            forget(ctx, guid);
            continue;
        }
        let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|attack| living(attack.target_guid))
        else {
            continue;
        };
        let previous = (row.caster_ms, row.tank_ms);
        row.advance(
            now,
            || draw_caster(ctx, guid, instance),
            || {
                if spell::has_aura(ctx, victim.guid, ADRENALINE) {
                    return false;
                }
                self_cast(ctx, victim.guid, victim.level as u8);
                true
            },
        );
        // A triggered callback can end the engagement. Never recreate a removed timer.
        if (row.caster_ms, row.tank_ms) != previous
            && rows
                .creature_guid()
                .find(guid)
                .is_some_and(|r| (r.caster_ms, r.tank_ms) == previous)
        {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caster_and_victim_keep_independent_strict_deadlines() {
        let mut timers = Vaelastrasz::new(1, 2, 100);
        timers.advance(15100, || panic!(), || panic!());
        assert_eq!(timers.due_ms, 15100);
        timers.advance(15101, || {}, || panic!());
        assert_eq!(timers.due_ms, 30101);
        timers.advance(30102, || {}, || panic!());
        assert_eq!(timers.due_ms, 45100);
        timers.advance(45100, || panic!(), || panic!());
        timers.advance(45101, || panic!(), || false);
        assert_eq!(timers.due_ms, 45100);
        timers.advance(45102, || panic!(), || true);
        assert_eq!((timers.due_ms, timers.tank_ms), (45102, 90102));
    }

    #[test]
    fn mana_selection_requires_a_living_player_without_effect_zero() {
        let mut unit = WorldEntity::blank(1, MAP, 2, [0.; 4]);
        assert!(!mana_candidate(&unit, 2, std::iter::empty));
        unit.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        let eligible = |unit: &WorldEntity, index| {
            mana_candidate(unit, 2, || {
                std::iter::once(packed_spell_effect_id(ADRENALINE, index))
            })
        };
        assert!(eligible(&unit, 1));
        assert!(!eligible(&unit, 0));
        unit.unit_bytes_0 = u32::from(power_type::RAGE) << 24;
        assert!(!eligible(&unit, 1));
        unit.unit_bytes_0 = 0;
        unit.dead = true;
        assert!(!eligible(&unit, 1));
        unit.dead = false;
        unit.instance_id = 3;
        assert!(!eligible(&unit, 1));
    }

    #[test]
    fn a_mana_tank_can_block_the_second_cast_on_the_same_update() {
        let mut timers = Vaelastrasz::new(1, 2, 0);
        let aura = std::cell::Cell::new(false);
        timers.advance(46000, || aura.set(true), || !aura.get());
        assert_eq!((timers.caster_ms, timers.due_ms), (61000, 45000));
        timers.advance(46001, || panic!(), || true);
        assert_eq!((timers.tank_ms, timers.due_ms), (91001, 61000));
    }
}
