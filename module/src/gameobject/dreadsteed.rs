//! dreadsteed_ritual.cpp. Each pedestal owns its ritual until the instance unloads.
use super::{
    activate_door_or_button, game_gameobject,
    lifecycle::{self, game_gameobject_ai_timer, ObjectAction},
    GameObject,
};
use crate::creatures::{
    eventai::mobility::{place_object_summon, SummonDespawn},
    SummonLocation,
};
use crate::{game_world_entity, spell};
use spacetimedb::ReducerContext;

const PEDESTAL: u32 = 179701;
const WHEEL: u32 = 179672;
const CANDLE: u32 = 179673;
const BELL: u32 = 179674;
const SETUP: [(u32, u64); 3] = [(BELL, 5000), (WHEEL, 6000), (CANDLE, 7000)];

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct Ritual {
    pub player: u64,
    pub step: u8,
    pub breaks: u8,
    pub elapsed: u32,
    pub next_break: u32,
    pub wave: u8,
    pub next_wave: u32,
    pub glyph: u8,
    pub next_glyph: u32,
    pub flames: Vec<u64>,
}

fn nearby(ctx: &ReducerContext, center: &GameObject, entry: u32) -> Option<GameObject> {
    // Nodes start hidden and are brought into the world one by one.
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, center.map_id, center.instance_id))
        .filter_map(|go| {
            let d =
                (go.x - center.x).powi(2) + (go.y - center.y).powi(2) + (go.z - center.z).powi(2);
            (d < 30.0 * 30.0).then_some((d.to_bits(), go))
        })
        .min_by_key(|(distance, go)| (*distance, go.guid))
        .map(|(_, go)| go)
}

pub(crate) fn start(ctx: &ReducerContext, player: u64, target: u64) {
    let Some(pedestal) = ctx
        .db
        .game_gameobject()
        .guid()
        .find(target)
        .filter(|go| go.template_entry == PEDESTAL && go.map_id == 429 && !go.despawned)
    else {
        return;
    };
    if ctx
        .db
        .game_gameobject_ai_timer()
        .go_guid()
        .find(target)
        .is_some()
        || nearby(ctx, &pedestal, 179668)
            .is_some_and(|circle| !circle.despawned && circle.state == 1)
    {
        return;
    }
    lifecycle::schedule(
        ctx,
        target,
        ObjectAction::Dreadsteed(Ritual {
            player,
            step: 0,
            breaks: 0,
            elapsed: 0,
            next_break: 15000 + ctx.random::<u32>() % 15001,
            wave: 0,
            next_wave: 0,
            glyph: 0,
            next_glyph: 45000,
            flames: Vec::new(),
        }),
        9_000_001,
    );
    let location = SummonLocation {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        orientation: 0.0,
        lifetime_ms: 420_000,
        despawn: SummonDespawn::TimedOrDead,
    };
    if let Ok(actor) = place_object_summon(ctx, &pedestal, 14500, location) {
        crate::creatures::jeevee::released(ctx, actor, player);
    }
}

fn raise(ctx: &ReducerContext, mut node: GameObject, player: u64) {
    node.despawned = false;
    node.respawn_at_micros = 0;
    activate_door_or_button(ctx, &mut node);
    node.state = 1;
    let node = node.update(ctx);
    if player != 0 {
        lifecycle::schedule(ctx, node.guid, ObjectAction::RitualAura(player), 0);
    }
}

pub(super) fn advance(ctx: &ReducerContext, pedestal: &GameObject, mut ritual: Ritual) {
    if let Some(&(entry, delay)) = SETUP.get(usize::from(ritual.step)) {
        if let Some(node) = nearby(ctx, pedestal, entry) {
            raise(ctx, node, ritual.player);
        }
        ritual.step += 1;
        lifecycle::schedule(
            ctx,
            pedestal.guid,
            ObjectAction::Dreadsteed(ritual),
            delay * 1000 + 1,
        );
        return;
    }
    if ritual.step == 3 {
        ritual.step += 1;
        for i in 1..=18 {
            let angle = i as f32 * std::f32::consts::TAU / 18.0 + 0.2;
            let flame = super::script::ObjectSummon {
                entry: 179681,
                seconds: 480,
                x_bits: (pedestal.x + 56.7 * angle.cos()).to_bits(),
                y_bits: (pedestal.y + 56.7 * angle.sin()).to_bits(),
                z_bits: (-29.8f32).to_bits(),
                orientation_bits: 0,
            };
            if let Ok(object) = flame.place_rotated(ctx, pedestal.guid, [0.0; 4]) {
                ritual.flames.push(object.guid);
            }
        }
        if let Some(circle) = nearby(ctx, pedestal, 179668) {
            super::respawn(ctx, circle);
        }
    }
    defend(ctx, pedestal, ritual);
}

#[test]
fn jeevee_sets_the_bell_wheel_and_candle_before_the_circle_opens() {
    let mut elapsed = 9000;
    let steps = SETUP.map(|(entry, delay)| {
        let at = elapsed;
        elapsed += delay;
        (entry, at)
    });
    assert_eq!(steps, [(179674, 9000), (179672, 14000), (179673, 20000)]);
    assert_eq!(elapsed, 27000);
}

pub(super) fn repair(ctx: &ReducerContext, node: GameObject) {
    let player = nearby(ctx, &node, PEDESTAL)
        .and_then(|go| ctx.db.game_gameobject_ai_timer().go_guid().find(go.guid))
        .and_then(|row| match row.action {
            ObjectAction::Dreadsteed(ritual) => Some(ritual.player),
            _ => None,
        })
        .unwrap_or(0);
    // The pedestal checks this same active marker when picking a node to break.
    raise(ctx, node, player);
}

fn aura(entry: u32) -> Option<(u32, u32)> {
    match entry {
        WHEEL => Some((WHEEL, 23120)),
        CANDLE => Some((CANDLE_AURA, 23226)),
        BELL => Some((BELL, 23117)),
        _ => None,
    }
}

pub(super) fn refresh(ctx: &ReducerContext, node: &GameObject, player: u64) {
    let Some((source, id)) = aura(node.template_entry) else {
        return;
    };
    if node.state != 1 || !super::door_or_button_active(ctx, node.guid) {
        return;
    }
    lifecycle::schedule(ctx, node.guid, ObjectAction::RitualAura(player), 5_000_001);
    let Some(candle) = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((CANDLE_AURA, node.map_id, node.instance_id))
        .next()
    else {
        return;
    };
    let Some(unit) = ctx.db.game_world_entity().guid().find(player).filter(|u| {
        u.is_player() && crate::helpers::in_same_partition(u, node.map_id, node.instance_id)
    }) else {
        return;
    };
    if let Ok(rank) = spell::LoadedSpell::load(ctx, id) {
        spell::cast::object::on_unit(
            ctx,
            if source == CANDLE_AURA { &candle } else { node },
            &rank,
            &unit,
        );
    }
}

const CANDLE_AURA: u32 = 179688;

fn break_delay(count: u8, elapsed: u32, draw: u32) -> u32 {
    match count {
        0..=3 => 35000 + draw % 10001,
        4..=7
            if 390000u32.saturating_sub(elapsed) > u32::from(7 - count) * 41000 + 71000
                && draw % 2 == 1 =>
        {
            70000
        }
        _ => 41000,
    }
}

// WaveSpawn, imps, guards and the delay to the next wave.
const WAVES: [(u8, u8, u32); 23] = [
    (18, 0, 60),
    (2, 1, 11),
    (3, 0, 9),
    (1, 1, 10),
    (3, 0, 28),
    (3, 0, 20),
    (1, 1, 8),
    (2, 0, 19),
    (4, 0, 12),
    (0, 1, 20),
    (1, 0, 23),
    (1, 0, 5),
    (0, 1, 25),
    (3, 0, 28),
    (0, 1, 39),
    (1, 0, 4),
    (0, 1, 20),
    (1, 0, 20),
    (1, 0, 12),
    (1, 1, 50),
    (1, 1, 20),
    (1, 0, 4),
    (1, 0, 8),
];

fn wave(ctx: &ReducerContext, go: &GameObject, ritual: &mut Ritual) {
    let Some(&(imps, guards, delay)) = WAVES.get(usize::from(ritual.wave)) else {
        return;
    };
    for i in 0..imps + guards {
        let index = if ritual.wave == 0 {
            u32::from(i)
        } else {
            ctx.random::<u32>() % 18
        };
        let angle = (index + 1) as f32 * std::f32::consts::TAU / 18.0 + 0.2;
        let entry = if i < imps { 14482 } else { 14483 };
        let location = SummonLocation {
            x: go.x + 63.0 * angle.cos(),
            y: go.y + 63.0 * angle.sin(),
            z: -28.0,
            orientation: angle + std::f32::consts::PI,
            lifetime_ms: 600000,
            despawn: SummonDespawn::TimedOrDead,
        };
        if let Ok(actor) = place_object_summon(ctx, go, entry, location) {
            let movement = crate::creatures::leg::ScriptedMove {
                to: (go.x, go.y, go.z),
                run: entry == 14482 && ritual.wave != 0,
                travel_ms: 0,
                pathfinding: true,
                inform_point: Some(1),
            };
            let _ = movement.start(ctx, actor);
        }
    }
    ritual.wave += 1;
    ritual.next_wave = if usize::from(ritual.wave) == WAVES.len() {
        u32::MAX
    } else {
        ritual.elapsed + delay * 1000
    };
}

fn glyph(ctx: &ReducerContext, go: &GameObject, index: u8) -> Option<GameObject> {
    let spawn = super::gameobject_guid(99774 + u64::from(index));
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((179671u32 - u32::from(index % 3), go.map_id, go.instance_id))
        .find(|g| super::spawn_guid_of(ctx, g) == spawn)
}

fn finish(ctx: &ReducerContext, go: &GameObject, success: bool, flames: &[u64]) {
    for &guid in flames {
        if let Some(flame) = ctx.db.game_gameobject().guid().find(guid) {
            let _ = super::remove_from_script(ctx, &flame);
        }
    }
    if let Some(mut circle) = nearby(ctx, go, 179668) {
        if success {
            circle.state = 1;
            circle.update(ctx);
        } else {
            super::hide(ctx, circle)
        }
    }
    if !success {
        for node in [WHEEL, CANDLE, BELL]
            .into_iter()
            .filter_map(|entry| nearby(ctx, go, entry))
            .chain((0..9).filter_map(|i| glyph(ctx, go, i)))
        {
            super::hide(ctx, node);
        }
    }
    for unit in crate::helpers::area_candidates(ctx, go.map_id, go.instance_id, go.x, go.y, 30.0) {
        let at = crate::world::position(ctx, &unit);
        if matches!(unit.entry, 14482 | 14483) && (at.x - go.x).hypot(at.y - go.y) < 30.0 {
            if success && !unit.dead {
                crate::encounter::dungeons::dialogue::say_by_guid(ctx, unit.guid, 9768);
            }
            crate::creatures::despawn_creature_entity(ctx, unit.guid);
        }
    }
}

fn defend(ctx: &ReducerContext, go: &GameObject, mut ritual: Ritual) {
    if ritual.elapsed == ritual.next_wave {
        wave(ctx, go, &mut ritual);
    }
    let mut up: Vec<_> = [WHEEL, CANDLE, BELL]
        .into_iter()
        .filter_map(|entry| nearby(ctx, go, entry))
        .filter(|node| !node.despawned && super::door_or_button_active(ctx, node.guid))
        .collect();
    if ritual.elapsed == ritual.next_glyph {
        if ritual.glyph < 9 {
            if let Some(rune) = glyph(ctx, go, ritual.glyph) {
                let guid = rune.guid;
                super::respawn(ctx, rune);
                if ritual.glyph == 8 {
                    crate::native::object::custom_anim(ctx, guid, 0);
                }
            }
            ritual.glyph += 1;
        }
        if ritual.glyph == 9 && up.len() == 3 {
            finish(ctx, go, true, &ritual.flames);
            lifecycle::schedule(
                ctx,
                go.guid,
                ObjectAction::Finale(Finale::Waiting),
                u64::MAX,
            );
            return;
        }
        ritual.next_glyph += if ritual.glyph == 9 { 20000 } else { 45000 };
    }
    if ritual.elapsed == ritual.next_break {
        if up.len() < 2 {
            finish(ctx, go, false, &ritual.flames);
            return;
        }
        let mut broken = up.swap_remove(ctx.random::<u32>() as usize % up.len());
        lifecycle::cancel(ctx, broken.guid);
        super::clear_activation(
            ctx,
            &mut broken,
            lyracore_shared::constants::go_type::BUTTON,
        );
        broken.update(ctx);
        ritual.next_break += break_delay(ritual.breaks, ritual.elapsed, ctx.random());
        ritual.breaks = ritual.breaks.saturating_add(1);
    }
    let next = ritual
        .next_glyph
        .min(ritual.next_wave)
        .min(ritual.next_break);
    let delay = u64::from(next - ritual.elapsed) * 1000 + 1;
    ritual.elapsed = next;
    lifecycle::schedule(ctx, go.guid, ObjectAction::Dreadsteed(ritual), delay);
}

#[test]
fn repaired_nodes_refresh_the_ritual_player_from_their_actual_caster() {
    assert_eq!(aura(WHEEL), Some((179672, 23120)));
    assert_eq!(aura(CANDLE), Some((179688, 23226)));
    assert_eq!(aura(BELL), Some((179674, 23117)));
    assert_eq!(aura(PEDESTAL), None);
    assert_eq!(break_delay(4, 170000, 1), 70000);
    assert_eq!(break_delay(4, 210000, 1), 41000);
}

// The pedestal owns the phase, even when the circle or portal is missing.
#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finale {
    Waiting,
    Horse,
    ClosePortal,
    Lord,
    Hostile(u64),
    Finished,
}

fn second_part(action: &ObjectAction) -> Option<Finale> {
    matches!(action, ObjectAction::Finale(Finale::Waiting)).then_some(Finale::Horse)
}

fn portal(ctx: &ReducerContext, pedestal: &GameObject) -> Option<GameObject> {
    nearby(ctx, pedestal, 179681).filter(|go| {
        (go.x - pedestal.x)
            .hypot(go.y - pedestal.y)
            .hypot(go.z - pedestal.z)
            < 10.0 + 2.0 * 0.389
    })
}

pub(crate) fn summon(ctx: &ReducerContext, target: u64) {
    let objects = ctx.db.game_gameobject();
    let Some(focus) = objects
        .guid()
        .find(target)
        .filter(|go| go.map_id == 429 && !go.despawned)
    else {
        return;
    };
    let Some(pedestal) = super::nearest_object(
        objects
            .by_template_scope()
            .filter((PEDESTAL, focus.map_id, focus.instance_id))
            .filter(|go| !go.despawned),
        [focus.x, focus.y, focus.z],
        10.,
    ) else {
        return;
    };
    let Some(stage) = ctx
        .db
        .game_gameobject_ai_timer()
        .go_guid()
        .find(pedestal.guid)
        .and_then(|row| second_part(&row.action))
    else {
        return;
    };
    lifecycle::schedule(ctx, pedestal.guid, ObjectAction::Finale(stage), 8_000_001);
    if let Some(circle) = nearby(ctx, &pedestal, 179668) {
        let circle_guid = circle.guid;
        super::respawn(ctx, circle);
        lifecycle::schedule(ctx, circle_guid, ObjectAction::Despawn, 1_000_000);
    }
    if let Some(portal) = portal(ctx, &pedestal) {
        super::respawn(ctx, portal);
    }
}

pub(super) fn finale(ctx: &ReducerContext, pedestal: &GameObject, stage: Finale) {
    use Finale::*;
    let spawn = |entry, x, y, orientation| {
        place_object_summon(
            ctx,
            pedestal,
            entry,
            SummonLocation {
                x,
                y,
                z: -29.4525,
                orientation,
                lifetime_ms: 0,
                despawn: SummonDespawn::WithCorpse,
            },
        )
    };
    let (next, delay) = match stage {
        Horse => {
            let _ = spawn(14502, -39.0447, 812.591, 1.39626);
            (ClosePortal, 2_000_000)
        }
        ClosePortal => {
            if let Some(go) = portal(ctx, pedestal) {
                super::hide(ctx, go);
            }
            (Lord, 8_000_001)
        }
        Lord => match spawn(14506, -39.5763, 812.786, 2.26893) {
            Ok(guid) => {
                crate::encounter::dungeons::dialogue::say_by_guid(ctx, guid, 9727);
                (Hostile(guid), 5_000_000)
            }
            Err(_) => (Finished, u64::MAX),
        },
        Hostile(guid) => {
            use crate::creatures::{
                eventai::RelayFlagOperation, presentation::apply_relay_unit_flags,
            };
            let _ = apply_relay_unit_flags(ctx, guid, 0x100, RelayFlagOperation::Remove);
            (Finished, u64::MAX)
        }
        Waiting | Finished => return,
    };
    lifecycle::schedule(ctx, pedestal.guid, ObjectAction::Finale(next), delay);
}

#[test]
fn dreadsteed_second_part_consumes_only_the_waiting_phase() {
    use Finale::*;
    assert_eq!(second_part(&ObjectAction::Finale(Waiting)), Some(Horse));
    for step in [Horse, ClosePortal, Lord, Hostile(5), Finished] {
        assert_eq!(second_part(&ObjectAction::Finale(step)), None);
    }
    assert_eq!(second_part(&ObjectAction::RitualAura(4)), None);
}
