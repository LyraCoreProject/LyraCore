//! A pass reads each unit's equipped Items, Aura rows and unit row once: ADR 0012 §5 and §11.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use spacetimedb::{ReducerContext, Timestamp};

use crate::creatures::tick::{game_creature_spline, CreatureSpline};
use crate::items::EquippedSummary;
use crate::{game_aura, game_world_entity, Aura, WorldEntity};

// Nested passes share the outermost maps; a trap replaces the instance, so no map outlives a call.
pub(crate) struct Pass {
    pub(crate) new_chases: Vec<(u64, u64)>,
    pub(crate) departed_cast_attempts: Vec<u64>,
    pub(crate) combat_entries: Vec<u64>,
    pub(crate) following_pets: Vec<u64>,
    pub(crate) object_casts: Option<Vec<crate::gameobject::casting::GameObjectCast>>,
    pub(crate) health_defer_depth: usize,
    // First health and maximum before a deferred change, in change order.
    pub(crate) pending_health: Vec<(u64, u32, u32)>,
    pub(crate) object_owner_fields:
        std::collections::BTreeMap<u64, lyracore_protocol::codec::update_mask::UpdateMaskValues>,
    pub(crate) depleted_chests: Vec<u64>,
    pub(crate) activations: Vec<crate::native::object::Activation>,
    depth: u32,
    opened_at: Timestamp,
    pub(crate) equipped: HashMap<u64, Rc<EquippedSummary>>,
    pub(crate) attacks: HashMap<u64, Option<crate::MeleeAttack>>,
}

#[derive(Default)]
struct Reads {
    units: BTreeMap<u64, Rc<WorldEntity>>,
    spell_auras: BTreeMap<u64, Rc<[Aura]>>,
    combat: crate::combat::reads::Catalogue,
    without_leg: BTreeSet<u64>,
    ground_areas: Option<u64>,
    charms: Option<u64>,
}

type AuraRows = HashMap<u64, Rc<[Aura]>>;

thread_local! {
    static AURAS: RefCell<Option<AuraRows>> = const { RefCell::new(None) };
    static READS: RefCell<Option<Reads>> = const { RefCell::new(None) };
    static PASS: RefCell<Option<Pass>> = const { RefCell::new(None) };
}

#[cfg(feature = "conformance_test_fixture")]
thread_local! {
    static KEEP_STALE_AURAS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static KEEP_STALE_UNITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `body` as a pass, or inside the pass already open in this reducer call.
pub(crate) fn run<T>(ctx: &ReducerContext, body: impl FnOnce() -> T) -> T {
    struct Exit;
    impl Drop for Exit {
        fn drop(&mut self) {
            PASS.with(|pass| {
                let mut pass = pass.borrow_mut();
                if let Some(open) = pass.as_mut() {
                    open.depth -= 1;
                    if open.depth == 0 {
                        *pass = None;
                    }
                }
            });
        }
    }
    PASS.with(|pass| {
        let mut pass = pass.borrow_mut();
        match pass.as_mut() {
            Some(open) if open.opened_at == ctx.timestamp => open.depth += 1,
            _ => {
                *pass = Some(Pass {
                    new_chases: Vec::new(),
                    departed_cast_attempts: Vec::new(),
                    combat_entries: Default::default(),
                    following_pets: Vec::new(),
                    object_casts: Some(Vec::new()),
                    health_defer_depth: 0,
                    pending_health: Vec::new(),
                    object_owner_fields: Default::default(),
                    depleted_chests: Vec::new(),
                    activations: Vec::new(),
                    depth: 1,
                    opened_at: ctx.timestamp,
                    equipped: HashMap::new(),
                    attacks: Default::default(),
                })
            }
        }
    });
    let exit = Exit;
    let reads = hold_reads();
    let result = body();
    if let Some(casts) = with_open(|pass| {
        if pass.depth == 1 {
            pass.object_casts.take()
        } else {
            None
        }
    })
    .flatten()
    {
        for cast in casts {
            crate::gameobject::casting::complete(ctx, cast);
        }
    }
    // MotionMaster schedules the initial chase asynchronously. Resolve it once
    // the hit has landed, while still in this pass, so a corpse cannot start a run.
    if let Some(chases) =
        with_open(|pass| (pass.depth == 1).then(|| std::mem::take(&mut pass.new_chases)))
            .flatten()
            .filter(|v| !v.is_empty())
    {
        crate::creatures::cycle::recheck_chases(ctx, crate::time::now_ms_u32(ctx), chases);
    }
    let pending = with_open(|pass| {
        (pass.depth == 1).then(|| {
            (
                std::mem::take(&mut pass.departed_cast_attempts),
                std::mem::take(&mut pass.combat_entries),
                std::mem::take(&mut pass.following_pets),
                std::mem::take(&mut pass.depleted_chests),
                std::mem::take(&mut pass.activations),
                std::mem::take(&mut pass.pending_health),
                std::mem::take(&mut pass.object_owner_fields),
            )
        })
    })
    .flatten();
    drop(reads);
    drop(exit);
    if let Some((
        departures,
        combat_entries,
        pets,
        depleted_chests,
        activations,
        health,
        object_owner_fields,
    )) = pending
    {
        crate::PendingCast::check_departures(ctx, departures);
        for guid in combat_entries {
            crate::native::visibility::send_combat_entry(ctx, guid);
        }
        for guid in pets {
            if let Some(pet) = ctx
                .db
                .game_world_entity()
                .guid()
                .find(guid)
                .filter(|p| !p.dead)
            {
                crate::creatures::pet::finish_follow(ctx, pet);
            }
        }
        for guid in depleted_chests {
            crate::gameobject::finish_depleted_chest(ctx, guid);
        }
        crate::native::object::flush_activations(ctx, activations, object_owner_fields);
        for (guid, initial, maximum) in health {
            if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
                // Map::SendObjectUpdates ends this pass. Only a heal within it
                // can cancel the damage field. SetHealth still forces the maximum.
                if unit.is_player()
                    && initial == maximum
                    && unit.health == initial
                    && unit.max_health == maximum
                {
                    crate::native::health::send_maximum(ctx, &unit);
                } else {
                    crate::native::health::send(ctx, &unit);
                }
            }
        }
    }
    result
}

/// Keep health changes visible to spell logic immediately, but send the
/// resulting fields after spell logs at the end of the current pass.
pub(crate) fn defer_health_updates<T>(apply: impl FnOnce() -> T) -> T {
    with_open(|pass| pass.health_defer_depth += 1);
    let result = apply();
    with_open(|pass| pass.health_defer_depth -= 1);
    result
}

/// Runs `f` on the open pass; `None` outside a pass.
pub(crate) fn with_open<T>(f: impl FnOnce(&mut Pass) -> T) -> Option<T> {
    PASS.with(|pass| pass.borrow_mut().as_mut().map(f))
}

/// Conformance fixture builds compare a memo read with the rows now; other builds evaluate neither.
#[cfg_attr(
    not(feature = "conformance_test_fixture"),
    allow(unused_variables, clippy::extra_unused_type_parameters)
)]
pub(crate) fn audit<T: PartialEq + std::fmt::Debug>(
    what: &str,
    held: impl FnOnce() -> T,
    fresh: impl FnOnce() -> T,
) {
    #[cfg(feature = "conformance_test_fixture")]
    {
        let (held, fresh) = (held(), fresh());
        assert!(
            held == fresh,
            "stale pass memo for {what}: {held:?}, the rows read {fresh:?}"
        );
    }
}

pub(crate) struct Scope {
    reads: bool,
    auras: bool,
}

impl Drop for Scope {
    fn drop(&mut self) {
        if self.auras {
            AURAS.take();
        }
        if self.reads {
            READS.take();
        }
    }
}

/// Movement and combat share their Aura rows, even across casts.
pub(crate) fn hold_reads() -> impl Drop {
    let mut scope = hold_spell_reads();
    scope.auras = AURAS.with_borrow_mut(|rows| {
        let first = rows.is_none();
        rows.get_or_insert_with(HashMap::new);
        first
    });
    scope
}

// Extra spell scopes use ordered maps. Creating more HashMaps would change the
// iteration order of later health flushes, which controls packet order in WASM.
pub(crate) fn hold_spell_reads() -> Scope {
    READS.with_borrow_mut(|rows| {
        let reads = rows.is_none();
        rows.get_or_insert_with(Reads::default);
        Scope {
            reads,
            auras: false,
        }
    })
}

#[derive(Clone, Copy)]
pub(crate) enum Count {
    GroundAreas,
    Charms,
}

impl Count {
    fn slot(self, reads: &mut Reads) -> &mut Option<u64> {
        match self {
            Self::GroundAreas => &mut reads.ground_areas,
            Self::Charms => &mut reads.charms,
        }
    }

    pub(crate) fn read(self, count: impl Fn() -> u64) -> u64 {
        let n = READS.with_borrow_mut(|held| match held {
            Some(reads) => *self.slot(reads).get_or_insert_with(&count),
            None => count(),
        });
        audit("camera sources", || n, count);
        n
    }

    pub(crate) fn changed(self) {
        READS.with_borrow_mut(|held| {
            if let Some(reads) = held {
                *self.slot(reads) = None;
            }
        });
    }
}

/// Only a missing leg is shared. A delete or an update cannot turn a miss into a hit.
pub(crate) fn leg(ctx: &ReducerContext, guid: u64) -> Option<CreatureSpline> {
    read_leg(guid, || ctx.db.game_creature_spline().guid().find(guid))
}

fn read_leg(guid: u64, find: impl FnOnce() -> Option<CreatureSpline>) -> Option<CreatureSpline> {
    READS.with_borrow_mut(|held| {
        let Some(reads) = held else { return find() };
        if reads.without_leg.contains(&guid) {
            audit("absent leg", || true, || find().is_none());
            return None;
        }
        let leg = find();
        if leg.is_none() {
            reads.without_leg.insert(guid);
        }
        leg
    })
}

pub(crate) fn leg_started(guid: u64) {
    READS.with_borrow_mut(|held| {
        if let Some(reads) = held {
            reads.without_leg.remove(&guid);
        }
    });
}

fn scan(ctx: &ReducerContext, unit_guid: u64) -> impl Iterator<Item = Aura> {
    ctx.db.game_aura().by_target().filter(unit_guid)
}

fn unit_auras(ctx: &ReducerContext, unit_guid: u64) -> Option<Rc<[Aura]>> {
    let load = || scan(ctx, unit_guid).collect();
    let rows = AURAS.with_borrow_mut(|held| match held {
        Some(rows) => Some(rows.entry(unit_guid).or_insert_with(load).clone()),
        None => with_reads(|rows| {
            rows.spell_auras
                .entry(unit_guid)
                .or_insert_with(load)
                .clone()
        }),
    })?;
    let encoded = |rows: &mut dyn Iterator<Item = &Aura>| -> Vec<Vec<u8>> {
        rows.map(|aura| spacetimedb::sats::bsatn::to_vec(aura).unwrap_or_default())
            .collect()
    };
    audit(
        "a unit's Aura rows",
        || encoded(&mut rows.iter()),
        || {
            let fresh: Vec<Aura> = scan(ctx, unit_guid).collect();
            encoded(&mut fresh.iter())
        },
    );
    Some(rows)
}

enum Rows<S> {
    Held(Rc<[Aura]>, usize),
    Scanned(S),
}

impl<S: Iterator<Item = Aura>> Iterator for Rows<S> {
    type Item = Aura;

    fn next(&mut self) -> Option<Aura> {
        match self {
            Self::Held(rows, next) => {
                let aura = rows.get(*next).cloned();
                *next += 1;
                aura
            }
            Self::Scanned(scan) => scan.next(),
        }
    }
}

/// The unit's Aura rows in `by_target` order: read once per pass and again after a write to them.
pub(crate) fn auras_on(ctx: &ReducerContext, unit_guid: u64) -> impl Iterator<Item = Aura> {
    match unit_auras(ctx, unit_guid) {
        Some(rows) => Rows::Held(rows, 0),
        None => Rows::Scanned(scan(ctx, unit_guid)),
    }
}

/// A moved Aura can be missing from this target's rows. Its ID still finds it.
pub(crate) fn current_aura(ctx: &ReducerContext, aura: &Aura) -> Option<Aura> {
    let find = || ctx.db.game_aura().id().find(aura.id);
    let guid = &aura.target_guid;
    let held = AURAS.with_borrow(|held| match held {
        Some(rows) => rows.get(guid).cloned(),
        None => with_reads(|rows| rows.spell_auras.get(guid).cloned()).flatten(),
    });
    let Some(row) = held
        .as_ref()
        .and_then(|rows| rows.iter().find(|r| r.id == aura.id))
    else {
        return find();
    };
    let bytes = |a: &Aura| spacetimedb::sats::bsatn::to_vec(a).unwrap_or_default();
    audit(
        "a single Aura",
        || Some(bytes(row)),
        || find().as_ref().map(bytes),
    );
    Some(row.clone())
}

/// Drops the held Aura rows of a unit whose Aura rows changed.
pub(crate) fn forget_auras(unit_guid: u64) {
    #[cfg(feature = "conformance_test_fixture")]
    if KEEP_STALE_AURAS.with(std::cell::Cell::get) {
        return;
    }
    AURAS.with_borrow_mut(|rows| {
        if let Some(rows) = rows {
            rows.remove(&unit_guid);
        }
    });
    with_reads(|rows| rows.spell_auras.remove(&unit_guid));
}

fn with_reads<T>(f: impl FnOnce(&mut Reads) -> T) -> Option<T> {
    READS.with_borrow_mut(|rows| rows.as_mut().map(f))
}

pub(crate) fn with_catalogue<T>(
    f: impl FnOnce(&mut crate::combat::reads::Catalogue) -> T,
) -> Option<T> {
    with_reads(|rows| f(&mut rows.combat))
}

/// The current unit row, including changes from earlier hits in this pass.
pub(crate) fn unit(ctx: &ReducerContext, guid: u64) -> Option<Rc<WorldEntity>> {
    let find = || ctx.db.game_world_entity().guid().find(guid);
    let Some(held) = with_reads(|rows| rows.units.get(&guid).cloned()) else {
        return find().map(Rc::new);
    };
    let row = match held {
        Some(row) => row,
        None => {
            let row = Rc::new(find()?);
            with_reads(|rows| rows.units.insert(guid, row.clone()));
            row
        }
    };
    let encoded = |row: Option<&WorldEntity>| {
        row.map(|row| spacetimedb::sats::bsatn::to_vec(row).unwrap_or_default())
    };
    audit(
        "a unit row",
        || encoded(Some(&row)),
        || encoded(find().as_ref()),
    );
    Some(row)
}

pub(crate) fn owned_unit(ctx: &ReducerContext, guid: u64) -> Option<WorldEntity> {
    if READS.with_borrow(Option::is_some) {
        unit(ctx, guid).map(Rc::unwrap_or_clone)
    } else {
        ctx.db.game_world_entity().guid().find(guid)
    }
}

/// Holds a row a pass has just read or written.
pub(crate) fn hold_unit(row: WorldEntity) {
    with_reads(|rows| rows.units.insert(row.guid, Rc::new(row)));
}

/// Drops the previous row and reports whether the pass was holding it.
pub(crate) fn forget_unit(guid: u64) -> bool {
    #[cfg(feature = "conformance_test_fixture")]
    if KEEP_STALE_UNITS.with(std::cell::Cell::get) {
        return false;
    }
    with_reads(|rows| rows.units.remove(&guid).is_some()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starting_a_leg_makes_a_nested_pass_read_it_again() {
        let _pass = hold_reads();
        assert!(read_leg(7, || None).is_none());
        let _nested = hold_reads();
        leg_started(7);
        let mut read = false;
        assert!(read_leg(7, || {
            read = true;
            None
        })
        .is_none());
        assert!(read);
    }

    #[test]
    fn a_charm_can_start_and_end_in_one_pass() {
        let _pass = hold_reads();
        assert_eq!(Count::Charms.read(|| 0), 0);
        Count::Charms.changed();
        assert_eq!(Count::Charms.read(|| 1), 1);
        Count::Charms.changed();
        assert_eq!(Count::Charms.read(|| 0), 0);
    }
}

#[cfg(feature = "conformance_test_fixture")]
mod fixture {
    use spacetimedb::{reducer, ReducerContext};

    use crate::Aura;

    /// Must trap: reads a unit's Auras, writes one through `writer` without its clear, reads again.
    #[reducer]
    pub fn debug_audit_missing_aura_clear(
        ctx: &ReducerContext,
        unit_guid: u64,
        writer: String,
    ) -> Result<(), String> {
        crate::helpers::require_operator(ctx)?;
        let write: fn(&ReducerContext, Aura) = match writer.as_str() {
            "insert" => |ctx, aura| {
                Aura {
                    id: 0,
                    slot: aura.slot.wrapping_add(1),
                    ..aura
                }
                .insert(ctx);
            },
            "insert_from_item" => |ctx, aura| {
                Aura {
                    id: 0,
                    slot: aura.slot.wrapping_add(1),
                    ..aura
                }
                .insert_from_item(ctx, 0);
            },
            "update" => |ctx, aura| {
                Aura {
                    amount: aura.amount + 1,
                    ..aura
                }
                .update(ctx);
            },
            "delete" => |ctx, aura| {
                Aura::delete(ctx, aura.id);
            },
            _ => return Err(format!("unknown writer {writer}")),
        };
        struct KeepStale;
        impl Drop for KeepStale {
            fn drop(&mut self) {
                super::KEEP_STALE_AURAS.with(|keep| keep.set(false));
            }
        }
        super::run(ctx, || {
            let held: Vec<Aura> = super::auras_on(ctx, unit_guid).collect();
            let aura = held.last().cloned().ok_or("the unit holds no Aura")?;
            {
                super::KEEP_STALE_AURAS.with(|keep| keep.set(true));
                let _reset = KeepStale;
                write(ctx, aura);
            }
            let _ = super::auras_on(ctx, unit_guid).count();
            Err(format!("the audit missed a stale read after {writer}"))
        })
    }

    /// Refuses unless a pass's reads see charges spent while iterating and an Aura moved away.
    #[reducer]
    pub fn debug_audit_aura_writes(
        ctx: &ReducerContext,
        unit_guid: u64,
        other_guid: u64,
    ) -> Result<(), String> {
        crate::helpers::require_operator(ctx)?;
        super::run(ctx, || {
            let charged = |guid: u64| -> Vec<u8> {
                super::auras_on(ctx, guid)
                    .filter(|aura| aura.proc_charges > 0)
                    .map(|aura| aura.proc_charges)
                    .collect()
            };
            let before = charged(unit_guid);
            if before.is_empty() {
                return Err("the unit holds no charged Aura".to_string());
            }
            for aura in super::auras_on(ctx, unit_guid) {
                if aura.proc_charges > 0 {
                    Aura {
                        proc_charges: aura.proc_charges - 1,
                        ..aura
                    }
                    .update(ctx);
                }
            }
            let spent: Vec<u8> = before.iter().map(|charges| charges - 1).collect();
            if charged(unit_guid) != spent.into_iter().filter(|&c| c > 0).collect::<Vec<_>>() {
                return Err("a read after spending charges missed a spend".to_string());
            }
            let other_before = super::auras_on(ctx, other_guid).count();
            let moved = super::auras_on(ctx, unit_guid)
                .last()
                .ok_or("the unit holds no Aura")?;
            Aura {
                target_guid: other_guid,
                ..moved
            }
            .update(ctx);
            if super::auras_on(ctx, other_guid).count() != other_before + 1
                || super::auras_on(ctx, unit_guid).any(|aura| aura.id == moved.id)
            {
                return Err("a read after moving an Aura saw the old target".to_string());
            }
            Ok(())
        })
    }

    /// Must trap: reads a unit row, writes it through `writer` without its clear, reads again.
    #[reducer]
    pub fn debug_audit_missing_unit_clear(
        ctx: &ReducerContext,
        unit_guid: u64,
        writer: String,
    ) -> Result<(), String> {
        crate::helpers::require_operator(ctx)?;
        let write: fn(&ReducerContext, crate::WorldEntity) = match writer.as_str() {
            "update" => |ctx, row| {
                crate::WorldEntity {
                    health: row.health.saturating_sub(1).max(1),
                    ..row
                }
                .update(ctx);
            },
            "delete" => |ctx, row| {
                crate::WorldEntity::delete(ctx, row.guid);
            },
            _ => return Err(format!("unknown writer {writer}")),
        };
        struct KeepStale;
        impl Drop for KeepStale {
            fn drop(&mut self) {
                super::KEEP_STALE_UNITS.with(|keep| keep.set(false));
            }
        }
        super::run(ctx, || {
            super::unit(ctx, unit_guid).ok_or("no unit row")?;
            let row = crate::helpers::live_entity(ctx, unit_guid)?;
            {
                super::KEEP_STALE_UNITS.with(|keep| keep.set(true));
                let _reset = KeepStale;
                write(ctx, row);
            }
            let _ = super::unit(ctx, unit_guid);
            Err(format!("the audit missed a stale unit row after {writer}"))
        })
    }
}
