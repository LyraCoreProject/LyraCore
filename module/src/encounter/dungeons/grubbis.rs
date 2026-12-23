//! npc_blastmaster_emi_shortfuse and instance_gnomeregan, vMaNGOS d9173eca.
//! Escort waits and phase timers run concurrently until the two explicit pauses.
use super::{
    dialogue, face, get_encounter_state, key, set_object, upsert_state_row, ENCOUNTER_DONE,
    ENCOUNTER_FAILED, ENCOUNTER_IN_PROGRESS, GNOMEREGAN as MAP,
};
use crate::creatures::{
    self,
    eventai::{
        self,
        mobility::{self, SummonDespawn},
        MovementOperation, RelayFlagOperation,
    },
    leg::ScriptedMove,
    patrol::{self, game_creature_script_waypoint, CreatureFormation},
    presentation::{apply_relay_faction, apply_relay_npc_flags},
    tick::game_creature_spline,
    SummonLocation,
};
use crate::encounter::ENCOUNTER_NOT_STARTED;
use crate::spell::{self, CastRequest, CreatureSpellCasterAdmission};
use crate::{game_gameobject, game_world_entity, time, world, GameObject, WorldEntity};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

pub(crate) const EMI: u32 = 7998;
const ID: u32 = key(MAP, 0);
const SOUTH: u32 = 146086;
const NORTH: u32 = 146085;

#[table(
    accessor = game_grubbis_escort,
    name = "volatile_game_grubbis_escort",
    scheduled(advance_grubbis),
)]
pub struct GrubbisEscort {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
    pub actor: u64,
    pub life: u64,
    pub player: u64,
    pub phase: u8,
    pub phase_ms: u64,
    pub point: u32,
    pub walk_ms: u64,
    pub moving: bool,
    pub checked_ms: u64,
    pub summons: Vec<u64>,
    pub boss: u64,
    pub chomper: u64,
    pub angle: f32,
    pub charges: Vec<u64>,
}
crate::outside_table_catalog!(game_grubbis_escort);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_grubbis_escort().instance().delete(instance);
}

fn available(state: u8) -> bool {
    matches!(state, ENCOUNTER_NOT_STARTED | ENCOUNTER_FAILED)
}

fn disable_gossip(ctx: &ReducerContext, actor: u64) {
    let _ = apply_relay_npc_flags(ctx, actor, u32::MAX, RelayFlagOperation::Remove);
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    if !available(get_encounter_state(ctx, unit.instance_id, ID)) {
        disable_gossip(ctx, unit.guid);
    }
}

fn schedule(ctx: &ReducerContext, ms: u64) -> ScheduleAt {
    time::schedule_time(
        ctx,
        time::now(ctx) + TimeDuration::from_micros(ms as i64 * 1000),
    )
}

pub(crate) fn start(ctx: &ReducerContext, unit: &WorldEntity, player: u64) {
    let instance = unit.instance_id;
    if unit.map_id != MAP
        || instance == 0
        || unit.dead
        || unit.in_combat()
        || !crate::instance::run_is_live(ctx, instance, MAP)
        || !available(get_encounter_state(ctx, instance, ID))
        || ctx
            .db
            .game_grubbis_escort()
            .instance()
            .find(instance)
            .is_some()
    {
        return;
    }
    let Some(point) = ctx
        .db
        .game_creature_script_waypoint()
        .by_path()
        .filter((4u8, EMI))
        .map(|p| p.point)
        .min()
    else {
        spacetimedb::log::warn!("Missing Blastmaster escort route");
        return;
    };
    upsert_state_row(ctx, instance, ID, ENCOUNTER_IN_PROGRESS, 0);
    disable_gossip(ctx, unit.guid);
    ctx.db.game_grubbis_escort().insert(GrubbisEscort {
        scheduled_id: 0,
        scheduled_at: schedule(ctx, 1000),
        instance,
        actor: unit.guid,
        life: creatures::current_life_seq(ctx, unit.guid),
        player,
        phase: 1,
        phase_ms: 1000,
        point,
        walk_ms: 0,
        moving: false,
        checked_ms: time::now_ms(ctx),
        summons: Vec::new(),
        boss: 0,
        chomper: 0,
        angle: 0.,
        charges: Vec::new(),
    });
}

pub(crate) fn aggro(ctx: &ReducerContext, guid: u64, target: u64) {
    if let Some(&line) = [5161, 5164].get((ctx.random::<u32>() % 6) as usize) {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
            dialogue::say_to(ctx, unit, line, target);
        }
    }
}

pub(crate) fn squad(ctx: &ReducerContext, guid: u64) -> Option<(CreatureFormation, Vec<u64>)> {
    let unit = crate::pass::unit(ctx, guid)?;
    let row = ctx
        .db
        .game_grubbis_escort()
        .instance()
        .find(unit.instance_id)?;
    if row.boss == 0 || row.chomper == 0 || ![row.boss, row.chomper].contains(&guid) {
        return None;
    }
    Some((
        CreatureFormation {
            source_guid: guid,
            leader_guid: row.boss,
            distance: 3.,
            angle: row.angle,
            options: patrol::FORMATION_MOVE | patrol::AGGRO_TOGETHER,
            respawn_in_formation: false,
        },
        vec![row.chomper],
    ))
}

fn door(ctx: &ReducerContext, instance: u64, entry: u32) -> Option<GameObject> {
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, MAP, instance))
        .next()
}

fn look(ctx: &ReducerContext, actor: &WorldEntity, entry: u32) {
    if let Some(go) = door(ctx, actor.instance_id, entry) {
        let at = world::position(ctx, actor);
        face(ctx, actor.guid, (go.y - at.y).atan2(go.x - at.x));
    }
}

fn plant(ctx: &ReducerContext, row: &mut GrubbisEscort, north: bool, index: usize) {
    let (Some(south), Some(northern)) = (
        door(ctx, row.instance, SOUTH),
        door(ctx, row.instance, NORTH),
    ) else {
        return;
    };
    let mut charges: Vec<_> = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((144065u32, MAP, row.instance))
        .filter(|go| {
            let distance =
                |d: &GameObject| (go.x - d.x).powi(2) + (go.y - d.y).powi(2) + (go.z - d.z).powi(2);
            (distance(&south) >= distance(&northern)) == north
        })
        .collect();
    charges.sort_by(|a, b| a.y.total_cmp(&b.y));
    if let Some(mut charge) = charges.into_iter().nth(index) {
        row.charges.push(charge.guid);
        charge.despawned = false;
        charge.respawn_at_micros = time::now_micros(ctx) + 3_600_000_000;
        charge.update(ctx);
    }
}

fn consume(ctx: &ReducerContext, row: &mut GrubbisEscort) {
    for guid in row.charges.drain(..) {
        let _ = crate::gameobject::activate_from_relay(ctx, row.actor, guid);
        if let Some(mut charge) = ctx.db.game_gameobject().guid().find(guid) {
            charge.despawned = true;
            charge.respawn_at_micros = 0;
            charge.update(ctx);
        }
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    let rows = ctx.db.game_grubbis_escort();
    let Some(mut row) = rows.instance().find(death.instance_id) else {
        return;
    };
    if death.creature_guid == row.boss {
        upsert_state_row(ctx, row.instance, ID, ENCOUNTER_DONE, 0);
        row.phase = 35;
        row.phase_ms = 1000;
        row.checked_ms = time::now_ms(ctx);
        row.scheduled_at = schedule(ctx, 1000);
        rows.scheduled_id().update(row);
    } else if death.creature_guid == row.actor {
        clear(ctx, row.instance);
        upsert_state_row(ctx, row.instance, ID, ENCOUNTER_FAILED, 0);
        if let Some(actor) = ctx.db.game_world_entity().guid().find(row.actor) {
            for entry in [SOUTH, NORTH] {
                set_object(ctx, &actor, entry, false);
            }
        }
        consume(ctx, &mut row);
        for guid in row.summons {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(guid)
                .is_some_and(|unit| !unit.dead && unit.instance_id == row.instance)
            {
                creatures::despawn_creature_entity(ctx, guid);
            }
        }
    }
}

#[allow(clippy::excessive_precision)]
const PACKS: [(u8, u32, f32, f32, f32, f32); 33] = [
    (1, 6207, -566.8114, -111.7036, -151.1891, 5.986479),
    (1, 6207, -568.5875, -113.7559, -151.1869, 0.06981317),
    (1, 6207, -570.2333, -116.8126, -151.2272, 0.296706),
    (1, 6207, -550.6331, -108.7592, -153.965, 0.8901179),
    (
        1,
        6207,
        -558.9717,
        -115.0669,
        -151.8799,
        std::f32::consts::FRAC_PI_6,
    ),
    (1, 6207, -556.6719, -112.0526, -152.8255, 0.4886922),
    (1, 6207, -552.6419, -113.4385, -153.0727, 0.8028514),
    (1, 6207, -549.1248, -112.1469, -153.7987, 0.7504916),
    (1, 6207, -546.7435, -112.3051, -154.2225, 0.9250245),
    (2, 6207, -571.4071, -108.7721, -150.6547, 5.480334),
    (2, 6207, -573.797, -106.5265, -150.4106, 5.550147),
    (2, 6207, -576.3784, -108.0483, -150.4227, 5.585053),
    (2, 6207, -576.697, -111.7413, -150.6484, 5.759586),
    (3, 6207, -571.3161, -114.4412, -151.0931, 6.021386),
    (3, 6207, -570.3127, -111.7964, -151.04, 2.042035),
    (4, 6207, -474.5954, -104.074, -146.0483, 2.338741),
    (4, 6207, -477.9396, -108.6563, -145.7394, 1.553343),
    (4, 6207, -475.6625, -97.12168, -146.5959, 1.291544),
    (4, 6207, -480.5233, -88.40702, -146.3772, 3.001966),
    (5, 6207, -474.2943, -105.2212, -145.9747, 2.251475),
    (5, 6207, -481.1831, -101.4225, -146.377, 2.146755),
    (5, 6206, -475.0871, -100.016, -146.4382, 2.303835),
    (5, 6207, -478.8562, -106.9321, -145.8533, 1.658063),
    (6, 6207, -473.8762, -107.4022, -145.838, 2.024582),
    (6, 6207, -490.5134, -92.72843, -148.0954, 3.054326),
    (6, 6207, -491.401, -88.25341, -148.0358, 3.560472),
    (6, 6207, -479.1431, -106.227, -145.9097, 1.727876),
    (6, 6207, -475.3185, -101.4804, -146.2717, 2.234021),
    (6, 6207, -485.1559, -89.57419, -146.9299, 3.071779),
    (6, 6207, -482.2516, -96.80614, -146.6596, 2.303835),
    (6, 6207, -477.9874, -92.82047, -146.6944, 3.124139),
    (7, 7361, -476.3761, -108.1901, -145.7763, 1.919862),
    (7, 6215, -473.1326, -103.0901, -146.1155, 2.042035),
];

fn summon(ctx: &ReducerContext, actor: &WorldEntity, row: &mut GrubbisEscort, pack: u8) {
    let exit = door(ctx, row.instance, if pack <= 3 { SOUTH } else { NORTH });
    for &(wave, entry, x, y, z, orientation) in &PACKS {
        if wave != pack {
            continue;
        }
        let location = SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 0,
            despawn: SummonDespawn::WithCorpse,
        };
        let guid = match creatures::place_temporary_summon(ctx, actor, entry, location) {
            Ok(id) => id,
            Err(error) => {
                spacetimedb::log::warn!("Blastmaster wave {pack}: {error}");
                continue;
            }
        };
        row.summons.push(guid);
        match entry {
            7361 => row.boss = guid,
            6215 => {
                row.chomper = guid;
                let pose = crate::world::position(ctx, actor);
                row.angle =
                    (pose.y - y).atan2(pose.x - x) - pose.orientation + std::f32::consts::TAU;
            }
            _ => {
                if let Some(go) = &exit {
                    let angle = ctx.random::<f32>() * std::f32::consts::TAU;
                    let _ = ScriptedMove {
                        to: (go.x + 2. * angle.cos(), go.y + 2. * angle.sin(), go.z),
                        run: true,
                        travel_ms: 0,
                        pathfinding: true,
                        inform_point: Some(1),
                    }
                    .start(ctx, guid);
                }
            }
        }
    }
}

fn emote(ctx: &ReducerContext, guid: u64, id: u32) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        let _ = creatures::rest::play_emote(ctx, unit, id, 0);
    }
}

fn prepare(ctx: &ReducerContext, guid: u64, active: bool) {
    emote(ctx, guid, if active { 69 } else { 0 });
    mobility::change_state(ctx, guid, |state| {
        state.react_state = if active { 0 } else { 2 };
        state.set_encounter_melee(!active);
    });
}

fn reached(point: u32) -> Option<(u8, u64)> {
    Some(match point {
        4 => (4, 1000),
        9 => (5, 2000),
        11 => (11, 15000),
        13 => (13, 10000),
        15 => (16, 5000),
        16 => (26, 15000),
        17 => (28, 10000),
        19 => (31, 2000),
        _ => return None,
    })
}

fn walk(ctx: &ReducerContext, actor: &WorldEntity, row: &mut GrubbisEscort) {
    let Some(node) = ctx
        .db
        .game_creature_script_waypoint()
        .by_path()
        .filter((4u8, EMI))
        .find(|p| p.point == row.point)
    else {
        return;
    };
    let guid = row.actor;
    let spline = ctx.db.game_creature_spline().guid().find(guid);
    let now = time::now_micros(ctx);
    if world::leg_in_flight(actor, spline.as_ref(), now) {
        row.walk_ms = 250;
        return;
    }
    if !row.moving {
        match row.point {
            10 => set_object(ctx, actor, SOUTH, true),
            12 => dialogue::say_by_guid(ctx, guid, 4133),
            16 => {
                dialogue::say_by_guid(ctx, guid, 4209);
                set_object(ctx, actor, NORTH, true);
            }
            _ => {}
        }
        row.moving = true;
    }
    let at = world::position_on_leg(actor, spline.as_ref(), now);
    if (at.x - node.x).hypot(at.y - node.y) > 0.5 {
        let _ = ScriptedMove {
            to: (node.x, node.y, node.z),
            run: false,
            travel_ms: 0,
            pathfinding: true,
            inform_point: None,
        }
        .start(ctx, guid);
        row.walk_ms = ctx
            .db
            .game_creature_spline()
            .guid()
            .find(guid)
            .map_or(500, |s| u64::from(s.dur_ms).max(1));
        return;
    }
    eventai::movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        MovementOperation::SetHome(eventai::HomePosition::Current),
    );
    if let Some((phase, delay)) = reached(row.point) {
        row.phase = phase;
        row.phase_ms = delay;
    }
    match row.point {
        11 | 13 | 16 | 17 => prepare(ctx, guid, true),
        15 => {
            look(ctx, actor, SOUTH);
            dialogue::say_by_guid(ctx, guid, 4135);
        }
        _ => {}
    }
    row.walk_ms = if matches!(row.point, 15 | 19) {
        0
    } else {
        u64::from(node.wait_ms) + 1
    };
    row.point += 1;
    row.moving = false;
}

// (Emi's broadcast, pack, delay until next phase). Zero waits for a waypoint
// or Grubbis's death. The empty phases preserve the charge preparation windows.
fn phase_data(phase: u8) -> (u32, u8, u64) {
    match phase {
        1 => (4050, 0, 5000),
        2 => (4051, 0, 3500),
        3 => (0, 0, 0),
        4 => (4052, 0, 0),
        5 => (4129, 0, 6000),
        6 => (4130, 0, 9000),
        7 => (0, 0, 2000),
        8 => (4131, 0, 5000),
        9 => (4132, 0, 2000),
        10 => (0, 1, 0),
        11 => (0, 2, 1),
        12 | 27 => (0, 0, 0),
        13 => (0, 3, 11000),
        14 | 29 => (0, 0, 1),
        15 => (4134, 0, 0),
        16 => (4136, 0, 5000),
        17 | 37 => (4137, 0, if phase == 17 { 1000 } else { 2000 }),
        18 | 39 => (0, 0, 500),
        19 | 35 => (0, 0, 5000),
        20 => (0, 0, 6000),
        21 => (4206, 0, 6000),
        22 => (4207, 0, 3000),
        23 => (0, 0, 3000),
        24 => (4208, 0, 8000),
        25 => (0, 4, 0),
        26 => (0, 5, 1),
        28 => (0, 6, 10000),
        30 => (4325, 0, 0),
        31 => (4326, 0, 5000),
        32 => (4327, 0, 1000),
        33 => (0, 7, 1000),
        34 => (0, 0, 0),
        36 => (4329, 0, 5000),
        38 => (0, 0, 1000),
        40 => (0, 0, 8000),
        41 => (4446, 0, 0),
        _ => unreachable!(),
    }
}

fn charge(phase: u8) -> Option<(bool, usize)> {
    match phase {
        11 | 13 | 26 | 28 => Some((phase >= 26, usize::from(matches!(phase, 13 | 28)))),
        _ => None,
    }
}

fn advance(ctx: &ReducerContext, actor: &WorldEntity, row: &mut GrubbisEscort) {
    let guid = row.actor;
    let phase = row.phase;
    let (line, pack, delay) = phase_data(phase);
    if pack != 0 {
        summon(ctx, actor, row, pack);
    }
    if let Some((north, index)) = charge(phase) {
        plant(ctx, row, north, index);
        prepare(ctx, guid, false);
    }
    match phase {
        1 => {
            let _ = apply_relay_faction(ctx, guid, 113, false);
            if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) {
                unit.dynamic_flags = 0;
                unit.update(ctx);
            }
        }
        3 => row.walk_ms = 2500,
        7 => look(ctx, actor, SOUTH),
        15 => {
            let _ = eventai::movement::apply_relay_facing(ctx, guid, Some(row.player));
        }
        18 | 39 | 41 => {
            let id = match phase {
                18 => 12159,
                39 => 12158,
                _ => 11542,
            };
            let request = CastRequest::new(guid, id, actor.level as u8, guid);
            let _ = spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
        }
        19 | 40 => {
            set_object(ctx, actor, if phase == 19 { SOUTH } else { NORTH }, false);
            consume(ctx, row);
        }
        20 => emote(ctx, guid, 4),
        23 | 31 => look(ctx, actor, NORTH),
        25 => row.walk_ms = 1,
        34 => dialogue::say_by_guid(ctx, row.boss, 4328),
        35 => {
            look(ctx, actor, NORTH);
            emote(ctx, guid, 4);
        }
        38 => emote(ctx, guid, 25),
        _ => {}
    }
    if line != 0 {
        dialogue::say_by_guid(ctx, guid, line);
    }
    row.phase += 1;
    row.phase_ms = delay;
}

fn elapsed(timer: &mut u64, diff: u64) -> bool {
    if *timer == 0 {
        return false;
    }
    *timer = timer.saturating_sub(diff);
    *timer == 0
}

#[reducer]
pub fn advance_grubbis(ctx: &ReducerContext, row: GrubbisEscort) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let rows = ctx.db.game_grubbis_escort();
    if !rows.scheduled_id().delete(row.scheduled_id)
        || !crate::instance::run_is_live(ctx, row.instance, MAP)
        || creatures::current_life_seq(ctx, row.actor) != row.life
    {
        return;
    }
    let Some(actor) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.actor)
        .filter(|u| !u.dead && u.instance_id == row.instance && u.entry == EMI)
    else {
        return;
    };
    let mut row = row;
    let now = time::now_ms(ctx);
    let diff = now.saturating_sub(row.checked_ms);
    row.checked_ms = now;
    // A hit can flag Emi in combat while she refuses to attack during planting.
    let planting = charge(row.phase).is_some() && row.phase_ms != 0;
    let paused =
        (!planting && actor.in_combat()) || eventai::movement::returning_home(ctx, row.actor);
    if !paused {
        let walk_due = elapsed(&mut row.walk_ms, diff);
        if elapsed(&mut row.phase_ms, diff) {
            advance(ctx, &actor, &mut row);
        }
        if walk_due {
            walk(ctx, &actor, &mut row);
        }
    }
    if row.phase > 41 {
        return;
    }
    let delay = if paused {
        500
    } else {
        [row.phase_ms, row.walk_ms]
            .into_iter()
            .filter(|&ms| ms > 0)
            .min()
            .map_or(60000, |ms| ms.min(500))
    };
    row.scheduled_id = 0;
    row.scheduled_at = schedule(ctx, delay);
    rows.insert(row);
}

#[test]
fn emi_restarts_after_failure_and_waits_for_grubbis_before_the_north_blast() {
    assert!(available(ENCOUNTER_NOT_STARTED));
    assert!(available(ENCOUNTER_FAILED));
    assert!(!available(ENCOUNTER_IN_PROGRESS));
    assert!(!available(ENCOUNTER_DONE));
    let mut waves = Vec::new();
    let mut charges = Vec::new();
    let mut phase = 1;
    for point in [4, 9, 11, 13, 15, 16, 17, 19] {
        while phase_data(phase).2 != 0 {
            phase += 1;
        }
        assert_eq!(phase + 1, reached(point).unwrap().0);
        phase += 1;
    }
    for phase in 1..=34 {
        let (_, pack, _) = phase_data(phase);
        if pack != 0 {
            waves.push(PACKS.iter().filter(|spawn| spawn.0 == pack).count());
        }
        if let Some(slot) = charge(phase) {
            charges.push(slot);
        }
    }
    assert_eq!(waves, [9, 4, 2, 4, 4, 8, 2]);
    assert_eq!(charges, [(false, 0), (false, 1), (true, 0), (true, 1)]);
    assert_eq!((PACKS[31].1, PACKS[32].1), (7361, 6215));
    let mut wait = phase_data(34).2;
    assert!(!elapsed(&mut wait, 60000));
    assert_eq!((35..39).map(|step| phase_data(step).2).sum::<u64>(), 13000);
    assert_eq!(phase_data(41), (4446, 0, 0));
}
