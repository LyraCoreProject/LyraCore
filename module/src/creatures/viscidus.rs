//! Temple of Ahn'Qiraj, vmangos boss_viscidus.cpp.
use super::{
    ahnqiraj::cast,
    eventai::mobility::{self, game_creature_ai_summon_origin, SummonDespawn},
    leg, place_temporary_summon, SummonLocation, TickScope,
};
use crate::spell::tables::game_spell_target_position;
use crate::{
    game_creature_template, game_spell, game_world_entity,
    spell::{self, CreatureSpellStartMode::Triggered},
    time, WorldEntity,
};
use lyracore_shared::constants::{unit_dynamic_flags, unit_flags};
use spacetimedb::{table, ReducerContext, Table};

const TEMPLE: u32 = 531;
pub(crate) const BOSS: u32 = 15299;
pub(super) const GLOB: u32 = 15667;
const TRIGGER: u32 = 15922;
const SLOW: u32 = 26034;
const SLOW_MORE: u32 = 26036;
pub(crate) const FREEZE: u32 = 25937;

#[table(
    accessor = game_viscidus,
    name = "volatile_game_viscidus",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct Viscidus {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub frost_hits: u8,
    #[default(None::<Split>)]
    pub split: Option<Split>,
}

#[derive(spacetimedb::SpacetimeType)]
pub struct Split {
    globs: Vec<u64>,
    hidden: bool,
    grows: u8,
}
crate::outside_table_catalog!(game_viscidus);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_viscidus().creature_guid().delete(guid);
}

fn summon(entry: u32) -> Option<(u64, &'static [u32])> {
    match entry {
        GLOB => Some((4000, &[26633])),
        TRIGGER => Some((3000, &[25989, 26575])),
        _ => None,
    }
}

pub(super) fn created(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.map_id != TEMPLE || unit.instance_id == 0 {
        return;
    }
    let Some((delay, _)) = summon(unit.entry) else {
        return;
    };
    // Neither summon implements AttackStart or MoveInLineOfSight.
    mobility::change_state(ctx, unit.guid, |state| {
        state.react_state = 0;
        state.set_encounter_melee(false);
    });
    ctx.db.game_viscidus().insert(Viscidus {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        due_ms: time::now_ms(ctx) + delay,
        frost_hits: 0,
        split: None,
    });
}

fn prepare_trigger(unit: &mut WorldEntity) {
    unit.faction_template = 14;
    unit.unit_flags |= unit_flags::NOT_ATTACKABLE_1;
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let due: Vec<_> = ctx
        .db
        .game_viscidus()
        .by_due()
        .filter(..=time::now_ms(ctx))
        .filter(|row| scope.owns(row.creature_guid, row.instance_id))
        .collect();
    for row in due {
        if row.split.is_some() {
            advance_split(ctx, row);
            continue;
        }
        // Consume before casting, including on refusal or a nested callback.
        forget(ctx, row.creature_guid);
        let Some(mut unit) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.creature_guid)
            .filter(|u| !u.dead && u.map_id == TEMPLE && u.instance_id == row.instance_id)
        else {
            continue;
        };
        let Some((_, spells)) = summon(unit.entry) else {
            continue;
        };
        if unit.entry == TRIGGER {
            prepare_trigger(&mut unit);
            unit = unit.update(ctx);
            crate::aoi::refresh_entity(ctx, unit.guid);
        }
        for &id in spells {
            cast(ctx, &unit, id, unit.guid, Triggered);
        }
    }
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == BOSS && unit.map_id == TEMPLE && unit.instance_id != 0 {
        let row = ctx.db.game_viscidus().creature_guid().find(unit.guid);
        forget(ctx, unit.guid);
        if let Some(row) = row {
            if let Some(split) = row.split {
                for guid in split.globs {
                    let _ = mobility::force_despawn(ctx, guid, 0);
                }
                restore(ctx, unit.guid, split.hidden);
            }
            if let (Some(template), Some(mut current)) = (
                ctx.db.game_creature_template().entry().find(BOSS),
                ctx.db.game_world_entity().guid().find(unit.guid),
            ) {
                current.scale_x =
                    super::catalogue::native_scale(ctx, &template, current.native_display_id);
                current.update(ctx);
            }
        }
        spell::spellbook::strip_spell_auras(ctx, unit.guid, &[SLOW, SLOW_MORE, FREEZE]);
    }
}

pub(crate) fn boss(unit: &WorldEntity) -> bool {
    unit.entry == BOSS && unit.map_id == TEMPLE && unit.instance_id != 0 && !unit.dead
}

pub(crate) fn hidden(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    boss(unit)
        && ctx
            .db
            .game_viscidus()
            .creature_guid()
            .find(unit.guid)
            .and_then(|r| r.split)
            .is_some_and(|s| s.hidden)
}

#[derive(Debug, PartialEq, Eq)]
enum Shatter {
    Count,
    Announce(u32),
    Explode,
}

fn shatter(hit: i32) -> Shatter {
    match hit {
        50 => Shatter::Announce(11346),
        100 => Shatter::Announce(11347),
        150 => Shatter::Explode,
        _ => Shatter::Count,
    }
}

fn physical(source: Option<(u32, u8)>) -> bool {
    source.is_none_or(|(id, mask)| id != 5019 && mask == 1)
}

// Count on the dummy Aura itself so a thaw discards partial progress.
pub(crate) fn frozen_hit(
    ctx: &ReducerContext,
    aura: &crate::Aura,
    source: Option<(u32, u8)>,
) -> bool {
    if !physical(source) {
        return false;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(aura.target_guid)
        .filter(boss)
    else {
        return false;
    };
    let mut next = aura.clone();
    next.amount_remaining += 1;
    match shatter(next.amount_remaining) {
        Shatter::Count => {}
        Shatter::Announce(text) => {
            crate::encounter::dungeons::dialogue::say_by_guid(ctx, unit.guid, text)
        }
        Shatter::Explode => {
            spell::spellbook::strip_spell_auras(ctx, unit.guid, &[FREEZE]);
            cast(ctx, &unit, 25938, unit.guid, Triggered);
            return true;
        }
    }
    next.update(ctx);
    true
}

fn glob_count(health: u32, max: u32) -> u32 {
    (u64::from(health.min(max)) * 20 / u64::from(max.max(1))) as u32
}

fn after_loss(health: u32, max: u32) -> u32 {
    health
        .checked_sub(max / 20)
        .filter(|&hp| hp > 0)
        .unwrap_or((max / 100).max(1))
}

pub(crate) fn effect(ctx: &ReducerContext, caster: u64, id: u32) -> bool {
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(caster).filter(boss) else {
        return false;
    };
    match id {
        25938 => explode(ctx, unit),
        26003 => cast(ctx, &unit, 26002, caster, Triggered),
        26002 => {
            crate::combat::death::force_creature_death(ctx, caster);
        }
        25865..=25884 => summon_glob(ctx, &unit, id),
        27934 => {
            unit.health = after_loss(unit.health, unit.max_health);
            unit.update(ctx);
        }
        25904 => {
            if let Some(to) = ctx
                .db
                .game_spell_target_position()
                .spell_id()
                .find(id)
                .filter(|p| p.map_id == TEMPLE)
            {
                unit.place(to.x, to.y, to.z, crate::world::MoveClock::Unchanged)
                    .unexplored();
                unit.turn(1.68);
                leg::park_facing(ctx, &unit.update(ctx), 1.68);
            }
        }
        _ => return false,
    }
    true
}

fn feign(unit: &mut WorldEntity, active: bool) {
    if active {
        unit.unit_flags |= unit_flags::SPAWNING;
        unit.dynamic_flags |= unit_dynamic_flags::DEAD;
    } else {
        unit.unit_flags &= !unit_flags::SPAWNING;
        unit.dynamic_flags &= !unit_dynamic_flags::DEAD;
    }
}

fn explode(ctx: &ReducerContext, unit: WorldEntity) {
    let guid = unit.guid;
    let count = glob_count(unit.health, unit.max_health);
    if count == 0 {
        cast(ctx, &unit, 26003, guid, Triggered);
        return;
    }
    let rows = ctx.db.game_viscidus();
    if rows
        .creature_guid()
        .find(guid)
        .is_some_and(|r| r.split.is_some())
    {
        return;
    }
    crate::combat::engage::script_combat_stop(ctx, &unit);
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid).filter(boss) else {
        return;
    };
    leg::stop(ctx, &mut unit);
    feign(&mut unit, true);
    let unit = unit.update(ctx);
    mobility::change_state(ctx, guid, |state| {
        state.react_state = 0;
        state.set_encounter_melee(false);
    });
    forget(ctx, guid);
    rows.insert(Viscidus {
        creature_guid: guid,
        instance_id: unit.instance_id,
        due_ms: time::now_ms(ctx) + 2500,
        frost_hits: 0,
        split: Some(Split {
            globs: Vec::new(),
            hidden: false,
            grows: 0,
        }),
    });
    // EffectDummy casts the visual. Boss SpellHit casts the individual summons.
    cast(ctx, &unit, 25885, guid, Triggered);
    for id in 25865..25865 + count {
        cast(ctx, &unit, id, guid, Triggered);
    }
}

fn summon_glob(ctx: &ReducerContext, unit: &WorldEntity, id: u32) {
    let rows = ctx.db.game_viscidus();
    let Some(mut row) = rows.creature_guid().find(unit.guid) else {
        return;
    };
    let Some(split) = &mut row.split else {
        return;
    };
    let Some(to) = ctx
        .db
        .game_spell_target_position()
        .spell_id()
        .find(id)
        .filter(|p| p.map_id == TEMPLE)
    else {
        return;
    };
    let Some(spell) = ctx.db.game_spell().spell_id().find(id) else {
        return;
    };
    let location = SummonLocation {
        x: to.x,
        y: to.y,
        z: to.z,
        orientation: crate::world::position(ctx, unit).orientation,
        despawn: SummonDespawn::TimedDeath,
        lifetime_ms: spell.duration_ms,
    };
    let Ok(guid) = place_temporary_summon(ctx, unit, GLOB, location) else {
        return;
    };
    let movement = leg::ScriptedMove {
        to: (-7993.956, 926.309, -52.699),
        run: true,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(1),
    };
    if movement.start(ctx, guid).is_err() {
        let _ = mobility::force_despawn(ctx, guid, 0);
        return;
    }
    split.globs.push(guid);
    rows.creature_guid().update(row);
}

fn restore(ctx: &ReducerContext, guid: u64, hidden: bool) {
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid).filter(boss) else {
        return;
    };
    feign(&mut unit, false);
    let unit = unit.update(ctx);
    if hidden {
        cast(ctx, &unit, 25904, guid, Triggered);
    }
    mobility::change_state(ctx, guid, |state| {
        state.react_state = 2;
        state.set_encounter_melee(true);
    });
    crate::aoi::refresh_entity(ctx, guid);
}

fn advance_split(ctx: &ReducerContext, mut row: Viscidus) {
    let guid = row.creature_guid;
    let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid).filter(boss) else {
        forget(ctx, guid);
        return;
    };
    let Some(split) = &mut row.split else {
        return;
    };
    if split.globs.is_empty() && split.grows == 0 {
        forget(ctx, guid);
        restore(ctx, guid, false);
        return;
    }
    let hide = !split.hidden && !split.globs.is_empty();
    if hide {
        split.hidden = true;
        unit.scale_x -= 0.04 * split.globs.len() as f32;
    }
    let grow = split.grows > 0;
    if grow {
        split.grows -= 1;
        unit.scale_x += 0.04;
    }
    row.due_ms = if split.grows > 0 {
        time::now_ms(ctx) + 150
    } else {
        u64::MAX
    };
    if split.globs.is_empty() && split.grows == 0 {
        row.split = None;
    }
    ctx.db.game_viscidus().creature_guid().update(row);
    let unit = unit.update(ctx);
    if hide {
        crate::aoi::refresh_entity(ctx, guid);
    }
    if grow {
        cast(ctx, &unit, 25897, guid, Triggered);
    }
}

pub(super) fn arrived(ctx: &ReducerContext, glob: &WorldEntity) {
    if glob.dead {
        return;
    }
    let Some(origin) = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(glob.guid)
    else {
        return;
    };
    let Some(owner) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(origin.summoner_guid)
        .filter(boss)
    else {
        return;
    };
    finish_glob(ctx, &owner, glob, GlobEnd::Rejoin);
}

enum GlobEnd {
    Death,
    Rejoin,
    Despawn,
}

pub(super) fn glob_left(ctx: &ReducerContext, owner: &WorldEntity, glob: &WorldEntity, died: bool) {
    finish_glob(
        ctx,
        owner,
        glob,
        if died {
            GlobEnd::Death
        } else {
            GlobEnd::Despawn
        },
    );
}

fn finish_glob(ctx: &ReducerContext, owner: &WorldEntity, glob: &WorldEntity, end: GlobEnd) {
    if !boss(owner) || owner.instance_id != glob.instance_id || glob.map_id != TEMPLE {
        return;
    }
    let rows = ctx.db.game_viscidus();
    let Some(mut row) = rows.creature_guid().find(owner.guid) else {
        return;
    };
    let Some((last, hidden)) = row.release(glob.guid, &end, time::now_ms(ctx)) else {
        return;
    };
    // Claim before nested spell, death or despawn callbacks.
    rows.creature_guid().update(row);
    match end {
        GlobEnd::Death => cast(ctx, owner, 27934, owner.guid, Triggered),
        GlobEnd::Rejoin => {
            cast(ctx, glob, 25896, owner.guid, Triggered);
            let _ = mobility::force_despawn(ctx, glob.guid, 650);
        }
        GlobEnd::Despawn => {}
    }
    if last {
        restore(ctx, owner.guid, hidden);
    }
}

impl Viscidus {
    fn release(&mut self, guid: u64, end: &GlobEnd, now: u64) -> Option<(bool, bool)> {
        let split = self.split.as_mut()?;
        let index = split.globs.iter().position(|&id| id == guid)?;
        split.globs.swap_remove(index);
        let last = split.globs.is_empty();
        let hidden = split.hidden;
        if matches!(end, GlobEnd::Rejoin) {
            split.grows += 1;
            if hidden || last {
                self.due_ms = self.due_ms.min(now + 150);
            }
        }
        if last {
            split.hidden = false;
            if split.grows == 0 {
                self.split = None;
                self.due_ms = u64::MAX;
            }
        }
        Some((last, hidden))
    }
}

// SpellHit refreshes the slow on every hit in its range. Only the transition
// announces a new stage and removes its predecessor.
fn frost_hit(hits: &mut u8) -> Option<(u32, Option<u32>, Option<u32>)> {
    *hits += 1;
    Some(match *hits {
        1..=99 => return None,
        100 => (SLOW, Some(11343), None),
        101..=149 => (SLOW, None, None),
        150 => (SLOW_MORE, Some(11345), Some(SLOW)),
        151..=199 => (SLOW_MORE, None, None),
        _ => {
            *hits = 0;
            (FREEZE, Some(11695), Some(SLOW_MORE))
        }
    })
}

pub(crate) fn spell_hit(ctx: &ReducerContext, unit: &WorldEntity, school_mask: u32) {
    if !boss(unit) || school_mask != 1 << 4 || spell::has_aura(ctx, unit.guid, FREEZE) {
        return;
    }
    let rows = ctx.db.game_viscidus();
    let mut row = rows.creature_guid().find(unit.guid).unwrap_or_else(|| {
        rows.insert(Viscidus {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms: u64::MAX,
            frost_hits: 0,
            split: None,
        })
    });
    if row.split.as_ref().is_some_and(|s| !s.globs.is_empty()) {
        return;
    }
    let stage = frost_hit(&mut row.frost_hits);
    rows.creature_guid().update(row);
    let Some((id, text, remove)) = stage else {
        return;
    };
    if let Some(text) = text {
        crate::encounter::dungeons::dialogue::say_by_guid(ctx, unit.guid, text);
    }
    if let Some(previous) = remove {
        spell::spellbook::strip_spell_auras(ctx, unit.guid, &[previous]);
    }
    cast(ctx, unit, id, unit.guid, Triggered);
}

#[test]
fn viscidus_refreshes_slows_but_announces_only_transitions() {
    let mut hits = 0;
    for _ in 1..100 {
        assert_eq!(frost_hit(&mut hits), None);
    }
    assert_eq!(frost_hit(&mut hits), Some((26034, Some(11343), None)));
    for _ in 101..150 {
        assert_eq!(frost_hit(&mut hits), Some((26034, None, None)));
    }
    assert_eq!(
        frost_hit(&mut hits),
        Some((26036, Some(11345), Some(26034)))
    );
    for _ in 151..200 {
        assert_eq!(frost_hit(&mut hits), Some((26036, None, None)));
    }
    assert_eq!(
        frost_hit(&mut hits),
        Some((25937, Some(11695), Some(26036)))
    );
    assert_eq!(hits, 0);
    assert_eq!(frost_hit(&mut hits), None);
}

#[test]
fn viscidus_summons_delay_speed_and_cast_cloud_before_toxin() {
    assert_eq!(summon(15667), Some((4000, &[26633][..])));
    assert_eq!(summon(15922), Some((3000, &[25989, 26575][..])));
    assert_eq!(summon(15299), None);

    let mut trigger = WorldEntity::blank(1, TEMPLE, 1, [0.0; 4]);
    trigger.entry = TRIGGER;
    trigger.faction_template = 89;
    trigger.unit_flags = 0x0200_0000;
    prepare_trigger(&mut trigger);
    assert_eq!(trigger.faction_template, 14);
    assert_eq!(trigger.unit_flags, 0x0200_0080);
}

#[test]
fn viscidus_explodes_at_five_percent_and_only_physical_hits_shatter() {
    let stages: Vec<_> = (1..=150)
        .map(|hit| (hit, shatter(hit)))
        .filter(|(_, stage)| *stage != Shatter::Count)
        .collect();
    assert_eq!(
        stages,
        [
            (50, Shatter::Announce(11346)),
            (100, Shatter::Announce(11347)),
            (150, Shatter::Explode)
        ]
    );
    assert!(physical(None));
    assert!(physical(Some((78, 1))));
    assert!(!physical(Some((5019, 1))));
    assert!(!physical(Some((116, 16))));
    assert_eq!(glob_count(49, 1000), 0);
    assert_eq!(glob_count(50, 1000), 1);
    assert_eq!(glob_count(999, 1000), 19);
    assert_eq!(glob_count(u32::MAX, u32::MAX), 20);
    assert_eq!(after_loss(51, 1000), 1);
    assert_eq!(after_loss(50, 1000), 10);
    assert_eq!(after_loss(49, 1000), 10);
    let mut unit = WorldEntity::blank(1, TEMPLE, 1, [0.; 4]);
    unit.entry = BOSS;
    unit.unit_flags = 0x80;
    unit.dynamic_flags = 1;
    feign(&mut unit, true);
    assert_eq!(unit.unit_flags, 0x82);
    assert_eq!(unit.dynamic_flags, 1 | unit_dynamic_flags::DEAD);
    assert!(!unit.dead);
    feign(&mut unit, false);
    assert_eq!((unit.unit_flags, unit.dynamic_flags), (0x80, 1));
    unit.dead = true;
    assert!(!boss(&unit));
}

#[test]
fn viscidus_counts_each_glob_once_and_keeps_pending_growth_after_reform() {
    let mut row = Viscidus {
        creature_guid: 1,
        instance_id: 7,
        due_ms: u64::MAX,
        frost_hits: 0,
        split: Some(Split {
            globs: vec![2, 3],
            hidden: true,
            grows: 0,
        }),
    };
    assert_eq!(row.release(4, &GlobEnd::Death, 10), None);
    assert_eq!(row.release(2, &GlobEnd::Rejoin, 10), Some((false, true)));
    assert_eq!(row.due_ms, 160);
    assert_eq!(row.release(2, &GlobEnd::Despawn, 11), None);
    assert_eq!(row.release(3, &GlobEnd::Death, 12), Some((true, true)));
    assert_eq!(row.release(3, &GlobEnd::Despawn, 13), None);
    let split = row.split.unwrap();
    assert_eq!(split.grows, 1);
    assert!(!split.hidden);
    assert!(split.globs.is_empty());
}
