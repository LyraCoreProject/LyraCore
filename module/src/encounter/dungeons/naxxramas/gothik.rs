//! vMaNGOS boss_gothik.cpp and instance_naxxramas.cpp (TYPE_GOTHIK).
use super::*;
use crate::{
    combat,
    creatures::gothik_adds,
    threat,
    world::{self, Position},
};

pub(crate) const ENTRY: u32 = 16060;
pub(crate) const TRIGGER: u32 = 16137;
pub(in super::super) const ID: u32 = key(MAP, 7);
const GATE: u32 = 181170;
const ENTRY_GATE: u32 = 181124;
const EXIT: u32 = 181125;
const IMMUNE: u32 = 29230;
const RIGHT: u32 = 28026;
const LEFT: u32 = 28025;
const TRAINEE: u32 = 16124;
const KNIGHT: u32 = 16125;
const RIDER: u32 = 16126;

// Delay after each wave, including the pause before the descent.
const WAVES: [(&[u32], u64); 18] = [
    (&[TRAINEE], 20),
    (&[TRAINEE], 20),
    (&[TRAINEE], 10),
    (&[KNIGHT], 10),
    (&[TRAINEE], 15),
    (&[KNIGHT], 5),
    (&[TRAINEE], 20),
    (&[KNIGHT, TRAINEE], 10),
    (&[RIDER], 10),
    (&[TRAINEE], 5),
    (&[KNIGHT], 15),
    (&[TRAINEE, RIDER], 10),
    (&[KNIGHT], 10),
    (&[TRAINEE], 10),
    (&[RIDER], 5),
    (&[KNIGHT], 5),
    (&[TRAINEE], 20),
    (&[RIDER, KNIGHT, TRAINEE], 50),
];

#[derive(spacetimedb::SpacetimeType, Clone, Copy, PartialEq, Debug)]
pub enum GothikPhase {
    Speech(u8),
    Balcony(u8),
    Ground,
}

#[table(accessor = game_gothik_timer, scheduled(advance_gothik))]
pub struct GothikTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance_id: u64,
    pub creature_guid: u64,
    pub phase: GothikPhase,
    pub switches: u8,
    pub open: bool,
    pub resume: u64,
    pub teleport: u64,
    pub check_side: u64,
    pub bolt: u64,
    pub harvest: u64,
}
crate::outside_table_catalog!(game_gothik_timer);

impl GothikTimer {
    fn pull(creature_guid: u64, instance_id: u64, at: Timestamp) -> Self {
        Self {
            scheduled_id: 0,
            scheduled_at: ScheduleAt::Time(at),
            instance_id,
            creature_guid,
            phase: GothikPhase::Speech(0),
            switches: 0,
            open: false,
            resume: 0,
            teleport: 0,
            check_side: 0,
            bolt: 0,
            harvest: 0,
        }
    }

    fn schedule(mut self, ctx: &ReducerContext, due: u64) {
        self.scheduled_id = 0;
        self.scheduled_at = time::schedule_time(
            ctx,
            Timestamp::from_micros_since_unix_epoch((due * 1000) as i64),
        );
        ctx.db.game_gothik_timer().insert(self);
    }

    fn landed(&mut self, now: u64, delay: u64) {
        if self.phase == GothikPhase::Ground {
            self.switches += 1;
            // The spell countdowns pause through the pre-port lockout and pacify.
            self.harvest = self.harvest.max(self.teleport.saturating_sub(3000)) + 4500;
        } else {
            self.phase = GothikPhase::Ground;
            self.harvest = now + 2200;
        }
        self.resume = now + 1200;
        self.bolt = self.resume + if self.switches == 0 { 1000 } else { 1300 };
        self.teleport = now + delay;
        self.check_side = now + 1000;
    }

    fn gate_due(&self, health: u32, max: u32, empty: bool) -> bool {
        !self.open
            && self.phase == GothikPhase::Ground
            && (empty || self.switches >= 4 || u64::from(health) * 100 < u64::from(max) * 30)
    }

    fn destination(&self) -> Option<u32> {
        if self.open {
            None
        } else if self.switches.is_multiple_of(2) {
            Some(LEFT)
        } else {
            Some(RIGHT)
        }
    }

    fn next_ground(&self, now: u64) -> u64 {
        let mut next = if self.open {
            u64::MAX
        } else {
            self.check_side.min(self.teleport)
        };
        if self.resume != 0 {
            next = next.min(self.resume);
        } else if self.open
            || now.max(self.bolt.min(self.harvest)) < self.teleport.saturating_sub(3000)
        {
            next = next.min(self.bolt).min(self.harvest);
        }
        next
    }
}

pub(super) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_gothik_timer().instance_id().delete(instance);
}

fn gate(ctx: &ReducerContext, instance: u64) -> Option<Position> {
    ctx.db
        .game_gameobject()
        .by_template_scope()
        .filter((GATE, MAP, instance))
        .next()
        .map(|g| Position {
            x: g.x,
            y: g.y,
            z: g.z,
            orientation: g.orientation,
        })
}

fn room_side(gate: Position, at: Position) -> Option<bool> {
    (gate.dist_sq(&at) <= 100.0 * 100.0 && (gate.y - at.y).abs() >= 0.5).then_some(at.y <= gate.y)
}

fn short_side(ctx: &ReducerContext, instance: u64, gate: Position, minimum: usize) -> bool {
    let mut counts = [0usize, 0];
    for player in crate::helpers::entities_near(ctx, MAP, instance, gate.x, gate.y, 100.0) {
        if player.is_player() && !player.dead && !spell::feigns_death(ctx, player.guid) {
            if let Some(right) = room_side(gate, world::position(ctx, &player)) {
                counts[usize::from(right)] += 1;
            }
        }
    }
    counts.into_iter().any(|n| n < minimum)
}

// script_texts -1533138 and -1533139 have no broadcast_text IDs.
fn boss_emote(ctx: &ReducerContext, guid: u64, message: &str) {
    use lyracore_shared::chat::broadcast_chat::CREATURE_BOSS_EMOTE;
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        let _ =
            crate::chat::apply_send_chat_to(ctx, unit, 0, CREATURE_BOSS_EMOTE, 0, message.into());
    }
}

fn open_gate(ctx: &ReducerContext, boss: &WorldEntity) {
    boss_emote(ctx, boss.guid, "The central gate opens!");
    set_object(ctx, boss, GATE, true);
    for guid in gothik_adds::nearby(ctx, boss, 300.0) {
        eventai::start_zone_combat(ctx, guid);
    }
}

pub(super) fn reset(ctx: &ReducerContext, boss: &WorldEntity) {
    if get_encounter_state(ctx, boss.instance_id, ID) != ENCOUNTER_IN_PROGRESS {
        return;
    }
    clear(ctx, boss.instance_id);
    upsert_state_row(ctx, boss.instance_id, ID, ENCOUNTER_FAILED, 0);
    suspend_attacks(ctx, boss.guid, false);
    spell::strip_spell_auras(ctx, boss.guid, &[IMMUNE]);
    set_object(ctx, boss, ENTRY_GATE, true);
    set_object(ctx, boss, GATE, true);
    for guid in gothik_adds::nearby(ctx, boss, 1000.0) {
        let _ = mobility::force_despawn(ctx, guid, 0);
    }
    if let Some(home) = ctx.db.game_creature_spawn().guid().find(boss.guid) {
        relocate(ctx, boss.guid, home.x, home.y, home.z, home.orientation);
    }
}

pub(in super::super) fn died(ctx: &ReducerContext, boss: &WorldEntity) {
    let open = ctx
        .db
        .game_gothik_timer()
        .instance_id()
        .find(boss.instance_id)
        .is_some_and(|t| t.open);
    clear(ctx, boss.instance_id);
    upsert_state_row(ctx, boss.instance_id, ID, ENCOUNTER_DONE, 0);
    dialogue::say_by_guid(ctx, boss.guid, 13026);
    if !open {
        open_gate(ctx, boss);
    }
    set_object(ctx, boss, ENTRY_GATE, true);
    set_object(ctx, boss, EXIT, true);
}

pub(in super::super) fn combat(ctx: &ReducerContext, boss: &WorldEntity, engaged: bool) {
    let instance_id = boss.instance_id;
    if boss.dead || instance_id == 0 || !crate::instance::run_is_live(ctx, instance_id, MAP) {
        return;
    }
    if !engaged {
        return reset(ctx, boss);
    }
    if matches!(
        get_encounter_state(ctx, instance_id, ID),
        ENCOUNTER_IN_PROGRESS | ENCOUNTER_DONE
    ) {
        return;
    }
    upsert_state_row(ctx, instance_id, ID, ENCOUNTER_IN_PROGRESS, 0);
    set_object(ctx, boss, GATE, false);
    set_object(ctx, boss, ENTRY_GATE, false);
    eventai::start_zone_combat(ctx, boss.guid);
    dialogue::say_by_guid(ctx, boss.guid, 13029);
    suspend_attacks(ctx, boss.guid, true);
    combat::stop_attack_for(ctx, boss.guid);
    let _ = spell::cast_triggered(ctx, boss.guid, IMMUNE, boss.level as u8, boss.guid);
    GothikTimer::pull(boss.guid, instance_id, time::now(ctx))
        .schedule(ctx, time::now_ms(ctx) + 5000);
}

fn relocate(ctx: &ReducerContext, guid: u64, x: f32, y: f32, z: f32, orientation: f32) {
    if let Some(mut unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| !u.dead)
    {
        unit.target_guid = 0;
        unit.leg_ends_ms = 0;
        unit.orientation = orientation;
        unit.place(x, y, z, world::MoveClock::Unchanged)
            .unexplored();
        leg::park_facing(ctx, &unit.update(ctx), orientation);
    }
}

fn teleport(ctx: &ReducerContext, boss: &WorldEntity, id: u32) -> bool {
    let Some(to) = ctx
        .db
        .game_spell_target_position()
        .spell_id()
        .find(id)
        .filter(|p| p.map_id == MAP)
    else {
        return false;
    };
    if !cast(ctx, boss, id) {
        return false;
    }
    suspend_attacks(ctx, boss.guid, true);
    combat::stop_attack_for(ctx, boss.guid);
    // SpellTargetPosition retains XYZ only. Headings from spell_target_position build 5875.
    relocate(
        ctx,
        boss.guid,
        to.x,
        to.y,
        to.z,
        if id == RIGHT { 1.54487 } else { 4.70454 },
    );
    true
}

// SetGothTriggers only records authored spawns, before temporary death triggers exist.
fn points(
    ctx: &ReducerContext,
    boss: &WorldEntity,
    gate: Position,
    right: bool,
    high: bool,
    from: Position,
) -> Vec<(u64, Position)> {
    let Some(home) = ctx.db.game_creature_spawn().guid().find(boss.guid) else {
        return vec![];
    };
    let mut points: Vec<_> =
        crate::helpers::entities_near(ctx, MAP, boss.instance_id, gate.x, gate.y, 100.0)
            .into_iter()
            .filter(|u| {
                u.entry == TRIGGER
                    && !u.dead
                    && ctx.db.game_creature_spawn().guid().find(u.guid).is_some()
            })
            .map(|u| (u.guid, world::position(ctx, &u)))
            .filter(|(_, at)| (at.z >= home.z - 5.0) == high && (at.y <= gate.y) == right)
            .collect();
    points.sort_by_key(|(guid, at)| (from.dist_sq(at).to_bits(), *guid));
    points
}

// Snapshot one side once per wave. Summoning several adds must not scan the raid for each one.
fn side_players(
    ctx: &ReducerContext,
    instance: u64,
    gate: Position,
    right: bool,
) -> Vec<(u64, Position)> {
    ctx.db
        .game_world_entity()
        .by_cell()
        .filter((MAP, instance))
        .filter(|u| u.is_player() && !u.dead && !spell::feigns_death(ctx, u.guid))
        .map(|u| (u.guid, world::position(ctx, &u)))
        .filter(|(_, at)| (at.y <= gate.y) == right)
        .collect()
}

fn summon_add(
    ctx: &ReducerContext,
    boss: &WorldEntity,
    point: Position,
    entry: u32,
    players: Option<&[(u64, Position)]>,
) {
    let Ok(guid) = place_temporary_summon(
        ctx,
        boss,
        entry,
        SummonLocation {
            x: point.x,
            y: point.y,
            z: point.z,
            orientation: point.orientation,
            lifetime_ms: 420000,
            despawn: mobility::SummonDespawn::TimedOrDead,
        },
    ) else {
        return;
    };
    let Some(players) = players else {
        return eventai::start_zone_combat(ctx, guid);
    };
    let mut nearest = None;
    for &(player, at) in players {
        // Scripted starting threat must not award a loot tag.
        threat::add_charm_threat(ctx, guid, player, 100);
        let candidate = (at.dist_sq(&point).to_bits(), player);
        if nearest.is_none_or(|best| candidate < best) {
            nearest = Some(candidate);
        }
    }
    if let Some((_, target)) = nearest {
        combat::arm_creature_engagement(ctx, guid, target, false);
    }
}

fn wave(ctx: &ReducerContext, boss: &WorldEntity, gate: Position, entries: &[u32]) {
    let spots = points(ctx, boss, gate, true, false, world::position(ctx, boss));
    let players = side_players(ctx, boss.instance_id, gate, true);
    for &entry in entries {
        let indices: &[usize] = match entry {
            TRAINEE => &[0, 1, 3],
            KNIGHT => &[0, spots.len().saturating_sub(1)],
            RIDER => &[1],
            _ => continue,
        };
        for &index in indices {
            if let Some(&(_, point)) = spots.get(index) {
                summon_add(ctx, boss, point, entry, Some(&players));
            }
        }
    }
}

type Soul = (u32, [u32; 3], &'static [u32]);
const SOULS: [Soul; 3] = [
    (TRAINEE, [27892, 27893, 27915], &[16127]),
    (KNIGHT, [27928, 27929, 27931], &[16148]),
    (RIDER, [27935, 27936, 27937], &[16150, 16149]),
];

pub(crate) fn summon_died(ctx: &ReducerContext, boss: &WorldEntity, dead: &WorldEntity) {
    let Some((_, spells, _)) = SOULS.iter().find(|s| s.0 == dead.entry) else {
        return;
    };
    let Some(gate) = gate(ctx, boss.instance_id) else {
        return;
    };
    let at = world::position(ctx, dead);
    let Some((anchor, _)) = points(ctx, boss, gate, true, true, at).into_iter().next() else {
        return;
    };
    // A living proxy keeps the travelling spell alive after the corpse disappears.
    if let Ok(proxy) = place_temporary_summon(
        ctx,
        boss,
        TRIGGER,
        SummonLocation {
            x: at.x,
            y: at.y,
            z: at.z,
            orientation: at.orientation,
            lifetime_ms: 15000,
            despawn: mobility::SummonDespawn::Timed,
        },
    ) {
        let _ = mobility::set_react_state(ctx, proxy, eventai::CreatureReactState::Passive);
        let _ = spell::cast_triggered(ctx, proxy, spells[0], dead.level as u8, anchor);
    }
}

pub(crate) fn anchor_hit(ctx: &ReducerContext, target: &WorldEntity, id: u32) {
    let Some((_, spells, spectral)) = SOULS.iter().find(|s| s.1.contains(&id)) else {
        return;
    };
    let Some(timer) = ctx
        .db
        .game_gothik_timer()
        .instance_id()
        .find(target.instance_id)
    else {
        return;
    };
    let Some(boss) = ctx.db.game_world_entity().guid().find(timer.creature_guid) else {
        return;
    };
    let Some(gate) = gate(ctx, boss.instance_id) else {
        return;
    };
    let at = world::position(ctx, target);
    if id == spells[2] {
        let players = (!timer.open).then(|| side_players(ctx, boss.instance_id, gate, false));
        for &entry in *spectral {
            summon_add(ctx, &boss, at, entry, players.as_deref());
        }
        return;
    }
    let high = id == spells[0];
    let spots = points(ctx, &boss, gate, false, high, at);
    if spots.is_empty() {
        return;
    }
    let index = if high {
        0
    } else {
        ctx.random::<u32>() as usize % spots.len()
    };
    let _ = spell::cast_triggered(
        ctx,
        target.guid,
        if high { spells[1] } else { spells[2] },
        target.level as u8,
        spots[index].0,
    );
}

fn targets(
    ctx: &ReducerContext,
    boss: &WorldEntity,
    gate: Position,
    open: bool,
) -> Vec<(u32, u64)> {
    let from = world::position(ctx, boss);
    threat::ranked(ctx, boss.guid)
        .into_iter()
        .filter_map(|(guid, _)| {
            let unit = ctx.db.game_world_entity().guid().find(guid)?;
            if unit.dead
                || unit.map_id != MAP
                || unit.instance_id != boss.instance_id
                || spell::feigns_death(ctx, guid)
            {
                return None;
            }
            let at = world::position(ctx, &unit);
            if !open && (at.y <= gate.y) != (from.y <= gate.y) {
                return None;
            }
            crate::nav::has_los(ctx, MAP, boss.instance_id, from.point(), at.point())
                .then_some((from.dist_sq(&at).to_bits(), guid))
        })
        .collect()
}

fn ground(ctx: &ReducerContext, boss: &WorldEntity, gate: Position, t: &mut GothikTimer, now: u64) {
    let check = !t.open && now >= t.check_side;
    if check {
        t.check_side = now + 1000;
    }
    if t.gate_due(
        boss.health,
        boss.max_health,
        check && short_side(ctx, boss.instance_id, gate, 1),
    ) {
        t.open = true;
        open_gate(ctx, boss);
    }
    if t.resume != 0 {
        if now < t.resume {
            return;
        }
        t.resume = 0;
        suspend_attacks(ctx, boss.guid, false);
        threat::scale_all_threat(
            ctx,
            threat::ScaleAllThreat {
                creature_guid: boss.guid,
                percent: -100,
            },
        );
        if let Some((_, nearest)) = targets(ctx, boss, gate, t.open).into_iter().min() {
            threat::add_charm_threat(ctx, boss.guid, nearest, 300);
            combat::resume_creature_engagement(ctx, boss.guid, nearest);
        }
    }
    if let Some(destination) = t.destination() {
        let right = destination == LEFT;
        if let Some(victim) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(boss.target_guid)
            .filter(|u| (world::position(ctx, u).y <= gate.y) != right)
        {
            threat::scale_selected_threat(
                ctx,
                threat::ScaleSelectedThreat {
                    creature_guid: boss.guid,
                    source_guid: victim.guid,
                    percent: -100,
                },
            );
            crate::creatures::cycle::reselect_victim(ctx, boss.guid);
        }
        if now >= t.teleport {
            if teleport(ctx, boss, destination) {
                t.landed(now, 15000 + ctx.random::<u64>() % 5001);
                if t.gate_due(boss.health, boss.max_health, false) {
                    t.open = true;
                    open_gate(ctx, boss);
                }
            } else {
                t.teleport = now + 100;
            }
            return;
        }
        if now + 3000 >= t.teleport {
            return;
        }
    }
    if now >= t.bolt {
        let eligible = targets(ctx, boss, gate, t.open);
        let success = !eligible.is_empty()
            && cast_at(
                ctx,
                boss,
                29317,
                eligible[ctx.random::<u32>() as usize % eligible.len()].1,
            );
        t.bolt = now
            + if success {
                1600 + ctx.random::<u64>() % 401
            } else {
                200
            };
    }
    if now >= t.harvest {
        t.harvest = now + if cast(ctx, boss, 28679) { 20000 } else { 200 };
    }
}

#[reducer]
pub fn advance_gothik(ctx: &ReducerContext, timer: GothikTimer) {
    let mut t = timer;
    if !time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_gothik_timer()
            .scheduled_id()
            .delete(t.scheduled_id)
        || !crate::instance::run_is_live(ctx, t.instance_id, MAP)
        || get_encounter_state(ctx, t.instance_id, ID) != ENCOUNTER_IN_PROGRESS
    {
        return;
    }
    let Some(boss) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(t.creature_guid)
        .filter(|u| {
            !u.dead && u.map_id == MAP && u.instance_id == t.instance_id && u.entry == ENTRY
        })
    else {
        return;
    };
    let Some(gate) = gate(ctx, t.instance_id) else {
        return combat::swing::evade_one(ctx, boss.guid);
    };
    if threat::ranked(ctx, boss.guid).is_empty() {
        return combat::swing::evade_one(ctx, boss.guid);
    }
    let now = time::now_ms(ctx);
    let due = match t.phase {
        GothikPhase::Speech(line) => {
            if short_side(ctx, t.instance_id, gate, 10) {
                return combat::swing::evade_one(ctx, boss.guid);
            }
            if line < 3 {
                dialogue::say_by_guid(ctx, boss.guid, 13031 + u32::from(line));
                t.phase = GothikPhase::Speech(line + 1);
                now + 5000
            } else {
                t.phase = GothikPhase::Balcony(0);
                now + 4000
            }
        }
        GothikPhase::Balcony(index) => {
            if let Some(&(entries, delay)) = WAVES.get(usize::from(index)) {
                wave(ctx, &boss, gate, entries);
                t.phase = GothikPhase::Balcony(index + 1);
                now + delay * 1000
            } else if teleport(ctx, &boss, RIGHT) {
                boss_emote(ctx, boss.guid, "%s teleports into the fray!");
                dialogue::say_by_guid(ctx, boss.guid, 13028);
                spell::strip_spell_auras(ctx, boss.guid, &[IMMUNE]);
                t.landed(now, 15000);
                if short_side(ctx, t.instance_id, gate, 1) {
                    t.open = true;
                    open_gate(ctx, &boss);
                }
                t.next_ground(now)
            } else {
                now + 200
            }
        }
        GothikPhase::Ground => {
            ground(ctx, &boss, gate, &mut t, now);
            t.next_ground(now)
        }
    };
    if get_encounter_state(ctx, t.instance_id, ID) == ENCOUNTER_IN_PROGRESS {
        t.schedule(ctx, due);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gothik_checks_the_room_split_and_descends_after_all_eighteen_waves() {
        let gate = Position {
            x: 2692.07,
            y: -3360.78,
            z: 267.504,
            orientation: 0.0,
        };
        let side = |dy| {
            room_side(
                gate,
                Position {
                    y: gate.y + dy,
                    ..gate
                },
            )
        };
        assert_eq!(side(-0.5), Some(true));
        assert_eq!(side(0.49), None);
        assert_eq!(side(0.5), Some(false));
        assert_eq!(side(-101.0), None);
        assert_eq!(WAVES.len(), 18);
        assert_eq!(24 + WAVES.iter().map(|w| w.1).sum::<u64>(), 274);
        assert_eq!(WAVES[17], (&[RIDER, KNIGHT, TRAINEE][..], 50));
        assert_eq!(SOULS[2].2, &[16150, 16149]);
    }

    #[test]
    fn gothik_descent_does_not_count_toward_the_four_switch_gate_limit() {
        let mut t = GothikTimer::pull(2, 1, Timestamp::from_micros_since_unix_epoch(0));
        t.phase = GothikPhase::Balcony(18);
        assert!(!t.gate_due(1, 100, true));
        t.landed(0, 15000);
        assert_eq!(t.switches, 0);
        assert_eq!(t.teleport, 15000);
        assert!(t.gate_due(299, 1000, false));
        assert!(t.gate_due(300, 1000, true));
        t.resume = 0;
        t.check_side = 13000;
        assert_eq!(t.next_ground(12000), 13000);
        for destination in [LEFT, RIGHT, LEFT, RIGHT] {
            assert_eq!(t.destination(), Some(destination));
            assert!(!t.gate_due(300, 1000, false));
            t.landed(t.teleport, 20000);
        }
        assert!(t.gate_due(1000, 1000, false));
        t.open = true;
        assert_eq!(t.destination(), None);
        assert_eq!(t.next_ground(t.resume - 1200), t.resume);
        t.resume = 0;
        assert_eq!(t.next_ground(t.bolt), t.bolt.min(t.harvest));
        assert!(!t.gate_due(1, 100, true));
    }
}
