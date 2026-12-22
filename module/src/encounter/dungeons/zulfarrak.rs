//! vMaNGOS d9173eca, tanaris/zulfarrak/{zulfarrak,instance_zulfarrak}.cpp.
use super::*;
use crate::creatures::{
    eventai::{self, mobility::SummonDespawn},
    leg::ScriptedMove,
    place_temporary_summon, SummonLocation,
};
use crate::encounter::{get_encounter_data, ENCOUNTER_NOT_STARTED};
use crate::game_melee_attack;
use spacetimedb::{rand::Rng, reducer, table, ScheduleAt, SpacetimeType, TimeDuration};

pub(super) const MAP: u32 = 209;
const PYRAMID: u32 = key(MAP, 1);
const GAHZRILLA: u32 = key(MAP, 2);
pub(super) const END_DOOR: u32 = key(MAP, 3);
const ANTUSUL: u32 = key(MAP, 5);
const CAGES_OPEN: u32 = 1;
const FIRST: u32 = 3;
const BETWEEN: u32 = 4;
const SECOND: u32 = 5;
const DESCENDING: u32 = 6;
const THIRD: u32 = 7;
const CLEARED: u32 = 8;

#[derive(SpacetimeType)]
pub enum ZulFarrakAction {
    Skeleton,
    Hatch,
    Pyramid(PyramidWave),
    Retort(u64),
    Betray(u64),
}

#[derive(SpacetimeType)]
pub struct PyramidWave {
    pub adds: Vec<u64>,
    pub sent: u32,
    pub group: u32,
    pub next_ms: u64,
}

#[table(
    accessor = game_zulfarrak_timer,
    name = "volatile_game_zulfarrak_timer",
    scheduled(advance_zulfarrak),
    index(accessor = by_instance, btree(columns = [instance])),
)]
pub struct ZulFarrakTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub instance: u64,
    #[unique]
    pub actor: u64,
    pub action: ZulFarrakAction,
}
crate::outside_table_catalog!(game_zulfarrak_timer);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_zulfarrak_timer().by_instance().delete(instance);
}

fn arm(ctx: &ReducerContext, instance: u64, actor: u64, ms: i64, action: ZulFarrakAction) {
    let timers = ctx.db.game_zulfarrak_timer();
    timers.actor().delete(actor);
    let now = crate::time::now(ctx);
    let due = now
        .checked_add(TimeDuration::from_micros(ms * 1000))
        .unwrap_or(now);
    timers.insert(ZulFarrakTimer {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        instance,
        actor,
        action,
    });
}

fn member(ctx: &ReducerContext, instance: u64, entry: u32) -> Option<WorldEntity> {
    ctx.db
        .game_creature_spawn()
        .by_entry_map()
        .filter((entry, MAP))
        .find(|s| s.instance_id == instance)
        .and_then(|s| ctx.db.game_world_entity().guid().find(s.guid))
        .filter(|u| u.entry == entry && u.instance_id == instance && u.map_id == MAP && !u.dead)
}

fn say(ctx: &ReducerContext, guid: u64, text: u32) {
    if let Some(actor) = ctx.db.game_world_entity().guid().find(guid) {
        dialogue::say(ctx, actor, text);
    }
}

fn move_to(
    ctx: &ReducerContext,
    guid: u64,
    to: (f32, f32, f32),
    run: bool,
    inform_point: Option<u32>,
) {
    if let Err(error) = (ScriptedMove {
        to,
        run,
        travel_ms: 0,
        pathfinding: true,
        inform_point,
    })
    .start(ctx, guid)
    {
        spacetimedb::log::warn!("Zul'Farrak movement for {guid}: {error}");
    }
}

// OnCreatureCreate latches the first summon even if it later dies or despawns.
pub(crate) fn duplicate_gahzrilla(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if unit.entry != 7273 || unit.map_id != MAP || unit.instance_id == 0 {
        return false;
    }
    if get_encounter_state(ctx, unit.instance_id, GAHZRILLA) != ENCOUNTER_NOT_STARTED {
        return true;
    }
    upsert_state_row(ctx, unit.instance_id, GAHZRILLA, ENCOUNTER_IN_PROGRESS, 1);
    false
}

const WARD_SPELL: u32 = 11088;

fn skeleton_delay(success: bool) -> i64 {
    if success {
        5000
    } else {
        400
    }
}

// The named ward AI takes precedence over TotemAI, including out of combat.
pub(crate) fn ward(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if unit.entry != 7785 || unit.map_id != MAP || unit.instance_id == 0 {
        return false;
    }
    arm(
        ctx,
        unit.instance_id,
        unit.guid,
        skeleton_delay(true),
        ZulFarrakAction::Skeleton,
    );
    true
}

const BROOD: [(f32, f32, f32, f32); 4] = [
    (1823.4152, 748.2975, 20.794931, 3.944444),
    (1786.0192, 743.39905, 15.481779, 6.108652),
    (1827.4606, 738.0324, 19.131363, 3.385939),
    (1810.1965, 749.8732, 17.597878, 4.555309),
];

fn can_ambush(fighting: bool, state: u32) -> bool {
    !fighting && state == 0
}

pub(crate) fn ambush(ctx: &ReducerContext, boss: WorldEntity) -> bool {
    let instance = boss.instance_id;
    if boss.map_id != MAP
        || instance == 0
        || !crate::instance::run_is_live(ctx, instance, MAP)
        || !can_ambush(boss.in_combat(), get_encounter_data(ctx, instance, ANTUSUL))
    {
        return false;
    }
    use crate::encounter::{notify_from_eventai, EncounterBinding, EncounterSignal};
    if notify_from_eventai(
        ctx,
        boss.guid,
        EncounterBinding::ZulFarrakAntusul,
        EncounterSignal::Begin,
    )
    .is_err()
    {
        return false;
    }
    arm(ctx, instance, boss.guid, 1200, ZulFarrakAction::Hatch);
    dialogue::say(ctx, boss, 4166);
    true
}

fn hatch(ctx: &ReducerContext, boss: &WorldEntity) {
    for (x, y, z, orientation) in BROOD {
        match place_temporary_summon(
            ctx,
            boss,
            8138,
            SummonLocation {
                x,
                y,
                z,
                orientation,
                lifetime_ms: 0,
                despawn: SummonDespawn::TimedOrDead,
            },
        ) {
            Ok(guid) => eventai::start_zone_combat(ctx, guid),
            Err(error) => spacetimedb::log::warn!("Antu'sul broodling: {error}"),
        }
    }
    if !boss.dead && !boss.in_combat() {
        move_to(ctx, boss.guid, (1805.1337, 740.3493, 14.763382), true, None);
    }
}

type Point = (f32, f32, f32);
// Ordered by entry 7604..=7608, Bly, Raven, Oro, Weegli, Murta.
const STAIRS: [Point; 5] = [
    (1887.17, 1263.72, 41.484),
    (1890.76, 1265.82, 41.43),
    (1883.3, 1272.53, 41.87),
    (1883.87, 1263.49, 41.55),
    (1886.48, 1272.76, 41.76),
];
const BASE: [Point; 5] = [
    (1887.92, 1228.179, 9.98),
    (1883.68, 1227.95, 9.543),
    (1897.23, 1228.34, 9.43),
    (1878.02, 1227.65, 9.485),
    (1891.57, 1228.68, 9.69),
];
const FINISH: [Point; 5] = [
    (1883.82, 1200.83, 8.87),
    (1874.11, 1206.17, 8.87),
    (1894.5, 1204.4, 8.87),
    (1877.52, 1199.63, 8.87),
    (1891.83, 1201.45, 8.87),
];

fn home(ctx: &ReducerContext, guid: u64, (x, y, z): Point, facing: f32) {
    let pose = eventai::HomePose {
        x: x.to_bits(),
        y: y.to_bits(),
        z: z.to_bits(),
        facing: facing.to_bits(),
    };
    eventai::movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        eventai::MovementOperation::SetHome(eventai::HomePosition::Provided(pose)),
    );
}

fn phase(ctx: &ReducerContext, instance: u64, value: u32) {
    upsert_state_row(
        ctx,
        instance,
        PYRAMID,
        if value == CLEARED {
            ENCOUNTER_DONE
        } else {
            ENCOUNTER_IN_PROGRESS
        },
        value,
    );
}

fn position_crew(ctx: &ReducerContext, instance: u64, stage: u32) {
    let positions = match stage {
        CAGES_OPEN => STAIRS,
        THIRD => BASE,
        CLEARED => FINISH,
        _ => return,
    };
    let heal = stage == CLEARED && member(ctx, instance, 7607).is_some();
    for (entry, to) in (7604..=7608).zip(positions) {
        let Some(mut unit) = member(ctx, instance, entry) else {
            continue;
        };
        let guid = unit.guid;
        let facing = if stage == CAGES_OPEN {
            4.7
        } else {
            crate::world::position(ctx, &unit).orientation
        };
        if heal {
            unit.health = unit.max_health;
            unit.update(ctx);
        }
        if stage == CAGES_OPEN {
            let _ = apply_relay_faction(ctx, guid, 250, false);
        }
        home(ctx, guid, to, facing);
        move_to(
            ctx,
            guid,
            to,
            false,
            (stage == CAGES_OPEN && entry == 7607).then_some(1),
        );
    }
}

pub(crate) fn open_cages(ctx: &ReducerContext, go: &GameObject) {
    if go.map_id == MAP
        && go.instance_id != 0
        && get_encounter_data(ctx, go.instance_id, PYRAMID) == 0
    {
        phase(ctx, go.instance_id, CAGES_OPEN);
        position_crew(ctx, go.instance_id, CAGES_OPEN);
    }
}
const FIRST_SPAWNS: &[(u32, f32, f32)] = &[
    (7789, 1894.64, 1206.29),
    (7787, 1890.08, 1218.68),
    (8876, 1883.76, 1222.3),
    (7789, 1874.18, 1221.24),
    (7787, 1892.28, 1225.49),
    (7788, 1889.94, 1212.21),
    (7787, 1879.02, 1223.06),
    (7789, 1874.45, 1204.44),
    (8876, 1898.23, 1217.97),
    (7787, 1882.07, 1225.7),
    (8877, 1896.46, 1205.62),
    (7787, 1886.97, 1225.86),
    (7787, 1894.72, 1221.91),
    (7787, 1883.5, 1218.25),
    (7787, 1886.93, 1221.4),
    (8876, 1889.82, 1222.51),
    (7788, 1893.07, 1215.26),
    (7788, 1878.57, 1214.16),
    (7788, 1883.74, 1212.35),
    (8877, 1877.0, 1207.27),
    (8877, 1873.63, 1204.65),
    (8876, 1877.4, 1216.41),
    (8877, 1899.63, 1202.52),
];
const SECOND_SPAWNS: &[(u32, f32, f32)] = &[
    (7789, 1902.83, 1223.41),
    (8876, 1889.82, 1222.51),
    (7787, 1883.5, 1218.25),
    (7788, 1883.74, 1212.35),
    (8877, 1877.0, 1207.27),
    (7787, 1890.08, 1218.68),
    (7789, 1894.64, 1206.29),
    (8876, 1877.4, 1216.41),
    (7787, 1892.28, 1225.49),
    (7788, 1893.07, 1215.26),
    (8877, 1896.46, 1205.62),
    (7789, 1874.45, 1204.44),
    (7789, 1874.18, 1221.24),
    (7787, 1879.02, 1223.06),
    (8876, 1898.23, 1217.97),
    (7787, 1882.07, 1225.7),
    (8877, 1873.63, 1204.65),
    (7787, 1886.97, 1225.86),
    (7788, 1878.57, 1214.16),
    (7787, 1894.72, 1221.91),
    (7787, 1886.93, 1221.4),
    (8876, 1883.76, 1222.3),
    (7788, 1889.94, 1212.21),
    (8877, 1899.63, 1202.52),
];
const THIRD_SPAWNS: &[(u32, f32, f32)] = &[
    (7788, 1878.57, 1214.16),
    (7787, 1894.72, 1221.91),
    (7787, 1886.93, 1221.4),
    (8876, 1883.76, 1222.3),
    (7788, 1889.94, 1212.21),
    (7275, 1889.23, 1207.72),
    (7796, 1879.77, 1207.96),
];

// Keep the exact summon order. Dead members consume their slot in a stair group.
impl PyramidWave {
    fn cleared(&self, alive: impl FnMut(u64) -> bool) -> bool {
        !self.adds.iter().copied().any(alive)
    }

    fn group_due(&mut self, now: u64) -> &[u64] {
        if now < self.next_ms || self.sent as usize >= self.adds.len() {
            return &[];
        }
        let first = self.sent as usize;
        self.sent = (self.sent + self.group).min(self.adds.len() as u32);
        self.group += 1;
        self.next_ms = now + 10000;
        &self.adds[first..self.sent as usize]
    }
}

fn spawn_wave(ctx: &ReducerContext, instance: u64, actor: u64, stage: u32) {
    let spawns = match stage {
        FIRST => FIRST_SPAWNS,
        SECOND => SECOND_SPAWNS,
        DESCENDING => THIRD_SPAWNS,
        _ => return,
    };
    // Use a cage as the non-unit origin so no prisoner's death owns the summons.
    let Some(cage) = (141070u32..=141074).find_map(|entry| {
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((entry, MAP, instance))
            .next()
    }) else {
        return;
    };
    let mut adds = Vec::with_capacity(spawns.len());
    for &(entry, x, y) in spawns {
        match eventai::mobility::place_object_summon(
            ctx,
            &cage,
            entry,
            SummonLocation {
                x,
                y,
                z: 8.87,
                orientation: 0.,
                lifetime_ms: 0,
                despawn: SummonDespawn::WithCorpse,
            },
        ) {
            Ok(guid) => adds.push(guid),
            Err(error) => spacetimedb::log::warn!("Pyramid add {entry}: {error}"),
        }
    }
    phase(ctx, instance, stage);
    let wave = PyramidWave {
        adds,
        sent: 0,
        group: 2,
        next_ms: 0,
    };
    if stage == DESCENDING {
        arm(ctx, instance, actor, 5000, ZulFarrakAction::Pyramid(wave));
    } else {
        update_wave(ctx, instance, actor, wave);
    }
}

fn update_wave(ctx: &ReducerContext, instance: u64, actor: u64, mut wave: PyramidWave) {
    let stage = get_encounter_data(ctx, instance, PYRAMID);
    let alive = |guid: u64| {
        ctx.db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|u| !u.dead && u.instance_id == instance && u.map_id == MAP)
    };
    match stage {
        BETWEEN => return spawn_wave(ctx, instance, actor, SECOND),
        DESCENDING => {
            phase(ctx, instance, THIRD);
            position_crew(ctx, instance, THIRD);
        }
        FIRST | SECOND | THIRD if wave.cleared(alive) => {
            match stage {
                FIRST => {
                    phase(ctx, instance, BETWEEN);
                    wave.adds.clear();
                    arm(ctx, instance, actor, 10000, ZulFarrakAction::Pyramid(wave));
                }
                SECOND => spawn_wave(ctx, instance, actor, DESCENDING),
                _ => {
                    phase(ctx, instance, CLEARED);
                    position_crew(ctx, instance, CLEARED);
                }
            }
            return;
        }
        FIRST | SECOND => {
            for &guid in wave.group_due(crate::time::now_ms(ctx)) {
                if alive(guid) {
                    move_to(
                        ctx,
                        guid,
                        (ctx.rng().gen_range(1880..=1890) as f32, 1274., 42.),
                        true,
                        None,
                    );
                }
            }
        }
        THIRD => {}
        _ => return,
    }
    arm(ctx, instance, actor, 1000, ZulFarrakAction::Pyramid(wave));
}

fn menu(entry: u32, stage: u32) -> Option<(u32, Option<&'static str>)> {
    const CHALLENGE: &str =
        "That's it! I'm tired of helping you out.  It's time we settled things on the battlefield!";
    Some(match (entry, stage) {
        (7604, 0) => (1515, None),
        (7604, CLEARED) => (1517, Some(CHALLENGE)),
        (7604, _) => (1516, None),
        (7607, 0) => (1511, None),
        (7607, CLEARED) => (1514, Some("Will you blow up that door now?")),
        (7607, _) => (1513, None),
        _ => return None,
    })
}

pub(crate) fn greeting(
    ctx: &ReducerContext,
    npc: &WorldEntity,
) -> Option<(u32, Option<&'static str>)> {
    if npc.map_id != MAP || npc.instance_id == 0 || !matches!(npc.entry, 7604 | 7607) {
        return None;
    }
    menu(npc.entry, get_encounter_data(ctx, npc.instance_id, PYRAMID))
}

pub(crate) fn select(ctx: &ReducerContext, npc: &WorldEntity, player: u64) {
    if !matches!(greeting(ctx, npc), Some((_, Some(_)))) {
        return;
    }
    if npc.entry == 7607 {
        destroy(ctx, npc);
    } else if ctx
        .db
        .game_zulfarrak_timer()
        .actor()
        .find(npc.guid)
        .is_none()
    {
        arm(
            ctx,
            npc.instance_id,
            npc.guid,
            5000,
            ZulFarrakAction::Retort(player),
        );
        say(ctx, npc.guid, 3882);
    }
}

fn destroy(ctx: &ReducerContext, npc: &WorldEntity) {
    if get_encounter_state(ctx, npc.instance_id, END_DOOR) != ENCOUNTER_NOT_STARTED {
        return;
    }
    upsert_state_row(ctx, npc.instance_id, END_DOOR, ENCOUNTER_IN_PROGRESS, 0);
    let _ = apply_relay_faction(ctx, npc.guid, 35, false);
    move_to(ctx, npc.guid, (1858.57, 1146.35, 14.745), true, Some(0));
    say(ctx, npc.guid, 3785);
}

pub(crate) fn weegli_attack(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    victim: u64,
    ready: bool,
    in_reach: bool,
) {
    use crate::spell::{CastRequest, CreatureSpellCasterAdmission};
    use lyracore_shared::constants::sheath_state;
    let sheath = if shoot(ready, in_reach) {
        let request = CastRequest::new(unit.guid, 6660, unit.level as u8, victim);
        let _ = crate::spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
        sheath_state::RANGED
    } else {
        sheath_state::MELEE
    };
    if unit.unit_bytes_2 & 0xff != u32::from(sheath) {
        if let Some(fresh) = ctx.db.game_world_entity().guid().find(unit.guid) {
            let _ = crate::world::apply_set_sheathed(ctx, fresh, sheath);
        }
    }
}

fn shoot(ready: bool, in_reach: bool) -> bool {
    ready && !in_reach
}

pub(crate) fn assist(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    if unit.entry != 7607
        || unit.map_id != MAP
        || get_encounter_data(ctx, unit.instance_id, PYRAMID) == CLEARED
    {
        return;
    }
    for entry in [7606, 7608, 7604] {
        if let Some(ally) = member(ctx, unit.instance_id, entry) {
            if ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(ally.guid)
                .is_none()
            {
                crate::combat::arm_creature_engagement(ctx, ally.guid, target, true);
            }
        }
    }
}

fn betray(ctx: &ReducerContext, bly: &WorldEntity, player: u64) {
    let _ = apply_relay_faction(ctx, bly.guid, 14, false);
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(player)
        .is_some_and(|u| {
            u.is_player() && !u.dead && u.map_id == MAP && u.instance_id == bly.instance_id
        })
    {
        crate::combat::arm_creature_engagement(ctx, bly.guid, player, false);
    }
    if let Some(weegli) = member(ctx, bly.instance_id, 7607) {
        destroy(ctx, &weegli);
        dialogue::say(ctx, weegli, 3811);
    }
    for entry in [7605, 7606, 7608] {
        if let Some(crew) = member(ctx, bly.instance_id, entry) {
            let _ = apply_relay_faction(ctx, crew.guid, 14, false);
        }
    }
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    let instance = unit.instance_id;
    if unit.map_id != MAP || unit.entry != 7607 || unit.dead || instance == 0 {
        return;
    }
    let guid = unit.guid;
    match (get_encounter_data(ctx, instance, PYRAMID), point) {
        (CAGES_OPEN, 1) => {
            say(ctx, unit.guid, 3744);
            move_to(ctx, guid, (1883.27, 1268.72, 41.73), true, Some(2));
            spawn_wave(ctx, instance, guid, FIRST);
        }
        (FIRST, 2) => {
            let to = (1888.55, 1272.19, 41.67);
            home(ctx, guid, to, 4.7);
            move_to(ctx, guid, to, true, None);
        }
        (CLEARED, 0) if get_encounter_state(ctx, instance, END_DOOR) == ENCOUNTER_IN_PROGRESS => {
            let charge = ObjectSummon {
                entry: 144065,
                seconds: 30,
                x_bits: 1856.3142f32.to_bits(),
                y_bits: 1144.9905f32.to_bits(),
                z_bits: 15.486275f32.to_bits(),
                orientation_bits: 5.6635f32.to_bits(),
            };
            let _ = charge.place_at(
                ctx,
                (MAP, instance),
                crate::world::position(ctx, unit),
                guid,
                [0.; 4],
            );
            move_to(ctx, guid, (1863.77, 1176.99, 9.993), true, Some(1));
        }
        (CLEARED, 1) if get_encounter_state(ctx, instance, END_DOOR) == ENCOUNTER_IN_PROGRESS => {
            if let Some(charge) = ctx
                .db
                .game_gameobject()
                .by_template_scope()
                .filter((144065u32, MAP, instance))
                .find(|go| crate::gameobject::script::creator(ctx, go.guid) == guid)
            {
                crate::gameobject::cast_object_spell(
                    ctx,
                    unit,
                    charge.guid,
                    [charge.x, charge.y, charge.z],
                    13259,
                );
                crate::gameobject::deactivate_from_script(ctx, charge, 0);
            }
            set_object(ctx, unit, 146084, true);
            upsert_state_row(ctx, instance, END_DOOR, ENCOUNTER_DONE, 3);
            if let Some(chief) = member(ctx, instance, 7267) {
                dialogue::say(ctx, chief, 6067);
            }
            move_to(ctx, guid, (1827.1, 1184., 8.993), true, Some(2));
        }
        (CLEARED, 2) if get_encounter_state(ctx, instance, END_DOOR) == ENCOUNTER_DONE => {
            let _ = eventai::mobility::force_despawn(ctx, guid, 0);
        }
        _ => {}
    }
}

#[reducer]
pub fn advance_zulfarrak(ctx: &ReducerContext, timer: ZulFarrakTimer) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    if !ctx
        .db
        .game_zulfarrak_timer()
        .scheduled_id()
        .delete(timer.scheduled_id)
    {
        return;
    }
    let instance = timer.instance;
    if !crate::instance::run_is_live(ctx, instance, MAP) {
        return;
    }
    if let ZulFarrakAction::Pyramid(wave) = timer.action {
        return update_wave(ctx, instance, timer.actor, wave);
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.actor)
        .filter(|u| u.map_id == MAP && u.instance_id == instance)
    else {
        return;
    };
    match timer.action {
        ZulFarrakAction::Skeleton if unit.entry == 7785 && !unit.dead => {
            let cast = crate::spell::cast_triggered(
                ctx,
                unit.guid,
                WARD_SPELL,
                unit.level as u8,
                unit.guid,
            );
            arm(
                ctx,
                instance,
                unit.guid,
                skeleton_delay(cast.is_ok()),
                ZulFarrakAction::Skeleton,
            );
        }
        ZulFarrakAction::Hatch if unit.entry == 8127 => hatch(ctx, &unit),
        ZulFarrakAction::Retort(player) if unit.entry == 7604 && !unit.dead => {
            arm(
                ctx,
                instance,
                unit.guid,
                5000,
                ZulFarrakAction::Betray(player),
            );
            dialogue::say(ctx, unit, 3884);
        }
        ZulFarrakAction::Betray(player) if unit.entry == 7604 && !unit.dead => {
            betray(ctx, &unit, player)
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_door_reopens_only_for_the_zulfarrak_door_field() {
        assert_eq!(gate(209, 146084), Some(key(209, 3)));
        assert_eq!(gate(209, 141070), None);
        assert_eq!(gate(109, 146084), None);
    }

    #[test]
    fn antusul_hatches_four_only_from_idle_not_started() {
        assert!(can_ambush(false, 0));
        assert!(!can_ambush(true, 0));
        for state in 1..=3 {
            assert!(!can_ambush(false, state));
        }
        assert_eq!(BROOD.len(), 4);
        assert_eq!(BROOD[3], (1810.1965, 749.8732, 17.597878, 4.555309));
    }

    #[test]
    fn the_ward_rearms_after_five_seconds_and_retries_a_refused_cast_earlier() {
        assert_eq!(WARD_SPELL, 11088);
        assert_eq!(skeleton_delay(true), 5000);
        assert!(skeleton_delay(false) < skeleton_delay(true));
    }

    #[test]
    fn weegli_shoots_only_on_a_ready_swing_outside_melee() {
        assert!(shoot(true, false));
        assert!(!shoot(true, true));
        assert!(!shoot(false, false));
        assert!(!shoot(false, true));
    }

    #[test]
    fn opening_the_cages_sends_five_prisoners_to_distinct_stair_positions() {
        assert_eq!(STAIRS[0], (1887.17, 1263.72, 41.484));
        assert_eq!(STAIRS[3], (1883.87, 1263.49, 41.55));
        for (index, point) in STAIRS.iter().enumerate() {
            assert!(!STAIRS[..index].contains(point));
            assert!(point.2 > 41.0 && BASE[index].2 < 10.0 && FINISH[index].2 == 8.87);
        }
    }

    #[test]
    fn pyramid_groups_grow_in_order_and_both_sent_and_waiting_trolls_hold_the_wave() {
        assert_eq!(
            [FIRST_SPAWNS.len(), SECOND_SPAWNS.len(), THIRD_SPAWNS.len()],
            [23, 24, 7]
        );
        assert_eq!(THIRD_SPAWNS[5].0, 7275);
        assert_eq!(THIRD_SPAWNS[6].0, 7796);
        let mut wave = PyramidWave {
            adds: (1..=7).collect(),
            sent: 0,
            group: 2,
            next_ms: 0,
        };
        assert_eq!(wave.group_due(10), [1, 2]);
        assert!(wave.group_due(10009).is_empty());
        assert!(!wave.cleared(|guid| guid == 1));
        assert!(!wave.cleared(|guid| guid == 7));
        assert_eq!(wave.group_due(10010), [3, 4, 5]);
        assert_eq!(wave.group_due(20010), [6, 7]);
        assert!(wave.group_due(30010).is_empty());
        assert!(!wave.cleared(|guid| guid == 2));
        assert!(wave.cleared(|_| false));
    }

    #[test]
    fn bly_and_weegli_offer_actions_only_after_the_final_wave() {
        for (entry, before, during, after) in [(7604, 1515, 1516, 1517), (7607, 1511, 1513, 1514)] {
            assert_eq!(menu(entry, 0), Some((before, None)));
            for stage in CAGES_OPEN..=THIRD {
                assert_eq!(menu(entry, stage), Some((during, None)));
            }
            let (text, choice) = menu(entry, CLEARED).unwrap();
            assert_eq!(text, after);
            assert!(choice.is_some());
        }
        assert_eq!(menu(7605, CLEARED), None);
    }
}
