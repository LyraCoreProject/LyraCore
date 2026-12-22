//! Desolace's Ghost Magnet and Magrami Spectres (vmangos desolace.cpp).
//! Creature spell list 115600 owns Curse of the Fallen Magram.
use super::{
    ai,
    eventai::mobility::{game_creature_ai_summon_origin, place_object_summon, SummonDespawn},
    leg::ScriptedMove,
    tick::CreaturePathPoint,
    SummonLocation, TickScope,
};
use crate::{
    combat::reach::bounding_radius, game_gameobject, game_world_entity,
    gameobject::script::ObjectSummon, nav, spell, terrain, time, world, GameObject, WorldEntity,
};
use lyracore_shared::constants::speeds;
use spacetimedb::{log, rand::Rng, table, ReducerContext, Table};

const MAGNET: u32 = 177746;
const FIELD: u32 = 177749;
const SPECTRE: u32 = 11560;
const BLUE: u32 = 17327;
const GREEN: u32 = 18951;
const HOSTILE: u32 = 16;
const CONTACT: u32 = 2;
const OBJECT_RADIUS: f32 = 0.389;
const LIFETIME: u32 = 120_000;

#[derive(spacetimedb::SpacetimeType)]
pub struct SpectreReplacement {
    pub corpse: u64,
    pub due: u64,
}

#[table(
    accessor = game_ghost_magnet,
    name = "volatile_game_ghost_magnet",
    index(accessor = by_due, btree(columns = [due])),
)]
pub struct GhostMagnet {
    #[primary_key]
    pub guid: u64,
    pub instance_id: u64,
    pub due: u64,
    pub expires: u64,
    pub next_spawn: u64,
    pub remaining: u8,
    pub replacements: Vec<SpectreReplacement>,
}
crate::outside_table_catalog!(game_ghost_magnet);

impl GhostMagnet {
    fn new(guid: u64, instance_id: u64, now: u64) -> Self {
        Self {
            guid,
            instance_id,
            due: now + 5000,
            expires: now + u64::from(LIFETIME),
            next_spawn: now + 5000,
            remaining: 8,
            replacements: Vec::new(),
        }
    }

    fn schedule_replacement(&mut self, corpse: u64, now: u64) {
        let due = now + 20_000;
        if due < self.expires {
            self.replacements.push(SpectreReplacement { corpse, due });
            self.due = self.due.min(due);
        }
    }

    fn advance(
        &mut self,
        now: u64,
        delay: impl FnOnce() -> u64,
        mut corpse_present: impl FnMut(u64) -> bool,
    ) -> usize {
        if now >= self.expires {
            return 0;
        }
        let mut count = 0;
        if now >= self.next_spawn && self.remaining > 0 {
            self.remaining -= 1;
            count += 1;
            self.next_spawn = if self.remaining == 0 {
                self.expires
            } else {
                now + delay()
            };
        }
        self.due = self.expires.min(self.next_spawn);
        self.replacements.retain(|replacement| {
            if replacement.due > now {
                self.due = self.due.min(replacement.due);
                true
            } else {
                count += usize::from(corpse_present(replacement.corpse));
                false
            }
        });
        count
    }
}

fn nearby_field(ctx: &ReducerContext, magnet: &GameObject) -> bool {
    let range = 30.0 + 2.0 * OBJECT_RADIUS;
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((FIELD, magnet.map_id, magnet.instance_id))
        .any(|go| {
            !go.despawned
                && (go.x - magnet.x).powi(2) + (go.y - magnet.y).powi(2) + (go.z - magnet.z).powi(2)
                    < range.powi(2)
        })
}

pub(crate) fn created(ctx: &ReducerContext, go: &GameObject) {
    if go.template_entry != MAGNET || go.despawned || nearby_field(ctx, go) {
        return;
    }
    let field = ObjectSummon {
        entry: FIELD,
        seconds: LIFETIME / 1000,
        x_bits: 0,
        y_bits: 0,
        z_bits: 0,
        orientation_bits: 0,
    };
    if let Err(e) = field.place(ctx, go.guid) {
        log::warn!("Ghost Magnet {} could not create its field: {e}", go.guid);
        return;
    }
    ctx.db
        .game_ghost_magnet()
        .insert(GhostMagnet::new(go.guid, go.instance_id, time::now_ms(ctx)));
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry != SPECTRE {
        return;
    }
    let Some(origin) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(death.creature_guid)
    else {
        return;
    };
    let magnets = ctx.db.game_ghost_magnet();
    if let Some(mut row) = magnets.guid().find(origin.summoner_guid) {
        row.schedule_replacement(death.creature_guid, time::now_ms(ctx));
        magnets.guid().update(row);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let magnets = ctx.db.game_ghost_magnet();
    let due: Vec<_> = magnets
        .by_due()
        .filter(..=now)
        .filter(|row| scope.owns(row.guid, row.instance_id))
        .collect();
    for mut row in due {
        let Some(go) = ctx.db.game_gameobject().guid().find(row.guid).filter(|go| {
            now < row.expires
                && go.template_entry == MAGNET
                && go.instance_id == row.instance_id
                && !go.despawned
        }) else {
            magnets.guid().delete(row.guid);
            continue;
        };
        let count = row.advance(
            now,
            || ctx.rng().gen_range(3000..=8000),
            |guid| {
                ctx.db
                    .game_world_entity()
                    .guid()
                    .find(guid)
                    .is_some_and(|unit| unit.dead && unit.entry == SPECTRE)
            },
        );
        magnets.guid().update(row);
        for _ in 0..count {
            if let Err(e) = summon(ctx, &go) {
                log::warn!("Ghost Magnet {} could not summon a Spectre: {e}", go.guid);
            }
        }
    }
}

type Point = (f32, f32, f32);

fn spawn_point(ctx: &ReducerContext, go: &GameObject) -> Point {
    let start = (go.x, go.y, go.z);
    let (x, y) = ai::wander_point(go.x, go.y, ctx.random(), ctx.random(), 40.0);
    let z = terrain::snap_z(ctx, go.map_id, go.instance_id, x, y, go.z);
    let route = nav::route_path(ctx, go.map_id, go.instance_id, start, (x, y, z), 0.0);
    match route.step.status {
        nav::RouteStatus::Complete | nav::RouteStatus::Direct => (x, y, z),
        nav::RouteStatus::Partial | nav::RouteStatus::Blocked => start,
    }
}

fn contact((x, y, z): Point, (sx, sy, sz): Point, radius: f32) -> Point {
    let distance = (sx - x).hypot(sy - y);
    let reach = 1.0 + OBJECT_RADIUS + radius;
    if distance < reach {
        return (sx, sy, sz);
    }
    (
        x + (sx - x) * reach / distance,
        y + (sy - y) * reach / distance,
        z,
    )
}

fn summon(ctx: &ReducerContext, go: &GameObject) -> Result<(), String> {
    let (x, y, z) = spawn_point(ctx, go);
    let guid = place_object_summon(
        ctx,
        go,
        SPECTRE,
        SummonLocation {
            x,
            y,
            z,
            orientation: 0.0,
            lifetime_ms: LIFETIME,
            despawn: SummonDespawn::TimedOrDead,
        },
    )?;
    let unit = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .ok_or("missing Spectre")?;
    let at = world::position(ctx, &unit);
    let (x, y, z) = contact(
        (go.x, go.y, go.z),
        (at.x, at.y, at.z),
        bounding_radius(ctx, &unit),
    );
    let z = terrain::snap_z(ctx, go.map_id, go.instance_id, x, y, z);
    let origins = ctx.db.game_creature_ai_summon_origin();
    let mut origin = origins
        .creature_guid()
        .find(guid)
        .ok_or("missing Spectre origin")?;
    origin.home = Some(CreaturePathPoint { x, y, z });
    origins.creature_guid().update(origin);
    if !spell::has_aura(ctx, guid, BLUE) {
        spell::apply_spell_auras(ctx, BLUE, guid, unit.level as u8, 1);
    }
    // ScriptedMove uses the standard walk speed. Template 11560 walks at 2/3 speed.
    let distance = (x - at.x).hypot(y - at.y).hypot(z - at.z);
    ScriptedMove {
        to: (x, y, z),
        run: false,
        travel_ms: (distance * 1500.0 / speeds::WALK).ceil() as u32,
        pathfinding: true,
        inform_point: Some(CONTACT),
    }
    .start(ctx, guid)
}

fn activates(unit: &WorldEntity, point: Option<u32>) -> bool {
    unit.entry == SPECTRE && !unit.dead && matches!(point, None | Some(CONTACT))
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if activates(unit, Some(point)) {
        turn_green(ctx, unit);
    }
}

pub(super) fn reached_home(ctx: &ReducerContext, guid: u64) {
    if let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|unit| activates(unit, None))
    {
        turn_green(ctx, &unit);
    }
}

fn turn_green(ctx: &ReducerContext, unit: &WorldEntity) {
    spell::strip_spell_auras(ctx, unit.guid, &[BLUE]);
    if !spell::has_aura(ctx, unit.guid, GREEN) {
        spell::apply_spell_auras(ctx, GREEN, unit.guid, unit.level as u8, 1);
    }
    if let Some(mut fresh) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(unit.guid)
        .filter(|u| u.faction_template != HOSTILE)
    {
        fresh.faction_template = HOSTILE;
        fresh.update(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_living_spectre_turns_green_at_point_two_or_home() {
        let mut unit = crate::helpers::tests::entity(1, 0, 7, 341, 341);
        unit.entry = 11560;
        assert!(!activates(&unit, Some(1)));
        assert!(activates(&unit, Some(2)));
        assert!(activates(&unit, None));
        unit.dead = true;
        assert!(!activates(&unit, Some(2)));
        unit.dead = false;
        unit.entry = 11561;
        assert!(!activates(&unit, None));
    }

    #[test]
    fn eight_timed_spectres_then_only_replacements_until_expiry() {
        let mut magnet = GhostMagnet::new(1, 0, 100);
        assert_eq!(
            magnet.advance(5099, || unreachable!(), |_| unreachable!()),
            0
        );
        for i in 0..8 {
            assert_eq!(
                magnet.advance(5100 + i * 8000, || 8000, |_| unreachable!()),
                1
            );
        }
        assert_eq!(magnet.due, 120100);
        magnet.schedule_replacement(7, 70000);
        magnet.schedule_replacement(8, 100100);
        assert_eq!(magnet.due, 90000);
        assert_eq!(
            magnet.advance(90000, || unreachable!(), |guid| guid == 7),
            1
        );
        assert_eq!(magnet.due, 120100);
        assert_eq!(magnet.advance(120100, || unreachable!(), |_| true), 0);
    }

    #[test]
    fn simultaneous_deaths_do_not_spend_the_regular_spawn_budget() {
        let mut magnet = GhostMagnet::new(1, 0, 0);
        for guid in 1..=3 {
            magnet.schedule_replacement(guid, 5000);
        }
        assert_eq!(magnet.advance(25000, || 3000, |guid| guid != 2), 3);
        assert_eq!(magnet.remaining, 7);
        assert_eq!(magnet.due, 28000);
        assert!(magnet.replacements.is_empty());
    }

    #[test]
    fn contact_stops_one_yard_outside_both_models_without_backtracking() {
        let center = (4.0, 3.0, 2.0);
        let near = (4.0, 3.0, 2.5);
        assert_eq!(contact(center, near, 0.5), near);
        let (x, y, z) = contact(center, (4.0, -10.0, 1.0), 0.5);
        assert_eq!((x, z), (4.0, 2.0));
        assert!((y - 1.111).abs() < 0.0001);
    }
}
