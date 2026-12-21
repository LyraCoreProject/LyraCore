use lyracore_shared::{constants, packing};
use spacetimedb::ReducerContext;

use crate::{game_active_taxi_flight, game_race_info, game_world_entity, Character, WorldEntity};

// Minimal worlds can omit game_race_info. Use the playable races' 1.12 ChrRaces.FactionID
// values in that case, retaining the human default for unknown races.
pub(crate) fn character_faction(race: u8, info: Option<&crate::config::RaceInfo>) -> u32 {
    if let Some(info) = info {
        return info.faction_template;
    }
    match race {
        1..=6 => u32::from(race),
        7 => 115,
        8 => 116,
        _ => 1,
    }
}

/// Builds the body with fresh vitals; `restore_vitals` brings back the saved ones after insertion.
pub(crate) fn build_player_entity(ctx: &ReducerContext, character: &Character) -> WorldEntity {
    let level = character.level as u32;
    let power_type = packing::power_type::for_class(character.class);
    let race_info = ctx.db.game_race_info().race().find(character.race);
    let display = match &race_info {
        Some(ri) if character.gender != 0 => ri.female_display,
        Some(ri) => ri.male_display,
        None => 49,
    };
    let mut entity = WorldEntity {
        account_id: character.account_id,
        hidden_energy: character.hidden_energy.min(100),
        type_mask: constants::type_mask::PLAYER,
        level,
        faction_template: character_faction(character.race, race_info.as_ref()),
        unit_bytes_0: packing::unit_bytes_0(
            character.race,
            character.class,
            character.gender,
            power_type,
        ),
        display_id: display,
        native_display_id: display,
        scale_x: crate::spell::native_character_scale(ctx, display),
        unit_flags: constants::unit_flags::PLAYER_CONTROLLED,
        // vmangos stores the pet loyalty byte 0xEE on a rage or mana Character, so every later
        // update of the field carries it, not only the CREATE.
        unit_bytes_1: if matches!(
            power_type,
            packing::power_type::MANA | packing::power_type::RAGE
        ) {
            0x0000_ee00
        } else {
            0
        },
        player_bytes: packing::player_bytes(
            character.skin,
            character.face,
            character.hair_style,
            character.hair_color,
        ),
        player_bytes_2: packing::player_bytes_2_with_rest(
            character.facial_hair,
            character.bank_bag_slots,
            crate::rest::rest_state_after_bonus(
                character.rest_state,
                character.rested_xp,
                character.rested_fraction,
                character.level,
            ) == packing::REST_STATE_RESTED,
        ),
        player_bytes_3: crate::drunk::player_bytes_3(character.gender, character.drunk_value),
        player_flags: character.hide_equipment_flags
            | if character.pending_godmode {
                lyracore_shared::constants::player_flags::GM
            } else {
                0
            }
            | if character.resting {
                lyracore_shared::constants::player_flags::RESTING
            } else {
                0
            },
        xp: character.xp,
        next_level_xp: character.next_level_xp,
        money: character.money,
        bank_bag_slots: character.bank_bag_slots,
        // Retain reclaim escalation across relog so repeated deaths cannot reset the delay.
        death_expire_micros: character.death_expire_micros,
        run_speed_mult_bp: character.pending_run_speed_mult_bp,
        godmode: character.pending_godmode,
        resting: character.resting,
        zone_id: crate::terrain::zone_id_at_height(
            ctx,
            character.map_id,
            character.x,
            character.y,
            character.z,
        )
        .unwrap_or(character.zone_id),
        ..WorldEntity::blank(
            character.guid,
            character.map_id,
            character.pending_instance_id,
            [character.x, character.y, character.z, character.orientation],
        )
    };
    if crate::gm::in_mode(ctx, character.guid) {
        entity.player_flags |= constants::player_flags::GM;
    }
    if let Some(flight) = ctx
        .db
        .game_active_taxi_flight()
        .character_guid()
        .find(character.guid)
    {
        entity.mount_display_id = flight.mount_display_id;
        entity.unit_flags |= lyracore_shared::constants::unit_flags::TAXI_FLIGHT
            | lyracore_shared::constants::unit_flags::REMOVE_CLIENT_CONTROL;
    }
    crate::stats::apply_level_stats(ctx, &mut entity, character.race, character.class, level);
    entity.health = entity.max_health;
    entity.power = crate::stats::starting_power(power_type, entity.max_power);
    crate::form::stamp_entering_form(ctx, &mut entity);
    (entity.swing_time_ms, entity.off_hand_swing_time_ms) =
        crate::combat::visible_swing_times(ctx, &entity);
    entity.ranged_swing_time_ms = crate::combat::visible_ranged_swing_time(ctx, &entity);
    entity
}

/// Call after world entry's Auras and gear have set each max: docs/schema.md#saved-vitals.
pub(crate) fn restore_vitals(ctx: &ReducerContext, character: &Character) {
    crate::spell::recompute_vitals(ctx, character.guid);
    // Health zero marks a row never saved from the world.
    if character.health == 0 {
        return;
    }
    let Some(mut entity) = ctx.db.game_world_entity().guid().find(character.guid) else {
        return;
    };
    let entered = (entity.health, entity.power, entity.reserve_power);
    if !entity.dead {
        entity.health = character.health.min(entity.max_health);
    }
    entity.restore_pools(
        character.power,
        character.form_power_type,
        character.form_power,
    );
    if (entity.health, entity.power, entity.reserve_power) != entered {
        entity = entity.update(ctx);
    }
    // vmangos regenerates on a Character's first update in the world.
    crate::combat::regenerate_at_once(ctx, &entity);
}

#[cfg(test)]
mod tests {
    use lyracore_shared::constants::unit_flags;

    #[test]
    fn world_entry_uses_imported_factions_or_the_playable_race_defaults() {
        let defaults = [1, 2, 3, 4, 5, 6, 7, 8].map(|race| super::character_faction(race, None));
        assert_eq!(defaults, [1, 2, 3, 4, 5, 6, 115, 116]);

        let custom = crate::config::RaceInfo {
            race: 6,
            male_display: 59,
            female_display: 60,
            faction_template: 35,
            res_sickness_spell: 15007,
        };
        assert_eq!(super::character_faction(custom.race, Some(&custom)), 35);
    }

    #[test]
    fn player_controlled_flag_matches_the_wire_value() {
        assert_eq!(unit_flags::PLAYER_CONTROLLED, 0x0000_0008);
    }

    #[test]
    fn combat_and_taxi_flag_transitions_retain_player_controlled() {
        let entered_combat = unit_flags::PLAYER_CONTROLLED | unit_flags::IN_COMBAT;
        let in_taxi = entered_combat | unit_flags::TAXI_FLIGHT;
        let left_combat = in_taxi & !unit_flags::IN_COMBAT;
        let landed = left_combat & !unit_flags::TAXI_FLIGHT;
        assert_ne!(landed & unit_flags::PLAYER_CONTROLLED, 0);
    }
}
