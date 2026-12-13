//! Eastern Plaguelands, OutdoorPvPEP and OPvPCapturePoint::Update.
use lyracore_shared::{
    faction::{team_for_race, TEAM_HORDE},
    spell::taxonomy::{A_FLAG, A_STEALTH},
};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

use super::{player_flags, unit_flags};
use crate::{
    game_world_entity,
    gameobject::game_gameobject_template,
    native::{
        battleground::{sound, world_state},
        game_native_player,
    },
    spell,
    world::Position,
    WorldEntity,
};

const ZONES: [u32; 3] = [139, 2017, 2057];
const BUFFS: [[u32; 4]; 2] = [[11413, 11414, 11415, 1386], [30880, 30683, 30682, 29520]];
const COUNTS: [u32; 2] = [2327, 2328];
const DISPLAY: u32 = 2426;
const POSITION: u32 = 2427;
const NEUTRAL_WIDTH: u32 = 2428;

// EP_CapturePoints in EP_Controls order. Icon columns are full, progressing,
// contested (Alliance then Horde in each pair), and neutral.
struct Tower {
    entry: u32,
    center: [f32; 3],
    icons: [u32; 7],
}

const TOWERS: [Tower; 4] = [
    Tower {
        entry: 182097,
        center: [2574.51, -4794.89, 144.704],
        icons: [2354, 2356, 2357, 2358, 2359, 2360, 2361],
    },
    Tower {
        entry: 181899,
        center: [3181.08, -4379.36, 174.123],
        icons: [2372, 2373, 2364, 2365, 2362, 2363, 2352],
    },
    Tower {
        entry: 182098,
        center: [2962.71, -3042.31, 154.789],
        icons: [2370, 2371, 2368, 2369, 2366, 2367, 2353],
    },
    Tower {
        entry: 182096,
        center: [1860.85, -3731.23, 196.716],
        icons: [2378, 2379, 2376, 2377, 2374, 2375, 2355],
    },
];

const PROGRESS: u8 = 2;
const CONTESTED: u8 = 4;
const NEUTRAL: u8 = 6;
// ZoneScript.cpp's slider ranges for the four 1.12 banners.
const LIMIT: i32 = 1200;
const GREY: i32 = 240;

#[table(accessor = game_plaguelands_tower)]
pub struct PlaguelandsTower {
    #[primary_key]
    pub entry: u32,
    pub value: i32,
    pub icon: u8,
    pub owner: Option<u8>,
    pub difference: i32,
    pub participants: Vec<u64>,
}

#[table(accessor = game_plaguelands_schedule, scheduled(update_plaguelands))]
pub struct PlaguelandsSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

crate::outside_table_catalog!(game_plaguelands_tower, game_plaguelands_schedule);

impl PlaguelandsTower {
    fn neutral(entry: u32) -> Self {
        Self {
            entry,
            value: 0,
            icon: NEUTRAL,
            owner: None,
            difference: 0,
            participants: Vec::new(),
        }
    }

    fn percent(&self) -> i32 {
        (((self.value + LIMIT) as u32 * 100).div_ceil(2 * LIMIT as u32)) as i32
    }

    /// A transition replaces the ordinary slider update. EP_Controls is a
    /// separate latch. Only leaving full control clears it in ChangeState.
    fn advance(&mut self, difference: i32) -> Option<u32> {
        let old = self.icon;
        self.difference = difference;
        self.value = (self.value + difference).clamp(-LIMIT, LIMIT);
        let side = u8::from(self.value < 0);
        self.icon = match self.value.abs() {
            LIMIT => side,
            GREY.. => PROGRESS + side,
            _ if difference != 0 => CONTESTED + u8::from(difference < 0),
            _ => NEUTRAL,
        };
        if old == self.icon {
            return None;
        }
        if old < PROGRESS {
            self.owner = None;
        }
        let team = usize::from(side);
        match self.icon {
            0 | 1 => Some([8455, 8454][team]),
            2 | 3 if old == side => Some([8332, 8333][team]),
            2 | 3 if old >= CONTESTED => {
                self.owner = Some(side);
                Some([8173, 8213][team])
            }
            _ => None,
        }
    }
}

fn icons(tower: &Tower, icon: u8) -> impl Iterator<Item = (u32, i32)> {
    tower
        .icons
        .into_iter()
        .enumerate()
        .map(move |(i, id)| (id, i32::from(i == usize::from(icon))))
}

fn load(ctx: &ReducerContext) -> [PlaguelandsTower; 4] {
    TOWERS.map(|tower| {
        ctx.db
            .game_plaguelands_tower()
            .entry()
            .find(tower.entry)
            .unwrap_or_else(|| PlaguelandsTower::neutral(tower.entry))
    })
}

fn counts(points: &[PlaguelandsTower; 4]) -> [i32; 2] {
    let mut totals = [0; 2];
    for team in points.iter().filter_map(|point| point.owner) {
        totals[usize::from(team)] += 1;
    }
    totals
}

fn states(points: &[PlaguelandsTower; 4], reset: bool) -> impl Iterator<Item = (u32, i32)> + '_ {
    // SetupZoneScript creates the low GUIDs in a different order from SendRemoveWorldStates.
    let order: [usize; 4] = if reset { [0, 1, 2, 3] } else { [0, 2, 3, 1] };
    COUNTS
        .into_iter()
        .zip(counts(points))
        .chain([(DISPLAY, 0), (POSITION, 50), (NEUTRAL_WIDTH, 100)])
        .chain(
            order
                .into_iter()
                .flat_map(move |i| icons(&TOWERS[i], points[i].icon)),
        )
        .map(move |(id, value)| (id, if reset { 0 } else { value }))
}

fn in_zone(player: &WorldEntity) -> bool {
    player.map_id == 0 && ZONES.contains(&player.zone_id)
}

pub(crate) fn initial(ctx: &ReducerContext, player: &WorldEntity, out: &mut Vec<(u32, i32)>) {
    if in_zone(player) {
        out.extend(states(&load(ctx), false));
    }
}

fn team(player: &WorldEntity) -> usize {
    usize::from(team_for_race(player.race()) == TEAM_HORDE)
}

fn rank(side: usize, totals: [i32; 2]) -> Option<u32> {
    let count = totals[side];
    (count > 0).then(|| BUFFS[side][count as usize - 1])
}

fn buff(ctx: &ReducerContext, player: &WorldEntity, totals: [i32; 2]) {
    if let Some(id) = rank(team(player), totals) {
        if let Err(error) =
            spell::cast_triggered(ctx, player.guid, id, player.level as u8, player.guid)
        {
            spacetimedb::log::warn!("Tower spell {id} failed for {}: {error}", player.guid);
        }
    }
}

pub(crate) fn enter(ctx: &ReducerContext, player: &WorldEntity) {
    if !in_zone(player) {
        return;
    }
    let schedules = ctx.db.game_plaguelands_schedule();
    if schedules.count() == 0 {
        schedules.insert(PlaguelandsSchedule {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_interval(ctx, TimeDuration::from_micros(1_000_000)),
        });
    }
    buff(ctx, player, counts(&load(ctx)));
}

pub(crate) fn leave(ctx: &ReducerContext, player: &WorldEntity, zone: u32, logout: bool) {
    if !ZONES.contains(&zone) {
        return;
    }
    let points = load(ctx);
    if !logout {
        for (id, value) in states(&points, true) {
            world_state(ctx, player.guid, id, value);
        }
    }
    for mut point in points {
        if let Some(i) = point.participants.iter().position(|&g| g == player.guid) {
            point.participants.swap_remove(i);
            ctx.db.game_plaguelands_tower().entry().update(point);
        }
    }
    spell::strip_spell_auras(ctx, player.guid, &BUFFS[team(player)]);
}

fn active(ctx: &ReducerContext, player: &WorldEntity, pvp_realm: bool) -> bool {
    !player.dead
        && !player.godmode
        && player.unit_flags & unit_flags::TAXI_FLIGHT == 0
        && (pvp_realm || player.player_flags & player_flags::PVP_DESIRED != 0)
        && !spell::auras_on(ctx, player.guid)
            .any(|a| a.eff_kind == A_STEALTH || (a.eff_kind == A_FLAG && a.eff_p1 & 0xff == 18))
}

fn slider(percent: i32) -> [(u32, i32); 3] {
    [
        (DISPLAY, 1),
        (NEUTRAL_WIDTH, GREY * 100 / LIMIT),
        (POSITION, percent),
    ]
}

struct Observer {
    guid: u64,
    at: Position,
    radius: f32,
    weight: i32,
}

impl Observer {
    fn participates(&self, center: &Position, radius: u32) -> bool {
        // IsWithinDistInMap includes both bounding radii.
        let range = radius as f32 + 0.388_888_9 + self.radius;
        radius > 0 && self.weight != 0 && center.dist_sq(&self.at) < range * range
    }
}

fn observers(ctx: &ReducerContext, players: &[WorldEntity]) -> Vec<Observer> {
    let pvp_realm = super::is_pvp_realm(ctx);
    players
        .iter()
        .map(|player| Observer {
            guid: player.guid,
            at: crate::world::position(ctx, player),
            radius: crate::combat::reach::bounding_radius(ctx, player),
            weight: if !active(ctx, player, pvp_realm) {
                0
            } else if team(player) == 0 {
                1
            } else {
                -1
            },
        })
        .collect()
}

fn update_point(
    ctx: &ReducerContext,
    tower: &Tower,
    point: &mut PlaguelandsTower,
    players: &[Observer],
) -> bool {
    let [x, y, z] = tower.center;
    let center = Position {
        x,
        y,
        z,
        orientation: 0.0,
    };
    let radius = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(tower.entry)
        .map_or(0, |template| template.data0);
    let mut participants = Vec::new();
    let mut difference = 0;
    for player in players {
        if player.participates(&center, radius) {
            participants.push(player.guid);
            difference += player.weight;
            if !point.participants.contains(&player.guid) {
                for (id, value) in slider(point.percent()) {
                    world_state(ctx, player.guid, id, value);
                }
            }
        }
    }
    for &guid in &point.participants {
        if !participants.contains(&guid) {
            world_state(ctx, guid, DISPLAY, 0);
        }
    }
    if participants.is_empty() && point.participants.is_empty() && point.difference == 0 {
        return false;
    }
    let old_icon = point.icon;
    let old_percent = point.percent();
    let old_difference = point.difference;
    point.participants = participants;
    if let Some(id) = point.advance(difference) {
        for player in players {
            if center.dist_sq(&player.at) < 100.0 * 100.0 {
                sound(ctx, player.guid, id);
            }
        }
    }
    if old_icon != point.icon {
        for player in players {
            for (id, value) in icons(tower, point.icon) {
                world_state(ctx, player.guid, id, value);
            }
        }
        true
    } else {
        if point.percent() != old_percent || (old_difference != 0 && difference == 0) {
            for &guid in &point.participants {
                world_state(ctx, guid, POSITION, point.percent());
            }
        }
        false
    }
}

#[reducer]
pub fn update_plaguelands(ctx: &ReducerContext, schedule: PlaguelandsSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let mut players = Vec::new();
    for zone in ZONES {
        for session in ctx.db.game_native_player().by_zone().filter(zone) {
            if let Some(player) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(session.character_guid)
                .filter(in_zone)
            {
                players.push(player);
            }
        }
    }
    let audience = observers(ctx, &players);
    let mut points = load(ctx);
    let mut changed = false;
    let mut dirty = [false; 4];
    for (i, (tower, point)) in TOWERS.iter().zip(&mut points).enumerate() {
        let occupied = !point.participants.is_empty() || point.difference != 0;
        changed |= update_point(ctx, tower, point, &audience);
        dirty[i] = occupied || !point.participants.is_empty();
    }
    let totals = counts(&points);
    let table = ctx.db.game_plaguelands_tower();
    for (point, write) in points.into_iter().zip(dirty) {
        if !write {
            continue;
        }
        if table.entry().find(point.entry).is_some() {
            table.entry().update(point);
        } else {
            table.insert(point);
        }
    }
    if changed {
        crate::native::aura::relay_scope(ctx, || {
            for player in &players {
                for (id, value) in COUNTS.into_iter().zip(totals) {
                    world_state(ctx, player.guid, id, value);
                }
                spell::strip_spell_auras(ctx, player.guid, &BUFFS[team(player)]);
                buff(ctx, player, totals);
            }
        });
    }
    if players.is_empty() {
        ctx.db
            .game_plaguelands_schedule()
            .scheduled_id()
            .delete(schedule.scheduled_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_states_include_counts_hidden_slider_and_one_icon_per_tower() {
        let mut points = TOWERS.map(|tower| PlaguelandsTower::neutral(tower.entry));
        points[0].advance(240);
        points[2].advance(-240);
        points[3].advance(-240);
        let packet: Vec<_> = states(&points, false).collect();
        assert_eq!(packet.len(), 33);
        assert_eq!(
            &packet[..5],
            &[(2327, 1), (2328, 2), (2426, 0), (2427, 50), (2428, 100)]
        );
        let shown: Vec<_> = packet[5..]
            .iter()
            .filter_map(|&(id, value)| (value != 0).then_some(id))
            .collect();
        assert_eq!(shown, [2357, 2369, 2377, 2352]);
        let cleared: Vec<_> = states(&points, true).collect();
        assert_eq!(cleared.len(), 33);
        assert!(cleared.iter().all(|&(_, value)| value == 0));
        assert_eq!(cleared[12], (2372, 0));
    }

    #[test]
    fn echoes_rank_uses_only_the_entering_factions_towers() {
        assert_eq!(rank(0, [0, 4]), None);
        assert_eq!(rank(1, [0, 4]), Some(29520));
        assert_eq!(rank(0, [3, 1]), Some(11415));
        assert_eq!(rank(1, [3, 1]), Some(30880));
        assert_eq!(rank(0, [4, 0]), Some(1386));
        assert_eq!(rank(1, [4, 0]), None);
    }

    #[test]
    fn eastwall_awards_control_from_grey_and_clears_it_on_warning() {
        let mut point = PlaguelandsTower::neutral(182097);
        for (direction, captured, victory, warning) in
            [(1, 8173, 8455, 8332), (-1, 8213, 8454, 8333)]
        {
            assert_eq!(point.advance(direction * 239), None);
            assert_eq!(point.owner, None);
            assert_eq!(point.advance(direction), Some(captured));
            assert_eq!(point.owner, Some(u8::from(direction < 0)));
            assert_eq!(point.advance(direction * 960), Some(victory));
            assert_eq!(point.advance(direction), None);
            assert_eq!(point.advance(-direction), Some(warning));
            assert_eq!(point.owner, None);
            point.advance(-direction * 1199);
            point.advance(0);
            assert_eq!(point.icon, NEUTRAL);
        }
    }

    #[test]
    fn slider_participation_uses_height_and_eligibility() {
        let center = Position {
            x: 2962.71,
            y: -3042.31,
            z: 154.789,
            orientation: 0.0,
        };
        let mut player = Observer {
            guid: 7,
            at: center,
            radius: 0.4,
            weight: -1,
        };
        player.at.z += 47.5;
        assert!(player.participates(&center, 47));
        player.weight = 0;
        assert!(!player.participates(&center, 47));
        player.weight = 1;
        player.at.z += 0.5;
        assert!(!player.participates(&center, 47));
    }

    #[test]
    fn plaguewood_slider_rounds_up_and_sends_position_last() {
        let mut point = PlaguelandsTower::neutral(182098);
        assert_eq!(slider(point.percent()), [(2426, 1), (2428, 20), (2427, 50)]);
        point.advance(1);
        assert_eq!(point.percent(), 51);
        point.advance(-2);
        assert_eq!(point.percent(), 50);
        assert_eq!(point.icon, CONTESTED + 1);
        point.advance(0);
        assert_eq!(point.icon, NEUTRAL);
        point.advance(-1200);
        assert_eq!(point.percent(), 0);
    }
}
