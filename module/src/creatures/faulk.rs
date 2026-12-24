//! Symbol of Life (dun_morogh.cpp and elwynn_forest.cpp).
use super::TickScope;
use crate::{encounter::dungeons::dialogue, game_world_entity, time, WorldEntity};
use lyracore_shared::constants::unit_dynamic_flags;
use spacetimedb::{table, ReducerContext, Table};

const SYMBOL_OF_LIFE: u32 = 8593;
const DEAD_POSE: u32 = 7;

fn thanks(entry: u32) -> Option<u32> {
    match entry {
        6177 => Some(2281), // Narm
        6172 => Some(2283), // Henze
        _ => None,
    }
}

#[table(accessor = game_faulk, name = "volatile_game_faulk",
    index(accessor = by_last_tick, btree(columns = [last_ms])))]
pub struct Faulk {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub remaining_ms: u64,
    // Keep the published column for compatibility. WorldEntity owns the life state.
    pub revived: bool,
}
crate::outside_table_catalog!(game_faulk);

impl Faulk {
    fn reset(unit: &mut WorldEntity) -> Self {
        unit.dead = true;
        unit.health = 0;
        unit.unit_bytes_1 = (unit.unit_bytes_1 & !0xff) | DEAD_POSE;
        unit.dynamic_flags = unit_dynamic_flags::DEAD;
        Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            last_ms: u64::MAX,
            remaining_ms: 0,
            revived: false,
        }
    }

    fn hit(&mut self, unit: &mut WorldEntity, spell: u32, now: u64) -> Option<u32> {
        if spell != SYMBOL_OF_LIFE || !unit.dead {
            return None;
        }
        let text = thanks(unit.entry)?;
        self.last_ms = now;
        self.remaining_ms = 120_000;
        self.revived = true;
        unit.dead = false;
        unit.health = unit.max_health;
        unit.unit_bytes_1 &= !0xff;
        unit.dynamic_flags = 0;
        Some(text)
    }

    fn expired(&mut self, unit: &WorldEntity, now: u64) -> bool {
        if unit.dead {
            self.last_ms = u64::MAX;
            return false;
        }
        let elapsed = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        if !unit.is_standing_up() {
            return false;
        }
        if self.remaining_ms < elapsed {
            return true;
        }
        self.remaining_ms -= elapsed;
        false
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_faulk().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, creature: &WorldEntity) -> bool {
    if thanks(creature.entry).is_none() {
        return false;
    }
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(creature.guid) else {
        return false;
    };
    forget(ctx, unit.guid);
    ctx.db.game_faulk().insert(Faulk::reset(&mut unit));
    unit.update(ctx);
    true
}

pub(super) fn spell_hit(ctx: &ReducerContext, target: &WorldEntity, caster: u64, spell: u32) {
    if spell != SYMBOL_OF_LIFE || thanks(target.entry).is_none() {
        return;
    }
    let rows = ctx.db.game_faulk();
    let Some(mut row) = rows.creature_guid().find(target.guid) else {
        return;
    };
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(target.guid) else {
        return;
    };
    if let Some(text) = row.hit(&mut unit, spell, time::now_ms(ctx)) {
        rows.creature_guid().update(row);
        dialogue::say_to(ctx, unit.update(ctx), text, caster);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_faulk();
    let due: Vec<_> = rows
        .by_last_tick()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| u.instance_id == row.instance_id && thanks(u.entry).is_some())
        else {
            forget(ctx, guid);
            continue;
        };
        if row.expired(&unit, now) {
            crate::combat::swing::evade_one(ctx, guid);
        } else {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_of_life_revives_each_default_corpse_once_per_reset() {
        for (entry, text) in [(6177, 2281), (6172, 2283)] {
            let mut unit = crate::helpers::tests::entity(1, 0, 0, 341, 341);
            unit.entry = entry;
            unit.max_health = 200;
            unit.dead = true;
            unit.health = 0;
            unit.unit_bytes_1 = 0x0123_4508;
            unit.dynamic_flags = unit_dynamic_flags::TAPPED;
            for now in [0, 120_001] {
                let mut row = Faulk::reset(&mut unit);
                assert!(unit.dead);
                assert_eq!(unit.health, 0);
                assert_eq!(unit.unit_bytes_1, 0x0123_4507);
                assert_eq!(unit.dynamic_flags, unit_dynamic_flags::DEAD);
                assert_eq!(row.hit(&mut unit, 8592, now), None);
                assert_eq!(row.hit(&mut unit, 8593, now), Some(text));
                assert!(!unit.dead);
                assert_eq!(unit.health, 200);
                assert_eq!(unit.unit_bytes_1, 0x0123_4500);
                assert_eq!(unit.dynamic_flags, 0);
                assert_eq!(row.hit(&mut unit, 8593, now), None);
            }
        }
    }

    #[test]
    fn only_standing_time_after_revival_counts_toward_the_two_minute_limit() {
        let mut unit = crate::helpers::tests::entity(1, 0, 0, 341, 341);
        unit.entry = 6177;
        unit.dead = true;
        unit.health = 0;
        let mut row = Faulk::reset(&mut unit);
        assert!(!row.expired(&unit, 90_100));
        assert_eq!(row.hit(&mut unit, 8593, 90_100), Some(2281));
        assert!(!row.expired(&unit, 150_100));
        assert_eq!(row.hit(&mut unit, 8593, 150_100), None);
        unit.unit_bytes_1 = 1;
        assert!(!row.expired(&unit, 160_100));
        unit.unit_bytes_1 = 0;
        assert!(!row.expired(&unit, 220_100));
        assert!(row.expired(&unit, 220_101));
    }
}
