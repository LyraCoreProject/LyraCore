//! Stormwind Rendezvous and The Great Masquerade, vmangos d9173eca.
mod route;
mod scene;
use super::{
    eventai::{
        mobility::SummonDespawn,
        RelayFlagOperation::{Add, Remove},
        ScriptDisplay, ScriptDisplayAction,
    },
    leg::ScriptedMove,
    place_temporary_summon,
    presentation::{apply_relay_display, apply_relay_npc_flags as flags},
    rest::play_emote,
    tick::game_creature_spline,
    SummonLocation, TickScope,
};
use crate::{
    encounter::dungeons::dialogue::{say_by_guid as say, say_to},
    game_creature_spawn, game_world_entity,
    helpers::in_same_partition,
    quest, spell, time, world, WorldEntity,
};
use lyracore_protocol::messages::vanilla::Emote;
use lyracore_shared::constants::npc_flags::{GOSSIP, QUESTGIVER};
use route::{Point, PATH, SIGNAL};
use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

pub(crate) const ROWE: u32 = 17804;
pub(crate) const WINDSOR: u32 = 12580;
pub(crate) const MASQUERADE: u32 = 6403;
const READY: u32 = 9065;

#[derive(SpacetimeType, Clone, Copy, PartialEq, Eq)]
pub enum WindsorPhase {
    Depart,
    Signal,
    Kneel,
    Flare,
    Summon,
    Return,
    Arrive,
    Salute,
    Dismount,
    Dismiss,
    Greet,
    AwaitQuest,
    Escort(u8),
    AwaitPlayer,
}

#[table(
    accessor = game_windsor,
    name = "volatile_game_windsor",
    index(accessor = by_due, btree(columns = [wake])),
    index(accessor = by_marshal, btree(columns = [marshal]))
)]
pub struct Windsor {
    #[primary_key]
    pub rowe: u64,
    pub instance_id: u64,
    pub player: u64,
    pub marshal: u64,
    pub due: u64,
    pub wake: u64,
    pub expires: u64,
    pub phase: WindsorPhase,
    pub guards: Vec<u64>,
    pub kneel_at: Vec<u64>,
}
crate::outside_table_catalog!(game_windsor);

fn menu(rendezvous: bool, masquerade: bool, busy: bool) -> u32 {
    match (rendezvous, masquerade, busy) {
        (_, true, _) => 9066,
        (false, _, _) => 9063,
        (_, _, true) => 9064,
        _ => READY,
    }
}

pub(crate) fn greeting(
    ctx: &ReducerContext,
    npc: &WorldEntity,
    player: u64,
) -> Option<(u32, Option<&'static str>)> {
    if npc.entry != ROWE {
        return None;
    }
    let completed = |id| {
        quest::character_quest_row(ctx, player, id)
            .is_some_and(|q| q.rewarded || (q.is_active() && quest::quest_is_complete(ctx, &q)))
    };
    let text = menu(
        completed(6402),
        completed(MASQUERADE),
        ctx.db.game_windsor().rowe().find(npc.guid).is_some(),
    );
    Some((
        text,
        (text == READY).then_some("Let Marshal Windsor know that I am ready."),
    ))
}

fn paused(ctx: &ReducerContext, guid: u64, player: u64) -> Option<Windsor> {
    ctx.db
        .game_windsor()
        .by_marshal()
        .filter(guid)
        .find(|r| r.player == player && r.phase == WindsorPhase::AwaitPlayer)
}

pub(crate) fn can_continue(ctx: &ReducerContext, guid: u64, player: u64) -> bool {
    paused(ctx, guid, player).is_some()
}

pub(crate) fn select(ctx: &ReducerContext, npc: &WorldEntity, player: u64) {
    let rows = ctx.db.game_windsor();
    let now = time::now_ms(ctx);
    if npc.entry == WINDSOR {
        if let Some(mut r) = paused(ctx, npc.guid, player) {
            say(ctx, r.marshal, 8208);
            let _ = flags(ctx, r.marshal, GOSSIP, Remove);
            r.phase = WindsorPhase::Escort(44);
            r.due = now;
            r.wake = now;
            rows.rowe().update(r);
        }
    } else if matches!(greeting(ctx, npc, player), Some((READY, Some(_)))) {
        let _ = flags(ctx, npc.guid, GOSSIP, Remove);
        rows.insert(Windsor {
            rowe: npc.guid,
            instance_id: npc.instance_id,
            player,
            marshal: 0,
            due: now + 2000,
            wake: now + 2000,
            expires: now + 300000,
            phase: WindsorPhase::Depart,
            guards: vec![],
            kneel_at: vec![],
        });
    }
}

pub(crate) fn accept(ctx: &ReducerContext, giver: u64, player: u64, entry: u32, quest: u32) {
    if (entry, quest) != (WINDSOR, MASQUERADE) {
        return;
    }
    let rows = ctx.db.game_windsor();
    if let Some(mut r) = rows
        .by_marshal()
        .filter(giver)
        .find(|r| r.phase == WindsorPhase::AwaitQuest)
    {
        r.player = player;
        r.phase = WindsorPhase::Escort(0);
        r.due = time::now_ms(ctx);
        r.wake = r.due;
        r.expires = r.due + 30 * 60000;
        let _ = flags(ctx, giver, QUESTGIVER, Remove);
        rows.rowe().update(r);
    }
}

fn travel(ctx: &ReducerContext, guid: u64, (x, y, z, o): Point, run: bool) -> u64 {
    let movement = ScriptedMove {
        to: (x, y, z),
        run,
        travel_ms: 0,
        pathfinding: (x, y) == (PATH[0].0, PATH[0].1),
        inform_point: None,
    };
    if movement.start_facing(ctx, guid, Some(o)).is_err() {
        return 1;
    }
    ctx.db
        .game_creature_spline()
        .guid()
        .find(guid)
        .map_or(1, |leg| u64::from(leg.dur_ms))
}

fn home(ctx: &ReducerContext, guid: u64, run: bool) -> u64 {
    ctx.db
        .game_creature_spawn()
        .guid()
        .find(guid)
        .map_or(1, |s| {
            travel(ctx, guid, (s.x, s.y, s.z, s.orientation), run)
        })
}

fn summon(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    entry: u32,
    (x, y, z, orientation): Point,
    lifetime_ms: u32,
) -> Option<u64> {
    place_temporary_summon(
        ctx,
        owner,
        entry,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms,
            despawn: SummonDespawn::Timed,
        },
    )
    .ok()
}

pub(super) fn feign_death(ctx: &ReducerContext, guid: u64) {
    if let Some(mut actor) = ctx.db.game_world_entity().guid().find(guid) {
        actor.unit_bytes_1 = (actor.unit_bytes_1 & !0xff) | 7;
        actor.dynamic_flags |= lyracore_shared::constants::unit_dynamic_flags::DEAD;
        actor.update(ctx);
    }
}

fn mount(ctx: &ReducerContext, guid: u64, id: u32) {
    let _ = apply_relay_display(
        ctx,
        guid,
        ScriptDisplay {
            action: ScriptDisplayAction::Mount,
            id,
            from_template: false,
        },
    );
}

fn nearby(ctx: &ReducerContext, actor: &WorldEntity, entry: u32, radius: f32) -> Vec<WorldEntity> {
    let at = world::position(ctx, actor);
    let mut units: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .filter(|u| !u.dead && in_same_partition(u, actor.map_id, actor.instance_id))
        .map(|u| (at.dist_sq(&world::position(ctx, &u)), u))
        .filter(|(d, _)| *d <= radius * radius)
        .collect();
    units.sort_by(|a, b| a.0.total_cmp(&b.0));
    units.into_iter().map(|(_, u)| u).collect()
}

fn player_present(ctx: &ReducerContext, r: &Windsor) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(r.player)
        .is_some_and(|u| u.is_player() && in_same_partition(&u, 0, r.instance_id))
}

fn advance(ctx: &ReducerContext, r: &mut Windsor, now: u64) -> Option<u64> {
    use WindsorPhase::*;
    let entities = ctx.db.game_world_entity();
    let marshal = entities
        .guid()
        .find(r.marshal)
        .filter(|u| !u.dead && u.entry == WINDSOR);
    if r.marshal != 0 && marshal.is_none() {
        return None;
    }
    for (guard, deadline) in r.guards.iter().zip(&mut r.kneel_at) {
        if *deadline != 0 && *deadline <= now {
            let _ = super::presentation::apply_relay_stand_state(ctx, *guard, 8);
            *deadline = 0;
        }
    }
    if now < r.due && now < r.expires {
        return Some(r.due - now);
    }
    if now >= r.expires {
        if let Some(u) = marshal {
            super::despawn_creature_entity(ctx, u.guid);
        }
        return None;
    }
    let rowe = || {
        entities
            .guid()
            .find(r.rowe)
            .filter(|u| !u.dead && u.entry == ROWE)
    };
    let (next, delay) = match r.phase {
        Depart => (Signal, travel(ctx, rowe()?.guid, SIGNAL[0], true)),
        Signal => (Kneel, travel(ctx, rowe()?.guid, SIGNAL[1], true)),
        Kneel => {
            let _ = play_emote(ctx, rowe()?, Emote::OneshotKneel.as_int(), 0);
            (Flare, 5000)
        }
        Flare => {
            let flare = crate::gameobject::script::ObjectSummon {
                entry: 181987,
                seconds: 10,
                x_bits: (-9095.84_f32).to_bits(),
                y_bits: 411.179_f32.to_bits(),
                z_bits: 92.2445_f32.to_bits(),
                orientation_bits: 2.30383_f32.to_bits(),
            };
            let _ = flare.place(ctx, rowe()?.guid);
            travel(ctx, r.rowe, SIGNAL[0], true);
            (Summon, 1500)
        }
        Summon => {
            r.marshal = summon(
                ctx,
                &rowe()?,
                WINDSOR,
                (-9148.4, 371.32, 91., 0.7),
                90 * 60000,
            )?;
            r.expires = now + 300000;
            mount(ctx, r.marshal, 2410);
            let _ = flags(ctx, r.marshal, QUESTGIVER, Remove);
            travel(ctx, r.marshal, PATH[0], true);
            (Return, home(ctx, r.rowe, true))
        }
        Return => {
            let _ = flags(ctx, r.rowe, GOSSIP, Add);
            say(ctx, r.rowe, 14389);
            (Arrive, 1)
        }
        Arrive => {
            let at = world::position(ctx, &marshal?);
            if (at.x - PATH[0].0).hypot(at.y - PATH[0].1) >= 2. {
                return Some(250);
            }
            (Salute, 3000)
        }
        Salute => {
            if let Some(u) = rowe() {
                let _ = play_emote(ctx, u, Emote::OneshotSalute.as_int(), 0);
            }
            (Dismount, 2000)
        }
        Dismount => {
            mount(ctx, r.marshal, 0);
            let _ = spell::cast_triggered(ctx, r.marshal, 20000, marshal?.level as u8, r.marshal);
            (Dismiss, 2000)
        }
        Dismiss => {
            if let Some(horse) = nearby(ctx, &marshal?, 12581, 10.).first() {
                say(ctx, r.marshal, 8091);
                travel(
                    ctx,
                    horse.guid,
                    (-9148.3955, 371.32217, 90.543655, 0.7),
                    true,
                );
            }
            (Greet, 5000)
        }
        Greet => {
            if player_present(ctx, r) {
                let _ = flags(ctx, r.marshal, QUESTGIVER, Add);
                say_to(ctx, marshal?, 8090, r.player);
            }
            (AwaitQuest, 1000)
        }
        AwaitQuest | AwaitPlayer => return Some(1000),
        Escort(step) => return scene::advance(ctx, r, &marshal?, step, now),
    };
    r.phase = next;
    Some(delay)
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_windsor();
    let now = time::now_ms(ctx);
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.rowe, r.instance_id))
        .collect();
    for mut r in due {
        if let Some(delay) = advance(ctx, &mut r, now) {
            r.due = now + delay;
            r.wake = r
                .kneel_at
                .iter()
                .copied()
                .filter(|t| *t != 0)
                .fold(r.due.min(r.expires), u64::min);
            rows.rowe().update(r);
        } else {
            rows.rowe().delete(r.rowe);
            let _ = flags(ctx, r.rowe, GOSSIP, Add);
        }
    }
}

#[test]
fn rowe_only_signals_for_a_completed_rendezvous_without_an_active_marshal() {
    assert_eq!(menu(false, false, false), 9063);
    assert_eq!(menu(true, false, false), 9065);
    assert_eq!(menu(true, false, true), 9064);
    assert_eq!(menu(true, true, true), 9066);
    assert_eq!(menu(false, true, false), 9066);
}
