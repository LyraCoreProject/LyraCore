//! vmangos d9173eca boss_victor_nefarius.cpp, Reset, NefariusGossipOptionClicked,
//! JustSummoned, SummonedCreatureJustDied and UpdateAI.
use super::{
    cycle, eventai, game_world_entity, spell, threat, time, SummonDespawn, SummonLocation,
    TickScope, WorldEntity, MAP,
};
use crate::creatures::presentation::{
    apply_relay_faction, apply_relay_npc_flags, apply_relay_stand_state, apply_relay_unit_flags,
};
use crate::game_creature_spawn;
use eventai::{
    mobility,
    RelayFlagOperation::{Add, Remove},
};
use lyracore_shared::constants::{
    npc_flags::GOSSIP,
    unit_flags::{IMMUNE_TO_PLAYER, NOT_SELECTABLE},
};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const VICTOR: u32 = 10162;
const NEFARIAN: u32 = 11583;
/// SummonedCreatureJustDied: seven days.
const RETURN_SECS: u32 = 7 * 86_400;
const GATES: [(f32, f32, f32); 2] = [(-7599.32, -1191.72, 475.545), (-7526.27, -1135.04, 473.445)];

#[table(accessor = game_blackwing_victor, index(accessor = by_due, btree(columns = [due_ms])))]
pub struct Victor {
    #[primary_key]
    pub instance_id: u64,
    pub boss: u64,
    pub colors: u8,
    pub due_ms: u64,
    pub next_pair: u64,
    pub next_chromatic: u64,
    pub adds: Vec<u64>,
    pub killed: u32,
    pub phase_two: bool,
    pub dragon: u64,
}
crate::outside_table_catalog!(game_blackwing_victor);

impl Victor {
    fn new(instance_id: u64, boss: u64, colors: u8, now: u64, chroma: u64) -> Self {
        Self {
            instance_id,
            boss,
            colors,
            due_ms: now + 6001,
            next_pair: now + 6000,
            next_chromatic: now + chroma,
            adds: Vec::new(),
            killed: 0,
            phase_two: false,
            dragon: 0,
        }
    }

    fn idle(instance: u64, colors: u8) -> Self {
        Self {
            due_ms: u64::MAX,
            ..Self::new(instance, 0, colors, 0, 0)
        }
    }

    fn slain(&mut self, guid: u64) -> bool {
        let Some(i) = self.adds.iter().position(|&id| id == guid) else {
            return false;
        };
        self.adds.swap_remove(i);
        self.killed += 1;
        true
    }

    fn advance(&mut self) -> bool {
        let transition = !self.phase_two && self.killed >= 40;
        self.phase_two |= transition;
        self.due_ms = if self.killed >= 42 {
            u64::MAX
        } else {
            self.next_pair.min(self.next_chromatic) + 1
        };
        transition
    }
}

pub(crate) fn colors(ctx: &ReducerContext, instance: u64) -> Option<u8> {
    ctx.db
        .game_blackwing_victor()
        .instance_id()
        .find(instance)
        .map(|row| row.colors)
}

pub(crate) fn restore_colors(ctx: &ReducerContext, instance: u64, colors: u8) {
    ctx.db
        .game_blackwing_victor()
        .insert(Victor::idle(instance, colors));
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db
        .game_blackwing_victor()
        .instance_id()
        .delete(instance);
}

pub(crate) fn may_hide(unit: &WorldEntity) -> bool {
    unit.entry == VICTOR && unit.map_id == MAP
}

pub(crate) fn hidden(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    may_hide(unit)
        && ctx
            .db
            .game_blackwing_victor()
            .instance_id()
            .find(unit.instance_id)
            .is_some_and(|r| r.boss == unit.guid && r.phase_two)
}

// Vaelastrasz's introduction summons another Victor with no database spawn.
pub(crate) fn permanent(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    unit.entry == VICTOR
        && unit.map_id == MAP
        && ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(unit.guid)
            .is_some_and(|spawn| spawn.source_guid != 0)
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if !permanent(ctx, unit) {
        return;
    }
    crate::encounter::dungeons::notifications::cancel_nefarius(ctx, unit.instance_id);
    let guid = unit.guid;
    if let Err(error) = apply_relay_faction(ctx, guid, 35, false)
        .and_then(|()| apply_relay_stand_state(ctx, guid, 4))
        .and_then(|()| apply_relay_npc_flags(ctx, guid, GOSSIP, Add))
        .and_then(|()| apply_relay_unit_flags(ctx, guid, NOT_SELECTABLE, Remove))
    {
        spacetimedb::log::warn!("Victor reset {guid}: {error}");
    }
}

pub(crate) fn begin_battle(ctx: &ReducerContext, boss: &WorldEntity) -> Result<(), String> {
    cast(ctx, boss, 22663);
    apply_relay_unit_flags(ctx, boss.guid, IMMUNE_TO_PLAYER, Remove)?;
    apply_relay_faction(ctx, boss.guid, 14, false)?;
    for player in ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(0u32)
        .filter(|u| {
            u.is_player()
                && !u.dead
                && !u.godmode
                && u.map_id == MAP
                && u.instance_id == boss.instance_id
        })
    {
        threat::add_threat(ctx, boss.guid, player.guid, 10000);
    }
    eventai::start_zone_combat(ctx, boss.guid);
    cast(ctx, boss, 17507);
    Ok(())
}

// Called after the instance has excluded Vaelastrasz's temporary Victor.
pub(crate) fn combat(ctx: &ReducerContext, unit: &WorldEntity, engaged: bool) {
    let rows = ctx.db.game_blackwing_victor();
    let old = rows.instance_id().find(unit.instance_id);
    if !engaged {
        if let Some(mut row) = old.filter(|r| r.boss == unit.guid) {
            row.boss = 0;
            row.due_ms = u64::MAX;
            row.adds.clear();
            rows.instance_id().update(row);
            mobility::change_state(ctx, unit.guid, |s| s.set_encounter_melee(true));
            crate::aoi::refresh_entity(ctx, unit.guid);
        }
        return;
    }
    if old.as_ref().is_some_and(|r| r.boss == unit.guid) {
        return;
    }
    let colors = old
        .as_ref()
        .map_or_else(|| ctx.rng().gen_range(0..20), |r| r.colors);
    let row = Victor::new(
        unit.instance_id,
        unit.guid,
        colors,
        time::now_ms(ctx),
        ctx.rng().gen_range(7000..=9000),
    );
    if old.is_some() {
        rows.instance_id().update(row);
    } else {
        rows.insert(row);
    }
}

pub(crate) fn evade(ctx: &ReducerContext, instance: u64) {
    if let Some(row) = ctx
        .db
        .game_blackwing_victor()
        .instance_id()
        .find(instance)
        .filter(|r| r.boss != 0)
    {
        crate::combat::swing::evade_one(ctx, row.boss);
    }
}

pub(super) fn died(ctx: &ReducerContext, unit: &WorldEntity) {
    if !matches!(unit.entry, 14261..=14265 | 14302 | NEFARIAN) {
        return;
    }
    let rows = ctx.db.game_blackwing_victor();
    let Some(mut row) = rows
        .instance_id()
        .find(unit.instance_id)
        .filter(|r| r.boss != 0)
    else {
        return;
    };
    if unit.guid == row.dragon {
        clear(ctx, unit.instance_id);
        let _ = mobility::schedule_despawn(ctx, row.boss, 0, RETURN_SECS);
    } else if row.slain(unit.guid) {
        if row.killed >= 40 {
            row.due_ms = time::now_ms(ctx);
        }
        rows.instance_id().update(row);
    }
}

fn summon(
    ctx: &ReducerContext,
    boss: &WorldEntity,
    entry: u32,
    (x, y, z): (f32, f32, f32),
    targets: &[(u64, i64)],
) -> Option<u64> {
    let dragon = entry == NEFARIAN;
    let location = SummonLocation {
        x,
        y,
        z,
        orientation: if dragon { 0.0 } else { 5.0 },
        lifetime_ms: if dragon { 0 } else { 10000 },
        despawn: if dragon {
            SummonDespawn::Manual
        } else {
            SummonDespawn::TimedOutOfCombat
        },
    };
    let guid = match mobility::place_temporary_summon(ctx, boss, entry, location) {
        Ok(guid) => guid,
        Err(error) => {
            spacetimedb::log::warn!("Victor summon {entry}: {error}");
            return None;
        }
    };
    eventai::start_zone_combat(ctx, guid);
    cycle::direct_attack(ctx, guid, targets[ctx.rng().gen_range(0..targets.len())].0);
    Some(guid)
}

fn cast(ctx: &ReducerContext, unit: &WorldEntity, id: u32) {
    if let Err(error) = spell::cast_triggered(ctx, unit.guid, id, unit.level as u8, unit.guid) {
        spacetimedb::log::warn!("Victor encounter spell {id}: {error}");
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope, now: u64) {
    let rows = ctx.db.game_blackwing_victor();
    let units = ctx.db.game_world_entity();
    for mut row in rows
        .by_due()
        .filter(..=now)
        .filter(|r| scope.owns(r.boss, r.instance_id))
        .collect::<Vec<_>>()
    {
        let Some(boss) = units.guid().find(row.boss).filter(|u| {
            !u.dead && u.entry == VICTOR && u.map_id == MAP && u.instance_id == row.instance_id
        }) else {
            clear(ctx, row.instance_id);
            continue;
        };
        let targets = threat::ranked(ctx, row.boss);
        if targets.is_empty() {
            continue;
        }
        if row.killed < 42 || !row.phase_two {
            let colors = [14263, 14261, 14264, 14262, 14265];
            let first = (row.colors % 5) as usize;
            let second = (row.colors / 5) as usize;
            let pair = [colors[first], colors[second + usize::from(first == second)]];
            for (timer, entries) in [
                (&mut row.next_pair, pair),
                (&mut row.next_chromatic, [14302; 2]),
            ] {
                if now > *timer {
                    for (entry, point) in entries.into_iter().zip(GATES) {
                        if let Some(guid) = summon(ctx, &boss, entry, point, &targets) {
                            row.adds.push(guid);
                        }
                    }
                    *timer = now
                        + if entries[0] == 14302 {
                            35000
                        } else {
                            ctx.rng().gen_range(6000..=7000)
                        };
                }
            }
        }
        if !row.advance() {
            rows.instance_id().update(row);
            continue;
        }
        spell::interrupt_non_melee_spells(ctx, boss.guid, 0);
        cast(ctx, &boss, 17507);
        mobility::change_state(ctx, boss.guid, |s| s.set_encounter_melee(false));
        rows.instance_id().update(row);
        crate::aoi::refresh_entity(ctx, boss.guid);
        if let Some(guid) = summon(
            ctx,
            &boss,
            NEFARIAN,
            (-7515.644, -1222.698, 534.7169),
            &targets,
        ) {
            if let Some(mut row) = rows.instance_id().find(boss.instance_id) {
                row.dragon = guid;
                rows.instance_id().update(row);
            }
            let _ = mobility::set_active_object(ctx, guid, true);
            if let Some(dragon) = units.guid().find(guid) {
                cast(ctx, &dragon, 17131);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn victor_hides_and_summons_once_at_forty_and_stops_waves_at_forty_two() {
    let mut row = Victor::new(7, 11, 3, 0, 8000);
    row.adds = (100..142).collect();
    assert!(!row.slain(99));
    for id in 100..142 {
        assert!(row.slain(id));
        assert!(!row.slain(id));
        assert_eq!(row.advance(), id == 139);
        assert_eq!(row.phase_two, id >= 139);
        assert_eq!(row.due_ms == u64::MAX, id == 141);
    }
    let restored = Victor::idle(row.instance_id, row.colors);
    assert_eq!(restored.colors, 3);
    assert_eq!(restored.due_ms, u64::MAX);
    assert_eq!((restored.boss, restored.dragon, restored.killed), (0, 0, 0));
    assert!(!restored.phase_two);
    assert!(restored.adds.is_empty());
}
