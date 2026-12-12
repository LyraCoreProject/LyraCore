use lyracore_shared::instance::BATTLEGROUND_MAPS;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration, Timestamp};

use crate::{
    game_creature_family, game_hunter_pet, game_item_template, game_live_pet_kind,
    game_spell_effect, game_world_entity, HunterPet, WorldEntity,
};

pub const HAPPINESS_BAND: u32 = 333_000;
pub const MAX_HAPPINESS: u32 = 1_000_000;
pub const CARE_INTERVAL_MICROS: i64 = 7_500_000;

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
fn take_care_tick(last: &mut Timestamp, now: Timestamp) -> bool {
    let elapsed = now
        .to_micros_since_unix_epoch()
        .saturating_sub(last.to_micros_since_unix_epoch());
    if elapsed < CARE_INTERVAL_MICROS {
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

fn update_care(ctx: &ReducerContext, mut pet: HunterPet) {
    if !take_care_tick(&mut pet.care_updated_at, crate::time::now(ctx)) {
        return;
    }
    let Some(live) = super::pet_of(ctx, pet.owner_guid).filter(|live| {
        ctx.db
            .game_live_pet_kind()
            .pet_guid()
            .find(live.guid)
            .is_some_and(|kind| kind.hunter_pet_id == pet.pet_id)
    }) else {
        return;
    };
    let in_combat = live.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0;
    pet.happiness = happiness_after_interval(pet.happiness, pet.loyalty_level, in_combat);
    ctx.db.game_hunter_pet().pet_id().update(pet.clone());

    let state = match happiness_state(pet.happiness) {
        HappinessState::Happy => super::PetHappinessState::Happy,
        HappinessState::Content => super::PetHappinessState::Content,
        HappinessState::Unhappy => super::PetHappinessState::Unhappy,
    };
    if super::update_pet_loyalty_from_care(ctx, pet.pet_id, state) {
        pet = ctx
            .db
            .game_hunter_pet()
            .pet_id()
            .find(pet.pet_id)
            .expect("care pet remains present during its transaction");
    }
    super::publish_hunter_pet_protocol(ctx, &pet, live.guid);
}

#[reducer]
pub fn tick_pet_care(ctx: &ReducerContext, schedule: PetCareSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    for pet in ctx.db.game_hunter_pet().iter().collect::<Vec<_>>() {
        update_care(ctx, pet);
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

fn food_benefit(pet_level: u32, item_level: u8) -> u32 {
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
    item_owned: bool,
    item_offered: bool,
    pet_exists: bool,
    pet_owned: bool,
    pet_is_hunter: bool,
    pet_alive: bool,
    pet_in_combat: bool,
    diet_accepts: bool,
    benefit: u32,
}

impl FeedEligibility {
    fn validate(self) -> Result<u32, &'static str> {
        if !self.actor_is_player || !self.item_owned {
            return Err("food is not owned by the acting player");
        }
        if self.item_offered {
            return Err("food offered in a trade cannot be fed");
        }
        if !self.pet_exists {
            return Err("the player has no live pet");
        }
        if !self.pet_owned || !self.pet_is_hunter {
            return Err("only the owner's Hunter pet can be fed");
        }
        if !self.pet_alive {
            return Err("a dead pet cannot be fed");
        }
        if self.pet_in_combat {
            return Err("a pet in combat cannot be fed");
        }
        if !self.diet_accepts {
            return Err("the pet will not eat that food");
        }
        if self.benefit == 0 {
            return Err("the food is too low level for the pet");
        }
        Ok(self.benefit)
    }
}

pub(crate) fn apply_item_target_spell(
    ctx: &ReducerContext,
    actor_guid: u64,
    spell_id: u32,
    slot: u8,
) -> Result<(), crate::Refusal> {
    if !ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&spell_id)
        .any(|effect| effect.kind == crate::spell::E_FEED_PET)
    {
        return Err("spell does not support an item target".into());
    }
    Ok(feed_item(ctx, actor_guid, slot)?)
}

fn feed_item(ctx: &ReducerContext, actor_guid: u64, slot: u8) -> Result<(), String> {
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
    let benefit = eligibility.validate().map_err(str::to_string)?;

    let mut item = item.expect("validated item exists");
    if item.stack_count > 1 {
        item.stack_count -= 1;
        item.update(ctx);
    } else {
        crate::ItemInstance::delete(ctx, item.guid);
    }
    let mut pet = durable.expect("validated durable pet exists");
    pet.happiness = pet.happiness.saturating_add(benefit).min(MAX_HAPPINESS);
    ctx.db.game_hunter_pet().pet_id().update(pet.clone());
    super::publish_hunter_pet_protocol(ctx, &pet, live.expect("validated live pet exists").guid);
    Ok(())
}

/// Takes up to `amount` happiness from a living Hunter pet, as vmangos `EffectPowerDrain` does.
pub(crate) fn drain_pet_happiness(ctx: &ReducerContext, pet_guid: u64, amount: i32) {
    let super::PetKind::Hunter { pet_id } = super::live_pet_kind(ctx, pet_guid) else {
        return;
    };
    let living = ctx
        .db
        .game_world_entity()
        .guid()
        .find(pet_guid)
        .is_some_and(|live| !live.dead);
    let Some(mut pet) = ctx
        .db
        .game_hunter_pet()
        .pet_id()
        .find(pet_id)
        .filter(|_| living)
    else {
        return;
    };
    let drained = u32::try_from(amount).unwrap_or(0).min(pet.happiness);
    if drained == 0 {
        return;
    }
    pet.happiness -= drained;
    ctx.db.game_hunter_pet().pet_id().update(pet.clone());
    super::publish_hunter_pet_protocol(ctx, &pet, pet_guid);
}

pub(crate) fn on_pet_death(ctx: &ReducerContext, pet_guid: u64) {
    let Some(kind) = ctx
        .db
        .game_live_pet_kind()
        .pet_guid()
        .find(pet_guid)
        .filter(|kind| kind.hunter_pet_id != 0)
    else {
        return;
    };
    if let Some(mut pet) = ctx.db.game_hunter_pet().pet_id().find(kind.hunter_pet_id) {
        let in_battleground = ctx
            .db
            .game_world_entity()
            .guid()
            .find(pet_guid)
            .is_some_and(|live| BATTLEGROUND_MAPS.contains(&live.map_id));
        if !in_battleground {
            pet.happiness = pet.happiness.saturating_sub(HAPPINESS_BAND);
        }
        pet.presence = super::hunter_pet::PetPresence::Dead.code();
        ctx.db.game_hunter_pet().pet_id().update(pet.clone());
        super::publish_hunter_pet_protocol(ctx, &pet, pet_guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eligible() -> FeedEligibility {
        FeedEligibility {
            actor_is_player: true,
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

    type BreakGate = Box<dyn Fn(&mut FeedEligibility)>;

    #[test]
    fn every_feed_gate_refuses_before_consumption() {
        let cases: Vec<BreakGate> = vec![
            Box::new(|v| v.actor_is_player = false),
            Box::new(|v| v.item_owned = false),
            Box::new(|v| v.item_offered = true),
            Box::new(|v| v.pet_exists = false),
            Box::new(|v| v.pet_owned = false),
            Box::new(|v| v.pet_is_hunter = false),
            Box::new(|v| v.pet_alive = false),
            Box::new(|v| v.pet_in_combat = true),
            Box::new(|v| v.diet_accepts = false),
            Box::new(|v| v.benefit = 0),
        ];
        for change in cases {
            let mut value = eligible();
            change(&mut value);
            assert!(value.validate().is_err(), "invalid feed passed: {value:?}");
        }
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
        assert!(!take_care_tick(&mut last, at(0)));
        assert!(!take_care_tick(&mut last, at(8_499_999)));
        assert!(take_care_tick(&mut last, at(8_500_000)));
        assert!(take_care_tick(&mut last, at(69_000_000)));
        assert!(!take_care_tick(&mut last, at(69_000_000)));
        assert!(!take_care_tick(&mut last, at(76_499_999)));
        assert!(take_care_tick(&mut last, at(76_500_000)));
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
