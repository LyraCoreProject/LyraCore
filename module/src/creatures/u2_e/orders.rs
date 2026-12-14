//! ruins_of_ahnqiraj.cpp, TuubidAI and QirajiWarriorAI.
use super::*;
use crate::creatures::{cycle, eventai, patrol, patrol::game_creature_formation, source_of};
use crate::game_creature_spawn;

pub(super) const CAPTAIN: u32 = 15392;
pub(super) const WARRIOR: u32 = 15387;
const ORDER: u32 = 25471;

fn leader(ctx: &ReducerContext, warrior: &WorldEntity) -> Option<u64> {
    let spawn = ctx.db.game_creature_spawn().guid().find(warrior.guid)?;
    let group = ctx
        .db
        .game_creature_formation()
        .source_guid()
        .find(source_of(&spawn))?;
    let guid = patrol::living_peer(ctx, warrior, group.leader_guid)?;
    let boss = ctx.db.game_world_entity().guid().find(guid)?;
    (boss.entry == CAPTAIN).then_some(guid)
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    let rows = ctx.db.game_creature_reaction();
    if rows.creature_guid().find(unit.guid).is_some() {
        return;
    }
    let now = time::now_ms(ctx);
    if unit.entry == CAPTAIN {
        arm(ctx, unit, now + 5001);
    } else if let Some(boss) = leader(ctx, unit) {
        arm_linked(ctx, unit, now + 2001, Some(boss));
        eventai::start_zone_combat(ctx, unit.guid);
    }
}

fn active(warrior: &WorldEntity, captain: &WorldEntity) -> bool {
    warrior.entry == WARRIOR
        && warrior.map_id == 509
        && captain.entry == CAPTAIN
        && !captain.dead
        && captain.instance_id == warrior.instance_id
        && captain.map_id == 509
}

pub(crate) fn commanded(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if unit.entry != WARRIOR || unit.map_id != 509 {
        return false;
    }
    ctx.db
        .game_creature_reaction()
        .creature_guid()
        .find(unit.guid)
        .and_then(|row| row.linked_unit)
        .and_then(|boss| ctx.db.game_world_entity().guid().find(boss))
        .is_some_and(|boss| active(unit, &boss))
}

fn order(
    old: Option<u64>,
    roll: Option<Option<u64>>,
    now: u64,
) -> Option<(Option<u64>, Option<u64>, u64)> {
    // No attacker retries next update. An attacker without a controlling player clears the mark.
    Some((old, roll?, now + 9001))
}

pub(super) fn update(
    ctx: &ReducerContext,
    mut row: CreatureReaction,
    unit: &WorldEntity,
    now: u64,
) {
    let rows = ctx.db.game_creature_reaction();
    if unit.entry == WARRIOR && !commanded(ctx, unit) {
        forget(ctx, unit.guid);
        cycle::reselect_victim(ctx, unit.guid);
        return;
    }
    if now < row.due_ms {
        return;
    }
    let units = ctx.db.game_world_entity();
    if unit.entry == CAPTAIN {
        let attackers: Vec<_> = crate::threat::ranked(ctx, unit.guid)
            .into_iter()
            .filter_map(|(guid, _)| units.guid().find(guid))
            .filter(|u| !u.dead && !combat::is_totem(ctx, u))
            .collect();
        let roll = (!attackers.is_empty()).then(|| {
            let target = &attackers[ctx.random::<u32>() as usize % attackers.len()];
            crate::loot::tag::controlling_character(ctx, target.guid)
        });
        let Some((old, mark, due)) = order(row.linked_unit, roll, now) else {
            return;
        };
        if let Some(guid) = old {
            spell::strip_spell_auras(ctx, guid, &[ORDER]);
        }
        if let Some(guid) = mark {
            cast(
                ctx,
                unit,
                ORDER,
                guid,
                spell::CreatureSpellStartMode::Direct,
            );
            // ScriptMgr::DoScriptText returns without sending: -1900117 is absent
            // from both script_texts and custom_texts in the pinned world.
        }
        row.linked_unit = mark;
        row.due_ms = due;
    } else {
        if let Some(mark) = row
            .linked_unit
            .and_then(|guid| rows.creature_guid().find(guid))
            .and_then(|boss| boss.linked_unit)
            .and_then(|guid| units.guid().find(guid))
            .filter(|p| !p.dead && crate::helpers::in_same_partition(p, 509, unit.instance_id))
        {
            cycle::direct_attack(ctx, unit.guid, mark.guid);
        }
        row.due_ms = now + 1401;
    }
    rows.creature_guid().update(row);
}

#[test]
fn tuubid_replaces_the_mark_even_on_a_non_player_roll_but_retries_an_empty_list() {
    assert_eq!(order(Some(7), None, 5001), None);
    assert_eq!(
        order(Some(7), Some(None), 5001),
        Some((Some(7), None, 14002))
    );
    assert_eq!(
        order(Some(7), Some(Some(8)), 5001),
        Some((Some(7), Some(8), 14002))
    );
}

#[test]
fn warriors_resume_threat_selection_when_their_captain_dies() {
    let mut warrior = WorldEntity::blank(1, 509, 5, [0.; 4]);
    warrior.entry = WARRIOR;
    let mut captain = WorldEntity::blank(2, 509, 5, [0.; 4]);
    captain.entry = CAPTAIN;
    assert!(active(&warrior, &captain));
    captain.dead = true;
    assert!(!active(&warrior, &captain));
    captain.dead = false;
    captain.instance_id = 6;
    assert!(!active(&warrior, &captain));
}
