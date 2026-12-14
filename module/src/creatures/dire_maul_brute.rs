//! vmangos instance_dire_maul.cpp GordokBruteAI: its aggro taunts, its enrage presentation and
//! the club it takes up again on Reset. The casts run as a named Spell List rotation.
use crate::{chat, game_creature_template, game_world_entity, WorldEntity};
use lyracore_shared::chat::{
    broadcast_chat::{CREATURE_TEXT_EMOTE, SAY},
    language,
};
use spacetimedb::ReducerContext;

pub(crate) const ENTRY: u32 = 11441;
const ENRAGE_EMOTE: &str = "Gordok Brute puts his club away and begins swinging wildly!";

fn brute(unit: &WorldEntity) -> bool {
    unit.entry == ENTRY && !unit.is_player()
}

/// Aggro: `urand(0, 4)` picks one of three taunts, or none.
fn taunt(roll: u32, target_name: &str) -> Option<String> {
    match roll % 5 {
        0 => Some("Me smash! You die!".to_string()),
        1 => Some("The Great One will smash you!".to_string()),
        2 => Some(format!("Raaar!!! Me smash {target_name}!")),
        _ => None,
    }
}

fn name_of(ctx: &ReducerContext, guid: u64) -> String {
    if let Some(character) = crate::helpers::character_by_guid(ctx, guid) {
        return character.name;
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .and_then(|unit| ctx.db.game_creature_template().entry().find(unit.entry))
        .map(|template| template.name)
        .unwrap_or_default()
}

pub(crate) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    if !brute(unit) {
        return;
    }
    let roll = ctx.random::<u32>();
    let Some(text) = taunt(roll, &name_of(ctx, target)) else {
        return;
    };
    if let Some(speaker) = ctx.db.game_world_entity().guid().find(unit.guid) {
        let _ = chat::apply_send_chat_to(ctx, speaker, 0, SAY, language::UNIVERSAL as u8, text);
    }
}

/// Below 30 percent: `LoadEquipment(0, true)` and the text emote, before the Enrage cast.
pub(crate) fn enrage(ctx: &ReducerContext, guid: u64) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid).filter(brute) else {
        return;
    };
    if let Err(error) = super::presentation::equip_swap(ctx, guid, 0, 0, 0) {
        spacetimedb::log::warn!("Gordok Brute {guid} could not put his club away: {error}");
    }
    let _ = chat::apply_send_chat_to(
        ctx,
        unit,
        0,
        CREATURE_TEXT_EMOTE,
        language::UNIVERSAL as u8,
        ENRAGE_EMOTE.to_string(),
    );
}

/// Reset reloads the equipment the brute was created with.
pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if brute(unit) && !unit.dead {
        super::presentation::wear_template_equipment(ctx, unit, unit.entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gordok_brute_taunts_on_three_of_five_rolls_and_names_its_target() {
        assert_eq!(taunt(0, "Ana").as_deref(), Some("Me smash! You die!"));
        assert_eq!(
            taunt(1, "Ana").as_deref(),
            Some("The Great One will smash you!")
        );
        assert_eq!(taunt(7, "Ana").as_deref(), Some("Raaar!!! Me smash Ana!"));
        assert_eq!(taunt(3, "Ana"), None);
        assert_eq!(taunt(4, "Ana"), None);
    }
}
