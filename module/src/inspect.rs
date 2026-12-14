use spacetimedb::ReducerContext;

use crate::npc_interaction::INTERACTION_RANGE_SQ;

pub(crate) fn can_inspect(
    target_is_player: bool,
    same_map: bool,
    cinematic: bool,
    dist_sq: f32,
    attackable: bool,
) -> Result<(), String> {
    if !target_is_player {
        return Err("inspect target is not a player".to_string());
    }
    if dist_sq > INTERACTION_RANGE_SQ {
        return Err("inspect target out of range".to_string());
    }
    // GetDistance3dToCenter compares coordinates globally. Only attacks require the same map.
    if same_map && !cinematic && attackable {
        return Err("inspect target is attackable".to_string());
    }
    Ok(())
}

pub(crate) fn apply_inspect(
    ctx: &ReducerContext,
    inspector: crate::WorldEntity,
    target_guid: u64,
) -> Result<(), crate::Refusal> {
    let target = crate::helpers::live_entity(ctx, target_guid)
        .map_err(|_| "no such inspect target".to_string())?;
    let dist_sq = crate::world::distance_sq(ctx, &inspector, &target);
    let attackable = inspector.guid != target.guid
        && target.detectable_at(crate::time::now_ms(ctx))
        && !target.dead
        && !target.godmode
        && crate::combat::flags_allow_harm(ctx, &inspector, &target)
        && crate::combat::may_harm(ctx, &inspector, &target)
        && crate::combat::relation(ctx, &target, &inspector) != crate::combat::Relation::Friendly;
    Ok(can_inspect(
        target.is_player(),
        target.map_id == inspector.map_id && target.instance_id == inspector.instance_id,
        crate::native::cinematic_active(ctx, target.guid),
        dist_sq,
        attackable,
    )?)
}

#[cfg(test)]
mod tests {
    use super::{can_inspect, INTERACTION_RANGE_SQ};

    #[test]
    fn cinematic_players_are_temporarily_unattackable_but_range_still_applies() {
        assert!(can_inspect(true, true, true, INTERACTION_RANGE_SQ, true).is_ok());
        assert!(can_inspect(true, true, true, INTERACTION_RANGE_SQ + 1.0, true).is_err());
    }

    #[test]
    fn inspection_across_maps_still_checks_distance_but_cannot_be_an_attack() {
        assert!(can_inspect(true, false, false, 0.0, false).is_ok());
        assert!(can_inspect(true, false, false, INTERACTION_RANGE_SQ, true).is_ok());
        assert_eq!(
            can_inspect(true, false, false, INTERACTION_RANGE_SQ + 1.0, true).unwrap_err(),
            "inspect target out of range"
        );
    }

    #[test]
    fn inspection_requires_an_in_range_player_the_inspector_cannot_attack() {
        assert!(can_inspect(true, true, false, 0.0, false).is_ok());
        assert!(can_inspect(true, true, false, INTERACTION_RANGE_SQ, false).is_ok());

        assert_eq!(
            can_inspect(false, true, false, 0.0, false).unwrap_err(),
            "inspect target is not a player"
        );
        assert_eq!(
            can_inspect(true, true, false, INTERACTION_RANGE_SQ + 1.0, false).unwrap_err(),
            "inspect target out of range"
        );
        assert_eq!(
            can_inspect(true, true, false, 0.0, true).unwrap_err(),
            "inspect target is attackable"
        );
    }
}

#[test]
fn vanish_permits_inspection_only_until_detection_resumes() {
    let mut rogue = crate::WorldEntity::blank(1, 0, 0, [0.; 4]);
    rogue.undetectable_until_ms = 2100;
    let inspect = |now| can_inspect(true, true, false, 1., rogue.detectable_at(now));
    assert!(inspect(2099).is_ok());
    assert!(inspect(2100).is_err());
}
