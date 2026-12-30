use std::cell::RefCell;
use std::rc::Rc;

use spacetimedb::{table, ReducerContext, Table};

use crate::compact::special;
use crate::game_aura;
use crate::game_creature_template;
use crate::game_player_spell;
use crate::game_spell;
use crate::game_world_entity;
use crate::items::tables::game_item_set_bonus;
use crate::outside_writes::Derived;
use crate::spell::movement::MovementSpell;
use crate::spell::tables::{game_spell_area, game_spell_form, SPELL_ATTR_ONLY_OUTDOORS};
use crate::spell::{CastGateRefusal, CastRefusalReason, A_MOD_SPEED, A_MOUNTED, SPEED_MOUNTED};
use crate::transport::{game_transport, TransportPassenger};
use crate::Spell;
use crate::WorldEntity;

/// Transformed displays with an extended record and no model/race veto.
#[table(accessor = game_mountable_display)]
pub struct MountableDisplay {
    #[primary_key]
    pub display_id: u32,
}

crate::outside_table_catalog!(game_mountable_display);

fn display_blocks_mounting(display: u32, native: u32, mountable: impl FnOnce(u32) -> bool) -> bool {
    display != native && !mountable(display)
}

fn disallowed_mount_form(ctx: &ReducerContext, caster: &WorldEntity) -> bool {
    crate::form::blocks_mounting(ctx, caster.guid)
        || display_blocks_mounting(caster.display_id, caster.native_display_id, |id| {
            ctx.db
                .game_mountable_display()
                .display_id()
                .find(id)
                .is_some()
        })
}

pub(crate) fn mount_aura_moves_mount(eff_kind: u8, eff_p0: i32) -> bool {
    eff_kind == A_MOUNTED || (eff_kind == A_MOD_SPEED && eff_p0 == SPEED_MOUNTED as i32)
}

pub(crate) fn projected_mount_display(effects: impl IntoIterator<Item = (u8, i32)>) -> u32 {
    effects
        .into_iter()
        .find(|(kind, _)| *kind == A_MOUNTED)
        .map(|(_, p0)| p0.max(0) as u32)
        .unwrap_or(0)
}

// The aura set owns mounted state; mount_display_id is only its projection.
pub(crate) fn active_mount_spell(ctx: &ReducerContext, guid: u64) -> Option<u32> {
    ctx.db
        .game_aura()
        .by_target()
        .filter(&guid)
        .filter(|a| a.eff_kind == A_MOUNTED)
        .min_by_key(|a| a.id)
        .map(|a| a.spell_id)
}

pub(crate) fn recompute_mount(ctx: &ReducerContext, guid: u64) {
    if crate::taxi::is_in_flight(ctx, guid) {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(mut e) = entities.guid().find(guid) else {
        return;
    };
    let display = projected_mount_display(ctx.db.game_aura().by_target().filter(&guid).map(|a| {
        // HandleAuraMounted reads a creature entry. Authored mounts may supply
        // a display directly. Keep the same model across projection rebuilds.
        let display = if a.eff_kind == A_MOUNTED && a.eff_p0_kind == crate::spell::P_ENTRY {
            ctx.db
                .game_creature_template()
                .entry()
                .find(a.eff_p0 as u32)
                .map_or(0, |template| {
                    crate::creatures::catalogue::display(ctx, &template, a.eff_p1 as u32).0 as i32
                })
        } else {
            a.eff_p0
        };
        (a.eff_kind, display)
    }));
    let speed_bp = (crate::modifiers::run_speed(1.0, crate::modifiers::aura_amounts(ctx, guid))
        * 10_000.0)
        .round() as u32;
    if e.mount_display_id == display && e.run_speed_mult_bp == speed_bp {
        return;
    }
    let mounted_changed = (e.mount_display_id != 0) != (display != 0);
    e.mount_display_id = display;
    e.run_speed_mult_bp = speed_bp;
    let e = e.update(ctx);
    if mounted_changed {
        crate::creatures::pet::owner_mount_changed(ctx, &e);
        if e.is_player() {
            crate::native::taxi::mount_changed(ctx, guid, display != 0);
        }
    }
}

pub(crate) fn dismount(ctx: &ReducerContext, guid: u64) {
    if crate::taxi::is_in_flight(ctx, guid) {
        return;
    }
    let Some(spell_id) = active_mount_spell(ctx, guid) else {
        return;
    };
    let mount: Vec<_> = crate::spell::auras_on(ctx, guid)
        .filter(|a| a.spell_id == spell_id)
        .collect();
    crate::spell::shed_auras(ctx, mount);
}

pub(crate) fn restore_mount_on_rebuild(ctx: &ReducerContext, guid: u64) {
    if active_mount_spell(ctx, guid).is_some() {
        recompute_mount(ctx, guid);
    }
}

/// The dungeon and raid maps vmangos `Map::IsMountAllowed` still lets a Character ride on.
const MOUNTABLE_INSTANCE_MAPS: [u32; 4] = [209, 269, 309, 509];
const BOOTY_BAY_AREA: u32 = 35;
const AHN_QIRAJ_MAP: u32 = 531;
/// vmangos `Player::IsOutdoorOnTransport`: where a ship or zeppelin takes a mount, as
/// (Transport display id, deck offset, radius).
const TRANSPORT_MOUNT_SPOTS: [(u32, [f32; 3], f32); 4] = [
    (3015, [6.21, 0.12, 14.05], 1.1),
    (3015, [-10.46, 6.62, 17.77], 1.0),
    (3015, [1.55, -4.51, 11.30], 0.5),
    (3031, [-21.77, -7.90, -13.27], 1.1),
];

pub(crate) fn required_area(ctx: &ReducerContext, spell: u32) -> u32 {
    ctx.db
        .game_spell_area()
        .by_spell()
        .filter(spell)
        .min_by_key(|row| row.id)
        .map_or(0, |row| row.area_id)
}

fn area_match(required: u32, area: Option<u32>, zone: Option<u32>) -> bool {
    area == Some(required) || zone == Some(required)
}

// SpellMgr::GetSpellAllowedInLocationError precedes the ordinary dungeon mount check.
// The source defines all five temple mounts by zone, including the black tank's inner cast.
fn mount_location_refusal(
    ctx: &ReducerContext,
    spell_id: u32,
    triggered: bool,
    map_id: u32,
    [x, y, z]: [f32; 3],
) -> Option<CastRefusalReason> {
    use crate::game_area;
    let area = crate::terrain::area_id_at_height(ctx, map_id, x, y, z);
    let areas = ctx.db.game_spell_area();
    let index = areas.by_spell();
    let mut requirements = index.filter(spell_id).peekable();
    if requirements.peek().is_some() {
        let zone = area
            .and_then(|id| ctx.db.game_area().id().find(id))
            .map(|row| crate::terrain::zone_of(&row));
        // Without a terrain cell, use the dungeon's imported top-level zone.
        let missing_cell = area.is_none() && crate::instance::dungeon_row(ctx, map_id).is_some();
        if !requirements.any(|row| {
            area_match(row.area_id, area, zone)
                || (missing_cell
                    && ctx
                        .db
                        .game_area()
                        .id()
                        .find(row.area_id)
                        .is_some_and(|a| a.map_id == map_id && a.parent_area_id == 0))
        }) {
            return Some(CastRefusalReason::RequiresArea);
        }
    } else if !triggered
        && !MOUNTABLE_INSTANCE_MAPS.contains(&map_id)
        && crate::instance::dungeon_row(ctx, map_id).is_some()
    {
        return Some(CastRefusalReason::NoMountsAllowed);
    }
    (area == Some(BOOTY_BAY_AREA)).then_some(CastRefusalReason::NoMountsAllowed)
}

fn is_off_mount_spot(ctx: &ReducerContext, passenger: &TransportPassenger) -> bool {
    let display = ctx
        .db
        .game_transport()
        .entry()
        .find(passenger.transport_entry)
        .map(|transport| transport.display_id);
    !TRANSPORT_MOUNT_SPOTS
        .iter()
        .any(|&(spot_display, [x, y, z], radius)| {
            display == Some(spot_display)
                && (passenger.x - x)
                    .hypot(passenger.y - y)
                    .hypot(passenger.z - z)
                    < radius
        })
}

/// Aboard a moving Transport only its mounting spots count as outdoors.
fn indoors(ctx: &ReducerContext, guid: u64, map_id: u32, [x, y, z]: [f32; 3]) -> bool {
    match crate::transport::passenger(ctx, guid) {
        Some(passenger) => is_off_mount_spot(ctx, &passenger),
        None => crate::vmap::is_indoor(ctx, map_id, x, y, z),
    }
}

/// Passive grants on learning, equipping and Form entry bypass Spell::CheckCast.
pub(crate) fn indoors_for_passive(ctx: &ReducerContext, guid: u64) -> bool {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return false;
    };
    if !unit.is_player() {
        return false;
    }
    let at = crate::world::position(ctx, &unit);
    indoors(ctx, guid, unit.map_id, [at.x, at.y, at.z]) && !crate::auth::is_game_master(ctx, guid)
}

/// vmangos Player::CheckAreaExploreAndOutdoor runs even in an already explored area.
/// Dungeon restrictions apply independently on a far teleport, including during world transfer.
pub(crate) fn check_area_auras(
    ctx: &ReducerContext,
    guid: u64,
    map_id: u32,
    position: [f32; 3],
    far_teleport: bool,
) {
    let unit = crate::pass::unit(ctx, guid);
    if unit.as_ref().is_none_or(|unit| unit.mount_display_id != 0)
        && active_mount_spell(ctx, guid).is_some_and(|id| {
            mount_location_refusal(ctx, id, !far_teleport, map_id, position).is_some()
        })
    {
        dismount(ctx, guid);
    }
    if unit
        .as_ref()
        .is_some_and(|unit| unit.dead || unit.is_flying())
        || crate::native::cinematic_active(ctx, guid)
    {
        return;
    }
    if indoors(ctx, guid, map_id, position) {
        let ended: Vec<_> = crate::spell::auras_on(ctx, guid)
            .filter(|aura| MovementSpell::get(ctx, aura.spell_id).outdoors_only)
            .collect();
        if !ended.is_empty() && !crate::auth::is_game_master(ctx, guid) {
            crate::spell::shed_auras(ctx, ended);
        }
    } else if let Some(unit) = unit {
        restore_outdoor_passives(ctx, &unit);
    }
}

/// Whether the Character knows a passive Spell that only works outdoors.
pub(crate) fn knows_outdoor_passive(ctx: &ReducerContext, guid: u64) -> bool {
    let mut known = ctx.db.game_player_spell().by_character().filter(guid);
    known.any(|row| MovementSpell::get(ctx, row.spell_id).outdoor_passive)
}

/// The Item sets that can give a passive of this kind. `None` where a held list can be stale.
fn outdoor_sets(ctx: &ReducerContext) -> Option<Rc<[u32]>> {
    thread_local! {
        static SETS: RefCell<Derived<Option<Rc<[u32]>>>> = RefCell::default();
    }
    let bonuses = ctx.db.game_item_set_bonus();
    let revision = [bonuses.revision(), ctx.db.game_spell().revision()];
    let revision: u64 = revision.into_iter().sum::<Option<u64>>()?;
    let load = || -> Rc<[u32]> {
        let outdoor = |id| MovementSpell::get(ctx, id).outdoor_passive;
        let gives = bonuses.iter().filter(|bonus| outdoor(bonus.spell_id));
        gives.map(|bonus| bonus.set_id).collect()
    };
    let held = |held: &mut Derived<Option<Rc<[u32]>>>| {
        let sets = held.at(Some(revision)).get_or_insert_with(load);
        sets.clone()
    };
    let sets = SETS.with_borrow_mut(held);
    crate::pass::audit("sets with outdoor passives", || sets.clone(), load);
    Some(sets)
}

pub(crate) fn may_wear_outdoor_set(ctx: &ReducerContext, guid: u64) -> bool {
    outdoor_sets(ctx).is_none_or(|sets| crate::items::wears_any_set(ctx, guid, &sets))
}

fn restore_outdoor_passives(ctx: &ReducerContext, unit: &WorldEntity) {
    let guid = unit.guid;
    let known = special::ask(ctx, guid, special::OUTDOOR_SPELL, || {
        knows_outdoor_passive(ctx, guid)
    });
    let known = known.then(|| ctx.db.game_player_spell().by_character().filter(guid));
    let known = known.into_iter().flatten().map(|row| row.spell_id);
    let sets = special::ask(ctx, guid, special::OUTDOOR_SET, || {
        may_wear_outdoor_set(ctx, guid)
    });
    let sets = sets.then(|| crate::items::worn_set_spells(ctx, guid));
    for id in known.chain(sets.into_iter().flatten()) {
        if !MovementSpell::get(ctx, id).outdoor_passive || crate::spell::has_aura(ctx, guid, id) {
            continue;
        }
        let Some(spell) = ctx
            .db
            .game_spell()
            .spell_id()
            .find(id)
            .filter(crate::Spell::outdoor_passive)
        else {
            continue;
        };
        if ctx
            .db
            .game_spell_form()
            .by_spell()
            .filter(id)
            .next()
            .is_some()
        {
            let form = crate::form::active_form(ctx, guid).map(|form| form.form_id);
            if !spell.applies_on_form_entry(crate::spell::FormRequirement::of(ctx, id, form)) {
                continue;
            }
        }
        crate::spell::cast::resolve::apply_outdoor_passive(ctx, spell, unit);
    }
}

fn is_submerged_here(ctx: &ReducerContext, entity: &WorldEntity) -> bool {
    let at = crate::world::position(ctx, entity);
    entity.movement_flags & lyracore_shared::movement_flags::SWIMMING != 0
        && crate::terrain::liquid_level_at(ctx, entity.map_id, at.x, at.y)
            .is_some_and(|level| at.z + 2.0 < level)
}

fn tank_map_refuses(map: u32, triggered: bool, dungeon: impl FnOnce() -> bool) -> bool {
    !triggered && map != AHN_QIRAJ_MAP && !MOUNTABLE_INSTANCE_MAPS.contains(&map) && dungeon()
}

// SummonBlackQirajiBattleTankScript runs before the scripted effect chooses its mount.
pub(crate) fn check_battle_tank(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    triggered: bool,
) -> Result<(), CastGateRefusal> {
    if caster.mount_display_id != 0 {
        let spells: Vec<_> = crate::spell::auras_on(ctx, caster.guid)
            .filter(|a| a.eff_kind == A_MOUNTED)
            .map(|a| a.spell_id)
            .collect();
        let rows = crate::spell::auras_on(ctx, caster.guid)
            .filter(|a| spells.contains(&a.spell_id))
            .collect();
        crate::spell::shed_auras(ctx, rows);
        return Err(CastGateRefusal::other(
            CastRefusalReason::Unreported,
            "battle tank dismounted",
        ));
    }
    if is_submerged_here(ctx, caster)
        || (!caster.is_player()
            && caster.movement_flags & lyracore_shared::movement_flags::SWIMMING != 0)
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::MountInDeepWater,
            "you cannot mount in water",
        ));
    }
    let at = crate::world::position(ctx, caster);
    if (caster.is_player()
        && (crate::transport::passenger(ctx, caster.guid).is_some()
            || tank_map_refuses(caster.map_id, triggered, || {
                crate::instance::dungeon_row(ctx, caster.map_id).is_some()
            })))
        || crate::terrain::area_id_at_height(ctx, caster.map_id, at.x, at.y, at.z)
            == Some(BOOTY_BAY_AREA)
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::NoMountsAllowed,
            "you cannot mount here",
        ));
    }
    if disallowed_mount_form(ctx, caster) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::NotShapeshift,
            "you cannot mount in this Form",
        ));
    }
    Ok(())
}

/// Asks no riding skill, as vmangos `Spell::CheckCast`: the mount item's required skill does.
pub(crate) fn check_mount_cast(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &Spell,
    triggered: bool,
) -> Result<(), CastGateRefusal> {
    if !caster.is_player() {
        return Ok(());
    }
    if caster.dead || caster.player_flags & lyracore_shared::constants::player_flags::GHOST != 0 {
        return Err(CastGateRefusal::other(
            CastRefusalReason::MountWhileDead,
            "you cannot mount while dead",
        ));
    }
    if is_submerged_here(ctx, caster) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::MountInDeepWater,
            "you cannot mount in deep water",
        ));
    }
    let at = crate::world::position(ctx, caster);
    if spell.attributes & SPELL_ATTR_ONLY_OUTDOORS != 0
        && crate::vmap::is_indoor(ctx, caster.map_id, at.x, at.y, at.z)
        && !crate::auth::is_game_master(ctx, caster.guid)
    {
        return Err(CastGateRefusal::other(
            CastRefusalReason::MountIndoors,
            "you cannot mount indoors",
        ));
    }
    let off_mount_spot = crate::transport::passenger(ctx, caster.guid)
        .is_some_and(|passenger| is_off_mount_spot(ctx, &passenger));
    if let Some(reason) = mount_location_refusal(
        ctx,
        spell.spell_id,
        triggered,
        caster.map_id,
        [at.x, at.y, at.z],
    ) {
        let message = match reason {
            CastRefusalReason::NoMountsAllowed => "you cannot mount here",
            _ => "mount spell is not allowed in this area",
        };
        return Err(CastGateRefusal::other(reason, message));
    }
    if off_mount_spot {
        return Err(CastGateRefusal::other(
            CastRefusalReason::NoMountsAllowed,
            "you cannot mount here",
        ));
    }
    if disallowed_mount_form(ctx, caster) {
        return Err(CastGateRefusal::other(
            CastRefusalReason::NotShapeshift,
            "you cannot mount in this Form",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spell::{A_MOD_SPEED, A_MOD_STAT, A_MOUNTED, A_PERIODIC_DAMAGE, SPEED_MOUNTED};

    #[test]
    fn mounts_check_only_transformed_displays_and_refuse_missing_extensions() {
        assert!(!display_blocks_mounting(49, 49, |_| panic!(
            "native display"
        )));
        assert!(display_blocks_mounting(304, 49, |_| false));
        assert!(!display_blocks_mounting(50, 49, |id| id == 50));
    }

    #[test]
    fn temple_mounts_match_area_or_parent_zone_but_not_the_ruins() {
        assert!(area_match(3428, Some(3428), None));
        assert!(area_match(3428, Some(9999), Some(3428)));
        assert!(!area_match(3428, Some(3429), Some(3429)));
        assert!(!area_match(3428, None, None));
    }

    #[test]
    fn black_battle_tank_allows_the_temple_and_triggered_mounts_in_dungeons() {
        assert!(!tank_map_refuses(531, false, || true));
        assert!(!tank_map_refuses(509, false, || true));
        assert!(tank_map_refuses(469, false, || true));
        assert!(!tank_map_refuses(469, true, || true));
        assert!(!tank_map_refuses(1, false, || false));
    }

    #[test]
    fn projected_mount_display_reads_the_mount_aura_only() {
        assert_eq!(projected_mount_display([]), 0);
        assert_eq!(
            projected_mount_display([(A_MOD_STAT, 5), (A_PERIODIC_DAMAGE, 12)]),
            0
        );
        assert_eq!(
            projected_mount_display([(A_MOD_SPEED, SPEED_MOUNTED as i32), (A_MOUNTED, 1147)]),
            1147
        );
        assert_eq!(projected_mount_display([(A_MOUNTED, -3)]), 0);
    }

    #[test]
    fn projected_mount_display_is_deterministic_with_a_stray_second_mount() {
        assert_eq!(
            projected_mount_display([(A_MOUNTED, 1147), (A_MOUNTED, 2404)]),
            1147
        );
    }
}
