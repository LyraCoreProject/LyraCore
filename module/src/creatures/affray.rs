//! the_barrens.cpp, AreaTrigger_at_twiggy_flathead and npc_twiggy_flatheadAI.
use super::{
    eventai::{mobility::SummonDespawn, RelayFlagOperation},
    ignatz::say_to,
    leg::ScriptedMove,
    presentation::{apply_relay_faction, apply_relay_unit_flags},
    rest::play_emote,
    SummonLocation, TickScope,
};
use crate::{
    encounter::dungeons::dialogue, game_world_entity, helpers::in_same_partition, quest, time,
    world, WorldEntity,
};
use lyracore_protocol::messages::vanilla::Emote;
use lyracore_shared::constants::unit_flags::{NOT_SELECTABLE, SPAWNING};
use spacetimedb::{table, ReducerContext, Table};

const POSITIONS: [(f32, f32, f32); 6] = [
    (-1683., -4326., 0.),
    (-1682., -4329., 0.),
    (-1683., -4330., 0.),
    (-1680., -4334., 1.49),
    (-1674., -4326., 3.49),
    (-1677., -4334., 1.66),
];

#[table(accessor = game_affray, name = "volatile_game_affray")]
pub struct Affray {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub player_guid: u64,
    pub next_ms: u64,
    pub deaths_ms: u64,
    pub emotes_ms: u64,
    pub step: u8,
    pub challengers: Vec<u64>,
    pub will: u64,
}
crate::outside_table_catalog!(game_affray);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_affray().creature_guid().delete(guid);
}

pub(crate) fn start(ctx: &ReducerContext, player: &WorldEntity) -> bool {
    if player.dead || !quest::quest_is_incomplete(ctx, player.guid, 1719) {
        return false;
    }
    let Some(twiggy) = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(6248u32)
        .filter(|u| {
            !u.dead
                && in_same_partition(u, player.map_id, player.instance_id)
                && world::distance_sq(ctx, u, player) < 900.
        })
        .min_by(|a, b| {
            world::distance_sq(ctx, a, player)
                .total_cmp(&world::distance_sq(ctx, b, player))
                .then(a.guid.cmp(&b.guid))
        })
    else {
        return false;
    };
    let rows = ctx.db.game_affray();
    if rows.creature_guid().find(twiggy.guid).is_some() {
        return false;
    }
    let now = time::now_ms(ctx);
    rows.insert(Affray {
        creature_guid: twiggy.guid,
        instance_id: twiggy.instance_id,
        player_guid: player.guid,
        next_ms: now + 2000,
        deaths_ms: 0,
        emotes_ms: now + 1000,
        step: 0,
        challengers: vec![],
        will: 0,
    });
    say_to(ctx, twiggy.guid, 2301, player.guid);
    true
}

fn challenger(ready: bool) -> (u32, u32, RelayFlagOperation) {
    if ready {
        (16, SPAWNING | NOT_SELECTABLE, RelayFlagOperation::Remove)
    } else {
        (35, SPAWNING, RelayFlagOperation::Add)
    }
}

fn roar(ctx: &ReducerContext, guid: u64, ready: bool) {
    let (faction, flags, operation) = challenger(ready);
    let _ = apply_relay_unit_flags(ctx, guid, flags, operation);
    let _ = apply_relay_faction(ctx, guid, faction, false);
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        let _ = play_emote(ctx, unit, Emote::OneshotRoar.as_int(), 0);
    }
}

fn summon(
    ctx: &ReducerContext,
    twiggy: &WorldEntity,
    entry: u32,
    at: (f32, f32, f32, f32),
    lifetime_ms: u32,
) -> u64 {
    let (x, y, z, orientation) = at;
    super::place_temporary_summon(
        ctx,
        twiggy,
        entry,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms,
            despawn: SummonDespawn::TimedOrDead,
        },
    )
    .unwrap_or_default()
}

fn delay(step: u8) -> u64 {
    match step {
        1..=6 => 25000,
        7 => 15000,
        _ => 5000,
    }
}

impl Affray {
    fn advance(&mut self, ctx: &ReducerContext, twiggy: &WorldEntity, now: u64) -> bool {
        let entities = ctx.db.game_world_entity();
        if self.deaths_ms != 0 && now >= self.deaths_ms {
            for guid in &mut self.challengers {
                if *guid != 0 && entities.guid().find(*guid).is_some_and(|u| u.dead) {
                    dialogue::say_by_guid(ctx, twiggy.guid, 2355);
                    super::despawn_creature_entity(ctx, *guid);
                    *guid = 0;
                }
            }
            self.deaths_ms = now + 2500;
        }
        if now > self.next_ms {
            if !entities.guid().find(self.player_guid).is_some_and(|u| {
                !u.dead && in_same_partition(&u, twiggy.map_id, twiggy.instance_id)
            }) {
                return false;
            }
            self.next_ms = now + delay(self.step);
            match self.step {
                0 => {
                    for (x, y, o) in POSITIONS {
                        let guid = summon(ctx, twiggy, 6240, (x, y, 2.79, o), 600000);
                        if guid != 0 {
                            roar(ctx, guid, false);
                        }
                        self.challengers.push(guid);
                    }
                    self.deaths_ms = now + 2500;
                }
                1..=6 => {
                    dialogue::say_by_guid(ctx, twiggy.guid, 2318);
                    let guid = self.challengers[usize::from(self.step - 1)];
                    if guid == 0 || entities.guid().find(guid).is_none() {
                        return false;
                    }
                    roar(ctx, guid, true);
                }
                7 => {
                    self.will = summon(ctx, twiggy, 6238, (-1713.79, -4342.09, 6.05, 6.15), 300000);
                    if self.will != 0 {
                        let _ = apply_relay_faction(ctx, self.will, 35, false);
                        let _ = ScriptedMove {
                            to: (-1682.31, -4329.68, 2.78),
                            run: false,
                            travel_ms: 0,
                            pathfinding: true,
                            inform_point: None,
                        }
                        .start(ctx, self.will);
                    }
                }
                8 => {
                    if self.will == 0 || entities.guid().find(self.will).is_none() {
                        return false;
                    }
                    let _ = apply_relay_faction(ctx, self.will, 7, false);
                    dialogue::say_by_guid(ctx, self.will, 2421);
                }
                _ => {
                    let Some(will) = entities.guid().find(self.will) else {
                        return false;
                    };
                    if will.dead {
                        dialogue::say_by_guid(ctx, twiggy.guid, 2320);
                        return false;
                    }
                }
            }
            self.step = (self.step + 1).min(9);
        }
        if now > self.emotes_ms {
            self.emotes_ms = now + 2000;
            for &guid in self
                .challengers
                .iter()
                .skip(usize::from(self.step.saturating_sub(1)))
            {
                if ctx.random::<u32>().is_multiple_of(5) {
                    if let Some(unit) = entities.guid().find(guid) {
                        let _ = play_emote(ctx, unit, Emote::OneshotRoar.as_int(), 0);
                    }
                }
            }
            let mut crowd: Vec<_> = entities
                .by_entry()
                .filter(6249u32)
                .filter(|u| {
                    in_same_partition(u, twiggy.map_id, twiggy.instance_id)
                        && world::distance_sq(ctx, u, twiggy) < 900.
                })
                .collect();
            crowd.sort_unstable_by_key(|u| u.guid);
            for npc in crowd {
                let emote = match ctx.random::<u32>() % 11 {
                    0 => Emote::OneshotCheer,
                    1 => Emote::OneshotRude,
                    _ => continue,
                };
                let _ = play_emote(ctx, npc, emote.as_int(), 0);
            }
        }
        true
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_affray();
    let now = time::now_ms(ctx);
    for mut row in rows
        .iter()
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
    {
        if now <= row.next_ms && now <= row.emotes_ms && (row.deaths_ms == 0 || now < row.deaths_ms)
        {
            continue;
        }
        let guid = row.creature_guid;
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|u| !u.dead && row.advance(ctx, &u, now))
        {
            rows.creature_guid().update(row);
        } else {
            forget(ctx, guid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn challengers_roar_friendly_then_become_selectable_enemies() {
        assert!(matches!(
            challenger(false),
            (35, SPAWNING, RelayFlagOperation::Add)
        ));
        assert!(
            matches!(challenger(true), (16, mask, RelayFlagOperation::Remove) if mask == (SPAWNING | NOT_SELECTABLE))
        );
    }
    #[test]
    fn twiggy_spaces_six_rounds_then_gives_will_fifteen_seconds_to_walk() {
        let mut at = 2000 + delay(0);
        let rounds = POSITIONS
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let start = at;
                at += delay(i as u8 + 1);
                start
            })
            .collect::<Vec<_>>();
        assert_eq!(rounds, [7000, 32000, 57000, 82000, 107000, 132000]);
        assert_eq!((at, at + delay(7), delay(8)), (157000, 172000, 5000));
    }
}
