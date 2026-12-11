use spacetimedb::{log, reducer, ReducerContext, Table};

use crate::game_world_entity;
use crate::{
    game_account_character_owner, game_account_fence, game_auction_bid_decision,
    game_bot_invite_intent, game_channel_event, game_channel_member, game_chat_event,
    game_combat_event, game_creature_ai_event, game_creature_move_event, game_duel_event,
    game_emote_event, game_gateway_lease, game_gateway_session, game_guid_range_registry,
    game_guild_fee_decision, game_levelup_event, game_loot_roll_promotion_receipt,
    game_mail_delivery, game_mail_escrow_reaper_schedule, game_map_region, game_quest_reward_spell,
    game_region_assignment, game_region_load, game_roll_event, game_shard_load,
    game_shard_load_total, game_spell_cast_event, game_spell_cooldown, game_spell_impact_event,
    game_whisper_event, game_xp_event,
};
use crate::{game_auction, game_auction_expiry, game_aura, game_spell, AuctionExpiry};

#[reducer]
pub fn debug_repair_after_publish(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::items::discard_legacy_buyback(ctx);
    let retired_motion_rows = crate::motion::empty_retired_tables(ctx);
    let stealth_remnants = crate::spell::shed_stealth_remnants(ctx);
    let absent_unit_auras = crate::spell::shed_absent_unit_auras(ctx);
    crate::spell::repair_cast_auras(ctx);
    let form_sets = crate::spell::backfill_dbc_form_sets(ctx);
    let guids: Vec<_> = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(0u32)
        .filter(|entity| entity.is_player())
        .map(|entity| entity.guid)
        .collect();
    for guid in guids {
        if crate::helpers::acting_entity_by_guid(ctx, guid).is_some() {
            crate::form::repair(ctx, guid);
            crate::items::equip::repair(ctx, guid);
            crate::spell::recompute_vitals(ctx, guid);
            crate::spell::recompute_sheet(ctx, guid);
        }
    }

    crate::seed::seed_curated_content(ctx);
    crate::items::seed_compatibility_enchantments(ctx);
    let gm_levels = crate::auth::adopt_character_gm_levels(ctx);
    let lesser_heal_target = crate::seed::repair_lesser_heal_target(ctx);
    let weather_climate = crate::weather::seed_weather_weights(ctx);
    let schedules = crate::seed::arm_interval_schedules(ctx);
    let (auction_mail, _unmapped_auction_mail) = crate::auction::repair_legacy_auction_mail(ctx);
    let auction_expiries = arm_missing_auction_expiries(ctx);
    let mail_timers = crate::mail_timer::arm_missing(ctx);
    let proc_profiles = refreeze_proc_profiles(ctx);
    let opened_chests = crate::gameobject::stamp_opened_chests(ctx);
    let summoned_copies = crate::gameobject::link_summoned_copies(ctx);
    let area_aura_sources = crate::spell::area_aura::record_existing_sources(ctx);
    let ground_area_effects = crate::spell::ground_area::repair_persistent_area_effects(ctx);
    let retired_rows = empty_retired_tables(ctx);
    let client_state = crate::client_state::backfill(ctx);
    let learn_targets = crate::trainer::repair_missed_learn_targets(ctx);
    let legacy_pets = crate::creatures::rekey_legacy_character_pets(ctx);

    let repaired = stealth_remnants
        + absent_unit_auras
        + form_sets
        + gm_levels
        + lesser_heal_target
        + weather_climate
        + schedules
        + auction_mail
        + auction_expiries
        + mail_timers
        + proc_profiles
        + opened_chests
        + summoned_copies
        + area_aura_sources
        + ground_area_effects
        + retired_rows
        + retired_motion_rows
        + client_state
        + learn_targets
        + legacy_pets;
    crate::import_meta::stamp(ctx, "debug_repair_after_publish", "", "", repaired);
    log::info!(
        "debug_repair_after_publish: {stealth_remnants} Stealth remnant Aura(s), \
         {absent_unit_auras} Aura(s) of absent units, {form_sets} spell \
         Form Set(s), {gm_levels} GM level(s), {lesser_heal_target} Lesser Heal \
         target(s), {weather_climate} weather row(s), {schedules} schedule(s), {auction_mail} \
         Auction mail, {auction_expiries} Auction expiry(ies), {mail_timers} Mail Timer(s), \
         {proc_profiles} Proc profile(s), {opened_chests} opened chest(s), \
         {summoned_copies} summoned Instance copy(ies), \
         {area_aura_sources} area Aura source(s), {ground_area_effects} Ground Area effect(s), \
         {retired_rows} retired row(s), \
         {retired_motion_rows} retired motion row(s), {client_state} client state row(s), \
         {learn_targets} trainer learn target(s), {legacy_pets} legacy-guid pet(s)"
    );
    Ok(())
}

// Nothing writes these tables; the next release drops them (docs/danger-zones.md#removing-a-table).
fn empty_retired_tables(ctx: &ReducerContext) -> u64 {
    let db = &ctx.db;
    [
        db.game_gateway_lease().clear(),
        db.game_gateway_session().clear(),
        db.game_account_fence().clear(),
        db.game_account_character_owner().clear(),
        db.game_guid_range_registry().clear(),
        db.game_map_region().clear(),
        db.game_region_assignment().clear(),
        db.game_shard_load().clear(),
        db.game_shard_load_total().clear(),
        db.game_region_load().clear(),
        db.game_bot_invite_intent().clear(),
        db.game_channel_member().clear(),
        db.game_channel_event().clear(),
        db.game_whisper_event().clear(),
        db.game_roll_event().clear(),
        db.game_guild_fee_decision().clear(),
        db.game_auction_bid_decision().clear(),
        db.game_loot_roll_promotion_receipt().clear(),
        db.game_creature_move_event().clear(),
        db.game_spell_cooldown().clear(),
        db.game_quest_reward_spell().clear(),
        db.game_mail_delivery().clear(),
        db.game_mail_escrow_reaper_schedule().clear(),
        db.game_xp_event().clear(),
        db.game_levelup_event().clear(),
        db.game_duel_event().clear(),
        db.game_combat_event().clear(),
        db.game_spell_cast_event().clear(),
        db.game_spell_impact_event().clear(),
        db.game_chat_event().clear(),
        db.game_emote_event().clear(),
        db.game_creature_ai_event().clear(),
    ]
    .into_iter()
    .sum()
}

// Preserve one-shot Auction expiries; restore only missing schedule rows.
fn arm_missing_auction_expiries(ctx: &ReducerContext) -> u64 {
    let mut armed = 0;
    for auction in ctx.db.game_auction().iter() {
        if ctx
            .db
            .game_auction_expiry()
            .auction_id()
            .find(auction.id)
            .is_none()
        {
            ctx.db.game_auction_expiry().insert(AuctionExpiry {
                scheduled_id: 0,
                scheduled_at: crate::time::schedule_time(ctx, auction.expires_at),
                auction_id: auction.id,
            });
            armed += 1;
        }
    }
    armed
}

// An Aura applied before its spell's profile was frozen carries neither proc flags nor charges.
fn refreeze_proc_profiles(ctx: &ReducerContext) -> u64 {
    let stale: Vec<crate::Aura> = ctx
        .db
        .game_aura()
        .iter()
        .filter(|a| a.proc_flags == 0 && a.proc_charges == 0)
        .collect();
    let mut refrozen = 0;
    for mut a in stale {
        let Some(hdr) = ctx.db.game_spell().spell_id().find(a.spell_id) else {
            continue;
        };
        let profile = crate::spell::proc::freeze_profile(ctx, &hdr, a.caster_guid);
        if profile.flags == 0 && profile.charges == 0 {
            continue;
        }
        a.proc_flags = profile.flags;
        a.proc_chance = profile.chance;
        a.proc_ppm = profile.ppm;
        a.proc_ex = profile.proc_ex;
        a.proc_school_mask = profile.school_mask;
        a.proc_family_name = profile.family_name;
        a.proc_family_flags = profile.family_flags;
        a.proc_charges = profile.charges;
        a.proc_icd_ms = profile.icd_ms;
        a.proc_ready_micros = 0;
        a.update(ctx);
        refrozen += 1;
    }
    refrozen
}
