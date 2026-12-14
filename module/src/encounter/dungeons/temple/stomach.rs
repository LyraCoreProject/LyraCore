//! boss_cthun.cpp, phase two. The body owns grab deadlines and the two
//! flesh tentacles. Each swallowed player has an independent acid clock.
use super::*;
use lyracore_shared::constants::unit_flags::{NOT_SELECTABLE, SPAWNING};

const MOUTH: u32 = 26332;
const SHELL: u32 = 26156;
const WEAK: u32 = 26235;
const PORT: [f32; 4] = [-8562., 2037., -96., 5.05];
const GRAB_MS: u64 = 3250;

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Body {
    emerging_until: u64,
    weak_until: u64,
    next_grab: u64,
    grabbed: u64,
    port_at: u64,
}

impl Body {
    fn protected(now: u64) -> Self {
        Self {
            emerging_until: 0,
            weak_until: 0,
            next_grab: now + 18_000 - GRAB_MS,
            grabbed: 0,
            port_at: 0,
        }
    }

    fn grab(&mut self, now: u64, player: u64) {
        self.next_grab = now + 10_000;
        self.grabbed = player;
        self.port_at = now + GRAB_MS;
    }

    fn take_passenger(&mut self, now: u64) -> Option<u64> {
        (self.grabbed != 0 && now > self.port_at).then(|| std::mem::take(&mut self.grabbed))
    }

    fn release(&mut self, ctx: &ReducerContext) {
        if self.grabbed != 0 {
            spell::strip_spell_auras(ctx, std::mem::take(&mut self.grabbed), &[MOUTH]);
        }
    }
}

pub(super) fn reset(ctx: &ReducerContext, boss: &WorldEntity) {
    if boss.dead
        || ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(EYE)
            .any(|u| u.map_id == AQ && u.instance_id == boss.instance_id && !u.dead)
    {
        return;
    }
    let p = world::position(ctx, boss);
    let eye = SummonLocation {
        x: p.x,
        y: p.y,
        z: p.z,
        orientation: 3.44,
        lifetime_ms: 4000,
        despawn: mobility::SummonDespawn::CorpseTimed,
    };
    if place_temporary_summon(ctx, boss, EYE, eye).is_ok() {
        spell::strip_spell_auras(ctx, boss.guid, &[WEAK, 26232]);
        let _ = apply_relay_unit_flags(
            ctx,
            boss.guid,
            NOT_SELECTABLE | SPAWNING,
            RelayFlagOperation::Add,
        );
        let _ = spell::cast_triggered(ctx, boss.guid, SHELL, boss.level as u8, boss.guid);
    }
}

pub(super) fn begin(ctx: &ReducerContext, instance: u64) {
    let Some(boss) = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(CTHUN_ENTRY)
        .find(|u| u.map_id == AQ && u.instance_id == instance && !u.dead)
    else {
        return;
    };
    let rows = ctx.db.game_temple_fight();
    if rows.creature_guid().find(boss.guid).is_none() {
        rows.insert(TempleFight {
            creature_guid: boss.guid,
            instance_id: instance,
            due_ms: time::now_ms(ctx) + 4000,
            phase: TemplePhase::Emerge,
            images: vec![],
        });
    }
}

fn carapace(ctx: &ReducerContext, boss: &WorldEntity, row: &mut TempleFight) {
    for [x, y, z, orientation] in [[-8571., 1990., -98., 1.22], [-8525., 1994., -98., 2.12]] {
        if let Ok(guid) = place_temporary_summon(
            ctx,
            boss,
            15802,
            SummonLocation {
                x,
                y,
                z,
                orientation,
                lifetime_ms: 1500,
                despawn: mobility::SummonDespawn::CorpseTimed,
            },
        ) {
            row.images.push(guid);
        }
    }
    let _ = spell::cast_triggered(ctx, boss.guid, SHELL, boss.level as u8, boss.guid);
}

#[derive(Debug, PartialEq, Eq)]
enum Occupant {
    Outside,
    Protected,
    Lethal(u32),
    Clear,
}

fn occupant(
    inside: bool,
    dead: bool,
    protected: bool,
    health: u32,
    engaged: bool,
) -> Option<Occupant> {
    if !inside {
        return (!dead && !protected && engaged).then_some(Occupant::Outside);
    }
    Some(if protected {
        Occupant::Protected
    } else if dead {
        Occupant::Clear
    } else {
        Occupant::Lethal(health)
    })
}

// CheckIfAllDead runs after the port, including during the weakened phase.
// Capture the entire roster before inflicting any self-damage.
fn survivors(ctx: &ReducerContext, instance: u64) -> Option<Vec<WorldEntity>> {
    let rows = ctx.db.game_cthun_exit();
    let mut outside = Vec::new();
    let mut inside = Vec::new();
    let mut protected = false;
    for p in ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((AQ, instance))
        .filter(|p| p.is_player())
    {
        let swallowed = rows
            .character_guid()
            .find(p.guid)
            .is_some_and(|r| r.instance_id == instance);
        let excluded = if swallowed {
            p.godmode || attacks::damage_threshold(ctx, &p) != 0
        } else {
            crate::auth::is_game_master(ctx, p.guid)
        };
        match occupant(swallowed, p.dead, excluded, p.health, p.in_combat()) {
            Some(Occupant::Outside) => outside.push(p),
            Some(Occupant::Protected) => protected = true,
            Some(Occupant::Clear) => inside.push((p.guid, 0)),
            Some(Occupant::Lethal(health)) => inside.push((p.guid, health)),
            None => {}
        }
    }
    if !outside.is_empty() {
        return Some(outside);
    }
    for (guid, health) in inside {
        rows.character_guid().delete(guid);
        if health != 0 {
            attacks::apply_hit(
                ctx,
                guid,
                guid,
                attacks::final_damage(ctx, guid, health),
                attacks::Hit::spell(attacks::HitSource::SplitDamage, 0, false),
            );
        }
        spell::strip_spell_auras(ctx, guid, &[DIGESTIVE_ACID]);
    }
    protected.then_some(outside)
}

fn swallow(ctx: &ReducerContext, boss: &WorldEntity, player: u64, now: u64) {
    if !ctx
        .db
        .game_world_entity()
        .guid()
        .find(player)
        .is_some_and(|p| p.is_player() && p.map_id == AQ && p.instance_id == boss.instance_id)
    {
        return;
    }
    let moved = world::leap(ctx, player, AQ, boss.instance_id, PORT).is_ok();
    spell::strip_spell_auras(ctx, player, &[MOUTH]);
    if moved {
        let rows = ctx.db.game_cthun_exit();
        rows.character_guid().delete(player);
        rows.insert(CthunExit {
            character_guid: player,
            instance_id: boss.instance_id,
            outside_since_ms: None,
            did_knockback: false,
            acid_due_ms: now + 5000,
            entered_ms: now,
        });
        let _ = spell::cast_triggered(ctx, boss.guid, DIGESTIVE_ACID, boss.level as u8, player);
    }
}

pub(super) fn clear(ctx: &ReducerContext, mut body: Body, instance: u64) {
    body.release(ctx);
    let rows = ctx.db.game_cthun_exit();
    for guid in crate::instance::players_in(ctx, AQ, instance) {
        if rows.character_guid().delete(guid) {
            spell::strip_spell_auras(ctx, guid, &[DIGESTIVE_ACID]);
        }
    }
}

pub(super) fn advance(ctx: &ReducerContext, boss: &WorldEntity, mut row: TempleFight, now: u64) {
    let mut body = match row.phase {
        TemplePhase::Emerge => {
            let mut body = Body::protected(now);
            body.emerging_until = now + 8000;
            carapace(ctx, boss, &mut row);
            let _ =
                apply_relay_unit_flags(ctx, boss.guid, NOT_SELECTABLE, RelayFlagOperation::Remove);
            let _ = spell::cast_triggered(ctx, boss.guid, 26232, boss.level as u8, boss.guid);
            body
        }
        TemplePhase::Body(body) => body,
        _ => return,
    };
    if body.emerging_until != 0 && now > body.emerging_until {
        body.emerging_until = 0;
        let _ = apply_relay_unit_flags(ctx, boss.guid, SPAWNING, RelayFlagOperation::Remove);
        eventai::start_zone_combat(ctx, boss.guid);
    }
    if body.emerging_until == 0 {
        row.images.retain(|guid| {
            ctx.db
                .game_world_entity()
                .guid()
                .find(*guid)
                .is_some_and(|u| !u.dead)
        });
        if body.weak_until != 0 {
            if now > body.weak_until {
                body = Body::protected(now);
                carapace(ctx, boss, &mut row);
                spell::strip_spell_auras(ctx, boss.guid, &[WEAK]);
            }
        } else if row.images.is_empty() {
            body.release(ctx);
            body.weak_until = now + 45000;
            let _ = spell::cast_triggered(ctx, boss.guid, WEAK, boss.level as u8, boss.guid);
            spell::strip_spell_auras(ctx, boss.guid, &[SHELL]);
        } else if let Some(guid) = body.take_passenger(now) {
            swallow(ctx, boss, guid, now);
        }
        let Some(players) = survivors(ctx, row.instance_id) else {
            forget(ctx, boss.guid);
            attacks::swing::evade_one(ctx, boss.guid);
            return;
        };
        if body.weak_until == 0 && now > body.next_grab {
            let chosen = players.get(ctx.random::<u32>() as usize % players.len().max(1));
            if let Some(p) = chosen {
                spell::interrupt_cast(ctx, p.guid);
                spell::break_channel(ctx, p.guid);
                let mut request = spell::CastRequest::new(p.guid, MOUTH, p.level as u8, p.guid);
                request.original_caster = Some(boss.guid);
                let _ = spell::cast::resolve::cast_trigger_request(ctx, &request);
            }
            body.grab(now, chosen.map_or(0, |p| p.guid));
        }
    }
    row.phase = TemplePhase::Body(body);
    row.due_ms = now + 1;
    let rows = ctx.db.game_temple_fight();
    if rows.creature_guid().find(boss.guid).is_some() {
        rows.creature_guid().update(row);
    }
}

#[test]
fn stomach_grab_has_a_separate_port_deadline_and_ten_second_cadence() {
    let mut body = Body::protected(100);
    assert_eq!(body.next_grab, 14850);
    body.grab(14851, 88);
    assert_eq!(body.take_passenger(18101), None);
    assert_eq!(body.take_passenger(18102), Some(88));
    assert_eq!(body.take_passenger(18103), None);
    assert_eq!(body.next_grab, 24851);
    body.grab(24852, 0);
    assert_eq!(body.take_passenger(30000), None);
}

#[test]
fn cthun_wipe_excludes_protected_occupants_and_requires_no_outside_fighter() {
    use Occupant::*;
    assert_eq!(occupant(false, false, false, 400, true), Some(Outside));
    assert_eq!(occupant(false, false, false, 400, false), None);
    assert_eq!(occupant(false, true, false, 0, true), None);
    assert_eq!(occupant(false, false, true, 400, true), None);
    assert_eq!(occupant(true, false, true, 400, true), Some(Protected));
    assert_eq!(occupant(true, false, false, 400, false), Some(Lethal(400)));
    assert_eq!(occupant(true, true, false, 0, false), Some(Clear));
}
