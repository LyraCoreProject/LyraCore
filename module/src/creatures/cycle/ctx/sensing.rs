//! What an awake creature can notice.

use std::cell::RefCell;
use std::rc::Rc;

use lyracore_shared::constants::{self, creature_traits};
use lyracore_shared::spatial::{covering_cell_box, grid_cell_id};
use rustc_hash::FxHashMap;
use spacetimedb::{ReducerContext, Table};

use super::super::targets::Targets;
use super::super::{looks_yd, notices_npcs, AggroTarget, Point, Sensor};
use super::{aggro_target, cannot_initiate, watches_nobody, CtxWorld};
use crate::creatures::eventai;
use crate::creatures::herd::{Awake, Cell, Kind};
use crate::outside_writes::{Derived, Watched};
use crate::{
    game_creature_template, game_faction, game_faction_template, game_melee_attack,
    game_world_entity, CreatureTemplate, WorldEntity,
};

/// What its template and its faction say about a creature.
struct Senses {
    template: Option<Rc<CreatureTemplate>>,
    guard_range: Option<f32>,
    aggro_range: Option<f32>,
    guard: bool,
    can_assist: bool,
    can_alert: bool,
}

impl Senses {
    fn of(ctx: &ReducerContext, entry: u32, faction_template: u32) -> Self {
        let row = ctx.db.game_creature_template().entry().find_shared(entry);
        let template = row.as_deref();
        let faction = ctx.db.game_faction_template().id().find(faction_template);
        let sees = |t: &&CreatureTemplate| t.attacks_on_sight();
        Self {
            guard_range: template
                .filter(|t| t.calls_guards)
                .map(|t| t.detection_range()),
            aggro_range: template
                .filter(sees)
                .filter(|t| t.traits & creature_traits::NO_PROXIMITY == 0)
                .map(|t| t.detection_range()),
            guard: template.is_some_and(|t| t.traits & creature_traits::GUARD_AI != 0),
            can_assist: crate::creatures::assistance::can_assist_players(
                template.map_or(0, |t| t.extra_flags),
                faction.map_or(0, |f| f.flags),
            ),
            can_alert: template.filter(sees).is_some_and(|t| !t.civilian),
            template: row,
        }
    }

    fn notices_npcs(&self) -> bool {
        notices_npcs(self.guard, self.can_assist, self.aggro_range)
    }

    fn notices_targets(&self) -> bool {
        self.aggro_range.is_some() || self.can_alert || self.guard_range.is_some()
    }

    /// Whether a creature of this kind has anything to notice, as far as its cell tells.
    fn may_notice(&self, kind: Kind, targets: &Targets) -> bool {
        if self.notices_npcs() {
            return true;
        }
        if targets.is_empty() {
            return false;
        }
        looks_yd(kind.cell.0, kind.entry, self.guard_range).is_none()
            || self.notices_targets() && targets.any_near(kind.cell)
    }
}

type Units = Rc<[Rc<WorldEntity>]>;

/// The units that guards and assistants look for, held between calls.
#[derive(Default)]
struct Preys {
    watched: Watched,
    /// The faction templates of those in a cell. Most cells hold none that a looker hates.
    factions: FxHashMap<Cell, Rc<[u32]>>,
    units: Derived<FxHashMap<Cell, Units>>,
    /// By the faction template of the looker, whether it is a guard, and the other's faction template.
    hated: Derived<FxHashMap<(u32, bool, u32), bool>>,
}

thread_local! {
    /// By entry and faction template.
    static SENSES: RefCell<Derived<FxHashMap<(u32, u32), Senses>>> = RefCell::default();
    static PREYS: RefCell<Preys> = RefCell::default();
}

/// After a write that names no row, and for [`crate::outside_writes::lyracore_forget`].
pub(crate) fn start_over() {
    PREYS.with_borrow_mut(|preys| preys.factions.clear());
}

fn unit_written(before: Option<&WorldEntity>, after: Option<&WorldEntity>) {
    if before.is_none() && after.is_none() {
        return start_over();
    }
    let prey = |unit: &WorldEntity| {
        let cell = (unit.map_id, unit.instance_id, unit.cell);
        is_prey(unit).then_some((cell, unit.faction_template))
    };
    let (was, is) = (before.and_then(prey), after.and_then(prey));
    if was != is {
        PREYS.with_borrow_mut(|preys| {
            for (cell, _) in was.into_iter().chain(is) {
                preys.factions.remove(&cell);
            }
        });
    }
}

fn is_prey(unit: &WorldEntity) -> bool {
    !unit.is_player()
        && unit.owner_guid == 0
        && super::super::is_aggro_candidate(unit.dead, unit.godmode, unit.is_flying())
        && !unit.has_trait(creature_traits::INVISIBLE)
}

impl CtxWorld<'_> {
    fn preys_in(&self, cell: Cell) -> Units {
        let units = self.ctx.db.game_world_entity();
        let load = || {
            let there = units.by_cell().filter(cell).shared();
            there.filter(|unit| is_prey(unit)).collect()
        };
        PREYS.with_borrow_mut(|preys| {
            let cells = preys.units.at(units.revision());
            cells.entry(cell).or_insert_with(load).clone()
        })
    }

    /// `None` where the Module cannot know of every write.
    fn factions_in(&self, cell: Cell) -> Option<Rc<[u32]>> {
        let units = self.ctx.db.game_world_entity();
        let watched = PREYS.with_borrow_mut(|preys| {
            if preys.watched.register(|| units.on_write(unit_written)) {
                preys.factions.clear();
            }
            preys.watched.holds()
        });
        if !watched {
            return None;
        }
        let load = || -> Rc<[u32]> {
            let there = units.by_cell().filter(cell).shared();
            let mut factions: Vec<_> = there
                .filter(|unit| is_prey(unit))
                .map(|unit| unit.faction_template)
                .collect();
            factions.sort_unstable();
            factions.dedup();
            factions.into()
        };
        let held = PREYS.with_borrow_mut(|preys| {
            let factions = preys.factions.entry(cell).or_insert_with(load);
            factions.clone()
        });
        crate::pass::audit("the factions in a cell", || held.clone(), load);
        Some(held)
    }

    fn hates(&self, looker: &Sensor, faction_template: u32) -> bool {
        let db = &self.ctx.db;
        let revisions = [
            db.game_faction_template().revision(),
            db.game_faction().revision(),
        ];
        let read = || {
            crate::faction::is_hostile(self.ctx, looker.faction_template, faction_template)
                || looker.guard && crate::faction::hostile_to_players(self.ctx, faction_template)
        };
        let pair = (looker.faction_template, looker.guard, faction_template);
        PREYS.with_borrow_mut(|preys| {
            let hated = preys.hated.at(revisions.into_iter().sum());
            *hated.entry(pair).or_insert_with(read)
        })
    }

    fn hates_one_in(&self, looker: &Sensor, cell: Cell) -> bool {
        self.factions_in(cell)
            .is_none_or(|factions| factions.iter().any(|&other| self.hates(looker, other)))
    }

    pub(super) fn npcs_near(&self, looker: &Sensor) -> Vec<AggroTarget> {
        let radius =
            crate::creatures::ai::combat_active_radius(looker.aggro_range.unwrap_or_default())
                + looker.detect_range_mod.max(0.);
        let (x, y) = (looker.at.x, looker.at.y);
        let near: Vec<_> = if crate::helpers::within_area_cell_limit(x, y, radius) {
            let (gx0, gx1, gy0, gy1) = covering_cell_box(x, y, radius);
            (gx0..=gx1)
                .flat_map(|gx| (gy0..=gy1).map(move |gy| grid_cell_id(gx, gy)))
                .map(|cell| (looker.map_id, looker.instance_id, cell))
                .filter(|&cell| self.hates_one_in(looker, cell))
                .map(|cell| self.preys_in(cell))
                .collect()
        } else {
            let (map, instance) = (looker.map_id, looker.instance_id);
            let mut units = crate::helpers::area_candidates(self.ctx, map, instance, x, y, radius);
            units.retain(|unit| is_prey(unit));
            vec![units.into()]
        };
        near.iter()
            .flat_map(|units| units.iter())
            .filter(|unit| unit.guid != looker.guid && self.hates(looker, unit.faction_template))
            .filter(|unit| !eventai::movement::returning_home(self.ctx, unit.guid))
            .map(|unit| aggro_target(self.ctx, unit, self.position_of(unit)))
            .collect()
    }

    /// The conformance build looks through all targets for one near a creature that is left out.
    fn check_left_out(&self, guid: u64, senses: &Senses, targets: Option<&Targets>) {
        crate::pass::audit(
            "the targets near a creature that is left out",
            || 0,
            || {
                let unit = crate::pass::unit(self.ctx, guid).filter(|_| senses.notices_targets());
                unit.zip(targets).map_or(0, |(unit, targets)| {
                    let reach = looks_yd(unit.map_id, unit.entry, senses.guard_range);
                    let place = (unit.map_id, unit.instance_id);
                    targets.count_within(place, self.point_of(&unit), reach.unwrap_or(f32::MAX))
                })
            },
        );
    }

    /// The senses of the living creatures without an owner. With `targets`, those that can notice
    /// none of them and no NPC are left out before the rest of their rows are read.
    pub(super) fn sensors(&self, active: &Awake, targets: Option<&Targets>) -> Vec<Sensor> {
        let melee = self.ctx.db.game_melee_attack();
        let revisions = [
            self.ctx.db.game_creature_template().revision(),
            self.ctx.db.game_faction_template().revision(),
        ];
        let mut held = SENSES.take();
        let kinds = held.at(revisions.into_iter().sum());
        let mut dungeons = FxHashMap::default();
        let mut sensors = Vec::new();
        for (guid, kind) in active.kinds(self.ctx) {
            let senses = kinds
                .entry((kind.entry, kind.faction_template))
                .or_insert_with(|| Senses::of(self.ctx, kind.entry, kind.faction_template));
            if targets.is_some_and(|targets| !senses.may_notice(kind, targets)) {
                self.check_left_out(guid, senses, targets);
                continue;
            }
            let Some(c) = crate::pass::unit(self.ctx, guid) else {
                continue;
            };
            if c.is_player() || c.dead || c.owner_guid != 0 || watches_nobody(self.ctx, &c) {
                continue;
            }
            let place = self.position_of(&c);
            let at = Point {
                x: place.x,
                y: place.y,
                z: place.z,
            };
            let reach = looks_yd(c.map_id, c.entry, senses.guard_range);
            if let (Some(targets), Some(reach), false) = (targets, reach, senses.notices_npcs()) {
                if !targets.any_within((c.map_id, c.instance_id), at, reach) {
                    self.check_left_out(guid, senses, Some(targets));
                    continue;
                }
            }
            let victim = melee.attacker_guid().find(guid).map(|row| row.target_guid);
            let template = senses.template.as_deref();
            if template.is_some_and(|t| t.creature_type == crate::spell::CRITTER_TYPE)
                && eventai::mobility::ordinary_critter(self.ctx, guid)
            {
                continue;
            }
            let notices_additional = super::super::notices_additional(
                *dungeons
                    .entry(c.map_id)
                    .or_insert_with(|| crate::instance::dungeon_row(self.ctx, c.map_id).is_some()),
                senses.guard,
                c.has_trait(creature_traits::NO_LEASH_EVADE),
            );
            if victim.is_some()
                && (senses.guard || (!notices_additional && senses.guard_range.is_none()))
            {
                continue;
            }
            let (detect_range_mod, detect_bonus) = crate::modifiers::detection(
                crate::modifiers::aura_amounts(self.ctx, guid),
                c.level,
            );
            sensors.push(Sensor {
                guard_range: senses.guard_range,
                can_assist: senses.can_assist,
                entry: c.entry,
                victim,
                notices_additional,
                guid,
                at,
                orientation: place.orientation,
                level: c.level,
                faction_template: c.faction_template,
                map_id: c.map_id,
                instance_id: c.instance_id,
                unit_flags: c.unit_flags,
                guard: senses.guard,
                inhabit_type: template.map_or(3, |t| t.inhabit_type),
                can_alert: senses.can_alert,
                flying: template.is_some_and(|t| t.traits & creature_traits::CAN_FLY != 0),
                pvp_only: c.has_trait(constants::creature_traits::PVP_PROXIMITY_ONLY),
                aggro_range: senses.aggro_range,
                detect_range_mod,
                detect_bonus,
                cannot_act: cannot_initiate(
                    c.unit_flags,
                    crate::spell::feigns_death(self.ctx, guid),
                ) || crate::spell::is_action_blocked(self.ctx, guid),
                react_state: eventai::mobility::scripted_react_state(self.ctx, guid),
            });
        }
        SENSES.set(held);
        sensors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_that_names_no_row_ends_all_factions() {
        PREYS.with_borrow_mut(|preys| preys.factions.insert((0, 0, 1), Rc::from([7])));
        unit_written(None, None);
        PREYS.with_borrow(|preys| assert!(preys.factions.is_empty()));
    }
}
