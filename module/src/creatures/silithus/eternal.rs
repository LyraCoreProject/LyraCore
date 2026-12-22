//! A Pawn on the Eternal Board. A zero delay hands the clock to MovementInform.
use super::*;
use crate::spell::CreatureSpellStartMode::{Direct, Triggered};

const FLIGHT: (f32, f32, f32) = (-8250.951, 1500.241, 110.);
const PROTECTED: u32 =
    unit_flags::SPAWNING | unit_flags::NOT_SELECTABLE | unit_flags::IMMUNE_TO_NPC;
const GATES: [u32; 3] = [176146, 176148, 176147]; // barrier, runes, roots
const CONQUERORS: [(f32, f32, f32); 3] = [
    (-8092.12, 1508.32, 2.94),
    (-8096.54, 1525.84, 2.83),
    (-8097.81, 1541.74, 2.88),
];

fn summon(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    entry: u32,
    (x, y, z): (f32, f32, f32),
    orientation: f32,
) -> u64 {
    crate::creatures::place_temporary_summon(
        ctx,
        owner,
        entry,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 0,
            despawn: SummonDespawn::AtDeath,
        },
    )
    .unwrap_or(0)
}

// The temporary corpse is removed immediately. Keep the scene lock on
// the Tear so the next group still observes SCENE_BLOCK_TIME after a death.
#[table(accessor = game_crystalline_tear_lock, name = "volatile_game_crystalline_tear_lock")]
pub struct CrystallineTearLock {
    #[primary_key]
    pub tear: u64,
    pub until_ms: u64,
}
crate::outside_table_catalog!(game_crystalline_tear_lock);

pub(crate) fn abort(ctx: &ReducerContext, guid: u64) {
    if let Some(scene) = ctx.db.game_silithus_scene().guid().find(guid) {
        let locks = ctx.db.game_crystalline_tear_lock();
        locks.tear().delete(scene.tear);
        locks.insert(CrystallineTearLock {
            tear: scene.tear,
            until_ms: time::now_ms(ctx) + 900_000,
        });
        super::forget(ctx, guid);
    }
}

pub(crate) fn accept(ctx: &ReducerContext, tear: u64, player: u64) {
    let locks = ctx.db.game_crystalline_tear_lock();
    if let Some(lock) = locks.tear().find(tear) {
        if time::now_ms(ctx) < lock.until_ms {
            return;
        }
        locks.tear().delete(tear);
    }
    let Some(go) = ctx.db.game_gameobject().guid().find(tear) else {
        return;
    };
    let Some(owner) = ctx.db.game_world_entity().guid().find(player) else {
        return;
    };
    if ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(15381u32)
        .any(|u| {
            u.map_id == go.map_id && u.instance_id == go.instance_id && !u.dead && {
                let p = world::position(ctx, &u);
                (p.x - go.x).hypot(p.y - go.y).hypot(p.z - go.z) <= 180.
            }
        })
    {
        return;
    }
    let guid = summon(ctx, &owner, 15381, (go.x, go.y, go.z), 3.75);
    if guid != 0 {
        modify(ctx, guid, |u| u.unit_flags |= unit_flags::SPAWNING);
        ctx.db.game_silithus_scene().insert(SilithusScene {
            guid,
            player,
            tear,
            due: time::now_ms(ctx) + 100,
            gate_open: true,
            ..Default::default()
        });
    }
}

fn line(ctx: &ReducerContext, actor: u64, text: u32, delay: u64) -> u64 {
    say(ctx, actor, text);
    delay
}

fn face(ctx: &ReducerContext, guid: u64, target: u64) {
    if let Some(other) = ctx.db.game_world_entity().guid().find(target) {
        let pos = world::position(ctx, &other);
        modify(ctx, guid, |u| leg::stop_facing(ctx, u, (pos.x, pos.y)));
    }
}

fn cast(ctx: &ReducerContext, guid: u64, id: u32, triggered: bool) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        crate::creatures::ahnqiraj::cast(
            ctx,
            &unit,
            id,
            guid,
            if triggered { Triggered } else { Direct },
        );
    }
}

fn fly(ctx: &ReducerContext, guid: u64, to: (f32, f32, f32), duration: u32) {
    modify(ctx, guid, |u| presentation::set_fly(u, true));
    move_to(ctx, guid, to, true, None, true);
    let _ = force_despawn(ctx, guid, duration);
}

fn gate(ctx: &ReducerContext, id: u64, open: bool, hidden: bool) {
    if let Some(mut go) = ctx.db.game_gameobject().guid().find(id) {
        go.state = u8::from(open);
        go.despawned = hidden;
        go.update(ctx);
    }
}

impl SilithusScene {
    fn open_gate(&mut self, ctx: &ReducerContext, unit: &WorldEntity) {
        let pose = crate::world::position(ctx, unit);
        for entry in GATES {
            let object = gameobject::nearest_object(
                ctx.db.game_gameobject().by_template_scope().filter((
                    entry,
                    unit.map_id,
                    unit.instance_id,
                )),
                [pose.x, pose.y, pose.z],
                200.,
            );
            self.objects.push(object.map_or(0, |go| {
                self.gate_open &= go.state != 0;
                gate(ctx, go.guid, true, true);
                go.guid
            }));
        }
    }

    fn clear_army(&mut self, ctx: &ReducerContext) {
        for guid in self.army.drain(..) {
            if ctx.db.game_world_entity().guid().find(guid).is_some() {
                crate::creatures::despawn_creature_entity(ctx, guid);
            }
        }
    }

    pub(super) fn cleanup(&mut self, ctx: &ReducerContext) {
        self.clear_army(ctx);
        for guid in [self.green, self.red, self.blue, self.fandral] {
            if guid != 0 {
                let _ = force_despawn(ctx, guid, 0);
            }
        }
        for id in self.objects.drain(..) {
            gate(ctx, id, false, false);
        }
    }

    fn battle(&mut self, ctx: &ReducerContext, unit: &WorldEntity) {
        let random_point = || {
            let (x, y, z) = CONQUERORS[1];
            let angle = ctx.random::<f32>() * std::f32::consts::TAU;
            let radius = 20. * ctx.random::<f32>();
            let (x, y) = (x + angle.cos() * radius, y + angle.sin() * radius);
            (
                x,
                y,
                crate::terrain::snap_z(ctx, unit.map_id, unit.instance_id, x, y, z),
            )
        };
        for _ in 0..20 {
            let id = summon(ctx, unit, 15423, random_point(), 0.);
            if id != 0 {
                let _ = presentation::apply_relay_faction(ctx, id, 1608, false);
                self.army.push(id);
            }
        }
        let allies = self.army.len();
        let attackers = (0..6)
            .flat_map(|_| [15414, 15421, 15422])
            .map(|entry| (entry, random_point()))
            .chain(CONQUERORS.map(|p| (15424, p)));
        for (entry, p) in attackers {
            let id = summon(ctx, unit, entry, p, 0.);
            if id == 0 {
                continue;
            }
            self.army.push(id);
            let _ = presentation::apply_relay_faction(ctx, id, 14, false);
            for &ally in &self.army[..allies] {
                crate::threat::add_threat(ctx, id, ally, 100);
            }
            if let Some(enemy) = ctx.db.game_world_entity().guid().find(id) {
                if let Some(&target) = eventai::scourge::nearby(ctx, &enemy, 15423, 40).first() {
                    for (a, b) in [(id, target), (target, id)] {
                        crate::threat::add_threat(ctx, a, b, 100);
                        combat::arm_creature_engagement(ctx, a, b, true);
                    }
                }
            }
            modify(ctx, id, |u| u.unit_flags |= unit_flags::IMMUNE_TO_NPC);
        }
    }

    fn strike(&self, ctx: &ReducerContext, spell: u32) {
        for &id in &self.army {
            let Some(enemy) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(id)
                .filter(|u| u.entry != 15423 && !u.dead)
            else {
                continue;
            };
            if spell == 25172 && enemy.entry != 15424 {
                continue;
            }
            cast(ctx, id, spell, true);
            if spell == 25172 {
                let mut pos = world::position(ctx, &enemy);
                pos.orientation = 0.;
                let _ = gameobject::script::ObjectSummon {
                    entry: 180604,
                    seconds: 0,
                    x_bits: 0,
                    y_bits: 0,
                    z_bits: 0,
                    orientation_bits: 0,
                }
                .place_at(ctx, (enemy.map_id, enemy.instance_id), pos, id, [0.; 4]);
            }
        }
    }

    fn freeze(&self, ctx: &ReducerContext) {
        for &id in &self.army {
            if ctx
                .db
                .game_world_entity()
                .guid()
                .find(id)
                .is_none_or(|u| u.dead)
            {
                continue;
            }
            combat::swing::stop_casting_for_evade(ctx, id);
            combat::disengage(ctx, id);
            spell::source_behavior::remove_auras_on_evade(ctx, id);
            modify(ctx, id, |u| {
                u.unit_flags |= unit_flags::NOT_SELECTABLE | unit_flags::SPAWNING;
                leg::stop(ctx, u);
            });
            cast(ctx, id, 25171, true);
        }
    }

    fn attack(&self, ctx: &ReducerContext, dragon: u64) {
        if let Some(trigger) = ctx.db.game_world_entity().guid().find(self.trigger) {
            modify(ctx, dragon, |u| u.unit_flags |= PROTECTED);
            move_to(
                ctx,
                dragon,
                crate::world::position(ctx, &trigger).point(),
                true,
                Some(0),
                false,
            );
        }
    }

    pub(super) fn eternal_step(&mut self, ctx: &ReducerContext, unit: &WorldEntity) -> u64 {
        let a = self.guid;
        let f = self.fandral;

        match self.stage {
            0 => {
                self.fandral = summon(ctx, unit, 15382, (-8029.301, 1534.612, 2.609), 3.121);
                self.blue = summon(ctx, unit, 15380, (-8034.227, 1536.58, 2.609), 6.161);
                self.red = summon(ctx, unit, 15379, (-8031.935, 1532.658, 2.609), 1.012);
                self.green = summon(ctx, unit, 15378, (-8034.106, 1534.224, 2.609), 0.290);
                for id in [self.green, self.blue, self.red] {
                    modify(ctx, id, |u| u.npc_flags = 0);
                }
                2000
            }
            1 => line(ctx, a, 10909, 3000),
            2 => {
                self.battle(ctx, unit);
                self.open_gate(ctx, unit);
                emote(ctx, a, 22);
                3000
            }
            3 => {
                face(ctx, f, a);
                line(ctx, f, 10910, 6000)
            }
            4 => {
                face(ctx, f, self.green);
                line(ctx, self.green, 10912, 2000)
            }
            5 => line(ctx, self.green, 10911, 3000),
            6 => {
                emote(ctx, self.blue, 273);
                line(ctx, self.blue, 10913, 4000)
            }
            7 => line(ctx, self.red, 10914, 9000),
            8 => line(ctx, self.green, 10908, 5000),
            9 => {
                self.trigger = eventai::scourge::nearby(ctx, unit, 15454, 60)
                    .first()
                    .copied()
                    .unwrap_or(0);
                self.attack(ctx, self.green);
                0
            }
            10..=27 => self.dragons(ctx),
            28..=45 => self.sealing(ctx),
            _ => self.departure(ctx, unit),
        }
    }

    fn dragons(&self, ctx: &ReducerContext) -> u64 {
        let a = self.guid;
        let f = self.fandral;

        match self.stage {
            10 => {
                cast(ctx, self.green, 25105, false);
                2000
            }
            11 => {
                emote(ctx, self.green, 254);
                1000
            }
            12 => {
                say(ctx, self.blue, 10904);
                cast(ctx, self.green, 17131, true);
                cast(ctx, self.green, 25145, false);
                3000
            }
            13 => {
                self.strike(ctx, 25172);
                5000
            }
            14 => {
                fly(ctx, self.green, FLIGHT, 20000);
                1000
            }
            15 => {
                self.attack(ctx, self.blue);
                0
            }
            16 => {
                cast(ctx, self.blue, 25107, false);
                2000
            }
            17 => {
                emote(ctx, self.blue, 254);
                1000
            }
            18 => {
                cast(ctx, self.blue, 17131, true);
                cast(ctx, self.blue, 25149, false);
                3000
            }
            19 => {
                self.strike(ctx, 25168);
                3000
            }
            20 => {
                for &id in &self.objects {
                    gate(ctx, id, true, false);
                }
                fly(ctx, self.blue, FLIGHT, 20000);
                1000
            }
            21 => line(ctx, self.red, 10907, 1000),
            22 => {
                self.attack(ctx, self.red);
                0
            }
            23 => {
                cast(ctx, self.red, 25106, false);
                2000
            }
            24 => {
                emote(ctx, self.red, 254);
                1000
            }
            25 => {
                cast(ctx, self.red, 17131, true);
                cast(ctx, self.red, 25150, false);
                3000
            }
            26 => {
                self.strike(ctx, 25169);
                self.strike(ctx, 25170);
                5000
            }
            27 => {
                fly(ctx, self.red, FLIGHT, 20000);
                face(ctx, a, f);
                line(ctx, a, 10915, 5000)
            }
            _ => unreachable!(),
        }
    }

    fn sealing(&self, ctx: &ReducerContext) -> u64 {
        let a = self.guid;
        let f = self.fandral;

        let stand = |actor, state| {
            let _ = presentation::apply_relay_stand_state(ctx, actor, state);
        };
        let equip = |actor, item| {
            let _ = presentation::equip_swap(ctx, actor, item, 0, 0);
        };
        match self.stage {
            28 => {
                face(ctx, f, a);
                line(ctx, f, 10916, 3000)
            }
            29 => line(ctx, a, 10917, 1000),
            30 => {
                move_to(ctx, a, (-8107.867, 1526.102, 2.645), true, Some(2), false);
                1000
            }
            31 => {
                move_to(ctx, f, (-8103.861, 1525.923, 2.677), true, None, false);
                0
            }
            32 => {
                cast(ctx, a, 25159, false);
                gate(ctx, self.objects[0], false, false);
                5000
            }
            33 => {
                cast(ctx, a, 25166, false);
                gate(ctx, self.objects[1], false, false);
                4000
            }
            34 => line(ctx, a, 10920, 3000),
            35 => {
                cast(ctx, f, 25167, false);
                gate(ctx, self.objects[2], false, false);
                line(ctx, f, 10921, 9000)
            }
            36 => {
                stand(f, 8);
                face(ctx, a, f);
                line(ctx, f, 10922, 1000)
            }
            37 => line(ctx, a, 10923, 6000),
            38 => line(ctx, a, 10924, 5000),
            39 => line(ctx, a, 10925, 15000),
            40 => {
                equip(a, 20738);
                if let Some(speaker) = ctx.db.game_world_entity().guid().find(a) {
                    dialogue::say_to(ctx, speaker, 10926, f);
                }
                1500
            }
            41 => {
                equip(a, 0);
                emote(ctx, a, 20);
                1500
            }
            42 => {
                equip(f, 20738);
                stand(f, 0);
                line(ctx, f, 10927, 3000)
            }
            43 => line(ctx, f, 10928, 9000),
            44 => {
                cast(ctx, f, 25182, false);
                equip(f, 0);
                line(ctx, f, 10929, 3000)
            }
            45 => {
                move_to(ctx, f, (-8110.313, 1522.049, 2.618), false, Some(3), false);
                line(ctx, a, 10931, 0)
            }
            _ => unreachable!(),
        }
    }

    fn departure(&self, ctx: &ReducerContext, unit: &WorldEntity) -> u64 {
        let a = self.guid;
        let f = self.fandral;

        let stand = |actor, state| {
            let _ = presentation::apply_relay_stand_state(ctx, actor, state);
        };
        match self.stage {
            46 => {
                move_to(ctx, f, (-7997.79, 1548.664, 3.738), false, Some(1), false);
                let _ = force_despawn(ctx, f, 15000);
                4000
            }
            47 => line(ctx, a, 10933, 1000),
            48 => {
                move_to(ctx, a, (-8115.27, 1515.926, 3.305), false, Some(4), false);
                0
            }
            49 => {
                move_to(ctx, a, (-8116.879, 1530.615, 3.762), false, Some(5), false);
                stand(a, 0);
                0
            }
            50 => {
                if ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(self.player)
                    .is_some_and(|p| p.map_id == unit.map_id && p.instance_id == unit.instance_id)
                {
                    crate::quest::group_event_happened(ctx, self.player, unit, 8519);
                }
                stand(a, 0);
                4000
            }
            51 => {
                move_to(ctx, a, (-8061.933, 1496.196, 2.556), true, Some(1), false);
                0
            }
            52 => {
                modify(ctx, a, |u| u.unit_flags |= PROTECTED);
                cast(ctx, a, 25108, false);
                1000
            }
            53 => {
                emote(ctx, a, 254);
                1000
            }
            _ => {
                fly(ctx, a, (-8008.705, 1446.063, 44.104), 5000);
                0
            }
        }
    }
}

fn arrival(stage: u8, entry: u32, point: u32) -> Option<(u32, u64)> {
    Some(match (stage, entry, point) {
        (10, 15378, 0) => (10903, 5000),
        (16, 15380, 0) => (10901, 4000),
        (23, 15379, 0) => (10902, 3000),
        (32, 15381, 2) => (10930, 7000),
        (46, 15382, 6) => (10932, 8000),
        (49, 15381, 4) => (10934, 2000),
        (50, 15381, 5) => (10935, 4000),
        (52, 15381, 1) => (0, 1000),
        _ => return None,
    })
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    let scenes = ctx.db.game_silithus_scene();
    let id = unit.guid;
    let Some(mut scene) = scenes
        .iter()
        .find(|s| s.player != 0 && [s.guid, s.fandral, s.green, s.blue, s.red].contains(&id))
    else {
        return;
    };
    if id == scene.fandral {
        if point == 1 {
            let _ = force_despawn(ctx, id, 0);
            return;
        }
        if point == 3 {
            move_to(ctx, id, (-8100.921, 1527.74, 2.871), false, Some(6), false);
            return;
        }
    }
    let Some((text, delay)) = arrival(scene.stage, unit.entry, point) else {
        return;
    };
    if text != 0 {
        say(ctx, id, text);
    }
    match point {
        2 => {
            cast(ctx, id, 25158, false);
            scene.freeze(ctx);
        }
        4 | 5 => {
            let _ = presentation::apply_relay_stand_state(ctx, id, 8);
        }
        6 => {
            face(ctx, id, scene.guid);
            scene.clear_army(ctx);
            for go in scene.objects.drain(..) {
                gate(ctx, go, scene.gate_open, false);
            }
        }
        _ => (),
    }
    scene.due = time::now_ms(ctx) + delay;
    scenes.guid().update(scene);
}

#[test]
fn eternal_board_waits_for_each_dragon_and_both_fragments_before_credit() {
    assert_eq!(arrival(10, 15378, 0), Some((10903, 5000)));
    assert_eq!(arrival(16, 15380, 0), Some((10901, 4000)));
    assert_eq!(arrival(23, 15379, 0), Some((10902, 3000)));
    assert_eq!(arrival(32, 15381, 2), Some((10930, 7000)));
    assert_eq!(arrival(49, 15381, 4), Some((10934, 2000)));
    assert_eq!(arrival(50, 15381, 4), None);
    assert_eq!(arrival(50, 15381, 5), Some((10935, 4000)));
    assert_eq!(GATES, [176146, 176148, 176147]);
}
