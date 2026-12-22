use spacetimedb::{table, ReducerContext, Table};

use super::{GiverKind, QuestTemplate};
use crate::spell::{LoadedSpell, E_CREATE_ITEM, E_LEARN_SPELL, T_TARGET_ALLY};
use crate::{game_item_template, game_spell, game_spell_effect, game_world_entity, WorldEntity};

/// A quest's reward spell that its Character has not had yet. The cast deletes the row, and each
/// login casts what is left.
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

/// The timed cast of [`grant`] is due. A login in the meantime can have cast it already.
pub(crate) fn due(ctx: &ReducerContext, caster: &WorldEntity, id: u64) {
    if let Some(owed) = ctx.db.game_quest_reward_spell().id().find(id) {
        cast(ctx, caster, owed);
    }
}

pub(crate) fn cast_what_is_owed(ctx: &ReducerContext, character_guid: u64) {
    let owed: Vec<_> = ctx
        .db
        .game_quest_reward_spell()
        .by_character()
        .filter(character_guid)
        .collect();
    for owed in owed {
        if let Some(living) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(character_guid)
            .filter(|unit| !unit.dead)
        {
            cast(ctx, &living, owed);
        }
    }
}

fn cast(ctx: &ReducerContext, caster: &WorldEntity, owed: QuestRewardSpell) {
    let character = owed.character_guid;
    let done = LoadedSpell::load(ctx, owed.spell_id).and_then(|spell| {
        check_storage(ctx, character, &spell)?;
        spell
            .cast_triggered(ctx, caster.guid, caster.level as u8, character)
            .map_err(String::from)
    });
    match done {
        Ok(()) => {
            ctx.db.game_quest_reward_spell().id().delete(owed.id);
        }
        Err(reason) => spacetimedb::log::info!(
            "quest reward spell {} from {} refused: {reason}",
            owed.spell_id,
            caster.guid
        ),
    }
}

/// The cast itself succeeds without the Item when the Item does not fit.
fn check_storage(
    ctx: &ReducerContext,
    character_guid: u64,
    spell: &LoadedSpell,
) -> Result<(), String> {
    for effect in spell.effects.iter().filter(|e| e.kind == E_CREATE_ITEM) {
        let entry = effect.p0.max(0) as u32;
        if let Some(template) = ctx.db.game_item_template().entry().find(entry) {
            crate::items::ItemStoragePlan::read(ctx, character_guid)
                .can_store_new(ctx, &template, 1)
                .map_err(|refusal| format!("cannot store Item {entry}: {refusal:?}"))?;
        }
    }
    Ok(())
}
