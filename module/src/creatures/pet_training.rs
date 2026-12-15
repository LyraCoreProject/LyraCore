//! What a Character's pet learns and forgets: training points, the pet-learn Gates and effect,
//! untraining, family passives, owner pet Auras and the spells a Hunter learns from its pet.

use lyracore_shared::trainer::teaches_pet;
use spacetimedb::{table, ReducerContext, Table, Timestamp};

use super::catalogue::{
    game_pet_create_spell, game_pet_owner_aura, game_pet_teach_spell, pet_teach_key, PetOwnerAura,
};
use super::hunter_pet::{HunterPet, PetKind};
use super::pet::{REACT_AGGRESSIVE, REACT_DEFENSIVE};
use super::pet_spell::{self, Bar, BarOwner};
use crate::skilldata::SkillAbility;
use crate::spell::{CastGateRefusal, CastRefusalReason, SPELL_ATTR_PASSIVE};
use crate::{
    game_creature_template, game_skill_ability, game_spell, game_world_entity, Spell, SpellEffect,
    WorldEntity,
};

/// SkillLine.dbc "Pet - Talents": the spells every Hunter pet may learn.
const SKILL_PET_TALENTS: u32 = 270;
/// vmangos `ACTIVE_SPELLS_MAX`: the spell chains a pet may hold beside its passives.
const ACTIVE_SPELLS_MAX: usize = 4;
/// SkillLineAbility.dbc `ABILITY_LEARNED_ON_GET_RACE_OR_CLASS_SKILL`.
const LEARNED_WITH_THE_SKILL: i32 = 2;

const SILVER: u32 = 100;
const GOLD: u32 = 10_000;
const DAY_MICROS: i64 = 86_400_000_000;

/// What one pet keeps beside its Pet Bar; a row finds its pet as a `game_pet_bar` row does.
#[table(
    accessor = game_pet_state,
    index(accessor = by_owner, btree(columns = [owner_guid]))
)]
pub struct PetState {
    #[primary_key]
    #[auto_inc]
    id: u64,
    owner_guid: u64,
    /// Zero for a summoned pet.
    hunter_pet_id: u64,
    creature_entry: u32,
    react: u8,
    /// What the pet's last untraining cost in copper; zero before the first.
    untrain_cost: u32,
    untrained_at: Timestamp,
    /// None only for summons and rows from before the training balance was saved.
    #[default(None::<i32>)]
    training_points: Option<i32>,
    #[default(0u32)]
    training_level: u32,
    #[default(0u8)]
    training_loyalty: u8,
}

#[derive(spacetimedb::SpacetimeType)]
pub(crate) struct LegacyPetState {
    id: u64,
    owner_guid: u64,
    hunter_pet_id: u64,
    creature_entry: u32,
    react: u8,
    untrain_cost: u32,
    untrained_at: Timestamp,
}

impl From<LegacyPetState> for PetState {
    fn from(row: LegacyPetState) -> Self {
        Self {
            id: row.id,
            owner_guid: row.owner_guid,
            hunter_pet_id: row.hunter_pet_id,
            creature_entry: row.creature_entry,
            react: row.react,
            untrain_cost: row.untrain_cost,
            untrained_at: row.untrained_at,
            training_points: None,
            training_level: 0,
            training_loyalty: 0,
        }
    }
}

crate::outside_table_catalog!(game_pet_state);

crate::character_owned!(delete, fn sweep_delete_game_pet_state(ctx, character_guid) {
    let rows: Vec<u64> = ctx
        .db
        .game_pet_state()
        .by_owner()
        .filter(&character_guid)
        .map(|row| row.id)
        .collect();
    for id in rows {
        ctx.db.game_pet_state().id().delete(id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_pet_state(ctx, character_guid, io) {
    table = game_pet_state,
    by = by_owner,
    remint = id,
});

fn state_of(ctx: &ReducerContext, pet: &WorldEntity) -> Option<PetState> {
    let key = BarOwner::of(ctx, pet);
    ctx.db
        .game_pet_state()
        .by_owner()
        .filter(&pet.owner_guid)
        .find(|row| key.is(row.hunter_pet_id, row.creature_entry))
}

fn edit_state(ctx: &ReducerContext, pet: &WorldEntity, change: impl FnOnce(&mut PetState)) {
    match state_of(ctx, pet) {
        Some(mut row) => {
            change(&mut row);
            ctx.db.game_pet_state().id().update(row);
        }
        None => {
            let key = BarOwner::of(ctx, pet);
            let mut row = PetState {
                id: 0,
                owner_guid: pet.owner_guid,
                hunter_pet_id: key.hunter_pet_id,
                creature_entry: key.creature_entry,
                react: REACT_DEFENSIVE,
                untrain_cost: 0,
                untrained_at: Timestamp::UNIX_EPOCH,
                training_points: None,
                training_level: 0,
                training_loyalty: 0,
            };
            change(&mut row);
            ctx.db.game_pet_state().insert(row);
        }
    }
}

/// The react state the pet had when it last left the world; `None` for a pet never given one.
pub(super) fn stored_react(ctx: &ReducerContext, pet: &WorldEntity) -> Option<u8> {
    state_of(ctx, pet).map(|row| row.react)
}

/// vmangos saves `character_pet.reactstate` for each pet.
pub(super) fn remember_react(ctx: &ReducerContext, pet: &WorldEntity, react: u8) {
    if stored_react(ctx, pet) != Some(react) {
        edit_state(ctx, pet, |row| row.react = react);
    }
}

/// Whether the pet has been untrained: its empty bar is then meant, not a bar yet to be filled.
pub(super) fn was_untrained(ctx: &ReducerContext, pet: &WorldEntity) -> bool {
    state_of(ctx, pet).is_some_and(|row| row.untrain_cost != 0)
}

/// Stores the react state and last untraining a Character Migration brings with a Hunter pet: an
/// unknown react state is Defensive and a cost past the 10 gold ceiling is 10 gold.
pub(crate) fn store_migrated_state(
    ctx: &ReducerContext,
    owner_guid: u64,
    hunter_pet_id: u64,
    creature_entry: u32,
    react: u8,
    training_points: i32,
    (untrain_cost, untrained_at_secs): (u32, u64),
) {
    let micros = i64::try_from(untrained_at_secs.saturating_mul(1_000_000)).unwrap_or(i64::MAX);
    ctx.db.game_pet_state().insert(PetState {
        id: 0,
        owner_guid,
        hunter_pet_id,
        creature_entry,
        react: if react <= REACT_AGGRESSIVE {
            react
        } else {
            REACT_DEFENSIVE
        },
        training_points: Some(training_points),
        training_level: 0,
        training_loyalty: 0,
        untrain_cost: untrain_cost.min(10 * GOLD),
        untrained_at: Timestamp::from_micros_since_unix_epoch(micros),
    });
}

/// Deletes the state of a Hunter pet that is gone for good.
pub(super) fn forget_hunter_pet(ctx: &ReducerContext, owner_guid: u64, pet_id: u64) {
    let rows: Vec<u64> = ctx
        .db
        .game_pet_state()
        .by_owner()
        .filter(&owner_guid)
        .filter(|row| row.hunter_pet_id == pet_id)
        .map(|row| row.id)
        .collect();
    for id in rows {
        ctx.db.game_pet_state().id().delete(id);
    }
}

/// The skill lines a pet learns from: its family's, and the Hunter pet talents for a Hunter pet.
fn skill_lines(ctx: &ReducerContext, pet: &WorldEntity, hunter: bool) -> [u32; 2] {
    let family = ctx
        .db
        .game_creature_template()
        .entry()
        .find(pet.entry)
        .and_then(|template| {
            super::hunter_pet::creature_family(ctx, template.creature_family.into())
        })
        .map_or(0, |family| family.skill_line);
    [family, if hunter { SKILL_PET_TALENTS } else { 0 }]
}

fn abilities(ctx: &ReducerContext, lines: [u32; 2]) -> Vec<SkillAbility> {
    lines
        .into_iter()
        .filter(|&line| line != 0)
        .flat_map(|line| ctx.db.game_skill_ability().by_skill_line().filter(line))
        .collect()
}

/// What a pet may be taught and what it costs: the abilities of its skill lines.
struct Training {
    hunter: bool,
    abilities: Vec<SkillAbility>,
}

impl Training {
    fn of(ctx: &ReducerContext, pet: &WorldEntity) -> Self {
        let hunter = matches!(super::live_pet_kind(ctx, pet.guid), PetKind::Hunter { .. });
        Self {
            hunter,
            abilities: abilities(ctx, skill_lines(ctx, pet, hunter)),
        }
    }

    /// vmangos `Pet::CanLearnPetSpell`.
    fn teaches(&self, spell_id: u32) -> bool {
        self.abilities.iter().any(|row| row.spell_id == spell_id)
    }

    /// SkillLineAbility.dbc reqtrainpoints of a spell; a spell outside the pet's lines is free.
    fn cost(&self, spell_id: u32) -> u32 {
        self.abilities
            .iter()
            .find(|row| row.spell_id == spell_id)
            .map_or(0, |row| row.training_points)
    }

    fn spent(&self, ctx: &ReducerContext, pet: &WorldEntity, bar: &Bar) -> u32 {
        // InitPetCreateSpells charges the triggered spell of a learn spell. A direct
        // create spell is free, but GetTPForSpell still discounts it on a rank upgrade.
        let mut free = Vec::new();
        if let Some(create) = ctx
            .db
            .game_pet_create_spell()
            .creature_entry()
            .find(pet.entry)
            .filter(|_| !was_untrained(ctx, pet))
        {
            for spell in create.spells() {
                let cost = self.cost(spell);
                if cost != 0
                    && ctx
                        .db
                        .game_pet_teach_spell()
                        .id()
                        .find(pet_teach_key(pet.entry, spell))
                        .is_none()
                {
                    free.push((pet_spell::spell_chain(ctx, spell), cost));
                }
            }
        }
        bar.known_spells()
            .map(|spell| {
                let cost = self.cost(spell);
                if cost == 0 || free.is_empty() {
                    return cost;
                }
                let (chain, rank) = pet_spell::spell_chain(ctx, spell);
                let credit = free
                    .iter()
                    .filter(|((first, base), _)| *first == chain && *base <= rank)
                    .map(|(_, cost)| *cost)
                    .max()
                    .unwrap_or(0);
                cost.saturating_sub(credit)
            })
            .fold(0, u32::saturating_add)
    }

    /// vmangos `Pet::LearnPetPassives`: the passive spells a pet's skill lines grant with the
    /// skill. They are applied at each build and never stored.
    fn family_passives(&self, ctx: &ReducerContext) -> Vec<u32> {
        let mut learned: Vec<_> = self
            .abilities
            .iter()
            .filter(|row| row.acquire_method == LEARNED_WITH_THE_SKILL)
            .collect();
        learned.sort_unstable_by_key(|row| row.id);
        learned
            .into_iter()
            .map(|row| row.spell_id)
            .filter(|&spell_id| {
                ctx.db
                    .game_spell()
                    .spell_id()
                    .find(spell_id)
                    .is_some_and(|spell| spell.attributes & SPELL_ATTR_PASSIVE != 0)
            })
            .collect()
    }
}

/// vmangos `Pet::GivePetLevel` and `Pet::ModifyLoyalty` in closed form: a Hunter pet has earned
/// its level in training points for each loyalty level above the first.
fn earned_points(level: u32, loyalty_level: u8) -> i32 {
    let level = i32::try_from(level).unwrap_or(i32::MAX);
    level.saturating_mul(i32::from(loyalty_level.max(1)) - 1)
}

/// vmangos `Pet::GetDispTP`: what UNIT_TRAINING_POINTS holds for `available` points.
fn shown_points(available: i32) -> u32 {
    if available < 0 {
        available.unsigned_abs()
    } else {
        !(available as u32)
    }
}

/// GivePetLevel awards loyalty minus one for each level, then ModifyLoyalty
/// adds or subtracts the new level. Never recompute a saved debt from the bar.
fn progress_points(balance: i32, old: (u32, u8), new: (u32, u8)) -> i32 {
    if old.0 == 0 {
        return balance;
    }
    let levels = i64::from(new.0) - i64::from(old.0);
    let loyalty = i64::from(new.1) - i64::from(old.1);
    (i64::from(balance) + levels * i64::from(old.1.saturating_sub(1)) + loyalty * i64::from(new.0))
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn save_points(row: &mut PetState, pet: &HunterPet, balance: i32) {
    row.training_points = Some(balance);
    row.training_level = pet.level;
    row.training_loyalty = pet.loyalty_level;
}

fn available_points(ctx: &ReducerContext, live: &WorldEntity, pet: &HunterPet) -> i32 {
    if let Some(row) = state_of(ctx, live) {
        if let Some(balance) = row.training_points {
            return progress_points(
                balance,
                (row.training_level, row.training_loyalty),
                (pet.level, pet.loyalty_level),
            );
        }
    }
    // A pre-counter pet has only its bar until its first change.
    let bar = pet_spell::bar_of(ctx, live).unwrap_or_default();
    let spent = Training::of(ctx, live).spent(ctx, live, &bar);
    earned_points(pet.level, pet.loyalty_level)
        .saturating_sub(i32::try_from(spent).unwrap_or(i32::MAX))
}

pub(super) fn progress(ctx: &ReducerContext, live: &WorldEntity, pet: &HunterPet, next: (u32, u8)) {
    let old = (pet.level, pet.loyalty_level);
    if old != next {
        let balance = progress_points(available_points(ctx, live, pet), old, next);
        edit_state(ctx, live, |row| {
            row.training_points = Some(balance);
            (row.training_level, row.training_loyalty) = next;
        });
    }
}

fn hunter_pet_of(ctx: &ReducerContext, pet: &WorldEntity) -> Option<HunterPet> {
    match super::live_pet_kind(ctx, pet.guid) {
        PetKind::Hunter { pet_id } => {
            use crate::game_hunter_pet;
            ctx.db.game_hunter_pet().pet_id().find(pet_id)
        }
        PetKind::Summoned => None,
    }
}

/// The UNIT_TRAINING_POINTS value of a Character's live pet; zero for a summoned pet.
pub(crate) fn training_points_field(ctx: &ReducerContext, pet: &WorldEntity) -> u32 {
    let Some(hunter_pet) = hunter_pet_of(ctx, pet) else {
        return 0;
    };
    shown_points(available_points(ctx, pet, &hunter_pet))
}

/// vmangos `Pet::CanTakeMoreActiveSpells`: a passive always fits; another spell needs its chain
/// among the pet's four or a chain to spare.
fn takes_another(known_chains: &[u32], chain: u32, passive: bool) -> bool {
    passive || known_chains.contains(&chain) || known_chains.len() < ACTIVE_SPELLS_MAX
}

fn active_chains(ctx: &ReducerContext, bar: &Bar) -> Vec<u32> {
    let mut chains: Vec<u32> = bar
        .active_spells()
        .map(|spell_id| pet_spell::spell_chain(ctx, spell_id).0)
        .collect();
    chains.sort_unstable();
    chains.dedup();
    chains
}

/// vmangos `Pet::GetTPForSpell`: the spell's cost less the dearest rank of its chain the pet knows.
fn points_needed(ctx: &ReducerContext, training: &Training, bar: &Bar, spell_id: u32) -> i32 {
    let cost = training.cost(spell_id);
    if cost == 0 {
        return 0;
    }
    let chain = pet_spell::spell_chain(ctx, spell_id).0;
    let paid = bar
        .known_spells()
        .filter(|&known| pet_spell::spell_chain(ctx, known).0 == chain)
        .map(|known| training.cost(known))
        .max()
        .unwrap_or(0);
    cost as i32 - paid as i32
}

/// vmangos `Pet::HasTPForSpell`.
fn affords(available: i32, needed: i32) -> bool {
    needed == 0 || (needed > 0 && available >= needed)
}

/// The spell a pet-learn effect of `effects` teaches the caster's pet.
pub(super) fn taught_spell(effects: &[SpellEffect]) -> Option<u32> {
    effects
        .iter()
        .find(|effect| teaches_pet(effect.kind, effect.target) && effect.trigger_spell != 0)
        .map(|effect| effect.trigger_spell)
}

/// The Gates of a spell that teaches the caster's pet, in vmangos `Spell::CheckCast` order: a pet,
/// the taught spell, room among its active spells, the pet's level and its training points.
pub(super) fn check_learn(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    learn_spell: &Spell,
    taught: u32,
) -> Result<(), CastGateRefusal> {
    let refuse = |reason, cause: &str| Err(CastGateRefusal::other(reason, cause.to_string()));
    let Some(pet) = super::caster_pet(ctx, caster) else {
        return refuse(CastRefusalReason::NoPet, "the caster has no pet to teach");
    };
    let Some(spell) = ctx.db.game_spell().spell_id().find(taught) else {
        return refuse(
            CastRefusalReason::NotKnown,
            "the taught spell does not exist",
        );
    };
    let bar = pet_spell::bar_of(ctx, &pet).unwrap_or_default();
    let passive = spell.attributes & SPELL_ATTR_PASSIVE != 0;
    let chain = pet_spell::spell_chain(ctx, taught).0;
    if !takes_another(&active_chains(ctx, &bar), chain, passive) {
        return refuse(
            CastRefusalReason::TooManySkills,
            "the pet has no room for another active spell",
        );
    }
    if u32::from(learn_spell.spell_level) > pet.level {
        return refuse(
            CastRefusalReason::TargetLevelTooLow,
            "the pet's level is too low for the spell",
        );
    }
    let training = Training::of(ctx, &pet);
    let available =
        hunter_pet_of(ctx, &pet).map_or(0, |hunter_pet| available_points(ctx, &pet, &hunter_pet));
    if !affords(available, points_needed(ctx, &training, &bar, taught)) {
        return refuse(
            CastRefusalReason::TrainingPoints,
            "the pet has too few training points",
        );
    }
    Ok(())
}

/// vmangos `Spell::EffectLearnPetSpell`: a living pet learns a spell of its skill lines.
pub(crate) fn teach(ctx: &ReducerContext, pet_guid: u64, spell_id: u32) {
    let Some(pet) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(pet_guid)
        .filter(|pet| !pet.dead && super::pet_power::is_character_pet(pet))
    else {
        return;
    };
    let Some(spell) = ctx.db.game_spell().spell_id().find(spell_id) else {
        return;
    };
    let training = Training::of(ctx, &pet);
    if !training.teaches(spell_id) {
        spacetimedb::log::info!("pet {pet_guid} cannot learn spell {spell_id}: not its skill");
        return;
    }
    if let Some(hunter) = hunter_pet_of(ctx, &pet) {
        let bar = pet_spell::bar_of(ctx, &pet).unwrap_or_default();
        let balance = available_points(ctx, &pet, &hunter)
            .saturating_sub(points_needed(ctx, &training, &bar, spell_id));
        edit_state(ctx, &pet, |row| save_points(row, &hunter, balance));
    }
    let learned = pet_spell::learn_spell(ctx, &pet, &spell);
    // EffectLearnPetSpell sends the saved bar even when Pet::LearnSpell already sent it.
    crate::native::pet::bar_changed(ctx, &pet);
    if learned {
        crate::native::pet::sheet_changed(ctx, &pet);
    }
}

/// vmangos `Pet::GetResetTalentsCost`: 10 silver the first time or a day after the last, then
/// 50 silver, 1 gold, and 1 gold more each time up to 10 gold.
fn next_untrain_cost(last_cost: u32, days_since: i64) -> u32 {
    if last_cost < 10 * SILVER || days_since > 0 {
        10 * SILVER
    } else if last_cost < 50 * SILVER {
        50 * SILVER
    } else if last_cost < GOLD {
        GOLD
    } else {
        (last_cost + GOLD).min(10 * GOLD)
    }
}

fn untrain_cost(ctx: &ReducerContext, pet: &WorldEntity) -> u32 {
    let (last_cost, untrained_at) = state_of(ctx, pet).map_or((0, Timestamp::UNIX_EPOCH), |row| {
        (row.untrain_cost, row.untrained_at)
    });
    let since = crate::time::now(ctx)
        .to_micros_since_unix_epoch()
        .saturating_sub(untrained_at.to_micros_since_unix_epoch());
    next_untrain_cost(last_cost, since / DAY_MICROS)
}

/// The Hunter pet that is out and knows more than one spell, counting its family passives:
/// the pet vmangos offers to untrain.
fn untrainable(ctx: &ReducerContext, owner_guid: u64) -> Option<WorldEntity> {
    let pet = super::pet_of(ctx, owner_guid)?;
    let training = Training::of(ctx, &pet);
    let known = pet_spell::bar_of(ctx, &pet).map_or(0, |bar| bar.known_spells().count());
    (training.hunter && known + training.family_passives(ctx).len() > 1).then_some(pet)
}

/// The pet a pet trainer offers to untrain and the cost SMSG_PET_UNLEARN_CONFIRM names.
pub(crate) fn untrain_offer(ctx: &ReducerContext, owner_guid: u64) -> Option<(u64, u32)> {
    untrainable(ctx, owner_guid).map(|pet| (pet.guid, untrain_cost(ctx, &pet)))
}

/// Why CMSG_PET_UNLEARN changed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UntrainRefusal {
    /// vmangos drops the request unanswered.
    NotOffered,
    NotEnoughMoney,
}

/// vmangos `WorldSession::HandlePetUnlearnOpcode`: the Hunter pet forgets every spell, its spell
/// buttons empty, its training points return and its owner pays the cost.
pub(crate) fn untrain(
    ctx: &ReducerContext,
    owner_guid: u64,
    pet_guid: u64,
) -> Result<(), UntrainRefusal> {
    let pet = untrainable(ctx, owner_guid)
        .filter(|pet| pet.guid == pet_guid)
        .ok_or(UntrainRefusal::NotOffered)?;
    let entities = ctx.db.game_world_entity();
    let mut owner = entities
        .guid()
        .find(owner_guid)
        .ok_or(UntrainRefusal::NotOffered)?;
    let cost = untrain_cost(ctx, &pet);
    if owner.money < cost {
        return Err(UntrainRefusal::NotEnoughMoney);
    }
    let hunter = hunter_pet_of(ctx, &pet).ok_or(UntrainRefusal::NotOffered)?;
    pet_spell::unlearn_all(ctx, &pet);
    let now = crate::time::now(ctx);
    edit_state(ctx, &pet, |row| {
        save_points(
            row,
            &hunter,
            earned_points(hunter.level, hunter.loyalty_level),
        );
        row.untrain_cost = cost;
        row.untrained_at = now;
    });
    owner.money -= cost;
    owner.update(ctx);
    crate::native::pet::sheet_changed(ctx, &pet);
    Ok(())
}

/// vmangos `Pet::LearnPetPassives`: the passives a pet knows from its skill lines, in spell
/// book order. vmangos never saves them, so they stay off the stored bar.
pub(crate) fn family_passives(ctx: &ReducerContext, pet: &WorldEntity) -> Vec<u32> {
    passive_book_order(Training::of(ctx, pet).family_passives(ctx))
}

// DBCStores builds an unordered set in SkillLineAbility order. LearnPetPassives
// inserts its iteration into PetSpellMap, another unordered container. For the
// small family books the reference libstdc++ starts with 13 buckets. A new key
// precedes its bucket, or the whole list for a previously unused bucket.
fn book_order(spells: impl IntoIterator<Item = u32>) -> Vec<u32> {
    let mut ordered = Vec::new();
    for spell in spells {
        if !ordered.contains(&spell) {
            let index = ordered
                .iter()
                .position(|id| id % 13 == spell % 13)
                .unwrap_or(0);
            ordered.insert(index, spell);
        }
    }
    ordered
}

fn passive_book_order(spells: Vec<u32>) -> Vec<u32> {
    book_order(book_order(spells))
}

// InitPetCreateSpells adds active spells first. Family spells enter the
// same PetSpellMap, so an existing bucket can change the order of both.
pub(crate) fn visible_bar(ctx: &ReducerContext, pet: &WorldEntity, bar: Bar) -> Bar {
    let family = Training::of(ctx, pet).family_passives(ctx);
    if super::live_pet_kind(ctx, pet.guid) != PetKind::Summoned {
        return bar.with_passives(passive_book_order(family));
    }
    summoned_book(bar, family)
}

fn summoned_book(bar: Bar, family: Vec<u32>) -> Bar {
    let mut bar = bar.with_passives(book_order(family));
    let order = book_order(bar.known_spells());
    bar.spells.sort_by_key(|button| {
        order
            .iter()
            .position(|id| *id == pet_spell::action_of(*button))
    });
    bar
}

/// The first owner CREATE already includes the Hunter pet's passive stat bonuses.
pub(crate) fn prepare_hunter_passives(ctx: &ReducerContext, pet: WorldEntity) -> WorldEntity {
    if !super::pet_power::is_character_pet(&pet)
        || !matches!(
            super::live_pet_kind(ctx, pet.guid),
            super::PetKind::Hunter { .. }
        )
    {
        return pet;
    }
    apply_family_passives(ctx, &pet);
    ctx.db
        .game_world_entity()
        .guid()
        .find(pet.guid)
        .unwrap_or(pet)
}

fn apply_family_passives(ctx: &ReducerContext, pet: &WorldEntity) {
    let level = pet.level as u8;
    for spell_id in family_passives(ctx, pet) {
        crate::spell::apply_spell_auras(ctx, spell_id, pet.guid, level, 1);
    }
}

/// vmangos Pet::CastPetAuras also applies the owner's pet Auras after the build.
pub(super) fn apply_passives(ctx: &ReducerContext, pet: &WorldEntity) {
    if !matches!(
        super::live_pet_kind(ctx, pet.guid),
        super::PetKind::Hunter { .. }
    ) {
        apply_family_passives(ctx, pet);
    }
    let level = pet.level as u8;
    let mut held: Vec<u32> = crate::spell::auras_on(ctx, pet.owner_guid)
        .map(|aura| aura.spell_id)
        .collect();
    if held.is_empty() {
        return;
    }
    held.sort_unstable();
    held.dedup();
    let owed: Vec<u32> = ctx
        .db
        .game_pet_owner_aura()
        .iter()
        .filter(|row| reaches(row, pet))
        .filter(|row| held.binary_search(&row.spell_id).is_ok())
        .map(|row| row.aura_spell)
        .collect();
    for spell_id in owed {
        crate::spell::apply_spell_auras(ctx, spell_id, pet.guid, level, 1);
    }
}

fn reaches(row: &PetOwnerAura, pet: &WorldEntity) -> bool {
    row.pet_entry == 0 || row.pet_entry == pet.entry
}

/// vmangos `Unit::AddPetAura` and `Unit::RemovePetAura` for the pet that is out.
pub(crate) fn owner_aura_changed(ctx: &ReducerContext, aura: &crate::Aura, gained: bool) {
    change_pet_aura(ctx, aura.target_guid, aura.spell_id, gained);
}

/// EffectDummy also grants a pet Aura without leaving an Aura on the owner (Soul Link).
pub(crate) fn change_pet_aura(ctx: &ReducerContext, owner: u64, spell_id: u32, gained: bool) {
    // A Character's GUID has no high part.
    if lyracore_shared::guid::high(owner) != 0 {
        return;
    }
    let rows: Vec<PetOwnerAura> = ctx
        .db
        .game_pet_owner_aura()
        .by_spell()
        .filter(&spell_id)
        .collect();
    if rows.is_empty() {
        return;
    }
    // vmangos `Unit::RemovePetAura` reaches a dead pet too.
    let Some(pet) = super::pet_of(ctx, owner).filter(|pet| !gained || !pet.dead) else {
        return;
    };
    // A spell with several Aura effects stays held until its last one goes.
    if !gained && crate::spell::has_aura(ctx, owner, spell_id) {
        return;
    }
    let owed: Vec<u32> = rows
        .iter()
        .filter(|row| reaches(row, &pet))
        .map(|row| row.aura_spell)
        .collect();
    if gained {
        let level = pet.level as u8;
        for spell_id in owed {
            if !crate::spell::has_aura(ctx, pet.guid, spell_id) {
                crate::spell::apply_spell_auras(ctx, spell_id, pet.guid, level, 1);
            }
        }
        return;
    }
    let shed: Vec<crate::Aura> = crate::spell::auras_on(ctx, pet.guid)
        .filter(|held| owed.contains(&held.spell_id))
        .collect();
    if !shed.is_empty() {
        crate::spell::shed_auras(ctx, shed);
    }
}

/// A tamed pet's passive create spells teach their learn spell at once, as vmangos
/// `Pet::InitPetCreateSpells` has it.
pub(super) fn tamed(ctx: &ReducerContext, pet: &WorldEntity) {
    let Some(bar) = pet_spell::bar_of(ctx, pet) else {
        return;
    };
    if let Some(hunter) = hunter_pet_of(ctx, pet) {
        let training = Training::of(ctx, pet);
        let mut balance = 0i32;
        if let Some(create) = ctx
            .db
            .game_pet_create_spell()
            .creature_entry()
            .find(pet.entry)
        {
            for spell in create.spells() {
                if ctx
                    .db
                    .game_pet_teach_spell()
                    .id()
                    .find(pet_teach_key(pet.entry, spell))
                    .is_some()
                {
                    balance = balance
                        .saturating_sub(i32::try_from(training.cost(spell)).unwrap_or(i32::MAX));
                }
            }
        }
        edit_state(ctx, pet, |row| save_points(row, &hunter, balance));
    }
    for spell_id in bar.passives() {
        if let Some(row) = ctx
            .db
            .game_pet_teach_spell()
            .id()
            .find(pet_teach_key(pet.entry, spell_id))
        {
            crate::spell::learn_spell(ctx, pet.owner_guid, row.learn_spell);
        }
    }
}

/// vmangos `Pet::CheckLearning`: when a Hunter pet casts a spell it came with, its owner learns
/// the spell that teaches it in 10 rolls of 101.
pub(super) fn pet_cast(ctx: &ReducerContext, pet: &WorldEntity, spell_id: u32) {
    let Some(row) = ctx
        .db
        .game_pet_teach_spell()
        .id()
        .find(pet_teach_key(pet.entry, spell_id))
    else {
        return;
    };
    if !matches!(super::live_pet_kind(ctx, pet.guid), PetKind::Hunter { .. })
        || crate::spell::knows_spell(ctx, pet.owner_guid, row.learn_spell)
    {
        return;
    }
    let stream = crate::conformance_rolls::RollStream::Caster(pet.guid);
    if learns_from_cast(crate::conformance_rolls::draw(ctx, stream)) {
        crate::spell::learn_spell(ctx, pet.owner_guid, row.learn_spell);
    }
}

/// vmangos `Pet::CheckLearning`: `urand(0, 100) < 10`.
fn learns_from_cast(draw: u32) -> bool {
    draw % 101 < 10
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hunter_learns_from_a_cast_on_10_draws_of_101() {
        assert!((0..101).filter(|&draw| learns_from_cast(draw)).count() == 10);
        assert!(learns_from_cast(9) && !learns_from_cast(10) && learns_from_cast(101));
    }

    #[test]
    fn migrated_training_debt_survives_level_gains_and_loyalty_loss() {
        let balance = progress_points(-7, (20, 3), (22, 4));
        assert_eq!(balance, 19);
        assert_eq!(progress_points(balance, (22, 4), (22, 3)), -3);
        assert_eq!(progress_points(-7, (0, 0), (20, 3)), -7);
    }

    #[test]
    fn felhunter_family_spells_share_the_bucket_of_devour_magic() {
        let mut bar = super::Bar::default();
        bar.spells.push(2164280369);
        let buttons = bar.buttons;
        let bar = super::summoned_book(bar, vec![18730, 18738, 18739, 19007]);
        assert_eq!(
            bar.spells,
            [16795946, 16795955, 16796223, 16795954, 2164280369]
        );
        assert_eq!(bar.buttons, buttons);
    }

    #[test]
    fn wolf_family_passives_match_the_recorded_stable_and_action_bar_order() {
        let spells = vec![8875, 17223, 19580, 19581, 19582, 19589, 19591, 20782, 20784];
        assert_eq!(
            super::passive_book_order(spells),
            [8875, 17223, 19589, 19580, 19581, 19582, 19591, 20782, 20784]
        );
    }

    #[test]
    fn a_pet_earns_its_level_for_each_loyalty_level_above_the_first() {
        assert_eq!(earned_points(10, 1), 0);
        assert_eq!(earned_points(10, 2), 10);
        assert_eq!(earned_points(60, 6), 300);
        assert_eq!(earned_points(60, 0), 0);
    }

    #[test]
    fn the_training_points_field_holds_the_complement_or_the_debt() {
        // vmangos `Pet::GetDispTP`: -(points + 1), or the debt of a pet below zero.
        assert_eq!(shown_points(0), 0xFFFF_FFFF);
        assert_eq!(shown_points(10), 0xFFFF_FFF5);
        assert_eq!(shown_points(300), !300u32);
        assert_eq!(shown_points(-5), 5);
    }

    #[test]
    fn a_fifth_chain_is_refused_and_a_known_chain_or_a_passive_always_fits() {
        let four = [1, 2, 3, 4];
        assert!(takes_another(&[1, 2, 3], 9, false));
        assert!(!takes_another(&four, 9, false));
        assert!(takes_another(&four, 3, false));
        assert!(takes_another(&four, 9, true));
    }

    #[test]
    fn a_spell_is_afforded_when_it_is_free_or_the_points_cover_it() {
        assert!(affords(0, 0));
        assert!(affords(-3, 0));
        assert!(affords(10, 10));
        assert!(!affords(9, 10));
        // A lower rank than the known one would refund points; vmangos refuses it.
        assert!(!affords(50, -5));
    }

    #[test]
    fn untraining_costs_10_silver_then_50_then_a_gold_more_each_time_up_to_10_gold() {
        assert_eq!(next_untrain_cost(0, 0), 1_000);
        assert_eq!(next_untrain_cost(1_000, 0), 5_000);
        assert_eq!(next_untrain_cost(5_000, 0), 10_000);
        assert_eq!(next_untrain_cost(10_000, 0), 20_000);
        assert_eq!(next_untrain_cost(90_000, 0), 100_000);
        assert_eq!(next_untrain_cost(100_000, 0), 100_000);
        // A day after the last untraining the cost starts over.
        assert_eq!(next_untrain_cost(100_000, 1), 1_000);
    }
}
