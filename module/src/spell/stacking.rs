use spacetimedb::{log, table, ReducerContext, Table};

use crate::game_world_entity;
use lyracore_shared::spell::taxonomy::{M_CHARM, SPELL_FAMILY_ROGUE};

use super::*;
use crate::{game_aura, game_spell, game_spell_chain, game_spell_effect, Aura, Spell, SpellEffect};

#[table(accessor = game_spell_group, index(accessor = by_group, btree(columns = [group_id])), index(accessor = by_spell, btree(columns = [spell_id])))]
pub struct SpellGroup {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub group_id: u32,
    pub spell_id: u32,
    #[default(0)]
    pub power_rank: u32,
}

#[table(accessor = game_spell_group_rule)]
pub struct SpellGroupRule {
    #[primary_key]
    pub group_id: u32,
    pub rule: u8,
    // Rank numbers from different spell chains do not measure comparable strength.
    #[default(true)]
    pub rank_is_comparable: bool,
}

pub(crate) const RULE_STACKS: u8 = 0;
pub(crate) const RULE_EXCLUSIVE: u8 = 1;
pub(crate) const RULE_EXCLUSIVE_PER_CASTER: u8 = 2;
pub(crate) const RULE_EXCLUSIVE_STRONGER: u8 = 3;

// A hit starts the window even if stacking refuses the holder. Active auras keep it open.
#[table(
    accessor = game_dr_state,
    name = "volatile_game_dr_state",
    index(accessor = by_target, btree(columns = [target_guid])),
)]
pub struct DrState {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub target_guid: u64,
    pub category: u8,
    pub level: u8,
    pub window_expires_micros: i64,
}

#[table(
    accessor = game_dr_aura,
    name = "volatile_game_dr_aura",
    index(accessor = by_state, btree(columns = [state_id])),
)]
struct DrAura {
    #[primary_key]
    aura_id: u64,
    state_id: u64,
}

crate::outside_table_catalog!(game_dr_aura);

// Keep the original persisted category numbers stable.
pub(crate) const DR_CAT_STUN: u8 = 1;
pub(crate) const DR_CAT_FEAR: u8 = 2;
pub(crate) const DR_CAT_ROOT: u8 = 4;
pub(crate) const DR_CAT_POLY: u8 = 6;
pub(crate) const DR_CAT_CHARM: u8 = 7;
const DR_TRIGGER_STUN: u8 = 8;
const DR_KIDNEY_SHOT: u8 = 9;
const DR_TRIGGER_ROOT: u8 = 10;
const DR_WARLOCK_FEAR: u8 = 11;
const DR_SLEEP: u8 = 12;
const DR_SILENCE: u8 = 13;
const DR_DISARM: u8 = 14;
const DR_FREEZE: u8 = 15;
const DR_KNOCKOUT: u8 = 16;
const DR_BANISH: u8 = 17;
const DR_HORROR: u8 = 18;

// The 15-second window starts when crowd control ends.
pub(crate) const DR_WINDOW_MICROS: i64 = 15_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AuraSummary {
    pub aura_id: u64,
    pub caster_guid: u64,
    pub strength: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupRule {
    Stacks,
    Exclusive,
    ExclusivePerCaster,
    ExclusiveStronger,
}

pub(crate) fn group_rule_from_u8(rule: u8) -> GroupRule {
    match rule {
        RULE_STACKS => GroupRule::Stacks,
        RULE_EXCLUSIVE => GroupRule::Exclusive,
        RULE_EXCLUSIVE_PER_CASTER => GroupRule::ExclusivePerCaster,
        RULE_EXCLUSIVE_STRONGER => GroupRule::ExclusiveStronger,
        _ => GroupRule::Stacks,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DrWindow {
    pub level: u8,
    pub window_expires_micros: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ApplyDecision {
    Apply {
        duration_scale_bp: u32,
        evict: Vec<u64>,
    },
    Refuse {
        reason: &'static str,
    },
}

pub(crate) fn resolve_group_conflict(
    caster_guid: u64,
    strength: i32,
    rule: GroupRule,
    existing: &[AuraSummary],
) -> ApplyDecision {
    match rule {
        GroupRule::Stacks => ApplyDecision::Apply {
            duration_scale_bp: 10_000,
            evict: Vec::new(),
        },
        GroupRule::Exclusive => ApplyDecision::Apply {
            duration_scale_bp: 10_000,
            evict: existing.iter().map(|a| a.aura_id).collect(),
        },
        GroupRule::ExclusivePerCaster => ApplyDecision::Apply {
            duration_scale_bp: 10_000,
            evict: existing
                .iter()
                .filter(|a| a.caster_guid == caster_guid)
                .map(|a| a.aura_id)
                .collect(),
        },
        GroupRule::ExclusiveStronger => {
            if let Some(strongest) = existing.iter().map(|a| a.strength).max() {
                if strongest > strength {
                    return ApplyDecision::Refuse { reason: "weaker" };
                }
            }
            ApplyDecision::Apply {
                duration_scale_bp: 10_000,
                evict: existing.iter().map(|a| a.aura_id).collect(),
            }
        }
    }
}

pub(crate) fn group_strength_satisfied(strength: i32, existing: &[AuraSummary]) -> bool {
    existing.iter().any(|aura| aura.strength >= strength)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuffGroupStatus {
    NoGroup,
    Missing,
    Satisfied,
    Unavailable,
}

pub(crate) fn buff_group_status(
    ctx: &ReducerContext,
    spell_id: u32,
    caster_level: u8,
    auras: &[Aura],
    family_limit: usize,
) -> BuffGroupStatus {
    let groups = ctx.db.game_spell_group();
    let memberships: Vec<_> = groups.by_spell().filter(&spell_id).take(2).collect();
    let [membership] = memberships.as_slice() else {
        return if memberships.is_empty() {
            BuffGroupStatus::NoGroup
        } else {
            BuffGroupStatus::Unavailable
        };
    };
    let group_id = membership.group_id;
    let Some(rule) = ctx.db.game_spell_group_rule().group_id().find(group_id) else {
        return BuffGroupStatus::Unavailable;
    };
    if group_rule_from_u8(rule.rule) != GroupRule::ExclusiveStronger {
        return BuffGroupStatus::Missing;
    }
    let Some(header) = ctx.db.game_spell().spell_id().find(spell_id) else {
        return BuffGroupStatus::Unavailable;
    };
    let effects: Vec<_> = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&spell_id)
        .take(4)
        .collect();
    if effects.len() > 3 {
        return BuffGroupStatus::Unavailable;
    }
    let aura_effects: Vec<_> = effects
        .into_iter()
        .filter(|effect| effect.kind & KIND_AURA_BIT != 0)
        .collect();
    if aura_effects.is_empty() {
        return BuffGroupStatus::Unavailable;
    }
    let incoming = if membership.power_rank > 0 {
        membership.power_rank.min(i32::MAX as u32) as i32
    } else {
        aura_effects
            .into_iter()
            .map(|effect| {
                compute_group_strength(
                    rule.rank_is_comparable,
                    rank_of(ctx, spell_id),
                    effect_amount(
                        effect.base_points,
                        effect.die_sides,
                        effect.per_level,
                        header.effect_level_delta(u32::from(caster_level)),
                        0,
                    )
                    .saturating_abs(),
                )
            })
            .max()
            .unwrap_or(0)
    };
    let family_rows: Vec<_> = groups
        .by_group()
        .filter(&group_id)
        .take(family_limit.saturating_add(1))
        .collect();
    if family_rows.len() > family_limit {
        return BuffGroupStatus::Unavailable;
    }
    let family: std::collections::BTreeMap<_, _> = family_rows
        .into_iter()
        .map(|row| (row.spell_id, row.power_rank))
        .collect();
    let existing: Vec<_> = auras
        .iter()
        .filter(|aura| family.contains_key(&aura.spell_id))
        .map(|aura| AuraSummary {
            aura_id: aura.id,
            caster_guid: aura.caster_guid,
            strength: if membership.power_rank > 0 {
                family[&aura.spell_id].min(i32::MAX as u32) as i32
            } else {
                stacked_group_strength(
                    rule.rank_is_comparable,
                    rank_of(ctx, aura.spell_id),
                    aura.amount,
                    aura.stacks,
                )
            },
        })
        .collect();
    if group_strength_satisfied(incoming, &existing) {
        BuffGroupStatus::Satisfied
    } else {
        BuffGroupStatus::Missing
    }
}

#[cfg(test)]
fn resolve_dr(prior: Option<DrWindow>, now_micros: i64) -> ApplyDecision {
    match dr_scale_bp(dr_pre_level(prior, now_micros)) {
        Some(bp) => ApplyDecision::Apply {
            duration_scale_bp: bp,
            evict: Vec::new(),
        },
        None => ApplyDecision::Refuse { reason: "immune" },
    }
}

pub(crate) fn dr_pre_level(prior: Option<DrWindow>, now_micros: i64) -> u8 {
    match prior {
        Some(w) if now_micros <= w.window_expires_micros => w.level,
        _ => 0,
    }
}

// Only the first hit starts a timer. A refused hit cannot extend an existing window.
fn dr_bump(prior: Option<DrWindow>, now_micros: i64) -> DrWindow {
    let current = prior.filter(|row| now_micros <= row.window_expires_micros);
    DrWindow {
        level: current.map_or(1, |row| row.level.saturating_add(1).min(3)),
        window_expires_micros: current.map_or_else(
            || dr_window_expires(now_micros),
            |row| row.window_expires_micros,
        ),
    }
}

pub(crate) fn dr_window_expires(control_ends_micros: i64) -> i64 {
    control_ends_micros.saturating_add(DR_WINDOW_MICROS)
}

pub(crate) fn dr_scaled_duration_ms(duration_ms: u32, duration_scale_bp: u32) -> u32 {
    ((duration_ms as u64) * (duration_scale_bp as u64) / 10_000) as u32
}

pub(crate) fn dr_scale_bp(pre_level: u8) -> Option<u32> {
    match pre_level {
        0 => Some(10_000),
        1 => Some(5_000),
        2 => Some(2_500),
        _ => None,
    }
}

pub(crate) fn compute_strength(rank: u8, magnitude: i32) -> i32 {
    (rank as i32) * 100_000 + magnitude.clamp(0, 99_999)
}

pub(crate) fn compute_group_strength(rank_is_comparable: bool, rank: u8, magnitude: i32) -> i32 {
    compute_strength(if rank_is_comparable { rank } else { 0 }, magnitude)
}

fn stacked_group_strength(rank_is_comparable: bool, rank: u8, amount: i32, stacks: u8) -> i32 {
    compute_group_strength(
        rank_is_comparable,
        rank,
        amount
            .saturating_abs()
            .saturating_mul(i32::from(stacks.max(1))),
    )
}

pub(crate) fn rank_of(ctx: &ReducerContext, spell_id: u32) -> u8 {
    ctx.db
        .game_spell_chain()
        .spell_id()
        .find(spell_id)
        .map(|c| c.rank)
        .unwrap_or(0)
}

/// SpellEntry::GetDiminishingReturnsGroup, including its priority over the whole spell.
/// The raw DBC mechanics and the compact A_CONTROL parameters use different numbering.
pub(super) fn dr_category(
    hdr: &Spell,
    effects: &[SpellEffect],
    aura_triggered: bool,
) -> Option<u8> {
    let flags = hdr.family_flags;
    match hdr.family_name {
        SPELL_FAMILY_ROGUE if flags & (1 << 21) != 0 => return Some(DR_KIDNEY_SHOT),
        SPELL_FAMILY_ROGUE if flags & (1 << 24) != 0 => return None, // Blind
        9 if flags & (1 << 3) != 0 => return Some(DR_FREEZE),        // Freezing Trap
        5 if hdr.spell_id == 6358 => return Some(DR_WARLOCK_FEAR),   // Seduction
        5 if flags & (1 << 31) != 0 => return (hdr.mechanic == 5).then_some(DR_WARLOCK_FEAR),
        4 if flags & (1 << 1) != 0 => return None, // Hamstring is duration-limited only.
        11 if flags & (1 << 31) != 0 => return Some(DR_CAT_ROOT), // Frost Shock
        3 if hdr.visual_id == 4325 => return None, // Ice Block
        0 if matches!(hdr.spell_id, 12355 | 18093) => return Some(DR_TRIGGER_STUN),
        _ => {}
    }
    if matches!(hdr.spell_id, 7922 | 20253 | 20614 | 20615) {
        return Some(DR_CAT_STUN); // Charge and Intercept
    }
    let bit = |mechanic: u8| 1u32.checked_shl(u32::from(mechanic)).unwrap_or(0);
    let mut mask = bit(hdr.mechanic);
    for effect in effects {
        mask |= bit(effect.effect_mechanic);
    }
    // Authored fixtures can supply only the normalized control mechanic.
    if mask == 1 {
        for effect in effects {
            if effect.kind == A_CONTROL && effect.p0_kind == P_MECHANIC {
                mask |= bit(match effect.p0 {
                    M_STUN => 12,
                    M_ROOT => 7,
                    M_FEAR => 5,
                    M_POLY => 17,
                    M_CHARM => 1,
                    _ => 0,
                });
            }
        }
    }
    [
        (
            12,
            if aura_triggered {
                DR_TRIGGER_STUN
            } else {
                DR_CAT_STUN
            },
        ),
        (10, DR_SLEEP),
        (17, DR_CAT_POLY),
        (
            7,
            if aura_triggered {
                DR_TRIGGER_ROOT
            } else {
                DR_CAT_ROOT
            },
        ),
        (5, DR_CAT_FEAR),
        (1, DR_CAT_CHARM),
        (9, DR_SILENCE),
        (3, DR_DISARM),
        (13, DR_FREEZE),
        (14, DR_KNOCKOUT),
        (30, DR_KNOCKOUT),
        (18, DR_BANISH),
        (24, DR_HORROR),
    ]
    .into_iter()
    .find_map(|(mechanic, category)| (mask & bit(mechanic) != 0).then_some(category))
}

fn all_targets(category: u8) -> bool {
    matches!(category, DR_CAT_STUN | DR_TRIGGER_STUN | DR_KIDNEY_SHOT)
}

/// vmangos `Unit::ApplyDiminishingToDuration`: a caster friendly to the target never shortens;
/// stuns, a `DRTYPE_ALL` group, shorten for any other caster, and the `DRTYPE_PLAYER` groups only
/// for a Character or its pet. The level counts up for every caster.
pub(crate) fn shortens_for(
    ctx: &ReducerContext,
    category: u8,
    caster_guid: u64,
    target_guid: u64,
) -> bool {
    let entities = ctx.db.game_world_entity();
    let (Some(caster), Some(target)) = (
        entities.guid().find(caster_guid),
        entities.guid().find(target_guid),
    ) else {
        return false;
    };
    if matches!(
        crate::combat::relation(ctx, &caster, &target),
        crate::combat::Relation::Friendly | crate::combat::Relation::SelfUnit
    ) {
        return false;
    }
    all_targets(category) || like_a_character(&caster)
}

/// vmangos `WorldObject::IsLikePlayer`: a Character, or a Character's pet.
fn like_a_character(unit: &crate::WorldEntity) -> bool {
    unit.is_player() || crate::creatures::pet_power::is_character_pet(unit)
}

pub(crate) fn apply_group_conflict(
    ctx: &ReducerContext,
    spell_id: u32,
    caster_guid: u64,
    target_guid: u64,
    incoming_rank: u8,
    incoming_magnitude: i32,
) -> bool {
    let groups = ctx.db.game_spell_group();
    let mut memberships: Vec<_> = groups.by_spell().filter(&spell_id).collect();
    // Source groups carry an explicit order. Resolve them before the seed
    // groups, whose inferred magnitude is only a fallback for unlisted pairs.
    memberships.sort_by_key(|row| (row.power_rank == 0, row.group_id));
    let auras = ctx.db.game_aura();
    let mut evictions = std::collections::BTreeSet::new();
    // Resolve every group before removing any aura.
    for membership in memberships {
        let group_id = membership.group_id;
        let (rule, rank_is_comparable) = ctx
            .db
            .game_spell_group_rule()
            .group_id()
            .find(group_id)
            .map_or((GroupRule::Stacks, true), |rule| {
                (group_rule_from_u8(rule.rule), rule.rank_is_comparable)
            });
        if rule == GroupRule::Stacks {
            continue;
        }
        let member_ranks: std::collections::BTreeMap<_, _> = groups
            .by_group()
            .filter(&group_id)
            .map(|group| (group.spell_id, group.power_rank))
            .collect();
        let source_rank = membership.power_rank;
        let members = auras
            .by_target()
            .filter(&target_guid)
            // Earlier effects of the same cast must not conflict with its later effects.
            .filter(|aura| aura.spell_id != spell_id && member_ranks.contains_key(&aura.spell_id))
            .filter(|aura| source_rank > 0 || !evictions.contains(&aura.id))
            .map(|aura| AuraSummary {
                aura_id: aura.id,
                caster_guid: aura.caster_guid,
                strength: if source_rank > 0 {
                    member_ranks[&aura.spell_id].min(i32::MAX as u32) as i32
                } else {
                    stacked_group_strength(
                        rank_is_comparable,
                        rank_of(ctx, aura.spell_id),
                        aura.amount,
                        aura.stacks,
                    )
                },
            })
            .collect::<Vec<_>>();
        let strength = if source_rank > 0 {
            source_rank.min(i32::MAX as u32) as i32
        } else {
            compute_group_strength(rank_is_comparable, incoming_rank, incoming_magnitude)
        };
        match resolve_group_conflict(caster_guid, strength, rule, &members) {
            ApplyDecision::Refuse { reason } => {
                log::info!("stacking group {group_id}: spell {spell_id} onto {target_guid} refused ({reason})");
                return false;
            }
            ApplyDecision::Apply { evict, .. } => evictions.extend(evict),
        }
    }
    let shed = evictions
        .into_iter()
        .filter_map(|id| auras.id().find(id))
        .collect();
    crate::spell::shed_auras(ctx, shed);
    true
}

/// Effects are dispatched in effect order. Remember the pre-hit scale for each unit.
pub(crate) struct DrHits {
    category: Option<u8>,
    hits: std::collections::BTreeMap<u64, DrHit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DrHit {
    state_id: u64,
    scale: Option<u32>,
}

impl DrHits {
    pub(crate) fn new(hdr: &Spell, effects: &[SpellEffect], aura_triggered: bool) -> Self {
        Self {
            category: dr_category(hdr, effects, aura_triggered),
            hits: Default::default(),
        }
    }

    pub(crate) fn on_aura(
        &mut self,
        ctx: &ReducerContext,
        caster: u64,
        target: u64,
    ) -> Option<DrHit> {
        let category = self.category?;
        if !all_targets(category) && !ctx.db.game_world_entity().guid().find(target)?.is_player() {
            return None;
        }
        Some(self.once(target, || {
            let now = crate::time::now(ctx).to_micros_since_unix_epoch();
            let table = ctx.db.game_dr_state();
            let existing = table
                .by_target()
                .filter(&target)
                .find(|row| row.category == category);
            let prior = existing.as_ref().map(|row| DrWindow {
                level: row.level,
                window_expires_micros: row.window_expires_micros,
            });
            let scale = if shortens_for(ctx, category, caster, target) {
                dr_scale_bp(dr_pre_level(prior, now))
            } else {
                Some(10_000)
            };
            let bumped = dr_bump(prior, now);
            let state_id = if let Some(mut row) = existing {
                row.level = bumped.level;
                row.window_expires_micros = bumped.window_expires_micros;
                table.id().update(row).id
            } else {
                table
                    .insert(DrState {
                        id: 0,
                        target_guid: target,
                        category,
                        level: bumped.level,
                        window_expires_micros: bumped.window_expires_micros,
                    })
                    .id
            };
            DrHit { state_id, scale }
        }))
    }

    fn once(&mut self, target: u64, hit: impl FnOnce() -> DrHit) -> DrHit {
        *self.hits.entry(target).or_insert_with(hit)
    }
}

impl DrHit {
    pub(crate) fn duration(self, ms: u32) -> Option<u32> {
        if ms == 0 || ms == u32::MAX {
            return Some(ms);
        }
        self.scale
            .map(|scale| dr_scaled_duration_ms(ms, scale))
            .filter(|&duration| duration != 0)
    }

    pub(crate) fn placed(self, ctx: &ReducerContext, aura_id: u64) {
        let links = ctx.db.game_dr_aura();
        if let Some(link) = links.aura_id().find(aura_id) {
            if link.state_id == self.state_id {
                return;
            }
            dr_window_on_removal(ctx, aura_id);
        }
        links.insert(DrAura {
            aura_id,
            state_id: self.state_id,
        });
        let table = ctx.db.game_dr_state();
        if let Some(mut row) = table.id().find(self.state_id) {
            row.window_expires_micros = i64::MAX;
            table.id().update(row);
        }
    }
}

/// Unit::ApplyDiminishingAura starts the reset timer when the last holder leaves.
pub(crate) fn dr_window_on_removal(ctx: &ReducerContext, aura_id: u64) {
    let links = ctx.db.game_dr_aura();
    let Some(link) = links.aura_id().find(aura_id) else {
        return;
    };
    links.aura_id().delete(aura_id);
    if links.by_state().filter(&link.state_id).next().is_some() {
        return;
    }
    let table = ctx.db.game_dr_state();
    if let Some(mut row) = table.id().find(link.state_id) {
        row.window_expires_micros =
            dr_window_expires(crate::time::now(ctx).to_micros_since_unix_epoch());
        table.id().update(row);
    }
}

pub(crate) fn sweep_dr_state(ctx: &ReducerContext) {
    let now_micros = crate::time::now(ctx).to_micros_since_unix_epoch();
    let table = ctx.db.game_dr_state();
    let stale: Vec<u64> = table
        .iter()
        .filter(|r| r.window_expires_micros < now_micros)
        .map(|r| r.id)
        .collect();
    for id in stale {
        table.id().delete(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fortitude_rank_beats_lower_rank_any_caster_exclusive_stronger() {
        let rank1_b = AuraSummary {
            aura_id: 42,
            caster_guid: 200,
            strength: compute_strength(1, 20),
        };
        assert_eq!(
            resolve_group_conflict(
                100,
                compute_strength(2, 34),
                GroupRule::ExclusiveStronger,
                &[rank1_b],
            ),
            ApplyDecision::Apply {
                duration_scale_bp: 10_000,
                evict: vec![42]
            }
        );

        let rank2_b = AuraSummary {
            aura_id: 43,
            caster_guid: 200,
            strength: compute_strength(2, 34),
        };
        assert_eq!(
            resolve_group_conflict(
                100,
                compute_strength(1, 20),
                GroupRule::ExclusiveStronger,
                &[rank2_b],
            ),
            ApplyDecision::Refuse { reason: "weaker" }
        );
    }

    #[test]
    fn blessings_are_exclusive_per_caster_not_across_casters() {
        let might_a = AuraSummary {
            aura_id: 1,
            caster_guid: 500,
            strength: 0,
        };
        assert_eq!(
            resolve_group_conflict(500, 0, GroupRule::ExclusivePerCaster, &[might_a]),
            ApplyDecision::Apply {
                duration_scale_bp: 10_000,
                evict: vec![1]
            }
        );
        assert_eq!(
            resolve_group_conflict(600, 0, GroupRule::ExclusivePerCaster, &[might_a]),
            ApplyDecision::Apply {
                duration_scale_bp: 10_000,
                evict: vec![]
            }
        );
    }

    #[test]
    fn armor_debuff_strength_folds_sunders_active_stack_count() {
        const EXPOSE_5_COMBO: i32 = 2050;
        let armor_strength =
            |rank, amount, stacks| stacked_group_strength(false, rank, amount, stacks);

        let sunder_1_stack = AuraSummary {
            aura_id: 8,
            caster_guid: 2,
            strength: armor_strength(5, -450, 1),
        };
        assert_eq!(sunder_1_stack.strength, 450);
        assert_eq!(
            resolve_group_conflict(
                1,
                armor_strength(5, -EXPOSE_5_COMBO, 1),
                GroupRule::ExclusiveStronger,
                &[sunder_1_stack],
            ),
            ApplyDecision::Apply {
                duration_scale_bp: 10_000,
                evict: vec![8]
            }
        );

        let sunder_5_stack = AuraSummary {
            aura_id: 8,
            caster_guid: 2,
            strength: armor_strength(5, -450, 5),
        };
        assert_eq!(sunder_5_stack.strength, 2250);
        assert_eq!(
            resolve_group_conflict(
                1,
                armor_strength(5, -EXPOSE_5_COMBO, 1),
                GroupRule::ExclusiveStronger,
                &[sunder_5_stack],
            ),
            ApplyDecision::Refuse { reason: "weaker" }
        );

        let expose_existing = AuraSummary {
            aura_id: 7,
            caster_guid: 1,
            strength: armor_strength(5, -EXPOSE_5_COMBO, 1),
        };
        assert_eq!(
            resolve_group_conflict(
                2,
                armor_strength(5, -450, 1),
                GroupRule::ExclusiveStronger,
                &[expose_existing],
            ),
            ApplyDecision::Refuse { reason: "weaker" }
        );
    }

    #[test]
    fn fortitude_family_replaces_and_refuses_by_magnitude() {
        const PW_FORT_R5: i32 = 43;
        const PW_FORT_R6: i32 = 54;
        let rank5 = AuraSummary {
            aura_id: 42,
            caster_guid: 200,
            strength: compute_group_strength(false, 5, PW_FORT_R5),
        };
        assert_eq!(
            resolve_group_conflict(
                100,
                compute_group_strength(false, 6, PW_FORT_R6),
                GroupRule::ExclusiveStronger,
                &[rank5],
            ),
            ApplyDecision::Apply {
                duration_scale_bp: 10_000,
                evict: vec![42]
            }
        );

        let rank6 = AuraSummary {
            aura_id: 43,
            caster_guid: 200,
            strength: compute_group_strength(false, 6, PW_FORT_R6),
        };
        assert_eq!(
            resolve_group_conflict(
                100,
                compute_group_strength(false, 5, PW_FORT_R5),
                GroupRule::ExclusiveStronger,
                &[rank6],
            ),
            ApplyDecision::Refuse { reason: "weaker" }
        );

        assert_eq!(
            resolve_group_conflict(
                100,
                compute_group_strength(false, 2, PW_FORT_R6),
                GroupRule::ExclusiveStronger,
                &[rank6],
            ),
            ApplyDecision::Apply {
                duration_scale_bp: 10_000,
                evict: vec![43]
            }
        );
    }

    #[test]
    fn stacks_rule_is_a_full_duration_noop() {
        let other = AuraSummary {
            aura_id: 99,
            caster_guid: 1,
            strength: 1_000_000,
        };
        assert_eq!(
            resolve_group_conflict(2, 0, GroupRule::Stacks, &[other]),
            ApplyDecision::Apply {
                duration_scale_bp: 10_000,
                evict: vec![]
            }
        );
    }

    #[test]
    #[allow(clippy::erasing_op)]
    fn poly_dr_timeline_matches_the_verbatim_vector() {
        const SECOND: i64 = 1_000_000;

        let t0 = 0 * SECOND;
        let decision0 = resolve_dr(None, t0);
        assert_eq!(
            decision0,
            ApplyDecision::Apply {
                duration_scale_bp: 10_000,
                evict: vec![]
            }
        );
        assert_eq!(dr_pre_level(None, t0), 0);

        let row_after_removal_1 = DrWindow {
            level: 1,
            window_expires_micros: 25 * SECOND,
        };

        let t12 = 12 * SECOND;
        let decision12 = resolve_dr(Some(row_after_removal_1), t12);
        assert_eq!(
            decision12,
            ApplyDecision::Apply {
                duration_scale_bp: 5_000,
                evict: vec![]
            }
        );
        assert_eq!(dr_pre_level(Some(row_after_removal_1), t12), 1);
        let row_after_apply_2 = DrWindow {
            level: 2,
            window_expires_micros: 32 * SECOND,
        };

        let t16 = 16 * SECOND;
        let decision16 = resolve_dr(Some(row_after_apply_2), t16);
        assert_eq!(
            decision16,
            ApplyDecision::Apply {
                duration_scale_bp: 2_500,
                evict: vec![]
            }
        );
        assert_eq!(dr_pre_level(Some(row_after_apply_2), t16), 2);
        let row_after_removal_3 = DrWindow {
            level: 3,
            window_expires_micros: dr_window_expires(18 * SECOND + SECOND / 2),
        };
        assert_eq!(row_after_removal_3.window_expires_micros, 33_500_000);

        let t20 = 20 * SECOND;
        let decision20 = resolve_dr(Some(row_after_removal_3), t20);
        assert_eq!(decision20, ApplyDecision::Refuse { reason: "immune" });
        assert_eq!(dr_pre_level(Some(row_after_removal_3), t20), 3);

        let t40_1 = 40 * SECOND + SECOND / 10;
        let decision40 = resolve_dr(Some(row_after_removal_3), t40_1);
        assert_eq!(
            decision40,
            ApplyDecision::Apply {
                duration_scale_bp: 10_000,
                evict: vec![]
            }
        );
        assert_eq!(dr_pre_level(Some(row_after_removal_3), t40_1), 0);
    }

    struct DrProbe {
        row: Option<DrWindow>,
    }

    impl DrProbe {
        fn apply(&mut self, now: i64, base_ms: u32) -> Option<i64> {
            match resolve_dr(self.row, now) {
                ApplyDecision::Refuse { reason } => {
                    assert_eq!(reason, "immune");
                    None
                }
                ApplyDecision::Apply {
                    duration_scale_bp,
                    evict,
                } => {
                    assert!(evict.is_empty(), "a DR decision never evicts another aura");
                    let expires =
                        now + i64::from(dr_scaled_duration_ms(base_ms, duration_scale_bp)) * 1_000;
                    self.row = Some(DrWindow {
                        window_expires_micros: i64::MAX,
                        ..dr_bump(self.row, now)
                    });
                    Some(expires)
                }
            }
        }

        fn remove(&mut self, at: i64) {
            let row = self
                .row
                .as_mut()
                .expect("a removed CC aura always has a DR row");
            row.window_expires_micros = dr_window_expires(at);
        }
    }

    #[test]
    fn player_target_dr_timeline_end_to_end_on_a_twenty_second_control() {
        const S: i64 = 1_000_000;
        const POLY_MS: u32 = 20_000;
        let mut probe = DrProbe { row: None };

        let expiry_1 = probe
            .apply(0, POLY_MS)
            .expect("a fresh target is never immune");
        assert_eq!(expiry_1, 20 * S);
        let row_1 = probe.row.expect("a successful application persists a row");
        assert_eq!(row_1.level, 1);
        assert_eq!(row_1.window_expires_micros, i64::MAX);

        let expiry_2 = probe.apply(3 * S, POLY_MS).expect("level 1 still applies");
        assert_eq!(expiry_2, 13 * S);
        let row_2 = probe.row.expect("row persists");
        assert_eq!(row_2.level, 2);
        assert_eq!(row_2.window_expires_micros, i64::MAX);

        let provisional = row_2.window_expires_micros;
        probe.remove(5 * S);
        let row_3 = probe.row.expect("row persists");
        assert_eq!(row_3.window_expires_micros, 20 * S);
        assert!(row_3.window_expires_micros < provisional);
        assert_eq!(row_3.level, 2);

        let expiry_3 = probe.apply(8 * S, POLY_MS).expect("level 2 still applies");
        assert_eq!(expiry_3, 13 * S);
        assert_eq!(probe.row.expect("row persists").level, 3);

        let before_immune = probe.row;
        assert_eq!(probe.apply(10 * S, POLY_MS), None);
        assert_eq!(probe.row, before_immune);

        let removed_at = 13 * S + S / 5;
        assert!(removed_at >= expiry_3);
        probe.remove(removed_at);
        let row_4 = probe.row.expect("row persists");
        assert_eq!(row_4.window_expires_micros, 28_200_000);
        assert_eq!(row_4.level, 3);

        assert_eq!(probe.apply(row_4.window_expires_micros, POLY_MS), None);

        let restart = row_4.window_expires_micros + 1;
        let expiry_4 = probe
            .apply(restart, POLY_MS)
            .expect("a lapsed window is a fresh target");
        assert_eq!(expiry_4 - restart, 20 * S);
        assert_eq!(probe.row.expect("row persists").level, 1);
    }

    #[test]
    fn all_three_stun_groups_also_diminish_on_creatures_and_pets() {
        for category in [DR_CAT_STUN, DR_KIDNEY_SHOT, DR_TRIGGER_STUN] {
            assert!(all_targets(category));
        }
        for category in [DR_CAT_ROOT, DR_TRIGGER_ROOT, DR_CAT_FEAR, DR_CAT_POLY] {
            assert!(!all_targets(category));
        }
    }

    #[test]
    fn a_refused_holder_advances_the_level_without_extending_the_timer() {
        let first = dr_bump(None, 0);
        assert_eq!(first.level, 1);
        assert_eq!(first.window_expires_micros, DR_WINDOW_MICROS);
        let second = dr_bump(Some(first), DR_WINDOW_MICROS);
        assert_eq!(second.level, 2);
        assert_eq!(second.window_expires_micros, first.window_expires_micros);
        assert_eq!(dr_bump(Some(second), DR_WINDOW_MICROS + 1).level, 1);
    }

    #[test]
    fn dr_scale_ladder_and_window_lapse_reset() {
        assert_eq!(dr_scale_bp(0), Some(10_000));
        assert_eq!(dr_scale_bp(1), Some(5_000));
        assert_eq!(dr_scale_bp(2), Some(2_500));
        assert_eq!(dr_scale_bp(3), None);
        assert_eq!(dr_scale_bp(4), None);
        assert_eq!(dr_pre_level(None, 0), 0);
        assert_eq!(dr_pre_level(None, 1_000_000_000), 0);
        let w = DrWindow {
            level: 2,
            window_expires_micros: 100,
        };
        assert_eq!(dr_pre_level(Some(w), 100), 2);
        assert_eq!(dr_pre_level(Some(w), 101), 0);
    }

    #[test]
    fn raw_mechanics_take_priority_over_normalized_control_parameters() {
        let spell = Spell::blank(1, "Control");
        let mut effect = SpellEffect::blank(1, 0);
        effect.kind = A_CONTROL;
        effect.p0_kind = P_MECHANIC;
        effect.p0 = M_STUN;
        for (mechanic, group) in [
            (0, DR_CAT_STUN),
            (10, DR_SLEEP),
            (17, DR_CAT_POLY),
            (7, DR_CAT_ROOT),
            (5, DR_CAT_FEAR),
            (1, DR_CAT_CHARM),
            (9, DR_SILENCE),
            (3, DR_DISARM),
            (13, DR_FREEZE),
            (14, DR_KNOCKOUT),
            (30, DR_KNOCKOUT),
            (18, DR_BANISH),
            (24, DR_HORROR),
        ] {
            effect.effect_mechanic = mechanic;
            assert_eq!(
                dr_category(&spell, std::slice::from_ref(&effect), false),
                Some(group)
            );
        }
    }

    #[test]
    fn aura_procs_split_roots_and_stuns_except_for_explicit_spell_groups() {
        let mut spell = Spell::blank(1, "Control");
        spell.mechanic = 7;
        assert_eq!(dr_category(&spell, &[], false), Some(DR_CAT_ROOT));
        assert_eq!(dr_category(&spell, &[], true), Some(DR_TRIGGER_ROOT));
        spell.mechanic = 12;
        assert_eq!(dr_category(&spell, &[], false), Some(DR_CAT_STUN));
        assert_eq!(dr_category(&spell, &[], true), Some(DR_TRIGGER_STUN));
        for id in [7922, 20253, 20614, 20615] {
            spell.spell_id = id;
            assert_eq!(dr_category(&spell, &[], true), Some(DR_CAT_STUN));
        }
        for id in [12355, 18093] {
            spell.spell_id = id;
            assert_eq!(dr_category(&spell, &[], false), Some(DR_TRIGGER_STUN));
        }
    }

    #[test]
    fn family_overrides_separate_kidney_shot_and_share_fear_and_seduction() {
        for (id, family, flags, mechanic, expected) in [
            (1833, SPELL_FAMILY_ROGUE, 0, 12, Some(DR_CAT_STUN)),
            (408, SPELL_FAMILY_ROGUE, 1 << 21, 12, Some(DR_KIDNEY_SHOT)),
            (2094, SPELL_FAMILY_ROGUE, 1 << 24, 14, None),
            (5782, 5, 1 << 31, 5, Some(DR_WARLOCK_FEAR)),
            (6358, 5, 0, 1, Some(DR_WARLOCK_FEAR)),
            (5484, 5, 0, 5, Some(DR_CAT_FEAR)),
            (8056, 11, 1 << 31, 11, Some(DR_CAT_ROOT)),
            (3355, 9, 1 << 3, 0, Some(DR_FREEZE)),
        ] {
            let mut spell = Spell::blank(id, "Family override");
            spell.family_name = family;
            spell.family_flags = flags;
            spell.mechanic = mechanic;
            assert_eq!(dr_category(&spell, &[], false), expected, "spell {id}");
        }
    }

    #[test]
    fn mixed_effects_share_one_pre_hit_scale_per_target_even_after_refusal() {
        let mut spell = Spell::blank(1, "Mixed control");
        spell.mechanic = 7;
        let mut stun = SpellEffect::blank(1, 1);
        stun.effect_mechanic = 12;
        let mut hits = DrHits::new(&spell, &[SpellEffect::blank(1, 0), stun], true);
        assert_eq!(hits.category, Some(DR_TRIGGER_STUN));
        let first = hits.once(10, || DrHit {
            state_id: 1,
            scale: Some(5_000),
        });
        assert_eq!(first.duration(8000), Some(4000));
        assert_eq!(first.duration(1), None);
        let other = hits.once(20, || DrHit {
            state_id: 2,
            scale: None,
        });
        assert_eq!(other.duration(8000), None);
        assert_eq!(other.duration(u32::MAX), Some(u32::MAX));
        assert_eq!(hits.once(10, || panic!("double increment")), first);
        assert_eq!(hits.once(20, || panic!("immune hit retried")), other);
    }

    #[test]
    fn compute_strength_ranks_first_then_magnitude() {
        assert!(compute_strength(2, 1) > compute_strength(1, 99_999));
        assert!(compute_strength(0, 200) > compute_strength(0, 100));
        assert_eq!(compute_strength(0, -50), 0);
    }

    #[test]
    fn heterogeneous_groups_ignore_unrelated_spell_chain_ranks() {
        assert!(compute_group_strength(false, 1, 2_050) > compute_group_strength(false, 5, 450));
        assert!(compute_group_strength(true, 2, 1) > compute_group_strength(true, 1, 99_999));
    }

    #[test]
    fn group_rule_decode_and_safe_fallback() {
        assert_eq!(group_rule_from_u8(RULE_STACKS), GroupRule::Stacks);
        assert_eq!(group_rule_from_u8(RULE_EXCLUSIVE), GroupRule::Exclusive);
        assert_eq!(
            group_rule_from_u8(RULE_EXCLUSIVE_PER_CASTER),
            GroupRule::ExclusivePerCaster
        );
        assert_eq!(
            group_rule_from_u8(RULE_EXCLUSIVE_STRONGER),
            GroupRule::ExclusiveStronger
        );
        assert_eq!(group_rule_from_u8(255), GroupRule::Stacks);
    }
}
