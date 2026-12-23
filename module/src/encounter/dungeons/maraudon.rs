//! Maraudon larva spewer, boss_noxxion and celebras_spirit.
use super::*;
use crate::creatures::{
    eventai::{self, mobility::SummonDespawn, ScriptDisplay, ScriptDisplayAction},
    leg::{self, ScriptedMove},
    place_temporary_summon,
    presentation::{apply_relay_display, apply_relay_npc_flags, clear_eventai_presentation},
    SummonLocation,
};
use lyracore_shared::constants::{npc_flags, unit_flags::NOT_SELECTABLE};
use spacetimedb::{rand::Rng, reducer, table, ScheduleAt, SpacetimeType, TimeDuration};

pub(super) const LARVA_SPEWER: u32 = key(MARAUDON, 0);
pub(crate) const SPEWER: u32 = 178559;

pub(crate) fn restore_spewer(ctx: &ReducerContext, object: &mut GameObject) {
    if object.template_entry == SPEWER
        && object.map_id == MARAUDON
        && object.instance_id != 0
        && get_encounter_state(ctx, object.instance_id, LARVA_SPEWER) == ENCOUNTER_DONE
    {
        object.state = 2;
    }
}

pub(crate) fn destroy_spewer(ctx: &ReducerContext, mut object: GameObject) {
    if object.map_id == MARAUDON && object.instance_id != 0 && script_enabled(ctx, MARAUDON) {
        upsert_state_row(ctx, object.instance_id, LARVA_SPEWER, ENCOUNTER_DONE, 0);
    }
    object.state = 2;
    object.update(ctx);
}

fn larva_respawn(despawned: bool, state: u8) -> Option<u32> {
    // Module state 0 projects as GO_STATE_READY.
    (!despawned && state == 0).then_some(4)
}

// instance_maraudon.cpp:123-133,169-179,192-202. IN_PROGRESS is a
// request to recycle the larva and leaves TYPE_LARVA_SPEWER unchanged.
pub(in crate::encounter) fn spew_larva(ctx: &ReducerContext, instance: u64) -> Result<(), String> {
    let spew = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((SPEWER, MARAUDON, instance))
        .find_map(|go| larva_respawn(go.despawned, go.state).map(|delay| (go.guid, delay)));
    if let Some(larva) = ctx
        .db
        .game_creature_spawn()
        .by_entry_map()
        .filter((13533u32, MARAUDON))
        .find(|spawn| spawn.instance_id == instance)
    {
        eventai::mobility::force_despawn(ctx, larva.guid, 0)?;
        let spawns = ctx.db.game_creature_spawn();
        if let Some((mut spawn, (_, secs))) = spawns.guid().find(larva.guid).zip(spew) {
            spawn.respawn_at =
                crate::time::now(ctx) + TimeDuration::from_micros(i64::from(secs) * 1_000_000);
            spawns.guid().update(spawn);
        }
    }
    if let Some((guid, _)) = spew {
        crate::native::object::custom_anim(ctx, guid, 0);
    }
    Ok(())
}

pub(crate) const HIDDEN_MS: u64 = 15000;
const SPIRIT: u32 = 13716;
const QUEST: u32 = 7046;
const TOME: u32 = 178965;
const AURA: u32 = 178964;

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaraudonStep {
    Reappear,
    Leave(u32),
    Walking(u32),
    Prompt,
    Tome,
    Channel,
    Wait,
    Credit,
}

#[table(
    accessor = game_maraudon_timer,
    name = "volatile_game_maraudon_timer",
    scheduled(advance_maraudon),
    index(accessor = by_instance, btree(columns = [instance])),
)]
pub struct MaraudonTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub instance: u64,
    #[unique]
    pub actor: u64,
    pub player: u64,
    pub step: MaraudonStep,
    pub object: u64,
    pub read: bool,
    pub due_ms: u64,
}
crate::outside_table_catalog!(game_maraudon_timer);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_maraudon_timer().by_instance().delete(instance);
}

impl MaraudonTimer {
    fn start(ctx: &ReducerContext, unit: &WorldEntity, player: u64, ms: u64, step: MaraudonStep) {
        Self {
            scheduled_id: 0,
            scheduled_at: ScheduleAt::Time(crate::time::now(ctx)),
            instance: unit.instance_id,
            actor: unit.guid,
            player,
            step,
            object: 0,
            read: false,
            due_ms: 0,
        }
        .arm(ctx, ms, step);
    }

    fn arm(mut self, ctx: &ReducerContext, ms: u64, step: MaraudonStep) {
        let timers = ctx.db.game_maraudon_timer();
        timers.actor().delete(self.actor);
        self.scheduled_id = 0;
        self.step = step;
        self.due_ms = crate::time::now_ms(ctx) + ms;
        // npc_escortAI checks the escort group once a second, including during a pause.
        let ms = if matches!(step, MaraudonStep::Reappear | MaraudonStep::Credit) {
            ms
        } else {
            ms.min(1000)
        };
        let now = crate::time::now(ctx);
        let due = now
            .checked_add(TimeDuration::from_micros(ms as i64 * 1000))
            .unwrap_or(now);
        self.scheduled_at = crate::time::schedule_time(ctx, due);
        timers.insert(self);
    }
}

pub(crate) fn hidden(unit: &WorldEntity) -> bool {
    unit.entry == 13282
        && unit.map_id == MARAUDON
        && unit.instance_id != 0
        && unit.unit_flags & NOT_SELECTABLE != 0
}

pub(super) fn reset(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_maraudon_timer().actor().delete(guid);
    clear_eventai_presentation(ctx, guid);
}

fn morph(ctx: &ReducerContext, guid: u64, hide: bool) {
    let (id, faction, operation) = if hide {
        (11686, 35, RelayFlagOperation::Add)
    } else {
        (11172, 14, RelayFlagOperation::Remove)
    };
    let _ = apply_relay_faction(ctx, guid, faction, false);
    let _ = apply_relay_unit_flags(ctx, guid, NOT_SELECTABLE, operation);
    let _ = apply_relay_display(
        ctx,
        guid,
        ScriptDisplay {
            action: ScriptDisplayAction::Morph,
            id,
            from_template: false,
        },
    );
}

pub(crate) fn split(ctx: &ReducerContext, guid: u64, victim: u64) {
    let Ok(mut unit) = crate::helpers::live_entity(ctx, guid) else {
        return;
    };
    if unit.dead || unit.entry != 13282 || unit.map_id != MARAUDON || unit.instance_id == 0 {
        return;
    }
    leg::stop(ctx, &mut unit);
    let unit = unit.update(ctx);
    morph(ctx, guid, true);
    MaraudonTimer::start(ctx, &unit, 0, HIDDEN_MS, MaraudonStep::Reappear);
    let pose = crate::world::position(ctx, &unit);
    let wave = noxxion_wave(
        (pose.x, pose.y),
        || ctx.rng().gen_range(0.0f32..1.0),
        |x, y| crate::terrain::walking_z(ctx, MARAUDON, unit.instance_id, x, y, pose.z, pose.z),
    );
    for location in wave {
        match place_temporary_summon(ctx, &unit, 13456, location) {
            Ok(add) => {
                crate::combat::arm_creature_engagement(ctx, add, victim, true);
            }
            Err(error) => spacetimedb::log::warn!("Noxxion spawn: {error}"),
        }
    }
}

fn noxxion_wave(
    (cx, cy): (f32, f32),
    mut roll: impl FnMut() -> f32,
    ground: impl Fn(f32, f32) -> f32,
) -> [SummonLocation; 5] {
    std::array::from_fn(|_| {
        let angle = roll() * std::f32::consts::TAU;
        let radius = roll() * 8.0;
        let x = cx + radius * angle.cos();
        let y = cy + radius * angle.sin();
        SummonLocation {
            x,
            y,
            z: ground(x, y),
            orientation: (angle + std::f32::consts::PI) % std::f32::consts::TAU,
            lifetime_ms: 90000,
            despawn: SummonDespawn::TimedOrCorpse,
        }
    })
}

// script_waypoint 13716. Stop at 13, before the unused final row.
const PATH: [(f32, f32, f32); 14] = [
    (653.71, 86.35, -86.8495),
    (654.188, 85.7842, -86.8483),
    (657.902, 80.6139, -86.8336),
    (657.214, 73.26, -86.8296),
    (656.63, 73.2994, -86.8296),
    (653.727, 73.8462, -85.87),
    (656.63, 73.2994, -86.8296),
    (655.702, 67.1959, -86.8284),
    (648.527, 65.1264, -86.7631),
    (649.337, 65.6617, -86.7435),
    (655.702, 67.1959, -86.8284),
    (657.902, 80.6139, -86.8336),
    (653.71, 86.35, -86.8495),
    (654.188, 85.7842, -86.8483),
];

fn flags(ctx: &ReducerContext, guid: u64, operation: RelayFlagOperation) {
    let _ = apply_relay_npc_flags(
        ctx,
        guid,
        npc_flags::GOSSIP | npc_flags::QUESTGIVER,
        operation,
    );
}

pub(crate) fn accept(ctx: &ReducerContext, guid: u64, player: u64) {
    let Ok(unit) = crate::helpers::live_entity(ctx, guid) else {
        return;
    };
    if unit.dead
        || unit.map_id != MARAUDON
        || unit.instance_id == 0
        || unit.entry != SPIRIT
        || unit.in_combat()
        || ctx.db.game_maraudon_timer().actor().find(guid).is_some()
    {
        return;
    }
    MaraudonTimer::start(ctx, &unit, player, 5000, MaraudonStep::Leave(0));
    flags(ctx, guid, RelayFlagOperation::Remove);
    dialogue::say(ctx, unit, 8952);
}

fn remove(ctx: &ReducerContext, guid: u64) {
    if guid == 0 {
        return;
    }
    if let Some(go) = ctx.db.game_gameobject().guid().find(guid) {
        let _ = crate::gameobject::remove_from_script(ctx, &go);
    }
}

fn place(ctx: &ReducerContext, unit: &WorldEntity, entry: u32) -> Result<u64, String> {
    let (x, y, z, o, rotation) = if entry == TOME {
        (
            652.431f32,
            74.7087f32,
            -85.3355f32,
            6.16101f32,
            [0., 0., -0.0610485, 0.998135],
        )
    } else {
        (652.463f32, 74.0851f32, -85.3353f32, 3.054616f32, [0.; 4])
    };
    ObjectSummon {
        entry,
        seconds: 0,
        x_bits: x.to_bits(),
        y_bits: y.to_bits(),
        z_bits: z.to_bits(),
        orientation_bits: o.to_bits(),
    }
    .place_at(
        ctx,
        (MARAUDON, unit.instance_id),
        crate::world::position(ctx, unit),
        0,
        rotation,
    )
    .map(|go| go.guid)
}

fn nearby_objects<'a>(
    ctx: &'a ReducerContext,
    unit: &WorldEntity,
    entry: u32,
    range: f32,
) -> impl Iterator<Item = GameObject> + 'a {
    let at = crate::world::position(ctx, unit);
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, MARAUDON, unit.instance_id))
        .filter(move |go| {
            (go.x - at.x).powi(2) + (go.y - at.y).powi(2) + (go.z - at.z).powi(2) < range * range
        })
}

fn after_point(point: u32) -> (u64, MaraudonStep) {
    use MaraudonStep::*;
    match point {
        1 => (8000, Leave(2)),
        3 => (4000, Prompt),
        5 => (4000, Leave(6)),
        9 => (3000, Leave(10)),
        13 => (3000, Credit),
        _ => (0, Leave(point + 1)),
    }
}

fn walk(ctx: &ReducerContext, guid: u64, point: u32) -> Result<(), String> {
    ScriptedMove {
        to: PATH[point as usize],
        run: point <= 1,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(point),
    }
    .start(ctx, guid)
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry != SPIRIT || unit.map_id != MARAUDON || unit.dead {
        return;
    }
    let Some(mut timer) = ctx
        .db
        .game_maraudon_timer()
        .actor()
        .find(unit.guid)
        .filter(|t| {
            t.instance == unit.instance_id
                && (t.step == MaraudonStep::Walking(point)
                    || (point == 4 && t.step == MaraudonStep::Prompt))
        })
    else {
        return;
    };
    let Some(mut actor) = ctx.db.game_world_entity().guid().find(unit.guid) else {
        return;
    };
    match point {
        0 => {
            leg::face(ctx, &mut actor, 5.342044);
            let home = crate::world::position(ctx, &actor);
            let pose = eventai::HomePose {
                x: home.x.to_bits(),
                y: home.y.to_bits(),
                z: home.z.to_bits(),
                facing: home.orientation.to_bits(),
            };
            actor.update(ctx);
            eventai::movement::apply(
                ctx,
                unit.guid,
                eventai::current_definition_revision(ctx, unit.guid),
                eventai::MovementOperation::SetHome(eventai::HomePosition::Provided(pose)),
            );
        }
        1 => dialogue::say(ctx, actor, 8953),
        3 => {
            dialogue::say_to(ctx, actor, 8954, timer.player);
            // The countdown starts here and runs during the short walk to point four.
            if walk(ctx, unit.guid, 4).is_err() {
                ctx.db.game_maraudon_timer().actor().delete(unit.guid);
                return reset_escort(ctx, timer);
            }
        }
        4 => {
            leg::face(ctx, &mut actor, 3.009412);
            actor.update(ctx);
            return;
        }
        5 => {
            // The preplaced aura and the ritual summon have separate lifetimes.
            if let Some(mut aura) = nearby_objects(ctx, unit, AURA, 250.0).next() {
                aura.despawned = false;
                aura.respawn_at_micros = crate::time::now_micros(ctx) + 360_000_000;
                aura.update(ctx);
            }
            dialogue::say(ctx, actor, 8949);
            timer.object = place(ctx, unit, AURA).unwrap_or(0);
        }
        6 => {
            dialogue::say(ctx, actor, 8955);
            for mut creator in nearby_objects(ctx, unit, 178560, 40.0) {
                creator.state = 1;
                creator.update(ctx);
            }
        }
        9 => {
            remove(ctx, timer.object);
            timer.object = 0;
        }
        _ => {}
    }
    let (delay, step) = after_point(point);
    timer.arm(ctx, delay, step);
}

fn in_range(ctx: &ReducerContext, a: &WorldEntity, b: &WorldEntity, range: f32) -> bool {
    a.map_id == b.map_id
        && a.instance_id == b.instance_id
        && crate::world::distance_sq(ctx, a, b)
            < (range
                + crate::combat::reach::bounding_radius(ctx, a)
                + crate::combat::reach::bounding_radius(ctx, b))
            .powi(2)
}

fn book_delay(step: MaraudonStep, remaining: u64) -> Option<u64> {
    match step {
        MaraudonStep::Channel | MaraudonStep::Wait => Some(remaining.min(1000)),
        _ => None,
    }
}

pub(crate) fn read(
    ctx: &ReducerContext,
    user: &WorldEntity,
    go: &GameObject,
) -> Result<(), String> {
    if go.template_entry != TOME
        || go.map_id != MARAUDON
        || go.instance_id == 0
        || user.instance_id != go.instance_id
        || user.map_id != MARAUDON
        || !crate::quest::quest_is_incomplete(ctx, user.guid, QUEST)
    {
        return Ok(());
    }
    let reader = crate::helpers::live_entity(ctx, user.guid)?;
    crate::chat::apply_send_chat_to(
        ctx,
        reader,
        0,
        crate::chat::CHAT_SAY,
        0,
        "Shal myrinan ishnu daldorah...".into(),
    )?;
    crate::gameobject::remove_from_script(ctx, go)?;
    for mut timer in ctx
        .db
        .game_maraudon_timer()
        .by_instance()
        .filter(go.instance_id)
        .collect::<Vec<_>>()
    {
        let Some(spirit) = ctx.db.game_world_entity().guid().find(timer.actor) else {
            continue;
        };
        if spirit.entry != SPIRIT || spirit.dead || !in_range(ctx, user, &spirit, 40.0) {
            continue;
        }
        let step = timer.step;
        let remaining = timer.due_ms.saturating_sub(crate::time::now_ms(ctx));
        if let Some(delay) = book_delay(step, remaining) {
            timer.read = true;
            if timer.object == go.guid {
                timer.object = 0;
            }
            timer.arm(ctx, delay, step);
        }
    }
    Ok(())
}

fn escort_nearby(ctx: &ReducerContext, actor: &WorldEntity, player: u64) -> bool {
    let nearby = |u: &WorldEntity| in_range(ctx, actor, u, 100.0);
    let entities = ctx.db.game_world_entity();
    let Some(owner) = entities.guid().find(player) else {
        return false;
    };
    nearby(&owner)
        || crate::group::group_of(ctx, player).is_some_and(|group| {
            crate::group::members_of(ctx, group.group_id)
                .into_iter()
                .any(|m| {
                    entities
                        .guid()
                        .find(m.character_guid)
                        .as_ref()
                        .is_some_and(nearby)
                })
        })
}

fn reset_escort(ctx: &ReducerContext, timer: MaraudonTimer) {
    remove(ctx, timer.object);
    let spawns = ctx.db.game_creature_spawn();
    let Some(mut spawn) = spawns.guid().find(timer.actor) else {
        flags(ctx, timer.actor, RelayFlagOperation::Add);
        return;
    };
    crate::creatures::despawn_creature_entity(ctx, timer.actor);
    let (_, delay) = spawn.respawn_delays(ctx.random(), ctx.random());
    spawn.despawn_at = crate::time::timer_never(ctx);
    spawn.respawn_at = crate::time::now(ctx)
        .checked_add(TimeDuration::from_micros(i64::from(delay) * 1_000_000))
        .unwrap_or_else(|| crate::time::timer_never(ctx));
    spawns.guid().update(spawn);
}

#[reducer]
pub fn advance_maraudon(ctx: &ReducerContext, timer: MaraudonTimer) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    use MaraudonStep::*;
    let mut timer = timer;
    if !ctx
        .db
        .game_maraudon_timer()
        .scheduled_id()
        .delete(timer.scheduled_id)
        || !crate::instance::run_is_live(ctx, timer.instance, MARAUDON)
    {
        return;
    }
    let Some(actor) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.actor)
        .filter(|u| u.map_id == MARAUDON && u.instance_id == timer.instance && !u.dead)
    else {
        remove(ctx, timer.object);
        return;
    };
    let guid = timer.actor;
    let step = timer.step;
    if step == Reappear {
        if hidden(&actor) {
            morph(ctx, guid, false);
        }
        return;
    }
    if actor.entry != SPIRIT {
        return;
    }
    let remaining = timer.due_ms.saturating_sub(crate::time::now_ms(ctx));
    if actor.in_combat() {
        return timer.arm(
            ctx,
            if step == Credit {
                1000
            } else {
                remaining + 1000
            },
            step,
        );
    }
    if step != Credit && !escort_nearby(ctx, &actor, timer.player) {
        if ctx
            .db
            .game_world_entity()
            .guid()
            .find(timer.player)
            .is_some_and(|p| p.instance_id == timer.instance && p.map_id == MARAUDON)
        {
            crate::quest::fail_script_group(ctx, timer.player, QUEST);
        }
        return reset_escort(ctx, timer);
    }
    if remaining != 0 {
        return timer.arm(ctx, remaining, step);
    }
    match step {
        Leave(point) => {
            if walk(ctx, guid, point).is_ok() {
                // MovementInform replaces this timeout when the leg lands.
                return timer.arm(ctx, 60000, Walking(point));
            }
        }
        Prompt => {
            dialogue::say(ctx, actor, 8950);
            return timer.arm(ctx, 1000, Tome);
        }
        Tome => {
            if let Ok(object) = place(ctx, &actor, TOME) {
                timer.object = object;
                return timer.arm(ctx, 1000, Channel);
            }
        }
        Channel => {
            dialogue::say(ctx, actor, 8951);
            let ms = if timer.read { 1000 } else { 30000 };
            return timer.arm(ctx, ms, Wait);
        }
        Wait if timer.read => {
            dialogue::say(ctx, actor, 8948);
            return timer.arm(ctx, 1000, Leave(5));
        }
        Credit => {
            flags(ctx, guid, RelayFlagOperation::Add);
            if let Some(player) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(timer.player)
                .filter(|p| {
                    p.instance_id == timer.instance
                        && p.map_id == MARAUDON
                        && crate::quest::quest_is_incomplete(ctx, p.guid, QUEST)
                })
            {
                crate::quest::event_happened(ctx, player.guid, QUEST);
                if let Some(npc) = ctx.db.game_world_entity().guid().find(guid) {
                    crate::native::gossip::reopen(ctx, &player, &npc);
                }
            }
            return;
        }
        Walking(_) | Wait | Reappear => {}
    }
    reset_escort(ctx, timer);
}

#[test]
fn celebras_pauses_at_the_tome_and_stops_before_the_unused_last_waypoint() {
    use MaraudonStep::*;
    assert_eq!(after_point(1), (8000, Leave(2)));
    assert_eq!(after_point(3), (4000, Prompt));
    assert_eq!(after_point(5), (4000, Leave(6)));
    assert_eq!(after_point(9), (3000, Leave(10)));
    assert_eq!(after_point(13), (3000, Credit));
    assert_eq!(PATH[12], PATH[0]);
    assert_eq!(PATH[13], PATH[1]);
}

#[test]
fn reading_the_tome_shortens_the_wait_without_skipping_the_channel_or_extending_a_deadline() {
    use MaraudonStep::*;
    assert_eq!(book_delay(Channel, 600), Some(600));
    assert_eq!(book_delay(Wait, 30000), Some(1000));
    assert_eq!(book_delay(Wait, 80), Some(80));
    assert_eq!(book_delay(Prompt, 4000), None);
    assert_eq!(book_delay(Credit, 3000), None);
}

#[test]
fn noxxion_sends_five_timed_spawns_facing_back_toward_his_position() {
    let mut rolls = [0., 1., 0.25, 0.5, 0.5, 0.75, 0.75, 0.125, 0.875, 0.625].into_iter();
    let wave = noxxion_wave((10., 12.), || rolls.next().unwrap(), |x, y| x + y);
    assert_eq!(wave.len(), 5);
    assert_eq!((wave[0].x, wave[0].y), (18., 12.));
    for add in wave {
        let dx = add.x - 10.;
        let dy = add.y - 12.;
        assert!(dx.hypot(dy) <= 8.);
        assert!(dx * add.orientation.cos() + dy * add.orientation.sin() < 0.);
        assert_eq!(add.z, add.x + add.y);
        assert_eq!(add.lifetime_ms, 90000);
        assert_eq!(add.despawn, SummonDespawn::TimedOrCorpse);
    }
}

#[test]
fn only_a_ready_larva_spewer_triggers_the_four_second_return() {
    assert_eq!(larva_respawn(false, 0), Some(4));
    assert_eq!(larva_respawn(false, 2), None);
    assert_eq!(larva_respawn(false, 1), None);
    assert_eq!(larva_respawn(true, 0), None);
}
