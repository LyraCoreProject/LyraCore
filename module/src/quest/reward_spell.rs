use lyracore_shared::spell::taxonomy::E_TELEPORT_UNITS;
use spacetimedb::{table, ReducerContext, Table};

use super::{GiverKind, QuestTemplate};
use crate::spell::cast::resolve::cast_trigger_request;
use crate::spell::delayed_script::{RewardCast, SpellAction};
use crate::spell::{
    CastRequest, LoadedSpell, A_PERIODIC_SELF_TRIGGER, E_CREATE_ITEM, E_LEARN_SPELL, KIND_AURA_BIT,
    T_TARGET_ALLY,
};
use crate::{
    game_item_template, game_spell, game_spell_effect, game_world_entity, Aura, SpellEffect,
    WorldEntity,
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
/// holds the units that the spell has reached, each with a bit for every effect, and `refused` has
/// a bit for each effect that its unit did not take.
pub(crate) fn arrived(
    ctx: &ReducerContext,
    id: u64,
    spell: &LoadedSpell,
    landed: &[(u64, u8)],
    refused: u8,
) {
    let debts = ctx.db.game_quest_reward_spell();
    let Some(owed) = debts.id().find(id) else {
        return;
    };
    let reached = landed
        .iter()
        .find(|(unit, _)| *unit == owed.character_guid)
        .map_or(0, |&(_, effects)| effects);
    if delivers(&spell.effects, reached & !refused) {
        debts.id().delete(id);
    }
}

/// `taken` has a bit for each effect that the Character got. An Aura that casts the reward later
/// delivers nothing itself: its trigger carries the debt. A second cast makes up for an Aura or a
/// teleport that was refused, but it would give anything else twice.
fn delivers(effects: &[SpellEffect], taken: u8) -> bool {
    if pays_by_trigger(effects) {
        return false;
    }
    let took = |e: &&SpellEffect| taken & (1 << e.effect_index) != 0;
    let (repeatable, kept): (Vec<_>, Vec<_>) = effects
        .iter()
        .partition(|e| e.kind & KIND_AURA_BIT != 0 || e.kind == E_TELEPORT_UNITS);
    if kept.is_empty() {
        repeatable.iter().all(took)
    } else {
        kept.iter().any(took)
    }
}

fn pays_by_trigger(effects: &[SpellEffect]) -> bool {
    effects.iter().any(|e| e.kind == A_PERIODIC_SELF_TRIGGER)
}

/// A resumed Aura starts a whole interval and can end before its trigger, so a login casts the
/// reward anew.
pub(crate) fn recasts_at_login(ctx: &ReducerContext, aura: &Aura) -> bool {
    owed_for(ctx, aura.target_guid, aura.spell_id).is_some()
        && LoadedSpell::load(ctx, aura.spell_id).is_ok_and(|spell| pays_by_trigger(&spell.effects))
}

/// An Aura that is removed before its trigger fired is cast again at once.
pub(crate) fn aura_removed(ctx: &ReducerContext, aura: &Aura) {
    if aura.eff_kind != A_PERIODIC_SELF_TRIGGER || !crate::spell::scheduler::owes_last_tick(aura) {
        return;
    }
    if let Some(owed) = owed_for(ctx, aura.target_guid, aura.spell_id) {
        SpellAction::QuestReward(RewardCast { owed, delay: 0 }).queue(
            ctx,
            aura.target_guid,
            aura.target_guid,
        );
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
    let spell = LoadedSpell::load(ctx, owed.spell_id)?;
    if pays_by_trigger(&spell.effects) && crate::spell::has_aura(ctx, guid, owed.spell_id) {
        return Err("its Aura has yet to trigger".into());
    }
    Ok(())
}

/// Creating an Item stores only what fits, so the bags must take the most that the spell can give.
/// Call in the transaction that applies the effects, because they can fill up during the flight.
pub(crate) fn check_storage(
    ctx: &ReducerContext,
    id: u64,
    level: u8,
    spell: &LoadedSpell,
) -> Result<(), String> {
    // A login can have cast the reward again while the first cast was in the air.
    let Some(owed) = ctx.db.game_quest_reward_spell().id().find(id) else {
        return Err("the quest reward is paid".into());
    };
    let mut bags = crate::items::ItemStoragePlan::read(ctx, owed.character_guid);
    for effect in spell.effects.iter().filter(|e| e.kind == E_CREATE_ITEM) {
        let entry = crate::spell::warlock::product(ctx, owed.character_guid, effect);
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
            spell.header.effect_level_delta(u32::from(level)),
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
fn a_reward_is_delivered_when_the_character_took_it_and_not_by_an_aura_that_casts_it_later() {
    use lyracore_shared::spell::taxonomy::{A_CONTROL, A_MOD_STAT, E_ADD_HONOR};
    let spell = |kinds: &[u8]| -> Vec<_> {
        (0..)
            .zip(kinds)
            .map(|(effect_index, &kind)| SpellEffect {
                kind,
                ..SpellEffect::blank(1, effect_index)
            })
            .collect()
    };
    let gift = spell(&[E_CREATE_ITEM]);
    assert!(delivers(&gift, 0b1));
    assert!(!delivers(&gift, 0));
    let buffs = spell(&[A_MOD_STAT, A_MOD_STAT]);
    assert!(delivers(&buffs, 0b11));
    assert!(!delivers(&buffs, 0b01));
    assert!(!delivers(&spell(&[E_TELEPORT_UNITS]), 0));
    // A second cast would pay the honor again.
    assert!(delivers(&spell(&[E_ADD_HONOR, A_MOD_STAT]), 0b01));
    // Twin Colossals Teleport (12242): a root, and the Aura that teleports three seconds later.
    assert!(!delivers(
        &spell(&[A_CONTROL, A_PERIODIC_SELF_TRIGGER]),
        0b11
    ));
    assert!(delivers(&[], 0));
}

#[test]
fn a_reward_needs_room_for_the_most_that_its_spell_can_create() {
    assert_eq!(most_created(1, 1, 0), 1);
    assert_eq!(most_created(0, 20, 0), 1);
    assert_eq!(most_created(5, 20, 0), 5);
    assert_eq!(most_created(30, 20, 0), 20);
    assert_eq!(most_created(5, 20, 2), 2);
}
