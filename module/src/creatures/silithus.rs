//! Silithus callbacks from vmangos d9173eca, silithus.cpp and world_event_wareffort.cpp.
use super::{
    eventai::{
        self,
        mobility::{force_despawn, SummonDespawn},
        MovementOperation, RelayFlagOperation,
    },
    leg::{self, ScriptedMove},
    presentation, SummonLocation, TickScope,
};
use crate::{
    combat,
    encounter::dungeons::dialogue::{self, say_by_guid as say},
    game_gameobject, game_gameobject_template, game_world_entity, gameobject, spell, time, world,
    WorldEntity,
};
use lyracore_shared::constants::{npc_flags, unit_flags};
use spacetimedb::{table, ReducerContext, Table};
mod eternal;
mod march;
pub(crate) use eternal::{abort, accept};
pub(super) use march::game_saurfang_march;
pub(crate) use march::{aggro, slay, war_leader};

fn modify(ctx: &ReducerContext, guid: u64, change: impl FnOnce(&mut WorldEntity)) {
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) {
        change(&mut unit);
        unit.update(ctx);
    }
}

fn emote(ctx: &ReducerContext, guid: u64, id: u32) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        let _ = super::rest::play_emote(ctx, unit, id, 0);
    }
}

fn move_to(
    ctx: &ReducerContext,
    guid: u64,
    to: (f32, f32, f32),
    run: bool,
    point: Option<u32>,
    flight: bool,
) -> bool {
    ScriptedMove {
        to,
        run,
        travel_ms: 0,
        pathfinding: !flight,
        inform_point: point,
    }
    .start_with_options(ctx, guid, None, if flight { 0x48 } else { 0x40 })
    .is_ok()
}

fn evade_movement(entry: u32) -> Option<MovementOperation> {
    matches!(entry, 15740..=15742).then_some(MovementOperation::ReplaceIdle(
        eventai::IdleMovementIntent::Stationary,
    ))
}

pub(crate) fn idle_on_evade(ctx: &ReducerContext, guid: u64) -> bool {
    let Some(movement) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .and_then(|u| evade_movement(u.entry))
    else {
        return false;
    };
    // disengage already removed threat. RemoveAllAuras also removes player buffs
    // and auras protected against the ordinary home reset.
    spell::shed_auras(ctx, spell::auras_on(ctx, guid).collect());
    modify(ctx, guid, |unit| leg::stop(ctx, unit));
    eventai::movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        movement,
    );
    true
}

#[table(accessor = game_romankhan_hits, name = "volatile_game_romankhan_hits")]
pub struct RomankhanHits {
    #[primary_key]
    pub guid: u64,
    pub players: Vec<u64>,
    pub check_at: u64,
}
crate::outside_table_catalog!(game_romankhan_hits);

pub(crate) fn clear_hits(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_romankhan_hits();
    if let Some(mut hits) = rows.guid().find(guid) {
        hits.players.clear();
        rows.guid().update(hits);
    }
}

pub(super) fn hit(ctx: &ReducerContext, guid: u64, target: &WorldEntity, spell: u32) {
    if !matches!(spell, 23772..=23774)
        || !target.is_player()
        || !ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| unit.entry == 14862)
    {
        return;
    }
    let rows = ctx.db.game_romankhan_hits();
    let mut hits = rows.guid().find(guid).unwrap_or_else(|| {
        rows.insert(RomankhanHits {
            guid,
            players: vec![],
            check_at: 0,
        })
    });
    if hits.players.contains(&target.guid) {
        return;
    }
    if hits.players.len() < 60 {
        hits.players.push(target.guid);
    }
    if hits.check_at == 0 {
        hits.check_at = time::now_ms(ctx) + 1000;
    }
    rows.guid().update(hits);
}

fn check_hits(ctx: &ReducerContext, scope: &TickScope, now: u64) {
    let rows = ctx.db.game_romankhan_hits();
    for mut hits in rows.iter().filter(|h| h.check_at != 0 && h.check_at < now) {
        let Some(mut boss) = ctx.db.game_world_entity().guid().find(hits.guid) else {
            rows.guid().delete(hits.guid);
            continue;
        };
        if !scope.owns(boss.guid, boss.instance_id) || boss.dead || !boss.in_combat() {
            continue;
        }
        let before = boss.power;
        hits.players.retain(|id| {
            let Some(player) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(*id)
                .filter(|u| u.map_id == boss.map_id && u.instance_id == boss.instance_id)
            else {
                return true;
            };
            if player.dead {
                boss.power =
                    ((boss.power as f32 + boss.max_power as f32 * 0.02) as u32).min(boss.max_power);
                false
            } else {
                combat::enter_combat(ctx, *id);
                true
            }
        });
        if before != boss.power {
            boss.update(ctx);
        }
        hits.check_at = 0;
        rows.guid().update(hits);
    }
}

pub(super) fn spawn(ctx: &ReducerContext, unit: &WorldEntity) {
    if war_leader(ctx, unit) {
        march::spawn(ctx, unit.guid);
    }
    if unit.entry == 14862 {
        reset(ctx, unit);
    }
}
pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    match unit.entry {
        14862 => {
            ctx.db.game_romankhan_hits().guid().delete(unit.guid);
            modify(ctx, unit.guid, |u| u.power = 0);
        }
        15183 => forget(ctx, unit.guid),
        14720 if war_leader(ctx, unit) => march::evade(ctx, unit.guid),
        _ => (),
    }
}

#[table(accessor = game_silithus_scene, name = "volatile_game_silithus_scene")]
#[derive(Default)]
pub struct SilithusScene {
    #[primary_key]
    pub guid: u64,
    pub stage: u8,
    pub due: u64,
    pub objects: Vec<u64>,
    pub player: u64,
    pub tear: u64,
    pub fandral: u64,
    pub green: u64,
    pub blue: u64,
    pub red: u64,
    pub trigger: u64,
    pub army: Vec<u64>,
    pub gate_open: bool,
}
crate::outside_table_catalog!(game_silithus_scene);

const SERVICES: u32 = npc_flags::QUESTGIVER | npc_flags::GOSSIP;
const CRYSTALS: [[f32; 6]; 3] = [
    [-6825.29, 809.125, 51.8699, 0.349065, 0.173648, 0.984808],
    [-6822.21, 808.584, 51.5885, 2.77507, 0.983254, 0.182238],
    [-6823.57, 811.977, 51.4426, 4.41568, -0.803857, 0.594823],
];
// Action 2 activates the prisms. Baristolth takes over at 25.
const CALLING: [(u32, u64); 28] = [
    (10762, 4),
    (0, 5),
    (10829, 7),
    (10830, 11),
    (10831, 9),
    (10832, 11),
    (10833, 11),
    (10836, 9),
    (10837, 3),
    (10838, 4),
    (10839, 12),
    (10840, 9),
    (10841, 9),
    (10842, 12),
    (10843, 12),
    (10844, 12),
    (10845, 12),
    (10846, 12),
    (10847, 12),
    (10848, 9),
    (10849, 3),
    (10850, 12),
    (10851, 9),
    (10852, 3),
    (10853, 4),
    (10854, 5),
    (0, 5),
    (0, 0),
];

pub(crate) fn calling(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let scenes = ctx.db.game_silithus_scene();
    if scenes.guid().find(guid).is_some() {
        return;
    }
    let _ = presentation::apply_relay_npc_flags(ctx, guid, SERVICES, RelayFlagOperation::Remove);
    let objects = CRYSTALS
        .into_iter()
        .filter_map(|[x, y, z, o, s, c]| {
            gameobject::script::ObjectSummon {
                entry: 180514,
                seconds: 0,
                x_bits: x.to_bits(),
                y_bits: y.to_bits(),
                z_bits: z.to_bits(),
                orientation_bits: o.to_bits(),
            }
            .place_at(
                ctx,
                (unit.map_id, unit.instance_id),
                world::position(ctx, &unit),
                guid,
                [0., 0., s, c],
            )
            .ok()
            .map(|go| go.guid)
        })
        .collect();
    scenes.insert(SilithusScene {
        guid,
        stage: 1,
        due: time::now_ms(ctx) + 4000,
        objects,
        ..Default::default()
    });
}

#[derive(Debug, PartialEq)]
enum CallingAction {
    Activate,
    Speech(u32, u32),
    Baristolth(u32),
    Delete,
    Restore,
}

fn calling_action(stage: u8) -> (CallingAction, u64) {
    use CallingAction::*;
    let (line, seconds) = CALLING[usize::from(stage - 1)];
    let action = match stage {
        2 => Activate,
        25 | 26 => Baristolth(line),
        27 => Delete,
        28 => Restore,
        9 => Speech(line, 0),
        8 | 12 => Speech(line, 5),
        _ => Speech(line, 1),
    };
    (action, seconds * 1000)
}

impl SilithusScene {
    fn delete_crystals(&mut self, ctx: &ReducerContext) {
        for id in self.objects.drain(..) {
            if let Some(go) = ctx.db.game_gameobject().guid().find(id) {
                let _ = gameobject::remove_from_script(ctx, &go);
            }
        }
    }
    fn calling_step(&mut self, ctx: &ReducerContext, unit: &WorldEntity) -> u64 {
        use CallingAction::*;
        let (action, delay) = calling_action(self.stage);
        match action {
            Activate => {
                for id in &self.objects {
                    if let (Some(go), Some(template)) = (
                        ctx.db.game_gameobject().guid().find(*id),
                        ctx.db.game_gameobject_template().entry().find(180514u32),
                    ) {
                        gameobject::use_door_or_button(ctx, go, &template);
                    }
                }
            }
            Baristolth(line) => {
                if let Some(id) = eventai::scourge::nearby(ctx, unit, 15180, 50).first() {
                    say(ctx, *id, line);
                }
            }
            Delete => self.delete_crystals(ctx),
            Restore => {
                let _ = presentation::apply_relay_npc_flags(
                    ctx,
                    self.guid,
                    SERVICES,
                    RelayFlagOperation::Add,
                );
            }
            Speech(line, gesture) => {
                if gesture != 0 {
                    emote(ctx, self.guid, gesture);
                }
                say(ctx, self.guid, line);
            }
        }
        delay
    }
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_romankhan_hits().guid().delete(guid);
    march::forget(ctx, guid);
    let scenes = ctx.db.game_silithus_scene();
    if let Some(mut scene) = scenes.guid().find(guid) {
        scenes.guid().delete(guid);
        if scene.player == 0 {
            scene.delete_crystals(ctx);
            let _ =
                presentation::apply_relay_npc_flags(ctx, guid, SERVICES, RelayFlagOperation::Add);
        } else {
            scene.cleanup(ctx);
        }
    }
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if war_leader(ctx, unit) {
        march::arrived(ctx, unit, point);
    }
    if matches!(unit.entry, 15378..=15382) {
        eternal::arrived(ctx, unit, point);
    }
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    check_hits(ctx, scope, now);
    march::update(ctx, scope, now);
    let scenes = ctx.db.game_silithus_scene();
    for mut scene in scenes.iter() {
        let Some(unit) = ctx.db.game_world_entity().guid().find(scene.guid) else {
            forget(ctx, scene.guid);
            continue;
        };
        if !scope.owns(unit.guid, unit.instance_id) {
            continue;
        }
        if unit.dead {
            if scene.player != 0 {
                abort(ctx, unit.guid);
            } else {
                forget(ctx, unit.guid);
            }
            continue;
        }
        if now < scene.due || (scene.player == 0 && now == scene.due) {
            continue;
        }
        let delay = if scene.player == 0 {
            scene.calling_step(ctx, &unit)
        } else {
            scene.eternal_step(ctx, &unit)
        };
        if (scene.player == 0 && scene.stage == 28) || scene.stage == 54 {
            scenes.guid().delete(scene.guid);
            continue;
        }
        scene.stage += 1;
        scene.due = if delay == 0 { u64::MAX } else { now + delay };
        scenes.guid().update(scene);
    }
}

#[test]
fn only_hive_colossi_idle_instead_of_healing_at_home() {
    for entry in [15740, 15741, 15742] {
        assert_eq!(
            evade_movement(entry),
            Some(MovementOperation::ReplaceIdle(
                eventai::IdleMovementIntent::Stationary
            ))
        );
    }
    assert_eq!(evade_movement(15739), None);
    assert_eq!(evade_movement(15743), None);
}

#[test]
fn calling_activates_three_prisms_and_restores_services_after_the_farewell() {
    use CallingAction::*;
    assert_eq!(CRYSTALS.len(), 3);
    assert_eq!(calling_action(1), (Speech(10762, 1), 4000));
    assert_eq!(calling_action(2), (Activate, 5000));
    assert_eq!(calling_action(9), (Speech(10837, 0), 3000));
    assert_eq!(calling_action(25), (Baristolth(10853), 4000));
    assert_eq!(calling_action(26), (Baristolth(10854), 5000));
    assert_eq!(calling_action(27), (Delete, 5000));
    assert_eq!(calling_action(28), (Restore, 0));
    assert_eq!(SERVICES, 3);
}
