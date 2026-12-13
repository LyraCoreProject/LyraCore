//! Eastern Plaguelands, npc_demetriaAI. The patrol survives combat resets.
use super::{
    eventai::{
        self,
        mobility::{game_creature_ai_summon_expiry, game_creature_ai_summon_origin, SummonDespawn},
        MovementOperation, StartWaypoints,
    },
    patrol::{CreatureFormation, AGGRO_TOGETHER, EVADE_TOGETHER, FORMATION_MOVE},
    tick::game_creature_corpse_timer,
    SummonLocation, TickScope,
};
use crate::{game_melee_attack, game_world_entity, time, world, WorldEntity};
use spacetimedb::{table, ReducerContext, Table};

pub(super) const DEMETRIA: u32 = 12339;
pub(super) const TROOPER: u32 = 12352;
const COUNT: usize = 9;
const RADIUS: f32 = 3.0;
const RESURRECT_MS: u64 = 10000;

#[table(accessor = game_demetria, index(accessor = by_due, btree(columns = [due_ms])))]
pub struct Demetria {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub heading: f32,
    // Preserve empty slots if an individual summon failed.
    pub troopers: Vec<u64>,
}
crate::outside_table_catalog!(game_demetria);

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity, created: bool) {
    if unit.entry != DEMETRIA {
        return;
    }
    crate::spell::cast::resolve::apply_script_auras(ctx, 16592, unit.guid, unit, true);
    let rows = ctx.db.game_demetria();
    let due_ms = time::now_ms(ctx) + RESURRECT_MS;
    if !created {
        if let Some(mut row) = rows.creature_guid().find(unit.guid) {
            row.due_ms = due_ms;
            rows.creature_guid().update(row);
        }
        return;
    }
    rows.insert(Demetria {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        due_ms,
        heading: unit.orientation,
        troopers: Vec::new(),
    });
    eventai::movement::apply(
        ctx,
        unit.guid,
        super::current_definition_revision(ctx, unit.guid),
        MovementOperation::StartWaypoints(StartWaypoints {
            origin: 2,
            entry: DEMETRIA,
            guid: 0,
            point: 0,
            delay_ms: 0,
            repeat: false,
        }),
    );
}

fn nearest(
    ctx: &ReducerContext,
    leader: &WorldEntity,
    dead: bool,
    radius: f32,
) -> Option<WorldEntity> {
    let at = world::position(ctx, leader);
    let reach = radius + crate::combat::reach::bounding_radius(ctx, leader);
    // The reference searches all troopers, including those from another patrol.
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(TROOPER)
        .filter(|u| {
            u.dead == dead
                && crate::helpers::in_same_partition(u, leader.map_id, leader.instance_id)
        })
        .filter_map(|u| {
            let distance = at.dist_sq(&world::position(ctx, &u)).sqrt()
                - crate::combat::reach::bounding_radius(ctx, &u);
            (distance < reach).then_some((u, distance))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(u, _)| u)
}

fn bearing(index: usize) -> f32 {
    (index + 1) as f32 * std::f32::consts::TAU / COUNT as f32
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) -> bool {
    // WaypointManager loads template point N into path[N - 1].
    if unit.entry != DEMETRIA || unit.dead || !matches!(point, 1 | 100) {
        return false;
    }
    let rows = ctx.db.game_demetria();
    let Some(mut row) = rows.creature_guid().find(unit.guid) else {
        return false;
    };
    if point == 100 || nearest(ctx, unit, false, 60.0).is_some() {
        super::despawn_creature_entity(ctx, unit.guid);
        return true;
    }
    row.heading = unit.orientation;
    row.troopers = Vec::with_capacity(COUNT);
    for index in 0..COUNT {
        let (sin, cos) = bearing(index).sin_cos();
        let location = SummonLocation {
            x: unit.x + RADIUS * cos,
            y: unit.y + RADIUS * sin,
            z: unit.z,
            orientation: unit.orientation,
            lifetime_ms: 0,
            despawn: SummonDespawn::Manual,
        };
        let guid =
            super::place_temporary_summon(ctx, unit, TROOPER, location).unwrap_or_else(|err| {
                spacetimedb::log::warn!("Demetria {} could not summon trooper: {err}", unit.guid);
                0
            });
        row.troopers.push(guid);
    }
    rows.creature_guid().update(row);
    true
}

fn summoner(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    ctx.db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)
        .map(|row| row.summoner_guid)
}

impl Demetria {
    fn slot(&self, guid: u64) -> Option<CreatureFormation> {
        let (distance, angle) = if guid == self.creature_guid {
            (0.0, 0.0)
        } else {
            let index = self.troopers.iter().position(|&id| id != 0 && id == guid)?;
            (RADIUS, bearing(index) - self.heading)
        };
        Some(CreatureFormation {
            source_guid: guid,
            leader_guid: self.creature_guid,
            distance,
            angle,
            options: FORMATION_MOVE | AGGRO_TOGETHER | EVADE_TOGETHER,
            respawn_in_formation: false,
        })
    }
}

pub(super) fn squad(
    ctx: &ReducerContext,
    guid: u64,
    entry: u32,
) -> Option<(CreatureFormation, Vec<u64>)> {
    let leader = match entry {
        DEMETRIA => guid,
        TROOPER => summoner(ctx, guid)?,
        _ => return None,
    };
    let row = ctx.db.game_demetria().creature_guid().find(leader)?;
    let slot = row.slot(guid)?;
    let mut members = row.troopers;
    members.push(leader);
    Some((slot, members))
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_demetria();
    let Some(row) = rows.creature_guid().find(guid) else {
        return;
    };
    rows.creature_guid().delete(guid);
    for id in row.troopers {
        if id != 0 && summoner(ctx, id) == Some(guid) {
            super::despawn_creature_entity(ctx, id);
        }
    }
}

fn stand(unit: &mut WorldEntity) {
    use lyracore_shared::constants::{unit_dynamic_flags, unit_flags};
    unit.dead = false;
    unit.health = unit.max_health;
    unit.power = unit.max_power;
    unit.money = 0;
    unit.skinned = false;
    unit.unit_bytes_1 &= !0xff;
    unit.unit_flags &= !unit_flags::NOT_SELECTABLE;
    unit.dynamic_flags &= !(unit_dynamic_flags::LOOTABLE | unit_dynamic_flags::TAPPED);
}

fn revive(ctx: &ReducerContext, mut unit: WorldEntity, leader: u64) {
    let guid = unit.guid;
    crate::loot::reap_corpse_loot_family(ctx, guid);
    crate::loot::tag::clear(ctx, guid);
    ctx.db
        .game_creature_corpse_timer()
        .creature_guid()
        .delete(guid);
    // A manual summon's first lifetime check after death switches it to corpse decay.
    let expiries = ctx.db.game_creature_ai_summon_expiry();
    if let Some(mut expiry) = expiries.creature_guid().find(guid) {
        if expiry.despawn == SummonDespawn::Corpse {
            expiry.despawn = SummonDespawn::Manual;
            expiry.remaining_ms = 0;
            expiries.scheduled_id().update(expiry);
        }
    }
    stand(&mut unit);
    let unit = unit.update(ctx);
    crate::hooks::fire_on_creature_spawn(
        ctx,
        &crate::hooks::CreatureSpawnPayload {
            guid,
            entry: TROOPER,
            x: unit.x,
            y: unit.y,
            z: unit.z,
        },
    );
    crate::native::spell::send_spell_go(ctx, guid, 20770, guid);
    if let Some(attack) = ctx.db.game_melee_attack().attacker_guid().find(leader) {
        crate::combat::arm_creature_engagement(ctx, guid, attack.target_guid, true);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_demetria();
    let due: Vec<_> = rows
        .by_due()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        let Some(unit) = crate::pass::unit(ctx, row.creature_guid)
            .filter(|u| u.entry == DEMETRIA && !u.dead && u.instance_id == row.instance_id)
        else {
            forget(ctx, row.creature_guid);
            continue;
        };
        // A missed check stays due, even outside combat.
        if let Some(dead) = nearest(ctx, &unit, true, 40.0) {
            row.due_ms = now + RESURRECT_MS;
            rows.creature_guid().update(row);
            revive(ctx, dead, unit.guid);
        }
    }
}

#[test]
fn demetria_keeps_nine_relative_slots_and_groups_only_her_own_troopers() {
    use super::cycle::{formation_slot, Point};
    let mut row = Demetria {
        creature_guid: 42,
        instance_id: 0,
        due_ms: 0,
        heading: 1.0873,
        troopers: (1..=9).collect(),
    };
    let center = Point {
        x: 0.0,
        y: 0.0,
        z: 1.0,
    };
    for id in 1..=9 {
        let slot = row.slot(id).unwrap();
        assert_eq!(
            slot.options,
            FORMATION_MOVE | AGGRO_TOGETHER | EVADE_TOGETHER
        );
        let at = formation_slot(center, row.heading, slot.distance, slot.angle);
        let (sin, cos) = (id as f32 * 40.0).to_radians().sin_cos();
        assert!((at.x - cos * 3.0).abs() < 0.00001);
        assert!((at.y - sin * 3.0).abs() < 0.00001);
    }
    row.troopers[1] = 0;
    assert!(row.slot(0).is_none() && row.slot(2).is_none());
    assert!(row.slot(10).is_none());
    let peers = row
        .slot(3)
        .unwrap()
        .ordered_peers(row.troopers.into_iter().filter(|id| *id != 0));
    assert_eq!(peers, [1, 4, 5, 6, 7, 8, 9, 42]);
}

#[test]
fn a_resurrected_trooper_stands_at_its_corpse_with_full_health_and_no_loot() {
    use lyracore_shared::constants::{unit_dynamic_flags, unit_flags};
    let mut unit = crate::helpers::tests::entity(1, 0, 0, 341, 341);
    unit.entry = TROOPER;
    unit.x = 42.0;
    unit.dead = true;
    unit.health = 0;
    unit.max_health = 3000;
    unit.unit_flags = unit_flags::NOT_SELECTABLE;
    unit.dynamic_flags = unit_dynamic_flags::LOOTABLE | unit_dynamic_flags::TAPPED;
    unit.unit_bytes_1 = 0x0107;
    unit.money = 7;
    stand(&mut unit);
    assert!(!unit.dead);
    assert_eq!(unit.health, 3000);
    assert_eq!(unit.x.to_bits(), 42.0f32.to_bits());
    assert_eq!(unit.unit_bytes_1, 0x0100);
    assert_eq!((unit.unit_flags, unit.dynamic_flags, unit.money), (0, 0, 0));
}
