use spacetimedb::{table, Identity, ReducerContext, Table};

use crate::spell::spellbook::createinfo_row_matches;
use crate::spell::{knows_spell, SPELL_ATTR_PASSIVE};
use crate::{game_item_template, game_spell};

#[table(accessor = game_createinfo_action, public)]
pub struct CreateinfoAction {
    #[primary_key]
    #[auto_inc]
    pub row_id: u64,
    pub race: u8,
    pub class: u8,
    pub button: u8,
    pub action: u32,
    pub action_type: u8,
}

// vmangos `ActionButtonType`. 0x40 and 0x41 are the two kinds of macro.
pub(crate) const ACTION_BUTTON_SPELL: u8 = 0x00;
const ACTION_BUTTON_MACRO: u8 = 0x40;
const ACTION_BUTTON_CMACRO: u8 = 0x41;
const ACTION_BUTTON_ITEM: u8 = 0x80;

// vmangos MAX_ACTION_BUTTONS.
pub(crate) const ACTION_BUTTONS: u8 = 120;

#[table(accessor = game_player_action, public, index(accessor = by_character, btree(columns = [character_guid])))]
pub struct PlayerAction {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub owner_identity: Identity,
    pub button: u8,
    pub action: u32,
    pub action_type: u8,
}

crate::character_owned!(delete, fn sweep_delete_game_player_action(ctx, character_guid) {
    let actions = ctx.db.game_player_action();
    for r in actions.by_character().filter(&character_guid).collect::<Vec<_>>() {
        actions.id().delete(r.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_player_action(ctx, character_guid, io) {
    table = game_player_action,
    by = by_character,
    remint = id,
});

pub(crate) fn matching_actions<'a>(
    rows: impl Iterator<Item = &'a CreateinfoAction>,
    race: u8,
    class: u8,
) -> Vec<(u8, u32, u8)> {
    let mut seen_buttons = [false; 256];
    rows.filter(|r| createinfo_row_matches(r.race, r.class, race, class))
        .filter(|r| !std::mem::replace(&mut seen_buttons[r.button as usize], true))
        .map(|r| (r.button, r.action, r.action_type))
        .collect()
}

pub(crate) fn grant_createinfo_actions(ctx: &ReducerContext, guid: u64, race: u8, class: u8) {
    let actions = ctx.db.game_player_action();
    let rows: Vec<CreateinfoAction> = ctx.db.game_createinfo_action().iter().collect();
    for (button, action, action_type) in matching_actions(rows.iter(), race, class) {
        if actions
            .by_character()
            .filter(&guid)
            .any(|a| a.button == button)
        {
            continue;
        }
        actions.insert(PlayerAction {
            id: 0,
            character_guid: guid,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            button,
            action,
            action_type,
        });
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ButtonChange {
    Ignore,
    Clear,
    Set,
}

fn button_change(
    button: u8,
    action: u32,
    action_type: u8,
    learned: impl FnOnce(u32) -> bool,
    spell_attributes: impl FnOnce(u32) -> Option<u32>,
    item_exists: impl FnOnce(u32) -> bool,
) -> ButtonChange {
    if button >= ACTION_BUTTONS || action > 0x00ff_ffff {
        return ButtonChange::Ignore;
    }
    // Only an entirely empty packed button clears the slot. Macro zero is valid.
    match action_type {
        ACTION_BUTTON_SPELL if action == 0 => ButtonChange::Clear,
        ACTION_BUTTON_SPELL
            if learned(action)
                && spell_attributes(action)
                    .is_some_and(|attrs| attrs & SPELL_ATTR_PASSIVE == 0) =>
        {
            ButtonChange::Set
        }
        ACTION_BUTTON_MACRO | ACTION_BUTTON_CMACRO => ButtonChange::Set,
        ACTION_BUTTON_ITEM if item_exists(action) => ButtonChange::Set,
        _ => ButtonChange::Ignore,
    }
}

// MasterPlayer::LoadActions checks template existence without a live player.
// Learning and passive restrictions apply only when assigning a new button.
fn saved_action_valid(
    button: u8,
    action: u32,
    action_type: u8,
    spell_exists: impl FnOnce(u32) -> bool,
    item_exists: impl FnOnce(u32) -> bool,
) -> bool {
    button < ACTION_BUTTONS
        && action <= 0x00ff_ffff
        && match action_type {
            ACTION_BUTTON_SPELL => spell_exists(action),
            ACTION_BUTTON_ITEM => item_exists(action),
            _ => true,
        }
}

pub(crate) fn saved_actions(
    ctx: &ReducerContext,
    guid: u64,
    fresh_login: bool,
) -> Vec<(u8, u32, u8)> {
    let actions = ctx.db.game_player_action();
    let mut saved = Vec::new();
    let mut stale = Vec::new();
    for row in actions.by_character().filter(guid) {
        if fresh_login
            && !saved_action_valid(
                row.button,
                row.action,
                row.action_type,
                |id| ctx.db.game_spell().spell_id().find(id).is_some(),
                |id| ctx.db.game_item_template().entry().find(id).is_some(),
            )
        {
            stale.push(row.id);
        } else {
            saved.push((row.button, row.action, row.action_type));
        }
    }
    for id in stale {
        actions.id().delete(id);
    }
    saved
}

pub(crate) fn apply_set_action_button(
    ctx: &ReducerContext,
    character: crate::WorldEntity,
    button: u8,
    action: u32,
    action_type: u8,
) -> Result<(), crate::Refusal> {
    let change = button_change(
        button,
        action,
        action_type,
        |id| knows_spell(ctx, character.guid, id),
        |id| {
            ctx.db
                .game_spell()
                .spell_id()
                .find(id)
                .map(|spell| spell.attributes)
        },
        |id| ctx.db.game_item_template().entry().find(id).is_some(),
    );
    if change == ButtonChange::Ignore {
        return Ok(());
    }
    let actions = ctx.db.game_player_action();
    let existing = actions
        .by_character()
        .filter(&character.guid)
        .find(|r| r.button == button);
    if change == ButtonChange::Clear {
        if let Some(r) = existing {
            actions.id().delete(r.id);
        }
        return Ok(());
    }
    match existing {
        Some(mut r) => {
            r.action = action;
            r.action_type = action_type;
            actions.id().update(r);
        }
        None => {
            actions.insert(PlayerAction {
                id: 0,
                character_guid: character.guid,
                owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                button,
                action,
                action_type,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_buttons_require_their_own_template_but_macros_survive() {
        let valid = |slot, id, kind| saved_action_valid(slot, id, kind, |s| s == 100, |i| i == 200);
        assert!(valid(119, 100, ACTION_BUTTON_SPELL));
        assert!(!valid(119, 200, ACTION_BUTTON_SPELL));
        assert!(valid(0, 200, ACTION_BUTTON_ITEM));
        assert!(!valid(0, 100, ACTION_BUTTON_ITEM));
        assert!(valid(0, 0, ACTION_BUTTON_MACRO));
        assert!(!valid(120, 0, ACTION_BUTTON_MACRO));
        assert!(!valid(0, 0x0100_0000, ACTION_BUTTON_CMACRO));
    }

    fn change(button: u8, action: u32, action_type: u8) -> ButtonChange {
        button_change(
            button,
            action,
            action_type,
            |id| matches!(id, 78 | 81 | 99),
            |id| match id {
                78 | 100 => Some(0),
                81 => Some(SPELL_ATTR_PASSIVE),
                _ => None,
            },
            |id| id == 6948,
        )
    }

    #[test]
    fn only_learned_non_passive_spells_and_existing_items_can_replace_a_button() {
        assert_eq!(change(20, 78, 0), ButtonChange::Set);
        assert_eq!(change(20, 100, 0), ButtonChange::Ignore);
        assert_eq!(change(20, 81, 0), ButtonChange::Ignore);
        assert_eq!(change(20, 99, 0), ButtonChange::Ignore);
        assert_eq!(change(20, 6948, 0x80), ButtonChange::Set);
        assert_eq!(change(20, 78, 0x80), ButtonChange::Ignore);
    }

    #[test]
    fn clearing_a_button_is_distinct_from_assigning_macro_zero() {
        assert_eq!(change(119, 0, 0), ButtonChange::Clear);
        assert_eq!(change(119, 0, 0x40), ButtonChange::Set);
        assert_eq!(change(119, 0, 0x41), ButtonChange::Set);
        assert_eq!(change(119, 0, 0x80), ButtonChange::Ignore);
        assert_eq!(change(119, 0, 0x01), ButtonChange::Ignore);
    }

    #[test]
    fn invalid_button_numbers_types_and_oversized_actions_are_ignored() {
        assert_eq!(change(120, 78, 0), ButtonChange::Ignore);
        assert_eq!(change(24, 78, 0xff), ButtonChange::Ignore);
        assert_eq!(change(24, 0x00ff_ffff, 0x40), ButtonChange::Set);
        assert_eq!(change(24, 0x0100_0000, 0x40), ButtonChange::Ignore);
    }

    fn row(
        row_id: u64,
        race: u8,
        class: u8,
        button: u8,
        action: u32,
        action_type: u8,
    ) -> CreateinfoAction {
        CreateinfoAction {
            row_id,
            race,
            class,
            button,
            action,
            action_type,
        }
    }

    #[test]
    fn matching_actions_on_an_empty_table_creates_nothing() {
        let rows: Vec<CreateinfoAction> = Vec::new();
        assert!(matching_actions(rows.iter(), 1, 1).is_empty());
    }

    #[test]
    fn matching_actions_copies_only_the_matching_race_and_class() {
        let rows = [
            row(1, 1, 1, 0, 6603, 0),
            row(2, 1, 1, 1, 78, 0),
            row(3, 3, 1, 0, 6603, 0),
            row(4, 1, 5, 0, 6603, 0),
        ];
        let granted = matching_actions(rows.iter(), 1, 1);
        assert_eq!(granted, vec![(0, 6603, 0), (1, 78, 0)]);
    }

    #[test]
    fn matching_actions_grants_at_most_one_row_per_button() {
        let rows = [
            row(1, 1, 1, 0, 6603, 0),
            row(2, 0, 1, 0, 78, 0),
            row(3, 1, 1, 1, 78, 0),
        ];
        assert_eq!(
            matching_actions(rows.iter(), 1, 1),
            vec![(0, 6603, 0), (1, 78, 0)]
        );
    }

    #[test]
    fn matching_actions_respects_wildcards_like_the_spell_kit() {
        let rows = [row(1, 0, 1, 0, 6603, 0)];
        assert_eq!(matching_actions(rows.iter(), 1, 1), vec![(0, 6603, 0)]);
        assert_eq!(matching_actions(rows.iter(), 3, 1), vec![(0, 6603, 0)]);
        assert!(matching_actions(rows.iter(), 1, 4).is_empty());
    }
}
