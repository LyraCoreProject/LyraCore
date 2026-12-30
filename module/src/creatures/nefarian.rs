//! vmangos d9173eca boss_nefarian.cpp, HandleClassCall and UpdateAI.
use super::TickScope;
use crate::{
    auth, combat, encounter::dungeons::dialogue, game_melee_attack, game_world_entity, spell, time,
    WorldEntity,
};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const MAP: u32 = 469;
const NEFARIAN: u32 = 11583;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    Aura(u32),
    SelfCast(u32),
}

use Effect::{Aura, SelfCast};

// Class, effect and Broadcast Text in Reset order.
const CALLS: [(u8, Effect, u32); 9] = [
    (1, Aura(23397), 9855),     // Warrior
    (2, SelfCast(23418), 9853), // Paladin
    (3, SelfCast(23436), 9849), // Hunter
    (4, SelfCast(23414), 9856), // Rogue
    (5, Aura(23401), 9848),     // Priest
    (7, Aura(23425), 9854),     // Shaman
    (8, SelfCast(23410), 9850), // Mage
    (9, SelfCast(23427), 9852), // Warlock
    (11, Aura(23398), 9851),    // Druid
];

#[table(
    accessor = game_nefarian_call,
    name = "volatile_game_nefarian_call",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct NefarianCall {
    #[primary_key]
    pub creature_guid: u64,
    #[unique]
    pub instance_id: u64,
    pub due_ms: u64,
    pub remaining: Vec<u8>,
}

crate::outside_table_catalog!(game_nefarian_call);

fn boss(unit: &WorldEntity) -> bool {
    unit.entry == NEFARIAN && unit.map_id == MAP && unit.instance_id != 0 && !unit.is_player()
}

// boss_nefarian.cpp:378–381 rolls once after a ready attack, even on a miss.
pub(crate) fn after_melee(ctx: &ReducerContext, unit: &WorldEntity) {
    let guid = unit.guid;
    if boss(unit)
        && spell::has_aura(ctx, guid, 10612)
        && !spell::has_aura(ctx, guid, 10610)
        && ctx.rng().gen_range(0..5) == 0
    {
        if let Some(current) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| boss(u) && u.instance_id == unit.instance_id && !u.dead)
        {
            let _ = spell::cast_triggered(ctx, guid, 10610, current.level as u8, guid);
        }
    }
}

fn deadline(ctx: &ReducerContext, now: u64) -> u64 {
    now + ctx.rng().gen_range(25_000..=35_000u64)
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if !boss(unit) || unit.dead {
        return;
    }
    let rows = ctx.db.game_nefarian_call();
    if rows.creature_guid().find(unit.guid).is_some() {
        return;
    }
    clear(ctx, unit.instance_id);
    rows.insert(NefarianCall::new(unit, deadline(ctx, time::now_ms(ctx))));
}

pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) {
        forget(ctx, unit.guid);
    }
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_nefarian_call().creature_guid().delete(guid);
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_nefarian_call().instance_id().delete(instance);
}

impl NefarianCall {
    fn new(unit: &WorldEntity, due_ms: u64) -> Self {
        Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms,
            remaining: (0..CALLS.len() as u8).collect(),
        }
    }

    fn finish(&mut self, index: usize, found: bool, next: impl FnOnce() -> u64) {
        if found {
            self.due_ms = next();
        } else {
            // Leave the timer expired. UpdateAI tries one more class next tick.
            self.remaining.remove(index);
            if self.remaining.is_empty() {
                self.due_ms = u64::MAX;
            }
        }
    }
}

fn eligible(unit: &WorldEntity, class: u8, is_gm: impl FnOnce(u64) -> bool) -> bool {
    unit.is_player() && !unit.dead && unit.class() == class && !is_gm(unit.guid)
}

impl Effect {
    fn apply(self, ctx: &ReducerContext, player: &WorldEntity) {
        let guid = player.guid;
        match self {
            Aura(id) => spell::cast::resolve::apply_script_auras(ctx, id, guid, player, false),
            SelfCast(id) => {
                if let Err(error) = spell::cast_triggered(ctx, guid, id, player.level as u8, guid) {
                    spacetimedb::log::warn!("Nefarian class call {id} on {guid}: {error}");
                }
            }
        }
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_nefarian_call();
    let units = ctx.db.game_world_entity();
    for mut row in rows
        .by_due()
        .filter(..now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect::<Vec<_>>()
    {
        let guid = row.creature_guid;
        let Some(unit) = units.guid().find(guid).filter(|u| {
            boss(u) && !u.dead && u.instance_id == row.instance_id && combat::is_engaged(ctx, guid)
        }) else {
            forget(ctx, guid);
            continue;
        };
        if ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|attack| units.guid().find(attack.target_guid))
            .is_none_or(|v| v.dead || v.map_id != MAP || v.instance_id != row.instance_id)
        {
            continue;
        }

        let index = ctx.rng().gen_range(0..row.remaining.len());
        let (class, effect, yell) = CALLS[row.remaining[index] as usize];
        // GetMap()->GetPlayers includes players outside the room and off the threat list.
        let mut players: Vec<_> = units
            .by_cell()
            .filter((MAP, row.instance_id))
            .filter(|p| eligible(p, class, |id| auth::is_game_master(ctx, id)))
            .collect();
        players.sort_unstable_by_key(|p| p.guid);
        // Membership determines success even if a triggered cast fails. Commit the
        // timer before spell callbacks so a reset during the call stays in effect.
        row.finish(index, !players.is_empty(), || deadline(ctx, now));
        rows.creature_guid().update(row);
        if !players.is_empty() {
            for player in players {
                effect.apply(ctx, &player);
            }
            dialogue::say(ctx, unit, yell);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_classes_stay_out_until_reset_and_matches_can_repeat() {
        let unit = WorldEntity::blank(42, MAP, 7, [0.0; 4]);
        let mut row = NefarianCall::new(&unit, 25_000);
        row.finish(5, false, || panic!("absent shaman restarted the timer"));
        assert_eq!(row.due_ms, 25_000);
        assert_eq!(CALLS[row.remaining[5] as usize], (8, SelfCast(23410), 9850));
        for next in [60_000, 90_000] {
            row.finish(5, true, || next);
            assert_eq!(row.due_ms, next);
            assert_eq!(row.remaining.len(), 8);
            assert!(!row.remaining.contains(&5));
        }
        while !row.remaining.is_empty() {
            row.finish(0, false, || unreachable!());
        }
        assert_eq!(row.due_ms, u64::MAX);
        let reset = NefarianCall::new(&unit, 120_000);
        assert_eq!(reset.remaining.len(), 9);
        assert_eq!(CALLS[reset.remaining[5] as usize], (7, Aura(23425), 9854));
    }

    #[test]
    fn every_living_non_gm_player_of_the_chosen_class_qualifies() {
        let mut player = WorldEntity::blank(1, MAP, 7, [0.0; 4]);
        player.unit_bytes_0 = 11 << 8;
        assert!(!eligible(&player, 11, |_| false));
        player.type_mask |= lyracore_shared::constants::type_mask::PLAYER_BIT;
        assert!(eligible(&player, 11, |_| false));
        assert!(!eligible(&player, 1, |_| false));
        assert!(!eligible(&player, 11, |id| id == 1));
        player.dead = true;
        assert!(!eligible(&player, 11, |_| false));
    }
}
