//! Eastern Plaguelands, OutdoorPvPEP and OPvPCapturePoint::Update.
mod services;

pub(crate) use services::{art as banner_art, eastwall_squad};

use lyracore_shared::{
    faction::{team_for_race, TEAM_HORDE},
    spell::taxonomy::{A_FLAG, A_STEALTH},
};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

use super::{player_flags, unit_flags};
use crate::{
    game_world_entity,
    gameobject::game_gameobject_query,
    native::{battleground::world_state, game_native_player},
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
    defense: [u32; 2],
}

const TOWERS: [Tower; 4] = [
    Tower {
        entry: 182097,
        defense: [13631, 13636],
        center: [2574.51, -4794.89, 144.704],
        icons: [2354, 2356, 2357, 2358, 2359, 2360, 2361],
    },
    Tower {
        entry: 181899,
        defense: [13630, 13635],
        center: [3181.08, -4379.36, 174.123],
        icons: [2372, 2373, 2364, 2365, 2362, 2363, 2352],
    },
    Tower {
        entry: 182098,
        defense: [13629, 13634],
        center: [2962.71, -3042.31, 154.789],
        icons: [2370, 2371, 2368, 2369, 2366, 2367, 2353],
    },
    Tower {
        entry: 182096,
        defense: [13632, 13633],
        center: [1860.85, -3731.23, 196.716],
        icons: [2378, 2379, 2376, 2377, 2374, 2375, 2355],
    },
];

const PROGRESS: u8 = 2;
const CONTESTED: u8 = 4;
const NEUTRAL: u8 = 6;
const CREATION_ORDER: [usize; 4] = [0, 2, 3, 1];

// GameObjectInfo::capturePoint, retained verbatim by the native query importer.
#[derive(Clone, Copy)]
struct Capture {
    radius: u32,
    neutral: i32,
    limit: f32,
    speed: f32,
}

impl Capture {
    fn from_words(words: &[i32]) -> Option<Self> {
        let limit = *words.get(17)? as f32;
        let minimum = if words[16] == 0 { 60 } else { words[16] };
        (limit > 0.0 && minimum > 0 && (0..=100).contains(&words[12])).then(|| Self {
            radius: words[0].max(0) as u32,
            neutral: words[12],
            limit,
            speed: limit / minimum as f32,
        })
    }

    fn step(self, difference: i32, elapsed_ms: u64) -> f32 {
        let elapsed = elapsed_ms as f32;
        let cap = self.speed * elapsed;
        (difference as f32 * elapsed / 1000.0).clamp(-cap, cap)
    }
}

#[table(accessor = game_plaguelands_runtime)]
pub struct PlaguelandsRuntime {
    #[primary_key]
    pub map_id: u32,
    pub schedule_id: u64,
    pub last_ms: u64,
    pub changed: bool,
    pub alliance: i32,
    pub horde: i32,
}

#[table(accessor = game_plaguelands_tower)]
pub struct PlaguelandsTower {
    #[primary_key]
    pub entry: u32,
    pub value: i32,
    pub icon: u8,
    pub owner: Option<u8>,
    pub difference: i32,
    pub participants: Vec<u64>,
    // Preserve the original integer column across module upgrades.
    #[default(0f32)]
    pub fraction: f32,
}

#[table(accessor = game_plaguelands_schedule, scheduled(update_plaguelands))]
pub struct PlaguelandsSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

crate::outside_table_catalog!(
    game_plaguelands_tower,
    game_plaguelands_schedule,
    game_plaguelands_runtime
);

impl PlaguelandsTower {
    fn neutral(entry: u32) -> Self {
        Self {
            entry,
            value: 0,
            fraction: 0.0,
            icon: NEUTRAL,
            owner: None,
            difference: 0,
            participants: Vec::new(),
        }
    }

    fn progress(&self) -> f32 {
        self.value as f32 + self.fraction
    }

    fn percent(&self, capture: Capture) -> i32 {
        ((self.progress() + capture.limit) / (2.0 * capture.limit) * 100.0).ceil() as i32
    }

    /// EP_Controls is a separate latch. Only leaving full control clears it.
    fn advance(&mut self, capture: Capture, difference: i32, elapsed_ms: u64) -> Option<u32> {
        let old = self.icon;
        let delta = capture.step(difference, elapsed_ms);
        let limit = capture.limit;
        let grey = limit * capture.neutral as f32 / 100.0;
        let value = (self.progress() + delta).clamp(-limit, limit);
        self.difference = difference;
        self.value = value as i32;
        self.fraction = value - self.value as f32;
        let side = u8::from(value <= -grey);
        self.icon = if value.abs() >= limit {
            side
        } else if value.abs() >= grey {
            PROGRESS + side
        } else if delta != 0.0 {
            CONTESTED + u8::from(delta < 0.0)
        } else {
            NEUTRAL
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

fn running_counts(points: &[PlaguelandsTower; 4]) -> impl Iterator<Item = [i32; 2]> + '_ {
    points.iter().scan([0, 0], |totals, point| {
        if let Some(team) = point.owner {
            totals[usize::from(team)] += 1;
        }
        Some(*totals)
    })
}

fn published(ctx: &ReducerContext) -> [i32; 2] {
    ctx.db
        .game_plaguelands_runtime()
        .map_id()
        .find(0)
        .map_or([0, 0], |row| [row.alliance, row.horde])
}

fn states(
    points: &[PlaguelandsTower; 4],
    totals: [i32; 2],
    reset: bool,
) -> impl Iterator<Item = (u32, i32)> + '_ {
    // SetupZoneScript creates the low GUIDs in a different order from SendRemoveWorldStates.
    let order: [usize; 4] = if reset { [0, 1, 2, 3] } else { CREATION_ORDER };
    COUNTS
        .into_iter()
        .zip(totals)
        .chain([(DISPLAY, 0), (POSITION, 50), (NEUTRAL_WIDTH, 100)])
        .chain(
            order
                .into_iter()
                .flat_map(move |i| icons(&TOWERS[i], points[i].icon)),
        )
        .map(move |(id, value)| (id, if reset { 0 } else { value }))
}

pub(crate) fn crown_guard_access(ctx: &ReducerContext, zone: u32, team: u32) -> bool {
    use lyracore_shared::faction::TEAM_ALLIANCE;
    matches!(zone, 139 | 2258)
        && ctx
            .db
            .game_plaguelands_tower()
            .entry()
            .find(182096)
            .and_then(|point| services::service_side(point.icon))
            .is_some_and(|side| [TEAM_ALLIANCE, TEAM_HORDE][side] == team)
}

fn registered(patch: u32, setting: Option<&str>) -> bool {
    patch >= 10 && setting.is_none_or(|value| value == "1" || value.eq_ignore_ascii_case("true"))
}

fn enabled(ctx: &ReducerContext) -> bool {
    use crate::package_config::game_package_config;
    let setting = ctx
        .db
        .game_package_config()
        .by_package_key()
        .filter(("pvp", "OutdoorPvP.EP.Enable"))
        .next();
    registered(
        crate::realm_chat::level_setting(ctx, "WowPatch", 10),
        setting.as_ref().map(|row| row.value.as_str()),
    ) && crate::peer::world_shard(ctx).is_none()
        && crate::native::directory::owns_map(ctx, 0)
}

fn in_zone(player: &WorldEntity) -> bool {
    player.map_id == 0 && ZONES.contains(&player.zone_id)
}

pub(crate) fn initial(ctx: &ReducerContext, player: &WorldEntity, out: &mut Vec<(u32, i32)>) {
    if in_zone(player) && enabled(ctx) {
        out.extend(states(&load(ctx), published(ctx), false));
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
    if !in_zone(player) || !enabled(ctx) {
        return;
    }
    let schedules = ctx.db.game_plaguelands_schedule();
    let runtime = ctx.db.game_plaguelands_runtime();
    let previous = runtime.map_id().find(0);
    if previous
        .as_ref()
        .is_none_or(|row| schedules.scheduled_id().find(row.schedule_id).is_none())
    {
        let mut row = previous.unwrap_or(PlaguelandsRuntime {
            map_id: 0,
            schedule_id: 0,
            last_ms: 0,
            changed: false,
            alliance: 0,
            horde: 0,
        });
        row.last_ms = crate::time::now_ms(ctx);
        services::setup(ctx);
        row.schedule_id = schedules
            .insert(PlaguelandsSchedule {
                scheduled_id: 0,
                scheduled_at: crate::time::schedule_interval(
                    ctx,
                    TimeDuration::from_micros(1_000_000),
                ),
            })
            .scheduled_id;
        runtime.map_id().delete(0);
        runtime.insert(row);
    }
    buff(ctx, player, published(ctx));
}

pub(crate) fn leave(ctx: &ReducerContext, player: &WorldEntity, zone: u32, logout: bool) {
    if !ZONES.contains(&zone) || !enabled(ctx) {
        return;
    }
    let points = load(ctx);
    if !logout {
        for (id, value) in states(&points, [0, 0], true) {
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

/// Spell::EffectScriptEffect 30882 uses visibility range, independent of the slider radius.
pub(crate) fn capture_credit(ctx: &ReducerContext, caster: u64) {
    let Some(buffer) = ctx.db.game_world_entity().guid().find(caster) else {
        return;
    };
    let pvp_realm = super::is_pvp_realm(ctx);
    let center = crate::world::position(ctx, &buffer);
    let radius = 100.0 + crate::combat::reach::bounding_radius(ctx, &buffer);
    for viewer in crate::aoi::nearby_viewers(ctx, buffer.map_id, buffer.instance_id, buffer.cell) {
        let Some(player) = ctx.db.game_world_entity().guid().find(viewer.guid) else {
            continue;
        };
        let range = radius + crate::combat::reach::bounding_radius(ctx, &player);
        if center.dist_sq(&crate::world::position(ctx, &player)) < range * range
            && crate::faction::is_friendly(ctx, player.faction_template, buffer.faction_template)
            && active(ctx, &player, pvp_realm)
        {
            if let Err(error) =
                spell::cast_triggered(ctx, player.guid, 31929, player.level as u8, player.guid)
            {
                spacetimedb::log::warn!("Tower capture credit failed for {}: {error}", player.guid);
            }
        }
    }
}

fn slider(percent: i32, neutral: i32) -> [(u32, i32); 3] {
    [(DISPLAY, 1), (NEUTRAL_WIDTH, neutral), (POSITION, percent)]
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

fn takeover(tower: &Tower, old: u8, icon: u8) -> Option<u32> {
    (old >= CONTESTED && (PROGRESS..CONTESTED).contains(&icon))
        .then(|| tower.defense[usize::from(icon - PROGRESS)])
}

fn all_towers(totals: [i32; 2]) -> Option<u32> {
    match totals {
        [4, _] => Some(13638),
        [_, 4] => Some(13637),
        _ => None,
    }
}

fn update_point(
    ctx: &ReducerContext,
    tower: &Tower,
    point: &mut PlaguelandsTower,
    players: &[Observer],
    elapsed_ms: u64,
) -> bool {
    let [x, y, z] = tower.center;
    let center = Position {
        x,
        y,
        z,
        orientation: 0.0,
    };
    let Some(capture) = ctx
        .db
        .game_gameobject_query()
        .entry()
        .find(tower.entry)
        .and_then(|row| Capture::from_words(&row.data))
    else {
        return false;
    };
    let mut participants = Vec::new();
    point.participants.sort_unstable();
    let mut difference = 0;
    for player in players {
        if player.participates(&center, capture.radius) {
            participants.push(player.guid);
            difference += player.weight;
            if point.participants.binary_search(&player.guid).is_err() {
                for (id, value) in slider(point.percent(capture), capture.neutral) {
                    world_state(ctx, player.guid, id, value);
                }
            }
        }
    }
    participants.sort_unstable();
    for &guid in &point.participants {
        if participants.binary_search(&guid).is_err() {
            world_state(ctx, guid, DISPLAY, 0);
        }
    }
    if participants.is_empty() && point.participants.is_empty() && point.difference == 0 {
        return false;
    }
    let old_icon = point.icon;
    let old_percent = point.percent(capture);
    let old_difference = point.difference;
    point.participants = participants;
    let sound = point.advance(capture, difference, elapsed_ms);
    if old_icon != point.icon {
        services::change(ctx, point, old_icon, sound);
        if let Some(text) = takeover(tower, old_icon, point.icon) {
            crate::native::pvp::defense_message(ctx, ZONES[0], text);
        }
        for player in players {
            for (id, value) in icons(tower, point.icon) {
                world_state(ctx, player.guid, id, value);
            }
        }
        true
    } else {
        if point.percent(capture) != old_percent || (old_difference != 0 && difference == 0) {
            for &guid in &point.participants {
                world_state(ctx, guid, POSITION, point.percent(capture));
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
    let runtime = ctx.db.game_plaguelands_runtime();
    let now = crate::time::now_ms(ctx);
    let Some(mut row) = runtime
        .map_id()
        .find(0)
        .filter(|row| row.schedule_id == schedule.scheduled_id)
    else {
        ctx.db
            .game_plaguelands_schedule()
            .scheduled_id()
            .delete(schedule.scheduled_id);
        return;
    };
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

    let mut points = load(ctx);
    // OutdoorPvPEP::Update publishes the previous objective pass, then calls
    // OutdoorPvP::Update in capture point creation order.
    if row.changed {
        for totals in running_counts(&points) {
            [row.alliance, row.horde] = totals;
            for (id, value) in COUNTS.into_iter().zip(totals) {
                for player in &players {
                    world_state(ctx, player.guid, id, value);
                }
            }
            crate::native::aura::relay_scope(ctx, || {
                for player in &players {
                    spell::strip_spell_auras(ctx, player.guid, &BUFFS[team(player)]);
                    buff(ctx, player, totals);
                }
            });
        }
        if let Some(text) = all_towers([row.alliance, row.horde]) {
            crate::native::pvp::defense_message(ctx, ZONES[0], text);
        }
    }
    let audience = observers(ctx, &players);
    let elapsed_ms = now.saturating_sub(row.last_ms);
    row.last_ms = now;
    row.changed = false;
    let mut dirty = [false; 4];
    for i in CREATION_ORDER {
        let point = &mut points[i];
        let occupied = !point.participants.is_empty() || point.difference != 0;
        row.changed |= update_point(ctx, &TOWERS[i], point, &audience, elapsed_ms);
        dirty[i] = occupied || !point.participants.is_empty();
    }
    let idle = players.is_empty() && !row.changed;
    runtime.map_id().update(row);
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
    if idle {
        ctx.db
            .game_plaguelands_schedule()
            .scheduled_id()
            .delete(schedule.scheduled_id);
    }
}

pub(crate) fn reset(ctx: &ReducerContext) {
    let runtime = ctx.db.game_plaguelands_runtime();
    if let Some(row) = runtime.map_id().find(0) {
        ctx.db
            .game_plaguelands_schedule()
            .scheduled_id()
            .delete(row.schedule_id);
        runtime.map_id().delete(0);
    }
    let enabled = enabled(ctx);
    let points = ctx.db.game_plaguelands_tower();
    for tower in TOWERS {
        let unused = points.entry().find(tower.entry).is_none();
        if enabled && unused && services::is_new(ctx, tower.entry) {
            continue;
        }
        services::remove(ctx, tower.entry);
        points.entry().delete(tower.entry);
    }
    // The Shard Start recreates the map. Keep the capture clock idle until entry.
    if enabled {
        services::setup(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eastern_plaguelands_registers_from_patch_112_unless_disabled() {
        assert!(!registered(9, Some("1")));
        assert!(registered(10, None));
        assert!(registered(10, Some("true")));
        assert!(!registered(10, Some("0")));
        assert!(!registered(10, Some("false")));
    }

    const BANNER: Capture = Capture {
        radius: 47,
        neutral: 20,
        limit: 1200.0,
        speed: 20.0,
    };

    #[test]
    fn imported_timing_caps_both_directions_and_keeps_partial_seconds() {
        let mut data = [0; 24];
        data[0] = 47;
        data[12] = 25;
        data[17] = 120;
        let capture = Capture::from_words(&data).unwrap();
        assert_eq!(capture.step(5000, 1500), 3000.0);
        data[16] = 12000;
        let capture = Capture::from_words(&data).unwrap();
        assert_eq!(capture.step(-50, 1500), -15.0);
        let mut point = PlaguelandsTower::neutral(182098);
        point.advance(capture, 1, 500);
        assert_eq!(point.progress(), 0.5);
        point.advance(capture, 10, 2950);
        assert_eq!(point.owner, Some(0));
        assert_eq!(
            slider(point.percent(capture), capture.neutral)[1],
            (2428, 25)
        );
    }

    #[test]
    fn initial_states_include_counts_hidden_slider_and_one_icon_per_tower() {
        let mut points = TOWERS.map(|tower| PlaguelandsTower::neutral(tower.entry));
        points[0].advance(BANNER, 240, 1000);
        points[2].advance(BANNER, -240, 1000);
        points[3].advance(BANNER, -240, 1000);
        assert_eq!(
            running_counts(&points).collect::<Vec<_>>(),
            [[1, 0], [1, 0], [1, 1], [1, 2]]
        );
        let packet: Vec<_> = states(&points, [1, 2], false).collect();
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
        let cleared: Vec<_> = states(&points, [0, 0], true).collect();
        assert_eq!(cleared.len(), 33);
        assert!(cleared.iter().all(|&(_, value)| value == 0));
        assert_eq!(cleared[12], (2372, 0));
    }

    #[test]
    fn only_a_takeover_from_grey_and_the_published_sweep_announce_control() {
        for (tower, [alliance, horde]) in TOWERS.iter().zip([
            [13631, 13636],
            [13630, 13635],
            [13629, 13634],
            [13632, 13633],
        ]) {
            assert_eq!(takeover(tower, NEUTRAL, PROGRESS), Some(alliance));
            assert_eq!(takeover(tower, CONTESTED, PROGRESS + 1), Some(horde));
            assert_eq!(takeover(tower, 0, PROGRESS), None);
            assert_eq!(takeover(tower, PROGRESS, 0), None);
        }
        assert_eq!(all_towers([3, 1]), None);
        assert_eq!(all_towers([4, 0]), Some(13638));
        assert_eq!(all_towers([0, 4]), Some(13637));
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
            assert_eq!(point.advance(BANNER, direction * 239, 1000), None);
            assert_eq!(point.owner, None);
            assert_eq!(point.advance(BANNER, direction, 1000), Some(captured));
            assert_eq!(point.owner, Some(u8::from(direction < 0)));
            assert_eq!(point.advance(BANNER, direction * 960, 1000), Some(victory));
            assert_eq!(point.advance(BANNER, direction, 1000), None);
            assert_eq!(point.advance(BANNER, -direction, 1000), Some(warning));
            assert_eq!(point.owner, None);
            point.advance(BANNER, -direction * 1199, 1000);
            point.advance(BANNER, 0, 1000);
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
        assert_eq!(
            slider(point.percent(BANNER), BANNER.neutral),
            [(2426, 1), (2428, 20), (2427, 50)]
        );
        point.advance(BANNER, 1, 1000);
        assert_eq!(point.percent(BANNER), 51);
        point.advance(BANNER, -2, 1000);
        assert_eq!(point.percent(BANNER), 50);
        assert_eq!(point.icon, CONTESTED + 1);
        point.advance(BANNER, 0, 1000);
        assert_eq!(point.icon, NEUTRAL);
        point.advance(BANNER, -1200, 1000);
        assert_eq!(point.percent(BANNER), 0);
    }
}
