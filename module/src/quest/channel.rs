//! Spell::update keeps the original hit list until a channel finishes. Area
//! membership and the set of surviving Auras can both change during the cast.
use super::*;
use spacetimedb::Timestamp;

#[table(
    accessor = game_quest_channel,
    name = "volatile_game_quest_channel",
    index(accessor = by_end, btree(columns = [ends_at])),
)]
pub struct QuestChannel {
    #[primary_key]
    pub(crate) caster: u64,
    spell: u32,
    ends_at: Timestamp,
    targets: Vec<u64>,
}
crate::outside_table_catalog!(game_quest_channel);

fn hit_list(caster: u64, landed: &[(u64, u8)], object: Option<u64>) -> Vec<u64> {
    let mut targets = Vec::new();
    for guid in landed.iter().map(|&(guid, _)| guid).chain(object) {
        if guid != 0 && guid != caster && !targets.contains(&guid) {
            targets.push(guid);
        }
    }
    targets
}

pub(crate) fn begin(
    ctx: &ReducerContext,
    caster: u64,
    spell: &crate::Spell,
    landed: &[(u64, u8)],
    object: Option<&crate::GameObject>,
) {
    if spell.duration_ms == u32::MAX
        || ctx
            .db
            .game_quest_cast_objective()
            .by_spell()
            .filter(spell.spell_id)
            .next()
            .is_none()
    {
        return;
    }
    let targets = hit_list(caster, landed, object.map(|go| go.guid));
    if targets.is_empty() || crate::loot::tag::controlling_character(ctx, caster).is_none() {
        return;
    }
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let row = QuestChannel {
        caster,
        spell: spell.spell_id,
        targets,
        ends_at: Timestamp::from_micros_since_unix_epoch(now + i64::from(spell.duration_ms) * 1000),
    };
    let rows = ctx.db.game_quest_channel();
    rows.caster().delete(caster);
    if spell.duration_ms == 0 {
        award(ctx, row);
    } else {
        crate::spell::periodic_tick::arm(ctx, row.ends_at.to_micros_since_unix_epoch());
        rows.insert(row);
    }
}

pub(crate) fn active(ctx: &ReducerContext, caster: u64) -> Option<u32> {
    ctx.db
        .game_quest_channel()
        .caster()
        .find(caster)
        .map(|row| row.spell)
}

pub(crate) fn deadline(ctx: &ReducerContext, caster: u64, spell: u32) -> Option<Timestamp> {
    ctx.db
        .game_quest_channel()
        .caster()
        .find(caster)
        .filter(|row| row.spell == spell)
        .map(|row| row.ends_at)
}

pub(crate) fn shorten(ctx: &ReducerContext, caster: u64, spell: u32, end: Timestamp) {
    let rows = ctx.db.game_quest_channel();
    if let Some(mut row) = rows
        .caster()
        .find(caster)
        .filter(|row| row.spell == spell && end < row.ends_at)
    {
        crate::spell::periodic_tick::arm(ctx, end.to_micros_since_unix_epoch());
        row.ends_at = end;
        rows.caster().update(row);
    }
}

pub(crate) fn cancel(ctx: &ReducerContext, caster: u64, spell: u32) -> bool {
    active(ctx, caster) == Some(spell) && ctx.db.game_quest_channel().caster().delete(caster)
}

pub(crate) fn advance(ctx: &ReducerContext, now: Timestamp) {
    let rows = ctx.db.game_quest_channel();
    let due: Vec<_> = rows.by_end().filter(..=now).collect();
    for row in due {
        if cancel(ctx, row.caster, row.spell) {
            award(ctx, row);
        }
    }
    let next = crate::spell::periodic_tick::earliest(i64::MAX, |before| {
        rows.by_end()
            .filter(now..Timestamp::from_micros_since_unix_epoch(before))
            .next()
            .map(|row| row.ends_at.to_micros_since_unix_epoch())
    });
    if let Some(end) = next {
        crate::spell::periodic_tick::arm(ctx, end);
    }
}

fn award(ctx: &ReducerContext, row: QuestChannel) {
    let Ok(caster) = crate::helpers::live_entity(ctx, row.caster) else {
        return;
    };
    let Some(player) = crate::loot::tag::controlling_character(ctx, row.caster) else {
        return;
    };
    let scope = (caster.map_id, caster.instance_id);
    for guid in row.targets {
        if crate::gameobject::is_gameobject_guid(guid) {
            if let Some(go) = ctx
                .db
                .game_gameobject()
                .guid()
                .find(guid)
                .filter(|go| !go.despawned && (go.map_id, go.instance_id) == scope)
            {
                super::on_gameobject_cast(ctx, player, &go, row.spell);
            }
        } else if ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|unit| (unit.map_id, unit.instance_id) == scope)
        {
            super::on_creature_spell_hit(ctx, row.caster, guid, row.spell);
        }
    }
}

#[test]
fn a_channel_retains_each_hit_once_including_objects_and_units_without_auras() {
    let object = crate::gameobject::gameobject_guid(9);
    assert_eq!(
        hit_list(1, &[(1, 0), (8, 0), (4, 0), (8, 1), (0, 2)], Some(object)),
        vec![8, 4, object]
    );
    assert_eq!(hit_list(1, &[], Some(object)), vec![object]);
    assert!(hit_list(1, &[(1, 0)], None).is_empty());
}
