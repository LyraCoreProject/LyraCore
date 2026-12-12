use crate::package_config::game_package_config;
use spacetimedb::ReducerContext;

use crate::{
    game_creature_template, game_hunter_pet, game_world_entity, CreatureTemplate, HunterPet,
};

const MAX_LOYALTY_LEVEL: u8 = 6;
const LOYALTY_LEVEL_UP: [u32; 6] = [5_500, 11_500, 17_000, 23_500, 31_000, 39_500];
const LOYALTY_LEVEL_START: [u32; 6] = [2_000, 4_500, 7_000, 10_000, 13_500, 17_500];

use super::pet_care::{happiness_state, HappinessState as PetHappinessState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PetProgress {
    level: u32,
    xp: u32,
}

pub(crate) fn pet_xp_to_next_level(level: u32) -> u32 {
    crate::xp::xp_to_next_level(level) / 4
}

fn advance_pet(mut pet: PetProgress, owner_level: u32, award: u32) -> PetProgress {
    let cap = owner_level.min(60);
    if pet.level > cap {
        pet.level = cap;
        pet.xp = 0;
        return pet;
    }
    if award == 0 || pet.level >= cap {
        if pet.level >= cap {
            pet.xp = 0;
        }
        return pet;
    }

    let mut available = u64::from(pet.xp) + u64::from(award);
    while pet.level < cap {
        let threshold = u64::from(pet_xp_to_next_level(pet.level));
        if threshold == 0 || available < threshold {
            break;
        }
        available -= threshold;
        pet.level += 1;
    }
    pet.xp = if pet.level < cap {
        available.min(u64::from(u32::MAX)) as u32
    } else {
        0
    };
    pet
}

fn loyalty_after_delta(level: u8, progress: u32, delta: i32) -> Option<(u8, u32)> {
    let level = level.clamp(1, MAX_LOYALTY_LEVEL);
    // Pet::ModifyLoyalty compares the sum, even if the saved points already exceed the cap.
    let next = i64::from(progress) + i64::from(delta);
    let new_level = if next < 0 {
        if level == 1 {
            return None;
        }
        level - 1
    } else if next > i64::from(LOYALTY_LEVEL_UP[usize::from(level - 1)]) {
        if level == MAX_LOYALTY_LEVEL {
            return Some((level, progress));
        }
        level + 1
    } else {
        return Some((level, next as u32));
    };
    Some((new_level, LOYALTY_LEVEL_START[usize::from(new_level - 1)]))
}

fn care_loyalty_delta(state: PetHappinessState) -> i32 {
    match state {
        PetHappinessState::Happy => 20,
        PetHappinessState::Content => 10,
        PetHappinessState::Unhappy => -20,
    }
}

fn kill_loyalty_bonus(pet_level: u32, loyalty_level: u8) -> u32 {
    if pet_level > 100 {
        return 0;
    }
    ((100 - pet_level) / 10) + u32::from(MAX_LOYALTY_LEVEL - loyalty_level.min(6))
}

fn scaled_gain(points: i32, rate: f32) -> i32 {
    if points > 0 && rate.is_finite() && rate >= 0.0 {
        (points as f32 * rate) as i32
    } else {
        points
    }
}

fn loyalty_rate(ctx: &ReducerContext) -> f32 {
    ctx.db
        .game_package_config()
        .by_package_key()
        .filter(("pets", "Rate.Loyalty"))
        .next()
        .and_then(|row| row.value.parse().ok())
        .unwrap_or(1.0)
}

pub(super) fn care_loyalty(ctx: &ReducerContext, pet: &HunterPet) -> Option<(u8, u32)> {
    loyalty_after_delta(
        pet.loyalty_level,
        pet.loyalty_progress,
        scaled_gain(
            care_loyalty_delta(happiness_state(pet.happiness)),
            loyalty_rate(ctx),
        ),
    )
}

fn earns_kill_progress(level: u32, owner_level: u32, award: u32) -> bool {
    award > 0 && level < owner_level.min(60)
}

fn scaled_max_health(base_level: u32, base_health: u32, level: u32) -> Option<u32> {
    (base_level != 0).then(|| {
        ((u64::from(base_health.max(1)) * u64::from(level.max(1))) / u64::from(base_level))
            .clamp(1, u64::from(u32::MAX)) as u32
    })
}

/// A Hunter pet's maximum health at `level`; `None` when the template has no base level.
pub(super) fn hunter_pet_max_health(
    ctx: &ReducerContext,
    template: &CreatureTemplate,
    level: u32,
) -> Option<u32> {
    let base_health = super::catalogue::level_stats(ctx, template, template.level).map_or_else(
        || super::scale_health_for_rank(template.health, template.rank),
        |stats| stats.health,
    );
    scaled_max_health(template.level, base_health, level)
}

fn refreshed_pet_health(
    current_health: u32,
    current_max_health: u32,
    new_max_health: Option<u32>,
) -> (u32, u32) {
    let old_max = current_max_health.max(1);
    let new_max = new_max_health.unwrap_or(old_max);
    let health = (u64::from(current_health) * u64::from(new_max))
        .div_ceil(u64::from(old_max))
        .clamp(1, u64::from(new_max)) as u32;
    (health, new_max)
}

fn refresh_live_level(ctx: &ReducerContext, pet: &HunterPet, level: u32) {
    let Some(mut live) = super::pet_of(ctx, pet.owner_guid) else {
        return;
    };
    if !eligible_live_pet(pet.pet_id, super::live_pet_kind(ctx, live.guid), live.dead) {
        return;
    }
    let kind = super::PetKind::Hunter { pet_id: pet.pet_id };
    if super::pet_stats::take_level(ctx, &mut live, kind, level) {
        live.update(ctx);
        return;
    }
    // A Shard that has not imported the Hunter pet level rows scales the template's health.
    let Some(template) = ctx
        .db
        .game_creature_template()
        .entry()
        .find(pet.creature_entry)
    else {
        live.level = level;
        live.update(ctx);
        return;
    };
    let (health, max_health) = refreshed_pet_health(
        live.health,
        live.max_health,
        hunter_pet_max_health(ctx, &template, level),
    );
    live.level = level;
    live.health = health;
    live.max_health = max_health;
    live.update(ctx);
}

fn eligible_live_pet(pet_id: u64, kind: super::PetKind, dead: bool) -> bool {
    !dead && kind == (super::PetKind::Hunter { pet_id })
}

pub(crate) fn award_hunter_pet_kill_progression(
    ctx: &ReducerContext,
    owner_guid: u64,
    kill_xp: crate::xp::PetKillXp<'_>,
) {
    let Some(mut pet) = super::hunter_pet_for_owner(ctx, owner_guid) else {
        return;
    };
    let Some(live) = super::pet_of(ctx, owner_guid) else {
        return;
    };
    if !eligible_live_pet(pet.pet_id, super::live_pet_kind(ctx, live.guid), live.dead) {
        return;
    }
    let Some(owner) = ctx.db.game_world_entity().guid().find(owner_guid) else {
        return;
    };
    let award = match kill_xp {
        crate::xp::PetKillXp::Alone(rules) => crate::xp::pet_kill_xp(owner.level, pet.level, rules),
        crate::xp::PetKillXp::Party {
            xp,
            non_grey_top_level,
        } if pet.level <= non_grey_top_level => xp,
        crate::xp::PetKillXp::Party { .. } => 0,
    };
    if !earns_kill_progress(pet.level, owner.level, award) {
        return;
    }

    let next = advance_pet(
        PetProgress {
            level: pet.level,
            xp: pet.pet_xp,
        },
        owner.level,
        award,
    );
    let loyalty = loyalty_after_delta(
        pet.loyalty_level,
        pet.loyalty_progress,
        scaled_gain(
            kill_loyalty_bonus(next.level, pet.loyalty_level) as i32,
            loyalty_rate(ctx),
        ),
    )
    .expect("a nonnegative kill bonus cannot break loyalty");
    let level_changed = next.level != pet.level;
    pet.level = next.level;
    pet.pet_xp = next.xp;
    pet.loyalty_level = loyalty.0;
    pet.loyalty_progress = loyalty.1;
    if level_changed {
        refresh_live_level(ctx, &pet, next.level);
        crate::spell::recompute_display(ctx, live.guid);
    }
    ctx.db.game_hunter_pet().pet_id().update(pet.clone());
    super::publish_hunter_pet_protocol(ctx, &pet, live.guid);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pet_curve_is_one_quarter_of_the_player_curve() {
        assert_eq!(pet_xp_to_next_level(1), 100);
        assert_eq!(pet_xp_to_next_level(10), 1_900);
        assert_eq!(pet_xp_to_next_level(60), 0);
    }

    #[test]
    fn exact_threshold_and_multi_level_awards_advance_deterministically() {
        assert_eq!(
            advance_pet(PetProgress { level: 1, xp: 0 }, 10, 100),
            PetProgress { level: 2, xp: 0 }
        );
        assert_eq!(
            advance_pet(PetProgress { level: 1, xp: 90 }, 10, 360),
            PetProgress { level: 3, xp: 125 }
        );
    }

    #[test]
    fn owner_cap_clears_xp_and_overflow_cannot_wrap() {
        assert_eq!(
            advance_pet(PetProgress { level: 2, xp: 224 }, 3, u32::MAX),
            PetProgress { level: 3, xp: 0 }
        );
        assert_eq!(
            advance_pet(
                PetProgress {
                    level: 3,
                    xp: u32::MAX
                },
                3,
                1
            ),
            PetProgress { level: 3, xp: 0 }
        );
        assert_eq!(
            advance_pet(PetProgress { level: 4, xp: 100 }, 3, 1),
            PetProgress { level: 3, xp: 0 }
        );
    }

    #[test]
    fn care_states_cross_and_drop_loyalty_thresholds() {
        assert_eq!(care_loyalty_delta(PetHappinessState::Happy), 20);
        assert_eq!(care_loyalty_delta(PetHappinessState::Content), 10);
        assert_eq!(care_loyalty_delta(PetHappinessState::Unhappy), -20);
        assert_eq!(loyalty_after_delta(1, 5_500, 10), Some((2, 4_500)));
        assert_eq!(loyalty_after_delta(2, 10, -20), Some((1, 2_000)));
    }

    #[test]
    fn loyalty_exact_threshold_waits_and_excess_best_friend_gains_are_discarded() {
        assert_eq!(loyalty_after_delta(1, 5_490, 10), Some((1, 5_500)));

        assert_eq!(loyalty_after_delta(6, 39_490, 10), Some((6, 39_500)));
        assert_eq!(loyalty_after_delta(6, 39_490, 20), Some((6, 39_490)));
    }

    #[test]
    fn rebellious_pet_leaves_only_below_zero_and_rates_scale_only_gains() {
        assert_eq!(loyalty_after_delta(1, 19, -20), None);
        assert_eq!(loyalty_after_delta(1, 20, -20), Some((1, 0)));
        assert_eq!(loyalty_after_delta(2, 0, -20), Some((1, 2_000)));
        assert_eq!(scaled_gain(-20, 0.5), -20);
        assert_eq!(scaled_gain(9, 1.5), 13);
        assert_eq!(scaled_gain(20, 0.0), 0);
    }

    #[test]
    fn saved_loyalty_is_checked_after_applying_the_delta() {
        assert_eq!(loyalty_after_delta(1, 5_510, -20), Some((1, 5_490)));
        assert_eq!(loyalty_after_delta(1, 5_521, -20), Some((2, 4_500)));
        assert_eq!(loyalty_after_delta(6, 39_521, -20), Some((6, 39_521)));
        assert_eq!(loyalty_after_delta(6, 39_520, -20), Some((6, 39_500)));
    }

    #[test]
    fn kill_loyalty_requires_xp_room_and_uses_the_resulting_pet_level() {
        assert!(earns_kill_progress(59, 60, 1));
        assert!(!earns_kill_progress(59, 59, 1));
        assert!(!earns_kill_progress(60, 61, 1));
        assert!(!earns_kill_progress(10, 11, 0));

        let pet = PetProgress { level: 10, xp: 0 };
        let next = advance_pet(pet, 11, pet_xp_to_next_level(10));
        assert_eq!(kill_loyalty_bonus(pet.level, 1), 14);
        assert_eq!(kill_loyalty_bonus(next.level, 1), 13);
        assert_eq!(kill_loyalty_bonus(next.level, 6), 8);
    }

    #[test]
    fn level_refresh_preserves_health_proportion_and_grows_maximum() {
        assert_eq!(
            refreshed_pet_health(50, 100, scaled_max_health(10, 100, 12)),
            (60, 120)
        );
        assert_eq!(
            refreshed_pet_health(50, 100, scaled_max_health(0, 100, 12)),
            (50, 100)
        );
    }
}
