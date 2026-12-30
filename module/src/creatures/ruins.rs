//! Ahn'Qiraj callbacks, vmangos d9173eca, boss_{buru,ayamiss,kurinnaxx,bug_trio}.cpp.
use super::{
    ahnqiraj::cast,
    eventai::{self, mobility::SummonDespawn, MovementOperation, MovementSwitch},
    leg, place_temporary_summon, SummonLocation, TickScope,
};
use crate::{
    combat, game_gameobject, game_melee_attack, game_threat, game_world_entity,
    spell::{
        self,
        CreatureSpellStartMode::{Direct, Triggered},
    },
    threat, time, world, WorldEntity,
};
use spacetimedb::{log, table, ReducerContext, Table};

const MAP: u32 = 509;
const EGG: u32 = 15514;
const BURU: u32 = 15370;
const AYAMISS: u32 = 15369;
const LARVA: u32 = 15555;
const KURINNAXX: u32 = 15348;

const TEMPLE: u32 = 531;
const TRIO: [u32; 3] = [15511, 15543, 15544];

fn trio(unit: &WorldEntity) -> bool {
    unit.map_id == TEMPLE && unit.instance_id != 0 && TRIO.contains(&unit.entry)
}

fn leaves_room(x: f32, y: f32) -> bool {
    y < 2060.0 && x > -8600.0
}

// boss_bug_trioAI::LeashEncounter explicitly resets all three bosses, even decayed corpses.
fn check_room(ctx: &ReducerContext, unit: &WorldEntity) {
    forget(ctx, unit.guid);
    if !combat::is_engaged(ctx, unit.guid) {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let fighting = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(unit.guid)
        .and_then(|attack| entities.guid().find(attack.target_guid))
        .is_some_and(|target| {
            !target.dead && target.map_id == TEMPLE && target.instance_id == unit.instance_id
        });
    let at = world::position(ctx, unit);
    if !fighting || !leaves_room(at.x, at.y) {
        arm(ctx, unit, 2501);
        return;
    }
    use crate::game_creature_spawn;
    let spawns: Vec<_> = ctx
        .db
        .game_creature_spawn()
        .by_instance()
        .filter(unit.instance_id)
        .filter(|spawn| spawn.map_id == TEMPLE && TRIO.contains(&spawn.entry))
        .collect();
    for entry in TRIO {
        let Some(spawn) = spawns.iter().find(|spawn| spawn.entry == entry) else {
            continue;
        };
        forget(ctx, spawn.guid);
        if entities
            .guid()
            .find(spawn.guid)
            .is_some_and(|boss| !boss.dead)
        {
            eventai::edges::script_evade(ctx, spawn.guid, false);
        } else if let Err(error) =
            eventai::mobility::respawn(ctx, TEMPLE, unit.instance_id, spawn.guid, false)
        {
            log::warn!("Bug Trio respawn: {error}");
        }
    }
}
const RAJAXX: u32 = 15341;

fn wave(entry: u32) -> bool {
    matches!(entry, 15344 | 15385..=15392)
}

fn actor(ctx: &ReducerContext, instance: u64, entry: u32) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .find(|u| in_ruins(u) && u.instance_id == instance)
}

// The instance has one reset timer shared by all seven waves. Any new pull
// cancels it, even when the member that evaded has already gone home.
pub(crate) fn cancel_wave_reset(ctx: &ReducerContext, instance: u64) {
    if let Some(boss) = actor(ctx, instance, RAJAXX) {
        forget(ctx, boss.guid);
    }
}

pub(super) fn wave_evade(ctx: &ReducerContext, unit: &WorldEntity) {
    if in_ruins(unit) && wave(unit.entry) {
        if let Some(boss) = actor(ctx, unit.instance_id, RAJAXX).filter(|u| !u.dead) {
            arm(ctx, &boss, 2001);
        }
    }
}

fn starts_squad(rajaxx: Option<u32>, andorov: Option<u32>) -> bool {
    matches!(rajaxx, Some(0..=2)) && matches!(andorov, Some(0 | 2))
}

fn wave_pull(ctx: &ReducerContext, instance: u64) {
    cancel_wave_reset(ctx, instance);
    let data = |field| crate::encounter::conditions::data(ctx, MAP, instance, field);
    if !starts_squad(data(2), data(1)) {
        return;
    }
    let Some(leader) = actor(ctx, instance, 15471) else {
        return;
    };
    if leader.dead {
        super::tick::respawn_corpse(ctx, leader.guid);
    }
    // ScriptsStart queues the command list. The instance also writes IN_PROGRESS
    // synchronously so a formation pull cannot queue the march more than once.
    eventai::start_script(
        ctx,
        lyracore_shared::eventai::ScriptTable::Generic,
        154710,
        leader.guid,
        leader.guid,
    );
    let begin =
        crate::encounter::script::InstanceWrite::Andorov(crate::encounter::EncounterSignal::Begin);
    if let Err(error) = begin.apply(ctx, MAP, instance, leader.guid) {
        log::warn!("Andorov wave pull: {error}");
    }
}

fn in_ruins(unit: &WorldEntity) -> bool {
    unit.map_id == MAP && unit.instance_id != 0
}

pub(crate) fn damage_taken(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != EGG || !in_ruins(unit) {
        return;
    }
    if let Some(boss) = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(BURU)
        .find(|b| b.map_id == MAP && b.instance_id == unit.instance_id && !b.dead)
    {
        if !combat::is_engaged(ctx, boss.guid) {
            eventai::start_zone_combat(ctx, boss.guid);
        }
    }
}

pub(super) fn hatchling((x, y, z): (f32, f32, f32)) -> SummonLocation {
    SummonLocation {
        x,
        y,
        z,
        orientation: 0.,
        lifetime_ms: 30000,
        despawn: SummonDespawn::TimedOutOfCombat,
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    crate::encounter::ruins::died(ctx, death);
    if matches!(
        death.entry,
        crate::encounter::ruins::NEEDLER | crate::encounter::ruins::WARRIOR
    ) && crate::instance::run_is_live(ctx, death.instance_id, MAP)
    {
        let _ = eventai::mobility::force_despawn(ctx, death.creature_guid, 3000);
    }
    if matches!(death.entry, RAJAXX | AYAMISS | LARVA | KURINNAXX) {
        forget(ctx, death.creature_guid);
        return;
    }
    if death.entry != EGG || !crate::instance::run_is_live(ctx, death.instance_id, MAP) {
        return;
    }
    let Some(egg) = ctx.db.game_world_entity().guid().find(death.creature_guid) else {
        return;
    };
    let at = world::position(ctx, &egg);
    cast(ctx, &egg, 19593, egg.guid, Direct);
    match place_temporary_summon(ctx, &egg, 15521, hatchling((at.x, at.y, at.z))) {
        Ok(guid) => eventai::start_zone_combat(ctx, guid),
        Err(err) => log::warn!("Buru egg {} could not summon hatchling: {err}", egg.guid),
    }
}

// Each actor has at most one pending callback. Larvae remember their first victim
// even if another player's Paralyze keeps the route active.
#[table(
    accessor = game_ruins_callback,
    name = "volatile_game_ruins_callback",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct RuinsCallback {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub waypoint: u8,
    pub victim: u64,
}
crate::outside_table_catalog!(game_ruins_callback);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_ruins_callback().creature_guid().delete(guid);
}

fn arm(ctx: &ReducerContext, unit: &WorldEntity, delay: u64) {
    forget(ctx, unit.guid);
    ctx.db.game_ruins_callback().insert(RuinsCallback {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        due_ms: time::now_ms(ctx) + delay,
        waypoint: 0,
        victim: 0,
    });
}

pub(super) fn chase(ctx: &ReducerContext, guid: u64, enabled: bool) {
    eventai::movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        MovementOperation::SetCombatMovement(MovementSwitch { enabled }),
    );
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if trio(unit) {
        forget(ctx, unit.guid);
        return;
    }
    if !in_ruins(unit) || unit.dead {
        return;
    }
    match unit.entry {
        LARVA => {
            chase(ctx, unit.guid, false);
            arm(ctx, unit, 2000);
        }
        AYAMISS => {
            forget(ctx, unit.guid);
            chase(ctx, unit.guid, false);
        }
        KURINNAXX => forget(ctx, unit.guid),
        _ => {}
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if trio(unit) {
        // The source tests timer < diff, so equality waits for the next tick.
        arm(ctx, unit, 2501);
        return;
    }
    if in_ruins(unit) && wave(unit.entry) {
        super::cycle::shield_member(ctx, unit);
        wave_pull(ctx, unit.instance_id);
    }
    if unit.entry == AYAMISS
        && in_ruins(unit)
        && eventai::movement::intent_of(ctx, unit)
            .is_none_or(|intent| !intent.combat_movement_enabled)
    {
        chase(ctx, unit.guid, false);
        arm(ctx, unit, 0);
    }
}

pub(super) fn cast_started(ctx: &ReducerContext, unit: &WorldEntity, spell: u32) {
    // The scripted effect already places 180647 at a random attacker's feet.
    if let Some(delay) = cleanup_delay(unit, spell) {
        arm(ctx, unit, delay);
    }
}

fn cleanup_delay(unit: &WorldEntity, spell: u32) -> Option<u64> {
    (unit.entry == KURINNAXX && spell == 26524 && in_ruins(unit)).then_some(5000)
}

fn clean_trap(ctx: &ReducerContext, boss: &WorldEntity) {
    let at = world::position(ctx, boss);
    let range = 100. + combat::reach::bounding_radius(ctx, boss) + 0.389;
    let nearest = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((180647u32, MAP, boss.instance_id))
        .filter(|go| !go.despawned)
        .filter_map(|go| {
            let distance = (go.x - at.x).hypot(go.y - at.y).hypot(go.z - at.z);
            (distance < range).then_some((distance, go))
        })
        .min_by(|(a, left), (b, right)| a.total_cmp(b).then_with(|| left.guid.cmp(&right.guid)));
    if let Some((_, trap)) = nearest {
        if let Err(err) = crate::gameobject::remove_from_script(ctx, &trap) {
            log::warn!("Kurinnaxx could not remove sand trap {}: {err}", trap.guid);
        }
    }
}

fn lands(health: u32, max: u32) -> bool {
    max != 0 && u64::from(health) * 10 <= u64::from(max) * 7
}

fn land(ctx: &ReducerContext, unit: &WorldEntity) {
    chase(ctx, unit.guid, true);
    let threats = ctx.db.game_threat();
    let players: Vec<_> = threats
        .by_creature()
        .filter(&unit.guid)
        .filter(|row| {
            ctx.db
                .game_world_entity()
                .guid()
                .find(row.source_guid)
                .is_some_and(|u| u.is_player())
        })
        .collect();
    for mut row in players {
        row.scale(-100);
        threats.id().update(row);
    }
}

type Point = (f32, f32, f32);
const ROUTE: [Point; 4] = [
    (-9696.986, 1537.283, 21.44419),
    (-9703.68, 1530.6028, 21.444435),
    (-9711.227, 1523.7627, 27.46371),
    (-9715.259, 1519.5779, 27.46823),
];

#[derive(Debug, PartialEq)]
enum Step {
    Wait,
    Move(Point),
    Feed(u64),
}

impl RuinsCallback {
    fn advance(&mut self, at: Point, paralyzed: Option<u64>) -> Step {
        let Some(player) = paralyzed else {
            return Step::Wait;
        };
        let next = usize::from(self.waypoint);
        if next == 0 {
            self.victim = player;
        } else if ROUTE.get(next - 1) != Some(&at) {
            return Step::Wait;
        }
        let Some(&to) = ROUTE.get(next) else {
            return Step::Feed(self.victim);
        };
        self.waypoint += 1;
        Step::Move(to)
    }
}

fn larva(ctx: &ReducerContext, mut row: RuinsCallback, mut unit: WorldEntity, now: u64) {
    let units = ctx.db.game_world_entity();
    let player = units
        .by_cell()
        .filter((MAP, row.instance_id))
        .filter(|p| p.is_player() && spell::has_aura(ctx, p.guid, 25725))
        .map(|p| p.guid)
        .min();
    let at = world::position(ctx, &unit);
    let step = row.advance((at.x, at.y, at.z), player);
    match step {
        Step::Wait => {}
        Step::Move(to) => {
            if row.waypoint == 1 {
                combat::arm_creature_engagement(ctx, unit.guid, row.victim, true);
                threat::add_threat(ctx, unit.guid, row.victim, 5_000_000_000);
                let Some(mover) = units.guid().find(unit.guid).filter(|u| !u.dead) else {
                    return;
                };
                unit = mover;
            }
            // MonsterMove uses MOVE_RUN speed even after SetWalk(true).
            let base = crate::modifiers::creature_run_speed(ctx, &unit);
            let speed = crate::modifiers::effective_move_speed(ctx, unit.guid, base);
            let distance = (at.x - to.0).hypot(at.y - to.1).hypot(at.z - to.2);
            let ms = (distance * 1000. / speed).ceil().max(1.) as u32;
            row.due_ms = now + u64::from(ms);
            ctx.db.game_ruins_callback().creature_guid().update(row);
            leg::start(
                ctx,
                unit,
                leg::Course::straight(to, ms, false).held_until_landed(true),
            );
        }
        Step::Feed(target) => {
            cast(ctx, &unit, 25721, target, Triggered);
        }
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_ruins_callback();
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for row in due {
        let guid = row.creature_guid;
        let Some(unit) =
            ctx.db.game_world_entity().guid().find(guid).filter(|u| {
                !u.dead && (in_ruins(u) || trio(u)) && u.instance_id == row.instance_id
            })
        else {
            forget(ctx, guid);
            continue;
        };
        match unit.entry {
            _ if trio(&unit) => check_room(ctx, &unit),
            AYAMISS => {
                if lands(unit.health, unit.max_health)
                    && ctx
                        .db
                        .game_melee_attack()
                        .attacker_guid()
                        .find(guid)
                        .is_some()
                {
                    forget(ctx, guid);
                    land(ctx, &unit);
                }
            }
            RAJAXX => {
                forget(ctx, guid);
                eventai::edges::script_evade(ctx, guid, false);
            }
            LARVA => larva(ctx, row, unit, now),
            KURINNAXX => {
                forget(ctx, guid);
                clean_trap(ctx, &unit)
            }
            _ => forget(ctx, guid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bug_trio_leash_requires_both_strict_room_boundaries() {
        assert!(!leaves_room(-8600., 2059.));
        assert!(!leaves_room(-8599., 2060.));
        assert!(leaves_room(-8599., 2059.));
        let mut unit = crate::helpers::tests::entity(7, TEMPLE, 1, 0, 0);
        for entry in TRIO {
            unit.entry = entry;
            assert!(trio(&unit));
        }
        unit.map_id = MAP;
        assert!(!trio(&unit));
    }

    #[test]
    fn egg_hatches_in_place_for_thirty_seconds_out_of_combat() {
        let add = hatchling((-1., 2., 3.));
        assert_eq!((add.x, add.y, add.z, add.orientation), (-1., 2., 3., 0.));
        assert_eq!(add.despawn, SummonDespawn::TimedOutOfCombat);
        assert_eq!(add.lifetime_ms, 30000);
    }

    #[test]
    fn ayamiss_lands_at_seventy_percent_without_rounding_down() {
        assert!(!lands(701, 1000));
        assert!(lands(700, 1000));
        assert!(lands(699, 1000));
        assert!(!lands(0, 0));
    }

    #[test]
    fn larva_waits_for_each_arrival_and_feeds_on_the_original_victim() {
        let mut row = RuinsCallback {
            creature_guid: 1,
            instance_id: 2,
            due_ms: 2000,
            waypoint: 0,
            victim: 0,
        };
        let mut at = (0., 0., 0.);
        assert_eq!(row.advance(at, None), Step::Wait);
        for (i, to) in ROUTE.into_iter().enumerate() {
            assert_eq!(row.advance(at, Some(10 + i as u64)), Step::Move(to));
            assert_eq!(row.advance(at, Some(11)), Step::Wait);
            at = to;
            assert_eq!(row.advance(at, None), Step::Wait);
        }
        assert_eq!(row.advance(at, Some(12)), Step::Feed(10));
    }

    #[test]
    fn only_kurinnaxx_sand_trap_in_a_run_arms_five_second_cleanup() {
        let mut boss = WorldEntity::blank(1, MAP, 4, [0.; 4]);
        boss.entry = KURINNAXX;
        assert_eq!(cleanup_delay(&boss, 26524), Some(5000));
        assert_eq!(cleanup_delay(&boss, 25646), None);
        boss.instance_id = 0;
        assert_eq!(cleanup_delay(&boss, 26524), None);
        boss.instance_id = 4;
        boss.entry = AYAMISS;
        assert_eq!(cleanup_delay(&boss, 26524), None);
    }

    #[test]
    fn zerran_can_start_the_squad_after_failure_but_never_after_victory() {
        assert!(wave(15385));
        assert!(starts_squad(Some(0), Some(2)));
        assert!(!starts_squad(Some(3), Some(0)));
        assert!(!starts_squad(Some(0), Some(1)));
    }

    #[test]
    fn yeggeth_and_his_escorts_share_the_wave_reset_with_the_other_captains() {
        assert!([15386, 15344, 15387, 15388, 15389, 15390, 15391, 15392]
            .into_iter()
            .all(wave));
        assert!(!wave(RAJAXX));
        assert!(!wave(15471));
        assert!(starts_squad(Some(0), Some(0)));
        assert!(!starts_squad(Some(1), Some(3)));
    }
}
