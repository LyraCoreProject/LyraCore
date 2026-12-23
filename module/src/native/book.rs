use lyracore_protocol::codec::update_mask::{idx, UpdateMaskValues};
use lyracore_protocol::{
    codec,
    messages::vanilla::{opcodes::ServerOpcodeMessage, SMSG_SUPERCEDED_SPELL},
};
use spacetimedb::{table, ReducerContext, Table};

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

// A world port keeps the same client descriptors even when the destination
// remints PlayerSkill ids. A new login packs them again in saved order.
#[table(accessor = game_skill_slots)]
pub struct SkillSlots {
    #[primary_key]
    pub character_guid: u64,
    pub lines: Vec<u32>,
}

crate::character_owned!(delete, fn sweep_delete_game_skill_slots(ctx, character_guid) {
    ctx.db.game_skill_slots().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_skill_slots(ctx, character_guid, io) {
    table = game_skill_slots,
    primary_key = character_guid,
});

impl SkillSlots {
    fn position(&self, line: u32) -> Option<u8> {
        self.lines
            .iter()
            .position(|&stored| stored == line)
            .map(|slot| slot as u8)
    }

    fn learn(&mut self, line: u32) -> Option<u8> {
        if let Some(slot) = self.position(0) {
            self.lines[usize::from(slot)] = line;
            return Some(slot);
        }
        if self.lines.len() >= usize::from(idx::SKILL_SLOTS) {
            return None;
        }
        self.lines.push(line);
        Some((self.lines.len() - 1) as u8)
    }
}

// The reference saves SkillStatusMap in traversal order and loads without ORDER BY.
// Reproduce the observed libstdc++ bucket order for creation and the saved roster.
// A new bucket leads the list. A collision leads the existing bucket's run.
fn skill_traversal(lines: &[u32], mut buckets: u32) -> (Vec<u32>, u32) {
    fn insert(order: &mut Vec<u32>, line: u32, buckets: u32) {
        let at = order
            .iter()
            .position(|other| other % buckets == line % buckets)
            .unwrap_or(0);
        order.insert(at, line);
    }
    let mut order = Vec::with_capacity(lines.len());
    for &line in lines {
        if order.len() == buckets as usize {
            buckets = match buckets {
                13 => 29,
                29 => 59,
                59 => 127,
                _ => 257,
            };
            let mut grown = Vec::with_capacity(lines.len());
            for old in order {
                insert(&mut grown, old, buckets);
            }
            order = grown;
        }
        insert(&mut order, line, buckets);
    }
    (order, buckets)
}

fn saved_skill_order(lines: &[u32]) -> Vec<u32> {
    let (order, buckets) = skill_traversal(lines, 13);
    skill_traversal(&order, buckets).0
}

// LearnDefaultSpells grants abilities as each new line is learned. On return,
// Player::_LoadSkills grants them by traversing loadedSkillValues instead.
pub(super) fn order_proficiencies(
    ctx: &ReducerContext,
    guid: u64,
    first: bool,
    learned: &mut [u32],
) {
    use crate::skilldata::game_skill_ability;
    let Some(slots) = ctx.db.game_skill_slots().character_guid().find(guid) else {
        return;
    };
    let lines = if first {
        slots.lines
    } else {
        skill_traversal(&slots.lines, 13).0
    };
    let mut grants: Vec<_> = learned
        .iter()
        .copied()
        .filter(|&id| lyracore_shared::item::proficiency_grant(id).is_some())
        .collect();
    grants.sort_by_cached_key(|&spell| {
        let index = ctx
            .db
            .game_skill_ability()
            .by_spell()
            .filter(spell)
            .filter(|ability| ability.acquire_method == 2)
            .filter_map(|ability| lines.iter().position(|&line| line == ability.skill_line))
            .min()
            .unwrap_or(usize::MAX);
        (index, spell)
    });
    // Keep the other spellbook entries in their original positions.
    for (slot, spell) in learned
        .iter_mut()
        .filter(|id| lyracore_shared::item::proficiency_grant(**id).is_some())
        .zip(grants)
    {
        *slot = spell;
    }
}

pub(crate) fn load_skill_slots(ctx: &ReducerContext, guid: u64, login: bool, first: bool) {
    let table = ctx.db.game_skill_slots();
    if !login && table.character_guid().find(guid).is_some() {
        return;
    }
    let Some(entity) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let starting = crate::skill::starting_lines(ctx, &entity);
    let mut rows: Vec<_> = ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(guid)
        .filter(|row| row.current != 0 && crate::skill::can_load(ctx, &entity, row.skill_line))
        .collect();
    rows.sort_unstable_by_key(|row| {
        (
            starting
                .iter()
                .position(|line| *line == row.skill_line)
                .unwrap_or(usize::MAX),
            row.id,
        )
    });
    let mut lines = Vec::new();
    for row in rows {
        if !lines.contains(&row.skill_line) && lines.len() < usize::from(idx::SKILL_SLOTS) {
            lines.push(row.skill_line);
        }
    }
    if starting.is_empty() {
        // Minimal packages may only carry explicit skill keys.
        lines.sort_unstable();
    } else if !first {
        lines = saved_skill_order(&lines);
    }
    table.character_guid().delete(guid);
    table.insert(SkillSlots {
        character_guid: guid,
        lines,
    });
}

pub(super) fn skills(ctx: &ReducerContext, guid: u64) -> Vec<codec::SkillView> {
    let rows: std::collections::BTreeMap<_, _> = ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(guid)
        .map(|row| (row.skill_line, row.view(ctx)))
        .collect();
    let Some(slots) = ctx.db.game_skill_slots().character_guid().find(guid) else {
        return rows.into_values().collect();
    };
    slots
        .lines
        .iter()
        .map(|line| rows.get(line).copied().unwrap_or_default())
        .collect()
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
    if previous.map(|r| (r.step, r.current, r.max_rank))
        == current.map(|r| (r.step, r.current, r.max_rank))
    {
        return;
    }
    let table = ctx.db.game_skill_slots();
    let Some(mut slots) = table.character_guid().find(row.character_guid) else {
        return;
    };
    let slot = match slots.position(row.skill_line) {
        Some(slot) => {
            if current.is_none() {
                slots.lines[usize::from(slot)] = 0;
                table.character_guid().update(slots);
            }
            slot
        }
        None if current.is_some() => {
            let Some(slot) = slots.learn(row.skill_line) else {
                return;
            };
            table.character_guid().update(slots);
            slot
        }
        None => return,
    };
    if !super::has_world_session(ctx, row.character_guid) {
        return;
    }
    let before = previous.map(|r| r.view(ctx).slot()).unwrap_or_default();
    let after = current.map(|r| r.view(ctx).slot()).unwrap_or_default();
    if before == after {
        return;
    }
    let profession_changed = previous.is_none() != current.is_none()
        && lyracore_shared::trainer::is_primary_profession_line(row.skill_line);
    let free_primary_professions = || {
        lyracore_shared::trainer::free_primary_profession_slots(
            ctx.db
                .game_player_skill()
                .by_character()
                .filter(row.character_guid)
                .filter(|r| lyracore_shared::trainer::is_primary_profession_line(r.skill_line))
                .count(),
        )
    };
    let write = |fields: &mut UpdateMaskValues| {
        codec::add_skill_change(fields, slot, before, after);
        if profession_changed {
            fields.set_u32(idx::PLAYER_CHARACTER_POINTS2, free_primary_professions());
        }
    };
    let training = TRAINING.with_borrow_mut(|pending| {
        let Some((_, fields)) = pending
            .as_mut()
            .filter(|(guid, _)| *guid == row.character_guid)
        else {
            return false;
        };
        write(fields);
        true
    });
    if training || super::owner::queue_fields(row.character_guid, write) {
        return;
    }
    let mut fields = UpdateMaskValues::new();
    codec::add_skill_change(&mut fields, slot, before, after);
    let (opcode, body) = codec::build_values_update_raw(row.character_guid, &fields);
    super::send_raw_to_character(ctx, row.character_guid, opcode, body);
    if profession_changed {
        let (opcode, body) = codec::build_free_primary_professions_values(
            row.character_guid,
            free_primary_professions(),
        );
        super::send_raw_to_character(ctx, row.character_guid, opcode, body);
    }
}

pub(crate) fn skill_bonus_changed(ctx: &ReducerContext, skill: &PlayerSkill) {
    let Some(slot) = ctx
        .db
        .game_skill_slots()
        .character_guid()
        .find(skill.character_guid)
        .and_then(|slots| slots.position(skill.skill_line))
    else {
        return;
    };
    if let Some((opcode, body)) =
        codec::build_skill_values(skill.character_guid, slot, skill.view(ctx).slot())
    {
        super::send_raw_to_character(ctx, skill.character_guid, opcode, body);
    }
}

#[cfg(test)]
mod cooldown_tests {
    use super::initial_cooldown;
    use spacetimedb::Timestamp;

    #[test]
    fn login_reports_hearthstone_and_potion_category_time_after_one_second() {
        use lyracore_protocol::messages::vanilla::{
            opcodes::ServerOpcodeMessage, SMSG_INITIAL_SPELLS,
        };

        let timer = |spell_id, item_id, category, own_ms: i64, shared_ms: i64| {
            let row = crate::SpellCd {
                id: spell_id as u64,
                caster_guid: 1,
                spell_id,
                item_id,
                category,
                ready_at: Timestamp::from_micros_since_unix_epoch(own_ms * 1000),
                category_ready_micros: shared_ms * 1000,
                held_spell_ready_micros: 0,
            };
            initial_cooldown(row, 1_000_000).unwrap()
        };
        let book = SMSG_INITIAL_SPELLS {
            unknown1: 0,
            initial_spells: vec![],
            cooldowns: vec![
                timer(8690, 6948, 89, 0, 3_600_000),
                timer(439, 118, 4, 120_000, 120_000),
            ],
        };
        let packet =
            super::super::bounded(ServerOpcodeMessage::SMSG_INITIAL_SPELLS(Box::new(book)));
        assert_eq!(packet.opcode, 0x12a);
        let mut expected = vec![0, 0, 0, 2, 0];
        for (spell, item, category, own, shared) in [
            (8690u16, 6948u16, 89u16, 0u32, 3_599_000u32),
            (439, 118, 4, 119_000, 119_000),
        ] {
            for field in [spell, item, category] {
                expected.extend(field.to_le_bytes());
            }
            expected.extend(own.to_le_bytes());
            expected.extend(shared.to_le_bytes());
        }
        assert_eq!(packet.body, expected);
    }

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
fn learning_reuses_the_first_vacancy_without_moving_other_skills() {
    let mut slots = SkillSlots {
        character_guid: 1,
        lines: vec![129, 0, 185, 0, 356],
    };
    assert_eq!(slots.learn(186), Some(1));
    assert_eq!(slots.learn(171), Some(3));
    assert_eq!(slots.lines, [129, 186, 185, 171, 356]);
    slots.lines.resize(128, 1);
    assert_eq!(slots.learn(164), None);
}
