use spacetimedb::{log, table, ReducerContext, Table};

#[cfg(feature = "debug_reducers")]
use spacetimedb::reducer;

#[table(accessor = game_taunt_lock, name = "volatile_game_taunt_lock")]
pub struct TauntLock {
    #[primary_key]
    pub creature_guid: u64,
    pub forced_target_guid: u64,
    pub forced_until_ms: u64,
}

use crate::creatures::eventai::movement::returning_home;
use crate::spell::tables::{game_spell_threat, SpellThreat};
use crate::{
    game_melee_attack, game_spell, game_spell_effect, game_world_entity, Aura, WorldEntity,
};
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_MOD_COMBAT, COMBAT_TEMPORARY_THREAT, M_FEAR, M_POLY,
};

#[table(
    accessor = game_threat,
    name = "volatile_game_threat",
    public,
    index(accessor = by_creature, btree(columns = [creature_guid])),

    index(accessor = by_source, btree(columns = [source_guid]))
)]
pub struct ThreatEntry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub creature_guid: u64,
    pub source_guid: u64,
    pub threat: i64,
    #[default(0i64)]
    pub temporary_threat: i64,
    // Keep sub-point changes through chained percentages and ranking.
    #[default(0u32)]
    pub millionths: u32,
    // ThreatManager::iCurrentVictim belongs to a hostile reference. A temporary scripted
    // attack or a taunt Aura can change GetVictim without changing this reference.
    #[default(false)]
    pub current_victim: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScaleSelectedThreat {
    pub creature_guid: u64,
    pub source_guid: u64,
    pub percent: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScaleAllThreat {
    pub creature_guid: u64,
    pub percent: i32,
}

// vmangos Spell.cpp heal threat per point: a Paladin's direct heal draws half the usual.
const HEAL_THREAT_PER_POINT: f32 = 0.5;
const PALADIN_HEAL_THREAT_PER_POINT: f32 = 0.25;
const CLASS_PALADIN: u8 = 2;

/// Every effect index of a spell, for a target that all of its effects reach.
pub(crate) const EVERY_EFFECT: u8 = 0b111;

#[derive(Clone, Copy)]
pub(crate) enum HealDelivery {
    Direct,
    Periodic,
}

fn spell_threat(ctx: &ReducerContext, spell_id: u32) -> Option<SpellThreat> {
    let rows = ctx.db.game_spell_threat();
    let first = crate::spell::first_rank(ctx, spell_id);
    rank_threat(spell_id, first, rows.spell_id().find(spell_id), || {
        rows.spell_id().find(first)
    })
}

// vmangos SpellRankHelper refuses a later rank's own row that adds no flat threat.
fn rank_threat(
    spell_id: u32,
    first_rank: u32,
    own: Option<SpellThreat>,
    first_rank_row: impl FnOnce() -> Option<SpellThreat>,
) -> Option<SpellThreat> {
    match own {
        Some(row) if row.threat != 0 || first_rank == spell_id => Some(row),
        _ => first_rank_row(),
    }
}

fn threat_multiplier(ctx: &ReducerContext, spell_id: u32) -> f32 {
    if spell_id == 0 {
        return 1.0;
    }
    spell_threat(ctx, spell_id).map_or(1.0, |row| row.multiplier)
}

fn scaled_threat(amount: u32, multiplier: f32) -> f32 {
    amount as f32 * multiplier
}

// ThreatCalcHelper::CalcThreat applies spell modifiers before critical and school modifiers.
fn spell_threat_amount(
    ctx: &ReducerContext,
    caster: u64,
    spell_id: u32,
    base: f32,
    crit: bool,
) -> f32 {
    if spell_id == 0 {
        return school_threat(ctx, caster, 1, base);
    }
    let Some(spell) = ctx.db.game_spell().spell_id().find(spell_id) else {
        return school_threat(ctx, caster, 1, base);
    };
    let mut amount = crate::spell::modified_threat(ctx, caster, &spell, base);
    if crit {
        for aura in crate::spell::auras_on(ctx, caster).filter(|a| {
            a.eff_kind == lyracore_shared::spell::taxonomy::A_FLAG
                && a.eff_p1 == 183
                && a.eff_p0 & i32::from(spell.school_mask) != 0
        }) {
            amount *=
                (100.0 + crate::modifiers::stacked_amount(aura.amount, aura.stacks) as f32) / 100.0;
        }
    }
    school_threat(ctx, caster, spell.school_mask, amount)
}

pub(crate) fn add_hit_threat(
    ctx: &ReducerContext,
    creature: u64,
    caster: u64,
    spell_id: u32,
    damage: f32,
    crit: bool,
) {
    let base = damage * threat_multiplier(ctx, spell_id);
    let amount = spell_threat_amount(ctx, caster, spell_id, base, crit);
    add_parts(ctx, creature, caster, threat_share(amount, 1));
}

fn heal_threat_per_point(healer_class: u8, delivery: HealDelivery) -> f32 {
    match (delivery, healer_class) {
        (HealDelivery::Direct, CLASS_PALADIN) => PALADIN_HEAL_THREAT_PER_POINT,
        _ => HEAL_THREAT_PER_POINT,
    }
}

fn threat_share(threat: f32, creatures: usize) -> i128 {
    if creatures == 0 {
        return 0;
    }
    (f64::from(threat) * PARTS as f64 / creatures as f64).round() as i128
}

const PARTS: i128 = 1_000_000;

impl ThreatEntry {
    fn exact(&self) -> i128 {
        i128::from(self.threat) * PARTS + i128::from(self.millionths)
    }

    fn gain_parts(&mut self, amount: i128) {
        let total = self
            .exact()
            .saturating_add(amount)
            .clamp(0, i128::from(i64::MAX) * PARTS);
        self.threat = (total / PARTS) as i64;
        self.millionths = (total % PARTS) as u32;
    }

    fn reset_temporary(&mut self) {
        self.gain_parts(-i128::from(self.temporary_threat) * PARTS);
        self.temporary_threat = 0;
    }

    pub(crate) fn scale(&mut self, percent: i32) {
        let scaled = (self.exact().max(0) * (100 + i128::from(percent)).max(0) / 100)
            .min(i128::from(i64::MAX) * PARTS);
        self.threat = (scaled / PARTS) as i64;
        self.millionths = (scaled % PARTS) as u32;
    }
}

#[cfg(test)]
pub(crate) fn threat_after_percent_scale(current: i64, percent: i32) -> i64 {
    let mut row = ThreatEntry {
        id: 0,
        creature_guid: 1,
        source_guid: 2,
        threat: current,
        temporary_threat: 0,
        millionths: 0,
        current_victim: false,
    };
    row.scale(percent);
    row.threat
}

fn permits_threat(unit: &WorldEntity) -> bool {
    !unit.has_trait(lyracore_shared::constants::creature_traits::NO_THREAT_LIST)
}

fn forbids_threat(ctx: &ReducerContext, guid: u64) -> bool {
    crate::pass::unit(ctx, guid).is_some_and(|unit| !permits_threat(&unit))
}

pub(crate) fn add_threat(ctx: &ReducerContext, creature_guid: u64, source_guid: u64, amount: i64) {
    let factor = if amount == 0 {
        1.0
    } else {
        school_threat(ctx, source_guid, 1, 1.0)
    };
    let parts = if factor == 1.0 {
        i128::from(amount) * PARTS
    } else {
        threat_share(amount as f32 * factor, 1)
    };
    add_parts(ctx, creature_guid, source_guid, parts);
}

fn add_parts(ctx: &ReducerContext, creature_guid: u64, source_guid: u64, amount: i128) {
    if returning_home(ctx, creature_guid) || forbids_threat(ctx, creature_guid) {
        return;
    }
    if amount < 0 {
        log::warn!("add_threat: negative amount {amount} for creature {creature_guid} source {source_guid} (upstream bug?)");
        return;
    }
    // Unit::DealDamage sets the loot recipient. Healing, taunts and other
    // non-damaging sources can create threat without claiming the creature.
    credit_allowed_threat(ctx, creature_guid, source_guid, amount);
}

/// Charm release redirects aggression without awarding a Loot Tag.
pub(crate) fn add_charm_threat(
    ctx: &ReducerContext,
    creature_guid: u64,
    source_guid: u64,
    amount: u32,
) {
    if !returning_home(ctx, creature_guid) {
        let amount = school_threat(ctx, source_guid, 1, amount as f32) as i64;
        credit_threat(ctx, creature_guid, source_guid, amount);
    }
}

pub(crate) fn credit_threat(
    ctx: &ReducerContext,
    creature_guid: u64,
    source_guid: u64,
    amount: i64,
) {
    if !forbids_threat(ctx, creature_guid) {
        credit_allowed_threat(ctx, creature_guid, source_guid, i128::from(amount) * PARTS);
    }
}

fn credit_allowed_threat(ctx: &ReducerContext, creature_guid: u64, source_guid: u64, amount: i128) {
    let threats = ctx.db.game_threat();
    let mut row = threats
        .by_creature()
        .filter(&creature_guid)
        .find(|r| r.source_guid == source_guid)
        .unwrap_or_else(|| {
            // A first pull can establish the attack before it creates the hostile reference.
            let initial = ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(creature_guid)
                .is_some_and(|attack| attack.target_guid == source_guid)
                && !threats
                    .by_creature()
                    .filter(&creature_guid)
                    .any(|row| row.current_victim);
            ThreatEntry {
                id: 0,
                creature_guid,
                source_guid,
                threat: 0,
                temporary_threat: 0,
                millionths: 0,
                current_victim: initial,
            }
        });
    row.gain_parts(amount);
    if row.id == 0 {
        threats.insert(row);
    } else if amount != 0 {
        threats.id().update(row);
    }
    if amount >= 0 {
        list_owner_of(ctx, creature_guid, source_guid);
    }
}

/// vmangos `HostileReference::addThreat`: a nonnegative gain against a unit with an owner, such
/// as a pet, a guardian or a totem, puts that owner on the creature's threat list at zero threat
/// when the creature can target it. The owner can stay a target after its pet dies.
fn list_owner_of(ctx: &ReducerContext, creature_guid: u64, source_guid: u64) {
    let entities = ctx.db.game_world_entity();
    let Some(owner_guid) = entities
        .guid()
        .find(source_guid)
        .map(|source| source.owner_guid)
        .filter(|&owner| owner != 0 && owner != creature_guid && owner != source_guid)
    else {
        return;
    };
    let (Some(creature), Some(owner)) = (
        entities.guid().find(creature_guid),
        entities.guid().find(owner_guid),
    ) else {
        return;
    };
    if !owner_listable(
        &creature,
        &owner,
        crate::combat::flags_allow_harm(ctx, &creature, &owner),
        crate::spell::feigns_death(ctx, owner_guid),
    ) {
        return;
    }
    let threats = ctx.db.game_threat();
    if !threats
        .by_creature()
        .filter(&creature_guid)
        .any(|row| row.source_guid == owner_guid)
    {
        threats.insert(ThreatEntry {
            id: 0,
            creature_guid,
            source_guid: owner_guid,
            threat: 0,
            temporary_threat: 0,
            millionths: 0,
            current_victim: false,
        });
    }
}

/// vmangos `Unit::IsTargetableBy` and `ThreatManager::addThreat` for an owner: alive, on the
/// creature's map and Instance, not a Game Master, not feigning death and not refused by unit
/// flags.
fn owner_listable(
    creature: &WorldEntity,
    owner: &WorldEntity,
    flags_allow_harm: bool,
    feigns_death: bool,
) -> bool {
    flags_allow_harm
        && !owner.dead
        && !feigns_death
        && !(owner.is_player() && owner.godmode)
        && (owner.map_id, owner.instance_id) == (creature.map_id, creature.instance_id)
}

// Unit::ApplyTotalThreatModifier uses the first school in the mask. Debug stances
// without an explicit mask apply to all schools.
fn school_threat(ctx: &ReducerContext, source: u64, mask: u8, mut amount: f32) -> f32 {
    if amount == 0.0 || mask == 0 || lyracore_shared::guid::high(source) != 0 {
        return amount;
    }
    let school = i32::from(mask & mask.wrapping_neg());
    for aura in crate::spell::auras_on(ctx, source).filter(|a| {
        a.eff_kind == A_MOD_COMBAT
            && a.eff_p0 == i32::from(crate::spell::COMBAT_THREAT)
            && (a.eff_p1 == 0 || a.eff_p1 & school != 0)
    }) {
        let mut percent = aura.amount as f32 * f32::from(aura.stacks.max(1));
        if matches!(aura.spell_id, 26400 | 28862) {
            if let Some(unit) = crate::pass::unit(ctx, source) {
                percent += unit.level.saturating_sub(60) as f32
                    * if aura.spell_id == 26400 { 2.0 } else { 1.0 };
            }
        }
        amount *= (100.0 + percent).max(0.0) / 100.0;
    }
    amount
}

/// vmangos `Spell::EffectThreat`: a negative `amount` lowers the source's threat, to no less than
/// zero. Without `creates_entry` (SPELL_ATTR_EX_NO_THREAT) a source not yet on the creature's
/// threat list stays off it; otherwise even a negative amount puts it on.
pub(crate) fn add_effect_threat(
    ctx: &ReducerContext,
    creature_guid: u64,
    source_guid: u64,
    amount: f32,
    school: u8,
    creates_entry: bool,
) {
    if returning_home(ctx, creature_guid) {
        return;
    }
    let threats = ctx.db.game_threat();
    let held = threats
        .by_creature()
        .filter(&creature_guid)
        .find(|r| r.source_guid == source_guid);
    let parts = threat_share(school_threat(ctx, source_guid, school, amount), 1);
    match held {
        None if !creates_entry => {}
        Some(mut row) if parts < 0 => {
            row.gain_parts(parts);
            threats.id().update(row);
        }
        _ => add_parts(ctx, creature_guid, source_guid, parts.max(0)),
    }
}

// ThreatContainer removes the reference only below -100. At -100 it remains selectable.
fn scale_reference(ctx: &ReducerContext, mut row: ThreatEntry, percent: i32) {
    if percent < -100 {
        ctx.db.game_threat().id().delete(row.id);
    } else {
        row.scale(percent);
        ctx.db.game_threat().id().update(row);
    }
}

pub(crate) fn scale_selected_threat(ctx: &ReducerContext, operation: ScaleSelectedThreat) {
    if let Some(row) = ctx
        .db
        .game_threat()
        .by_creature()
        .filter(&operation.creature_guid)
        .find(|row| row.source_guid == operation.source_guid)
    {
        scale_reference(ctx, row, operation.percent);
    }
}

pub(crate) fn scale_all_threat(ctx: &ReducerContext, operation: ScaleAllThreat) {
    let rows: Vec<_> = ctx
        .db
        .game_threat()
        .by_creature()
        .filter(&operation.creature_guid)
        .collect();
    for row in rows {
        scale_reference(ctx, row, operation.percent);
    }
}

pub(crate) fn threat_of(ctx: &ReducerContext, creature_guid: u64, source_guid: u64) -> i64 {
    ctx.db
        .game_threat()
        .by_creature()
        .filter(&creature_guid)
        .find(|r| r.source_guid == source_guid)
        .map(|r| r.threat)
        .unwrap_or(0)
}

/// How many units `creature_guid` holds on its threat list.
pub(crate) fn threat_list_len(ctx: &ReducerContext, creature_guid: u64) -> usize {
    ctx.db
        .game_threat()
        .by_creature()
        .filter(&creature_guid)
        .count()
}

/// Orders `(source_guid, threat)` pairs highest threat first; the lower guid wins a tie.
pub(crate) fn rank_entries(mut rows: Vec<ThreatEntry>) -> Vec<(u64, i64)> {
    rows.sort_unstable_by_key(|row| (std::cmp::Reverse(row.exact()), row.source_guid));
    rows.into_iter()
        .map(|row| (row.source_guid, row.threat))
        .collect()
}

#[cfg(test)]
pub(crate) fn rank(mut sources: Vec<(u64, i64)>) -> Vec<(u64, i64)> {
    sources.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    sources
}

/// The creature's threat from living sources on its map and Instance, ranked.
pub(crate) fn ranked(ctx: &ReducerContext, creature_guid: u64) -> Vec<(u64, i64)> {
    let entities = ctx.db.game_world_entity();
    let Some(creature) = entities.guid().find(creature_guid) else {
        return Vec::new();
    };
    rank_entries(
        ctx.db
            .game_threat()
            .by_creature()
            .filter(&creature_guid)
            .filter(|row| {
                entities.guid().find(row.source_guid).is_some_and(|source| {
                    !source.dead
                        && (source.map_id, source.instance_id)
                            == (creature.map_id, creature.instance_id)
                })
            })
            .collect(),
    )
}

/// Where a threat source stands in victim selection, as vmangos `selectNextVictim` ranks it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SourceStanding {
    Free,
    LowPriority,
    Unattackable,
}

/// vmangos `IsValidAttackTarget`, `IsSecondaryThreatTarget` and immunity to the creature's melee.
/// It summons no Totems.
pub(crate) fn source_standing(
    ctx: &ReducerContext,
    creature: &WorldEntity,
    source: &WorldEntity,
) -> SourceStanding {
    // ThreatManager.cpp:308–320. A former taunter can still have
    // temporary threat after ceasing to be a valid target.
    if !valid_threat_target(ctx, creature, source) {
        SourceStanding::Unattackable
    } else if is_low_priority(ctx, source, creature.melee_school_mask()) {
        SourceStanding::LowPriority
    } else {
        SourceStanding::Free
    }
}

fn is_low_priority(ctx: &ReducerContext, source: &WorldEntity, melee: u8) -> bool {
    let spells = ctx.db.game_spell();
    crate::spell::template_immune_to_school(ctx, source, melee)
        || crate::spell::auras_on(ctx, source.guid).any(|aura| {
            crate::spell::aura_refuses_damage(ctx, &aura, melee)
                || spells.spell_id().find(aura.spell_id).is_some_and(|spell| {
                    makes_low_priority(
                        spell.spell_id,
                        spell.negative(),
                        spell.aura_interrupt,
                        aura.eff_kind,
                        aura.eff_p0,
                    )
                })
        })
}

// vmangos `IsTargetSecondaryThreatFocus`; confuse and pacify import as one control class, `M_POLY`,
// and a charm, which vmangos leaves out, has its own.
fn makes_low_priority(
    spell_id: u32,
    harmful: bool,
    aura_interrupt: u16,
    kind: u8,
    control: i32,
) -> bool {
    // SpellAuraHolder explicitly includes both Chromaggus Time Lapse spells.
    matches!(spell_id, 23310 | 23312)
        || (harmful
            && (crate::spell::breaks_on_damage(aura_interrupt)
                || (kind == A_CONTROL && matches!(control, M_FEAR | M_POLY))))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Contender {
    pub source_guid: u64,
    pub threat: i64,
    pub in_melee_reach: bool,
    pub standing: SourceStanding,
}

/// vmangos `selectNextVictim` compares higher-ranked challengers against the current
/// victim until the scan reaches and skips that victim. The second pass then has no
/// margin to beat, so its winner is simply the first attackable source.
pub(crate) fn select_victim(current: u64, ranked: &[Contender]) -> Option<u64> {
    select_in_area(current, ranked, |_| false)
}

fn select_in_area(
    current: u64,
    ranked: &[Contender],
    outside: impl Fn(u64) -> bool,
) -> Option<u64> {
    let mut current_threat = ranked
        .iter()
        .find(|c| c.source_guid == current && c.standing != SourceStanding::Unattackable)
        .map(|c| i128::from(c.threat));
    let mut fallback = None;
    for contender in ranked {
        // ThreatManager.cpp:308–315 aborts on the first visited entry out
        // of bounds, even if invalid. Unvisited lower entries have no say.
        if outside(contender.source_guid) {
            return None;
        }
        if contender.standing == SourceStanding::Unattackable {
            continue;
        }
        fallback.get_or_insert(contender.source_guid);
        if contender.standing == SourceStanding::LowPriority {
            if contender.source_guid == current {
                current_threat = None;
            }
            continue;
        }
        let Some(held) = current_threat else {
            return Some(contender.source_guid);
        };
        let threat = i128::from(contender.threat);
        if contender.source_guid == current || threat * 10 <= held * 11 {
            return Some(current);
        }
        if threat * 10 > held * 13 || contender.in_melee_reach {
            return Some(contender.source_guid);
        }
    }
    fallback
}

pub(crate) fn top_threat_target(ctx: &ReducerContext, creature_guid: u64) -> Option<u64> {
    ranked(ctx, creature_guid)
        .first()
        .map(|&(source, _)| source)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PartyThreatFacts {
    pub top_target_guid: Option<u64>,
    pub party_has_threat: bool,
}

pub(crate) fn party_threat_facts(
    ctx: &ReducerContext,
    creature_guid: u64,
    party_guids: &std::collections::BTreeSet<u64>,
    limit: usize,
) -> Result<PartyThreatFacts, ()> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(creature_guid)
        .ok_or(())?;
    let rows = ctx
        .db
        .game_threat()
        .by_creature()
        .filter(&creature_guid)
        .take(limit.saturating_add(1))
        .count();
    if rows > limit {
        return Err(());
    }
    let ranked = ranked(ctx, creature_guid);
    Ok(PartyThreatFacts {
        top_target_guid: ranked.first().map(|&(source, _)| source),
        party_has_threat: ranked
            .iter()
            .any(|(source, _)| party_guids.contains(source)),
    })
}

fn current_reference(ctx: &ReducerContext, creature: u64) -> Option<ThreatEntry> {
    ctx.db
        .game_threat()
        .by_creature()
        .filter(&creature)
        .find(|row| row.current_victim)
}

fn set_current_reference(ctx: &ReducerContext, creature: u64, selected: Option<u64>) {
    let threats = ctx.db.game_threat();
    let changed: Vec<_> = threats
        .by_creature()
        .filter(&creature)
        .filter(|row| row.current_victim != (Some(row.source_guid) == selected))
        .collect();
    for mut row in changed {
        row.current_victim = Some(row.source_guid) == selected;
        threats.id().update(row);
    }
}

/// ThreatManager::getHostileTarget remembers the selection even when the attack already
/// points there. A first selection keeps the pull victim in a tie.
pub(crate) fn select_current_victim(
    ctx: &ReducerContext,
    creature: u64,
    attacking: u64,
    ranked: &[Contender],
    outside: impl Fn(u64) -> bool,
) -> Option<u64> {
    let previous = current_reference(ctx, creature).map(|row| row.source_guid);
    let selected = select_in_area(previous.unwrap_or(attacking), ranked, outside);
    if previous != selected {
        set_current_reference(ctx, creature, selected);
    }
    selected
}

fn victim_threat(ctx: &ReducerContext, creature: u64, taunter: u64) -> Option<i64> {
    current_reference(ctx, creature)
        .filter(|row| row.source_guid != taunter)
        .map(|row| row.threat)
}

#[derive(Debug, PartialEq, Eq)]
enum Taunt {
    Redundant,
    NoReference,
    TakeAggro(i64),
}

fn taunt_action(attacking: Option<u64>, taunter: u64, current: Option<i64>) -> Taunt {
    if attacking == Some(taunter) {
        Taunt::Redundant
    } else {
        current.map_or(Taunt::NoReference, Taunt::TakeAggro)
    }
}

/// Effect 114 checks GetVictim for a redundant cast, then copies the threat manager's
/// current reference and selects the caster without requiring the usual 110/130% margin.
/// Returns true when the caster should receive SPELL_FAILED_DONT_REPORT.
pub(crate) fn taunt(ctx: &ReducerContext, creature_guid: u64, source_guid: u64) -> bool {
    let Some(creature) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(creature_guid)
        .filter(|unit| !unit.is_player())
    else {
        return false;
    };
    let attacking = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(creature_guid)
        .map(|attack| attack.target_guid);
    let current = current_reference(ctx, creature_guid).map(|row| row.threat);
    let target = match taunt_action(attacking, source_guid, current) {
        Taunt::Redundant => return true,
        Taunt::NoReference => return false,
        Taunt::TakeAggro(target) => target,
    };
    if !can_have_threat_list(ctx, &creature) || returning_home(ctx, creature_guid) {
        return false;
    }
    let current = threat_of(ctx, creature_guid, source_guid);
    add_effect_threat(
        ctx,
        creature_guid,
        source_guid,
        target.saturating_sub(current) as f32,
        1,
        true,
    );
    set_current_reference(ctx, creature_guid, Some(source_guid));
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(source_guid)
        .is_some_and(|source| valid_threat_target(ctx, &creature, &source))
    {
        crate::creatures::cycle::direct_attack(ctx, creature_guid, source_guid);
    }
    false
}

// Aura::HandleAuraModTotalThreat shares one temporary adjustment with Taunt.
// Only references that exist when the aura lands receive the adjustment.
fn temporary_threat(ctx: &ReducerContext, aura: &Aura, apply: bool) {
    let entities = ctx.db.game_world_entity();
    if !entities
        .guid()
        .find(aura.target_guid)
        .is_some_and(|t| t.is_player() && !t.dead)
        || !entities
            .guid()
            .find(aura.caster_guid)
            .is_some_and(|c| !c.dead)
    {
        return;
    }
    let threats = ctx.db.game_threat();
    for mut row in threats.by_source().filter(&aura.target_guid) {
        if apply {
            if row.temporary_threat != 0 {
                continue;
            }
            row.temporary_threat = i64::from(aura.amount) * i64::from(aura.stacks.max(1));
            row.gain_parts(i128::from(row.temporary_threat) * PARTS);
        } else if row.temporary_threat != 0 {
            row.reset_temporary();
        } else {
            continue;
        }
        threats.id().update(row);
    }
}

pub(crate) fn aura_changed(ctx: &ReducerContext, previous: Option<&Aura>, current: Option<&Aura>) {
    let temporary =
        |a: &&Aura| a.eff_kind == A_MOD_COMBAT && a.eff_p0 == i32::from(COMBAT_TEMPORARY_THREAT);
    let old = previous.filter(temporary);
    let new = current.filter(temporary);
    if old.map(|a| (a.amount, a.stacks)) != new.map(|a| (a.amount, a.stacks)) {
        if let Some(a) = old {
            temporary_threat(ctx, a, false);
        }
        if let Some(a) = new {
            temporary_threat(ctx, a, true);
        }
    }
    let taunt = |aura: Option<&Aura>| {
        aura.filter(|aura| crate::spell::is_taunt_aura(aura.eff_kind, aura.eff_p1))
            .cloned()
    };
    match (taunt(previous), taunt(current)) {
        (None, Some(landed)) => taunt_lands(ctx, &landed),
        (Some(held), Some(landed)) if held.expires_at != landed.expires_at => {
            taunt_lands(ctx, &landed)
        }
        (Some(ended), None) => taunt_ends(ctx, &ended),
        _ => {}
    }
}

fn taunt_lands(ctx: &ReducerContext, aura: &Aura) {
    let entities = ctx.db.game_world_entity();
    let Some(creature) = entities.guid().find(aura.target_guid) else {
        return;
    };
    let Some(taunter) = entities.guid().find(aura.caster_guid) else {
        return;
    };
    if !can_have_threat_list(ctx, &creature)
        || !valid_threat_target(ctx, &creature, &taunter)
        || returning_home(ctx, aura.target_guid)
    {
        return;
    }
    add_threat(ctx, aura.target_guid, aura.caster_guid, 0);
    if let Some(target) = victim_threat(ctx, aura.target_guid, aura.caster_guid) {
        let threats = ctx.db.game_threat();
        if let Some(mut row) = threats.by_creature().filter(&aura.target_guid).find(|r| {
            r.source_guid == aura.caster_guid && r.temporary_threat == 0 && r.threat < target
        }) {
            row.temporary_threat = target - row.threat;
            row.threat = target;
            threats.id().update(row);
        }
    }
    force_victim(ctx, aura.target_guid, aura.caster_guid, aura_end_ms(aura));
    // Unit.cpp:7443–7470 applies taunt threat even if fear or confusion
    // prevents the immediate AttackStart. Stun alone does not prevent it.
    if crate::spell::auras_on(ctx, creature.guid)
        .any(|a| crate::spell::flees_or_confuses(a.eff_kind, a.eff_p0, a.eff_p1))
        || crate::creatures::react_state(ctx, creature.guid)
            == crate::creatures::CreatureReactState::Passive
    {
        return;
    }
    match ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(creature.guid)
    {
        Some(row) if row.target_guid == taunter.guid => {}
        Some(_) => crate::creatures::cycle::direct_attack(ctx, creature.guid, taunter.guid),
        None => {
            crate::combat::resume_creature_engagement(ctx, creature.guid, taunter.guid);
        }
    }
}

/// vmangos `Unit::CanHaveThreatList`: a living creature that is no totem and that no Character owns
/// or charms and whose template permits a threat list.
pub(crate) fn can_have_threat_list(ctx: &ReducerContext, creature: &WorldEntity) -> bool {
    !creature.is_player()
        && permits_threat(creature)
        && !creature.dead
        && !creature.has_character_owner()
        && !crate::combat::is_totem(ctx, creature)
        && !crate::spell::charm::held(ctx, creature.guid)
            .is_some_and(|charm| lyracore_shared::guid::high(charm.charmer_guid) == 0)
}

fn taunt_ends(ctx: &ReducerContext, aura: &Aura) {
    let threats = ctx.db.game_threat();
    if let Some(mut row) = threats
        .by_creature()
        .filter(&aura.target_guid)
        .find(|r| r.source_guid == aura.caster_guid && r.temporary_threat != 0)
    {
        row.reset_temporary();
        threats.id().update(row);
    }
    let forced_onto_caster = ctx
        .db
        .game_taunt_lock()
        .creature_guid()
        .find(aura.target_guid)
        .is_some_and(|lock| lock.forced_target_guid == aura.caster_guid);
    if forced_onto_caster {
        next_taunter(ctx, aura.target_guid, crate::time::now_ms(ctx));
        crate::creatures::cycle::reselect_victim(ctx, aura.target_guid);
    }
}

// Unit::GetTauntTarget skips a now-invalid target even before its aura ends.
fn valid_threat_target(
    ctx: &ReducerContext,
    creature: &WorldEntity,
    taunter: &WorldEntity,
) -> bool {
    creature.guid != taunter.guid
        && !taunter.dead
        && taunter.health != 0
        && (taunter.map_id, taunter.instance_id) == (creature.map_id, creature.instance_id)
        && crate::combat::valid_attack_target(ctx, creature, taunter)
}

fn aura_end_ms(aura: &Aura) -> u64 {
    aura.expires_at.to_micros_since_unix_epoch().max(0) as u64 / 1000
}

fn force_victim(ctx: &ReducerContext, creature_guid: u64, taunter_guid: u64, until_ms: u64) {
    let locks = ctx.db.game_taunt_lock();
    let row = TauntLock {
        creature_guid,
        forced_target_guid: taunter_guid,
        forced_until_ms: until_ms,
    };
    if locks.creature_guid().find(creature_guid).is_some() {
        locks.creature_guid().update(row);
    } else {
        locks.insert(row);
    }
}

/// Forces the creature onto the caster of its latest taunt Aura that still holds a reachable
/// taunter, or ends the forced victim when none does.
fn next_taunter(ctx: &ReducerContext, creature_guid: u64, now_ms: u64) -> Option<u64> {
    let entities = ctx.db.game_world_entity();
    let latest = entities.guid().find(creature_guid).and_then(|creature| {
        crate::spell::auras_on(ctx, creature_guid)
            .filter(|aura| {
                crate::spell::is_taunt_aura(aura.eff_kind, aura.eff_p1)
                    && aura_end_ms(aura) > now_ms
                    && entities
                        .guid()
                        .find(aura.caster_guid)
                        .is_some_and(|taunter| valid_threat_target(ctx, &creature, &taunter))
            })
            .max_by_key(|aura| (aura.applied_at.to_micros_since_unix_epoch(), aura.id))
    });
    match latest {
        Some(aura) => {
            force_victim(ctx, creature_guid, aura.caster_guid, aura_end_ms(&aura));
            Some(aura.caster_guid)
        }
        None => {
            clear_taunt_lock(ctx, creature_guid);
            None
        }
    }
}

pub(crate) fn forced_target(ctx: &ReducerContext, creature_guid: u64, now_ms: u64) -> Option<u64> {
    let lock = ctx
        .db
        .game_taunt_lock()
        .creature_guid()
        .find(creature_guid)?;
    let entities = ctx.db.game_world_entity();
    let holds = now_ms < lock.forced_until_ms
        && entities.guid().find(creature_guid).is_some_and(|creature| {
            entities
                .guid()
                .find(lock.forced_target_guid)
                .is_some_and(|taunter| valid_threat_target(ctx, &creature, &taunter))
        });
    if holds {
        Some(lock.forced_target_guid)
    } else {
        next_taunter(ctx, creature_guid, now_ms)
    }
}

pub(crate) fn clear_taunt_lock(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_taunt_lock()
        .creature_guid()
        .delete(creature_guid);
}

/// A direct heal from no spell, such as a Runtime Script's.
pub(crate) fn add_heal_threat(
    ctx: &ReducerContext,
    healer_guid: u64,
    healed_guid: u64,
    effective_heal: u32,
) {
    add_spell_heal_threat(
        ctx,
        healer_guid,
        healed_guid,
        effective_heal,
        0,
        HealDelivery::Direct,
    );
}

pub(crate) fn add_spell_heal_threat(
    ctx: &ReducerContext,
    healer_guid: u64,
    healed_guid: u64,
    effective_heal: u32,
    spell_id: u32,
    delivery: HealDelivery,
) {
    if effective_heal == 0 {
        return;
    }
    let Some(healer) = ctx.db.game_world_entity().guid().find(healer_guid) else {
        return;
    };
    let threat = scaled_threat(
        effective_heal,
        heal_threat_per_point(healer.class(), delivery) * threat_multiplier(ctx, spell_id),
    );
    add_assist_threat(
        ctx,
        healer_guid,
        healed_guid,
        spell_threat_amount(ctx, healer_guid, spell_id, threat, false),
    );
}

fn periodic_power_threat(power: u8, gain: u32, multiplier: impl FnOnce() -> f32) -> f32 {
    use lyracore_shared::packing::power_type::{HAPPINESS, MANA};
    match power {
        MANA | HAPPINESS => 0.,
        _ => scaled_threat(gain, 0.5 * multiplier()),
    }
}

pub(crate) fn add_periodic_power_threat(
    ctx: &ReducerContext,
    caster: u64,
    target: u64,
    spell_id: u32,
    power: u8,
    gain: u32,
) {
    if gain == 0 {
        return;
    }
    let threat = periodic_power_threat(power, gain, || threat_multiplier(ctx, spell_id));
    if threat != 0. {
        add_assist_threat(
            ctx,
            caster,
            target,
            spell_threat_amount(ctx, caster, spell_id, threat, false),
        );
    }
}

/// vmangos `HostileRefManager::threatAssist`: the creatures fighting `helped_guid` share `threat`.
fn add_assist_threat(ctx: &ReducerContext, helper_guid: u64, helped_guid: u64, threat: f32) {
    let entities = ctx.db.game_world_entity();
    if !entities
        .guid()
        .find(helper_guid)
        .is_some_and(|helper| helper.is_player())
    {
        return;
    }
    let mut creatures: Vec<u64> = ctx
        .db
        .game_melee_attack()
        .by_target()
        .filter(&helped_guid)
        .map(|a| a.attacker_guid)
        .chain(
            ctx.db
                .game_threat()
                .by_source()
                .filter(&helped_guid)
                .map(|entry| entry.creature_guid),
        )
        .filter(|g| {
            entities
                .guid()
                .find(g)
                .is_some_and(|e| !e.is_player() && permits_threat(&e))
        })
        .collect();
    creatures.sort_unstable();
    creatures.dedup();
    let each = threat_share(threat, creatures.len());
    for creature in creatures {
        let share = if refuses_assist_threat(ctx, creature) {
            0
        } else {
            each
        };
        add_parts(ctx, creature, helper_guid, share);
    }
}

// vmangos SPELL_AURA_MOD_STUN, the source aura an A_CONTROL Aura keeps in the low byte of p1.
const SOURCE_AURA_MOD_STUN: i32 = 12;

/// vmangos `ThreatManager::addThreat` with `isAssistThreat`: a creature that is confused,
/// fleeing, banished, or stunned by a stun that breaks on damage takes a zero share.
fn refuses_assist_threat(ctx: &ReducerContext, creature_guid: u64) -> bool {
    let auras: Vec<Aura> = crate::spell::auras_on(ctx, creature_guid).collect();
    let spells = ctx.db.game_spell();
    crate::spell::isolated(ctx, creature_guid)
        || held_out_of_assist_threat(&auras, |spell_id| {
            spells
                .spell_id()
                .find(spell_id)
                .is_some_and(|spell| crate::spell::breaks_on_damage(spell.aura_interrupt))
        })
}

/// vmangos UNIT_STATE_CONFUSED or UNIT_STATE_FLEEING, or UNIT_STATE_STUNNED with
/// `HasBreakableByDamageAuraType(SPELL_AURA_MOD_STUN)`.
fn held_out_of_assist_threat(auras: &[Aura], breaks_on_damage: impl Fn(u32) -> bool) -> bool {
    crate::spell::fleeing_or_confused_by(auras)
        || auras.iter().any(|aura| {
            aura.eff_kind == A_CONTROL
                && aura.eff_p1 & 0xff == SOURCE_AURA_MOD_STUN
                && breaks_on_damage(aura.spell_id)
        })
}

/// vmangos `Spell::HandleThreatSpells`; `landed` pairs each target with its landed effect mask.
pub(crate) fn add_table_threat(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    landed: &[(u64, u8)],
) {
    let Some(row) = spell_threat(ctx, spell_id).filter(|row| row.threat != 0) else {
        return;
    };
    let Some(spell) = ctx.db.game_spell().spell_id().find(spell_id) else {
        return;
    };
    let effects: Vec<_> = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&spell_id)
        .collect();
    let harmful = effects
        .iter()
        .filter(|effect| crate::spell::effect_is_harmful(&spell, effect))
        .count();
    if harmful != 0 && harmful != effects.len() {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let amount = spell_threat_amount(ctx, caster_guid, spell_id, f32::from(row.threat), false);
    for &(target_guid, effect_mask) in landed {
        if (effect_mask & !row.inverse_effect_mask) == 0 {
            continue;
        }
        let Some(target) = entities.guid().find(target_guid).filter(|t| !t.dead) else {
            continue;
        };
        if harmful == 0 {
            add_assist_threat(ctx, caster_guid, target_guid, amount);
        } else if !target.is_player()
            && crate::loot::tag::controlling_character(ctx, caster_guid).is_some()
        {
            add_parts(ctx, target_guid, caster_guid, threat_share(amount, 1));
        }
    }
}

pub(crate) fn clear_for_unit(ctx: &ReducerContext, guid: u64) {
    clear_except(ctx, guid, &[]);
}

pub(crate) fn clear_except(ctx: &ReducerContext, guid: u64, guards: &[u64]) {
    let threats = ctx.db.game_threat();
    let stale: Vec<u64> = threats
        .by_creature()
        .filter(&guid)
        .chain(
            threats
                .by_source()
                .filter(&guid)
                .filter(|r| !guards.contains(&r.creature_guid)),
        )
        .map(|r| r.id)
        .collect();
    for id in stale {
        threats.id().delete(id);
    }
}

pub(crate) fn clear_all(ctx: &ReducerContext) {
    let threats = ctx.db.game_threat();
    let all: Vec<u64> = threats.iter().map(|r| r.id).collect();
    for id in all {
        threats.id().delete(id);
    }
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_add_threat(
    ctx: &ReducerContext,
    creature_guid: u64,
    source_guid: u64,
    amount: i64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    add_threat(ctx, creature_guid, source_guid, amount);
    Ok(())
}

pub(crate) fn engage_without_threat(ctx: &ReducerContext, creature_guid: u64, source_guid: u64) {
    if returning_home(ctx, creature_guid) {
        return;
    }
    let table = ctx.db.game_threat();
    if !forbids_threat(ctx, creature_guid)
        && !table
            .by_creature()
            .filter(&creature_guid)
            .any(|row| row.source_guid == source_guid)
    {
        table.insert(ThreatEntry {
            id: 0,
            creature_guid,
            source_guid,
            threat: 0,
            temporary_threat: 0,
            millionths: 0,
            current_victim: false,
        });
    }
    crate::combat::enter_combat_with(ctx, creature_guid, source_guid);
    crate::combat::enter_combat(ctx, source_guid);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contender(source_guid: u64, threat: i64, in_melee_reach: bool) -> Contender {
        Contender {
            source_guid,
            threat,
            in_melee_reach,
            standing: SourceStanding::Free,
        }
    }

    #[test]
    fn taunt_checks_the_attack_but_takes_aggro_from_the_current_threat_reference() {
        assert_eq!(taunt_action(Some(2), 2, Some(100)), Taunt::Redundant);
        assert_eq!(taunt_action(None, 2, None), Taunt::NoReference);
        let ranked = [contender(2, 109, true), contender(1, 100, true)];
        assert_eq!(select_victim(1, &ranked), Some(1));
        assert_eq!(taunt_action(Some(3), 2, Some(100)), Taunt::TakeAggro(100));
        // Once the taunter owns the reference the old victim cannot take it back in a tie.
        assert_eq!(
            select_victim(2, &[contender(1, 100, true), contender(2, 100, true)]),
            Some(2)
        );
    }

    #[test]
    fn a_contender_in_melee_reach_needs_more_than_110_percent() {
        let at = |threat| [contender(2, threat, true), contender(1, 100, true)];
        assert_eq!(select_victim(1, &at(110)), Some(1));
        assert_eq!(select_victim(1, &at(111)), Some(2));
    }

    #[test]
    fn a_contender_at_range_needs_more_than_130_percent() {
        let at = |threat| [contender(2, threat, false), contender(1, 100, true)];
        assert_eq!(select_victim(1, &at(130)), Some(1));
        assert_eq!(select_victim(1, &at(131)), Some(2));
    }

    #[test]
    fn a_lower_contender_in_melee_reach_takes_over_from_a_higher_one_at_range() {
        let ranked = [
            contender(3, 120, false),
            contender(2, 115, true),
            contender(1, 100, true),
        ];
        assert_eq!(select_victim(1, &ranked), Some(2));
        assert_eq!(select_in_area(1, &ranked, |guid| guid == 3), None);
        assert_eq!(select_in_area(1, &ranked, |guid| guid == 1), Some(2));

        let mut invalid = ranked;
        invalid[0].standing = SourceStanding::Unattackable;
        assert_eq!(select_in_area(1, &invalid, |guid| guid == 3), None);
        assert_eq!(select_victim(3, &invalid), Some(2));
        assert_eq!(select_victim(3, &invalid[..1]), None);
    }

    #[test]
    fn a_creature_without_a_victim_picks_the_top_contender() {
        let ranked = [contender(2, 5, false), contender(1, 4, true)];
        assert_eq!(select_victim(0, &ranked), Some(2));
        assert_eq!(select_victim(0, &[]), None);
    }

    #[test]
    fn a_victim_at_zero_threat_yields_to_any_contender_with_threat() {
        assert_eq!(
            select_victim(1, &[contender(2, 0, true), contender(1, 0, true)]),
            Some(1)
        );
        assert_eq!(
            select_victim(1, &[contender(2, 1, false), contender(1, 0, true)]),
            Some(2)
        );
    }

    #[test]
    fn a_victim_missing_from_the_ranking_yields_to_the_top_contender() {
        let ranked = [contender(2, 0, false), contender(3, 0, true)];
        assert_eq!(select_victim(1, &ranked), Some(2));
    }

    #[test]
    fn margins_survive_saturated_threat() {
        let ranked = [contender(2, i64::MAX, true), contender(1, i64::MAX, true)];
        assert_eq!(select_victim(1, &ranked), Some(1));
    }

    #[test]
    fn a_harmful_aura_that_fears_confuses_or_breaks_on_damage_makes_its_target_low_priority() {
        const BREAKS_ON_DAMAGE: u16 = 0x1;
        let stun = (A_CONTROL, lyracore_shared::spell::taxonomy::M_STUN);
        let fear = (A_CONTROL, M_FEAR);
        let confuse = (A_CONTROL, M_POLY);
        let low = |harmful, interrupt, (kind, control)| {
            makes_low_priority(0, harmful, interrupt, kind, control)
        };
        assert!(low(true, 0, fear), "fear");
        assert!(low(true, 0, confuse), "confuse");
        assert!(
            low(true, BREAKS_ON_DAMAGE, stun),
            "a stun that breaks on damage"
        );
        assert!(!low(true, 0, stun), "a stun that holds through damage");
        assert!(!low(false, BREAKS_ON_DAMAGE, fear), "a helpful aura");
    }

    #[test]
    fn both_time_lapse_spells_lower_priority_even_without_a_damage_interrupt() {
        use lyracore_shared::spell::taxonomy::M_STUN;

        for spell_id in [23310, 23312] {
            assert!(makes_low_priority(spell_id, true, 0, A_CONTROL, M_STUN));
        }
    }

    #[test]
    fn skipping_the_victim_drops_the_margin_for_later_sources_only() {
        let ranged = contender(2, 120, false);
        let victim = Contender {
            standing: SourceStanding::LowPriority,
            ..contender(1, 100, true)
        };
        assert_eq!(
            select_victim(1, &[ranged, victim, contender(3, 10, false)]),
            Some(3)
        );
        assert_eq!(select_victim(1, &[ranged, victim]), Some(2));
    }

    #[test]
    fn a_threat_multiplier_scales_damage_and_truncates() {
        // vmangos spell_threat: Revenge 2.25, Hamstring 1.25, Holy Nova 0.
        assert_eq!(scaled_threat(100, 2.25) as i64, 225);
        assert_eq!(scaled_threat(7, 1.25) as i64, 8);
        assert_eq!(scaled_threat(500, 0.0) as i64, 0);
        assert_eq!(scaled_threat(12345, 1.0) as i64, 12345);
    }

    fn threat_row(spell_id: u32, threat: u16) -> SpellThreat {
        SpellThreat {
            spell_id,
            threat,
            multiplier: 1.0,
            inverse_effect_mask: 0,
        }
    }

    fn chosen_rank(own: Option<SpellThreat>) -> Option<u32> {
        let (first, later) = (10, 11);
        let spell_id = own.as_ref().map_or(later, |row| row.spell_id);
        rank_threat(spell_id, first, own, || Some(threat_row(first, 45))).map(|row| row.spell_id)
    }

    #[test]
    fn a_later_rank_with_its_own_flat_threat_keeps_its_row() {
        assert_eq!(chosen_rank(Some(threat_row(11, 99))), Some(11));
    }

    #[test]
    fn a_later_rank_whose_own_row_has_no_flat_threat_takes_its_first_ranks_row() {
        assert_eq!(chosen_rank(Some(threat_row(11, 0))), Some(10));
        assert_eq!(chosen_rank(None), Some(10));
    }

    #[test]
    fn a_first_rank_keeps_its_own_row_without_flat_threat() {
        assert_eq!(chosen_rank(Some(threat_row(10, 0))), Some(10));
    }

    #[test]
    fn periodic_power_shares_only_the_effective_gain() {
        use lyracore_shared::packing::power_type::{HAPPINESS, MANA, RAGE};
        for (cur, total) in [(100, 15.), (995, 3.75), (1000, 0.)] {
            let gain = crate::spell::energized_value(cur, 1000, 20) - cur;
            assert_eq!(
                threat_share(periodic_power_threat(RAGE, gain, || 1.5), 3),
                threat_share(total, 3)
            );
            for power in [MANA, HAPPINESS] {
                assert_eq!(periodic_power_threat(power, gain, || unreachable!()), 0.);
            }
        }
    }

    #[test]
    fn a_paladins_direct_heal_draws_a_quarter_threat_a_point() {
        let warrior = 1;
        assert_eq!(
            heal_threat_per_point(CLASS_PALADIN, HealDelivery::Direct),
            0.25
        );
        assert_eq!(
            heal_threat_per_point(CLASS_PALADIN, HealDelivery::Periodic),
            0.5
        );
        assert_eq!(heal_threat_per_point(warrior, HealDelivery::Direct), 0.5);
    }

    fn control_aura(spell_id: u32, control: i32, source_aura: i32) -> Aura {
        Aura {
            id: 0,
            target_guid: 1,
            caster_guid: 2,
            spell_id,
            slot: 0,
            level: 60,
            flags: 0,
            applied_at: spacetimedb::Timestamp::UNIX_EPOCH,
            expires_at: spacetimedb::Timestamp::UNIX_EPOCH,
            effect_id: 0,
            eff_kind: A_CONTROL,
            amount: 0,
            eff_p0: control,
            eff_p0_kind: 0,
            eff_p1: source_aura,
            period_ms: 0,
            amount_remaining: 0,
            stacks: 1,
            next_tick_micros: 0,
            channel_target: 0,
            enters_combat: false,
            proc_flags: 0,
            proc_chance: 0,
            proc_ppm: 0.0,
            proc_ex: 0,
            proc_school_mask: 0,
            proc_family_name: 0,
            proc_family_flags: 0,
            proc_charges: 0,
            proc_icd_ms: 0,
            proc_ready_micros: 0,
            modifier_mask_high: 0,
        }
    }

    #[test]
    fn a_fleeing_confused_or_sapped_creature_takes_no_share_of_heal_threat() {
        use lyracore_shared::spell::taxonomy::M_STUN;
        const SAP: u32 = 6770;
        const HAMMER_OF_JUSTICE: u32 = 853;
        let breaks = |spell_id| spell_id == SAP;
        let held = |aura: Aura| held_out_of_assist_threat(&[aura], breaks);
        // vmangos aura 7 (fear), 5 (confuse) and 12 (stun) as A_CONTROL keeps them in p1.
        assert!(held(control_aura(5782, M_FEAR, 7)), "fear");
        assert!(held(control_aura(118, M_POLY, 5)), "polymorph");
        assert!(
            held(control_aura(SAP, M_POLY, 12)),
            "a stun that breaks on damage"
        );
        assert!(
            !held(control_aura(HAMMER_OF_JUSTICE, M_STUN, 12)),
            "a stun that holds through damage"
        );
        assert!(!held(control_aura(1, M_POLY, 0)), "pacify");
        assert!(!held_out_of_assist_threat(&[], breaks));
    }

    #[test]
    fn no_threat_list_excludes_a_creature_from_direct_and_shared_threat() {
        let mut unit = WorldEntity::blank(42, 0, 0, [0.; 4]);
        assert!(permits_threat(&unit));
        unit.traits |= lyracore_shared::constants::creature_traits::NO_THREAT_LIST;
        assert!(!permits_threat(&unit));
    }

    #[test]
    fn a_pets_owner_joins_the_threat_list_only_when_the_creature_can_target_it() {
        let creature = crate::helpers::tests::entity(1, 0, 0, 0, 0);
        let owner = crate::helpers::tests::entity(2, 0, 0, 0, 0);
        assert!(owner_listable(&creature, &owner, true, false));
        assert!(
            !owner_listable(&creature, &owner, false, false),
            "unit flags"
        );
        assert!(
            !owner_listable(&creature, &owner, true, true),
            "feigning death"
        );
        let dead = WorldEntity {
            dead: true,
            ..crate::helpers::tests::entity(2, 0, 0, 0, 0)
        };
        assert!(!owner_listable(&creature, &dead, true, false), "dead");
        let elsewhere = WorldEntity {
            instance_id: 7,
            ..crate::helpers::tests::entity(2, 0, 0, 0, 0)
        };
        assert!(
            !owner_listable(&creature, &elsewhere, true, false),
            "another Instance"
        );
    }

    #[test]
    fn repeated_one_point_heals_accumulate_fractional_threat() {
        let mut row = ThreatEntry {
            id: 0,
            creature_guid: 1,
            source_guid: 2,
            threat: 0,
            temporary_threat: 0,
            millionths: 0,
            current_victim: false,
        };
        let point = heal_threat_per_point(1, HealDelivery::Direct);
        row.gain_parts(threat_share(point, 1));
        assert_eq!((row.threat, row.millionths), (0, 500_000));
        row.gain_parts(threat_share(point, 1));
        assert_eq!((row.threat, row.millionths), (1, 0));
        assert_eq!(threat_share(50.0, 4), 12 * PARTS + PARTS / 2);
        assert_eq!(threat_share(50.0, 0), 0);
        assert_eq!(threat_share(0.0, 3), 0);
    }

    #[test]
    fn feint_reduction_subtracts_and_floors_at_zero() {
        let mut row = ThreatEntry {
            id: 0,
            creature_guid: 1,
            source_guid: 2,
            threat: 100,
            millionths: 500_000,
            temporary_threat: 0,
            current_victim: false,
        };
        row.gain_parts(-30 * PARTS);
        assert_eq!((row.threat, row.millionths), (70, 500_000));
        row.gain_parts(-71 * PARTS);
        assert_eq!(row.exact(), 0);
    }

    #[test]
    fn threat_scaling_preserves_fractions_for_ranking_and_the_next_command() {
        let mut row = ThreatEntry {
            id: 1,
            creature_guid: 2,
            source_guid: 3,
            threat: 5,
            temporary_threat: 0,
            millionths: 0,
            current_victim: false,
        };
        row.scale(-50);
        assert_eq!((row.threat, row.millionths), (2, 500_000));
        row.scale(100);
        assert_eq!((row.threat, row.millionths), (5, 0));
        row.scale(-100);
        assert_eq!(row.exact(), 0);
        let larger = ThreatEntry {
            source_guid: 9,
            millionths: 1,
            ..row
        };
        assert_eq!(rank_entries(vec![row, larger]), [(9, 0), (3, 0)]);
    }

    #[test]
    fn percent_scales_use_fixed_point_rounding_and_keep_zero() {
        assert_eq!(threat_after_percent_scale(5, 50), 7);
        assert_eq!(threat_after_percent_scale(5, -50), 2);
        assert_eq!(threat_after_percent_scale(5, -100), 0);
        assert_eq!(threat_after_percent_scale(i64::MAX, 100), i64::MAX);
    }
}
