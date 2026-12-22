//! Gerenzo's Orders, vMaNGOS stonetalon_mountains.cpp (npc_piznik).
use super::{
    eventai::{
        self,
        mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
        HomePose, HomePosition, MovementOperation, RelayFlagOperation,
    },
    leg::ScriptedMove,
    presentation::{apply_relay_faction, apply_relay_unit_flags, restore_faction},
    CreatureReactState, SummonLocation, TickScope,
};
use crate::{combat, game_world_entity, quest, time, WorldEntity};
use lyracore_shared::constants::unit_flags::{IMMUNE_TO_NPC, PVP};
use spacetimedb::{table, ReducerContext, Table};

pub(crate) const PIZNIK: u32 = 4276;
const QUEST: u32 = 1090;
const MAP: u32 = 1;
const WAVES: [&[u32]; 3] = [&[3998, 4001], &[3998, 4001, 3998], &[3998, 4001, 4003]];
const POSITIONS: [(f32, f32, f32, f32); 3] = [
    (935.693, -262.0789, -2.1552, 0.5),
    (931.6735, -261.3967, -2.0203, 6.5),
    (930.4216, -266.4603, -1.6689, 0.5),
];

#[table(
    accessor = game_piznik_defense,
    name = "volatile_game_piznik_defense",
    index(accessor = by_last_tick, btree(columns = [last_ms])),
)]
pub struct PiznikDefense {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub player: u64,
    pub last_ms: u64,
    pub elapsed_ms: u64,
    pub waves: u8,
}
crate::outside_table_catalog!(game_piznik_defense);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_piznik_defense().creature_guid().delete(guid);
}

pub(super) fn spawn(ctx: &ReducerContext, guid: u64) {
    forget(ctx, guid);
    let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_NPC, RelayFlagOperation::Add);
}

pub(crate) fn accept(ctx: &ReducerContext, guid: u64, player: u64, quest: u32) {
    let rows = ctx.db.game_piznik_defense();
    if quest != QUEST || rows.creature_guid().find(guid).is_some() {
        return;
    }
    let Some(mut unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.map_id == MAP && u.entry == PIZNIK && !u.dead)
    else {
        return;
    };
    rows.insert(PiznikDefense::new(
        guid,
        unit.instance_id,
        player,
        time::now_ms(ctx),
    ));
    unit.unit_flags |= PVP;
    unit.update(ctx);
    let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
    let _ = apply_relay_faction(ctx, guid, 495, false);
    // AttackStart is suppressed throughout the defense.
    let _ = mobility::set_react_state(ctx, guid, CreatureReactState::Passive);
}

fn player_present(ctx: &ReducerContext, player: u64, instance: u64) -> bool {
    ctx.db
        .game_world_entity()
        .guid()
        .find(player)
        .is_some_and(|u| u.is_player() && crate::helpers::in_same_partition(&u, MAP, instance))
}

pub(super) fn died(ctx: &ReducerContext, guid: u64, instance: u64) {
    if let Some(row) = ctx.db.game_piznik_defense().creature_guid().find(guid) {
        forget(ctx, guid);
        if row.instance_id == instance && player_present(ctx, row.player, instance) {
            quest::fail_incomplete(ctx, row.player, QUEST);
        }
    }
}

fn summon(ctx: &ReducerContext, unit: &WorldEntity, wave: &[u32]) {
    for (&entry, (x, y, z, orientation)) in wave.iter().zip(POSITIONS) {
        let location = SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 120_000,
            despawn: SummonDespawn::TimedOrCorpse,
        };
        let guid = match super::place_temporary_summon(ctx, unit, entry, location) {
            Ok(guid) => guid,
            Err(error) => {
                spacetimedb::log::warn!("Piznik could not summon {entry}: {error}");
                continue;
            }
        };
        let home = HomePose {
            x: 959.931_34_f32.to_bits(),
            y: (-261.39_f32).to_bits(),
            z: (-5.746_59_f32).to_bits(),
            facing: 5.32_f32.to_bits(),
        };
        eventai::movement::apply(
            ctx,
            guid,
            super::current_definition_revision(ctx, guid),
            MovementOperation::SetHome(HomePosition::Provided(home)),
        );
        let movement = ScriptedMove {
            to: (959.93, -261.39, -5.75),
            run: false,
            travel_ms: 0,
            pathfinding: true,
            inform_point: Some(2),
        };
        if let Err(error) = movement.start(ctx, guid) {
            spacetimedb::log::warn!("Piznik attacker {guid} could not approach: {error}");
        }
    }
}

// Normal proximity sensing considers characters and their controlled units.
// An uninterrupted patrol reaching the mine also notices its NPC defender.
pub(super) fn arrived(ctx: &ReducerContext, attacker: &WorldEntity, point: u32) {
    if point != 2
        || !matches!(attacker.entry, 3998 | 4001 | 4003)
        || attacker.dead
        || attacker.in_combat()
    {
        return;
    }
    let Some(origin) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(attacker.guid)
    else {
        return;
    };
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(origin.summoner_guid)
        .filter(|u| {
            u.entry == PIZNIK
                && !u.dead
                && u.unit_flags & IMMUNE_TO_NPC == 0
                && crate::helpers::in_same_partition(u, attacker.map_id, attacker.instance_id)
                && combat::is_hostile_target(ctx, attacker, u)
        })
    else {
        return;
    };
    if combat::arm_creature_engagement(ctx, attacker.guid, unit.guid, false) {
        combat::engage_passive_creature(ctx, unit.guid, attacker.guid);
    }
}

impl PiznikDefense {
    fn new(creature_guid: u64, instance_id: u64, player: u64, last_ms: u64) -> Self {
        Self {
            creature_guid,
            instance_id,
            player,
            last_ms,
            elapsed_ms: 0,
            waves: 0,
        }
    }

    // UpdateAI checks all strict thresholds before adding the current idle diff.
    fn advance(&mut self, now: u64, fighting: bool) -> (std::ops::Range<usize>, bool) {
        let diff = now.saturating_sub(self.last_ms);
        self.last_ms = now;
        let first = self.waves;
        if fighting {
            return (0..0, false);
        }
        while self.waves < 3
            && (self.waves == 0 || self.elapsed_ms > u64::from(self.waves) * 60_000)
        {
            self.waves += 1;
        }
        let finished = self.elapsed_ms > 180_000;
        self.elapsed_ms += diff;
        (usize::from(first)..usize::from(self.waves), finished)
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_piznik_defense();
    let due: Vec<_> = rows
        .by_last_tick()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid).filter(|u| {
            u.entry == PIZNIK
                && !u.dead
                && crate::helpers::in_same_partition(u, MAP, row.instance_id)
        }) else {
            forget(ctx, guid);
            continue;
        };
        let (waves, finished) = row.advance(now, combat::is_engaged(ctx, guid));
        for wave in &WAVES[waves] {
            summon(ctx, &unit, wave);
        }
        if !finished {
            rows.creature_guid().update(row);
            continue;
        }
        forget(ctx, guid);
        if player_present(ctx, row.player, row.instance_id) {
            quest::group_event_happened(ctx, row.player, &unit, QUEST);
        }
        // Only respawn restores NPC immunity.
        unit.unit_flags &= !PVP;
        unit.update(ctx);
        restore_faction(ctx, guid);
        let _ = mobility::set_react_state(ctx, guid, CreatureReactState::Aggressive);
    }
}

#[test]
fn piznik_counts_only_idle_updates_and_checks_strict_deadlines_before_the_diff() {
    let mut defense = PiznikDefense::new(7, 0, 9, 0);
    assert_eq!(defense.advance(10_000, true), (0..0, false));
    assert_eq!(defense.advance(70_000, false), (0..1, false));
    assert_eq!(defense.advance(70_001, false), (1..1, false));
    assert_eq!(defense.advance(170_001, true), (0..0, false));
    assert_eq!(defense.advance(230_000, false), (1..2, false));
    assert_eq!(defense.advance(230_001, false), (2..2, false));
    assert_eq!(defense.advance(290_000, false), (2..3, false));
    assert_eq!(defense.advance(290_001, false), (3..3, false));
    assert_eq!(defense.advance(390_001, true), (0..0, false));
    assert_eq!(defense.advance(390_002, false), (3..3, true));
}

#[test]
fn piznik_catches_up_the_remaining_patrols_once_in_order() {
    let mut defense = PiznikDefense::new(7, 0, 9, 0);
    let (first, _) = defense.advance(150_000, false);
    assert_eq!(&WAVES[first], &[&[3998, 4001][..]]);
    let (remaining, finished) = defense.advance(150_001, false);
    assert!(!finished);
    assert_eq!(
        &WAVES[remaining],
        &[&[3998, 4001, 3998][..], &[3998, 4001, 4003][..]]
    );
    assert_eq!(defense.advance(150_002, false), (3..3, false));
}
