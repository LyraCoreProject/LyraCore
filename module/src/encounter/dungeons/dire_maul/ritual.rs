//! Pedestal of Immol'thar, d9173eca dreadsteed_ritual.cpp.
use super::*;
use crate::{
    creatures::{
        eventai::{self, mobility::place_object_summon, HomePose, HomePosition, MovementOperation},
        leg::ScriptedMove,
        TickScope,
    },
    gameobject::{self, script},
    world::Position,
    GameObject,
};
use lyracore_package_delta::packed_gameobject_spawn_guid as spawn;

// Imp count, Dread Guard count, delay until the next wave.
const WAVES: [(u8, u8, u64); 23] = [
    (18, 0, 60000),
    (2, 1, 11000),
    (3, 0, 9000),
    (1, 1, 10000),
    (3, 0, 28000),
    (3, 0, 20000),
    (1, 1, 8000),
    (2, 0, 19000),
    (4, 0, 12000),
    (0, 1, 20000),
    (1, 0, 23000),
    (1, 0, 5000),
    (0, 1, 25000),
    (3, 0, 28000),
    (0, 1, 39000),
    (1, 0, 4000),
    (0, 1, 20000),
    (1, 0, 20000),
    (1, 0, 12000),
    (1, 1, 50000),
    (1, 1, 20000),
    (1, 0, 4000),
    (1, 0, 8000),
];
const NODES: [u32; 3] = [99786, 99785, 99787];
const CIRCLE: u32 = 99784;
const PORTAL: u32 = 99783;
const PEDESTAL: u32 = 99895;

#[derive(spacetimedb::SpacetimeType, Clone, Copy, PartialEq, Eq, Debug)]
pub enum RitualStage {
    Setup,
    Defense,
    Ready,
    Calling,
    Finished,
}

#[table(accessor = game_dreadsteed_ritual, name = "volatile_game_dreadsteed_ritual")]
pub struct DreadsteedRitual {
    #[primary_key]
    pub instance_id: u64,
    #[index(btree)]
    pub character_guid: u64,
    pub stage: RitualStage,
    pub step: u8,
    pub next_ms: u64,
    pub wave: u8,
    pub wave_ms: u64,
    pub nodes: u8,
    pub breaks: u8,
    pub break_ms: u64,
    pub remaining_ms: u64,
    pub aura_ms: Vec<u64>,
    pub demons: Vec<u64>,
    pub lord: u64,
}
crate::outside_table_catalog!(game_dreadsteed_ritual);
crate::character_owned!(delete, fn sweep_delete_game_dreadsteed_ritual(ctx, character_guid) {
    let rows = ctx.db.game_dreadsteed_ritual().character_guid().filter(character_guid);
    for row in rows.collect::<Vec<_>>() {
        clear(ctx, row.instance_id);
    }
});
crate::character_owned!(not_transported, fn sweep_transfer_game_dreadsteed_ritual());

fn object(ctx: &ReducerContext, instance: u64, id: u32) -> Option<GameObject> {
    ctx.db
        .game_gameobject()
        .guid()
        .find(gameobject::spawn_in(ctx, spawn(id), instance))
        .filter(|go| go.instance_id == instance && go.map_id == DIRE_MAUL)
}
fn show(ctx: &ReducerContext, instance: u64, id: u32, active: bool) -> Option<GameObject> {
    let mut go = object(ctx, instance, id)?;
    go.despawned = false;
    go.respawn_at_micros = 0;
    go.state = u8::from(!active);
    let go = go.update(ctx);
    if NODES.contains(&id) {
        script::set_flags(ctx, &go, u32::from(active));
    }
    Some(go)
}
fn hide(ctx: &ReducerContext, instance: u64, id: u32) {
    if let Some(mut go) = object(ctx, instance, id) {
        go.despawned = true;
        go.respawn_at_micros = 0;
        go.update(ctx);
    }
}
pub(super) fn clear(ctx: &ReducerContext, instance: u64) {
    let table = ctx.db.game_dreadsteed_ritual();
    if let Some(row) = table.instance_id().find(instance) {
        row.end_defense(ctx);
        for id in 99774..=99787 {
            hide(ctx, instance, id);
        }
        table.instance_id().delete(instance);
    }
}
pub(crate) fn start(ctx: &ReducerContext, caster: &WorldEntity, focus: &GameObject, event: u32) {
    let instance = caster.instance_id;
    if instance == 0 || caster.map_id != DIRE_MAUL || !caster.is_player() {
        return;
    }
    let now = crate::time::now_ms(ctx);
    let table = ctx.db.game_dreadsteed_ritual();
    match (
        event,
        focus.template_entry,
        table.instance_id().find(instance),
    ) {
        (8420, 179701, None) => {
            let at = SummonLocation {
                x: focus.x,
                y: focus.y,
                z: focus.z,
                orientation: focus.orientation,
                lifetime_ms: 420000,
                despawn: SummonDespawn::TimedOrDead,
            };
            let _ = place_temporary_summon(ctx, caster, 14500, at);
            let first = 15000 + u64::from(ctx.random::<u32>() % 15001);
            table.insert(DreadsteedRitual {
                instance_id: instance,
                character_guid: caster.guid,
                stage: RitualStage::Setup,
                step: 0,
                next_ms: now + 9000,
                wave: 0,
                wave_ms: 0,
                nodes: 0,
                breaks: 0,
                break_ms: first,
                remaining_ms: 390000 - first,
                aura_ms: vec![0; 3],
                demons: Vec::new(),
                lord: 0,
            });
        }
        (8428, 179675, Some(mut row)) if row.stage == RitualStage::Ready => {
            row.stage = RitualStage::Calling;
            row.step = 0;
            row.next_ms = now + CALL_DELAYS[0];
            show(ctx, instance, CIRCLE, false);
            show(ctx, instance, PORTAL, false);
            table.instance_id().update(row);
        }
        _ => {}
    }
}
pub(crate) fn repair(ctx: &ReducerContext, go: &GameObject) {
    let Some(index) = NODES
        .iter()
        .position(|&id| spawn(id) == gameobject::spawn_guid_of(ctx, go))
    else {
        return;
    };
    let table = ctx.db.game_dreadsteed_ritual();
    if let Some(mut row) = table.instance_id().find(go.instance_id) {
        row.nodes |= 1 << index;
        show(ctx, row.instance_id, NODES[index], true);
        table.instance_id().update(row);
    }
}
// The circle fades after one second, the horse appears at eight seconds,
// the portal closes at ten, and the lord arrives at eighteen.
const CALL_DELAYS: [u64; 5] = [1000, 7000, 2000, 8000, 5000];
const LORD_INTRO: u32 = 9727;
fn on_ring(go: &GameObject, i: u8, r: f32) -> (f32, f32) {
    let angle = f32::from(i + 1) * std::f32::consts::TAU / 18. + 0.2;
    (go.x + r * angle.cos(), go.y + r * angle.sin())
}

impl DreadsteedRitual {
    fn end_defense(&self, ctx: &ReducerContext) {
        if let Some(go) = object(ctx, self.instance_id, PEDESTAL) {
            script::remove_owned(ctx, go.guid);
        }
        for &guid in &self.demons {
            if let Some(unit) = ctx.db.game_world_entity().guid().find(guid).filter(|u| {
                !u.dead && u.instance_id == self.instance_id && matches!(u.entry, 14482 | 14483)
            }) {
                dialogue::say(ctx, unit, 9768);
                crate::creatures::despawn_creature_entity(ctx, guid);
            }
        }
    }
    fn setup(&mut self, ctx: &ReducerContext, go: &GameObject, now: u64) {
        if self.step < 3 {
            let i = [2, 0, 1][usize::from(self.step)];
            if show(ctx, self.instance_id, NODES[i], true).is_some() {
                self.nodes |= 1 << i;
            }
            self.next_ms = now + [5000, 6000, 7000][usize::from(self.step)];
            self.step += 1;
            return;
        }
        self.stage = RitualStage::Defense;
        self.break_ms += now;
        self.wave_ms = now;
        self.next_ms = now + 45000;
        self.step = 0;
        for i in 0..18 {
            let (x, y) = on_ring(go, i, 56.7);
            let obj = ObjectSummon {
                entry: 179681,
                seconds: 480000,
                x_bits: 0,
                y_bits: 0,
                z_bits: 0,
                orientation_bits: 0,
            };
            let _ = obj.place_at(
                ctx,
                (DIRE_MAUL, self.instance_id),
                Position {
                    x,
                    y,
                    z: -29.8,
                    orientation: 0.,
                },
                go.guid,
                [0.; 4],
            );
        }
        show(ctx, self.instance_id, CIRCLE, false);
    }
    fn spawn_wave(&mut self, ctx: &ReducerContext, go: &GameObject, now: u64) {
        let Some(&(imps, guards, wait)) = WAVES.get(usize::from(self.wave)) else {
            return;
        };
        for index in 0..imps + guards {
            let i = if self.wave == 0 {
                index
            } else {
                (ctx.random::<u32>() % 18) as u8
            };
            let (x, y) = on_ring(go, i, 63.);
            let entry = if index < imps { 14482 } else { 14483 };
            let at = SummonLocation {
                x,
                y,
                z: -28.,
                orientation: (go.y - y).atan2(go.x - x),
                lifetime_ms: 600000,
                despawn: SummonDespawn::TimedOrDead,
            };
            if let Ok(guid) = place_object_summon(ctx, go, entry, at) {
                self.demons.push(guid);
                let home = HomePose {
                    x: go.x.to_bits(),
                    y: go.y.to_bits(),
                    z: go.z.to_bits(),
                    facing: 0,
                };
                eventai::movement::apply(
                    ctx,
                    guid,
                    eventai::current_definition_revision(ctx, guid),
                    MovementOperation::SetHome(HomePosition::Provided(home)),
                );
                let movement = ScriptedMove {
                    to: (go.x, go.y, go.z),
                    run: entry == 14482 && self.wave != 0,
                    travel_ms: 0,
                    pathfinding: true,
                    inform_point: Some(1),
                };
                let _ = movement.start(ctx, guid);
            }
        }
        self.wave += 1;
        self.wave_ms = now + wait;
    }
    fn break_node(&mut self, ctx: &ReducerContext, now: u64) -> bool {
        let count = self.nodes.count_ones();
        if count < 2 {
            return false;
        }
        let pick = (ctx.random::<u32>() % count) as usize;
        let Some(i) = (0..3usize)
            .filter(|&i| self.nodes & (1 << i) != 0)
            .nth(pick)
        else {
            return false;
        };
        self.nodes &= !(1 << i);
        self.aura_ms[i] = 0;
        show(ctx, self.instance_id, NODES[i], false);
        let delay = match self.breaks {
            0..=3 => 35000 + u64::from(ctx.random::<u32>() % 10001),
            4..=7
                if self.remaining_ms > u64::from(7 - self.breaks) * 41000 + 71000
                    && ctx.random::<bool>() =>
            {
                70000
            }
            _ => 41000,
        };
        self.breaks = self.breaks.saturating_add(1);
        self.break_ms = now + delay;
        self.remaining_ms = self.remaining_ms.saturating_sub(delay);
        true
    }
    fn defense(&mut self, ctx: &ReducerContext, go: &GameObject, now: u64) -> bool {
        if now > self.next_ms {
            if self.step < 9 {
                let rune = show(ctx, self.instance_id, 99774 + u32::from(self.step), false);
                self.step += 1;
                self.next_ms = now + 45000;
                if self.step == 9 {
                    self.next_ms = now;
                    if let Some(rune) = rune {
                        crate::native::object::custom_anim(ctx, rune.guid, 0);
                    }
                }
            } else if self.nodes == 7 {
                self.end_defense(ctx);
                self.demons.clear();
                show(ctx, self.instance_id, CIRCLE, true);
                self.stage = RitualStage::Ready;
                return true;
            } else {
                self.next_ms = now + 20000;
            }
        }
        if now >= self.wave_ms {
            self.spawn_wave(ctx, go, now);
        }
        now <= self.break_ms || self.break_node(ctx, now)
    }
    fn refresh(&mut self, ctx: &ReducerContext, now: u64) {
        let Some(player) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(self.character_guid)
            .filter(|p| p.map_id == DIRE_MAUL && p.instance_id == self.instance_id)
        else {
            return;
        };
        for (i, (id, spell)) in [(99786, 23120), (262118, 23226), (99787, 23117)]
            .into_iter()
            .enumerate()
        {
            if self.nodes & (1 << i) == 0 || now <= self.aura_ms[i] {
                continue;
            }
            if let Some(source) = object(ctx, self.instance_id, id) {
                gameobject::cast_object_spell(
                    ctx,
                    &player,
                    source.guid,
                    [source.x, source.y, source.z],
                    spell,
                );
            }
            self.aura_ms[i] = now + 5000;
        }
    }
    fn call(&mut self, ctx: &ReducerContext, go: &GameObject, now: u64) {
        match self.step {
            0 => {
                hide(ctx, self.instance_id, CIRCLE);
            }
            1 | 3 => {
                let (entry, x, y, orientation) = if self.step == 1 {
                    (14502, -39.0447, 812.591, 1.39626)
                } else {
                    (14506, -39.5763, 812.786, 2.26893)
                };
                let at = SummonLocation {
                    x,
                    y,
                    z: -29.4525,
                    orientation,
                    lifetime_ms: 0,
                    despawn: SummonDespawn::WithCorpse,
                };
                if let Ok(guid) = place_object_summon(ctx, go, entry, at) {
                    if entry == 14506 {
                        self.lord = guid;
                        dialogue::say_by_guid(ctx, guid, LORD_INTRO);
                    }
                }
            }
            2 => {
                hide(ctx, self.instance_id, PORTAL);
            }
            _ => {
                if self.lord != 0 {
                    let _ = apply_relay_unit_flags(
                        ctx,
                        self.lord,
                        lyracore_shared::constants::unit_flags::IMMUNE_TO_PLAYER,
                        RelayFlagOperation::Remove,
                    );
                }
                self.stage = RitualStage::Finished;
            }
        }
        self.step += 1;
        if let Some(delay) = CALL_DELAYS.get(usize::from(self.step)) {
            self.next_ms = now + delay;
        }
    }
}
#[test]
fn hel_nurath_announces_his_arrival_ten_seconds_after_the_horse() {
    let mut elapsed = 0_u64;
    assert_eq!(
        CALL_DELAYS.map(|ms| {
            elapsed += ms;
            elapsed
        }),
        [1000, 8000, 10000, 18000, 23000]
    );
    assert_eq!(LORD_INTRO, 9727);
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = crate::time::now_ms(ctx);
    let rows = ctx.db.game_dreadsteed_ritual();
    for mut row in rows
        .iter()
        .filter(|r| scope.covers(r.instance_id))
        .collect::<Vec<_>>()
    {
        let Some(go) = object(ctx, row.instance_id, PEDESTAL) else {
            continue;
        };
        match row.stage {
            RitualStage::Setup if now > row.next_ms => row.setup(ctx, &go, now),
            RitualStage::Defense => {
                if !row.defense(ctx, &go, now) {
                    clear(ctx, row.instance_id);
                    continue;
                }
            }
            RitualStage::Calling if now > row.next_ms => row.call(ctx, &go, now),
            _ => {}
        }
        row.refresh(ctx, now);
        rows.instance_id().update(row);
    }
}
#[test]
fn ritual_opens_with_eighteen_imps_and_adds_guards_on_the_next_wave() {
    assert_eq!(WAVES[0], (18, 0, 60000));
    assert_eq!(WAVES[1], (2, 1, 11000));
    assert_eq!(WAVES[22], (1, 0, 8000));
}
