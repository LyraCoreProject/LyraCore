use lyracore_shared::instance::BATTLEGROUND_MAPS;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration, Timestamp};

use crate::spell::{CastGateRefusal, CastRefusalKind, CastRefusalReason};
use crate::{
    game_creature_family, game_hunter_pet, game_item_template, game_live_pet_kind, game_spell,
    game_spell_effect, game_world_entity, HunterPet, WorldEntity,
};

pub const HAPPINESS_BAND: u32 = 333_000;
pub use lyracore_shared::constants::MAX_HUNTER_PET_HAPPINESS as MAX_HAPPINESS;
// Poll at the common divisor so both periods land on a scheduler boundary.
pub const CARE_INTERVAL_MICROS: i64 = 1_500_000;
const HAPPINESS_INTERVAL: i64 = 7_500_000;
const LOYALTY_INTERVAL: i64 = 12_000_000;

#[table(accessor = game_pet_care_schedule, scheduled(tick_pet_care))]
pub struct PetCareSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HappinessState {
    Unhappy,
    Content,
    Happy,
}

pub(crate) fn happiness_state(value: u32) -> HappinessState {
    if value < HAPPINESS_BAND {
        HappinessState::Unhappy
    } else if value < HAPPINESS_BAND * 2 {
        HappinessState::Content
    } else {
        HappinessState::Happy
    }
}

fn happiness_damage_pct(value: u32) -> u32 {
    match happiness_state(value) {
        HappinessState::Unhappy => 75,
        HappinessState::Content => 100,
        HappinessState::Happy => 125,
    }
}

fn scale_damage(range: (u32, u32), happiness: u32) -> (u32, u32) {
    let pct = happiness_damage_pct(happiness);
    (range.0 * pct / 100, range.1 * pct / 100)
}

pub(crate) fn scale_hunter_pet_swing(
    ctx: &ReducerContext,
    attacker_guid: u64,
    range: (u32, u32),
) -> (u32, u32) {
    hunter_pet_happiness(ctx, attacker_guid)
        .map_or(range, |happiness| scale_damage(range, happiness))
}

/// The share of its swing a unit deals for its happiness: all of it for any unit but a Hunter pet.
pub(crate) fn swing_happiness_scale(ctx: &ReducerContext, attacker_guid: u64) -> f32 {
    hunter_pet_happiness(ctx, attacker_guid).map_or(1.0, |happiness| {
        happiness_damage_pct(happiness) as f32 / 100.0
    })
}

fn hunter_pet_happiness(ctx: &ReducerContext, attacker_guid: u64) -> Option<u32> {
    let kind = ctx
        .db
        .game_live_pet_kind()
        .pet_guid()
        .find(attacker_guid)
        .filter(|row| row.hunter_pet_id != 0)?;
    ctx.db
        .game_hunter_pet()
        .pet_id()
        .find(kind.hunter_pet_id)
        .map(|pet| pet.happiness)
}

// Pet::RegenerateAll restarts the timer even when the update arrived several ticks late.
fn take_care_tick(last: &mut Timestamp, now: Timestamp, interval: i64) -> bool {
    let elapsed = now
        .to_micros_since_unix_epoch()
        .saturating_sub(last.to_micros_since_unix_epoch());
    if elapsed < interval {
        return false;
    }
    *last = now;
    true
}

fn happiness_after_interval(happiness: u32, loyalty_level: u8, in_combat: bool) -> u32 {
    let normal = (140u32 >> loyalty_level.min(7)) * 125;
    let loss = if in_combat {
        normal.saturating_mul(3) / 2
    } else {
        normal
    };
    happiness.saturating_sub(loss)
}

fn update_care(ctx: &ReducerContext, mut pet: HunterPet, guid: u64, now: Timestamp) {
    let happiness = take_care_tick(&mut pet.care_updated_at, now, HAPPINESS_INTERVAL);
    let loyalty = take_care_tick(&mut pet.loyalty_updated_at, now, LOYALTY_INTERVAL);
    if !happiness && !loyalty {
        return;
    }
    let Some(live) =
        super::pet_of(ctx, pet.owner_guid).filter(|unit| unit.guid == guid && !unit.dead)
    else {
        return;
    };
    // Pet::RegenerateAll applies happiness loss first when both timers expire.
    if happiness {
        let in_combat = live.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0;
        pet.happiness = happiness_after_interval(pet.happiness, pet.loyalty_level, in_combat);
    }
    if loyalty {
        let Some((level, progress)) = super::pet_progression::care_loyalty(ctx, &pet) else {
            crate::native::pet::broken(ctx, pet.owner_guid);
            super::hunter_pet::delete_live_hunter_pet(ctx, pet.owner_guid);
            return;
        };
        super::pet_training::progress(ctx, &live, &pet, (pet.level, level));
        pet.loyalty_level = level;
        pet.loyalty_progress = progress;
    }
    let pet = ctx.db.game_hunter_pet().pet_id().update(pet);
    super::publish_hunter_pet_protocol(ctx, &pet, guid);
}

#[reducer]
pub fn tick_pet_care(ctx: &ReducerContext, schedule: PetCareSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let now = crate::time::now(ctx);
    super::pet::expire_corpses(ctx);
    let pets = ctx.db.game_hunter_pet();
    for live in ctx.db.game_live_pet_kind().iter() {
        // A summon has no Hunter Pet record.
        if live.hunter_pet_id == 0 {
            continue;
        }
        if let Some(pet) = pets.pet_id().find(live.hunter_pet_id) {
            update_care(ctx, pet, live.pet_guid, now);
        }
    }
    // Interval callbacks keep their original phase. Restart from this firing so a late
    // callback cannot leave the next one just short of a full care interval.
    let schedules = ctx.db.game_pet_care_schedule();
    schedules.scheduled_id().delete(schedule.scheduled_id);
    schedules.insert(PetCareSchedule {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_interval(
            ctx,
            TimeDuration::from_micros(CARE_INTERVAL_MICROS),
        ),
    });
}

fn food_mask(food_type: u8) -> u32 {
    food_type
        .checked_sub(1)
        .filter(|bit| *bit < 32)
        .map_or(0, |bit| 1u32 << bit)
}

fn food_benefit(pet_level: u32, item_level: u8) -> i32 {
    let gap = pet_level.saturating_sub(u32::from(item_level));
    match gap {
        0..=5 => 35_000,
        6..=10 => 17_000,
        11..=14 => 8_000,
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FeedEligibility {
    actor_is_player: bool,
    caster_in_combat: bool,
    item_owned: bool,
    item_offered: bool,
    pet_exists: bool,
    pet_owned: bool,
    pet_is_hunter: bool,
    pet_alive: bool,
    pet_in_combat: bool,
    diet_accepts: bool,
    benefit: i32,
}

impl FeedEligibility {
    fn validate(self) -> Result<i32, CastGateRefusal> {
        use CastRefusalReason as R;
        let refuse = CastGateRefusal::other;
        if self.caster_in_combat {
            return Err(refuse(
                R::AffectingCombat,
                "the player cannot feed a pet in combat",
            ));
        }
        if !self.actor_is_player || !self.item_owned {
            return Err(refuse(
                R::BadTargets,
                "food is not owned by the acting player",
            ));
        }
        if self.item_offered {
            return Err(refuse(
                R::Unreported,
                "food offered in a trade cannot be fed",
            ));
        }
        // Spell::CheckCast tests the food before the pet's combat state.
        if !self.pet_exists || !self.pet_owned {
            return Err(refuse(R::NoPet, "the player has no live pet"));
        }
        if !self.pet_is_hunter || !self.diet_accepts {
            return Err(refuse(R::WrongPetFood, "the pet will not eat that food"));
        }
        if self.benefit <= 0 {
            return Err(refuse(
                R::FoodLowLevel,
                "the food is too low level for the pet",
            ));
        }
        if self.pet_in_combat {
            return Err(refuse(R::AffectingCombat, "a pet in combat cannot be fed"));
        }
        if !self.pet_alive {
            return Err(refuse(R::Unreported, "a dead pet cannot be fed"));
        }
        Ok(self.benefit)
    }
}

// Spell::EffectFeedPet uses IsTargetInRange without the ordinary cast's leeway.
fn check_feed_reach(
    distance: f32,
    combined_reach: f32,
    range_yd: u32,
    has_los: impl FnOnce() -> bool,
) -> Result<(), CastGateRefusal> {
    if (distance - combined_reach).max(0.0) >= range_yd as f32 {
        return Err(CastGateRefusal::new(
            CastRefusalKind::OutOfRange,
            CastRefusalReason::OutOfRange,
            "the pet is out of range",
        ));
    }
    if !has_los() {
        return Err(CastGateRefusal::new(
            CastRefusalKind::NoLineOfSight,
            CastRefusalReason::NoLineOfSight,
            "the pet is not in line of sight",
        ));
    }
    Ok(())
}

pub(crate) fn apply_item_target_spell(
    ctx: &ReducerContext,
    actor_guid: u64,
    spell_id: u32,
    slot: u8,
) -> Result<(), CastGateRefusal> {
    let Some(feed) = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&spell_id)
        .find(|effect| effect.kind == crate::spell::E_FEED_PET)
    else {
        return Err(CastGateRefusal::other(
            CastRefusalReason::Unreported,
            "spell does not support an item target",
        ));
    };
    feed_item(ctx, actor_guid, spell_id, slot, feed.trigger_spell)
}

fn feed_item(
    ctx: &ReducerContext,
    actor_guid: u64,
    spell_id: u32,
    slot: u8,
    trigger_spell: u32,
) -> Result<(), CastGateRefusal> {
    let spell = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .ok_or_else(|| {
            CastGateRefusal::other(CastRefusalReason::Unreported, "missing Feed Pet spell")
        })?;
    let actor = ctx.db.game_world_entity().guid().find(actor_guid);
    let item = crate::items::item_in_slot(ctx, actor_guid, slot);
    let template = item
        .as_ref()
        .and_then(|item| ctx.db.game_item_template().entry().find(item.entry));
    let live = super::pet_of(ctx, actor_guid);
    let kind = live
        .as_ref()
        .and_then(|live| ctx.db.game_live_pet_kind().pet_guid().find(live.guid));
    let durable = kind.as_ref().and_then(|kind| {
        (kind.hunter_pet_id != 0)
            .then(|| ctx.db.game_hunter_pet().pet_id().find(kind.hunter_pet_id))
            .flatten()
    });
    let family = durable.as_ref().and_then(|pet| {
        ctx.db
            .game_creature_family()
            .family_id()
            .find(pet.creature_family)
    });
    let benefit = durable
        .as_ref()
        .zip(template.as_ref())
        .map_or(0, |(pet, item)| food_benefit(pet.level, item.item_level));
    let eligibility = FeedEligibility {
        caster_in_combat: spell.non_combat()
            && actor.as_ref().is_some_and(|player| {
                player.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
            }),
        actor_is_player: actor.as_ref().is_some_and(WorldEntity::is_player),
        item_owned: item.as_ref().is_some_and(|item| {
            item.owner_guid == actor_guid && crate::items::is_carried_slot(item.slot)
        }),
        item_offered: item
            .as_ref()
            .is_some_and(|item| crate::trade::item_is_offered(ctx, actor_guid, item.guid)),
        pet_exists: live.is_some(),
        pet_owned: live
            .as_ref()
            .is_some_and(|pet| pet.owner_guid == actor_guid),
        pet_is_hunter: durable
            .as_ref()
            .is_some_and(|pet| pet.owner_guid == actor_guid),
        pet_alive: live.as_ref().is_some_and(|pet| !pet.dead),
        pet_in_combat: live.as_ref().is_some_and(|pet| {
            pet.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0
        }),
        diet_accepts: family
            .as_ref()
            .zip(template.as_ref())
            .is_some_and(|(family, item)| {
                family.pet_food_mask as u32 & food_mask(item.food_type) != 0
            }),
        benefit,
    };
    let benefit = eligibility.validate()?;
    let actor = actor.expect("validated player exists");
    let live = live.expect("validated live pet exists");
    let owner_pos = crate::world::position(ctx, &actor);
    let pet_pos = crate::world::position(ctx, &live);
    let reach = crate::combat::reach::combat_reach;
    check_feed_reach(
        owner_pos.dist_sq(&pet_pos).sqrt(),
        reach(ctx, &actor) + reach(ctx, &live),
        spell.range_yd,
        || {
            (actor.map_id, actor.instance_id) == (live.map_id, live.instance_id)
                && crate::nav::unit_los(ctx, &live, pet_pos.point(), actor.guid, owner_pos.point())
        },
    )?;

    // Spell::EffectFeedPet supplies custom base points for effect zero. The triggered
    // spell selects the pet and owns the duration, tick interval and interruption rules.
    let mut feeding = crate::spell::LoadedSpell::load(ctx, trigger_spell)?;
    let first = feeding
        .effects
        .iter_mut()
        .find(|effect| effect.effect_index == 0)
        .ok_or_else(|| {
            CastGateRefusal::other(CastRefusalReason::Unreported, "missing feeding effect")
        })?;
    first.base_points = benefit;

    let mut item = item.expect("validated item exists");
    let food_entry = item.entry;
    if item.stack_count > 1 {
        item.stack_count -= 1;
        item.update(ctx);
    } else {
        crate::ItemInstance::delete(ctx, item.guid);
    }
    feeding.cast_triggered(ctx, actor_guid, actor.level as u8, actor_guid)?;
    crate::native::spell::feed_pet_log(ctx, actor_guid, spell_id, food_entry);
    Ok(())
}

/// Takes up to `amount` happiness from a living Hunter pet, as vmangos `EffectPowerDrain` does.
pub(crate) fn drain_pet_happiness(ctx: &ReducerContext, pet_guid: u64, amount: i32) -> Option<u32> {
    change_happiness(ctx, pet_guid, -amount.max(0))
}

/// Happiness lives on the durable Hunter pet, separately from the live unit's focus.
pub(crate) fn modify_happiness(ctx: &ReducerContext, pet_guid: u64, delta: i32) -> bool {
    change_happiness(ctx, pet_guid, delta).is_some()
}

fn change_happiness(ctx: &ReducerContext, pet_guid: u64, delta: i32) -> Option<u32> {
    let super::PetKind::Hunter { pet_id } = super::live_pet_kind(ctx, pet_guid) else {
        return None;
    };
    let living = ctx
        .db
        .game_world_entity()
        .guid()
        .find(pet_guid)
        .is_some_and(|live| !live.dead);
    let mut pet = ctx
        .db
        .game_hunter_pet()
        .pet_id()
        .find(pet_id)
        .filter(|_| living)?;
    let happiness = pet
        .happiness
        .saturating_add_signed(delta)
        .min(MAX_HAPPINESS);
    let changed = pet.happiness.abs_diff(happiness);
    if changed != 0 {
        pet.happiness = happiness;
        let pet = ctx.db.game_hunter_pet().pet_id().update(pet);
        super::publish_hunter_pet_protocol(ctx, &pet, pet_guid);
    }
    Some(changed)
}

pub(crate) fn on_pet_death(ctx: &ReducerContext, pet_guid: u64) -> bool {
    use lyracore_shared::constants::unit_flags;
    let Some(kind) = ctx.db.game_live_pet_kind().pet_guid().find(pet_guid) else {
        return false;
    };
    let Some(mut live) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(pet_guid)
        .filter(super::pet_power::is_character_pet)
    else {
        return false;
    };
    super::leg::stop(ctx, &mut live);
    live.dead = true;
    live.health = 0;
    live.dynamic_flags = 0;
    live.unit_flags = (live.unit_flags & !unit_flags::SKINNABLE) | unit_flags::STUNNED;
    let live = live.update(ctx);
    crate::spell::do_cancel_cast(ctx, pet_guid, 0);
    super::pet_spell::stop_autocast(ctx, pet_guid);
    super::pet::remember_corpse(ctx, &live, kind.hunter_pet_id);
    if kind.hunter_pet_id == 0 {
        super::current_summon::forget(ctx, live.owner_guid);
        return true;
    }
    if let Some(mut pet) = ctx.db.game_hunter_pet().pet_id().find(kind.hunter_pet_id) {
        super::hunter_pet_aura::save(ctx, pet.pet_id, &live, true);
        let in_battleground = BATTLEGROUND_MAPS.contains(&live.map_id);
        if !in_battleground {
            pet.happiness = pet.happiness.saturating_sub(HAPPINESS_BAND);
        }
        pet.presence = super::hunter_pet::PetPresence::Dead.code();
        ctx.db.game_hunter_pet().pet_id().update(pet.clone());
        super::publish_hunter_pet_protocol(ctx, &pet, pet_guid);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eligible() -> FeedEligibility {
        FeedEligibility {
            actor_is_player: true,
            caster_in_combat: false,
            item_owned: true,
            item_offered: false,
            pet_exists: true,
            pet_owned: true,
            pet_is_hunter: true,
            pet_alive: true,
            pet_in_combat: false,
            diet_accepts: true,
            benefit: 35_000,
        }
    }

    #[test]
    fn every_feed_gate_refuses_before_consumption() {
        use CastRefusalReason as R;
        let mut feed = eligible();
        assert_eq!(feed.validate(), Ok(35_000));
        let check = |change: fn(&mut FeedEligibility), reason| {
            let mut invalid = eligible();
            change(&mut invalid);
            assert_eq!(invalid.validate().unwrap_err().reason, reason);
        };
        check(|v| v.actor_is_player = false, R::BadTargets);
        check(|v| v.item_owned = false, R::BadTargets);
        check(|v| v.item_offered = true, R::Unreported);
        check(|v| v.pet_owned = false, R::NoPet);
        check(|v| v.pet_is_hunter = false, R::WrongPetFood);
        check(|v| v.pet_alive = false, R::Unreported);

        feed.pet_in_combat = true;
        assert_eq!(feed.validate().unwrap_err().reason, R::AffectingCombat);
        feed.benefit = 0;
        assert_eq!(feed.validate().unwrap_err().reason, R::FoodLowLevel);
        feed.diet_accepts = false;
        assert_eq!(feed.validate().unwrap_err().reason, R::WrongPetFood);
        feed.pet_exists = false;
        assert_eq!(feed.validate().unwrap_err().reason, R::NoPet);
        feed.caster_in_combat = true;
        assert_eq!(feed.validate().unwrap_err().reason, R::AffectingCombat);
    }

    #[test]
    fn feed_pet_checks_strict_combat_distance_before_sight() {
        assert_eq!(check_feed_reach(12.99, 3.0, 10, || true), Ok(()));
        assert_eq!(
            check_feed_reach(13.0, 3.0, 10, || panic!("out of range"))
                .unwrap_err()
                .reason,
            CastRefusalReason::OutOfRange
        );
        assert_eq!(
            check_feed_reach(12.99, 3.0, 10, || false)
                .unwrap_err()
                .reason,
            CastRefusalReason::NoLineOfSight
        );
    }

    #[test]
    fn food_benefits_match_all_level_bands() {
        assert_eq!(food_benefit(60, 55), 35_000);
        assert_eq!(food_benefit(60, 50), 17_000);
        assert_eq!(food_benefit(60, 46), 8_000);
        assert_eq!(food_benefit(60, 45), 0);
    }

    #[test]
    fn happiness_boundaries_drive_exact_white_damage_ratios() {
        assert_eq!(scale_damage((400, 400), HAPPINESS_BAND - 1), (300, 300));
        assert_eq!(scale_damage((400, 400), HAPPINESS_BAND), (400, 400));
        assert_eq!(scale_damage((400, 400), HAPPINESS_BAND * 2), (500, 500));
    }

    #[test]
    fn late_care_takes_one_tick_and_restarts_the_full_interval() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let mut last = at(1_000_000);
        assert!(!take_care_tick(&mut last, at(0), HAPPINESS_INTERVAL));
        assert!(!take_care_tick(
            &mut last,
            at(8_499_999),
            HAPPINESS_INTERVAL
        ));
        assert!(take_care_tick(&mut last, at(8_500_000), HAPPINESS_INTERVAL));
        assert!(take_care_tick(
            &mut last,
            at(69_000_000),
            HAPPINESS_INTERVAL
        ));
        assert!(!take_care_tick(
            &mut last,
            at(69_000_000),
            HAPPINESS_INTERVAL
        ));
        assert!(!take_care_tick(
            &mut last,
            at(76_499_999),
            HAPPINESS_INTERVAL
        ));
        assert!(take_care_tick(
            &mut last,
            at(76_500_000),
            HAPPINESS_INTERVAL
        ));
    }

    #[test]
    fn loyalty_and_happiness_restart_independently() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let mut happiness = at(0);
        let mut loyalty = at(0);
        for (time, expected) in [
            (7_500_000, (true, false)),
            (11_999_999, (false, false)),
            (12_000_000, (false, true)),
            (15_000_000, (true, false)),
            (60_000_000, (true, true)),
            (67_500_000, (true, false)),
            (72_000_000, (false, true)),
        ] {
            assert_eq!(
                (
                    take_care_tick(&mut happiness, at(time), HAPPINESS_INTERVAL),
                    take_care_tick(&mut loyalty, at(time), LOYALTY_INTERVAL)
                ),
                expected
            );
        }
    }

    #[test]
    fn happiness_loss_depends_on_loyalty_and_increases_by_half_in_combat() {
        assert_eq!(happiness_after_interval(1_000_000, 0, false), 982_500);
        assert_eq!(happiness_after_interval(1_000_000, 1, false), 991_250);
        assert_eq!(happiness_after_interval(1_000_000, 1, true), 986_875);
        assert_eq!(happiness_after_interval(1_000_000, 6, false), 999_750);
        assert_eq!(happiness_after_interval(8_000, 1, false), 0);
    }

    #[test]
    fn food_type_maps_to_the_family_mask() {
        assert_eq!(food_mask(0), 0);
        assert_eq!(food_mask(1), 1);
        assert_eq!(food_mask(4), 8);
    }
}
