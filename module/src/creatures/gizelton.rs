//! Gizelton Caravan and Bodyguard for Hire, vmangos d9173eca desolace.cpp.
//! Cork owns both legs. Only the accepting player gates ambushes and credit.
use super::{
    eventai::{
        mobility::{game_creature_ai_summon_origin, SummonDespawn},
        RelayFlagOperation::{Add, Remove},
    },
    leg::ScriptedMove,
    patrol::{self, game_creature_script_waypoint, CreatureFormation},
    presentation::{
        apply_relay_faction, apply_relay_npc_flags, apply_relay_unit_flags, restore_faction,
    },
    tick::game_creature_spline,
    SummonLocation,
};
use crate::{
    combat::reach::bounding_radius, encounter::dungeons::dialogue, game_world_entity, time, world,
    WorldEntity,
};
use lyracore_shared::constants::{npc_flags::QUESTGIVER, unit_flags::IMMUNE_TO_NPC};
use spacetimedb::{rand::Rng, reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

pub(super) const CORK: u32 = 11625;
const RIGGER: u32 = 11626;
const KODO: u32 = 11564;
const BOTTOM: u32 = 5943;
const TOP: u32 = 5821;

#[derive(spacetimedb::SpacetimeType, Clone, Copy)]
pub enum CaravanStage {
    Assemble,
    Travel,
    Camp,
    Announce(u8),
    Depart,
    Ambush,
}

#[table(accessor = game_gizelton_caravan, scheduled(advance_gizelton))]
pub struct Caravan {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub cork: u64,
    pub life: u64,
    pub members: Vec<u64>,
    pub player: Option<u64>,
    pub point: u32,
    pub stage: CaravanStage,
    pub enemies: Vec<u64>,
}
crate::outside_table_catalog!(game_gizelton_caravan);

fn after(ctx: &ReducerContext, ms: u32) -> ScheduleAt {
    time::schedule_time(
        ctx,
        time::now(ctx) + TimeDuration::from_micros(i64::from(ms) * 1000),
    )
}

pub(super) fn spawn(ctx: &ReducerContext, cork: u64) {
    forget(ctx, cork);
    let _ = apply_relay_npc_flags(ctx, cork, QUESTGIVER, Remove);
    ctx.db.game_gizelton_caravan().insert(Caravan {
        scheduled_id: 0,
        scheduled_at: after(ctx, 2000),
        cork,
        life: super::current_life_seq(ctx, cork),
        members: vec![cork],
        player: None,
        point: 0,
        stage: CaravanStage::Assemble,
        enemies: vec![],
    });
}

pub(super) fn forget(ctx: &ReducerContext, cork: u64) {
    let table = ctx.db.game_gizelton_caravan();
    if let Some(row) = table.cork().find(cork) {
        table.cork().delete(cork);
        row.dismiss(ctx);
    }
}

pub(super) fn failed(ctx: &ReducerContext, cork: u64) {
    if let Some(row) = ctx.db.game_gizelton_caravan().cork().find(cork) {
        if let Some(player) = row.player {
            crate::quest::fail_script_group(ctx, player, row.quest());
        }
        forget(ctx, cork);
        super::ignatz::disappear(ctx, cork);
    }
}

pub(super) fn died(ctx: &ReducerContext, cork: u64, summon: u64) {
    let table = ctx.db.game_gizelton_caravan();
    let Some(mut row) = table.cork().find(cork) else {
        return;
    };
    if row.members.contains(&summon) {
        failed(ctx, cork);
    } else if let Some(index) = row.enemies.iter().position(|&id| id == summon) {
        row.enemies.swap_remove(index);
        if row.enemies.is_empty() {
            row.stage = CaravanStage::Travel;
            row.scheduled_at = after(ctx, 1);
        }
        table.scheduled_id().update(row);
    }
}

fn leader(ctx: &ReducerContext, guid: u64, entry: u32) -> Option<u64> {
    if entry == CORK {
        return Some(guid);
    }
    ctx.db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)
        .map(|s| s.summoner_guid)
}

pub(super) fn squad(
    ctx: &ReducerContext,
    guid: u64,
    entry: u32,
) -> Option<(CreatureFormation, Vec<u64>)> {
    let cork = leader(ctx, guid, entry)?;
    let row = ctx.db.game_gizelton_caravan().cork().find(cork)?;
    let slot = row.members.iter().position(|&id| id == guid)?;
    #[allow(clippy::approx_constant)]
    let angle = if slot == 0 { 6.28 } else { 3.14 };
    Some((
        CreatureFormation {
            source_guid: guid,
            leader_guid: cork,
            distance: [32., 26., 18., 8.][slot],
            angle,
            options: patrol::FORMATION_MOVE | patrol::AGGRO_TOGETHER,
            respawn_in_formation: false,
        },
        row.members,
    ))
}

fn near(ctx: &ReducerContext, cork: &WorldEntity, other: &WorldEntity) -> bool {
    crate::helpers::in_same_partition(other, cork.map_id, cork.instance_id)
        && super::ignatz::within_escort_range(
            world::position(ctx, cork).dist_sq(&world::position(ctx, other)),
            bounding_radius(ctx, cork),
            bounding_radius(ctx, other),
        )
}

fn offers(entry: u32, quest: u32) -> bool {
    matches!((entry, quest), (CORK, TOP) | (RIGGER, BOTTOM))
}

pub(crate) fn accept(ctx: &ReducerContext, giver: u64, player: u64, entry: u32, quest: u32) {
    if !offers(entry, quest) {
        return;
    }
    let Some(cork) = leader(ctx, giver, entry) else {
        return;
    };
    let table = ctx.db.game_gizelton_caravan();
    let Some(mut row) = table.cork().find(cork) else {
        return;
    };
    if !matches!(row.stage, CaravanStage::Announce(_))
        || row.quest() != quest
        || row.giver() != giver
    {
        return;
    }
    if entry == RIGGER {
        let entities = ctx.db.game_world_entity();
        let (Some(c), Some(r)) = (entities.guid().find(cork), entities.guid().find(giver)) else {
            return;
        };
        if c.dead || !near(ctx, &c, &r) {
            return;
        }
    }
    row.player = Some(player);
    row.scheduled_at = after(ctx, row.resume(ctx));
    table.scheduled_id().update(row);
}

struct Wave {
    center: (f32, f32, f32),
    entries: &'static [u32],
    line: u32,
}

fn wave(point: u32, player: Option<u64>) -> Option<Wave> {
    player?;
    let (center, line) = match point {
        28 => ((-1814.41, 1983.18, 58.9549), 7330),
        34 => ((-1751.9, 1917.2, 59.0003), 7331),
        40 => ((-1684.12, 1872.66, 59.0354), 7332),
        173 => ((-792.515, 1177.07, 98.8327), 7310),
        181 => ((-931.15, 1182.17, 91.8346), 7311),
        188 => ((-1073.62, 1186.33, 89.7398), 7312),
        _ => return None,
    };
    Some(Wave {
        center,
        line,
        entries: if point < 42 {
            &[4677, 4684, 4676]
        } else {
            &[12977, 12976, 12977, 12976]
        },
    })
}

impl Caravan {
    fn quest(&self) -> u32 {
        if (43..=195).contains(&self.point) {
            TOP
        } else {
            BOTTOM
        }
    }
    fn giver(&self) -> u64 {
        if self.quest() == BOTTOM {
            self.members[2]
        } else {
            self.cork
        }
    }
    fn dismiss(&self, ctx: &ReducerContext) {
        for &id in self.members.iter().skip(1) {
            super::despawn_creature_entity(ctx, id);
        }
    }
    fn assemble(&mut self, ctx: &ReducerContext, cork: &WorldEntity) -> bool {
        for (entry, x, y) in [
            (KODO, -1887.26, 2465.12),
            (RIGGER, -1883.63, 2471.68),
            (KODO, -1882.11, 2476.80),
        ] {
            let location = SummonLocation {
                x,
                y,
                z: 59.8224,
                orientation: 4.48,
                lifetime_ms: 30000,
                despawn: SummonDespawn::WithCorpse,
            };
            let Ok(id) = super::place_temporary_summon(ctx, cork, entry, location) else {
                return false;
            };
            self.members.push(id);
        }
        let _ = apply_relay_npc_flags(ctx, self.giver(), QUESTGIVER, Remove);
        true
    }
    fn faction(&self, ctx: &ReducerContext, active: bool) {
        for &id in &self.members {
            if active {
                let _ = apply_relay_faction(ctx, id, 495, false);
            } else {
                restore_faction(ctx, id);
            }
            let _ =
                apply_relay_unit_flags(ctx, id, IMMUNE_TO_NPC, if active { Remove } else { Add });
        }
    }
    fn resume(&mut self, ctx: &ReducerContext) -> u32 {
        let _ = apply_relay_npc_flags(ctx, self.giver(), QUESTGIVER, Remove);
        self.stage = CaravanStage::Depart;
        10000
    }
    fn ambush(&mut self, ctx: &ReducerContext, cork: &WorldEntity, wave: Wave) {
        let (cx, cy, cz) = wave.center;
        for &entry in wave.entries {
            let mut location = SummonLocation {
                x: cx,
                y: cy,
                z: cz,
                orientation: 0.,
                lifetime_ms: 30000,
                despawn: SummonDespawn::TimedOrDead,
            };
            for _ in 0..5 {
                let (sin, cos) = ctx.rng().gen_range(0.0..std::f32::consts::TAU).sin_cos();
                let r = ctx.rng().gen_range(0.0..20.0);
                let (x, y) = (cx + r * cos, cy + r * sin);
                if crate::nav::walkable(ctx, cork.map_id, x, y) == Some(true) {
                    location.x = x;
                    location.y = y;
                    location.z =
                        crate::terrain::snap_z(ctx, cork.map_id, cork.instance_id, x, y, cz);
                    break;
                }
            }
            if let Ok(id) = super::place_temporary_summon(ctx, cork, entry, location) {
                self.enemies.push(id);
                let target = self.members[ctx.rng().gen_range(0..self.members.len())];
                crate::combat::arm_creature_engagement(ctx, id, target, false);
            }
        }
        dialogue::say_by_guid(ctx, self.giver(), wave.line);
    }
}

fn completion(point: u32, player: &mut Option<u64>) -> Option<(u64, u32, u32)> {
    let (quest, line) = match point {
        42 => (BOTTOM, 7333),
        195 => (TOP, 7334),
        _ => return None,
    };
    Some((player.take()?, quest, line))
}

impl Caravan {
    fn advance(&mut self, ctx: &ReducerContext, cork: &WorldEntity) -> Option<u32> {
        match self.stage {
            CaravanStage::Assemble => {
                if !self.assemble(ctx, cork) {
                    return None;
                }
                self.stage = CaravanStage::Travel;
                return Some(2500);
            }
            CaravanStage::Camp => {
                dialogue::say_by_guid(
                    ctx,
                    self.giver(),
                    if self.quest() == BOTTOM { 7506 } else { 7505 },
                );
                self.stage = CaravanStage::Travel;
            }
            CaravanStage::Announce(count) => {
                if count == 5 {
                    return Some(self.resume(ctx));
                }
                if let Some(unit) = ctx.db.game_world_entity().guid().find(self.giver()) {
                    dialogue::zone_yell(
                        ctx,
                        unit,
                        if self.quest() == BOTTOM { 7475 } else { 7474 },
                    );
                }
                self.stage = CaravanStage::Announce(count + 1);
                return Some(180000);
            }
            CaravanStage::Depart => {
                self.faction(ctx, true);
                self.stage = CaravanStage::Travel;
            }
            CaravanStage::Ambush => {
                // Death wakes us immediately. Timed summons can also expire.
                self.enemies.retain(|&id| {
                    ctx.db
                        .game_world_entity()
                        .guid()
                        .find(id)
                        .is_some_and(|u| !u.dead)
                });
                if !self.enemies.is_empty() {
                    return Some(1000);
                }
                self.stage = CaravanStage::Travel;
            }
            CaravanStage::Travel => {}
        }
        if cork.in_combat() || super::eventai::movement::returning_home(ctx, self.cork) {
            return Some(1000);
        }
        let node = ctx
            .db
            .game_creature_script_waypoint()
            .by_path()
            .filter((4u8, CORK))
            .filter(|p| p.point >= self.point)
            .min_by_key(|p| p.point)?;
        self.point = node.point;
        let splines = ctx.db.game_creature_spline();
        let mut leg = splines.guid().find(self.cork);
        let now = time::now_micros(ctx);
        if !world::leg_in_flight(cork, leg.as_ref(), now) {
            let at = world::position_on_leg(cork, leg.as_ref(), now);
            if (at.x - node.x).hypot(at.y - node.y) <= 0.5 {
                let delay = self.arrive(ctx, cork, node.wait_ms)?;
                self.point += 1;
                return Some(delay);
            }
            let movement = ScriptedMove {
                to: (node.x, node.y, node.z),
                run: matches!(self.point, 43..=141 | 196..=279),
                travel_ms: 0,
                pathfinding: true,
                inform_point: None,
            };
            if let Err(error) = movement.start(ctx, self.cork) {
                spacetimedb::log::warn!("Gizelton waypoint {}: {error}", self.point);
            }
            leg = splines.guid().find(self.cork);
        }
        let remaining = leg.map_or(0, |s| {
            (s.start_micros + u64::from(s.dur_ms) * 1000).saturating_sub(now)
        });
        Some(if remaining == 0 {
            1000
        } else {
            remaining.div_ceil(1000) as u32
        })
    }

    fn arrive(&mut self, ctx: &ReducerContext, cork: &WorldEntity, wait: u32) -> Option<u32> {
        match self.point {
            141 | 279 => {
                self.stage = CaravanStage::Camp;
                return Some(600000);
            }
            14 | 164 => {
                let _ = apply_relay_npc_flags(ctx, self.giver(), QUESTGIVER, Add);
                self.stage = CaravanStage::Announce(0);
                return Some(1);
            }
            42 | 195 => {
                if let Some((player, quest, line)) = completion(self.point, &mut self.player) {
                    if let Some(owner) =
                        ctx.db.game_world_entity().guid().find(player).filter(|p| {
                            crate::helpers::in_same_partition(p, cork.map_id, cork.instance_id)
                        })
                    {
                        dialogue::say_by_guid(ctx, self.giver(), line);
                        if near(ctx, cork, &owner) {
                            crate::quest::group_event_happened(ctx, player, cork, quest);
                        }
                    }
                }
                self.faction(ctx, false);
            }
            281 => return None,
            point => {
                if let Some(wave) = wave(point, self.player) {
                    self.ambush(ctx, cork, wave);
                    if !self.enemies.is_empty() {
                        self.stage = CaravanStage::Ambush;
                        return Some(30000);
                    }
                }
            }
        }
        Some(wait.saturating_add(1))
    }
}

#[reducer]
pub fn advance_gizelton(ctx: &ReducerContext, row: Caravan) {
    let mut row = row;
    let table = ctx.db.game_gizelton_caravan();
    if !time::scheduler_authorized(ctx) || !table.scheduled_id().delete(row.scheduled_id) {
        return;
    }
    let Some(cork) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.cork)
        .filter(|u| !u.dead && u.entry == CORK && super::current_life_seq(ctx, u.guid) == row.life)
    else {
        row.dismiss(ctx);
        return;
    };
    let Some(delay) = row.advance(ctx, &cork) else {
        row.dismiss(ctx);
        super::ignatz::disappear(ctx, row.cork);
        return;
    };
    row.scheduled_id = 0;
    row.scheduled_at = after(ctx, delay);
    table.insert(row);
}

#[test]
fn each_gizelton_leg_ambushes_only_its_escort_and_consumes_credit_once() {
    assert!(offers(11626, 5943) && offers(11625, 5821));
    assert!(!offers(11626, 5821) && !offers(11625, 5943));
    for (start, end, quest, points, entries, line) in [
        (14, 42, 5943, [28, 34, 40], &[4677, 4684, 4676][..], 7333),
        (
            164,
            195,
            5821,
            [173, 181, 188],
            &[12977, 12976, 12977, 12976][..],
            7334,
        ),
    ] {
        let mut player = Some(7);
        for point in start..end {
            assert!(wave(point, None).is_none());
            assert_eq!(
                wave(point, player).map(|w| w.entries),
                points.contains(&point).then_some(entries)
            );
            assert_eq!(completion(point, &mut player), None);
        }
        assert_eq!(completion(end, &mut player), Some((7, quest, line)));
        assert_eq!(completion(end, &mut player), None);
    }
    assert!(super::ignatz::within_escort_range(
        100.9_f32.powi(2),
        0.5,
        0.5
    ));
    assert!(!super::ignatz::within_escort_range(
        101.0_f32.powi(2),
        0.5,
        0.5
    ));
}
