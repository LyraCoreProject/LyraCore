//! durotar.cpp, LazyPeonAI. Only point arrivals start work or put the peon back to sleep.
use super::*;
use crate::{creatures::leg::ScriptedMove, game_creature_spawn, game_gameobject};

pub(super) const ENTRY: u32 = 10556;
const SLEEP: u32 = 17743;
const AWAKEN: u32 = 19938;
const PILE: u32 = 175784;

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Peon {
    Sleeping,
    Waking(u64),
    Looking(u64),
    Walking,
    Working,
    Returning,
}

fn wake(id: u32, sleeping: bool, player: u64, now: u64) -> Option<(Peon, u64)> {
    (id == AWAKEN && sleeping).then_some((Peon::Waking(player), now + 3001))
}

pub(super) fn hit(ctx: &ReducerContext, unit: &WorldEntity, caster: u64, id: u32) {
    let Some((state, due)) = wake(
        id,
        spell::has_aura(ctx, unit.guid, SLEEP),
        caster,
        time::now_ms(ctx),
    ) else {
        return;
    };
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(caster)
        .is_some_and(|u| u.is_player())
    {
        crate::quest::credit_kill(ctx, caster, ENTRY, unit.guid);
    }
    let rows = ctx.db.game_creature_reaction();
    if let Some(mut row) = rows.creature_guid().find(unit.guid) {
        row.peon = state;
        row.due_ms = due;
        rows.creature_guid().update(row);
    }
}

fn walk(ctx: &ReducerContext, guid: u64, to: (f32, f32, f32), facing: Option<f32>) {
    let _ = ScriptedMove {
        to,
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(1),
    }
    .start_facing(ctx, guid, facing);
}

fn approach(ctx: &ReducerContext, unit: &WorldEntity) {
    let at = world::position(ctx, unit);
    let radius = bounding_radius(ctx, unit);
    let nearest = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((PILE, unit.map_id, unit.instance_id))
        .filter(|go| !go.despawned)
        .filter_map(|go| {
            let distance = (go.x - at.x).hypot(go.y - at.y).hypot(go.z - at.z);
            (distance < 20. + radius).then_some((distance, go))
        })
        .min_by(|(a, left), (b, right)| a.total_cmp(b).then_with(|| left.guid.cmp(&right.guid)));
    if let Some((_, go)) = nearest {
        let angle = (go.y - at.y).atan2(go.x - at.x);
        let reach = radius + 0.7;
        walk(
            ctx,
            unit.guid,
            (go.x - reach * angle.cos(), go.y - reach * angle.sin(), go.z),
            Some(angle),
        );
    }
}

fn arrival(state: Peon, now: u64) -> Option<(Peon, u64)> {
    match state {
        Peon::Walking => Some((Peon::Working, now + 120001)),
        Peon::Returning => Some((Peon::Sleeping, now)),
        _ => None,
    }
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry != ENTRY || unit.dead || point != 1 {
        return;
    }
    let rows = ctx.db.game_creature_reaction();
    let Some(mut row) = rows.creature_guid().find(unit.guid) else {
        return;
    };
    let Some((state, due)) = arrival(row.peon, time::now_ms(ctx)) else {
        return;
    };
    row.peon = state;
    row.due_ms = due;
    rows.creature_guid().update(row);
    if state == Peon::Working {
        if let Some(mut worker) = ctx.db.game_world_entity().guid().find(unit.guid) {
            worker.emote_state = 234;
            worker.update(ctx);
        }
    } else {
        cast(
            ctx,
            unit,
            SLEEP,
            unit.guid,
            spell::CreatureSpellStartMode::Direct,
        );
    }
}

pub(super) fn update(
    ctx: &ReducerContext,
    mut row: CreatureReaction,
    mut unit: WorldEntity,
    now: u64,
) {
    if now < row.due_ms {
        return;
    }
    let guid = unit.guid;
    match row.peon {
        Peon::Sleeping => {
            if !spell::has_aura(ctx, guid, SLEEP) {
                cast(
                    ctx,
                    &unit,
                    SLEEP,
                    guid,
                    spell::CreatureSpellStartMode::Direct,
                );
            }
            return;
        }
        Peon::Waking(player) => {
            spell::strip_spell_auras(ctx, guid, &[SLEEP]);
            row.peon = Peon::Looking(player);
            row.due_ms = now + 2001;
        }
        Peon::Looking(player) => {
            approach(ctx, &unit);
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(player)
                .is_some_and(|p| {
                    p.is_player()
                        && crate::helpers::in_same_partition(&p, unit.map_id, unit.instance_id)
                })
            {
                crate::creatures::ignatz::say_to(ctx, guid, 5774, player);
            }
            row.peon = Peon::Walking;
        }
        Peon::Working => {
            unit.emote_state = 0;
            unit.update(ctx);
            if let Some(home) = ctx.db.game_creature_spawn().guid().find(guid) {
                walk(ctx, guid, (home.x, home.y, home.z), None);
            }
            row.peon = Peon::Returning;
        }
        Peon::Walking | Peon::Returning => return,
    }
    ctx.db.game_creature_reaction().creature_guid().update(row);
}

#[test]
fn awaken_requires_sleep_and_work_starts_only_on_arrival() {
    assert_eq!(wake(19938, false, 7, 100), None);
    assert_eq!(wake(19939, true, 7, 100), None);
    assert_eq!(wake(19938, true, 7, 100), Some((Peon::Waking(7), 3101)));
    assert_eq!(arrival(Peon::Waking(7), 200), None);
    assert_eq!(arrival(Peon::Walking, 6000), Some((Peon::Working, 126001)));
    assert_eq!(
        arrival(Peon::Returning, 130000),
        Some((Peon::Sleeping, 130000))
    );
}
