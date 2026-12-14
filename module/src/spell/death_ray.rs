//! Gnomish Death Ray stores the running damage on its own periodic aura.
use super::cast::resolve::{custom_cast, CastOrigin, CastRequest};
use super::tables::Shed;
use crate::{game_world_entity, Aura};
use spacetimedb::{log, ReducerContext};

pub(super) fn charge(ctx: &ReducerContext, target: u64, amount: i32) -> i32 {
    if super::control::channel_auras(ctx, target).any(|a| a.spell_id == 13278) {
        amount
    } else {
        0
    }
}

fn discharge(cause: Shed, total: i32, target: u64) -> Option<(u64, i32)> {
    (cause == Shed::Expiry && total > 0 && target != 0).then_some((target, total))
}

pub(super) fn removed(ctx: &ReducerContext, aura: &Aura, cause: Shed) {
    let units = ctx.db.game_world_entity();
    let Some(caster) = units.guid().find(aura.target_guid) else {
        return;
    };
    let Some((target, damage)) = discharge(cause, aura.amount_remaining, caster.target_guid) else {
        return;
    };
    if !units
        .guid()
        .find(target)
        .is_some_and(|u| crate::helpers::in_same_partition(&u, caster.map_id, caster.instance_id))
    {
        return;
    }
    let request = CastRequest::new(caster.guid, 13279, caster.level as u8, target);
    if let Err(err) = custom_cast(ctx, request, CastOrigin::Triggered, damage) {
        log::info!("Death Ray discharge failed: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn death_ray_fires_the_accumulated_damage_at_the_current_target_only_on_expiry() {
        assert_eq!(discharge(Shed::Expiry, 1300, 7), Some((7, 1300)));
        assert_eq!(discharge(Shed::Expiry, 0, 7), None);
        assert_eq!(discharge(Shed::Expiry, 1300, 0), None);
        for cause in [
            Shed::Death,
            Shed::Cancel,
            Shed::Dispel,
            Shed::Removal,
            Shed::EndingChannel,
        ] {
            assert_eq!(discharge(cause, 1300, 7), None);
        }
    }
}
