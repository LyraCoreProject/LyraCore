//! vMaNGOS boss_kelthuzad.cpp, the introduction and the call for Guardians of Icecrown.
use super::*;
use crate::encounter::ENCOUNTER_NOT_STARTED;
use crate::{game_threat, world};
use lyracore_shared::constants::unit_flags::{IMMUNE_TO_PLAYER, NOT_SELECTABLE};
use spacetimedb::rand::Rng;

const ID: u32 = key(MAP, 14);
const CHANNEL: u32 = 29423;
const PROTECTED: u32 = NOT_SELECTABLE | IMMUNE_TO_PLAYER;
const GUARDIAN: u32 = 16441;
const WINDOWS: [[f32; 2]; 4] = [
    [3760.57, -5173.93],
    [3700.14, -5185.68],
    [3732.62, -5027.67],
    [3783.36, -5062.35],
];
const INTRO: u64 = 320_000;
const ABOMINATIONS: [u64; 14] = [
    44, 72, 100, 130, 153, 176, 193, 212, 232, 252, 268, 285, 300, 318,
];
const WEAVERS: [u64; 14] = [
    44, 68, 97, 130, 155, 170, 190, 213, 235, 256, 271, 285, 294, 300,
];

const ALCOVES: [[f32; 2]; 7] = [
    [3768.40, -5072.00],
    [3729.30, -5044.10],
    [3683.00, -5054.05],
    [3654.15, -5093.48],
    [3664.55, -5140.50],
    [3704.00, -5170.00],
    [3751.95, -5158.90],
];
const WEAVER_POS: [[f32; 2]; 7] = [
    [3754.95, -5164.93],
    [3701.89, -5176.95],
    [3656.83, -5145.56],
    [3647.53, -5093.56],
    [3678.48, -5050.46],
    [3730.87, -5035.93],
    [3774.78, -5067.68],
];
const ABOM_POS: [[f32; 2]; 21] = [
    [3740.70, -5160.89],
    [3756.42, -5151.09],
    [3748.99, -5155.72],
    [3694.11, -5163.96],
    [3713.90, -5168.14],
    [3704.76, -5166.21],
    [3661.65, -5132.06],
    [3672.37, -5147.84],
    [3666.83, -5139.67],
    [3658.81, -5086.46],
    [3654.80, -5104.04],
    [3656.76, -5095.47],
    [3691.83, -5052.45],
    [3675.15, -5062.94],
    [3683.48, -5057.71],
    [3738.15, -5050.12],
    [3717.76, -5046.03],
    [3728.48, -5047.99],
    [3772.53, -5083.21],
    [3760.03, -5064.65],
    [3765.85, -5073.22],
];

#[table(
    accessor = game_kel_thuzad_intro,
    name = "volatile_game_kel_thuzad_intro",
    scheduled(advance_kel_thuzad_intro),
)]
pub struct KelThuzadIntro {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
    pub boss: u64,
    pub start: u64,
    pub alcove_adds: Vec<u64>,
    pub soldiers: u32,
    pub next_soldier: u64,
    pub abominations: u32,
    pub weavers: u32,
    pub engaged: bool,
    pub announced: bool,
}
crate::outside_table_catalog!(game_kel_thuzad_intro);

fn due(ctx: &ReducerContext, ms: u64) -> ScheduleAt {
    time::schedule_time(
        ctx,
        Timestamp::from_micros_since_unix_epoch((ms * 1000) as i64),
    )
}

fn summon_add(
    ctx: &ReducerContext,
    boss: &WorldEntity,
    entry: u32,
    [x, y]: [f32; 2],
    target: Option<&WorldEntity>,
) -> Option<u64> {
    let (orientation, lifetime_ms, despawn) = match target {
        Some(unit) => {
            let at = world::position(ctx, unit);
            (
                (at.y - y).atan2(at.x - x),
                1000,
                mobility::SummonDespawn::TimedOutOfCombat,
            )
        }
        None if entry == GUARDIAN => (0.0, 0, mobility::SummonDespawn::Manual),
        None => (
            ctx.rng().gen_range(0.0..std::f32::consts::TAU),
            0,
            mobility::SummonDespawn::Manual,
        ),
    };
    place_temporary_summon(
        ctx,
        boss,
        entry,
        SummonLocation {
            x,
            y,
            z: 143.5,
            orientation,
            lifetime_ms,
            despawn,
        },
    )
    .ok()
}

fn can_pull(state: u8, live_run: bool) -> bool {
    live_run && state == ENCOUNTER_NOT_STARTED
}

pub(crate) fn pull(ctx: &ReducerContext, mut boss: WorldEntity) {
    let instance = boss.instance_id;
    if !can_pull(
        get_encounter_state(ctx, instance, ID),
        crate::instance::run_is_live(ctx, instance, MAP),
    ) {
        return;
    }
    set_object_in(ctx, MAP, instance, 181228, false);
    windows(ctx, instance, false);
    boss.health = boss.max_health;
    boss.unit_flags |= PROTECTED;
    let boss = boss.update(ctx);
    suspend_attacks(ctx, boss.guid, true);
    upsert_state_row(ctx, instance, ID, ENCOUNTER_IN_PROGRESS, 0);
    dialogue::say_by_guid(ctx, boss.guid, 12999);
    let _ = spell::cast_triggered(ctx, boss.guid, CHANNEL, boss.level as u8, boss.guid);
    let portal = ObjectSummon {
        entry: 181229,
        seconds: 7,
        x_bits: 3716.38f32.to_bits(),
        y_bits: (-5106.78f32).to_bits(),
        z_bits: 132.9f32.to_bits(),
        orientation_bits: 0,
    };
    if let Ok(mut go) = portal.place_at(
        ctx,
        (MAP, instance),
        world::position(ctx, &boss),
        boss.guid,
        [0.; 4],
    ) {
        go.state = 1;
        go.update(ctx);
    }
    let mut adds = Vec::new();
    for [x, y] in ALCOVES {
        for _ in 0..10 {
            let angle = ctx.rng().gen_range(0.0..std::f32::consts::TAU);
            let r = ctx.rng().gen_range(0.0f32..1.) + ctx.rng().gen_range(0.0f32..1.);
            let radius = 14. * if r > 1. { 1. - r } else { r };
            adds.extend(summon_add(
                ctx,
                &boss,
                16427,
                [x + angle.sin() * radius, y + angle.cos() * radius],
                None,
            ));
        }
    }
    for (entry, positions) in [(16428, ABOM_POS.as_slice()), (16429, WEAVER_POS.as_slice())] {
        for &pos in positions {
            adds.extend(summon_add(ctx, &boss, entry, pos, None));
        }
    }
    let start = time::now_ms(ctx);
    ctx.db.game_kel_thuzad_intro().insert(KelThuzadIntro {
        scheduled_id: 0,
        scheduled_at: due(ctx, start + 20_000),
        instance,
        boss: boss.guid,
        start,
        alcove_adds: adds,
        soldiers: 0,
        next_soldier: 20_000,
        abominations: 0,
        weavers: 0,
        engaged: false,
        announced: false,
    });
}

fn attack(ctx: &ReducerContext, boss: &WorldEntity, entry: u32) -> bool {
    let mut targets: Vec<_> = ctx
        .db
        .game_threat()
        .by_creature()
        .filter(boss.guid)
        .filter_map(|t| ctx.db.game_world_entity().guid().find(t.source_guid))
        .filter(|u| {
            u.is_player() && !u.dead && u.instance_id == boss.instance_id && u.map_id == MAP
        })
        .collect();
    if targets.is_empty() {
        return false;
    }
    targets.sort_unstable_by_key(|u| u.guid);
    let target = &targets[ctx.rng().gen_range(0..targets.len())];
    let (positions, facing) = if entry == GUARDIAN {
        (WINDOWS.as_slice(), None)
    } else {
        (ALCOVES.as_slice(), Some(target))
    };
    let pos = positions[ctx.rng().gen_range(0..positions.len())];
    let Some(add) = summon_add(ctx, boss, entry, pos, facing) else {
        return false;
    };
    eventai::start_zone_combat(ctx, add);
    crate::threat::add_threat(ctx, add, target.guid, 300);
    crate::combat::arm_creature_engagement(ctx, add, target.guid, false);
    true
}

fn dismiss(ctx: &ReducerContext, adds: Vec<u64>) {
    for guid in adds {
        if ctx.db.game_world_entity().guid().find(guid).is_some() {
            crate::creatures::despawn_creature_entity(ctx, guid);
        }
    }
}

pub(in crate::encounter::dungeons) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_icecrown_aid().instance().delete(instance);
    let guardians: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(GUARDIAN)
        .filter(|u| u.map_id == MAP && u.instance_id == instance && !u.is_player() && !u.dead)
        .map(|u| u.guid)
        .collect();
    for guid in guardians {
        if crate::combat::is_engaged(ctx, guid) {
            crate::combat::swing::evade(ctx, guid);
        } else {
            crate::creatures::despawn_creature_entity(ctx, guid);
        }
    }
    let timers = ctx.db.game_kel_thuzad_intro();
    if let Some(timer) = timers.instance().find(instance) {
        timers.instance().delete(instance);
        dismiss(ctx, timer.alcove_adds);
    }
}

pub(in crate::encounter::dungeons) fn reset(ctx: &ReducerContext, boss: &WorldEntity) {
    clear(ctx, boss.instance_id);
    windows(ctx, boss.instance_id, false);
    set_object_in(ctx, MAP, boss.instance_id, 181228, true);
    spell::strip_spell_auras(ctx, boss.guid, &[CHANNEL]);
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(boss.guid) {
        unit.unit_flags |= PROTECTED;
        unit.health = unit.max_health;
        unit.update(ctx);
    }
    upsert_state_row(ctx, boss.instance_id, ID, ENCOUNTER_NOT_STARTED, 0);
}

#[table(
    accessor = game_icecrown_aid,
    name = "volatile_game_icecrown_aid",
    scheduled(advance_icecrown_aid),
)]
pub struct IcecrownAid {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
    pub boss: u64,
    pub next: IcecrownEvent,
}
crate::outside_table_catalog!(game_icecrown_aid);

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum IcecrownEvent {
    Reply,
    Summon(u8),
}

impl IcecrownEvent {
    fn advance(self, reply: impl FnOnce(), summon: impl FnOnce() -> bool) -> Option<(Self, u64)> {
        match self {
            Self::Reply => {
                reply();
                Some((Self::Summon(5), 2000))
            }
            Self::Summon(remaining) => {
                if !summon() {
                    Some((self, 100))
                } else if remaining > 1 {
                    Some((Self::Summon(remaining - 1), 7000))
                } else {
                    None
                }
            }
        }
    }
}

fn windows(ctx: &ReducerContext, instance: u64, open: bool) {
    for entry in 181402..=181405 {
        set_object_in(ctx, MAP, instance, entry, open);
    }
}

pub(crate) fn request_aid(ctx: &ReducerContext, boss: &WorldEntity) {
    let instance = boss.instance_id;
    if boss.entry != 15990
        || boss.map_id != MAP
        || instance == 0
        || boss.is_player()
        || boss.unit_flags & PROTECTED != 0
        || boss.health == 0
        || u64::from(boss.health) * 5 >= u64::from(boss.max_health) * 2
        || get_encounter_state(ctx, instance, ID) != ENCOUNTER_IN_PROGRESS
        || crate::encounter::get_encounter_data(ctx, instance, ID) != 0
    {
        return;
    }
    upsert_state_row(ctx, instance, ID, ENCOUNTER_IN_PROGRESS, 1);
    dialogue::say_by_guid(ctx, boss.guid, 12998);
    windows(ctx, instance, true);
    ctx.db.game_icecrown_aid().insert(IcecrownAid {
        scheduled_id: 0,
        scheduled_at: due(ctx, time::now_ms(ctx) + 3000),
        instance,
        boss: boss.guid,
        next: IcecrownEvent::Reply,
    });
}

#[reducer]
pub fn advance_icecrown_aid(ctx: &ReducerContext, timer: IcecrownAid) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let mut timer = timer;
    if !ctx
        .db
        .game_icecrown_aid()
        .scheduled_id()
        .delete(timer.scheduled_id)
        || get_encounter_state(ctx, timer.instance, ID) != ENCOUNTER_IN_PROGRESS
    {
        return;
    }
    let Some(boss) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.boss)
        .filter(|u| !u.dead && u.map_id == MAP && u.instance_id == timer.instance)
    else {
        return;
    };
    let reply = || {
        if let Some(king) = ctx
            .db
            .game_world_entity()
            .by_entry()
            .filter(16980u32)
            .find(|u| u.map_id == MAP && u.instance_id == timer.instance && !u.is_player())
        {
            dialogue::say(ctx, king, 12994);
        }
    };
    let Some((next, delay)) = timer.next.advance(reply, || attack(ctx, &boss, GUARDIAN)) else {
        return;
    };
    timer.next = next;
    timer.scheduled_id = 0;
    timer.scheduled_at = due(ctx, time::now_ms(ctx) + delay);
    ctx.db.game_icecrown_aid().insert(timer);
}

fn next_wave(times: &[u64], count: u32) -> u64 {
    times.get(count as usize).map_or(u64::MAX, |s| s * 1000)
}

#[reducer]
pub fn advance_kel_thuzad_intro(ctx: &ReducerContext, timer: KelThuzadIntro) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let mut timer = timer;
    if !ctx
        .db
        .game_kel_thuzad_intro()
        .scheduled_id()
        .delete(timer.scheduled_id)
    {
        return;
    }
    let Some(mut boss) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.boss)
        .filter(|u| {
            !u.dead
                && u.instance_id == timer.instance
                && get_encounter_state(ctx, timer.instance, ID) == ENCOUNTER_IN_PROGRESS
        })
    else {
        dismiss(ctx, timer.alcove_adds);
        return;
    };
    let elapsed = time::now_ms(ctx).saturating_sub(timer.start);
    let next = if timer.announced {
        boss.unit_flags &= !PROTECTED;
        boss.update(ctx);
        suspend_attacks(ctx, timer.boss, false);
        spell::interrupt_cast(ctx, timer.boss);
        crate::threat::clear_for_unit(ctx, timer.boss);
        eventai::start_zone_combat(ctx, timer.boss);
        return;
    } else if elapsed >= INTRO {
        // UpdateP1 makes one last attempt per unfinished wave before the yell.
        if timer.weavers < WEAVERS.len() as u32 {
            attack(ctx, &boss, 16429);
        }
        if timer.abominations < ABOMINATIONS.len() as u32 {
            attack(ctx, &boss, 16428);
        }
        if timer.soldiers < 120 {
            attack(ctx, &boss, 16427);
        }
        dialogue::say_by_guid(ctx, boss.guid, ctx.rng().gen_range(12995..=12997));
        spell::strip_spell_auras(ctx, boss.guid, &[CHANNEL]);
        dismiss(ctx, std::mem::take(&mut timer.alcove_adds));
        timer.announced = true;
        elapsed + 15_000
    } else {
        if !timer.engaged {
            eventai::start_zone_combat(ctx, boss.guid);
            timer.engaged = true;
            if crate::threat::threat_list_len(ctx, boss.guid) == 0 {
                dismiss(ctx, timer.alcove_adds);
                reset(ctx, &boss);
                return;
            }
        }
        if elapsed >= timer.next_soldier {
            if attack(ctx, &boss, 16427) {
                timer.next_soldier = elapsed + (3750 - 25 * u64::from(timer.soldiers)).max(2000);
                timer.soldiers += 1;
                if timer.soldiers == 120 {
                    timer.next_soldier = u64::MAX;
                }
            } else {
                timer.next_soldier = elapsed + 100;
            }
        }
        if elapsed >= next_wave(&ABOMINATIONS, timer.abominations) {
            attack(ctx, &boss, 16428);
            timer.abominations += 1;
        }
        if elapsed >= next_wave(&WEAVERS, timer.weavers) {
            attack(ctx, &boss, 16429);
            timer.weavers += 1;
        }
        INTRO
            .min(timer.next_soldier)
            .min(next_wave(&ABOMINATIONS, timer.abominations))
            .min(next_wave(&WEAVERS, timer.weavers))
    };
    timer.scheduled_id = 0;
    timer.scheduled_at = due(ctx, timer.start + next);
    ctx.db.game_kel_thuzad_intro().insert(timer);
}

#[test]
fn the_lich_king_answers_before_five_guardians_and_a_failed_summon_preserves_the_wave() {
    let (mut event, delay) = IcecrownEvent::Reply.advance(|| {}, || false).unwrap();
    let mut at = 3000 + delay;
    assert_eq!(event.advance(|| {}, || false), Some((event, 100)));
    let mut arrivals = Vec::new();
    loop {
        arrivals.push(at);
        let Some((next, delay)) = event.advance(|| {}, || true) else {
            break;
        };
        event = next;
        at += delay;
    }
    assert_eq!(arrivals, [5000, 12000, 19000, 26000, 33000]);
}

#[test]
fn kel_thuzad_starts_only_once_in_a_live_run_and_fills_seven_alcoves() {
    assert!(can_pull(ENCOUNTER_NOT_STARTED, true));
    assert!(!can_pull(ENCOUNTER_NOT_STARTED, false));
    for state in [
        ENCOUNTER_IN_PROGRESS,
        ENCOUNTER_DONE,
        ENCOUNTER_FAILED,
        SPECIAL,
    ] {
        assert!(!can_pull(state, true));
    }
    assert_eq!(
        (ALCOVES.len() * 10, ABOM_POS.len(), WEAVER_POS.len()),
        (70, 21, 7)
    );
    assert_eq!(next_wave(&ABOMINATIONS, 0), 44_000);
    assert_eq!(next_wave(&WEAVERS, 13), 300_000);
    assert_eq!(next_wave(&WEAVERS, 14), u64::MAX);
}
