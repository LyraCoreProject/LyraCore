#![cfg_attr(not(has_packages), allow(dead_code, unused_imports))]

use spacetimedb::{ReducerContext, Table, TimeDuration};

use crate::creatures::GLOBAL_TICK_INSTANCE;
use crate::game_creature_move_schedule;
use crate::game_world_entity;
use crate::import_meta::game_import_meta;

pub(crate) use crate::threat::top_threat_target;

pub(crate) use crate::account_ownership::SessionActor;
pub(crate) use crate::combat::{
    apply_hit, enter_combat, final_damage, kill_creature, Hit, HitSource,
};
pub(crate) use crate::creatures::{
    build_creature_from_template as build_creature_entity, despawn_creature_entity,
    insert_creature_entity,
};
pub(crate) use crate::group::sync_group_mirror;
pub(crate) use crate::items::{grant_item, remove_items};
pub(crate) use crate::loot::tag::clear as clear_loot_tag;
pub(crate) use crate::nav::record_change as record_navigation_change;
pub(crate) use crate::nav::{
    clear_fixture_cells as clear_navigation_cells, fixture_cell as navigation_cell,
    put_fixture_cells as put_navigation_cells, remove_fixture_cells as remove_navigation_cells,
    NavigationFixtureCell,
};
pub(crate) use crate::spell::{
    cast_triggered, forget_spell, learn_spell, start_creature_spell, CreatureSpellCasterAdmission,
    CreatureSpellStart, CreatureSpellStartMode, CreatureSpellTarget,
};
pub(crate) use crate::terrain::{put_fixture_cells as put_terrain_cells, TerrainFixtureCell};
pub(crate) use crate::time::timer_never;
pub(crate) use crate::xp::grant_xp;

/// Weapon damage folded through the target's absorbs; Packages deal physical damage here.
pub(crate) fn fold_incoming_damage(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
    rolled: u32,
) -> (u32, u32) {
    crate::combat::fold_incoming_damage(
        ctx,
        attacker_guid,
        target_guid,
        rolled,
        crate::spell::SCHOOL_MASK_PHYSICAL,
        0,
    )
}

pub(crate) fn base_spell(spell_id: u32, name: &str) -> crate::Spell {
    crate::Spell::blank(spell_id, name)
}

pub(crate) fn base_effect(spell_id: u32, effect_index: u8) -> crate::SpellEffect {
    crate::SpellEffect::blank(spell_id, effect_index)
}

pub(crate) fn do_cancel_aura(
    ctx: &ReducerContext,
    player_guid: u64,
    spell_id: u32,
) -> Result<(), String> {
    crate::spell::do_cancel_aura(ctx, player_guid, spell_id).map_err(String::from)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_move_spline(
    ctx: &ReducerContext,
    guid: u64,
    start: (f32, f32, f32),
    destination: (f32, f32, f32),
    duration_ms: u32,
    run: bool,
    spline_id: u32,
    map_id: u32,
    instance_id: u64,
    grid: (i32, i32),
) {
    crate::CreatureSpline {
        guid,
        start_micros: crate::time::now(ctx).to_micros_since_unix_epoch() as u64,
        dur_ms: duration_ms,
        sx: start.0,
        sy: start.1,
        sz: start.2,
        dx: destination.0,
        dy: destination.1,
        dz: destination.2,
        map_id,
        instance_id,
        grid_x: grid.0,
        grid_y: grid.1,
        cell: lyracore_shared::spatial::grid_cell_id(grid.0, grid.1),
        spline_id,
        run,
        facing: false,
        facing_angle: 0.0,
        path: None,
        back_off_from: 0,
        inform_point: None,
        flying: false,
        ignore_ground: false,
        scripted_point: false,
        charge_victim: 0,
        walk_speed: lyracore_shared::constants::speeds::WALK,
    }
    .replace(ctx);
}

pub fn apply_damage(
    ctx: &ReducerContext,
    target_guid: u64,
    amount: u32,
    attacker_guid: u64,
) -> Result<(), String> {
    let target = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target_guid)
        .ok_or_else(|| format!("no live entity for guid {target_guid}"))?;
    if target.dead {
        return Err("target is dead".to_string());
    }
    let capped = amount.min(target.health.saturating_sub(1));
    crate::combat::resolve_damage(
        ctx,
        attacker_guid,
        target_guid,
        capped,
        crate::spell::SCHOOL_MASK_PHYSICAL,
        0,
    )
    .land(
        ctx,
        attacker_guid,
        target_guid,
        crate::combat::Hit::weapon(crate::combat::HitSource::MainHand, false),
    );
    Ok(())
}

pub fn remove_live_character(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    let entity = crate::helpers::live_entity(ctx, character_guid)?;
    if !entity.is_player() {
        return Err(format!("live entity {character_guid} is not a Character"));
    }
    crate::character::remove_live_character(
        ctx,
        entity,
        crate::character::CharacterDeparture::Logout,
    );
    Ok(())
}

/// Import stamps that a new Realm carries before any import.
const STAMPS_OF_A_NEW_REALM: [&str; 2] = [
    crate::weather::WEATHER_SEED_FAMILY,
    crate::client_state::BACKFILL_FAMILY,
];

pub fn require_no_imported_content(ctx: &ReducerContext) -> Result<(), String> {
    match ctx
        .db
        .game_import_meta()
        .iter()
        .find(|row| !STAMPS_OF_A_NEW_REALM.contains(&row.family.as_str()))
    {
        Some(import) => Err(format!(
            "fixture refuses imported content ({})",
            import.family
        )),
        None => Ok(()),
    }
}

pub fn client_cast(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    target_guid: u64,
) -> Result<(), String> {
    crate::gw::gw_cast_at(
        ctx,
        SessionActor {
            guid: caster_guid,
            ownership: None,
        },
        spell_id,
        target_guid,
    )
}

pub fn admit_to_instance(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    instance_id: u64,
    party_id: u64,
    request_actor: SessionActor,
) -> Result<(), String> {
    crate::instance::ensure_instance(ctx, instance_id, map_id, party_id, request_actor)?;
    let admitted = crate::instance::resolve_or_create_instance(ctx, character_guid, map_id)?;
    if admitted != instance_id {
        return Err(format!(
            "fixture entry resolved instance {admitted}, not {instance_id}"
        ));
    }
    Ok(())
}

pub fn record_completed_transfer(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    instance_id: u64,
) {
    crate::realm_core::record_shard(ctx, character_guid, map_id, instance_id);
}

pub fn declare_next_movement_tick(ctx: &ReducerContext, delay: TimeDuration) -> Result<(), String> {
    let schedules = ctx.db.game_creature_move_schedule();
    let mut rows = schedules.iter().take(2);
    let (Some(mut tick), None) = (rows.next(), rows.next()) else {
        return Err("fixture requires exactly one creature movement tick".to_string());
    };
    if tick.instance_id != GLOBAL_TICK_INSTANCE {
        return Err("fixture requires the catch-all creature movement tick".to_string());
    }
    let at = crate::time::now(ctx)
        .checked_add(delay)
        .ok_or("fixture movement tick timestamp exhausted")?;
    tick.scheduled_at = crate::time::schedule_time(ctx, at);
    schedules.scheduled_id().update(tick);
    Ok(())
}
