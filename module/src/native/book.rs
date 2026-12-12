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
        .filter_map(|row| {
            let remaining = |deadline: i64| {
                std::time::Duration::from_millis(
                    (deadline.saturating_sub(now) / 1000).clamp(0, u32::MAX as i64) as u64,
                )
            };
            let cooldown = remaining(row.ready_at.to_micros_since_unix_epoch());
            let category_cooldown = remaining(row.category_ready_micros);
            (!cooldown.is_zero() || !category_cooldown.is_zero()).then_some(
                lyracore_protocol::messages::vanilla::CooldownSpell {
                    spell_id: row.spell_id as u16,
                    item_id: 0,
                    spell_category: if category_cooldown.is_zero() {
                        0
                    } else {
                        row.category as u16
                    },
                    cooldown,
                    category_cooldown,
                },
            )
        })
        .collect()
}

pub(crate) fn talent_points(ctx: &ReducerContext, guid: u64, level: u32) {
    if !super::has_world_session(ctx, guid) {
        return;
    }
    let (opcode, body) =
        codec::build_talent_points_values(guid, unspent_talent_points(ctx, guid, level));
    super::send_raw_to_character(ctx, guid, opcode, body);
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
        BookChange::Replaces { retired, shown } => retired
            .iter()
            .map(|&old| {
                ServerOpcodeMessage::SMSG_SUPERCEDED_SPELL(SMSG_SUPERCEDED_SPELL {
                    // Build 5875 expects old then new; the generated field names are reversed.
                    new_spell_id: old as u16,
                    old_spell_id: *shown as u16,
                })
            })
            .collect(),
    };
    for message in messages {
        super::send_to_character(ctx, guid, message, super::EncodeFailure::Panic);
    }
    proficiency_gained(ctx, guid, spell);
}

/// vmangos `Player::removeSpell` sends no SMSG_SET_PROFICIENCY: the client keeps what it has.
pub(crate) fn spell_forgotten(ctx: &ReducerContext, guid: u64, spell: u32) {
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
    let mut stored: Vec<_> = ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(row.character_guid)
        .map(|row| (row.id, row.view(ctx)))
        .collect();
    let layout = |stored: &mut Vec<(u64, codec::SkillView)>| {
        stored.sort_by_key(|row| row.0);
        codec::skill_slot_layout(
            character.class(),
            &stored.iter().map(|row| row.1).collect::<Vec<_>>(),
        )
    };
    let after = layout(&mut stored);
    let free_primary_professions = lyracore_shared::trainer::free_primary_profession_slots(
        stored
            .iter()
            .filter(|entry| lyracore_shared::trainer::is_primary_profession_line(entry.1.line))
            .count(),
    );
    stored.retain(|entry| entry.0 != row.id);
    if let Some(old) = previous {
        stored.push((old.id, old.view(ctx)));
    }
    let before = layout(&mut stored);
    for slot in 0..before.len().max(after.len()).min(128) {
        if before.get(slot) != after.get(slot) {
            let skill = after.get(slot).copied().unwrap_or_default();
            if let Some((opcode, body)) =
                codec::build_skill_values(row.character_guid, slot as u8, skill)
            {
                super::send_raw_to_character(ctx, row.character_guid, opcode, body);
            }
        }
    }
    if previous.is_none() != current.is_none()
        && lyracore_shared::trainer::is_primary_profession_line(row.skill_line)
    {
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
    let skills: Vec<_> = ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(skill.character_guid)
        .map(|row| row.view(ctx))
        .collect();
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
