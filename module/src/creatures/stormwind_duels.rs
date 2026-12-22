//! stormwind_city.cpp — Beat Bartleby and The Missing Diplomat (part 8).
use super::{
    eventai::{
        edges,
        mobility::{self, SummonDespawn},
        RelayFlagOperation,
    },
    leg::ScriptedMove,
    patrol,
    presentation::{
        apply_relay_faction, apply_relay_npc_flags, apply_relay_unit_flags, restore_faction,
    },
    SummonLocation,
};
use crate::{
    combat, encounter::dungeons::dialogue, game_world_entity, quest, spell, time, WorldEntity,
};
use lyracore_shared::constants::{npc_flags::QUESTGIVER, unit_flags::IMMUNE_TO_NPC};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

const BARTLEBY: u32 = 6090;
const BEAT: u32 = 1640;
const DASHEL: u32 = 4961;
const DIPLOMAT: u32 = 1447;
const THUG: u32 = 4969;

#[table(accessor = game_dashel_fight, name = "volatile_game_dashel_fight")]
pub struct DashelFight {
    #[primary_key]
    pub actor: u64,
    pub life: u64,
    pub player: u64,
    pub first: u64,
    pub second: u64,
    pub surrendered: bool,
}
crate::outside_table_catalog!(game_dashel_fight);

#[table(
    accessor = game_dashel_dialogue,
    name = "volatile_game_dashel_dialogue",
    scheduled(advance_dashel),
)]
pub struct DashelDialogue {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub step: u8,
}
crate::outside_table_catalog!(game_dashel_dialogue);

fn summon(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    player: u64,
    (x, y, z, orientation): (f32, f32, f32, f32),
) -> Option<u64> {
    let location = SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 30_000,
        despawn: SummonDespawn::TimedOrDead,
    };
    let guid = match mobility::place_temporary_summon(ctx, unit, THUG, location) {
        Ok(guid) => guid,
        Err(error) => {
            spacetimedb::log::warn!("Old Town Thug: {error}");
            return None;
        }
    };
    combat::arm_creature_engagement(ctx, guid, player, false);
    let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
    Some(guid)
}

pub(crate) fn accept(ctx: &ReducerContext, actor: u64, player: u64, entry: u32, quest: u32) {
    match (entry, quest) {
        (BARTLEBY, BEAT) => {
            let _ = apply_relay_faction(ctx, actor, 168, false);
        }
        (DASHEL, DIPLOMAT) => {
            let Some(unit) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(actor)
                .filter(|u| !u.dead && u.entry == DASHEL)
            else {
                return;
            };
            let fights = ctx.db.game_dashel_fight();
            let life = super::current_life_seq(ctx, actor);
            if let Some(previous) = fights.actor().find(actor) {
                if previous.life == life {
                    return;
                }
                clear(ctx, actor);
            }
            dialogue::say_to(ctx, unit, 1961, player);
            let _ = apply_relay_faction(ctx, actor, 189, false);
            let _ = apply_relay_npc_flags(ctx, actor, QUESTGIVER, RelayFlagOperation::Remove);
            let Some(unit) = ctx.db.game_world_entity().guid().find(actor) else {
                return;
            };
            let Some(first) = summon(
                ctx,
                &unit,
                player,
                (-8676.075, 443.74402, 99.63221, 3.981758),
            ) else {
                restore(ctx, actor);
                return;
            };
            let second = summon(
                ctx,
                &unit,
                player,
                (-8685.417, 443.13083, 99.52692, 5.759635),
            )
            .unwrap_or_default();
            fights.insert(DashelFight {
                actor,
                life,
                player,
                first,
                second,
                surrendered: false,
            });
        }
        _ => return,
    }
    if !combat::arm_creature_engagement(ctx, actor, player, false) {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(actor) {
            reset(ctx, &unit);
        }
    }
}

fn fight(ctx: &ReducerContext, actor: u64) -> Option<DashelFight> {
    ctx.db
        .game_dashel_fight()
        .actor()
        .find(actor)
        .filter(|row| row.life == super::current_life_seq(ctx, actor))
}

fn clear(ctx: &ReducerContext, actor: u64) {
    ctx.db.game_dashel_fight().actor().delete(actor);
    ctx.db.game_dashel_dialogue().actor().delete(actor);
}

fn restore(ctx: &ReducerContext, actor: u64) {
    clear(ctx, actor);
    restore_faction(ctx, actor);
    let _ = apply_relay_npc_flags(ctx, actor, QUESTGIVER, RelayFlagOperation::Add);
}

fn thug(ctx: &ReducerContext, guid: u64) -> Option<WorldEntity> {
    if guid == 0 {
        return None;
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.entry == THUG && !u.dead)
}

fn player_present(ctx: &ReducerContext, unit: &WorldEntity, player: u64) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(player)
        .is_some_and(|p| crate::helpers::in_same_partition(&p, unit.map_id, unit.instance_id))
}

pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.dead {
        return;
    }
    if unit.entry == BARTLEBY {
        restore_faction(ctx, unit.guid);
    } else if unit.entry == DASHEL {
        let Some(row) = fight(ctx, unit.guid).filter(|row| !row.surrendered) else {
            return;
        };
        restore(ctx, unit.guid);
        if player_present(ctx, unit, row.player) {
            quest::fail_script_group(ctx, row.player, DIPLOMAT);
        }
        for guid in [row.first, row.second] {
            if thug(ctx, guid).is_some() {
                let _ = mobility::force_despawn(ctx, guid, 0);
            }
        }
    }
}

pub(crate) fn died(ctx: &ReducerContext, entry: u32, actor: u64) {
    if entry != DASHEL {
        return;
    }
    if let Some(row) = fight(ctx, actor) {
        clear(ctx, actor);
        for guid in [row.first, row.second] {
            if guid != 0 {
                let _ = mobility::force_despawn(ctx, guid, 0);
            }
        }
    }
}

// Bartleby checks projected health. Dashel checks current health and strict overkill.
fn yields(entry: u32, health: u32, max: u32, damage: u32) -> bool {
    match entry {
        BARTLEBY => {
            damage > health || u64::from(health.saturating_sub(damage)) * 100 < u64::from(max) * 15
        }
        DASHEL => damage > health || u64::from(health) * 5 < u64::from(max),
        _ => false,
    }
}

fn stand_down(ctx: &ReducerContext, unit: &WorldEntity) {
    spell::shed_auras(ctx, spell::auras_on(ctx, unit.guid).collect());
    let _ = apply_relay_faction(ctx, unit.guid, 35, false);
    combat::engage::script_combat_stop(ctx, unit);
    if patrol::return_point(ctx, unit.guid).is_some_and(|home| !patrol::can_stay(ctx, unit, home)) {
        edges::await_arrival(ctx, unit.guid, None);
    } else if unit.entry == DASHEL {
        reached_home(ctx, unit.guid);
    }
}

pub(crate) fn prevent_damage(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    attacker: Option<&WorldEntity>,
    damage: u32,
) -> bool {
    if !yields(unit.entry, unit.health, unit.max_health, damage) {
        return false;
    }
    if unit.entry == BARTLEBY {
        let Some(source) = attacker else { return false };
        if source.is_player() {
            quest::event_happened(ctx, source.guid, BEAT);
        }
        combat::swing::evade_one(ctx, unit.guid);
        return true;
    }
    let Some(mut row) = fight(ctx, unit.guid).filter(|row| !row.surrendered) else {
        return false;
    };
    dialogue::say_by_guid(ctx, unit.guid, 1712);
    // Keep the two speaking roles distinct even when only the second thug survives.
    for slot in [&mut row.first, &mut row.second] {
        if let Some(helper) = thug(ctx, *slot) {
            stand_down(ctx, &helper);
        } else {
            *slot = 0;
        }
    }
    row.surrendered = true;
    ctx.db.game_dashel_fight().actor().update(row);
    stand_down(ctx, unit);
    true
}

const COMPLETE: u8 = 5;
fn first_step(first: u64, second: u64) -> u8 {
    if first == 0 && second == 0 {
        COMPLETE
    } else {
        0
    }
}

fn schedule(ctx: &ReducerContext, actor: u64, step: u8, delay_ms: i64) {
    ctx.db.game_dashel_dialogue().insert(DashelDialogue {
        scheduled_id: 0,
        scheduled_at: time::schedule_time(
            ctx,
            time::now(ctx) + TimeDuration::from_micros(delay_ms * 1000),
        ),
        actor,
        step,
    });
}

pub(crate) fn reached_home(ctx: &ReducerContext, actor: u64) {
    let Some(row) = fight(ctx, actor).filter(|row| row.surrendered) else {
        return;
    };
    if ctx.db.game_dashel_dialogue().actor().find(actor).is_none() {
        schedule(ctx, actor, first_step(row.first, row.second), 3000);
    }
}

fn depart(ctx: &ReducerContext, guid: u64, to: (f32, f32, f32)) {
    if thug(ctx, guid).is_some() {
        let _ = ScriptedMove {
            to,
            run: false,
            travel_ms: 0,
            pathfinding: true,
            inform_point: None,
        }
        .start(ctx, guid);
        let _ = mobility::force_despawn(ctx, guid, 3000);
    }
}

#[reducer]
pub fn advance_dashel(ctx: &ReducerContext, cue: DashelDialogue) {
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_dashel_dialogue()
            .scheduled_id()
            .delete(cue.scheduled_id)
    {
        return;
    }
    let actor = cue.actor;
    let Some(row) = fight(ctx, actor).filter(|row| row.surrendered) else {
        return;
    };
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(actor)
        .filter(|u| !u.dead && u.entry == DASHEL)
    else {
        clear(ctx, actor);
        return;
    };
    let delay = match cue.step {
        0 => {
            dialogue::say(ctx, unit, 1713);
            3000
        }
        1 => {
            if let Some(helper) = thug(ctx, row.first) {
                dialogue::say(ctx, helper, 1716);
            }
            1500
        }
        2 => {
            if let Some(helper) = thug(ctx, row.second) {
                dialogue::say(ctx, helper, 1715);
            }
            1000
        }
        3 => {
            depart(ctx, row.first, (-8669.339, 448.36298, 99.740005));
            1500
        }
        4 => {
            depart(ctx, row.second, (-8686.397, 447.5957, 99.99441));
            1000
        }
        _ => {
            if player_present(ctx, &unit, row.player) {
                quest::group_event_happened(ctx, row.player, &unit, DIPLOMAT);
            }
            restore(ctx, actor);
            return;
        }
    };
    schedule(ctx, actor, cue.step + 1, delay);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bartleby_yields_below_fifteen_percent_after_the_hit() {
        assert!(!yields(BARTLEBY, 20, 100, 5));
        assert!(yields(BARTLEBY, 20, 101, 5));
        assert!(yields(BARTLEBY, 20, 100, 20));
        assert!(yields(BARTLEBY, 20, 100, u32::MAX));
    }

    #[test]
    fn dashel_checks_health_before_the_hit_or_strict_overkill() {
        assert!(!yields(DASHEL, 20, 100, 20));
        assert!(yields(DASHEL, 20, 100, 21));
        assert!(yields(DASHEL, 19, 100, 1));
        assert!(!yields(THUG, 19, 100, 21));
    }

    #[test]
    fn only_a_fight_without_survivors_skips_the_conversation() {
        assert_eq!(first_step(0, 0), COMPLETE);
        assert_eq!(first_step(1, 0), 0);
        assert_eq!(first_step(0, 2), 0);
        assert_eq!(first_step(1, 2), 0);
    }
}
