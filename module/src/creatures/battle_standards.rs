//! npc_etendardAI (battleground.cpp). The AI remembers the template spell
//! at construction and attempts both triggered casts on its first update.
use super::{leg, TickScope};
use crate::{game_world_entity, spell, WorldEntity};
use lyracore_shared::constants::{creature_traits, unit_flags};
use spacetimedb::{table, ReducerContext, Table};

const SPAWN_EFFECT: u32 = 23235;

#[table(
    accessor = game_pending_battle_standard,
    name = "volatile_game_pending_battle_standard",
    index(accessor = by_instance, btree(columns = [instance_id]))
)]
pub struct PendingBattleStandard {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub entry: u32,
    pub buff: u32,
}
crate::outside_table_catalog!(game_pending_battle_standard);

impl PendingBattleStandard {
    fn new(unit: &WorldEntity, buff: u32) -> Option<Self> {
        matches!(unit.entry, 14465 | 14466 | 14751 | 14752).then_some(Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            entry: unit.entry,
            buff,
        })
    }

    fn initialize(self, unit: &mut WorldEntity) -> Option<[u32; 2]> {
        if unit.dead
            || unit.is_player()
            || unit.entry != self.entry
            || unit.instance_id != self.instance_id
        {
            return None;
        }
        unit.unit_flags |= unit_flags::IMMUNE_TO_NPC;
        unit.traits |= creature_traits::SESSILE | creature_traits::NO_MELEE;
        unit.leg_ends_ms = 0;
        Some([SPAWN_EFFECT, self.buff])
    }
}

/// A standard owns its buff cast instead of the generic passive totem path.
pub(super) fn on_spawn(ctx: &ReducerContext, unit: &WorldEntity, buff: u32) -> bool {
    let Some(row) = PendingBattleStandard::new(unit, buff) else {
        return false;
    };
    ctx.db.game_pending_battle_standard().insert(row);
    true
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_pending_battle_standard()
        .creature_guid()
        .delete(guid);
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_pending_battle_standard();
    let due: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(0u64..)
            .filter(|row| scope.owns(row.creature_guid, row.instance_id))
            .collect(),
    };
    for row in due {
        let guid = row.creature_guid;
        // Neither failed casts nor a later loss of immunity rearm the AI.
        forget(ctx, guid);
        let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) else {
            continue;
        };
        let Some(spells) = row.initialize(&mut unit) else {
            continue;
        };
        leg::stop(ctx, &mut unit);
        let unit = unit.update(ctx);
        for id in spells {
            if let Err(reason) = spell::cast_triggered(ctx, guid, id, unit.level as u8, guid) {
                spacetimedb::log::warn!("battle standard {guid} failed to cast {id}: {reason}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standards_keep_owner_flags_and_cast_the_captured_template_spell_after_the_visual() {
        for (entry, buff) in [
            (14465, 23033),
            (14466, 23036),
            (14751, 23576),
            (14752, 23574),
            (14465, 12345),
        ] {
            let mut unit = WorldEntity {
                entry,
                unit_flags: unit_flags::PLAYER_CONTROLLED,
                traits: creature_traits::NO_REGENERATION,
                leg_ends_ms: 900,
                ..WorldEntity::blank(1, 30, 7, [0.; 4])
            };
            let row = PendingBattleStandard::new(&unit, buff).unwrap();
            assert_eq!(unit.unit_flags, unit_flags::PLAYER_CONTROLLED);
            assert_eq!(row.initialize(&mut unit), Some([23235, buff]));
            assert_eq!(
                unit.unit_flags,
                unit_flags::PLAYER_CONTROLLED | unit_flags::IMMUNE_TO_NPC
            );
            assert_eq!(
                unit.traits,
                creature_traits::NO_REGENERATION
                    | creature_traits::SESSILE
                    | creature_traits::NO_MELEE
            );
            assert_eq!(unit.leg_ends_ms, 0);
        }
    }

    #[test]
    fn ordinary_totems_and_dead_or_replaced_standards_do_not_cast() {
        let mut unit = WorldEntity {
            entry: 7785,
            ..WorldEntity::blank(1, 30, 7, [0.; 4])
        };
        assert!(PendingBattleStandard::new(&unit, 23033).is_none());
        unit.entry = 14465;
        let row = PendingBattleStandard::new(&unit, 23033).unwrap();
        unit.dead = true;
        assert_eq!(row.initialize(&mut unit), None);
        unit.dead = false;
        let row = PendingBattleStandard::new(&unit, 23033).unwrap();
        unit.entry = 14466;
        assert_eq!(row.initialize(&mut unit), None);
        assert_eq!(unit.unit_flags & unit_flags::IMMUNE_TO_NPC, 0);
    }
}
