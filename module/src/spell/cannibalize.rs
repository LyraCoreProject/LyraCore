use super::cast::{cast_triggered, CastRequest};
use crate::{game_world_entity, WorldEntity};
use lyracore_shared::guid;
use spacetimedb::{log, ReducerContext};

fn channel(request: &CastRequest) -> Option<CastRequest> {
    let target = request.target_guid;
    if request.spell_id != 20577
        || target == 0
        || !matches!(
            guid::high(target),
            0 | guid::UNIT | guid::PET | guid::CORPSE
        )
    {
        return None;
    }
    Some(CastRequest::new(
        request.caster_guid,
        20578,
        request.level,
        request.caster_guid,
    ))
}

pub(super) fn finish(ctx: &ReducerContext, request: &CastRequest) {
    if let Some(cast) = channel(request) {
        if let Err(err) = cast_triggered(
            ctx,
            cast.caster_guid,
            cast.spell_id,
            cast.level,
            cast.target_guid,
        ) {
            log::info!("Cannibalize channel refused: {err}");
        }
    }
}

fn animate(unit: &mut WorldEntity, power: Option<i32>) -> bool {
    let state = match power {
        Some(p) if !unit.dead && i32::from(unit.power_type()) == p => 398,
        Some(_) => return false,
        None => 0,
    };
    if unit.emote_state == state {
        return false;
    }
    unit.emote_state = state;
    true
}

pub(super) fn tick(ctx: &ReducerContext, mut unit: WorldEntity, power: i32) {
    if animate(&mut unit, Some(power)) {
        unit.update(ctx);
    }
}

pub(super) fn end(ctx: &ReducerContext, target: u64) {
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(target) {
        if animate(&mut unit, None) {
            unit.update(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cannibalize_channels_on_the_caster_for_units_and_corpses_only() {
        let cast = |target| channel(&CastRequest::new(7, 20577, 60, target));
        for target in [8, guid::creature(1, 2), guid::compose(guid::CORPSE, 8)] {
            assert_eq!(cast(target), Some(CastRequest::new(7, 20578, 60, 7)));
        }
        assert_eq!(cast(0), None);
        assert_eq!(cast(guid::compose(guid::GAMEOBJECT, 8)), None);
    }

    #[test]
    fn cannibalize_animates_matching_living_targets_and_resets_on_removal() {
        let mut unit = WorldEntity::blank(1, 0, 0, [0.; 4]);
        unit.unit_bytes_0 = 1 << 24;
        assert!(!animate(&mut unit, Some(0)));
        assert!(animate(&mut unit, Some(1)));
        assert_eq!(unit.emote_state, 398);
        unit.dead = true;
        assert!(animate(&mut unit, None));
        assert_eq!(unit.emote_state, 0);
        assert!(!animate(&mut unit, Some(1)));
    }
}
