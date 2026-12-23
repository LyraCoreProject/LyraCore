//! vMaNGOS boss_heigan.cpp, instance_naxxramas.cpp and boss_kelthuzad.cpp.
pub(crate) mod frostwyrm_lair;
pub(crate) mod gothik;
pub(crate) mod horsemen;
pub(crate) mod kel_thuzad;
pub(crate) mod patchwerk;
pub(crate) mod sapphiron;
pub(crate) mod thaddius;

use super::*;
use crate::combat::reach::in_melee_reach;
use crate::creatures::{
    cycle::{Fighter, ThreatSource},
    eventai::{self, mobility, MovementOperation, MovementSwitch},
    leg, place_temporary_summon, SummonLocation,
};
use crate::spell::{self, tables::game_spell_target_position};
use crate::{gameobject, time};
use spacetimedb::{reducer, table, ScheduleAt, Timestamp};

pub(super) const MAP: u32 = 533;
pub(crate) const HEIGAN_ENTRY: u32 = 15936;
pub(super) const NOTH: u32 = key(MAP, 3);
pub(super) const HEIGAN: u32 = key(MAP, 4);
const ENTRANCE: u32 = 181202;
const TELEPORT: u32 = 30211;
const CLOUD: u32 = 29350;
// The SPECIAL encounter state of the vmangos instance scripts.
const SPECIAL: u8 = 4;

// Soldiers and Soul Weavers run this after SelectHostileTarget, before attacking.
// Pick nearest first, then test reach (which varies with the target's size).
pub(crate) fn melee_victim(f: &Fighter, sources: &[ThreatSource], victim: u64) -> u64 {
    if !matches!(f.entry, 16427 | 16429)
        || sources
            .iter()
            .any(|s| s.guid == victim && in_melee_reach(&f.body, &s.body))
    {
        return victim;
    }
    let distance = |s: &ThreatSource| {
        (s.body.x - f.body.x).powi(2)
            + (s.body.y - f.body.y).powi(2)
            + (s.body.z - f.body.z).powi(2)
    };
    sources
        .iter()
        .filter(|s| s.standing != crate::threat::SourceStanding::Unattackable)
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        .filter(|s| in_melee_reach(&f.body, &s.body))
        .map_or(victim, |s| s.guid)
}

fn fallout_slime(entry: u32, player: bool, at: crate::world::Position) -> Option<SummonLocation> {
    (entry == 15931 && player).then_some(SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: 0.0,
        lifetime_ms: 10000,
        despawn: mobility::SummonDespawn::TimedOutOfCombat,
    })
}

// Spell::DoAllEffectOnTarget dispatches once per landed unit, including a lethal hit.
pub(crate) fn slime_spray(ctx: &ReducerContext, caster: &WorldEntity, target: u64) {
    if caster.map_id != MAP || caster.instance_id == 0 {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .filter(|u| u.map_id == MAP && u.instance_id == caster.instance_id)
    else {
        return;
    };
    if let Some(at) = fallout_slime(
        caster.entry,
        unit.is_player(),
        crate::world::position(ctx, &unit),
    ) {
        if let Ok(slime) = place_temporary_summon(ctx, caster, 16290, at) {
            eventai::start_zone_combat(ctx, slime);
        }
    }
}

fn section(entry: u32, spawn: u64) -> Option<usize> {
    match entry {
        181517..=181524 | 181678 => Some(0),
        181510..=181516 | 181525..=181531 | 181533 | 181676 => Some(1),
        181534..=181544 | 181532 | 181677 => Some(2),
        181545..=181552 if !matches!(spawn, 533119 | 533123) => Some(3),
        // World Source 46417908 uses 181695 for the extra DB GUIDs.
        181695 => match spawn {
            533181..=533184 | 533187..=533195 | 533197 | 533199..=533200 => Some(3),
            533185 | 533196 | 533198 => Some(2),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn is_fissure(go: &GameObject) -> bool {
    let spawn = lyracore_shared::guid::low(go.guid);
    go.map_id == MAP && section(go.template_entry, spawn).is_some()
}

const PATCHES: [&[[f32; 3]]; 4] = [
    &[
        [2799.5, -3691.0, 273.62],
        [2810.67, -3706.06, 275.0],
        [2803.51, -3697.42, 274.1],
    ],
    &[[2790.51, -3690.45, 273.622]],
    &[[2778.40, -3702.645, 273.621]],
    &[
        [2777.2, -3712.41, 273.63],
        [2783.06, -3717.7, 273.63],
        [2791.62, -3726.04, 273.63],
    ],
];
const TUNNEL: [[f32; 3]; 3] = [
    [2747.0, -3754.0, 274.0],
    [2805.8, -3695.88, 273.61],
    [2812.95, -3703.52, 273.61],
];

fn summon(
    ctx: &ReducerContext,
    boss: &WorldEntity,
    [x, y, z]: [f32; 3],
    orientation: f32,
    lifetime_ms: u32,
) -> Option<WorldEntity> {
    let guid = place_temporary_summon(
        ctx,
        boss,
        17293,
        SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms,
            despawn: mobility::SummonDespawn::Timed,
        },
    )
    .ok()?;
    // Plague Waves are stationary spell sources, including the long-lived tunnel clouds.
    mobility::set_react_state(ctx, guid, eventai::CreatureReactState::Passive).ok()?;
    ctx.db.game_world_entity().guid().find(guid)
}

fn erupting_sections(safe: usize) -> impl Iterator<Item = usize> {
    (0..PATCHES.len()).filter(move |&area| area != safe)
}

fn erupt(ctx: &ReducerContext, boss: &WorldEntity, safe: usize, dance: bool) -> bool {
    let Some(wave) = summon(ctx, boss, [2773.0, -3684.0, 292.0], 0.0, 1000) else {
        return false;
    };
    let objects = ctx.db.game_gameobject();
    let mut traps: [Vec<GameObject>; 4] = Default::default();
    for entry in (181510..=181552).chain(181676..=181678).chain([181695]) {
        for go in objects
            .by_template_scope()
            .filter((entry, MAP, boss.instance_id))
        {
            let spawn = if matches!(entry, 181545..=181552 | 181695) {
                lyracore_shared::guid::low(gameobject::spawn_guid_of(ctx, &go))
            } else {
                0
            };
            if let Some(area) = section(entry, spawn) {
                traps[area].push(go);
            }
        }
    }
    let fissure = |at| {
        if let Some(unit) = summon(ctx, boss, at, 0.0, 50) {
            let _ = spell::cast_triggered(ctx, unit.guid, 29371, unit.level as u8, unit.guid);
        }
    };
    for area in erupting_sections(safe) {
        for go in traps[area].drain(..) {
            gameobject::use_scripted_trap(ctx, &wave, go);
        }
        for &at in PATCHES[area] {
            fissure(at);
        }
    }
    if dance {
        for at in TUNNEL {
            fissure(at);
        }
    }
    true
}

#[table(
    accessor = game_heigan_timer,
    name = "volatile_game_heigan_timer",
    scheduled(advance_heigan),
)]
pub struct HeiganTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub instance_id: u64,
    pub creature_guid: u64,
    pub dance: bool,
    pub phase_end: u64,
    pub eruption: u64,
    pub step: u8,
    pub fever: u64,
    pub burn: u64,
    pub port: u64,
    pub second_port: u64,
    pub ported: Vec<u64>,
    pub taunt: u64,
    pub close_door: bool,
}
crate::outside_table_catalog!(game_heigan_timer);

impl HeiganTimer {
    fn pull(instance_id: u64, creature_guid: u64, at: Timestamp, taunt_delay: u64) -> Self {
        let now = at.to_micros_since_unix_epoch() as u64 / 1000;
        Self {
            scheduled_id: 0,
            scheduled_at: ScheduleAt::Time(at),
            instance_id,
            creature_guid,
            dance: false,
            phase_end: now + 90000,
            eruption: now + 15000,
            step: 0,
            fever: now + 30000,
            burn: now + 15000,
            port: now + 40000,
            second_port: u64::MAX,
            ported: Vec::new(),
            taunt: now + taunt_delay,
            close_door: true,
        }
    }

    fn phase(&mut self, now: u64, dance: bool) {
        self.dance = dance;
        self.phase_end = now + if dance { 45000 } else { 90000 };
        self.step = 0;
        self.eruption = now + if dance { 4000 } else { 10000 };
        self.fever = now + 5000;
        self.burn = self.eruption;
        self.port = now + 18000;
        self.second_port = now + 48000;
        self.ported.clear();
        self.close_door = false;
    }

    fn after_eruption(&mut self, now: u64, success: bool) {
        if success {
            self.step = (self.step + 1) % 6;
        }
        self.eruption = now + if self.dance { 3000 } else { 10000 };
    }

    fn safe(&self) -> usize {
        [0, 1, 2, 3, 2, 1][usize::from(self.step)]
    }

    fn next(&self) -> u64 {
        let due = self.phase_end.min(self.eruption).min(self.taunt);
        if self.dance {
            due
        } else {
            due.min(self.fever).min(self.burn).min(self.port)
        }
    }

    fn schedule(mut self, ctx: &ReducerContext) {
        self.scheduled_id = 0;
        self.scheduled_at = time::schedule_time(
            ctx,
            Timestamp::from_micros_since_unix_epoch((self.next() * 1000) as i64),
        );
        ctx.db.game_heigan_timer().insert(self);
    }
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    frostwyrm_lair::clear(ctx, instance);
    kel_thuzad::clear(ctx, instance);
    gothik::clear(ctx, instance);
    horsemen::clear(ctx, instance);
    patchwerk::clear(ctx, instance);
    sapphiron::clear(ctx, instance);
    clear_heigan(ctx, instance);
}

fn clear_heigan(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_heigan_timer().instance_id().delete(instance);
}

fn suspend_attacks(ctx: &ReducerContext, guid: u64, suspended: bool) {
    mobility::change_state(ctx, guid, |s| {
        s.set_encounter_melee(!suspended);
        s.react_state = if suspended { 0 } else { 2 };
    });
    eventai::movement::apply(
        ctx,
        guid,
        eventai::current_definition_revision(ctx, guid),
        MovementOperation::SetCombatMovement(MovementSwitch {
            enabled: !suspended,
        }),
    );
}

fn posture(ctx: &ReducerContext, guid: u64, dance: bool) {
    suspend_attacks(ctx, guid, dance);
    if !dance {
        spell::interrupt_cast(ctx, guid);
        spell::strip_spell_auras(ctx, guid, &[CLOUD]);
    }
}

pub(crate) fn evade(ctx: &ReducerContext, boss: &WorldEntity) {
    if boss.entry == sapphiron::ENTRY && boss.map_id == MAP {
        sapphiron::combat(ctx, boss, false);
    }
    if boss.entry == gothik::ENTRY && boss.map_id == MAP && boss.instance_id != 0 {
        gothik::reset(ctx, boss);
    }
    if boss.entry == HEIGAN_ENTRY && boss.map_id == MAP && boss.instance_id != 0 {
        clear_heigan(ctx, boss.instance_id);
        posture(ctx, boss.guid, false);
    }
}

pub(super) fn combat(ctx: &ReducerContext, boss: &WorldEntity, engaged: bool) {
    let instance = boss.instance_id;
    if instance == 0 || !crate::instance::run_is_live(ctx, instance, MAP) {
        return;
    }
    let state = get_encounter_state(ctx, instance, HEIGAN);
    if state == ENCOUNTER_DONE {
        return;
    }
    if !engaged {
        if state == ENCOUNTER_IN_PROGRESS {
            evade(ctx, boss);
            upsert_state_row(ctx, instance, HEIGAN, ENCOUNTER_FAILED, 0);
            set_object(ctx, boss, ENTRANCE, true);
        }
        return;
    }
    if state == ENCOUNTER_IN_PROGRESS {
        return;
    }
    upsert_state_row(ctx, instance, HEIGAN, ENCOUNTER_IN_PROGRESS, 0);
    HeiganTimer::pull(
        instance,
        boss.guid,
        time::now(ctx),
        20000 + ctx.random::<u64>() % 50001,
    )
    .schedule(ctx);
    eventai::start_zone_combat(ctx, boss.guid);
    dialogue::say_by_guid(ctx, boss.guid, 13041 + ctx.random::<u32>() % 3);
}

/// instance_naxxramas::WingsAreCleared checks every field before TYPE_SAPPHIRON.
pub(crate) fn wings_cleared(mut state: impl FnMut(u32) -> u8) -> bool {
    (0..13).all(|field| state(key(MAP, field)) == ENCOUNTER_DONE)
}

pub(super) fn died(ctx: &ReducerContext, boss: &WorldEntity, id: u32) {
    upsert_state_row(ctx, boss.instance_id, id, ENCOUNTER_DONE, 0);
    if !matches!(id, NOTH | HEIGAN) {
        return;
    }
    set_object(ctx, boss, ENTRANCE, true);
    if id == NOTH {
        set_object(ctx, boss, 181201, true);
    } else {
        dialogue::say_by_guid(ctx, boss.guid, dialogue::script(-1533118));
        clear_heigan(ctx, boss.instance_id);
        set_object(ctx, boss, 181241, true);
        set_object(ctx, boss, 181496, true);
    }
}

// naxxramas.h eyeStalkPossitions. All twenty points share the same height.
const STALKS: [[f32; 3]; 20] = [
    [2761.28, -3765.37, 1.24],
    [2770.17, -3782.11, 1.33],
    [2798.11, -3788.94, 2.35],
    [2797.91, -3776.86, 2.25],
    [2792.06, -3762.52, 2.9],
    [2789.87, -3752.15, 2.74],
    [2804.21, -3757.96, 3.9],
    [2821.16, -3759.75, 4.47],
    [2834.64, -3751.23, 4.27],
    [2843.54, -3768.08, 3.06],
    [2862.4, -3758.3, 4.8],
    [2877.8, -3762.46, 4.8],
    [2894.11, -3757.89, 4.56],
    [2895.25, -3779.5, 2.4],
    [2881.59, -3782.22, 2.79],
    [2867.2, -3778.21, 3.01],
    [2851.39, -3776.54, 2.69],
    [2846.16, -3789.13, 1.79],
    [2830.09, -3776.49, 0.94],
    [2813.34, -3780.97, 1.84],
];

fn cast(ctx: &ReducerContext, boss: &WorldEntity, spell_id: u32) -> bool {
    cast_at(ctx, boss, spell_id, boss.guid)
}

fn cast_at(ctx: &ReducerContext, boss: &WorldEntity, spell_id: u32, target: u64) -> bool {
    spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: boss.guid,
            caster_level: boss.level as u8,
            spell_id,
            mode: spell::CreatureSpellStartMode::Direct,
            target: spell::CreatureSpellTarget::Unit(target),
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::Living,
        },
    )
    .is_ok()
}

fn start_dance(ctx: &ReducerContext, boss: &mut WorldEntity) -> bool {
    let Some(to) = ctx
        .db
        .game_spell_target_position()
        .spell_id()
        .find(TELEPORT)
        .filter(|to| to.map_id == MAP)
    else {
        return false;
    };
    if spell::cast_triggered(ctx, boss.guid, TELEPORT, boss.level as u8, boss.guid).is_err() {
        return false;
    }
    // The generic teleport effect moves players only. Park the creature on the same DB point.
    let Some(mut current) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(boss.guid)
        .filter(|u| !u.dead)
    else {
        return false;
    };
    posture(ctx, boss.guid, true);
    crate::combat::stop_attack_for(ctx, boss.guid);
    current.target_guid = 0;
    current.leg_ends_ms = 0;
    current
        .place(to.x, to.y, to.z, crate::world::MoveClock::Unchanged)
        .unexplored();
    *boss = current.update(ctx);
    leg::park(ctx, boss);
    cast(ctx, boss, CLOUD);
    for [x, y, angle] in STALKS {
        if let Some(wave) = summon(ctx, boss, [x, y, 275.08], angle, 45000) {
            let _ = spell::cast_triggered(ctx, wave.guid, 30243, wave.level as u8, wave.guid);
        }
    }
    dialogue::say_by_guid(ctx, boss.guid, 13049);
    true
}

fn port_players(ctx: &ReducerContext, boss: &WorldEntity, ported: &mut Vec<u64>) {
    let mut players: Vec<_> = crate::threat::ranked(ctx, boss.guid)
        .into_iter()
        .skip(1)
        .map(|(guid, _)| guid)
        .filter(|guid| {
            !ported.contains(guid)
                && ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(*guid)
                    .is_some_and(|u| u.is_player())
        })
        .collect();
    for _ in 0..players.len().min(3) {
        let guid = players.swap_remove(ctx.random::<u32>() as usize % players.len());
        let pose = [2917.43, -3769.18, 273.62, std::f32::consts::PI];
        if crate::world::leap(ctx, guid, MAP, boss.instance_id, pose).is_ok() {
            ported.push(guid);
        }
    }
}

fn mana_user_in_range(ctx: &ReducerContext, boss: &WorldEntity) -> bool {
    crate::threat::ranked(ctx, boss.guid)
        .into_iter()
        .any(|(guid, _)| {
            ctx.db
                .game_world_entity()
                .guid()
                .find(guid)
                .is_some_and(|unit| {
                    unit.is_player()
                        && unit.power_type() == lyracore_shared::packing::power_type::MANA
                        && crate::world::distance_sq(ctx, boss, &unit) < 28.0 * 28.0
                })
        })
}

#[reducer]
pub fn advance_heigan(ctx: &ReducerContext, timer: HeiganTimer) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let mut timer = timer;
    if !ctx
        .db
        .game_heigan_timer()
        .scheduled_id()
        .delete(timer.scheduled_id)
        || !crate::instance::run_is_live(ctx, timer.instance_id, MAP)
        || get_encounter_state(ctx, timer.instance_id, HEIGAN) != ENCOUNTER_IN_PROGRESS
    {
        return;
    }
    let Some(mut boss) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(timer.creature_guid)
        .filter(|u| {
            !u.dead
                && u.entry == HEIGAN_ENTRY
                && u.map_id == MAP
                && u.instance_id == timer.instance_id
        })
    else {
        return;
    };
    if !crate::combat::is_engaged(ctx, boss.guid)
        || (timer.dance && crate::threat::ranked(ctx, boss.guid).is_empty())
    {
        combat(ctx, &boss, false);
        return;
    }
    let now = time::now_ms(ctx);
    if now >= timer.phase_end {
        if timer.dance {
            posture(ctx, boss.guid, false);
            timer.phase(now, false);
            crate::creatures::cycle::reselect_victim(ctx, boss.guid);
        } else if start_dance(ctx, &mut boss) {
            timer.phase(now, true);
        } else {
            // A failed teleport consumes the event without stopping ground combat.
            timer.phase_end = u64::MAX;
        }
    }
    if now >= timer.eruption {
        let success = erupt(ctx, &boss, timer.safe(), timer.dance);
        timer.after_eruption(now, success);
        if timer.close_door {
            set_object(ctx, &boss, ENTRANCE, false);
            timer.close_door = false;
        }
    }
    if !timer.dance {
        if now >= timer.fever {
            cast(ctx, &boss, 29998);
            timer.fever = now + 20000 + ctx.random::<u64>() % 5001;
        }
        if now >= timer.burn {
            let success = mana_user_in_range(ctx, &boss) && cast(ctx, &boss, 29310);
            timer.burn = now + if success { 3000 } else { 1000 };
        }
        if now >= timer.port {
            port_players(ctx, &boss, &mut timer.ported);
            timer.port = std::mem::replace(&mut timer.second_port, u64::MAX);
        }
    }
    if now >= timer.taunt {
        let line = [13046, 13047, 13048, 13050][ctx.random::<u32>() as usize % 4];
        dialogue::say_by_guid(ctx, boss.guid, line);
        timer.taunt = now + 20000 + ctx.random::<u64>() % 50001;
    }
    if get_encounter_state(ctx, timer.instance_id, HEIGAN) == ENCOUNTER_IN_PROGRESS {
        if crate::combat::is_engaged(ctx, boss.guid) {
            timer.schedule(ctx);
        } else {
            combat(ctx, &boss, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_grobbulus_spraying_a_player_places_a_slime_at_the_hit_point() {
        let at = crate::world::Position {
            x: 10.0,
            y: -11.0,
            z: 12.0,
            orientation: 0.7,
        };
        assert!(fallout_slime(15931, false, at).is_none());
        assert!(fallout_slime(16290, true, at).is_none());
        let slime = fallout_slime(15931, true, at).unwrap();
        assert_eq!((slime.x, slime.y, slime.z), at.point());
        assert_eq!(slime.lifetime_ms, 10000);
        assert_eq!(slime.despawn, mobility::SummonDespawn::TimedOutOfCombat);
    }

    #[test]
    fn heigan_sweeps_both_ways_and_restarts_at_each_phase_change() {
        let mut timer = HeiganTimer::pull(1, 42, Timestamp::from_micros_since_unix_epoch(0), 60000);
        assert_eq!(timer.next(), 15000);
        assert_eq!(
            (timer.fever, timer.port, timer.phase_end),
            (30000, 40000, 90000)
        );
        for (index, expected) in [0, 1, 2, 3, 2, 1, 0, 1].into_iter().enumerate() {
            assert_eq!(timer.safe(), expected);
            let hot: Vec<_> = erupting_sections(timer.safe()).collect();
            assert_eq!(hot.len(), 3);
            assert!(!hot.contains(&expected));
            assert_eq!(timer.eruption, 15000 + index as u64 * 10000);
            timer.after_eruption(timer.eruption, true);
        }
        timer.taunt = 125000;
        timer.ported.push(13);
        timer.phase(90000, true);
        assert!(timer.ported.is_empty());
        assert_eq!((timer.next(), timer.phase_end), (94000, 135000));
        assert_eq!(timer.safe(), 0);
        timer.after_eruption(94000, false);
        assert_eq!((timer.next(), timer.safe()), (97000, 0));
        timer.after_eruption(97000, true);
        assert_eq!((timer.next(), timer.safe()), (100000, 1));
        timer.taunt = 155000;
        timer.phase(135000, false);
        assert_eq!((timer.next(), timer.safe()), (140000, 0));
        assert_eq!(
            (timer.eruption, timer.burn, timer.phase_end),
            (145000, 145000, 225000)
        );
        assert_eq!(
            (timer.port, timer.second_port, timer.taunt),
            (153000, 183000, 155000)
        );
        assert!(!timer.close_door);
    }

    #[test]
    fn heigan_fissures_use_the_original_spawn_to_exclude_duplicates_and_split_extra_tiles() {
        for (area, entries) in [
            (0, &[181517, 181524, 181678][..]),
            (1, &[181510, 181516, 181525, 181531, 181533, 181676]),
            (2, &[181532, 181534, 181544, 181677]),
            (3, &[181545, 181552]),
        ] {
            for &entry in entries {
                assert_eq!(section(entry, 1), Some(area));
            }
        }
        assert_eq!(section(181549, 533119), None);
        assert_eq!(section(181552, 533123), None);
        assert_eq!(section(181695, 13562), None);
        assert_eq!(section(181695, 533186), None);
        assert_eq!(section(181695, 533185), Some(2));
        assert_eq!(section(181695, 533196), Some(2));
        assert_eq!(section(181695, 533198), Some(2));
        assert_eq!(
            (533181..=533200)
                .filter(|&id| section(181695, id) == Some(3))
                .count(),
            16
        );
        assert_eq!(section(181553, 1), None);
    }
}
