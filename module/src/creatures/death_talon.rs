//! vmangos d9173eca instance_blackwing_lair.cpp and boss_vaelastrasz.cpp.
//! The ordinary rotations live in cycle/spell_list/named/eastern. Bone Constructs
//! use imported EventAI, including generic script 1460501's delayed zone pulse.
use super::{
    cycle::{AggroTarget, EngageSink, Sensor},
    TickScope,
};
use crate::{
    combat::{
        self,
        reach::{bounding_radius, in_melee_reach, MeleeBody},
    },
    game_melee_attack, game_world_entity, spell, threat, time, world, WorldEntity,
};
use spacetimedb::{
    rand::{seq::SliceRandom, Rng},
    table, ReducerContext, Table,
};

const MAP: u32 = 469;
const WYRMGUARD: u32 = 12460;
const OVERSEER: u32 = 12461;
const SEETHER: u32 = 12464;
pub(super) const CAPTAIN: u32 = 12467;
const FLAMES: u32 = 22436;
const DETONATION: u32 = 22438;
const BUFFET: u32 = 22433;
const POWERS: [u32; 5] = [22285, 22287, 22286, 22283, 22288];
const VULNERABILITIES: [u32; 5] = [22277, 22278, 22279, 22280, 22281];

#[table(
    accessor = game_death_talon,
    name = "volatile_game_death_talon",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct DeathTalon {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub entry: u32,
    pub power: u32,
    pub vulnerability: u32,
    pub last_ms: u64,
    /// None until the Seether first reaches its victim.
    pub remaining_ms: Option<u64>,
}
crate::outside_table_catalog!(game_death_talon);

fn ensure_aura(ctx: &ReducerContext, unit: &WorldEntity, id: u32, permanent: bool) {
    if !spell::has_aura(ctx, unit.guid, id) {
        spell::cast::resolve::apply_script_auras(ctx, id, unit.guid, unit, permanent);
    }
}

fn passive_spells(entry: u32, power: u32, vulnerability: u32) -> impl Iterator<Item = u32> {
    (entry == WYRMGUARD)
        .then_some(power)
        .into_iter()
        .chain([vulnerability])
}

fn maintain(ctx: &ReducerContext, unit: &WorldEntity, row: &DeathTalon) {
    for spell in passive_spells(unit.entry, row.power, row.vulnerability) {
        ensure_aura(ctx, unit, spell, false);
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_death_talon().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return;
    }
    match unit.entry {
        WYRMGUARD | OVERSEER => {
            // Reset preserves both rolls. Death and despawn end the creature lifecycle.
            let rows = ctx.db.game_death_talon();
            let row = rows.creature_guid().find(unit.guid).unwrap_or_else(|| {
                rows.insert(DeathTalon {
                    creature_guid: unit.guid,
                    instance_id: unit.instance_id,
                    entry: unit.entry,
                    power: POWERS[ctx.rng().gen_range(0..POWERS.len())],
                    vulnerability: VULNERABILITIES[ctx.rng().gen_range(0..VULNERABILITIES.len())],
                    last_ms: 0,
                    remaining_ms: None,
                })
            });
            maintain(ctx, unit, &row);
        }
        CAPTAIN => {
            forget(ctx, unit.guid);
            if !spell::has_aura(ctx, unit.guid, FLAMES) {
                super::ahnqiraj::cast(
                    ctx,
                    unit,
                    FLAMES,
                    unit.guid,
                    spell::CreatureSpellStartMode::Direct,
                );
            }
            share_flames(ctx, unit, false);
        }
        SEETHER => forget(ctx, unit.guid),
        _ => {}
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    if unit.map_id != MAP || unit.instance_id == 0 || unit.dead {
        return;
    }
    match unit.entry {
        WYRMGUARD => super::call_for_help(ctx, unit.guid, target, Some(15.0)),
        CAPTAIN | SEETHER => {
            let rows = ctx.db.game_death_talon();
            if rows.creature_guid().find(unit.guid).is_none() {
                rows.insert(DeathTalon {
                    creature_guid: unit.guid,
                    instance_id: unit.instance_id,
                    entry: unit.entry,
                    power: 0,
                    vulnerability: 0,
                    last_ms: time::now_ms(ctx),
                    remaining_ms: (unit.entry == CAPTAIN).then_some(10000),
                });
                if unit.entry == CAPTAIN {
                    ensure_aura(ctx, unit, FLAMES, true);
                }
            }
        }
        _ => {}
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry != CAPTAIN {
        return;
    }
    if let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(death.creature_guid)
        .filter(|u| u.map_id == MAP && u.instance_id == death.instance_id)
    {
        share_flames(ctx, &unit, false);
    }
    // reset_creature_lifecycle drops the row after the death callbacks.
}

fn in_sight(dx: f32, dy: f32, radii: f32) -> bool {
    dx * dx + dy * dy < (29.0 + radii).powi(2)
}

pub(super) fn notice(w: &impl EngageSink, s: &Sensor, targets: &[&AggroTarget]) -> Option<u64> {
    if s.victim.is_some() {
        return None;
    }
    let radius = w.sensor_radius(s.guid);
    targets
        .iter()
        .find(|p| {
            p.is_player
                && p.map_id == s.map_id
                && p.instance_id == s.instance_id
                && in_sight(s.at.x - p.at.x, s.at.y - p.at.y, radius + p.bounding_radius)
                && combat::targetable_by((s.unit_flags, false), (p.unit_flags, true))
                && !w.forced_friendly(s.guid, p.guid)
                && w.line_of_sight(s.guid, Some(s.at), p.guid, p.at)
        })
        .map(|p| p.guid)
}

// The grid search is horizontal. Only the inner aura check includes height.
fn flames_at(active: bool, horizontal_sq: f32, dz: f32, radii: f32) -> Option<bool> {
    (horizontal_sq < (50.0 + radii).powi(2))
        .then_some(active && horizontal_sq + dz * dz < (15.0 + radii).powi(2))
}

fn share_flames(ctx: &ReducerContext, captain: &WorldEntity, active: bool) {
    let at = world::position(ctx, captain);
    let radius = bounding_radius(ctx, captain);
    let search = 50.0 + radius + lyracore_shared::spatial::GRID_CELL_SIZE;
    for ally in crate::helpers::area_candidates(ctx, MAP, captain.instance_id, at.x, at.y, search)
        .into_iter()
        .filter(|a| !a.dead && matches!(a.entry, 12463..=12465))
    {
        let pos = world::position(ctx, &ally);
        let horizontal = (pos.x - at.x).powi(2) + (pos.y - at.y).powi(2);
        match flames_at(
            active,
            horizontal,
            pos.z - at.z,
            radius + bounding_radius(ctx, &ally),
        ) {
            Some(true) => ensure_aura(ctx, &ally, FLAMES, false),
            Some(false) => spell::spellbook::strip_spell_auras(ctx, ally.guid, &[FLAMES]),
            None => {}
        }
    }
}

fn detonate(ctx: &ReducerContext, captain: u64) -> bool {
    let targets = threat::ranked(ctx, captain);
    let Some(target) = targets
        .choose(&mut ctx.rng())
        .and_then(|&(guid, _)| ctx.db.game_world_entity().guid().find(guid))
    else {
        return false;
    };
    // The chosen attacker casts on itself. The timer resets on selection.
    let _ = spell::cast_triggered(
        ctx,
        target.guid,
        DETONATION,
        target.level as u8,
        target.guid,
    );
    true
}

fn buffet(ctx: &ReducerContext, unit: &WorldEntity, victim: u64) -> bool {
    !spell::is_non_melee_spell_casting(ctx, unit.guid)
        && spell::start_creature_spell(
            ctx,
            spell::CreatureSpellStart {
                caster_guid: unit.guid,
                caster_level: unit.level as u8,
                spell_id: BUFFET,
                mode: spell::CreatureSpellStartMode::Direct,
                target: spell::CreatureSpellTarget::Unit(victim),
                interrupt_previous: false,
                admission: spell::CreatureSpellCasterAdmission::Living,
            },
        )
        .is_ok()
}

fn advance(
    timer: &mut Option<u64>,
    diff: u64,
    first_contact: impl FnOnce() -> Option<u64>,
    cast: impl FnOnce() -> Option<u64>,
) {
    match timer {
        None => *timer = first_contact(),
        Some(left) if *left >= diff => *left -= diff,
        Some(left) => {
            if let Some(delay) = cast() {
                *left = delay;
            }
        }
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_death_talon();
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
        let Some(unit) = units.guid().find(guid).filter(|u| {
            !u.dead && u.map_id == MAP && u.instance_id == row.instance_id && u.entry == row.entry
        }) else {
            forget(ctx, guid);
            continue;
        };
        if matches!(row.entry, WYRMGUARD | OVERSEER) {
            maintain(ctx, &unit, &row);
            continue;
        }
        let previous = row.last_ms;
        row.last_ms = now;
        if let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|a| units.guid().find(a.target_guid))
            .filter(|v| !v.dead && v.map_id == MAP && v.instance_id == row.instance_id)
        {
            let diff = now.saturating_sub(previous);
            if row.entry == CAPTAIN {
                share_flames(ctx, &unit, true);
                advance(
                    &mut row.remaining_ms,
                    diff,
                    || None,
                    || detonate(ctx, guid).then_some(20000),
                );
            } else {
                advance(
                    &mut row.remaining_ms,
                    diff,
                    || {
                        in_melee_reach(&MeleeBody::of(ctx, &unit), &MeleeBody::of(ctx, &victim))
                            .then(|| ctx.rng().gen_range(5000..=10000))
                    },
                    || buffet(ctx, &unit, victim.guid).then(|| ctx.rng().gen_range(8000..=12000)),
                );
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
    fn only_wyrmguards_receive_a_brood_power() {
        for power in POWERS {
            for vulnerability in VULNERABILITIES {
                assert!(passive_spells(WYRMGUARD, power, vulnerability).eq([power, vulnerability]));
                assert!(passive_spells(OVERSEER, power, vulnerability).eq([vulnerability]));
            }
        }
    }

    #[test]
    fn captain_sight_and_flames_use_different_ranges_and_axes() {
        assert!(in_sight(18.0, 24.0, 1.5));
        assert!(!in_sight(18.0, 24.0, 1.0));
        assert_eq!(flames_at(true, 16.0_f32.powi(2), 0.0, 1.5), Some(true));
        assert_eq!(flames_at(true, 0.0, 16.5, 1.5), Some(false));
        assert_eq!(flames_at(false, 1.0, 0.0, 1.5), Some(false));
        assert_eq!(flames_at(true, 51.5_f32.powi(2), 0.0, 1.5), None);
    }

    #[test]
    fn detonation_waits_for_an_attacker_and_rearms_after_selection() {
        let mut timer = Some(10000);
        advance(&mut timer, 10000, || panic!(), || panic!());
        advance(&mut timer, 100, || panic!(), || None);
        assert_eq!(timer, Some(0));
        advance(&mut timer, 100, || panic!(), || Some(20000));
        assert_eq!(timer, Some(20000));
    }

    #[test]
    fn buffet_starts_after_contact_and_retries_until_accepted() {
        let mut timer = None;
        advance(&mut timer, 30000, || None, || panic!());
        assert_eq!(timer, None);
        advance(&mut timer, 9000, || Some(5000), || panic!());
        assert_eq!(timer, Some(5000));
        advance(&mut timer, 5000, || panic!(), || panic!());
        assert_eq!(timer, Some(0));
        advance(&mut timer, 100, || panic!(), || None);
        assert_eq!(timer, Some(0));
        advance(&mut timer, 100, || panic!(), || Some(12000));
        assert_eq!(timer, Some(12000));
    }
}
