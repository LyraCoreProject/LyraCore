//! The Great Masquerade. Step numbers follow npc_reginald_windsorAI::UpdateAI.
use super::{route::STAGE, *};
use crate::{
    combat,
    creatures::{
        eventai::mobility,
        presentation::{
            apply_relay_faction, apply_relay_stand_state as stand,
            apply_relay_unit_flags as unit_flags, clear_relay_temporary_faction, update_entry,
        },
    },
    group, threat,
};
use lyracore_shared::constants::unit_flags::{IMMUNE_TO_NPC, NOT_SELECTABLE, SPAWNING};
use spacetimedb::TimeDuration;

const MARCUS: u32 = 466;
const BOLVAR: u32 = 1748;
const PRESTOR: u32 = 1749;
const ONYXIA: u32 = 12756;
const ANDUIN: u32 = 1747;
const ELITE: u32 = 12739;

fn cast(ctx: &ReducerContext, u: &WorldEntity, id: u32, target: u64) {
    let request = spell::CastRequest::new(u.guid, id, u.level as u8, target);
    let _ = spell::begin_cast(ctx, &request, spell::CreatureSpellCasterAdmission::Living);
}

fn recipients(
    step: u8,
    players: impl IntoIterator<Item = u64>,
    mut incomplete: impl FnMut(u64) -> bool,
) -> Vec<u64> {
    if step != 77 {
        return vec![];
    }
    players.into_iter().filter(|&p| incomplete(p)).collect()
}

fn complete(ctx: &ReducerContext, r: &Windsor, step: u8) {
    if !player_present(ctx, r) {
        return;
    }
    let players = group::group_of(ctx, r.player).map_or_else(
        || vec![r.player],
        |m| {
            group::members_of(ctx, m.group_id)
                .into_iter()
                .map(|u| u.character_guid)
                .collect()
        },
    );
    for player in recipients(step, players, |p| {
        ctx.db
            .game_world_entity()
            .guid()
            .find(p)
            .is_some_and(|u| u.is_player())
            && quest::quest_is_incomplete(ctx, p, MASQUERADE)
    }) {
        quest::event_happened(ctx, player, MASQUERADE);
    }
}

fn depart(ctx: &ReducerContext, guid: u64) {
    super::super::despawn_creature_entity(ctx, guid);
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut spawn) = spawns.guid().find(guid) {
        spawn.respawn_at = time::now(ctx) + TimeDuration::from_micros(1_800_000_000);
        spawns.guid().update(spawn);
    }
}

fn dialogue(step: u8) -> Option<(u32, u32)> {
    Some(match step {
        0 => (WINDSOR, 8107),
        1 => (WINDSOR, 8109),
        3 => (MARCUS, 8121),
        4 => (WINDSOR, 8123),
        5 => (WINDSOR, 8133),
        6 => (MARCUS, 8124),
        7 => (MARCUS, 8125),
        8 => (MARCUS, 8132),
        9 => (WINDSOR, 8126),
        10 => (WINDSOR, 8134),
        11 => (MARCUS, 8127),
        15 => (MARCUS, 8128),
        19 => (MARCUS, 8129),
        21 => (MARCUS, 8130),
        23 => (WINDSOR, 8205),
        24 => (WINDSOR, 8206),
        43 => (WINDSOR, 8207),
        50 => (WINDSOR, 8210),
        51 => (BOLVAR, 8212),
        53 => (WINDSOR, 8211),
        54..=56 => (PRESTOR, 8214 + u32::from(step - 54)),
        57 => (WINDSOR, 8218),
        58 => (WINDSOR, 8226),
        59 => (WINDSOR, 8227),
        60 => (WINDSOR, 8219),
        61 => (WINDSOR, 8228),
        64 => (BOLVAR, 8236),
        65 => (ONYXIA, 8235),
        66 => (BOLVAR, 8237),
        67 => (ONYXIA, 8238),
        68 => (ONYXIA, 8239),
        70 => (WINDSOR, 8247),
        71 => (ONYXIA, 8246),
        72 => (ONYXIA, 8248),
        74 => (BOLVAR, 8266),
        76 => (BOLVAR, 8249),
        77 => (WINDSOR, 8250),
        78 => (WINDSOR, 8251),
        _ => return None,
    })
}

pub(super) fn advance(
    ctx: &ReducerContext,
    r: &mut Windsor,
    w: &WorldEntity,
    step: u8,
    now: u64,
) -> Option<u64> {
    let actor = |entry| nearby(ctx, w, entry, 150.).into_iter().next();
    if step == 77 {
        complete(ctx, r, step);
    }
    if let Some((entry, text)) = dialogue(step) {
        if entry == WINDSOR {
            say(ctx, w.guid, text)
        } else if let Some(u) = actor(entry) {
            say(ctx, u.guid, text)
        }
    }
    r.phase = WindsorPhase::Escort(step + 1);
    let mut delay = match step {
        8 | 23 | 55 | 62 => 10000,
        12..=14 | 16..=18 | 63 | 70 | 72 | 76 => 1000,
        25 | 26 | 44 => 1,
        50 | 51 | 54 | 59 | 65 | 68 => 4000,
        61 | 64 | 67 => 2000,
        69 => 1500,
        73 => 15000,
        77 => 8000,
        _ => 5000,
    };
    match step {
        0 => r.expires = now + 20 * 60000,
        2 => {
            for &point in &STAGE[1..=6] {
                let guard = summon(ctx, w, 68, point, 240000).unwrap_or_default();
                if guard != 0 {
                    let _ = flags(ctx, guard, GOSSIP, Remove);
                }
                r.guards.push(guard);
                r.kneel_at.push(0);
            }
            if let Some(voice) = summon(ctx, w, PRESTOR, (-9075.6, 466.11, 120.383, 6.27), 10000) {
                let _ = apply_relay_display(
                    ctx,
                    voice,
                    ScriptDisplay {
                        action: ScriptDisplayAction::Morph,
                        id: 11686,
                        from_template: false,
                    },
                );
                let _ = unit_flags(ctx, voice, NOT_SELECTABLE, Add);
                say(ctx, voice, 8119);
            }
            if let Some(m) = actor(MARCUS) {
                mount(ctx, m.guid, 0);
                travel(ctx, m.guid, STAGE[0], false);
            }
            delay = 1000 + travel(ctx, w.guid, PATH[1], false);
        }
        12..=14 | 16..=18 => {
            let i = usize::from(if step < 15 { step - 12 } else { step - 13 });
            if let Some(&guard) = r.guards.get(i).filter(|g| **g != 0) {
                r.kneel_at[i] = now + 1000 + travel(ctx, guard, STAGE[7 + i], false);
            }
        }
        20 => {
            if let Some(m) = actor(MARCUS) {
                let _ = play_emote(ctx, m, Emote::OneshotSalute.as_int(), 0);
            }
        }
        22 => delay = 1000 + actor(MARCUS).map_or(0, |m| travel(ctx, m.guid, STAGE[13], false)),
        23 => {
            if let Some(m) = actor(MARCUS) {
                let _ = stand(ctx, m.guid, 8);
            }
        }
        27..=43 | 45..=49 => {
            if step == 29 {
                if let Some(m) = actor(MARCUS) {
                    let _ = mobility::respawn(ctx, w.map_id, w.instance_id, m.guid, true);
                }
            }
            let point = usize::from(if step <= 43 { step - 25 } else { step - 26 });
            delay = 1000 + travel(ctx, w.guid, PATH[point], false);
            if step == 43 {
                r.expires = now + 10 * 60000;
                r.phase = WindsorPhase::AwaitPlayer;
                let _ = flags(ctx, w.guid, GOSSIP, Add);
            }
        }
        50 => {
            for u in [actor(BOLVAR), actor(PRESTOR)].into_iter().flatten() {
                let _ = flags(ctx, u.guid, QUESTGIVER | GOSSIP, Remove);
            }
        }
        52 => {
            if let Some(a) = actor(ANDUIN) {
                travel(ctx, a.guid, STAGE[14], true);
            }
        }
        62 => {
            if let Some(p) = actor(PRESTOR) {
                cast(ctx, w, 20358, p.guid);
            }
        }
        63 => {
            if let Some(p) = actor(PRESTOR) {
                if update_entry(ctx, p.guid, ONYXIA).is_ok() {
                    let _ = unit_flags(ctx, p.guid, SPAWNING | IMMUNE_TO_NPC, Add);
                }
            }
        }
        65 => {
            if let Some(b) = actor(BOLVAR) {
                delay = 1000 + travel(ctx, b.guid, STAGE[15], true);
            }
        }
        68 => {
            r.guards.clear();
            r.kneel_at.clear();
            if let Some(o) = actor(ONYXIA) {
                for guard in nearby(ctx, &o, 1756, 25.) {
                    if update_entry(ctx, guard.guid, ELITE).is_ok() {
                        r.guards.push(guard.guid);
                        let _ = unit_flags(ctx, guard.guid, SPAWNING, Add);
                        if ctx.random::<u32>().is_multiple_of(3) {
                            say(ctx, guard.guid, 8245);
                        }
                    }
                }
            }
        }
        69 => {
            if let Some(o) = actor(ONYXIA) {
                cast(ctx, &o, 20465, w.guid);
            }
        }
        71 => {
            if let (Some(_), Some(b)) = (actor(ONYXIA), actor(BOLVAR)) {
                let _ = apply_relay_faction(ctx, b.guid, 11, true);
                for &g in r.guards.iter().take(9) {
                    let _ = unit_flags(ctx, g, SPAWNING, Remove);
                    threat::add_threat(ctx, g, b.guid, 5000);
                    threat::add_threat(ctx, b.guid, g, 0);
                    combat::answer_creature_help(ctx, g, b.guid);
                    combat::answer_creature_help(ctx, b.guid, g);
                }
            }
        }
        72 => {
            if let Some(o) = actor(ONYXIA) {
                let _ = spell::cast_triggered(ctx, o.guid, 20466, o.level as u8, o.guid);
            }
        }
        73 => {
            if let Some(o) = actor(ONYXIA) {
                depart(ctx, o.guid);
            }
        }
        74 | 75 => {
            if let Some(o) = actor(ONYXIA) {
                depart(ctx, o.guid);
            }
            if let Some(b) = actor(BOLVAR).filter(|b| !b.in_combat()) {
                clear_relay_temporary_faction(ctx, b.guid);
                travel(ctx, b.guid, (-8447.39, 335.35, 121.747, 1.29), false);
                r.phase = WindsorPhase::Escort(76);
            } else {
                r.phase = WindsorPhase::Escort(75);
                delay = 500;
            }
        }
        76 => {
            if let Some(b) = actor(BOLVAR) {
                let _ = flags(ctx, b.guid, QUESTGIVER, Add);
                let _ = stand(ctx, b.guid, 8);
            }
        }
        78 => {
            for u in [actor(BOLVAR), actor(ANDUIN)].into_iter().flatten() {
                let _ = stand(ctx, u.guid, 0);
                home(ctx, u.guid, false);
            }
            combat::force_creature_death(ctx, w.guid);
            let _ = mobility::force_despawn(ctx, w.guid, 420000);
            return None;
        }
        _ => {}
    }
    Some(delay)
}

#[test]
fn only_step_77_credits_incomplete_solo_or_group_members() {
    assert!(recipients(76, [1, 2], |_| true).is_empty());
    assert_eq!(recipients(77, [1, 2, 3], |p| p != 2), [1, 3]);
    assert_eq!(recipients(77, [1], |_| true), [1]);
    assert!(recipients(77, [1], |_| false).is_empty());
    assert!(recipients(78, [1], |_| true).is_empty());
}
