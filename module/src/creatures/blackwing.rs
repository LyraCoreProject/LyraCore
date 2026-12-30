//! vmangos d9173eca instance_blackwing_lair.cpp, boss_broodlord_lashlayer.cpp
//! and boss_razorgore.cpp. Mage spells, home despawn and Warlock guardians
//! remain owned by the imported EventAI and Spell List.
use super::{
    cycle,
    eventai::{
        self,
        mobility::{game_creature_ai_summon_origin, place_object_summon, SummonDespawn},
    },
    leg, rest,
    tick::CreaturePathPoint,
    SummonLocation, TickScope,
};
use crate::{
    combat, game_gameobject, game_melee_attack, game_world_entity, spell, threat, time, world,
    WorldEntity,
};
use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

pub(crate) mod victor;
pub(super) use victor::game_blackwing_victor;

const MAP: u32 = 469;
const TECH: u32 = 13996;
const SPAWNING: u32 = 2;
const IMMUNE_TO_NPC: u32 = 0x200;
const LOCKED: u32 =
    SPAWNING | IMMUNE_TO_NPC | lyracore_shared::constants::unit_flags::NOT_SELECTABLE;
const BOMB: u32 = 22334;
const POISON: u32 = 22335;

#[table(accessor = game_blackwing_technician, name = "volatile_game_blackwing_technician",
    index(accessor = by_instance, btree(columns = [instance_id])),
    index(accessor = by_due, btree(columns = [due_ms])))]
pub struct Technician {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub vael: bool,
    pub due_ms: u64,
    pub emote_ms: u64,
    pub poison_ms: u64,
    pub sync_ms: u64,
}
crate::outside_table_catalog!(game_blackwing_technician);

#[derive(SpacetimeType)]
pub struct SharedThreat {
    pub guid: u64,
    pub amount: i64,
}

#[table(accessor = game_blackwing_pack, name = "volatile_game_blackwing_pack")]
pub struct Pack {
    #[primary_key]
    pub instance_id: u64,
    pub members: Vec<u64>,
    pub sources: Vec<SharedThreat>,
    pub buffered: u32,
    pub fled: bool,
}
crate::outside_table_catalog!(game_blackwing_pack);

impl Pack {
    fn victim(&self) -> Option<u64> {
        // The helper uses <= while iterating a map ordered by GUID.
        self.sources
            .iter()
            .max_by_key(|s| (s.amount, s.guid))
            .map(|s| s.guid)
    }

    fn leave(&mut self, guid: u64) {
        self.members.retain(|&id| id != guid);
        if self.members.is_empty() {
            self.sources.clear();
        }
    }

    fn credit(&mut self, guid: u64, amount: i64) {
        if let Some(source) = self.sources.iter_mut().find(|s| s.guid == guid) {
            source.amount = source.amount.saturating_add(amount);
        } else {
            self.sources.push(SharedThreat { guid, amount });
        }
    }

    fn collect(&mut self, ctx: &ReducerContext, guid: u64, joining: bool) {
        for (source, amount) in threat::ranked(ctx, guid) {
            if joining && lyracore_shared::guid::high(source) == 0 {
                continue;
            }
            self.credit(source, amount);
            clear_threat(ctx, guid, source);
        }
    }

    // RecalculateThreat buffers exactly N further calls, even if membership changes.
    fn refresh(&mut self) -> bool {
        if self.buffered != 0 {
            self.buffered -= 1;
            return false;
        }
        self.buffered = self.members.len() as u32;
        true
    }
}

fn clear_threat(ctx: &ReducerContext, creature_guid: u64, source_guid: u64) {
    threat::scale_selected_threat(
        ctx,
        threat::ScaleSelectedThreat {
            creature_guid,
            source_guid,
            percent: -100,
        },
    );
}

fn flags(ctx: &ReducerContext, guid: u64, mask: u32, add: bool) {
    use eventai::RelayFlagOperation::{Add, Remove};
    if let Err(error) =
        super::presentation::apply_relay_unit_flags(ctx, guid, mask, if add { Add } else { Remove })
    {
        spacetimedb::log::warn!("Blackwing flags: {error}");
    }
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_blackwing_technician();
    if let Some(row) = rows.creature_guid().find(guid) {
        rows.creature_guid().delete(guid);
        if row.sync_ms != 0 {
            let packs = ctx.db.game_blackwing_pack();
            if let Some(mut pack) = packs.instance_id().find(row.instance_id) {
                pack.leave(guid);
                packs.instance_id().update(pack);
            }
        }
    }
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_blackwing_pack().instance_id().delete(instance);
    ctx.db
        .game_blackwing_technician()
        .by_instance()
        .delete(instance);
    victor::clear(ctx, instance);
    stop_waves(ctx, instance);
}

/// Returns true when the Vael introduction has already removed this spawn.
pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return false;
    }
    if unit.entry == 12435 && !unit.in_combat() {
        super::ruins::chase(ctx, unit.guid, true);
        prepare_orb(ctx, unit);
    }
    if unit.entry != TECH {
        victor::reset(ctx, unit);
        return false;
    }
    let rows = ctx.db.game_blackwing_technician();
    let vael = rows
        .creature_guid()
        .find(unit.guid)
        .map_or_else(|| world::position(ctx, unit).z < 420.0, |row| row.vael);
    forget(ctx, unit.guid);
    let packs = ctx.db.game_blackwing_pack();
    let pack = packs
        .instance_id()
        .find(unit.instance_id)
        .unwrap_or_else(|| {
            packs.insert(Pack {
                instance_id: unit.instance_id,
                members: vec![],
                sources: vec![],
                buffered: 0,
                fled: false,
            })
        });
    if vael && pack.fled {
        let _ = eventai::mobility::force_despawn(ctx, unit.guid, 0);
        return true;
    }
    if vael && crate::instance::blackwing_lair::data(ctx, unit.instance_id, 0) != Some(3) {
        flags(ctx, unit.guid, SPAWNING, true);
    }
    let emote_ms = if vael {
        u64::MAX
    } else {
        time::now_ms(ctx)
            + if ctx.random::<u32>().is_multiple_of(2) {
                1000
            } else {
                3000
            }
    };
    rows.insert(Technician {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        vael,
        due_ms: emote_ms,
        emote_ms,
        poison_ms: 0,
        sync_ms: 0,
    });
    false
}

pub(crate) fn ignores_sight(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if unit.entry == ORB_TRIGGER && unit.map_id == MAP {
        return true;
    }
    unit.map_id == MAP
        && unit.entry == TECH
        && ctx
            .db
            .game_blackwing_technician()
            .creature_guid()
            .find(unit.guid)
            .is_some_and(|r| r.vael)
}

pub(crate) fn release(ctx: &ReducerContext, instance: u64) {
    for row in ctx
        .db
        .game_blackwing_technician()
        .by_instance()
        .filter(instance)
        .filter(|r| r.vael)
    {
        flags(ctx, row.creature_guid, SPAWNING, false);
    }
}

pub(crate) fn enter_vael_room(ctx: &ReducerContext, player: &WorldEntity) {
    if player.map_id != MAP
        || player.instance_id == 0
        || crate::auth::is_game_master(ctx, player.guid)
    {
        return;
    }
    crate::encounter::conditions::vael_room(ctx, player.instance_id);
    let packs = ctx.db.game_blackwing_pack();
    let Some(mut pack) = packs
        .instance_id()
        .find(player.instance_id)
        .filter(|p| !p.fled)
    else {
        return;
    };
    pack.fled = true;
    packs.instance_id().update(pack);
    let rows = ctx.db.game_blackwing_technician();
    for mut row in rows
        .by_instance()
        .filter(player.instance_id)
        .filter(|r| r.vael)
    {
        let movement = leg::ScriptedMove {
            to: (-7608.0, -888.0, 432.0),
            run: true,
            travel_ms: 0,
            pathfinding: true,
            inform_point: None,
        };
        if movement.start(ctx, row.creature_guid).is_ok() {
            row.due_ms = time::now_ms(ctx);
            rows.creature_guid().update(row);
        }
    }
}

fn lashlayer_guard(entry: u32) -> bool {
    matches!(entry, 12459 | TECH | 12457 | 12461)
}

pub(crate) fn combat_changed(ctx: &ReducerContext, unit: &WorldEntity, engaged: bool) {
    if unit.map_id != MAP || unit.instance_id == 0 {
        return;
    }
    match unit.entry {
        12017 => {
            for guard in ctx
                .db
                .game_world_entity()
                .by_cell()
                .filter((MAP, unit.instance_id))
                .filter(|u| {
                    lashlayer_guard(u.entry) && world::distance_sq(ctx, unit, u) <= 300.0 * 300.0
                })
            {
                flags(ctx, guard.guid, LOCKED, engaged);
            }
        }
        TECH if engaged => {
            let rows = ctx.db.game_blackwing_technician();
            let Some(mut row) = rows
                .creature_guid()
                .find(unit.guid)
                .filter(|r| r.sync_ms == 0)
            else {
                return;
            };
            let packs = ctx.db.game_blackwing_pack();
            let Some(mut pack) = packs.instance_id().find(unit.instance_id) else {
                return;
            };
            pack.members.push(unit.guid);
            pack.collect(ctx, unit.guid, true);
            packs.instance_id().update(pack);
            let now = time::now_ms(ctx);
            row.sync_ms = now + 5000;
            row.poison_ms = now + 2000;
            row.due_ms = now;
            rows.creature_guid().update(row);
        }
        _ => {}
    }
}

pub(crate) fn died(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id != MAP || unit.instance_id == 0 {
        return;
    }
    victor::died(ctx, unit);
    if unit.is_player() {
        let packs = ctx.db.game_blackwing_pack();
        if let Some(mut pack) = packs.instance_id().find(unit.instance_id) {
            pack.sources.retain(|s| s.guid != unit.guid);
            packs.instance_id().update(pack);
        }
    } else if unit.entry == TECH {
        forget(ctx, unit.guid);
    } else if unit.entry == 12017 {
        combat_changed(ctx, unit, false);
    }
}

pub(crate) fn shared_victim(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
    if unit.map_id != MAP || unit.entry != TECH {
        return None;
    }
    let pack = ctx
        .db
        .game_blackwing_pack()
        .instance_id()
        .find(unit.instance_id)?;
    if !pack.members.contains(&unit.guid) {
        return None;
    }
    pack.victim().filter(|&guid| {
        ctx.db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|v| !v.dead && v.map_id == MAP && v.instance_id == unit.instance_id)
    })
}

fn bomb(guid: u64, level: u8, at: (f32, f32, f32)) -> spell::CastRequest {
    spell::CastRequest {
        dest: Some(at),
        ..spell::CastRequest::new(guid, BOMB, level, 0)
    }
}

impl Technician {
    fn fight(&mut self, ctx: &ReducerContext, unit: &WorldEntity, now: u64) {
        let packs = ctx.db.game_blackwing_pack();
        let Some(mut pack) = packs.instance_id().find(self.instance_id) else {
            return;
        };
        let shared = if now >= self.sync_ms {
            if pack.refresh() {
                for guid in pack.members.clone() {
                    pack.collect(ctx, guid, false);
                }
            }
            self.sync_ms = now + 2500;
            let victim = pack.victim();
            packs.instance_id().update(pack);
            victim
        } else {
            pack.victim()
        };
        let current = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(unit.guid)
            .map(|r| r.target_guid);
        let living_target = |id| {
            ctx.db
                .game_world_entity()
                .guid()
                .find(id)
                .filter(|v| !v.dead && v.map_id == MAP && v.instance_id == self.instance_id)
        };
        let Some(victim) = shared
            .and_then(living_target)
            .or_else(|| current.and_then(living_target))
        else {
            if !combat::is_engaged(ctx, unit.guid) {
                reset(ctx, unit);
            }
            return;
        };
        if current != Some(victim.guid) {
            cycle::direct_attack(ctx, unit.guid, victim.guid);
        }
        if spell::is_non_melee_spell_casting(ctx, unit.guid) {
            return;
        }
        let eye = world::position(ctx, unit);
        let at = world::position(ctx, &victim);
        let point = (at.x, at.y, at.z);
        if !crate::nav::has_los(ctx, MAP, self.instance_id, (eye.x, eye.y, eye.z), point) {
            return;
        }
        let level = unit.level as u8;
        let living = spell::CreatureSpellCasterAdmission::Living;
        self.throw(
            now,
            || ctx.random(),
            |id| {
                let request = if id == POISON {
                    spell::CastRequest::new(unit.guid, POISON, level, victim.guid)
                } else {
                    bomb(unit.guid, level, point)
                };
                spell::begin_cast(ctx, &request, living).is_ok()
            },
        );
    }

    fn throw(&mut self, now: u64, roll: impl FnOnce() -> u64, mut cast: impl FnMut(u32) -> bool) {
        if now >= self.poison_ms && cast(POISON) {
            self.poison_ms = now + 3500 + roll() % 2501;
        } else {
            cast(BOMB);
        }
    }
}

const MAGE: u32 = 12420;
const LEGIONNAIRE: u32 = 12416;
const DRAGONSPAWN: u32 = 12422;
type Point = (f32, f32, f32);
#[allow(clippy::excessive_precision)]
const GATES: [[Point; 2]; 4] = [
    [
        (-7530.4072, -1062.4177, 407.2),
        (-7547.8886, -1041.3544, 407.206),
    ],
    [
        (-7659.7128, -1043.3569, 407.2),
        (-7643.7973, -1065.2515, 407.207),
    ],
    [
        (-7607.4643, -1116.4702, 407.2),
        (-7623.4433, -1094.6033, 407.206),
    ],
    [
        (-7584.3247, -990.5787, 407.2),
        (-7567.9516, -1012.5256, 407.206),
    ],
];

#[table(
    accessor = game_blackwing_wave,
    name = "volatile_game_blackwing_wave",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct Wave {
    #[primary_key]
    pub instance_id: u64,
    pub boss: u64,
    pub due_ms: u64,
    pub next_wave: u64,
    pub controller: u64,
}
crate::outside_table_catalog!(game_blackwing_wave);

const ORB_TRIGGER: u32 = 14453;

fn trigger(ctx: &ReducerContext, instance: u64) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(ORB_TRIGGER)
        .find(|u| u.map_id == MAP && u.instance_id == instance && !u.dead)
}

fn orb_locked(ctx: &ReducerContext, object: &crate::GameObject, locked: bool) {
    use crate::{game_gameobject_template, gameobject::script};
    if let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(object.template_entry)
    {
        let flags = script::flags(ctx, object.guid, template.flags);
        let next = if locked { flags | 0x10 } else { flags & !0x10 };
        if next != flags {
            script::set_flags(ctx, object, next);
        }
    }
}

// SituationInitiale summons the invisible channeler. The orb can load after
// Razorgore, so retry on the first pull when the spawn hook found no object.
pub(crate) fn prepare_orb(ctx: &ReducerContext, boss: &WorldEntity) {
    let Some(object) = orb(ctx, boss.instance_id).filter(|o| !o.despawned) else {
        return;
    };
    orb_locked(ctx, &object, false);
    if trigger(ctx, boss.instance_id).is_some() {
        return;
    }
    let location = SummonLocation {
        x: object.x,
        y: object.y,
        z: object.z,
        orientation: object.orientation,
        lifetime_ms: 0,
        despawn: SummonDespawn::Manual,
    };
    match super::place_temporary_summon(ctx, boss, ORB_TRIGGER, location) {
        Ok(guid) => {
            if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) {
                unit.display_id = 11686;
                unit.unit_flags |= lyracore_shared::constants::unit_flags::NOT_SELECTABLE;
                unit.update(ctx);
                super::ruins::chase(ctx, guid, false);
                eventai::mobility::set_auto_attack(ctx, guid, false);
                crate::native::aura::channel_values(ctx, guid, Some(boss.guid), 23014);
            }
        }
        Err(error) => spacetimedb::log::warn!("Orb of Domination: {error}"),
    }
}

pub(crate) fn start_waves(ctx: &ReducerContext, boss: &WorldEntity) {
    let rows = ctx.db.game_blackwing_wave();
    if rows.instance_id().find(boss.instance_id).is_some() {
        return;
    }
    let now = time::now_ms(ctx);
    rows.insert(Wave {
        instance_id: boss.instance_id,
        boss: boss.guid,
        due_ms: now,
        next_wave: now + 45000,
        controller: 0,
    });
    prepare_orb(ctx, boss);
    let channeler = trigger(ctx, boss.instance_id);
    if let Some(unit) = &channeler {
        eventai::start_zone_combat(ctx, unit.guid);
    }
    for guard in ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((MAP, boss.instance_id))
        .filter(|u| {
            matches!(u.entry, 12557 | 14456)
                && !u.dead
                && !u.in_combat()
                && world::distance_sq(ctx, channeler.as_ref().unwrap_or(boss), u) <= 150.0 * 150.0
        })
    {
        eventai::start_zone_combat(ctx, guard.guid);
        if guard.entry == 12557 {
            crate::native::aura::channel_values(ctx, guard.guid, None, 0);
        }
    }
}

pub(crate) fn stop_waves(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_blackwing_wave().instance_id().delete(instance);
    if let Some(unit) = trigger(ctx, instance) {
        crate::native::aura::channel_values(ctx, unit.guid, None, 0);
        super::despawn_creature_entity(ctx, unit.guid);
    }
}

fn orb(ctx: &ReducerContext, instance: u64) -> Option<crate::GameObject> {
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((177808u32, MAP, instance))
        .next()
}

fn troops(ctx: &ReducerContext, orb: &crate::GameObject, radius: f32) -> Vec<WorldEntity> {
    let instance = orb.instance_id;
    ctx.db
        .game_world_entity()
        .by_cell()
        .filter((MAP, instance))
        .filter(|u| {
            if !matches!(u.entry, MAGE | LEGIONNAIRE | DRAGONSPAWN) || u.dead {
                return false;
            }
            let at = world::position(ctx, u);
            (at.x - orb.x).hypot(at.y - orb.y).hypot(at.z - orb.z) <= radius
        })
        .collect()
}

pub(crate) fn retreat(ctx: &ReducerContext, instance: u64) {
    stop_waves(ctx, instance);
    let Some(orb) = orb(ctx, instance) else {
        return;
    };
    orb_locked(ctx, &orb, true);
    let origins = ctx.db.game_creature_ai_summon_origin();
    for mut add in troops(ctx, &orb, 250.0) {
        let guid = add.guid;
        if let Some(mut origin) = origins.creature_guid().find(guid) {
            origin.home = Some(CreaturePathPoint {
                x: -7555.55,
                y: -1025.16,
                z: 408.4914,
            });
            origins.creature_guid().update(origin);
        }
        add.unit_flags |= SPAWNING | IMMUNE_TO_NPC | 0x20000 | 0x2000;
        crate::encounter::dungeons::dialogue::say_to(ctx, add.update(ctx), 9592, guid);
        combat::swing::evade_one(ctx, guid);
    }
}

// trigger_orb_of_commandAI::PhaseSwitch runs after the egg has stripped possession.
pub(crate) fn restore_razorgore(ctx: &ReducerContext, wave: &Wave) {
    let units = ctx.db.game_world_entity();
    if units.guid().find(wave.boss).is_none_or(|u| {
        u.dead || u.entry != 12435 || u.instance_id != wave.instance_id || u.map_id != MAP
    }) {
        return;
    }
    super::ruins::chase(ctx, wave.boss, true);
    let (reset, target) = wave.phase_threat(units.guid().find(wave.controller));
    threat::scale_all_threat(ctx, reset);
    if let Some((guid, amount)) = target {
        cycle::direct_attack(ctx, wave.boss, guid);
        threat::credit_threat(ctx, wave.boss, guid, amount);
    }
    eventai::start_zone_combat(ctx, wave.boss);
}

impl Wave {
    fn phase_threat(
        &self,
        controller: Option<WorldEntity>,
    ) -> (threat::ScaleAllThreat, Option<(u64, i64)>) {
        let reset = threat::ScaleAllThreat {
            creature_guid: self.boss,
            percent: -100,
        };
        let target = controller
            .filter(|u| {
                self.controller != 0
                    && u.guid == self.controller
                    && u.map_id == MAP
                    && u.instance_id == self.instance_id
            })
            .map(|u| (u.guid, 1_000_000));
        (reset, target)
    }
}

fn gate_entry(count: usize, roll: u32) -> u32 {
    // PopAdd puts all three entries in lDrake and leaves lOrc empty.
    [LEGIONNAIRE, MAGE, DRAGONSPAWN][(roll % if count >= 12 { 2 } else { 3 }) as usize]
}

impl Wave {
    fn spawn(&self, ctx: &ReducerContext) {
        let channeler = trigger(ctx, self.instance_id);
        let Some(orb) = orb(ctx, self.instance_id) else {
            return;
        };
        let mut count = troops(ctx, &orb, 250.0).len();
        for gate in GATES {
            let entry = gate_entry(count, ctx.random());
            let points = if entry != DRAGONSPAWN && ctx.random::<u32>().is_multiple_of(2) {
                &gate[..]
            } else {
                let index = ctx.random::<u32>() as usize % 2;
                &gate[index..=index]
            };
            for &(x, y, z) in points {
                let location = SummonLocation {
                    x,
                    y,
                    z,
                    orientation: 0.0,
                    lifetime_ms: 0,
                    despawn: SummonDespawn::AtDeath,
                };
                let summon = match &channeler {
                    Some(unit) => super::place_temporary_summon(ctx, unit, entry, location),
                    None => place_object_summon(ctx, &orb, entry, location),
                };
                match summon {
                    Ok(guid) => {
                        count += 1;
                        eventai::start_zone_combat(ctx, guid);
                        cycle::direct_attack(ctx, guid, self.boss);
                        threat::add_threat(ctx, guid, self.boss, 10);
                    }
                    Err(error) => {
                        spacetimedb::log::warn!("Blackwing reinforcement {entry}: {error}")
                    }
                }
            }
        }
    }

    fn control(&mut self, ctx: &ReducerContext, mut boss: WorldEntity) {
        let controller = spell::charm::held(ctx, self.boss)
            .filter(|c| c.spell_id == 19832)
            .map_or(0, |c| c.charmer_guid);
        if controller == 0 && self.controller == 0 {
            return;
        }
        let entering = controller != 0 && controller != self.controller;
        if entering {
            super::ruins::chase(ctx, self.boss, false);
            leg::stop(ctx, &mut boss);
        }
        if possession_health(&mut boss, controller != 0) || entering {
            boss.update(ctx);
        }
        let nearby = orb(ctx, self.instance_id)
            .map(|orb| troops(ctx, &orb, 150.0))
            .unwrap_or_default();
        for add in nearby {
            if controller == 0 {
                clear_threat(ctx, add.guid, self.boss);
            } else {
                let amount = threat::threat_of(ctx, add.guid, self.boss);
                if amount > 0 {
                    clear_threat(ctx, add.guid, controller);
                    threat::add_threat(ctx, add.guid, controller, amount);
                }
            }
        }
        if controller == 0 {
            if let Some(unit) = trigger(ctx, self.instance_id) {
                crate::native::aura::channel_values(ctx, unit.guid, None, 0);
            }
            restore_razorgore(ctx, self);
        }
        self.controller = controller;
    }
}

fn possession_health(boss: &mut WorldEntity, held: bool) -> bool {
    let max = if held {
        225_000
    } else {
        crate::instance::blackwing_lair::MAX_HEALTH_DURING_POSSESSION
    };
    if boss.max_health == max {
        return false;
    }
    boss.max_health = max;
    boss.health = boss.health.min(max);
    true
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    victor::update(ctx, scope, now);
    let waves = ctx.db.game_blackwing_wave();
    let units = ctx.db.game_world_entity();
    for mut wave in waves
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.boss, r.instance_id))
        .collect::<Vec<_>>()
    {
        let Some(boss) = units
            .guid()
            .find(wave.boss)
            .filter(|u| !u.dead && u.instance_id == wave.instance_id && u.entry == 12435)
        else {
            stop_waves(ctx, wave.instance_id);
            continue;
        };
        // Character death removes its charm before the next encounter tick.
        if wave.controller != 0
            && units.guid().find(wave.controller).is_some_and(|u| u.dead)
            && threat::threat_list_len(ctx, wave.boss) == 0
        {
            combat::swing::evade_one(ctx, wave.boss);
            continue;
        }
        wave.control(ctx, boss);
        let spawn = now > wave.next_wave;
        if spawn {
            wave.next_wave = now + 15000;
        }
        wave.due_ms = now + 1;
        let wave = waves.instance_id().update(wave);
        if spawn {
            wave.spawn(ctx);
        }
    }
    let rows = ctx.db.game_blackwing_technician();
    for mut row in rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect::<Vec<_>>()
    {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| !u.dead && u.instance_id == row.instance_id && u.entry == TECH)
        else {
            forget(ctx, guid);
            continue;
        };
        if row.vael && world::position(ctx, &unit).z >= 430.0 {
            let _ = eventai::mobility::force_despawn(ctx, guid, 0);
            continue;
        }
        if row.sync_ms != 0 {
            row.fight(ctx, &unit, now);
        }
        if now >= row.emote_ms {
            row.emote_ms = u64::MAX;
            if let Some(current) = units.guid().find(guid) {
                let _ = rest::play_emote(ctx, current, 133, 0);
            }
        }
        row.due_ms = if row.sync_ms != 0 || row.vael {
            now + 1
        } else {
            row.emote_ms
        };
        if rows
            .creature_guid()
            .find(guid)
            .is_some_and(|current| current.due_ms <= now)
        {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn possession_caps_health_and_release_does_not_heal() {
        let mut boss = WorldEntity::blank(12, MAP, 7, [0.0; 4]);
        boss.max_health = 450_000;
        boss.health = 310_000;
        assert!(possession_health(&mut boss, true));
        assert_eq!((boss.max_health, boss.health), (225_000, 225_000));
        boss.health = 100_000;
        assert!(!possession_health(&mut boss, true));
        assert!(possession_health(&mut boss, false));
        assert_eq!((boss.max_health, boss.health), (450_000, 100_000));
    }

    #[test]
    fn final_egg_resets_threat_even_when_the_controller_has_left() {
        let wave = Wave {
            instance_id: 7,
            boss: 12,
            controller: 45,
            due_ms: 0,
            next_wave: 0,
        };
        for controller in [None, Some(WorldEntity::blank(45, MAP, 8, [0.0; 4]))] {
            let (reset, target) = wave.phase_threat(controller);
            assert_eq!(
                (reset.creature_guid, reset.percent, target),
                (12, -100, None)
            );
        }
        let (reset, target) = wave.phase_threat(Some(WorldEntity::blank(45, MAP, 7, [0.0; 4])));
        assert_eq!(
            (reset.creature_guid, reset.percent, target),
            (12, -100, Some((45, 1_000_000)))
        );
    }

    #[test]
    fn lashlayer_locks_warlocks_and_the_three_neighboring_guard_types() {
        for entry in [12459, 13996, 12457, 12461] {
            assert!(lashlayer_guard(entry));
        }
        assert!(!lashlayer_guard(12460));
        assert!(!lashlayer_guard(12420));
        assert_eq!(LOCKED, 0x0200_0202);
    }

    #[test]
    fn threat_is_cumulative_and_survives_until_the_last_member_leaves() {
        let mut pack = Pack {
            instance_id: 7,
            members: vec![1, 2],
            sources: vec![],
            buffered: 0,
            fled: false,
        };
        pack.credit(20, 4);
        pack.credit(10, 4);
        assert_eq!(pack.victim(), Some(20));
        pack.credit(10, 1);
        pack.leave(2);
        assert_eq!(pack.victim(), Some(10));
        pack.leave(1);
        assert_eq!(pack.victim(), None);
    }

    #[test]
    fn helper_skips_one_call_per_member_after_each_collection() {
        let mut pack = Pack {
            instance_id: 7,
            members: vec![1, 2],
            sources: vec![],
            buffered: 0,
            fled: false,
        };
        assert!(pack.refresh());
        assert!(!pack.refresh());
        assert!(!pack.refresh());
        assert!(pack.refresh());
    }

    #[test]
    fn refused_poison_falls_back_to_bomb_and_retries_on_the_next_update() {
        let mut row = Technician {
            creature_guid: 1,
            instance_id: 2,
            vael: false,
            due_ms: 0,
            emote_ms: 1000,
            poison_ms: 2000,
            sync_ms: 5000,
        };
        let mut attempts = vec![];
        row.throw(
            1999,
            || unreachable!(),
            |id| {
                attempts.push(id);
                true
            },
        );
        row.throw(
            2000,
            || unreachable!(),
            |id| {
                attempts.push(id);
                false
            },
        );
        row.throw(
            2001,
            || 2500,
            |id| {
                attempts.push(id);
                true
            },
        );
        assert_eq!(attempts, [22334, 22335, 22334, 22335]);
        assert_eq!(row.poison_ms, 8001);
        row.throw(8001, || 0, |_| true);
        assert_eq!(row.poison_ms, 11501);
    }

    #[test]
    fn bombs_snapshot_the_ground_instead_of_following_a_unit() {
        let cast = bomb(1, 60, (13.0, 24.0, 35.0));
        assert_eq!(
            (cast.spell_id, cast.target_guid, cast.dest),
            (22334, 0, Some((13.0, 24.0, 35.0)))
        );
    }

    #[test]
    fn twelve_troops_exclude_dragons_but_never_stop_orc_waves() {
        assert_eq!(
            (0..3).map(|r| gate_entry(11, r)).collect::<Vec<_>>(),
            [12416, 12420, 12422]
        );
        for count in [12, 40, 41] {
            assert_eq!(
                (0..4).map(|r| gate_entry(count, r)).collect::<Vec<_>>(),
                [12416, 12420, 12416, 12420]
            );
        }
    }
}
