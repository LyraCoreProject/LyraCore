//! vMaNGOS d9173eca boss_patchwerk.cpp: Hateful Strike every 1.2 seconds on the
//! healthiest of the first four melee players on his threat list, the main tank only
//! as a fallback, with the soft enrage at 5%, Berserk at seven minutes and Slime Bolt
//! thirty seconds after it.
use super::*;
use crate::combat::reach::MeleeBody;
use crate::{game_melee_attack, threat};

pub(crate) const ENTRY: u32 = 16028;
pub(crate) const ID: u32 = key(MAP, 9);
pub(crate) const EXIT_DOOR: u32 = 181123;
const HATEFUL_STRIKE: u32 = 28308;
const ENRAGE: u32 = 28131;
const BERSERK: u32 = 27680;
const SLIME_BOLT: u32 = 32309;
const SUMMON_PLAYER: u32 = 20477;
const HATEFUL_MS: u64 = 1200;
const BERSERK_MS: u64 = 7 * 60 * 1000;
const SLIME_BOLT_MS: u64 = BERSERK_MS + 30000;
const SLIME_BOLT_REPEAT_MS: u64 = 5000;
const RETRY_MS: u64 = 100;

#[table(accessor = game_patchwerk, name = "volatile_game_patchwerk", scheduled(advance_patchwerk))]
pub struct Patchwerk {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
    pub boss: u64,
    pub hateful: u64,
    pub berserk: u64,
    pub slime_bolt: u64,
    pub enraged: bool,
    pub failed_strikes: u8,
}
crate::outside_table_catalog!(game_patchwerk);

impl Patchwerk {
    fn pull(instance: u64, boss: u64, now: u64) -> Self {
        Self {
            scheduled_id: 0,
            scheduled_at: ScheduleAt::Time(Timestamp::from_micros_since_unix_epoch(0)),
            instance,
            boss,
            hateful: now + HATEFUL_MS,
            berserk: now + BERSERK_MS,
            slime_bolt: now + SLIME_BOLT_MS,
            enraged: false,
            failed_strikes: 0,
        }
    }

    fn next(&self) -> u64 {
        self.hateful.min(self.berserk).min(self.slime_bolt)
    }

    fn arm(mut self, ctx: &ReducerContext) {
        self.scheduled_id = 0;
        self.scheduled_at = time::schedule_time(
            ctx,
            Timestamp::from_micros_since_unix_epoch((self.next() * 1000) as i64),
        );
        ctx.db.game_patchwerk().insert(self);
    }

    /// The strike's outcome: a strike out of range three times in a row summons the target.
    fn struck(&mut self, out_of_range: bool) -> bool {
        if out_of_range {
            self.failed_strikes = self.failed_strikes.saturating_add(1);
            self.failed_strikes >= 3
        } else {
            self.failed_strikes = 0;
            false
        }
    }
}

/// One threat-list entry as DoHatefulStrike reads it, in threat order.
#[derive(Clone, Copy, Debug)]
struct Contender {
    guid: u64,
    /// A player in the map, in melee reach and not immune to the strike.
    eligible: bool,
    health: u32,
}

/// The first four eligible entries count, the main tank among them. The healthiest
/// other one is struck; the main tank only when there is no other.
fn hateful_target(contenders: &[Contender], main_tank: u64) -> u64 {
    let mut target = None;
    let mut highest = 0;
    for contender in contenders.iter().filter(|c| c.eligible).take(4) {
        if contender.guid != main_tank && contender.health > highest {
            target = Some(contender.guid);
            highest = contender.health;
        }
    }
    target.unwrap_or(main_tank)
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_patchwerk().instance().delete(instance);
}

pub(crate) fn combat(ctx: &ReducerContext, boss: &WorldEntity, engaged: bool) {
    let instance = boss.instance_id;
    if instance == 0 || !crate::instance::run_is_live(ctx, instance, MAP) {
        return;
    }
    let state = get_encounter_state(ctx, instance, ID);
    if state == ENCOUNTER_DONE {
        return;
    }
    clear(ctx, instance);
    if !engaged {
        upsert_state_row(ctx, instance, ID, ENCOUNTER_FAILED, 0);
        return;
    }
    if boss.dead {
        return;
    }
    dialogue::say_by_guid(ctx, boss.guid, 13068 + ctx.random::<u32>() % 2);
    upsert_state_row(ctx, instance, ID, ENCOUNTER_IN_PROGRESS, 0);
    Patchwerk::pull(instance, boss.guid, time::now_ms(ctx)).arm(ctx);
}

pub(crate) fn died(ctx: &ReducerContext, boss: &WorldEntity) {
    clear(ctx, boss.instance_id);
    dialogue::say_by_guid(ctx, boss.guid, 13070);
    upsert_state_row(ctx, boss.instance_id, ID, ENCOUNTER_DONE, 0);
    set_object(ctx, boss, EXIT_DOOR, true);
}

fn main_tank(ctx: &ReducerContext, boss: &WorldEntity) -> Option<u64> {
    ctx.db
        .game_melee_attack()
        .attacker_guid()
        .find(boss.guid)
        .map(|attack| attack.target_guid)
        .filter(|&guid| guid != 0)
        .or_else(|| threat::top_threat_target(ctx, boss.guid))
}

fn strike(ctx: &ReducerContext, boss: &WorldEntity, timer: &mut Patchwerk) {
    let Some(tank) = main_tank(ctx, boss) else {
        return;
    };
    let body = MeleeBody::of(ctx, boss);
    let reach =
        |unit: &WorldEntity| crate::combat::reach::in_melee_reach(&body, &MeleeBody::of(ctx, unit));
    let contenders: Vec<Contender> = threat::ranked(ctx, boss.guid)
        .into_iter()
        .filter_map(|(guid, _)| ctx.db.game_world_entity().guid().find(guid))
        .map(|unit| Contender {
            guid: unit.guid,
            eligible: unit.is_player()
                && unit.map_id == MAP
                && unit.instance_id == boss.instance_id
                && reach(&unit)
                && !spell::immune_to_school(ctx, &unit, spell::SCHOOL_MASK_PHYSICAL),
            health: unit.health,
        })
        .collect();
    let target = hateful_target(&contenders, tank);
    let Some(unit) = ctx.db.game_world_entity().guid().find(target) else {
        return;
    };
    // The fallback tank can be out of reach, which fails the cast as out of range.
    let out_of_range = !reach(&unit);
    if !out_of_range {
        cast_at(ctx, boss, HATEFUL_STRIKE, target);
    }
    if timer.struck(out_of_range)
        && unit.is_player()
        && !crate::native::is_world_porting(ctx, unit.guid)
    {
        let _ = spell::cast_triggered(ctx, boss.guid, SUMMON_PLAYER, boss.level as u8, unit.guid);
    }
}

#[reducer]
pub fn advance_patchwerk(ctx: &ReducerContext, timer: Patchwerk) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let mut timer = timer;
    if !ctx
        .db
        .game_patchwerk()
        .scheduled_id()
        .delete(timer.scheduled_id)
        || !crate::instance::run_is_live(ctx, timer.instance, MAP)
        || get_encounter_state(ctx, timer.instance, ID) != ENCOUNTER_IN_PROGRESS
    {
        return;
    }
    let Some(boss) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.boss)
        .filter(|u| {
            !u.dead && u.entry == ENTRY && u.map_id == MAP && u.instance_id == timer.instance
        })
    else {
        return;
    };
    if !crate::combat::is_engaged(ctx, boss.guid) {
        return;
    }
    let now = time::now_ms(ctx);
    // GetHealthPercent() < 5: the cast is tried once and the emote always follows.
    if !timer.enraged && u64::from(boss.health) * 100 < u64::from(boss.max_health) * 5 {
        cast(ctx, &boss, ENRAGE);
        dialogue::say_by_guid(ctx, boss.guid, 2384);
        timer.enraged = true;
    }
    if now >= timer.berserk {
        timer.berserk = if cast(ctx, &boss, BERSERK) {
            dialogue::say_by_guid(ctx, boss.guid, 4428);
            u64::MAX
        } else {
            now + RETRY_MS
        };
    }
    if now >= timer.hateful {
        strike(ctx, &boss, &mut timer);
        timer.hateful = now + HATEFUL_MS;
    }
    if now >= timer.slime_bolt {
        let victim = main_tank(ctx, &boss).unwrap_or(0);
        timer.slime_bolt = now
            + if victim != 0 && cast_at(ctx, &boss, SLIME_BOLT, victim) {
                SLIME_BOLT_REPEAT_MS
            } else {
                RETRY_MS
            };
    }
    timer.arm(ctx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(guid: u64, health: u32) -> Contender {
        Contender {
            guid,
            eligible: true,
            health,
        }
    }

    #[test]
    fn hateful_strike_takes_the_healthiest_of_the_first_four_melee_players() {
        let far = |guid| Contender {
            guid,
            eligible: false,
            health: 99_999,
        };
        // The main tank counts toward the four but is struck only as a fallback.
        let list = [
            player(1, 30_000),
            far(2),
            player(3, 9_000),
            player(4, 12_000),
            player(5, 11_000),
            player(6, 50_000),
        ];
        assert_eq!(hateful_target(&list, 1), 4);
        // Equal health keeps the earlier entry.
        assert_eq!(
            hateful_target(&[player(1, 9), player(7, 8), player(8, 8)], 1),
            7
        );
        assert_eq!(hateful_target(&[player(1, 30_000), far(2)], 1), 1);
        assert_eq!(hateful_target(&[], 1), 1);
        // A main tank outside the first four does not use up a place.
        assert_eq!(
            hateful_target(
                &[
                    player(2, 5),
                    player(3, 6),
                    player(4, 7),
                    player(5, 8),
                    player(1, 9)
                ],
                1
            ),
            5
        );
    }

    #[test]
    fn patchwerk_strikes_every_1200_ms_and_summons_after_three_misses() {
        let mut timer = Patchwerk::pull(1, 2, 0);
        assert_eq!(timer.next(), 1200);
        assert_eq!((timer.berserk, timer.slime_bolt), (420_000, 450_000));
        assert!(!timer.struck(true));
        assert!(!timer.struck(true));
        assert!(timer.struck(true));
        assert!(timer.struck(true));
        assert!(!timer.struck(false));
        assert!(!timer.struck(true));
        assert_eq!(gate(MAP, EXIT_DOOR), Some(ID));
        assert_eq!(death_event(ENTRY, || true), Some((MAP, ID)));
    }
}
