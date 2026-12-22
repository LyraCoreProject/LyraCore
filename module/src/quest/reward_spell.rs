use spacetimedb::{table, ReducerContext, Table};

use super::{GiverKind, QuestTemplate};
use crate::spell::cast::resolve::cast_trigger_request;
use crate::spell::delayed_script::{RewardCast, SpellAction};
use crate::spell::{
    CastRequest, LoadedSpell, A_PERIODIC_SELF_TRIGGER, E_CREATE_ITEM, E_LEARN_SPELL, T_TARGET_ALLY,
};
use crate::{
    game_item_template, game_spell, game_spell_effect, game_world_entity, Aura, SpellEffect,
    WorldEntity,
};

/// What a Character has still to get of a quest's reward spell. [`arrived`] takes off what it got,
/// and each World Entry casts the rest.
#[table(
    accessor = game_quest_reward_spell,
    index(accessor = by_character, btree(columns = [character_guid]))
)]
pub struct QuestRewardSpell {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub spell_id: u32,
    /// A bit for the index of each effect that is owed.
    pub effects: u8,
}

crate::outside_table_catalog!(game_quest_reward_spell);

crate::character_owned!(delete, fn sweep_delete_game_quest_reward_spell(ctx, character_guid) {
    ctx.db.game_quest_reward_spell().by_character().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_quest_reward_spell(ctx, character_guid, io) {
    table = game_quest_reward_spell,
    by = by_character,
    remint = id,
});

/// A creature ender casts a learn, create-item or `T_TARGET_ALLY` spell; docs/schema.md has why.
pub(super) fn grant(
    ctx: &ReducerContext,
    tmpl: &QuestTemplate,
    character_guid: u64,
    ender_guid: u64,
    ender: &GiverKind,
) {
    let spell_id = if tmpl.reward_spell_cast != 0 {
        tmpl.reward_spell_cast
    } else {
        tmpl.reward_spell
    };
    if spell_id == 0 {
        return;
    }
    let owed = owe(ctx, character_guid, spell_id);
    let ender_casts = matches!(ender, GiverKind::Creature(_))
        && ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(&spell_id)
            .any(|e| matches!(e.kind, E_LEARN_SPELL | E_CREATE_ITEM) || e.target == T_TARGET_ALLY);
    let caster_guid = if ender_casts {
        ender_guid
    } else {
        character_guid
    };
    let Some(caster) = ctx.db.game_world_entity().guid().find(caster_guid) else {
        return;
    };
    // Spell::prepare schedules timed triggers without taking a normal cast slot.
    if let Some(header) = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .filter(|h| !h.channelled())
    {
        let delay = crate::spell::spell_modified_value(
            ctx,
            caster_guid,
            crate::spell::SPELLMOD_OP_CASTING_TIME,
            &header,
            header.ranked_cast_time(ctx, &caster),
        );
        if delay != 0 {
            SpellAction::QuestReward(RewardCast {
                owed: owed.id,
                delay,
            })
            .queue(ctx, caster_guid, character_guid);
            return;
        }
    }
    cast(ctx, &caster, owed);
}

/// The timed cast of [`grant`] is due. A login in the meantime can have paid the debt already.
pub(crate) fn due(ctx: &ReducerContext, caster: &WorldEntity, id: u64) {
    if let Some(owed) = ctx.db.game_quest_reward_spell().id().find(id) {
        cast(ctx, caster, owed);
    }
}

pub(crate) fn cast_what_is_owed(ctx: &ReducerContext, character_guid: u64) {
    let debts = ctx.db.game_quest_reward_spell();
    let owed: Vec<_> = debts.by_character().filter(character_guid).collect();
    for owed in owed {
        if let Some(character) = ctx.db.game_world_entity().guid().find(character_guid) {
            cast(ctx, &character, owed);
        }
    }
}

fn owe(ctx: &ReducerContext, character_guid: u64, spell_id: u32) -> QuestRewardSpell {
    let effects = ctx.db.game_spell_effect().by_spell().filter(&spell_id);
    ctx.db.game_quest_reward_spell().insert(QuestRewardSpell {
        id: 0,
        character_guid,
        spell_id,
        effects: effects.fold(0, |all, e| all | bit(&e)),
    })
}

pub(super) fn is_owed(ctx: &ReducerContext, character_guid: u64, spell_id: u32) -> bool {
    let debts = ctx.db.game_quest_reward_spell();
    let mut owed = debts.by_character().filter(character_guid);
    owed.any(|owed| owed.spell_id == spell_id)
}

/// The one place that decides what of a reward has been delivered. `taken` holds the units that
/// got something of the spell, each with a bit for every effect that it got, and `aims_at` tells
/// whether an effect was meant for a unit.
pub(crate) fn arrived(
    ctx: &ReducerContext,
    id: u64,
    spell: &LoadedSpell,
    taken: &[(u64, u8)],
    aims_at: impl Fn(&SpellEffect, u64) -> bool,
) {
    let Some(owed) = ctx.db.game_quest_reward_spell().id().find(id) else {
        return;
    };
    let character = owed.character_guid;
    let took = taken
        .iter()
        .find(|(unit, _)| *unit == character)
        .map_or(0, |&(_, effects)| effects);
    pay(
        ctx,
        owed,
        paid(&spell.effects, took, |e| aims_at(e, character)),
    );
}

/// The effects that a cast has settled. An effect that was not meant for the Character is done, and
/// one that casts the reward later is paid by that cast: [`pass_to_trigger`].
fn paid(effects: &[SpellEffect], took: u8, for_character: impl Fn(&SpellEffect) -> bool) -> u8 {
    effects
        .iter()
        .filter(|e| !for_character(e) || (took & bit(e) != 0 && !casts_later(e)))
        .fold(0, |paid, e| paid | bit(e))
}

fn pay(ctx: &ReducerContext, mut owed: QuestRewardSpell, effects: u8) {
    let debts = ctx.db.game_quest_reward_spell();
    owed.effects &= !effects;
    if owed.effects == 0 {
        debts.id().delete(owed.id);
    } else {
        debts.id().update(owed);
    }
}

fn bit(effect: &SpellEffect) -> u8 {
    1 << effect.effect_index
}

fn casts_later(effect: &SpellEffect) -> bool {
    effect.kind == A_PERIODIC_SELF_TRIGGER && effect.trigger_spell != 0
}

/// Whether the trigger of this Aura is a part of the reward that is still owed.
fn triggers(aura: &Aura, owed: &QuestRewardSpell) -> bool {
    aura.eff_kind == A_PERIODIC_SELF_TRIGGER
        && aura.spell_id == owed.spell_id
        && owed.effects & trigger_bit(aura) != 0
}

fn trigger_bit(aura: &Aura) -> u8 {
    1 << (aura.effect_id & 0b11)
}

fn owed_trigger(ctx: &ReducerContext, aura: &Aura) -> Option<QuestRewardSpell> {
    let debts = ctx.db.game_quest_reward_spell();
    let mut owed = debts.by_character().filter(aura.target_guid);
    owed.find(|owed| triggers(aura, owed))
}

/// The Aura casts `spell_id`: from here on the Character is owed that spell, and not the trigger.
pub(crate) fn pass_to_trigger(ctx: &ReducerContext, aura: &Aura, spell_id: u32) -> Option<u64> {
    let owed = owed_trigger(ctx, aura)?;
    let passed = owe(ctx, owed.character_guid, spell_id);
    pay(ctx, owed, trigger_bit(aura));
    Some(passed.id)
}

/// A resumed Aura starts a whole interval and can end before its trigger, so a login casts the
/// reward anew.
pub(crate) fn recasts_at_login(ctx: &ReducerContext, aura: &Aura) -> bool {
    owed_trigger(ctx, aura).is_some()
}

/// An Aura that is removed before its trigger fired is cast again at once. So is the same reward of
/// a second quest, which had to wait for the Aura of the first.
pub(crate) fn aura_removed(ctx: &ReducerContext, aura: &Aura) {
    if let Some(owed) = owed_trigger(ctx, aura) {
        SpellAction::QuestReward(RewardCast {
            owed: owed.id,
            delay: 0,
        })
        .queue(ctx, aura.target_guid, aura.target_guid);
    }
}

fn cast(ctx: &ReducerContext, caster: &WorldEntity, owed: QuestRewardSpell) {
    let level = caster.level as u8;
    let done = check_delivery(ctx, caster, &owed).and_then(|()| {
        let request = CastRequest {
            quest_reward: Some(owed.id),
            ..CastRequest::new(caster.guid, owed.spell_id, level, owed.character_guid)
        };
        cast_trigger_request(ctx, &request)
    });
    if let Err(reason) = done {
        spacetimedb::log::info!(
            "quest reward spell {} from {} is still owed: {reason}",
            owed.spell_id,
            caster.guid
        );
    }
}

fn check_delivery(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    owed: &QuestRewardSpell,
) -> Result<(), String> {
    let guid = owed.character_guid;
    let character = crate::helpers::live_entity(ctx, guid)?;
    if character.dead {
        return Err(format!("Character {guid} is dead"));
    }
    if !crate::helpers::in_same_partition(&character, caster.map_id, caster.instance_id) {
        return Err(format!("Character {guid} is elsewhere"));
    }
    if crate::spell::auras_on(ctx, guid).any(|aura| triggers(&aura, owed)) {
        return Err("its Aura has yet to trigger".into());
    }
    Ok(())
}

/// A bit for each effect that a cast has to apply now: what is owed, without an Item that does not
/// fit whole, because creating one stores only what fits. `most` is the most that the cast gives.
/// Call in the transaction that applies the effects, because the bags can fill up during the flight.
pub(crate) fn effects_to_cast(
    ctx: &ReducerContext,
    id: u64,
    spell: &LoadedSpell,
    most: impl Fn(&SpellEffect) -> i32,
) -> Result<u8, String> {
    // A login can have cast the reward again while the first cast was in the air.
    let Some(owed) = ctx.db.game_quest_reward_spell().id().find(id) else {
        return Err("the quest reward is paid".into());
    };
    let mut bags = crate::items::ItemStoragePlan::read(ctx, owed.character_guid);
    let mut effects = owed.effects;
    let items = spell.effects.iter().filter(|e| e.kind == E_CREATE_ITEM);
    for effect in items.filter(|e| owed.effects & bit(e) != 0) {
        let entry = crate::spell::warlock::product(ctx, owed.character_guid, effect);
        let fits = ctx
            .db
            .game_item_template()
            .entry()
            .find(entry)
            .is_some_and(|template| {
                let count = most_created(most(effect), template.max_stack, template.max_count);
                bags.grant(ctx, &template, count, false, Some(0)).is_ok()
            });
        if !fits {
            effects &= !bit(effect);
        }
    }
    if effects == 0 && owed.effects != 0 {
        return Err("the bags cannot take its Items".into());
    }
    Ok(effects)
}

/// The limits of `ItemStoragePlan::create_item`, apart from the room in the bags.
fn most_created(points: i32, max_stack: u32, max_count: u32) -> u32 {
    let stack = (points.max(1) as u32).min(max_stack.max(1));
    if max_count == 0 {
        stack
    } else {
        stack.min(max_count)
    }
}

#[test]
fn a_cast_settles_each_effect_that_the_character_took_or_was_not_meant_to_have() {
    use lyracore_shared::spell::taxonomy::{A_CONTROL, A_MOD_STAT, E_ADD_HONOR, E_SUMMON_OBJECT};
    let spell = |kinds: &[u8]| -> Vec<_> {
        (0..)
            .zip(kinds)
            .map(|(effect_index, &kind)| SpellEffect {
                kind,
                trigger_spell: 1,
                ..SpellEffect::blank(1, effect_index)
            })
            .collect()
    };
    let to_character = |effects: &[u8], took| paid(&spell(effects), took, |_| true);
    assert_eq!(to_character(&[E_CREATE_ITEM], 0b1), 0b1);
    assert_eq!(to_character(&[E_CREATE_ITEM], 0), 0);
    assert_eq!(to_character(&[E_ADD_HONOR, A_MOD_STAT], 0b01), 0b01);
    // Twin Colossals Teleport (12242): a root, and the Aura that teleports three seconds later.
    assert_eq!(
        to_character(&[A_CONTROL, A_PERIODIC_SELF_TRIGGER], 0b11),
        0b01
    );
    let egg = spell(&[E_SUMMON_OBJECT, A_MOD_STAT]);
    assert_eq!(paid(&egg, 0, |e| e.effect_index == 1), 0b01);
}

#[test]
fn a_reward_needs_room_for_the_most_that_its_spell_can_create() {
    assert_eq!(most_created(1, 1, 0), 1);
    assert_eq!(most_created(0, 20, 0), 1);
    assert_eq!(most_created(5, 20, 0), 5);
    assert_eq!(most_created(30, 20, 0), 20);
    assert_eq!(most_created(5, 20, 2), 2);
}
