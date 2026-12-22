//! Blackrock Depths, boss_plugger_spazzringAI::SpellHit and UpdateAI.
use super::{presentation::apply_relay_faction, TickScope};
use crate::{
    encounter::dungeons::dialogue, game_melee_attack, game_world_entity, time, WorldEntity,
};
use spacetimedb::{table, ReducerContext, Table};

const ENTRY: u32 = 9499;
const PICK_POCKET: u32 = 921;
const PICKPOCKETED: u32 = 5266;
const DARK_IRON: u32 = 54;

#[table(accessor = game_plugger, name = "volatile_game_plugger",
    index(accessor = by_last_tick, btree(columns = [last_ms])))]
pub struct Plugger {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub remaining_ms: u64,
}
crate::outside_table_catalog!(game_plugger);

impl Plugger {
    fn hit(
        unit: &WorldEntity,
        spell: u32,
        player: impl FnOnce() -> bool,
        now: u64,
    ) -> Option<Self> {
        if unit.entry != ENTRY || unit.dead || spell != PICK_POCKET || !player() {
            return None;
        }
        Some(Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            last_ms: now,
            remaining_ms: 5000,
        })
    }

    fn expired(&mut self, now: u64, has_victim: bool) -> bool {
        let elapsed = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        if has_victim {
            return false;
        }
        self.remaining_ms = self.remaining_ms.saturating_sub(elapsed);
        self.remaining_ms == 0
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_plugger().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == ENTRY {
        forget(ctx, unit.guid);
    }
}

pub(super) fn spell_hit(ctx: &ReducerContext, target: &WorldEntity, caster: u64, spell: u32) {
    let player = || {
        ctx.db
            .game_world_entity()
            .guid()
            .find(caster)
            .is_some_and(|u| u.is_player())
    };
    if let Some(row) = Plugger::hit(target, spell, player, time::now_ms(ctx)) {
        forget(ctx, target.guid);
        ctx.db.game_plugger().insert(row);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_plugger();
    let due: Vec<_> = rows
        .by_last_tick()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    let units = ctx.db.game_world_entity();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| !u.dead && u.entry == ENTRY && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        let has_victim = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|attack| units.guid().find(attack.target_guid))
            .is_some_and(|v| {
                !v.dead && v.map_id == unit.map_id && v.instance_id == unit.instance_id
            });
        if row.expired(now, has_victim) {
            forget(ctx, guid);
            dialogue::say(ctx, unit, PICKPOCKETED);
            // TEMPFACTION_RESTORE_RESPAWN survives combat stop and evade.
            let _ = apply_relay_faction(ctx, guid, DARK_IRON, false);
        } else {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_player_pick_pocket_hits_arm_living_plugger() {
        let mut unit = crate::helpers::tests::entity(1, 0, 0, 341, 341);
        unit.entry = 9498;
        assert!(Plugger::hit(&unit, 921, || true, 0).is_none());
        unit.entry = 9499;
        assert!(Plugger::hit(&unit, 920, || true, 0).is_none());
        assert!(Plugger::hit(&unit, 921, || false, 0).is_none());
        assert!(Plugger::hit(&unit, 921, || true, 0).is_some());
        unit.dead = true;
        assert!(Plugger::hit(&unit, 921, || true, 0).is_none());
    }

    #[test]
    fn pick_pocket_restarts_five_seconds_and_pauses_with_a_victim() {
        let mut unit = crate::helpers::tests::entity(1, 0, 0, 341, 341);
        unit.entry = 9499;
        let mut row = Plugger::hit(&unit, 921, || true, 0).unwrap();
        assert!(!row.expired(4999, false));
        row = Plugger::hit(&unit, 921, || true, 4999).unwrap();
        assert!(!row.expired(6999, false));
        assert!(!row.expired(16999, true));
        assert!(!row.expired(19998, false));
        assert!(row.expired(19999, false));
    }
}
