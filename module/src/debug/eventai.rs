use lyracore_package_delta::packed_creature_spawn_guid;
use spacetimedb::{reducer, ReducerContext, Table};

use crate::{
    game_creature_ai_relay_arrival, game_creature_spline, game_encounter_equip, game_world_entity,
};

const FIXTURE_OWNER_ENTRY: u32 = lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
const FIXTURE_OWNER_GUID: u64 = packed_creature_spawn_guid(FIXTURE_OWNER_ENTRY, 1);

#[reducer]
pub fn debug_verify_eventai_spell_guardian_cleanup(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::creatures::replace_relay_catalogue_for_debug(ctx, "")?;
    let owner = ctx
        .db
        .game_world_entity()
        .guid()
        .find(FIXTURE_OWNER_GUID)
        .ok_or_else(|| "fixture EventAI owner is unavailable".to_string())?;

    let ordinary_summon = crate::encounter::spawn_wave(
        ctx,
        owner.instance_id,
        90_001,
        owner.map_id,
        &[FIXTURE_OWNER_ENTRY],
        owner.x + 2.0,
        owner.y,
        owner.z,
        owner.orientation,
    )
    .into_iter()
    .next()
    .ok_or_else(|| "ordinary EventAI summon fixture was not materialized".to_string())?;
    crate::creatures::mark_summon_origin_for_debug(ctx, ordinary_summon, FIXTURE_OWNER_GUID);

    crate::creatures::summon_pet(ctx, FIXTURE_OWNER_GUID, FIXTURE_OWNER_ENTRY, 0);
    let guardian = crate::creatures::pet_of(ctx, FIXTURE_OWNER_GUID)
        .ok_or_else(|| "spell-created guardian was not materialized".to_string())?;
    crate::creatures::remove_guardians(ctx, FIXTURE_OWNER_GUID, 0)?;
    if crate::creatures::pet_of(ctx, FIXTURE_OWNER_GUID).is_some()
        || ctx
            .db
            .game_world_entity()
            .guid()
            .find(guardian.guid)
            .is_some()
    {
        return Err("action 56 left the spell-created guardian live".to_string());
    }
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(ordinary_summon)
        .is_none()
    {
        return Err("action 56 removed an ordinary EventAI summon".to_string());
    }

    let missing =
        crate::creatures::replace_single_relay_for_debug(ctx, 90_001, "set-equipment:0:999999:0:0")
            .expect_err("a missing relay equipment item must refuse the catalogue");
    if !missing.contains("item_template:999999 is missing") {
        return Err(format!("unexpected missing-item refusal: {missing}"));
    }

    let catalogue_version =
        crate::creatures::replace_single_relay_for_debug(ctx, 90_001, "set-equipment:0:50:50:0")?;
    crate::creatures::start_imported_relay(
        ctx,
        90_001,
        FIXTURE_OWNER_GUID,
        FIXTURE_OWNER_GUID,
        1,
        catalogue_version,
    )?;
    let equipment = ctx
        .db
        .game_encounter_equip()
        .creature_guid()
        .find(FIXTURE_OWNER_GUID)
        .ok_or_else(|| "item-backed relay did not project equipment".to_string())?;
    if (equipment.main_hand, equipment.off_hand, equipment.ranged) != (1_542, 1_542, 0) {
        return Err(format!(
            "item-backed relay projected unexpected displays: ({}, {}, {})",
            equipment.main_hand, equipment.off_hand, equipment.ranged
        ));
    }

    let catalogue_version =
        crate::creatures::replace_single_relay_for_debug(ctx, 90_001, "set-equipment:0:0:-1:50")?;
    crate::creatures::start_imported_relay(
        ctx,
        90_001,
        FIXTURE_OWNER_GUID,
        FIXTURE_OWNER_GUID,
        1,
        catalogue_version,
    )?;
    let equipment = ctx
        .db
        .game_encounter_equip()
        .creature_guid()
        .find(FIXTURE_OWNER_GUID)
        .ok_or_else(|| "partial equipment change lost the kept slot".to_string())?;
    if (equipment.main_hand, equipment.off_hand, equipment.ranged) != (0, 1_542, 1_542)
        || (
            equipment.main_hand_item,
            equipment.off_hand_item,
            equipment.ranged_item,
        ) != (0, 50, 50)
    {
        return Err("partial equipment change failed to clear, keep and equip in order".into());
    }

    let catalogue_version =
        crate::creatures::replace_single_relay_for_debug(ctx, 90_001, "set-equipment:1:-1:-1:-1")?;
    crate::creatures::start_imported_relay(
        ctx,
        90_001,
        FIXTURE_OWNER_GUID,
        FIXTURE_OWNER_GUID,
        1,
        catalogue_version,
    )?;
    if ctx
        .db
        .game_encounter_equip()
        .creature_guid()
        .find(FIXTURE_OWNER_GUID)
        .is_some()
    {
        return Err("a reset relay left equipment on a template that has none".to_string());
    }
    Ok(())
}

#[reducer]
pub fn debug_verify_eventai_summon_expiry(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let owner = ctx
        .db
        .game_world_entity()
        .guid()
        .find(FIXTURE_OWNER_GUID)
        .ok_or_else(|| "fixture EventAI owner is unavailable".to_string())?;
    crate::creatures::verify_summon_expiry_boundaries_for_debug(ctx, &owner, FIXTURE_OWNER_ENTRY)
}

#[reducer]
pub fn debug_verify_relay_catalogue_reap(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::creatures::verify_catalogue_reap_for_debug(ctx, FIXTURE_OWNER_GUID)
}

#[reducer]
pub fn debug_start_relay_move(
    ctx: &ReducerContext,
    source_guid: u64,
    selected_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    start_relay_move(ctx, source_guid, selected_guid)
}

#[reducer]
pub fn debug_verify_relay_arrival_placement(
    ctx: &ReducerContext,
    source_guid: u64,
    selected_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    start_relay_move(ctx, source_guid, selected_guid)?;
    let arrival = ctx
        .db
        .game_creature_ai_relay_arrival()
        .iter()
        .find(|arrival| arrival.source_guid == source_guid)
        .ok_or_else(|| "the relay scheduled no arrival".to_string())?;
    ctx.db
        .game_creature_ai_relay_arrival()
        .scheduled_id()
        .delete(arrival.scheduled_id);
    let destination = (arrival.x, arrival.y, arrival.z);
    crate::creatures::run_relay_arrival(ctx, arrival);

    let mover = ctx
        .db
        .game_world_entity()
        .guid()
        .find(source_guid)
        .ok_or_else(|| "the mover is gone".to_string())?;
    if (mover.x, mover.y, mover.z) != destination {
        return Err(format!(
            "the arrival left the mover at ({}, {}, {}), not at {destination:?}",
            mover.x, mover.y, mover.z
        ));
    }
    if ctx
        .db
        .game_creature_spline()
        .guid()
        .find(source_guid)
        .is_some()
    {
        return Err("the arrival left the landed leg in place".to_string());
    }
    if ctx
        .db
        .game_encounter_equip()
        .creature_guid()
        .find(source_guid)
        .is_none()
    {
        return Err("the arrival relay did not run".to_string());
    }
    Ok(())
}

fn start_relay_move(
    ctx: &ReducerContext,
    source_guid: u64,
    selected_guid: u64,
) -> Result<(), String> {
    let catalogue_version = crate::creatures::replace_relays_for_debug(
        ctx,
        &[
            (90_002, "source>selected", "move-dynamic:0:0:0:run:90003"),
            (90_003, "source>source", "set-equipment:0:50:0:0"),
        ],
    )?;
    crate::creatures::start_imported_relay(
        ctx,
        90_002,
        source_guid,
        selected_guid,
        1,
        catalogue_version,
    )?;
    Ok(())
}

#[reducer]
pub fn debug_stage_script_failure_policies(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut second = ctx
        .db
        .game_world_entity()
        .guid()
        .find(FIXTURE_OWNER_GUID)
        .ok_or_else(|| "fixture script source is unavailable".to_string())?;
    second.guid = packed_creature_spawn_guid(FIXTURE_OWNER_ENTRY, 2);
    let second_guid = second.guid;
    crate::creatures::insert_creature_entity(ctx, second);
    crate::creatures::stage_script_failure_policies_for_debug(ctx, FIXTURE_OWNER_GUID, second_guid)
}

#[reducer]
pub fn debug_load_scripts(ctx: &ReducerContext, scripts: String) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::creatures::replace_scripts_for_debug(ctx, &scripts)
}

#[reducer]
pub fn debug_script_speech_override(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let version =
        crate::creatures::replace_single_relay_for_debug(ctx, 90_104, "talk-as:2:5090099")?;
    crate::creatures::start_imported_relay(ctx, 90_104, FIXTURE_OWNER_GUID, 0, 1, version)?;
    Ok(())
}

/// Runs one delayed script step from `source_guid` to `selected_guid` at once.
#[reducer]
pub fn debug_run_script_step(
    ctx: &ReducerContext,
    participants: String,
    instruction: String,
    source_guid: u64,
    selected_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let version = crate::creatures::replace_relays_for_debug(
        ctx,
        &[(90_105, participants.as_str(), instruction.as_str())],
    )?;
    crate::creatures::start_imported_relay(ctx, 90_105, source_guid, selected_guid, 1, version)?;
    Ok(())
}
