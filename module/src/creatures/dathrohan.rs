//! vmangos d9173eca boss_dathrohan_balnazzar.cpp:144–145,218–245.
use super::{ahnqiraj::cast, eventai::mobility, presentation, spell_list, TickScope};
use crate::{
    encounter::dungeons::dialogue,
    game_melee_attack, game_world_entity,
    spell::{self, CreatureSpellStartMode::Direct},
    time, WorldEntity,
};
use spacetimedb::{table, ReducerContext, Table};

const MAP: u32 = 329;
const DATHROHAN: u32 = 10812;
const BALNAZZAR: u32 = 10813;
const TRANSFORM: u32 = 17288;
const SAY_TRANSFORM: u32 = 6447;

#[table(
    accessor = game_dathrohan,
    name = "volatile_game_dathrohan",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct Dathrohan {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub remaining_ms: u64,
}
crate::outside_table_catalog!(game_dathrohan);

fn boss(unit: &WorldEntity) -> bool {
    unit.map_id == MAP
        && unit.instance_id != 0
        && !unit.is_player()
        && matches!(unit.entry, DATHROHAN | BALNAZZAR)
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if !boss(unit) || unit.dead || unit.entry != DATHROHAN {
        return;
    }
    let rows = ctx.db.game_dathrohan();
    if rows.creature_guid().find(unit.guid).is_none() {
        dialogue::say_by_guid(ctx, unit.guid, 6441);
        rows.insert(Dathrohan {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            last_ms: 0,
            remaining_ms: 0,
        });
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_dathrohan().creature_guid().delete(guid);
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if matches!(death.entry, DATHROHAN | BALNAZZAR) {
        forget(ctx, death.creature_guid);
        if let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(death.creature_guid)
            .filter(boss)
        {
            dialogue::say_by_guid(ctx, unit.guid, 6442);
            super::u2_c::summon_skeletons(ctx, &unit);
        }
    }
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if !boss(unit) {
        return;
    }
    forget(ctx, unit.guid);
    if !unit.dead && unit.entry == BALNAZZAR {
        resume(ctx, unit.guid);
        if let Err(error) = presentation::update_entry(ctx, unit.guid, DATHROHAN) {
            spacetimedb::log::warn!("Dathrohan reset: {error}");
        }
    }
}

fn resume(ctx: &ReducerContext, guid: u64) {
    mobility::change_state(ctx, guid, |state| state.set_encounter_melee(true));
    // Drop the temporary list override so the current template supplies its default.
    spell_list::end_engagement(ctx, guid);
}

fn below_threshold(health: u32, max_health: u32) -> bool {
    health != 0 && u64::from(health) * 5 < u64::from(max_health) * 2
}

impl Dathrohan {
    fn start_delay(&mut self, now: u64) {
        self.last_ms = now;
        self.remaining_ms = 4000;
    }

    fn ready(&mut self, now: u64, victim: bool) -> bool {
        // UpdateAI returns before decrementing the timer without a hostile victim.
        let elapsed = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        if !victim {
            return false;
        }
        self.remaining_ms = self.remaining_ms.saturating_sub(elapsed);
        self.remaining_ms == 0
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_dathrohan();
    let units = ctx.db.game_world_entity();
    let active: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(1u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    for mut row in active {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| boss(u) && !u.dead && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        if unit.entry == DATHROHAN && !below_threshold(unit.health, unit.max_health) {
            continue;
        }
        let victim = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|a| units.guid().find(a.target_guid))
            .is_some_and(|u| !u.dead && u.map_id == MAP && u.instance_id == row.instance_id);
        if unit.entry == BALNAZZAR {
            if row.ready(now, victim) {
                forget(ctx, guid);
                resume(ctx, guid);
                dialogue::say(ctx, unit, SAY_TRANSFORM);
            } else {
                rows.creature_guid().update(row);
            }
            continue;
        }
        if !victim {
            continue;
        }
        if spell::is_non_melee_spell_casting(ctx, guid) {
            spell::interrupt_non_melee_spells(ctx, guid, 0);
        }
        // The self-cast heals, energizes and triggers stun 17398. Even a refused
        // cast proceeds to UpdateEntry, which preserves the resulting percentages.
        cast(ctx, &unit, TRANSFORM, guid, Direct);
        if rows.creature_guid().find(guid).is_none() {
            continue;
        }
        if let Err(error) = presentation::update_entry(ctx, guid, BALNAZZAR) {
            spacetimedb::log::warn!("Balnazzar transform: {error}");
            continue;
        }
        // UpdateEntry installs list 108130. Neither casts nor swings run until the yell.
        spell_list::set_list(ctx, guid, 0);
        mobility::change_state(ctx, guid, |state| state.set_encounter_melee(false));
        row.start_delay(now);
        rows.creature_guid().update(row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_living_health_strictly_below_forty_percent() {
        assert!(!below_threshold(0, 100));
        assert!(!below_threshold(40, 100));
        assert!(below_threshold(40, 101));
        assert!(!below_threshold(u32::MAX, u32::MAX));
    }

    #[test]
    fn only_updates_with_a_victim_count_toward_the_yell() {
        let mut row = Dathrohan {
            creature_guid: 1,
            instance_id: 2,
            last_ms: 0,
            remaining_ms: 0,
        };
        row.start_delay(500);
        assert!(!row.ready(2500, true));
        assert!(!row.ready(8000, false));
        assert!(!row.ready(9999, true));
        assert!(row.ready(10000, true));
        row.start_delay(11000);
        assert!(row.ready(15100, true));
    }
}
