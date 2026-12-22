//! Battleground_alterac.cpp assault escorts and defenders. A route survives
//! combat resets, while a new life starts over at the original spawn.
use super::{
    alterac_command::cast,
    eventai::{self, movement, HomePose, HomePosition, IdleMovementIntent, MovementOperation},
    leg::ScriptedMove,
    patrol::game_creature_script_waypoint,
    tick::game_creature_spline,
    TickScope,
};
use crate::{
    battleground::tables::{game_alterac_valley, game_battleground_player},
    combat::{
        self,
        reach::{bounding_radius, in_melee_reach, MeleeBody},
    },
    encounter::dungeons::dialogue::say_by_guid,
    game_creature_spawn, game_gameobject, game_melee_attack, game_world_entity, spell, time, world,
    WorldEntity,
};
use lyracore_shared::constants::{npc_flags::QUESTGIVER, unit_flags};
use spacetimedb::{table, ReducerContext, Table, TimeDuration};

const INVOCATION: u32 = 11206;
const STOP: u32 = u32::MAX;
type Point = (f32, f32, f32);

#[table(
    accessor = game_alterac_troops,
    name = "volatile_game_alterac_troops",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
#[derive(Default, PartialEq, Clone)]
pub struct AlteracTroops {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub entry: u32,
    pub next_point: u32,
    pub depart_ms: u64,
    pub regroup: bool,
    pub speech_ms: u64,
    pub transform_ms: u64,
    pub disappear_ms: u64,
    pub mount: u32,
    pub invoking: bool,
    pub fighting: bool,
    pub shoot_ms: u64,
    pub lost_ms: u64,
    pub flash_ms: u64,
    pub bomb_ms: u64,
    pub mine_ms: u64,
}
crate::outside_table_catalog!(game_alterac_troops);

#[table(accessor = game_alterac_supplies, name = "volatile_game_alterac_supplies")]
#[derive(Default)]
pub struct AlteracSupplies {
    #[primary_key]
    pub instance_id: u64,
    // Keep the four legacy armor columns for existing Shards. AlteracValley owns the levels.
    pub alliance_scraps: u32,
    pub horde_scraps: u32,
    pub alliance_level: u8,
    pub horde_level: u8,
    pub blood: u32,
    pub crystals: u32,
    pub soldier: u32,
    pub lieutenant: u32,
    pub commander: u32,
    pub medals: u32,
    pub lieutenant_medals: u32,
    pub commander_medals: u32,
    pub alliance_irondeep: u32,
    pub alliance_coldtooth: u32,
    pub horde_irondeep: u32,
    pub horde_coldtooth: u32,
    pub wolves: u32,
    pub rams: u32,
    pub wolf_hides: u32,
    pub ram_hides: u32,
}
crate::outside_table_catalog!(game_alterac_supplies);

pub(crate) fn destroyed(ctx: &ReducerContext, id: u64) {
    ctx.db.game_alterac_supplies().instance_id().delete(id);
    ctx.db.game_alterac_troops().by_instance().delete(id);
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_alterac_troops().creature_guid().delete(guid);
}

fn supplies(ctx: &ReducerContext, id: u64) -> AlteracSupplies {
    ctx.db
        .game_alterac_supplies()
        .instance_id()
        .find(id)
        .unwrap_or(AlteracSupplies {
            instance_id: id,
            ..Default::default()
        })
}

fn save(ctx: &ReducerContext, row: AlteracSupplies) {
    let table = ctx.db.game_alterac_supplies();
    if table.instance_id().find(row.instance_id).is_some() {
        table.instance_id().update(row);
    } else {
        table.insert(row);
    }
}

fn mine_guard(entry: u32, level: u8) -> Option<u32> {
    let base = match entry {
        13089 => 13534,
        13097 => 13537,
        13099 => 13540,
        13081 => 13543,
        13096 => 13546,
        13087 => 13549,
        13080 => 13552,
        13098 => 13555,
        _ => return None,
    };
    match level {
        0 => Some(entry),
        1..=3 => Some(base + u32::from(level) - 1),
        _ => None,
    }
}

fn armor(ctx: &ReducerContext, instance: u64) -> [u8; 2] {
    ctx.db
        .game_alterac_valley()
        .instance_id()
        .find(instance)
        .map_or([0, 0], |av| [av.alliance_armor, av.horde_armor])
}

fn assault_troop([alliance, horde]: [u8; 2], frostwolf: bool) -> u32 {
    if frostwolf {
        13528 + u32::from(horde)
    } else {
        13524 + u32::from(alliance)
    }
}

fn upgrade(ctx: &ReducerContext, u: &WorldEntity, original: u32, levels: [u8; 2]) {
    // AV_mineNpcAI tests exactly 85, even for the AV-specific faction templates.
    let level = levels[usize::from(u.faction_template == 85)];
    if let Some(entry) = mine_guard(original, level).filter(|&e| e != u.entry) {
        let _ = eventai::mobility::script_update_entry(ctx, u.guid, entry);
    }
}

pub(super) fn rider(u: &WorldEntity) -> bool {
    u.map_id == 30 && matches!(u.entry, 13161 | 13178 | 14943..=14948)
}

fn reset_rider(ctx: &ReducerContext, guid: u64) {
    edit(ctx, guid, |c| {
        super::presentation::set_fly(c, true);
        c.movement_flags &= !lyracore_shared::movement_flags::WALK_MODE;
    });
    motion(
        ctx,
        guid,
        MovementOperation::SetWalking(eventai::WalkingMode::RunByDefault),
    );
}

fn air_home(entry: u32) -> Option<Point> {
    match entry {
        14943..=14945 => Some((618.4, -87.97, 85.77)),
        14946..=14948 => Some((-1311.53, -355.28, 130.93)),
        _ => None,
    }
}

pub(super) fn sight(entry: u32) -> Option<f32> {
    match entry {
        13516..=13523 => Some(80.),
        14943..=14948 => Some(50.),
        _ => None,
    }
}

fn motion(ctx: &ReducerContext, guid: u64, op: MovementOperation) {
    movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        op,
    );
}

fn home(ctx: &ReducerContext, guid: u64, (x, y, z): Point) {
    motion(
        ctx,
        guid,
        MovementOperation::SetHome(HomePosition::Provided(HomePose {
            x: x.to_bits(),
            y: y.to_bits(),
            z: z.to_bits(),
            facing: 0,
        })),
    );
}

fn wander(ctx: &ReducerContext, guid: u64) {
    motion(
        ctx,
        guid,
        MovementOperation::ReplaceIdle(IdleMovementIntent::RandomAroundHomePosition(
            eventai::RandomMovementIntent { radius_yd: 55 },
        )),
    );
}

fn edit(ctx: &ReducerContext, guid: u64, f: impl FnOnce(&mut WorldEntity)) {
    if let Some(mut u) = ctx.db.game_world_entity().guid().find(guid) {
        f(&mut u);
        u.update(ctx);
    }
}

fn root(ctx: &ReducerContext, u: &WorldEntity) {
    motion(
        ctx,
        u.guid,
        MovementOperation::SetImmobilized(eventai::ImmobilizationInstruction {
            enabled: true,
            combat_only: false,
        }),
    );
    if !spell::has_aura(ctx, u.guid, 17507) {
        super::ahnqiraj::cast(
            ctx,
            u,
            17507,
            u.guid,
            spell::CreatureSpellStartMode::Triggered,
        );
    }
}

fn commander(entry: u32) -> Option<u32> {
    match entry {
        13440 => Some(13441),
        13576 => Some(13577),
        _ => None,
    }
}

fn specialist(entry: u32) -> bool {
    matches!(entry, 13356 | 13357 | 13597 | 13598)
}

pub(super) fn spawn(ctx: &ReducerContext, u: &WorldEntity) -> bool {
    if u.map_id != 30 {
        return false;
    }
    let now = time::now_ms(ctx);
    let guid = u.guid;
    let mut row = AlteracTroops {
        creature_guid: guid,
        instance_id: u.instance_id,
        entry: u.entry,
        next_point: STOP,
        ..Default::default()
    };
    match u.entry {
        12159 => {
            let spawns = ctx.db.game_creature_spawn();
            let Some(mut spawn) = spawns.guid().find(guid) else {
                return false;
            };
            let delay = korrak_delay(spawn.life_seq);
            if delay > 0 {
                super::despawn_creature_entity(ctx, guid);
                spawn.respawn_at = time::now(ctx) + TimeDuration::from_micros(delay);
                spawns.guid().update(spawn);
                return true;
            }
            if spawn.life_seq == 2 {
                say_by_guid(ctx, guid, 9038);
            }
            return false;
        }
        13256 | 13419 => {
            invoked(ctx, u, now);
            motion(
                ctx,
                guid,
                MovementOperation::ReplaceIdle(IdleMovementIntent::Stationary),
            );
            say_by_guid(ctx, guid, if u.entry == 13256 { 8616 } else { 8736 });
            if u.entry == 13256 {
                row.speech_ms = now + 3000;
            }
            home(ctx, guid, (-260., -290., 6.7));
            row.next_point = 0;
            row.depart_ms = now + 1000;
        }
        13516..=13523 => root(ctx, u),
        13440 | 13576 => {
            row.mount = if u.entry == 13440 { 1166 } else { 2786 };
            edit(ctx, guid, |c| c.mount_display_id = row.mount);
        }
        13524..=13531
        | 13284
        | 13443
        | 13236
        | 13442
        | 13446
        | 13449
        | 13179..=13181
        | 13437..=13439
        | 13441
        | 13577 => {
            row.mount = match u.entry {
                13441 => 1166,
                13577 => 2786,
                _ => u.mount_display_id,
            };
            if row.mount != u.mount_display_id {
                edit(ctx, guid, |c| c.mount_display_id = row.mount);
            }
            if u.entry == 13443 {
                cast(ctx, u, guid, 22128, now);
            }
        }
        e if rider(u) => {
            reset_rider(ctx, guid);
            // AV_WarRiderAI only relocates named riders. Beacon summons
            // retain their spawn as home and never enter the bombing loop.
            if let Some(at) = air_home(e) {
                home(ctx, guid, at);
                combat::swing::evade_one(ctx, guid);
            } else {
                wander(ctx, guid);
            }
        }
        e if mine_guard(e, 0).is_some() => upgrade(ctx, u, e, armor(ctx, u.instance_id)),
        e if specialist(e) => {}
        _ => return false,
    }
    ctx.db.game_alterac_troops().insert(row);
    false
}

fn korrak_delay(life: u64) -> i64 {
    if life == 1 {
        7_200_000_000
    } else {
        0
    }
}

impl AlteracTroops {
    fn take_over(&mut self, leader: &Self, now: u64) {
        self.next_point = leader.next_point;
        self.depart_ms = now;
        self.disappear_ms = cavalry_deadline(self.disappear_ms, now, || true);
    }

    fn engage(&mut self, now: u64, invoking: bool) {
        self.fighting = true;
        self.invoking = invoking;
        self.shoot_ms = now + 100;
        self.lost_ms = 0;
        self.flash_ms = now + 5000;
        self.bomb_ms = now + 2700;
        self.mine_ms = now + 9000;
    }
    fn restore(&mut self) -> Option<(u32, bool)> {
        if !self.fighting {
            return None;
        }
        self.fighting = false;
        Some((self.mount, std::mem::take(&mut self.invoking)))
    }
}

pub(super) fn aggro(ctx: &ReducerContext, u: &WorldEntity) {
    let table = ctx.db.game_alterac_troops();
    let Some(mut row) = table.creature_guid().find(u.guid).filter(|r| !r.fighting) else {
        return;
    };
    let invoking = matches!(u.entry, 13284 | 13443 | 13236 | 13442)
        && (spell::has_aura(ctx, u.guid, INVOCATION) || row.invoking);
    if row.next_point != STOP {
        // Resume toward the interrupted node from the combat start position.
        home(ctx, u.guid, world::position(ctx, u).point());
    }
    row.engage(time::now_ms(ctx), invoking);
    if u.mount_display_id != 0 {
        row.mount = u.mount_display_id;
    }
    table.creature_guid().update(row);
    if invoking {
        spell::break_channel(ctx, u.guid);
        spell::interrupt_cast(ctx, u.guid);
        super::u2_d::remove_aura(ctx, u.guid, INVOCATION);
    }
    if u.mount_display_id != 0 {
        edit(ctx, u.guid, |c| c.mount_display_id = 0);
    }
    if specialist(u.entry) {
        for player in players(ctx, u) {
            if !player.dead
                && crate::faction::is_hostile(ctx, u.faction_template, player.faction_template)
            {
                crate::threat::engage_without_threat(ctx, u.guid, player.guid);
            }
        }
    }
}

pub(super) fn reset(ctx: &ReducerContext, u: &WorldEntity) {
    if u.map_id != 30 || u.dead {
        return;
    }
    let table = ctx.db.game_alterac_troops();
    let Some(mut row) = table.creature_guid().find(u.guid) else {
        return;
    };
    if rider(u) {
        reset_rider(ctx, u.guid);
    }
    let Some((mount, invoke)) = row.restore() else {
        return;
    };
    table.creature_guid().update(row);
    if mount != 0 {
        edit(ctx, u.guid, |c| c.mount_display_id = mount);
    }
    if u.entry == 13443 {
        super::ahnqiraj::cast(
            ctx,
            u,
            22128,
            u.guid,
            spell::CreatureSpellStartMode::Triggered,
        );
    }
    if invoke {
        cast(ctx, u, u.guid, INVOCATION, time::now_ms(ctx));
    }
    if matches!(u.entry, 13516..=13523) {
        root(ctx, u);
    }
}

pub(super) fn reached_home(ctx: &ReducerContext, u: &WorldEntity) {
    if u.map_id != 30 {
        return;
    }
    if rider(u) {
        wander(ctx, u.guid);
    }
    if matches!(u.entry, 13516..=13523) {
        root(ctx, u);
    }
}

fn swell(entry: u32, player: bool) -> bool {
    entry == 13256 && player
}

pub(super) fn slay(ctx: &ReducerContext, killer: u64, player: bool) {
    if !player {
        return;
    }
    if let Some(u) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(killer)
        .filter(|u| u.map_id == 30 && !u.dead && swell(u.entry, player))
    {
        say_by_guid(ctx, killer, 8618);
        super::ahnqiraj::cast(
            ctx,
            &u,
            21307,
            killer,
            spell::CreatureSpellStartMode::Triggered,
        );
    }
}

fn players(ctx: &ReducerContext, u: &WorldEntity) -> Vec<WorldEntity> {
    ctx.db
        .game_battleground_player()
        .by_instance()
        .filter(u.instance_id)
        .filter(|p| p.entered)
        .filter_map(|p| ctx.db.game_world_entity().guid().find(p.character_guid))
        .filter(|p| p.map_id == 30 && p.instance_id == u.instance_id)
        .collect()
}

fn nearby(ctx: &ReducerContext, u: &WorldEntity, entry: u32, range: f32) -> Vec<WorldEntity> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .filter(|v| {
            v.instance_id == u.instance_id
                && v.map_id == 30
                && world::distance_sq(ctx, u, v) < range * range
        })
        .collect()
}

fn flash_target(form: u32, player: f32, pet: Option<f32>) -> Option<bool> {
    if matches!(form, 1 | 3 | 4 | 5 | 8) && player < 35. {
        Some(false)
    } else if pet.is_some_and(|d| d < 35.) {
        Some(true)
    } else {
        None
    }
}

fn flash(ctx: &ReducerContext, u: &WorldEntity) -> Option<u64> {
    let at = world::position(ctx, u);
    let distance = |v: &WorldEntity| {
        let to = world::position(ctx, v);
        (to.x - at.x).hypot(to.y - at.y) - bounding_radius(ctx, u) - bounding_radius(ctx, v)
    };
    players(ctx, u).into_iter().find_map(|p| {
        let pet = super::pet_of(ctx, p.guid);
        match flash_target(p.form(), distance(&p), pet.as_ref().map(distance))? {
            true => pet.map(|v| v.guid),
            false => Some(p.guid),
        }
    })
}

fn visible(range: f32, los: bool) -> bool {
    range < 80. && los
}

fn fight(ctx: &ReducerContext, u: &WorldEntity, row: &mut AlteracTroops, now: u64) {
    let guid = u.guid;
    let victim = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .and_then(|a| ctx.db.game_world_entity().guid().find(a.target_guid))
        .filter(|v| !v.dead && v.instance_id == u.instance_id && v.map_id == 30);
    if specialist(u.entry) {
        let Some(v) = victim else {
            return;
        };
        if now > row.flash_ms && flash(ctx, u).is_some_and(|t| cast(ctx, u, t, 29419, now)) {
            row.flash_ms = now + 7500;
        }
        if now > row.bomb_ms {
            cast(ctx, u, v.guid, 9143, now);
            row.bomb_ms = now + 7500;
        }
        if now > row.mine_ms {
            cast(ctx, u, guid, 22498, now);
            row.mine_ms = now + 9000;
        }
    } else if matches!(u.entry, 13516..=13523) {
        let seen = victim.as_ref().is_some_and(|v| {
            visible(
                world::distance_sq(ctx, u, v).sqrt()
                    - bounding_radius(ctx, u)
                    - bounding_radius(ctx, v),
                crate::nav::has_los(
                    ctx,
                    30,
                    u.instance_id,
                    world::position(ctx, u).point(),
                    world::position(ctx, v).point(),
                ),
            )
        });
        if !seen {
            if row.lost_ms == 0 {
                row.lost_ms = now + 3000;
            }
            if now > row.lost_ms {
                combat::swing::evade(ctx, guid);
            }
            return;
        }
        row.lost_ms = 0;
        if let Some(v) = victim.filter(|v| {
            now > row.shoot_ms && !in_melee_reach(&MeleeBody::of(ctx, u), &MeleeBody::of(ctx, v))
        }) {
            if cast(ctx, u, v.guid, 22121, now) {
                row.shoot_ms = now + 1700;
            }
        }
    }
}

fn follower(entry: u32) -> u32 {
    if entry == 13236 {
        13284
    } else {
        13443
    }
}

fn ritual(ctx: &ReducerContext, u: &WorldEntity, row: &mut AlteracTroops) {
    let horde = u.entry == 13236;
    say_by_guid(ctx, u.guid, if horde { 8632 } else { 8735 });
    let now = time::now_ms(ctx);
    row.invoking = cast(ctx, u, u.guid, INVOCATION, now);
    for v in nearby(ctx, u, follower(u.entry), 30.) {
        movement::stop_follow(ctx, v.guid);
        home(ctx, v.guid, world::position(ctx, &v).point());
        motion(
            ctx,
            v.guid,
            MovementOperation::ReplaceIdle(IdleMovementIntent::Stationary),
        );
        if cast(ctx, &v, u.guid, INVOCATION, now) {
            let rows = ctx.db.game_alterac_troops();
            if let Some(mut escort) = rows.creature_guid().find(v.guid) {
                escort.invoking = true;
                rows.creature_guid().update(escort);
            }
        }
    }
    let (entry, x, y, z, o, r): (u32, f32, f32, f32, f32, [f32; 4]) = if horde {
        (
            178465,
            -360.139,
            -133.403,
            26.4856,
            4.41568,
            [0., 0., -0.803857, 0.594823],
        )
    } else {
        (
            178670,
            -199.993,
            -343.217,
            6.77662,
            3.68265,
            [0., 0., -0.96363, 0.267241],
        )
    };
    let object = crate::gameobject::script::ObjectSummon {
        entry,
        seconds: 0,
        x_bits: x.to_bits(),
        y_bits: y.to_bits(),
        z_bits: z.to_bits(),
        orientation_bits: o.to_bits(),
    };
    let _ = object.place_at(ctx, (30, u.instance_id), world::position(ctx, u), u.guid, r);
}

fn invoked(ctx: &ReducerContext, u: &WorldEntity, now: u64) {
    let horde = u.entry == 13256;
    let (object, leader) = if horde {
        (178465u32, 13236)
    } else {
        (178670, 13442)
    };
    let at = world::position(ctx, u);
    for go in ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((object, 30u32, u.instance_id))
    {
        if (go.x - at.x).hypot(go.y - at.y) < 200. {
            crate::gameobject::script::queue_removal(ctx, &go);
        }
    }
    for p in players(ctx, u).into_iter().filter(|p| !p.dead) {
        super::u2_d::remove_aura(ctx, p.guid, INVOCATION);
    }
    for entry in [leader, follower(leader)] {
        for v in nearby(ctx, u, entry, 200.) {
            spell::break_channel(ctx, v.guid);
            spell::interrupt_cast(ctx, v.guid);
            super::u2_d::remove_aura(ctx, v.guid, INVOCATION);
            let rows = ctx.db.game_alterac_troops();
            if let Some(mut row) = rows.creature_guid().find(v.guid) {
                row.invoking = false;
                if entry == leader && row.next_point == STOP {
                    if horde {
                        say_by_guid(ctx, v.guid, 8626);
                    }
                    row.disappear_ms = now + if horde { 600000 } else { 6000 };
                }
                rows.creature_guid().update(row);
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum Cue {
    Mount(u32, u32),
    Invoke,
    Regroup(u32),
    Questgiver,
    Home,
    Speak(u32),
    ClaimBase,
    Stop,
}

fn cue(entry: u32, point: u32) -> Option<Cue> {
    use Cue::*;
    Some(match (entry, point) {
        (13179, 74) | (13180, 84) | (13181, 97) | (13437, 92) | (13438, 66) | (13439, 76) => {
            Questgiver
        }
        (13441, 2) => Regroup(8890),
        (13577, 5) => Regroup(8906),
        (13441, 81) | (13577, 92) => Home,
        (13236, 6) => Mount(12242, 1166),
        (13442, 3) => Mount(9695, 9695),
        (13236, 42) | (13442, 48) => Mount(0, 0),
        (13236, 43) | (13442, 49) => Invoke,
        (13446, 2) => Regroup(8906),
        (13449, 2) => Regroup(8890),
        (13446, 48) | (13449, 53) => Home,
        (13256, 30) => ClaimBase,
        (13256, 31) => Stop,
        (13419, 1) => Speak(8737),
        (13419, 21) => Stop,
        _ => return None,
    })
}

fn advance(ctx: &ReducerContext, u: &WorldEntity, row: &mut AlteracTroops, now: u64) {
    if row.next_point == STOP
        || row.fighting
        || now < row.depart_ms
        || u.in_combat()
        || movement::returning_home(ctx, u.guid)
    {
        return;
    }
    if row.regroup {
        form_up(ctx, u);
        row.regroup = false;
    }
    let leg = ctx.db.game_creature_spline().guid().find(u.guid);
    let micros = time::now_micros(ctx);
    if world::leg_in_flight(u, leg.as_ref(), micros) {
        return;
    }
    let Some(node) = ctx
        .db
        .game_creature_script_waypoint()
        .by_path()
        .filter((4u8, u.entry))
        .filter(|p| p.point >= row.next_point)
        .min_by_key(|p| p.point)
    else {
        return;
    };
    let at = world::position_on_leg(u, leg.as_ref(), micros);
    if (at.x - node.x).hypot(at.y - node.y) > 0.5 {
        let run = matches!(u.entry, 13179..=13181|13437..=13439)
            || row.mount != 0
            || (matches!(u.entry, 13446 | 13449) && row.next_point > 2);
        let _ = ScriptedMove {
            to: (node.x, node.y, node.z),
            run,
            travel_ms: 0,
            pathfinding: true,
            inform_point: None,
        }
        .start(ctx, u.guid);
        return;
    }
    row.next_point = node.point + 1;
    row.depart_ms = now + u64::from(node.wait_ms);
    let Some(action) = cue(u.entry, node.point) else {
        return;
    };
    match action {
        Cue::Mount(mount, other) => {
            row.mount = mount;
            edit(ctx, u.guid, |c| c.mount_display_id = mount);
            for v in nearby(ctx, u, follower(u.entry), 40.) {
                edit(ctx, v.guid, |c| c.mount_display_id = other);
                let rows = ctx.db.game_alterac_troops();
                if let Some(mut escort) = rows.creature_guid().find(v.guid) {
                    escort.mount = other;
                    rows.creature_guid().update(escort);
                }
            }
        }
        Cue::Regroup(line) => {
            say_by_guid(ctx, u.guid, line);
            row.depart_ms = now + 6000;
            row.regroup = true;
        }
        Cue::Speak(line) => say_by_guid(ctx, u.guid, line),
        Cue::Stop => {
            if u.entry == 13419 {
                say_by_guid(ctx, u.guid, 8739);
            }
            row.next_point = STOP;
        }
        Cue::Home | Cue::Questgiver | Cue::Invoke | Cue::ClaimBase => {
            home(ctx, u.guid, at.point());
            if action == Cue::ClaimBase {
                say_by_guid(ctx, u.guid, 8740);
                return;
            }
            row.next_point = STOP;
            if action == Cue::Questgiver {
                edit(ctx, u.guid, |c| c.npc_flags |= QUESTGIVER);
            }
            if action == Cue::Invoke {
                ritual(ctx, u, row);
            }
        }
    }
}

fn flight(ctx: &ReducerContext, u: &WorldEntity, row: &mut AlteracTroops, now: u64) {
    if row.transform_ms != 0 && now > row.transform_ms {
        row.transform_ms = 0;
        row.disappear_ms = now + 5000;
        edit(ctx, u.guid, |c| {
            c.npc_flags &= !QUESTGIVER;
            c.display_id = if u.entry <= 13181 { 11012 } else { 1148 };
            super::presentation::set_fly(c, true);
        });
        cast(ctx, u, u.guid, 24085, now);
        let p = world::position(ctx, u);
        let _ = ScriptedMove {
            to: (p.x, p.y, p.z + 30.),
            run: true,
            travel_ms: 0,
            pathfinding: false,
            inform_point: None,
        }
        .start_with_options(ctx, u.guid, None, 0x48);
    } else if row.disappear_ms != 0 && now > row.disappear_ms {
        row.disappear_ms = 0;
        super::ahnqiraj::cast(
            ctx,
            u,
            24699,
            u.guid,
            spell::CreatureSpellStartMode::Triggered,
        );
        let p = world::position(ctx, u);
        let _ = super::place_temporary_summon(
            ctx,
            u,
            match u.entry {
                13438 => 14946,
                13437 => 14947,
                13439 => 14948,
                _ => u.entry - 13179 + 14943,
            },
            super::SummonLocation {
                x: p.x,
                y: p.y,
                z: p.z,
                orientation: p.orientation,
                lifetime_ms: 10000,
                despawn: eventai::mobility::SummonDespawn::AtDeath,
            },
        );
    }
}

// AV_NpcEventAI::JustDied hands the current waypoint to riders within
// 100 yards. The separate 200-yard corpse check only starts their timer.
pub(super) fn commander_died(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_alterac_troops();
    let Some(leader) = rows.creature_guid().find(guid) else {
        return;
    };
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let entry = match leader.entry {
        13441 => 13440,
        13577 => 13576,
        _ => return,
    };
    let now = time::now_ms(ctx);
    for rider in nearby(ctx, &unit, entry, 100.)
        .into_iter()
        .filter(|v| !v.dead)
    {
        let Some(mut row) = rows.creature_guid().find(rider.guid) else {
            continue;
        };
        let _ = super::u2_b::leave(ctx, rider);
        row.take_over(&leader, now);
        rows.creature_guid().update(row);
    }
}

fn cavalry_deadline(deadline: u64, now: u64, dead: impl FnOnce() -> bool) -> u64 {
    if deadline == 0 && dead() {
        now + 600000
    } else {
        deadline
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_alterac_troops();
    let active: Vec<_> = match scope {
        TickScope::Only(id) => rows.by_instance().filter(*id).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(0u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    let mut levels = std::collections::HashMap::new();
    for mut row in active {
        if row.next_point == STOP
            && row.speech_ms == 0
            && row.transform_ms == 0
            && row.disappear_ms == 0
            && commander(row.entry).is_none()
            && mine_guard(row.entry, 0).is_none()
            && !(row.fighting && (specialist(row.entry) || matches!(row.entry, 13516..=13523)))
        {
            continue;
        }
        let guid = row.creature_guid;
        let Some(u) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| !u.dead && u.map_id == 30 && u.instance_id == row.instance_id)
        else {
            continue;
        };
        if mine_guard(row.entry, 0).is_some() {
            upgrade(
                ctx,
                &u,
                row.entry,
                *levels
                    .entry(u.instance_id)
                    .or_insert_with(|| armor(ctx, u.instance_id)),
            );
            continue;
        }
        let before = row.clone();
        if row.speech_ms != 0 && now >= row.speech_ms {
            say_by_guid(ctx, guid, 8617);
            row.speech_ms = 0;
        }
        if let Some(leader) = commander(u.entry) {
            row.disappear_ms = cavalry_deadline(row.disappear_ms, now, || {
                nearby(ctx, &u, leader, 200.).iter().any(|c| c.dead)
            });
        }
        if matches!(u.entry, 13179..=13181 | 13437..=13439) {
            flight(ctx, &u, &mut row, now);
        } else if row.disappear_ms != 0 && now > row.disappear_ms {
            if matches!(u.entry, 13236 | 13442) {
                for v in nearby(ctx, &u, follower(u.entry), 100.) {
                    super::ignatz::disappear(ctx, v.guid);
                }
            }
            super::ignatz::disappear(ctx, guid);
            continue;
        }
        if row.fighting && (specialist(u.entry) || matches!(u.entry, 13516..=13523)) {
            fight(ctx, &u, &mut row, now);
        }
        advance(ctx, &u, &mut row, now);
        if row != before && rows.creature_guid().find(guid).as_ref() == Some(&before) {
            rows.creature_guid().update(row);
        }
    }
}

fn begin(ctx: &ReducerContext, u: &WorldEntity, rescuer: Option<&WorldEntity>) {
    let rows = ctx.db.game_alterac_troops();
    let Some(mut row) = rows
        .creature_guid()
        .find(u.guid)
        .filter(|r| r.next_point == STOP)
    else {
        return;
    };
    motion(
        ctx,
        u.guid,
        MovementOperation::ReplaceIdle(IdleMovementIntent::Stationary),
    );
    row.next_point = 0;
    row.depart_ms = time::now_ms(ctx);
    rows.creature_guid().update(row);
    edit(ctx, u.guid, |c| {
        c.unit_flags &= !(unit_flags::SPAWNING | unit_flags::IMMUNE_TO_PLAYER);
        c.unit_flags |= unit_flags::PVP;
        c.npc_flags &= !QUESTGIVER;
        if let Some(player) = rescuer {
            c.dynamic_flags = 0;
            c.faction_template = player.faction_template;
        }
    });
    if matches!(u.entry, 13236 | 13442) {
        for (i, v) in nearby(ctx, u, follower(u.entry), 40.)
            .into_iter()
            .enumerate()
        {
            movement::follow(
                ctx,
                v.guid,
                u,
                eventai::FollowInstruction {
                    offset_bits: 3f32.to_bits(),
                    angle_bits: (2.4 + i as f32 * 0.5).to_bits(),
                    random_angle: false,
                },
            );
        }
    }
}

fn donate(counter: &mut u32, count: u32) -> bool {
    *counter += count;
    if *counter < 200 {
        return false;
    }
    *counter = 0;
    true
}

pub(crate) fn reward(ctx: &ReducerContext, giver: u64, entry: u32, quest: u32) {
    if !matches!(
        entry,
        13179..=13181 | 13236 | 13442 | 13446 | 13449 | 13437..=13439 | 12096 | 12097 | 13441 | 13577 | 13616 | 13617
    ) {
        return;
    }
    let Some(u) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(giver)
        .filter(|u| u.map_id == 30 && u.entry == entry && !u.dead)
    else {
        return;
    };
    let mut s = supplies(ctx, u.instance_id);
    let mut start = false;
    match (entry, quest) {
        (12096, 5892) => s.alliance_irondeep += 10,
        (12096, 6982) => s.alliance_coldtooth += 10,
        (12097, 5893) => s.horde_coldtooth += 10,
        (12097, 6985) => s.horde_irondeep += 10,
        (13616, 7001) => s.wolves += 1,
        (13617, 7027) => s.rams += 1,
        (13441, 7002) => s.ram_hides += 1,
        (13577, 7026) => s.wolf_hides += 1,
        (13438, 6942) => s.medals += 1,
        (13439, 6941) => s.lieutenant_medals += 1,
        (13437, 6943) => s.commander_medals += 1,
        (13179, 6825) => s.soldier += 1,
        (13180, 6826) => s.lieutenant += 1,
        (13181, 6827) => s.commander += 1,
        (13236, 6801 | 7385) => start = donate(&mut s.blood, if quest == 7385 { 5 } else { 1 }),
        (13442, 6881 | 7386) => start = donate(&mut s.crystals, if quest == 7386 { 5 } else { 1 }),
        (13446, 6846) | (13449, 6901) => start = true,
        _ => return,
    }
    save(ctx, s);
    if start {
        begin(ctx, &u, None);
    }
}

pub(crate) fn rescue(ctx: &ReducerContext, u: &WorldEntity, actor: &WorldEntity) -> bool {
    use lyracore_shared::faction::{team_for_race, TEAM_HORDE};
    if u.map_id != 30 || !matches!(u.entry, 13179..=13181 | 13437..=13439) {
        return false;
    }
    let horde = u.entry <= 13181;
    if horde != (team_for_race(actor.race()) == TEAM_HORDE) {
        return false;
    }
    let p = world::position(ctx, u);
    let (x, y, z) = if horde {
        (-1338.6, -328.16, 90.8)
    } else {
        (575.116, -51.90, 37.62)
    };
    if (p.x - x).hypot(p.y - y).hypot(p.z - z) <= 15. {
        return false;
    }
    if u.entry == 13439 {
        cast(ctx, u, u.guid, 5759, time::now_ms(ctx));
    }
    begin(ctx, u, Some(actor));
    true
}

fn wing(entry: u32, s: &AlteracSupplies) -> Option<(u32, u32)> {
    match entry {
        13438 if s.medals >= 90 => Some((8796, 10351)),
        13439 if s.lieutenant_medals >= 60 => Some((8799, 10353)),
        13437 if s.commander_medals >= 30 => Some((8793, 10349)),
        13179 if s.soldier >= 90 => Some((8667, 10341)),
        13180 if s.lieutenant >= 60 => Some((8669, 10343)),
        13181 if s.commander >= 30 => Some((8671, 10346)),
        _ => None,
    }
}

// The first option asks for a report. It never spends the gathered supplies.
fn report(entry: u32, s: &AlteracSupplies) -> Option<(u32, u32)> {
    let (amount, question, reply) = match entry {
        13236 => (s.blood, 8641, 6098),
        13442 => (s.crystals, 8757, 6175),
        12096 | 12097 => {
            let total = if entry == 12096 {
                s.alliance_irondeep + s.alliance_coldtooth
            } else {
                s.horde_irondeep + s.horde_coldtooth
            };
            return Some((
                9128,
                match total {
                    0..=140 => 6733,
                    141..=230 => 6732,
                    _ => 6731,
                },
            ));
        }
        _ => return None,
    };
    let stage = match amount {
        0..=99 => 0,
        100..=159 => 1,
        _ => 2,
    };
    Some((question + 2 * stage, reply + stage))
}

pub(crate) fn has_menu(u: &WorldEntity) -> bool {
    u.map_id == 30
        && matches!(u.entry, 12096 | 12097 | 13179..=13181 | 13236 | 13437..=13439 | 13441 | 13442 | 13577)
}

pub(crate) fn offers(
    ctx: &ReducerContext,
    u: &WorldEntity,
    player: u64,
) -> Option<(u32, Vec<u32>)> {
    if !has_menu(u) || u.npc_flags & QUESTGIVER == 0 {
        return None;
    }
    let s = supplies(ctx, u.instance_id);
    let eligible = || {
        [729, 730]
            .into_iter()
            .filter_map(|id| crate::reputation::rank_and_war(ctx, player, id).map(|r| r.0))
            .any(|rank| rank >= 3)
    };
    if let Some((question, _)) = report(u.entry, &s) {
        let mut lines = vec![question];
        if let Some(order) = assault_order(u.entry, &s).filter(|_| eligible()) {
            lines.push(order);
        }
        let greeting = if matches!(u.entry, 12096 | 12097) {
            6255
        } else {
            0
        };
        return Some((greeting, lines));
    }
    if !eligible() {
        return None;
    }
    if let Some(line) = assault_order(u.entry, &s) {
        return Some((0, vec![line]));
    }
    let (beacon, launch) = wing(u.entry, &s)?;
    let row = ctx.db.game_alterac_troops().creature_guid().find(u.guid)?;
    (row.transform_ms == 0 && row.next_point == STOP).then_some((0, vec![beacon, launch]))
}

pub(crate) fn select(
    ctx: &ReducerContext,
    u: &WorldEntity,
    player: u64,
    source: u32,
    index: usize,
) -> Option<u32> {
    let (_, lines) = offers(ctx, u, player)?;
    if lines.first() != Some(&source) || index >= lines.len() {
        return None;
    }
    let mut s = supplies(ctx, u.instance_id);
    if index == 0 {
        if let Some((_, reply)) = report(u.entry, &s) {
            return Some(reply);
        }
    }
    match u.entry {
        12096 | 12097 | 13441 | 13577 => mobilize(ctx, u, player, &mut s),
        13179..=13181 | 13437..=13439 if index == 0 => {
            let (count, item, line) = match u.entry {
                13438 => (&mut s.medals, 17506, 0),
                13439 => (&mut s.lieutenant_medals, 17507, 10357),
                13437 => (&mut s.commander_medals, 17505, 10358),
                13179 => (&mut s.soldier, 17324, 10339),
                13180 => (&mut s.lieutenant, 17325, 10342),
                _ => (&mut s.commander, 17323, 10347),
            };
            *count = 0;
            if line != 0 {
                say_by_guid(ctx, u.guid, line);
            }
            if crate::items::item_count(ctx, player, item) == 0 {
                let _ = crate::items::grant_item(ctx, player, item, 1);
            }
        }
        13179..=13181 | 13437..=13439 => {
            let rows = ctx.db.game_alterac_troops();
            if let Some(mut row) = rows.creature_guid().find(u.guid) {
                row.transform_ms = time::now_ms(ctx) + 5000;
                rows.creature_guid().update(row);
            }
        }
        _ => return None,
    }
    save(ctx, s);
    None
}

fn assault_order(entry: u32, s: &AlteracSupplies) -> Option<u32> {
    match entry {
        12096 if s.alliance_irondeep >= 280 || s.alliance_coldtooth >= 70 => Some(9050),
        12097 if s.horde_irondeep >= 70 || s.horde_coldtooth >= 280 => Some(9050),
        13441 if s.wolves >= 25 && s.ram_hides >= 25 => Some(8903),
        13577 if s.rams >= 25 && s.wolf_hides >= 25 => Some(8903),
        _ => None,
    }
}

fn summon(
    ctx: &ReducerContext,
    u: &WorldEntity,
    entry: u32,
    (x, y, z, orientation): (f32, f32, f32, f32),
) -> Result<u64, String> {
    super::place_temporary_summon(
        ctx,
        u,
        entry,
        super::SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 10000,
            despawn: eventai::mobility::SummonDespawn::AtDeath,
        },
    )
}

fn mobilize(ctx: &ReducerContext, u: &WorldEntity, player: u64, s: &mut AlteracSupplies) {
    if matches!(u.entry, 13441 | 13577) {
        let wolf = u.entry == 13441;
        if wolf {
            s.wolves = 0;
            s.ram_hides = 0;
        } else {
            s.rams = 0;
            s.wolf_hides = 0;
        }
        say_by_guid(ctx, u.guid, if wolf { 8887 } else { 8905 });
        for i in 0..8 {
            let step = (i % 5) as f32;
            let at = if wolf {
                let (x, y, o) = if i < 4 {
                    (-1230., -611., 5.4)
                } else {
                    (-1223., -619., 2.22)
                };
                (x - 4. * step, y - 3. * step, 54., o)
            } else {
                let (x, y) = if i < 4 { (610., -35.) } else { (607., -37.) };
                (x + 2. * step, y - 3. * step, 45., 0.6)
            };
            let _ = summon(ctx, u, if wolf { 13440 } else { 13576 }, at);
        }
        begin(ctx, u, None);
        return;
    }
    let horde = u.entry == 12097;
    let entry = assault_troop(armor(ctx, u.instance_id), horde);
    let (leader, at, item, line) = if horde {
        s.horde_irondeep = 0;
        s.horde_coldtooth = 0;
        (13449, (-470.38, -51.84, 41., 5.93), 17442, 8913)
    } else {
        s.alliance_irondeep = 0;
        s.alliance_coldtooth = 0;
        (13446, (-243.75, -431.32, 20., 2.59), 17353, 8907)
    };
    say_by_guid(ctx, u.guid, line);
    if crate::items::item_count(ctx, player, item) == 0 {
        let _ = crate::items::grant_item(ctx, player, item, 1);
    }
    let _ = summon(ctx, u, leader, at);
    for i in 0..10 {
        let step = (i % 5) as f32;
        let at = if horde {
            let (x, y) = if i < 5 {
                (-472.2, -48.4)
            } else {
                (-474.8, -48.7)
            };
            (x - 0.4 * step, y - 1.6 * step, 41.3, 5.93)
        } else {
            let (x, y) = if i < 5 {
                (-240.9, -431.11)
            } else {
                (-238.35, -432.42)
            };
            (x - step, y - step, 20.2, 2.59)
        };
        let _ = summon(ctx, u, entry, at);
    }
}

fn form_up(ctx: &ReducerContext, u: &WorldEntity) {
    use super::patrol::{AGGRO_TOGETHER, EVADE_TOGETHER, FORMATION_MOVE};
    let (entries, range, cry) = match u.entry {
        13441 => (13440..=13440, 50., 8891),
        13577 => (13576..=13576, 20., 8908),
        13446 => (13524..=13527, 40., 8908),
        13449 => (13528..=13531, 40., 8891),
        _ => return,
    };
    let from = world::position(ctx, u);
    for entry in entries {
        for v in nearby(ctx, u, entry, range).into_iter().filter(|v| !v.dead) {
            let to = world::position(ctx, &v);
            let offset = eventai::FollowInstruction {
                offset_bits: from.dist_sq(&to).sqrt().to_bits(),
                angle_bits: ((to.y - from.y).atan2(to.x - from.x) - to.orientation).to_bits(),
                random_angle: false,
            };
            say_by_guid(ctx, v.guid, cry);
            if let Some(leader) = ctx.db.game_world_entity().guid().find(u.guid) {
                let _ = super::u2_b::join(
                    ctx,
                    v,
                    leader,
                    offset,
                    FORMATION_MOVE | AGGRO_TOGETHER | EVADE_TOGETHER,
                );
            }
        }
    }
}

pub(crate) fn call_boss(
    ctx: &ReducerContext,
    portal: &crate::GameObject,
    user: &WorldEntity,
) -> Result<(), String> {
    let entry = match portal.template_entry {
        178465 => 13256u32,
        178670 => 13419,
        _ => return Ok(()),
    };
    if ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .any(|v| v.map_id == 30 && v.instance_id == user.instance_id && !v.dead)
    {
        return Ok(());
    }
    summon(
        ctx,
        user,
        entry,
        (portal.x, portal.y, portal.z, portal.orientation),
    )
    .map(drop)
}

#[test]
fn collectors_report_their_own_stock_at_each_dialogue_boundary() {
    let mut s = AlteracSupplies::default();
    for (stock, reply) in [(140, 6733), (141, 6732), (230, 6732), (231, 6731)] {
        s.alliance_irondeep = stock - 50;
        s.alliance_coldtooth = 50;
        assert_eq!(report(12096, &s), Some((9128, reply)));
        assert_eq!(report(12097, &s), Some((9128, 6733)));
    }
    for (amount, stage) in [(99, 0), (100, 1), (159, 1), (160, 2)] {
        s.blood = amount;
        assert_eq!(report(13236, &s), Some((8641 + stage * 2, 6098 + stage)));
        assert_eq!(report(13442, &s), Some((8757, 6175)));
    }
    s.crystals = 160;
    assert_eq!(report(13442, &s), Some((8761, 6177)));
    assert_eq!(report(13441, &s), None);
}

#[test]
fn either_mine_funds_ground_orders_at_its_own_sides_price() {
    let mut s = AlteracSupplies {
        alliance_irondeep: 279,
        alliance_coldtooth: 69,
        horde_irondeep: 69,
        horde_coldtooth: 279,
        ..Default::default()
    };
    for entry in [12096, 12097] {
        assert_eq!(assault_order(entry, &s), None);
    }
    s.alliance_coldtooth += 1;
    s.horde_irondeep += 1;
    for entry in [12096, 12097] {
        assert_eq!(assault_order(entry, &s), Some(9050));
    }
    s.alliance_coldtooth = 0;
    s.horde_irondeep = 0;
    s.alliance_irondeep += 1;
    s.horde_coldtooth += 1;
    for entry in [12096, 12097] {
        assert_eq!(assault_order(entry, &s), Some(9050));
    }
}

#[test]
fn cavalry_requires_both_contributions_from_the_same_side() {
    let mut s = AlteracSupplies {
        wolves: 25,
        wolf_hides: 25,
        ..Default::default()
    };
    assert_eq!(assault_order(13441, &s), None);
    assert_eq!(assault_order(13577, &s), None);
    s.ram_hides = 25;
    assert_eq!(assault_order(13441, &s), Some(8903));
    assert_eq!(assault_order(13577, &s), None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guse_returns_at_74_and_requires_ninety_soldier_flesh() {
        let mut s = AlteracSupplies {
            soldier: 89,
            ..Default::default()
        };
        assert_eq!(cue(13179, 73), None);
        assert_eq!(cue(13179, 74), Some(Cue::Questgiver));
        assert_eq!(wing(13179, &s), None);
        s.soldier += 1;
        assert_eq!(wing(13179, &s), Some((8667, 10341)));
        assert_eq!(wing(13180, &s), None);
    }

    #[test]
    fn jeztor_returns_at_84_and_uses_the_west_beacon() {
        let mut s = AlteracSupplies {
            lieutenant: 59,
            ..Default::default()
        };
        assert_eq!(cue(13180, 74), None);
        assert_eq!(cue(13180, 84), Some(Cue::Questgiver));
        assert_eq!(wing(13180, &s), None);
        s.lieutenant += 1;
        assert_eq!(wing(13180, &s), Some((8669, 10343)));
    }

    #[test]
    fn mulverick_returns_at_97_and_uses_the_snowfall_beacon() {
        let mut s = AlteracSupplies {
            commander: 29,
            ..Default::default()
        };
        assert_eq!(cue(13181, 84), None);
        assert_eq!(cue(13181, 97), Some(Cue::Questgiver));
        assert_eq!(wing(13181, &s), None);
        s.commander += 1;
        assert_eq!(wing(13181, &s), Some((8671, 10346)));
    }

    #[test]
    fn thurloga_mounts_the_shamans_then_dismounts_before_invocation() {
        let mut count = 194;
        assert!(!donate(&mut count, 5));
        assert!(donate(&mut count, 1));
        assert_eq!(count, 0);
        assert_eq!(cue(13236, 6), Some(Cue::Mount(12242, 1166)));
        assert_eq!(cue(13236, 42), Some(Cue::Mount(0, 0)));
        assert_eq!(cue(13236, 43), Some(Cue::Invoke));
    }

    #[test]
    fn lokholar_claims_the_base_before_stopping_and_swells_only_on_player_kills() {
        assert_eq!(cue(13256, 30), Some(Cue::ClaimBase));
        assert_eq!(cue(13256, 31), Some(Cue::Stop));
        assert!(swell(13256, true));
        assert!(!swell(13256, false));
        assert!(!swell(13419, true));
    }

    #[test]
    fn frostwolf_shaman_restores_mount_and_channel_only_once() {
        let mut row = AlteracTroops {
            entry: 13284,
            mount: 1166,
            ..Default::default()
        };
        row.engage(100, true);
        assert_eq!(row.restore(), Some((1166, true)));
        assert_eq!(row.restore(), None);
        row.mount = 0;
        row.engage(200, false);
        assert_eq!(row.restore(), Some((0, false)));
    }

    #[test]
    fn ivus_speaks_past_the_field_and_stops_at_the_base() {
        assert_eq!(cue(13419, 1), Some(Cue::Speak(8737)));
        assert_eq!(cue(13419, 20), None);
        assert_eq!(cue(13419, 21), Some(Cue::Stop));
    }

    #[test]
    fn beacon_riders_fly_without_a_base_or_bombing_search_radius() {
        let mut unit = WorldEntity::blank(1, 30, 1, [0.; 4]);
        for entry in [13161, 13178] {
            unit.entry = entry;
            assert!(rider(&unit));
            assert_eq!(air_home(entry), None);
            assert_eq!(sight(entry), None);
        }
        unit.map_id = 0;
        assert!(!rider(&unit));
    }

    #[test]
    fn guse_and_horde_war_riders_patrol_the_northern_base() {
        for entry in 14943..=14945 {
            assert_eq!(air_home(entry), Some((618.4, -87.97, 85.77)));
            assert_eq!(sight(entry), Some(50.));
        }
        assert_eq!(air_home(13178), None);
    }

    #[test]
    fn slidore_and_alliance_gryphons_patrol_the_southern_base() {
        for entry in 14946..=14948 {
            assert_eq!(air_home(entry), Some((-1311.53, -355.28, 130.93)));
            assert_eq!(sight(entry), Some(50.));
        }
        assert_eq!(air_home(13161), None);
    }

    #[test]
    fn mine_specialists_prioritize_weaponless_forms_then_pets_inside_35() {
        for entry in [13356, 13357, 13597, 13598] {
            assert!(specialist(entry));
        }
        let mut row = AlteracTroops::default();
        row.engage(200, false);
        assert_eq!((row.bomb_ms, row.flash_ms, row.mine_ms), (2900, 5200, 9200));
        for form in [1, 3, 4, 5, 8] {
            assert_eq!(flash_target(form, 34.99, Some(1.)), Some(false));
            assert_eq!(flash_target(form, 35., Some(1.)), Some(true));
        }
        assert_eq!(flash_target(0, 1., Some(35.)), None);
        assert_eq!(flash_target(0, 1., Some(34.)), Some(true));
    }

    #[test]
    fn guards_always_upgrade_from_the_original_mine_template() {
        for (i, entry) in [13089, 13097, 13099, 13081, 13096, 13087, 13080, 13098]
            .into_iter()
            .enumerate()
        {
            assert_eq!(mine_guard(entry, 0), Some(entry));
            for level in 1..=3 {
                assert_eq!(
                    mine_guard(entry, level),
                    Some(13533 + 3 * i as u32 + u32::from(level))
                );
            }
        }
    }

    #[test]
    fn assault_troops_use_their_own_sides_purchased_armor() {
        assert_eq!(assault_troop([0, 3], false), 13524);
        assert_eq!(assault_troop([0, 3], true), 13531);
        assert_eq!(assault_troop([2, 1], false), 13526);
        assert_eq!(assault_troop([2, 1], true), 13529);
    }

    #[test]
    fn grove_druid_forgets_a_previous_invocation_on_the_next_pull() {
        let mut row = AlteracTroops {
            entry: 13443,
            ..Default::default()
        };
        row.engage(0, true);
        assert_eq!(row.restore(), Some((0, true)));
        row.engage(1000, false);
        assert_eq!(row.restore(), Some((0, false)));
    }

    #[test]
    fn teravaine_and_garrick_hold_different_final_positions() {
        assert_eq!(cue(13446, 48), Some(Cue::Home));
        assert_eq!(cue(13449, 48), None);
        assert_eq!(cue(13449, 53), Some(Cue::Home));
        assert_eq!(cue(13446, 53), None);
    }

    #[test]
    fn bowmen_require_sight_strictly_inside_eighty_yards() {
        for entry in 13516..=13523 {
            assert_eq!(sight(entry), Some(80.));
        }
        assert!(visible(79.99, true));
        assert!(!visible(80., true));
        assert!(!visible(12., false));
        let mut row = AlteracTroops::default();
        row.engage(500, false);
        assert_eq!(row.shoot_ms, 600);
    }

    #[test]
    fn cavalry_resumes_the_commanders_route_after_evading() {
        let leader = AlteracTroops {
            next_point: 37,
            ..Default::default()
        };
        let mut row = AlteracTroops {
            next_point: STOP,
            mount: 2786,
            ..Default::default()
        };
        row.engage(50, false);
        row.take_over(&leader, 100);
        assert!(row.fighting);
        assert_eq!(row.restore(), Some((2786, false)));
        assert_eq!((row.next_point, row.depart_ms), (37, 100));
        assert_eq!(row.disappear_ms, 600100);
    }

    #[test]
    fn cavalry_keeps_the_first_dead_commander_deadline_after_corpse_decay() {
        assert_eq!(commander(13440), Some(13441));
        assert_eq!(commander(13576), Some(13577));
        assert_eq!(commander(13524), None);
        assert_eq!(cavalry_deadline(0, 100, || false), 0);
        let deadline = cavalry_deadline(0, 200, || true);
        assert_eq!(deadline, 600200);
        assert_eq!(cavalry_deadline(deadline, 300, || panic!()), deadline);
    }

    #[test]
    fn korrak_only_waits_two_hours_on_the_first_life() {
        assert_eq!(korrak_delay(1), 7200 * 1_000_000);
        assert_eq!(korrak_delay(2), 0);
        assert_eq!(korrak_delay(3), 0);
    }
}
