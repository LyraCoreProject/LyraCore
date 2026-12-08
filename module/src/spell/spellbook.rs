use spacetimedb::{table, Identity, ReducerContext, Table};

use crate::action_bar::game_player_action;
use crate::skill::SkillStart;
use crate::{game_spell, game_world_entity};

#[table(
    accessor = game_player_spell,
    public,
    index(accessor = by_character, btree(columns = [character_guid])),
    index(accessor = by_character_spell, btree(columns = [character_guid, spell_id]))
)]
pub struct PlayerSpell {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub owner_identity: Identity,
    pub spell_id: u32,
}

crate::character_owned!(delete, fn sweep_delete_game_player_spell(ctx, character_guid) {
    let spells = ctx.db.game_player_spell();
    for r in spells.by_character().filter(&character_guid).collect::<Vec<_>>() {
        spells.id().delete(r.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_player_spell(ctx, character_guid, io) {
    table = game_player_spell,
    by = by_character,
    remint = id,
});

// Zero race or class matches every value in that field.
#[table(accessor = game_createinfo_spell)]
pub struct CreateinfoSpell {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub race: u8,
    pub class: u8,
    pub spell_id: u32,
}

pub(crate) fn grant_createinfo_spells(
    ctx: &ReducerContext,
    guid: u64,
    race: u8,
    class: u8,
    start: SkillStart,
) {
    for row in ctx.db.game_createinfo_spell().iter() {
        if createinfo_row_matches(row.race, row.class, race, class) {
            learn(ctx, guid, row.spell_id, start);
        }
    }
}

pub(crate) fn createinfo_row_matches(row_race: u8, row_class: u8, race: u8, class: u8) -> bool {
    (row_race == 0 || row_race == race) && (row_class == 0 || row_class == class)
}

pub(crate) fn knows_spell(ctx: &ReducerContext, guid: u64, spell_id: u32) -> bool {
    ctx.db
        .game_player_spell()
        .by_character_spell()
        .filter((guid, spell_id))
        .next()
        .is_some()
}

pub(crate) fn apply_starting_passives(
    ctx: &ReducerContext,
    guid: u64,
    race: u8,
    class: u8,
    level: u8,
) {
    let starting_spells: Vec<u32> = ctx
        .db
        .game_createinfo_spell()
        .iter()
        .filter(|row| createinfo_row_matches(row.race, row.class, race, class))
        .map(|r| r.spell_id)
        .collect();
    for spell_id in starting_spells {
        let Some(hdr) = ctx.db.game_spell().spell_id().find(spell_id) else {
            continue;
        };
        if hdr.attributes & lyracore_shared::spell::taxonomy::SPELL_ATTR_PASSIVE != 0 {
            crate::spell::apply_spell_auras(ctx, spell_id, guid, level, 1);
        }
    }
}

pub(crate) fn learn_spell(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    learn(ctx, guid, spell_id, SkillStart::Starting);
}

fn learn(ctx: &ReducerContext, guid: u64, spell_id: u32, start: SkillStart) {
    if knows_spell(ctx, guid, spell_id) {
        return;
    }
    ctx.db.game_player_spell().insert(PlayerSpell {
        id: 0,
        character_guid: guid,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        spell_id,
    });
    let replaced = replace_book_predecessor(ctx, guid, spell_id);
    crate::native::book::spell_learned(ctx, guid, spell_id, replaced);
    crate::skill::grant_lockpicking_on_learn(ctx, guid, spell_id);
    crate::skill::grant_combat_skill_on_learn(ctx, guid, spell_id, start);
}

/// vmangos `Player::AddSpell`: the spell `spell_id` succeeds leaves the book and the action bar.
fn replace_book_predecessor(ctx: &ReducerContext, guid: u64, spell_id: u32) -> Option<u32> {
    let replaced = ctx
        .db
        .game_spell_chain()
        .spell_id()
        .find(spell_id)
        .and_then(|chain| chain.book_predecessor())
        .filter(|&replaced| knows_spell(ctx, guid, replaced))?;
    let spells = ctx.db.game_player_spell();
    for row in spells
        .by_character_spell()
        .filter((guid, replaced))
        .collect::<Vec<_>>()
    {
        spells.id().delete(row.id);
    }
    let actions = ctx.db.game_player_action();
    for mut action in actions
        .by_character()
        .filter(guid)
        .filter(|action| {
            action.action_type == crate::action_bar::ACTION_BUTTON_SPELL
                && action.action == replaced
        })
        .collect::<Vec<_>>()
    {
        action.action = spell_id;
        actions.id().update(action);
    }
    Some(replaced)
}

/// vmangos `Player::AddSpell` at load: a Character that holds both keeps only the successor.
pub(crate) fn replace_book_predecessors(ctx: &ReducerContext, guid: u64) {
    let known: Vec<u32> = ctx
        .db
        .game_player_spell()
        .by_character()
        .filter(guid)
        .map(|row| row.spell_id)
        .collect();
    for spell_id in known {
        replace_book_predecessor(ctx, guid, spell_id);
    }
}

pub(crate) fn forget_spell(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    let spells = ctx.db.game_player_spell();
    for row in spells
        .by_character_spell()
        .filter((guid, spell_id))
        .collect::<Vec<_>>()
    {
        spells.id().delete(row.id);
        crate::native::book::spell_forgotten(ctx, guid, spell_id);
    }
}

pub(crate) fn strip_spell_auras(ctx: &ReducerContext, guid: u64, spell_ids: &[u32]) {
    let stripped: Vec<_> = super::auras_on(ctx, guid)
        .filter(|a| spell_ids.contains(&a.spell_id))
        .collect();
    super::shed_auras(ctx, stripped);
}

/// The first rank of `spell_id`'s chain; an unranked spell is its own first rank.
pub(crate) fn first_rank(ctx: &ReducerContext, spell_id: u32) -> u32 {
    ctx.db
        .game_spell_chain()
        .spell_id()
        .find(spell_id)
        .map_or(spell_id, |chain| chain.first_spell)
}

#[table(accessor = game_spell_chain, public, index(accessor = by_first, btree(columns = [first_spell])))]
pub struct SpellChain {
    #[primary_key]
    pub spell_id: u32,
    pub prev_spell: u32,
    pub first_spell: u32,
    pub rank: u8,
    pub req_spell: u32,
}

impl SpellChain {
    /// The rank a Character needs first. A first rank has none.
    pub(crate) fn previous_rank(&self) -> u32 {
        if self.rank == 1 {
            0
        } else {
            self.prev_spell
        }
    }

    /// The spell a first rank replaces in the spellbook: a deliberate deviation, docs/schema.md.
    fn book_predecessor(&self) -> Option<u32> {
        (self.rank == 1 && self.prev_spell != 0 && self.prev_spell != self.spell_id)
            .then_some(self.prev_spell)
    }
}

#[table(accessor = game_spell_learn, index(accessor = by_parent, btree(columns = [parent_spell])))]
pub struct SpellLearn {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub parent_spell: u32,
    pub learn_spell: u32,
}

pub(crate) fn learn_spell_with_dependents(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    learn_spell(ctx, guid, spell_id);
    let rows: Vec<(u32, u32)> = ctx
        .db
        .game_spell_learn()
        .by_parent()
        .filter(&spell_id)
        .map(|r| (r.parent_spell, r.learn_spell))
        .collect();
    for dep in dependent_spell_ids(&rows, spell_id) {
        learn_spell(ctx, guid, dep);
    }
}

/// vmangos `Spell::EffectLearnSpell`: a Character target learns the spell; any other unit does not.
pub(crate) fn learn_from_effect(ctx: &ReducerContext, target_guid: u64, spell_id: u32) {
    let Some(_) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target_guid)
        .filter(|target| target.is_player())
    else {
        return;
    };
    if spell_id != 0 {
        learn_spell_with_dependents(ctx, target_guid, spell_id);
    }
}

pub(crate) fn dependent_spell_ids(rows: &[(u32, u32)], parent_spell: u32) -> Vec<u32> {
    rows.iter()
        .filter(|&&(parent, _)| parent == parent_spell)
        .map(|&(_, learn)| learn)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::dependent_spell_ids;
    use crate::seed::CREATEINFO_KIT;

    #[test]
    fn dependent_spell_ids_filters_by_parent_and_is_empty_for_no_match_or_empty_table() {
        let rows = vec![(100u32, 200u32), (100, 201), (300, 400)];
        assert_eq!(dependent_spell_ids(&rows, 100), vec![200, 201]);
        assert_eq!(dependent_spell_ids(&rows, 300), vec![400]);
        assert_eq!(
            dependent_spell_ids(&rows, 999),
            Vec::<u32>::new(),
            "no dependents for an unrelated parent"
        );
        assert_eq!(
            dependent_spell_ids(&[], 100),
            Vec::<u32>::new(),
            "empty table -> no dependents, never a panic"
        );
    }

    #[test]
    fn an_armor_proficiency_wrapper_teaches_its_passive_as_a_dependent() {
        use lyracore_shared::constants::armor_proficiency::*;

        let rows = vec![
            (PLATE_TRAINER_SPELL_ID, PLATE_PASSIVE_SPELL_ID),
            (MAIL_TRAINER_SPELL_ID, MAIL_PASSIVE_SPELL_ID),
        ];
        assert_eq!(
            dependent_spell_ids(&rows, PLATE_TRAINER_SPELL_ID),
            vec![PLATE_PASSIVE_SPELL_ID]
        );
        assert_eq!(
            dependent_spell_ids(&rows, MAIL_TRAINER_SPELL_ID),
            vec![MAIL_PASSIVE_SPELL_ID]
        );
        assert_eq!(
            dependent_spell_ids(&rows, PLATE_PASSIVE_SPELL_ID),
            Vec::<u32>::new()
        );
    }

    #[test]
    fn createinfo_kit_holds_starting_spells_and_nothing_trainer_taught() {
        let has = |race: u8, class: u8, id: u32| {
            CREATEINFO_KIT
                .iter()
                .any(|&(r, c, s)| r == race && c == class && s == id)
        };
        assert!(has(0, 1, 78));
        assert!(has(0, 1, 2457));
        assert!(has(1, 0, 20598));
        let ids: Vec<u32> = CREATEINFO_KIT.iter().map(|&(_, _, s)| s).collect();
        assert!(!ids.contains(&6673));
        assert!(!ids.contains(&871));
        assert!(!ids.contains(&51300));
        assert!(!ids.contains(&51000));
    }
}
