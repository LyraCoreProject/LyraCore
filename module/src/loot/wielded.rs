use spacetimedb::{table, ReducerContext, Table};

use lyracore_shared::constants::creature_traits::WIELDS_LOOT;

use super::{conditions, creature_loot_rows, roll_loot_rows, LootConditions, LootDrop};
use crate::WorldEntity;

/// The body loot a creature whose template wields its loot rolled as it last took its equipment.
#[table(accessor = game_creature_wielded_loot)]
pub struct CreatureWieldedLoot {
    #[primary_key]
    pub creature_guid: u64,
    pub drops: Vec<LootDrop>,
}

/// vmangos `Creature::GenerateLootForBody` with no looter: rolls `creature`'s body loot and keeps
/// it for its death in place of what it rolled before.
pub(crate) fn roll_wielded_loot(ctx: &ReducerContext, creature: &WorldEntity) -> Vec<LootDrop> {
    let guid = creature.guid;
    let mut conditions = LootConditions::new(ctx, conditions::source_of(guid), &[]);
    let drops = roll_loot_rows(
        ctx,
        guid,
        creature_loot_rows(ctx, creature.entry),
        &mut conditions,
    );
    let table = ctx.db.game_creature_wielded_loot();
    let row = CreatureWieldedLoot {
        creature_guid: guid,
        drops: drops.clone(),
    };
    if table.creature_guid().find(guid).is_some() {
        table.creature_guid().update(row);
    } else {
        table.insert(row);
    }
    drops
}

/// The loot a dying wielder rolled while it lived; `None` for any other creature, which rolls at
/// death.
pub(crate) fn take_wielded_loot(
    ctx: &ReducerContext,
    creature: &WorldEntity,
) -> Option<Vec<LootDrop>> {
    if !creature.has_trait(WIELDS_LOOT) {
        return None;
    }
    let table = ctx.db.game_creature_wielded_loot();
    let row = table.creature_guid().find(creature.guid)?;
    table.creature_guid().delete(creature.guid);
    Some(row.drops)
}

/// Drops the loot a creature rolled for its death, as it leaves the world or is pickpocketed;
/// vmangos rolls a pickpocketed creature's body loot again at death.
pub(crate) fn forget_wielded_loot(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_wielded_loot()
        .creature_guid()
        .delete(creature_guid);
}
