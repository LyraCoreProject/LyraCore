//! vmangos `AreaAura::Update` for party and pet area Auras: see docs/schema.md#area-auras.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use lyracore_shared::spell::taxonomy::{CAST_FLAG_AREA_AURA, CAST_FLAG_PET_AREA_AURA};
use spacetimedb::{table, ReducerContext, Table};

use crate::combat::reach::bounding_radius;
use crate::creatures::tick::AwakeCells;
use crate::spell::cast::{aura_points, place_aura, AuraPlacement};
use crate::spell::tables::{game_ground_area_schedule, SPELL_ATTR_EX3_ONLY_ON_PLAYER};
use crate::spell::SPELL_ATTR_PASSIVE;
use crate::{
    game_aura, game_spell, game_spell_chain, game_spell_effect, game_world_entity, Aura, Spell,
    SpellEffect, WorldEntity,
};

#[table(accessor = game_area_aura_source)]
pub struct AreaAuraSource {
    #[primary_key]
    pub aura_id: u64,
}

#[table(
    accessor = game_area_aura_copy,
    index(accessor = by_source, btree(columns = [source_aura_id]))
)]
pub struct AreaAuraCopy {
    #[primary_key]
    pub aura_id: u64,
    pub source_aura_id: u64,
}

crate::outside_table_catalog!(game_area_aura_source, game_area_aura_copy);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Party,
    Pet,
}

fn reach_of(spell: &Spell) -> Option<Reach> {
    if spell.cast_flags & CAST_FLAG_PET_AREA_AURA != 0 {
        Some(Reach::Pet)
    } else if spell.cast_flags & CAST_FLAG_AREA_AURA != 0 {
        Some(Reach::Party)
    } else {
        None
    }
}

/// SpellEntry::GetSpellSpecific classifies Paladin party effects as SPELL_AURA.
pub(crate) fn paladin_aura(spell: &Spell) -> bool {
    const SPELL_FAMILY_PALADIN: u8 = 10;
    spell.family_name == SPELL_FAMILY_PALADIN && reach_of(spell) == Some(Reach::Party)
}

/// vmangos gives a totem's own party Aura `SPELL_AURA_NONE`: it holds the Aura with no amount.
pub(crate) fn own_points(
    ctx: &ReducerContext,
    spell: &Spell,
    caster_guid: u64,
    target_guid: u64,
    points: i32,
) -> i32 {
    if caster_guid == target_guid && holds_inert(ctx, spell, caster_guid) {
        0
    } else {
        points
    }
}

fn holds_inert(ctx: &ReducerContext, spell: &Spell, caster_guid: u64) -> bool {
    reach_of(spell) == Some(Reach::Party)
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(caster_guid)
            .is_some_and(|caster| crate::combat::is_totem(ctx, &caster))
}

/// Records a caster's own area Aura as a source; Aura inserts, refreshes and world entry call it.
pub(crate) fn record_source(ctx: &ReducerContext, aura: &Aura) {
    let source = aura.caster_guid == aura.target_guid
        && ctx
            .db
            .game_spell()
            .spell_id()
            .find(aura.spell_id)
            .as_ref()
            .and_then(reach_of)
            .is_some();
    let sources = ctx.db.game_area_aura_source();
    if source && sources.aura_id().find(aura.id).is_none() {
        sources.insert(AreaAuraSource { aura_id: aura.id });
        super::scheduler::arm_ground_area_tick(ctx);
    }
}

/// Forgets a deleted copy, and removes every copy of a deleted source.
pub(crate) fn deleted(ctx: &ReducerContext, aura: &Aura) {
    ctx.db.game_area_aura_copy().aura_id().delete(aura.id);
    if ctx.db.game_area_aura_source().aura_id().delete(aura.id) {
        crate::spell::shed_auras(ctx, copies_of(ctx, aura.id));
    }
}

// Spending the final Grounding charge on a party copy also ends its source.
// Deleting the source withdraws every other copy before the next cast settles.
pub(super) fn spend_magnet(ctx: &ReducerContext, mut aura: Aura) {
    match aura.proc_charges {
        0 => {}
        1 => {
            let source = ctx
                .db
                .game_area_aura_copy()
                .aura_id()
                .find(aura.id)
                .and_then(|copy| ctx.db.game_aura().id().find(copy.source_aura_id));
            super::shed_auras(ctx, vec![source.unwrap_or(aura)]);
        }
        _ => {
            aura.proc_charges -= 1;
            aura.update(ctx);
        }
    }
}

/// Whether an Aura is a copy that its source spread; a Character Transfer leaves copies behind.
pub(crate) fn is_copy(ctx: &ReducerContext, aura_id: u64) -> bool {
    ctx.db
        .game_area_aura_copy()
        .aura_id()
        .find(aura_id)
        .is_some()
}

/// Records the area Auras a unit holds of its own; every unit entering the world calls it.
pub(crate) fn entered_world(ctx: &ReducerContext, unit_guid: u64) {
    let held: Vec<Aura> = ctx
        .db
        .game_aura()
        .by_target()
        .filter(unit_guid)
        .filter(|aura| aura.caster_guid == unit_guid)
        .collect();
    for aura in &held {
        record_source(ctx, aura);
    }
}

/// Publish repair: records the area Auras placed before sources were recorded. Returns the count.
pub(crate) fn record_existing_sources(ctx: &ReducerContext) -> u64 {
    let before = ctx.db.game_area_aura_source().count();
    let held: Vec<Aura> = ctx
        .db
        .game_aura()
        .iter()
        .filter(|aura| aura.caster_guid == aura.target_guid)
        .collect();
    for aura in &held {
        record_source(ctx, aura);
    }
    ctx.db.game_area_aura_source().count() - before
}

/// Whether a pass has a source to follow, for an area Aura pass that stopped while all were asleep.
pub(super) fn any_awake(ctx: &ReducerContext, awake: impl Fn(&WorldEntity) -> bool) -> bool {
    if ctx.db.game_ground_area_schedule().count() != 0 {
        return false;
    }
    let auras = ctx.db.game_aura();
    let any_copies = ctx.db.game_area_aura_copy().count() != 0;
    ctx.db.game_area_aura_source().iter().any(|source| {
        auras
            .id()
            .find_shared(source.aura_id)
            .is_none_or(|source| awake_part(ctx, &source, &awake, any_copies).is_some())
    })
}

/// One vmangos `AreaAura::Update` pass over every source, then over copies whose source is gone.
/// Returns whether any source is awake.
pub(crate) fn spread(ctx: &ReducerContext) -> bool {
    let sources: Vec<u64> = ctx
        .db
        .game_area_aura_source()
        .iter()
        .map(|source| source.aura_id)
        .collect();
    let cells = std::cell::LazyCell::new(|| AwakeCells::read(ctx));
    let awake = |unit: &WorldEntity| cells.contains(ctx, unit);
    // Only a source's own turn can add its copies. An earlier turn can remove them.
    let copied: BTreeSet<u64> = ctx
        .db
        .game_area_aura_copy()
        .iter()
        .map(|copy| copy.source_aura_id)
        .collect();
    let mut parties = Parties::default();
    let mut any_awake = false;
    for aura_id in sources {
        match ctx.db.game_aura().id().find_shared(aura_id) {
            Some(source) => {
                any_awake |=
                    keep_in_step(ctx, &source, awake, copied.contains(&aura_id), &mut parties)
            }
            None => {
                ctx.db.game_area_aura_source().aura_id().delete(aura_id);
            }
        }
    }
    let remaining = std::cell::LazyCell::new(|| {
        ctx.db
            .game_area_aura_source()
            .iter()
            .map(|source| source.aura_id)
            .collect::<BTreeSet<_>>()
    });
    let orphans: Vec<u64> = ctx
        .db
        .game_area_aura_copy()
        .iter()
        .filter(|copy| !remaining.contains(&copy.source_aura_id))
        .map(|copy| copy.aura_id)
        .collect();
    for aura_id in orphans {
        match ctx.db.game_aura().id().find(aura_id) {
            Some(copy) => crate::spell::shed_auras(ctx, vec![copy]),
            None => {
                ctx.db.game_area_aura_copy().aura_id().delete(aura_id);
            }
        }
    }
    any_awake
}

struct Area {
    caster: WorldEntity,
    caster_at: crate::world::Position,
    reach: Reach,
    radius_yd: f32,
}

impl Area {
    fn within(&self, ctx: &ReducerContext, unit: &WorldEntity) -> bool {
        if !crate::helpers::in_same_partition(unit, self.caster.map_id, self.caster.instance_id) {
            return false;
        }
        let range = self.radius_yd + bounding_radius(ctx, unit);
        crate::world::position(ctx, unit).dist_sq(&self.caster_at) < range * range
    }

    fn friendly_to(&self, ctx: &ReducerContext, unit: &WorldEntity) -> bool {
        crate::combat::area_may_help(ctx, &self.caster, unit)
    }
}

pub(super) fn cast_radius(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    base: f32,
) -> f32 {
    const SPELLMOD_RADIUS: i32 = 6;
    let modifiers = super::spell_modifier::modifier_owner(ctx, caster).map_or((0, 0), |owner| {
        super::spell_mod(ctx, owner, SPELLMOD_RADIUS, spell)
    });
    modified_radius(base, modifiers)
}

// Player::ApplySpellMod applies the percent to the base plus the flat modifier.
pub(super) fn modified_radius(base: f32, (flat, percent): (i32, i32)) -> f32 {
    let radius = base + flat as f32;
    if base == 0.0 {
        radius
    } else {
        radius + radius * percent as f32 / 100.0
    }
}

// RefreshAuraPeriodicTimers aligns a late arrival with the caster's pending tick.
pub(super) fn synchronize(source: &Aura, copy: &mut Aura) -> bool {
    let before = (copy.expires_at, copy.next_tick_micros);
    copy.expires_at = source.expires_at;
    if super::scheduler::is_periodic_effect(source) && super::scheduler::is_periodic_effect(copy) {
        copy.next_tick_micros = source.next_tick_micros;
    }
    before != (copy.expires_at, copy.next_tick_micros)
}

/// The caster of a source, whether it is asleep, and the copies to check. `None` when the caster and
/// every unit that holds a copy are asleep.
fn awake_part(
    ctx: &ReducerContext,
    source: &Aura,
    awake: impl Fn(&WorldEntity) -> bool,
    may_have_copies: bool,
) -> Option<(Option<Rc<WorldEntity>>, bool, Vec<Aura>)> {
    let entities = ctx.db.game_world_entity();
    let caster = entities.guid().find_shared(source.caster_guid);
    let asleep = caster
        .as_ref()
        .is_some_and(|caster| no_character_owns(ctx, caster) && !awake(caster));
    let mut copies = if may_have_copies {
        copies_of(ctx, source.id)
    } else {
        Vec::new()
    };
    if asleep {
        // A holder can leave a sleeping caster behind, as by a teleport.
        copies.retain(|copy| {
            entities
                .guid()
                .find(copy.target_guid)
                .is_none_or(|holder| awake(&holder))
        });
        if copies.is_empty() {
            return None;
        }
    }
    Some((caster, asleep, copies))
}

// A source whose caster left the world stops being one until the caster enters it again.
fn keep_in_step(
    ctx: &ReducerContext,
    source: &Aura,
    awake: impl Fn(&WorldEntity) -> bool,
    may_have_copies: bool,
    parties: &mut Parties,
) -> bool {
    let Some((caster, asleep, copies)) = awake_part(ctx, source, awake, may_have_copies) else {
        return false;
    };
    let spell = ctx.db.game_spell().spell_id().find(source.spell_id);
    let reach = spell.as_ref().and_then(reach_of);
    let effect = ctx.db.game_spell_effect().id().find(source.effect_id);
    let (Some(caster), Some(spell), Some(reach), Some(effect)) = (caster, spell, reach, effect)
    else {
        ctx.db.game_area_aura_source().aura_id().delete(source.id);
        *parties = Parties::default();
        crate::spell::shed_auras(ctx, copies_of(ctx, source.id));
        return true;
    };
    let area = Area {
        caster_at: crate::world::position(ctx, &caster),
        radius_yd: cast_radius(ctx, &caster, &spell, effect.radius_yd)
            + bounding_radius(ctx, &caster),
        caster: Rc::unwrap_or_clone(caster),
        reach,
    };
    let (kept, leaving): (Vec<Aura>, Vec<Aura>) = copies
        .into_iter()
        .partition(|copy| keeps_copy(ctx, &area, copy.target_guid, parties));
    if !leaving.is_empty() {
        *parties = Parties::default();
        crate::spell::shed_auras(ctx, leaving);
    }
    let holders: BTreeMap<u64, u32> = kept
        .iter()
        .map(|copy| (copy.target_guid, copy.spell_id))
        .collect();
    for mut copy in kept {
        if synchronize(source, &mut copy) {
            *parties = Parties::default();
            copy.update(ctx);
        }
    }
    if asleep {
        return true;
    }
    // vmangos passes over a unit only when it holds the rank its level takes now, so a member
    // who levels past its copy's rank gets the higher one. The caster holds the source itself.
    let settled = |unit: &WorldEntity| {
        unit.guid == source.target_guid
            || holders.get(&unit.guid).is_some_and(|&held| {
                rank_for(ctx, &spell, reach, unit).is_none_or(|rank| rank.spell_id == held)
            })
    };
    let blocked = |unit: &WorldEntity| {
        rank_for(ctx, &spell, reach, unit).is_none_or(|rank| {
            crate::spell::auras_on(ctx, unit.guid).any(|aura| {
                aura.spell_id == rank.spell_id
                    && effect_index(aura.effect_id) == effect_index(source.effect_id)
            })
        })
    };
    let gaining = gains(ctx, &area, settled, blocked, parties);
    #[cfg(feature = "conformance_test_fixture")]
    audit_gains(ctx, source, &spell, &area, &gaining);
    for unit in gaining {
        give_copy(ctx, source, &spell, reach, &unit, parties);
    }
    true
}

/// Fixture builds check every unit in reach, and compare who takes a copy.
#[cfg(feature = "conformance_test_fixture")]
fn audit_gains(
    ctx: &ReducerContext,
    source: &Aura,
    spell: &Spell,
    area: &Area,
    gaining: &[WorldEntity],
) {
    let takers = |units: &[WorldEntity]| -> Vec<u64> {
        let takes =
            |unit: &&WorldEntity| rank_to_give(ctx, source, spell, area.reach, unit).is_some();
        units.iter().filter(takes).map(|unit| unit.guid).collect()
    };
    let every = gains(ctx, area, |_| false, |_| false, &mut Parties::default());
    assert_eq!(takers(gaining), takers(&every), "area Aura {}", source.id);
}

/// The rank of `spell` a unit takes: vmangos `SelectAuraRankForLevel` for a party Aura.
fn rank_for(
    ctx: &ReducerContext,
    spell: &Spell,
    reach: Reach,
    unit: &WorldEntity,
) -> Option<Spell> {
    match reach {
        Reach::Party => rank_for_level(ctx, spell, unit.level),
        Reach::Pet => Some(spell.clone()),
    }
}

/// The copies on other units that a source Aura spread; each keeps the caster's guid.
fn copies_of(ctx: &ReducerContext, source_aura_id: u64) -> Vec<Aura> {
    let auras = ctx.db.game_aura();
    ctx.db
        .game_area_aura_copy()
        .by_source()
        .filter(source_aura_id)
        .filter_map(|copy| auras.id().find(copy.aura_id))
        .collect()
}

// `packed_spell_effect_id` keeps the effect index in the two low bits.
fn effect_index(effect_id: u64) -> u8 {
    (effect_id & 0b11) as u8
}

/// A unit's own Character, or its owner's: vmangos `GetCharmerOrOwnerPlayerOrPlayerItself`.
fn character_of(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
    if unit.is_player() {
        return Some(crate::spell::charm::answering_character(ctx, unit));
    }
    crate::pvp::affecting_character(ctx, unit).map(|character| character.guid)
}

type Subgroup = (u64, u8);
type MemberAndPet = (WorldEntity, Option<WorldEntity>);

/// Reuse membership until an Aura change can run scripts or change a member.
#[derive(Default)]
struct Parties {
    leaders: BTreeMap<u64, Option<u64>>,
    active: BTreeMap<u64, Option<Subgroup>>,
    rosters: BTreeMap<u64, Vec<crate::group::GroupMember>>,
    present: BTreeMap<Subgroup, Vec<MemberAndPet>>,
    no_duels_or_charms: Option<bool>,
}

impl Parties {
    fn leader(&mut self, ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
        *self
            .leaders
            .entry(unit.guid)
            .or_insert_with(|| crate::creatures::patrol::group_leader_of(ctx, unit))
    }

    fn subgroup_of(&mut self, ctx: &ReducerContext, guid: u64) -> Option<Subgroup> {
        *self.active.entry(guid).or_insert_with(|| {
            crate::group::active_group_of(ctx, guid).map(|member| {
                (
                    member.group_id,
                    crate::group::raid_slot_of(&member).subgroup(),
                )
            })
        })
    }

    fn same_subgroup(&mut self, ctx: &ReducerContext, a: u64, b: u64) -> bool {
        self.subgroup_of(ctx, a)
            .is_some_and(|group| self.subgroup_of(ctx, b) == Some(group))
    }

    // Group membership already makes two Characters friendly, even in a free-for-all area.
    fn friendly_members(&mut self, ctx: &ReducerContext, a: &WorldEntity, b: &WorldEntity) -> bool {
        use super::charm::game_charm;
        a.is_player()
            && b.is_player()
            && a.player_flags & lyracore_shared::constants::player_flags::GM == 0
            && *self.no_duels_or_charms.get_or_insert_with(|| {
                !crate::duel::has_duels(ctx) && ctx.db.game_charm().count() == 0
            })
            && self.same_subgroup(ctx, a.guid, b.guid)
    }

    fn members(&mut self, ctx: &ReducerContext, guid: u64) -> Option<&[MemberAndPet]> {
        let (group, subgroup) = self.subgroup_of(ctx, guid)?;
        let roster = self
            .rosters
            .entry(group)
            .or_insert_with(|| crate::group::members_of(ctx, group));
        Some(self.present.entry((group, subgroup)).or_insert_with(|| {
            roster
                .iter()
                .filter(|member| crate::group::raid_slot_of(member).subgroup() == subgroup)
                .filter_map(|member| {
                    ctx.db
                        .game_world_entity()
                        .guid()
                        .find(member.character_guid)
                })
                .map(|member| {
                    let pet = crate::creatures::pet_of(ctx, member.guid);
                    (member, pet)
                })
                .collect()
        }))
    }
}

/// The units in reach that vmangos gives a copy, without the `settled` ones.
fn gains(
    ctx: &ReducerContext,
    area: &Area,
    settled: impl Fn(&WorldEntity) -> bool,
    blocked: impl Fn(&WorldEntity) -> bool,
    parties: &mut Parties,
) -> Vec<WorldEntity> {
    let caster = &area.caster;
    // vmangos `GetCharmerOrOwner`, else the caster itself.
    let owner = Some(caster.owner_guid)
        .filter(|&guid| guid != 0)
        .and_then(|guid| ctx.db.game_world_entity().guid().find(guid));
    let (owner_guid, owner_is_player) = owner
        .as_ref()
        .map_or((caster.guid, caster.is_player()), |owner| {
            (owner.guid, owner.is_player())
        });
    let mut units: Vec<WorldEntity> = match area.reach {
        Reach::Pet => owner.into_iter().collect(),
        Reach::Party if !owner_is_player => {
            let mut units = creature_group_units(ctx, area, parties);
            let extra: Vec<WorldEntity> = owner
                .into_iter()
                .chain(crate::creatures::pet_of(ctx, caster.guid))
                .filter(|unit| units.iter().all(|held| held.guid != unit.guid))
                .collect();
            units.extend(extra);
            units
        }
        Reach::Party => match parties.members(ctx, owner_guid) {
            // Only skip the whole Subgroup. Giving one copy can remove a blocker on another unit.
            Some(members)
                if members
                    .iter()
                    .flat_map(|(member, pet)| std::iter::once(member).chain(pet))
                    .all(|unit| settled(unit) || blocked(unit)) =>
            {
                return Vec::new()
            }
            Some(members) => members
                .iter()
                .filter(|(member, pet)| {
                    let wanted = !settled(member) || pet.as_ref().is_some_and(|pet| !settled(pet));
                    wanted && member_gains(ctx, area, owner_guid, member)
                })
                .flat_map(|(member, pet)| std::iter::once(member).chain(pet))
                .cloned()
                .collect(),
            None => owner
                .into_iter()
                .chain(crate::creatures::pet_of(ctx, caster.guid))
                .collect(),
        },
    };
    units.retain(|unit| {
        !settled(unit)
            && !unit.dead
            && area.within(ctx, unit)
            && crate::combat::flags_allow_help(ctx, caster, unit)
    });
    units
}

/// vmangos `AnyCreatureGroupMembersInObjectRangeCheck` also admits a member's summons.
fn creature_group_units(
    ctx: &ReducerContext,
    area: &Area,
    parties: &mut Parties,
) -> Vec<WorldEntity> {
    let caster = &area.caster;
    let group = parties.leader(ctx, caster);
    let possible = group.map(|leader| crate::creatures::patrol::group_candidates(ctx, leader));
    let mut members = nearby(ctx, area, |unit| {
        unit.guid != caster.guid
            && !unit.dead
            && possible.as_ref().is_none_or(|check| check(unit))
            && belongs_to_group(ctx, group, caster, unit, parties)
    });
    members.sort_unstable_by_key(|unit| unit.guid);
    #[cfg(feature = "conformance_test_fixture")]
    {
        let mut every = crate::helpers::area_candidates(
            ctx,
            caster.map_id,
            caster.instance_id,
            area.caster_at.x,
            area.caster_at.y,
            area.radius_yd + lyracore_shared::spatial::GRID_CELL_SIZE,
        );
        every.sort_unstable_by_key(|unit| unit.guid);
        let group = crate::creatures::patrol::group_leader_of(ctx, caster);
        let mut fresh = Parties::default();
        let mut eligible = |unit: &WorldEntity| {
            unit.guid != caster.guid
                && !unit.dead
                && belongs_to_group(ctx, group, caster, unit, &mut fresh)
        };
        assert!(every
            .into_iter()
            .filter(|unit| eligible(unit))
            .map(Rc::unwrap_or_clone)
            .eq(members.iter().cloned()));
    }
    members
}

fn nearby(
    ctx: &ReducerContext,
    area: &Area,
    mut eligible: impl FnMut(&WorldEntity) -> bool,
) -> Vec<WorldEntity> {
    use lyracore_shared::spatial::{column_ranges, covering_cell_box, GRID_CELL_SIZE};
    let (x, y) = (area.caster_at.x, area.caster_at.y);
    let (map, instance) = (area.caster.map_id, area.caster.instance_id);
    // Include the neighbouring cells for units whose bounds overlap the area.
    let radius = area.radius_yd + GRID_CELL_SIZE;
    if !crate::helpers::within_area_cell_limit(x, y, radius) {
        return crate::helpers::area_candidates(ctx, map, instance, x, y, radius)
            .into_iter()
            .filter(|unit| eligible(unit))
            .map(Rc::unwrap_or_clone)
            .collect();
    }
    let (gx0, gx1, gy0, gy1) = covering_cell_box(x, y, radius);
    let entities = ctx.db.game_world_entity();
    let mut units = Vec::new();
    for column in (gx0..=gx1).flat_map(|gx| column_ranges(gx, gy0, gy1)) {
        units.extend(
            entities
                .by_cell()
                .filter((map, instance, column))
                .shared()
                .filter(|unit| eligible(unit))
                .map(Rc::unwrap_or_clone),
        );
    }
    units
}

fn belongs_to_group(
    ctx: &ReducerContext,
    group: Option<u64>,
    caster: &WorldEntity,
    unit: &WorldEntity,
    parties: &mut Parties,
) -> bool {
    use crate::creatures::patrol::group_leader;
    creature_group_member(
        group,
        unit.faction_template == caster.faction_template,
        |leader| {
            !unit.is_player()
                && (parties.leader(ctx, unit) == Some(leader)
                    || (unit.owner_guid != 0 && group_leader(ctx, unit.owner_guid) == Some(leader)))
        },
    )
}

fn creature_group_member(
    group: Option<u64>,
    same_faction: bool,
    belongs: impl FnOnce(u64) -> bool,
) -> bool {
    group.map_or(same_faction, belongs)
}

#[test]
fn a_grouped_creatures_party_aura_uses_membership_even_across_factions() {
    assert!(creature_group_member(Some(3), false, |leader| leader == 3));
    assert!(!creature_group_member(Some(3), true, |leader| leader == 4));
    assert!(creature_group_member(None, true, |_| unreachable!()));
    assert!(!creature_group_member(None, false, |_| unreachable!()));
}

/// vmangos `AREA_AURA_CREATURE_GROUP`: a party area Aura whose caster no Character owns.
pub(super) fn no_character_owns(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    Some(unit.owner_guid)
        .filter(|&guid| guid != 0)
        .and_then(|guid| ctx.db.game_world_entity().guid().find(guid))
        .map_or(!unit.is_player(), |owner| !owner.is_player())
}

/// vmangos skips a dead, duelling or unfriendly member, and a flagged one under an unflagged caster.
fn member_gains(ctx: &ReducerContext, area: &Area, owner_guid: u64, member: &WorldEntity) -> bool {
    let caster_flagged =
        crate::pvp::affecting_character(ctx, &area.caster).is_some_and(|by| by.flagged);
    !member.dead
        && (member.guid == owner_guid || crate::duel::duel_involving(ctx, member.guid).is_none())
        && area.friendly_to(ctx, member)
        && (caster_flagged || !crate::pvp::is_flagged(member))
}

/// vmangos checks a copy only for range, friendliness and Subgroup, not for Duels or PvP flags, and
/// a creature's copy for no Subgroup.
fn keeps_copy(ctx: &ReducerContext, area: &Area, target_guid: u64, parties: &mut Parties) -> bool {
    let Some(target) = ctx.db.game_world_entity().guid().find(target_guid) else {
        return false;
    };
    let caster = &area.caster;
    if !area.within(ctx, &target) || !crate::combat::flags_allow_help(ctx, caster, &target) {
        return false;
    }
    if matches!(area.reach, Reach::Party) && no_character_owns(ctx, caster) {
        return caster.owner_guid == target.guid
            || target.owner_guid == caster.guid
            || belongs_to_group(ctx, parties.leader(ctx, caster), caster, &target, parties);
    }
    if area.reach == Reach::Party && parties.friendly_members(ctx, caster, &target) {
        #[cfg(feature = "conformance_test_fixture")]
        assert!(area.friendly_to(ctx, &target));
        return true;
    }
    if !area.friendly_to(ctx, &target) {
        return false;
    }
    let owner_or_pet = (caster.owner_guid != 0 && target.guid == caster.owner_guid)
        || target.owner_guid == caster.guid;
    match area.reach {
        Reach::Pet => caster.owner_guid != 0 && target.guid == caster.owner_guid,
        Reach::Party if owner_or_pet => true,
        Reach::Party => character_of(ctx, caster)
            .zip(character_of(ctx, &target))
            .is_some_and(|(a, b)| parties.same_subgroup(ctx, a, b)),
    }
}

/// The rank and effect that `unit` takes from `source`, and its weaker Auras that make way.
fn rank_to_give(
    ctx: &ReducerContext,
    source: &Aura,
    spell: &Spell,
    reach: Reach,
    unit: &WorldEntity,
) -> Option<(Spell, SpellEffect, Vec<Aura>)> {
    let rank = rank_for(ctx, spell, reach, unit)?;
    if rank.attributes_ex_3 & SPELL_ATTR_EX3_ONLY_ON_PLAYER != 0 && !unit.is_player() {
        return None;
    }
    let index = effect_index(source.effect_id);
    let weaker = weaker_auras(ctx, unit.guid, &rank, index)?;
    let id = lyracore_package_delta::packed_spell_effect_id(rank.spell_id, index);
    let effect = ctx.db.game_spell_effect().id().find(id)?;
    Some((rank, effect, weaker))
}

fn give_copy(
    ctx: &ReducerContext,
    source: &Aura,
    spell: &Spell,
    reach: Reach,
    unit: &WorldEntity,
    parties: &mut Parties,
) {
    let Some((rank, effect, weaker)) = rank_to_give(ctx, source, spell, reach, unit) else {
        return;
    };
    *parties = Parties::default();
    crate::spell::shed_auras(ctx, weaker);
    // vmangos recalculates a lower rank's base points; a totem's own Aura holds none to pass on.
    let points = if rank.spell_id == spell.spell_id && !holds_inert(ctx, spell, source.caster_guid)
    {
        source.amount
    } else {
        aura_points(
            ctx,
            &effect,
            &rank,
            source.caster_guid,
            unit.guid,
            effect.base_points,
        )
    };
    // A channelled copy leaves its channel checks to the caster's own Aura; the pass checks range.
    let cast_target_guid = if rank.channelled() {
        source.caster_guid
    } else {
        unit.guid
    };
    let placed = place_aura(
        ctx,
        &effect,
        &rank,
        &AuraPlacement {
            caster_guid: source.caster_guid,
            target_guid: unit.guid,
            cast_target_guid,
            level: source.level,
            points,
            source_item: 0,
            expires: source.expires_at,
            relays_overflow: false,
            triggered: false,
            aura_triggered: false,
        },
    );
    let copy = ctx
        .db
        .game_aura()
        .by_target()
        .filter(unit.guid)
        .find(|aura| aura.caster_guid == source.caster_guid && aura.effect_id == effect.id);
    if let Some(mut copy) = copy.filter(|_| placed) {
        if synchronize(source, &mut copy) {
            copy = copy.update(ctx);
        }
        let copies = ctx.db.game_area_aura_copy();
        if copies.aura_id().find(copy.id).is_none() {
            copies.insert(AreaAuraCopy {
                aura_id: copy.id,
                source_aura_id: source.id,
            });
        }
    }
}

/// A rank at least as strong blocks the copy, including the unit's own Aura.
fn weaker_auras(
    ctx: &ReducerContext,
    unit_guid: u64,
    rank: &Spell,
    index: u8,
) -> Option<Vec<Aura>> {
    let chains = ctx.db.game_spell_chain();
    let family = |spell: &Spell| {
        let (first, rank) = chains
            .spell_id()
            .find(spell.spell_id)
            .map_or((spell.spell_id, 0), |row| (row.first_spell, row.rank));
        (first, (rank, spell.spell_level))
    };
    let incoming = std::cell::LazyCell::new(|| family(rank));
    let mut weaker = Vec::new();
    for aura in
        crate::spell::auras_on(ctx, unit_guid).filter(|a| effect_index(a.effect_id) == index)
    {
        if aura.spell_id == rank.spell_id {
            return None;
        }
        let Some(spell) = ctx.db.game_spell().spell_id().find(aura.spell_id) else {
            continue;
        };
        let (first, strength) = family(&spell);
        if first == incoming.0
            || (!rank.name.is_empty() && spell.name == rank.name && reach_of(&spell).is_some())
        {
            if strength >= incoming.1 {
                return None;
            }
            weaker.push(aura);
        }
    }
    Some(weaker)
}

// SpellMgr::SelectAuraRankForLevel considers friendly targeted Auras and party Auras.
// An ordinary heal or a self-only Aura keeps the rank the caster chose.
pub(crate) fn selects_buff_rank(spell: &crate::spell::LoadedSpell) -> bool {
    use lyracore_shared::spell::taxonomy::{
        KIND_AURA_BIT, T_AREA_ALLY, T_CHAIN_ALLY, T_PARTY_AREA, T_RAID_AREA, T_TARGET_ALLY,
        T_TARGET_GROUP_CLASS, T_TARGET_SUBGROUP,
    };
    !spell.header.negative()
        && spell.header.attributes & SPELL_ATTR_PASSIVE == 0
        && (reach_of(&spell.header) == Some(Reach::Party)
            || spell.effects.iter().any(|effect| {
                effect.kind & KIND_AURA_BIT != 0
                    && matches!(
                        effect.target,
                        T_TARGET_ALLY
                            | T_AREA_ALLY
                            | T_CHAIN_ALLY
                            | T_PARTY_AREA
                            | T_RAID_AREA
                            | T_TARGET_SUBGROUP
                            | T_TARGET_GROUP_CLASS
                    )
            }))
}

/// vmangos `SelectAuraRankForLevel`: the highest rank at most ten levels above `level`, or none.
pub(crate) fn rank_for_level(ctx: &ReducerContext, spell: &Spell, level: u32) -> Option<Spell> {
    if level + 10 >= u32::from(spell.spell_level)
        || spell.attributes & SPELL_ATTR_PASSIVE != 0
        || spell.negative()
    {
        return Some(spell.clone());
    }
    let chains = ctx.db.game_spell_chain();
    let rank = crate::spell::stacking::rank_of(ctx, spell.spell_id);
    fitting_rank(spell, level, rank, |id| {
        let prev = chains.spell_id().find(id)?.prev_spell;
        ctx.db.game_spell().spell_id().find(prev)
    })
}

fn fitting_rank(
    spell: &Spell,
    level: u32,
    rank: u8,
    previous: impl Fn(u32) -> Option<Spell>,
) -> Option<Spell> {
    if rank == 0 || level + 10 >= u32::from(spell.spell_level) {
        return Some(spell.clone());
    }
    let mut id = spell.spell_id;
    for _ in 1..rank {
        let lower = previous(id)?;
        if level + 10 >= u32::from(lower.spell_level) {
            return Some(lower);
        }
        id = lower.spell_id;
    }
    None
}

#[test]
fn friendly_buffs_choose_the_highest_fitting_predecessor_or_refuse_below_rank_one() {
    use crate::spell::{LoadedSpell, A_MOD_STAT, E_HEAL, T_SELF, T_TARGET_ALLY};
    let rank = |id: u32| Spell {
        spell_level: (id * 10 + 5) as u8,
        ..Spell::blank(id, "Buff")
    };
    let chosen = |level, count| {
        fitting_rank(&rank(3), level, count, |id| Some(rank(id - 1))).map(|spell| spell.spell_id)
    };
    assert_eq!(chosen(25, 3), Some(3));
    assert_eq!(chosen(24, 3), Some(2));
    assert_eq!(chosen(5, 3), Some(1));
    assert_eq!(chosen(4, 3), None);
    assert_eq!(chosen(4, 0), Some(3));
    let mut spell = LoadedSpell {
        header: rank(3),
        effects: vec![crate::SpellEffect::blank(3, 0)],
    };
    spell.effects[0].target = T_TARGET_ALLY;
    spell.effects[0].kind = E_HEAL;
    assert!(!selects_buff_rank(&spell));
    spell.effects[0].kind = A_MOD_STAT;
    assert!(selects_buff_rank(&spell));
    spell.effects[0].target = T_SELF;
    assert!(!selects_buff_rank(&spell));
    spell.header.cast_flags |= CAST_FLAG_AREA_AURA;
    assert!(selects_buff_rank(&spell));
    spell.header.attributes |= SPELL_ATTR_PASSIVE;
    assert!(!selects_buff_rank(&spell));
}
