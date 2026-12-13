//! ScriptedPetAI combat clocks from vmangos scripts/world/npcs_special.cpp.
//! The guardian cycle handles target acquisition, movement and melee.
use super::{pet, TickScope};
use crate::spell::{
    start_creature_spell, CreatureSpellCasterAdmission, CreatureSpellStart, CreatureSpellStartMode,
    CreatureSpellTarget,
};
use crate::{game_melee_attack, game_world_entity, time, WorldEntity};
use lyracore_shared::packing::power_type;
use spacetimedb::{rand::Rng, table, ReducerContext, Table};
use std::ops::RangeInclusive;

const MANA_BURN: u32 = 15980;
const FLAME_BUFFET: u32 = 9658;
const FLAME_BREATH: u32 = 8873;
const BREATH_DELAY: RangeInclusive<u64> = 10_000..=60_000;

#[table(accessor = game_minion_casts,
    index(accessor = by_last_tick, btree(columns = [last_ms])))]
pub struct MinionCasts {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub burn_ms: u64,
    pub buffet_ms: u64,
    pub breath_ms: u64,
}
crate::outside_table_catalog!(game_minion_casts);

impl MinionCasts {
    fn new(
        unit: &WorldEntity,
        now: u64,
        roll: impl FnOnce(RangeInclusive<u64>) -> u64,
    ) -> Option<Self> {
        let (burn_ms, buffet_ms, breath_ms) = match unit.entry {
            9556 | 10656 => (roll(1_000..=2_500), 0, 0),
            12473 => (0, 5_000, roll(BREATH_DELAY)),
            _ => return None,
        };
        Some(Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            last_ms: now,
            burn_ms,
            buffet_ms,
            breath_ms,
        })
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
        let Some(victim) = victim else { return };
        match entry {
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

// Both scripts use timer < diff. On a refused dragonling cast the old
// remainder survives, which matters when consecutive tick lengths differ.
fn due(timer: &mut u64, diff: u64) -> bool {
    if *timer < diff {
        return true;
    }
    *timer -= diff;
    false
}

pub(super) fn prepare(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.owner_guid == 0 {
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
            .filter(|u| !u.dead && u.owner_guid != 0)
        else {
            forget(ctx, guid);
            continue;
        };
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
                start_creature_spell(
                    ctx,
                    CreatureSpellStart {
                        caster_guid: guid,
                        caster_level: unit.level as u8,
                        spell_id,
                        mode: CreatureSpellStartMode::Direct,
                        target: CreatureSpellTarget::Unit(target),
                        interrupt_previous: false,
                        admission: CreatureSpellCasterAdmission::Living,
                    },
                )
                .is_ok()
            },
        );
        if rows.creature_guid().find(guid).is_some() {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
