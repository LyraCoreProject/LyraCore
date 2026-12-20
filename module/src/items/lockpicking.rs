use lyracore_shared::spell::taxonomy::E_OPEN_LOCK;
use spacetimedb::ReducerContext;

use crate::encounter::dungeons::sunken_temple::hakkar;
use crate::gameobject::{LOCK_KIND_ITEM, LOCK_KIND_LOCKTYPE, LOCK_KIND_SKILL};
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
        if entry.kind == LOCK_KIND_LOCKTYPE && u32::try_from(lock_type) == Ok(entry.property) {
            // Only Blasting among non-profession lock types checks the cast bonus.
            if lock_type == 16 && i64::from(bonus) < i64::from(entry.required_skill) {
                return Err(CastRefusalReason::LowCastLevel);
            }
            return Ok(Opening::Key);
        }
        if entry.kind == LOCK_KIND_ITEM
            && entry.property != 0
            && cast_item_entry == Some(entry.property)
        {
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
    cast_item_entry: Option<u32>,
) -> Result<(ItemInstance, Opening), CastRefusalReason> {
    let items = ctx.db.game_item_instance();
    let item = items
        .guid()
        .find(item_guid)
        .filter(|item| item.owner_guid == caster_guid)
        .ok_or(CastRefusalReason::ItemGone)?;
    let opening = opening_for(ctx, caster_guid, effect, &item, cast_item_entry)?;
    Ok((item, opening))
}

fn opening_for(
    ctx: &ReducerContext,
    caster_guid: u64,
    effect: &SpellEffect,
    item: &ItemInstance,
    cast_item_entry: Option<u32>,
) -> Result<Opening, CastRefusalReason> {
    let lock_id = ctx
        .db
        .game_item_template()
        .entry()
        .find(item.entry)
        .map_or(0, |template| template.lock_id);
    if lock_id == 0 || super::dynflags::is_unlocked(ctx, item.guid) {
        return Err(CastRefusalReason::AlreadyOpen);
    }
    opening(ctx, caster_guid, effect, lock_id, cast_item_entry)
}

pub(crate) fn object_opening(
    ctx: &ReducerContext,
    caster_guid: u64,
    effect: &SpellEffect,
    lock_id: u32,
    cast_item_entry: Option<u32>,
    rolls_attempt: bool,
) -> Result<Option<(u32, u32)>, CastRefusalReason> {
    let result = opening(ctx, caster_guid, effect, lock_id, cast_item_entry)?;
    if let Opening::Skill {
        line,
        required,
        value,
    } = result
    {
        if rolls_attempt
            && object_attempt_fails(line, required, value, || {
                crate::conformance_rolls::draw(
                    ctx,
                    crate::conformance_rolls::RollStream::Caster(caster_guid),
                )
            })
        {
            return Err(CastRefusalReason::TryAgain);
        }
    }
    Ok(match (result, cast_item_entry) {
        (Opening::Skill { line, required, .. }, None) => Some((line, required)),
        _ => None,
    })
}

// Spell::CheckCast at cast completion. Max-rank gathering cannot fail, picking still can.
fn object_attempt_fails(line: u32, required: u32, value: i64, draw: impl FnOnce() -> u32) -> bool {
    (line == skill_line::LOCKPICKING || value < 300) && attempt_fails(required, value, draw())
}

fn opening(
    ctx: &ReducerContext,
    caster_guid: u64,
    effect: &SpellEffect,
    lock_id: u32,
    cast_item_entry: Option<u32>,
) -> Result<Opening, CastRefusalReason> {
    let mut entries: Vec<GameLock> = ctx.db.game_lock().by_lock().filter(&lock_id).collect();
    entries.sort_by_key(|entry| entry.index);
    lock_opening(
        &entries,
        effect.p0,
        effect.base_points,
        cast_item_entry,
        |line| crate::skill::skill_value(ctx, caster_guid, line, false),
    )
}

fn check_open_play_time(flags: u32) -> Result<(), CastGateRefusal> {
    if flags & lyracore_shared::constants::player_flags::NO_PLAY_TIME != 0 {
        return Err(CastGateRefusal::other(
            CastRefusalReason::PlayTime,
            "play time exceeded",
        ));
    }
    Ok(())
}

#[test]
fn open_lock_rejects_only_exhausted_play_time() {
    use lyracore_shared::constants::player_flags::{NO_PLAY_TIME, PARTIAL_PLAY_TIME};
    assert!(check_open_play_time(0).is_ok());
    assert!(check_open_play_time(PARTIAL_PLAY_TIME).is_ok());
    assert!(check_open_play_time(NO_PLAY_TIME).is_err());
}

/// The trade session has already resolved the partner's non-transferred slot.
/// The owner keeps the unopened loot. Only the caster gets a skill attempt.
pub(crate) fn pick_trade_lock(
    ctx: &ReducerContext,
    caster: &crate::WorldEntity,
    effect: &SpellEffect,
    item: &ItemInstance,
    commit: bool,
) -> Result<(), CastGateRefusal> {
    check_open_play_time(caster.player_flags)?;
    let caster_guid = caster.guid;
    let refuse = |reason| CastGateRefusal::other(reason, "cannot pick the trade lock");
    let opening = opening_for(ctx, caster_guid, effect, item, None).map_err(refuse)?;
    let Opening::Skill { line, required, .. } = opening else {
        return Err(refuse(CastRefusalReason::BadTargets));
    };
    if commit {
        super::dynflags::unlock(ctx, item);
        crate::skill::gain_lock_skill(ctx, caster_guid, line, required);
    }
    Ok(())
}

fn open_lock_effect(effects: &[SpellEffect]) -> Option<&SpellEffect> {
    effects.iter().find(|effect| effect.kind == E_OPEN_LOCK)
}

// World Source 46417908. Opening (3366) is also used by unrelated keys.
pub(super) fn instance_lock(spell: u32, item: u32) -> Option<u32> {
    match (spell, item) {
        (12253, 10460) => Some(520), // Hakkari Blood
        (3366, 11885) => Some(799),  // Shadowforge Torch
        (13478, 11078) => Some(639), // Relic Coffer Key
        _ => None,
    }
}

pub(super) fn targets_object_lock(effects: &[SpellEffect]) -> bool {
    use lyracore_shared::spell::taxonomy::{T_GAMEOBJECT, T_SCRIPTED};
    open_lock_effect(effects)
        .is_some_and(|effect| matches!(effect.target, T_GAMEOBJECT | T_SCRIPTED))
}

// Disarm Trap and Blackwing Lair suppression devices share Open Lock's
// timer and target checks, but disarm instead of granting loot.
fn disarms(effect: &SpellEffect) -> bool {
    effect.target == lyracore_shared::spell::taxonomy::T_GAMEOBJECT && effect.p0 == 4
}

fn suppression_device(effect: &SpellEffect, object: &crate::GameObject) -> bool {
    effect.spell_id == 1842
        && object.map_id == 469
        && object.instance_id != 0
        && object.template_entry == 179784
}

/// `rolls_attempt` is set once per cast, when it resolves.
pub(crate) fn check_item_lock(
    ctx: &ReducerContext,
    caster_guid: u64,
    effects: &[SpellEffect],
    item_target: Option<u64>,
    cast_item_entry: Option<u32>,
    rolls_attempt: bool,
) -> Result<(), CastGateRefusal> {
    let Some(effect) = open_lock_effect(effects) else {
        return Ok(());
    };
    // Spell::CheckCast rejects Open Lock before any key, skill or object checks.
    use crate::game_world_entity;
    if let Some(caster) = ctx.db.game_world_entity().guid().find(caster_guid) {
        check_open_play_time(caster.player_flags)?;
    }
    if effect.spell_id == crate::instance::molten_core::DOUSE {
        return crate::instance::molten_core::check_douse(
            ctx,
            caster_guid,
            item_target,
            cast_item_entry,
        );
    }
    if let Some((lock, entry)) = cast_item_entry
        .and_then(|entry| instance_lock(effect.spell_id, entry).map(|lock| (lock, entry)))
    {
        let invalid = || {
            CastGateRefusal::other(
                CastRefusalReason::BadTargets,
                "the key needs a matching unused object",
            )
        };
        let target = item_target.ok_or_else(invalid)?;
        let (object, template) =
            crate::gameobject::usable_go(ctx, caster_guid, target).map_err(|_| invalid())?;
        if effect.spell_id == 12253 {
            return (template.lock_id == lock && hakkar::available(ctx, &object))
                .then_some(())
                .ok_or_else(invalid);
        }
        if object.map_id != 230
            || object.instance_id == 0
            || template.lock_id != lock
            || !ctx
                .db
                .game_lock()
                .by_lock()
                .filter(lock)
                .any(|row| row.kind == LOCK_KIND_ITEM && row.property == entry)
            || !crate::instance::run_is_live(ctx, object.instance_id, object.map_id)
            || crate::gameobject::door_or_button_active(ctx, target)
        {
            return Err(invalid());
        }
        return Ok(());
    }
    let Some(item_guid) = item_target else {
        return Ok(());
    };
    let refuse = |reason| {
        CastGateRefusal::other(reason, format!("cannot open the lock of item {item_guid}"))
    };
    if crate::gameobject::is_gameobject_guid(item_guid) && targets_object_lock(effects) {
        let (object, template) = crate::gameobject::opening_target(ctx, caster_guid, item_guid)?;
        if disarms(effect)
            && (template.type_id != lyracore_shared::constants::go_type::TRAP
                || !crate::hunter_trap::shows_to(ctx, &object, caster_guid))
        {
            return Err(refuse(CastRefusalReason::BadTargets));
        }
        if template.lock_id == 0 {
            return Err(refuse(CastRefusalReason::AlreadyOpen));
        }
        crate::gameobject::check_opening_state(
            ctx,
            caster_guid,
            &object,
            &template,
            rolls_attempt,
        )?;
        return object_opening(
            ctx,
            caster_guid,
            effect,
            template.lock_id,
            cast_item_entry,
            rolls_attempt,
        )
        .map(drop)
        .map_err(refuse);
    }
    let (_, opening) =
        item_opening(ctx, caster_guid, effect, item_guid, cast_item_entry).map_err(refuse)?;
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
    cast_item_entry: Option<u32>,
) -> Option<(u8, lyracore_protocol::codec::ExecuteLog)> {
    let (effect, item_guid) = open_lock_effect(effects).zip(item_target)?;
    let guid = crate::native::object::client_id(ctx, item_guid);
    if effect.spell_id == crate::instance::molten_core::DOUSE {
        // The cast gate validated the key. A spell can use a NO_INTERACT object.
        let (go, _) = crate::gameobject::usable_go(ctx, caster_guid, item_guid).ok()?;
        crate::instance::molten_core::use_rune(ctx, caster_guid, go);
    } else if effect.spell_id == 12253 {
        let (go, _) = crate::gameobject::usable_go(ctx, caster_guid, item_guid).ok()?;
        hakkar::douse(ctx, go);
    } else if crate::gameobject::is_gameobject_guid(item_guid)
        && (targets_object_lock(effects) || matches!(effect.spell_id, 3366 | 13478))
    {
        if disarms(effect) {
            let (object, _) =
                crate::gameobject::opening_target(ctx, caster_guid, item_guid).ok()?;
            if suppression_device(effect, &object) {
                crate::gameobject::use_picked_chest(ctx, caster_guid, item_guid).ok()?;
            } else {
                let caster = crate::pass::unit(ctx, caster_guid)?;
                crate::hunter_trap::disarm(ctx, &caster, object);
            }
            return Some(lock_log(effect, guid));
        }
        let opened = crate::gameobject::unlock_by_spell(
            ctx,
            caster_guid,
            item_guid,
            effect,
            cast_item_entry,
        )
        .ok()?;
        if let Some(object) = opened {
            crate::quest::on_gameobject_cast(ctx, caster_guid, &object, effect.spell_id);
        }
    } else {
        let (item, opening) =
            item_opening(ctx, caster_guid, effect, item_guid, cast_item_entry).ok()?;
        super::dynflags::unlock(ctx, &item);
        crate::loot::open_picked_item(ctx, caster_guid, &item);
        if let (Opening::Skill { line, required, .. }, None) = (opening, cast_item_entry) {
            crate::skill::gain_lock_skill(ctx, caster_guid, line, required);
        }
    }
    Some(lock_log(effect, guid))
}

pub(crate) fn lock_log(
    effect: &SpellEffect,
    guid: u64,
) -> (u8, lyracore_protocol::codec::ExecuteLog) {
    let code = if effect.p1 == 59 { 59 } else { 33 };
    (
        effect.effect_index,
        lyracore_protocol::codec::ExecuteLog::Target { effect: code, guid },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rod_of_helcular_requires_the_flames_own_item_lock() {
        let lock = [entry(0, LOCK_KIND_ITEM, 3710, 0)];
        assert_eq!(
            lock_opening(&lock, 5, 0, Some(3710), |_| 0),
            Ok(Opening::Key)
        );
        for item in [None, Some(5068)] {
            assert_eq!(
                lock_opening(&lock, 5, 0, item, |_| 0),
                Err(CastRefusalReason::BadTargets)
            );
        }
    }

    #[test]
    fn opening_matches_the_object_lock_type_and_counts_the_cast_bonus() {
        let lock = [entry(0, LOCK_KIND_LOCKTYPE, 5, 0)];
        assert_eq!(lock_opening(&lock, 5, 0, None, |_| 0), Ok(Opening::Key));
        assert_eq!(
            lock_opening(&lock, 1, 0, None, |_| 300),
            Err(CastRefusalReason::BadTargets)
        );
        let lock = [entry(0, LOCK_KIND_SKILL, skill_line::MINING, 75)];
        assert_eq!(
            lock_opening(&lock, 1, 5, None, |_| 300),
            Err(CastRefusalReason::BadTargets)
        );
        assert!(matches!(
            lock_opening(&lock, 3, 5, None, |_| 70),
            Ok(Opening::Skill { value: 75, .. })
        ));
        assert_eq!(
            lock_opening(
                &[entry(0, LOCK_KIND_LOCKTYPE, 16, 75)],
                16,
                74,
                Some(1),
                |_| 300
            ),
            Err(CastRefusalReason::LowCastLevel)
        );
    }

    #[test]
    fn the_drawing_kit_opens_rune_chests_by_item_entry() {
        for (spell, lock_id, key) in [(12304, 540, 10445), (17432, 1079, 13302), (6805, 98, 5868)] {
            let mut effect = SpellEffect::blank(spell, 0);
            effect.kind = E_OPEN_LOCK;
            effect.target = lyracore_shared::spell::taxonomy::T_GAMEOBJECT;
            effect.p1 = 59;
            assert!(targets_object_lock(&[effect]));
            let mut row = entry(0, LOCK_KIND_ITEM, key, 0);
            row.lock_id = lock_id;
            let lock = [row];
            assert_eq!(
                lock_opening(&lock, 0, 0, Some(key), |_| 0),
                Ok(Opening::Key)
            );
            assert_eq!(
                lock_opening(&lock, 0, 0, Some(key + 1), |_| 300),
                Err(CastRefusalReason::BadTargets)
            );
        }
    }

    #[test]
    fn a_chest_key_can_target_a_locked_object_with_its_own_item_entry() {
        let mut effect = SpellEffect::blank(3366, 0);
        effect.kind = E_OPEN_LOCK;
        effect.target = lyracore_shared::spell::taxonomy::T_SCRIPTED;
        assert!(targets_object_lock(&[effect]));
        let lock = [entry(0, LOCK_KIND_ITEM, 123, 0)];
        assert_eq!(
            lock_opening(&lock, 5, 0, Some(123), |_| 0),
            Ok(Opening::Key)
        );
        assert_eq!(
            lock_opening(&lock, 5, 0, None, |_| 300),
            Err(CastRefusalReason::BadTargets)
        );
    }

    #[test]
    fn open_lock_logs_the_imported_variant_index_and_actual_target() {
        for (p1, code) in [(0, 33), (59, 59)] {
            let mut effect = SpellEffect::blank(1804, 2);
            effect.p1 = p1;
            assert_eq!(
                lock_log(&effect, 123),
                (
                    2,
                    lyracore_protocol::codec::ExecuteLog::Target {
                        effect: code,
                        guid: 123
                    }
                )
            );
        }
    }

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
    fn opening_spell_only_addresses_the_matching_instance_key() {
        assert_eq!(instance_lock(12253, 10460), Some(520));
        assert_eq!(instance_lock(12253, 10465), None);
        assert_eq!(instance_lock(3366, 11885), Some(799));
        assert_eq!(instance_lock(13478, 11078), Some(639));
        assert_eq!(instance_lock(3366, 11078), None);
        assert_eq!(instance_lock(3366, 7146), None);
        assert_eq!(instance_lock(13478, 11885), None);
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
    fn capped_gatherers_skip_the_failure_roll_but_lockpicking_can_still_fail() {
        for line in [skill_line::MINING, skill_line::HERBALISM] {
            assert!(object_attempt_fails(line, 299, 299, || 0));
            assert!(!object_attempt_fails(line, 300, 300, || panic!(
                "no roll at cap"
            )));
        }
        assert!(object_attempt_fails(
            skill_line::LOCKPICKING,
            300,
            300,
            || 24
        ));
        assert!(!object_attempt_fails(
            skill_line::LOCKPICKING,
            300,
            300,
            || 25
        ));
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
