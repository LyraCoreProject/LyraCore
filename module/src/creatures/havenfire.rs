//! The Balance of Light and Shadow, eastern_plaguelands.cpp at d9173eca.
use super::{
    eventai::{
        self,
        mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
        MovementOperation, MovementSwitch,
    },
    leg::ScriptedMove,
    CreatureReactState, SummonLocation, TickScope,
};
use crate::{
    combat, encounter::dungeons::dialogue, game_world_entity, quest, spell, time, world,
    WorldEntity,
};
use lyracore_shared::constants::{sheath_state, unit_flags};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const QUEST: u32 = 7622;
const START: [f32; 4] = [3358.1096, -3049.8063, 166.226, 1.87];
const WARRIORS: [[f32; 4]; 3] = [
    [3366., -3045., 166., 3.3],
    [3345., -3054., 167., 0.4],
    [3364., -3057., 166., 2.],
];
const ARCHERS: [[f32; 4]; 8] = [
    [3327.076, -3017.9832, 171.5497, 5.777],
    [3313.686, -3038.046, 168.5863, 0.072],
    [3333., -3052., 175., 0.61],
    [3380., -3040., 174., 3.3885],
    [3381., -3060., 184., 2.5991],
    [3371.481, -3070.0303, 175.166, 1.952],
    [3347.108, -3071.311, 177.91, 1.356],
    [3358.73, -3075.9846, 174.794, 1.575],
];
const POSTS: [(u32, [f32; 4], [f32; 4]); 14] = [
    (
        179694,
        [3355.48, -3010.68, 175.212, 5.06146],
        [0.0, 0.0, -0.573576, 0.819152],
    ),
    (
        179698,
        [3352.82, -3007.79, 177.409, 2.53072],
        [0.0, 0.0, 0.953716, 0.300708],
    ),
    (
        179695,
        [3353.07, -3009.16, 176.615, 3.01941],
        [0.0, 0.0, 0.998135, 0.0610518],
    ),
    (
        179699,
        [3354.08, -3010.35, 172.769, 2.46091],
        [0.0, 0.0, 0.942641, 0.333808],
    ),
    (
        179696,
        [3353.87, -3007.88, 171.79, 5.18363],
        [0.0, 0.0, -0.522498, 0.852641],
    ),
    (
        179696,
        [3353.28, -3013.75, 173.584, 1.20428],
        [0.0, 0.0, 0.566406, 0.824126],
    ),
    (
        179696,
        [3353.34, -3009.84, 173.532, 1.98967],
        [0.0, 0.0, 0.83867, 0.54464],
    ),
    (
        179698,
        [3353.8, -3009.6, 175.499, 0.802851],
        [0.0, 0.0, 0.390731, 0.920505],
    ),
    (
        179699,
        [3355.88, -3014.61, 173.609, 5.58505],
        [0.0, 0.0, -0.34202, 0.939693],
    ),
    (
        179699,
        [3354.33, -3012.57, 173.045, 5.06146],
        [0.0, 0.0, -0.573576, 0.819152],
    ),
    (
        179696,
        [3354.29, -3011.48, 171.916, 2.80997],
        [0.0, 0.0, 0.986285, 0.16505],
    ),
    (
        179695,
        [3354.74, -3013.16, 176.816, 2.61799],
        [0.0, 0.0, 0.965925, 0.258821],
    ),
    (
        179698,
        [3355.1, -3013.5, 176.482, 0.139625],
        [0.0, 0.0, 0.0697555, 0.997564],
    ),
    (
        179699,
        [3351.66, -3007.61, 175.0, 4.53786],
        [0.0, 0.0, -0.766044, 0.642789],
    ),
];

#[derive(spacetimedb::SpacetimeType)]
pub struct HavenfireActor {
    pub guid: u64,
    pub due_ms: u64,
}
#[table(accessor = game_havenfire, name = "volatile_game_havenfire")]
pub struct Havenfire {
    #[primary_key]
    pub creature_guid: u64,
    #[index(btree)]
    pub player_guid: u64,
    pub wave: u8,
    pub wave_ms: u64,
    pub warrior_ms: u64,
    pub blessing_ms: u64,
    pub archers: Vec<HavenfireActor>,
    pub peasants: Vec<HavenfireActor>,
    pub warriors: Vec<u64>,
    pub deaths: u8,
    pub saved: u8,
}
crate::outside_table_catalog!(game_havenfire);
crate::character_owned!(delete, fn sweep_delete_game_havenfire(ctx, character_guid) {
    let events: Vec<_> = ctx.db.game_havenfire().player_guid().filter(character_guid).collect();
    for event in events {
        forget(ctx, event.creature_guid);
    }
});
crate::character_owned!(not_transported, fn sweep_transfer_game_havenfire());

fn owner(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    ctx.db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)
        .map(|origin| origin.summoner_guid)
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_havenfire();
    let Some(event) = rows.creature_guid().find(guid) else {
        return;
    };
    rows.creature_guid().delete(guid);
    crate::gameobject::script::remove_owned(ctx, guid);
    for id in event
        .archers
        .iter()
        .chain(&event.peasants)
        .map(|a| a.guid)
        .chain(event.warriors)
    {
        if owner(ctx, id) == Some(guid)
            && ctx
                .db
                .game_world_entity()
                .guid()
                .find(id)
                .is_some_and(|u| !u.dead)
        {
            let _ = mobility::force_despawn(ctx, id, 0);
        }
    }
}

fn object(
    ctx: &ReducerContext,
    eris: &WorldEntity,
    entry: u32,
    [x, y, z, o]: [f32; 4],
    rotation: [f32; 4],
) {
    let summon = crate::gameobject::script::ObjectSummon {
        entry,
        seconds: if entry == 179693 { 0 } else { 1200 },
        x_bits: x.to_bits(),
        y_bits: y.to_bits(),
        z_bits: z.to_bits(),
        orientation_bits: o.to_bits(),
    };
    let _ = summon.place_at(
        ctx,
        (eris.map_id, eris.instance_id),
        world::position(ctx, eris),
        eris.guid,
        rotation,
    );
}

fn summon(
    ctx: &ReducerContext,
    eris: &WorldEntity,
    entry: u32,
    [x, y, z, orientation]: [f32; 4],
) -> Option<u64> {
    let (despawn, lifetime_ms) = if entry == 14503 {
        (SummonDespawn::TimedOutOfCombat, 1000)
    } else {
        (SummonDespawn::WithCorpse, 0)
    };
    super::place_temporary_summon(
        ctx,
        eris,
        entry,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            despawn,
            lifetime_ms,
        },
    )
    .ok()
}

pub(crate) fn accept(ctx: &ReducerContext, guid: u64, player_guid: u64) {
    let Some(eris) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    forget(ctx, guid);
    let now = time::now_ms(ctx);
    let mut archers = Vec::with_capacity(ARCHERS.len());
    for at in ARCHERS {
        if let Some(id) = summon(ctx, &eris, 14489, at) {
            if let Some(mut unit) = ctx.db.game_world_entity().guid().find(id) {
                unit.unit_bytes_2 =
                    sheath_state::packed_with(unit.unit_bytes_2, sheath_state::RANGED);
                unit.update(ctx);
            }
            archers.push(HavenfireActor {
                guid: id,
                due_ms: now + 5000,
            });
        }
    }
    object(
        ctx,
        &eris,
        179693,
        [3327., -2970., 160.034, 5.2135],
        [0.; 4],
    );
    ctx.db.game_havenfire().insert(Havenfire {
        creature_guid: guid,
        player_guid,
        wave: 0,
        wave_ms: now + 10000,
        warrior_ms: now + 100000,
        blessing_ms: now + 95000,
        archers,
        peasants: vec![],
        warriors: vec![],
        deaths: 0,
        saved: 0,
    });
}

fn finish(ctx: &ReducerContext, event: &Havenfire, success: bool) {
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(event.player_guid)
        .is_some_and(|u| u.map_id == 0 && u.instance_id == 0)
        && quest::quest_is_incomplete(ctx, event.player_guid, QUEST)
    {
        if success {
            quest::event_happened(ctx, event.player_guid, QUEST);
        } else {
            quest::fail_incomplete(ctx, event.player_guid, QUEST);
        }
    }
    dialogue::say_by_guid(
        ctx,
        event.creature_guid,
        if success {
            9728
        } else {
            ctx.rng().gen_range(9648..=9649)
        },
    );
    combat::engage::stop_combat(ctx, event.creature_guid);
    forget(ctx, event.creature_guid);
}

fn interfere(ctx: &ReducerContext, event: &Havenfire, source: &WorldEntity, who: u64) {
    if let Some(cleaner) = summon(ctx, source, 14503, START) {
        combat::arm_creature_engagement(ctx, cleaner, who, true);
        finish(ctx, event, false);
    }
}

impl HavenfireActor {
    // With no living targets the archer stays due until a wave arrives.
    fn shot(
        &mut self,
        now: u64,
        targets: &[HavenfireActor],
        pick: impl FnOnce(usize) -> usize,
        delay: impl FnOnce() -> u64,
    ) -> Option<u64> {
        if now <= self.due_ms || targets.is_empty() {
            return None;
        }
        self.due_ms = now + delay();
        Some(targets[pick(targets.len())].guid)
    }
}

fn speed(entry: u32) -> f32 {
    if entry == 14484 {
        1.
    } else {
        1.7
    }
}

fn walk(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    let offset = |n: i32| ctx.rng().gen_range(0..=n) as f32;
    let to = if point == 0 {
        (3347.801 + offset(12), -3048.1619 + offset(12), 163.67932)
    } else {
        (3324. + offset(6), -2973. + offset(6), 161.)
    };
    let at = world::position(ctx, unit);
    let distance = (to.0 - at.x).hypot(to.1 - at.y).hypot(to.2 - at.z);
    let _ = ScriptedMove {
        to,
        run: false,
        travel_ms: (distance * 1000. / speed(unit.entry)) as u32,
        pathfinding: true,
        inform_point: Some(point),
    }
    .start(ctx, unit.guid);
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if !matches!(unit.entry, 14484 | 14485) || unit.dead {
        return;
    }
    let Some(eris) = owner(ctx, unit.guid) else {
        return;
    };
    let rows = ctx.db.game_havenfire();
    let Some(mut event) = rows.creature_guid().find(eris) else {
        return;
    };
    if point == 0 {
        walk(ctx, unit, 1);
        return;
    }
    if point != 1 || !event.remove(unit.guid) {
        return;
    }
    event.saved += 1;
    if let Some(&line) = [9654, 9652, 9650, 9653].get(ctx.rng().gen_range(0..15)) {
        dialogue::say_by_guid(ctx, unit.guid, line);
    }
    let _ = mobility::force_despawn(ctx, unit.guid, 0);
    if outcome(event.saved, event.deaths) == Some(true)
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(event.player_guid)
            .is_some_and(|u| u.map_id == unit.map_id && u.instance_id == unit.instance_id)
    {
        finish(ctx, &event, true);
    } else {
        rows.creature_guid().update(event);
    }
}

pub(super) fn died(ctx: &ReducerContext, guid: u64) {
    let Some(eris) = owner(ctx, guid) else { return };
    let rows = ctx.db.game_havenfire();
    let Some(mut event) = rows.creature_guid().find(eris) else {
        return;
    };
    if !event.remove(guid) {
        return;
    }
    if let Some(&(entry, at, rotation)) = POSTS.get(event.deaths as usize) {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(eris) {
            object(ctx, &unit, entry, at, rotation);
        }
    }
    event.deaths += 1;
    if outcome(event.saved, event.deaths) == Some(false) {
        finish(ctx, &event, false);
        let _ = mobility::force_despawn(ctx, eris, 0);
    } else {
        rows.creature_guid().update(event);
    }
}

pub(super) fn hit(ctx: &ReducerContext, unit: &WorldEntity, caster: u64, spell_id: u32) {
    if !matches!(unit.entry, 14484 | 14485) {
        return;
    }
    if spell_id == 23073 {
        if ctx.rng().gen_range(0..=10) == 0 {
            let _ = spell::cast_triggered(ctx, unit.guid, 23127, unit.level as u8, unit.guid);
        }
        return;
    }
    let Some(event) =
        owner(ctx, unit.guid).and_then(|id| ctx.db.game_havenfire().creature_guid().find(id))
    else {
        return;
    };
    if caster != event.player_guid
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(caster)
            .is_some_and(|u| u.is_player())
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(event.creature_guid)
            .is_some_and(|u| !u.dead && world::distance_sq(ctx, unit, &u) <= 10000.)
    {
        interfere(ctx, &event, unit, caster);
    }
}

fn scatter(ctx: &ReducerContext, [x, y, z, _]: [f32; 4], radius: f32) -> [f32; 4] {
    let angle = ctx.rng().gen_range(0.0..std::f32::consts::TAU);
    let r = ctx.rng().gen_range(0.0f32..1.).sqrt() * radius;
    let (x, y) = (x + r * angle.cos(), y + r * angle.sin());
    [x, y, crate::terrain::snap_z(ctx, 0, 0, x, y, z), 0.]
}

fn wave_size(wave: u8) -> usize {
    match wave {
        0..=2 => 12,
        3 => 13,
        4 => 16,
        _ => 0,
    }
}

impl Havenfire {
    fn remove(&mut self, guid: u64) -> bool {
        let Some(index) = self.peasants.iter().position(|p| p.guid == guid) else {
            return false;
        };
        self.peasants.remove(index);
        true
    }

    fn villagers(&mut self, ctx: &ReducerContext, eris: &WorldEntity, now: u64) {
        let plagued = ctx.rng().gen_range(1..=4);
        let mut first = true;
        for i in 0..wave_size(self.wave) {
            let entry = if i < plagued { 14485 } else { 14484 };
            let Some(guid) = summon(ctx, eris, entry, scatter(ctx, START, 6.)) else {
                continue;
            };
            if first {
                self.wave += 1;
                first = false;
                dialogue::say_by_guid(ctx, guid, ctx.rng().gen_range(9712..=9715));
            }
            if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
                let level = unit.level as u8;
                walk(ctx, &unit, 0);
                if let Some(mut moving) = ctx.db.game_world_entity().guid().find(guid) {
                    moving.unit_flags |= unit_flags::PVP;
                    moving.update(ctx);
                }
                let _ = mobility::set_react_state(ctx, guid, CreatureReactState::Passive);
                eventai::movement::apply(
                    ctx,
                    guid,
                    super::current_definition_revision(ctx, guid),
                    MovementOperation::SetCombatMovement(MovementSwitch { enabled: false }),
                );
                if entry == 14485 {
                    let _ = spell::cast_triggered(ctx, guid, 23072, level, guid);
                }
            }
            self.peasants.push(HavenfireActor {
                guid,
                due_ms: now + ctx.rng().gen_range(10000..=30000),
            });
        }
        self.wave_ms = now + 80000;
    }

    fn attackers(&mut self, ctx: &ReducerContext, eris: &WorldEntity, now: u64) {
        self.warrior_ms = now + ctx.rng().gen_range(10000..=14000);
        if ctx.rng().gen_range(0..7) == 0 {
            return;
        }
        self.warriors
            .retain(|&id| owner(ctx, id) == Some(eris.guid));
        for _ in 0..ctx.rng().gen_range(2..=6) {
            let at = WARRIORS[ctx.rng().gen_range(0..3)];
            let Some(id) = summon(ctx, eris, 14486, scatter(ctx, at, 5.)) else {
                continue;
            };
            self.warriors.push(id);
            for p in &self.peasants {
                if ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(p.guid)
                    .is_some_and(|u| !u.dead && world::distance_sq(ctx, eris, &u) <= 10000.)
                {
                    crate::threat::add_threat(ctx, id, p.guid, ctx.rng().gen_range(100..=200));
                }
            }
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(self.player_guid)
                .is_some_and(|u| {
                    !u.dead && u.map_id == eris.map_id && u.instance_id == eris.instance_id
                })
            {
                let threat = if ctx.rng().gen_range(0..4) > 0 {
                    250
                } else {
                    50
                };
                crate::threat::add_threat(ctx, id, self.player_guid, threat);
            }
            if let Some(target) = crate::threat::top_threat_target(ctx, id) {
                combat::arm_creature_engagement(ctx, id, target, true);
            }
        }
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    if !scope.covers(0) {
        return;
    }
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_havenfire();
    let units = ctx.db.game_world_entity();
    for mut event in rows
        .iter()
        .filter(|e| scope.owns(e.creature_guid, 0))
        .collect::<Vec<_>>()
    {
        let Some(eris) = units.guid().find(event.creature_guid).filter(|u| !u.dead) else {
            forget(ctx, event.creature_guid);
            continue;
        };
        let at = world::position(ctx, &eris);
        if let Some(other) =
            crate::helpers::area_candidates(ctx, eris.map_id, eris.instance_id, at.x, at.y, 100.)
                .into_iter()
                .filter(|u| {
                    u.guid != event.player_guid
                        && !u.dead
                        && (u.is_player() || super::pet_power::is_character_pet(u))
                        && world::distance_sq(ctx, &eris, u) <= 10000.
                        && crate::nav::has_los(
                            ctx,
                            eris.map_id,
                            eris.instance_id,
                            at.point(),
                            world::position(ctx, u).point(),
                        )
                })
                .min_by_key(|u| u.guid)
        {
            interfere(ctx, &event, &eris, other.guid);
            continue;
        }
        if let Some(mut player) = units
            .guid()
            .find(event.player_guid)
            .filter(|u| u.map_id == eris.map_id && u.instance_id == eris.instance_id && !u.dead)
        {
            player.combat_until_ms = now + 1500;
            player.unit_flags |= unit_flags::IN_COMBAT;
            player.update(ctx);
        }
        if now > event.wave_ms {
            event.villagers(ctx, &eris, now);
        }
        if now > event.warrior_ms {
            event.attackers(ctx, &eris, now);
        }
        if now > event.blessing_ms
            && spell::start_creature_spell(
                ctx,
                spell::CreatureSpellStart {
                    caster_guid: eris.guid,
                    caster_level: eris.level as u8,
                    spell_id: 23108,
                    mode: spell::CreatureSpellStartMode::Direct,
                    target: spell::CreatureSpellTarget::Unit(eris.guid),
                    interrupt_previous: false,
                    admission: spell::CreatureSpellCasterAdmission::Living,
                },
            )
            .is_ok()
        {
            if let Some(speaker) = units.guid().find(eris.guid) {
                dialogue::say_to(ctx, speaker, 9655, event.player_guid);
            }
            event.blessing_ms = now + ctx.rng().gen_range(75000..=90000);
        }
        for p in &mut event.peasants {
            if now > p.due_ms {
                if let Some(&line) = [9682, 9680, 9683].get(ctx.rng().gen_range(0..30)) {
                    dialogue::say_by_guid(ctx, p.guid, line);
                }
                p.due_ms = now + ctx.rng().gen_range(20000..=50000);
            }
        }
        let mut shots = Vec::new();
        for a in &mut event.archers {
            if now <= a.due_ms || event.peasants.is_empty() {
                continue;
            }
            if let Some(archer) = units
                .guid()
                .find(a.guid)
                .filter(|u| !u.dead && owner(ctx, u.guid) == Some(eris.guid))
            {
                if let Some(target) = a.shot(
                    now,
                    &event.peasants,
                    |count| ctx.rng().gen_range(0..count),
                    || ctx.rng().gen_range(3000..=4400),
                ) {
                    shots.push((archer, target));
                }
            }
        }
        // Damage can synchronously remove a villager or end the event.
        rows.creature_guid().update(event);
        for (archer, target) in shots {
            if units.guid().find(target).is_some_and(|u| !u.dead) {
                let _ = spell::cast_triggered(ctx, archer.guid, 23073, archer.level as u8, target);
            }
        }
    }
}

#[test]
fn injured_peasants_walk_at_one_yard_per_second_in_five_waves() {
    assert_eq!(speed(14484), 1.);
    assert_eq!([0, 1, 2, 3, 4, 5].map(wave_size), [12, 12, 12, 13, 16, 0]);
}
#[test]
fn plagued_peasants_walk_faster_and_the_fifteenth_death_has_no_post() {
    assert_eq!(speed(14485), 1.7);
    assert_eq!(POSTS.len(), 14);
    assert_eq!(POSTS[13].0, 179699);
}
#[test]
fn eight_archers_flank_the_peasant_route() {
    let mut archer = HavenfireActor {
        guid: 1,
        due_ms: 5000,
    };
    assert_eq!(
        archer.shot(5001, &[], |_| unreachable!(), || unreachable!()),
        None
    );
    let targets = [
        HavenfireActor { guid: 2, due_ms: 0 },
        HavenfireActor { guid: 3, due_ms: 0 },
    ];
    assert_eq!(
        archer.shot(10001, &targets, |len| len - 1, || 4400),
        Some(3)
    );
    assert_eq!(archer.shot(14401, &targets, |_| 0, || 3000), None);
    assert_eq!(archer.shot(14402, &targets, |_| 0, || 3000), Some(2));
    assert_eq!(ARCHERS.len(), 8);
    assert_eq!(ARCHERS.iter().filter(|p| p[0] < START[0]).count(), 4);
}
fn outcome(saved: u8, lost: u8) -> Option<bool> {
    if lost >= 15 {
        Some(false)
    } else if saved >= 50 {
        Some(true)
    } else {
        None
    }
}

#[test]
fn five_waves_offer_sixty_five_rescues_with_credit_at_fifty_and_failure_at_fifteen() {
    assert_eq!([0, 1, 2, 3, 4, 5].map(wave_size), [12, 12, 12, 13, 16, 0]);
    assert_eq!(outcome(49, 14), None);
    assert_eq!(outcome(50, 14), Some(true));
    assert_eq!(outcome(49, 15), Some(false));
}
