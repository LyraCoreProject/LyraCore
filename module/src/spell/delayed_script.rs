//! Short unit events from Spell::EffectDummy and Aura::HandleAuraDummy.
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

use crate::{game_world_entity, WorldEntity};

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpellAction {
    Dynamite(u32),
    Forgiveness,
    Sleep,
    DetectAmore(bool),
}

#[table(accessor = game_delayed_spell_action, scheduled(run_spell_action))]
pub struct DelayedSpellAction {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[index(btree)]
    pub caster_guid: u64,
    #[index(btree)]
    pub target_guid: u64,
    pub caster_life: u64,
    pub action: SpellAction,
}

crate::outside_table_catalog!(game_delayed_spell_action);

crate::character_owned!(delete, fn sweep_delete_game_delayed_spell_action(ctx, character_guid) {
    let actions = ctx.db.game_delayed_spell_action();
    actions.caster_guid().delete(character_guid);
    actions.target_guid().delete(character_guid);
});
// Events queued on a unit belong to its current world.
crate::character_owned!(not_transported, fn sweep_transfer_game_delayed_spell_action());

impl SpellAction {
    fn delay_micros(self) -> i64 {
        match self {
            Self::Dynamite(_) | Self::DetectAmore(_) => 1_000,
            Self::Forgiveness => 400_000, // Common.h BATCHING_INTERVAL
            Self::Sleep => 500_000,
        }
    }

    pub(super) fn queue(self, ctx: &ReducerContext, caster: u64, target: u64) {
        let due = crate::time::now(ctx) + TimeDuration::from_micros(self.delay_micros());
        ctx.db
            .game_delayed_spell_action()
            .insert(DelayedSpellAction {
                scheduled_id: 0,
                scheduled_at: crate::time::schedule_time(ctx, due),
                caster_guid: caster,
                target_guid: target,
                caster_life: crate::creatures::current_life_seq(ctx, caster),
                action: self,
            });
    }
}

fn aura_action(spell: u32, apply: bool, player: bool) -> Option<SpellAction> {
    match spell {
        6606 | 16093 | 14915 if apply => Some(SpellAction::Sleep),
        26681 | 26682 if player => Some(SpellAction::DetectAmore(apply)),
        _ => None,
    }
}

pub(super) fn aura_changed(ctx: &ReducerContext, spell: u32, target: u64, apply: bool) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(target) {
        if let Some(action) = aura_action(spell, apply, unit.is_player()) {
            action.queue(ctx, target, target);
        }
    }
}

fn sleep(unit: &mut WorldEntity) {
    unit.emote_state = 12;
    unit.unit_bytes_1 = (unit.unit_bytes_1 & !0xff) | 3;
}

fn can_kill(caster: &WorldEntity, target: &WorldEntity) -> bool {
    !target.dead && crate::helpers::in_same_partition(target, caster.map_id, caster.instance_id)
}

#[reducer]
pub(crate) fn run_spell_action(ctx: &ReducerContext, event: DelayedSpellAction) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let units = ctx.db.game_world_entity();
    let Some(mut caster) = units.guid().find(event.caster_guid) else {
        return;
    };
    if crate::creatures::current_life_seq(ctx, caster.guid) != event.caster_life {
        return;
    }
    match event.action {
        SpellAction::Dynamite(child) => super::cast::start_self(ctx, &caster, child),
        SpellAction::Forgiveness => {
            if let Some(target) = units
                .guid()
                .find(event.target_guid)
                .filter(|unit| can_kill(&caster, unit))
            {
                if target.is_player() {
                    crate::combat::kill_player(ctx, target.guid, caster.guid);
                } else {
                    crate::combat::kill_creature(ctx, target.guid, Some(caster.guid));
                }
            }
        }
        SpellAction::Sleep => {
            sleep(&mut caster);
            caster.update(ctx);
        }
        SpellAction::DetectAmore(true) => {
            super::scripted_aura::cast(ctx, caster.guid, caster.guid, 26802, None)
        }
        SpellAction::DetectAmore(false) => super::scripted_aura::clear(ctx, caster.guid, 26802),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgiveness_rechecks_life_and_partition_after_one_batch() {
        assert_eq!(SpellAction::Forgiveness.delay_micros(), 400_000);
        let caster = WorldEntity::blank(1, 0, 0, [0.; 4]);
        let mut target = WorldEntity::blank(2, 0, 0, [0.; 4]);
        target.dead = false;
        assert!(can_kill(&caster, &target));
        target.dead = true;
        assert!(!can_kill(&caster, &target));
        target.dead = false;
        target.instance_id += 1;
        assert!(!can_kill(&caster, &target));
    }

    #[test]
    fn fragrances_delay_both_player_actions_by_one_millisecond() {
        for spell in [26681, 26682] {
            for apply in [true, false] {
                let action = aura_action(spell, apply, true).unwrap();
                assert_eq!(action, SpellAction::DetectAmore(apply));
                assert_eq!(action.delay_micros(), 1000);
                assert_eq!(aura_action(spell, apply, false), None);
            }
        }
    }

    #[test]
    fn sleep_delays_the_emote_and_stand_byte_by_half_a_second() {
        for spell in [6606, 16093, 14915] {
            let action = aura_action(spell, true, false).unwrap();
            assert_eq!(action, SpellAction::Sleep);
            assert_eq!(action.delay_micros(), 500_000);
            assert_eq!(aura_action(spell, false, false), None);
        }
        let mut unit = WorldEntity::blank(1, 0, 0, [0.; 4]);
        unit.unit_bytes_1 = 0x12345601;
        sleep(&mut unit);
        assert_eq!((unit.emote_state, unit.unit_bytes_1), (12, 0x12345603));
    }
}
