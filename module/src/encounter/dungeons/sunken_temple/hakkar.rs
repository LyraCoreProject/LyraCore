//! event_scripts 8502, generic_scripts 850200-220 and Shade EventAI 844001-5.
//! A single schedule per run keeps overlapping brazier waves independent and
//! lets failure cancel them all without scanning summons or other instances.
use super::*;
use crate::creatures::{
    eventai::{
        mobility::{self, SummonDespawn},
        movement,
        relay::RelayRandomMovement,
        RelayForcedMovement, RelayMovement, SoundPlayback,
    },
    leg::ScriptedMove,
    SummonLocation,
};
use crate::{gameobject, spell, time};
use spacetimedb::{reducer, table, ScheduleAt, SpacetimeType, Timestamp};

const FLAMES: u32 = key(TEMPLE, 10);
const SECOND: u64 = 1_000_000;
const SHADE: u32 = 8440;
const CIRCLES: [u64; 8] = [
    399162, 399163, 399165, 399168, 399179, 399182, 399184, 399188,
];
const MINIONS: [[f32; 4]; 8] = [
    [-467.63, 290.649, -90.7441, 1.22173],
    [-456.909, 287.061, -90.7442, 0.977384],
    [-451.506, 272.673, -90.7442, 3.07178],
    [-456.858, 261.533, -90.7442, 0.628319],
    [-467.922, 257.83, -90.7441, 3.1765],
    [-476.667, 260.69, -90.7441, 2.61799],
    [-482.947, 271.299, -90.7441, 2.79253],
    [-477.82, 285.663, -90.7441, 3.76991],
];
// (animation second, summon second, circle index). Some animations lead by a second.
const WAVES: [&[(u8, u8, u8)]; 3] = [
    &[
        (46, 46, 3),
        (51, 52, 2),
        (57, 57, 1),
        (62, 62, 6),
        (67, 68, 4),
        (67, 68, 7),
        (67, 68, 5),
        (72, 73, 0),
    ],
    &[
        (0, 0, 3),
        (10, 10, 2),
        (26, 26, 5),
        (31, 31, 4),
        (36, 37, 7),
        (36, 37, 6),
        (36, 37, 1),
        (52, 53, 0),
        (63, 63, 3),
        (73, 74, 2),
    ],
    &[
        (7, 7, 5),
        (12, 12, 4),
        (17, 18, 6),
        (17, 18, 1),
        (23, 23, 0),
        (28, 28, 7),
        (49, 49, 3),
        (54, 55, 2),
        (65, 65, 5),
        (70, 70, 4),
        (75, 76, 6),
    ],
];
type Route = ([f32; 4], (f32, f32, f32));
const SUPPRESSORS: [Route; 3] = [
    (
        [-511.953, 277.613, -90.7445, 6.24828],
        (-479.385, 266.634, -90.5644),
    ),
    (
        [-420.937, 279.458, -90.7446, 3.1765],
        (-454.664, 267.629, -90.7051),
    ),
    (
        [-419.751, 286.416, -90.7447, 3.07178],
        (-457.903, 285.8, -90.6785),
    ),
];

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum HakkarAction {
    Prepare,
    Check,
    Animate(u8),
    Minion(u8),
    Bloodkeeper,
    Suppressor,
    Approach(u8),
    Douse(u64),
    Invoke(u32),
    Speak(u32),
    Complete,
    HideCircles,
    Challenge,
    Wander,
    Release,
    Reset,
}

#[derive(SpacetimeType)]
pub struct HakkarStep {
    pub due: u64,
    pub action: HakkarAction,
}

#[table(
    accessor = game_hakkar_ritual,
    name = "volatile_game_hakkar_ritual",
    scheduled(advance_hakkar),
)]
pub struct HakkarRitual {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance: u64,
    pub shade: u64,
    pub expires: u64,
    pub used: u8,
    pub steps: Vec<HakkarStep>,
    pub minions: Vec<u64>,
    pub suppressors: Vec<u64>,
    pub next_suppressor: u8,
    pub suppression_ticks: u8,
}
crate::outside_table_catalog!(game_hakkar_ritual);

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_hakkar_ritual().instance().delete(instance);
}

fn object(ctx: &ReducerContext, instance: u64, spawn: u64) -> Option<GameObject> {
    let guid = gameobject::spawn_in(ctx, spawn, instance);
    ctx.db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|go| go.map_id == TEMPLE && go.instance_id == instance)
}

fn circles(ctx: &ReducerContext, instance: u64, show: bool) {
    for spawn in CIRCLES {
        if let Some(go) = object(ctx, instance, spawn) {
            if show {
                gameobject::load_from_script(ctx, spawn, go);
            } else {
                gameobject::show_for_events(ctx, go.guid, false);
            }
        }
    }
}

fn doors(ctx: &ReducerContext, instance: u64, open: bool) {
    for entry in [149432, 149433] {
        set_object_in(ctx, TEMPLE, instance, entry, open);
    }
}

pub(crate) fn open_doors(ctx: &ReducerContext, instance: u64) {
    doors(ctx, instance, true);
}

fn is_flame(go: &GameObject) -> bool {
    go.map_id == TEMPLE && go.instance_id != 0 && (148418..=148421).contains(&go.template_entry)
}

pub(crate) fn available(ctx: &ReducerContext, go: &GameObject) -> bool {
    is_flame(go)
        && go.state == 0
        && crate::instance::run_is_live(ctx, go.instance_id, TEMPLE)
        && get_encounter_state(ctx, go.instance_id, AVATAR) == ENCOUNTER_IN_PROGRESS
        && ctx
            .db
            .game_hakkar_ritual()
            .instance()
            .find(go.instance_id)
            .is_some_and(|r| r.ready())
}

pub(crate) fn flags(ctx: &ReducerContext, go: &GameObject, flags: u32) -> u32 {
    if available(ctx, go) {
        flags & !0x10
    } else {
        flags
    }
}

fn summon(
    ctx: &ReducerContext,
    instance: u64,
    owner: u64,
    entry: u32,
    [x, y, z, orientation]: [f32; 4],
) -> Option<u64> {
    let location = SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: if entry == SHADE { 1_200_000 } else { 300_000 },
        despawn: SummonDespawn::TimedOrDead,
    };
    mobility::place_delayed_summon(ctx, owner, TEMPLE, instance, entry, location)
        .inspect_err(|error| spacetimedb::log::warn!("Hakkar summon {entry}: {error}"))
        .ok()
}

fn can_start(state: u8) -> bool {
    // Condition 8502 compares data 8 to zero. FAIL is distinct from NOT_STARTED.
    state == ENCOUNTER_NOT_STARTED
}

pub(crate) fn start(ctx: &ReducerContext, caster: &WorldEntity) {
    let instance = caster.instance_id;
    if instance == 0
        || caster.map_id != TEMPLE
        || !caster.is_player()
        || !crate::instance::run_is_live(ctx, instance, TEMPLE)
        || !can_start(get_encounter_state(ctx, instance, AVATAR))
    {
        return;
    }
    let Some(shade) = summon(
        ctx,
        instance,
        caster.guid,
        SHADE,
        [-466.868, 272.312, -90.7441, 3.52557],
    ) else {
        return;
    };
    crate::encounter::script::remember(ctx, instance, SHADE, shade);
    // The importer omits PC immunity unless a translated command clears it.
    let _ = apply_relay_unit_flags(ctx, shade, 0x100, RelayFlagOperation::Add);
    let now = time::now_micros(ctx);
    AvatarState::BEGIN.save(ctx, instance);
    circles(ctx, instance, true);
    HakkarRitual::new(instance, shade, now, ctx.random::<u32>() % 1001).arm(ctx);
}

impl HakkarRitual {
    fn new(instance: u64, shade: u64, now: u64, jitter_ms: u32) -> Self {
        use HakkarAction::*;
        let mut run = Self {
            scheduled_id: 0,
            scheduled_at: ScheduleAt::Time(Timestamp::UNIX_EPOCH),
            instance,
            shade,
            expires: now + 1200 * SECOND,
            used: 0,
            steps: vec![],
            minions: vec![],
            suppressors: vec![],
            next_suppressor: 0,
            suppression_ticks: 0,
        };
        run.queue(now, 1, Prepare);
        run.queue(now, 1, Check);
        for i in (0..8).rev() {
            run.queue(now, 4, Animate(i));
            run.queue(now, 4, Minion(i));
        }
        run.queue(now + u64::from(jitter_ms) * 1000, 4, Bloodkeeper);
        run.queue(now, 60, Suppressor);
        run
    }

    fn queue(&mut self, now: u64, seconds: u64, action: HakkarAction) {
        let due = now + seconds * SECOND;
        let i = self.steps.partition_point(|step| step.due <= due);
        self.steps.insert(i, HakkarStep { due, action });
    }

    fn arm(mut self, ctx: &ReducerContext) {
        if let Some(step) = self.steps.first() {
            self.scheduled_at = time::schedule_time(
                ctx,
                Timestamp::from_micros_since_unix_epoch(step.due as i64),
            );
            self.scheduled_id = 0;
            ctx.db.game_hakkar_ritual().insert(self);
        }
    }

    fn ready(&self) -> bool {
        self.used != 15
            && self.steps.first().is_some_and(|step| {
                !matches!(step.action, HakkarAction::Prepare | HakkarAction::Reset)
            })
    }

    fn douse(&mut self, now: u64, entry: u32, guid: u64) -> bool {
        use HakkarAction::*;
        if !(148418..=148421).contains(&entry) || !self.ready() {
            return false;
        }
        let bit = 1 << (entry - 148418);
        if self.used & bit != 0 {
            return false;
        }
        self.used |= bit;
        let count = self.used.count_ones();
        self.queue(now, 2, Douse(guid));
        if count == 4 {
            // 8508 guards every queued wave command. Keep unfinished object poses.
            self.steps.retain(|s| matches!(s.action, Douse(_)));
            self.queue(now, 0, Invoke(5870));
            self.queue(now, 1, Complete);
            self.queue(now, 2, HideCircles);
            self.queue(now, 3, Challenge);
            self.queue(now, 5, Wander);
            self.queue(now, 6, Release);
        } else {
            let wave = (count - 1) as usize;
            self.queue(now, u64::from(count == 2), Invoke(5866 + count));
            self.queue(
                now,
                if count == 2 { 2 } else { 0 },
                Speak([4543, 6252, 6253][wave]),
            );
            for &(anim, spawn, i) in WAVES[wave] {
                self.queue(now, anim.into(), Animate(i));
                self.queue(now, spawn.into(), Minion(i));
            }
        }
        true
    }
}

pub(crate) fn douse(ctx: &ReducerContext, mut go: GameObject) {
    if !is_flame(&go) || go.state != 0 || !crate::instance::run_is_live(ctx, go.instance_id, TEMPLE)
    {
        return;
    }
    let Some(mut run) = ctx.db.game_hakkar_ritual().instance().find(go.instance_id) else {
        return;
    };
    let now = time::now_micros(ctx);
    if !run.douse(now, go.template_entry, go.guid) {
        return;
    }
    clear(ctx, go.instance_id);
    upsert_state_row(
        ctx,
        go.instance_id,
        FLAMES,
        ENCOUNTER_NOT_STARTED,
        run.used.count_ones(),
    );
    go.state = 1;
    go.update(ctx);
    run.advance(ctx, now);
}

fn sound(ctx: &ReducerContext, guid: u64, id: u32) {
    crate::native::chat::script_sound(ctx, guid, id, SoundPlayback::Direct(None));
}

pub(crate) fn suppressor_died(ctx: &ReducerContext, instance: u64, guid: u64) {
    let rituals = ctx.db.game_hakkar_ritual();
    let Some(mut run) = rituals.instance().find(instance) else {
        return;
    };
    if run.reset_route(guid) {
        rituals.scheduled_id().update(run);
    }
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.dead || unit.map_id != TEMPLE || unit.instance_id == 0 {
        return;
    }
    let Some(run) = ctx
        .db
        .game_hakkar_ritual()
        .instance()
        .find(unit.instance_id)
    else {
        return;
    };
    if !run.suppressors.contains(&unit.guid) {
        return;
    }
    let Some(shade) = ctx.db.game_world_entity().guid().find(run.shade) else {
        return;
    };
    if shade.entry != SHADE
        || shade.dead
        || crate::world::distance_sq(ctx, unit, &shade) > 30.0 * 30.0
    {
        return;
    }
    speak(ctx, unit.guid, 4547);
    let _ = spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: unit.guid,
            caster_level: unit.level as u8,
            spell_id: 12623,
            mode: spell::CreatureSpellStartMode::Direct,
            target: spell::CreatureSpellTarget::Unit(shade.guid),
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::Living,
        },
    );
}

impl HakkarRitual {
    // SpellAuras.cpp 12623 increments/decrements phase. Rule 844001
    // freezes its three-second timer while phases 0, 1 or 2 are masked.
    fn suppressed(&mut self, channels: usize) -> bool {
        if channels >= 3 {
            self.suppression_ticks += 1;
        }
        self.suppression_ticks >= 3
    }

    fn bloodkeeper(&self, ctx: &ReducerContext) {
        let circles = CIRCLES
            .into_iter()
            .filter_map(|spawn| object(ctx, self.instance, spawn))
            .filter(|go| !go.despawned)
            .collect::<Vec<_>>();
        if circles.is_empty() {
            return;
        }
        let go = &circles[ctx.random::<u32>() as usize % circles.len()];
        let at = crate::world::Position {
            x: go.x,
            y: go.y,
            z: go.z,
            orientation: go.orientation,
        };
        let nearby = crate::helpers::area_candidates(ctx, TEMPLE, self.instance, go.x, go.y, 100.0);
        if nearby
            .into_iter()
            .filter(|unit| {
                unit.entry == 8438
                    && !unit.dead
                    && mobility::summon_life_seq(ctx, unit.guid) != 0
                    && at.dist_sq(&crate::world::position(ctx, unit)) <= 100.0 * 100.0
            })
            .take(4)
            .count()
            < 4
        {
            let _ = summon(
                ctx,
                self.instance,
                go.guid,
                8438,
                [go.x, go.y, go.z, go.orientation],
            );
        }
    }

    // 849702 and condition 8512 reset the route only after the third spawn.
    fn reset_route(&mut self, guid: u64) -> bool {
        if self.next_suppressor != 3 || !self.suppressors.contains(&guid) {
            return false;
        }
        self.next_suppressor = 0;
        true
    }

    fn suppressor(&mut self, ctx: &ReducerContext, now: u64) {
        let i = usize::from(self.next_suppressor);
        let Some(&(at, _)) = SUPPRESSORS.get(i) else {
            return;
        };
        if let Some(guid) = summon(ctx, self.instance, self.shade, 8497, at) {
            self.suppressors.push(guid);
            self.next_suppressor += 1;
            if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
                dialogue::after(ctx, &unit, 4529 + ctx.random::<u32>() % 4, 1);
            }
            // At most twenty spawns in the twenty-minute event. The history
            // also supplies the success and failure despawn callbacks.
            self.queue(
                now,
                2,
                HakkarAction::Approach((self.suppressors.len() - 1) as u8),
            );
        }
    }

    fn cleanup(&self, ctx: &ReducerContext, failed: bool) {
        // Only suppressors have a success callback. Bloodkeepers are not
        // registered with 8502 and retain their own summon lifetime.
        for &guid in &self.suppressors {
            let _ = mobility::force_despawn(ctx, guid, 0);
        }
        if failed {
            for &guid in &self.minions {
                let _ = mobility::force_despawn(ctx, guid, 0);
            }
        }
    }

    fn fail(&mut self, ctx: &ReducerContext, now: u64) {
        self.steps.clear();
        self.cleanup(ctx, true);
        circles(ctx, self.instance, false);
        open_doors(ctx, self.instance);
        AvatarState::FAIL.save(ctx, self.instance);
        upsert_state_row(ctx, self.instance, FLAMES, ENCOUNTER_NOT_STARTED, 0);
        for spawn in 47561..=47564 {
            if let Some(go) = object(ctx, self.instance, spawn) {
                gameobject::show_for_events(ctx, go.guid, false);
            }
        }
        self.queue(now, 1, HakkarAction::Reset);
    }

    fn cast(&self, ctx: &ReducerContext, id: u32) {
        if let Some(unit) = ctx.db.game_world_entity().guid().find(self.shade) {
            let _ = spell::cast_triggered(ctx, self.shade, id, unit.level as u8, self.shade);
        }
    }

    fn advance(mut self, ctx: &ReducerContext, now: u64) {
        use HakkarAction::*;
        let instance = self.instance;
        let mut prepared = false;
        while self.steps.first().is_some_and(|step| step.due <= now) {
            let step = self.steps.remove(0);
            match step.action {
                Prepare => {
                    doors(ctx, instance, false);
                    prepared = true;
                }
                Check => {
                    let channels = spell::auras_on(ctx, self.shade)
                        .filter(|a| {
                            a.spell_id == 12623 && self.suppressors.contains(&a.caster_guid)
                        })
                        .take(3)
                        .count();
                    let suppressed = self.suppressed(channels);
                    if suppressed {
                        speak(ctx, self.shade, 4544);
                    }
                    if suppressed
                        || now >= self.expires
                        || movement::nearest_player(ctx, self.shade, 50).is_none()
                    {
                        self.fail(ctx, now);
                    } else {
                        self.queue(now, 1, Check);
                    }
                }
                Animate(i) => {
                    if let Some(go) = object(ctx, instance, CIRCLES[i as usize]) {
                        crate::native::object::custom_anim(ctx, go.guid, 1);
                    }
                }
                Minion(i) => {
                    if let Some(guid) = summon(ctx, instance, self.shade, 8437, MINIONS[i as usize])
                    {
                        self.minions.push(guid);
                    }
                }
                Bloodkeeper | Suppressor => {
                    if !crate::combat::is_engaged(ctx, self.shade) {
                        if step.action == Bloodkeeper {
                            self.bloodkeeper(ctx);
                        } else {
                            self.suppressor(ctx, now);
                        }
                    }
                    let delay = 60_000 + ctx.random::<u32>() % 50_001;
                    self.queue(now + u64::from(delay) * 1000, 0, step.action);
                }
                Approach(index) => {
                    let index = usize::from(index);
                    let guid = self.suppressors[index];
                    let _ = ScriptedMove {
                        to: SUPPRESSORS[index % SUPPRESSORS.len()].1,
                        run: true,
                        travel_ms: 0,
                        pathfinding: true,
                        inform_point: Some(1),
                    }
                    .start(ctx, guid);
                }
                Douse(guid) => {
                    if let Some(mut go) = ctx
                        .db
                        .game_gameobject()
                        .guid()
                        .find(guid)
                        .filter(|go| go.instance_id == instance && is_flame(go))
                    {
                        go.state = 2;
                        go.update(ctx);
                    }
                }
                Invoke(id) => {
                    sound(ctx, self.shade, id);
                    self.cast(ctx, 12639);
                    if id == 5870 {
                        if mobility::script_update_entry(ctx, self.shade, 8443).is_err() {
                            self.fail(ctx, now);
                            continue;
                        }
                        let _ =
                            apply_relay_unit_flags(ctx, self.shade, 0x100, RelayFlagOperation::Add);
                        crate::encounter::script::remember(ctx, self.instance, 8443, self.shade);
                        speak(ctx, self.shade, 4545);
                        speak(ctx, self.shade, 6254);
                    }
                }
                Speak(text) => speak(ctx, self.shade, text),
                Complete => {
                    self.cast(ctx, 12948);
                    self.cleanup(ctx, false);
                    AvatarState::COMPLETE.save(ctx, instance);
                }
                HideCircles => circles(ctx, instance, false),
                Challenge => {
                    sound(ctx, self.shade, 5871);
                    speak(ctx, self.shade, 4546);
                }
                Wander => {
                    if !crate::combat::is_engaged(ctx, self.shade) {
                        let _ = movement::apply_relay_idle(
                            ctx,
                            self.shade,
                            RelayMovement::RandomAroundCurrent(RelayRandomMovement {
                                radius_yd: 45,
                            }),
                            RelayForcedMovement::Inherit,
                        );
                    }
                }
                Release => {
                    let _ = apply_relay_unit_flags(
                        ctx,
                        self.shade,
                        0x0200_0100,
                        RelayFlagOperation::Remove,
                    );
                }
                Reset => {
                    for spawn in 47561..=47564 {
                        if let Some(go) = object(ctx, instance, spawn) {
                            gameobject::respawn(ctx, go);
                        }
                    }
                    let _ = mobility::force_despawn(ctx, self.shade, 0);
                }
            }
        }
        self.arm(ctx);
        if prepared {
            for spawn in 47561..=47564 {
                if let Some(go) = object(ctx, instance, spawn) {
                    crate::native::object::flags_changed(ctx, &go);
                }
            }
        }
    }
}

#[reducer]
pub fn advance_hakkar(ctx: &ReducerContext, run: HakkarRitual) {
    if time::scheduler_authorized(ctx)
        && ctx
            .db
            .game_hakkar_ritual()
            .scheduled_id()
            .delete(run.scheduled_id)
        && crate::instance::run_is_live(ctx, run.instance, TEMPLE)
    {
        run.advance(ctx, time::now_micros(ctx));
    }
}

#[cfg(test)]
mod tests {
    use super::{HakkarAction::*, *};

    fn prepared() -> HakkarRitual {
        let mut run = HakkarRitual::new(7, 11, 0, 500);
        run.steps.retain(|step| step.action != Prepare);
        run
    }

    #[test]
    fn only_an_unstarted_ritual_arms_eight_circles_and_two_independent_timers() {
        assert!(can_start(ENCOUNTER_NOT_STARTED));
        for state in [ENCOUNTER_IN_PROGRESS, ENCOUNTER_DONE, ENCOUNTER_FAILED] {
            assert!(!can_start(state));
        }
        let mut run = HakkarRitual::new(7, 11, 0, 500);
        assert!(!run.douse(0, 148418, 1));
        let opening: Vec<_> = run
            .steps
            .iter()
            .filter(|s| s.due == 4 * SECOND)
            .map(|s| s.action)
            .collect();
        assert_eq!(
            opening,
            (0..8)
                .rev()
                .flat_map(|i| [Animate(i), Minion(i)])
                .collect::<Vec<_>>()
        );
        assert!(run
            .steps
            .iter()
            .any(|s| s.action == Bloodkeeper && s.due == 4_500_000));
        assert!(run
            .steps
            .iter()
            .any(|s| s.action == Suppressor && s.due == 60 * SECOND));
        assert_eq!(run.expires, 1200 * SECOND);
    }

    #[test]
    fn flames_in_any_order_overlap_once_then_cancel_waves_and_release_the_avatar() {
        let mut run = prepared();
        assert!(!run.douse(0, 148422, 7));
        assert!(run.douse(10 * SECOND, 148421, 4));
        assert!(!run.douse(11 * SECOND, 148421, 4));
        assert!(run.douse(20 * SECOND, 148418, 1));
        assert!(run.douse(30 * SECOND, 148420, 3));
        for (seconds, action) in [
            (10, Speak(4543)),
            (61, Animate(2)),
            (62, Minion(2)),
            (20, Minion(3)),
            (21, Invoke(5868)),
            (22, Speak(6252)),
            (30, Speak(6253)),
            (106, Minion(6)),
        ] {
            assert!(run
                .steps
                .iter()
                .any(|s| s.due == seconds * SECOND && s.action == action));
        }
        assert_eq!(
            run.steps
                .iter()
                .filter(|s| matches!(s.action, Minion(_)))
                .count(),
            8 + 8 + 10 + 11
        );
        assert!(run.douse(40 * SECOND, 148419, 2));
        assert_eq!(run.used, 15);
        let finale: Vec<_> = run
            .steps
            .iter()
            .filter(|step| step.due >= 40 * SECOND)
            .map(|step| (step.due / SECOND, step.action))
            .collect();
        assert_eq!(
            finale,
            [
                (40, Invoke(5870)),
                (41, Complete),
                (42, Douse(2)),
                (42, HideCircles),
                (43, Challenge),
                (45, Wander),
                (46, Release)
            ]
        );
    }

    #[test]
    fn three_active_suppressions_advance_the_timer_and_only_registered_deaths_reset_route_three() {
        let mut run = prepared();
        run.suppressors = vec![20, 21, 22];
        run.next_suppressor = 2;
        assert!(!run.reset_route(20));
        run.next_suppressor = 3;
        assert!(!run.reset_route(99));
        assert!(run.reset_route(21));
        assert_eq!(run.next_suppressor, 0);
        assert!(!run.suppressed(2));
        assert!(!run.suppressed(3));
        assert!(!run.suppressed(1));
        assert!(!run.suppressed(3));
        assert!(run.suppressed(3));
    }
}
