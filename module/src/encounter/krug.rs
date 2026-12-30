//! Field Duty, vMaNGOS d9173eca silithus.cpp:2236–2784.
use super::dungeons::dialogue::{say_by_guid, script};
use crate::creatures::{
    self,
    eventai::{self, mobility::SummonDespawn, MovementOperation, RelayFlagOperation},
    leg::ScriptedMove,
    presentation::{apply_relay_faction, apply_relay_npc_flags},
    SummonLocation, TickScope,
};
use crate::{combat, game_world_entity, quest, time, world, WorldEntity};
use lyracore_shared::constants::{npc_flags, speeds};
use spacetimedb::{table, ReducerContext, Table};

pub(crate) const ENTRY: u32 = 15612;
pub(crate) const HUNTER: u32 = 15620;
const GRUNT: u32 = 15616;
const FIRST: i32 = -1780131;
const GRUNT_LINE: i32 = -1780139;
// Delays after lines 1–7. The comments in UpdateAI disagree with the assignments.
const DELAYS: [u64; 7] = [10000, 10000, 10000, 10000, 6500, 1000, 6000];
type Point = (f32, f32, f32);
const ROUTE: [Point; 16] = [
    (-7769.14, 549.365, -44.1111),
    (-7762.88, 564.709, -45.9125),
    (-7749.28, 589.14, -47.1617),
    (-7748.5, 622.853, -45.2946),
    (-7730.37, 643.343, -46.7866),
    (-7694.24, 660.321, -51.0377),
    (-7674.25, 671.264, -50.4592),
    (-7655.01, 671.601, -47.9161),
    (-7634.07, 672.497, -47.8617),
    (-7603.06, 667.321, -48.6429),
    (-7571.59, 665.263, -48.3899),
    (-7562.58, 687.328, -49.9864),
    (-7559.18, 689.958, -40.8654),
    (-7555.3, 692.953, -30.7562),
    (-7548.27, 697.037, -25.6632),
    (-7547.07, 706.949, -17.7001),
];

#[table(accessor = game_krug, name = "volatile_game_krug")]
pub struct Krug {
    #[primary_key]
    pub guid: u64,
    pub hunter: u64,
    pub merok: u64,
    pub shai: u64,
    pub waypoint: u8,
    pub move_at: u64,
    pub spoken: u8,
    pub speak_at: u64,
    pub reset_at: u64,
}
crate::outside_table_catalog!(game_krug);

impl Krug {
    fn new(guid: u64, hunter: u64, merok: u64, shai: u64, now: u64) -> Self {
        Self {
            guid,
            hunter,
            merok,
            shai,
            waypoint: 0,
            move_at: now,
            spoken: 1,
            speak_at: now + DELAYS[0],
            reset_at: 0,
        }
    }

    fn complete(&mut self, hunter: u64, now: u64) -> bool {
        if self.hunter != hunter || self.reset_at != 0 {
            return false;
        }
        self.reset_at = now + 1_800_000;
        self.speak_at = now + 3000;
        true
    }

    fn speech(&mut self, now: u64) -> Option<i32> {
        if now <= self.speak_at {
            return None;
        }
        if self.reset_at != 0 {
            self.speak_at = u64::MAX;
            return Some(GRUNT_LINE);
        }
        let line = FIRST - i32::from(self.spoken);
        self.spoken += 1;
        self.speak_at = DELAYS
            .get(usize::from(self.spoken - 1))
            .map_or(u64::MAX, |delay| now + delay);
        Some(line)
    }

    fn move_allies(&self, ctx: &ReducerContext, forward: bool) {
        move_to(
            ctx,
            self.merok,
            if forward {
                (-7542.45, 720.155, -15.6801)
            } else {
                (-7537.15, 731.184, -16.4181)
            },
        );
        move_to(
            ctx,
            self.shai,
            if forward {
                (-7553.46, 720.924, -16.715)
            } else {
                (-7556.6, 749.007, -17.5788)
            },
        );
    }

    fn approach(
        &mut self,
        ctx: &ReducerContext,
        hunter: &WorldEntity,
        krug: &WorldEntity,
        now: u64,
    ) {
        if let Some(&to) = ROUTE.get(usize::from(self.waypoint)) {
            let pos = world::position(ctx, hunter);
            let speed = crate::modifiers::effective_move_speed(ctx, hunter.guid, speeds::WALK);
            if speed <= 0.0 {
                return;
            }
            self.move_at = now + ((pos.x - to.0).hypot(pos.y - to.1) / (speed * 0.003)) as u64;
            self.waypoint += 1;
            move_to(ctx, hunter.guid, to);
        } else {
            self.move_at = u64::MAX;
            let _ = apply_relay_faction(ctx, hunter.guid, 14, false);
            if world::distance_sq(ctx, hunter, krug) <= 50.0 * 50.0 {
                combat::arm_creature_engagement(ctx, hunter.guid, krug.guid, true);
            }
            eventai::movement::apply(
                ctx,
                hunter.guid,
                eventai::current_definition_revision(ctx, hunter.guid),
                MovementOperation::SetHome(eventai::HomePosition::Current),
            );
        }
    }
}

fn move_to(ctx: &ReducerContext, guid: u64, to: Point) {
    if guid != 0 {
        let _ = ScriptedMove {
            to,
            run: true,
            travel_ms: 0,
            pathfinding: true,
            inform_point: None,
        }
        .start(ctx, guid);
    }
}

fn camp_member(alive: bool, scope: (u32, u64), camp: (u32, u64), distance_sq: f32) -> bool {
    alive && scope == camp && distance_sq < 100.0 * 100.0
}

fn nearby(ctx: &ReducerContext, krug: &WorldEntity, entry: u32) -> Vec<(u64, f32)> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .filter_map(|u| {
            let d = world::distance_sq(ctx, krug, &u);
            camp_member(
                !u.dead,
                (u.map_id, u.instance_id),
                (krug.map_id, krug.instance_id),
                d,
            )
            .then_some((u.guid, d))
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Greeting {
    Continue,
    Quests,
    Empty,
}

pub(crate) fn greeting(ctx: &ReducerContext, krug: &WorldEntity, player: u64) -> Greeting {
    let event = ctx.db.game_krug().guid().find(krug.guid);
    paper_greeting(
        quest::quest_is_incomplete(ctx, player, 8731),
        event.as_ref(),
        krug.npc_flags,
    )
}

fn paper_greeting(incomplete: bool, event: Option<&Krug>, flags: u32) -> Greeting {
    if !incomplete {
        return Greeting::Empty;
    }
    match event {
        None => Greeting::Continue,
        Some(event) if event.reset_at != 0 && flags & npc_flags::QUESTGIVER != 0 => {
            Greeting::Quests
        }
        _ => Greeting::Empty,
    }
}

pub(crate) fn start(ctx: &ReducerContext, krug: &WorldEntity, player: u64) -> Result<(), String> {
    if !matches!(greeting(ctx, krug, player), Greeting::Continue) {
        return Ok(());
    }
    say_by_guid(ctx, krug.guid, script(FIRST));
    let hunter = creatures::place_temporary_summon(
        ctx,
        krug,
        HUNTER,
        SummonLocation {
            x: -7765.0,
            y: 536.0,
            z: -43.0,
            orientation: 0.8,
            lifetime_ms: 450_000,
            despawn: SummonDespawn::TimedOutOfCombat,
        },
    )?;
    apply_relay_faction(ctx, hunter, 35, false)?;
    let nearest = |entry| {
        nearby(ctx, krug, entry)
            .into_iter()
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map_or(0, |pair| pair.0)
    };
    ctx.db.game_krug().insert(Krug::new(
        krug.guid,
        hunter,
        nearest(15613),
        nearest(15615),
        time::now_ms(ctx),
    ));
    apply_relay_npc_flags(
        ctx,
        krug.guid,
        npc_flags::QUESTGIVER,
        RelayFlagOperation::Remove,
    )
}

pub(crate) fn hunter_died(ctx: &ReducerContext, guid: u64, hunter: u64) {
    let events = ctx.db.game_krug();
    if let Some(mut event) = events.guid().find(guid) {
        if event.complete(hunter, time::now_ms(ctx)) {
            events.guid().update(event);
            let _ =
                apply_relay_npc_flags(ctx, guid, npc_flags::QUESTGIVER, RelayFlagOperation::Add);
        }
    }
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    let events = ctx.db.game_krug();
    if let Some(event) = events.guid().find(guid) {
        events.guid().delete(guid);
        event.move_allies(ctx, false);
        if event.hunter != 0
            && ctx
                .db
                .game_world_entity()
                .guid()
                .find(event.hunter)
                .is_some()
        {
            creatures::despawn_creature_entity(ctx, event.hunter);
        }
    }
}

pub(crate) fn hunter_removed(ctx: &ReducerContext, guid: u64, hunter: u64) {
    let events = ctx.db.game_krug();
    if let Some(mut event) = events.guid().find(guid) {
        if event.hunter != hunter {
            return;
        }
        if event.reset_at == 0 {
            events.guid().delete(guid);
            event.move_allies(ctx, false);
        } else {
            event.hunter = 0;
            events.guid().update(event);
        }
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let events = ctx.db.game_krug();
    let units = ctx.db.game_world_entity();
    for mut event in events.iter() {
        let Some(krug) = units.guid().find(event.guid) else {
            forget(ctx, event.guid);
            continue;
        };
        if !scope.owns(event.guid, krug.instance_id) {
            continue;
        }
        if krug.dead || (event.reset_at != 0 && now >= event.reset_at) {
            forget(ctx, event.guid);
            continue;
        }
        let mut changed = false;
        if event.reset_at == 0 {
            let Some(hunter) = units.guid().find(event.hunter) else {
                forget(ctx, event.guid);
                continue;
            };
            if now > event.move_at {
                event.approach(ctx, &hunter, &krug, now);
                changed = true;
            }
        }
        if let Some(line) = event.speech(now) {
            if line == GRUNT_LINE {
                for (grunt, _) in nearby(ctx, &krug, GRUNT) {
                    say_by_guid(ctx, grunt, script(line));
                }
            } else {
                if line == -1780137 {
                    event.move_allies(ctx, true);
                }
                say_by_guid(ctx, event.guid, script(line));
            }
            changed = true;
        }
        if changed {
            events.guid().update(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn krug_offers_field_duty_papers_only_after_the_hunter_dies() {
        let mut event = Krug::new(1, 2, 3, 4, 0);
        let flag = npc_flags::QUESTGIVER;
        assert_eq!(paper_greeting(false, None, flag), Greeting::Empty);
        assert_eq!(paper_greeting(true, None, flag), Greeting::Continue);
        assert_eq!(paper_greeting(true, Some(&event), flag), Greeting::Empty);
        event.complete(2, 3000);
        assert_eq!(paper_greeting(true, Some(&event), 0), Greeting::Empty);
        assert_eq!(paper_greeting(true, Some(&event), flag), Greeting::Quests);
    }

    #[test]
    fn only_living_grunts_in_the_same_camp_answer_the_victory() {
        let camp = (1, 0);
        assert!(camp_member(true, camp, camp, 99.0 * 99.0));
        assert!(!camp_member(false, camp, camp, 1.0));
        assert!(!camp_member(true, (1, 2), camp, 1.0));
        assert!(!camp_member(true, camp, camp, 101.0 * 101.0));
    }

    #[test]
    fn krug_speaks_eight_lines_with_strict_delays_and_waits_for_the_kill() {
        let mut event = Krug::new(1, 2, 3, 4, 0);
        let mut now = 0;
        let mut lines = vec![FIRST];
        for delay in [10000, 10000, 10000, 10000, 6500, 1000, 6000] {
            now += delay;
            assert_eq!(event.speech(now), None);
            now += 1;
            lines.push(event.speech(now).unwrap());
        }
        assert_eq!(
            lines,
            [-1780131, -1780132, -1780133, -1780134, -1780135, -1780136, -1780137, -1780138]
        );
        assert_eq!(event.speech(450000), None);
    }

    #[test]
    fn only_krugs_hunter_death_interrupts_speech_and_cues_the_grunts_once() {
        let mut event = Krug::new(1, 2, 3, 4, 0);
        assert!(!event.complete(5, 5000));
        assert_eq!(event.speech(10001), Some(-1780132));
        assert!(event.complete(2, 11000));
        assert!(!event.complete(2, 12000));
        assert_eq!(event.speech(14000), None);
        assert_eq!(event.speech(14001), Some(-1780139));
        assert_eq!(event.speech(30000), None);
        assert_eq!(event.reset_at, 1811000);
    }
}
