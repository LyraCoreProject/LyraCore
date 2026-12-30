//! ScriptedPetAI combat clocks from vmangos scripts/world/npcs_special.cpp.
//! The guardian cycle handles target acquisition, movement and melee.
mod ale;

use super::{eventai, pet, TickScope};
use crate::spell::{
    start_creature_spell, CreatureSpellCasterAdmission, CreatureSpellStart, CreatureSpellStartMode,
    CreatureSpellTarget,
};
use crate::{game_melee_attack, game_world_entity, spell, time, world, WorldEntity};
use lyracore_shared::packing::power_type;
use spacetimedb::{rand::Rng, table, ReducerContext, Table};
use std::ops::RangeInclusive;

const MANA_BURN: u32 = 15980;
const FLAME_BUFFET: u32 = 9658;
const FLAME_BREATH: u32 = 8873;
const BREATH_DELAY: RangeInclusive<u64> = 10_000..=60_000;

#[table(accessor = game_minion_casts, name = "volatile_game_minion_casts",
    index(accessor = by_last_tick, btree(columns = [last_ms])))]
pub struct MinionCasts {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub burn_ms: u64,
    pub buffet_ms: u64,
    pub breath_ms: u64,
    #[default(0u64)]
    pub next_ms: u64,
    #[default(0u64)]
    pub fury_ms: u64,
    #[default(None::<Mine>)]
    pub mine: Option<Mine>,
    #[default(0u64)]
    pub return_ms: u64,
}
crate::outside_table_catalog!(game_minion_casts);

impl MinionCasts {
    fn new(
        unit: &WorldEntity,
        now: u64,
        roll: impl FnOnce(RangeInclusive<u64>) -> u64,
    ) -> Option<Self> {
        let (burn_ms, buffet_ms, breath_ms, next_ms) = match unit.entry {
            9556 | 10656 => (roll(1_000..=2_500), 0, 0, 0),
            12473 => (0, 5_000, roll(BREATH_DELAY), 0),
            2675 => (0, 0, 0, 180_000),
            8776 | 10290 => (0, 0, 0, 1000),
            8836 => (0, 0, 0, roll(30_000..=80_000)),
            7527 | 14878 | 15429 => (0, 0, 0, 0),
            _ => return None,
        };
        Some(Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            last_ms: now,
            burn_ms,
            buffet_ms,
            breath_ms,
            next_ms,
            fury_ms: 0,
            mine: (unit.entry == 7527).then(|| Mine::new(now)),
            return_ms: 0,
        })
    }

    fn try_fury(&mut self, cast: impl FnOnce() -> bool) -> bool {
        if self.fury_ms != 0 || !cast() {
            return false;
        }
        // Strict timer < diff means equality still leaves Fury on cooldown.
        self.fury_ms = 25_001;
        true
    }

    fn search_due(&mut self, diff: u64) -> bool {
        if !due(&mut self.next_ms, diff) {
            return false;
        }
        self.next_ms = 2000;
        true
    }

    fn advance(
        &mut self,
        now: u64,
        entry: u32,
        victim: Option<&WorldEntity>,
        roll: impl FnOnce(RangeInclusive<u64>) -> u64,
        mut cast: impl FnMut(u32, u64) -> bool,
    ) {
        let diff = now - self.last_ms;
        self.last_ms = now;
        if entry == 2675 && self.next_ms != 0 {
            self.next_ms = self.next_ms.saturating_sub(diff);
            if self.next_ms == 0 {
                cast(4050, self.creature_guid);
            }
        }
        let Some(victim) = victim else { return };
        match entry {
            8776 if due(&mut self.next_ms, diff) && cast(9591, victim.guid) => self.next_ms = 2000,
            8836 => {
                if self.next_ms != u64::MAX
                    && due(&mut self.next_ms, diff)
                    && cast(23060, self.creature_guid)
                {
                    self.next_ms = u64::MAX;
                }
                self.fury_ms = self.fury_ms.saturating_sub(diff);
            }
            9556 | 10656 if due(&mut self.burn_ms, diff) => {
                if victim.power_type() == power_type::MANA {
                    cast(MANA_BURN, victim.guid);
                }
                // Even a non-mana victim or a refused cast consumes the attempt.
                self.burn_ms = roll(9_800..=15_200);
            }
            12473 => {
                if due(&mut self.buffet_ms, diff) && cast(FLAME_BUFFET, victim.guid) {
                    self.buffet_ms = 22_500;
                }
                if due(&mut self.breath_ms, diff) && cast(FLAME_BREATH, victim.guid) {
                    self.breath_ms = roll(BREATH_DELAY);
                }
            }
            _ => {}
        }
    }
}

// These scripts use timer < diff. On a refused dragonling cast the old
// remainder survives, which matters when consecutive tick lengths differ.
fn due(timer: &mut u64, diff: u64) -> bool {
    if *timer < diff {
        return true;
    }
    *timer -= diff;
    false
}

pub(super) fn prepare(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.owner_guid == 0 && unit.entry != 10290 {
        return;
    }
    if let Some(row) = MinionCasts::new(unit, time::now_ms(ctx), |range| ctx.rng().gen_range(range))
    {
        ctx.db.game_minion_casts().insert(row);
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_minion_casts().creature_guid().delete(guid);
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_minion_casts();
    let units = ctx.db.game_world_entity();
    let due: Vec<_> = rows
        .by_last_tick()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| !u.dead && (u.owner_guid != 0 || u.entry == 10290))
        else {
            forget(ctx, guid);
            continue;
        };
        if matches!(unit.entry, 7527 | 10290 | 14878 | 15429) {
            match unit.entry {
                7527 => mine_tick(
                    ctx,
                    &unit,
                    row.mine.get_or_insert_with(|| Mine::new(now)),
                    now,
                ),
                10290 => ooze_tick(ctx, &unit, &mut row, now),
                _ => ale::update(ctx, &unit, &mut row, now),
            }
            row.last_ms = now;
            if rows.creature_guid().find(guid).is_some() {
                rows.creature_guid().update(row);
            }
            continue;
        }
        let victim = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|attack| units.guid().find(attack.target_guid))
            .filter(|target| {
                units
                    .guid()
                    .find(unit.owner_guid)
                    .is_some_and(|owner| pet::is_valid_pet_target(ctx, &owner, guid, target))
            });
        row.advance(
            now,
            unit.entry,
            victim.as_ref(),
            |range| ctx.rng().gen_range(range),
            |spell_id, target| {
                if matches!(spell_id, 4050 | 23060) {
                    return spell::cast_triggered(ctx, guid, spell_id, unit.level as u8, target)
                        .is_ok();
                }
                direct(ctx, &unit, spell_id, target)
            },
        );
        if rows.creature_guid().find(guid).is_some() {
            rows.creature_guid().update(row);
        }
    }
}

pub(super) use ale::{arrived, drinking, spell_hit};

pub(crate) fn damage_taken(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != 8836 {
        return;
    }
    let rows = ctx.db.game_minion_casts();
    let Some(mut row) = rows.creature_guid().find(unit.guid) else {
        return;
    };
    if row.try_fury(|| {
        spell::cast_triggered(ctx, unit.guid, 13168, unit.level as u8, unit.guid).is_ok()
    }) {
        rows.creature_guid().update(row);
    }
}

#[derive(spacetimedb::SpacetimeType)]
pub struct Mine {
    armed_at: u64,
    expires_at: u64,
    fires_at: u64,
}
#[derive(Debug, PartialEq, Eq)]
enum Action {
    Wait,
    Fire,
    Remove,
}

impl Mine {
    fn new(now: u64) -> Self {
        Self {
            armed_at: now + 10_000,
            expires_at: now + 70_000,
            fires_at: 0,
        }
    }
    fn tick(&mut self, now: u64, nearby: impl FnOnce() -> bool) -> Action {
        if now > self.expires_at {
            return Action::Remove;
        }
        if self.fires_at != 0 {
            if now > self.fires_at {
                self.expires_at = now + 500;
                self.fires_at = u64::MAX;
                return Action::Fire;
            }
        } else if now > self.armed_at && nearby() {
            self.fires_at = now + 500;
        }
        Action::Wait
    }
}

fn mine_tick(ctx: &ReducerContext, unit: &WorldEntity, mine: &mut Mine, now: u64) {
    let action = mine.tick(now, || {
        let at = world::position(ctx, unit);
        crate::helpers::area_candidates(ctx, unit.map_id, unit.instance_id, at.x, at.y, 20.)
            .into_iter()
            .any(|other| {
                !other.dead
                    && other.guid != unit.guid
                    && other.guid != unit.owner_guid
                    && world::distance_sq(ctx, unit, &other)
                        < (5.0
                            + crate::combat::reach::bounding_radius(ctx, unit)
                            + crate::combat::reach::bounding_radius(ctx, &other))
                        .powi(2)
                    && crate::combat::is_hostile_target(ctx, &other, unit)
            })
    });
    match action {
        Action::Wait => {}
        Action::Fire => {
            direct(ctx, unit, 4043, unit.guid);
        }
        Action::Remove => super::despawn_creature_entity(ctx, unit.guid),
    }
}

fn direct(ctx: &ReducerContext, unit: &WorldEntity, spell_id: u32, target: u64) -> bool {
    start_creature_spell(
        ctx,
        CreatureSpellStart {
            caster_guid: unit.guid,
            caster_level: unit.level as u8,
            spell_id,
            mode: CreatureSpellStartMode::Direct,
            target: CreatureSpellTarget::Unit(target),
            interrupt_previous: false,
            admission: CreatureSpellCasterAdmission::Living,
        },
    )
    .is_ok()
}

fn primal_in_range(entry: u32, dead: bool, distance_sq: f32, radii: f32, range: f32) -> bool {
    entry == 6557 && !dead && distance_sq < (range + radii).powi(2)
}

fn nearest_primal(ctx: &ReducerContext, unit: &WorldEntity, range: f32) -> Option<WorldEntity> {
    let distance = |other: &WorldEntity| world::distance_sq(ctx, unit, other);
    let radius = crate::combat::reach::bounding_radius(ctx, unit);
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(6557u32)
        .filter(|u| {
            crate::helpers::in_same_partition(u, unit.map_id, unit.instance_id)
                && primal_in_range(
                    u.entry,
                    u.dead,
                    distance(u),
                    radius + crate::combat::reach::bounding_radius(ctx, u),
                    range,
                )
        })
        .min_by(|a, b| {
            distance(a)
                .total_cmp(&distance(b))
                .then(a.guid.cmp(&b.guid))
        })
}

fn ooze_tick(ctx: &ReducerContext, unit: &WorldEntity, row: &mut MinionCasts, now: u64) {
    use super::tick::game_creature_spline;
    if row.next_ms == u64::MAX {
        return;
    }
    if row.search_due(now - row.last_ms) {
        let Some(primal) = nearest_primal(ctx, unit, 30.) else {
            super::despawn_creature_entity(ctx, unit.guid);
            return;
        };
        eventai::movement::follow(
            ctx,
            unit.guid,
            &primal,
            eventai::FollowInstruction {
                offset_bits: 2f32.to_bits(),
                angle_bits: 0,
                random_angle: false,
            },
        );
    }
    // Follow legs have no numbered point. Only a settled follower can merge.
    if eventai::movement::script_follow(ctx, unit).is_some()
        && ctx
            .db
            .game_creature_spline()
            .guid()
            .find(unit.guid)
            .is_none()
    {
        if let Some(target) = nearest_primal(ctx, unit, 5.) {
            if direct(ctx, unit, 16032, target.guid) {
                row.next_ms = u64::MAX;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn minion(entry: u32) -> MinionCasts {
        let mut unit = WorldEntity::blank(1, 0, 0, [0.; 4]);
        unit.entry = entry;
        MinionCasts::new(&unit, 0, |range| {
            assert_eq!(range, 30_000..=80_000);
            *range.start()
        })
        .unwrap()
    }

    #[test]
    fn sheep_detonates_once_at_three_minutes_even_without_a_victim() {
        let mut row = minion(2675);
        let mut casts = vec![];
        for now in [179_999, 180_000, 180_001] {
            row.advance(
                now,
                2675,
                None,
                |_| panic!(),
                |id, target| {
                    casts.push((now, id, target));
                    true
                },
            );
        }
        assert_eq!(casts, [(180_000, 4050, 1)]);
    }

    #[test]
    fn mine_latches_the_first_hostile_after_arming_and_expires_even_without_one() {
        let mut mine = Mine::new(0);
        assert_eq!(mine.tick(10_000, || panic!()), Action::Wait);
        assert_eq!(mine.tick(10_001, || true), Action::Wait);
        assert_eq!(mine.tick(10_501, || panic!()), Action::Wait);
        assert_eq!(mine.tick(10_502, || panic!()), Action::Fire);
        assert_eq!(mine.tick(11_002, || panic!()), Action::Wait);
        assert_eq!(mine.tick(11_003, || panic!()), Action::Remove);
        let mut idle = Mine::new(0);
        assert_eq!(idle.tick(70_000, || false), Action::Wait);
        assert_eq!(idle.tick(70_001, || panic!()), Action::Remove);
    }

    #[test]
    fn whelp_retries_refused_spit_and_waits_two_seconds_after_success() {
        let mut row = minion(8776);
        let victim = WorldEntity::blank(9, 0, 0, [0.; 4]);
        let mut casts = vec![];
        for now in [1000, 1001, 1002, 3002, 3003] {
            row.advance(
                now,
                8776,
                Some(&victim),
                |_| panic!(),
                |id, target| {
                    casts.push((now, id, target));
                    now != 1001
                },
            );
        }
        assert_eq!(casts, [(1001, 9591, 9), (1002, 9591, 9), (3003, 9591, 9)]);
    }

    #[test]
    fn chicken_squawks_once_in_combat_and_fury_rearms_only_while_fighting() {
        let mut row = minion(8836);
        let victim = WorldEntity::blank(9, 0, 0, [0.; 4]);
        assert!(!row.try_fury(|| false));
        assert!(row.try_fury(|| true));
        assert!(!row.try_fury(|| panic!()));
        row.advance(50_000, 8836, None, |_| panic!(), |_, _| panic!());
        assert_eq!(row.fury_ms, 25_001);
        let mut casts = vec![];
        for now in [75_001, 80_000, 80_001, 80_002, 180_000] {
            row.advance(
                now,
                8836,
                Some(&victim),
                |_| panic!(),
                |id, target| {
                    casts.push((now, id, target));
                    now != 80_001
                },
            );
        }
        assert_eq!(casts, [(80_001, 23060, 1), (80_002, 23060, 1)]);
        assert_eq!(row.fury_ms, 0);
    }

    #[test]
    fn only_a_living_primal_ooze_can_be_followed_or_merged() {
        assert!(primal_in_range(6557, false, 29. * 29., 0., 30.));
        assert!(!primal_in_range(6557, false, 29. * 29., 0., 5.));
        assert!(primal_in_range(6557, false, 5. * 5., 0.5, 5.));
        assert!(!primal_in_range(6557, true, 0., 0., 30.));
        assert!(!primal_in_range(10290, false, 0., 0., 5.));
    }

    #[test]
    fn captured_ooze_searches_after_one_second_then_every_two() {
        let mut row = minion(10290);
        assert!(!row.search_due(1000));
        assert!(row.search_due(1));
        assert!(!row.search_due(2000));
        assert!(row.search_due(1));
    }

    #[test]
    fn both_felhounds_pause_when_idle_and_consume_skipped_and_failed_burns() {
        for entry in [9556, 10656] {
            let mut unit = WorldEntity::blank(1, 0, 0, [0.; 4]);
            unit.entry = entry;
            let mut row = MinionCasts::new(&unit, 0, |range| {
                assert_eq!(range, 1_000..=2_500);
                *range.end()
            })
            .unwrap();
            let mut victim = WorldEntity::blank(2, 0, 0, [0.; 4]);
            victim.unit_bytes_0 = u32::from(power_type::RAGE) << 24;
            row.advance(20_000, entry, None, |_| panic!(), |_, _| panic!());
            row.advance(22_500, entry, Some(&victim), |_| panic!(), |_, _| panic!());
            assert_eq!(row.burn_ms, 0);
            row.advance(
                22_501,
                entry,
                Some(&victim),
                |range| {
                    assert_eq!(range, 9_800..=15_200);
                    *range.start()
                },
                |_, _| panic!(),
            );
            assert_eq!(row.burn_ms, 9_800);
            victim.unit_bytes_0 = u32::from(power_type::MANA) << 24;
            let mut casts = Vec::new();
            row.advance(
                32_302,
                entry,
                Some(&victim),
                |range| *range.end(),
                |spell, target| {
                    casts.push((spell, target));
                    false
                },
            );
            assert_eq!(casts, [(15980, victim.guid)]);
            assert_eq!(row.burn_ms, 15_200);
        }
    }

    #[test]
    fn dragonling_checks_buffet_first_and_only_rearms_successful_casts() {
        let mut unit = WorldEntity::blank(1, 0, 0, [0.; 4]);
        unit.entry = 12473;
        let victim = WorldEntity::blank(2, 0, 0, [0.; 4]);
        let mut row = MinionCasts::new(&unit, 0, |range| {
            assert_eq!(range, 10_000..=60_000);
            *range.start()
        })
        .unwrap();
        row.advance(
            5_000,
            unit.entry,
            Some(&victim),
            |_| panic!(),
            |_, _| panic!(),
        );
        assert_eq!((row.buffet_ms, row.breath_ms), (0, 5_000));
        let mut casts = Vec::new();
        row.advance(
            9_990,
            unit.entry,
            Some(&victim),
            |_| panic!(),
            |spell, _| {
                casts.push(spell);
                false
            },
        );
        row.advance(
            10_001,
            unit.entry,
            Some(&victim),
            |_| panic!(),
            |spell, _| {
                casts.push(spell);
                spell == FLAME_BUFFET
            },
        );
        assert_eq!(casts, [9658, 9658, 8873]);
        assert_eq!((row.buffet_ms, row.breath_ms), (22_500, 10));
        row.advance(
            10_011,
            unit.entry,
            Some(&victim),
            |_| panic!(),
            |_, _| panic!(),
        );
        row.advance(
            10_012,
            unit.entry,
            Some(&victim),
            |range| *range.end(),
            |spell, target| {
                assert_eq!((spell, target), (8873, victim.guid));
                true
            },
        );
        assert_eq!((row.buffet_ms, row.breath_ms), (22_489, 60_000));
    }
}
