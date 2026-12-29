use crate::creatures::cycle::sparse;
use lyracore_shared::constants::unit_flags;
use spacetimedb::{table, ReducerContext, Table};

use crate::{game_creature_spawn, game_world_entity};

#[table(
    accessor = game_creature_distraction,
    name = "volatile_game_creature_distraction",
    index(accessor = by_assistance_end, btree(columns = [assistance, ends_ms]))
)]
pub struct CreatureDistraction {
    #[primary_key]
    pub creature_guid: u64,
    pub ends_ms: u64,
    #[default(false)]
    pub assistance: bool,
}

// An alert outlives its distraction, including when combat cuts the distraction short.
#[table(accessor = game_creature_stealth_alert, name = "volatile_game_creature_stealth_alert")]
pub struct CreatureStealthAlert {
    #[primary_key]
    pub creature_guid: u64,
    pub ready_ms: u64,
}

impl CreatureStealthAlert {
    fn start(creature_guid: u64, now: u64) -> Self {
        Self {
            creature_guid,
            ready_ms: now + 10_000,
        }
    }

    fn ready(&self, now: u64) -> bool {
        now >= self.ready_ms
    }
}

pub(crate) fn clear_alert(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_creature_stealth_alert()
        .creature_guid()
        .delete(guid);
}

pub(crate) fn alert(
    ctx: &ReducerContext,
    creature_guid: u64,
    invoker_guid: u64,
    dest: (f32, f32, f32),
) {
    let now = crate::time::now_ms(ctx);
    let alerts = ctx.db.game_creature_stealth_alert();
    let prior = alerts.creature_guid().find(creature_guid);
    if prior.as_ref().is_some_and(|row| !row.ready(now))
        || active(ctx, creature_guid)
        || !distract(ctx, creature_guid, dest, 5)
    {
        return;
    }
    let row = CreatureStealthAlert::start(creature_guid, now);
    if prior.is_some() {
        alerts.creature_guid().update(row);
    } else {
        alerts.insert(row);
    }
    crate::native::combat::stealth_alert(ctx, creature_guid);
    super::eventai::edges::eventai_on_stealth_alert(ctx, creature_guid, invoker_guid);
}

fn length_ms(seconds: i32) -> Option<u64> {
    u64::try_from(seconds)
        .ok()
        .filter(|&s| s > 0)
        .map(|s| s * 1_000)
}

pub(crate) fn distract(
    ctx: &ReducerContext,
    creature_guid: u64,
    dest: (f32, f32, f32),
    seconds: i32,
) -> bool {
    let Some(length_ms) = length_ms(seconds) else {
        return false;
    };
    let entities = ctx.db.game_world_entity();
    let Some(mut creature) = entities.guid().find(creature_guid) else {
        return false;
    };
    if creature.dead
        || creature.unit_flags & unit_flags::IN_COMBAT != 0
        || crate::combat::is_engaged(ctx, creature_guid)
        || super::eventai::movement::returning_home(ctx, creature_guid)
        || crate::spell::is_action_blocked(ctx, creature_guid)
        || !crate::nav::has_los(
            ctx,
            creature.map_id,
            creature.instance_id,
            dest,
            crate::world::position(ctx, &creature).point(),
        )
    {
        return false;
    }
    // EffectDistract turns players too, but only creatures get a movement timer.
    if creature.is_player() {
        super::leg::stop_facing(ctx, &mut creature, (dest.0, dest.1));
        creature.update(ctx);
        return true;
    }
    // DistractMovementGenerator::Initialize stands the creature before it turns.
    creature.unit_bytes_1 &= !0xff;
    super::leg::stop_facing(ctx, &mut creature, (dest.0, dest.1));
    creature.update(ctx);
    let row = CreatureDistraction {
        creature_guid,
        ends_ms: crate::time::now_ms(ctx) + length_ms,
        assistance: false,
    };
    let table = ctx.db.game_creature_distraction();
    if table.creature_guid().find(creature_guid).is_some() {
        table.creature_guid().update(row);
    } else {
        sparse::insert!(table, row);
    }
    true
}

// AssistanceDistractMovementGenerator::Finalize runs even in combat, where
// ordinary idle facing never runs. Consume the wait before any attack callback.
pub(super) fn finish_assistance(ctx: &ReducerContext, scope: &super::TickScope) {
    use crate::game_melee_attack;
    let table = ctx.db.game_creature_distraction();
    let now = crate::time::now_ms(ctx);
    let due: Vec<_> = table
        .by_assistance_end()
        // DistractMovementGenerator::Update expires strictly past the deadline.
        .filter((true, 0u64..now))
        .filter(|wait| scope.slice().owns(wait.creature_guid))
        .collect();
    for wait in due {
        let guid = wait.creature_guid;
        if crate::pass::unit(ctx, guid).is_some_and(|unit| !scope.covers(unit.instance_id)) {
            continue;
        }
        if !table
            .creature_guid()
            .find(guid)
            .is_some_and(|row| row.assistance && row.ends_ms == wait.ends_ms)
        {
            continue;
        }
        clear(ctx, guid);
        if let Some(attack) = ctx.db.game_melee_attack().attacker_guid().find(guid) {
            crate::combat::engage::restart_creature_attack(ctx, &attack);
        }
    }
}

fn wait(ctx: &ReducerContext, guid: u64) -> Option<CreatureDistraction> {
    sparse::find!(ctx.db.game_creature_distraction(), guid)
}

pub(crate) fn active(ctx: &ReducerContext, guid: u64) -> bool {
    wait(ctx, guid).is_some_and(|row| row.assistance || crate::time::now_ms(ctx) < row.ends_ms)
}

fn expired(ctx: &ReducerContext, guid: u64) -> bool {
    wait(ctx, guid).is_some_and(|row| !row.assistance && crate::time::now_ms(ctx) >= row.ends_ms)
}

pub(crate) fn expired_facing(ctx: &ReducerContext, guid: u64) -> Option<f32> {
    if !expired(ctx, guid) {
        return None;
    }
    ctx.db
        .game_creature_spawn()
        .guid()
        .find(guid)
        .map(|spawn| spawn.orientation)
        .or_else(|| {
            ctx.db
                .game_world_entity()
                .guid()
                .find(guid)
                .map(|creature| crate::world::position(ctx, &creature).orientation)
        })
}

pub(crate) fn end_expired(ctx: &ReducerContext, guid: u64) {
    if expired(ctx, guid) {
        clear(ctx, guid);
    }
}

pub(crate) fn clear(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_creature_distraction()
        .creature_guid()
        .delete(guid);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_warning_stays_on_cooldown_after_its_distraction_ends() {
        let alert = CreatureStealthAlert::start(42, 1000);
        assert!(!alert.ready(6000));
        assert!(!alert.ready(10999));
        assert!(alert.ready(11000));
    }

    #[test]
    fn the_effect_amount_is_the_length_in_seconds() {
        assert_eq!(length_ms(10), Some(10_000));
        assert_eq!(length_ms(0), None);
        assert_eq!(length_ms(-5), None);
    }
}
