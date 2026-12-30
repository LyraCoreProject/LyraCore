//! Freedom for All Creatures, feralas.cpp. The gate starts each runner independently.
use super::{
    darkshore_follow::{game_darkshore_follow, DarkshoreStage, FREEDOM},
    eventai::{movement, RelayFlagOperation},
    ignatz::{disappear, say_to},
    leg::ScriptedMove,
    presentation::{apply_relay_faction, apply_relay_unit_flags},
    tick::game_creature_spline,
    TickScope,
};
use crate::{
    game_creature_spawn, game_gameobject, game_world_entity,
    helpers::in_same_partition,
    quest,
    spell::{self, CastRequest, CreatureSpellCasterAdmission},
    time, world, WorldEntity,
};
use lyracore_shared::{constants::unit_flags::IMMUNE_TO_NPC, packing::power_type::MANA};
use spacetimedb::{table, ReducerContext, Table, TimeDuration};

const POINTS: [(f32, f32, f32); 11] = [
    (-4531.78, 807.50, 59.92),
    (-4513.14, 765.45, 60.72),
    (-4529.44, 825.49, 60.51),
    (-4563.52, 877.13, 61.07),
    (-4578.42, 891.02, 65.79),
    (-4592.71, 890.61, 69.11),
    (-4582.46, 751.20, 49.65),
    (-4572.83, 741.11, 45.69),
    (-4557.85, 730.01, 45.57),
    (-4529.02, 706.96, 60.70),
    (-4515.88, 696.60, 64.38),
];
const PATHS: [[usize; 2]; 11] = [
    [2, 3],
    [2, 4],
    [2, 5],
    [0, 6],
    [0, 7],
    [0, 8],
    [1, 6],
    [1, 7],
    [1, 8],
    [1, 9],
    [1, 10],
];

#[table(accessor = game_darter, name = "volatile_game_darter")]
pub struct Darter {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub kindal: u64,
    pub life: u64,
    pub go_guid: u64,
    pub path: u8,
    pub point: u8,
    pub last_ms: u64,
    pub delay_ms: u64,
    pub burn_ms: u64,
    pub running: bool,
}
crate::outside_table_catalog!(game_darter);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_darter().creature_guid().delete(guid);
}

pub(super) fn begin(ctx: &ReducerContext, kindal: &WorldEntity) {
    let gates = ctx.db.game_gameobject().by_template_scope().filter((
        143979u32,
        kindal.map_id,
        kindal.instance_id,
    ));
    let at = world::position(ctx, kindal);
    let Some(gate) = crate::gameobject::nearest_object(gates, [at.x, at.y, at.z], 100.) else {
        return;
    };
    let _ =
        crate::gameobject::reset_from_relay_in(ctx, (kindal.map_id, kindal.instance_id), gate.guid);
    let life = super::current_life_seq(ctx, kindal.guid);
    let mut sprites: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(7997u32)
        .filter(|u| !u.dead && in_same_partition(u, kindal.map_id, kindal.instance_id))
        .collect();
    sprites.sort_unstable_by_key(|u| u.guid);
    for sprite in sprites {
        let p = world::position(ctx, &sprite);
        if (p.x - gate.x).powi(2) + (p.y - gate.y).powi(2) + (p.z - gate.z).powi(2) > 1600. {
            continue;
        }
        forget(ctx, sprite.guid);
        ctx.db.game_darter().insert(Darter {
            creature_guid: sprite.guid,
            instance_id: sprite.instance_id,
            kindal: kindal.guid,
            life,
            go_guid: gate.guid,
            path: (ctx.random::<u32>() % 11) as u8,
            point: 0,
            last_ms: time::now_ms(ctx),
            delay_ms: ctx.random::<u64>() % 3001,
            burn_ms: 3000 + ctx.random::<u64>() % 3001,
            running: false,
        });
        let _ = apply_relay_unit_flags(ctx, sprite.guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
    }
}

fn tally(saved: &mut u8, lost: &mut u8, escaped: bool) -> Option<u32> {
    let (count, line) = if escaped { (saved, 4080) } else { (lost, 4081) };
    *count += 1;
    (*count == 6).then_some(line)
}

fn report(ctx: &ReducerContext, sprite: &Darter, escaped: bool) {
    let rows = ctx.db.game_darkshore_follow();
    let Some(mut row) = rows.creature_guid().find(sprite.kindal) else {
        return;
    };
    if row.stage == DarkshoreStage::Complete
        || sprite.life != super::current_life_seq(ctx, sprite.kindal)
    {
        return;
    }
    let Some(line) = tally(&mut row.saved, &mut row.lost, escaped) else {
        rows.creature_guid().update(row);
        return;
    };
    let Some(kindal) = ctx.db.game_world_entity().guid().find(sprite.kindal) else {
        return;
    };
    let player = row.leader(ctx, &kindal);
    row.stage = DarkshoreStage::Complete;
    rows.creature_guid().update(row);
    if let Some(player) = player.filter(|&p| quest::quest_is_incomplete(ctx, p, FREEDOM)) {
        if escaped {
            quest::group_event_happened(ctx, player, &kindal, FREEDOM);
        } else {
            quest::fail_incomplete(ctx, player, FREEDOM);
        }
        say_to(ctx, kindal.guid, line, player);
    }
    if escaped {
        super::despawn_creature_entity(ctx, kindal.guid);
        let spawns = ctx.db.game_creature_spawn();
        if let Some(mut spawn) = spawns.guid().find(kindal.guid) {
            spawn.respawn_at = time::now(ctx) + TimeDuration::from_micros(10000000);
            spawns.guid().update(spawn);
        }
    }
}

pub(super) fn died(ctx: &ReducerContext, guid: u64) {
    if let Some(row) = ctx.db.game_darter().creature_guid().find(guid) {
        forget(ctx, guid);
        report(ctx, &row, false);
    }
}

fn released(open: bool, remaining: &mut u64, diff: u64) -> bool {
    if !open {
        return false;
    }
    let due = *remaining < diff;
    *remaining = remaining.saturating_sub(diff);
    due
}

impl Darter {
    fn advance(&mut self, ctx: &ReducerContext, unit: &WorldEntity, now: u64) -> bool {
        let diff = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        if unit.target_guid != 0 {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(unit.target_guid)
                .is_some_and(|u| u.power_type() == MANA)
                && released(true, &mut self.burn_ms, diff)
            {
                let request =
                    CastRequest::new(unit.guid, 11981, unit.level as u8, unit.target_guid);
                if spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living).is_ok() {
                    self.burn_ms = 7000 + ctx.random::<u64>() % 3001;
                }
            }
            return true;
        }
        if !self.running {
            let open = ctx
                .db
                .game_gameobject()
                .guid()
                .find(self.go_guid)
                .is_some_and(|g| !g.despawned && g.state == 1);
            if !released(open, &mut self.delay_ms, diff) {
                return true;
            }
            self.running = true;
            let _ = apply_relay_faction(ctx, unit.guid, 10, false);
        }
        if movement::returning_home(ctx, unit.guid) {
            movement::end_return(ctx, unit.guid);
        }
        let leg = ctx.db.game_creature_spline().guid().find(unit.guid);
        let micros = time::now_micros(ctx);
        if world::leg_in_flight(unit, leg.as_ref(), micros) {
            return true;
        }
        let at = world::position_on_leg(unit, leg.as_ref(), micros);
        let path = PATHS[usize::from(self.path)];
        while let Some(&index) = path.get(usize::from(self.point)) {
            let to = POINTS[index];
            if (at.x - to.0).hypot(at.y - to.1) > 0.5 {
                let _ = ScriptedMove {
                    to,
                    run: true,
                    travel_ms: 0,
                    pathfinding: true,
                    inform_point: None,
                }
                .start(ctx, unit.guid);
                return true;
            }
            self.point += 1;
        }
        report(ctx, self, true);
        disappear(ctx, unit.guid);
        false
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_darter();
    let now = time::now_ms(ctx);
    for mut row in rows
        .iter()
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
    {
        let guid = row.creature_guid;
        if let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| !u.dead && u.entry == 7997)
        {
            if row.advance(ctx, &unit, now) {
                rows.creature_guid().update(row);
            }
        } else {
            forget(ctx, guid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kindal_counts_six_escapes_or_six_deaths_independently() {
        for escaped in [false, true] {
            let (mut saved, mut lost) = (0, 0);
            for _ in 0..5 {
                assert_eq!(tally(&mut saved, &mut lost, true), None);
                assert_eq!(tally(&mut saved, &mut lost, false), None);
            }
            assert_eq!(
                tally(&mut saved, &mut lost, escaped),
                Some(if escaped { 4080 } else { 4081 })
            );
        }
    }
    #[test]
    fn darters_count_only_open_gate_time_then_run_two_legs() {
        let mut left = 3000;
        assert!(!released(false, &mut left, 4000));
        assert!(!released(true, &mut left, 3000));
        assert!(!released(false, &mut left, 500));
        assert!(released(true, &mut left, 1));
        assert_eq!(
            PATHS.map(|[start, _]| start),
            [2, 2, 2, 0, 0, 0, 1, 1, 1, 1, 1]
        );
        assert_eq!(
            PATHS.map(|[_, end]| end),
            [3, 4, 5, 6, 7, 8, 6, 7, 8, 9, 10]
        );
    }
}
