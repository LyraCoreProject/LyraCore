//! silithus.cpp, QuestAcceptGO_crystalline_tear and npc_anachronos_the_ancientAI.
//! The Tear keeps the scene on its object clock. Only the accepting player
//! supplies the group for the event credit after the second scepter fragment.
use super::{
    game_gameobject, game_gameobject_script_start,
    lifecycle::{self, game_gameobject_ai_timer, ObjectAction},
    named_use::nearby_creature,
    nearest_object, GameObject,
};
use crate::{
    creatures::{
        eventai::{
            mobility::{self, SummonDespawn},
            movement,
        },
        leg::ScriptedMove,
        presentation, rest,
        tick::game_creature_spline,
        SummonLocation,
    },
    encounter::dungeons::dialogue::{say_by_guid, say_to},
    game_world_entity, spell, world, WorldEntity,
};
use lyracore_shared::constants::unit_flags::{IMMUNE_TO_NPC, NOT_SELECTABLE, SPAWNING};
use spacetimedb::ReducerContext;

const QUEST: u32 = 8519;
const ANACHRONOS: u32 = 15381;
const TRIGGER: u32 = 15454;
const INFANTRY: u32 = 15423;
const CONQUEROR: u32 = 15424;
const PROTECTED: u32 = SPAWNING | IMMUNE_TO_NPC | NOT_SELECTABLE;
const CAST: [(u32, [f32; 4]); 4] = [
    (15382, [-8029.301, 1534.612, 2.609, 3.121]),
    (15380, [-8034.227, 1536.580, 2.609, 6.161]),
    (15379, [-8031.935, 1532.658, 2.609, 1.012]),
    (15378, [-8034.106, 1534.224, 2.609, 0.290]),
];
const CAMP: [[f32; 3]; 3] = [
    [-8092.12, 1508.32, 2.94],
    [-8096.54, 1525.84, 2.83],
    [-8097.81, 1541.74, 2.88],
];
const EXIT: (f32, f32, f32) = (-8250.951, 1500.241, 110.0);
const GATES: [u32; 3] = [176146, 176148, 176147];
const SCEPTER: u32 = 20738;

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub enum Arrival {
    None,
    Dragon,
    Gate,
    Scepter,
    Epilogue,
    Fragment,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct PawnScene {
    pub arrival: Arrival,
    pub player: u64,
    pub controller: u64,
    pub life: u64,
    pub stage: u8,
    pub fandral: u64,
    pub green: u64,
    pub blue: u64,
    pub red: u64,
    pub trigger: u64,
    pub army: Vec<u64>,
    pub gates: Vec<u64>,
    pub open: bool,
    pub gate_arrival: u64,
}

fn location([x, y, z, orientation]: [f32; 4]) -> SummonLocation {
    SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 0,
        despawn: SummonDespawn::AtDeath,
    }
}

fn active(ctx: &ReducerContext, guid: u64) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| !u.dead)
}

fn start_location(
    quest: u32,
    script: &str,
    at: [f32; 3],
    nearby: impl FnOnce(u32, f32) -> bool,
) -> Option<SummonLocation> {
    if quest != QUEST || script != "go_crystalline_tear" || nearby(ANACHRONOS, 180.0) {
        return None;
    }
    Some(location([at[0], at[1], at[2], 3.75]))
}

pub(crate) fn accept(ctx: &ReducerContext, guid: u64, player: u64, quest: u32) {
    if quest != QUEST {
        return;
    }
    let Some(go) = ctx
        .db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|o| !o.despawned)
    else {
        return;
    };
    let Some(script) = ctx
        .db
        .game_gameobject_script_start()
        .entry()
        .find(go.template_entry)
    else {
        return;
    };
    let Some(at) = start_location(
        quest,
        &script.script_name,
        [go.x, go.y, go.z],
        |entry, range| nearby_creature(ctx, &go, entry, range).is_some(),
    ) else {
        return;
    };
    let Some(user) = active(ctx, player) else {
        return;
    };
    if let Some(timer) = ctx.db.game_gameobject_ai_timer().go_guid().find(guid) {
        if !matches!(timer.action, ObjectAction::Pawn(_)) {
            return;
        }
        lifecycle::cancel(ctx, guid);
    }
    let Ok(controller) = mobility::place_temporary_summon(ctx, &user, ANACHRONOS, at) else {
        return;
    };
    let Some(mut actor) = active(ctx, controller) else {
        return;
    };
    actor.unit_flags |= SPAWNING;
    actor.update(ctx);
    let scene = PawnScene {
        arrival: Arrival::None,
        player,
        controller,
        life: mobility::summon_life_seq(ctx, controller),
        stage: 0,
        fandral: 0,
        green: 0,
        blue: 0,
        red: 0,
        trigger: 0,
        army: vec![],
        gates: vec![],
        open: true,
        gate_arrival: 0,
    };
    lifecycle::schedule(ctx, guid, ObjectAction::Pawn(scene), 100_000);
}

// The gong can interrupt an active scene even while its gates are hidden.
// Find the Tear near the controller, including after the walk to the gate.
pub(super) fn abort(ctx: &ReducerContext, controller: u64) -> bool {
    use lyracore_shared::spatial::{covering_cell_box, grid_cell_id};
    let Some(mut actor) = active(ctx, controller) else {
        return false;
    };
    let at = world::position(ctx, &actor);
    let (x0, x1, y0, y1) = covering_cell_box(at.x, at.y, 200.0);
    let timers = ctx.db.game_gameobject_ai_timer();
    for x in x0..=x1 {
        for y in y0..=y1 {
            let key = (actor.map_id, actor.instance_id, grid_cell_id(x, y));
            for go in ctx.db.game_gameobject().by_cell().filter(key) {
                let Some(timer) = timers.go_guid().find(go.guid) else {
                    continue;
                };
                let ObjectAction::Pawn(mut scene) = timer.action else {
                    continue;
                };
                if scene.controller != controller {
                    continue;
                }
                timers.go_guid().delete(go.guid);
                scene.open = false;
                scene.controller = 0;
                scene.cleanup(ctx);
                actor.traits |= lyracore_shared::constants::creature_traits::INVISIBLE;
                actor.update(ctx);
                crate::aoi::refresh_entity(ctx, controller);
                let _ = mobility::force_despawn(ctx, controller, 900_000);
                return true;
            }
        }
    }
    false
}

fn cast(ctx: &ReducerContext, guid: u64, id: u32, triggered: bool) {
    if let Some(unit) = active(ctx, guid) {
        let level = unit.level as u8;
        if triggered {
            let _ = spell::cast_triggered(ctx, guid, id, level, guid);
        } else {
            let request = spell::CastRequest::new(guid, id, level, guid);
            let _ = spell::begin_cast(ctx, &request, spell::CreatureSpellCasterAdmission::Living);
        }
    }
}

fn emote(ctx: &ReducerContext, guid: u64, id: u32) {
    if let Some(unit) = active(ctx, guid) {
        let _ = rest::play_emote(ctx, unit, id, 0);
    }
}

fn face(ctx: &ReducerContext, guid: u64, target: u64) {
    let _ = movement::apply_relay_facing(ctx, guid, Some(target));
}

fn travel(
    ctx: &ReducerContext,
    guid: u64,
    to: (f32, f32, f32),
    run: bool,
    fly: bool,
) -> Option<u64> {
    let leg = ScriptedMove {
        to,
        run,
        travel_ms: 0,
        pathfinding: !fly,
        inform_point: None,
    };
    if fly {
        leg.fly(ctx, guid).ok()?;
    } else {
        leg.start(ctx, guid).ok()?;
    }
    let spline = ctx.db.game_creature_spline().guid().find(guid)?;
    Some(u64::from(spline.dur_ms))
}

fn depart(ctx: &ReducerContext, guid: u64, to: (f32, f32, f32), delay: u32) {
    let _ = travel(ctx, guid, to, true, true);
    let _ = mobility::force_despawn(ctx, guid, delay);
}

fn gates(ctx: &ReducerContext, tear: &GameObject, entry: u32) -> Option<GameObject> {
    nearest_object(
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((entry, tear.map_id, tear.instance_id))
            .filter(|o| !o.despawned),
        [tear.x, tear.y, tear.z],
        200.0,
    )
}

fn gate_state(ctx: &ReducerContext, guid: u64, open: bool, hidden: bool) {
    if let Some(mut gate) = ctx.db.game_gameobject().guid().find(guid) {
        if !open {
            super::clear_activation(ctx, &mut gate, lyracore_shared::constants::go_type::DOOR);
            gate.respawn_at_micros = 0;
        }
        gate.state = u8::from(open);
        gate.despawned = hidden;
        gate.update(ctx);
    }
}

impl PawnScene {
    fn cast_members(&mut self, ctx: &ReducerContext, actor: &WorldEntity) -> Option<()> {
        for (entry, at) in CAST {
            let guid = mobility::place_temporary_summon(ctx, actor, entry, location(at)).ok()?;
            match entry {
                15382 => self.fandral = guid,
                15378 => self.green = guid,
                15379 => self.red = guid,
                _ => self.blue = guid,
            }
            if guid != self.fandral {
                let mut dragon = active(ctx, guid)?;
                dragon.npc_flags = 0;
                dragon.update(ctx);
            }
        }
        Some(())
    }

    fn warriors(&mut self, ctx: &ReducerContext, actor: &WorldEntity) {
        let mut infantry = vec![];
        let scattered = std::iter::repeat_n(INFANTRY, 20)
            .chain([15414, 15421, 15422].repeat(6))
            .map(|entry| {
                (
                    entry,
                    crate::nav::ground_point(ctx, actor.map_id, CAMP[1], 20.0, || {
                        ctx.random::<f32>()
                    })
                    .unwrap_or(CAMP[1]),
                )
            });
        for (entry, [x, y, z]) in scattered.chain(CAMP.map(|at| (CONQUEROR, at))) {
            let Ok(guid) =
                mobility::place_temporary_summon(ctx, actor, entry, location([x, y, z, 0.0]))
            else {
                continue;
            };
            self.army.push(guid);
            let Some(mut unit) = active(ctx, guid) else {
                continue;
            };
            if entry == INFANTRY {
                unit.faction_template = 1608;
                unit.update(ctx);
                infantry.push((guid, x, y, z));
                continue;
            }
            unit.faction_template = 14;
            unit.update(ctx);
            let mut nearest = None;
            let mut range = 40.0;
            for &(target, tx, ty, tz) in &infantry {
                crate::threat::add_threat(ctx, guid, target, 100);
                let distance = (x - tx).hypot(y - ty).hypot(z - tz);
                if distance < range {
                    range = distance;
                    nearest = Some(target);
                }
            }
            if let Some(target) = nearest {
                crate::threat::add_threat(ctx, guid, target, 100);
                crate::combat::arm_creature_engagement(ctx, guid, target, false);
                crate::threat::add_threat(ctx, target, guid, 100);
                crate::combat::arm_creature_engagement(ctx, target, guid, false);
            }
            if let Some(mut enemy) = active(ctx, guid) {
                enemy.unit_flags |= IMMUNE_TO_NPC;
                enemy.update(ctx);
            }
        }
    }

    fn attack(&self, ctx: &ReducerContext, id: u32) {
        for &guid in &self.army {
            let Some(enemy) = active(ctx, guid) else {
                continue;
            };
            if enemy.entry == INFANTRY || (id == 25172 && enemy.entry != CONQUEROR) {
                continue;
            }
            cast(ctx, guid, id, true);
            if id == 25172 {
                let _ = super::script::ObjectSummon {
                    entry: 180604,
                    seconds: 0,
                    x_bits: 0,
                    y_bits: 0,
                    z_bits: 0,
                    orientation_bits: 0,
                }
                .place(ctx, guid);
            }
        }
    }

    fn freeze(&self, ctx: &ReducerContext) {
        say_by_guid(ctx, self.controller, 10930);
        cast(ctx, self.controller, 25158, false);
        for &guid in &self.army {
            crate::combat::disengage(ctx, guid);
            crate::threat::clear_for_unit(ctx, guid);
            if let Some(mut unit) = active(ctx, guid) {
                unit.unit_flags |= SPAWNING | NOT_SELECTABLE;
                crate::creatures::leg::stop(ctx, &mut unit);
                unit.update(ctx);
                cast(ctx, guid, 25171, true);
            }
        }
    }

    fn clear_army(&mut self, ctx: &ReducerContext) {
        for guid in self.army.drain(..) {
            let _ = mobility::force_despawn(ctx, guid, 0);
        }
        for gate in self.gates.drain(..) {
            gate_state(ctx, gate, self.open, false);
        }
    }

    pub(super) fn cleanup(mut self, ctx: &ReducerContext) {
        self.clear_army(ctx);
        for guid in [
            self.fandral,
            self.green,
            self.blue,
            self.red,
            self.controller,
        ] {
            if guid != 0 {
                let _ = mobility::force_despawn(ctx, guid, 0);
            }
        }
    }

    fn dragon(&mut self, ctx: &ReducerContext, tear: &GameObject) -> Option<u64> {
        let (guid, first, transform, breath, visual) = match self.stage {
            9..=14 => (self.green, 9, 25105, 25145, 25172),
            15..=20 => (self.blue, 15, 25107, 25149, 25168),
            _ => (self.red, 22, 25106, 25150, 25169),
        };
        let step = self.stage - first;
        Some(match step {
            0 => {
                if first == 9 {
                    self.trigger = nearby_creature(ctx, tear, TRIGGER, 60.0)?;
                }
                let trigger = active(ctx, self.trigger)?;
                let mut unit = active(ctx, guid)?;
                unit.unit_flags |= PROTECTED;
                unit.update(ctx);
                self.arrival = Arrival::Dragon;
                return travel(
                    ctx,
                    guid,
                    world::position(ctx, &trigger).point(),
                    true,
                    false,
                );
            }
            1 => {
                cast(ctx, guid, transform, false);
                2000
            }
            2 => {
                emote(ctx, guid, 254);
                1000
            }
            3 => {
                if first == 9 {
                    say_by_guid(ctx, self.blue, 10904);
                }
                cast(ctx, guid, 17131, true);
                cast(ctx, guid, breath, false);
                3000
            }
            4 => {
                self.attack(ctx, visual);
                if first == 22 {
                    self.attack(ctx, 25170);
                }
                if first == 15 {
                    3000
                } else {
                    5000
                }
            }
            5 => {
                if first == 15 {
                    for &gate in &self.gates {
                        gate_state(ctx, gate, true, false);
                    }
                }
                depart(ctx, guid, EXIT, 20_000);
                if first == 22 {
                    face(ctx, self.controller, self.fandral);
                    say_by_guid(ctx, self.controller, 10915);
                    5000
                } else {
                    1000
                }
            }
            _ => return None,
        })
    }

    // MovementInform resumes the same stage only after the spline's duration.
    fn arrived(&mut self, ctx: &ReducerContext, arrival: Arrival) -> Option<u64> {
        Some(match arrival {
            Arrival::Dragon => {
                let (guid, line, pause) = match self.stage {
                    9 => (self.green, 10903, 5000),
                    15 => (self.blue, 10901, 4000),
                    22 => (self.red, 10902, 3000),
                    _ => return None,
                };
                say_by_guid(ctx, guid, line);
                pause
            }
            Arrival::Gate => {
                self.freeze(ctx);
                7000
            }
            Arrival::Scepter => {
                self.arrival = Arrival::Epilogue;
                return travel(
                    ctx,
                    self.fandral,
                    (-8100.921, 1527.740, 2.871),
                    false,
                    false,
                );
            }
            Arrival::Epilogue => {
                face(ctx, self.fandral, self.controller);
                self.clear_army(ctx);
                say_by_guid(ctx, self.fandral, 10932);
                8000
            }
            Arrival::Fragment => {
                let _ = presentation::apply_relay_stand_state(ctx, self.controller, 8);
                let (line, delay) = if self.stage == 48 {
                    (10934, 2000)
                } else {
                    (10935, 4000)
                };
                say_by_guid(ctx, self.controller, line);
                delay
            }
            Arrival::None => return None,
        })
    }

    fn stage(
        &mut self,
        ctx: &ReducerContext,
        tear: &GameObject,
        actor: &WorldEntity,
    ) -> Option<u64> {
        let a = self.controller;
        let f = self.fandral;
        let line = |guid, id, delay| {
            say_by_guid(ctx, guid, id);
            delay
        };
        Some(match self.stage {
            0 => {
                self.cast_members(ctx, actor)?;
                2000
            }
            1 => line(a, 10909, 3000),
            2 => {
                self.warriors(ctx, actor);
                for entry in GATES {
                    let gate = gates(ctx, tear, entry);
                    if let Some(ref go) = gate {
                        if go.state == 0 {
                            self.open = false;
                            gate_state(ctx, go.guid, true, true);
                        }
                    }
                    self.gates.push(gate.map_or(0, |go| go.guid));
                }
                emote(ctx, a, 22);
                3000
            }
            3 => {
                face(ctx, f, a);
                line(f, 10910, 6000)
            }
            4 => {
                face(ctx, f, self.green);
                line(self.green, 10912, 2000)
            }
            5 => line(self.green, 10911, 3000),
            6 => {
                emote(ctx, self.blue, 273);
                line(self.blue, 10913, 4000)
            }
            7 => line(self.red, 10914, 9000),
            8 => line(self.green, 10908, 5000),
            9..=20 | 22..=27 => return self.dragon(ctx, tear),
            21 => line(self.red, 10907, 1000),
            28 => {
                face(ctx, f, a);
                line(f, 10916, 3000)
            }
            29 => line(a, 10917, 1000),
            30 => {
                self.gate_arrival = travel(ctx, a, (-8107.867, 1526.102, 2.645), true, false)?;
                1000
            }
            31 => {
                travel(ctx, f, (-8103.861, 1525.923, 2.677), true, false)?;
                self.arrival = Arrival::Gate;
                return Some(self.gate_arrival.saturating_sub(1000));
            }
            32 => {
                cast(ctx, a, 25159, false);
                gate_state(ctx, self.gates[0], false, false);
                5000
            }
            33 => {
                cast(ctx, a, 25166, false);
                gate_state(ctx, self.gates[1], false, false);
                4000
            }
            34 => line(a, 10920, 3000),
            35 => {
                cast(ctx, f, 25167, false);
                gate_state(ctx, self.gates[2], false, false);
                line(f, 10921, 9000)
            }
            36 => {
                let _ = presentation::apply_relay_stand_state(ctx, f, 8);
                face(ctx, a, f);
                line(f, 10922, 1000)
            }
            37 => line(a, 10923, 6000),
            38 => line(a, 10924, 5000),
            39 => line(a, 10925, 15_000),
            40 => {
                let _ = presentation::equip_swap(ctx, a, SCEPTER, 0, 0);
                say_to(ctx, active(ctx, a)?, 10926, f);
                1500
            }
            41 => {
                let _ = presentation::equip_swap(ctx, a, 0, 0, 0);
                emote(ctx, a, 20);
                1500
            }
            42 => {
                let _ = presentation::equip_swap(ctx, f, SCEPTER, 0, 0);
                let _ = presentation::apply_relay_stand_state(ctx, f, 0);
                line(f, 10927, 3000)
            }
            43 => line(f, 10928, 9000),
            44 => {
                cast(ctx, f, 25182, false);
                let _ = presentation::equip_swap(ctx, f, 0, 0, 0);
                line(f, 10929, 3000)
            }
            45 => {
                say_by_guid(ctx, a, 10931);
                self.arrival = Arrival::Scepter;
                return travel(ctx, f, (-8110.313, 1522.049, 2.618), false, false);
            }
            46 => {
                let duration = travel(ctx, f, (-7997.790, 1548.664, 3.738), false, false)?;
                let _ = mobility::force_despawn(ctx, f, duration.min(15_000) as u32);
                4000
            }
            47 => line(a, 10933, 1000),
            48 => {
                self.arrival = Arrival::Fragment;
                return travel(ctx, a, (-8115.270, 1515.926, 3.305), false, false);
            }
            49 => {
                let _ = presentation::apply_relay_stand_state(ctx, a, 0);
                self.arrival = Arrival::Fragment;
                return travel(ctx, a, (-8116.879, 1530.615, 3.762), false, false);
            }
            50 => {
                if ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(self.player)
                    .is_some_and(|p| {
                        p.is_player()
                            && crate::helpers::in_same_partition(
                                &p,
                                actor.map_id,
                                actor.instance_id,
                            )
                    })
                {
                    crate::quest::group_event_happened(ctx, self.player, actor, QUEST);
                }
                let _ = presentation::apply_relay_stand_state(ctx, a, 0);
                4000
            }
            51 => travel(ctx, a, (-8061.933, 1496.196, 2.556), true, false)? + 1000,
            52 => {
                let mut unit = active(ctx, a)?;
                unit.unit_flags |= PROTECTED;
                unit.update(ctx);
                cast(ctx, a, 25108, false);
                1000
            }
            53 => {
                emote(ctx, a, 254);
                1000
            }
            54 => {
                depart(ctx, a, (-8008.705, 1446.063, 44.104), 5000);
                0
            }
            _ => return None,
        })
    }

    pub(super) fn advance(mut self, ctx: &ReducerContext, tear: &GameObject) {
        let Some(actor) = active(ctx, self.controller).filter(|u| {
            u.entry == ANACHRONOS && mobility::summon_life_seq(ctx, u.guid) == self.life
        }) else {
            self.controller = 0;
            self.cleanup(ctx);
            return;
        };
        let before = self.stage;
        let delay = match std::mem::replace(&mut self.arrival, Arrival::None) {
            Arrival::None => self.stage(ctx, tear, &actor),
            arrival => self.arrived(ctx, arrival),
        };
        let Some(delay) = delay else {
            self.cleanup(ctx);
            return;
        };
        if before == 54 {
            return;
        }
        if self.arrival == Arrival::None {
            self.stage += 1;
        }
        lifecycle::schedule(ctx, tear.guid, ObjectAction::Pawn(self), delay * 1000);
    }
}

#[test]
fn pawn_starts_only_at_the_tear_without_a_nearby_controller() {
    let at = [1.0, 2.0, 3.0];
    let script = "go_crystalline_tear";
    assert!(start_location(8518, script, at, |_, _| unreachable!()).is_none());
    assert!(start_location(8519, "", at, |_, _| unreachable!()).is_none());
    assert!(start_location(8519, script, at, |entry, radius| {
        assert_eq!((entry, radius), (15381, 180.0));
        true
    })
    .is_none());
    let actor = start_location(8519, script, at, |_, _| false).unwrap();
    assert_eq!(
        [actor.x, actor.y, actor.z, actor.orientation],
        [1.0, 2.0, 3.0, 3.75]
    );
    assert_eq!(actor.despawn, SummonDespawn::AtDeath);
    assert_eq!(actor.lifetime_ms, 0);
}
