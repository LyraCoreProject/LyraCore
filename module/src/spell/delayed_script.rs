//! Short unit events from Spell::EffectDummy and Aura::HandleAuraDummy.
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

use crate::{game_spell, game_world_entity, Aura, WorldEntity};

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpellAction {
    Dynamite(u32),
    Forgiveness,
    Sleep,
    DetectAmore(bool),
    AuraHeartbeat,
    VictimProc(super::proc::PendingVictimProc),
    RedemptionVisual,
    RedemptionDeath,
    QuestReward(RewardCast),
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub struct RewardCast {
    pub spell_id: u32,
    pub delay: u32,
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

// WorldObject::Heartbeat runs every thirteen batching intervals.
pub(crate) const HEARTBEAT_MICROS: i64 = 13 * 400_000;
pub(super) const PROC_INTERVAL: i64 = 800_000;

// Arm only when a unit needs a callback, but keep the same phase across gaps.
pub(crate) fn next_unit_update(entered: i64, now: i64, interval: i64) -> i64 {
    interval - now.saturating_sub(entered).rem_euclid(interval)
}

impl SpellAction {
    fn delay_micros(self) -> i64 {
        match self {
            Self::Dynamite(_) | Self::DetectAmore(_) => 1_000,
            Self::Forgiveness | Self::RedemptionVisual | Self::RedemptionDeath => 400_000, // Common.h BATCHING_INTERVAL
            Self::QuestReward(RewardCast { delay, .. }) => i64::from(delay) * 1000,
            Self::Sleep => 500_000,
            Self::AuraHeartbeat => HEARTBEAT_MICROS,
            Self::VictimProc(_) => PROC_INTERVAL,
        }
    }

    pub(crate) fn queue(self, ctx: &ReducerContext, caster: u64, target: u64) {
        let now = crate::time::now(ctx);
        let mut delay = self.delay_micros();
        if matches!(self, Self::AuraHeartbeat | Self::VictimProc(_)) {
            let Some(unit) = crate::pass::unit(ctx, caster) else {
                return;
            };
            delay = next_unit_update(
                unit.world_entry_micros,
                now.to_micros_since_unix_epoch(),
                delay,
            );
        }
        let due = now + TimeDuration::from_micros(delay);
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

// Keep one timer per interested unit. Multiple effects and recasts share it.
fn arm_heartbeat(ctx: &ReducerContext, guid: u64) {
    let life = crate::creatures::current_life_seq(ctx, guid);
    if !ctx
        .db
        .game_delayed_spell_action()
        .caster_guid()
        .filter(guid)
        .any(|event| event.action == SpellAction::AuraHeartbeat && event.caster_life == life)
    {
        SpellAction::AuraHeartbeat.queue(ctx, guid, guid);
    }
}

fn meal_kit(kind: u8, power: i32, mode: i32) -> Option<u32> {
    use lyracore_shared::spell::taxonomy::{
        A_MOD_POWER_REGEN, A_MOD_REGEN, A_PERIODIC_ENERGIZE, A_PERIODIC_HEAL,
        PERIODIC_PERCENT_OF_MAX,
    };
    match kind {
        A_MOD_REGEN => Some(406),
        A_MOD_POWER_REGEN if power == 0 => Some(438),
        A_PERIODIC_HEAL if mode == PERIODIC_PERCENT_OF_MAX => Some(406),
        A_PERIODIC_ENERGIZE if mode == PERIODIC_PERCENT_OF_MAX => Some(438),
        _ => None,
    }
}

fn meal(ctx: &ReducerContext, aura: &Aura) -> Option<u32> {
    let kit = meal_kit(aura.eff_kind, aura.eff_p0, aura.eff_p1)?;
    ctx.db
        .game_spell()
        .spell_id()
        .find(aura.spell_id)
        .filter(|spell| {
            spell.family_name == 0 && spell.aura_interrupt & super::control::BREAK_ON_STANDING != 0
        })
        .map(|_| kit)
}

pub(super) fn watch_heartbeat(ctx: &ReducerContext, aura: &Aura, applied: bool) {
    let eating = meal(ctx, aura).is_some();
    if eating || aura.proc_flags & super::proc::PROC_FLAG_HEARTBEAT != 0 {
        arm_heartbeat(ctx, aura.target_guid);
    }
    if applied && eating {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(aura.target_guid) {
            let _ = crate::creatures::rest::play_emote(ctx, unit, 7, 0);
        }
    }
}

fn heartbeat(ctx: &ReducerContext, guid: u64) {
    let now = crate::time::now(ctx);
    let mut procs = false;
    // Unit::TriggerAuraHeartbeat calls Aura::Heartbeat for each effect.
    // Each call checks the holder's whole spell for both food and drink.
    let mut holders = std::collections::BTreeMap::new();
    for aura in super::auras_on(ctx, guid).filter(|a| a.expires_at > now) {
        procs |= aura.proc_flags & super::proc::PROC_FLAG_HEARTBEAT != 0;
        let (count, kits) = holders
            .entry((aura.spell_id, aura.caster_guid))
            .or_insert((0, [false; 2]));
        *count += 1;
        if let Some(kit) = meal(ctx, &aura) {
            kits[usize::from(kit == 438)] = true;
        }
    }
    if procs || holders.values().any(|(_, kits)| kits.contains(&true)) {
        SpellAction::AuraHeartbeat.queue(ctx, guid, guid);
    }
    for (count, [food, drink]) in holders.into_values() {
        for _ in 0..count {
            if food {
                crate::native::aura::play_visual(ctx, guid, 406);
            }
            if drink {
                crate::native::aura::play_visual(ctx, guid, 438);
            }
        }
    }
    if procs {
        super::proc::heartbeat(ctx, guid);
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
        SpellAction::QuestReward(RewardCast { spell_id, .. }) => {
            if units.guid().find(event.target_guid).is_some_and(|target| {
                crate::helpers::in_same_partition(&target, caster.map_id, caster.instance_id)
            }) {
                if let Err(reason) = super::cast_triggered(
                    ctx,
                    caster.guid,
                    spell_id,
                    caster.level as u8,
                    event.target_guid,
                ) {
                    spacetimedb::log::info!(
                        "delayed quest reward spell {spell_id} refused: {reason}"
                    );
                }
            }
        }
        SpellAction::AuraHeartbeat => heartbeat(ctx, caster.guid),
        SpellAction::VictimProc(proc) => proc.fire(ctx, &caster, event.target_guid),
        SpellAction::RedemptionVisual => {
            if caster.redemption_killer.is_some() && super::has_aura(ctx, caster.guid, 27827) {
                let _ =
                    super::cast_triggered(ctx, caster.guid, 25100, caster.level as u8, caster.guid);
            }
        }
        SpellAction::RedemptionDeath => {
            if caster.redemption_killer.is_some() && !super::has_aura(ctx, caster.guid, 27827) {
                caster.unit_flags &= !lyracore_shared::constants::unit_flags::STUNNED;
                let caster = caster.update(ctx);
                let _ =
                    super::cast_triggered(ctx, caster.guid, 27965, caster.level as u8, caster.guid);
                // A missing or scripted terminal spell must still complete the deferred death.
                crate::combat::death::finish_redemption(ctx, caster.guid);
            }
        }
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
    fn meals_repeat_food_and_mana_visuals_on_the_unit_heartbeat() {
        use lyracore_shared::spell::taxonomy::*;
        let interval = SpellAction::AuraHeartbeat.delay_micros();
        assert_eq!(interval, 5_200_000);
        assert_eq!(next_unit_update(200_000, 5_000_000, interval), 400_000);
        assert_eq!(next_unit_update(200_000, 5_400_000, interval), interval);
        assert_eq!(meal_kit(A_MOD_REGEN, 0, 0), Some(406));
        assert_eq!(meal_kit(A_MOD_POWER_REGEN, 0, 0), Some(438));
        assert_eq!(meal_kit(A_MOD_POWER_REGEN, 1, 0), None);
        assert_eq!(
            meal_kit(A_PERIODIC_HEAL, 0, PERIODIC_PERCENT_OF_MAX),
            Some(406)
        );
        assert_eq!(
            meal_kit(A_PERIODIC_ENERGIZE, 0, PERIODIC_PERCENT_OF_MAX),
            Some(438)
        );
        assert_eq!(meal_kit(A_PERIODIC_HEAL, 0, 0), None);
    }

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
