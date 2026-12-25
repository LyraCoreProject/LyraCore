use std::collections::{HashMap, HashSet};

use lyracore_shared::talent::respec_cost_copper;
use spacetimedb::{table, Identity, ReducerContext, Table};

use crate::spell::spellbook::game_player_spell;
use crate::{game_character, game_spell, game_spell_effect, Spell, SpellEffect};

#[table(
    accessor = game_talent,
    public,
    index(accessor = by_tree, btree(columns = [tree_id])),
    index(accessor = by_tab, btree(columns = [tab_id]))
)]
pub struct Talent {
    #[primary_key]
    pub talent_id: u32,
    pub name: String,
    pub tree_id: u8,
    pub tier: u8,
    pub column: u8,
    pub max_rank: u8,
    pub spell_id: u32,
    pub required_talent_id: u32,
    pub required_points_in_tree: u32,
    #[default(0)]
    pub grant_spell_id: u32,
    #[default(0)]
    pub tab_id: u32,
    #[default(0)]
    pub rank_spell_2: u32,
    #[default(0)]
    pub rank_spell_3: u32,
    #[default(0)]
    pub rank_spell_4: u32,
    #[default(0)]
    pub rank_spell_5: u32,
    #[default(0)]
    pub required_talent_rank: u8,
    #[default(0)]
    pub required_spell_id: u32,
}

#[table(
    accessor = game_talent_tab,
    public,
    index(accessor = by_order, btree(columns = [order_index]))
)]
pub struct TalentTab {
    #[primary_key]
    pub tab_id: u32,
    pub name: String,
    pub class_mask: u32,
    pub race_mask: u32,
    pub order_index: u8,
}

#[table(accessor = game_character_talent, public, index(accessor = by_character, btree(columns = [character_guid])))]
pub struct CharacterTalent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub owner_identity: Identity,
    pub talent_id: u32,
    pub rank: u8,
}

crate::character_owned!(delete, fn sweep_delete_game_character_talent(ctx, character_guid) {
    let talents = ctx.db.game_character_talent();
    for r in talents.by_character().filter(&character_guid).collect::<Vec<_>>() {
        talents.id().delete(r.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_talent(ctx, character_guid, io) {
    table = game_character_talent,
    by = by_character,
    remint = id,
});

pub(crate) fn talent_points_available(level: u32, spent: u32) -> u32 {
    lyracore_shared::talent::points_available(level, spent)
}

pub(crate) fn validate_learn(
    current_rank: u8,
    max_rank: u8,
    available: u32,
    points_in_tree: u32,
    required_points_in_tree: u32,
    prereq_ok: bool,
    requested: Option<u32>,
) -> Result<u8, String> {
    if available == 0 {
        return Err("no talent points available".to_string());
    }
    if current_rank >= max_rank {
        return Err("talent already at max rank".to_string());
    }
    // CMSG_LEARN_TALENT uses a zero-based rank index. An omitted index selects the next rank.
    let index = requested.unwrap_or(u32::from(current_rank));
    if index >= u32::from(max_rank.min(5)) {
        return Err("invalid talent rank".to_string());
    }
    let rank = index as u8 + 1;
    if rank <= current_rank {
        return Err("talent rank already known".to_string());
    }
    if u32::from(rank - current_rank) > available {
        return Err("not enough talent points for this rank".to_string());
    }
    if points_in_tree < required_points_in_tree {
        return Err("tier locked: not enough points spent in this tree".to_string());
    }
    if !prereq_ok {
        return Err("prerequisite talent not learned".to_string());
    }
    Ok(rank)
}

pub(crate) fn prereq_satisfied(
    required_talent_id: u32,
    learned_prereq_rank: u8,
    required_talent_rank: u8,
) -> bool {
    // Talent.dbc DependsOnRank is a zero-based slot, CharacterTalent.rank a count.
    required_talent_id == 0 || learned_prereq_rank > required_talent_rank
}

#[cfg_attr(not(has_packages), allow(dead_code))]
fn learned_rank(ctx: &ReducerContext, guid: u64, talent_id: u32) -> u8 {
    ctx.db
        .game_character_talent()
        .by_character()
        .filter(&guid)
        .find(|t| t.talent_id == talent_id)
        .map(|t| t.rank)
        .unwrap_or(0)
}

struct TalentProgress {
    ranks: HashMap<u32, u8>,
    spent: u32,
    spent_in_tree: u32,
}

impl TalentProgress {
    fn rank(&self, id: u32) -> u8 {
        self.ranks.get(&id).copied().unwrap_or(0)
    }

    // Player::LearnTalent reads rank spells for the selected talent, dependencies
    // and tier. Read one indexed tab and the learner's book once per request.
    fn read(ctx: &ReducerContext, guid: u64, rows: &[CharacterTalent], tree: &[Talent]) -> Self {
        let mut ranks: HashMap<_, _> = rows.iter().map(|r| (r.talent_id, r.rank)).collect();
        let mut spent_in_tree = 0;
        // Seed talents stack one passive. Only imported tabs have one spell per rank.
        let known: HashSet<_> = if tree.first().is_some_and(|t| t.tab_id != 0) {
            ctx.db
                .game_player_spell()
                .by_character()
                .filter(guid)
                .map(|s| s.spell_id)
                .collect()
        } else {
            HashSet::new()
        };
        for talent in tree {
            let rank = ranks.entry(talent.talent_id).or_default();
            *rank = highest_rank(*rank, rank_spells(talent), |id| known.contains(&id));
            spent_in_tree += u32::from(*rank);
        }
        let spent = ranks.values().map(|&rank| u32::from(rank)).sum();
        Self {
            ranks,
            spent,
            spent_in_tree,
        }
    }
}

fn talent_tab_admits(tab: &TalentTab, race: u8, class: u8) -> bool {
    use lyracore_shared::race_class::{mask_admits, ZeroMask};
    mask_admits(tab.class_mask, class, ZeroMask::AdmitsNone)
        && mask_admits(tab.race_mask, race, ZeroMask::AdmitsAll)
}

fn rank_spells(talent: &Talent) -> [u32; 5] {
    [
        talent.spell_id,
        talent.rank_spell_2,
        talent.rank_spell_3,
        talent.rank_spell_4,
        talent.rank_spell_5,
    ]
}

// Use the actual DBC slots here. The single-spell fallback in talent_rank_spell
// would otherwise count a known first rank as rank five.
fn highest_rank(recorded: u8, spells: [u32; 5], knows: impl Fn(u32) -> bool) -> u8 {
    spells
        .iter()
        .rposition(|&id| id != 0 && knows(id))
        .map_or(recorded, |slot| recorded.max(slot as u8 + 1))
}

fn admitted_talent_rank_with_points(
    ctx: &ReducerContext,
    guid: u64,
    entity: &crate::WorldEntity,
    progress: &TalentProgress,
    talent: &Talent,
    requested: Option<u32>,
) -> Result<u8, String> {
    if talent.tab_id == 0 {
        if entity.class() != 1 || ctx.db.game_talent_tab().count() != 0 {
            return Err(format!(
                "demo talent {} is not available to class {} with the current catalogue",
                talent.talent_id,
                entity.class()
            ));
        }
    } else {
        let tab = ctx
            .db
            .game_talent_tab()
            .tab_id()
            .find(talent.tab_id)
            .ok_or_else(|| format!("unknown talent tab {}", talent.tab_id))?;
        if !talent_tab_admits(&tab, entity.race(), entity.class()) {
            return Err(format!(
                "talent {} is not available to race {} class {}",
                talent.talent_id,
                entity.race(),
                entity.class()
            ));
        }
    }
    if talent.required_spell_id != 0
        && !crate::spell::knows_spell(ctx, guid, talent.required_spell_id)
    {
        return Err(format!(
            "talent {} requires spell {}",
            talent.talent_id, talent.required_spell_id
        ));
    }

    let rank = validate_learn(
        progress.rank(talent.talent_id),
        talent.max_rank,
        talent_points_available(entity.level, progress.spent),
        progress.spent_in_tree,
        talent.required_points_in_tree,
        prereq_satisfied(
            talent.required_talent_id,
            progress.rank(talent.required_talent_id),
            talent.required_talent_rank,
        ),
        requested,
    )?;
    if talent.tab_id != 0 {
        let spell = rank_spells(talent)[usize::from(rank - 1)];
        if spell == 0 || ctx.db.game_spell().spell_id().find(spell).is_none() {
            return Err(format!(
                "talent {} rank {rank} has no spell",
                talent.talent_id
            ));
        }
    }
    Ok(rank)
}

pub(crate) fn do_learn_talent(
    ctx: &ReducerContext,
    guid: u64,
    talent_id: u32,
) -> Result<u8, crate::Refusal> {
    let entity = crate::helpers::live_entity(ctx, guid)
        .map_err(|_| format!("no live entity for guid {guid} (must be in world to learn)"))?;
    learn_rank(ctx, &entity, talent_id, None)
}

pub(crate) fn learn_rank(
    ctx: &ReducerContext,
    entity: &crate::WorldEntity,
    talent_id: u32,
    requested: Option<u32>,
) -> Result<u8, crate::Refusal> {
    let guid = entity.guid;
    let talents = ctx.db.game_talent();
    let talent = talents
        .talent_id()
        .find(talent_id)
        .ok_or_else(|| format!("unknown talent {talent_id}"))?;
    let learned: Vec<_> = ctx
        .db
        .game_character_talent()
        .by_character()
        .filter(&guid)
        .collect();
    let tree: Vec<_> = if talent.tab_id == 0 {
        talents
            .by_tree()
            .filter(talent.tree_id)
            .filter(|t| t.tab_id == 0)
            .collect()
    } else {
        talents.by_tab().filter(talent.tab_id).collect()
    };
    let progress = TalentProgress::read(ctx, guid, &learned, &tree);
    let next = admitted_talent_rank_with_points(ctx, guid, entity, &progress, &talent, requested)?;

    let purchases = ctx.db.game_character_talent();
    if let Some(mut row) = learned.into_iter().find(|t| t.talent_id == talent_id) {
        row.rank = next;
        purchases.id().update(row);
    } else {
        purchases.insert(CharacterTalent {
            id: 0,
            character_guid: guid,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            talent_id,
            rank: next,
        });
    }

    apply_talent_rank(ctx, &talent, guid, next, entity.level as u8);
    crate::native::book::talent_points(ctx, guid, entity.level);
    crate::native::member_stats::talents_changed(ctx, guid);
    Ok(next)
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn reconcile_profile_talent(
    ctx: &ReducerContext,
    guid: u64,
    talent_id: u32,
) -> Result<bool, crate::actor::ActionRefusal> {
    crate::helpers::live_entity(ctx, guid).map_err(|_| {
        crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::MissingActor,
            format!("no live entity for guid {guid} (must be in world to learn)"),
        )
    })?;
    let before = learned_rank(ctx, guid, talent_id);
    let after = do_learn_talent(ctx, guid, talent_id).map_err(|detail| {
        crate::actor::ActionRefusal::new(crate::actor::ActionRefusalKind::Other, detail)
    })?;
    Ok(after != before)
}

#[cfg_attr(not(has_packages), allow(dead_code))]
const PROFILE_TALENT_LIMIT: usize = 64;
#[cfg_attr(not(has_packages), allow(dead_code))]
const PROFILE_TALENT_TAB_LIMIT: usize = 16;

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn select_profile_talent(
    ctx: &ReducerContext,
    guid: u64,
    preferred_tree: u8,
) -> Result<Option<u32>, crate::actor::ActionRefusal> {
    let entity = crate::helpers::live_entity(ctx, guid).map_err(|_| {
        crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::MissingActor,
            format!("learner {guid} not in world"),
        )
    })?;
    let learned: Vec<_> = ctx
        .db
        .game_character_talent()
        .by_character()
        .filter(&guid)
        .take(PROFILE_TALENT_LIMIT + 1)
        .collect();
    if learned.len() > PROFILE_TALENT_LIMIT {
        return Err(crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::ProfileLimit,
            format!("character {guid} has more than {PROFILE_TALENT_LIMIT} learned talent rows"),
        ));
    }
    let imported = ctx.db.game_talent_tab().count() != 0;
    let tabs: Vec<_> = ctx
        .db
        .game_talent_tab()
        .by_order()
        .filter(&preferred_tree)
        .take(PROFILE_TALENT_TAB_LIMIT + 1)
        .collect();
    if tabs.len() > PROFILE_TALENT_TAB_LIMIT {
        return Err(crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::ProfileLimit,
            format!("talent order {preferred_tree} has more than {PROFILE_TALENT_TAB_LIMIT} tabs"),
        ));
    }
    let tab = tabs
        .into_iter()
        .filter(|tab| talent_tab_admits(tab, entity.race(), entity.class()))
        .map(|tab| tab.tab_id)
        .min();
    if imported && tab.is_none() {
        return Ok(None);
    }
    let mut candidates: Vec<_> = if let Some(tab_id) = tab {
        ctx.db
            .game_talent()
            .by_tab()
            .filter(&tab_id)
            .take(PROFILE_TALENT_LIMIT + 1)
            .collect()
    } else if entity.class() == 1 {
        let raw_tree: Vec<_> = ctx
            .db
            .game_talent()
            .by_tree()
            .filter(&preferred_tree)
            .take(PROFILE_TALENT_LIMIT + 1)
            .collect();
        if raw_tree.len() > PROFILE_TALENT_LIMIT {
            return Err(crate::actor::ActionRefusal::new(
                crate::actor::ActionRefusalKind::ProfileLimit,
                format!(
                    "talent tree {preferred_tree} has more than {PROFILE_TALENT_LIMIT} raw rows"
                ),
            ));
        }
        raw_tree
            .into_iter()
            .filter(|talent| talent.tab_id == 0)
            .collect()
    } else {
        vec![]
    };
    if candidates.len() > PROFILE_TALENT_LIMIT {
        return Err(crate::actor::ActionRefusal::new(
            crate::actor::ActionRefusalKind::ProfileLimit,
            format!("talent tab has more than {PROFILE_TALENT_LIMIT} rows"),
        ));
    }
    candidates.sort_by_key(|talent| (talent.tier, talent.column, talent.talent_id));
    let progress = TalentProgress::read(ctx, guid, &learned, &candidates);
    Ok(candidates.into_iter().find_map(|talent| {
        admitted_talent_rank_with_points(ctx, guid, &entity, &progress, &talent, None)
            .is_ok()
            .then_some(talent.talent_id)
    }))
}

pub(crate) fn talent_rank_spell(t: &Talent, rank: u8) -> u32 {
    pick_rank_spell(
        rank,
        t.spell_id,
        t.rank_spell_2,
        t.rank_spell_3,
        t.rank_spell_4,
        t.rank_spell_5,
    )
}

fn pick_rank_spell(rank: u8, r1: u32, r2: u32, r3: u32, r4: u32, r5: u32) -> u32 {
    lyracore_shared::talent::rank_spell(rank, [r1, r2, r3, r4, r5])
}

// Player::AddSpell casts learning wrappers and qualifying passives. Other active
// talents enter the book without applying their effects to the learner.
fn applies_on_learning(ctx: &ReducerContext, guid: u64, spell: &Spell) -> bool {
    use lyracore_shared::spell::taxonomy::E_LEARN_SPELL;
    const CAST_WHEN_LEARNED: u32 = 0x8000_0000;

    if spell.attributes & crate::spell::SPELL_ATTR_PASSIVE != 0
        || ctx
            .db
            .game_spell_effect()
            .by_spell()
            .filter(spell.spell_id)
            .any(|effect| effect.kind == E_LEARN_SPELL)
    {
        return true;
    }
    if spell.attributes_ex & CAST_WHEN_LEARNED == 0 {
        return false;
    }
    let form = crate::helpers::acting_entity_by_guid(ctx, guid)
        .and_then(|unit| crate::form::shapeshift_state(ctx, &unit));
    let requirement =
        crate::spell::FormRequirement::of(ctx, spell.spell_id, form.map(|f| f.form_id));
    spell.form_refusal(requirement, form).is_none()
}

fn apply_talent_rank(ctx: &ReducerContext, talent: &Talent, guid: u64, rank: u8, level: u8) {
    let rank_spell = talent_rank_spell(talent, rank);
    if rank_spell != 0 {
        if let Some(spell) = ctx.db.game_spell().spell_id().find(rank_spell) {
            // A Form reads its passives from the spellbook, so it learns the rank first.
            let binds_to_forms = crate::form::binds_to_forms(ctx, &spell);
            crate::native::aura::relay_scope(ctx, || {
                let stack = if talent.tab_id != 0 { 1 } else { rank };
                if binds_to_forms {
                    crate::spell::spellbook::learn_talent_rank(ctx, guid, rank_spell);
                    crate::form::project_form(ctx, guid);
                } else if applies_on_learning(ctx, guid, &spell) {
                    crate::spell::apply_spell_auras(ctx, rank_spell, guid, level, stack);
                }
                let previous_ranks: Vec<u32> = (1..rank)
                    .map(|prev_rank| talent_rank_spell(talent, prev_rank))
                    .filter(|&prev| prev != 0 && prev != rank_spell)
                    .collect();
                for &prev in &previous_ranks {
                    crate::spell::forget_spell(ctx, guid, prev);
                }
                crate::spell::recompute_sheet(ctx, guid);
            });
            // vmangos `Player::addSpell` casts the passive, so its spell modifier packets go
            // before the SMSG_LEARNED_SPELL that `Player::learnSpell` sends after it.
            if !binds_to_forms {
                crate::spell::spellbook::learn_talent_rank(ctx, guid, rank_spell);
            }
        } else {
            spacetimedb::log::info!(
                "talent {} rank {rank}: rank spell {rank_spell} not imported yet",
                talent.talent_id
            );
        }
    }
    if talent.grant_spell_id != 0 {
        crate::spell::learn_spell(ctx, guid, talent.grant_spell_id);
    }
}

/// The rank spells of the Character's learned talents, whose Auras `apply_talent_rank` places.
pub(crate) fn learned_rank_spells(ctx: &ReducerContext, guid: u64) -> HashSet<u32> {
    let talents = ctx.db.game_talent();
    ctx.db
        .game_character_talent()
        .by_character()
        .filter(&guid)
        .filter_map(|learned| Some((talents.talent_id().find(learned.talent_id)?, learned.rank)))
        .flat_map(|(talent, rank)| (1..=rank).map(move |r| talent_rank_spell(&talent, r)))
        .filter(|&spell| spell != 0)
        .collect()
}

pub(crate) fn apply_learned_talents(ctx: &ReducerContext, guid: u64, level: u32) {
    let talents = ctx.db.game_talent();
    let learned: Vec<(u32, u8)> = ctx
        .db
        .game_character_talent()
        .by_character()
        .filter(&guid)
        .filter(|t| t.rank >= 1)
        .map(|t| (t.talent_id, t.rank))
        .collect();
    if learned.is_empty() {
        return;
    }
    crate::spell::recompute_sheet_once(ctx, guid, || {
        for (talent_id, rank) in learned {
            let Some(def) = talents.talent_id().find(talent_id) else {
                spacetimedb::log::warn!("apply_learned_talents: character {guid} knows talent {talent_id} rank {rank} but no such talent exists (replaced by an import?) — skipping; respec clears it");
                continue;
            };
            apply_talent_rank(ctx, &def, guid, rank, level as u8);
        }
    });
}

const RESPEC_MONTH_SECS: u64 = 30 * 24 * 60 * 60;

// Player::GetResetTalentsCost applies decay on every quote, even when the previous
// quote was for the same reset. Only payment advances the date.
fn quote_reset(multiplier: &mut u32, last: u64, now: u64) -> u32 {
    let months = if last == 0 {
        0
    } else {
        now.saturating_sub(last) / RESPEC_MONTH_SECS
    };
    let floor = if *multiplier >= 2 { 2 } else { 0 };
    *multiplier = (*multiplier)
        .min(10)
        .saturating_sub(months.min(10) as u32)
        .max(floor);
    respec_cost_copper(*multiplier)
}

pub(crate) fn reset_offer(ctx: &ReducerContext, guid: u64) -> Result<u32, String> {
    let mut character =
        crate::helpers::character_by_guid(ctx, guid).ok_or("Character is unavailable")?;
    let previous = character.respec_count;
    let cost = quote_reset(
        &mut character.respec_count,
        character.last_respec_secs,
        crate::time::now_secs(ctx),
    );
    if previous != character.respec_count {
        ctx.db.game_character().guid().update(character);
    }
    Ok(cost)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ResetOutcome {
    NothingSpent,
    NotEnoughMoney(u32),
    Paid(u32),
}

fn reset_price(
    multiplier: &mut u32,
    last: &mut u64,
    now: u64,
    spent: bool,
    money: u32,
) -> ResetOutcome {
    if !spent {
        return ResetOutcome::NothingSpent;
    }
    let cost = quote_reset(multiplier, *last, now);
    if money < cost {
        return ResetOutcome::NotEnoughMoney(cost);
    }
    *multiplier = (*multiplier + 1).min(10);
    *last = now;
    ResetOutcome::Paid(cost)
}

impl ResetOutcome {
    /// The reducer result of a reset that is not a client request.
    pub(crate) fn into_result(self) -> Result<(), String> {
        match self {
            Self::Paid(_) => Ok(()),
            Self::NothingSpent => Err("no talent points spent".to_string()),
            Self::NotEnoughMoney(cost) => Err(format!("not enough money (need {cost})")),
        }
    }
}

pub(crate) fn do_reset_talents(
    ctx: &ReducerContext,
    character_guid: u64,
    trainer_guid: u64,
) -> Result<ResetOutcome, String> {
    let (entity, _) = crate::npc_interaction::gate(
        ctx,
        character_guid,
        trainer_guid,
        crate::npc_interaction::NpcService::Trainer,
    )?;

    let learned = ctx.db.game_character_talent();
    let rows: Vec<_> = learned.by_character().filter(&character_guid).collect();
    let chars = ctx.db.game_character();
    let mut character = chars
        .guid()
        .find(character_guid)
        .ok_or_else(|| format!("no character {character_guid}"))?;
    let previous = character.respec_count;
    let outcome = reset_price(
        &mut character.respec_count,
        &mut character.last_respec_secs,
        crate::time::now_secs(ctx),
        rows.iter().any(|row| row.rank > 0),
        entity.money,
    );
    if previous != character.respec_count || matches!(outcome, ResetOutcome::Paid(_)) {
        chars.guid().update(character);
    }
    let ResetOutcome::Paid(cost) = outcome else {
        return Ok(outcome);
    };

    let talents = ctx.db.game_talent();
    let mut passives: Vec<u32> = Vec::new();
    let mut granted: Vec<u32> = Vec::new();
    for t in &rows {
        let Some(def) = talents.talent_id().find(t.talent_id) else {
            continue;
        };
        for r in 1..=t.rank {
            let s = talent_rank_spell(&def, r);
            if s != 0 && !passives.contains(&s) {
                passives.push(s);
            }
        }
        if def.grant_spell_id != 0 {
            granted.push(def.grant_spell_id);
        }
    }

    for row in rows {
        learned.id().delete(row.id);
    }

    // Player::ResetTalents removes triggered Auras for every rank in the class's
    // tabs, even if the proc outlived its rank. The trigger itself may be known.
    let mut auras = passives.clone();
    let mut ranks: HashSet<_> = passives.iter().copied().collect();
    for tab in ctx.db.game_talent_tab().iter() {
        use lyracore_shared::race_class::{mask_admits, ZeroMask};
        if mask_admits(tab.class_mask, entity.class(), ZeroMask::AdmitsNone) {
            for talent in talents.by_tab().filter(tab.tab_id) {
                ranks.extend(rank_spells(&talent).into_iter().filter(|&id| id != 0));
            }
        }
    }
    for rank in ranks {
        auras.extend(
            ctx.db
                .game_spell_effect()
                .by_spell()
                .filter(rank)
                .map(|effect| effect.trigger_spell)
                .filter(|&id| id != 0),
        );
    }
    crate::spell::strip_spell_auras(ctx, character_guid, &auras);
    crate::spell::recompute_sheet(ctx, character_guid);

    granted.extend(passives);
    crate::spell::spellbook::forget_spells(ctx, character_guid, &granted);

    let mut entity = crate::helpers::live_entity(ctx, character_guid)?;
    let old_money = entity.money;
    entity.money -= cost;
    let entity = entity.update_unshown(ctx);
    crate::native::book::talent_reset(ctx, &entity, old_money);
    // Player::ResetTalents removes the pet after unlearning pet-affecting passives.
    crate::creatures::pet::dismiss_with_reagent_refund(ctx, character_guid);
    crate::native::member_stats::talents_changed(ctx, character_guid);
    Ok(outcome)
}

pub(crate) fn seed_talents(ctx: &ReducerContext) {
    const TALENT_DURATION_MS: u32 = u32::MAX;

    let talent = |talent_id: u32,
                  name: &str,
                  tree_id: u8,
                  tier: u8,
                  column: u8,
                  max_rank: u8,
                  spell_id: u32,
                  required_talent_id: u32,
                  required_points_in_tree: u32,
                  grant_spell_id: u32| {
        if ctx.db.game_talent().talent_id().find(talent_id).is_none() {
            ctx.db.game_talent().insert(Talent {
                talent_id,
                name: name.to_string(),
                tree_id,
                tier,
                column,
                max_rank,
                spell_id,
                required_talent_id,
                required_points_in_tree,
                grant_spell_id,
                tab_id: 0,
                rank_spell_2: 0,
                rank_spell_3: 0,
                rank_spell_4: 0,
                rank_spell_5: 0,
                required_talent_rank: 0,
                required_spell_id: 0,
            });
        }
    };
    let talent_spell =
        |spell_id: u32, name: &str, kind: u8, per_rank: i32, p0: i32, p0_kind: u8| {
            if ctx.db.game_spell().spell_id().find(spell_id).is_none() {
                ctx.db.game_spell().insert(Spell {
                    duration_ms: TALENT_DURATION_MS,
                    school_mask: 1,
                    max_stacks: 1,
                    attributes: crate::spell::SPELL_ATTR_PASSIVE,
                    ..Spell::blank(spell_id, name)
                });
                ctx.db.game_spell_effect().insert(SpellEffect {
                    kind,
                    base_points: per_rank,
                    p0,
                    p0_kind,
                    ..SpellEffect::blank(spell_id, 0)
                });
            }
        };

    let ability_spell = |spell_id: u32,
                         name: &str,
                         power_type: u8,
                         cost: u32,
                         range_yd: u32,
                         cooldown_ms: u32,
                         duration_ms: u32,
                         is_negative: bool,
                         kind: u8,
                         amount: i32,
                         target: u8,
                         p0: i32,
                         p0_kind: u8| {
        if ctx.db.game_spell().spell_id().find(spell_id).is_none() {
            ctx.db.game_spell().insert(Spell {
                power_type,
                cost,
                cooldown_ms,
                range_yd,
                duration_ms,
                school_mask: 1,
                max_stacks: 1,
                is_negative,
                ..Spell::blank(spell_id, name)
            });
            ctx.db.game_spell_effect().insert(SpellEffect {
                kind,
                base_points: amount,
                target,
                p0,
                p0_kind,
                ..SpellEffect::blank(spell_id, 0)
            });
        }
    };

    talent(1, "Cruelty", 1, 0, 0, 5, 51000, 0, 0, 0);
    talent_spell(51000, "Cruelty", 0xA3, 100, 1, 5);

    talent(2, "Toughness", 2, 0, 0, 5, 51100, 0, 0, 0);
    talent_spell(51100, "Toughness", 0xA1, 240, 1, 2);

    talent(3, "Death Wish", 1, 0, 2, 1, 0, 0, 0, 51300);
    ability_spell(
        51300,
        "Death Wish",
        0,
        0,
        0,
        180000,
        30000,
        false,
        0xA3,
        50,
        0,
        0,
        5,
    );

    talent(4, "Deflection", 0, 0, 0, 5, 51200, 0, 0, 0);
    talent_spell(51200, "Deflection", 0xA3, 100, 6, 5);
    talent(5, "Shield Specialization", 2, 0, 1, 5, 51110, 0, 0, 0);
    talent_spell(51110, "Shield Specialization", 0xA3, 100, 8, 5);
    talent(6, "Anticipation", 2, 0, 2, 5, 51120, 0, 0, 0);
    talent_spell(51120, "Anticipation", 0xA3, 2, 9, 5);
    talent(7, "Defiance", 2, 0, 3, 3, 51130, 0, 0, 0);
    talent_spell(51130, "Defiance", 0xA3, 5, 10, 5);

    talent(8, "Mortal Strike", 0, 1, 0, 1, 0, 0, 5, 51210);
    ability_spell(
        51210,
        "Mortal Strike",
        1,
        30,
        5,
        6000,
        0,
        true,
        0x08,
        85,
        1,
        0,
        0,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_spell_picks_the_imported_per_rank_spell_or_falls_back_to_base() {
        assert_eq!(pick_rank_spell(1, 20257, 20258, 20259, 20260, 20261), 20257);
        assert_eq!(pick_rank_spell(5, 20257, 20258, 20259, 20260, 20261), 20261);
        assert_eq!(pick_rank_spell(1, 26573, 0, 0, 0, 0), 26573);
        assert_eq!(pick_rank_spell(3, 500, 0, 0, 0, 0), 500);
        assert_eq!(pick_rank_spell(0, 20257, 20258, 20259, 20260, 20261), 0);
    }

    #[test]
    fn points_available_is_level_minus_nine_minus_spent() {
        assert_eq!(talent_points_available(1, 0), 0);
        assert_eq!(talent_points_available(9, 0), 0);
        assert_eq!(talent_points_available(10, 0), 1);
        assert_eq!(talent_points_available(60, 0), 51);
        assert_eq!(talent_points_available(20, 5), 6);
        assert_eq!(talent_points_available(10, 5), 0);
        assert_eq!(talent_points_available(20, 30), 0);
    }

    #[test]
    fn validate_learn_gates_in_order() {
        let no_points = Err("no talent points available".to_string());
        let max_rank = Err("talent already at max rank".to_string());
        let tier_locked = Err("tier locked: not enough points spent in this tree".to_string());
        let no_prereq = Err("prerequisite talent not learned".to_string());

        assert_eq!(validate_learn(0, 5, 0, 0, 0, true, None), no_points);
        assert_eq!(validate_learn(5, 5, 10, 0, 0, true, None), max_rank);
        assert_eq!(validate_learn(0, 5, 10, 5, 10, true, None), tier_locked);
        assert_eq!(validate_learn(0, 5, 10, 0, 0, false, None), no_prereq);

        assert_eq!(validate_learn(5, 5, 0, 5, 10, false, None), no_points);
        assert_eq!(validate_learn(5, 5, 10, 5, 10, false, None), max_rank);
        assert_eq!(validate_learn(0, 5, 10, 5, 10, false, None), tier_locked);

        assert_eq!(validate_learn(0, 5, 10, 10, 10, true, None), Ok(1));
        assert_eq!(validate_learn(4, 5, 1, 0, 0, true, None), Ok(5));
    }

    #[test]
    fn requested_rank_is_zero_based_and_costs_only_the_difference() {
        let buy =
            |current, points, index| validate_learn(current, 5, points, 0, 0, true, Some(index));
        assert_eq!(buy(0, 1, 0), Ok(1));
        assert_eq!(buy(0, 3, 2), Ok(3));
        assert_eq!(buy(2, 3, 4), Ok(5));
        assert!(buy(2, 2, 4).is_err());
        for index in [0, 1, 5, u32::MAX] {
            assert!(buy(2, 10, index).is_err());
        }
        assert!(validate_learn(0, 3, 10, 0, 0, true, Some(3)).is_err());
    }

    #[test]
    fn talent_spells_count_without_rows_and_empty_slots_never_count() {
        let spells = [12282, 12663, 12664, 0, 0];
        let rank = highest_rank(0, spells, |id| id == 12663);
        assert_eq!(rank, 2);
        assert!(validate_learn(rank, 3, 3, 0, 0, true, Some(1)).is_err());
        assert_eq!(validate_learn(rank, 3, 1, 0, 0, true, Some(2)), Ok(3));
        assert_eq!(highest_rank(1, spells, |_| true), 3);
        assert_eq!(highest_rank(3, spells, |_| false), 3);
        assert!(!prereq_satisfied(124, rank, 2));
        assert!(prereq_satisfied(124, rank, 1));
        assert!(prereq_satisfied(0, 0, 0));
    }

    #[test]
    fn reset_quotes_decay_each_time_by_whole_months_with_a_conditional_floor() {
        let last = 100;
        let mut multiplier = 6;
        assert_eq!(quote_reset(&mut multiplier, last, last - 1), 300_000);
        assert_eq!(quote_reset(&mut multiplier, 0, u64::MAX), 300_000);
        assert_eq!(
            quote_reset(&mut multiplier, last, last + RESPEC_MONTH_SECS - 1),
            300_000
        );
        let now = last + 2 * RESPEC_MONTH_SECS;
        assert_eq!(quote_reset(&mut multiplier, last, now), 200_000);
        assert_eq!(quote_reset(&mut multiplier, last, now), 100_000);
        assert_eq!(quote_reset(&mut multiplier, last, u64::MAX), 100_000);
        multiplier = 1;
        assert_eq!(quote_reset(&mut multiplier, last, now), 10_000);
        assert_eq!(multiplier, 0);
    }

    #[test]
    fn reset_checks_spending_before_money_and_only_payment_advances_the_date() {
        let mut multiplier = 5;
        let mut last = 1;
        let now = last + RESPEC_MONTH_SECS;
        assert_eq!(
            reset_price(&mut multiplier, &mut last, now, false, 0),
            ResetOutcome::NothingSpent
        );
        assert_eq!((multiplier, last), (5, 1));
        assert_eq!(
            reset_price(&mut multiplier, &mut last, now, true, 199_999),
            ResetOutcome::NotEnoughMoney(200_000)
        );
        assert_eq!((multiplier, last), (4, 1));
        assert_eq!(
            reset_price(&mut multiplier, &mut last, now, true, 150_000),
            ResetOutcome::Paid(150_000)
        );
        assert_eq!((multiplier, last), (4, now));
        multiplier = u32::MAX;
        assert_eq!(
            reset_price(&mut multiplier, &mut last, now + 1, true, 500_000),
            ResetOutcome::Paid(500_000)
        );
        assert_eq!((multiplier, last), (10, now + 1));
    }

    #[test]
    fn respec_cost_escalates_then_caps() {
        assert_eq!(respec_cost_copper(0), 10_000);
        assert_eq!(respec_cost_copper(1), 50_000);
        assert_eq!(respec_cost_copper(2), 100_000);
        assert_eq!(respec_cost_copper(3), 150_000);
        assert_eq!(respec_cost_copper(4), 200_000);
        assert_eq!(respec_cost_copper(9), 450_000);
        assert_eq!(respec_cost_copper(10), 500_000);
        assert_eq!(respec_cost_copper(11), 500_000);
        assert_eq!(respec_cost_copper(1000), 500_000);
        assert_eq!(respec_cost_copper(u32::MAX), 500_000);
    }
}
