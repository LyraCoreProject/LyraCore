//! Temple of Ahn'Qiraj, vmangos boss_viscidus.cpp.
use super::{ahnqiraj::cast, eventai::mobility, TickScope};
use crate::{
    game_world_entity,
    spell::{self, CreatureSpellStartMode::Triggered},
    time, WorldEntity,
};
use spacetimedb::{table, ReducerContext, Table};

const TEMPLE: u32 = 531;
pub(crate) const BOSS: u32 = 15299;
const GLOB: u32 = 15667;
const TRIGGER: u32 = 15922;
const SLOW: u32 = 26034;
const SLOW_MORE: u32 = 26036;
const FREEZE: u32 = 25937;
const NOT_ATTACKABLE_1: u32 = 0x80;

#[table(accessor = game_viscidus, index(accessor = by_due, btree(columns = [due_ms])))]
pub struct Viscidus {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub frost_hits: u8,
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
        state.melee_enabled = false;
    });
    ctx.db.game_viscidus().insert(Viscidus {
        creature_guid: unit.guid,
        instance_id: unit.instance_id,
        due_ms: time::now_ms(ctx) + delay,
        frost_hits: 0,
    });
}

fn prepare_trigger(unit: &mut WorldEntity) {
    unit.faction_template = 14;
    unit.unit_flags |= NOT_ATTACKABLE_1;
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
        forget(ctx, unit.guid);
        spell::spellbook::strip_spell_auras(ctx, unit.guid, &[SLOW, SLOW_MORE, FREEZE]);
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
    if unit.entry != BOSS
        || unit.map_id != TEMPLE
        || unit.instance_id == 0
        || unit.dead
        || school_mask != 1 << 4
        || spell::has_aura(ctx, unit.guid, FREEZE)
    {
        return;
    }
    let rows = ctx.db.game_viscidus();
    let mut row = rows.creature_guid().find(unit.guid).unwrap_or_else(|| {
        rows.insert(Viscidus {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms: u64::MAX,
            frost_hits: 0,
        })
    });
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
