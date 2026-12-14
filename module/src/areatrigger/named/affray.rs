//! vmangos d9173eca the_barrens.cpp, AreaTrigger_at_twiggy_flathead and npc_twiggy_flatheadAI.
use super::{timed::after, Entrant, SummonDespawn};
use crate::{creatures, encounter::dungeons::dialogue, game_world_entity, time, WorldEntity};
use lyracore_protocol::messages::vanilla::Emote;
use lyracore_shared::constants::unit_flags::{NOT_SELECTABLE, SPAWNING};
use spacetimedb::{rand::Rng, reducer, table, ReducerContext, ScheduleAt, Table};

const TWIGGY: u32 = 6248;
const RING: [[f32; 4]; 6] = [
    [-1683., -4326., 2.79, 0.],
    [-1682., -4329., 2.79, 0.],
    [-1683., -4330., 2.79, 0.],
    [-1680., -4334., 2.79, 1.49],
    [-1674., -4326., 2.79, 3.49],
    [-1677., -4334., 2.79, 1.66],
];

#[table(accessor = game_affray, scheduled(advance_affray))]
pub struct Affray {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub twiggy: u64,
    pub life: u64,
    pub contestant: u64,
    pub challengers: Vec<u64>,
    pub will: u64,
    pub step: u8,
    pub next_step: u64,
    pub next_cheer: u64,
    pub next_death_check: u64,
}
crate::outside_table_catalog!(game_affray);

fn accepts(alive: bool, incomplete: bool, life: u64, busy_life: Option<u64>) -> bool {
    alive && incomplete && busy_life != Some(life)
}

pub(super) fn start(entrant: &Entrant<'_>) -> bool {
    let ctx = entrant.ctx;
    let player = entrant.player;
    let Some(twiggy) = entrant.creature(TWIGGY, Some(30.)) else {
        return false;
    };
    let events = ctx.db.game_affray();
    let life = creatures::current_life_seq(ctx, twiggy.guid);
    if !accepts(
        !player.dead,
        crate::quest::quest_is_incomplete(ctx, player.guid, 1719),
        life,
        events.twiggy().find(twiggy.guid).map(|event| event.life),
    ) {
        return false;
    }
    events.twiggy().delete(twiggy.guid);
    let now = time::now_ms(ctx);
    events.insert(Affray {
        scheduled_id: 0,
        scheduled_at: after(ctx, 1000),
        twiggy: twiggy.guid,
        life,
        contestant: player.guid,
        challengers: vec![],
        will: 0,
        step: 0,
        next_step: now + 2000,
        next_cheer: now + 1000,
        next_death_check: u64::MAX,
    });
    dialogue::say_to(ctx, twiggy, 2301, player.guid);
    true
}

fn ready(ctx: &ReducerContext, mut unit: WorldEntity, fight: bool) {
    if fight {
        unit.unit_flags &= !(SPAWNING | NOT_SELECTABLE);
    } else {
        unit.unit_flags |= SPAWNING;
    }
    let guid = unit.guid;
    let _ = creatures::rest::play_emote(ctx, unit.update(ctx), Emote::OneshotRoar.as_int(), 0);
    let _ =
        creatures::presentation::apply_relay_faction(ctx, guid, if fight { 16 } else { 35 }, false);
}

fn cheers(ctx: &ReducerContext, twiggy: &WorldEntity, event: &Affray) {
    for &guid in event
        .challengers
        .iter()
        .skip(usize::from(event.step.saturating_sub(1)))
    {
        if ctx.rng().gen_range(0..5) == 0 {
            if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
                let _ = creatures::rest::play_emote(ctx, unit, Emote::OneshotRoar.as_int(), 0);
            }
        }
    }
    let center = crate::world::position(ctx, twiggy);
    for spectator in ctx.db.game_world_entity().by_entry().filter(6249u32) {
        if !crate::helpers::in_same_partition(&spectator, twiggy.map_id, twiggy.instance_id)
            || center.dist_sq(&crate::world::position(ctx, &spectator)) > 900.
        {
            continue;
        }
        let emote = match ctx.rng().gen_range(0..11) {
            0 => Emote::OneshotCheer,
            1 => Emote::OneshotRude,
            _ => continue,
        };
        let _ = creatures::rest::play_emote(ctx, spectator, emote.as_int(), 0);
    }
}

#[reducer]
pub fn advance_affray(ctx: &ReducerContext, event: Affray) {
    let mut event = event;
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_affray()
            .scheduled_id()
            .delete(event.scheduled_id)
        || creatures::current_life_seq(ctx, event.twiggy) != event.life
    {
        return;
    }
    let units = ctx.db.game_world_entity();
    let Some(twiggy) = units
        .guid()
        .find(event.twiggy)
        .filter(|u| u.entry == TWIGGY && !u.dead)
    else {
        return;
    };
    let now = time::now_ms(ctx);
    if now >= event.next_death_check {
        for guid in &mut event.challengers {
            if *guid != 0 && units.guid().find(*guid).is_some_and(|u| u.dead) {
                dialogue::say_by_guid(ctx, twiggy.guid, 2355);
                creatures::despawn_creature_entity(ctx, *guid);
                *guid = 0;
            }
        }
        event.next_death_check = now + 2500;
    }
    if now >= event.next_step {
        let Some(player) = units.guid().find(event.contestant).filter(|u| {
            !u.dead && crate::helpers::in_same_partition(u, twiggy.map_id, twiggy.instance_id)
        }) else {
            return;
        };
        let entrant = Entrant {
            ctx,
            player: &player,
        };
        let delay = match event.step {
            0 => {
                for pose in RING {
                    let guid = entrant
                        .summon_from(&twiggy, 6240, pose, 600_000, SummonDespawn::TimedOrDead)
                        .unwrap_or(0);
                    if let Some(unit) = units.guid().find(guid) {
                        ready(ctx, unit, false);
                    }
                    event.challengers.push(guid);
                }
                event.next_death_check = now + 2500;
                5000
            }
            1..=6 => {
                dialogue::say_by_guid(ctx, twiggy.guid, 2318);
                let Some(unit) = units
                    .guid()
                    .find(event.challengers[usize::from(event.step - 1)])
                else {
                    return;
                };
                ready(ctx, unit, true);
                25_000
            }
            7 => {
                if let Some(will) = entrant.summon_from(
                    &twiggy,
                    6238,
                    [-1713.79, -4342.09, 6.05, 6.15],
                    300_000,
                    SummonDespawn::TimedOrDead,
                ) {
                    event.will = will;
                    let _ = creatures::presentation::apply_relay_faction(ctx, will, 35, false);
                    let _ =
                        creatures::leg::move_to_point(ctx, will, -1682.31, -4329.68, 2.78, false);
                }
                15_000
            }
            8 => {
                if event.will != 0 {
                    let _ = creatures::presentation::apply_relay_faction(ctx, event.will, 7, false);
                    dialogue::say_by_guid(ctx, event.will, 2421);
                }
                5000
            }
            _ => {
                let Some(will) = units.guid().find(event.will) else {
                    return;
                };
                if will.dead {
                    dialogue::say_by_guid(ctx, twiggy.guid, 2320);
                    return;
                }
                5000
            }
        };
        event.step = (event.step + 1).min(9);
        event.next_step = now + delay;
    }
    if now >= event.next_cheer {
        cheers(ctx, &twiggy, &event);
        event.next_cheer = now + 2000;
    }
    let due = event
        .next_step
        .min(event.next_cheer)
        .min(event.next_death_check);
    event.scheduled_at = after(ctx, (due - now) as u32);
    event.scheduled_id = 0;
    ctx.db.game_affray().insert(event);
}

#[test]
fn twiggy_accepts_one_living_quester_per_challenge_and_resets_on_respawn() {
    assert!(accepts(true, true, 4, None));
    assert!(!accepts(false, true, 4, None));
    assert!(!accepts(true, false, 4, None));
    assert!(!accepts(true, true, 4, Some(4)));
    assert!(accepts(true, true, 5, Some(4)));
}
