use spacetimedb::{table, Identity, ReducerContext, Table};

use lyracore_shared::constants::starter_item;
use lyracore_shared::item::weapon_subclass;
use lyracore_shared::race_class::{mask_admits, ZeroMask};
use lyracore_shared::spell::taxonomy::{A_MOD_SKILL, E_SKILL};

use crate::skilldata::{
    game_skill_ability, game_skill_availability, game_skill_line, SkillAbility,
};
use crate::{game_player_spell, game_spell_effect, game_world_entity, Aura, WorldEntity};

mod riding;
mod unlearn;
pub(crate) use riding::convert_old_riding;
pub(crate) use unlearn::{drop_skill, unlearn_skill};

pub const SKILL_PER_LEVEL: u32 = 5;
// vmangos ABILITY_LEARNED_ON_GET_RACE_OR_CLASS_SKILL: knowing the spell grants its skill line.
const ACQUIRED_WITH_RACE_OR_CLASS_SKILL: i32 = 2;

pub mod skill_line {
    pub const BOW: u32 = 45;
    pub const GUN: u32 = 46;
    pub const CROSSBOW: u32 = 226;
    pub const THROWN: u32 = 176;
    pub const WAND: u32 = 228;
    pub const AXE_1H: u32 = 44;
    pub const AXE_2H: u32 = 172;
    pub const MACE_1H: u32 = 54;
    pub const MACE_2H: u32 = 160;
    pub const POLEARM: u32 = 229;
    pub const SWORD_1H: u32 = 43;
    pub const SWORD_2H: u32 = 55;
    pub const STAFF: u32 = 136;
    pub const FIST: u32 = 473;
    pub const DAGGER: u32 = 173;
    pub const UNARMED: u32 = 162;
    pub const DEFENSE: u32 = 95;
    pub const COOKING: u32 = 185;
    pub const SKINNING: u32 = 393;
    pub const LEATHERWORKING: u32 = 165;
    pub const HERBALISM: u32 = 182;
    pub const MINING: u32 = 186;
    pub const ALCHEMY: u32 = 171;
    pub const FIRST_AID: u32 = 129;
    pub const TAILORING: u32 = 197;
    pub const BLACKSMITHING: u32 = 164;
    pub const ENGINEERING: u32 = 202;
    pub const ENCHANTING: u32 = 333;
    pub const FISHING: u32 = 356;

    pub const POISONS: u32 = 40;
    pub const SURVIVAL: u32 = 142;
    pub const LOCKPICKING: u32 = 633;
    pub const RIDING: u32 = lyracore_shared::trainer::RIDING_SKILL_LINE;
}

pub(crate) fn is_profession_line(line: u32) -> bool {
    use skill_line::*;
    matches!(
        line,
        COOKING
            | FIRST_AID
            | TAILORING
            | LEATHERWORKING
            | BLACKSMITHING
            | ENGINEERING
            | ALCHEMY
            | ENCHANTING
            | MINING
            | HERBALISM
            | SKINNING
            | FISHING
    )
}

pub const APPRENTICE_CAP: u16 = 75;

pub(crate) fn weapon_subclass_to_skill_line(subclass: u8) -> u32 {
    use skill_line::*;
    match subclass {
        0 => AXE_1H,
        1 => AXE_2H,
        2 => BOW,
        3 => GUN,
        16 => THROWN,
        18 => CROSSBOW,
        19 => WAND,
        4 => MACE_1H,
        5 => MACE_2H,
        6 => POLEARM,
        7 => SWORD_1H,
        8 => SWORD_2H,
        10 => STAFF,
        13 => FIST,
        15 => DAGGER,
        _ => UNARMED,
    }
}

pub(crate) fn skill_cap_for_level(level: u32) -> u32 {
    level * SKILL_PER_LEVEL
}

fn next_skill(current: u16, cap: u16) -> Option<u16> {
    (current > 0 && current < cap).then(|| current + 1)
}

// SpellCaster::GetLevelForTarget with the default WorldBossLevelDiff.
fn relative_level(opponent_level: u32, unit_level: u32, rank: Option<u8>) -> u32 {
    const WORLD_BOSS: u8 = 3;
    if rank == Some(WORLD_BOSS) {
        opponent_level.saturating_add(3).min(255)
    } else {
        unit_level
    }
}

pub(crate) fn level_for_opponent(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    opponent_level: u32,
) -> u32 {
    if unit.is_player()
        || crate::creatures::pet::is_pet(unit.guid, unit.owner_guid, || {
            crate::creatures::guardian::is_guardian(ctx, unit.guid)
        })
    {
        return unit.level;
    }
    let rank = crate::combat::reads::creature(ctx, unit.entry).map(|t| t.rank);
    relative_level(opponent_level, unit.level, rank)
}

fn defense_skillup_chance_bp(current: u32, level: u32, attacker_level: u32) -> u32 {
    let cap = skill_cap_for_level(level);
    if current == 0 || current >= cap {
        return 0;
    }
    let difference = attacker_level
        .min(level + 5)
        .saturating_sub(crate::xp::grey_level(level))
        .max(3);
    ((300 * difference * (cap - current) + level / 2) / level).min(10_000)
}

// Player::UpdateCombatSkills normalizes the last tenth to a level-60 skill range.
// The last three points reduce the base chance before adding the intellect bonus.
fn weapon_skillup_chance_bp(current: u32, level: u32, intellect: u32) -> u32 {
    let cap = skill_cap_for_level(level);
    if current == 0 || current >= cap {
        return 0;
    }
    let remaining = cap - current;
    let cap = cap as f32;
    let skill = current as f32;
    let mut percent = if skill < cap * 0.9 {
        cap * 0.9 * 50.0 / skill
    } else {
        let scale = 300.0 / cap;
        let mut chance = (0.5 - 0.0168966 * skill * scale + 0.0152069 * cap * scale) * 100.0;
        if remaining <= 3 {
            chance *= 0.5 / (4 - remaining) as f32;
        }
        chance
    };
    percent += (0.02 * intellect as f32).min(10.0);
    (percent.clamp(0.0, 100.0) * 100.0).round() as u32
}

pub(crate) fn gain_crafting_skill(
    ctx: &ReducerContext,
    guid: u64,
    line: u32,
    yellow: u32,
    gray: u32,
) {
    roll_skill_point(ctx, guid, line, |current| {
        crafting_chance_bp(current, yellow, gray)
    });
}

fn crafting_chance_bp(current: u32, yellow: u32, gray: u32) -> u32 {
    if current >= gray {
        0
    } else if current >= yellow.midpoint(gray) {
        2_500
    } else if current >= yellow {
        7_500
    } else {
        10_000
    }
}

pub(crate) fn skillup_chance_bp(current: u32, orange: u32, gray: u32) -> u32 {
    if gray <= orange {
        return 10_000;
    }
    if current < orange {
        return 10_000;
    }
    if current >= gray {
        return 0;
    }
    let span = gray - orange;
    (gray - current) * 10_000 / span
}

pub(crate) fn raised_cap(current_cap: u16, offered_cap: u16) -> u16 {
    current_cap.max(offered_cap)
}

#[table(accessor = game_player_skill, public, index(accessor = by_character, btree(columns = [character_guid])))]
pub struct PlayerSkill {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub owner_identity: Identity,
    pub skill_line: u32,
    pub current: u16,
    pub max_rank: u16,
    /// High half of PLAYER_SKILL_INDEX. A cap alone does not grant a tier.
    #[default(0)]
    pub step: u16,
}

impl PlayerSkill {
    pub(crate) fn view(&self, ctx: &ReducerContext) -> lyracore_protocol::codec::SkillView {
        let (temporary_bonus, permanent_bonus) =
            skill_bonuses(ctx, self.character_guid, self.skill_line);
        lyracore_protocol::codec::SkillView {
            step: self.step,
            line: self.skill_line,
            current: self.current,
            maximum: self.max_rank,
            temporary_bonus,
            permanent_bonus,
        }
    }

    pub(crate) fn insert(ctx: &ReducerContext, row: Self) -> Self {
        let row = ctx.db.game_player_skill().insert(row);
        crate::native::book::skill_changed(ctx, None, Some(&row));
        refresh_weapon_crit(ctx, &row);
        row
    }

    pub(crate) fn update(self, ctx: &ReducerContext) -> Self {
        let previous = ctx.db.game_player_skill().id().find(self.id);
        let row = ctx.db.game_player_skill().id().update(self);
        crate::native::book::skill_changed(ctx, previous.as_ref(), Some(&row));
        refresh_weapon_crit(ctx, &row);
        row
    }

    pub(crate) fn delete(ctx: &ReducerContext, id: u64) {
        if let Some(row) = ctx.db.game_player_skill().id().find(id) {
            ctx.db.game_player_skill().id().delete(id);
            crate::native::book::skill_changed(ctx, Some(&row), None);
            refresh_weapon_crit(ctx, &row);
        }
    }
}

fn refresh_weapon_crit(ctx: &ReducerContext, skill: &PlayerSkill) {
    if skill.skill_line == skill_line::DEFENSE
        || skill.skill_line == equipped_weapon_skill_line(ctx, skill.character_guid)
        || Some(skill.skill_line)
            == equipped_weapon_skill_line_at(
                ctx,
                skill.character_guid,
                crate::items::equip_slot::RANGED,
            )
    {
        crate::spell::recompute_sheet(ctx, skill.character_guid);
    }
}

crate::character_owned!(delete, fn sweep_delete_game_player_skill(ctx, character_guid) {
    let skills = ctx.db.game_player_skill();
    for r in skills.by_character().filter(&character_guid).collect::<Vec<_>>() {
        PlayerSkill::delete(ctx, r.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_player_skill(ctx, character_guid, io) {
    table = game_player_skill,
    by = by_character,
    remint = id,
});

fn equipped_weapon_skill_line(ctx: &ReducerContext, guid: u64) -> u32 {
    equipped_weapon_skill_line_at(ctx, guid, starter_item::MAINHAND_SLOT)
        .unwrap_or(skill_line::UNARMED)
}

fn equipped_weapon_skill_line_at(ctx: &ReducerContext, guid: u64, slot: u8) -> Option<u32> {
    equipped_weapon_subclass(ctx, guid, slot).map(weapon_subclass_to_skill_line)
}

fn equipped_weapon_subclass(ctx: &ReducerContext, guid: u64, slot: u8) -> Option<u8> {
    let equipped = crate::items::equipped_in_slot(ctx, guid, slot)?;
    let (inst, tmpl) = (equipped.item(), equipped.template());
    (tmpl.class == starter_item::CLASS_WEAPON && !crate::items::item_is_broken(tmpl, inst))
        .then_some(tmpl.subclass)
}

pub(crate) fn skill_bonuses(ctx: &ReducerContext, guid: u64, line: u32) -> (i16, i16) {
    // Enchantment spells flattened by the importer are ModSkill (30), never talent bonuses.
    let gear = if line == skill_line::DEFENSE {
        crate::items::equipped_stat_bonus(ctx, guid, crate::items::EquipStat::Defense) as i16
    } else {
        0
    };
    let bonuses = crate::spell::auras_on(ctx, guid)
        .filter(|aura| aura.eff_kind == A_MOD_SKILL && aura.eff_p0 == line as i32)
        .map(|aura| {
            let amount = (aura.amount as i16).wrapping_mul(i16::from(aura.stacks.max(1)));
            (amount, aura.eff_p1 == 1)
        });
    fold_skill_bonuses(gear, bonuses)
}

fn fold_skill_bonuses(gear: i16, bonuses: impl Iterator<Item = (i16, bool)>) -> (i16, i16) {
    bonuses.fold((gear, 0i16), |(temporary, permanent), (amount, talent)| {
        if talent {
            (temporary, permanent.wrapping_add(amount))
        } else {
            (temporary.wrapping_add(amount), permanent)
        }
    })
}

pub(crate) fn aura_changed(ctx: &ReducerContext, previous: Option<&Aura>, current: Option<&Aura>) {
    let contribution = |aura: &Aura| {
        (aura.eff_kind == A_MOD_SKILL).then_some((
            aura.target_guid,
            aura.eff_p0,
            aura.eff_p1,
            aura.amount,
            aura.stacks.max(1),
        ))
    };
    if previous.and_then(contribution) == current.and_then(contribution) {
        return;
    }
    let mut lines = Vec::new();
    for aura in previous
        .into_iter()
        .chain(current)
        .filter(|aura| aura.eff_kind == A_MOD_SKILL)
    {
        let key = (aura.target_guid, aura.eff_p0 as u32);
        if !lines.contains(&key) {
            lines.push(key);
        }
    }
    for (guid, line) in lines {
        bonus_changed(ctx, guid, line);
    }
}

pub(crate) fn bonus_changed(ctx: &ReducerContext, guid: u64, line: u32) {
    if let Some(skill) = ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(guid)
        .find(|skill| skill.skill_line == line)
    {
        crate::native::book::skill_bonus_changed(ctx, &skill);
        refresh_weapon_crit(ctx, &skill);
    }
}

pub(crate) fn skill_value(ctx: &ReducerContext, guid: u64, line: u32, maximum: bool) -> u32 {
    let Some(skill) = ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(guid)
        .find(|skill| skill.skill_line == line)
    else {
        return 0;
    };
    u32::from(effective_skill(ctx, &skill, maximum))
}

pub(crate) fn effective_skill(ctx: &ReducerContext, skill: &PlayerSkill, maximum: bool) -> u16 {
    let (temporary, permanent) = skill_bonuses(ctx, skill.character_guid, skill.skill_line);
    let base = if maximum {
        skill.max_rank
    } else {
        skill.current
    };
    skill_with_bonuses(base, temporary, permanent)
}

pub(crate) fn skill_with_bonuses(base: u16, temporary: i16, permanent: i16) -> u16 {
    (i32::from(base) + i32::from(temporary) + i32::from(permanent)).max(0) as u16
}

pub(crate) fn effective_weapon_skill(ctx: &ReducerContext, attacker: &WorldEntity) -> u32 {
    if !attacker.is_player() || crate::form::combat_profile(ctx, attacker.guid).is_natural() {
        return skill_cap_for_level(attacker.level);
    }
    let line = equipped_weapon_skill_line(ctx, attacker.guid);
    skill_value(ctx, attacker.guid, line, false)
}

pub(crate) fn effective_ranged_weapon_skill(ctx: &ReducerContext, attacker: &WorldEntity) -> u32 {
    if !attacker.is_player() {
        return skill_cap_for_level(attacker.level);
    }
    let Some(line) =
        equipped_weapon_skill_line_at(ctx, attacker.guid, crate::items::equip_slot::RANGED)
    else {
        return 0;
    };
    if crate::form::combat_profile(ctx, attacker.guid).is_natural() {
        return skill_cap_for_level(attacker.level);
    }
    skill_value(ctx, attacker.guid, line, false)
}

pub(crate) fn effective_defense_skill(ctx: &ReducerContext, target: &WorldEntity) -> u32 {
    defense_skill(ctx, target, false)
}

pub(crate) fn defense_skill(ctx: &ReducerContext, target: &WorldEntity, maximum: bool) -> u32 {
    if !target.is_player() {
        return skill_cap_for_level(target.level);
    }
    let base = skill_value(ctx, target.guid, skill_line::DEFENSE, maximum);
    let aura = crate::modifiers::combat_field_bonus(ctx, target.guid, crate::spell::COMBAT_DEFENSE);
    (i64::from(base) + i64::from(aura)).clamp(0, i64::from(u32::MAX)) as u32
}

fn roll_and_raise_skill(
    ctx: &ReducerContext,
    guid: u64,
    line: u32,
    chance_bp: impl FnOnce(u32) -> u32,
) -> Option<u32> {
    let mut row = ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(&guid)
        .find(|s| s.skill_line == line)?;
    let next = next_skill(row.current, row.max_rank)?;
    let chance = chance_bp(row.current.into());
    if chance == 0 || ctx.random::<u32>() % 10_000 >= chance {
        return None;
    }
    row.current = next;
    Some(row.update(ctx).current.into())
}

fn weapon_practice_line(
    source: crate::combat::HitSource,
    shifted: bool,
    subclass: Option<u8>,
) -> Option<u32> {
    use crate::combat::HitSource;
    if shifted || !source.is_weapon() {
        return None;
    }
    match (source, subclass) {
        (HitSource::MainHand, Some(weapon_subclass::FISHING_POLE)) => None,
        (HitSource::MainHand, None) => Some(skill_line::UNARMED),
        (_, weapon) => weapon.map(weapon_subclass_to_skill_line),
    }
}

pub(crate) fn gain_weapon_skill(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    source: crate::combat::HitSource,
) {
    use crate::combat::HitSource;
    use crate::items::equip_slot;
    let slot = match source {
        HitSource::MainHand => starter_item::MAINHAND_SLOT,
        HitSource::OffHand => equip_slot::OFFHAND,
        HitSource::Ranged => equip_slot::RANGED,
        _ => return,
    };
    let shifted =
        crate::form::shapeshift_state(ctx, attacker).is_some_and(|form| form.acts_as_shapeshifted);
    let subclass = equipped_weapon_subclass(ctx, attacker.guid, slot);
    if let Some(line) = weapon_practice_line(source, shifted, subclass) {
        roll_and_raise_skill(ctx, attacker.guid, line, |current| {
            weapon_skillup_chance_bp(current, attacker.level, attacker.intellect)
        });
    }
}

pub(crate) fn gain_defense_skill(
    ctx: &ReducerContext,
    target: &WorldEntity,
    attacker: &WorldEntity,
) {
    if attacker.is_player() || attacker.has_character_owner() {
        return;
    }
    roll_and_raise_skill(ctx, target.guid, skill_line::DEFENSE, |current| {
        let level = level_for_opponent(ctx, attacker, target.level);
        defense_skillup_chance_bp(current, target.level, level)
    });
}

pub(crate) fn is_combat_skill_line(line: u32) -> bool {
    lyracore_shared::trainer::is_combat_skill_line(line)
}

pub(crate) fn is_riding_skill_line(line: u32) -> bool {
    line == skill_line::RIDING
}

pub(crate) fn learn_riding(ctx: &ReducerContext, guid: u64, rank: u16) {
    let skills = ctx.db.game_player_skill();
    if let Some(mut row) = skills
        .by_character()
        .filter(&guid)
        .find(|s| s.skill_line == skill_line::RIDING)
    {
        let tier = raised_cap(row.max_rank, rank).max(row.current);
        if tier != row.max_rank || tier != row.current {
            row.max_rank = tier;
            row.current = tier;
            row.update(ctx);
        }
    } else {
        PlayerSkill::insert(
            ctx,
            PlayerSkill {
                step: 0,
                id: 0,
                character_guid: guid,
                owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                skill_line: skill_line::RIDING,
                current: rank,
                max_rank: rank,
            },
        );
    }
}

const ALWAYS_MAX_VALUE: i32 = 0x10;
const MONO_VALUE: i32 = 0x400;

// Player::UpdateSpellTrainedSkills uses the first matching SkillRaceClassInfo row.
// The exact flag pair denotes a class specialization with a level-based rank.
fn skill_flags(ctx: &ReducerContext, owner: SkillOwner, line: u32) -> Option<i32> {
    crate::combat::reads::value(
        (owner.race, owner.class, line),
        |c| &mut c.skill_flags,
        || read_skill_flags(ctx, owner, line),
    )
}

fn read_skill_flags(ctx: &ReducerContext, owner: SkillOwner, line: u32) -> Option<i32> {
    ctx.db
        .game_skill_availability()
        .by_skill_line()
        .filter(line)
        .filter(|row| {
            mask_admits(row.race_mask, owner.race, ZeroMask::AdmitsAll)
                && mask_admits(row.class_mask, owner.class, ZeroMask::AdmitsAll)
        })
        .min_by_key(|row| row.id)
        .map(|row| row.flags)
}

pub(crate) fn can_load(ctx: &ReducerContext, entity: &WorldEntity, line: u32) -> bool {
    // _LoadSkills skips unknown and forbidden rows. Operator fixtures may
    // supply only the metadata for the skill under test.
    lyracore_protocol::messages::vanilla::Skill::try_from(line).is_ok()
        && (skill_flags(ctx, entity.into(), line).is_some()
            || (cfg!(feature = "debug_reducers")
                && ctx
                    .db
                    .game_skill_availability()
                    .by_skill_line()
                    .filter(line)
                    .next()
                    .is_none()))
}

// ObjectMgr::GetSkillRangeType excludes tiered skills. In build 5875 the only
// always-maximized rows with a skill tier are Riding and its old racial lines.
fn maximized_level_skill(line: u32, flags: i32) -> bool {
    flags & ALWAYS_MAX_VALUE != 0
        && !is_riding_skill_line(line)
        && !riding::OLD_RIDING_LINES.contains(&line)
}

/// The value a combat skill row starts at when it is first stored.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SkillStart {
    /// A first login or a learn in play: 1, or the cap on a line the race and class keep maximized.
    Starting,
    /// A row backfilled for an existing Character: the level cap, which a missing row read as.
    LevelCap,
}

impl SkillStart {
    pub(crate) fn at_login(first_login: bool) -> Self {
        if first_login {
            Self::Starting
        } else {
            Self::LevelCap
        }
    }
}

fn grants_race_or_class_skill(ability: &SkillAbility, owner: SkillOwner) -> bool {
    ability.acquire_method == ACQUIRED_WITH_RACE_OR_CLASS_SKILL
        && mask_admits(ability.race_mask, owner.race, ZeroMask::AdmitsAll)
        && mask_admits(ability.class_mask, owner.class, ZeroMask::AdmitsAll)
}

// Player::UpdateSpellTrainedSkills also runs during creation, before the
// Character has a WorldEntity. Use the same spell links at all three entry points.
#[derive(Clone, Copy)]
struct SkillOwner {
    guid: u64,
    race: u8,
    class: u8,
    level: u32,
}

impl From<&WorldEntity> for SkillOwner {
    fn from(entity: &WorldEntity) -> Self {
        Self {
            guid: entity.guid,
            race: entity.race(),
            class: entity.class(),
            level: entity.level,
        }
    }
}

const ARMOR_CATEGORY: u32 = 8;
const LANGUAGE_CATEGORY: u32 = 10;

fn fixed_rank(ctx: &ReducerContext, line: u32, flags: Option<i32>) -> Option<u16> {
    match ctx.db.game_skill_line().skill_line().find(line)?.category {
        ARMOR_CATEGORY => Some(1),
        // Non-native languages have the unlearnable flag and skill tier 21.
        LANGUAGE_CATEGORY if flags.is_none_or(|f| f & 0x20 == 0) => Some(300),
        _ => None,
    }
}

impl SkillOwner {
    fn grant(self, ctx: &ReducerContext, line: u32, acquired: bool, start: SkillStart) {
        let flags = skill_flags(ctx, self, line);
        let combat = is_combat_skill_line(line);
        let fixed = fixed_rank(ctx, line, flags);
        let maximized = flags.is_some_and(|f| maximized_level_skill(line, f));
        let granted = flags == Some(ALWAYS_MAX_VALUE | MONO_VALUE)
            || (acquired && (combat || maximized || (flags.is_some() && fixed.is_some())));
        if !granted
            || ctx
                .db
                .game_player_skill()
                .by_character()
                .filter(self.guid)
                .any(|row| row.skill_line == line)
        {
            return;
        }
        let max_rank = fixed.unwrap_or_else(|| skill_cap_for_level(self.level) as u16);
        let current = if maximized || fixed.is_some() || start == SkillStart::LevelCap {
            max_rank
        } else {
            1
        };
        PlayerSkill::insert(
            ctx,
            PlayerSkill {
                step: 0,
                id: 0,
                character_guid: self.guid,
                owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                skill_line: line,
                current,
                max_rank,
            },
        );
    }

    fn grant_known(self, ctx: &ReducerContext, start: SkillStart) {
        // A later ability on the same line can grant it even if the first does not.
        let mut linked = std::collections::BTreeMap::<u32, bool>::new();
        // Imported characters may have only raw skill values. Restore the
        // highest taught tier when loading their saved spellbook.
        let mut missing = std::collections::BTreeMap::new();
        let mut trained = std::collections::BTreeSet::new();
        for row in ctx.db.game_player_skill().by_character().filter(self.guid) {
            trained.insert(row.skill_line);
            if row.step == 0 && tiered_line(row.skill_line) {
                missing.insert(row.skill_line, row);
            }
        }
        for spell in ctx.db.game_player_spell().by_character().filter(self.guid) {
            if let Some(line) = rogue_skill(spell.spell_id) {
                grant_rogue_line(ctx, self.guid, line, self.level);
            }
            if !missing.is_empty() {
                if let Some((line, step)) = taught_tier(ctx, spell.spell_id) {
                    if let Some(row) = missing.get_mut(&line) {
                        row.step = row.step.max(step);
                    }
                }
            }
            for ability in ctx
                .db
                .game_skill_ability()
                .by_spell()
                .filter(spell.spell_id)
            {
                *linked.entry(ability.skill_line).or_default() |=
                    grants_race_or_class_skill(&ability, self);
            }
        }
        for row in missing.into_values().filter(|r| r.step != 0) {
            row.update(ctx);
        }
        for (line, acquired) in linked {
            if !trained.contains(&line) {
                self.grant(ctx, line, acquired, start);
            }
        }
    }
}

/// First grant of each skill from the character's starting spellbook.
fn starting_lines(ctx: &ReducerContext, entity: &WorldEntity) -> Vec<u32> {
    use crate::spell::spellbook::{createinfo_row_matches, game_createinfo_spell};
    let owner = SkillOwner::from(entity);
    let mut spells: Vec<_> = ctx
        .db
        .game_createinfo_spell()
        .iter()
        .filter(|row| createinfo_row_matches(row.race, row.class, owner.race, owner.class))
        .map(|row| row.spell_id)
        .collect();
    spells.sort_unstable();
    let mut lines = Vec::new();
    for spell in spells {
        for ability in ctx.db.game_skill_ability().by_spell().filter(spell) {
            if grants_race_or_class_skill(&ability, owner) && !lines.contains(&ability.skill_line) {
                lines.push(ability.skill_line);
            }
        }
    }
    lines
}

pub(crate) fn create_skills(ctx: &ReducerContext, guid: u64, race: u8, class: u8, level: u8) {
    SkillOwner {
        guid,
        race,
        class,
        level: level.into(),
    }
    .grant_known(ctx, SkillStart::Starting);
}

pub(crate) fn armor_skill(subclass: u8) -> Option<u32> {
    match subclass {
        1 => Some(415), // Cloth
        2 => Some(414), // Leather
        3 => Some(413), // Mail
        4 => Some(293), // Plate
        6 => Some(433), // Shield
        _ => None,
    }
}

fn ensure_armor_skills(ctx: &ReducerContext, guid: u64, class: u8) {
    use lyracore_shared::constants::armor_proficiency::{
        MAIL_PASSIVE_SPELL_ID, PLATE_PASSIVE_SPELL_ID,
    };
    use lyracore_shared::item::{item_class, Proficiency};
    let armor = Proficiency::derive(
        class,
        crate::spell::knows_spell(ctx, guid, PLATE_PASSIVE_SPELL_ID),
        crate::spell::knows_spell(ctx, guid, MAIL_PASSIVE_SPELL_ID),
    );
    let skills = ctx.db.game_player_skill();
    for subclass in [1, 2, 3, 4, 6] {
        let Some(line) = armor_skill(subclass) else {
            continue;
        };
        if armor.can_equip(item_class::ARMOR, subclass)
            && !skills
                .by_character()
                .filter(guid)
                .any(|s| s.skill_line == line)
        {
            PlayerSkill::insert(
                ctx,
                PlayerSkill {
                    step: 0,
                    id: 0,
                    character_guid: guid,
                    owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                    skill_line: line,
                    current: 1,
                    max_rank: 1,
                },
            );
        }
    }
}

pub(crate) fn grant_combat_skill_on_learn(
    ctx: &ReducerContext,
    guid: u64,
    spell_id: u32,
    start: SkillStart,
) {
    let Some(entity) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    use lyracore_shared::constants::armor_proficiency::{
        MAIL_PASSIVE_SPELL_ID, PLATE_PASSIVE_SPELL_ID,
    };
    if matches!(spell_id, MAIL_PASSIVE_SPELL_ID | PLATE_PASSIVE_SPELL_ID) {
        ensure_armor_skills(ctx, guid, entity.class());
    }
    let owner = SkillOwner::from(&entity);
    for ability in ctx.db.game_skill_ability().by_spell().filter(spell_id) {
        owner.grant(
            ctx,
            ability.skill_line,
            grants_race_or_class_skill(&ability, owner),
            start,
        );
    }
}

pub(crate) fn sync_level_caps(ctx: &ReducerContext, guid: u64, race: u8, class: u8, level: u32) {
    let owner = SkillOwner {
        guid,
        race,
        class,
        level,
    };
    let cap = skill_cap_for_level(level) as u16;
    let skills = ctx.db.game_player_skill();
    for mut row in skills.by_character().filter(&guid).collect::<Vec<_>>() {
        let always_max = skill_flags(ctx, owner, row.skill_line)
            .is_some_and(|flags| maximized_level_skill(row.skill_line, flags));
        let tracks_level = is_combat_skill_line(row.skill_line)
            || matches!(
                row.skill_line,
                skill_line::LOCKPICKING | skill_line::POISONS | skill_line::SURVIVAL
            );
        // Repair tabs saved with a mono rank by older Modules on login.
        if !always_max && !tracks_level {
            continue;
        }
        if row.max_rank != cap || (always_max && row.current != cap) {
            row.max_rank = cap;
            if always_max {
                row.current = cap;
            }
            row.update(ctx);
        }
    }
}

#[cfg_attr(not(has_packages), allow(dead_code))]
const PROFILE_SKILL_AVAILABILITY_LIMIT: usize = 16;

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn reconcile_profile_skill(
    ctx: &ReducerContext,
    guid: u64,
    line: u32,
) -> Result<bool, crate::actor::ActionRefusal> {
    if !is_combat_skill_line(line) {
        return Err(crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::Class,
            format!("skill line {line} is not a combat skill"),
        ));
    }
    let actor = crate::helpers::live_entity(ctx, guid).map_err(|_| {
        crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::MissingActor,
            format!("learner {guid} not in world"),
        )
    })?;
    let imported = ctx.db.game_skill_availability().count() > 0;
    let (admitted, identity_admitted, overflow) = if imported {
        let mut admitted = false;
        let mut identity_admitted = false;
        let mut overflow = false;
        for (examined, row) in ctx
            .db
            .game_skill_availability()
            .by_skill_line()
            .filter(&line)
            .take(PROFILE_SKILL_AVAILABILITY_LIMIT + 1)
            .enumerate()
        {
            if examined == PROFILE_SKILL_AVAILABILITY_LIMIT {
                overflow = true;
                break;
            }
            let identity_matches = mask_admits(row.race_mask, actor.race(), ZeroMask::AdmitsAll)
                && mask_admits(row.class_mask, actor.class(), ZeroMask::AdmitsAll);
            identity_admitted |= identity_matches;
            if identity_matches && i64::from(row.min_level) <= i64::from(actor.level) {
                admitted = true;
                break;
            }
        }
        (admitted, identity_admitted, overflow)
    } else {
        (
            line == skill_line::DEFENSE
                || line == skill_line::UNARMED
                || class_weapon_skill_lines(actor.class()).contains(&line),
            false,
            false,
        )
    };
    if !admitted {
        if overflow {
            return Err(crate::actor::ActionRefusal::new(
                crate::actor::ActionRefusalKind::ProfileLimit,
                format!(
                    "skill line {line} admission exceeded {PROFILE_SKILL_AVAILABILITY_LIMIT} availability rows"
                ),
            ));
        }
        let kind = if imported && identity_admitted {
            crate::actor::ActionRefusalKind::Level
        } else {
            crate::actor::ActionRefusalKind::Class
        };
        return Err(crate::actor::ActionRefusal::new(
            kind,
            format!(
                "skill line {line} is not available to race {} class {} at level {}",
                actor.race(),
                actor.class(),
                actor.level
            ),
        ));
    }

    // A profile stands in for a trained Character, so its skill sits at the level cap.
    let cap = skill_cap_for_level(actor.level) as u16;
    let skills = ctx.db.game_player_skill();
    if let Some(mut row) = skills
        .by_character()
        .filter(&guid)
        .find(|row| row.skill_line == line)
    {
        if row.max_rank >= cap && row.current >= cap {
            return Ok(false);
        }
        row.max_rank = row.max_rank.max(cap);
        row.current = row.current.max(cap);
        row.update(ctx);
    } else {
        PlayerSkill::insert(
            ctx,
            PlayerSkill {
                step: 0,
                id: 0,
                character_guid: guid,
                owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                skill_line: line,
                current: cap,
                max_rank: cap,
            },
        );
    }
    Ok(true)
}

pub(crate) fn gain_profession_skill(
    ctx: &ReducerContext,
    guid: u64,
    line: u32,
    orange: u32,
    gray: u32,
) {
    roll_skill_point(ctx, guid, line, |current| {
        if line == skill_line::FISHING {
            fishing_chance_bp(current)
        } else {
            skillup_chance_bp(current, orange, gray)
        }
    });
}

// Player::UpdateFishingSkill truncates to whole percentages before rolling.
fn fishing_chance_bp(current: u32) -> u32 {
    if current < 75 {
        10_000
    } else {
        (2500 / (current - 50)) * 100
    }
}

/// The skill point vmangos `Player::UpdateGatherSkill` may give for a lock that needs `required`.
pub(crate) fn gain_lock_skill(ctx: &ReducerContext, guid: u64, line: u32, required: u32) -> bool {
    roll_skill_point(ctx, guid, line, |current| {
        gathering_chance_bp(current, required)
    })
}

pub(crate) fn gain_skinning_skill(ctx: &ReducerContext, guid: u64, level: u32, elite: bool) {
    let steps = crate::config::server_config(ctx).skinning_skill_chance_steps;
    roll_skill_point(ctx, guid, skill_line::SKINNING, |current| {
        skinning_chance_bp(current, level, elite, steps)
    });
}

fn skinning_chance_bp(current: u32, level: u32, elite: bool, steps: u32) -> u32 {
    let required = if level < 20 {
        level.saturating_sub(10) * 10
    } else {
        level.saturating_mul(5)
    };
    // UpdateGatherSkill shifts the per-mille chance before UpdateSkillPro rolls.
    let chance = gathering_chance_bp(current, required) / 10 * if elite { 2 } else { 1 };
    chance
        .checked_shr(current.checked_div(steps).unwrap_or(0))
        .unwrap_or(0)
        * 10
}

// vmangos SkillGainChance with its default orange, yellow, green and grey rates.
fn gathering_chance_bp(current: u32, required: u32) -> u32 {
    match current.saturating_sub(required) {
        0..25 => 10_000,
        25..50 => 7_500,
        50..100 => 2_500,
        _ => 0,
    }
}

fn trial_skill_cap(line: u32, category: Option<u32>) -> Option<u32> {
    match (line, category) {
        (skill_line::FISHING, _) | (_, Some(9)) => Some(150),
        (_, Some(11)) => Some(100),
        _ => None,
    }
}

fn roll_skill_point(
    ctx: &ReducerContext,
    guid: u64,
    line: u32,
    chance_bp: impl FnOnce(u32) -> u32,
) -> bool {
    let Some(new_current) = roll_and_raise_skill(ctx, guid, line, |current| {
        if current >= 100 && crate::auth::trial_restricted(ctx, guid) {
            let category = ctx
                .db
                .game_skill_line()
                .skill_line()
                .find(line)
                .map(|row| row.category);
            if trial_skill_cap(line, category).is_some_and(|cap| current >= cap) {
                return 0;
            }
        }
        chance_bp(current)
    }) else {
        return false;
    };
    if ctx.db.game_world_entity().guid().find(guid).is_some() {
        grant_autolearn_abilities(ctx, guid, line, new_current);
    }
    true
}

pub(crate) fn learn_profession(ctx: &ReducerContext, guid: u64, skill_line: u32, cap: u16) {
    learn_tier(ctx, guid, skill_line, cap, 0);
}

fn learn_tier(ctx: &ReducerContext, guid: u64, skill_line: u32, cap: u16, step: u16) {
    let skills = ctx.db.game_player_skill();
    let minimum = if is_riding_skill_line(skill_line) {
        cap
    } else {
        1
    };
    if let Some(mut row) = skills
        .by_character()
        .filter(&guid)
        .find(|s| s.skill_line == skill_line)
    {
        let new_cap = raised_cap(row.max_rank, cap);
        let new_step = row.step.max(step);
        let current = row.current.max(minimum);
        if (new_cap, new_step, current) != (row.max_rank, row.step, row.current) {
            row.max_rank = new_cap;
            row.current = current;
            row.step = new_step;
            row.update(ctx);
        } else if step != 0 {
            // A profession's own automatic grants may teach it again.
            return;
        }
    } else {
        PlayerSkill::insert(
            ctx,
            PlayerSkill {
                id: 0,
                character_guid: guid,
                owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                skill_line,
                current: minimum,
                max_rank: cap,
                step,
            },
        );
    }
    let current = skills
        .by_character()
        .filter(&guid)
        .find(|s| s.skill_line == skill_line)
        .map(|s| s.current as u32)
        .unwrap_or(1);
    grant_autolearn_abilities(ctx, guid, skill_line, current);
}

fn tiered_line(line: u32) -> bool {
    is_profession_line(line)
        || is_riding_skill_line(line)
        || riding::OLD_RIDING_LINES.contains(&line)
}

// SpellMgr::LoadSpellLearnSkills reads CalculateSimpleValue from effect 118.
// The importer already adds the DBC base-point offset.
fn taught_tier(ctx: &ReducerContext, spell_id: u32) -> Option<(u32, u16)> {
    use lyracore_shared::spell::taxonomy::E_SCRIPTED;
    use lyracore_shared::trainer::SPELL_EFFECT_SKILL;
    let effect = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(spell_id)
        .find(|e| e.kind == E_SKILL || (e.kind == E_SCRIPTED && e.p1 == SPELL_EFFECT_SKILL))?;
    let line = u32::try_from(effect.p0).ok()?;
    let step = u16::try_from(effect.base_points).ok()?;
    (step != 0 && tiered_line(line)).then_some((line, step))
}

pub(crate) fn learn_spell_skill(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    if let Some((line, step)) = taught_tier(ctx, spell_id) {
        learn_tier(ctx, guid, line, step.saturating_mul(APPRENTICE_CAP), step);
    }
}

pub(crate) fn grant_autolearn_abilities(
    ctx: &ReducerContext,
    guid: u64,
    skill_line: u32,
    current: u32,
) {
    let spells: Vec<u32> = ctx
        .db
        .game_skill_ability()
        .by_skill_line()
        .filter(&skill_line)
        .filter(|a| matches!(a.acquire_method, 1 | 2) && a.min_skill.max(0) as u32 <= current)
        .map(|a| a.spell_id)
        .collect();
    for spell_id in spells {
        crate::spell::learn_spell(ctx, guid, spell_id);
    }
}

// Player::AddSpell grants these rogue lines even though their acquisition method is zero.
fn rogue_skill(spell: u32) -> Option<u32> {
    match spell {
        1804 => Some(skill_line::LOCKPICKING),
        2842 => Some(skill_line::POISONS),
        _ => None,
    }
}

pub(crate) fn grant_rogue_skill_on_learn(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    let Some(line) = rogue_skill(spell_id) else {
        return;
    };
    let level = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .map(|e| e.level)
        .unwrap_or(1);
    grant_rogue_line(ctx, guid, line, level);
}

fn grant_rogue_line(ctx: &ReducerContext, guid: u64, line: u32, level: u32) {
    let skills = ctx.db.game_player_skill();
    if skills
        .by_character()
        .filter(&guid)
        .any(|s| s.skill_line == line)
    {
        return;
    }
    let cap = skill_cap_for_level(level.max(1)) as u16;
    PlayerSkill::insert(
        ctx,
        PlayerSkill {
            step: 0,
            id: 0,
            character_guid: guid,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            skill_line: line,
            current: 1,
            max_rank: cap,
        },
    );
}

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_learn_profession(
    ctx: &ReducerContext,
    character_guid: u64,
    skill_line: u32,
    cap: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let _ = crate::helpers::live_entity(ctx, character_guid)?;
    learn_profession(ctx, character_guid, skill_line, cap as u16);
    spacetimedb::log::info!(
        "debug_learn_profession: guid={character_guid} learned profession skill_line={skill_line} (cap {cap})"
    );
    Ok(())
}

// Synthetic profession markers name trainer offerings, never game_spell rows.
#[cfg(feature = "debug_reducers")]
use lyracore_package_delta::fixture_ids::{
    LEARN_ALCHEMY_SPELL_ID, LEARN_AXE_1H_SPELL_ID, LEARN_BLACKSMITHING_SPELL_ID,
    LEARN_COOKING_SPELL_ID, LEARN_FIRST_AID_SPELL_ID, LEARN_HERBALISM_SPELL_ID,
    LEARN_LEATHERWORKING_SPELL_ID, LEARN_MINING_SPELL_ID, LEARN_POLEARM_SPELL_ID,
    LEARN_SKINNING_SPELL_ID, LEARN_TAILORING_SPELL_ID,
};

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_learn_profession_from_trainer(
    ctx: &ReducerContext,
    character_guid: u64,
    profession: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let spell_id = match profession {
        x if x == skill_line::COOKING => LEARN_COOKING_SPELL_ID,
        x if x == skill_line::SKINNING => LEARN_SKINNING_SPELL_ID,
        x if x == skill_line::LEATHERWORKING => LEARN_LEATHERWORKING_SPELL_ID,
        x if x == skill_line::MINING => LEARN_MINING_SPELL_ID,
        x if x == skill_line::HERBALISM => LEARN_HERBALISM_SPELL_ID,
        x if x == skill_line::ALCHEMY => LEARN_ALCHEMY_SPELL_ID,
        x if x == skill_line::FIRST_AID => LEARN_FIRST_AID_SPELL_ID,
        x if x == skill_line::TAILORING => LEARN_TAILORING_SPELL_ID,
        x if x == skill_line::BLACKSMITHING => LEARN_BLACKSMITHING_SPELL_ID,
        _ => {
            return Err(format!(
                "no profession-learn marker for skill_line {profession}"
            ))
        }
    };
    let player = crate::helpers::live_entity(ctx, character_guid)
        .map_err(|_| format!("learner {character_guid} not in world"))?;
    let trainer = crate::helpers::nearest_entity(ctx, &player, |e| {
        !e.is_player()
            && !e.dead
            && e.npc_flags & lyracore_shared::constants::npc_flags::TRAINER != 0
    })
    .ok_or_else(|| "no live trainer near learner".to_string())?;
    crate::trainer::apply_trainer_buy(ctx, character_guid, trainer.guid, spell_id)
        .map_err(|refusal| refusal.as_tag().into())
}

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_learn_weapon_from_trainer(
    ctx: &ReducerContext,
    character_guid: u64,
    skill_line: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let spell_id = match skill_line {
        x if x == self::skill_line::AXE_1H => LEARN_AXE_1H_SPELL_ID,
        x if x == self::skill_line::POLEARM => LEARN_POLEARM_SPELL_ID,
        _ => {
            return Err(format!(
                "no weapon-learn marker for skill_line {skill_line}"
            ))
        }
    };
    let player = crate::helpers::live_entity(ctx, character_guid)
        .map_err(|_| format!("learner {character_guid} not in world"))?;
    let trainer = crate::helpers::nearest_entity(ctx, &player, |e| {
        !e.is_player()
            && !e.dead
            && e.npc_flags & lyracore_shared::constants::npc_flags::TRAINER != 0
    })
    .ok_or_else(|| "no live trainer near learner".to_string())?;
    crate::trainer::apply_trainer_buy(ctx, character_guid, trainer.guid, spell_id)
        .map_err(|refusal| refusal.as_tag().into())
}

pub(crate) use lyracore_package_delta::fixture_ids::{
    LEARN_APPRENTICE_RIDING_SPELL_ID, LEARN_JOURNEYMAN_RIDING_SPELL_ID,
};

pub(crate) fn riding_marker_rank(spell_id: u32) -> Option<u16> {
    match spell_id {
        LEARN_APPRENTICE_RIDING_SPELL_ID => Some(75),
        LEARN_JOURNEYMAN_RIDING_SPELL_ID => Some(150),
        _ => None,
    }
}

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_learn_riding(
    ctx: &ReducerContext,
    character_guid: u64,
    rank: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let _ = crate::helpers::live_entity(ctx, character_guid)?;
    let rank = u16::try_from(rank).unwrap_or(u16::MAX);
    learn_riding(ctx, character_guid, rank);
    spacetimedb::log::info!("debug_learn_riding: guid={character_guid} riding -> {rank}");
    Ok(())
}

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_learn_riding_from_trainer(
    ctx: &ReducerContext,
    character_guid: u64,
    rank: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let spell_id = match rank {
        75 => LEARN_APPRENTICE_RIDING_SPELL_ID,
        150 => LEARN_JOURNEYMAN_RIDING_SPELL_ID,
        _ => return Err(format!("no riding offering at rank {rank} (75 or 150)")),
    };
    let player = crate::helpers::live_entity(ctx, character_guid)
        .map_err(|_| format!("learner {character_guid} not in world"))?;
    let trainer = crate::helpers::nearest_entity(ctx, &player, |e| {
        !e.is_player()
            && !e.dead
            && e.npc_flags & lyracore_shared::constants::npc_flags::TRAINER != 0
    })
    .ok_or_else(|| "no live trainer near learner".to_string())?;
    crate::trainer::apply_trainer_buy(ctx, character_guid, trainer.guid, spell_id)
        .map_err(|refusal| refusal.as_tag().into())
}

// Operator fixtures can lack the starter spells. These are the build 5875
// playercreateinfo_spell weapon lines, including the racial differences.
fn starting_weapon_skill_lines(race: u8, class: u8) -> &'static [u32] {
    use skill_line::*;
    match (race, class) {
        (1, 1) => &[AXE_1H, MACE_1H, SWORD_1H],
        (2, 1) => &[AXE_1H, AXE_2H, SWORD_1H],
        (3, 1) => &[AXE_1H, AXE_2H, MACE_1H],
        (4 | 7, 1) => &[DAGGER, MACE_1H, SWORD_1H],
        (5, 1) => &[DAGGER, SWORD_1H, SWORD_2H],
        (6, 1) => &[AXE_1H, MACE_1H, MACE_2H],
        (8, 1) => &[AXE_1H, DAGGER, THROWN],
        (_, 2) => &[MACE_1H, MACE_2H],
        (3 | 6, 3) => &[AXE_1H, GUN],
        (4, 3) => &[DAGGER, BOW],
        (_, 3) => &[AXE_1H, BOW],
        (_, 4) => &[DAGGER, THROWN],
        (_, 5) => &[MACE_1H, WAND],
        (_, 7) | (6, 11) => &[MACE_1H, STAFF],
        (_, 8) => &[STAFF, WAND],
        (_, 9) => &[DAGGER, WAND],
        (4, 11) => &[DAGGER, STAFF],
        _ => &[],
    }
}

pub(crate) fn class_weapon_skill_lines(class: u8) -> &'static [u32] {
    use skill_line::*;
    match class {
        1 => &[
            AXE_1H, AXE_2H, MACE_1H, MACE_2H, POLEARM, SWORD_1H, SWORD_2H, FIST, DAGGER,
        ],
        2 => &[
            AXE_1H, AXE_2H, MACE_1H, MACE_2H, POLEARM, SWORD_1H, SWORD_2H,
        ],
        3 => &[
            AXE_1H, AXE_2H, DAGGER, FIST, POLEARM, STAFF, SWORD_1H, SWORD_2H,
        ],
        4 => &[DAGGER, FIST, MACE_1H, SWORD_1H],
        5 => &[DAGGER, MACE_1H, STAFF],
        7 => &[AXE_1H, AXE_2H, DAGGER, FIST, MACE_1H, MACE_2H, STAFF],
        8 => &[DAGGER, STAFF, SWORD_1H],
        9 => &[DAGGER, STAFF, SWORD_1H],
        11 => &[DAGGER, FIST, MACE_1H, MACE_2H, STAFF],
        _ => &[],
    }
}

pub(crate) fn ensure_player_skills(
    ctx: &ReducerContext,
    guid: u64,
    level: u32,
    class: u8,
    start: SkillStart,
) -> Vec<u32> {
    let Some(entity) = ctx.db.game_world_entity().guid().find(guid) else {
        return Vec::new();
    };
    let owner = SkillOwner::from(&entity);
    // Every race and class starts with Unarmed. Its absence distinguishes
    // the sparse operator fixture from a World with starter proficiencies.
    if cfg!(feature = "debug_reducers")
        && start == SkillStart::Starting
        && !crate::spell::knows_spell(ctx, guid, 203)
    {
        ensure_armor_skills(ctx, guid, class);
        for line in [
            skill_line::DEFENSE,
            skill_line::UNARMED,
            equipped_weapon_skill_line(ctx, guid),
        ]
        .into_iter()
        .chain(
            starting_weapon_skill_lines(owner.race, class)
                .iter()
                .copied(),
        ) {
            owner.grant(ctx, line, true, start);
        }
    }
    owner.grant_known(ctx, start);
    // Player::UpdateSkillTrainedSpells also teaches abilities absent from
    // playercreateinfo_spell, such as the extra spell on the Troll racial line.
    let starting = starting_lines(ctx, &entity);
    for &line in &starting {
        let Some(skill) = ctx
            .db
            .game_player_skill()
            .by_character()
            .filter(guid)
            .find(|skill| skill.skill_line == line && skill.current != 0)
        else {
            continue;
        };
        for ability in ctx.db.game_skill_ability().by_skill_line().filter(line) {
            if grants_race_or_class_skill(&ability, owner)
                && ability.min_skill <= i32::from(skill.current)
                && !crate::spell::knows_spell(ctx, guid, ability.spell_id)
            {
                crate::spell::learn_spell(ctx, guid, ability.spell_id);
            }
        }
    }
    for mut row in ctx
        .db
        .game_player_skill()
        .by_character()
        .filter(guid)
        .collect::<Vec<_>>()
    {
        if let Some(rank) = fixed_rank(ctx, row.skill_line, skill_flags(ctx, owner, row.skill_line))
        {
            if (row.current, row.max_rank) != (rank, rank) {
                row.current = rank;
                row.max_rank = rank;
                row.update(ctx);
            }
        }
    }
    sync_level_caps(ctx, guid, owner.race, class, level);
    starting
}

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_set_skill(
    ctx: &ReducerContext,
    character_guid: u64,
    skill_line: u32,
    value: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let entity = crate::helpers::live_entity(ctx, character_guid)?;
    let cap = skill_cap_for_level(entity.level);
    let current = value.min(cap) as u16;
    let max_rank = cap as u16;
    let skills = ctx.db.game_player_skill();
    if let Some(mut row) = skills
        .by_character()
        .filter(&character_guid)
        .find(|s| s.skill_line == skill_line)
    {
        row.current = current;
        row.max_rank = max_rank;
        row.update(ctx);
    } else {
        PlayerSkill::insert(
            ctx,
            PlayerSkill {
                step: 0,
                id: 0,
                character_guid,
                owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                skill_line,
                current,
                max_rank,
            },
        );
    }
    spacetimedb::log::info!(
        "debug_set_skill: guid={character_guid} line={skill_line} -> {current}/{max_rank}"
    );
    Ok(())
}

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
pub fn debug_reseed_skills(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    // Refuse after Transfer begins because a reseed would miss the exported skill snapshot.
    let ch = crate::helpers::require_character(ctx, character_guid)
        .map_err(|_| format!("no game_character row for guid {character_guid}"))?;
    let _ = ensure_player_skills(
        ctx,
        ch.guid,
        ch.level as u32,
        ch.class,
        SkillStart::at_login(ch.first_login),
    );
    spacetimedb::log::info!(
        "debug_reseed_skills: guid={character_guid} class={} level={}",
        ch.class,
        ch.level
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_base_rogue_spells_grant_their_special_skills() {
        assert_eq!(rogue_skill(1804), Some(skill_line::LOCKPICKING));
        assert_eq!(rogue_skill(2842), Some(skill_line::POISONS));
        assert_eq!(rogue_skill(8681), None);
    }

    #[test]
    fn armor_proficiencies_use_the_prototype_skill_lines() {
        assert_eq!(
            [0, 1, 2, 3, 4, 5, 6, 7].map(armor_skill),
            [
                None,
                Some(415),
                Some(414),
                Some(413),
                Some(293),
                None,
                Some(433),
                None
            ]
        );
    }

    #[test]
    fn trial_skill_limits_follow_profession_category_and_cover_fishing_without_metadata() {
        assert_eq!(trial_skill_cap(171, Some(11)), Some(100));
        assert_eq!(trial_skill_cap(185, Some(9)), Some(150));
        assert_eq!(trial_skill_cap(skill_line::FISHING, None), Some(150));
        assert_eq!(trial_skill_cap(633, Some(6)), None);
        assert_eq!(trial_skill_cap(171, None), None);
    }

    #[test]
    fn a_lock_teaches_less_the_further_the_skill_is_above_it() {
        for (current, chance) in [
            (1, 10_000),
            (94, 10_000),
            (95, 7_500),
            (120, 2_500),
            (169, 2_500),
            (170, 0),
        ] {
            assert_eq!(gathering_chance_bp(current, 70), chance, "{current}");
        }
    }

    #[test]
    fn riding_is_neither_a_combat_line_nor_a_profession() {
        assert_eq!(skill_line::RIDING, 762, "verbatim SkillLine.dbc id");
        assert!(is_riding_skill_line(skill_line::RIDING));

        assert!(!is_combat_skill_line(skill_line::RIDING));
        assert!(!is_profession_line(skill_line::RIDING));
        for line in [
            skill_line::SWORD_1H,
            skill_line::DEFENSE,
            skill_line::COOKING,
        ] {
            assert!(!is_riding_skill_line(line), "line {line} is not riding");
        }
    }

    #[test]
    fn riding_markers_map_to_the_two_vanilla_tiers() {
        assert_eq!(
            riding_marker_rank(LEARN_APPRENTICE_RIDING_SPELL_ID),
            Some(75)
        );
        assert_eq!(
            riding_marker_rank(LEARN_JOURNEYMAN_RIDING_SPELL_ID),
            Some(150)
        );
        assert_eq!(
            riding_marker_rank(2050),
            None,
            "a real spell id is no marker"
        );
        assert_ne!(
            LEARN_APPRENTICE_RIDING_SPELL_ID, LEARN_JOURNEYMAN_RIDING_SPELL_ID,
            "two tiers need two marker ids or one offering shadows the other"
        );
    }

    #[test]
    fn skill_line_ids_are_the_verbatim_vanilla_dbc_values() {
        assert_eq!(skill_line::SWORD_1H, 43);
        assert_eq!(skill_line::AXE_1H, 44);
        assert_eq!(skill_line::MACE_1H, 54);
        assert_eq!(skill_line::SWORD_2H, 55);
        assert_eq!(skill_line::DEFENSE, 95);
        assert_eq!(skill_line::STAFF, 136);
        assert_eq!(skill_line::MACE_2H, 160);
        assert_eq!(skill_line::UNARMED, 162);
        assert_eq!(skill_line::AXE_2H, 172);
        assert_eq!(skill_line::DAGGER, 173);
        assert_eq!(skill_line::POLEARM, 229);
        assert_eq!(skill_line::FIST, 473);
    }

    #[test]
    fn weapon_subclass_maps_to_vanilla_skill_lines() {
        assert_eq!(weapon_subclass_to_skill_line(7), skill_line::SWORD_1H);
        assert_eq!(weapon_subclass_to_skill_line(8), skill_line::SWORD_2H);
        assert_eq!(weapon_subclass_to_skill_line(0), skill_line::AXE_1H);
        assert_eq!(weapon_subclass_to_skill_line(15), skill_line::DAGGER);
        assert_eq!(weapon_subclass_to_skill_line(10), skill_line::STAFF);
        assert_eq!(weapon_subclass_to_skill_line(16), skill_line::THROWN);
        assert_eq!(weapon_subclass_to_skill_line(2), skill_line::BOW);
        assert_eq!(weapon_subclass_to_skill_line(3), skill_line::GUN);
        assert_eq!(weapon_subclass_to_skill_line(18), skill_line::CROSSBOW);
        assert_eq!(weapon_subclass_to_skill_line(19), skill_line::WAND);
        assert_eq!(weapon_subclass_to_skill_line(255), skill_line::UNARMED);
    }

    #[test]
    fn skill_cap_is_level_times_five() {
        assert_eq!(skill_cap_for_level(1), 5);
        assert_eq!(skill_cap_for_level(60), 300);
        assert_eq!(skill_cap_for_level(0), 0);
    }

    #[test]
    fn next_skill_steps_one_and_caps() {
        assert_eq!(next_skill(0, 300), None);
        assert_eq!(next_skill(299, 300), Some(300));
        assert_eq!(next_skill(300, 300), None);
        assert_eq!(next_skill(305, 300), None);
    }

    #[test]
    fn defense_enchantment_offsets_the_penalty_before_clamping() {
        let (temporary, permanent) = fold_skill_bonuses(5, [(-10, false), (2, true)].into_iter());
        assert_eq!((temporary, permanent), (-5, 2));
        assert_eq!(skill_with_bonuses(1, temporary, permanent), 0);
        assert_eq!(skill_with_bonuses(300, temporary, permanent), 297);
    }

    #[test]
    fn defense_practice_scales_from_grey_level_to_five_levels_above() {
        // At 60, grey is 47. One remaining point gives 5 bp per level above grey.
        for (attacker, expected) in [(1, 15), (50, 15), (51, 20), (60, 65), (65, 90), (80, 90)] {
            assert_eq!(defense_skillup_chance_bp(299, 60, attacker), expected);
        }
        assert_eq!(defense_skillup_chance_bp(298, 60, 60), 130);
        assert_eq!(defense_skillup_chance_bp(1, 60, 60), 10_000);
        assert_eq!(defense_skillup_chance_bp(4, 1, 1), 900);
        assert_eq!(defense_skillup_chance_bp(34, 7, 7), 214);
    }

    #[test]
    fn world_boss_skill_uses_the_opponent_even_for_low_level_templates() {
        for template in [5, 63] {
            assert_eq!(
                skill_cap_for_level(relative_level(40, template, Some(3))),
                215
            );
            assert_eq!(
                skill_cap_for_level(relative_level(60, template, Some(3))),
                315
            );
            assert_eq!(relative_level(254, template, Some(3)), 255);
        }
    }

    #[test]
    fn defense_practice_uses_target_relative_level_only_for_world_bosses() {
        assert_eq!(relative_level(40, 63, Some(3)), 43);
        assert_eq!(relative_level(40, 63, Some(1)), 63);
        assert_eq!(relative_level(40, 63, None), 63);
    }

    #[test]
    fn defense_practice_requires_a_learned_skill_below_the_level_cap() {
        assert_eq!(defense_skillup_chance_bp(1, 0, 60), 0);
        assert_eq!(defense_skillup_chance_bp(0, 60, 60), 0);
        assert_eq!(defense_skillup_chance_bp(300, 60, 60), 0);
        assert_eq!(defense_skillup_chance_bp(305, 60, 60), 0);
    }

    #[test]
    fn weapon_practice_respects_forms_poles_and_empty_hands() {
        use crate::combat::HitSource::*;
        assert_eq!(
            weapon_practice_line(MainHand, true, Some(weapon_subclass::SWORD_1H)),
            None
        );
        assert_eq!(weapon_practice_line(MainHand, true, None), None);
        assert_eq!(
            weapon_practice_line(MainHand, false, Some(weapon_subclass::FISHING_POLE)),
            None
        );
        assert_eq!(
            weapon_practice_line(MainHand, false, None),
            Some(skill_line::UNARMED)
        );
        assert_eq!(weapon_practice_line(OffHand, false, None), None);
        assert_eq!(weapon_practice_line(Ranged, false, None), None);
        assert_eq!(
            weapon_practice_line(OffHand, false, Some(weapon_subclass::SWORD_1H)),
            Some(skill_line::SWORD_1H)
        );
        assert_eq!(
            weapon_practice_line(Ranged, true, Some(weapon_subclass::BOW)),
            None
        );
    }

    #[test]
    fn weapon_practice_tapers_before_adding_capped_intellect() {
        for (current, chance) in [
            (1, 10_000),
            (225, 6000),
            (269, 5019),
            (270, 5000),
            (297, 219),
            (298, 67),
            (299, 17),
            (300, 0),
        ] {
            assert_eq!(
                weapon_skillup_chance_bp(current, 60, 0),
                chance,
                "{current}"
            );
        }
        assert_eq!(weapon_skillup_chance_bp(90, 20, 0), 5000);
        assert_eq!(weapon_skillup_chance_bp(299, 60, 50), 117);
        assert_eq!(weapon_skillup_chance_bp(299, 60, 750), 1017);
        assert_eq!(weapon_skillup_chance_bp(300, 60, 750), 0);
    }

    #[test]
    fn fishing_uses_whole_percent_chances_after_apprentice() {
        for (current, chance) in [
            (74, 10_000),
            (75, 10_000),
            (76, 9600),
            (100, 5000),
            (200, 1600),
            (299, 1000),
        ] {
            assert_eq!(fishing_chance_bp(current), chance, "{current}");
        }
    }

    #[test]
    fn is_combat_skill_line_true_for_dagger_false_for_cooking() {
        assert!(
            is_combat_skill_line(skill_line::DAGGER),
            "Dagger is a combat (weapon) line"
        );
        assert!(
            !is_combat_skill_line(skill_line::COOKING),
            "Cooking is a profession line, not combat"
        );
    }

    #[test]
    fn profession_skill_lines_are_verbatim_vanilla_dbc_values() {
        assert_eq!(skill_line::COOKING, 185);
        assert_eq!(skill_line::SKINNING, 393);
        assert_eq!(skill_line::LEATHERWORKING, 165);
        assert_eq!(skill_line::HERBALISM, 182);
        assert_eq!(skill_line::MINING, 186);
        assert_eq!(skill_line::ALCHEMY, 171);
        assert_eq!(skill_line::FIRST_AID, 129);
        assert_eq!(skill_line::TAILORING, 197);
        assert_eq!(skill_line::BLACKSMITHING, 164);
        assert_eq!(skill_line::ENGINEERING, 202);
        assert_eq!(skill_line::ENCHANTING, 333);
        assert_eq!(skill_line::FISHING, 356);
    }

    #[test]
    fn profession_skill_adds_one_per_craft_capped_at_apprentice_75() {
        let cap = APPRENTICE_CAP;
        assert_eq!(cap, 75);
        assert_eq!(next_skill(1, cap), Some(2));
        assert_eq!(next_skill(74, cap), Some(75));
        assert_eq!(next_skill(75, cap), None);
        assert!(
            skill_cap_for_level(1) < u32::from(cap),
            "profession cap 75 must exceed the level-1 combat cap (5)"
        );
        assert_eq!(next_skill(5, cap), Some(6));
    }

    #[test]
    fn shipped_skinning_chances_do_not_halve_at_apprentice_cap() {
        let steps = crate::config::initial_server_config().skinning_skill_chance_steps;
        assert_eq!(skinning_chance_bp(75, 15, false, steps), 7_500);
        assert_eq!(skinning_chance_bp(150, 20, false, steps), 2_500);
    }

    #[test]
    fn skinning_scales_with_level_elite_rank_and_skill_steps() {
        assert_eq!(skinning_chance_bp(75, 15, false, 75), 3_750);
        assert_eq!(skinning_chance_bp(75, 15, true, 75), 7_500);
        assert_eq!(skinning_chance_bp(150, 20, false, 75), 620);
        assert_eq!(skinning_chance_bp(150, 20, false, 0), 2_500);
        assert_eq!(skinning_chance_bp(200, 20, true, 0), 0);
        assert_eq!(skinning_chance_bp(24, 9, false, 0), 10_000);
    }

    #[test]
    fn crafting_uses_inclusive_difficulty_bands() {
        for (skill, chance) in [(59, 10_000), (60, 7_500), (69, 7_500), (70, 2_500), (81, 0)] {
            assert_eq!(crafting_chance_bp(skill, 60, 81), chance);
        }
        assert_eq!(crafting_chance_bp(60, 60, 60), 0);
        assert_eq!(crafting_chance_bp(50, 60, 30), 0);
    }

    #[test]
    fn skillup_chance_curve_orange_full_gray_zero_and_monotone() {
        assert_eq!(skillup_chance_bp(80, 60, 80), 0);
        assert_eq!(skillup_chance_bp(90, 60, 80), 0);
        assert_eq!(skillup_chance_bp(60, 60, 120), 10_000);
        assert_eq!(skillup_chance_bp(40, 60, 120), 10_000);
        assert_eq!(skillup_chance_bp(50, 1, 0), 10_000);
        assert_eq!(skillup_chance_bp(50, 60, 60), 10_000);
        assert_eq!(skillup_chance_bp(50, 60, 30), 10_000);
        assert_eq!(skillup_chance_bp(70, 60, 80), 5_000);
        assert_eq!(skillup_chance_bp(65, 60, 80), 7_500);
        let mut prev = 10_001u32;
        for current in 0u32..=130 {
            let c = skillup_chance_bp(current, 60, 120);
            assert!(
                c <= prev,
                "chance must not rise: at {current} got {c} after {prev}"
            );
            prev = c;
        }
    }

    #[test]
    fn raised_cap_lifts_only_a_higher_tier() {
        assert_eq!(raised_cap(75, 150), 150);
        assert_eq!(raised_cap(150, 225), 225);
        assert_eq!(raised_cap(225, 300), 300);
        assert_eq!(raised_cap(75, 75), 75);
        assert_eq!(raised_cap(150, 75), 150);
    }

    #[test]
    fn class_weapon_skill_lines_are_the_vanilla_melee_proficiencies() {
        let lines = |class| {
            let mut lines = class_weapon_skill_lines(class).to_vec();
            lines.sort_unstable();
            lines
        };
        assert_eq!(lines(1), [43, 44, 54, 55, 160, 172, 173, 229, 473]);
        assert_eq!(lines(2), [43, 44, 54, 55, 160, 172, 229]);
        assert_eq!(lines(3), [43, 44, 55, 136, 172, 173, 229, 473]);
        assert_eq!(lines(4), [43, 54, 173, 473]);
        assert_eq!(lines(5), [54, 136, 173]);
        assert_eq!(lines(7), [44, 54, 136, 160, 172, 173, 473]);
        assert_eq!(lines(8), [43, 136, 173]);
        assert_eq!(lines(9), [43, 136, 173]);
        assert_eq!(lines(11), [54, 136, 160, 173, 473]);
        assert!(lines(0).is_empty());
        assert!(lines(6).is_empty());
    }
}
