use lyracore_protocol::codec::update_mask::{idx, UpdateMaskValues};
use lyracore_protocol::{
    codec,
    messages::vanilla::{opcodes::ServerOpcodeMessage, SMSG_SUPERCEDED_SPELL},
};
use spacetimedb::ReducerContext;

use crate::{
    game_world_entity,
    skill::{game_player_skill, PlayerSkill},
    spell::spellbook::{game_player_spell, BookChange},
    talent::game_character_talent,
};

pub(super) fn cooldowns(
    ctx: &ReducerContext,
    guid: u64,
) -> Vec<lyracore_protocol::messages::vanilla::CooldownSpell> {
    use crate::game_spell_cd;
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    ctx.db
        .game_spell_cd()
        .by_caster()
        .filter(guid)
        .filter_map(|row| initial_cooldown(row, now))
        .collect()
}

fn initial_cooldown(
    row: crate::SpellCd,
    now: i64,
) -> Option<lyracore_protocol::messages::vanilla::CooldownSpell> {
    let remaining = |deadline: i64| {
        std::time::Duration::from_millis(
            (deadline.saturating_sub(now) / 1000).clamp(0, u32::MAX as i64) as u64,
        )
    };
    // Player::SendInitialSpells marks a permanent cooldown with the category high bit.
    let (cooldown, category_cooldown) = if row.held() {
        (
            std::time::Duration::from_millis(1),
            std::time::Duration::from_millis(1 << 31),
        )
    } else {
        (
            remaining(row.ready_at.to_micros_since_unix_epoch()),
            remaining(row.category_ready_micros),
        )
    };
    (!cooldown.is_zero() || !category_cooldown.is_zero()).then_some(
        lyracore_protocol::messages::vanilla::CooldownSpell {
            spell_id: row.spell_id as u16,
            item_id: row.item_id as u16,
            spell_category: if category_cooldown.is_zero() {
                0
            } else {
                row.category as u16
            },
            cooldown,
            category_cooldown,
        },
    )
}

pub(crate) fn talent_points(ctx: &ReducerContext, guid: u64, level: u32) {
    if !super::has_world_session(ctx, guid) {
        return;
    }
    let (opcode, body) =
        codec::build_talent_points_values(guid, unspent_talent_points(ctx, guid, level));
    super::send_raw_to_character(ctx, guid, opcode, body);
}

pub(crate) fn talent_reset(ctx: &ReducerContext, entity: &crate::WorldEntity, old_money: u32) {
    if super::has_world_session(ctx, entity.guid) {
        let points = unspent_talent_points(ctx, entity.guid, entity.level);
        let (opcode, body) = codec::build_talent_reset_values(entity.guid, points, entity.money);
        super::send_raw_to_character(ctx, entity.guid, opcode, body);
        super::quest::money_changed(ctx, entity.guid, old_money, entity.money);
    }
}

pub(super) fn unspent_talent_points(ctx: &ReducerContext, guid: u64, level: u32) -> u32 {
    let spent = ctx
        .db
        .game_character_talent()
        .by_character()
        .filter(guid)
        .fold(0u32, |total, row| total.saturating_add(u32::from(row.rank)));
    crate::talent::talent_points_available(level, spent)
}

pub(crate) fn spell_learned(ctx: &ReducerContext, guid: u64, spell: u32, change: &BookChange) {
    if !super::has_world_session(ctx, guid) {
        return;
    }
    let messages: Vec<ServerOpcodeMessage> = match change {
        BookChange::Shown => vec![ServerOpcodeMessage::SMSG_LEARNED_SPELL(
            codec::build_learned_spell(spell),
        )],
        BookChange::Hidden => Vec::new(),
        BookChange::Replaces { retired, shown } => {
            retired.iter().map(|&old| superseded(old, *shown)).collect()
        }
    };
    for message in messages {
        super::send_to_character(ctx, guid, message, super::EncodeFailure::Panic);
    }
    proficiency_gained(ctx, guid, spell);
}

fn superseded(old: u32, shown: u32) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_SUPERCEDED_SPELL(SMSG_SUPERCEDED_SPELL {
        // Build 5875 expects old then new. The generated field names are reversed.
        new_spell_id: old as u16,
        old_spell_id: shown as u16,
    })
}

/// vmangos `Player::removeSpell` sends no SMSG_SET_PROFICIENCY: the client keeps what it has.
pub(crate) fn spell_forgotten(ctx: &ReducerContext, guid: u64, spell: u32, restored: Option<u32>) {
    if let Some(previous) = restored {
        super::send_to_character(
            ctx,
            guid,
            superseded(spell, previous),
            super::EncodeFailure::Panic,
        );
        return;
    }
    // SMSG_REMOVED_SPELL uses a u16 spell id in build 5875.
    super::send_raw_to_character(
        ctx,
        guid,
        codec::SMSG_REMOVED_SPELL_OPCODE,
        (spell as u16).to_le_bytes().to_vec(),
    );
}

/// vmangos `Spell::EffectProficiency`: a learned spell that adds a weapon or armor subclass sends
/// that class's new mask, weapons first. A spell that adds none sends nothing.
fn proficiency_gained(ctx: &ReducerContext, guid: u64, spell: u32) {
    let Some(character) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let learned: Vec<_> = ctx
        .db
        .game_player_spell()
        .by_character()
        .filter(guid)
        .map(|row| row.spell_id)
        .collect();
    let before: Vec<_> = learned.iter().copied().filter(|&id| id != spell).collect();
    let (now, was) = (
        codec::learned_proficiency(character.class(), &learned),
        codec::learned_proficiency(character.class(), &before),
    );
    if now.weapon_subclass_mask() != was.weapon_subclass_mask() {
        super::send_to_character(
            ctx,
            guid,
            codec::build_weapon_proficiency_msg(character.class(), &learned),
            super::EncodeFailure::Panic,
        );
    }
    if now.armor_subclass_mask() != was.armor_subclass_mask() {
        super::send_to_character(
            ctx,
            guid,
            codec::build_armor_proficiency_msg(character.class(), &learned),
            super::EncodeFailure::Panic,
        );
    }
}

// The character index does not order equal keys by row id. Use the same
// insertion order for CREATE, skill changes, and bonus-only updates.
fn skill_rows(
    ctx: &ReducerContext,
    guid: u64,
) -> std::collections::BTreeMap<u64, codec::SkillView> {
    ctx.db
        .game_player_skill()
        .by_character()
        .filter(guid)
        .map(|row| (row.id, row.view(ctx)))
        .collect()
}

pub(super) fn skills(ctx: &ReducerContext, guid: u64) -> Vec<codec::SkillView> {
    skill_rows(ctx, guid).into_values().collect()
}

fn changed_slots<'a>(
    before: &'a [codec::SkillSlot],
    after: &'a [codec::SkillSlot],
) -> impl Iterator<Item = (u8, codec::SkillSlot)> + 'a {
    (0..before.len().max(after.len()).min(128)).filter_map(move |slot| {
        let skill = after.get(slot).copied().unwrap_or_default();
        (before.get(slot).copied().unwrap_or_default() != skill).then_some((slot as u8, skill))
    })
}

thread_local! {
    static TRAINING: std::cell::RefCell<Option<(u64, UpdateMaskValues)>> = const { std::cell::RefCell::new(None) };
}

/// HandleTrainerBuySpellOpcode charges the buyer in the same update as the learning cast.
/// Keep other characters' skill changes independent, including during dependent learns.
pub(crate) fn trainer_purchase(
    ctx: &ReducerContext,
    buyer: &crate::WorldEntity,
    old_money: u32,
    teach: impl FnOnce(),
) {
    if !super::has_world_session(ctx, buyer.guid) {
        return teach();
    }
    let mut fields = UpdateMaskValues::new();
    if buyer.money != old_money {
        fields.set_u32(idx::PLAYER_FIELD_COINAGE, buyer.money);
    }
    let previous = TRAINING.replace(Some((buyer.guid, fields)));
    teach();
    let (_, fields) = TRAINING.replace(previous).expect("training scope");
    if !fields.is_empty() {
        let (opcode, body) = codec::build_values_update_raw(buyer.guid, &fields);
        super::send_raw_to_character(ctx, buyer.guid, opcode, body);
    }
    if buyer.money != old_money {
        super::quest::money_changed(ctx, buyer.guid, old_money, buyer.money);
    }
}

pub(crate) fn skill_changed(
    ctx: &ReducerContext,
    previous: Option<&PlayerSkill>,
    current: Option<&PlayerSkill>,
) {
    let Some(row) = current.or(previous) else {
        return;
    };
    if !super::has_world_session(ctx, row.character_guid)
        || previous.map(|row| (row.skill_line, row.current, row.max_rank))
            == current.map(|row| (row.skill_line, row.current, row.max_rank))
    {
        return;
    }
    let Some(character) = ctx.db.game_world_entity().guid().find(row.character_guid) else {
        return;
    };
    let mut stored = skill_rows(ctx, row.character_guid);
    let learned = stored.values().copied().collect::<Vec<_>>();
    let after = codec::skill_slot_layout(character.class(), &learned);
    let free_primary_professions = lyracore_shared::trainer::free_primary_profession_slots(
        learned
            .iter()
            .filter(|entry| lyracore_shared::trainer::is_primary_profession_line(entry.line))
            .count(),
    );
    stored.remove(&row.id);
    if let Some(old) = previous {
        stored.insert(old.id, old.view(ctx));
    }
    let before =
        codec::skill_slot_layout(character.class(), &stored.into_values().collect::<Vec<_>>());
    let profession_changed = previous.is_none() != current.is_none()
        && lyracore_shared::trainer::is_primary_profession_line(row.skill_line);
    let training = TRAINING.with_borrow_mut(|pending| {
        let Some((_, fields)) = pending
            .as_mut()
            .filter(|(guid, _)| *guid == row.character_guid)
        else {
            return false;
        };
        for (slot, skill) in changed_slots(&before, &after) {
            let old = before.get(usize::from(slot)).copied().unwrap_or_default();
            codec::add_skill_change(fields, slot, old, skill);
        }
        if profession_changed {
            fields.set_u32(idx::PLAYER_CHARACTER_POINTS2, free_primary_professions);
        }
        true
    });
    if training {
        return;
    }
    for (slot, skill) in changed_slots(&before, &after) {
        if before
            .get(usize::from(slot))
            .is_none_or(|old| old.line == 0)
        {
            // Player::SetSkill fills a vacant slot without dirtying its zero bonus word.
            let mut fields = UpdateMaskValues::new();
            codec::add_skill_change(&mut fields, slot, codec::SkillSlot::default(), skill);
            let (opcode, body) = codec::build_values_update_raw(row.character_guid, &fields);
            super::send_raw_to_character(ctx, row.character_guid, opcode, body);
        } else if let Some((opcode, body)) =
            codec::build_skill_values(row.character_guid, slot, skill)
        {
            super::send_raw_to_character(ctx, row.character_guid, opcode, body);
        }
    }
    if profession_changed {
        let (opcode, body) = codec::build_free_primary_professions_values(
            row.character_guid,
            free_primary_professions,
        );
        super::send_raw_to_character(ctx, row.character_guid, opcode, body);
    }
}

pub(crate) fn skill_bonus_changed(ctx: &ReducerContext, skill: &PlayerSkill) {
    let Some(character) = ctx.db.game_world_entity().guid().find(skill.character_guid) else {
        return;
    };
    let skills = skills(ctx, skill.character_guid);
    let slots = codec::skill_slot_layout(character.class(), &skills);
    let Some((slot, info)) = slots
        .into_iter()
        .enumerate()
        .find(|(_, info)| u32::from(info.line) == skill.skill_line)
    else {
        return;
    };
    if let Some((opcode, body)) = codec::build_skill_values(skill.character_guid, slot as u8, info)
    {
        super::send_raw_to_character(ctx, skill.character_guid, opcode, body);
    }
}

#[cfg(test)]
mod cooldown_tests {
    use super::initial_cooldown;
    use spacetimedb::Timestamp;

    #[test]
    fn login_preserves_the_item_and_encodes_held_recovery() {
        let timer = |end| crate::SpellCd {
            id: 1,
            caster_guid: 1,
            spell_id: 8690,
            item_id: 6948,
            ready_at: Timestamp::from_micros_since_unix_epoch(end),
            category: 89,
            category_ready_micros: 0,
            held_spell_ready_micros: 0,
        };
        assert!(initial_cooldown(timer(1000), 1000).is_none());
        let item = initial_cooldown(timer(31000), 1000).unwrap();
        assert_eq!(item.item_id, 6948);
        assert_eq!(item.cooldown.as_millis(), 30);
        let held = initial_cooldown(timer(i64::MAX), 1000).unwrap();
        assert_eq!(held.cooldown.as_millis(), 1);
        assert_eq!(held.category_cooldown.as_millis(), 1 << 31);
    }
}

#[test]
fn buying_fury_with_exact_change_writes_the_new_skill_and_zero_coinage_together() {
    let mut fields = UpdateMaskValues::new();
    fields.set_u32(idx::PLAYER_FIELD_COINAGE, 0);
    codec::add_skill_change(
        &mut fields,
        13,
        codec::SkillSlot::default(),
        codec::SkillSlot {
            line: 256,
            current: 20,
            maximum: 20,
            ..Default::default()
        },
    );
    assert_eq!(
        fields.iter().collect::<Vec<_>>(),
        [(757, 256), (758, 0x0014_0014), (1176, 0)]
    );
}

#[test]
fn unlearning_mining_moves_later_skills_and_clears_the_last_descriptor() {
    let mut rows = std::collections::BTreeMap::new();
    for (id, line) in [(5, 356), (2, 129), (4, 185), (1, 186), (3, 171)] {
        rows.insert(
            id,
            codec::SkillView {
                line,
                current: id as u16,
                maximum: 75,
                temporary_bonus: 0,
                permanent_bonus: 0,
            },
        );
    }
    let layout = |rows: &std::collections::BTreeMap<u64, codec::SkillView>| {
        codec::skill_slot_layout(1, &rows.values().copied().collect::<Vec<_>>())
    };
    let mut client = layout(&rows);
    assert_eq!(client[7].line, 186);
    rows.remove(&1);
    let fresh = layout(&rows);
    let changes: Vec<_> = changed_slots(&client, &fresh).collect();
    assert_eq!(changes.last(), Some(&(11, codec::SkillSlot::default())));
    for (slot, skill) in changes {
        client[usize::from(slot)] = skill;
    }
    assert_eq!(&client[..fresh.len()], fresh);
    assert_eq!(client[11], codec::SkillSlot::default());
}
