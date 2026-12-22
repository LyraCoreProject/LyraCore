use lyracore_shared::mail::MailSender;
use spacetimedb::{table, ReducerContext, Table};

use super::{GiverKind, QuestTemplate};
use crate::spell::{LoadedSpell, E_CREATE_ITEM, E_LEARN_SPELL, T_TARGET_ALLY};
use crate::{game_item_template, game_spell, game_spell_effect, game_world_entity, WorldEntity};

/// A quest's reward spell that has not been cast yet. [`cast`] deletes the row, and each World Entry
/// casts what is left.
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

pub(super) fn is_owed(ctx: &ReducerContext, character_guid: u64, spell_id: u32) -> bool {
    let debts = ctx.db.game_quest_reward_spell();
    let mut owed = debts.by_character().filter(character_guid);
    owed.any(|owed| owed.spell_id == spell_id)
}

/// The accepted cast is the delivery: it teaches the spells and gives the skill, reputation, honor
/// and Items in this transaction, which also deletes the debt. A buff that the Character refuses is
/// not owed. The import reports a reward spell whose effects, child spells or script give something
/// later (`quests.reward-spell-pays-late`). It does not see what `scripted_effect` does for a dummy.
fn cast(ctx: &ReducerContext, caster: &WorldEntity, owed: QuestRewardSpell) {
    let (guid, spell_id) = (owed.character_guid, owed.spell_id);
    let done = check_delivery(ctx, caster, guid)
        .and_then(|()| items_without_room(ctx, caster, guid, spell_id))
        .and_then(|items| {
            if items.is_empty() {
                return crate::spell::cast_triggered(
                    ctx,
                    caster.guid,
                    spell_id,
                    caster.level as u8,
                    guid,
                );
            }
            let sender = if caster.is_player() {
                MailSender::Character(caster.guid)
            } else {
                MailSender::Creature(caster.entry)
            };
            for (entry, count, property) in items {
                crate::mail::send_item(ctx, sender, guid, entry, count, property);
            }
            Ok(())
        });
    match done {
        Ok(()) => {
            ctx.db.game_quest_reward_spell().id().delete(owed.id);
        }
        Err(reason) => spacetimedb::log::info!(
            "quest reward spell {spell_id} from {} is still owed: {reason}",
            caster.guid
        ),
    }
}

fn check_delivery(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    character_guid: u64,
) -> Result<(), String> {
    let character = crate::helpers::live_entity(ctx, character_guid)?;
    if character.dead {
        return Err(format!("Character {character_guid} is dead"));
    }
    if !crate::helpers::in_same_partition(&character, caster.map_id, caster.instance_id) {
        return Err(format!("Character {character_guid} is elsewhere"));
    }
    Ok(())
}

/// The entry, count and Random Property of each Item that the spell creates, if the bags cannot take
/// the most that it can create. Creating an Item stores only what fits, so these come by mail
/// instead of the cast.
fn items_without_room(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    character_guid: u64,
    spell_id: u32,
) -> Result<Vec<(u32, u32, u32)>, String> {
    let spell = LoadedSpell::load(ctx, spell_id)?;
    let mut bags = crate::items::ItemStoragePlan::read(ctx, character_guid);
    let (mut items, mut fits) = (Vec::new(), true);
    for effect in spell.effects.iter().filter(|e| e.kind == E_CREATE_ITEM) {
        let entry = crate::spell::warlock::product(ctx, character_guid, effect);
        let template = ctx
            .db
            .game_item_template()
            .entry()
            .find(entry)
            .ok_or_else(|| format!("no such Item {entry}"))?;
        let count = |roll| {
            let points = crate::spell::effect_amount(
                effect.base_points,
                effect.die_sides,
                effect.per_level,
                spell.header.effect_level_delta(caster.level),
                roll,
            );
            created(points, template.max_stack, template.max_count)
        };
        let highest = effect.die_sides.max(1) as u32 - 1;
        let property = crate::items::select_property(ctx, &template)?;
        fits &= bags
            .grant(ctx, &template, count(highest), false, Some(property))
            .is_ok();
        let roll = if highest == 0 {
            0
        } else {
            crate::spell::integer_roll(ctx, character_guid, highest)
        };
        items.push((entry, count(roll), property));
    }
    if fits {
        items.clear();
    }
    Ok(items)
}

/// The limits of `ItemStoragePlan::create_item`, apart from the room in the bags.
fn created(points: i32, max_stack: u32, max_count: u32) -> u32 {
    let stack = (points.max(1) as u32).min(max_stack.max(1));
    if max_count == 0 {
        stack
    } else {
        stack.min(max_count)
    }
}

#[test]
fn a_reward_creates_at_least_one_item_and_at_most_a_stack() {
    assert_eq!(created(1, 1, 0), 1);
    assert_eq!(created(0, 20, 0), 1);
    assert_eq!(created(5, 20, 0), 5);
    assert_eq!(created(30, 20, 0), 20);
    assert_eq!(created(5, 20, 2), 2);
}
