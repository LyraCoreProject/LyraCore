//! vMaNGOS d9173eca instance_blackrock_spire.cpp, TYPE_STADIUM.
use super::super::*;
use super::MAP;
use crate::creatures::{
    eventai::{
        self,
        mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
        MovementOperation, StartWaypoints,
    },
    place_temporary_summon, SummonLocation, TickScope,
};
use crate::{game_gameobject_template, time};
use spacetimedb::{rand::Rng, table, SpacetimeType};

pub(crate) const ID: u32 = key(MAP, 3);
const NEFARIUS: u32 = 10162;
pub(crate) const REND: u32 = 10429;
const SUMMON_REND: u32 = 16328;
const GYTH: u32 = 10339;
const ENTRY: u32 = 164726;
const COMBAT: u32 = 175185;
pub(crate) const EXIT: u32 = 175186;
const WAVES: [&[u32]; 7] = [
    &[10442, 10442, 10442, 10447],
    &[10442, 10442, 10442, 10447],
    &[10442, 10442, 10447, 10742],
    &[10442, 10442, 10447, 10742],
    &[10442, 10442, 10442, 10447, 10742],
    &[10442, 10442, 10447, 10447, 10742],
    &[10442, 10442, 10447, 10447, 10742],
];

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum StadiumPhase {
    Intro,
    Balcony,
    Wave(u8),
    Clearing,
    RendAttack,
    Warchief,
    Pacing,
    Gyth,
    Fighting,
    Departure,
}

#[table(
    accessor = game_stadium,
    name = "volatile_game_stadium",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct Stadium {
    #[primary_key]
    pub instance_id: u64,
    pub due_ms: u64,
    pub phase: StadiumPhase,
    pub nefarius: u64,
    pub rend: u64,
    pub spectators: Vec<u64>,
    pub fighters: Vec<u64>,
    pub bosses_left: u8,
}
crate::outside_table_catalog!(game_stadium);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_stadium().instance_id().delete(instance);
}

fn start_actors(state: u8, mut restore: impl FnMut(u32) -> u64) -> Option<(u64, u64)> {
    if matches!(state, ENCOUNTER_IN_PROGRESS | ENCOUNTER_DONE) {
        return None;
    }
    Some((restore(NEFARIUS), restore(REND)))
}

fn actor(ctx: &ReducerContext, instance: u64, entry: u32) -> u64 {
    let Some(spawn) = ctx
        .db
        .game_creature_spawn()
        .by_entry_map()
        .filter((entry, MAP))
        .find(|s| s.instance_id == instance)
    else {
        return 0;
    };
    crate::creatures::tick::restore_actor(ctx, spawn.guid);
    spawn.guid
}

pub(crate) fn enter(ctx: &ReducerContext, instance: u64) {
    let Some((nefarius, rend)) = start_actors(get_encounter_state(ctx, instance, ID), |entry| {
        actor(ctx, instance, entry)
    }) else {
        return;
    };
    upsert_state_row(ctx, instance, ID, ENCOUNTER_IN_PROGRESS, 0);
    set_object_in(ctx, MAP, instance, ENTRY, false);
    dialogue::say_by_guid(ctx, nefarius, 5635);
    ctx.db.game_stadium().insert(Stadium {
        instance_id: instance,
        due_ms: time::now_ms(ctx) + 7000,
        phase: StadiumPhase::Intro,
        nefarius,
        rend,
        spectators: vec![],
        fighters: vec![],
        bosses_left: 0,
    });
}

fn summon(
    ctx: &ReducerContext,
    actor: &WorldEntity,
    entry: u32,
    [x, y, z, orientation]: [f32; 4],
) -> Option<u64> {
    place_temporary_summon(
        ctx,
        actor,
        entry,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 0,
            despawn: SummonDespawn::WithCorpse,
        },
    )
    .ok()
}

fn path(ctx: &ReducerContext, guid: u64, origin: u8, entry: u32) -> bool {
    eventai::movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        MovementOperation::StartWaypoints(StartWaypoints {
            origin,
            entry,
            guid: 0,
            point: 0,
            delay_ms: 0,
            repeat: true,
        }),
    )
}

fn open_gate(ctx: &ReducerContext, instance: u64) {
    if let Some(template) = ctx.db.game_gameobject_template().entry().find(COMBAT) {
        for go in ctx
            .db
            .game_gameobject()
            .by_template_scope()
            .filter((COMBAT, MAP, instance))
        {
            crate::gameobject::use_door_or_button(ctx, go, &template);
        }
    }
}

fn depart(ctx: &ReducerContext, guid: u64) {
    let _ = mobility::force_despawn(ctx, guid, 5000);
    let _ = crate::creatures::leg::move_to_point(ctx, guid, 165.74, -466.46, 116.80, true);
}

pub(crate) fn rider_summoned(ctx: &ReducerContext, summoner: u64, rider: u64) {
    let Some(gyth) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(summoner)
        .filter(|unit| unit.map_id == MAP && unit.entry == GYTH)
    else {
        return;
    };
    let rows = ctx.db.game_stadium();
    if let Some(mut arena) = rows.instance_id().find(gyth.instance_id) {
        if arena.register_rider(summoner, rider) {
            rows.instance_id().update(arena);
        }
    }
}

impl Stadium {
    fn register_rider(&mut self, summoner: u64, rider: u64) -> bool {
        if self.phase != StadiumPhase::Fighting
            || !self.fighters.contains(&summoner)
            || self.fighters.contains(&rider)
        {
            return false;
        }
        self.fighters.push(rider);
        true
    }

    fn remove_fighter(&mut self, guid: u64) -> bool {
        let Some(index) = self.fighters.iter().position(|&g| g == guid) else {
            return false;
        };
        self.fighters.swap_remove(index);
        true
    }

    fn balcony(&mut self, ctx: &ReducerContext, actor: &WorldEntity) {
        face(ctx, self.rend, 1.61);
        approach_point(ctx, self.nefarius, (164.64, -443.30, 121.97), true, 0);
        for (i, (spawn, [x, y, z, facing])) in SPECTATORS.into_iter().enumerate() {
            let entry = if matches!(i, 3 | 9) { 10317 } else { 9819 };
            if let Some(guid) = summon(ctx, actor, entry, spawn) {
                self.spectators.push(guid);
                approach_home(ctx, guid, (x, y, z), facing, (x, y, z), true);
            }
        }
    }

    fn wave(&mut self, ctx: &ReducerContext, actor: &WorldEntity, entries: &[u32]) {
        let mut leader = None;
        for (i, &entry) in entries.iter().enumerate() {
            let angle = ctx.rng().gen_range(0.0..std::f32::consts::TAU);
            let radius = ctx.rng().gen_range(0.0..7.0);
            let x = (210.0 + radius * angle.cos()).min(210.0);
            let y = -420.30 + radius * angle.sin();
            let z = crate::terrain::snap_z(ctx, MAP, self.instance_id, x, y, 110.94);
            if let Some(guid) = summon(ctx, actor, entry, [x, y, z, 0.0]) {
                self.fighters.push(guid);
                if let Some(first) = &leader {
                    eventai::movement::follow(
                        ctx,
                        guid,
                        first,
                        eventai::FollowInstruction {
                            offset_bits: ctx.rng().gen_range(3.0f32..5.0).to_bits(),
                            angle_bits: (i as f32).to_bits(),
                            random_angle: false,
                        },
                    );
                } else {
                    leader = ctx.db.game_world_entity().guid().find(guid);
                }
            }
        }
        if let Some(first) = leader {
            if !path(ctx, first.guid, 3, 10442) {
                approach_point(ctx, first.guid, (163.62, -420.33, 110.47), true, 0);
            }
        }
        open_gate(ctx, self.instance_id);
    }

    fn dismiss(&mut self, ctx: &ReducerContext) {
        for guid in self.spectators.drain(..).chain(self.fighters.drain(..)) {
            if ctx
                .db
                .game_creature_ai_summon_origin()
                .creature_guid()
                .find(guid)
                .is_some_and(|row| {
                    row.summoner_guid == self.nefarius || row.created_by_spell == SUMMON_REND
                })
            {
                let _ = mobility::force_despawn(ctx, guid, 0);
            }
        }
    }

    fn fail(mut self, ctx: &ReducerContext) {
        clear(ctx, self.instance_id);
        upsert_state_row(ctx, self.instance_id, ID, ENCOUNTER_FAILED, 0);
        set_object_in(ctx, MAP, self.instance_id, ENTRY, true);
        self.dismiss(ctx);
        for guid in [self.nefarius, self.rend] {
            let _ = mobility::force_despawn(ctx, guid, 0);
        }
    }

    fn next(&mut self, phase: StadiumPhase, now: u64, delay: u64) {
        self.phase = phase;
        self.due_ms = now.saturating_add(delay);
    }

    fn intro_gyth(&mut self, ctx: &ReducerContext, now: u64) {
        dialogue::say_by_guid(ctx, self.nefarius, 5709);
        self.next(StadiumPhase::RendAttack, now, 3000);
    }

    fn advance(mut self, ctx: &ReducerContext, now: u64) {
        use StadiumPhase::*;
        // Victory is already saved even if Nefarius leaves before the last line.
        if self.phase == Departure {
            depart(ctx, self.nefarius);
            return clear(ctx, self.instance_id);
        }
        let Some(actor) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(self.nefarius)
            .filter(|u| !u.dead && u.instance_id == self.instance_id)
        else {
            return self.fail(ctx);
        };
        match self.phase {
            Intro => {
                dialogue::say(ctx, actor, 5640);
                self.next(Balcony, now, 5000);
            }
            Balcony => {
                self.balcony(ctx, &actor);
                self.next(Wave(0), now, 1000);
            }
            Wave(n) => {
                self.wave(ctx, &actor, WAVES[n as usize]);
                if n as usize + 1 < WAVES.len() {
                    self.next(Wave(n + 1), now, 60_000);
                } else if self.fighters.is_empty() {
                    self.intro_gyth(ctx, now);
                } else {
                    self.next(Clearing, now, u64::MAX);
                }
            }
            RendAttack => {
                dialogue::say_by_guid(ctx, self.rend, 5722);
                self.next(Warchief, now, 2000);
            }
            Warchief => {
                dialogue::say(ctx, actor, 5720);
                depart(ctx, self.rend);
                self.next(Pacing, now, 3000);
            }
            Pacing => {
                dialogue::say(ctx, actor, 5721);
                path(ctx, self.nefarius, 0, 0);
                self.next(Gyth, now, 27000);
            }
            Gyth => {
                approach_point(ctx, self.nefarius, (164.64, -443.30, 121.97), true, 0);
                let Some(guid) = summon(ctx, &actor, GYTH, [211.762, -397.58, 111.18, 0.0]) else {
                    return self.fail(ctx);
                };
                self.fighters.push(guid);
                if !path(ctx, guid, 0, 0) {
                    approach_point(ctx, guid, (163.62, -420.33, 110.47), true, 0);
                }
                open_gate(ctx, self.instance_id);
                // Gyth's AI summons the second Rend during combat.
                self.bosses_left = 2;
                self.next(Fighting, now, u64::MAX);
            }
            Clearing | Fighting | Departure => return,
        }
        ctx.db.game_stadium().instance_id().update(self);
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    for arena in ctx
        .db
        .game_stadium()
        .by_due()
        .filter(..=now)
        .filter(|a| scope.owns(a.nefarius, a.instance_id))
        .collect::<Vec<_>>()
    {
        arena.advance(ctx, now);
    }
}

fn fails_on_evade(entry: u32, temporary: impl FnOnce() -> bool) -> bool {
    matches!(entry, 10442 | 10447 | 10742 | GYTH | REND) && temporary()
}

pub(crate) fn evade(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if unit.map_id != MAP
        || unit.dead
        || !fails_on_evade(unit.entry, || {
            ctx.db
                .game_creature_ai_summon_origin()
                .creature_guid()
                .find(unit.guid)
                .is_some()
        })
    {
        return false;
    }
    let Some(arena) = ctx.db.game_stadium().instance_id().find(unit.instance_id) else {
        return false;
    };
    if !arena.fighters.contains(&unit.guid) {
        return false;
    }
    arena.fail(ctx);
    true
}

#[test]
fn only_the_current_gyths_rider_can_advance_or_reset_the_arena() {
    let mut arena = Stadium {
        instance_id: 1,
        due_ms: u64::MAX,
        phase: StadiumPhase::Fighting,
        nefarius: 10,
        rend: 11,
        spectators: vec![],
        fighters: vec![20],
        bosses_left: 2,
    };
    assert!(!arena.register_rider(18, 19));
    assert!(arena.register_rider(20, 21));
    assert!(!arena.register_rider(20, 21));
    assert!(!arena.remove_fighter(11));
    assert!(!arena.remove_fighter(19));
    assert!(arena.remove_fighter(20));
    assert_eq!(arena.fighters, [21]);
    assert!(arena.remove_fighter(21));
    assert!(!arena.remove_fighter(21));
    assert!(arena.fighters.is_empty());
}

#[test]
fn only_summoned_stadium_opponents_fail_the_event_on_evade() {
    for entry in [10442, 10447, 10742, GYTH, REND] {
        assert!(fails_on_evade(entry, || true));
        assert!(!fails_on_evade(entry, || false));
    }
    for spectator in [9819, 10317, NEFARIUS] {
        assert!(!fails_on_evade(spectator, || unreachable!()));
    }
}

pub(crate) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if !matches!(death.entry, 10442 | 10447 | 10742 | GYTH | REND) {
        return;
    }
    let rows = ctx.db.game_stadium();
    let Some(mut arena) = rows.instance_id().find(death.instance_id) else {
        return;
    };
    let now = time::now_ms(ctx);
    let guid = death.creature_guid;
    if !arena.remove_fighter(guid) {
        return;
    }
    if matches!(death.entry, GYTH | REND) {
        arena.bosses_left = arena.bosses_left.saturating_sub(1);
        if arena.bosses_left == 0 {
            dialogue::say_by_guid(ctx, arena.nefarius, 5824);
            upsert_state_row(ctx, death.instance_id, ID, ENCOUNTER_DONE, 0);
            for gate in [ENTRY, EXIT] {
                set_object_in(ctx, MAP, death.instance_id, gate, true);
            }
            arena.dismiss(ctx);
            arena.next(StadiumPhase::Departure, now, 5000);
        }
    } else {
        for (actor, lines) in [
            (
                arena.nefarius,
                &[5665, 5671, 5666, 5667, 5668, 5669, 5664, 5719][..],
            ),
            (arena.rend, &[5672, 5678, 5673, 5674][..]),
        ] {
            if taunts(ctx.rng().gen_range(0..=100)) {
                dialogue::say_by_guid(ctx, actor, lines[ctx.rng().gen_range(0..lines.len())]);
            }
        }
        if arena.phase == StadiumPhase::Clearing && arena.fighters.is_empty() {
            arena.intro_gyth(ctx, now);
        }
    }
    rows.instance_id().update(arena);
}

const SPECTATORS: [([f32; 4], [f32; 4]); 12] = [
    (
        [163.3209, -340.9818, 111.0216, 4.818223],
        [160.619, -395.826, 121.9752, -1.502597],
    ),
    (
        [164.2471, -339.0313, 111.0368, 1.413717],
        [162.1428, -395.1175, 121.9751, -1.67753],
    ),
    (
        [161.124, -339.5178, 111.0381, 3.001966],
        [158.6822, -395.7097, 121.9753, -1.787977],
    ),
    (
        [162.5045, -337.8101, 111.0367, 4.13643],
        [164.384, -395.3787, 121.9751, -1.502597],
    ),
    (
        [160.9896, -337.7715, 111.0368, 1.117011],
        [156.9669, -395.2188, 121.9752, -1.678662],
    ),
    (
        [161.8347, -335.7923, 111.0352, 2.286381],
        [166.2515, -395.0366, 121.975, -1.791467],
    ),
    (
        [113.9726, -366.0805, 116.9195, 6.252025],
        [143.814, -396.7092, 121.9753, -1.40136],
    ),
    (
        [112.7245, -368.9635, 116.9307, 4.677482],
        [145.3893, -396.1959, 121.9752, -1.419479],
    ),
    (
        [110.5757, -368.2123, 116.9278, 4.310963],
        [142.1598, -396.0284, 121.9752, -1.661444],
    ),
    (
        [109.3343, -366.4785, 116.9261, 2.740167],
        [147.7274, -396.3042, 121.9753, -1.40136],
    ),
    (
        [110.1331, -363.9824, 116.9272, std::f32::consts::FRAC_PI_6],
        [139.9446, -396.7277, 121.9753, -1.428414],
    ),
    (
        [111.9971, -363.0948, 116.929, 5.951573],
        [149.3754, -395.7497, 121.9753, -1.714769],
    ),
];

#[test]
fn stadium_allows_first_entry_and_retry_but_never_restarts_a_running_or_completed_arena() {
    for state in [crate::encounter::ENCOUNTER_NOT_STARTED, ENCOUNTER_FAILED] {
        let mut restored = vec![];
        let actors = start_actors(state, |entry| {
            restored.push(entry);
            u64::from(entry) + 100_000
        });
        assert_eq!(restored, [10162, 10429]);
        assert_eq!(actors, Some((110162, 110429)));
    }
    for state in [ENCOUNTER_IN_PROGRESS, ENCOUNTER_DONE] {
        assert_eq!(start_actors(state, |_| unreachable!()), None);
    }
    assert_eq!(WAVES.map(<[u32]>::len), [4, 4, 4, 4, 5, 5, 5]);
}

fn taunts(roll: u32) -> bool {
    roll < 5
}
#[test]
fn rend_taunts_only_on_the_first_five_of_101_rolls() {
    assert_eq!((0..=100).filter(|&r| taunts(r)).count(), 5);
    assert!(taunts(4));
    assert!(!taunts(5));
}
