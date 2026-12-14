//! Winter Veil and Love is in the Air hit scripts from SpellEffects.cpp.
use lyracore_shared::constants::npc_flags;
use spacetimedb::{log, ReducerContext};

use super::{caster_roll, start_self, trigger_self};
use crate::creatures::{eventai::RelayFlagOperation, presentation};
use crate::game_world_entity;

pub(super) fn snowball(ctx: &ReducerContext, caster: u64, target: u64) {
    let units = ctx.db.game_world_entity();
    if units.guid().find(target).is_some_and(|u| u.is_player())
        && !crate::spell::has_aura(ctx, target, 21354)
        // Player::IsInSameRaidWith also accepts oneself without a group.
        && (caster == target || crate::group::same_group(ctx, caster, target))
        && units.guid().find(caster).is_some_and(|u| u.is_player())
    {
        trigger_self(ctx, target, 21167);
    }
}

// Guards give pledges, citizens give gifts. Both use the caster's faction template.
fn rewards(guard: bool, faction: u32) -> Option<(u32, u32)> {
    Some(match (guard, faction) {
        (true, 11) => (27242, 27510),
        (true, 85) => (27247, 27507),
        (true, 57) => (27244, 27506),
        (true, 68 | 71) => (27246, 27515),
        (true, 79) => (27245, 27504),
        (true, 105) => (27248, 27513),
        (false, 12 | 123) => (27525, 27509),
        (false, 29 | 83 | 85 | 126 | 876 | 1215) => (27523, 27505),
        (false, 55 | 57 | 875) => (27520, 27503),
        (false, 68) => (27529, 27512),
        (false, 80) => (27519, 26901),
        (false, 104 | 105 | 412) => (27524, 27511),
        _ => return None,
    })
}

fn gift(
    rewards: (u32, u32),
    roll: impl FnOnce(u32) -> u32,
    adored: impl FnOnce() -> bool,
) -> Option<u32> {
    (roll(5) != 0).then(|| if adored() { rewards.0 } else { rewards.1 })
}

pub(super) fn valentine(ctx: &ReducerContext, caster: u64, target: u64, guard: bool) {
    let units = ctx.db.game_world_entity();
    let Some(player) = units.guid().find(target).filter(|u| u.is_player()) else {
        return;
    };
    if guard
        && (crate::spell::has_aura(ctx, target, 26898)
            || crate::items::item_count(ctx, target, 21815) == 0)
    {
        return;
    }
    let Some(pair) = units
        .guid()
        .find(caster)
        .and_then(|u| rewards(guard, u.faction_template))
    else {
        return;
    };
    let reward = gift(
        pair,
        |max| caster_roll(ctx, caster, max),
        || crate::spell::has_aura(ctx, target, 26680),
    );
    // Only the mood is an ordinary cast. Choose the gift before applying Adored.
    start_self(ctx, &player, if reward.is_some() { 26680 } else { 26898 });
    if let Some(id) = reward {
        trigger_self(ctx, target, id);
        trigger_self(ctx, target, 26879);
    }
}

fn timer_flags(flags: u32) -> u32 {
    if flags & npc_flags::INNKEEPER != 0 {
        npc_flags::GOSSIP | npc_flags::VENDOR
    } else {
        npc_flags::GOSSIP
    }
}

pub(super) fn timer(ctx: &ReducerContext, target: u64, child: u32) {
    let Some(npc) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .filter(|u| !u.is_player())
    else {
        return;
    };
    if let Err(err) = presentation::apply_relay_npc_flags(
        ctx,
        target,
        timer_flags(npc.npc_flags),
        RelayFlagOperation::Add,
    ) {
        log::info!("Valentine timer could not update {target}: {err}");
    }
    trigger_self(ctx, target, child);
}

const WONDERVOLT_FORMS: [u32; 4] = [26272, 26157, 26273, 26274];

fn wondervolt_reaches(
    (x, y, z): (f32, f32, f32),
    source_radius: f32,
    (tx, ty, tz): (f32, f32, f32),
    target_radius: f32,
) -> bool {
    let limit = 1.0 + source_radius + target_radius;
    (tx - x).powi(2) + (ty - y).powi(2) + (tz - z).powi(2) < limit * limit
}

pub(super) fn wondervolt(
    ctx: &ReducerContext,
    caster: u64,
    target: u64,
    dest: Option<(f32, f32, f32)>,
) {
    let units = ctx.db.game_world_entity();
    let (Some(source), Some(unit)) = (units.guid().find(caster), units.guid().find(target)) else {
        return;
    };
    // Unowned traps use the user as a proxy caster and supply their location as dest.
    let (origin, radius) = match dest {
        Some(point) => (point, 0.389),
        None => {
            let at = crate::world::position(ctx, &source);
            (
                (at.x, at.y, at.z),
                crate::combat::reach::bounding_radius(ctx, &source),
            )
        }
    };
    let at = crate::world::position(ctx, &unit);
    if !crate::helpers::in_same_partition(&unit, source.map_id, source.instance_id)
        || !wondervolt_reaches(
            origin,
            radius,
            (at.x, at.y, at.z),
            crate::combat::reach::bounding_radius(ctx, &unit),
        )
    {
        return;
    }
    super::clear(ctx, target, &WONDERVOLT_FORMS);
    trigger_self(
        ctx,
        target,
        WONDERVOLT_FORMS[caster_roll(ctx, caster, 3) as usize],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wondervolt_measures_the_gap_from_the_trap_in_three_dimensions() {
        let user = (10., 10., 10.);
        assert!(wondervolt_reaches((10., 10., 11.7), 0.389, user, 0.4));
        assert!(!wondervolt_reaches((10., 10., 11.8), 0.389, user, 0.4));
        assert!(!wondervolt_reaches((12., 10., 10.), 0.5, user, 0.5));
    }

    #[test]
    fn valentines_choose_pledges_or_gifts_before_applying_adored() {
        assert_eq!(rewards(true, 12), None);
        assert_eq!(rewards(false, 71), None);
        assert_eq!(rewards(true, 71), rewards(true, 68));
        for faction in [29, 83, 85, 126, 876, 1215] {
            assert_eq!(rewards(false, faction), Some((27523, 27505)));
        }
        for (guard, friendship, adoration) in [(true, 27244, 27506), (false, 27520, 27503)] {
            let pair = rewards(guard, 57).unwrap();
            assert_eq!(gift(pair, |_| 0, || panic!()), None);
            for draw in 1..=5 {
                let roll = |max| {
                    assert_eq!(max, 5);
                    draw
                };
                assert_eq!(gift(pair, roll, || true), Some(friendship));
                assert_eq!(gift(pair, roll, || false), Some(adoration));
            }
        }
    }

    #[test]
    fn valentine_timers_add_vendor_only_for_innkeepers() {
        assert_eq!(timer_flags(npc_flags::QUESTGIVER), npc_flags::GOSSIP);
        assert_eq!(
            timer_flags(npc_flags::INNKEEPER | npc_flags::QUESTGIVER),
            npc_flags::GOSSIP | npc_flags::VENDOR
        );
    }
}
