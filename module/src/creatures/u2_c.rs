//! Named creature actions that take precedence over ordinary pursuit.
use super::{argelmach, leg::ScriptedMove};

/// npc_golem_lord_argelmachAI::Aggro pushes point zero over the combat chase.
pub(super) const ARGELMACH_MOVE: ScriptedMove = ScriptedMove {
    to: (846.801, 16.2806, -53.6395),
    run: true,
    travel_ms: 0,
    pathfinding: false,
    inform_point: Some(0),
};

pub(super) fn approaching_protectors(entry: u32, point: Option<u32>) -> bool {
    entry == argelmach::ENTRY && point == ARGELMACH_MOVE.inform_point
}

#[test]
fn argelmach_resumes_pursuit_only_after_the_aggro_point_lands() {
    let movement = ARGELMACH_MOVE;
    assert_eq!(movement.to, (846.801, 16.2806, -53.6395));
    assert_eq!(movement.inform_point, Some(0));
    assert!(approaching_protectors(8983, movement.inform_point));
    assert!(!approaching_protectors(8983, None));
    assert!(!approaching_protectors(8906, movement.inform_point));
}
