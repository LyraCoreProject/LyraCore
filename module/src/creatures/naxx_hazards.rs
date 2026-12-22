//! Naxxramas creature AI from instance_naxxramas.cpp and bosses Kel'Thuzad,
//! Anub'Rekhan, Loatheb and Gluth. Named rotations own the ordinary combat casts.
use super::{
    ahnqiraj::cast,
    assistance,
    cycle::{self, Point},
    eventai::{
        self,
        mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
        MovementOperation, MovementSwitch,
    },
    leg, place_temporary_summon,
    tick::game_creature_spline,
    CreatureReactState, SummonLocation, TickScope,
};
use crate::{
    combat::{self, reach::bounding_radius},
    encounter::dungeons::dialogue,
    game_melee_attack, game_world_entity, helpers,
    spell::{
        self,
        CreatureSpellStartMode::{Direct, Triggered},
    },
    threat, time,
    world::{self, Position},
    WorldEntity,
};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const MAP: u32 = 533;
const FISSURE: u32 = 16129;
const SLUDGE: u32 = 16142;
const SHADE: u32 = 16164;
const SPIRIT: u32 = 16449;

fn opens_portal(entry: u32) -> bool {
    matches!(entry, SHADE | SPIRIT)
}
const PORTAL: u32 = 16420;
const STALK: u32 = 16236;
const LOATHEB: u32 = 16011;
const SLIME: u32 = 16243;
const BLUE: u32 = 16783;
const RED: u32 = 16784;
const GREEN: u32 = 16785;
const COLORS: [u32; 4] = [SLIME, BLUE, GREEN, RED];
const CHOW: u32 = 16360;
const GLUTH: u32 = 15932;
const TUNNEL: u32 = 16400;
const ABOMINATION: u32 = 16428;
const GUARD: u32 = 16573;
const ANUB: u32 = 15956;
const NEVER: u64 = u64::MAX;

// A shade retains its portal for cleanup without polling it.
#[table(
    accessor = game_naxx_hazard,
    name = "volatile_game_naxx_hazard",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct NaxxHazard {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub evade_ms: u64,
    pub submerge_ms: u64,
    pub portal: u64,
    pub gluth: u64,
}
crate::outside_table_catalog!(game_naxx_hazard);

impl NaxxHazard {
    fn new(unit: &WorldEntity, due_ms: u64) -> Self {
        Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms,
            evade_ms: NEVER,
            submerge_ms: NEVER,
            portal: 0,
            gluth: 0,
        }
    }

    fn enter_tunnel_combat(&mut self, now: u64) {
        if self.evade_ms == NEVER {
            self.evade_ms = now + 5000;
        }
    }

    fn next_gas_check(&mut self, now: u64) {
        // EnterCombat cannot make an already armed aura check later. A check
        // before the evade deadline must still wake the tunnel for that evade.
        self.due_ms = (now + 5000).min(self.evade_ms);
    }
}

fn local(unit: &WorldEntity) -> bool {
    unit.map_id == MAP && unit.instance_id != 0 && !unit.dead && !unit.is_player()
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    let rows = ctx.db.game_naxx_hazard();
    let Some(row) = rows.creature_guid().find(guid) else {
        return;
    };
    rows.creature_guid().delete(guid);
    if row.portal != 0
        && ctx
            .db
            .game_creature_ai_summon_origin()
            .creature_guid()
            .find(row.portal)
            .is_some_and(|origin| origin.summoner_guid == guid)
    {
        let _ = mobility::force_despawn(ctx, row.portal, 0);
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if matches!(
        death.entry,
        FISSURE | TUNNEL | SHADE | SPIRIT | STALK | CHOW | SLIME | BLUE | GREEN | RED | ABOMINATION
    ) {
        forget(ctx, death.creature_guid);
    }
}

fn within_2d((a, left): (Position, f32), (b, right): (Position, f32), yards: f32) -> bool {
    a.dist_2d_sq(&b) < (yards + left + right).powi(2)
}

// kt_p1AddAI clears hasAggroed only in the constructor. After the first
// ActualAttack the add may change victims outside the alcove.
pub(crate) fn blocks_pull(ctx: &ReducerContext, actor: &WorldEntity, target: &WorldEntity) -> bool {
    if actor.entry != ABOMINATION
        || !local(actor)
        || ctx
            .db
            .game_naxx_hazard()
            .creature_guid()
            .find(actor.guid)
            .is_some()
    {
        return false;
    }
    let locate = |u: &WorldEntity| (world::position(ctx, u), bounding_radius(ctx, u));
    !within_2d(locate(actor), locate(target), 30.)
}

// AllCreaturesOfEntryInRange uses the 2D overload, counts corpses and includes the new spawn.
fn crowded(
    unit: &WorldEntity,
    nearby: impl Iterator<Item = WorldEntity>,
    locate: impl Fn(&WorldEntity) -> (Position, f32),
) -> bool {
    let at = locate(unit);
    nearby
        .filter(|other| {
            other.entry == SLUDGE && helpers::in_same_partition(other, MAP, unit.instance_id)
        })
        .filter(|other| within_2d(at, locate(other), 50.))
        .nth(20)
        .is_some()
}

fn color(ctx: &ReducerContext, unit: &WorldEntity) {
    // spell_template EffectMiscValue1, in spell order (green precedes red).
    let index = ctx.rng().gen_range(0..COLORS.len());
    let guid = unit.guid;
    let _ = mobility::script_update_entry(ctx, guid, COLORS[index]);
    spell::strip_spell_auras(ctx, guid, &[28987, 28988, 28989, 28990]);
    cast(ctx, unit, 28987 + index as u32, guid, Triggered);
    if let Some(mut current) = ctx.db.game_world_entity().guid().find(guid) {
        current.scale_x = 2.0;
        current.update(ctx);
    }
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    if !local(unit) {
        return;
    }
    match unit.entry {
        ABOMINATION => {
            forget(ctx, unit.guid);
            reset(ctx, unit);
        }
        SLUDGE => {
            let candidates = ctx.db.game_world_entity().by_entry().filter(SLUDGE);
            if crowded(unit, candidates, |u| {
                (world::position(ctx, u), bounding_radius(ctx, u))
            }) {
                let _ = mobility::force_despawn(ctx, unit.guid, 0);
            }
        }
        SHADE | SPIRIT => {
            forget(ctx, unit.guid);
            cast(ctx, unit, 18950, unit.guid, Triggered);
        }
        STALK => {
            forget(ctx, unit.guid);
            // The first three seconds suppress sight pulls only.
            let _ = mobility::set_react_state(ctx, unit.guid, CreatureReactState::Defensive);
            let now = time::now_ms(ctx);
            let mut row = NaxxHazard::new(unit, now + 3000);
            // Only Loatheb's WhackAStalk summons get an UP timeout.
            if ctx
                .db
                .game_creature_ai_summon_origin()
                .creature_guid()
                .find(unit.guid)
                .and_then(|o| ctx.db.game_world_entity().guid().find(o.summoner_guid))
                .is_some_and(|owner| {
                    owner.entry == LOATHEB
                        && helpers::in_same_partition(&owner, MAP, unit.instance_id)
                })
            {
                row.submerge_ms = now + ctx.rng().gen_range(15000..=20000u64);
            }
            ctx.db.game_naxx_hazard().insert(row);
            reset(ctx, unit);
        }
        _ => reset(ctx, unit),
    }
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if !local(unit) {
        return;
    }
    let guid = unit.guid;
    match unit.entry {
        TUNNEL | FISSURE => {
            forget(ctx, guid);
            mobility::change_state(ctx, guid, |state| {
                state.react_state = 0;
                state.set_encounter_melee(false);
            });
            // Strict timer < diff for the fissure. Toxic Gas checks immediately.
            let delay = if unit.entry == FISSURE { 3001 } else { 0 };
            ctx.db
                .game_naxx_hazard()
                .insert(NaxxHazard::new(unit, time::now_ms(ctx) + delay));
        }
        ANUB => {
            // JustReachedHome removes only this boss's manually summoned guards.
            let origins = ctx.db.game_creature_ai_summon_origin();
            for guard in ctx.db.game_world_entity().by_entry().filter(GUARD) {
                if guard.instance_id == unit.instance_id
                    && origins
                        .creature_guid()
                        .find(guard.guid)
                        .is_some_and(|o| o.summoner_guid == guid)
                {
                    let _ = mobility::force_despawn(ctx, guard.guid, 0);
                }
            }
        }
        SHADE | SPIRIT => forget(ctx, guid),
        SLIME | BLUE | GREEN | RED => {
            forget(ctx, guid);
            color(ctx, unit);
        }
        CHOW => {
            forget(ctx, guid);
            let _ = mobility::set_react_state(ctx, guid, CreatureReactState::Aggressive);
            cast(ctx, unit, 29307, guid, Triggered);
        }
        STALK => {
            let revision = eventai::current_definition_revision(ctx, guid);
            for operation in [
                MovementOperation::SetCombatMovement(MovementSwitch { enabled: false }),
                MovementOperation::SetImmobilized(eventai::ImmobilizationInstruction {
                    enabled: true,
                    combat_only: false,
                }),
            ] {
                eventai::movement::apply(ctx, guid, revision, operation);
            }
            if let Some(mut live) = ctx.db.game_world_entity().guid().find(guid) {
                leg::stop(ctx, &mut live);
                live.update(ctx);
            }
        }
        ABOMINATION => {
            if let Some(mut live) = ctx.db.game_world_entity().guid().find(guid) {
                live.max_health = 90000;
                live.health = live.max_health;
                live.update(ctx);
            }
        }
        _ => {}
    }
}

pub(crate) fn entered(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == TUNNEL && local(unit) {
        let rows = ctx.db.game_naxx_hazard();
        if let Some(mut row) = rows.creature_guid().find(unit.guid) {
            row.enter_tunnel_combat(time::now_ms(ctx));
            rows.creature_guid().update(row);
        }
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    if !local(unit) {
        return;
    }
    match unit.entry {
        ABOMINATION => {
            let rows = ctx.db.game_naxx_hazard();
            if rows.creature_guid().find(unit.guid).is_none() {
                rows.insert(NaxxHazard::new(unit, NEVER));
                threat::add_threat(ctx, unit.guid, target, 300);
            }
        }
        GUARD => {
            if let Some(boss) = ctx
                .db
                .game_world_entity()
                .by_entry()
                .filter(ANUB)
                .find(|b| local(b) && b.instance_id == unit.instance_id)
            {
                combat::answer_creature_help(ctx, boss.guid, target);
            }
        }
        SHADE | SPIRIT | SLIME | BLUE | GREEN | RED => {
            let rows = ctx.db.game_naxx_hazard();
            if rows.creature_guid().find(unit.guid).is_none() {
                let delay = if opens_portal(unit.entry) { 5001 } else { 0 };
                rows.insert(NaxxHazard::new(unit, time::now_ms(ctx) + delay));
                if !opens_portal(unit.entry) {
                    assistance::call_for_help(ctx, unit.guid, target, Some(10.0));
                }
            }
        }
        TUNNEL => entered(ctx, unit),
        _ => {}
    }
}

fn swarm_guard(unit: &WorldEntity, spell_id: u32) -> Option<SummonLocation> {
    (unit.entry == ANUB && spell_id == 28785 && local(unit)).then_some(SummonLocation {
        x: 3316.46,
        y: -3476.23,
        z: 287.26,
        orientation: 3.18,
        lifetime_ms: 0,
        despawn: SummonDespawn::Manual,
    })
}

pub(super) fn cast_started(ctx: &ReducerContext, unit: &WorldEntity, spell_id: u32) {
    if let Some(location) = swarm_guard(unit, spell_id) {
        let Ok(guard) = place_temporary_summon(ctx, unit, GUARD, location) else {
            return;
        };
        eventai::start_zone_combat(ctx, guard);
        let attackers = threat::ranked(ctx, guard);
        if !attackers.is_empty() {
            let target = attackers[ctx.rng().gen_range(0..attackers.len())].0;
            let _ = combat::apply_start_attack(ctx, guard, target);
        }
    }
    if unit.entry == GUARD && local(unit) {
        match spell_id {
            28747 => dialogue::say_by_guid(ctx, unit.guid, 7798),
            28991 => threat::scale_all_threat(
                ctx,
                threat::ScaleAllThreat {
                    creature_guid: unit.guid,
                    percent: -100,
                },
            ),
            _ => {}
        }
    }
}

fn portal_at(at: Position) -> SummonLocation {
    SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: 0.,
        lifetime_ms: 60000,
        despawn: SummonDespawn::Timed,
    }
}

fn decimated(chow: &WorldEntity, caster: &WorldEntity, spell_id: u32) -> bool {
    spell_id == 28374
        && chow.entry == CHOW
        && local(chow)
        && caster.entry == GLUTH
        && local(caster)
        && chow.instance_id == caster.instance_id
}

fn decimate_target(unit: &WorldEntity) -> bool {
    unit.is_player() && !unit.dead
}

pub(super) fn spell_hit(ctx: &ReducerContext, unit: &WorldEntity, caster: u64, spell_id: u32) {
    if spell_id != 28374 {
        return;
    }
    if unit.entry == GLUTH && local(unit) {
        // SpellHit visits the entire run, including players outside Gluth's threat list.
        for player in ctx
            .db
            .game_world_entity()
            .by_cell()
            .filter((MAP, unit.instance_id))
            .filter(decimate_target)
        {
            cast(ctx, unit, 28375, player.guid, Triggered);
        }
        return;
    }
    if unit.entry != CHOW {
        return;
    }
    let units = ctx.db.game_world_entity();
    let Some(boss) = units.guid().find(caster) else {
        return;
    };
    if !decimated(unit, &boss, spell_id) {
        return;
    }
    let guid = unit.guid;
    forget(ctx, guid);
    let mut row = NaxxHazard::new(unit, time::now_ms(ctx));
    row.gluth = caster;
    ctx.db.game_naxx_hazard().insert(row);
    let _ = mobility::set_react_state(ctx, guid, CreatureReactState::Passive);
    combat::stop_attack_for(ctx, guid);
    if let Some(mut live) = units.guid().find(guid) {
        leg::stop(ctx, &mut live);
        live.target_guid = 0;
        live.update(ctx);
    }
    cast(ctx, unit, 28375, guid, Triggered);
}

// Idle follow skips creatures with combat references. A decimated zombie
// must keep following Gluth even while other players are attacking it.
fn chase(ctx: &ReducerContext, unit: &WorldEntity, gluth: u64) {
    let Some(boss) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(gluth)
        .filter(|b| b.entry == GLUTH && local(b) && b.instance_id == unit.instance_id)
    else {
        return;
    };
    if spell::is_self_movement_suppressed(ctx, unit.guid) {
        return;
    }
    let at = world::position(ctx, &boss);
    let distance = 5.0 + bounding_radius(ctx, unit) + bounding_radius(ctx, &boss);
    let aim = cycle::formation_slot(
        Point {
            x: at.x,
            y: at.y,
            z: at.z,
        },
        at.orientation,
        distance,
        0.0,
    );
    let from = world::position(ctx, unit);
    let near = |x, y, z| cycle::dist_sq(Point { x, y, z }, aim) < 0.25;
    let leg = ctx.db.game_creature_spline().guid().find(unit.guid);
    if world::leg_in_flight(unit, leg.as_ref(), time::now_micros(ctx)) {
        if leg.is_some_and(|l| near(l.dx, l.dy, l.dz)) {
            return;
        }
    } else if near(from.x, from.y, from.z) {
        return;
    }
    let _ = leg::ScriptedMove {
        to: (aim.x, aim.y, aim.z),
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: None,
    }
    .start(ctx, unit.guid);
}

// After emergence the stalk checks its victim on each AI update. Both the
// range check and submerging wait for an in-flight Mind Flay to finish.
fn stalk(ctx: &ReducerContext, unit: &WorldEntity, submerge: bool) {
    let guid = unit.guid;
    if mobility::scripted_react_state(ctx, guid) == CreatureReactState::Defensive {
        let _ = mobility::set_react_state(ctx, guid, CreatureReactState::Aggressive);
    }
    if spell::is_non_melee_spell_casting(ctx, guid) {
        return;
    }
    if submerge {
        forget(ctx, guid);
        let _ = mobility::set_react_state(ctx, guid, CreatureReactState::Passive);
        combat::stop_attack_for(ctx, guid);
        combat::engage::clear_target(ctx, guid);
        cast(ctx, unit, 26234, guid, Direct);
        let _ = mobility::force_despawn(ctx, guid, 1100);
        return;
    }
    if let Some(victim) = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(guid)
        .and_then(|swing| ctx.db.game_world_entity().guid().find(swing.target_guid))
    {
        let reach = 35. + bounding_radius(ctx, unit) + bounding_radius(ctx, &victim);
        if world::position(ctx, unit).dist_sq(&world::position(ctx, &victim)) >= reach * reach {
            combat::stop_attack_for(ctx, guid);
            combat::engage::clear_target(ctx, guid);
        }
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_naxx_hazard();
    let now = time::now_ms(ctx);
    let due: Vec<_> = rows
        .by_due()
        .filter(..=now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    let units = ctx.db.game_world_entity();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| local(u) && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        match unit.entry {
            FISSURE => {
                forget(ctx, guid);
                cast(ctx, &unit, 27812, guid, Triggered);
                let _ = mobility::force_despawn(ctx, guid, 2250);
            }
            TUNNEL => {
                if row.evade_ms <= now {
                    combat::swing::evade_one(ctx, guid);
                } else {
                    row.next_gas_check(now);
                    rows.creature_guid().update(row);
                }
                if !spell::has_aura(ctx, guid, 28370) {
                    cast(ctx, &unit, 28370, guid, Triggered);
                }
            }
            CHOW => {
                row.due_ms = now + 250;
                let gluth = row.gluth;
                rows.creature_guid().update(row);
                chase(ctx, &unit, gluth);
            }
            STALK => stalk(ctx, &unit, row.submerge_ms <= now),
            SHADE | SPIRIT | SLIME | BLUE | GREEN | RED => {
                if ctx
                    .db
                    .game_melee_attack()
                    .attacker_guid()
                    .find(guid)
                    .is_none()
                {
                    continue;
                }
                if opens_portal(unit.entry) {
                    let Ok(portal) = place_temporary_summon(
                        ctx,
                        &unit,
                        PORTAL,
                        portal_at(world::position(ctx, &unit)),
                    ) else {
                        continue;
                    };
                    row.portal = portal;
                    row.due_ms = NEVER;
                    rows.creature_guid().update(row);
                    crate::native::spell::send_spell_go(ctx, guid, 28383, guid);
                    if let Some(summon) = units.guid().find(portal) {
                        cast(ctx, &summon, 28384, portal, Triggered);
                    }
                } else {
                    row.due_ms = now + ctx.rng().gen_range(9000..=12000u64) + 1;
                    rows.creature_guid().update(row);
                    color(ctx, &unit);
                }
            }
            _ => forget(ctx, guid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creature(entry: u32, guid: u64) -> WorldEntity {
        let mut unit = WorldEntity::blank(guid, MAP, 1, [0.; 4]);
        unit.entry = entry;
        unit
    }

    #[test]
    fn locust_swarm_summons_a_manual_guard_at_anubs_start() {
        let boss = creature(ANUB, 1);
        let guard = swarm_guard(&boss, 28785).unwrap();
        assert_eq!(
            (guard.x, guard.y, guard.z, guard.orientation),
            (3316.46, -3476.23, 287.26, 3.18)
        );
        assert_eq!(guard.despawn, SummonDespawn::Manual);
        assert!(swarm_guard(&boss, 28747).is_none());
        assert!(swarm_guard(&creature(GUARD, 2), 28785).is_none());
    }

    #[test]
    fn decimate_hits_living_players_even_without_a_combat_target() {
        let mut player = WorldEntity::blank(1, MAP, 1, [0.; 4]);
        player.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        assert!(decimate_target(&player));
        player.dead = true;
        assert!(!decimate_target(&player));
        assert!(!decimate_target(&creature(CHOW, 2)));
    }

    #[test]
    fn alcove_pull_is_strict_and_horizontal() {
        let add = (Position::stored(&creature(ABOMINATION, 1)), 1.5);
        let mut target = Position::stored(&creature(1, 2));
        target.z = 40.;
        target.x = 32.;
        assert!(!within_2d(add, (target, 0.5), 30.));
        target.x = 31.99;
        assert!(within_2d(add, (target, 0.5), 30.));
    }

    #[test]
    fn sludge_cap_includes_spawn_and_corpses_but_not_other_runs_or_boundary() {
        let spawn = creature(SLUDGE, 1);
        let locate = |u: &WorldEntity| (Position::stored(u), 0.5);
        let twenty = || (1..=20).map(|guid| creature(SLUDGE, guid));
        assert!(!crowded(&spawn, twenty(), locate));
        let mut other = creature(SLUDGE, 21);
        other.instance_id = 2;
        let mut boundary = creature(SLUDGE, 22);
        boundary.x = 51.;
        assert!(!crowded(
            &spawn,
            twenty().chain([other, boundary, creature(CHOW, 23)]),
            locate
        ));
        let mut corpse = creature(SLUDGE, 24);
        corpse.dead = true;
        corpse.x = 50.9;
        corpse.z = 100.;
        assert!(crowded(&spawn, twenty().chain([corpse]), locate));
    }

    #[test]
    fn repeated_poison_hits_do_not_postpone_evade_or_the_intervening_aura_check() {
        let mut tunnel = NaxxHazard::new(&creature(TUNNEL, 1), 0);
        tunnel.next_gas_check(0);
        tunnel.enter_tunnel_combat(1700);
        tunnel.enter_tunnel_combat(3400);
        assert_eq!(tunnel.due_ms, 5000);
        tunnel.next_gas_check(5000);
        assert_eq!((tunnel.due_ms, tunnel.evade_ms), (6700, 6700));
    }

    #[test]
    fn only_gluths_decimate_in_the_same_run_turns_chow() {
        let chow = creature(CHOW, 1);
        let mut boss = creature(GLUTH, 2);
        assert!(decimated(&chow, &boss, 28374));
        assert!(!decimated(&chow, &boss, 28375));
        assert!(!decimated(&chow, &creature(ANUB, 3), 28374));
        boss.instance_id = 2;
        assert!(!decimated(&chow, &boss, 28374));
    }

    #[test]
    fn both_naxxramas_spirits_open_a_timed_portal_at_their_current_position() {
        assert!(opens_portal(16449));
        assert!(opens_portal(16164));
        assert!(!opens_portal(PORTAL));
        assert!(!opens_portal(SLIME));
        let shade = WorldEntity::blank(1, MAP, 1, [2., 3., 4., 1.5]);
        let summon = portal_at(Position::stored(&shade));
        assert_eq!(
            (summon.x, summon.y, summon.z, summon.orientation),
            (2., 3., 4., 0.)
        );
        assert_eq!(summon.despawn, SummonDespawn::Timed);
        assert_eq!(summon.lifetime_ms, 60000);
    }
}
