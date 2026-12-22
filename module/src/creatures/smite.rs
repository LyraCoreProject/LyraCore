//! Deadmines, vmangos boss_mr_smite.cpp. The chest sequence keeps threat while
//! Smite has no victim. Each equipment step samples health independently.
use super::{leg, presentation, tick::game_creature_spline, TickScope};
use crate::{
    combat, encounter::dungeons::dialogue, game_gameobject, game_melee_attack, game_world_entity,
    spell, threat, time, world, WorldEntity,
};
use lyracore_shared::constants::sheath_state;
use spacetimedb::{rand::Rng, table, ReducerContext, SpacetimeType, Table};

const MAP: u32 = 36;
const BOSS: u32 = 646;
const CHEST: u32 = 144111;
const STOMP: u32 = 6432;
const REFLEXES: u32 = 6433;
const SLAM: u32 = 6435;
const HAMMER: u32 = 6436;
const THRASH: u32 = 3391;

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmitePhase {
    Sword,
    Axes,
    Hammer,
    AfterStomp,
    Running,
    Equipping,
    Drawing,
}

impl SmitePhase {
    fn changing(self) -> bool {
        matches!(
            self,
            Self::AfterStomp | Self::Running | Self::Equipping | Self::Drawing
        )
    }
}

#[table(
    accessor = game_smite,
    name = "volatile_game_smite",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct Smite {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub phase: SmitePhase,
    pub remaining_ms: u64,
    pub thrash_ms: u64,
    pub slam_ms: u64,
}
crate::outside_table_catalog!(game_smite);

fn below(health: (u32, u32), percent: u64) -> bool {
    u64::from(health.0) * 100 < u64::from(health.1) * percent
}

impl Smite {
    fn new(creature_guid: u64, instance_id: u64, last_ms: u64) -> Self {
        Self {
            creature_guid,
            instance_id,
            last_ms,
            phase: SmitePhase::Sword,
            remaining_ms: 0,
            thrash_ms: 4000,
            slam_ms: 9000,
        }
    }

    fn fight(
        &mut self,
        diff: u64,
        health: (u32, u32),
        mut cast: impl FnMut(u32) -> bool,
        repeat: impl FnOnce() -> u64,
    ) -> Option<u32> {
        use SmitePhase::*;
        let threshold = match self.phase {
            Sword => 66,
            Axes | Hammer => {
                let axes = self.phase == Axes;
                let timer = if axes {
                    &mut self.thrash_ms
                } else {
                    &mut self.slam_ms
                };
                if *timer < diff {
                    if cast(if axes { THRASH } else { SLAM }) {
                        *timer = if axes { repeat() } else { 11000 };
                    }
                } else {
                    *timer -= diff;
                }
                if !axes {
                    return None;
                }
                33
            }
            _ => return None,
        };
        if !below(health, threshold) || !cast(STOMP) {
            return None;
        }
        self.phase = AfterStomp;
        self.remaining_ms = 2500;
        Some(if below(health, 33) { 1345 } else { 1344 })
    }

    fn ready(&mut self, diff: u64) -> bool {
        self.remaining_ms = self.remaining_ms.saturating_sub(diff);
        self.remaining_ms == 0
    }

    fn resume(&mut self, health: (u32, u32)) {
        self.phase = if below(health, 33) {
            SmitePhase::Hammer
        } else {
            SmitePhase::Axes
        };
    }
}

fn boss(unit: &WorldEntity) -> bool {
    unit.entry == BOSS && unit.map_id == MAP && unit.instance_id != 0 && !unit.is_player()
}

pub(crate) fn holds_attacks(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    boss(unit)
        && ctx
            .db
            .game_smite()
            .creature_guid()
            .find(unit.guid)
            .is_some_and(|r| r.phase.changing())
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) && !unit.dead {
        let rows = ctx.db.game_smite();
        if rows.creature_guid().find(unit.guid).is_none() {
            rows.insert(Smite::new(unit.guid, unit.instance_id, time::now_ms(ctx)));
        }
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_smite().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) && ctx.db.game_smite().creature_guid().delete(unit.guid) && !unit.dead {
        presentation::wear_template_equipment(ctx, unit, BOSS);
        if let Some(current) = ctx.db.game_world_entity().guid().find(unit.guid) {
            let _ = world::apply_set_sheathed(ctx, current, sheath_state::MELEE);
        }
        let _ = presentation::apply_relay_stand_state(ctx, unit.guid, 0);
        spell::strip_spell_auras(ctx, unit.guid, &[HAMMER]);
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry == BOSS {
        forget(ctx, death.creature_guid);
    }
}

fn cast(ctx: &ReducerContext, unit: &WorldEntity, id: u32, target: u64) -> bool {
    spell::start_creature_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: unit.guid,
            caster_level: unit.level as u8,
            spell_id: id,
            mode: spell::CreatureSpellStartMode::Direct,
            target: spell::CreatureSpellTarget::Unit(target),
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::Living,
        },
    )
    .is_ok()
}

fn run_to_chest(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    let at = world::position(ctx, unit);
    let objects =
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((CHEST, MAP, unit.instance_id));
    let Some(chest) = crate::gameobject::nearest_object(objects, [at.x, at.y, at.z], 150.) else {
        return false;
    };
    let contact = combat::reach::bounding_radius(ctx, unit) + 0.389 + 0.5;
    if (at.x - chest.x).hypot(at.y - chest.y) < contact {
        return true;
    }
    let (x, y) = leg::distancing_point((at.x, at.y), (chest.x, chest.y), contact);
    leg::ScriptedMove {
        to: (x, y, chest.z),
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: None,
    }
    .start_facing(ctx, unit.guid, Some((chest.y - y).atan2(chest.x - x)))
    .is_ok()
}

fn equip(ctx: &ReducerContext, guid: u64, main: u32, off: u32) {
    if let Err(error) = presentation::equip_swap(ctx, guid, main, off, 0) {
        spacetimedb::log::warn!("Mr. Smite equipment: {error}");
    }
}

fn change(ctx: &ReducerContext, row: &mut Smite, unit: WorldEntity) {
    use SmitePhase::*;
    let guid = unit.guid;
    let health = (unit.health, unit.max_health);
    match row.phase {
        AfterStomp => {
            // Without a chest UpdateAI goes straight to processing on the next pass.
            row.phase = if run_to_chest(ctx, &unit) {
                Running
            } else {
                Equipping
            };
        }
        Running => {
            let spline = ctx.db.game_creature_spline().guid().find(guid);
            if world::leg_in_flight(&unit, spline.as_ref(), time::now_micros(ctx)) {
                return;
            }
            equip(ctx, guid, 0, 0);
            let _ = world::apply_set_sheathed(ctx, unit, sheath_state::UNARMED);
            let _ = presentation::apply_relay_stand_state(ctx, guid, 8);
            row.phase = Equipping;
            row.remaining_ms = 3000;
        }
        Equipping => {
            if below(health, 33) {
                equip(ctx, guid, 10756, 0);
                cast(ctx, &unit, HAMMER, guid);
            } else {
                equip(ctx, guid, 2183, 2183);
            }
            let _ = presentation::apply_relay_stand_state(ctx, guid, 0);
            row.phase = Drawing;
            row.remaining_ms = 1000;
        }
        Drawing => {
            let _ = world::apply_set_sheathed(ctx, unit, sheath_state::MELEE);
            row.resume(health);
            combat::stop_attack_for(ctx, guid);
            if !threat::top_threat_target(ctx, guid)
                .is_some_and(|target| combat::resume_creature_engagement(ctx, guid, target))
            {
                combat::swing::evade(ctx, guid);
            }
        }
        _ => unreachable!(),
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_smite();
    let units = ctx.db.game_world_entity();
    let active: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(1u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    for mut row in active {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| boss(u) && !u.dead && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        let previous = row.last_ms;
        let diff = now.saturating_sub(previous);
        row.last_ms = now;
        if row.phase.changing() {
            if row.ready(diff) {
                change(ctx, &mut row, unit);
            }
        } else if let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|a| units.guid().find(a.target_guid))
            .filter(|v| !v.dead && v.map_id == MAP && v.instance_id == row.instance_id)
        {
            let sword = row.phase == SmitePhase::Sword;
            if let Some(text) = row.fight(
                diff,
                (unit.health, unit.max_health),
                |id| cast(ctx, &unit, id, if id == STOMP { guid } else { victim.guid }),
                || ctx.rng().gen_range(1500..=4000),
            ) {
                dialogue::say_by_guid(ctx, guid, text);
                combat::stop_attack_for(ctx, guid);
                if let Some(mut current) = units.guid().find(guid).filter(|u| !u.dead) {
                    leg::stop(ctx, &mut current);
                    current.leg_ends_ms = 0;
                    current.target_guid = 0;
                    current.update(ctx);
                }
                if sword {
                    spell::strip_spell_auras(ctx, guid, &[REFLEXES]);
                }
            }
        }
        if rows
            .creature_guid()
            .find(guid)
            .is_some_and(|r| r.last_ms == previous)
        {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stomp_requires_strict_health_and_a_successful_cast() {
        let mut row = Smite::new(1, 2, 0);
        assert_eq!(row.fight(1, (66, 100), |_| panic!(), || panic!()), None);
        assert_eq!(row.fight(1, (65, 100), |_| false, || panic!()), None);
        assert_eq!(row.phase, SmitePhase::Sword);
        assert_eq!(
            row.fight(1, (33, 100), |id| id == STOMP, || panic!()),
            Some(1344)
        );
        assert!(row.phase.changing());
        assert!(!row.ready(2499));
        assert!(row.ready(1));
        row.resume((33, 100));
        assert_eq!(row.phase, SmitePhase::Axes);
        assert_eq!(row.fight(4000, (33, 100), |_| panic!(), || panic!()), None);
        assert_eq!(row.thrash_ms, 0);
    }

    #[test]
    fn thrash_precedes_the_second_stomp_and_pauses_while_equipping() {
        let mut row = Smite::new(1, 2, 0);
        row.resume((50, 100));
        let mut attempts = Vec::new();
        assert_eq!(
            row.fight(
                4001,
                (32, 100),
                |id| {
                    attempts.push(id);
                    true
                },
                || 1700
            ),
            Some(1345)
        );
        assert_eq!(attempts, [THRASH, STOMP]);
        assert!(row.ready(2500));
        // Healing during the swap can send Smite back into phase two.
        row.resume((34, 100));
        assert_eq!(row.thrash_ms, 1700);
        assert_eq!(row.slam_ms, 9000);
    }

    #[test]
    fn burst_damage_skips_axes_and_slam_only_rearms_on_success() {
        let mut row = Smite::new(1, 2, 0);
        assert_eq!(
            row.fight(9999, (32, 100), |id| id == STOMP, || panic!()),
            Some(1345)
        );
        row.resume((32, 100));
        assert_eq!(row.phase, SmitePhase::Hammer);
        assert_eq!(row.fight(9000, (30, 100), |_| panic!(), || panic!()), None);
        assert_eq!(row.fight(1, (30, 100), |_| false, || panic!()), None);
        assert_eq!(row.slam_ms, 0);
        assert_eq!(row.fight(1, (30, 100), |id| id == SLAM, || panic!()), None);
        assert_eq!(row.slam_ms, 11000);
    }
}
