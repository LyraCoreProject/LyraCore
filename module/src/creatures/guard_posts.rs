//! GuardMgr::SummonGuard, shared area cooldowns and charge replenishment.
use crate::{
    combat, game_creature_template, game_faction_template, game_world_entity, time, world,
    WorldEntity,
};
use lyracore_shared::{
    constants::creature_traits,
    faction::{team_for_race, TEAM_HORDE},
    guard_posts::GUARD_POSTS,
};
use spacetimedb::{table, ReducerContext, Table};

#[table(accessor=game_guard_post)]
pub struct GuardPost {
    #[primary_key]
    pub area: u32,
    pub last_call: u64,
    pub remaining: u8,
}
crate::outside_table_catalog!(game_guard_post);

impl GuardPost {
    fn spend(&mut self, now: u64) -> bool {
        if now.saturating_sub(self.last_call) < 10000 {
            return false;
        }
        let ticks = (now / 60000).saturating_sub(self.last_call / 60000);
        let charges = (u64::from(self.remaining) + ticks).min(10);
        if charges == 0 {
            return false;
        }
        self.remaining = (charges - 1) as u8;
        self.last_call = now;
        true
    }
}

fn guards(area: u32) -> Option<(u32, u32)> {
    GUARD_POSTS.iter().find(|p| p.0 == area).map(|p| (p.1, p.2))
}

fn cry(area: u32, faction: u32) -> u32 {
    if area == 362 {
        return 4558;
    }
    match faction {
        11 | 12 | 123 | 1078 | 1575 | 53 | 56 | 84 | 210 | 534 | 1315 | 149 | 150 | 151 | 894
        | 1075 | 1077 | 1096 | 1577 | 371 | 1576 => 4403,
        29 | 65 | 85 | 125 | 1074 | 1174 | 1595 | 1612 | 1619 | 83 | 106 | 714 | 1034 | 1314
        | 1215 | 1515 => 4561,
        55 | 57 | 122 | 1611 | 1618 | 694 | 1054 | 1055 | 1217 => 4583,
        23 | 64 | 875 => 8546,
        68 | 71 | 98 | 118 | 1134 | 1154 | 412 => 4484,
        79 | 80 | 124 | 1076 | 1097 | 1594 | 1600 | 1514 => 4564,
        104 | 105 | 995 => 4560,
        126 | 876 | 877 => 4559,
        _ => 0,
    }
}

fn nearest(ctx: &ReducerContext, caller: &WorldEntity, enemy: &WorldEntity) {
    let at = world::position(ctx, caller);
    let guard =
        crate::helpers::area_candidates(ctx, caller.map_id, caller.instance_id, at.x, at.y, 50.)
            .into_iter()
            .filter(|u| {
                !u.dead
                    && u.guid != caller.guid
                    && ctx
                        .db
                        .game_creature_template()
                        .entry()
                        .find(u.entry)
                        .is_some_and(|t| t.traits & creature_traits::GUARD != 0)
                    && crate::faction::is_friendly(ctx, caller.faction_template, u.faction_template)
            })
            .map(|u| (world::distance_sq(ctx, caller, &u), u))
            .filter(|(d, _)| *d <= 2500.)
            .min_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, u)) = guard {
        if combat::valid_attack_target(ctx, &u, enemy) {
            combat::answer_creature_help(ctx, u.guid, enemy.guid);
        }
    }
}

pub(super) fn call(ctx: &ReducerContext, guid: u64, target: u64) {
    request(ctx, guid, target);
}

pub(super) fn sight(ctx: &ReducerContext, guid: u64, target: u64) {
    use super::eventai::mobility::{change_state, game_creature_ai_summon_origin};
    use crate::game_creature_ai_state;
    // Zero denotes a completed call to existing guards, reset only on respawn.
    if ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(guid)
        .and_then(|state| state.called_guard)
        .is_some_and(|id| {
            id == 0
                || ctx
                    .db
                    .game_creature_ai_summon_origin()
                    .creature_guid()
                    .find(id)
                    .is_some_and(|o| o.summoner_guid == guid)
        })
    {
        return;
    }
    if let Some(guard) = request(ctx, guid, target) {
        change_state(ctx, guid, |state| state.called_guard = Some(guard));
    }
}

fn request(ctx: &ReducerContext, guid: u64, target: u64) -> Option<u64> {
    let Some(caller) = crate::pass::unit(ctx, guid).filter(|u| {
        ctx.db
            .game_creature_template()
            .entry()
            .find(u.entry)
            .is_some_and(|t| t.calls_guards)
    }) else {
        return None;
    };
    let Some(enemy) = crate::pass::unit(ctx, target) else {
        return None;
    };
    let at = world::position(ctx, &caller);
    let area =
        crate::terrain::area_id_at_height(ctx, caller.map_id, at.x, at.y, at.z).unwrap_or_default();
    let Some((alliance, horde)) = guards(area) else {
        nearest(ctx, &caller, &enemy);
        return Some(0);
    };
    let now = time::now_ms(ctx);
    let posts = ctx.db.game_guard_post();
    if let Some(mut post) = posts.area().find(area) {
        if !post.spend(now) {
            return None;
        }
        posts.area().update(post);
    } else {
        posts.insert(GuardPost {
            area,
            last_call: now,
            remaining: 9,
        });
    }
    let text = cry(area, caller.faction_template);
    if text != 0 {
        if let Some(speaker) = ctx.db.game_world_entity().guid().find(guid) {
            crate::encounter::dungeons::dialogue::say_to(ctx, speaker, text, target);
        }
    }
    let player = if enemy.is_player() {
        Some(enemy)
    } else {
        crate::pass::unit(ctx, enemy.owner_guid).filter(|u| u.is_player())
    };
    let entry = if let Some(player) = player {
        if team_for_race(player.race()) == TEAM_HORDE {
            alliance
        } else {
            horde
        }
    } else {
        match ctx
            .db
            .game_faction_template()
            .id()
            .find(caller.faction_template)
            .map(|r| r.faction_group & 6)
        {
            Some(2) => alliance,
            Some(4) => horde,
            _ => 0,
        }
    };
    if entry == 0 {
        return None;
    }
    let x = at.x + 5. + combat::reach::bounding_radius(ctx, &caller);
    let location = super::SummonLocation {
        x,
        y: at.y,
        z: crate::terrain::snap_z(ctx, caller.map_id, caller.instance_id, x, at.y, at.z),
        orientation: 0.,
        lifetime_ms: 120000,
        despawn: super::eventai::mobility::SummonDespawn::TimedOrDead,
    };
    if let Ok(guard) = super::place_temporary_summon(ctx, &caller, entry, location) {
        combat::answer_creature_help(ctx, guard, target);
        return Some(guard);
    }
    Some(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ten_civilian_calls_exhaust_the_area_until_the_next_recharge() {
        let mut post = GuardPost {
            area: 1519,
            last_call: 60_000,
            remaining: 10,
        };
        for tick in 1..=11 {
            assert!(post.spend(60_000 + tick * 10_000));
        }
        assert_eq!(post.remaining, 0);
        assert!(!post.spend(179_999));
        assert!(post.spend(180_000));
        assert_eq!(post.remaining, 0);
        assert!(!post.spend(190_000));
    }

    #[test]
    fn benedictus_calls_a_stormwind_guard_and_shares_the_area_cooldown() {
        assert_eq!(guards(1519), Some((68, 0)));
        assert_eq!(cry(1519, 12), 4403);
        let mut post = GuardPost {
            area: 1519,
            last_call: 60000,
            remaining: 9,
        };
        assert!(!post.spend(69999));
        assert!(post.spend(70000));
        assert_eq!(post.remaining, 8);
    }
    #[test]
    fn lungertz_calls_the_nearest_friendly_guard_outside_a_guard_post() {
        assert_eq!(guards(1437), None);
        let mut post = GuardPost {
            area: 1519,
            last_call: 60000,
            remaining: 0,
        };
        assert!(!post.spend(119999));
        assert!(post.spend(120000));
        assert_eq!(post.remaining, 0);
    }
}
