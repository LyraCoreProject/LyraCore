//! Guard Didier and the caravan mules (eastern_plaguelands.cpp, d9173eca).
use super::eventai::{mobility, movement, RelayFlagOperation, RelayForcedMovement, RelayMovement};
use super::{patrol, CreatureReactState};
use crate::{
    game_creature_ai_state, game_creature_template, game_world_entity, world, WorldEntity,
};
use spacetimedb::ReducerContext;

const DIDIER: u32 = 16226;
const MULE: u32 = 16232;

pub(crate) fn caravan(entry: u32) -> bool {
    matches!(entry, DIDIER | MULE)
}

fn survivors(ctx: &ReducerContext, unit: &WorldEntity) -> Vec<u64> {
    let Some(slot) = patrol::slot(ctx, unit.guid) else {
        return vec![];
    };
    patrol::members(ctx, unit.instance_id, slot.leader_guid)
        .into_iter()
        .filter(|m| m.source_guid != slot.source_guid)
        .filter_map(|m| patrol::living_peer(ctx, unit, m.source_guid))
        .collect()
}

fn provoked(entry: u32, damage: bool, distance_sq: f32, radius: f32) -> bool {
    caravan(entry) && (damage || distance_sq < radius * radius)
}

// AttackStart keeps far attackers on the threat list. DamageTaken bypasses the distance gate.
pub(crate) fn enable(ctx: &ReducerContext, guid: u64, target: u64, damage: bool) -> bool {
    let Some(unit) = crate::pass::unit(ctx, guid).filter(|u| caravan(u.entry)) else {
        return false;
    };
    let Some(enemy) = crate::pass::unit(ctx, target) else {
        return false;
    };
    let range = ctx
        .db
        .game_creature_template()
        .entry()
        .find(unit.entry)
        .map_or(0., |t| t.detection_range());
    let radius = super::aggro_radius(unit.level, enemy.level, range, 0.);
    if !provoked(
        unit.entry,
        damage,
        world::position(ctx, &unit).dist_sq(&world::position(ctx, &enemy)),
        radius,
    ) {
        crate::threat::add_threat(ctx, guid, target, 0);
        return false;
    }
    for actor in std::iter::once(guid).chain(survivors(ctx, &unit)) {
        let _ = mobility::set_react_state(ctx, actor, CreatureReactState::Aggressive);
    }
    true
}

pub(super) fn died(ctx: &ReducerContext, guid: u64, entry: u32) {
    if !caravan(entry) {
        return;
    }
    let Some(unit) = crate::pass::unit(ctx, guid) else {
        return;
    };
    for peer in survivors(ctx, &unit) {
        if entry == DIDIER {
            let _ = mobility::schedule_despawn(ctx, peer, 1, 0);
        } else if crate::pass::unit(ctx, peer).is_some_and(|p| p.entry == DIDIER) {
            mobility::change_state(ctx, peer, |s| s.mule_died = true);
        }
    }
}

fn loss_menu(entry: u32, lost: bool) -> Option<(u32, u32)> {
    (entry == DIDIER && lost).then_some((7168, 90000))
}

pub(super) fn reached_home(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = crate::pass::unit(ctx, guid).filter(|u| caravan(u.entry) && !u.dead) else {
        return;
    };
    let lost = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(guid)
        .is_some_and(|s| s.mule_died);
    let Some((menu, delay)) = loss_menu(unit.entry, lost) else {
        let _ = mobility::set_react_state(ctx, guid, CreatureReactState::Passive);
        return;
    };
    mobility::change_state(ctx, guid, |s| s.mule_died = false);
    let _ = movement::apply_relay_idle(
        ctx,
        guid,
        RelayMovement::Stationary,
        RelayForcedMovement::Inherit,
    );
    crate::encounter::dungeons::dialogue::say_by_guid(ctx, guid, 12118);
    let _ = super::set_creature_gossip_menu(ctx, guid, menu);
    let _ = super::presentation::apply_relay_npc_flags(
        ctx,
        guid,
        lyracore_shared::constants::npc_flags::GOSSIP,
        RelayFlagOperation::Add,
    );
    for actor in std::iter::once(guid).chain(survivors(ctx, &unit)) {
        super::u2_d::remove_aura(ctx, actor, 28114);
        let _ = mobility::schedule_despawn(ctx, actor, delay, 0);
    }
    if let Some(actor) = ctx.db.game_world_entity().guid().find(guid) {
        let _ = super::rest::play_emote(ctx, actor, 18, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_passive_mule_waits_for_close_range_or_damage() {
        assert!(!provoked(MULE, false, 401., 20.));
        assert!(provoked(MULE, false, 399., 20.));
        assert!(provoked(MULE, true, 900., 20.));
        assert!(provoked(DIDIER, true, 900., 20.));
        assert!(!provoked(1, true, 1., 20.));
    }
    #[test]
    fn only_didier_switches_menu_and_retires_the_caravan_after_a_loss() {
        assert_eq!(loss_menu(DIDIER, true), Some((7168, 90000)));
        assert_eq!(loss_menu(DIDIER, false), None);
        assert_eq!(loss_menu(MULE, true), None);
    }
}
