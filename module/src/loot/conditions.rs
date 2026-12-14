//! A loot row's condition: vmangos `LootStoreItem::AllowedForTeam` at the roll and
//! `LootItem::AllowedForPlayer` for each looter. docs/schema.md#conditions has the rules.

use spacetimedb::ReducerContext;

use crate::condition::{Check, Party};
use crate::{game_item_template, game_world_entity};

/// The looters a dropped row's condition lets take it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Viewers {
    All,
    /// Some looters but not all, in looter order.
    Only(Vec<u64>),
    Nobody,
    /// A fill with no fixed looters, such as a chest: each viewer is checked as it views and takes.
    Each,
}

/// The looters and Loot Source of one fill. A fill with no conditional row reads nothing; one with
/// conditional rows reads each looter's facts once, whatever the number of rows.
pub(crate) struct LootConditions<'a> {
    ctx: &'a ReducerContext,
    source: Option<Party>,
    looters: Vec<u64>,
    /// A representative of the body or chest loot team. None means TEAM_CROSSFACTION.
    owner: Option<u64>,
    // TEAM_NONE on a pre-rolled body differs from a cross-faction chest.
    no_team: bool,
    unattended: Option<Check<'a>>,
    checks: Vec<Check<'a>>,
}

impl<'a> LootConditions<'a> {
    /// A fill with no owner: a chest, gathering node, skinning, fishing, item or pickpocket fill.
    pub(crate) fn new(ctx: &'a ReducerContext, source: Option<Party>, looters: &[u64]) -> Self {
        Self {
            ctx,
            source,
            looters: looters.to_vec(),
            owner: None,
            no_team: false,
            unattended: None,
            checks: Vec::new(),
        }
    }

    pub(super) fn wielded(ctx: &'a ReducerContext, guid: u64) -> Self {
        Self {
            no_team: true,
            ..Self::new(ctx, source_of(guid), &[])
        }
    }

    /// A creature's body loot, owned by its looters' team as in vmangos
    /// `Creature::GenerateLootForBody`.
    pub(crate) fn for_body(ctx: &'a ReducerContext, corpse_guid: u64, looters: &[u64]) -> Self {
        Self {
            owner: looters.first().copied(),
            ..Self::new(ctx, source_of(corpse_guid), looters)
        }
    }

    pub(crate) fn for_group_chest(
        ctx: &'a ReducerContext,
        chest: u64,
        looters: &[u64],
        owner: Option<u64>,
    ) -> Self {
        Self {
            owner,
            ..Self::new(ctx, Some(Party::Object(chest)), looters)
        }
    }

    /// vmangos `LootStoreItem::AllowedForTeam`, which only a grouped row asks. A root team
    /// condition must name the owner's team, and a condition that reads no Character must hold
    /// with no target. As in vmangos `LootGroup::Roll`, a fill with no owner picks equal-chance
    /// members without their conditions, and each viewer's check then hides the ones it refuses.
    pub(crate) fn at_roll(&mut self, row: &super::LootRow) -> bool {
        let id = row.condition_id;
        if id == 0 || (row.equal_chance && self.owner.is_none() && !self.no_team) {
            return true;
        }
        let ctx = self.ctx;
        if let Some(team) = crate::condition::team(ctx, id) {
            let loot_team = self.owner.and_then(|owner| {
                ctx.db
                    .game_world_entity()
                    .guid()
                    .find(owner)
                    .map(|unit| lyracore_shared::faction::team_for_race(unit.race()))
            });
            if self.no_team || loot_team.is_some_and(|loot_team| loot_team != team) {
                return false;
            }
        }
        if !crate::condition::usable_without_character(ctx, id) {
            return true;
        }
        let source = self.source;
        self.unattended
            .get_or_insert_with(|| {
                let check = Check::new(ctx);
                match source {
                    Some(source) => check.source(source),
                    None => check,
                }
            })
            .holds(id)
    }

    /// vmangos `LootItem::AllowedForPlayer` for each looter, with the looter as target.
    pub(crate) fn viewers(&mut self, id: u32) -> Viewers {
        if id == 0 {
            return Viewers::All;
        }
        if self.looters.is_empty() {
            return Viewers::Each;
        }
        if self.checks.is_empty() {
            let (ctx, source) = (self.ctx, self.source);
            self.checks = self
                .looters
                .iter()
                .map(|&looter| {
                    let check = Check::for_character(ctx, looter);
                    match source {
                        Some(source) => check.source(source),
                        None => check,
                    }
                })
                .collect();
        }
        let allowed: Vec<u64> = self
            .looters
            .iter()
            .zip(&mut self.checks)
            .filter_map(|(&looter, check)| check.holds(id).then_some(looter))
            .collect();
        if allowed.is_empty() {
            Viewers::Nobody
        } else if allowed.len() == self.looters.len() {
            Viewers::All
        } else {
            Viewers::Only(allowed)
        }
    }

    /// The drops the fill's only looter may take, for loot granted straight to the looter.
    pub(crate) fn kept(&mut self, drops: Vec<super::LootDrop>) -> Vec<super::LootDrop> {
        let [viewer] = self.looters[..] else {
            return Vec::new();
        };
        let (ordinary, quests) = super::loot_candidates(drops);
        let space = super::MAX_LOOT_ITEMS - ordinary.len();
        let mut kept: Vec<_> = ordinary
            .into_iter()
            .filter(|drop| {
                self.viewers(drop.condition_id) != Viewers::Nobody
                    && self
                        .ctx
                        .db
                        .game_item_template()
                        .entry()
                        .find(drop.item_entry)
                        .is_some_and(|item| super::allows_quest_starter(self.ctx, viewer, &item))
            })
            .collect();
        kept.extend(
            quests
                .into_iter()
                .filter(|drop| {
                    self.viewers(drop.condition_id) != Viewers::Nobody
                        && super::killer_needs_item(self.ctx, Some(viewer), drop.item_entry)
                })
                .take(space),
        );
        kept
    }
}

/// The Loot Source a corpse loot row's `corpse_guid` names: a creature, a pickpocketed creature or
/// a chest; an opened item is none.
pub(crate) fn source_of(guid: u64) -> Option<Party> {
    if lyracore_shared::guid::is_gameobject(guid) {
        Some(Party::Object(guid))
    } else if lyracore_shared::guid::is_unit(guid) {
        Some(Party::Unit(guid))
    } else {
        None
    }
}

/// Whether `taker` may see and take a row whose condition holds for only some looters.
pub(crate) fn holds_for(ctx: &ReducerContext, corpse_guid: u64, taker: u64, id: u32) -> bool {
    if id == 0 {
        return true;
    }
    let check = Check::for_character(ctx, taker);
    match source_of(corpse_guid) {
        Some(source) => check.source(source),
        None => check,
    }
    .holds(id)
}
