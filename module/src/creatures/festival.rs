//! Lunar Festival launchers. Each summon owns one display, with offsets from the
//! original launcher even when an earlier effect moves its caster.
use super::eventai::mobility::game_creature_ai_summon_origin;
use crate::{game_world_entity, world::MoveClock};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

const ELUNE: u32 = 15918;

type Offset = [f32; 3];
const SINGLE: &[Offset] = &[[0., 0., 3.]];
const CLUSTER: &[Offset] = &[
    [0., 0., 8.],
    [3.5, -1., 5.],
    [0., 2., 5.],
    [0., 0., 2.],
    [-3.5, -1., 5.],
];
const LARGE: &[Offset] = &[
    [0., 0., 3.],
    [0., 3., 7.5],
    [5.25, -1.5, 7.5],
    [-5.25, -1.5, 7.5],
    [0., 0., 12.],
];

// NPC and spell IDs from npcs_special.cpp. The small white and yellow variants
// are reversed in creature_template relative to spell_template.
fn display(entry: u32) -> Option<(&'static [Offset], &'static [u32])> {
    Some(match entry {
        15872 => (CLUSTER, &[26357, 26303, 26302, 26300, 26301]),
        15873 => (CLUSTER, &[26360, 26308, 26307, 26306, 26305]),
        15874 => (CLUSTER, &[26358, 26312, 26311, 26310, 26309]),
        15875 => (CLUSTER, &[26359, 26316, 26315, 26314, 26313]),
        15876 => (CLUSTER, &[26361, 26320, 26319, 26318, 26317]),
        15877 => (CLUSTER, &[26362, 26324, 26323, 26322, 26321]),
        15879 => (SINGLE, &[26344]),
        15880 => (SINGLE, &[26345]),
        15881 => (SINGLE, &[26346]),
        15882 => (SINGLE, &[26347]),
        15883 => (SINGLE, &[26349]),
        15884 => (SINGLE, &[26348]),
        15885 => (SINGLE, &[26351]),
        15886 => (SINGLE, &[26352]),
        15887 => (SINGLE, &[26353]),
        15888 => (SINGLE, &[26354]),
        15889 => (SINGLE, &[26355]),
        15890 => (SINGLE, &[26356]),
        15911 => (LARGE, &[26487, 26486, 26485, 26484, 26483]),
        15912 => (LARGE, &[26495, 26494, 26493, 26492, 26491]),
        15913 => (LARGE, &[26500, 26499, 26498, 26497, 26496]),
        15914 => (LARGE, &[26505, 26504, 26503, 26502, 26501]),
        15915 => (LARGE, &[26510, 26509, 26508, 26507, 26506]),
        15916 => (LARGE, &[26515, 26514, 26513, 26512, 26511]),
        ELUNE => (LARGE, &[26487, 26509, 26508, 26484, 26483]),
        _ => return None,
    })
}

pub(super) fn on_spawn(ctx: &ReducerContext, guid: u64, entry: u32) {
    if display(entry).is_some() {
        schedule(ctx, guid, true);
    }
}

fn delay_us(first_update: bool) -> i64 {
    if first_update {
        50_000
    } else {
        3_000_000
    }
}

fn schedule(ctx: &ReducerContext, guid: u64, first_update: bool) {
    let at = crate::time::now(ctx) + TimeDuration::from_micros(delay_us(first_update));
    ctx.db.game_lunar_fortune().insert(LunarFortune {
        id: 0,
        scheduled_at: crate::time::schedule_time(ctx, at),
        creature_guid: guid,
        life: super::current_life_seq(ctx, guid),
        first_update,
    });
}

fn fire(ctx: &ReducerContext, guid: u64, entry: u32) {
    let Some((offsets, spells)) = display(entry) else {
        return;
    };
    let units = ctx.db.game_world_entity();
    let Some(origin) = units.guid().find(guid).filter(|unit| !unit.dead) else {
        return;
    };
    let pose = crate::world::position(ctx, &origin);
    for (&[dx, dy, dz], &spell) in offsets.iter().zip(spells) {
        let Some(mut unit) = units.guid().find(guid).filter(|unit| !unit.dead) else {
            return;
        };
        unit.place(pose.x + dx, pose.y + dy, pose.z + dz, MoveClock::Unchanged)
            .unexplored();
        unit.turn(0.);
        let unit = unit.update(ctx);
        super::leg::park_facing(ctx, &unit, 0.);
        cast(ctx, &unit, spell);
    }
    if entry == ELUNE {
        schedule(ctx, guid, false);
    }
    if let Some(owner) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(guid)
        .and_then(|row| units.guid().find(row.summoner_guid))
        .filter(|unit| unit.is_player())
    {
        crate::quest::on_creature_killed(
            ctx,
            owner.guid,
            if spells.len() == 1 { 15893 } else { 15894 },
        );
    }
    // The launcher checks range after the final display teleport.
    if let Some(firework) = units.guid().find(guid) {
        launch(ctx, &firework);
    }
}

fn cast(ctx: &ReducerContext, unit: &crate::WorldEntity, spell: u32) {
    if let Err(error) =
        crate::spell::cast_triggered(ctx, unit.guid, spell, unit.level as u8, unit.guid)
    {
        spacetimedb::log::warn!("festival spell {spell} failed: {error}");
    }
}

#[table(
    accessor = game_lunar_fortune,
    name = "volatile_game_lunar_fortune",
    scheduled(grant_lunar_fortune),
)]
pub struct LunarFortune {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub creature_guid: u64,
    pub life: u64,
    #[default(false)]
    pub first_update: bool,
}

#[reducer]
pub fn grant_lunar_fortune(ctx: &ReducerContext, row: LunarFortune) {
    if !crate::time::scheduler_authorized(ctx)
        || super::current_life_seq(ctx, row.creature_guid) != row.life
    {
        return;
    }
    if let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.creature_guid)
        .filter(|unit| !unit.dead)
    {
        if row.first_update {
            fire(ctx, unit.guid, unit.entry);
        } else if unit.entry == ELUNE {
            cast(ctx, &unit, 26522);
        }
    }
}

const OMEN: u32 = 15467;
const LAUNCHER: u32 = 180874;
pub(crate) const MINIONS: u32 = 43;
const HOME: (f32, f32, f32) = (7542.5, -2870.67, 459.498);

// boss_omen.cpp shares one counter across launchers. Launches during the
// cooldown count, even while the previous corpse still holds the event open.
#[table(accessor = game_omen, name = "volatile_game_omen")]
#[derive(Default)]
pub struct Omen {
    #[primary_key]
    pub event_entry: u32,
    pub launches: u8,
    pub minions: bool,
    pub creature_guid: u64,
    pub respawn_after: u64,
}

impl Omen {
    fn launch(&mut self, now: u64) -> bool {
        if self.creature_guid != 0 && self.respawn_after == 0 {
            return false;
        }
        self.launches = self.launches.wrapping_add(1);
        self.minions |= self.launches >= 3;
        self.launches >= 20 && now > self.respawn_after
    }

    fn summoned(&mut self, guid: u64) {
        self.launches = 0;
        self.creature_guid = guid;
        self.respawn_after = 0;
    }

    fn removed(&mut self, guid: u64) -> bool {
        if self.creature_guid != guid {
            return false;
        }
        self.creature_guid = 0;
        self.minions = false;
        true
    }
}

pub(crate) fn minions_active(ctx: &ReducerContext) -> bool {
    ctx.db
        .game_omen()
        .event_entry()
        .find(MINIONS)
        .is_some_and(|row| row.minions)
}

fn launch(ctx: &ReducerContext, firework: &crate::WorldEntity) {
    use crate::game_gameobject;
    let range = 5.0 + 0.389 + crate::combat::reach::bounding_radius(ctx, firework);
    let pose = crate::world::position(ctx, firework);
    let nearby = ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((LAUNCHER, firework.map_id, firework.instance_id))
        .any(|go| {
            !go.despawned
                && (go.x - pose.x).powi(2) + (go.y - pose.y).powi(2) + (go.z - pose.z).powi(2)
                    < range * range
        });
    if !nearby {
        return;
    }

    let table = ctx.db.game_omen();
    let existing = table.event_entry().find(MINIONS);
    let first_launch = existing.is_none();
    let mut state = existing.unwrap_or(Omen {
        event_entry: MINIONS,
        ..Omen::default()
    });
    let was_active = state.minions;
    let summon = state.launch(crate::time::now_secs(ctx));
    let start_minions = !was_active && state.minions;
    if first_launch {
        table.insert(state);
    } else {
        table.event_entry().update(state);
    }
    if start_minions {
        crate::game_events::reconcile(ctx);
    }
    if !summon {
        return;
    }

    let location = super::SummonLocation {
        x: 7560.01,
        y: -2838.36,
        z: 449.575,
        orientation: 4.01426,
        lifetime_ms: 7_200_000,
        despawn: super::eventai::mobility::SummonDespawn::TimedCombatOrDead,
    };
    match super::place_temporary_summon(ctx, firework, OMEN, location) {
        Ok(guid) => {
            if let Some(mut state) = table.event_entry().find(MINIONS) {
                state.summoned(guid);
                table.event_entry().update(state);
            }
            emerge(ctx, guid);
        }
        Err(error) => spacetimedb::log::warn!("Omen summon failed: {error}"),
    }
}

#[table(
    accessor = game_omen_entrance,
    name = "volatile_game_omen_entrance",
    scheduled(omen_entrance),
)]
pub struct OmenEntrance {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub creature_guid: u64,
    pub life: u64,
    pub play_sounds: bool,
}

fn emerge(ctx: &ReducerContext, guid: u64) {
    use super::eventai::{movement, HomePose, HomePosition, MovementOperation};
    movement::apply(
        ctx,
        guid,
        super::current_definition_revision(ctx, guid),
        MovementOperation::SetHome(HomePosition::Provided(HomePose {
            x: HOME.0.to_bits(),
            y: HOME.1.to_bits(),
            z: HOME.2.to_bits(),
            facing: 1.13905f32.to_bits(),
        })),
    );
    let life = super::current_life_seq(ctx, guid);
    for (delay, play_sounds) in [(800_000, true), (4_000_000, false)] {
        let at = crate::time::now(ctx) + TimeDuration::from_micros(delay);
        ctx.db.game_omen_entrance().insert(OmenEntrance {
            id: 0,
            scheduled_at: crate::time::schedule_time(ctx, at),
            creature_guid: guid,
            life,
            play_sounds,
        });
    }
}

#[reducer]
pub fn omen_entrance(ctx: &ReducerContext, row: OmenEntrance) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    use super::eventai::{
        movement, DefaultMovement, IdleMovementIntent, MovementOperation, RandomMovementIntent,
        SoundPlayback,
    };
    let guid = row.creature_guid;
    if super::current_life_seq(ctx, guid) != row.life {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|unit| unit.entry == OMEN && !unit.dead)
    else {
        return;
    };
    if row.play_sounds {
        for sound in [1097, 8460] {
            crate::native::chat::script_sound(ctx, guid, sound, SoundPlayback::Distance(None));
        }
        return;
    }
    movement::apply(
        ctx,
        guid,
        super::current_definition_revision(ctx, guid),
        MovementOperation::SetDefault(DefaultMovement {
            idle: IdleMovementIntent::RandomAroundHomePosition(RandomMovementIntent {
                radius_yd: 10,
            }),
            always_replace: true,
        }),
    );
    if !crate::combat::is_engaged(ctx, guid) {
        arrived(ctx, &unit, 0);
    }
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &crate::WorldEntity, point: u32) {
    if unit.entry != OMEN || unit.dead {
        return;
    }
    let to = match point {
        0 => (7553.95, -2848.48, 454.56),
        1 => (7549.98, -2855.14, 456.968),
        2 => HOME,
        _ => return,
    };
    let leg = super::leg::ScriptedMove {
        to,
        run: true,
        travel_ms: 0,
        pathfinding: point != 0,
        inform_point: Some(point + 1),
    };
    if let Err(error) = leg.start(ctx, unit.guid) {
        spacetimedb::log::warn!("Omen movement failed: {error}");
    }
}

pub(crate) fn spell_hit(ctx: &ReducerContext, target: &crate::WorldEntity, spell: u32) {
    if target.entry == OMEN && spell == 26374 && !target.dead {
        cast(ctx, target, 26544);
    }
}

pub(crate) fn died(ctx: &ReducerContext, entry: u32, guid: u64) {
    use crate::spell::{
        CreatureSpellCasterAdmission, CreatureSpellStart, CreatureSpellStartMode,
        CreatureSpellTarget,
    };
    if entry != OMEN {
        return;
    }
    let table = ctx.db.game_omen();
    if let Some(mut state) = table
        .event_entry()
        .find(MINIONS)
        .filter(|row| row.creature_guid == guid)
    {
        state.respawn_after = crate::time::now_secs(ctx) + 15 * 60;
        table.event_entry().update(state);
    }
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if let Err(error) = crate::spell::start_creature_spell(
        ctx,
        CreatureSpellStart {
            caster_guid: guid,
            caster_level: unit.level as u8,
            spell_id: 26392,
            mode: CreatureSpellStartMode::Direct,
            target: CreatureSpellTarget::Unit(guid),
            interrupt_previous: false,
            admission: CreatureSpellCasterAdmission::DeadCreatureCallback,
        },
    ) {
        spacetimedb::log::warn!("Omen's Moonlight failed: {error}");
    }
    if let Err(error) = super::eventai::mobility::force_despawn(ctx, guid, 300_000) {
        spacetimedb::log::warn!("Omen removal failed: {error}");
    }
}

pub(crate) fn removed(ctx: &ReducerContext, guid: u64) {
    use lyracore_shared::guid::{creature, creature_spawn_id};
    if guid != creature(OMEN, creature_spawn_id(guid)) {
        return;
    }
    let table = ctx.db.game_omen();
    let Some(mut state) = table.event_entry().find(MINIONS) else {
        return;
    };
    if state.removed(guid) {
        table.event_entry().update(state);
        crate::game_events::reconcile(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omen_retries_failed_summons_and_counts_launches_during_cooldown() {
        let mut state = Omen::default();
        for n in 1..=21 {
            assert_eq!(state.launch(100), n >= 20);
            assert_eq!(state.minions, n >= 3);
        }
        state.summoned(7);
        assert!(!state.launch(101));
        assert_eq!(state.launches, 0);
        state.respawn_after = 1000;
        for _ in 0..20 {
            assert!(!state.launch(200));
        }
        assert!(state.removed(7));
        assert!(!state.minions);
        assert!(!state.launch(1000));
        assert!(state.minions);
        assert!(state.launch(1001));
        state.summoned(8);
        assert!(!state.removed(7));
        assert!(state.minions);
        assert_eq!(state.creature_guid, 8);
    }

    #[test]
    fn festival_displays_cover_the_twenty_five_summons_once() {
        // Pat's Splash Guy shares the binding but is absent from Fireworks.
        assert!(display(15140).is_none());
        let mut counts = [0; 3];
        let mut children = std::collections::BTreeSet::new();
        for entry in 15870..=15920 {
            let Some((offsets, spells)) = display(entry) else {
                continue;
            };
            assert_eq!(offsets.len(), spells.len());
            let group = match entry {
                15879..=15890 => 0,
                15872..=15877 => 1,
                15911..=15916 | ELUNE => 2,
                _ => panic!("unexpected festival NPC {entry}"),
            };
            assert_eq!(offsets, [SINGLE, CLUSTER, LARGE][group]);
            counts[group] += 1;
            children.extend(spells.iter().copied());
        }
        assert_eq!(counts, [12, 6, 7]);
        assert_eq!(children.len(), 72);
        assert_eq!(display(15883).unwrap().1, &[26349]);
        assert_eq!(display(15884).unwrap().1, &[26348]);
        assert_eq!(
            display(ELUNE).unwrap().1,
            &[26487, 26509, 26508, 26484, 26483]
        );
    }
}

#[test]
fn lunar_display_waits_one_update_before_starting_the_fortune_timer() {
    assert_eq!(delay_us(true), 50_000);
    assert_eq!(delay_us(false), 3_000_000);
}
