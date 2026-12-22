//! vMaNGOS d9173eca instance_uldaman.cpp and boss_archaedas.cpp.
//! Only active actors own timers. Removing an encounter cancels its pending wakes.
use super::*;
use crate::creatures::{eventai::mobility::set_react_state, CreatureReactState};
use crate::spell::{CastRequest, CreatureSpellCasterAdmission};
use crate::{game_creature_template, game_melee_attack};
use spacetimedb::{reducer, table, ScheduleAt, SpacetimeType, TimeDuration};

pub(super) const KEEPERS: u32 = key(ULDAMAN, 1);
pub(super) const SEAL: u32 = key(ULDAMAN, 0);
const IMMUNE: u32 = 0x300;
const FROZEN: u32 = IMMUNE | 0x0200_0000;

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchaedasRoom {
    pub next_wall_ms: u64,
    pub waves: u8,
}

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum UldamanAction {
    OpenSeal(u64),
    Visual,
    Engage,
    CheckRoom(ArchaedasRoom),
    Reconstruct,
    AwaitAwakening,
}

#[table(
    accessor = game_uldaman_timer,
    name = "volatile_game_uldaman_timer",
    scheduled(advance_uldaman),
)]
pub struct UldamanTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub instance: u64,
    pub action: UldamanAction,
}
crate::outside_table_catalog!(game_uldaman_timer);

fn arm(ctx: &ReducerContext, actor: &WorldEntity, delay: u64, action: UldamanAction) {
    let timers = ctx.db.game_uldaman_timer();
    timers.actor().delete(actor.guid);
    let now = crate::time::now(ctx);
    let due = now
        .checked_add(TimeDuration::from_micros((delay * 1000) as i64))
        .unwrap_or(now);
    timers.insert(UldamanTimer {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        actor: actor.guid,
        instance: actor.instance_id,
        action,
    });
}

pub(crate) fn yell(ctx: &ReducerContext, guid: u64, text: u32) {
    let Some(line) = ctx.db.game_creature_ai_broadcast_text().id().find(text) else {
        return;
    };
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        let _ = crate::chat::apply_send_chat_to(
            ctx,
            unit,
            0,
            crate::chat::CHAT_YELL,
            line.language_id,
            line.male_text,
        );
    }
}

fn seal_action(player: u64) -> (u64, UldamanAction) {
    (27000, UldamanAction::OpenSeal(player))
}

// The first check runs on the respawn pass, after all instance copies exist.
// Once Annora has entered the world a returning scorpion cannot hide her again.
pub(crate) fn annora_blocked(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    if spawn.map_id != ULDAMAN || spawn.entry != 11073 || spawn.instance_id == 0 {
        return false;
    }
    if crate::time::is_never(ctx, spawn.respawn_at) {
        return true;
    }
    crate::helpers::area_candidates(ctx, ULDAMAN, spawn.instance_id, spawn.x, spawn.y, 30.0)
        .into_iter()
        .filter(|u| u.entry == 7078 && !u.dead && u.health > 0)
        .any(|u| {
            let at = crate::world::position(ctx, &u);
            scorpion_in_range(at.x - spawn.x, at.y - spawn.y, at.z - spawn.z)
        })
}

fn scorpion_in_range(dx: f32, dy: f32, dz: f32) -> bool {
    dx * dx + dy * dy + dz * dz < 30.0 * 30.0
}

pub(crate) fn in_room(x: f32, y: f32) -> bool {
    (x - 104.0).hypot(y - 272.0) < 35.0
}

fn cast(ctx: &ReducerContext, actor: &WorldEntity, spell: u32, target: u64) -> bool {
    let request = CastRequest::new(actor.guid, spell, actor.level as u8, target);
    crate::spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living).is_ok()
}

fn freeze(ctx: &ReducerContext, actor: &WorldEntity, frozen: bool) {
    let operation = if frozen {
        RelayFlagOperation::Add
    } else {
        RelayFlagOperation::Remove
    };
    if let Err(error) = apply_relay_unit_flags(ctx, actor.guid, FROZEN, operation) {
        spacetimedb::log::warn!("Uldaman freeze {}: {error}", actor.guid);
    }
    if frozen && matches!(actor.entry, 2748 | 7228) {
        crate::spell::cast::resolve::apply_script_auras(ctx, 10255, actor.guid, actor, true);
    } else if !frozen {
        let stone = crate::spell::auras_on(ctx, actor.guid)
            .filter(|a| a.spell_id == 10255)
            .collect();
        crate::spell::shed_auras(ctx, stone);
    }
}

pub(super) fn created(ctx: &ReducerContext, actor: &WorldEntity) {
    match actor.entry {
        11073 => {
            let _ = apply_relay_unit_flags(ctx, actor.guid, IMMUNE, RelayFlagOperation::Add);
            let _ = crate::creatures::leg::move_to_point(
                ctx, actor.guid, -164.3657, 210.7687, -49.572, false,
            );
        }
        7228 if get_encounter_state(ctx, actor.instance_id, SEAL) == ENCOUNTER_DONE => {
            freeze(ctx, actor, false);
            let _ = apply_relay_faction(ctx, actor.guid, 415, false);
        }
        2748 | 4857 | 7076 | 7077 | 7309 | 10120 | 7228 => freeze(ctx, actor, true),
        _ => {}
    }
}

fn engage(ctx: &ReducerContext, actor: &WorldEntity) -> bool {
    let mut targets: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((ULDAMAN, actor.instance_id))
        .filter(|u| u.is_player() && !u.dead)
        .map(|u| (crate::world::distance_sq(ctx, actor, &u), u.guid))
        .filter(|(distance, _)| *distance <= 80.0 * 80.0)
        .collect();
    targets.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    targets
        .into_iter()
        .any(|(_, target)| crate::combat::apply_start_attack(ctx, actor.guid, target).is_ok())
}

pub(crate) fn keystone_active(ctx: &ReducerContext, go: &GameObject) -> bool {
    go.map_id == ULDAMAN
        && go.instance_id != 0
        && go.template_entry == 124371
        && get_encounter_state(ctx, go.instance_id, SEAL) == ENCOUNTER_DONE
}

pub(crate) fn keystone(
    ctx: &ReducerContext,
    user: &WorldEntity,
    go: &GameObject,
) -> Result<(), String> {
    if go.map_id != ULDAMAN || go.instance_id == 0 || go.template_entry != 124371 {
        return Ok(());
    }
    if keystone_active(ctx, go) {
        return Err("the Keystone is already active".into());
    }
    let ironaya = living(ctx, user, 7228).ok_or("Ironaya is unavailable")?;
    upsert_state_row(ctx, go.instance_id, SEAL, ENCOUNTER_DONE, 0);
    if crate::gameobject::door_or_button_active(ctx, go.guid) {
        crate::native::object::flags_changed(ctx, go);
    }
    let (delay, action) = seal_action(user.guid);
    arm(ctx, &ironaya, delay, action);
    Ok(())
}

#[derive(SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum UldamanAltar {
    StoneKeepers,
    Archaedas,
}

#[derive(Debug, Eq, PartialEq)]
enum AltarAction {
    NextKeeper,
    AwakenBoss,
    WakeWall,
}

impl UldamanAltar {
    fn encounter(self) -> u32 {
        match self {
            Self::StoneKeepers => KEEPERS,
            Self::Archaedas => ARCHAEDAS,
        }
    }

    // instance_uldaman.cpp::SetData(IN_PROGRESS) also advances a running fight.
    fn action(self, state: u8) -> Option<AltarAction> {
        match (self, state) {
            (_, ENCOUNTER_DONE) => None,
            (Self::StoneKeepers, _) => Some(AltarAction::NextKeeper),
            (Self::Archaedas, ENCOUNTER_IN_PROGRESS) => Some(AltarAction::WakeWall),
            (Self::Archaedas, _) => Some(AltarAction::AwakenBoss),
        }
    }

    pub(crate) fn activate(self, ctx: &ReducerContext, user: &WorldEntity) -> Result<(), String> {
        if !live_altar(ctx, user) {
            return Err("the altar is inactive".into());
        }
        let state = get_encounter_state(ctx, user.instance_id, self.encounter());
        match self.action(state) {
            None => return Ok(()),
            Some(AltarAction::NextKeeper) => {
                upsert_state_row(ctx, user.instance_id, KEEPERS, ENCOUNTER_IN_PROGRESS, 0);
                next_keeper(ctx, user);
            }
            Some(AltarAction::WakeWall) => {
                if let Some(boss) = living(ctx, user, 2748) {
                    wake_wall(ctx, &boss);
                }
            }
            Some(AltarAction::AwakenBoss) => {
                let boss = living(ctx, user, 2748).ok_or("Archaedas is unavailable")?;
                fight(ctx, &boss, ARCHAEDAS, ENCOUNTER_IN_PROGRESS);
                if boss.unit_flags & IMMUNE != 0 {
                    prepare_wake(ctx, &boss);
                    // A landed hit replaces this check with Engage. Cancellation must not
                    // strand a passive boss behind a closed temple door.
                    arm(ctx, &boss, 500, UldamanAction::AwaitAwakening);
                    if !cast(ctx, &boss, 10347, boss.guid) {
                        fight(ctx, &boss, ARCHAEDAS, ENCOUNTER_FAILED);
                    }
                }
            }
        }
        Ok(())
    }
}

fn live_altar(ctx: &ReducerContext, user: &WorldEntity) -> bool {
    user.map_id == ULDAMAN
        && user.instance_id != 0
        && crate::instance::run_is_live(ctx, user.instance_id, ULDAMAN)
}

pub(crate) fn altar_ready(
    ctx: &ReducerContext,
    user: &WorldEntity,
    entry: u32,
) -> Result<(), String> {
    let altar = match entry {
        130511 => UldamanAltar::StoneKeepers,
        133234 => UldamanAltar::Archaedas,
        _ => return Err("unknown altar".into()),
    };
    if !live_altar(ctx, user)
        || matches!(
            get_encounter_state(ctx, user.instance_id, altar.encounter()),
            ENCOUNTER_IN_PROGRESS | ENCOUNTER_DONE
        )
    {
        return Err("the altar is inactive".into());
    }
    Ok(())
}

fn group(ctx: &ReducerContext, instance: u64, entries: &[u32]) -> Vec<CreatureSpawn> {
    let mut spawns = Vec::new();
    for &entry in entries {
        spawns.extend(
            ctx.db
                .game_creature_spawn()
                .by_entry_map()
                .filter((entry, ULDAMAN))
                .filter(|s| s.instance_id == instance),
        );
    }
    spawns.sort_by_key(|s| s.source_guid);
    spawns
}

pub(super) fn next_keeper(ctx: &ReducerContext, source: &WorldEntity) {
    if get_encounter_state(ctx, source.instance_id, KEEPERS) != ENCOUNTER_IN_PROGRESS {
        return;
    }
    let mut next = None;
    for spawn in group(ctx, source.instance_id, &[4857]) {
        if let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(spawn.guid)
            .filter(|u| !u.dead && u.health > 0)
        {
            if unit.unit_flags & IMMUNE == 0 {
                return;
            }
            next.get_or_insert(unit);
        }
    }
    if let Some(keeper) = next {
        freeze(ctx, &keeper, false);
        if apply_relay_faction(ctx, keeper.guid, 470, true).is_err() || !engage(ctx, &keeper) {
            fail_keepers(ctx, &keeper);
        }
    } else {
        upsert_state_row(ctx, source.instance_id, KEEPERS, ENCOUNTER_DONE, 0);
        set_object(ctx, source, 124367, true);
    }
}

fn fail_keepers(ctx: &ReducerContext, keeper: &WorldEntity) {
    if get_encounter_state(ctx, keeper.instance_id, KEEPERS) == ENCOUNTER_IN_PROGRESS {
        upsert_state_row(ctx, keeper.instance_id, KEEPERS, ENCOUNTER_FAILED, 0);
        reset_group(ctx, keeper.instance_id, &[4857], true);
    }
}

fn reset_group(ctx: &ReducerContext, instance: u64, entries: &[u32], respawn: bool) {
    for mut spawn in group(ctx, instance, entries) {
        // The two decorative warders reappear even after a successful kill.
        if spawn.entry == 10120 && !in_room(spawn.x, spawn.y) {
            if ctx.db.game_world_entity().guid().find(spawn.guid).is_none() {
                spawn.respawn_at = crate::time::now(ctx);
                ctx.db.game_creature_spawn().guid().update(spawn);
            }
            continue;
        }
        ctx.db.game_uldaman_timer().actor().delete(spawn.guid);
        let unit = ctx.db.game_world_entity().guid().find(spawn.guid);
        if !respawn {
            // DespawnMinion kills the living. The dead keep their corpse and their respawn time.
            if unit.is_some_and(|unit| !unit.dead) {
                let _ = crate::creatures::eventai::mobility::force_despawn(ctx, spawn.guid, 0);
            }
            continue;
        }
        if unit.is_some() {
            crate::creatures::despawn_creature_entity(ctx, spawn.guid);
        }
        spawn.respawn_at = crate::time::now(ctx);
        ctx.db.game_creature_spawn().guid().update(spawn);
    }
}

pub(super) fn finish(ctx: &ReducerContext, boss: &WorldEntity, state: u8) {
    ctx.db.game_uldaman_timer().actor().delete(boss.guid);
    let reset = state == ENCOUNTER_FAILED;
    if reset {
        freeze(ctx, boss, true);
    }
    reset_group(ctx, boss.instance_id, &[7076, 7077, 7309, 10120], reset);
}

pub(super) fn combat(ctx: &ReducerContext, actor: &WorldEntity, engaged: bool) {
    match (actor.entry, engaged) {
        (7228, true) => {
            yell(ctx, actor.guid, 3261);
            crate::creatures::eventai::start_zone_combat(ctx, actor.guid);
        }
        (4857, false) => fail_keepers(ctx, actor),
        (2748, true)
            if ctx
                .db
                .game_uldaman_timer()
                .actor()
                .find(actor.guid)
                .is_none() =>
        {
            arm(
                ctx,
                actor,
                500,
                UldamanAction::CheckRoom(ArchaedasRoom {
                    next_wall_ms: crate::time::now_ms(ctx) + 10000,
                    waves: 0,
                }),
            )
        }
        _ => {}
    }
}

fn needs_reconstruction(health: u32, max: u32) -> bool {
    health > 0 && u64::from(health) * 2 < u64::from(max)
}

fn wave(health: u32, max: u32, waves: u8) -> Option<(u32, u32, u8)> {
    if health == 0 || max == 0 {
        return None;
    }
    let at = |pct: u64| u64::from(health) * 100 <= u64::from(max) * pct;
    if waves == 0 && at(66) {
        Some((7076, 10252, 1))
    } else if waves == 1 && at(33) {
        Some((10120, 10258, 2))
    } else {
        None
    }
}

// The script clears immunity before some casts. MoveInLineOfSight must still
// wait for the hit and the end of the animation, even if the cast is interrupted.
fn prepare_wake(ctx: &ReducerContext, unit: &WorldEntity) {
    let _ = set_react_state(ctx, unit.guid, CreatureReactState::Passive);
    freeze(ctx, unit, false);
}

fn join_combat(ctx: &ReducerContext, unit: &WorldEntity) {
    freeze(ctx, unit, false);
    let _ = set_react_state(ctx, unit.guid, CreatureReactState::Aggressive);
    if !engage(ctx, unit) && unit.entry == 2748 {
        fight(ctx, unit, ARCHAEDAS, ENCOUNTER_FAILED);
    } else if unit.entry == 7309 {
        arm(
            ctx,
            unit,
            4000 + ctx.random::<u64>() % 6001,
            UldamanAction::Reconstruct,
        );
    }
}

fn prepare_warders(ctx: &ReducerContext, boss: &WorldEntity) {
    for spawn in group(ctx, boss.instance_id, &[10120]) {
        let Some(unit) = ctx.db.game_world_entity().guid().find(spawn.guid) else {
            continue;
        };
        if !in_room(spawn.x, spawn.y) {
            let _ = crate::creatures::eventai::mobility::force_despawn(ctx, spawn.guid, 0);
        } else if !unit.dead {
            // The visual precedes the five-second cast. Only SpellHit joins combat.
            prepare_wake(ctx, &unit);
            let _ = apply_relay_faction(ctx, unit.guid, 415, true);
            cast(ctx, &unit, 10254, unit.guid);
        }
    }
}

fn awakening(entry: u32, spell: u32) -> Option<(u64, UldamanAction)> {
    match (entry, spell) {
        (7076, 10252) | (7077 | 7309, 10259) => Some((1000, UldamanAction::Visual)),
        (10120, 10258) => Some((0, UldamanAction::Engage)),
        (2748, 10347) => Some((4000, UldamanAction::Engage)),
        _ => None,
    }
}

pub(crate) fn spell_hit(ctx: &ReducerContext, target: &WorldEntity, caster: u64, spell: u32) {
    let Some((delay, action)) = awakening(target.entry, spell) else {
        return;
    };
    if target.dead
        || get_encounter_state(ctx, target.instance_id, ARCHAEDAS) != ENCOUNTER_IN_PROGRESS
        || ctx
            .db
            .game_world_entity()
            .guid()
            .find(caster)
            .is_none_or(|boss| {
                boss.entry != 2748
                    || boss.dead
                    || boss.map_id != ULDAMAN
                    || boss.instance_id != target.instance_id
            })
    {
        return;
    }
    if delay == 0 {
        join_combat(ctx, target);
    } else {
        if target.entry == 2748 {
            yell(ctx, target.guid, 3400);
        }
        arm(ctx, target, delay, action);
    }
}

fn evade_target(
    entry: u32,
    nearest: Option<u64>,
    victim: impl FnOnce() -> Option<u64>,
) -> Option<u64> {
    match entry {
        7076 | 7077 | 7309 | 10120 => nearest.or_else(victim),
        _ => nearest,
    }
}

pub(crate) fn retarget_on_evade(ctx: &ReducerContext, actor: &WorldEntity) -> bool {
    let encounter = match actor.entry {
        4857 => KEEPERS,
        2748 | 7076 | 7077 | 7309 | 10120 => ARCHAEDAS,
        _ => return false,
    };
    if actor.instance_id == 0
        || actor.dead
        || actor.unit_flags & IMMUNE != 0
        || get_encounter_state(ctx, actor.instance_id, encounter) != ENCOUNTER_IN_PROGRESS
    {
        return false;
    }
    let at = crate::world::position(ctx, actor);
    let tuned = ctx
        .db
        .game_creature_template()
        .entry()
        .find(actor.entry)
        .map_or(0., |t| t.detection_range());
    let search = crate::creatures::aggro_radius(25, 0, tuned, 0.0);
    let nearest =
        crate::helpers::area_candidates(ctx, ULDAMAN, actor.instance_id, at.x, at.y, search)
            .into_iter()
            .filter(|u| !u.dead && u.guid != actor.guid)
            .filter_map(|u| {
                let there = crate::world::position(ctx, &u);
                let distance = there.dist_sq(&at);
                let radius = crate::creatures::aggro_radius(actor.level, u.level, tuned, 0.0);
                (distance < radius * radius
                    && crate::combat::is_hostile_target(ctx, actor, &u)
                    && crate::combat::valid_attack_target(ctx, actor, &u)
                    && crate::nav::has_los(
                        ctx,
                        ULDAMAN,
                        actor.instance_id,
                        at.point(),
                        there.point(),
                    ))
                .then_some((distance.to_bits(), u.guid))
            })
            .min()
            .map(|(_, guid)| guid);
    let target = evade_target(actor.entry, nearest, || {
        let boss = living(ctx, actor, 2748)?;
        ctx.db
            .game_melee_attack()
            .attacker_guid()
            .find(boss.guid)
            .map(|attack| attack.target_guid)
    });
    let Some(guid) = target else { return false };
    if actor.entry == 2748 {
        let Some(home) = ctx.db.game_creature_spawn().guid().find(actor.guid) else {
            return false;
        };
        let Some(victim) = ctx.db.game_world_entity().guid().find(guid) else {
            return false;
        };
        let pos = crate::world::position(ctx, &victim);
        if (pos.x - home.x).hypot(pos.y - home.y) >= 38.0 {
            return false;
        }
    }
    crate::combat::apply_start_attack(ctx, actor.guid, guid).is_ok()
}

fn wake_wall(ctx: &ReducerContext, boss: &WorldEntity) {
    for spawn in group(ctx, boss.instance_id, &[7077, 7309]) {
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(spawn.guid)
            .filter(|u| !u.dead && u.unit_flags & IMMUNE != 0)
        else {
            continue;
        };
        prepare_wake(ctx, &unit);
        cast(ctx, boss, 10259, unit.guid);
        break;
    }
}

#[reducer]
pub fn advance_uldaman(ctx: &ReducerContext, timer: UldamanTimer) {
    use UldamanAction::*;
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_uldaman_timer()
        .scheduled_id()
        .delete(timer.scheduled_id);
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.actor)
        .filter(|u| !u.dead && u.map_id == ULDAMAN && u.instance_id == timer.instance)
    else {
        return;
    };
    if !crate::instance::run_is_live(ctx, timer.instance, ULDAMAN) {
        return;
    }
    if let OpenSeal(player) = timer.action {
        freeze(ctx, &unit, false);
        let _ = apply_relay_faction(ctx, unit.guid, 415, false);
        set_object(ctx, &unit, 124372, true);
        let _ = crate::combat::apply_start_attack(ctx, unit.guid, player);
        return;
    }
    if get_encounter_state(ctx, timer.instance, ARCHAEDAS) != ENCOUNTER_IN_PROGRESS {
        return;
    }
    match timer.action {
        OpenSeal(_) => unreachable!(),
        AwaitAwakening => {
            if crate::spell::pending_cast(ctx, unit.guid).is_some_and(|c| c.spell_id == 10347) {
                arm(ctx, &unit, 500, AwaitAwakening);
            } else {
                fight(ctx, &unit, ARCHAEDAS, ENCOUNTER_FAILED);
            }
        }
        Visual => {
            cast(ctx, &unit, 10254, unit.guid);
            arm(ctx, &unit, 3000, Engage);
        }
        Engage => join_combat(ctx, &unit),
        CheckRoom(mut room) => {
            let Some(victim) = ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(unit.guid)
                .and_then(|attack| ctx.db.game_world_entity().guid().find(attack.target_guid))
            else {
                return;
            };
            if let Some(home) = ctx.db.game_creature_spawn().guid().find(unit.guid) {
                if [&unit, &victim].into_iter().any(|actor| {
                    let at = crate::world::position(ctx, actor);
                    (at.x - home.x).hypot(at.y - home.y) >= 38.0
                }) {
                    // Retargeting keeps the encounter running. A full reset cancels this timer.
                    arm(ctx, &unit, 500, CheckRoom(room));
                    crate::combat::swing::evade(ctx, unit.guid);
                    return;
                }
            }
            let now = crate::time::now_ms(ctx);
            if now >= room.next_wall_ms {
                wake_wall(ctx, &unit);
                room.next_wall_ms = now + 10000;
            }
            while let Some((entry, spell, next)) = wave(unit.health, unit.max_health, room.waves) {
                if entry == 10120 {
                    prepare_warders(ctx, &unit);
                }
                cast(ctx, &unit, spell, unit.guid);
                yell(ctx, unit.guid, if entry == 7076 { 6536 } else { 6537 });
                room.waves = next;
            }
            arm(ctx, &unit, 500, CheckRoom(room));
        }
        Reconstruct => {
            if let Some(boss) = living(ctx, &unit, 2748) {
                if needs_reconstruction(boss.health, boss.max_health) {
                    cast(ctx, &unit, 10260, boss.guid);
                }
                arm(ctx, &unit, 10000, Reconstruct);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_altar_commands_advance_the_fight_without_reawakening_the_boss() {
        use AltarAction::*;
        use UldamanAltar::*;
        assert_eq!(StoneKeepers.encounter(), key(70, 1));
        assert_eq!(Archaedas.encounter(), key(70, 2));
        for state in [crate::encounter::ENCOUNTER_NOT_STARTED, ENCOUNTER_FAILED] {
            assert_eq!(StoneKeepers.action(state), Some(NextKeeper));
            assert_eq!(Archaedas.action(state), Some(AwakenBoss));
        }
        assert_eq!(StoneKeepers.action(ENCOUNTER_IN_PROGRESS), Some(NextKeeper));
        assert_eq!(Archaedas.action(ENCOUNTER_IN_PROGRESS), Some(WakeWall));
        assert_eq!(StoneKeepers.action(ENCOUNTER_DONE), None);
        assert_eq!(Archaedas.action(ENCOUNTER_DONE), None);
    }

    #[test]
    fn only_the_landed_awakening_for_each_minion_can_start_its_wake() {
        use UldamanAction::*;
        for (entry, spell) in [(7076, 10252), (7077, 10259), (7309, 10259), (10120, 10258)] {
            assert_eq!(awakening(entry, 10254), None);
            assert_eq!(
                awakening(entry, spell),
                Some(if entry == 10120 {
                    (0, Engage)
                } else {
                    (1000, Visual)
                })
            );
        }
        assert_eq!(awakening(7076, 10258), None);
        assert_eq!(awakening(2748, 10252), None);
        assert_eq!(awakening(2748, 10347), Some((4000, Engage)));
    }

    #[test]
    fn only_minions_fall_back_to_the_boss_victim_when_no_hostile_is_nearby() {
        for entry in [7076, 7077, 7309, 10120] {
            assert_eq!(evade_target(entry, Some(7), || unreachable!()), Some(7));
            assert_eq!(evade_target(entry, None, || Some(9)), Some(9));
        }
        for entry in [2748, 4857] {
            assert_eq!(evade_target(entry, None, || unreachable!()), None);
        }
    }

    #[test]
    fn annora_checks_three_dimensional_distance_from_her_hiding_place() {
        assert!(scorpion_in_range(-6.302, 11.233, 1.687));
        assert!(!scorpion_in_range(0.0, 29.0, 10.0));
        assert!(!scorpion_in_range(0.0, 30.0, 0.0));
    }

    #[test]
    fn archaedas_wakes_each_wave_once_even_when_damage_crosses_both_thresholds() {
        assert_eq!(wave(661, 1000, 0), None);
        assert_eq!(wave(660, 1000, 0), Some((7076, 10252, 1)));
        assert_eq!(wave(331, 1000, 1), None);
        assert_eq!(wave(330, 1000, 1), Some((10120, 10258, 2)));
        assert_eq!(wave(100, 1000, 0), Some((7076, 10252, 1)));
        assert_eq!(wave(100, 1000, 2), None);
        assert_eq!(wave(0, 1000, 0), None);
        assert!(in_room(104.0, 272.0));
        assert!(!in_room(139.0, 272.0));
    }

    #[test]
    fn custodians_reconstruct_only_a_living_boss_below_half() {
        assert!(!needs_reconstruction(0, 100));
        assert!(!needs_reconstruction(50, 100));
        assert!(needs_reconstruction(50, 101));
        assert!(!needs_reconstruction(u32::MAX, u32::MAX));
    }

    #[test]
    fn keeper_deaths_and_minion_respawns_use_separate_encounters() {
        assert_eq!(death_event(4857, || false), Some((ULDAMAN, KEEPERS)));
        assert_eq!(gate(ULDAMAN, 124367), Some(KEEPERS));
        assert!(hidden_by(ULDAMAN, 4857, |id| id == KEEPERS));
        for entry in [7076, 7077, 7309, 10120] {
            assert!(!hidden_by(ULDAMAN, entry, |id| id == KEEPERS));
            assert!(hidden_by(ULDAMAN, entry, |id| id == ARCHAEDAS));
        }
    }

    #[test]
    fn keystone_remembers_the_first_user_through_the_seal_animation() {
        assert_eq!(seal_action(42), (27000, UldamanAction::OpenSeal(42)));
        assert_eq!(gate(ULDAMAN, 124372), Some(SEAL));
        assert_eq!(gate(ULDAMAN, 124371), None);
    }
}
