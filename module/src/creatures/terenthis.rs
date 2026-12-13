//! darkshore.cpp — QuestComplete_npc_terenthis, Escape Through Force or Stealth.
use super::{
    eventai::{
        mobility::SummonDespawn, movement::apply_relay_walking, scourge, RelayForcedMovement,
    },
    place_temporary_summon, SummonLocation,
};
use crate::game_world_entity;
use spacetimedb::ReducerContext;

const SELARIN: u32 = 3694;

fn escape_reward(entry: u32, quest: u32) -> bool {
    matches!((entry, quest), (3693, 994 | 995))
}

/// Only a fresh summon lets the shared quest end script (994) take over.
pub(crate) fn suppress_end_script(
    ctx: &ReducerContext,
    entry: u32,
    giver: u64,
    quest: u32,
) -> bool {
    if !escape_reward(entry, quest) {
        return false;
    }
    let Some(terenthis) = ctx.db.game_world_entity().guid().find(giver) else {
        return false;
    };
    let nearby = !scourge::nearby(ctx, &terenthis, SELARIN, 40).is_empty();
    suppress(nearby, |location| {
        place_temporary_summon(ctx, &terenthis, SELARIN, location)
            .and_then(|guid| apply_relay_walking(ctx, guid, RelayForcedMovement::Run))
    })
}

fn suppress(nearby: bool, summon: impl FnOnce(SummonLocation) -> Result<(), String>) -> bool {
    nearby
        || summon(SummonLocation {
            x: 6409.01,
            y: 381.597,
            z: 13.7997,
            orientation: 1.0,
            lifetime_ms: 120_000,
            despawn: SummonDespawn::TimedCombatOrDead,
        })
        .is_err()
}

#[test]
fn both_escape_quests_end_at_terenthis() {
    assert!(escape_reward(3693, 994));
    assert!(escape_reward(3693, 995));
    assert!(!escape_reward(3692, 994));
    assert!(!escape_reward(3693, 985));
}

#[test]
fn a_nearby_selarin_suppresses_the_script_without_another_summon() {
    assert!(suppress(true, |_| panic!("duplicate Selarin")));
}

#[test]
fn only_successful_placement_hands_off_to_the_end_script() {
    assert!(suppress(false, |_| Err("missing template".into())));
    assert!(!suppress(false, |location| {
        assert_eq!(
            (location.x, location.y, location.z, location.orientation),
            (6409.01, 381.597, 13.7997, 1.0)
        );
        assert_eq!(location.lifetime_ms, 120_000);
        assert_eq!(location.despawn, SummonDespawn::TimedCombatOrDead);
        Ok(())
    }));
}
