//! The client has 64 reputation slots. Initial reputations consume all pending changes.
use super::*;

#[table(accessor = game_reputation_session)]
pub struct ReputationSession {
    #[primary_key]
    pub character_guid: u64,
    pub pending: u64,
    pub temporary: u64,
}

crate::outside_table_catalog!(game_reputation_session);
crate::character_owned!(delete, fn sweep_delete_game_reputation_session(ctx, character_guid) {
    ctx.db.game_reputation_session().character_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_reputation_session());

fn change(ctx: &ReducerContext, guid: u64, edit: impl FnOnce(&mut ReputationSession)) {
    let sessions = ctx.db.game_reputation_session();
    let old = sessions.character_guid().find(guid);
    let exists = old.is_some();
    let mut row = old.unwrap_or(ReputationSession {
        character_guid: guid,
        pending: 0,
        temporary: 0,
    });
    edit(&mut row);
    if row.pending == 0 && row.temporary == 0 {
        if exists {
            sessions.character_guid().delete(guid);
        }
    } else if exists {
        sessions.character_guid().update(row);
    } else {
        sessions.insert(row);
    }
}

pub(super) fn mark_pending(ctx: &ReducerContext, guid: u64, index: i32) {
    if (0..64).contains(&index) {
        change(ctx, guid, |row| row.pending |= 1 << index);
    }
}

pub(super) fn take_pending(ctx: &ReducerContext, guid: u64) -> u64 {
    let mut pending = 0;
    change(ctx, guid, |row| pending = std::mem::take(&mut row.pending));
    pending
}

fn newly_visible(flags: u32) -> bool {
    flags & (VISIBLE | HIDDEN | INVISIBLE_FORCED) == 0
}

pub(super) fn show(
    ctx: &ReducerContext,
    row: &mut PlayerReputation,
    state: &CharacterFaction,
) -> bool {
    if !newly_visible(state.live_flags(Some(row))) {
        return false;
    }
    row.visible = true;
    mark_pending(ctx, row.character_guid, row.reputation_index);
    crate::native::reputation::visible(ctx, row.character_guid, row.reputation_index);
    true
}

pub(crate) fn reveal(ctx: &ReducerContext, guid: u64, faction_id: u32) {
    let Some(faction) = ctx
        .db
        .game_faction()
        .faction_id()
        .find(faction_id)
        .filter(|f| (0..64).contains(&f.reputation_index))
    else {
        return;
    };
    let state = CharacterFaction::read(ctx, guid, &faction);
    if let Some(mut row) = stored_row(ctx, guid, faction_id) {
        row.reputation_index = faction.reputation_index;
        if show(ctx, &mut row, &state) {
            row.update(ctx);
        }
    } else if let Some(mut row) = new_row(ctx, guid, &faction, &state) {
        row.at_war = state.flags(None) & AT_WAR != 0;
        if show(ctx, &mut row, &state) {
            PlayerReputation::insert(ctx, row);
        }
    }
}

fn hostile_to_team(ours: u32, enemies: u32, theirs: u32, their_enemies: u32) -> bool {
    const TEAMS: u32 = 2 | 4;
    ((ours & their_enemies) | (theirs & enemies)) & TEAMS != 0
}

pub(crate) fn selected(ctx: &ReducerContext, player: &crate::WorldEntity) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(player.target_guid) else {
        return;
    };
    let templates = ctx.db.game_faction_template();
    if let (Some(a), Some(b)) = (
        templates.id().find(player.faction_template),
        templates.id().find(unit.faction_template),
    ) {
        if b.faction != 0
            && !hostile_to_team(
                a.faction_group,
                a.enemy_group,
                b.faction_group,
                b.enemy_group,
            )
        {
            reveal(ctx, player.guid, b.faction);
        }
    }
}

pub(crate) fn enter_war(ctx: &ReducerContext, creature: &crate::WorldEntity, guid: u64) {
    let Some(template) = ctx
        .db
        .game_faction_template()
        .id()
        .find(creature.faction_template)
    else {
        return;
    };
    let Some(faction) = ctx
        .db
        .game_faction()
        .faction_id()
        .find(template.faction)
        .filter(|f| (0..64).contains(&f.reputation_index))
    else {
        return;
    };
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .is_some_and(|unit| unit.is_player())
        && set_war(ctx, guid, &faction, true)
    {
        change(ctx, guid, |row| {
            row.temporary |= 1 << faction.reputation_index
        });
        crate::native::reputation::at_war(ctx, guid, faction.reputation_index, true);
    }
}

fn may_restore_peace(standing: i32) -> bool {
    reputation_rank(standing) > HOSTILE
}

pub(crate) fn clear_temporary_wars(ctx: &ReducerContext, guid: u64) {
    let mut temporary = 0;
    change(ctx, guid, |row| {
        temporary = std::mem::take(&mut row.temporary)
    });
    if temporary == 0 {
        return;
    }
    for faction in ctx.db.game_faction().iter().filter(|f| {
        (0..64).contains(&f.reputation_index) && temporary & (1 << f.reputation_index) != 0
    }) {
        if reputation(ctx, guid, faction.faction_id).is_some_and(may_restore_peace)
            && set_war(ctx, guid, &faction, false)
        {
            crate::native::reputation::at_war(ctx, guid, faction.reputation_index, false);
        }
    }
}

pub(crate) fn forget_session(ctx: &ReducerContext, guid: u64) {
    clear_temporary_wars(ctx, guid);
    ctx.db
        .game_reputation_session()
        .character_guid()
        .delete(guid);
}

#[test]
fn only_a_new_war_can_be_temporary_and_hostile_keeps_it() {
    assert!(war_allowed(VISIBLE, 0, true));
    for flags in [AT_WAR, PEACE_FORCED, HIDDEN, INVISIBLE_FORCED] {
        assert!(!war_allowed(flags, 0, true));
    }
    assert!(!may_restore_peace(-3001));
    assert!(may_restore_peace(-3000));
}

#[test]
fn selection_checks_both_team_masks_and_reveals_only_once() {
    assert!(hostile_to_team(2, 0, 0, 2));
    assert!(hostile_to_team(0, 4, 4, 0));
    assert!(!hostile_to_team(1, 0, 0, 1));
    assert!(newly_visible(AT_WAR));
    for flags in [VISIBLE, HIDDEN, INVISIBLE_FORCED] {
        assert!(!newly_visible(flags));
    }
}
