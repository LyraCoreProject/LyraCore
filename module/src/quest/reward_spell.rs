use spacetimedb::{table, ReducerContext, Table};

use super::{GiverKind, QuestTemplate};
use crate::spell::cast::resolve::cast_trigger_request;
use crate::spell::{
    CastRequest, LoadedSpell, A_PERIODIC_SELF_TRIGGER, E_CREATE_ITEM, E_LEARN_SPELL, T_TARGET_ALLY,
};
use crate::{
    game_item_template, game_spell, game_spell_effect, game_world_entity, SpellEffect, WorldEntity,
};

/// A quest's reward spell that its Character has not had yet. [`arrived`] deletes the row, and each
/// World Entry casts what is left.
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
    let owed = ctx.db.game_quest_reward_spell().insert(QuestRewardSpell {
        id: 0,
        character_guid,
        spell_id,
    });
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
            use crate::spell::delayed_script::{RewardCast, SpellAction};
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

pub(crate) fn is_owed(ctx: &ReducerContext, id: u64) -> bool {
    ctx.db.game_quest_reward_spell().id().find(id).is_some()
}

/// The debt that a cast of this spell on this Character would pay.
pub(crate) fn owed_for(ctx: &ReducerContext, character_guid: u64, spell_id: u32) -> Option<u64> {
    ctx.db
        .game_quest_reward_spell()
        .by_character()
        .filter(character_guid)
        .find(|owed| owed.spell_id == spell_id)
        .map(|owed| owed.id)
}

/// The one place that decides that a reward has been delivered, and that deletes a debt. `landed`
/// holds the units that the spell has reached, each with a bit for every effect.
pub(crate) fn arrived(ctx: &ReducerContext, id: u64, spell: &LoadedSpell, landed: &[(u64, u8)]) {
    let debts = ctx.db.game_quest_reward_spell();
    let Some(owed) = debts.id().find(id) else {
        return;
    };
    let reached = landed
        .iter()
        .any(|&(unit, effects)| unit == owed.character_guid && effects != 0);
    if delivers(&spell.effects, reached) {
        debts.id().delete(id);
    }
}

/// An Aura that casts the reward later delivers nothing itself. Its trigger carries the debt.
fn delivers(effects: &[SpellEffect], reached: bool) -> bool {
    effects.is_empty() || (reached && !pays_by_trigger(effects))
}

fn pays_by_trigger(effects: &[SpellEffect]) -> bool {
    effects.iter().any(|e| e.kind == A_PERIODIC_SELF_TRIGGER)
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
    let spell = LoadedSpell::load(ctx, owed.spell_id)?;
    if pays_by_trigger(&spell.effects) && crate::spell::has_aura(ctx, guid, owed.spell_id) {
        return Err("its Aura has yet to trigger".into());
    }
    check_storage(ctx, caster, guid, &spell)
}

/// Creating an Item stores only what fits, so the bags must take the most that the spell can give.
fn check_storage(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    character_guid: u64,
    spell: &LoadedSpell,
) -> Result<(), String> {
    let mut bags = crate::items::ItemStoragePlan::read(ctx, character_guid);
    for effect in spell.effects.iter().filter(|e| e.kind == E_CREATE_ITEM) {
        let entry = crate::spell::warlock::product(ctx, character_guid, effect);
        let template = ctx
            .db
            .game_item_template()
            .entry()
            .find(entry)
            .ok_or_else(|| format!("no such Item {entry}"))?;
        let points = crate::spell::effect_amount(
            effect.base_points,
            effect.die_sides,
            effect.per_level,
            spell.header.effect_level_delta(caster.level),
            effect.die_sides.max(1) as u32 - 1,
        );
        let count = most_created(points, template.max_stack, template.max_count);
        bags.grant(ctx, &template, count, false, Some(0))
            .map_err(|refusal| format!("cannot store Item {entry}: {}", String::from(refusal)))?;
    }
    Ok(())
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
fn a_reward_is_delivered_when_it_reaches_the_character_and_not_by_an_aura_that_casts_it_later() {
    let effect = |kind| SpellEffect {
        kind,
        ..SpellEffect::blank(1, 0)
    };
    let gift = [effect(E_CREATE_ITEM)];
    assert!(delivers(&gift, true));
    assert!(!delivers(&gift, false));
    // Twin Colossals Teleport (12242): a root, and the Aura that teleports three seconds later.
    let teleport = [
        effect(crate::spell::A_CONTROL),
        effect(A_PERIODIC_SELF_TRIGGER),
    ];
    assert!(!delivers(&teleport, true));
    assert!(!delivers(&teleport, false));
    assert!(delivers(&[], false));
}

#[test]
fn a_reward_needs_room_for_the_most_that_its_spell_can_create() {
    assert_eq!(most_created(1, 1, 0), 1);
    assert_eq!(most_created(0, 20, 0), 1);
    assert_eq!(most_created(5, 20, 0), 5);
    assert_eq!(most_created(30, 20, 0), 20);
    assert_eq!(most_created(5, 20, 2), 2);
}
