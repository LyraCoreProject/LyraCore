//! vmangos battleground_alterac.cpp, npc_alterac_bossHelper and the four commanders.
//! The named spell list owns priority and the shared cooldown. Only the actions
//! needing the attackers' bounding radii come back here during that pass.
use super::TickScope;
use crate::creatures::cycle::sparse;
use crate::{
    combat::{self, reach::bounding_radius},
    encounter::dungeons::dialogue,
    game_melee_attack, game_world_entity, spell, threat, time, world, WorldEntity,
};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const ALTERAC: u32 = 30;
const DREK: u32 = 11946;
const GALVANGAR: u32 = 11947;
const VANNDAR: u32 = 11948;
const BALINDA: u32 = 11949;
const CHARGE: u32 = 22911;
const WHIRLWIND: u32 = 13736;
const ARCANE_EXPLOSION: u32 = 19712;

#[table(
    accessor = game_alterac_command,
    name = "volatile_game_alterac_command",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct AlteracCommand {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub entry: u32,
    pub special_ms: u64,
    pub root_until_ms: u64,
    pub spoken: u8,
}
crate::outside_table_catalog!(game_alterac_command);

pub(crate) fn warmaster(entry: u32) -> bool {
    (14762..=14777).contains(&entry)
}

pub(super) fn sight(entry: u32) -> Option<f32> {
    match entry {
        DREK => Some(22.0),
        VANNDAR => Some(23.0),
        GALVANGAR | BALINDA => Some(28.0),
        _ if warmaster(entry) => Some(22.0),
        _ => None,
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id != ALTERAC || unit.dead || sight(unit.entry).is_none() {
        return;
    }
    let rows = ctx.db.game_alterac_command();
    if rows.creature_guid().find(unit.guid).is_some() {
        return;
    }
    sparse::insert!(
        rows,
        AlteracCommand {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            entry: unit.entry,
            special_ms: if unit.entry == BALINDA {
                time::now_ms(ctx) + 2000
            } else {
                0
            },
            root_until_ms: 0,
            spoken: 0,
        }
    );
    let text = match unit.entry {
        DREK => 10245,
        VANNDAR => 10243,
        GALVANGAR => 10055,
        BALINDA => 10054,
        _ => return,
    };
    dialogue::say_by_guid(ctx, unit.guid, text);
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_alterac_command().creature_guid().delete(guid);
}

fn outside_room(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    let (x, y, radius) = match unit.entry {
        DREK => (-1370.9, -219.8, 33.0),
        VANNDAR => (722.4, -11.0, 35.0),
        GALVANGAR => (-545.2, -165.3, 45.0),
        BALINDA => (-57.7, -286.6, 45.0),
        _ => return false,
    };
    let at = world::position(ctx, unit);
    (at.x - x).hypot(at.y - y) > radius + bounding_radius(ctx, unit)
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id != ALTERAC
        || sight(unit.entry).is_none()
        || !ctx
            .db
            .game_alterac_command()
            .creature_guid()
            .delete(unit.guid)
        || unit.dead
    {
        return;
    }
    if unit.entry == DREK {
        spell::spellbook::strip_spell_auras(ctx, unit.guid, &[28747]);
        for entry in [12121u32, 12122] {
            for wolf in ctx.db.game_world_entity().by_entry().filter(entry) {
                if wolf.dead
                    && wolf.map_id == unit.map_id
                    && wolf.instance_id == unit.instance_id
                    && distance(ctx, unit, &wolf) < 100.0
                {
                    super::tick::respawn_corpse(ctx, wolf.guid);
                }
            }
        }
    }
    let text = match unit.entry {
        DREK if outside_room(ctx, unit) => 10377,
        DREK => 10376,
        VANNDAR if outside_room(ctx, unit) => 10373,
        VANNDAR => 10374,
        GALVANGAR => 10378,
        BALINDA => 10375,
        _ => return,
    };
    dialogue::say_by_guid(ctx, unit.guid, text);
}

fn distance(ctx: &ReducerContext, a: &WorldEntity, b: &WorldEntity) -> f32 {
    world::distance_sq(ctx, a, b).sqrt() - bounding_radius(ctx, a) - bounding_radius(ctx, b)
}

pub(super) fn cast(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    target: u64,
    spell_id: u32,
    now: u64,
) -> bool {
    spell::start_list_spell(
        ctx,
        spell::CreatureSpellStart {
            caster_guid: unit.guid,
            caster_level: unit.level as u8,
            spell_id,
            target: spell::CreatureSpellTarget::Unit(target),
            mode: spell::CreatureSpellStartMode::Direct,
            interrupt_previous: false,
            admission: spell::CreatureSpellCasterAdmission::Living,
        },
        now,
    )
    .is_ok()
}

// MoveInLineOfSight alone makes this attempt. A pull by damage or a linked
// commander instead starts with the normal ready Charge in UpdateAI.
pub(super) fn noticed(ctx: &ReducerContext, guid: u64, victim: u64) {
    let rows = ctx.db.game_alterac_command();
    let Some(mut row) = rows
        .creature_guid()
        .find(guid)
        .filter(|r| warmaster(r.entry))
    else {
        return;
    };
    let units = ctx.db.game_world_entity();
    let (Some(unit), Some(target)) = (units.guid().find(guid), units.guid().find(victim)) else {
        return;
    };
    let now = time::now_ms(ctx);
    if distance(ctx, &unit, &target) < 22.0 && cast(ctx, &unit, victim, CHARGE, now) {
        row.special_ms = now + 12000;
        if rows.creature_guid().find(guid).is_some() {
            rows.creature_guid().update(row);
        }
    }
}

pub(super) fn rooted(ctx: &ReducerContext, guid: u64) -> bool {
    sparse::find!(ctx.db.game_alterac_command(), guid)
        .is_some_and(|row| row.root_until_ms > time::now_ms(ctx))
}

fn whirlwind_end(entry: u32, until: u64, now: u64) -> u64 {
    if warmaster(entry) {
        // The second cast two seconds later shares the first cast's window.
        if now < until {
            until
        } else {
            now + 4000
        }
    } else {
        now + 2000
    }
}

pub(super) fn whirlwind(ctx: &ReducerContext, unit: &WorldEntity, now: u64) {
    if unit.map_id != ALTERAC || !(unit.entry == DREK || warmaster(unit.entry)) {
        return;
    }
    let rows = ctx.db.game_alterac_command();
    if let Some(mut row) = rows.creature_guid().find(unit.guid) {
        row.root_until_ms = whirlwind_end(row.entry, row.root_until_ms, now);
        rows.creature_guid().update(row);
    }
}

fn attackers(ctx: &ReducerContext, guid: u64, victim: u64) -> Vec<u64> {
    let mut targets: Vec<_> = threat::ranked(ctx, guid)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    // A sight pull can still be represented by just the melee row.
    if !targets.contains(&victim) {
        targets.push(victim);
    }
    targets
}

fn charge_target(mut ranked: impl Iterator<Item = (u64, f32)>) -> Option<u64> {
    ranked
        .find(|(_, d)| (8.0..25.0).contains(d))
        .map(|(guid, _)| guid)
}

fn crowd_cast(count: usize, roll: u32) -> bool {
    // C++ evaluates 3 / (count + 1) as integer division before multiplying by 1000.
    count >= 3 && roll > 0
}

/// Called at the action's priority in update_commander. Zero lets the next
/// ready action try, including when the selected cast was refused.
pub(super) fn special(
    ctx: &ReducerContext,
    guid: u64,
    now: u64,
    initial_whirlwind: Option<u64>,
) -> u64 {
    let rows = ctx.db.game_alterac_command();
    let Some(mut row) = rows.creature_guid().find(guid) else {
        return 0;
    };
    if row.entry == GALVANGAR && row.special_ms == 0 {
        row.special_ms =
            initial_whirlwind.unwrap_or_else(|| now + ctx.rng().gen_range(8000u64..=12000));
        rows.creature_guid().update(row);
        return 0;
    }
    if now < row.special_ms {
        return 0;
    }
    let units = ctx.db.game_world_entity();
    let (Some(unit), Some(attack)) = (
        units.guid().find(guid),
        ctx.db.game_melee_attack().attacker_guid().find(guid),
    ) else {
        return 0;
    };
    let victim = attack.target_guid;
    let distances = attackers(ctx, guid, victim).into_iter().filter_map(|id| {
        let target = units.guid().find(id)?;
        Some((id, distance(ctx, &unit, &target)))
    });
    let (target, spell, repeat, gcd) = match row.entry {
        GALVANGAR | BALINDA => {
            let count = distances.filter(|(_, d)| *d < 6.0).take(3).count();
            if !crowd_cast(count, ctx.rng().gen_range(0..=1000)) {
                row.special_ms = now + 1000;
                rows.creature_guid().update(row);
                return 0;
            }
            if row.entry == GALVANGAR {
                (victim, WHIRLWIND, 10000u64..=16000, 2000)
            } else {
                (victim, ARCANE_EXPLOSION, 6000..=9000, 1000)
            }
        }
        _ if warmaster(row.entry) => {
            let Some(target) = charge_target(distances) else {
                row.special_ms = now + ctx.rng().gen_range(5000u64..=10000);
                rows.creature_guid().update(row);
                return 0;
            };
            (target, CHARGE, 12000..=18000, 250)
        }
        _ => return 0,
    };
    if !cast(ctx, &unit, target, spell, now) {
        return 0;
    }
    if rows.creature_guid().find(guid).is_some() {
        row.special_ms = now + ctx.rng().gen_range(repeat);
        if spell == WHIRLWIND {
            row.root_until_ms = whirlwind_end(row.entry, row.root_until_ms, now);
        }
        rows.creature_guid().update(row);
    }
    gcd
}

fn linked(entry: u32) -> &'static [u32] {
    match entry {
        DREK => &[12121, 12122, 14772, 14773, 14774, 14775, 14776, 14777],
        VANNDAR => &[
            13333, 14762, 14763, 14764, 14765, 14766, 14767, 14768, 14769,
        ],
        _ => &[],
    }
}

fn call_guards(ctx: &ReducerContext, boss: &WorldEntity, victim: u64) {
    let units = ctx.db.game_world_entity();
    let mut targets = None;
    for &entry in linked(boss.entry) {
        for guard in units.by_entry().filter(entry) {
            if guard.dead
                || guard.in_combat()
                || guard.map_id != boss.map_id
                || guard.instance_id != boss.instance_id
                || distance(ctx, boss, &guard) >= 100.0
            {
                continue;
            }
            let targets = targets.get_or_insert_with(|| attackers(ctx, boss.guid, victim));
            // ThreatListCopier calls AttackStart for every target, without
            // transferring the boss's accumulated threat amounts.
            if combat::arm_creature_engagement(ctx, guard.guid, targets[0], true) {
                for &target in targets.iter() {
                    threat::engage_without_threat(ctx, guard.guid, target);
                }
            }
        }
    }
}

fn speech_count(entry: u32, health: u32, max: u32) -> u8 {
    let thresholds: &[u64] = match entry {
        DREK | VANNDAR => &[80, 60, 40, 20, 5],
        GALVANGAR | BALINDA => &[50],
        _ => &[],
    };
    thresholds
        .iter()
        .filter(|&&pct| u64::from(health) * 100 < u64::from(max) * pct)
        .count() as u8
}

fn balinda_holds(range: f32, visible: impl FnOnce() -> bool) -> bool {
    (5.0..=25.0).contains(&range) && visible()
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let rows = ctx.db.game_alterac_command();
    let active: Vec<_> = match scope {
        TickScope::Only(id) => rows.by_instance().filter(*id).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(0u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    let units = ctx.db.game_world_entity();
    for mut row in active {
        let guid = row.creature_guid;
        let Some(unit) = units.guid().find(guid).filter(|u| {
            !u.dead
                && u.map_id == ALTERAC
                && u.instance_id == row.instance_id
                && u.entry == row.entry
        }) else {
            forget(ctx, guid);
            continue;
        };
        if warmaster(unit.entry) {
            continue;
        }
        let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|a| units.guid().find(a.target_guid))
            .filter(|v| !v.dead && v.map_id == unit.map_id && v.instance_id == unit.instance_id)
        else {
            continue;
        };
        if outside_room(ctx, &unit) {
            combat::swing::evade(ctx, guid);
            continue;
        }
        let old = (row.root_until_ms, row.spoken);
        if unit.entry == BALINDA {
            let hold = balinda_holds(distance(ctx, &unit, &victim), || {
                crate::nav::has_los(
                    ctx,
                    unit.map_id,
                    unit.instance_id,
                    world::position(ctx, &unit).point(),
                    world::position(ctx, &victim).point(),
                )
            });
            row.root_until_ms = if hold { u64::MAX } else { 0 };
        }
        let count = speech_count(unit.entry, unit.health, unit.max_health);
        while row.spoken < count {
            let text = match unit.entry {
                DREK => ctx.rng().gen_range(8844..=8849),
                VANNDAR => ctx.rng().gen_range(8838..=8843),
                BALINDA => 10056,
                GALVANGAR => 10057,
                _ => unreachable!(),
            };
            dialogue::say_by_guid(ctx, guid, text);
            row.spoken += 1;
        }
        if old != (row.root_until_ms, row.spoken) {
            rows.creature_guid().update(row);
        }
        call_guards(ctx, &unit, victim.guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charge_takes_the_first_ranked_attacker_inside_the_annulus() {
        let ranked = [(1, 7.99), (2, 25.0), (3, 24.99), (4, 8.0)];
        assert_eq!(charge_target(ranked.into_iter()), Some(3));
        assert_eq!(charge_target([(4, 8.0)].into_iter()), Some(4));
        assert_eq!(charge_target([(1, 7.99), (2, 25.0)].into_iter()), None);
    }

    #[test]
    fn integer_crowd_check_still_fails_on_a_zero_roll() {
        assert!(!crowd_cast(2, 1000));
        assert!(crowd_cast(3, 1));
        assert!(!crowd_cast(40, 0));
    }

    #[test]
    fn all_marshals_and_war_masters_notice_targets_at_charge_range() {
        for entry in 14762..=14777 {
            assert_eq!(sight(entry), Some(22.0));
        }
        assert_eq!(sight(14761), None);
        assert_eq!(sight(14778), None);
    }

    #[test]
    fn paired_whirlwinds_hold_for_four_seconds_total() {
        for entry in 14762..=14777 {
            let end = whirlwind_end(entry, 0, 12000);
            assert_eq!(end, 16000);
            assert_eq!(whirlwind_end(entry, end, 14000), end);
            assert_eq!(whirlwind_end(entry, end, 16000), 20000);
        }
        for entry in [DREK, GALVANGAR] {
            assert_eq!(whirlwind_end(entry, 0, 8000), 10000);
        }
    }

    #[test]
    fn balinda_only_holds_when_she_can_see_a_victim_in_the_closed_band() {
        for range in [5.0, 25.0] {
            assert!(balinda_holds(range, || true));
            assert!(!balinda_holds(range, || false));
        }
        for range in [4.99, 25.01] {
            assert!(!balinda_holds(range, || panic!("outside the band")));
        }
    }

    #[test]
    fn health_lines_cross_strict_thresholds_and_never_rearm_on_healing() {
        for boss in [DREK, VANNDAR] {
            let mut spoken = 0;
            for (health, lines) in [(80, 0), (60, 1), (39, 2), (81, 0), (5, 1), (4, 1)] {
                let count = speech_count(boss, health, 100);
                assert_eq!(count.saturating_sub(spoken), lines);
                spoken = spoken.max(count);
            }
        }
        for captain in [BALINDA, GALVANGAR] {
            assert_eq!(speech_count(captain, 500, 1000), 0);
            assert_eq!(speech_count(captain, 499, 1000), 1);
        }
    }

    #[test]
    fn linked_entries_are_faction_specific_and_include_the_non_marshals() {
        assert!(linked(DREK).starts_with(&[12121, 12122]));
        assert!(linked(VANNDAR).contains(&13333));
        assert!(linked(VANNDAR).iter().all(|id| !linked(DREK).contains(id)));
        assert!(linked(BALINDA).is_empty() && linked(GALVANGAR).is_empty());
        assert_eq!(sight(DREK), Some(22.0));
        assert_eq!(sight(VANNDAR), Some(23.0));
        assert_eq!(sight(GALVANGAR), Some(28.0));
        assert_eq!(sight(BALINDA), Some(28.0));
    }
}
