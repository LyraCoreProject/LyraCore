//! Stratholme, vmangos boss_cannon_master_willey.cpp.
//! The riflemen keep their own EventAI (1105401/2) and spell list 110540.
use super::{
    eventai::{self, mobility::SummonDespawn, MovementOperation, MovementSwitch},
    place_temporary_summon, SummonLocation, TickScope,
};
use crate::{
    combat::reach::bounding_radius,
    game_gameobject, game_melee_attack, game_world_entity, nav,
    spell::{self, CastRequest, CreatureSpellCasterAdmission},
    time, world, WorldEntity,
};
use spacetimedb::{log, rand::Rng, table, ReducerContext, Table};

const MAP: u32 = 329;
const WILLEY: u32 = 10997;
const RIFLEMAN: u32 = 11054;
const GATE: u32 = 175969;
const PUMMEL: u32 = 15615;
const KNOCK_AWAY: u32 = 10101;
const SHOOT: u32 = 20463;

#[table(
    accessor = game_willey,
    name = "volatile_game_willey",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct Willey {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub pummel_ms: u64,
    pub knock_ms: u64,
    pub wave_ms: u64,
    pub shoot_ms: u64,
    pub ranged: bool,
}
crate::outside_table_catalog!(game_willey);

fn boss(unit: &WorldEntity) -> bool {
    unit.entry == WILLEY && !unit.is_player() && unit.map_id == MAP && unit.instance_id != 0
}

fn gate(ctx: &ReducerContext, unit: &WorldEntity, open: bool) {
    let at = world::position(ctx, unit);
    let range = 200.0 + bounding_radius(ctx, unit) + 0.389;
    let nearest = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((GATE, MAP, unit.instance_id))
        .filter(|go| !go.despawned)
        .filter_map(|go| {
            let distance = (go.x - at.x).hypot(go.y - at.y).hypot(go.z - at.z);
            (distance < range).then_some((distance, go))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.guid.cmp(&b.1.guid)));
    if let Some((_, mut door)) = nearest {
        if door.state == u8::from(!open) {
            door.state = u8::from(open);
            door.respawn_at_micros = 0;
            door.update(ctx);
        }
    }
}

fn chase(ctx: &ReducerContext, guid: u64, enabled: bool) {
    eventai::movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        MovementOperation::SetCombatMovement(MovementSwitch { enabled }),
    );
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if !boss(unit) || unit.dead {
        return;
    }
    let rows = ctx.db.game_willey();
    if rows.creature_guid().find(unit.guid).is_some() {
        return;
    }
    gate(ctx, unit, false);
    rows.insert(Willey {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        last_ms: time::now_ms(ctx),
        pummel_ms: ctx.rng().gen_range(5000..=10000),
        knock_ms: ctx.rng().gen_range(15000..=20000),
        wave_ms: 5000,
        shoot_ms: 1000,
        ranged: false,
    });
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_willey().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) && !unit.dead {
        forget(ctx, unit.guid);
        gate(ctx, unit, true);
        chase(ctx, unit.guid, true);
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry != WILLEY {
        return;
    }
    forget(ctx, death.creature_guid);
    if let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(death.creature_guid)
        .filter(boss)
    {
        gate(ctx, &unit, true);
    }
}

pub(super) fn evade(ctx: &ReducerContext, unit: &WorldEntity) {
    if !boss(unit) || unit.dead {
        return;
    }
    let at = world::position(ctx, unit);
    let range = 200.0 + bounding_radius(ctx, unit);
    let nearby: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(RIFLEMAN)
        .filter(|r| !r.is_player() && r.map_id == MAP && r.instance_id == unit.instance_id)
        .filter(|r| {
            at.dist_sq(&world::position(ctx, r)) < (range + bounding_radius(ctx, r)).powi(2)
        })
        .map(|r| r.guid)
        .collect();
    for guid in nearby {
        super::despawn_creature_entity(ctx, guid);
    }
    reset(ctx, unit);
}

const POSTS: [(f32, f32); 9] = [
    (3537.2725, -2958.18),
    (3542.2063, -2965.93),
    (3539.4175, -2959.6672),
    (3540.6519, -2964.519),
    (3531.9272, -2962.9773),
    (3538.0947, -2963.1233),
    (3535.7275, -2969.7761),
    (3532.1562, -2966.1624),
    (3533.2021, -2969.4377),
];

fn formation(first: usize) -> [SummonLocation; 3] {
    // Each of the nine cases skips the third post and wraps past ADD_9.
    [0, 1, 3].map(|offset| {
        let (x, y) = POSTS[(first + offset) % POSTS.len()];
        SummonLocation {
            x,
            y,
            z: 125.001015,
            orientation: 0.592007,
            lifetime_ms: 240000,
            despawn: SummonDespawn::Timed,
        }
    })
}

fn wave(ctx: &ReducerContext, unit: &WorldEntity) {
    for at in formation(ctx.rng().gen_range(0..POSTS.len())) {
        match place_temporary_summon(ctx, unit, RIFLEMAN, at) {
            Ok(guid) => eventai::start_zone_combat(ctx, guid),
            Err(err) => log::warn!("Willey {} could not summon rifleman: {err}", unit.guid),
        }
    }
}

// UpdateAI uses timer < diff. Only a successful cast rearms its timer.
fn due(timer: &mut u64, elapsed: u64) -> bool {
    if *timer < elapsed {
        return true;
    }
    *timer -= elapsed;
    false
}

fn hold_position(gap: f32, visible: impl FnOnce() -> bool) -> bool {
    (8.0..=27.0).contains(&gap) && visible()
}

impl Willey {
    fn fight(
        &mut self,
        ctx: &ReducerContext,
        unit: &WorldEntity,
        victim: &WorldEntity,
        elapsed: u64,
    ) {
        let cast = |id| {
            let request = CastRequest::new(unit.guid, id, unit.level as u8, victim.guid);
            spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living).is_ok()
        };
        if due(&mut self.pummel_ms, elapsed) && cast(PUMMEL) {
            self.pummel_ms = 12000;
        }
        if due(&mut self.knock_ms, elapsed) && cast(KNOCK_AWAY) {
            self.knock_ms = ctx.rng().gen_range(15000..=20000);
        }
        if due(&mut self.wave_ms, elapsed) {
            wave(ctx, unit);
            self.wave_ms = 10000;
        }
        if due(&mut self.shoot_ms, elapsed) && cast(SHOOT) {
            self.shoot_ms = ctx.rng().gen_range(2500..=3500);
        }

        let at = world::position(ctx, unit);
        let target = world::position(ctx, victim);
        let gap = at.dist_2d_sq(&target).sqrt()
            - bounding_radius(ctx, unit)
            - bounding_radius(ctx, victim);
        let ranged = hold_position(gap, || {
            nav::has_los(ctx, MAP, unit.instance_id, at.point(), target.point())
        });
        if ranged != self.ranged {
            chase(ctx, unit.guid, !ranged);
            self.ranged = ranged;
        }
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_willey();
    let active: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(1u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    let now = time::now_ms(ctx);
    let units = ctx.db.game_world_entity();
    for mut row in active {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| boss(u) && !u.dead && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        let elapsed = now.saturating_sub(row.last_ms);
        row.last_ms = now;
        if let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|attack| units.guid().find(attack.target_guid))
            .filter(|v| !v.dead && v.map_id == MAP && v.instance_id == unit.instance_id)
        {
            row.fight(ctx, &unit, &victim, elapsed);
        }
        // A synchronous spell callback can end the engagement.
        if rows.creature_guid().find(guid).is_some() {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_wave_skips_one_post_and_wraps() {
        for (first, expected) in [
            [0, 1, 3],
            [1, 2, 4],
            [2, 3, 5],
            [3, 4, 6],
            [4, 5, 7],
            [5, 6, 8],
            [6, 7, 0],
            [7, 8, 1],
            [8, 0, 2],
        ]
        .into_iter()
        .enumerate()
        {
            for (at, index) in formation(first).into_iter().zip(expected) {
                assert_eq!((at.x, at.y), POSTS[index]);
                assert_eq!(at.lifetime_ms, 240000);
                assert!(matches!(at.despawn, SummonDespawn::Timed));
            }
        }
    }

    #[test]
    fn exact_deadline_waits_and_a_refused_cast_can_retry() {
        let mut timer = 1000;
        assert!(!due(&mut timer, 1000));
        assert!(due(&mut timer, 1));
        assert!(due(&mut timer, 1));
    }

    #[test]
    fn visible_ranged_band_includes_both_edges() {
        assert!(hold_position(8., || true));
        assert!(hold_position(27., || true));
        assert!(!hold_position(7.99, || true));
        assert!(!hold_position(27.01, || true));
        assert!(!hold_position(15., || false));
    }
}
