use spacetimedb::{table, ReducerContext, ScheduleAt, Table, TimeDuration};

use crate::graveyard;
use crate::world::teleport;

use crate::{game_aura, game_world_entity, WorldEntity};
use lyracore_shared::constants::{npc_flags, player_flags, unit_vis_flags};

const GHOST: u32 = 8326;
const WISP_SPIRIT: u32 = 20584;
const NIGHT_ELF: u8 = 4;

#[table(accessor = game_spirit_release_timer, scheduled(release_spirit))]
pub struct SpiritReleaseTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    #[unique]
    pub character_guid: u64,
    pub scheduled_at: ScheduleAt,
}

crate::outside_table_catalog!(game_spirit_release_timer);
crate::character_owned!(delete, fn sweep_delete_game_spirit_release_timer(ctx, character_guid) {
    cancel_release(ctx, character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_spirit_release_timer());

pub(crate) fn cancel_release(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_spirit_release_timer()
        .character_guid()
        .delete(guid);
}

// The body and an accepted offer must survive a World Port even before spirit release.
#[table(accessor = game_character_death)]
pub struct CharacterDeath {
    #[primary_key]
    pub character_guid: u64,
    pub pvp: bool,
    pub release_at: Option<spacetimedb::Timestamp>,
    pub accepted: Option<OfferedVitals>,
    pub(crate) graveyard: Option<crate::transfer::Destination>,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy)]
pub struct OfferedVitals {
    pub health: u32,
    pub mana: u32,
    pub offered_run: u64,
}

crate::character_owned!(delete, fn sweep_delete_game_character_death(ctx, character_guid) {
    ctx.db.game_character_death().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_character_death(ctx, character_guid, io) {
    table = game_character_death,
    primary_key = character_guid,
});

pub(crate) fn death(ctx: &ReducerContext, guid: u64) -> Option<CharacterDeath> {
    ctx.db.game_character_death().character_guid().find(guid)
}

pub(crate) fn save_death(ctx: &ReducerContext, row: CharacterDeath) {
    sweep_delete_game_character_death(ctx, row.character_guid);
    ctx.db.game_character_death().insert(row);
}

impl CharacterDeath {
    pub(crate) fn body(character_guid: u64, pvp: bool) -> Self {
        Self {
            character_guid,
            pvp,
            release_at: None,
            accepted: None,
            graveyard: None,
        }
    }
}

fn escalates(pvp: bool, enable_pve: bool, enable_pvp: bool) -> bool {
    if pvp {
        enable_pvp
    } else {
        enable_pve
    }
}

fn escalation_enabled(ctx: &ReducerContext, pvp: bool) -> bool {
    let config = crate::config::server_config(ctx);
    escalates(
        pvp,
        config.corpse_reclaim_delay_pve,
        config.corpse_reclaim_delay_pvp,
    )
}

pub(crate) fn reclaim_delay(ctx: &ReducerContext, player: &WorldEntity, now: i64) -> i64 {
    let pvp = death(ctx, player.guid).is_some_and(|row| row.pvp);
    let expiry = if escalation_enabled(ctx, pvp) {
        player.death_expire_micros
    } else {
        now
    };
    crate::corpse::reclaim_delay(expiry, now)
}

/// Settles a death at the blow: from here on world entry finds a body. vMaNGOS counts the reclaim
/// streak and the release from `body_at`, when a spirit form has ended.
pub(crate) fn died(
    ctx: &ReducerContext,
    player: &mut WorldEntity,
    pvp: bool,
    body_at: spacetimedb::Timestamp,
) {
    if escalation_enabled(ctx, pvp) {
        player.death_expire_micros = crate::corpse::death_expiry(
            player.death_expire_micros,
            crate::corpse::reclaim_time(body_at),
        );
    }
    let release_at = (!crate::instance::is_instanceable(ctx, player.map_id))
        .then(|| body_at + TimeDuration::from_micros(6 * 60 * 1_000_000));
    save_death(
        ctx,
        CharacterDeath {
            release_at,
            ..CharacterDeath::body(player.guid, pvp)
        },
    );
    if let Some(due) = release_at {
        schedule_release(ctx, player.guid, due);
    }
}

fn schedule_release(ctx: &ReducerContext, guid: u64, due: spacetimedb::Timestamp) {
    cancel_release(ctx, guid);
    ctx.db
        .game_spirit_release_timer()
        .insert(SpiritReleaseTimer {
            scheduled_id: 0,
            character_guid: guid,
            scheduled_at: crate::time::schedule_time(ctx, due),
        });
}

#[spacetimedb::reducer]
pub fn release_spirit(ctx: &ReducerContext, timer: SpiritReleaseTimer) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_spirit_release_timer()
        .scheduled_id()
        .delete(timer.scheduled_id);
    if let Err(refusal) = do_repop(ctx, timer.character_guid) {
        spacetimedb::log::warn!(
            "automatic spirit release for {}: {refusal}",
            timer.character_guid
        );
    }
}

pub(crate) fn spirit_healer_gate(
    ctx: &ReducerContext,
    ghost_guid: u64,
    healer_guid: u64,
) -> Result<(WorldEntity, WorldEntity), crate::Refusal> {
    let entities = ctx.db.game_world_entity();
    let ghost = entities
        .guid()
        .find(ghost_guid)
        .ok_or_else(|| "caller not in world".to_string())?;
    if !ghost.dead || ghost.player_flags & player_flags::GHOST == 0 {
        return Err("caller is not a ghost".into());
    }
    let healer = entities
        .guid()
        .find(healer_guid)
        .filter(|healer| {
            !healer.is_player()
                && !healer.dead
                && healer.health != 0
                && healer.npc_flags & npc_flags::SPIRITHEALER != 0
        })
        .ok_or_else(|| "target is not a Spirit Healer".to_string())?;
    if !crate::helpers::in_same_partition(&healer, ghost.map_id, ghost.instance_id) {
        return Err("Spirit Healer on another map".into());
    }
    if crate::world::distance_sq(ctx, &ghost, &healer)
        > crate::npc_interaction::INTERACTION_RANGE_SQ
    {
        return Err("Spirit Healer out of range".into());
    }
    Ok((ghost, healer))
}

pub(crate) fn is_ghost_spell(spell_id: u32) -> bool {
    matches!(spell_id, GHOST | WISP_SPIRIT)
}

pub(crate) fn restore(ctx: &ReducerContext, guid: u64) {
    let Some(character) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if !character.dead || character.player_flags & player_flags::GHOST == 0 {
        return;
    }
    apply_ghost_form(ctx, &character);
}

fn apply_ghost_form(ctx: &ReducerContext, character: &WorldEntity) {
    let guid = character.guid;
    if character.race() == NIGHT_ELF {
        crate::spell::apply_spell_auras(ctx, WISP_SPIRIT, guid, character.level as u8, 1);
    }
    crate::spell::apply_spell_auras(ctx, GHOST, guid, character.level as u8, 1);
    crate::spell::recompute_display(ctx, guid);
}

fn end_death(ctx: &ReducerContext, guid: u64) {
    cancel_release(ctx, guid);
    sweep_delete_game_character_death(ctx, guid);
    let auras = ctx
        .db
        .game_aura()
        .by_target()
        .filter(&guid)
        .filter(|a| is_ghost_spell(a.spell_id))
        .collect();
    crate::spell::shed_auras(ctx, auras);
}

/// Resurrects a dead Character without a unit. It has full health at its next world entry.
pub(crate) fn resurrect_saved(ctx: &ReducerContext, guid: u64) {
    use crate::game_character;
    let Some(mut character) = crate::helpers::character_by_guid(ctx, guid) else {
        return;
    };
    if !character.pending_ghost && death(ctx, guid).is_none() {
        return;
    }
    end_death(ctx, guid);
    crate::corpse::convert_to_bones(ctx, crate::corpse::corpse_guid_for(guid));
    crate::spell::clear_resurrect_request_and_option(ctx, guid);
    character.pending_ghost = false;
    // `restore_vitals` leaves the fresh vitals of a Character whose saved health is zero.
    character.health = 0;
    ctx.db.game_character().guid().update(character);
}

pub(crate) fn finish_resurrection(ctx: &ReducerContext, guid: u64) {
    if let Some(character) = ctx.db.game_world_entity().guid().find(guid) {
        crate::spell::interrupt_casts_on_life_change(ctx, &character);
    }
    end_death(ctx, guid);
    crate::spell::recompute_display(ctx, guid);
    if let Some(mut character) = ctx.db.game_world_entity().guid().find(guid) {
        character.dead = false;
        character.unit_flags &= !lyracore_shared::constants::unit_flags::SKINNABLE;
        character.player_flags &= !player_flags::GHOST;
        character.unit_bytes_1 &= !unit_vis_flags::GHOST;
        // vmangos `Player::ResurrectPlayer` runs `UpdateZone`, which a ghost's movement skips here.
        let at = crate::world::position(ctx, &character);
        let area = crate::terrain::area_at_height(ctx, character.map_id, at.x, at.y, at.z);
        if let Some(area) = &area {
            character.zone_id = crate::terrain::zone_of(area);
        }
        crate::pvp::update_area(ctx, &mut character, area.as_deref());
        character.update(ctx);
    }
    crate::corpse::convert_to_bones(ctx, crate::corpse::corpse_guid_for(guid));
    crate::spell::clear_resurrect_request_and_option(ctx, guid);
}

pub(crate) fn do_repop(ctx: &ReducerContext, guid: u64) -> Result<(), crate::Refusal> {
    let entities = ctx.db.game_world_entity();
    let player = entities
        .guid()
        .find(guid)
        .ok_or_else(|| "caller not in world".to_string())?;
    if !player.dead {
        return Ok(());
    }
    if player.player_flags & player_flags::GHOST != 0 {
        return Ok(());
    }

    let (corpse_bytes_1, corpse_bytes_2) = crate::corpse::corpse_appearance_bytes(
        player.unit_bytes_0,
        player.player_bytes,
        player.player_bytes_2,
    );
    let now_micros = crate::corpse::reclaim_time(crate::time::now(ctx));
    cancel_release(ctx, guid);
    let delay_micros = reclaim_delay(ctx, &player, now_micros);

    let (guild_id, hide_equipment_flags, worn_items) = crate::corpse::corpse_dress(ctx, &player);
    let corpse_guid = crate::corpse::corpse_guid_for(player.guid);
    crate::Corpse::delete(ctx, corpse_guid);
    let died_at = crate::world::position(ctx, &player);
    let corpse = crate::Corpse {
        guid: corpse_guid,
        owner_guid: player.guid,
        map_id: player.map_id,
        x: died_at.x,
        y: died_at.y,
        z: died_at.z,
        orientation: died_at.orientation,
        display_id: player.native_display_id,
        bytes_1: corpse_bytes_1,
        bytes_2: corpse_bytes_2,
        created_at: crate::time::now(ctx),
        reclaim_delay_micros: delay_micros,
        is_bones: false,
        instance_id: player.instance_id,
        cell: 0,
        guild_id,
        hide_equipment_flags,
        worn_items,
        insignia: player.unit_flags & lyracore_shared::constants::unit_flags::SKINNABLE != 0,
    }
    .insert(ctx);

    // ApplyGhostForm changes speed before the life transition sends water
    // walking and unroot. The Wisp transform can rewrite the entity.
    apply_ghost_form(ctx, &player);
    let mut player = crate::helpers::live_entity(ctx, guid)?;
    player.health = 1;
    player.unit_flags &= !lyracore_shared::constants::unit_flags::SKINNABLE;
    player.player_flags |= player_flags::GHOST;
    player.unit_bytes_1 |= unit_vis_flags::GHOST;
    let player = player.update(ctx);
    crate::native::death::corpse_created(ctx, &corpse);
    crate::creatures::despawn_pets(ctx, guid);

    crate::spell::interrupt_casts_on_life_change(ctx, &player);
    return_to_graveyard(ctx, &player)?;

    // Release gives up self-resurrection, but another caster's offer survives.
    crate::SelfResurrectOption::set(ctx, guid, None);
    crate::battleground::spirit_released(ctx, guid);
    Ok(())
}

/// RepopAtGraveyard also relocates living Characters who fell through the world.
pub(crate) fn return_to_graveyard(
    ctx: &ReducerContext,
    player: &WorldEntity,
) -> Result<(), crate::Refusal> {
    let guid = player.guid;
    let at = crate::world::position(ctx, player);
    let destination = crate::battleground::release_graveyard(ctx, guid).or_else(|| {
        graveyard::release_graveyard(ctx, player.map_id, [at.x, at.y, at.z], player.race()).map(
            |gy| {
                let instance = if gy.map == player.map_id {
                    player.instance_id
                } else {
                    0
                };
                (gy, instance)
            },
        )
    });
    if let Some((gy, instance_id)) = destination {
        // Player::RepopAtGraveyard disembarks and revives only with a destination.
        let aboard = player.dead && crate::transport::passenger(ctx, guid).is_some();
        if aboard {
            // The teleport removes the passenger and resets the movement clock.
            crate::corpse::revive_at(ctx, crate::helpers::live_entity(ctx, guid)?, 100);
        }
        if let Err(refusal) = teleport(ctx, guid, gy.map, instance_id, [gy.x, gy.y, gy.z, gy.o]) {
            if aboard {
                crate::transport::leave(ctx, guid);
            }
            // Login can route an offline Character to the saved graveyard even when
            // there is no World Session left to start a Transfer at logout.
            if !aboard
                && player.dead
                && gy.map != player.map_id
                && (crate::native::payment_pending(ctx, guid)
                    || crate::native::directory::transfer_target(ctx, gy.map).is_some())
            {
                let mut row = death(ctx, guid).unwrap_or_else(|| CharacterDeath::body(guid, false));
                row.graveyard = Some(graveyard_destination(gy, instance_id));
                save_death(ctx, row);
            }
            spacetimedb::log::warn!("repop: {guid} graveyard teleport refused: {refusal}");
        }
    }

    Ok(())
}

fn graveyard_destination(
    gy: graveyard::Graveyard,
    instance_id: u64,
) -> crate::transfer::Destination {
    crate::transfer::Destination {
        map_id: gy.map,
        instance_id,
        x: gy.x,
        y: gy.y,
        z: gy.z,
        o: gy.o,
    }
}

pub(crate) fn payment_settled(ctx: &ReducerContext, guid: u64) {
    let Some(mut row) = death(ctx, guid) else {
        return;
    };
    let Some(dest) = row.graveyard.take() else {
        return;
    };
    if crate::native::realm_result_pending(ctx, guid)
        || crate::native::is_teleporting(ctx, guid)
        || !crate::native::has_world_session(ctx, guid)
        || row.accepted.is_some()
    {
        return;
    }
    if teleport(
        ctx,
        guid,
        dest.map_id,
        dest.instance_id,
        [dest.x, dest.y, dest.z, dest.o],
    )
    .is_ok()
    {
        save_death(ctx, row);
    }
}

pub(crate) fn save_deferred_graveyard(ctx: &ReducerContext, guid: u64) -> bool {
    use crate::game_character;
    let Some(mut row) = death(ctx, guid) else {
        return false;
    };
    let Some(destination) = row.graveyard.take() else {
        return false;
    };
    let Some(mut character) = crate::helpers::character_by_guid(ctx, guid) else {
        return false;
    };
    character.relocate(destination);
    character.zone_id = crate::terrain::zone_id_at_height(
        ctx,
        destination.map_id,
        destination.x,
        destination.y,
        destination.z,
    )
    .unwrap_or(0);
    ctx.db.game_character().guid().update(character);
    save_death(ctx, row);
    true
}

/// Restores an unreleased body. Its release waits for as long as the Character was out of the
/// world since `offline_since`; 0 for one that stayed in it.
pub(crate) fn restore_body(ctx: &ReducerContext, entity: &mut WorldEntity, offline_since: u64) {
    let Some(mut row) = death(ctx, entity.guid) else {
        return;
    };
    restore_unreleased(entity, &row);
    let Some(mut due) = row.release_at else {
        return;
    };
    if offline_since != 0 {
        let now = crate::time::now(ctx).to_micros_since_unix_epoch();
        let offline = now.saturating_sub(offline_since as i64).max(0);
        due += TimeDuration::from_micros(offline);
        row.release_at = Some(due);
        save_death(ctx, row);
    }
    schedule_release(ctx, entity.guid, due);
}

fn restore_unreleased(entity: &mut WorldEntity, row: &CharacterDeath) {
    if row.character_guid == entity.guid {
        entity.dead = true;
        entity.health = 0;
    }
}

pub(crate) fn ghost_restored_fields(player_flags: u32, unit_bytes_1: u32) -> (bool, u32, u32, u32) {
    use lyracore_shared::constants::{player_flags as pf, unit_vis_flags};
    (
        true,
        1,
        player_flags | pf::GHOST,
        unit_bytes_1 | unit_vis_flags::GHOST,
    )
}

pub const RESURRECTION_SICKNESS_SPELL: u32 = 15007;

pub(crate) fn sickness_spell(ctx: &ReducerContext, race: u8) -> u32 {
    use crate::game_race_info;
    ctx.db
        .game_race_info()
        .race()
        .find(race)
        .map_or(RESURRECTION_SICKNESS_SPELL, |row| row.res_sickness_spell)
}

fn spirit_res_health(max_health: u32) -> u32 {
    (max_health / 2).max(1)
}

// None below level 11; one minute per level above 10, up to the spell's ten minutes.
fn resurrection_sickness_micros(level: u32) -> Option<i64> {
    const MINUTE_MICROS: i64 = 60_000_000;
    (level >= 11).then(|| i64::from(level.min(20) - 10) * MINUTE_MICROS)
}

fn different_graveyard(nearby: Option<u32>, corpse_grave: u32) -> bool {
    nearby != Some(corpse_grave)
}

fn spirit_healer_destination(
    ctx: &ReducerContext,
    ghost: &WorldEntity,
) -> Option<graveyard::GraveyardLoc> {
    use crate::corpse::game_corpse;

    let corpse = ctx
        .db
        .game_corpse()
        .guid()
        .find(crate::corpse::corpse_guid_for(ghost.guid))
        .filter(|corpse| !corpse.is_bones)?;
    let mut grave = graveyard::linked_graveyard(
        ctx,
        corpse.map_id,
        [corpse.x, corpse.y, corpse.z],
        ghost.race(),
    )?;
    let at = crate::world::position(ctx, ghost);
    let nearby = graveyard::linked_graveyard(ctx, ghost.map_id, [at.x, at.y, at.z], ghost.race());
    if !different_graveyard(nearby.map(|near| near.id), grave.id) {
        return None;
    }
    if grave.o == 0.0 {
        grave.o = at.orientation;
    }
    Some(grave)
}

pub(crate) fn do_spirit_healer_res(ctx: &ReducerContext, guid: u64) -> Result<(), crate::Refusal> {
    use lyracore_shared::constants::player_flags;
    let entities = ctx.db.game_world_entity();
    let mut player = entities
        .guid()
        .find(guid)
        .ok_or_else(|| "caller not in world".to_string())?;
    if !player.dead || player.player_flags & player_flags::GHOST == 0 {
        return Err("caller is not a ghost".into());
    }
    // Capture the destination before finish_resurrection turns the corpse into bones.
    let destination = spirit_healer_destination(ctx, &player);
    let player_level = player.level;
    let race = player.race();
    player.health = spirit_res_health(player.max_health);
    player.set_each_pool(|pool| crate::world::power_pool::resurrected_power(pool, 50));
    player.update(ctx);
    finish_resurrection(ctx, guid);
    crate::items::apply_spirit_healer_durability_loss(ctx, guid);
    apply_sickness(ctx, guid, player_level, race);
    if let Some(gy) = destination {
        if let Err(refusal) = teleport(ctx, guid, gy.map_id, 0, [gy.x, gy.y, gy.z, gy.o]) {
            spacetimedb::log::info!("Spirit Healer: {guid} revived in place: {refusal}");
        }
    }
    Ok(())
}

fn apply_sickness(ctx: &ReducerContext, guid: u64, player_level: u32, race: u8) {
    let Some(sickness_micros) = resurrection_sickness_micros(player_level) else {
        return;
    };
    let spell = sickness_spell(ctx, race);
    crate::native::aura::relay_scope(ctx, || {
        crate::spell::apply_spell_auras(ctx, spell, guid, 1, 1);
        let expires_at = spacetimedb::Timestamp::from_micros_since_unix_epoch(
            crate::time::now(ctx).to_micros_since_unix_epoch() + sickness_micros,
        );
        let sickness: Vec<_> = ctx
            .db
            .game_aura()
            .by_target()
            .filter(&guid)
            .filter(|aura| aura.spell_id == spell)
            .collect();
        for mut aura in sickness {
            aura.expires_at = expires_at;
            aura.update(ctx);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{ghost_restored_fields, resurrection_sickness_micros, spirit_res_health};

    #[test]
    fn a_spirit_healer_returns_a_ghost_to_a_different_corpse_graveyard() {
        assert!(super::different_graveyard(Some(12), 19));
        assert!(super::different_graveyard(None, 19));
        assert!(!super::different_graveyard(Some(19), 19));
    }

    #[test]
    fn an_unreleased_body_rebuilds_dead_after_a_world_port() {
        let mut entity = crate::WorldEntity::blank(7, 1, 0, [0.; 4]);
        entity.health = 1;
        let row = super::CharacterDeath::body(7, false);
        let bytes = crate::transfer::encode_rows(vec![row]).unwrap();
        let mut result = Ok(());
        let rows = crate::transfer::decode_rows::<super::CharacterDeath>(&bytes, &mut result);
        result.unwrap();
        super::restore_unreleased(&mut entity, &rows[0]);
        assert!(entity.dead);
        assert_eq!(entity.health, 0);
        assert_eq!(entity.player_flags & super::player_flags::GHOST, 0);
    }

    #[test]
    fn a_deferred_graveyard_preserves_the_outdoor_logout_destination() {
        let grave = crate::graveyard::Graveyard {
            map: 1,
            x: 21.,
            y: -32.,
            z: 43.,
            o: 1.5,
        };
        let destination = super::graveyard_destination(grave, 0);
        assert_eq!((destination.map_id, destination.instance_id), (1, 0));
        assert_eq!(
            [destination.x, destination.y, destination.z, destination.o],
            [21., -32., 43., 1.5]
        );
    }

    #[test]
    fn pve_and_pvp_reclaim_escalation_are_independent() {
        for pve in [false, true] {
            for pvp in [false, true] {
                assert_eq!(super::escalates(false, pve, pvp), pve);
                assert_eq!(super::escalates(true, pve, pvp), pvp);
            }
        }
    }

    #[test]
    fn ghost_restored_fields_reapply_exactly_the_release_state_over_the_fresh_build() {
        use lyracore_shared::constants::{player_flags, unit_vis_flags};
        let (dead, health, pf, ub1) = ghost_restored_fields(0, 17u32 << 16);
        assert!(dead, "a preserved ghost rebuilds dead");
        assert_eq!(
            health, 1,
            "ghost HP is 1 (vanilla), matching do_repop's release"
        );
        assert_eq!(pf, player_flags::GHOST, "the GHOST player flag is set");
        assert_eq!(
            ub1,
            (17u32 << 16) | unit_vis_flags::GHOST,
            "the ghost render bit ORs over the stance byte"
        );
        let (_, _, pf2, ub2) = ghost_restored_fields(pf, ub1);
        assert_eq!((pf2, ub2), (pf, ub1));
    }

    #[test]
    fn spirit_healer_res_restores_half_health() {
        assert_eq!(spirit_res_health(200), 100);
        assert_eq!(spirit_res_health(199), 99);
        assert_eq!(
            spirit_res_health(0),
            1,
            "the .max(1) floor keeps a 0-max res alive"
        );
    }

    #[test]
    fn resurrection_sickness_lasts_a_minute_per_level_above_ten_up_to_ten_minutes() {
        const MINUTE: i64 = 60_000_000;
        assert_eq!(resurrection_sickness_micros(10), None);
        assert_eq!(resurrection_sickness_micros(11), Some(MINUTE));
        assert_eq!(resurrection_sickness_micros(15), Some(5 * MINUTE));
        assert_eq!(resurrection_sickness_micros(20), Some(10 * MINUTE));
        assert_eq!(resurrection_sickness_micros(60), Some(10 * MINUTE));
    }
}
