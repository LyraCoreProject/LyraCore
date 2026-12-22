//! vmangos npcs_special.cpp, npc_shahramAI. ScriptedPetAI calls UpdatePetAI
//! only with a valid victim. Reset leaves both clocks and both casts intact.
use super::{pet, pet_stats, PetKind, TickScope};
use crate::spell::{
    start_creature_spell, CreatureSpellCasterAdmission, CreatureSpellStart, CreatureSpellStartMode,
    CreatureSpellTarget,
};
use crate::{combat, game_melee_attack, game_world_entity, time, world, WorldEntity};
use lyracore_shared::constants::unit_flags;
use spacetimedb::{rand::Rng, table, ReducerContext, SpacetimeType, Table};

pub(super) const ENTRY: u32 = 10718;
const DEBUFFS: &[u32] = &[16597, 16596, 16600];
// urand(0, 3) gives Will of Shahram both default outcomes.
const WILL: u32 = 16598;
const BUFFS: &[u32] = &[16599, 16601, WILL, WILL];

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShahramStage {
    Debuff,
    Buff,
    Done,
}

#[table(accessor = game_shahram, name = "volatile_game_shahram",
    index(accessor = by_last_tick, btree(columns = [last_ms])))]
pub struct Shahram {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub expires_ms: u64,
    pub combat_ms: u64,
    pub stage: ShahramStage,
}
crate::outside_table_catalog!(game_shahram);

pub(super) fn prepare(ctx: &ReducerContext, unit: &mut WorldEntity) {
    if unit.entry != ENTRY || unit.owner_guid == 0 {
        return;
    }
    pet_stats::take_level(ctx, unit, PetKind::Summoned, 63);
    unit.unit_flags |= unit_flags::SPAWNING;
    ctx.db
        .game_shahram()
        .insert(Shahram::new(unit, time::now_ms(ctx)));
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_shahram().creature_guid().delete(guid);
}

impl Shahram {
    fn new(unit: &WorldEntity, now: u64) -> Self {
        Self {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            last_ms: now,
            expires_ms: now + 10_000,
            combat_ms: 5_000,
            stage: ShahramStage::Debuff,
        }
    }

    // The combat timer is checked before the cast, the lifetime after it.
    fn advance(&mut self, now: u64, in_range: Option<bool>, cast: impl Fn(&[u32]) -> bool) -> bool {
        let diff = now - self.last_ms;
        self.last_ms = now;
        if let Some(near) = in_range {
            if diff >= self.combat_ms {
                return false;
            }
            self.combat_ms -= diff;
            match self.stage {
                ShahramStage::Debuff if near && cast(DEBUFFS) => self.stage = ShahramStage::Buff,
                ShahramStage::Buff if cast(BUFFS) => self.stage = ShahramStage::Done,
                _ => {}
            }
        }
        now < self.expires_ms
    }
}

fn near(distance_sq: f32, radii: f32) -> bool {
    let range = 10.0 + radii;
    distance_sq < range * range
}

fn victim_in_range(ctx: &ReducerContext, unit: &WorldEntity) -> Option<bool> {
    let target = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(unit.guid)?
        .target_guid;
    let units = ctx.db.game_world_entity();
    let victim = units.guid().find(target)?;
    let owner = units.guid().find(unit.owner_guid)?;
    if !pet::is_valid_pet_target(ctx, &owner, unit.guid, &victim) {
        return None;
    }
    let radii =
        combat::reach::bounding_radius(ctx, unit) + combat::reach::bounding_radius(ctx, &victim);
    Some(near(world::distance_sq(ctx, unit, &victim), radii))
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_shahram();
    let due: Vec<_> = rows
        .by_last_tick()
        .filter(..now)
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let Some(unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .filter(|u| u.entry == ENTRY && !u.dead && u.owner_guid != 0)
        else {
            forget(ctx, guid);
            continue;
        };
        let keep = row.advance(now, victim_in_range(ctx, &unit), |choices| {
            let spell_id = choices[ctx.rng().gen_range(0..choices.len())];
            // Will alone selects TARGET_UNIT_CASTER_MASTER (27). Supply the
            // resolved unit to the native single-ally spell target.
            let target = if spell_id == WILL {
                unit.owner_guid
            } else {
                guid
            };
            start_creature_spell(
                ctx,
                CreatureSpellStart {
                    caster_guid: guid,
                    caster_level: unit.level as u8,
                    spell_id,
                    mode: CreatureSpellStartMode::Triggered,
                    target: CreatureSpellTarget::Unit(target),
                    interrupt_previous: false,
                    admission: CreatureSpellCasterAdmission::Living,
                },
            )
            .is_ok()
        });
        if !keep {
            super::despawn_creature_entity(ctx, guid);
        } else if rows.creature_guid().find(guid).is_some() {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summon() -> Shahram {
        Shahram::new(&WorldEntity::blank(1, 0, 0, [0.; 4]), 100)
    }

    #[test]
    fn the_ten_yard_limit_is_strict_and_measured_between_model_edges() {
        assert!(near(11.0 * 11.0, 1.5));
        assert!(!near(11.5 * 11.5, 1.5));
    }

    #[test]
    fn only_the_debuff_needs_a_nearby_victim_and_failed_casts_retry() {
        let mut row = summon();
        assert!(row.advance(200, Some(false), |_| panic!()));
        assert!(row.advance(300, Some(true), |_| false));
        assert!(row.advance(400, Some(true), |choices| {
            assert_eq!(choices, [16597, 16596, 16600]);
            true
        }));
        assert!(row.advance(500, None, |_| panic!()));
        assert!(row.advance(600, Some(false), |_| false));
        assert!(row.advance(700, Some(false), |choices| {
            assert_eq!(choices, [16599, 16601, 16598, 16598]);
            true
        }));
        assert!(row.advance(800, Some(true), |_| panic!()));
        assert_eq!(row.stage, ShahramStage::Done);
    }

    #[test]
    fn losing_the_victim_pauses_combat_but_distance_does_not() {
        let mut row = summon();
        assert!(row.advance(3100, Some(false), |_| panic!()));
        assert!(row.advance(5100, None, |_| panic!()));
        assert!(row.advance(7099, Some(false), |_| panic!()));
        assert!(!row.advance(7100, Some(true), |_| panic!()));
    }

    #[test]
    fn the_ten_second_limit_runs_after_the_last_pet_update() {
        let mut row = summon();
        assert!(row.advance(10099, None, |_| panic!()));
        assert!(!row.advance(10100, Some(true), |_| true));
        assert_eq!(row.stage, ShahramStage::Buff);
        assert!(!summon().advance(10100, None, |_| panic!()));
    }
}
