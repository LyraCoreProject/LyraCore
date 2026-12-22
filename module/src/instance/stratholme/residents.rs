//! vMaNGOS stratholme.cpp: Egan's Blaster and the Ash'ari ziggurats.
use super::*;
use crate::creatures::eventai::{self, MovementOperation, MovementSwitch};
use crate::encounter::dungeons;
use crate::WorldEntity;
use lyracore_protocol::messages::vanilla::{Emote, TextEmote};
use spacetimedb::{rand::Rng, TimeDuration};

const RESTLESS: u32 = 11122;
const FREED: u32 = 11136;
const CRYSTAL: u32 = 10415;
const ACOLYTE: u32 = 10399;
const QUEST: u32 = 5282;

#[table(
    accessor = game_stratholme_resident,
    name = "volatile_game_stratholme_resident",
    scheduled(advance_stratholme_resident),
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct StratholmeResident {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub entry: u32,
    pub tagger_guid: u64,
    pub acolytes: Vec<u64>,
}
crate::outside_table_catalog!(game_stratholme_resident);

// hasEvadedOnce belongs to the AI lifetime and survives Reset on evade.
#[table(accessor = game_stratholme_dancer, name = "volatile_game_stratholme_dancer",
    index(accessor = by_instance, btree(columns = [instance_id])))]
pub struct StratholmeDancer {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
}
crate::outside_table_catalog!(game_stratholme_dancer);

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_stratholme_dancer().creature_guid().delete(guid);
    ctx.db
        .game_stratholme_resident()
        .creature_guid()
        .delete(guid);
}

pub(super) fn clear_instance(ctx: &ReducerContext, instance: u64) {
    ctx.db
        .game_stratholme_dancer()
        .by_instance()
        .delete(instance);
    ctx.db
        .game_stratholme_resident()
        .by_instance()
        .delete(instance);
}

fn next_check(entry: u32, now: Timestamp) -> Timestamp {
    let delay = if entry == CRYSTAL { 2 } else { 5 };
    now.checked_add(TimeDuration::from_micros(delay * 1_000_000))
        .unwrap_or(now)
}

fn schedule(ctx: &ReducerContext, unit: &WorldEntity, tagger_guid: u64, acolytes: Vec<u64>) {
    let due = next_check(unit.entry, time::now(ctx));
    ctx.db
        .game_stratholme_resident()
        .insert(StratholmeResident {
            scheduled_id: 0,
            scheduled_at: time::schedule_time(ctx, due),
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            entry: unit.entry,
            tagger_guid,
            acolytes,
        });
}

pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity, spawned: bool) {
    if unit.instance_id == 0 {
        return;
    }
    let timers = ctx.db.game_stratholme_resident();
    match unit.entry {
        CRYSTAL if spawned => {
            timers.creature_guid().delete(unit.guid);
            schedule(ctx, unit, 0, Vec::new());
        }
        FREED => {
            if let Some(speaker) = ctx.db.game_world_entity().guid().find(unit.guid) {
                dialogue::say(ctx, speaker, ctx.rng().gen_range(6451..=6455));
            }
        }
        RESTLESS | 10384 | 10385 => {
            if spawned && unit.entry != RESTLESS {
                ctx.db
                    .game_stratholme_dancer()
                    .creature_guid()
                    .delete(unit.guid);
            }
            timers.creature_guid().delete(unit.guid);
        }
        _ => {}
    }
}

pub(crate) fn emote(ctx: &ReducerContext, unit: WorldEntity, invoker: u64, id: u32) {
    use crate::combat::reach::{in_melee_reach, MeleeBody};
    let Some(sender) = player(ctx, invoker, unit.instance_id) else {
        return;
    };
    let dancers = ctx.db.game_stratholme_dancer();
    let response = match TextEmote::try_from(id) {
        Ok(TextEmote::Dance)
            if crate::combat::is_engaged(ctx, unit.guid)
                && dancers.creature_guid().find(unit.guid).is_none() =>
        {
            dancers.insert(StratholmeDancer {
                creature_guid: unit.guid,
                instance_id: unit.instance_id,
            });
            crate::combat::swing::evade(ctx, unit.guid);
            return;
        }
        Ok(TextEmote::Dance) => Emote::StateDance,
        Ok(TextEmote::Rude)
            if in_melee_reach(&MeleeBody::of(ctx, &unit), &MeleeBody::of(ctx, &sender)) =>
        {
            cast(ctx, &unit, 6754, invoker);
            return;
        }
        Ok(TextEmote::Rude) => Emote::OneshotRude,
        Ok(TextEmote::Wave) => Emote::OneshotWave,
        Ok(TextEmote::Bow) => Emote::OneshotBow,
        Ok(TextEmote::Kiss) => Emote::OneshotFlex,
        _ => return,
    };
    let _ = crate::creatures::rest::play_emote(ctx, unit, response.as_int(), 0);
}

fn cast(ctx: &ReducerContext, unit: &WorldEntity, id: u32, target: u64) {
    let request = spell::CastRequest::new(unit.guid, id, unit.level as u8, target);
    if let Err(error) =
        spell::begin_cast(ctx, &request, spell::CreatureSpellCasterAdmission::Living)
    {
        log::warn!("Stratholme spell {id}: {error}");
    }
}

fn tag(entry: u32, already_tagged: bool, eligible_player: impl FnOnce() -> bool) -> bool {
    !already_tagged && (matches!(entry, 10384 | 10385) || (entry == RESTLESS && eligible_player()))
}

fn player(ctx: &ReducerContext, guid: u64, instance: u64) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.is_player() && u.map_id == MAP && u.instance_id == instance)
}

pub(crate) fn blaster(ctx: &ReducerContext, target: &WorldEntity, caster: u64) {
    if target.instance_id == 0 || target.dead || target.is_player() {
        return;
    }
    let tagged = ctx
        .db
        .game_stratholme_resident()
        .creature_guid()
        .find(target.guid)
        .is_some();
    if tag(target.entry, tagged, || {
        player(ctx, caster, target.instance_id).is_some()
            && quest::quest_is_incomplete(ctx, caster, QUEST)
    }) {
        schedule(ctx, target, caster, Vec::new());
    }
}

#[reducer]
pub fn advance_stratholme_resident(ctx: &ReducerContext, timer: StratholmeResident) {
    if !time::scheduler_authorized(ctx) || !run_is_live(ctx, timer.instance_id, MAP) {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.creature_guid)
        .filter(|u| {
            !u.dead
                && u.entry == timer.entry
                && u.map_id == MAP
                && u.instance_id == timer.instance_id
        })
    else {
        return;
    };
    // Leave the tag visible to JustDied, including when another actor kills the
    // creature before its timer expires. Only timer expiry awards direct credit.
    let timers = ctx.db.game_stratholme_resident();
    if timers.scheduled_id().find(timer.scheduled_id).is_none() {
        return;
    }
    if unit.entry == CRYSTAL {
        timers.scheduled_id().delete(timer.scheduled_id);
        let mut tracked = timer.acolytes;
        if tracked.is_empty() {
            let at = crate::world::position(ctx, &unit);
            tracked = crate::helpers::area_candidates(ctx, MAP, unit.instance_id, at.x, at.y, 50.0)
                .into_iter()
                .filter(|u| {
                    u.entry == ACOLYTE && at.dist_sq(&crate::world::position(ctx, u)) <= 2500.0
                })
                .map(|u| u.guid)
                .collect();
        } else if crystal_exposed(&tracked, |guid| {
            ctx.db
                .game_world_entity()
                .guid()
                .find(guid)
                .is_some_and(|u| {
                    u.entry == ACOLYTE
                        && !u.dead
                        && u.instance_id == unit.instance_id
                        && u.map_id == MAP
                })
        }) {
            crate::combat::force_creature_death(ctx, unit.guid);
            return;
        }
        schedule(ctx, &unit, 0, tracked);
        return;
    }
    if unit.entry == RESTLESS && player(ctx, timer.tagger_guid, unit.instance_id).is_some() {
        quest::credit_kill(ctx, timer.tagger_guid, RESTLESS, unit.guid);
    }
    crate::combat::force_creature_death(ctx, unit.guid);
}

fn crystal_exposed(tracked: &[u64], alive: impl FnMut(u64) -> bool) -> bool {
    !tracked.is_empty() && !tracked.iter().copied().any(alive)
}

pub(crate) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.instance_id == 0
        || !matches!(death.entry, CRYSTAL | RESTLESS | 10384 | 10385)
        || !run_is_live(ctx, death.instance_id, MAP)
    {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(death.creature_guid)
        .filter(|u| u.map_id == MAP && u.instance_id == death.instance_id)
    else {
        return;
    };
    let timers = ctx.db.game_stratholme_resident();
    if matches!(unit.entry, 10384 | 10385) {
        ctx.db
            .game_stratholme_dancer()
            .creature_guid()
            .delete(unit.guid);
    }
    let tag = timers
        .creature_guid()
        .find(unit.guid)
        .filter(|tag| tag.entry == unit.entry && tag.instance_id == unit.instance_id);
    timers.creature_guid().delete(unit.guid);
    if unit.entry == CRYSTAL {
        crystal_destroyed(ctx, &unit);
    } else if let Some(tag) = tag {
        if unit.entry == RESTLESS {
            release(ctx, &unit, tag.tagger_guid);
        } else {
            let at = crate::world::position(ctx, &unit);
            let count = souls(|upper| ctx.rng().gen_range(1..=upper));
            for _ in 0..count {
                let angle = ctx.rng().gen_range(0.0..std::f32::consts::TAU);
                let distance = ctx.rng().gen_range(0.0f32..20.0);
                let x = at.x + distance * angle.cos();
                let y = at.y + distance * angle.sin();
                let location = SummonLocation {
                    x,
                    y,
                    z: crate::terrain::snap_z(ctx, MAP, unit.instance_id, x, y, at.z),
                    orientation: 0.0,
                    lifetime_ms: 600_000,
                    despawn: SummonDespawn::AtDeath,
                };
                if let Err(error) = place_temporary_summon(ctx, &unit, RESTLESS, location) {
                    log::warn!("Stratholme Restless Soul: {error}");
                }
            }
        }
    }
}

fn souls(mut roll: impl FnMut(u32) -> u32) -> usize {
    (1..=4).filter(|&upper| roll(upper) == 1).count()
}

fn release(ctx: &ReducerContext, unit: &WorldEntity, tagger: u64) {
    let at = crate::world::position(ctx, unit);
    let location = SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: 0.0,
        lifetime_ms: 300_000,
        despawn: SummonDespawn::Timed,
    };
    // Native Follow resolves its destination from the summon origin.
    let target = player(ctx, tagger, unit.instance_id);
    let guid = match place_temporary_summon(ctx, target.as_ref().unwrap_or(unit), FREED, location) {
        Ok(guid) => guid,
        Err(error) => {
            log::warn!("Stratholme Freed Soul: {error}");
            return;
        }
    };
    let Some(soul) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    cast(ctx, &soul, 17370, guid);
    if target.is_some() {
        eventai::movement::apply(
            ctx,
            guid,
            eventai::current_definition_revision(ctx, guid),
            MovementOperation::SetFollowMovement(MovementSwitch { enabled: true }),
        );
    }
}

fn crystal_destroyed(ctx: &ReducerContext, unit: &WorldEntity) {
    let at = crate::world::position(ctx, unit);
    let location = SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z - 100.0,
        orientation: 0.0,
        lifetime_ms: 1,
        despawn: SummonDespawn::Timed,
    };
    let Ok(guid) = place_temporary_summon(ctx, unit, ACOLYTE, location) else {
        return;
    };
    let Some(speaker) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    dialogue::zone_yell(ctx, speaker, 6527);
    if ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(CRYSTAL)
        .any(|u| u.map_id == MAP && u.instance_id == unit.instance_id && !u.dead)
    {
        return;
    }
    dungeons::open_slaughter_square(ctx, unit);
    if let Some(speaker) = ctx.db.game_world_entity().guid().find(guid) {
        dialogue::zone_yell(ctx, speaker, 6289);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crystal_scans_take_two_seconds_and_blaster_tags_take_five() {
        let start = Timestamp::from_micros_since_unix_epoch(123);
        assert_eq!(
            next_check(CRYSTAL, start).to_micros_since_unix_epoch(),
            2_000_123
        );
        for entry in [10384, 10385, RESTLESS] {
            assert_eq!(
                next_check(entry, start).to_micros_since_unix_epoch(),
                5_000_123
            );
        }
    }

    #[test]
    fn only_the_first_eligible_blaster_hit_claims_a_soul() {
        assert!(!tag(RESTLESS, false, || false));
        assert!(tag(RESTLESS, false, || true));
        assert!(!tag(RESTLESS, true, || true));
        for citizen in [10384, 10385] {
            assert!(tag(citizen, false, || false));
            assert!(!tag(citizen, true, || true));
        }
        assert!(!tag(FREED, false, || true));
    }

    #[test]
    fn a_tagged_citizen_rolls_four_independent_souls() {
        let mut bounds = Vec::new();
        assert_eq!(
            souls(|upper| {
                bounds.push(upper);
                upper
            }),
            1
        );
        assert_eq!(bounds, [1, 2, 3, 4]);
        assert_eq!(souls(|_| 1), 4);
        assert_eq!(souls(|upper| if upper == 2 { 2 } else { 1 }), 3);
    }

    #[test]
    fn only_original_acolytes_protect_the_crystal_after_discovery() {
        assert!(!crystal_exposed(&[], |_| false));
        assert!(!crystal_exposed(&[1, 2], |guid| guid == 2));
        assert!(crystal_exposed(&[1, 2], |guid| guid == 3));
    }
}
