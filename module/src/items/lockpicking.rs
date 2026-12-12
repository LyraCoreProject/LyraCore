use lyracore_shared::spell::taxonomy::E_OPEN_LOCK;
use spacetimedb::ReducerContext;

use crate::gameobject::{LOCK_KIND_ITEM, LOCK_KIND_SKILL};
use crate::skill::skill_line;
use crate::spell::{CastGateRefusal, CastRefusalReason};
use crate::{game_item_instance, game_item_template, game_lock, GameLock};
use crate::{ItemInstance, SpellEffect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opening {
    Key,
    Skill {
        line: u32,
        required: u32,
        value: i64,
    },
}

// LockType.dbc ids, which `game_lock` keeps as SkillLine ids.
fn lock_type_skill_line(lock_type: i32) -> Option<u32> {
    match lock_type {
        1 => Some(skill_line::LOCKPICKING),
        2 => Some(skill_line::HERBALISM),
        3 => Some(skill_line::MINING),
        _ => None,
    }
}

/// vmangos `Spell::CanOpenLock`; a cast from an item adds no skill of its own to `bonus`.
fn lock_opening(
    entries: &[GameLock],
    lock_type: i32,
    bonus: i32,
    cast_item_entry: Option<u32>,
    skill_value: impl Fn(u32) -> u32,
) -> Result<Opening, CastRefusalReason> {
    let wanted = lock_type_skill_line(lock_type);
    for entry in entries {
        if entry.kind == LOCK_KIND_ITEM && cast_item_entry == Some(entry.property) {
            return Ok(Opening::Key);
        }
        if entry.kind == LOCK_KIND_SKILL && wanted == Some(entry.property) {
            let own = match cast_item_entry {
                Some(_) => 0,
                None => skill_value(entry.property),
            };
            let value = i64::from(own) + i64::from(bonus);
            if value < i64::from(entry.required_skill) {
                return Err(CastRefusalReason::LowCastLevel);
            }
            return Ok(Opening::Skill {
                line: entry.property,
                required: entry.required_skill,
                value,
            });
        }
    }
    Err(CastRefusalReason::BadTargets)
}

/// vmangos `Spell::CheckCast`: fails when the lock beats `irand(value - 25, value + 37)`.
fn attempt_fails(required: u32, value: i64, draw: u32) -> bool {
    i64::from(required) > value - 25 + i64::from(draw % 63)
}

fn item_opening(
    ctx: &ReducerContext,
    caster_guid: u64,
    effect: &SpellEffect,
    item_guid: u64,
    cast_item: Option<u64>,
) -> Result<(ItemInstance, Opening), CastRefusalReason> {
    let items = ctx.db.game_item_instance();
    let item = items
        .guid()
        .find(item_guid)
        .filter(|item| item.owner_guid == caster_guid)
        .ok_or(CastRefusalReason::ItemGone)?;
    let lock_id = ctx
        .db
        .game_item_template()
        .entry()
        .find(item.entry)
        .map_or(0, |template| template.lock_id);
    if lock_id == 0 || super::dynflags::is_unlocked(ctx, item.guid) {
        return Err(CastRefusalReason::AlreadyOpen);
    }
    let mut entries: Vec<GameLock> = ctx.db.game_lock().by_lock().filter(&lock_id).collect();
    entries.sort_by_key(|entry| entry.index);
    let cast_item_entry = cast_item
        .and_then(|guid| items.guid().find(guid))
        .map(|key| key.entry);
    let opening = lock_opening(
        &entries,
        effect.p0,
        effect.base_points,
        cast_item_entry,
        |line| crate::skill::skill_value(ctx, caster_guid, line, false),
    )?;
    Ok((item, opening))
}

fn open_lock_effect(effects: &[SpellEffect]) -> Option<&SpellEffect> {
    effects.iter().find(|effect| effect.kind == E_OPEN_LOCK)
}

/// `rolls_attempt` is set once per cast, when it resolves.
pub(crate) fn check_item_lock(
    ctx: &ReducerContext,
    caster_guid: u64,
    effects: &[SpellEffect],
    item_target: Option<u64>,
    cast_item: Option<u64>,
    rolls_attempt: bool,
) -> Result<(), CastGateRefusal> {
    let Some(effect) = open_lock_effect(effects) else {
        return Ok(());
    };
    if effect.spell_id == crate::instance::molten_core::DOUSE {
        return crate::instance::molten_core::check_douse(ctx, caster_guid, item_target, cast_item);
    }
    let Some(item_guid) = item_target else {
        return Ok(());
    };
    let refuse = |reason| {
        CastGateRefusal::other(reason, format!("cannot open the lock of item {item_guid}"))
    };
    let (_, opening) =
        item_opening(ctx, caster_guid, effect, item_guid, cast_item).map_err(refuse)?;
    if let Opening::Skill {
        required, value, ..
    } = opening
    {
        let stream = crate::conformance_rolls::RollStream::Caster(caster_guid);
        if rolls_attempt
            && attempt_fails(required, value, crate::conformance_rolls::draw(ctx, stream))
        {
            return Err(refuse(CastRefusalReason::TryAgain));
        }
    }
    Ok(())
}

/// vmangos `Spell::EffectOpenLock` on an Item; only an own-skill cast can raise the skill.
pub(crate) fn unlock_item_target(
    ctx: &ReducerContext,
    caster_guid: u64,
    effects: &[SpellEffect],
    item_target: Option<u64>,
    cast_item: Option<u64>,
) {
    let Some((effect, item_guid)) = open_lock_effect(effects).zip(item_target) else {
        return;
    };
    if effect.spell_id == crate::instance::molten_core::DOUSE {
        crate::instance::molten_core::douse(ctx, caster_guid, item_guid);
        return;
    }
    let Ok((item, opening)) = item_opening(ctx, caster_guid, effect, item_guid, cast_item) else {
        return;
    };
    super::dynflags::unlock(ctx, &item);
    crate::loot::open_picked_item(ctx, caster_guid, &item);
    if let (Opening::Skill { line, required, .. }, None) = (opening, cast_item) {
        crate::skill::gain_lock_skill(ctx, caster_guid, line, required);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(index: u8, kind: u8, property: u32, required_skill: u32) -> GameLock {
        GameLock {
            id: u64::from(index),
            lock_id: 1,
            index,
            kind,
            property,
            required_skill,
        }
    }

    #[test]
    fn a_lock_opens_to_the_casters_skill_plus_the_spells_bonus() {
        let lockbox = [entry(1, LOCK_KIND_SKILL, skill_line::LOCKPICKING, 70)];
        let pick = |skill| lock_opening(&lockbox, 1, 5, None, |_| skill);
        assert_eq!(pick(64), Err(CastRefusalReason::LowCastLevel));
        assert_eq!(
            pick(65),
            Ok(Opening::Skill {
                line: skill_line::LOCKPICKING,
                required: 70,
                value: 70
            })
        );
    }

    #[test]
    fn a_skeleton_key_opens_with_its_own_bonus_alone() {
        let lockbox = [entry(1, LOCK_KIND_SKILL, skill_line::LOCKPICKING, 70)];
        assert_eq!(
            lock_opening(&lockbox, 1, 25, Some(15869), |_| 300),
            Err(CastRefusalReason::LowCastLevel)
        );
    }

    #[test]
    fn a_locks_own_key_opens_it_and_another_item_does_not() {
        let satchel = [
            entry(0, LOCK_KIND_ITEM, 7208, 0),
            entry(1, LOCK_KIND_SKILL, skill_line::LOCKPICKING, 1),
        ];
        assert_eq!(
            lock_opening(&satchel, 1, 1, Some(7208), |_| 0),
            Ok(Opening::Key)
        );
        assert_eq!(
            lock_opening(&satchel, 16, 150, Some(4367), |_| 0),
            Err(CastRefusalReason::BadTargets)
        );
    }

    #[test]
    fn a_blasting_charge_does_not_open_a_lockpicking_lock() {
        let lockbox = [entry(1, LOCK_KIND_SKILL, skill_line::LOCKPICKING, 1)];
        assert_eq!(
            lock_opening(&lockbox, 16, 150, Some(4367), |_| 0),
            Err(CastRefusalReason::BadTargets)
        );
    }

    #[test]
    fn an_attempt_stops_failing_25_points_above_the_lock() {
        assert!((0..63).all(|draw| !attempt_fails(70, 95, draw)));
        assert!(attempt_fails(70, 94, 0));
        assert_eq!(
            (0..63).filter(|draw| attempt_fails(70, 70, *draw)).count(),
            25
        );
    }
}
