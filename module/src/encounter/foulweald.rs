//! vmangos d9173eca, ashenvale.cpp, npc_enraged_foulwealdAI and the mound's EventEnded.
use crate::creatures::{leg::ScriptedMove, TickScope};
use crate::spell::{self, CastRequest, CreatureSpellCasterAdmission};
use crate::{
    combat, game_gameobject, game_melee_attack, game_world_entity, gameobject, time, world,
    GameObject, WorldEntity,
};
use spacetimedb::{table, ReducerContext, Table};

const ENRAGED: u32 = 12921;
const BANNER: u32 = 178205;
const MOUND: u32 = 178206;
const CONTACT: f32 = 0.5;
const OBJECT_RADIUS: f32 = 0.389;

#[table(accessor = game_foulweald_retry, name = "volatile_game_foulweald_retry")]
pub struct FoulwealdRetry {
    #[primary_key]
    pub guid: u64,
    pub last_ms: u64,
    pub remaining_ms: u64,
}
crate::outside_table_catalog!(game_foulweald_retry);

impl FoulwealdRetry {
    fn ready(&mut self, now: u64, idle: bool) -> bool {
        let diff = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        if !idle {
            return false;
        }
        let due = self.remaining_ms < diff;
        self.remaining_ms = self.remaining_ms.saturating_sub(diff);
        due
    }
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_foulweald_retry().guid().delete(guid);
}

fn nearest(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    entry: u32,
    center: [f32; 3],
    radius: f32,
) -> Option<GameObject> {
    gameobject::nearest_object(
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((entry, unit.map_id, unit.instance_id))
            .filter(|go| !go.despawned),
        center,
        radius,
    )
}

fn approach([x, y, _]: [f32; 3], [bx, by, bz]: [f32; 3], radius: f32) -> ScriptedMove {
    let angle = (y - by).atan2(x - bx);
    let reach = radius + OBJECT_RADIUS + CONTACT;
    ScriptedMove {
        to: (bx + reach * angle.cos(), by + reach * angle.sin(), bz),
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(2),
    }
}

fn attack(ctx: &ReducerContext, unit: &WorldEntity, arrived: bool) {
    let pos = world::position(ctx, unit);
    let at = [pos.x, pos.y, pos.z];
    let radius = combat::reach::bounding_radius(ctx, unit);
    // nearest_object already includes two gameobject radii.
    let adjustment = radius - OBJECT_RADIUS;
    if let Some(go) = nearest(ctx, unit, BANNER, at, CONTACT + 1.0 + adjustment) {
        let mut cast = CastRequest::new(unit.guid, 20786, unit.level as u8, unit.guid);
        cast.dest = Some((go.x, go.y, go.z));
        let _ = spell::begin_cast(ctx, &cast, CreatureSpellCasterAdmission::Living);
        super::dungeons::dialogue::say_by_guid(ctx, unit.guid, 8398);
    } else if !arrived {
        let Some(go) = nearest(ctx, unit, BANNER, at, 30.0 + adjustment) else {
            return;
        };
        let _ = approach(at, [go.x, go.y, go.z], radius).start(ctx, unit.guid);
    } else {
        return;
    }
    forget(ctx, unit.guid);
    ctx.db.game_foulweald_retry().insert(FoulwealdRetry {
        guid: unit.guid,
        last_ms: time::now_ms(ctx),
        remaining_ms: 10_000,
    });
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry == ENRAGED && point == 2 && !unit.dead {
        attack(ctx, unit, true);
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let retries = ctx.db.game_foulweald_retry();
    for unit in ctx.db.game_world_entity().by_entry().filter(ENRAGED) {
        let guid = unit.guid;
        if !scope.owns(guid, unit.instance_id) || unit.dead {
            continue;
        }
        let idle = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .is_none()
            && !spell::is_non_melee_spell_casting(ctx, guid);
        if let Some(mut timer) = retries.guid().find(guid) {
            if !timer.ready(time::now_ms(ctx), idle) {
                retries.guid().update(timer);
                continue;
            }
            forget(ctx, guid);
        } else if !idle {
            continue;
        }
        attack(ctx, &unit, false);
    }
}

pub(crate) fn spell_hit(ctx: &ReducerContext, unit: &WorldEntity, spell: u32) {
    if unit.entry != ENRAGED || spell != 20783 {
        return;
    }
    let pos = world::position(ctx, unit);
    let range = 3.0 + combat::reach::bounding_radius(ctx, unit) - OBJECT_RADIUS;
    let Some(mound) = nearest(ctx, unit, MOUND, [pos.x, pos.y, pos.z], range) else {
        return;
    };
    // EventEnded clears the timer even if the banner has already despawned.
    gameobject::foulweald::end(ctx, &mound);
}

#[test]
fn foulweald_runs_to_banner_contact_and_only_counts_idle_time_between_attempts() {
    let leg = approach([20.0, 2.0, 3.0], [10.0, 2.0, 4.0], 0.5);
    assert_eq!(leg.inform_point, Some(2));
    assert!(leg.pathfinding && leg.run);
    assert!((leg.to.0 - 11.389).abs() < 0.0001);
    assert_eq!((leg.to.1, leg.to.2), (2.0, 4.0));
    let mut timer = FoulwealdRetry {
        guid: 1,
        last_ms: 0,
        remaining_ms: 10_000,
    };
    assert!(!timer.ready(5000, true));
    assert!(!timer.ready(20000, false));
    assert!(!timer.ready(25000, true));
    assert!(timer.ready(25001, true));
}
