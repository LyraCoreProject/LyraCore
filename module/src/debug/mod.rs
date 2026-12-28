#![expect(
    clippy::disallowed_fields,
    reason = "debug reducers report and stage stored rows"
)]

mod audit;
mod auth;
mod encounter;
mod eventai;
pub(crate) mod fingerprint;
mod fixture_rows;
mod forms;
mod honor;
mod instance;
mod mail;
mod meeting_stone;
mod package_config;
pub(crate) mod readout;
mod runtime_script;
mod taxi;

use lyracore_package_delta::{fixture_ids, packed_creature_spawn_guid};
use lyracore_shared::{constants, spatial};
use spacetimedb::{log, reducer, ReducerContext, Table, TimeDuration};

use crate::{
    game_character, game_corpse, game_creature_move_schedule, game_creature_spawn,
    game_creature_spline, game_creature_template, game_dynamic_object, game_gameobject,
    game_gameobject_pool, game_gameobject_pool_member, game_gameobject_template,
    game_item_template, game_melee_attack, game_quest_template, game_spell, game_spell_effect,
    game_world_entity, CreatureMoveSchedule, CreatureSpawn, ItemInstance,
};

#[reducer]
pub fn debug_teleport(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    x: f32,
    y: f32,
    z: f32,
    o: f32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .is_none()
    {
        return Err(format!("no live entity for guid {character_guid}"));
    }
    crate::world::teleport_as_operator(ctx, character_guid, map_id, [x, y, z, o])
        .map_err(|refusal| refusal.to_string())
}

#[reducer]
#[allow(clippy::too_many_arguments)]
pub fn debug_bot_transfer(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    z: f32,
    o: f32,
    reason: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .is_none()
    {
        return Err(format!("no live entity for guid {character_guid}"));
    }
    crate::transfer::emit_bot_transfer_intent(
        ctx,
        character_guid,
        crate::transfer::Destination {
            map_id,
            instance_id,
            x,
            y,
            z,
            o,
        },
        &reason,
        0,
    )
    .map_err(|refusal| format!("{:?}: {}", refusal.kind, refusal))?;
    log::info!(
        "debug_bot_transfer: character {character_guid} -> map {map_id} instance {instance_id} \
         ({reason})"
    );
    Ok(())
}

#[reducer]
pub fn debug_apply_damage(
    ctx: &ReducerContext,
    target_guid: u64,
    amount: u32,
    attacker_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::package_fixture::apply_damage(ctx, target_guid, amount, attacker_guid)
}

#[reducer]
pub fn debug_set_health(ctx: &ReducerContext, guid: u64, health: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let entities = ctx.db.game_world_entity();
    let mut e = entities
        .guid()
        .find(guid)
        .ok_or_else(|| format!("no live entity for guid {guid}"))?;

    let clamped = health.min(e.max_health);
    if clamped > 0 {
        e.health = clamped;
        let was_dead = e.dead;
        e.update(ctx);
        if was_dead {
            crate::ghost::finish_resurrection(ctx, guid);
        }
        return Ok(());
    }

    if e.is_player() {
        crate::combat::kill_player(ctx, guid, 0);
        log::info!("debug_set_health: player {guid} killed (dead, awaiting release)");
        return Ok(());
    }

    crate::combat::kill_creature(ctx, guid, None);
    log::info!("debug_set_health: creature {guid} killed (corpse via kill_creature)");
    Ok(())
}

#[reducer]
pub fn debug_age_corpse(
    ctx: &ReducerContext,
    corpse_guid: u64,
    age_seconds: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut corpse = ctx
        .db
        .game_corpse()
        .guid()
        .find(corpse_guid)
        .ok_or("no such Corpse")?;
    corpse.created_at =
        crate::time::now(ctx) - TimeDuration::from_micros(i64::from(age_seconds) * 1_000_000);
    corpse.update(ctx);
    crate::corpse::sweep_corpse_expiry(ctx);
    Ok(())
}

#[reducer]
pub fn debug_repop(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    Ok(crate::actor::repop(ctx, character_guid)?)
}

#[reducer]
pub fn debug_spirit_healer_res(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    Ok(crate::actor::spirit_res(ctx, character_guid)?)
}

#[reducer]
pub fn debug_self_resurrect(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    Ok(crate::actor::self_resurrect(ctx, character_guid)?)
}

#[reducer]
pub fn debug_resurrect_response(
    ctx: &ReducerContext,
    character_guid: u64,
    accept: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    Ok(crate::spell::do_resurrect_response(
        ctx,
        character_guid,
        accept,
    )?)
}

#[reducer]
pub fn debug_spawn_at_feet(
    ctx: &ReducerContext,
    character_guid: u64,
    creature_entry: u32,
    offset: f32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    spawn_at_feet(ctx, character_guid, creature_entry, offset).map(|_| ())
}

/// Spawns a creature at the Character's forward `offset` and kills it for the Character in one
/// transaction: the Character holds its Loot Tag, and the creature never engages or acts.
#[reducer]
pub fn debug_spawn_corpse_at_feet(
    ctx: &ReducerContext,
    character_guid: u64,
    creature_entry: u32,
    offset: f32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let creature = spawn_at_feet(ctx, character_guid, creature_entry, offset)?;
    if !crate::loot::tag::record_first_threat(ctx, creature, character_guid) {
        return Err(format!(
            "Character {character_guid} could not tag creature {creature}"
        ));
    }
    if !crate::loot::tag::fixture_kill(ctx, creature, character_guid) {
        return Err(format!("creature {creature} did not die"));
    }
    Ok(())
}

/// Where the beast of a pet fixture stands to be tamed, in yards ahead of the Character, as the
/// vmangos adapter places it.
const PET_BEAST_OFFSET: f32 = 3.0;

/// The pet Fixture Verb: the Character tames a creature of the entry at once, as vmangos's instant
/// tame (13481) does, and the pet stays out for the next world entry, as after a relog.
#[reducer]
pub fn debug_grant_pet(
    ctx: &ReducerContext,
    character_guid: u64,
    creature_entry: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let beast = spawn_at_feet(ctx, character_guid, creature_entry, PET_BEAST_OFFSET)?;
    crate::creatures::hunter_pet::tame_creature(ctx, character_guid, beast, 13481)
        .map_err(|refusal| refusal.to_string())?;
    // Taming arms the beast's spawn to return; the fixture beast never does.
    ctx.db.game_creature_spawn().guid().delete(beast);
    crate::creatures::despawn_pets_on_departure(ctx, character_guid);
    Ok(())
}

fn spawn_at_feet(
    ctx: &ReducerContext,
    character_guid: u64,
    creature_entry: u32,
    offset: f32,
) -> Result<u64, String> {
    let entities = ctx.db.game_world_entity();
    let player = entities
        .guid()
        .find(character_guid)
        .ok_or_else(|| format!("no live entity for guid {character_guid}"))?;
    let tmpl = ctx
        .db
        .game_creature_template()
        .entry()
        .find(creature_entry)
        .ok_or_else(|| format!("no creature template for entry {creature_entry}"))?;

    let next_low = crate::creatures::population::next_spawn_low(
        ctx.db
            .game_creature_spawn()
            .iter()
            .filter(|s| s.entry == creature_entry)
            .map(|s| s.guid & 0x00FF_FFFF)
            .chain(
                entities
                    .iter()
                    .filter(|e| e.entry == creature_entry && !e.is_player())
                    .map(|e| e.guid & 0x00FF_FFFF),
            ),
    );
    let new_guid = packed_creature_spawn_guid(creature_entry, next_low as u32);

    let (sin_o, cos_o) = player.orientation.sin_cos();
    let mut spawn = CreatureSpawn::temporary(
        ctx,
        new_guid,
        creature_entry,
        player.map_id,
        player.instance_id,
        [
            player.x + offset * cos_o,
            player.y + offset * sin_o,
            player.z,
            player.orientation,
        ],
    );
    // Give fixture corpses a minute for loot before their spawn is due again.
    spawn.respawn_secs = 60;
    // This reducer inserts the first life directly, bypassing start_new_life.
    spawn.life_seq = 1;
    let entity = build_creature_entity(ctx, &spawn, &tmpl, 0, player.instance_id);
    ctx.db.game_creature_spawn().insert(spawn);
    crate::creatures::insert_creature_entity(ctx, entity);
    log::info!(
        "spawn_at_feet: spawned entry {creature_entry} as guid {new_guid} for player {character_guid}"
    );
    Ok(new_guid)
}

/// Spawns the world template of `gameobject_entry` closed at the Character's forward `offset`, with
/// the Character's orientation, at the template's standalone spawn guid.
#[reducer]
pub fn debug_spawn_gameobject_at_feet(
    ctx: &ReducerContext,
    character_guid: u64,
    gameobject_entry: u32,
    offset: f32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let player = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .ok_or_else(|| format!("no live entity for guid {character_guid}"))?;
    if ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(gameobject_entry)
        .is_none()
    {
        return Err(format!(
            "no gameobject template for entry {gameobject_entry}"
        ));
    }
    // The template's standalone spawn guid, as `spawn_standalone` uses: one fixture per template.
    let guid = lyracore_package_delta::packed_gameobject_spawn_guid(gameobject_entry);
    if ctx.db.game_gameobject().guid().find(guid).is_some() {
        return Err(format!(
            "gameobject {guid} of entry {gameobject_entry} already exists"
        ));
    }
    let orientation = player.orientation;
    let (sin_o, cos_o) = orientation.sin_cos();
    crate::GameObject {
        guid,
        template_entry: gameobject_entry,
        map_id: player.map_id,
        x: player.x + offset * cos_o,
        y: player.y + offset * sin_o,
        z: player.z,
        orientation,
        // Module state zero projects to client GO_STATE_READY (closed).
        state: 0,
        created_at: crate::time::now(ctx),
        respawn_at_micros: 0,
        instance_id: player.instance_id,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: 0.0,
        rotation_1: 0.0,
        rotation_2: (orientation / 2.0).sin(),
        rotation_3: (orientation / 2.0).cos(),
        animation_progress: 100,
        respawn_min_secs: 0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        despawned: false,
    }
    .try_insert(ctx)?;
    log::info!(
        "debug_spawn_gameobject_at_feet: spawned entry {gameobject_entry} as guid {guid} for player {character_guid}"
    );
    Ok(())
}

#[reducer]
pub fn debug_register_aoi_viewer(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::aoi::enter_viewer(ctx, character_guid)
}

#[reducer]
pub fn debug_spawn_player_entity(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let entities = ctx.db.game_world_entity();
    if entities.guid().find(character_guid).is_some() {
        log::info!("debug_spawn_player_entity: guid {character_guid} already live (no-op)");
        return Ok(());
    }

    let character = crate::helpers::require_character(ctx, character_guid)
        .map_err(|_| format!("no such character: {character_guid}"))?;

    let mut entity = crate::world::build_player_entity(ctx, &character);
    crate::pvp::enter_world(ctx, &character, &mut entity, false);
    let (level, max_health) = (entity.level, entity.max_health);
    entity.insert(ctx);
    crate::world::restore_vitals(ctx, &character);
    crate::mount::restore_mount_on_rebuild(ctx, character_guid);
    log::info!(
        "debug_spawn_player_entity: materialized player guid {character_guid} (lvl {level}, hp {max_health})"
    );
    Ok(())
}

#[reducer]
pub fn debug_force_cast(
    ctx: &ReducerContext,
    character_guid: u64,
    spell_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let e = crate::helpers::live_entity(ctx, character_guid)?;
    crate::spell::resolve_cast(
        ctx,
        &crate::spell::CastRequest::new(character_guid, spell_id, e.level as u8, character_guid),
    )
    .map_err(Into::into)
}

fn resolve_debug_cast_at(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    target_guid: u64,
) -> Result<(), String> {
    let caster = crate::helpers::live_entity(ctx, caster_guid)?;
    crate::spell::resolve_cast(
        ctx,
        &crate::spell::CastRequest::new(caster_guid, spell_id, caster.level as u8, target_guid),
    )
    .map_err(Into::into)
}

#[reducer]
pub fn debug_force_cast_at(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    target_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    resolve_debug_cast_at(ctx, caster_guid, spell_id, target_guid)
}

#[reducer]
pub fn debug_set_level(
    ctx: &ReducerContext,
    character_guid: u64,
    level: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::helpers::require_character(ctx, character_guid)?;
    crate::stats::set_character_level(ctx, character_guid, level)
}

#[reducer]
pub fn debug_clear_creatures(ctx: &ReducerContext, map_id: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let entities = ctx.db.game_world_entity();
    let guids: Vec<u64> = entities
        .iter()
        .filter(|e| e.map_id == map_id && !e.is_player())
        .map(|e| e.guid)
        .collect();
    let n = guids.len();
    for g in &guids {
        crate::combat::disengage(ctx, *g);
        crate::WorldEntity::delete(ctx, g);
    }
    log::info!("debug_clear_creatures: removed {n} creatures on map {map_id}");
    Ok(())
}

/// Places the spell's first Ground Area at the caster, with no cast.
#[reducer]
pub fn debug_spawn_ground_area(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::helpers::live_entity(ctx, caster_guid).map_err(|_| "caster not in world")?;
    let hdr = ctx
        .db
        .game_spell()
        .spell_id()
        .find(spell_id)
        .ok_or("unknown spell")?;
    let effect = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&spell_id)
        .find(crate::spell::ground_area::places_area)
        .ok_or("spell has no Ground Area effect")?;
    let points = effect.base_points;
    crate::spell::ground_area::place(ctx, &effect, &hdr, caster_guid, 0, points, None);
    Ok(())
}

/// Raises a nav wall across the unit's nav cell, `ahead_yd` along x, in the map's fixture
/// navigation; turns nav on and vmap off.
#[cfg(feature = "package_test_fixture")]
#[reducer]
pub fn debug_raise_wall(ctx: &ReducerContext, unit_guid: u64, ahead_yd: f32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use lyracore_shared::nav::{obs_raise, sub_index, OBS_BYTES, OBS_DIM, OBS_NONE, WALK_BYTES};
    use lyracore_shared::terrain::cell_index;

    let unit = crate::helpers::live_entity(ctx, unit_guid).map_err(|_| "unit not in world")?;
    let wall_x = unit.x + ahead_yd;
    let (cx, cy) = (
        cell_index(wall_x).ok_or("wall is off the map")?,
        cell_index(unit.y).ok_or("unit is off the map")?,
    );
    let ox = sub_index(wall_x, cx, OBS_DIM).ok_or("wall is off its nav cell")?;
    let base_z = unit.z - 10.0;
    let mut obs = vec![OBS_NONE; OBS_BYTES];
    for oy in 0..OBS_DIM {
        obs_raise(&mut obs, base_z, ox, oy, unit.z + 50.0);
    }
    crate::nav::put_fixture_cells(
        ctx,
        unit.map_id,
        vec![crate::nav::NavigationFixtureCell {
            cell_x: cx,
            cell_y: cy,
            base_z,
            walk: vec![0xFF; WALK_BYTES],
            obs,
        }],
    )?;
    let mut config = crate::config::server_config(ctx);
    config.nav_enabled = true;
    config.vmap_enabled = false;
    crate::config::save_server_config(ctx, config);
    Ok(())
}

#[reducer]
pub fn debug_use_item(ctx: &ReducerContext, character_guid: u64, slot: u8) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::actor::use_item(ctx, character_guid, slot).map_err(crate::items::refused)
}

#[reducer]
pub fn debug_use_item_on_item(
    ctx: &ReducerContext,
    character_guid: u64,
    slot: u8,
    target_slot: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let target = crate::items::item_in_slot(ctx, character_guid, target_slot)
        .ok_or_else(|| format!("no item in slot {target_slot}"))?;
    crate::items::apply_item_use_on(
        ctx,
        character_guid,
        slot,
        None,
        None,
        crate::items::ItemUseTarget::Item(target.guid),
    )
    .and_then(crate::items::ItemUseOutcome::into_result)
    .map_err(crate::items::refused)
}

#[reducer]
pub fn debug_grant_item(
    ctx: &ReducerContext,
    character_guid: u64,
    entry: u32,
    count: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::items::grant_item(ctx, character_guid, entry, count)
}

/// Chooses `item` as the Character's ammunition without the checks of Set Ammo.
#[reducer]
pub fn debug_set_ammo(ctx: &ReducerContext, character_guid: u64, item: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::client_state::set_ammo(ctx, character_guid, item);
    Ok(())
}

#[reducer]
pub fn debug_bind_home(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::character::set_home(ctx, character_guid)?;
    Ok(())
}

#[reducer]
pub fn debug_use_hearthstone(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::character::recall_to_home(ctx, character_guid).map_err(|refusal| refusal.to_string())
}

#[reducer]
pub fn debug_move_item(
    ctx: &ReducerContext,
    character_guid: u64,
    from_slot: u8,
    to_slot: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::items::apply_item_move(ctx, character_guid, from_slot, to_slot)
        .map_err(crate::items::refused)
}

#[reducer]
pub fn debug_equip_item(
    ctx: &ReducerContext,
    character_guid: u64,
    from_slot: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::actor::equip_item(ctx, character_guid, from_slot).map_err(crate::items::refused)
}

#[reducer]
pub fn debug_unequip_item(
    ctx: &ReducerContext,
    character_guid: u64,
    from_slot: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::items::apply_unequip_item(ctx, character_guid, from_slot).map_err(crate::items::refused)
}

#[reducer]
pub fn debug_auto_bank_item(
    ctx: &ReducerContext,
    character_guid: u64,
    slot: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::items::apply_auto_bank_item(ctx, character_guid, slot)
}

#[reducer]
pub fn debug_repair_item(
    ctx: &ReducerContext,
    character_guid: u64,
    slot: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::items::apply_repair_item(ctx, character_guid, slot)
}

#[reducer]
pub fn debug_sell_item(
    ctx: &ReducerContext,
    character_guid: u64,
    vendor_guid: u64,
    slot: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::actor::sell_item(ctx, character_guid, vendor_guid, slot).map_err(String::from)
}

#[reducer]
pub fn debug_enter_areatrigger(
    ctx: &ReducerContext,
    character_guid: u64,
    trigger_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::areatrigger::apply_enter_areatrigger(ctx, character_guid, trigger_id);
    Ok(())
}

#[reducer]
pub fn debug_replay_sessionless_areatrigger(
    ctx: &ReducerContext,
    character_guid: u64,
    trigger_id: u32,
    expected_map: u32,
    expected_instance: u64,
    controller_generation: u64,
    expected_relocation_id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let relocation_id = crate::areatrigger::enter_sessionless_areatrigger(
        ctx,
        character_guid,
        trigger_id,
        expected_map,
        expected_instance,
        controller_generation,
    )
    .map_err(|refusal| format!("{:?}: {}", refusal.kind, refusal))?;
    if expected_relocation_id != 0 && relocation_id != expected_relocation_id {
        return Err(format!(
            "session-less AreaTrigger replay returned relocation {relocation_id}, expected {expected_relocation_id}"
        ));
    }
    Ok(())
}

#[reducer]
pub fn debug_use_gameobject(
    ctx: &ReducerContext,
    character_guid: u64,
    go_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::actor::use_gameobject(ctx, character_guid, go_guid)
}

/// Offers `target_guid` a summon to `map_id` at (`x`, `y`, `z`) from `summoner_guid`, as a
/// completed Ritual of Summoning does.
#[reducer]
#[allow(clippy::too_many_arguments)]
pub fn debug_offer_summon(
    ctx: &ReducerContext,
    target_guid: u64,
    summoner_guid: u64,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    z: f32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::summoning_ritual::{game_summon_offer, SummonOffer, SUMMON_OFFER_MICROS};
    let offers = ctx.db.game_summon_offer();
    offers.target_guid().delete(target_guid);
    offers.insert(SummonOffer {
        target_guid,
        summoner_guid,
        map_id,
        instance_id,
        x,
        y,
        z,
        expires_at: crate::time::now(ctx) + TimeDuration::from_micros(SUMMON_OFFER_MICROS),
    });
    Ok(())
}

#[reducer]
pub fn debug_accept_summon(
    ctx: &ReducerContext,
    character_guid: u64,
    summoner_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let _ = summoner_guid; // The client echoes it, but the active offer decides the destination.
    crate::summoning_ritual::accept(ctx, character_guid).map_err(String::from)
}

#[reducer]
pub fn debug_cancel_cast(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let caster = crate::helpers::live_entity(ctx, character_guid)?;
    crate::spell::do_cancel_cast(ctx, caster.guid, 0);
    Ok(())
}

#[reducer]
pub fn debug_use_gameobject_entry(
    ctx: &ReducerContext,
    character_guid: u64,
    go_entry: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let go = ctx
        .db
        .game_gameobject()
        .iter()
        .find(|g| g.template_entry == go_entry)
        .ok_or_else(|| format!("no spawned gameobject of entry {go_entry}"))?;
    crate::actor::use_gameobject(ctx, character_guid, go.guid)
}

#[allow(clippy::too_many_arguments)]
#[reducer]
pub fn debug_spawn_gameobject(
    ctx: &ReducerContext,
    template_entry: u32,
    type_id: u8,
    display_id: u32,
    data0: u32,
    map_id: u32,
    x: f32,
    y: f32,
    z: f32,
    data1: u32,
    gather_skill_line: u32,
    respawn_secs: u32,
    gather_gray: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::gameobject::spawn_standalone(
        ctx,
        crate::gameobject::GameObjectTemplate {
            entry: template_entry,
            type_id,
            display_id,
            name: format!("Debug GO {template_entry}"),
            data0,
            data1,
            gather_skill_line,
            respawn_secs,
            gather_gray,
            lock_id: 0,
            size: 0.0,
            money_min: 0,
            money_max: 0,
            flags: 0,
            bound_min_x: 0.0,
            bound_min_y: 0.0,
            bound_min_z: 0.0,
            bound_max_x: 0.0,
            bound_max_y: 0.0,
            bound_max_z: 0.0,
        },
        map_id,
        [x, y, z],
    );
    Ok(())
}

#[reducer]
pub fn debug_force_gameobject_respawn(ctx: &ReducerContext, go_entry: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let go = ctx
        .db
        .game_gameobject()
        .iter()
        .find(|g| {
            g.template_entry == go_entry
                && (g.state == 1 || g.despawned || g.respawn_at_micros != 0)
        })
        .ok_or_else(|| format!("no depleted gameobject of entry {go_entry}"))?;
    crate::gameobject::respawn(ctx, go);
    Ok(())
}

#[reducer]
pub fn debug_setup_gather_pool(
    ctx: &ReducerContext,
    pool_id: u32,
    max_active: u32,
    in_place: bool,
    members: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let pool_tbl = ctx.db.game_gameobject_pool();
    let member_tbl = ctx.db.game_gameobject_pool_member();
    let tmpl_tbl = ctx.db.game_gameobject_template();

    let prior: Vec<crate::gameobject::GameObjectPoolMember> =
        member_tbl.iter().filter(|m| m.pool_id == pool_id).collect();
    for m in &prior {
        crate::GameObject::delete(ctx, crate::gameobject::pool_point_guid(m.point_id));
        member_tbl.point_id().delete(m.point_id);
    }

    pool_tbl.pool_id().delete(pool_id);
    pool_tbl.insert(crate::gameobject::GameObjectPool {
        pool_id,
        max_active,
        in_place,
    });

    let pu32 = |s: &str| s.trim().parse::<u32>().map_err(|_| format!("bad u32: {s}"));
    let pf32 = |s: &str| s.trim().parse::<f32>().map_err(|_| format!("bad f32: {s}"));
    let mut count = 0u32;
    for row in members.split(';').filter(|r| !r.trim().is_empty()) {
        let f: Vec<&str> = row.split(',').collect();
        if f.len() != 12 {
            return Err(format!(
                "pool member row needs 12 fields, got {}: {row}",
                f.len()
            ));
        }
        let template_entry = pu32(f[0])?;
        let display_id = pu32(f[1])?;
        let data0 = pu32(f[2])?;
        let data1 = pu32(f[3])?;
        let gather_skill_line = pu32(f[4])?;
        let respawn_secs = pu32(f[5])?;
        let map_id = pu32(f[6])?;
        let (x, y, z, o) = (pf32(f[7])?, pf32(f[8])?, pf32(f[9])?, pf32(f[10])?);
        let weight = pu32(f[11])?;
        if tmpl_tbl.entry().find(template_entry).is_none() {
            tmpl_tbl.insert(crate::gameobject::GameObjectTemplate {
                entry: template_entry,
                type_id: lyracore_shared::constants::go_type::GATHER,
                display_id,
                name: format!("Pool GO {template_entry}"),
                data0,
                data1,
                gather_skill_line,
                respawn_secs,
                gather_gray: 0,
                lock_id: 0,
                size: 0.0,
                money_min: 0,
                money_max: 0,
                flags: 0,
                bound_min_x: 0.0,
                bound_min_y: 0.0,
                bound_min_z: 0.0,
                bound_max_x: 0.0,
                bound_max_y: 0.0,
                bound_max_z: 0.0,
            });
        }
        member_tbl.insert(crate::gameobject::GameObjectPoolMember {
            point_id: 0,
            pool_id,
            template_entry,
            map_id,
            x,
            y,
            z,
            orientation: o,
            weight,
            rotation_0: 0.0,
            rotation_1: 0.0,
            rotation_2: 0.0,
            rotation_3: 0.0,
            animation_progress: 100,
            respawn_min_secs: 0,
            respawn_max_secs: 0,
            spawn_flags: 0,
        });
        count += 1;
    }
    if count == 0 {
        return Err("pool setup had no members".to_string());
    }
    crate::gameobject::arm_pool(ctx, pool_id);
    Ok(())
}

#[reducer]
pub fn debug_force_pool_reroll(
    ctx: &ReducerContext,
    pool_id: u32,
    gathered_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if ctx
        .db
        .game_gameobject_pool()
        .pool_id()
        .find(pool_id)
        .is_none()
    {
        return Err(format!("no pool {pool_id}"));
    }
    crate::gameobject::reroll_pool(ctx, pool_id, gathered_guid);
    Ok(())
}

#[reducer]
pub fn debug_buy_item(
    ctx: &ReducerContext,
    character_guid: u64,
    vendor_guid: u64,
    item_entry: u32,
    count: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::actor::buy_item(ctx, character_guid, vendor_guid, item_entry, count)
        .map_err(String::from)
}

#[reducer]
pub fn debug_buy_bank_slot(
    ctx: &ReducerContext,
    character_guid: u64,
    banker_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::items::apply_buy_bank_slot(ctx, character_guid, banker_guid).map_err(String::from)
}

#[reducer]
pub fn debug_split_item(
    ctx: &ReducerContext,
    character_guid: u64,
    slot: u8,
    count: u32,
    to_slot: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::items::apply_item_split(ctx, character_guid, slot, count, to_slot)
        .map_err(crate::items::refused)
}

#[reducer]
pub fn debug_engage(
    ctx: &ReducerContext,
    attacker_guid: u64,
    target_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let melee = ctx.db.game_melee_attack();
    let row = crate::MeleeAttack {
        attacker_guid,
        target_guid,
        last_swing_ms: 0,
        ranged_spell_id: 0,
        last_offhand_swing_ms: 0,
        rout_ends_ms: 0,
        rout_remaining_ms: None,
        rout_resume_ms: 0,
        pursuit_ends_ms: 0,
        leash_x: 0.0,
        leash_y: 0.0,
        swing_error: 0,
        swing_check_ms: 0,
        swing_interval_ms: 0,
        offhand_swing_interval_ms: 0,
        unreachable_since_ms: 0,
        chase_failed: false,
        chase_sample: None,
    };
    if melee.attacker_guid().find(attacker_guid).is_some() {
        crate::MeleeAttack::update(ctx, row);
    } else {
        crate::MeleeAttack::insert(ctx, row);
    }
    let entities = ctx.db.game_world_entity();
    if let Some(mut e) = entities.guid().find(attacker_guid) {
        e.target_guid = target_guid;
        e.update(ctx);
    }
    Ok(())
}

#[reducer]
pub fn debug_cast_at(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    target_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    resolve_debug_cast_at(ctx, caster_guid, spell_id, target_guid)
}

#[reducer]
pub fn debug_begin_cast(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    target_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let e = crate::helpers::live_entity(ctx, caster_guid)?;
    crate::spell::begin_cast(
        ctx,
        &crate::spell::CastRequest::new(caster_guid, spell_id, e.level as u8, target_guid),
        crate::spell::CreatureSpellCasterAdmission::Living,
    )?;
    Ok(())
}

#[reducer]
pub fn debug_cast_spell_at(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell_id: u32,
    target_guid: u64,
    x: f32,
    y: f32,
    z: f32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let e = crate::helpers::live_entity(ctx, caster_guid)?;
    let target = if target_guid == 0 {
        caster_guid
    } else {
        target_guid
    };
    crate::spell::begin_cast(
        ctx,
        &crate::spell::CastRequest {
            dest: Some((x, y, z)),
            ..crate::spell::CastRequest::new(caster_guid, spell_id, e.level as u8, target)
        },
        crate::spell::CreatureSpellCasterAdmission::Living,
    )?;
    Ok(())
}

#[reducer]
pub fn debug_fill_aura_slots(
    ctx: &ReducerContext,
    target_guid: u64,
    caster_guid: u64,
    debuff: bool,
    count: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let range_len = if debuff {
        constants::tracer_spell::AURA_SLOTS - constants::tracer_spell::BUFF_SLOT_COUNT
    } else {
        constants::tracer_spell::BUFF_SLOT_COUNT
    };
    if count > range_len {
        return Err(format!(
            "count {count} exceeds the real {range_len}-slot {} range",
            if debuff { "debuff" } else { "buff" }
        ));
    }
    let base_slot = if debuff {
        constants::tracer_spell::BUFF_SLOT_COUNT
    } else {
        0
    };
    let now = crate::time::now(ctx);
    let expires = now
        .checked_add(TimeDuration::from_micros(3_600_000_000))
        .unwrap_or(now);
    for i in 0..count {
        let slot = base_slot + i;
        crate::Aura {
            id: 0,
            target_guid,
            caster_guid,
            spell_id: 9_000_000 + slot as u32,
            slot,
            level: 1,
            flags: if debuff {
                0
            } else {
                constants::tracer_spell::AURA_FLAGS
            },
            applied_at: now,
            expires_at: expires,
            effect_id: 0,
            eff_kind: 0,
            amount: 0,
            eff_p0: 0,
            eff_p0_kind: 0,
            eff_p1: 0,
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
        .insert(ctx);
    }
    Ok(())
}

#[reducer]
pub fn debug_log_vendor_discount(
    ctx: &ReducerContext,
    player_guid: u64,
    faction_template_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let modifier = crate::items::vendor_price_modifier(ctx, player_guid, faction_template_id);
    log::info!("debug_log_vendor_discount: player {player_guid} faction_template {faction_template_id} → price x{modifier}");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
#[reducer]
pub fn debug_score_movement(
    ctx: &ReducerContext,
    guid: u64,
    old_x: f32,
    old_y: f32,
    x: f32,
    y: f32,
    z: f32,
    old_move_ms: u32,
    move_time_ms: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mover = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .ok_or_else(|| format!("no entity {guid}"))?;
    crate::world::score_and_log_movement(
        ctx,
        &mover,
        &crate::world::MovementDelta {
            opcode: lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT as u16,
            old_x,
            old_y,
            old_z: 0.0,
            x,
            y,
            z,
            old_move_ms,
            move_time_ms,
            old_flags: 0,
            flags: 0,
            fall_time_ms: 0,
        },
    );
    Ok(())
}

#[reducer]
pub fn debug_take_loot(
    ctx: &ReducerContext,
    character_guid: u64,
    corpse_guid: u64,
    loot_slot: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::actor::take_loot(ctx, character_guid, corpse_guid, loot_slot)
}

#[reducer]
pub fn debug_equip_weapon(
    ctx: &ReducerContext,
    character_guid: u64,
    item_entry: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    equip_into(
        ctx,
        character_guid,
        item_entry,
        constants::starter_item::MAINHAND_SLOT,
    )
}

#[reducer]
pub fn debug_equip_offhand(
    ctx: &ReducerContext,
    character_guid: u64,
    item_entry: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    equip_into(
        ctx,
        character_guid,
        item_entry,
        crate::items::equip_slot::OFFHAND,
    )
}

fn equip_into(
    ctx: &ReducerContext,
    character_guid: u64,
    item_entry: u32,
    slot: u8,
) -> Result<(), String> {
    let _ = crate::helpers::live_entity(ctx, character_guid)?;
    let tmpl = ctx.db.game_item_template().entry().find(item_entry);
    let random_property_id = tmpl
        .as_ref()
        .map(|t| crate::items::select_property(ctx, t))
        .transpose()?
        .unwrap_or(0);
    let durability = tmpl.as_ref().map(|t| t.max_durability).unwrap_or(0);
    let soulbound = tmpl
        .as_ref()
        .map(|t| crate::items::binds_on_grant(t.bonding) || crate::items::binds_on_equip(t.bonding))
        .unwrap_or(false);
    if let Some(mut inst) = crate::items::item_in_slot(ctx, character_guid, slot) {
        if inst.entry != item_entry {
            inst.random_property_id = random_property_id;
        }
        inst.entry = item_entry;
        inst.durability = durability;
        inst.soulbound = inst.soulbound || soulbound;
        inst.update(ctx);
    } else {
        let guid = crate::items::next_item_guid(ctx)?;
        crate::ItemInstance::insert(
            ctx,
            ItemInstance {
                guid,
                entry: item_entry,
                owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                owner_guid: character_guid,
                slot,
                stack_count: 1,
                durability,
                created_at: crate::time::now(ctx),
                enchant_id: 0,
                soulbound,
                random_property_id,
                bank_position: 0,
                item_text_id: 0,
            },
        );
    }
    crate::spell::recompute_sheet(ctx, character_guid);
    Ok(())
}

#[reducer]
pub fn debug_accept_quest(
    ctx: &ReducerContext,
    character_guid: u64,
    giver_guid: u64,
    quest_entry: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    // Commits a refusal that ends a Quest Share, as the native accept does.
    crate::actor::accept_quest(ctx, character_guid, giver_guid, quest_entry).or_else(|refusal| {
        crate::quest::share::end_after_refused_accept(ctx, character_guid)
            .then_some(())
            .ok_or(refusal)
    })
}

#[reducer]
pub fn debug_stress_relay(
    ctx: &ReducerContext,
    character_guid: u64,
    victim_entry: u32,
    item_entry: u32,
    junk_rows: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if junk_rows > 0 {
        spacetimedb::log::warn!(
            "debug_stress_relay: ignoring junk_rows={junk_rows} — the game_creature_move_event \
             ballast is no longer supported; pass 0"
        );
    }
    crate::quest::on_creature_killed(ctx, character_guid, victim_entry);
    crate::items::grant_item(ctx, character_guid, item_entry, 1)?;
    Ok(())
}

#[reducer]
pub fn debug_grant_quest(
    ctx: &ReducerContext,
    character_guid: u64,
    quest_entry: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::actor::stage_quest(ctx, character_guid, quest_entry)
}

#[reducer]
pub fn debug_expire_quest(
    ctx: &ReducerContext,
    character_guid: u64,
    quest_entry: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::helpers::require_character(ctx, character_guid)?;
    crate::quest::debug_force_expire(ctx, character_guid, quest_entry)
}

#[reducer]
pub fn debug_push_quest(
    ctx: &ReducerContext,
    character_guid: u64,
    quest_entry: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    Ok(crate::quest::apply_push_quest_to_party(
        ctx,
        character_guid,
        quest_entry,
    )?)
}

#[reducer]
pub fn debug_answer_quest_share(
    ctx: &ReducerContext,
    character_guid: u64,
    answer: u8,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::helpers::require_character(ctx, character_guid)?;
    crate::quest::share::answer_quest_share(ctx, character_guid, answer);
    Ok(())
}

#[reducer]
pub fn debug_gossip_select(
    ctx: &ReducerContext,
    character_guid: u64,
    npc_guid: u64,
    option_id: u32,
    option_row_id: u32,
    source_menu_id: u32,
    selected_action: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::gossip::apply_gossip_select(
        ctx,
        character_guid,
        npc_guid,
        crate::gossip::Selection {
            option_id,
            row_id: option_row_id,
            menu_id: source_menu_id,
            root_menu_id: source_menu_id,
            action: selected_action,
        },
    )
    .map(|_| ())
}

#[reducer]
pub fn debug_turn_in_quest(
    ctx: &ReducerContext,
    character_guid: u64,
    giver_guid: u64,
    quest_entry: u32,
    reward_index: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::actor::turn_in_quest(ctx, character_guid, giver_guid, quest_entry, reward_index)
}

#[reducer]
pub fn debug_creature_path(
    ctx: &ReducerContext,
    guid: u64,
    x: f32,
    y: f32,
    z: f32,
    run: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mover = crate::helpers::live_entity(ctx, guid)?;
    crate::creatures::leg::start_path(ctx, mover, vec![(x, y, z)], run);
    Ok(())
}

#[reducer]
pub fn debug_creature_waypoints(
    ctx: &ReducerContext,
    guid: u64,
    points: Vec<crate::creatures::tick::CreaturePathPoint>,
    run: bool,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mover = crate::helpers::live_entity(ctx, guid)?;
    let points: Vec<_> = points.into_iter().map(|p| (p.x, p.y, p.z)).collect();
    let points = lyracore_shared::movement_path::wire_points(&points)
        .ok_or("creature path cannot be encoded")?;
    crate::creatures::leg::start_path(ctx, mover, points, run);
    Ok(())
}

// Prelogin only. CREATE carries full vertices, unlike a packed movement packet.
#[cfg(feature = "conformance_test_fixture")]
#[reducer]
pub fn debug_creature_raw_waypoints(
    ctx: &ReducerContext,
    guid: u64,
    points: Vec<crate::creatures::tick::CreaturePathPoint>,
    run: bool,
    dur_ms: u32,
    elapsed_ms: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mover = crate::helpers::live_entity(ctx, guid)?;
    if lyracore_shared::guid::high(guid) != lyracore_shared::guid::UNIT || mover.dead {
        return Err("expected a living creature".into());
    }
    crate::creatures::leg::stage_raw_path(ctx, mover, points, run, dur_ms, elapsed_ms)
}

#[reducer]
pub fn debug_creature_face(ctx: &ReducerContext, guid: u64, x: f32, y: f32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if !x.is_finite() || !y.is_finite() {
        return Err("facing point is not finite".into());
    }
    let mut mover = crate::helpers::live_entity(ctx, guid)?;
    crate::creatures::leg::stop_facing(ctx, &mut mover, (x, y));
    mover.update(ctx);
    Ok(())
}

#[reducer]
pub fn debug_kill_creature(
    ctx: &ReducerContext,
    killer_guid: u64,
    target_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if crate::loot::tag::fixture_kill(ctx, target_guid, killer_guid) {
        Ok(())
    } else {
        Err(format!("nothing killed for target {target_guid}"))
    }
}

/// The script command that takes a creature out of the world, alive or dead.
#[reducer]
pub fn debug_force_despawn(ctx: &ReducerContext, creature_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::creatures::eventai::mobility::force_despawn(ctx, creature_guid, 0)
}

#[reducer]
pub fn debug_kill_nearest(
    ctx: &ReducerContext,
    killer_guid: u64,
    creature_entry: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let killer = crate::helpers::live_entity(ctx, killer_guid)
        .map_err(|_| format!("killer {killer_guid} not in world"))?;
    let target_guid = crate::helpers::nearest_entity(ctx, &killer, |e| {
        e.entry == creature_entry && e.guid != killer_guid && !e.dead
    })
    .ok_or_else(|| format!("no live creature entry {creature_entry} near killer"))?
    .guid;
    if crate::loot::tag::fixture_kill(ctx, target_guid, killer_guid) {
        Ok(())
    } else {
        Err(format!("nothing killed for entry {creature_entry}"))
    }
}

#[reducer]
pub fn debug_skin_nearest(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let looter = crate::helpers::live_entity(ctx, character_guid)
        .map_err(|_| format!("skinner {character_guid} not in world"))?;
    let corpse_guid = crate::helpers::nearest_entity(ctx, &looter, |e| {
        e.dead
            && !e.is_player()
            && !e.skinned
            && !crate::professions::skinning_rows(ctx, e.entry).is_empty()
    })
    .ok_or_else(|| "no skinnable corpse near".to_string())?
    .guid;
    Ok(crate::professions::skin_corpse(
        ctx,
        character_guid,
        corpse_guid,
    )?)
}

#[reducer]
pub fn debug_fish(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    Ok(crate::professions::apply_fish(ctx, character_guid)?)
}

#[reducer]
pub fn debug_disenchant(ctx: &ReducerContext, character_guid: u64, slot: u8) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    Ok(crate::professions::apply_disenchant(
        ctx,
        character_guid,
        slot,
    )?)
}

#[reducer]
pub fn debug_enchant_item(
    ctx: &ReducerContext,
    character_guid: u64,
    target_slot: u8,
    enchant_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    Ok(crate::professions::apply_enchant_item(
        ctx,
        character_guid,
        target_slot,
        enchant_id,
    )?)
}

#[reducer]
pub fn debug_ranged_attack_nearest(
    ctx: &ReducerContext,
    attacker_guid: u64,
    spell_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let attacker = crate::helpers::live_entity(ctx, attacker_guid)
        .map_err(|_| format!("attacker {attacker_guid} not in world"))?;
    let target_guid = crate::helpers::nearest_entity(ctx, &attacker, |e| {
        e.guid != attacker_guid && !e.dead && !e.is_player()
    })
    .ok_or_else(|| "no live creature near attacker".to_string())?
    .guid;
    Ok(crate::actor::ranged_attack(
        ctx,
        attacker_guid,
        target_guid,
        spell_id,
    )?)
}

/// Apply login passives to a player staged by debug_spawn_player_entity before fixture saves.
#[reducer]
pub fn debug_apply_known_passives(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let player = crate::helpers::live_entity(ctx, character_guid)?;
    crate::spell::apply_known_passives(ctx, character_guid, player.level as u8);
    Ok(())
}

#[reducer]
pub fn debug_learn_spell(
    ctx: &ReducerContext,
    character_guid: u64,
    spell_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let _ = crate::helpers::live_entity(ctx, character_guid)?;
    crate::spell::learn_spell(ctx, character_guid, spell_id);
    Ok(())
}

#[reducer]
pub fn debug_set_xp_rate(ctx: &ReducerContext, rate: f32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let rate = rate.max(0.0);
    let mut c = crate::config::server_config(ctx);
    c.xp_rate = rate;
    crate::config::save_server_config(ctx, c);
    Ok(())
}

#[reducer]
pub fn debug_backfill_cell_ids(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut totals: Vec<(&str, usize)> = Vec::new();

    let entities = ctx.db.game_world_entity();
    let stale: Vec<u64> = entities
        .iter()
        .filter(|e| e.cell != spatial::grid_cell_id(e.grid_x, e.grid_y))
        .map(|e| e.guid)
        .collect();
    totals.push(("game_world_entity", stale.len()));
    for guid in stale {
        if let Some(mut e) = entities.guid().find(guid) {
            e.cell = spatial::grid_cell_id(e.grid_x, e.grid_y);
            e.update(ctx);
        }
    }

    let gos = ctx.db.game_gameobject();
    let stale: Vec<u64> = gos
        .iter()
        .filter(|g| g.cell != spatial::grid_cell_id(g.grid_x, g.grid_y))
        .map(|g| g.guid)
        .collect();
    totals.push(("game_gameobject", stale.len()));
    for guid in stale {
        if let Some(mut g) = gos.guid().find(guid) {
            g.cell = spatial::grid_cell_id(g.grid_x, g.grid_y);
            g.update(ctx);
        }
    }

    let splines = ctx.db.game_creature_spline();
    let stale: Vec<u64> = splines
        .iter()
        .filter(|s| s.cell != spatial::grid_cell_id(s.grid_x, s.grid_y))
        .map(|s| s.guid)
        .collect();
    totals.push(("game_creature_spline", stale.len()));
    for guid in stale {
        if let Some(s) = splines.guid().find(guid) {
            s.repair_cell(ctx);
        }
    }

    let dynamic_objects = ctx.db.game_dynamic_object();
    let stale: Vec<_> = dynamic_objects
        .iter()
        .filter(|object| object.cell != object.position_cell())
        .collect();
    totals.push(("game_dynamic_object", stale.len()));
    for object in stale {
        object.repair_cell(ctx);
    }

    let corpses = ctx.db.game_corpse();
    let stale: Vec<_> = corpses
        .iter()
        .filter(|c| c.cell != c.position_cell())
        .collect();
    totals.push(("game_corpse", stale.len()));
    for corpse in stale {
        corpse.update(ctx);
    }

    for (table, n) in totals {
        log::info!("debug_backfill_cell_ids: {table} — {n} row(s) re-stamped");
    }
    Ok(())
}

#[reducer]
pub fn debug_regrid(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let entities = ctx.db.game_world_entity();
    let updates: Vec<u64> = entities
        .iter()
        .filter_map(|e| {
            let (gx, gy) = spatial::grid_cell(e.x, e.y);
            (e.grid_x != gx || e.grid_y != gy || e.cell != spatial::grid_cell_id(gx, gy))
                .then_some(e.guid)
        })
        .collect();
    let n = updates.len();
    for guid in updates {
        if let Some(mut e) = entities.guid().find(guid) {
            let (x, y, z) = (e.x, e.y, e.z);
            e.place(x, y, z, crate::world::MoveClock::Unchanged)
                .unexplored();
            e.update(ctx);
        }
    }
    log::info!("debug_regrid: re-stamped {n} entities at the current GRID_CELL_SIZE");
    Ok(())
}

#[reducer]
pub fn debug_grant_reputation(
    ctx: &ReducerContext,
    character_guid: u64,
    faction_id: u32,
    amount: i32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::helpers::require_character(ctx, character_guid)?;
    crate::reputation::grant_reputation(ctx, character_guid, faction_id, amount);
    Ok(())
}

#[reducer]
pub fn debug_buy_trainer_spell(
    ctx: &ReducerContext,
    character_guid: u64,
    trainer_entry: u32,
    spell_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let trainer = ctx
        .db
        .game_world_entity()
        .iter()
        .find(|e| e.entry == trainer_entry && !e.is_player())
        .ok_or_else(|| format!("no spawned trainer with entry {trainer_entry}"))?;
    crate::actor::trainer_buy(ctx, character_guid, trainer.guid, spell_id)
        .map_err(|refusal| refusal.as_tag().into())
}

#[reducer]
pub fn debug_learn_talent(
    ctx: &ReducerContext,
    character_guid: u64,
    talent_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let _ = crate::helpers::live_entity(ctx, character_guid)?;
    Ok(crate::talent::do_learn_talent(ctx, character_guid, talent_id).map(|_| ())?)
}

#[reducer]
pub fn debug_reset_talents(
    ctx: &ReducerContext,
    character_guid: u64,
    trainer_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::talent::do_reset_talents(ctx, character_guid, trainer_guid)?.into_result()
}

const INSTANCE_TICK_MS_FLOOR: u64 = 50;

const INSTANCE_TICK_MS_CEIL: u64 = 600_000;

#[reducer]
pub fn debug_arm_instance_tick(
    ctx: &ReducerContext,
    instance_id: u64,
    tick_ms: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if instance_id == crate::creatures::GLOBAL_TICK_INSTANCE {
        return Err(
            "instance_id u64::MAX is the catch-all sentinel — use debug_rearm_creature_tick".into(),
        );
    }
    if tick_ms < INSTANCE_TICK_MS_FLOOR {
        return Err(format!("tick_ms {tick_ms} below the {INSTANCE_TICK_MS_FLOOR}ms floor (serialized commit-stream tax)"));
    }
    if tick_ms > INSTANCE_TICK_MS_CEIL {
        return Err(format!("tick_ms {tick_ms} above the {INSTANCE_TICK_MS_CEIL}ms ceiling (overflow guard — see the const's doc)"));
    }
    let sched = ctx.db.game_creature_move_schedule();
    let stale: Vec<u64> = sched
        .iter()
        .filter(|r| r.instance_id == instance_id)
        .map(|r| r.scheduled_id)
        .collect();
    for id in stale {
        sched.scheduled_id().delete(id);
    }
    sched.insert(CreatureMoveSchedule {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_interval(
            ctx,
            TimeDuration::from_micros(tick_ms as i64 * 1000),
        ),
        instance_id,
    });
    Ok(())
}

#[reducer]
pub fn debug_disarm_instance_tick(ctx: &ReducerContext, instance_id: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if instance_id == crate::creatures::GLOBAL_TICK_INSTANCE {
        return Err("refusing to delete the load-bearing catch-all row".into());
    }
    let sched = ctx.db.game_creature_move_schedule();
    let ids: Vec<u64> = sched
        .iter()
        .filter(|r| r.instance_id == instance_id)
        .map(|r| r.scheduled_id)
        .collect();
    if ids.is_empty() {
        return Err(format!("no dedicated tick row for instance {instance_id}"));
    }
    for id in ids {
        sched.scheduled_id().delete(id);
    }
    Ok(())
}

/// Makes the Shard doze now. With a Character in it, the next creature pass wakes it again.
#[reducer]
pub fn debug_doze(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::doze::doze(ctx);
    Ok(())
}

/// Adds `count` copies of a creature's spawn that are due now, as an import into an empty world does.
#[reducer]
pub fn debug_queue_respawns(
    ctx: &ReducerContext,
    creature_guid: u64,
    count: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let spawns = ctx.db.game_creature_spawn();
    let source = spawns
        .guid()
        .find(creature_guid)
        .ok_or_else(|| format!("creature {creature_guid} has no spawn"))?;
    for copy in 1..=u64::from(count) {
        spawns.insert(crate::CreatureSpawn {
            guid: creature_guid + copy,
            source_guid: creature_guid,
            respawn_at: crate::time::now(ctx),
            ..source.clone()
        });
    }
    Ok(())
}

/// Places the Character's body and then fails, as a refused world entry does.
#[reducer]
pub fn debug_fail_player_entity(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    debug_spawn_player_entity(ctx, character_guid)?;
    Err("the world entry fails".into())
}

// SpacetimeDB 2.14 refuses SQL writes to scheduled tables, so durable tests stop schedules here.
#[reducer]
pub fn debug_clear_schedule(ctx: &ReducerContext, table: String) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::battleground::tables::game_battleground_tick;
    use crate::game_events::game_event_schedule;
    use crate::honor::game_honor_roll_schedule;
    use crate::hunter_trap::game_hunter_trap_schedule;
    use crate::native::package_relocation::game_package_relocation_retry;
    use crate::native::peer_call::game_peer_call_retry;
    use crate::native::{game_native_transfer_moved_retry, game_native_transfer_release_retry};
    use crate::raid_lockout::game_raid_reset_schedule;
    use crate::spell::periodic_tick::game_periodic_tick_schedule;
    use crate::summoning_ritual::game_summoning_ritual_schedule;
    use crate::{
        game_aura_schedule, game_duel_schedule, game_event_reaper_schedule,
        game_gateway_lease_reaper_schedule, game_ground_area_schedule, game_melee_schedule,
    };
    fn clear<T: Table>(table: T) {
        let rows: Vec<_> = table.iter().collect();
        for row in rows {
            table.delete(row);
        }
    }
    match table.as_str() {
        "game_aura_schedule" => clear(ctx.db.game_aura_schedule()),
        "game_battleground_tick" => clear(ctx.db.game_battleground_tick()),
        "game_creature_move_schedule" => clear(ctx.db.game_creature_move_schedule()),
        "game_duel_schedule" => clear(ctx.db.game_duel_schedule()),
        "game_event_reaper_schedule" => clear(ctx.db.game_event_reaper_schedule()),
        "game_event_schedule" => clear(ctx.db.game_event_schedule()),
        "game_gateway_lease_reaper_schedule" => clear(ctx.db.game_gateway_lease_reaper_schedule()),
        "game_ground_area_schedule" => clear(ctx.db.game_ground_area_schedule()),
        "game_honor_roll_schedule" => clear(ctx.db.game_honor_roll_schedule()),
        "game_hunter_trap_schedule" => clear(ctx.db.game_hunter_trap_schedule()),
        "game_melee_schedule" => clear(ctx.db.game_melee_schedule()),
        "game_native_transfer_moved_retry" => clear(ctx.db.game_native_transfer_moved_retry()),
        "game_native_transfer_release_retry" => clear(ctx.db.game_native_transfer_release_retry()),
        "game_package_relocation_retry" => clear(ctx.db.game_package_relocation_retry()),
        "game_peer_call_retry" => clear(ctx.db.game_peer_call_retry()),
        "game_periodic_tick_schedule" => clear(ctx.db.game_periodic_tick_schedule()),
        "game_raid_reset_schedule" => clear(ctx.db.game_raid_reset_schedule()),
        "game_summoning_ritual_schedule" => clear(ctx.db.game_summoning_ritual_schedule()),
        _ => return Err(format!("{table} is not a clearable schedule")),
    }
    Ok(())
}

/// Moves a map's Raid Reset and keeps the stored wait, as time without a running Host does.
#[reducer]
pub fn debug_move_raid_reset(
    ctx: &ReducerContext,
    map_id: u32,
    reset_at_micros: i64,
) -> Result<(), String> {
    use crate::raid_lockout::{game_raid_reset_schedule, RaidResetSchedule};
    crate::helpers::require_operator(ctx)?;
    let schedules = ctx.db.game_raid_reset_schedule();
    let row = schedules
        .scheduled_id()
        .find(u64::from(map_id))
        .ok_or_else(|| format!("map {map_id} has no Raid Reset"))?;
    schedules.scheduled_id().update(RaidResetSchedule {
        reset_at_micros,
        notice_micros: reset_at_micros,
        ..row
    });
    Ok(())
}

/// A Duel row that a test writes by SQL starts no tick.
#[reducer]
pub fn debug_arm_duel_tick(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::duel::arm_tick(ctx);
    Ok(())
}

#[reducer]
pub fn debug_rearm_creature_tick(ctx: &ReducerContext, tick_ms: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if !(INSTANCE_TICK_MS_FLOOR..=INSTANCE_TICK_MS_CEIL).contains(&tick_ms) {
        return Err(format!(
            "tick_ms {tick_ms} outside {INSTANCE_TICK_MS_FLOOR}..={INSTANCE_TICK_MS_CEIL}"
        ));
    }
    crate::creatures::tick::arm_creature_tick(
        ctx,
        TimeDuration::from_micros(tick_ms as i64 * 1000),
    );
    Ok(())
}

#[reducer]
pub fn debug_reassign_pending_casts(
    ctx: &ReducerContext,
    from_guid: u64,
    to_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::game_pending_cast;
    let casts = ctx.db.game_pending_cast();
    let rows: Vec<_> = casts.by_caster().filter(from_guid).collect();
    for mut row in rows {
        row.caster_guid = to_guid;
        casts.scheduled_id().update(row);
    }
    Ok(())
}

#[reducer]
pub fn debug_verify_combat_regen(ctx: &ReducerContext, character_guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let e = crate::helpers::live_entity(ctx, character_guid)?;
    let pct = crate::modifiers::combat_health_regen_pct(ctx, character_guid);
    let pct_u32 = pct.max(0) as u32;
    let would_heal =
        crate::combat::regen_health_in_combat(e.health, e.max_health, e.spirit, e.level, pct_u32);
    let delta = would_heal.saturating_sub(e.health);
    log::info!(
        "debug_verify_combat_regen: guid={character_guid} pct={pct} health={} max={} spirit={} level={} → would_heal={would_heal} delta={delta}",
        e.health, e.max_health, e.spirit, e.level
    );
    if pct <= 0 {
        return Err(format!(
            "no A_COMBAT_HEALTH_REGEN_PCT aura on guid {character_guid} (pct={pct}); grant the passive first"
        ));
    }
    if delta == 0 {
        return Err(format!(
            "aura present (pct={pct}) but tick delta is 0 — entity spirit/level too low for integer math to produce ≥1 HP (spirit={} level={}); expected at higher level or spirit",
            e.spirit, e.level
        ));
    }
    Ok(())
}

#[reducer]
pub fn debug_cast_spell(
    ctx: &ReducerContext,
    character_guid: u64,
    spell_id: u32,
    target_guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let e = crate::helpers::live_entity(ctx, character_guid)?;
    if !crate::spell::knows_spell(ctx, character_guid, spell_id) {
        return Err(format!("spell {spell_id} is not in the caster's spellbook"));
    }
    let target = if target_guid == 0 {
        character_guid
    } else {
        target_guid
    };
    crate::spell::begin_cast(
        ctx,
        &crate::spell::CastRequest::new(character_guid, spell_id, e.level as u8, target),
        crate::spell::CreatureSpellCasterAdmission::Living,
    )?;
    Ok(())
}

#[reducer]
pub fn debug_sweep_slice_lens(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let delete_len = crate::CHARACTER_OWNED_DELETE_SWEEPS.len();
    log::info!("debug_sweep_slice_lens: CHARACTER_OWNED_DELETE_SWEEPS={delete_len}");
    if delete_len == 0 {
        return Err("CHARACTER_OWNED_DELETE_SWEEPS is empty — the build.rs marker scan found nothing (registry mechanism broken)".to_string());
    }
    Ok(())
}

#[reducer]
pub fn debug_seed_scenario_fixtures(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::seed::seed_curated_fixtures(ctx);
    crate::seed::seed_scenario_fixtures(ctx);
    let quest = ctx
        .db
        .game_quest_template()
        .entry()
        .find(fixture_ids::SCENARIO_QUEST)
        .is_some() as u64;
    let npcs = [
        fixture_ids::SCENARIO_QUESTGIVER_ENTRY,
        fixture_ids::SCENARIO_VENDOR_ENTRY,
        fixture_ids::WEAPON_MASTER_ENTRY,
    ]
    .iter()
    .filter(|e| ctx.db.game_creature_template().entry().find(**e).is_some())
    .count() as u64;
    crate::import_meta::stamp(ctx, "debug_seed_scenario_fixtures", "", "", quest + npcs);
    Ok(())
}

#[reducer]
pub fn debug_set_money(
    ctx: &ReducerContext,
    character_guid: u64,
    copper: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let chars = ctx.db.game_character();
    let mut c = crate::helpers::require_character(ctx, character_guid)?;
    c.money = copper;
    chars.guid().update(c);
    let entities = ctx.db.game_world_entity();
    if let Some(mut e) = entities.guid().find(character_guid) {
        e.money = copper;
        e.update(ctx);
    }
    Ok(())
}

#[reducer]
pub fn debug_set_money_and_creature_tick(
    ctx: &ReducerContext,
    character_guid: u64,
    copper: u32,
    tick: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    use crate::creatures::tick::{game_creature_tick_cursor, CreatureTickCursor};

    crate::shard_start::require_started(ctx)?;
    debug_set_money(ctx, character_guid, copper)?;
    ctx.db
        .game_creature_tick_cursor()
        .id()
        .update(CreatureTickCursor { id: 0, tick });
    Ok(())
}

#[reducer]
pub fn debug_start_shard(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::shard_start::start(ctx)
}

/// Makes the Shard Start that the Host calls fail, or last for a number of rounds after its last write,
/// because a reducer has no clock. The setting is a row, so it outlives the kill of the Host before
/// that start.
pub(crate) fn break_shard_start(ctx: &ReducerContext) -> Result<(), String> {
    let Some(row) = crate::package_config::config_row(ctx, "debug", "ShardStart.Break") else {
        return Ok(());
    };
    let Ok(rounds) = row.value.parse::<u64>() else {
        return Err("broken by ShardStart.Break".into());
    };
    log::info!("the Shard Start is slow");
    for round in 0..rounds {
        std::hint::black_box(round);
    }
    Ok(())
}

thread_local! {
    static BROKEN_SHARD_STOP: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Makes the Shard Stop of this process hang, or fail.
#[reducer]
pub fn debug_break_shard_stop(ctx: &ReducerContext, hang: bool) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    BROKEN_SHARD_STOP.set(Some(hang));
    Ok(())
}

pub(crate) fn fail_broken_shard_stop() -> Result<(), String> {
    match BROKEN_SHARD_STOP.get() {
        None => Ok(()),
        Some(false) => Err("broken by debug_break_shard_stop".into()),
        // Fuel for many times the Host's 10 seconds.
        Some(true) => loop {
            std::hint::black_box(());
        },
    }
}

/// Removes a spell's Auras from a unit the way any removal path does, refreshing what they derive.
#[reducer]
pub fn debug_shed_spell_auras(
    ctx: &ReducerContext,
    guid: u64,
    spell_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let auras = crate::spell::auras_on(ctx, guid)
        .filter(|aura| aura.spell_id == spell_id)
        .collect();
    crate::spell::shed_auras(ctx, auras);
    Ok(())
}

#[reducer]
pub fn debug_set_power(ctx: &ReducerContext, guid: u64, power: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let entities = ctx.db.game_world_entity();
    let mut e = entities
        .guid()
        .find(guid)
        .ok_or_else(|| format!("no live entity for guid {guid}"))?;
    if e.max_power < power {
        e.max_power = power;
    }
    e.power = power;
    e.update(ctx);
    Ok(())
}

use crate::creatures::build_creature_entity;
