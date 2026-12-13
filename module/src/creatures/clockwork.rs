//! npc_tonk_mortarAI and npc_goblin_bomb_dispenserAI in world/npcs_special.cpp.
use super::{despawn_creature_entity, TickScope};
use crate::{game_world_entity, spell, time, WorldEntity};
use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

pub(super) const MORTAR: u32 = 16121;
pub(super) const BOMB: u32 = 8937;
const PET_BOMB_PASSIVE: u32 = 13260;
const BOMB_EXPLOSION: u32 = 13259;
const MORTAR_EXPLOSION: u32 = 27745;

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockworkAction {
    FireMortar,
    DespawnMortar,
    ExplodeBomb,
}

impl ClockworkAction {
    fn entry(self) -> u32 {
        match self {
            Self::FireMortar | Self::DespawnMortar => MORTAR,
            Self::ExplodeBomb => BOMB,
        }
    }
}

#[table(
    accessor = game_clockwork,
    index(accessor = by_deadline, btree(columns = [deadline_ms]))
)]
pub struct Clockwork {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub deadline_ms: u64,
    pub action: ClockworkAction,
}
crate::outside_table_catalog!(game_clockwork);

impl Clockwork {
    fn arm(unit: &WorldEntity, now: u64) -> Option<(Self, Option<u32>)> {
        // Mortar checks timer < diff, whereas the bomb checks timer <= diff.
        let (action, delay, passive) = match unit.entry {
            MORTAR => (ClockworkAction::FireMortar, 1500 + 1, None),
            BOMB => (ClockworkAction::ExplodeBomb, 60_000, Some(PET_BOMB_PASSIVE)),
            _ => return None,
        };
        Some((
            Self {
                creature_guid: unit.guid,
                instance_id: unit.instance_id,
                deadline_ms: now + delay,
                action,
            },
            passive,
        ))
    }

    fn advance(self, now: u64) -> (Option<Self>, Option<u32>) {
        match self.action {
            ClockworkAction::FireMortar => (
                Some(Self {
                    action: ClockworkAction::DespawnMortar,
                    deadline_ms: now + 5000 + 1,
                    ..self
                }),
                Some(MORTAR_EXPLOSION),
            ),
            ClockworkAction::DespawnMortar => (None, None),
            ClockworkAction::ExplodeBomb => (None, Some(BOMB_EXPLOSION)),
        }
    }
}

fn trigger(ctx: &ReducerContext, unit: &WorldEntity, id: u32) {
    if let Err(reason) = spell::cast_triggered(ctx, unit.guid, id, unit.level as u8, unit.guid) {
        spacetimedb::log::warn!("clockwork summon {} spell {id}: {reason}", unit.guid);
    }
}

pub(super) fn on_spawn(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.dead {
        return;
    }
    let Some((timer, passive)) = Clockwork::arm(unit, time::now_ms(ctx)) else {
        return;
    };
    forget(ctx, unit.guid);
    ctx.db.game_clockwork().insert(timer);
    if let Some(id) = passive {
        trigger(ctx, unit, id);
    }
}

pub(super) fn on_evade(ctx: &ReducerContext, unit: &WorldEntity) {
    // The bomb's Reset is empty. Only ResetCreature renews its passive and fuse.
    if unit.entry == MORTAR {
        on_spawn(ctx, unit);
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_clockwork().creature_guid().delete(guid);
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let timers = ctx.db.game_clockwork();
    let due: Vec<_> = timers
        .by_deadline()
        .filter(..=now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .map(|row| row.creature_guid)
        .collect();
    for guid in due {
        // An earlier explosion can kill or reset another due summon.
        let Some(timer) = timers
            .creature_guid()
            .find(guid)
            .filter(|t| t.deadline_ms <= now)
        else {
            continue;
        };
        let Some(unit) = ctx.db.game_world_entity().guid().find(guid).filter(|u| {
            !u.dead && u.instance_id == timer.instance_id && u.entry == timer.action.entry()
        }) else {
            forget(ctx, guid);
            continue;
        };
        let (next, spell) = timer.advance(now);
        if let Some(next) = next {
            timers.creature_guid().update(next);
        } else {
            forget(ctx, guid);
        }
        if let Some(id) = spell {
            trigger(ctx, &unit, id);
        } else {
            despawn_creature_entity(ctx, guid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mortar_despawn_counts_from_the_actual_explosion_tick() {
        let mut unit = WorldEntity::blank(7, 0, 0, [0.; 4]);
        unit.entry = MORTAR;
        let (timer, passive) = Clockwork::arm(&unit, 100).unwrap();
        assert_eq!(timer.deadline_ms, 1601);
        assert_eq!(passive, None);
        let (next, spell) = timer.advance(1700);
        assert_eq!(spell, Some(27745));
        let timer = next.unwrap();
        assert_eq!(timer.deadline_ms, 6701);
        assert!(matches!(timer.advance(6701), (None, None)));
    }

    #[test]
    fn bomb_fallback_is_due_at_one_minute_without_a_mortar_despawn() {
        let mut unit = WorldEntity::blank(7, 0, 0, [0.; 4]);
        assert!(Clockwork::arm(&unit, 500).is_none());
        unit.entry = BOMB;
        let (timer, passive) = Clockwork::arm(&unit, 500).unwrap();
        assert_eq!(timer.deadline_ms, 60_500);
        assert_eq!(passive, Some(13260));
        assert!(matches!(timer.advance(60_500), (None, Some(13259))));
    }
}
