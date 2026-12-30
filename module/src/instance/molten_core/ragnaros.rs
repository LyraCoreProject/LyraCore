//! vmangos d9173eca boss_ragnaros.cpp, UpdateAI and SummonSonsOfFlame.
use super::{place_temporary_summon, reactions, SummonDespawn, SummonLocation, MAP};
use crate::creatures::{presentation::apply_relay_stand_state, TickScope};
use crate::spell::{
    self,
    CreatureSpellStartMode::{Direct, Triggered},
};
use crate::{game_world_entity, time, WorldEntity};
use spacetimedb::{log, table, ReducerContext, SpacetimeType, Table};

const BOSS: u32 = 11502;
const SON: u32 = 12143;
const SUBMERGE: [u32; 2] = [21859, 20567];
const EMERGE: u32 = 20568;
const POSITIONS: [(f32, f32, f32, f32); 8] = [
    (811.448, -814.058, -233.177, 0.0),
    (819.699, -894.288, -231.258, 1.28281),
    (825.412, -869.328, -231.759, 1.24253),
    (842.542, -797.822, -233.340, 0.0),
    (866.345, -891.080, -231.449, 2.01042),
    (870.668, -821.862, -232.938, 0.0),
    (871.282, -858.217, -231.855, 2.46003),
    (887.501, -791.383, -231.108, 3.54988),
];

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RagnarosPhase {
    Surface(bool),
    Submerged(u64),
    Emerging,
    Summoning(u8),
    Surrender(u8),
}

#[table(
    accessor = game_ragnaros_phase,
    name = "volatile_game_ragnaros_phase",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct RagnarosTimer {
    #[primary_key]
    pub creature_guid: u64,
    #[unique]
    pub instance_id: u64,
    pub due_ms: u64,
    pub phase: RagnarosPhase,
    #[default(2000u64)]
    pub magma_remaining_ms: u64,
    #[default(0u64)]
    pub magma_checked_ms: u64,
}
crate::outside_table_catalog!(game_ragnaros_phase);

impl RagnarosTimer {
    fn surface(creature_guid: u64, instance_id: u64, now: u64, first: bool) -> Self {
        Self {
            creature_guid,
            instance_id,
            phase: RagnarosPhase::Surface(first),
            due_ms: now + 180_000,
            magma_remaining_ms: if first { 2000 } else { 3000 },
            magma_checked_ms: now,
        }
    }

    // CheckForMelee pauses the countdown. Zero records that the yell has
    // already played and only a player back in reach can rearm it.
    fn magma_yell(&mut self, now: u64, melee: bool) -> bool {
        let elapsed = now.saturating_sub(self.magma_checked_ms);
        self.magma_checked_ms = now;
        if melee {
            if self.magma_remaining_ms == 0 {
                self.magma_remaining_ms = 3000;
            }
            return false;
        }
        if self.magma_remaining_ms == 0 {
            return false;
        }
        self.magma_remaining_ms = self.magma_remaining_ms.saturating_sub(elapsed);
        self.magma_remaining_ms == 0
    }

    fn submerge(&mut self, now: u64) {
        self.phase = RagnarosPhase::Submerged(now + 90_000);
        // Check the Sons on the next creature update, even without a victim.
        self.due_ms = now;
    }

    fn emerge(&mut self, now: u64) {
        self.phase = RagnarosPhase::Emerging;
        self.due_ms = now + 2_900;
    }
}

pub(crate) fn is_boss(unit: &WorldEntity) -> bool {
    unit.entry == BOSS && unit.map_id == MAP && unit.instance_id != 0
}

pub(crate) fn holds_attacks(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    is_boss(unit)
        && ctx
            .db
            .game_ragnaros_phase()
            .creature_guid()
            .find(unit.guid)
            .is_some_and(|row| !matches!(row.phase, RagnarosPhase::Surface(_)))
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, victim: u64) {
    if !is_boss(unit)
        || unit.dead
        || ctx
            .db
            .game_world_entity()
            .guid()
            .find(victim)
            .is_some_and(|target| target.entry == 12018)
    {
        return;
    }
    let timers = ctx.db.game_ragnaros_phase();
    if timers.instance_id().find(unit.instance_id).is_some() {
        return;
    }
    timers.insert(RagnarosTimer::surface(
        unit.guid,
        unit.instance_id,
        time::now_ms(ctx),
        true,
    ));
}

pub(crate) fn clear_instance(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_ragnaros_phase().instance_id().delete(instance);
}

pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if is_boss(unit)
        && ctx
            .db
            .game_ragnaros_phase()
            .creature_guid()
            .delete(unit.guid)
        && !unit.dead
    {
        restore(ctx, unit.guid);
    }
}

fn restore(ctx: &ReducerContext, guid: u64) {
    spell::strip_spell_auras(ctx, guid, &SUBMERGE);
    let _ = apply_relay_stand_state(ctx, guid, 0);
}

fn wave() -> [SummonLocation; 8] {
    POSITIONS.map(|(x, y, z, orientation)| SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 10_000,
        despawn: SummonDespawn::TimedOutOfCombat,
    })
}

fn summon(ctx: &ReducerContext, boss: &WorldEntity) {
    for location in wave() {
        match place_temporary_summon(ctx, boss, SON, location) {
            Ok(son) => {
                if let Some(target) = reactions::attacker(ctx, boss.guid, false) {
                    crate::threat::add_threat(ctx, son, target.guid, 0);
                    crate::combat::answer_creature_help(ctx, son, target.guid);
                }
            }
            Err(error) => log::warn!("Ragnaros {} could not summon Son: {error}", boss.guid),
        }
    }
}

fn should_emerge(now: u64, deadline: u64, active_son: impl FnOnce() -> bool) -> bool {
    now >= deadline || (deadline - now > 1_500 && !active_son())
}

fn active_son(ctx: &ReducerContext, boss: &WorldEntity) -> bool {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(SON)
        .any(|son| {
            !son.dead
                && son.map_id == MAP
                && son.instance_id == boss.instance_id
                && crate::world::distance_sq(ctx, boss, &son) <= 150.0 * 150.0
                && !spell::isolated(ctx, son.guid)
        })
}

fn player_in_reach(ctx: &ReducerContext, boss: &WorldEntity, ranked: &[(u64, i64)]) -> bool {
    use crate::combat::reach::{in_melee_reach, MeleeBody};
    let body = MeleeBody::of(ctx, boss);
    ranked.iter().any(|&(guid, _)| {
        let Some(player) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|p| p.is_player())
        else {
            return false;
        };
        let target = MeleeBody::of(ctx, &player);
        in_melee_reach(&body, &target)
            && !crate::auth::is_game_master(ctx, guid)
            && crate::nav::has_los(
                ctx,
                MAP,
                boss.instance_id,
                (body.x, body.y, body.z),
                (target.x, target.y, target.z),
            )
    })
}

pub(super) fn friendly(ctx: &ReducerContext, guid: u64) {
    use crate::creatures::presentation::{apply_relay_faction, apply_relay_unit_flags};
    let _ = apply_relay_faction(ctx, guid, 1080, false);
    let _ = apply_relay_unit_flags(
        ctx,
        guid,
        0x100,
        crate::creatures::eventai::RelayFlagOperation::Add,
    );
}

pub(super) fn offer_gossip(ctx: &ReducerContext, guid: u64) {
    let _ = crate::creatures::presentation::apply_relay_npc_flags(
        ctx,
        guid,
        1,
        crate::creatures::eventai::RelayFlagOperation::Add,
    );
}

pub(super) fn surrender(ctx: &ReducerContext, domo: &WorldEntity) {
    let now = time::now_ms(ctx);
    let _ = crate::creatures::presentation::apply_relay_unit_flags(
        ctx,
        domo.guid,
        0x100,
        crate::creatures::eventai::RelayFlagOperation::Add,
    );
    let timers = ctx.db.game_ragnaros_phase();
    timers.instance_id().delete(domo.instance_id);
    timers.insert(RagnarosTimer {
        phase: RagnarosPhase::Surrender(0),
        due_ms: u64::MAX,
        ..RagnarosTimer::surface(domo.guid, domo.instance_id, now, true)
    });
}

fn defeat_step(ctx: &ReducerContext, mut domo: WorldEntity, step: u8) -> Option<u64> {
    use crate::encounter::dungeons::dialogue::say_by_guid;
    let guid = domo.guid;
    match step {
        0 => {
            friendly(ctx, guid);
            say_by_guid(ctx, guid, 7561);
            Some(7701)
        }
        1 => {
            say_by_guid(ctx, guid, 7567);
            Some(8601)
        }
        2 => {
            say_by_guid(ctx, guid, 7568);
            Some(17601)
        }
        3 => {
            reactions::cast(ctx, &domo, 19484, guid, Direct);
            Some(1511)
        }
        4 => {
            use crate::creatures::leg;
            let at = super::CHAMBER;
            crate::native::spell::send_spell_go(ctx, guid, 19527, guid);
            leg::stop(ctx, &mut domo);
            domo.leg_ends_ms = 0;
            domo.place(at.x, at.y, at.z, crate::world::MoveClock::Unchanged)
                .unexplored();
            domo.turn(at.orientation);
            let domo = domo.update(ctx);
            leg::park_facing(ctx, &domo, at.orientation);
            crate::aoi::refresh_entity(ctx, guid);
            Some(101)
        }
        _ => {
            offer_gossip(ctx, guid);
            None
        }
    }
}

// boss_majordomoAI::OnScriptEventHappened and DomoEvent. The instance timer
// belongs to Executus until Elemental Fire, then Ragnaros can start his own fight.
pub(crate) fn begin_summoning(ctx: &ReducerContext, domo: &WorldEntity, player: u64) {
    if domo.dead
        || domo.instance_id == 0
        || !ctx
            .db
            .game_world_entity()
            .guid()
            .find(player)
            .is_some_and(|unit| {
                unit.is_player() && unit.map_id == MAP && unit.instance_id == domo.instance_id
            })
    {
        return;
    }
    let _ = crate::creatures::presentation::apply_relay_npc_flags(
        ctx,
        domo.guid,
        domo.npc_flags,
        crate::creatures::eventai::RelayFlagOperation::Remove,
    );
    let timers = ctx.db.game_ragnaros_phase();
    if timers.instance_id().find(domo.instance_id).is_some() {
        return;
    }
    let now = time::now_ms(ctx);
    timers.insert(RagnarosTimer {
        phase: RagnarosPhase::Summoning(0),
        due_ms: now + 1001,
        ..RagnarosTimer::surface(domo.guid, domo.instance_id, now, true)
    });
}

fn summoning_move(ctx: &ReducerContext, guid: u64, point: u32) {
    let to = match point {
        2 => (839.1729, -811.2748, -229.5895),
        3 => (830.484, -814.4016, -228.9452),
        4 => (831.484, -815.4016, -228.9452),
        _ => return,
    };
    let _ = crate::creatures::leg::ScriptedMove {
        to,
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(point),
    }
    .start(ctx, guid);
}

pub(crate) fn summoning_arrival(ctx: &ReducerContext, domo: &WorldEntity, point: u32) {
    if matches!(point, 2 | 3)
        && ctx
            .db
            .game_ragnaros_phase()
            .creature_guid()
            .find(domo.guid)
            .is_some_and(|row| matches!(row.phase, RagnarosPhase::Summoning(_)))
    {
        summoning_move(ctx, domo.guid, point + 1);
    }
}

fn dialogue_step(ctx: &ReducerContext, domo: &WorldEntity, step: u8) {
    use crate::creatures::eventai::movement;
    use crate::encounter::dungeons::dialogue::say_by_guid;
    use lyracore_protocol::messages::vanilla::Emote;
    let boss = || {
        ctx.db
            .game_world_entity()
            .by_entry()
            .filter(BOSS)
            .filter(|unit| !unit.dead && unit.map_id == MAP && unit.instance_id == domo.instance_id)
            .map(|unit| (crate::world::distance_sq(ctx, domo, &unit), unit))
            .filter(|(distance, _)| *distance < 100.0 * 100.0)
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.guid.cmp(&b.1.guid)))
            .map(|(_, unit)| unit)
    };
    match step {
        6 => {
            summoning_move(ctx, domo.guid, 2);
            for (entry, x, y, z, o) in [
                (
                    178107,
                    838.951_f32,
                    -830.383_f32,
                    -230.206_f32,
                    0.837757_f32,
                ),
                (178108, 839.279, -831.058, -230.202, 4.90438),
            ] {
                let _ = crate::gameobject::script::ObjectSummon {
                    entry,
                    seconds: 0,
                    x_bits: x.to_bits(),
                    y_bits: y.to_bits(),
                    z_bits: z.to_bits(),
                    orientation_bits: o.to_bits(),
                }
                .place(ctx, domo.guid);
            }
            reactions::cast(ctx, domo, 19774, domo.guid, Direct);
            say_by_guid(ctx, domo.guid, 7655);
        }
        15 => {
            let _ = movement::apply_relay_orientation(ctx, domo.guid, 5.23196);
        }
        21 => say_by_guid(ctx, domo.guid, 7657),
        28 => {
            if let Ok(guid) = place_temporary_summon(
                ctx,
                domo,
                BOSS,
                SummonLocation {
                    x: 838.308,
                    y: -831.466,
                    z: -232.185,
                    orientation: 2.19911,
                    lifetime_ms: 7_200_000,
                    despawn: SummonDespawn::TimedOrDead,
                },
            ) {
                let _ = movement::apply_relay_facing(ctx, domo.guid, Some(guid));
            }
        }
        36 | 60 => {
            if let Some(mut unit) = boss() {
                if step == 60 {
                    unit.target_guid = domo.guid;
                    unit = unit.update(ctx);
                }
                say_by_guid(ctx, unit.guid, if step == 36 { 7636 } else { 7662 });
                let _ =
                    crate::creatures::rest::play_emote(ctx, unit, Emote::OneshotRoar.as_int(), 0);
            }
        }
        50 => say_by_guid(ctx, domo.guid, 7661),
        76 => {
            crate::combat::clear_lethal_damage_floor(ctx, domo.guid);
            if let Some(unit) = boss() {
                reactions::cast(ctx, &unit, 19773, domo.guid, Direct);
            }
        }
        _ => {}
    }
}

pub(crate) fn reached_home(ctx: &ReducerContext, guid: u64) {
    let timers = ctx.db.game_ragnaros_phase();
    if let Some(mut row) = timers
        .creature_guid()
        .find(guid)
        .filter(|row| row.phase == RagnarosPhase::Surrender(0) && row.due_ms == u64::MAX)
    {
        row.due_ms = time::now_ms(ctx) + 2401;
        timers.creature_guid().update(row);
    }
}

fn update_majordomo(ctx: &ReducerContext, mut row: RagnarosTimer, now: u64, mut elapsed: u8) {
    let timers = ctx.db.game_ragnaros_phase();
    let Some(domo) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.creature_guid)
        .filter(|unit| {
            unit.entry == 12018
                && unit.map_id == MAP
                && unit.instance_id == row.instance_id
                && !unit.dead
        })
    else {
        timers.creature_guid().delete(row.creature_guid);
        return;
    };
    if matches!(row.phase, RagnarosPhase::Surrender(_)) {
        let Some(delay) = defeat_step(ctx, domo, elapsed) else {
            timers.creature_guid().delete(row.creature_guid);
            return;
        };
        row.phase = RagnarosPhase::Surrender(elapsed + 1);
        row.due_ms = now + delay;
    } else {
        if domo.faction_template == 1080 {
            elapsed += 1;
            dialogue_step(ctx, &domo, elapsed);
        }
        if elapsed == 76 {
            timers.creature_guid().delete(row.creature_guid);
            return;
        }
        row.phase = RagnarosPhase::Summoning(elapsed);
        row.due_ms = now + 1001;
    }
    timers.creature_guid().update(row);
}

pub(crate) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let timers = ctx.db.game_ragnaros_phase();
    let due: Vec<_> = timers
        .by_due()
        .filter(..=now + 180_000)
        .filter(|row| row.due_ms <= now || matches!(row.phase, RagnarosPhase::Surface(_)))
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        if let RagnarosPhase::Summoning(elapsed) | RagnarosPhase::Surrender(elapsed) = row.phase {
            update_majordomo(ctx, row, now, elapsed);
            continue;
        }
        let Some(boss) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.creature_guid)
            .filter(|unit| is_boss(unit) && !unit.dead && unit.instance_id == row.instance_id)
        else {
            timers.creature_guid().delete(row.creature_guid);
            continue;
        };
        if !boss.in_combat() {
            reset(ctx, &boss);
            continue;
        }
        match row.phase {
            RagnarosPhase::Summoning(_) | RagnarosPhase::Surrender(_) => {
                unreachable!("handled before boss combat")
            }
            RagnarosPhase::Surface(first) => {
                let ranked = crate::threat::ranked(ctx, boss.guid);
                if now < row.due_ms {
                    use crate::encounter::dungeons::dialogue;
                    if ranked.is_empty() {
                        row.magma_checked_ms = now;
                    } else if row.magma_yell(now, player_in_reach(ctx, &boss, &ranked)) {
                        dialogue::say_by_guid(ctx, boss.guid, dialogue::script(-1409018));
                    }
                    timers.creature_guid().update(row);
                    continue;
                }
                if ranked.is_empty() {
                    continue;
                }
                if !SUBMERGE
                    .into_iter()
                    .all(|id| reactions::cast(ctx, &boss, id, boss.guid, Triggered))
                {
                    spell::strip_spell_auras(ctx, boss.guid, &SUBMERGE);
                    continue;
                }
                row.submerge(now);
                timers.creature_guid().update(row);
                let _ = apply_relay_stand_state(ctx, boss.guid, 9);
                summon(ctx, &boss);
                crate::encounter::dungeons::dialogue::say(
                    ctx,
                    boss,
                    if first { 8572 } else { 8573 },
                );
            }
            RagnarosPhase::Submerged(deadline) => {
                if !should_emerge(now, deadline, || active_son(ctx, &boss)) {
                    for id in SUBMERGE {
                        if !spell::has_aura(ctx, boss.guid, id) {
                            reactions::cast(ctx, &boss, id, boss.guid, Triggered);
                        }
                    }
                    continue;
                }
                restore(ctx, boss.guid);
                if reactions::cast(ctx, &boss, EMERGE, boss.guid, Direct) {
                    row.emerge(now);
                    timers.creature_guid().update(row);
                }
            }
            RagnarosPhase::Emerging => {
                row = RagnarosTimer::surface(row.creature_guid, row.instance_id, now, false);
                timers.creature_guid().update(row);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magma_burst_yells_once_until_a_player_returns_to_melee() {
        let mut row = RagnarosTimer::surface(1, 2, 0, true);
        assert!(!row.magma_yell(1000, false));
        assert!(!row.magma_yell(5000, true));
        assert!(row.magma_yell(6000, false));
        assert!(!row.magma_yell(9000, false));
        assert!(!row.magma_yell(9100, true));
        assert!(!row.magma_yell(12000, false));
        assert!(row.magma_yell(12100, false));
    }

    #[test]
    fn each_surface_phase_gets_three_minutes_after_the_emerge_animation() {
        let mut row = RagnarosTimer::surface(1, 2, 100, true);
        assert_eq!(row.due_ms, 180_100);
        assert_eq!(row.phase, RagnarosPhase::Surface(true));
        row.submerge(row.due_ms);
        assert_eq!(row.phase, RagnarosPhase::Submerged(270_100));
        row.emerge(200_000);
        assert_eq!(row.due_ms, 202_900);
        row = RagnarosTimer::surface(1, 2, row.due_ms, false);
        assert_eq!(row.due_ms, 382_900);
        assert_eq!(row.phase, RagnarosPhase::Surface(false));
    }

    #[test]
    fn eight_distinct_sons_expire_after_ten_seconds_out_of_combat() {
        let sons = wave();
        assert_eq!(sons.len(), 8);
        for (i, son) in sons.iter().enumerate() {
            assert_eq!(son.lifetime_ms, 10_000);
            assert_eq!(son.despawn, SummonDespawn::TimedOutOfCombat);
            assert!(sons[..i]
                .iter()
                .all(|other| (other.x, other.y) != (son.x, son.y)));
        }
    }

    #[test]
    fn last_active_son_and_final_grace_period_control_early_emerge() {
        assert!(!should_emerge(1, 90_000, || true));
        assert!(should_emerge(88_499, 90_000, || false));
        assert!(!should_emerge(88_500, 90_000, || panic!()));
        assert!(should_emerge(90_000, 90_000, || panic!()));
        assert!(should_emerge(90_001, 90_000, || true));
    }
}
