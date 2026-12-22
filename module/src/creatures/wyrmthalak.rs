//! vmangos boss_overlord_wyrmthalak.cpp, EnterCombat and LeashIfOutOfCombatArea.
//! The named spell list handles the rotation and reinforcements.
use super::TickScope;
use crate::{game_melee_attack, game_world_entity, nav, time, world, WorldEntity};
use spacetimedb::{table, ReducerContext, Table};

const MAP: u32 = 229;
const BOSS: u32 = 9568;

#[table(
    accessor = game_wyrmthalak,
    name = "volatile_game_wyrmthalak",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct Wyrmthalak {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub remaining_ms: u64,
    pub owner_out_of_sight: bool,
}
crate::outside_table_catalog!(game_wyrmthalak);

impl Wyrmthalak {
    fn new(
        creature_guid: u64,
        instance_id: u64,
        last_ms: u64,
        owner_visible: Option<bool>,
    ) -> Self {
        Self {
            creature_guid,
            instance_id,
            last_ms,
            remaining_ms: 5000,
            owner_out_of_sight: owner_visible == Some(false),
        }
    }

    fn should_evade(&mut self, now: u64, has_victim: bool, height: impl FnOnce() -> f32) -> bool {
        let elapsed = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        if !has_victim {
            return false;
        }
        if self.remaining_ms >= elapsed {
            self.remaining_ms -= elapsed;
            return false;
        }
        self.remaining_ms = 3500;
        self.owner_out_of_sight || height() > 100.0
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    if unit.entry != BOSS
        || unit.map_id != MAP
        || unit.instance_id == 0
        || unit.dead
        || unit.is_player()
    {
        return;
    }
    let rows = ctx.db.game_wyrmthalak();
    if rows.creature_guid().find(unit.guid).is_some() {
        return;
    }
    // Only the opening attacker's owner matters, even if the victim changes.
    let units = ctx.db.game_world_entity();
    let owner_visible = units
        .guid()
        .find(target)
        .filter(|u| u.owner_guid != 0)
        .and_then(|u| units.guid().find(u.owner_guid))
        .map(|owner| {
            owner.map_id == MAP
                && owner.instance_id == unit.instance_id
                && nav::has_los(
                    ctx,
                    MAP,
                    unit.instance_id,
                    world::position(ctx, &owner).point(),
                    world::position(ctx, unit).point(),
                )
        });
    rows.insert(Wyrmthalak::new(
        unit.guid,
        unit.instance_id,
        time::now_ms(ctx),
        owner_visible,
    ));
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_wyrmthalak().creature_guid().delete(guid);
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

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_wyrmthalak();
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
        let living = |id: u64| {
            units
                .guid()
                .find(id)
                .filter(|u| !u.dead && u.map_id == MAP && u.instance_id == row.instance_id)
        };
        let Some(boss) = living(guid).filter(|u| u.entry == BOSS && !u.is_player()) else {
            forget(ctx, guid);
            continue;
        };
        let has_victim = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|attack| living(attack.target_guid))
            .is_some();
        if row.should_evade(now, has_victim, || world::position(ctx, &boss).z) {
            crate::combat::swing::evade(ctx, guid);
        } else {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wyrmthalak_remembers_an_unseen_owner_until_the_first_strict_check() {
        for visible in [None, Some(true), Some(false)] {
            let mut row = Wyrmthalak::new(1, 2, 100, visible);
            assert!(!row.should_evade(5100, true, || panic!()));
            assert_eq!(
                row.should_evade(5101, true, || 90.7531),
                visible == Some(false)
            );
        }
    }

    #[test]
    fn wyrmthalak_pauses_without_a_victim_and_samples_height_every_3500_ms() {
        let mut row = Wyrmthalak::new(1, 2, 0, None);
        assert!(!row.should_evade(3000, true, || 101.0));
        assert!(!row.should_evade(9000, false, || panic!()));
        assert!(!row.should_evade(11000, true, || 101.0));
        assert!(!row.should_evade(11001, true, || 100.0));
        assert!(!row.should_evade(14501, true, || 101.0));
        assert!(row.should_evade(14502, true, || 100.01));
    }
}
