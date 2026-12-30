use std::collections::{HashMap, HashSet};

use lyracore_shared::race_class::{mask_admits, ZeroMask};
use lyracore_shared::trainer::{
    is_primary_first_rank, is_primary_profession_line, offering_state, OfferingGates,
    OfferingState, TrainerRefusal,
};
use spacetimedb::{table, ReducerContext, Table};

use crate::{
    game_character, game_creature_template, game_faction_template, game_player_skill, game_spell,
    game_spell_chain, game_spell_effect, game_world_entity,
    skilldata::{game_skill_ability, game_skill_availability, SkillAbility},
    spell::spellbook::game_player_spell,
    WorldEntity,
};

pub(crate) fn refused(refusal: TrainerRefusal, detail: &str) -> TrainerRefusal {
    spacetimedb::log::info!("trainer refused {}: {detail}", refusal.as_tag());
    refusal
}

#[table(
    accessor = game_trainer_spell,
    public,
    index(accessor = by_trainer, btree(columns = [trainer_entry])),
    index(accessor = by_spell, btree(columns = [spell_id]))
)]
pub struct TrainerSpell {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub trainer_entry: u32,
    pub spell_id: u32,
    pub cost: u32,
    pub required_level: u8,
    #[default(0u32)]
    pub learn_skill_line: u32,
    #[default(75u32)]
    pub learn_skill_cap: u32,
    #[default(0u32)]
    pub required_skill: u32,
    #[default(0u32)]
    pub required_skill_value: u32,
}

/// Entry zero holds the server greeting from mangos_string 51.
#[table(accessor = game_trainer_greeting)]
pub struct TrainerGreeting {
    #[primary_key]
    pub trainer_entry: u32,
    pub greeting: String,
}

crate::outside_table_catalog!(game_trainer_greeting);

/// The race a mount trainer names, 0 for any; read docs/schema.md#race-named-mount-trainers.
#[table(accessor = game_trainer_race)]
pub struct TrainerRace {
    #[primary_key]
    pub trainer_entry: u32,
    pub race: u8,
}

crate::outside_table_catalog!(game_trainer_race);

/// A profession trainer can require a specialization before showing any offers.
#[table(accessor = game_trainer_prerequisite)]
pub struct TrainerPrerequisite {
    #[primary_key]
    pub trainer_entry: u32,
    pub spell_id: u32,
}

crate::outside_table_catalog!(game_trainer_prerequisite);

const EXALTED_RANK: u8 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuyGrant {
    Profession(u32, u32),
    Riding(u32),
    Spell,
}

pub(crate) fn prerequisite_met(required_spell: u32, knows_required: bool) -> bool {
    required_spell == 0 || knows_required
}

pub(crate) struct Offer {
    pub row: TrainerSpell,
    learn_targets: Vec<u32>,
    effects: Vec<crate::SpellEffect>,
}

impl Offer {
    pub(crate) fn teaches_pet(&self) -> bool {
        self.effects.iter().any(teaches_the_pet)
    }

    fn direct(&self) -> bool {
        self.learn_targets.contains(&self.row.spell_id) && !self.teaches_pet()
    }
}

// The class supplement can sell an ability that a World Source lesson already
// teaches. Use the same price and requirements for the list and the purchase.
pub(crate) fn offers(ctx: &ReducerContext, entry: u32) -> Vec<Offer> {
    let by_spell = ctx.db.game_spell_effect().by_spell();
    let mut offers: Vec<_> = ctx
        .db
        .game_trainer_spell()
        .by_trainer()
        .filter(entry)
        .map(|row| {
            let effects: Vec<_> = by_spell.filter(row.spell_id).collect();
            let learn_targets = lyracore_shared::trainer::learn_targets(
                row.spell_id,
                effects.iter().map(shared_learn_effect),
            );
            Offer {
                row,
                effects,
                learn_targets,
            }
        })
        .collect();
    select_offers(&mut offers);
    offers
}

fn select_offers(offers: &mut Vec<Offer>) {
    // Prefer a teaching spell to a direct grant, including for its second effect.
    offers.sort_unstable_by_key(|offer| (offer.direct(), offer.row.id));
    let mut taught = HashSet::new();
    offers.retain(|offer| {
        if offer.teaches_pet() {
            return true;
        }
        if offer.learn_targets.iter().any(|id| taught.contains(id)) {
            return false;
        }
        taught.extend(offer.learn_targets.iter().copied());
        true
    });
    // Preserve the importer's direct NPC then template order.
    offers.sort_unstable_by_key(|offer| offer.row.id);
}

pub(crate) struct Assessment {
    pub required_level: u8,
    pub known: bool,
    pub skill_line: u32,
    pub skill_cap: u32,
    pub previous_spell: u32,
    pub required_spell: u32,
    pub gates: OfferingGates,
}

pub(crate) struct Trainee<'a> {
    learner: &'a WorldEntity,
    learned: HashSet<u32>,
    trainable: HashMap<u32, bool>,
    skills: HashMap<u32, u32>,
}

/// SpellMgr::IsPrimaryProfessionSpell reads the taught spell's second effect.
fn taught_profession(ctx: &ReducerContext, spell: u32) -> Option<(u32, i32)> {
    let id = lyracore_package_delta::packed_spell_effect_id(spell, 1);
    let effect = ctx.db.game_spell_effect().id().find(id)?;
    let line = profession_line(effect.kind, effect.p0, effect.p1)?;
    Some((line, effect.base_points))
}

fn profession_line(kind: u8, p0: i32, p1: i32) -> Option<u32> {
    use lyracore_shared::spell::taxonomy::{E_SCRIPTED, E_SKILL};
    use lyracore_shared::trainer::SPELL_EFFECT_SKILL;

    if !matches!((kind, p1), (E_SKILL, _) | (E_SCRIPTED, SPELL_EFFECT_SKILL)) {
        return None;
    }
    let line = u32::try_from(p0).ok()?;
    crate::skill::is_profession_line(line).then_some(line)
}

impl<'a> Trainee<'a> {
    pub(crate) fn load(ctx: &ReducerContext, learner: &'a WorldEntity) -> Self {
        let guid = learner.guid;
        Self {
            learner,
            trainable: HashMap::new(),
            learned: ctx
                .db
                .game_player_spell()
                .by_character()
                .filter(guid)
                .map(|row| row.spell_id)
                .collect(),
            skills: ctx
                .db
                .game_player_skill()
                .by_character()
                .filter(guid)
                .map(|row| (row.skill_line, u32::from(row.current)))
                .collect(),
        }
    }

    pub(crate) fn assess(
        &mut self,
        ctx: &ReducerContext,
        offer: &Offer,
    ) -> Result<Assessment, TrainerRefusal> {
        let offered = &offer.row;
        let learn_target = offer.learn_targets[0];
        if !open_to_learner(ctx, self.learner, learn_target, &mut self.trainable) {
            return Err(TrainerRefusal::ClosedToCharacter);
        }
        let chain = ctx.db.game_spell_chain().spell_id().find(learn_target);
        // Synthetic grants and older imports can carry only the offer's skill step.
        let (skill_line, skill_cap, primary_first_rank) = match taught_profession(ctx, learn_target)
        {
            Some((line, step)) => {
                let cap = match step {
                    1..=4 => step as u32 * lyracore_shared::trainer::APPRENTICE_SKILL_CAP,
                    _ => offered.learn_skill_cap,
                };
                (
                    line,
                    cap,
                    is_primary_profession_line(line)
                        && chain.as_ref().is_some_and(|row| row.rank == 1),
                )
            }
            None => (
                offered.learn_skill_line,
                offered.learn_skill_cap,
                is_primary_first_rank(offered.learn_skill_line, offered.learn_skill_cap),
            ),
        };
        if crate::skill::is_riding_skill_line(skill_line)
            && ctx
                .db
                .game_creature_template()
                .entry()
                .find(offered.trainer_entry)
                .is_some_and(|t| t.trainer_type != lyracore_shared::trainer::trainer_type::MOUNTS)
        {
            return Err(TrainerRefusal::Unavailable);
        }
        let lacks = |spell: u32| !prerequisite_met(spell, self.learned.contains(&spell));
        let previous_rank_missing = chain.as_ref().is_some_and(|chain| lacks(chain.prev_spell));
        let required_spell_missing = chain.as_ref().is_some_and(|chain| lacks(chain.req_spell));
        let base_required_skill = self
            .skills
            .get(&offered.required_skill)
            .map_or(0, |&current| {
                let (_, permanent) =
                    crate::skill::skill_bonuses(ctx, self.learner.guid, offered.required_skill);
                u32::try_from(i64::from(current) + i64::from(permanent)).unwrap_or(0)
            });
        let held_primaries = self
            .skills
            .keys()
            .filter(|&&held| is_primary_profession_line(held))
            .count();
        Ok(Assessment {
            // LoadTrainers has already substituted the wrapper level for a zero reqlevel.
            // GetTrainerSpellState falls back once more to the first taught spell.
            required_level: if offered.required_level == 0 {
                ctx.db
                    .game_spell()
                    .spell_id()
                    .find(learn_target)
                    .map_or(0, |spell| spell.spell_level)
            } else {
                offered.required_level
            },
            known: self.learned.contains(&learn_target),
            skill_line,
            skill_cap,
            previous_spell: chain.as_ref().map_or(0, |chain| chain.prev_spell),
            required_spell: chain.as_ref().map_or(0, |chain| chain.req_spell),
            gates: OfferingGates {
                previous_rank_missing,
                required_spell_missing,
                skill_requirement_unmet: offered.required_skill != 0
                    && base_required_skill < offered.required_skill_value,
                primary_first_rank,
                primary_slot_free: lyracore_shared::trainer::free_primary_profession_slots(
                    held_primaries,
                ) > 0,
            },
        })
    }
}

/// SkillRaceClassInfo flag `ABILITY_SKILL_NONTRAINABLE`.
const SKILL_NOT_TRAINABLE: i32 = 0x100;

/// vmangos `Player::IsSpellFitByClassAndRace`: race, class and the skill line's minimum level.
fn open_to_learner(
    ctx: &ReducerContext,
    learner: &WorldEntity,
    taught_spell: u32,
    trainable: &mut HashMap<u32, bool>,
) -> bool {
    let by_spell = ctx.db.game_skill_ability().by_spell();
    let mut abilities = by_spell.filter(taught_spell).peekable();
    if abilities.peek().is_none() {
        return true;
    }
    let (race, class) = (learner.race(), learner.class());
    admitting_line(abilities, race, class).is_some_and(|line| {
        *trainable.entry(line).or_insert_with(|| {
            !ctx.db
                .game_skill_availability()
                .by_skill_line()
                .filter(line)
                .any(|info| {
                    (info.flags & SKILL_NOT_TRAINABLE != 0
                        || i64::from(learner.level) < i64::from(info.min_level))
                        && mask_admits(info.race_mask, race, ZeroMask::AdmitsNone)
                        && mask_admits(info.class_mask, class, ZeroMask::AdmitsNone)
                })
        })
    })
}

// vmangos judges by the first row admitting both, in SkillLineAbility id order.
fn admitting_line(
    abilities: impl Iterator<Item = SkillAbility>,
    race: u8,
    class: u8,
) -> Option<u32> {
    abilities
        .filter(|ability| {
            mask_admits(ability.race_mask, race, ZeroMask::AdmitsAll)
                && mask_admits(ability.class_mask, class, ZeroMask::AdmitsAll)
        })
        .min_by_key(|ability| ability.id)
        .map(|ability| ability.skill_line)
}

pub(crate) fn trainer_buy_check(
    state: OfferingState,
    money: u32,
    cost: u32,
) -> Result<(), TrainerRefusal> {
    match state {
        OfferingState::Known => return Err(TrainerRefusal::AlreadyKnown),
        OfferingState::LevelTooLow => return Err(TrainerRefusal::LevelTooLow),
        OfferingState::PreviousRankMissing => return Err(TrainerRefusal::PreviousRankMissing),
        OfferingState::RequiredSpellMissing => return Err(TrainerRefusal::RequiredSpellMissing),
        OfferingState::SkillTooLow => return Err(TrainerRefusal::SkillTooLow),
        OfferingState::PrimaryProfessionLimit => {
            return Err(TrainerRefusal::PrimaryProfessionLimit)
        }
        OfferingState::Available => {}
    }
    if money < cost {
        return Err(TrainerRefusal::NotEnoughMoney);
    }
    Ok(())
}

// Rows imported before E_LEARN_SPELL keep a learn effect as E_SCRIPTED with target T_SCRIPTED.
fn learn_kind(kind: u8, target: u8) -> u8 {
    use lyracore_shared::spell::taxonomy::{E_LEARN_SPELL, E_SCRIPTED, T_SCRIPTED};
    if kind == E_SCRIPTED && target == T_SCRIPTED {
        E_LEARN_SPELL
    } else {
        lyracore_shared::trainer::learn_kind(kind, target)
    }
}

fn teaches_the_pet(effect: &crate::SpellEffect) -> bool {
    lyracore_shared::trainer::teaches_pet(effect.kind, effect.target) && effect.trigger_spell != 0
}

fn learn_target_trigger(effect: &crate::SpellEffect) -> Option<u32> {
    lyracore_shared::trainer::learn_target_trigger(
        learn_kind(effect.kind, effect.target),
        effect.trigger_spell,
    )
}

fn shared_learn_effect(effect: &crate::SpellEffect) -> lyracore_shared::trainer::LearnEffect {
    lyracore_shared::trainer::LearnEffect {
        index: effect.effect_index,
        id: effect.id,
        kind: learn_kind(effect.kind, effect.target),
        trigger_spell: effect.trigger_spell,
    }
}

fn learn_targets(ctx: &ReducerContext, spell_id: u32) -> Vec<u32> {
    lyracore_shared::trainer::learn_targets(
        spell_id,
        ctx.db
            .game_spell_effect()
            .by_spell()
            .filter(&spell_id)
            .map(|effect| shared_learn_effect(&effect)),
    )
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn resolve_learn_target(ctx: &ReducerContext, spell_id: u32) -> u32 {
    learn_targets(ctx, spell_id)[0]
}

/// The 1.12 trainer offers with two learn effects: Judgement and Goblin Mortar.
const TWO_LEARN_OFFERS: [u32; 2] = [10321, 12768];

/// For purchases made before: docs/danger-zones.md#trainer-learn-target-migration.
pub(crate) fn repair_missed_learn_targets(ctx: &ReducerContext) -> u64 {
    let offers: Vec<Vec<u32>> = TWO_LEARN_OFFERS
        .into_iter()
        .map(|wrapper| learn_targets(ctx, wrapper))
        .filter(|targets| targets.len() > 1)
        .collect();
    if offers.is_empty() {
        return 0;
    }
    let guids: Vec<u64> = ctx.db.game_character().iter().map(|c| c.guid).collect();
    let mut taught = 0;
    for guid in guids {
        for targets in &offers {
            if !crate::spell::knows_spell(ctx, guid, targets[0]) {
                continue;
            }
            for &spell in &targets[1..] {
                if !crate::spell::knows_spell(ctx, guid, spell) {
                    crate::spell::learn_spell_with_dependents(ctx, guid, spell);
                    taught += 1;
                }
            }
        }
    }
    taught
}

#[cfg_attr(not(has_packages), allow(dead_code))]
const PROFILE_TRAINER_OFFERING_LIMIT: usize = 16;
#[cfg_attr(not(has_packages), allow(dead_code))]
const PROFILE_WRAPPER_EFFECT_LIMIT: usize = 16;
#[cfg_attr(not(has_packages), allow(dead_code))]
const PROFILE_SPELL_EFFECT_LIMIT: usize = 3;

#[cfg_attr(not(has_packages), allow(dead_code))]
fn profile_limit(detail: impl Into<String>) -> crate::actor::ActionRefusal {
    crate::actor::ActionRefusal::new(crate::actor::ActionRefusalKind::ProfileLimit, detail.into())
}

#[cfg_attr(not(has_packages), allow(dead_code))]
fn profile_learn_targets(
    ctx: &ReducerContext,
    wrapper_spell: u32,
) -> Result<Vec<u32>, crate::actor::ActionRefusal> {
    let effects: Vec<_> = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&wrapper_spell)
        .take(PROFILE_SPELL_EFFECT_LIMIT + 1)
        .collect();
    if effects.len() > PROFILE_SPELL_EFFECT_LIMIT {
        return Err(profile_limit(format!(
            "spell {wrapper_spell} has more than {PROFILE_SPELL_EFFECT_LIMIT} effects"
        )));
    }
    Ok(lyracore_shared::trainer::learn_targets(
        wrapper_spell,
        effects.iter().map(shared_learn_effect),
    ))
}

#[derive(Default)]
#[cfg_attr(not(has_packages), allow(dead_code))]
struct ProfileOfferingScan {
    examined: usize,
    lowest_required_level: Option<u32>,
}

#[cfg_attr(not(has_packages), allow(dead_code))]
impl ProfileOfferingScan {
    fn inspect(
        &mut self,
        ctx: &ReducerContext,
        class: u8,
        level: u32,
        offering: &TrainerSpell,
    ) -> bool {
        self.examined += 1;
        if offering.learn_skill_line != 0 {
            return false;
        }
        let Some(trainer) = ctx
            .db
            .game_creature_template()
            .entry()
            .find(offering.trainer_entry)
        else {
            return false;
        };
        if !lyracore_shared::trainer::serves(class, trainer.trainer_type, trainer.trainer_class) {
            return false;
        }
        let required_level = u32::from(offering.required_level);
        if level >= required_level {
            return true;
        }
        self.lowest_required_level = Some(
            self.lowest_required_level
                .map_or(required_level, |seen| seen.min(required_level)),
        );
        false
    }

    fn refusal(&self, requested_spell: u32, class: u8) -> crate::actor::ActionRefusal {
        if let Some(required_level) = self.lowest_required_level {
            crate::actor::ActionRefusal::new(
                crate::actor::ActionRefusalKind::Level,
                format!("spell {requested_spell} requires level {required_level}"),
            )
        } else {
            crate::actor::ActionRefusal::new(
                crate::actor::ActionRefusalKind::Class,
                format!("spell {requested_spell} is not offered for class {class}"),
            )
        }
    }
}

#[cfg_attr(not(has_packages), allow(dead_code))]
fn sorted_offerings(
    ctx: &ReducerContext,
    spell_id: u32,
    remaining: usize,
) -> (Vec<TrainerSpell>, bool) {
    let mut offerings: Vec<_> = ctx
        .db
        .game_trainer_spell()
        .by_spell()
        .filter(&spell_id)
        .take(remaining + 1)
        .collect();
    offerings.sort_by_key(|offering| offering.id);
    let overflow = offerings.len() > remaining;
    offerings.truncate(remaining);
    (offerings, overflow)
}

#[cfg_attr(not(has_packages), allow(dead_code))]
fn admit_profile_spell(
    ctx: &ReducerContext,
    spell_id: u32,
    class: u8,
    level: u32,
) -> Result<(), crate::actor::ActionRefusal> {
    let mut scan = ProfileOfferingScan::default();
    let (direct, direct_overflow) = sorted_offerings(ctx, spell_id, PROFILE_TRAINER_OFFERING_LIMIT);
    let direct_matches = if direct.is_empty() {
        false
    } else {
        profile_learn_targets(ctx, spell_id)?.contains(&spell_id)
    };
    if direct_matches {
        for offering in &direct {
            if scan.inspect(ctx, class, level, offering) {
                return Ok(());
            }
        }
        if direct_overflow {
            return Err(profile_limit(format!(
                "spell {spell_id} trainer admission exceeded {PROFILE_TRAINER_OFFERING_LIMIT} offerings"
            )));
        }
    }

    let mut trigger_effects: Vec<_> = ctx
        .db
        .game_spell_effect()
        .by_trigger_spell()
        .filter(&spell_id)
        .take(PROFILE_WRAPPER_EFFECT_LIMIT + 1)
        .collect();
    trigger_effects.sort_by_key(|effect| (effect.spell_id, effect.effect_index, effect.id));
    let trigger_overflow = trigger_effects.len() > PROFILE_WRAPPER_EFFECT_LIMIT;
    trigger_effects.truncate(PROFILE_WRAPPER_EFFECT_LIMIT);
    let mut wrappers: Vec<_> = trigger_effects
        .iter()
        .filter(|effect| learn_target_trigger(effect) == Some(spell_id) && !teaches_the_pet(effect))
        .map(|effect| effect.spell_id)
        .filter(|wrapper| *wrapper != spell_id)
        .collect();
    wrappers.sort_unstable();
    wrappers.dedup();

    for wrapper in wrappers {
        if !profile_learn_targets(ctx, wrapper)?.contains(&spell_id) {
            continue;
        }
        let remaining = PROFILE_TRAINER_OFFERING_LIMIT.saturating_sub(scan.examined);
        if remaining == 0 {
            return Err(profile_limit(format!(
                "spell {spell_id} trainer admission exceeded {PROFILE_TRAINER_OFFERING_LIMIT} offerings"
            )));
        }
        let (wrapper_offerings, offering_overflow) = sorted_offerings(ctx, wrapper, remaining);
        for offering in &wrapper_offerings {
            if scan.inspect(ctx, class, level, offering) {
                return Ok(());
            }
        }
        if offering_overflow {
            return Err(profile_limit(format!(
                "spell {spell_id} trainer admission exceeded {PROFILE_TRAINER_OFFERING_LIMIT} offerings"
            )));
        }
    }
    if trigger_overflow {
        return Err(profile_limit(format!(
            "spell {spell_id} trainer admission exceeded {PROFILE_WRAPPER_EFFECT_LIMIT} reverse trigger effects"
        )));
    }
    Err(scan.refusal(spell_id, class))
}

#[cfg_attr(not(has_packages), allow(dead_code))]
fn demo_profile_spell_admitted(class: u8, spell_id: u32) -> bool {
    match class {
        1 => matches!(spell_id, 355 | 6673 | 7386),
        2 => matches!(spell_id, 635 | 853 | 19740 | 20154 | 20271 | 26573),
        5 => matches!(spell_id, 139 | 2050),
        8 => spell_id == 133,
        _ => false,
    }
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn reconcile_profile_spell(
    ctx: &ReducerContext,
    guid: u64,
    spell_id: u32,
) -> Result<bool, crate::actor::ActionRefusal> {
    if crate::spell::knows_spell(ctx, guid, spell_id) {
        return Ok(false);
    }
    let actor = crate::helpers::live_entity(ctx, guid).map_err(|_| {
        crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::MissingActor,
            format!("learner {guid} not in world"),
        )
    })?;
    let spell = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .ok_or_else(|| {
            crate::actor::ActionRefusal::new(
                crate::actor::ActionRefusalKind::MissingResource,
                format!("no such spell {spell_id}"),
            )
        })?;
    if actor.level < u32::from(spell.spell_level) {
        return Err(crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::Level,
            format!("spell {spell_id} requires level {}", spell.spell_level),
        ));
    }

    if ctx.db.game_trainer_spell().count() == 0 {
        if !demo_profile_spell_admitted(actor.class(), spell_id) {
            return Err(crate::actor::ActionRefusal::new(
                crate::actor::ActionRefusalKind::Class,
                format!(
                    "spell {spell_id} is not available to class {}",
                    actor.class()
                ),
            ));
        }
    } else {
        admit_profile_spell(ctx, spell_id, actor.class(), actor.level)?;
    }
    if let Some(chain) = ctx.db.game_spell_chain().spell_id().find(spell_id) {
        let previous = chain.prev_spell;
        if previous != 0 && !crate::spell::knows_spell(ctx, guid, previous) {
            return Err(crate::actor::ActionRefusal::new(
                crate::actor::ActionRefusalKind::Prerequisite,
                format!("spell {spell_id} requires previous rank {previous}"),
            ));
        }
    }

    crate::spell::learn_spell_with_dependents(ctx, guid, spell_id);
    Ok(true)
}

fn serves_race_of(
    ctx: &ReducerContext,
    learner: &WorldEntity,
    trainer: &WorldEntity,
    template: &crate::CreatureTemplate,
) -> bool {
    if template.trainer_type != lyracore_shared::trainer::trainer_type::MOUNTS {
        return true;
    }
    let race = if template.trainer_race != 0 {
        template.trainer_race
    } else {
        ctx.db
            .game_trainer_race()
            .trainer_entry()
            .find(trainer.entry)
            .map_or(0, |row| row.race)
    };
    race == 0
        || race == learner.race()
        || ctx
            .db
            .game_faction_template()
            .id()
            .find(trainer.faction_template)
            .and_then(|template| crate::reputation::reputation(ctx, learner.guid, template.faction))
            .is_some_and(|standing| crate::reputation::reputation_rank(standing) >= EXALTED_RANK)
}

pub(crate) enum TrainerDenial {
    Interaction(crate::npc_interaction::NpcRefusal),
    Silent,
    Menu(u32),
}

/// Creature::IsTrainerOf checks for offers before selecting a refusal menu.
pub(crate) fn validate_trainer_interaction(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    trainer_guid: u64,
) -> Result<WorldEntity, TrainerDenial> {
    let trainer = crate::npc_interaction::serving_npc(
        ctx,
        caster,
        trainer_guid,
        crate::npc_interaction::NpcService::Trainer,
    )
    .map_err(TrainerDenial::Interaction)?;
    serves_pupil(ctx, caster, &trainer)?;
    Ok(trainer)
}

// Presentation checks eligibility without imposing the interaction distance.
pub(crate) fn serves_pupil(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    trainer: &WorldEntity,
) -> Result<(), TrainerDenial> {
    if ctx
        .db
        .game_trainer_spell()
        .by_trainer()
        .filter(trainer.entry)
        .next()
        .is_none()
    {
        return Err(TrainerDenial::Silent);
    }
    let Some(template) = ctx.db.game_creature_template().entry().find(trainer.entry) else {
        return Ok(());
    };
    let kind = template.trainer_type;
    if !lyracore_shared::trainer::serves(caster.class(), kind, template.trainer_class) {
        return Err(lyracore_shared::trainer::turn_away_text(
            caster.class(),
            kind,
            template.trainer_class,
        )
        .map_or(TrainerDenial::Silent, TrainerDenial::Menu));
    }
    if !serves_race_of(ctx, caster, trainer, &template) {
        return Err(TrainerDenial::Silent);
    }
    if kind == lyracore_shared::trainer::trainer_type::TRADESKILLS {
        let required = if template.trainer_spell != 0 {
            template.trainer_spell
        } else {
            ctx.db
                .game_trainer_prerequisite()
                .trainer_entry()
                .find(trainer.entry)
                .map_or(0, |row| row.spell_id)
        };
        if required != 0 && !crate::spell::knows_spell(ctx, caster.guid, required) {
            return Err(TrainerDenial::Menu(11031));
        }
    }
    Ok(())
}

pub(crate) fn trainer_price_modifier(
    ctx: &ReducerContext,
    character_guid: u64,
    trainer: &WorldEntity,
) -> f32 {
    crate::reputation::price_modifier(
        ctx,
        character_guid,
        trainer.faction_template,
        crate::reputation::PriceService::Purchase,
    )
}

// Older imports applied name-based combat overrides to lessons. Repair the local
// copy for Spell::prepare, keeping the lesson's own attributes and cast checks.
fn prepare_lesson(lesson: &mut crate::spell::LoadedSpell) {
    use lyracore_shared::spell::taxonomy::{
        CAST_FLAG_INCAP_OPENER, CAST_FLAG_REQ_BEHIND, CAST_FLAG_REQ_DAGGER,
        CAST_FLAG_REQ_OVERPOWER, CAST_FLAG_REQ_REVENGE, CAST_FLAG_REQ_STEALTH, E_LEARN_SPELL,
        T_TARGET_ALLY, T_TARGET_ENEMY,
    };
    lesson.header.cast_flags &= !(CAST_FLAG_REQ_BEHIND
        | CAST_FLAG_REQ_DAGGER
        | CAST_FLAG_REQ_STEALTH
        | CAST_FLAG_INCAP_OPENER
        | CAST_FLAG_REQ_OVERPOWER
        | CAST_FLAG_REQ_REVENGE);
    // Slice and Dice also redirected its learn effect to an enemy.
    for effect in &mut lesson.effects {
        if effect.kind == E_LEARN_SPELL && effect.target == T_TARGET_ENEMY {
            effect.target = T_TARGET_ALLY;
        }
    }
}

/// vmangos `HandleTrainerBuySpellOpcode` charges only after the learning spell prepares.
fn cast_offer(
    ctx: &ReducerContext,
    trainer: &WorldEntity,
    buyer: &WorldEntity,
    spell: u32,
    effects: Vec<crate::SpellEffect>,
    check_sight: bool,
) -> bool {
    const SELF_CAST_VISUAL: u32 = 222;
    if effects.iter().any(teaches_the_pet) {
        refused(
            TrainerRefusal::Unavailable,
            &format!("lesson {spell} teaches a pet"),
        );
        return false;
    }
    let header = ctx.db.game_spell().spell_id().find(spell);
    let caster = if header
        .as_ref()
        .is_some_and(|h| h.visual_id == SELF_CAST_VISUAL)
    {
        buyer
    } else {
        trainer
    };
    if let Some(mut header) = header {
        // The fallback grid can mistake the ceiling over a cellar for a wall.
        if !check_sight {
            header.attributes_ex_2 |= crate::spell::tables::SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT;
        }
        let mut learning = crate::spell::LoadedSpell { header, effects };
        prepare_lesson(&mut learning);
        if let Err(error) = crate::spell::check_cast_start_gates(
            ctx,
            caster,
            &learning,
            buyer.guid,
            crate::spell::CreatureSpellCasterAdmission::Living,
        ) {
            refused(
                TrainerRefusal::Unavailable,
                &format!(
                    "trainer {} could not cast lesson {spell} on {}: {error}",
                    trainer.entry, buyer.guid
                ),
            );
            return false;
        }
    }
    crate::native::spell::instant_cast(ctx, caster.guid, spell, buyer.guid);
    true
}

#[cfg_attr(not(feature = "debug_reducers"), allow(dead_code))]
pub(crate) fn apply_trainer_buy(
    ctx: &ReducerContext,
    caster_guid: u64,
    trainer_guid: u64,
    spell_id: u32,
) -> Result<(), TrainerRefusal> {
    match buy(ctx, caster_guid, trainer_guid, spell_id)? {
        Training::Learned { .. } => Ok(()),
        Training::CastFailed => Err(TrainerRefusal::Unavailable),
    }
}

/// A failed cast commits the interaction interrupts and dismount. Earlier refusals roll back.
pub(crate) enum Training {
    Learned { direct: bool },
    CastFailed,
}

pub(crate) fn buy(
    ctx: &ReducerContext,
    caster_guid: u64,
    trainer_guid: u64,
    spell_id: u32,
) -> Result<Training, TrainerRefusal> {
    let entities = ctx.db.game_world_entity();
    let caster = entities
        .guid()
        .find(caster_guid)
        .ok_or_else(|| refused(TrainerRefusal::Unavailable, "buyer not in world"))?;
    let trainer = validate_trainer_interaction(ctx, &caster, trainer_guid).map_err(|_| {
        refused(
            TrainerRefusal::Unavailable,
            "trainer does not serve the buyer",
        )
    })?;
    let check_sight = crate::vmap::vmap_enabled(ctx, trainer.map_id);
    if check_sight
        && !crate::nav::unit_los(
            ctx,
            &trainer,
            crate::world::position(ctx, &trainer).point(),
            caster.guid,
            crate::world::position(ctx, &caster).point(),
        )
    {
        return Err(refused(
            TrainerRefusal::Unavailable,
            "buyer outside trainer's line of sight",
        ));
    }
    let offer = offers(ctx, trainer.entry)
        .into_iter()
        .find(|offer| offer.row.spell_id == spell_id)
        .ok_or_else(|| {
            refused(
                TrainerRefusal::NotOffered,
                "trainer does not teach that spell",
            )
        })?;

    let assessment = Trainee::load(ctx, &caster)
        .assess(ctx, &offer)
        .map_err(|reason| refused(reason, "offer unavailable to this buyer at this trainer"))?;
    let offered = &offer.row;
    let profession_line = assessment.skill_line;
    let is_weapon_learn =
        profession_line != 0 && crate::skill::is_combat_skill_line(profession_line);
    let grant = if crate::skill::is_riding_skill_line(profession_line) {
        BuyGrant::Riding(offered.learn_skill_cap)
    } else if is_weapon_learn {
        BuyGrant::Profession(
            profession_line,
            crate::skill::skill_cap_for_level(caster.level),
        )
    } else if profession_line != 0 {
        BuyGrant::Profession(profession_line, assessment.skill_cap)
    } else {
        BuyGrant::Spell
    };
    let state = offering_state(
        assessment.known,
        caster.level,
        u32::from(assessment.required_level),
        assessment.gates,
    );
    let cost = crate::reputation::discounted(
        offered.cost,
        trainer_price_modifier(ctx, caster_guid, &trainer),
    );
    if let Err(refusal) = trainer_buy_check(state, caster.money, cost) {
        let detail = match refusal {
            TrainerRefusal::AlreadyKnown => "already known".to_string(),
            TrainerRefusal::LevelTooLow => format!("requires level {}", assessment.required_level),
            TrainerRefusal::PreviousRankMissing => "requires the previous rank".to_string(),
            TrainerRefusal::RequiredSpellMissing => "requires an additional spell".to_string(),
            TrainerRefusal::SkillTooLow => format!(
                "requires skill {} at {}",
                offered.required_skill, offered.required_skill_value
            ),
            TrainerRefusal::PrimaryProfessionLimit => "no free primary profession slot".to_string(),
            TrainerRefusal::NotEnoughMoney => {
                format!("not enough money (need {cost})")
            }
            TrainerRefusal::Unavailable
            | TrainerRefusal::NotOffered
            | TrainerRefusal::ClosedToCharacter => "purchase gate refused the buy".to_string(),
        };
        return Err(refused(refusal, &detail));
    }
    crate::spell::interrupt_on_npc_interaction(ctx, caster_guid);
    crate::mount::dismount(ctx, caster_guid);
    // Re-read after removing auras so the money write cannot restore the mount.
    let mut buyer = entities
        .guid()
        .find(caster_guid)
        .ok_or_else(|| refused(TrainerRefusal::Unavailable, "buyer left world"))?;
    // Casting a direct grant would aim the purchased ability at the buyer.
    let direct = offer.direct();
    if !direct && !cast_offer(ctx, &trainer, &buyer, spell_id, offer.effects, check_sight) {
        return Ok(Training::CastFailed);
    }
    let old_money = buyer.money;
    buyer.money = buyer.money.saturating_sub(cost);
    let buyer = buyer.update_unshown(ctx);
    crate::native::book::trainer_purchase(ctx, &buyer, old_money, || {
        match grant {
            BuyGrant::Profession(line, cap) => {
                crate::skill::learn_profession(ctx, caster_guid, line, cap as u16);
            }
            BuyGrant::Riding(tier) => crate::skill::learn_riding(ctx, caster_guid, tier as u16),
            BuyGrant::Spell => {}
        }
        for spell in offer.learn_targets {
            crate::spell::learn_from_effect(ctx, caster_guid, spell);
        }
    });
    Ok(Training::Learned { direct })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lessons_take_precedence_over_direct_grants_of_any_rank_they_teach() {
        let offer = |id, spell_id, targets: &[u32]| Offer {
            row: TrainerSpell {
                spell_id,
                ..crate::world_rows::defaulted(id)
            },
            learn_targets: targets.to_vec(),
            effects: Vec::new(),
        };
        let mut rows = vec![
            offer(1, 703, &[703]),
            offer(2, 1766, &[1766]),
            offer(3, 6737, &[703]),
            offer(4, 1395, &[703]),
            offer(5, 21084, &[21084]),
            offer(6, 10321, &[20271, 21084]),
        ];
        select_offers(&mut rows);
        assert_eq!(
            rows.iter()
                .map(|offer| offer.row.spell_id)
                .collect::<Vec<_>>(),
            [1766, 6737, 10321]
        );
        assert!(rows[0].direct());
        assert!(!rows[1].direct());
    }

    #[test]
    fn old_lessons_lose_combat_overrides_but_keep_their_own_requirements() {
        use lyracore_shared::spell::taxonomy::{
            CAST_FLAG_ITEM_TARGET, CAST_FLAG_REQ_BEHIND, CAST_FLAG_REQ_DAGGER, E_LEARN_SPELL,
            T_TARGET_ALLY,
        };
        let mut lesson = crate::spell::LoadedSpell {
            header: crate::Spell {
                cast_flags: CAST_FLAG_REQ_BEHIND | CAST_FLAG_REQ_DAGGER | CAST_FLAG_ITEM_TARGET,
                min_target_level: 4,
                ..crate::Spell::blank(2592, "Backstab")
            },
            effects: vec![crate::SpellEffect {
                kind: E_LEARN_SPELL,
                target: T_TARGET_ALLY,
                trigger_spell: 53,
                ..crate::SpellEffect::blank(2592, 0)
            }],
        };
        prepare_lesson(&mut lesson);
        assert_eq!(lesson.header.cast_flags, CAST_FLAG_ITEM_TARGET);
        assert_eq!(lesson.header.min_target_level, 4);
        assert_eq!(lesson.effects[0].trigger_spell, 53);
    }

    #[test]
    fn trainers_recognize_profession_lines_in_current_and_legacy_skill_effects() {
        use lyracore_shared::spell::taxonomy::{E_DAMAGE, E_SCRIPTED, E_SKILL};
        assert_eq!(profession_line(E_SKILL, 186, 0), Some(186));
        assert_eq!(profession_line(E_SCRIPTED, 186, 118), Some(186));
        assert_eq!(profession_line(E_SCRIPTED, 186, 0), None);
        assert_eq!(profession_line(E_DAMAGE, 186, 118), None);
        assert_eq!(profession_line(E_SKILL, 44, 0), None);
        assert_eq!(profession_line(E_SKILL, -1, 0), None);
    }

    #[test]
    fn trainers_read_an_old_format_or_pet_learn_effect_but_no_other_scripted_effect_as_learn() {
        use lyracore_shared::spell::taxonomy::{
            E_LEARN_SPELL, E_SCRIPTED, T_CASTER_PET, T_SCRIPTED, T_SELF, T_TARGET_ANY,
        };
        assert_eq!(learn_kind(E_SCRIPTED, T_SCRIPTED), E_LEARN_SPELL);
        assert_eq!(learn_kind(E_SCRIPTED, T_CASTER_PET), E_LEARN_SPELL);
        assert_eq!(learn_kind(E_SCRIPTED, T_SELF), E_SCRIPTED);
        assert_eq!(learn_kind(E_SCRIPTED, T_TARGET_ANY), E_SCRIPTED);
        assert_eq!(learn_kind(E_LEARN_SPELL, T_SELF), E_LEARN_SPELL);
    }

    #[test]
    fn the_lowest_ability_row_admitting_race_and_class_names_the_skill_line() {
        let row = |id, skill_line, race_mask, class_mask| SkillAbility {
            id,
            spell_id: 1,
            skill_line,
            race_mask,
            class_mask,
            min_skill: 0,
            acquire_method: 0,
            gray: 0,
            green: 0,
            training_points: 0,
        };
        let rows = || [row(9, 30, 0, 0), row(2, 10, 0b10, 0), row(5, 20, 0b1, 0b1)].into_iter();
        assert_eq!(admitting_line(rows(), 2, 1), Some(10));
        assert_eq!(admitting_line(rows(), 1, 1), Some(20));
        assert_eq!(admitting_line(rows(), 1, 8), Some(30));
        assert_eq!(admitting_line(rows().skip(1), 3, 1), None);
    }

    #[test]
    fn trainer_buy_check_refuses_each_state_with_its_own_refusal() {
        for (state, refusal) in [
            (OfferingState::Known, TrainerRefusal::AlreadyKnown),
            (OfferingState::LevelTooLow, TrainerRefusal::LevelTooLow),
            (
                OfferingState::PreviousRankMissing,
                TrainerRefusal::PreviousRankMissing,
            ),
            (
                OfferingState::RequiredSpellMissing,
                TrainerRefusal::RequiredSpellMissing,
            ),
            (OfferingState::SkillTooLow, TrainerRefusal::SkillTooLow),
            (
                OfferingState::PrimaryProfessionLimit,
                TrainerRefusal::PrimaryProfessionLimit,
            ),
        ] {
            assert_eq!(trainer_buy_check(state, 1000, 10), Err(refusal));
        }
    }

    #[test]
    fn trainer_buy_check_charges_only_an_available_offering_the_buyer_can_afford() {
        assert_eq!(
            trainer_buy_check(OfferingState::Available, 5, 10),
            Err(TrainerRefusal::NotEnoughMoney)
        );
        assert_eq!(trainer_buy_check(OfferingState::Available, 10, 10), Ok(()));
    }
}
