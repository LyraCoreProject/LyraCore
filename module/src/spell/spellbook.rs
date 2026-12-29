use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};

use spacetimedb::{table, Identity, ReducerContext, Table};

use crate::action_bar::game_player_action;
use crate::skill::SkillStart;
use crate::spell::tables::game_spell_book_successor;
use crate::spell::{KIND_AURA_BIT, SPELL_ATTR_PASSIVE};
use crate::{game_spell, game_spell_effect, game_world_entity};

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
    #[default(false)]
    pub inactive: bool,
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
    let known: BTreeSet<_> = ctx
        .db
        .game_player_spell()
        .by_character()
        .filter(guid)
        .map(|row| row.spell_id)
        .collect();
    // A grant can teach other spells. From the first missing one, let learn check the live book.
    for row in ctx
        .db
        .game_createinfo_spell()
        .iter()
        .filter(|row| createinfo_row_matches(row.race, row.class, race, class))
        .skip_while(|row| known.contains(&row.spell_id))
    {
        learn(ctx, guid, row.spell_id, start);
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

/// World entry (vmangos `_LoadSpells` through `AddSpell`): the Auras of each active known passive.
/// Talent ranks are `talent::apply_learned_talents`'s; the Form projection places Form-bound ones.
pub(crate) fn apply_known_passives(ctx: &ReducerContext, guid: u64, level: u8) {
    let talent_ranks = crate::talent::learned_rank_spells(ctx, guid);
    for spell_id in active_spells(ctx, guid) {
        if talent_ranks.contains(&spell_id) {
            continue;
        }
        let Some(spell) = ctx.db.game_spell().spell_id().find(spell_id) else {
            continue;
        };
        if spell.attributes & SPELL_ATTR_PASSIVE != 0
            && places_auras(ctx, spell_id)
            && !crate::form::binds_to_forms(ctx, &spell)
        {
            crate::spell::apply_spell_auras(ctx, spell_id, guid, level, 1);
        }
    }
}

fn grants_defense(ctx: &ReducerContext, spell_id: u32) -> bool {
    use lyracore_shared::spell::taxonomy::{E_BLOCK, E_PARRY};
    ctx.db
        .game_spell_effect()
        .by_spell()
        .filter(spell_id)
        .any(|e| matches!(e.kind, E_BLOCK | E_PARRY))
}

/// Whether an effect places an Aura: no proficiency, Dual Wield, Parry or riding passive does.
fn places_auras(ctx: &ReducerContext, spell_id: u32) -> bool {
    ctx.db
        .game_spell_effect()
        .by_spell()
        .filter(spell_id)
        .any(|effect| effect.kind & KIND_AURA_BIT != 0)
}

pub(crate) fn learn_spell(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    learn(ctx, guid, spell_id, SkillStart::Starting);
}

/// A talent rank, whose Auras `talent::apply_talent_rank` places with the talent's stack.
pub(crate) fn learn_talent_rank(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    grant(ctx, guid, spell_id, SkillStart::Starting, true);
}

fn learn(ctx: &ReducerContext, guid: u64, spell_id: u32, start: SkillStart) {
    grant(ctx, guid, spell_id, start, false);
}

fn grant(ctx: &ReducerContext, guid: u64, spell_id: u32, start: SkillStart, talent: bool) {
    let order = learn_order(
        spell_id,
        |id| knows_spell(ctx, guid, id),
        |id| {
            if talent && id == spell_id {
                return 0;
            }
            ctx.db
                .game_spell_chain()
                .spell_id()
                .find(id)
                .map_or(0, |chain| chain.prev_spell)
        },
        |id| {
            ctx.db
                .game_spell_learn()
                .by_parent()
                .filter(id)
                .map(|row| (row.learn_spell, row.inactive))
                .collect()
        },
    );
    for (id, inactive) in order {
        if talent && id == spell_id {
            record(ctx, guid, id, start, false);
            continue;
        }
        // A profession can teach additional spells while this grant is in progress.
        if !knows_spell(ctx, guid, id) {
            crate::skill::learn_spell_skill(ctx, guid, id);
        }
        if let Some(change) = record(ctx, guid, id, start, inactive) {
            cast_learned_passive(ctx, guid, id, &change);
        }
    }
}

// Player::AddSpell learns the previous rank first. Player::LearnSpell announces each
// dependent before its parent. Talent ranks skip predecessor grants.
fn learn_order(
    root: u32,
    known: impl Fn(u32) -> bool,
    previous: impl Fn(u32) -> u32,
    links: impl Fn(u32) -> Vec<(u32, bool)>,
) -> Vec<(u32, bool)> {
    let mut seen = HashSet::new();
    let mut pending = vec![(root, false, false)];
    let mut order = Vec::new();
    while let Some((id, inactive, expanded)) = pending.pop() {
        if expanded {
            order.push((id, inactive));
        } else if id != 0 && seen.insert(id) && !known(id) {
            pending.push((id, inactive, true));
            pending.extend(
                links(id)
                    .into_iter()
                    .rev()
                    .map(|(dep, hidden)| (dep, hidden, false)),
            );
            pending.push((previous(id), false, false));
        }
    }
    order
}

/// Writes a spell the Character did not know; `None` when it knew it.
fn record(
    ctx: &ReducerContext,
    guid: u64,
    spell_id: u32,
    start: SkillStart,
    inactive: bool,
) -> Option<BookChange> {
    if knows_spell(ctx, guid, spell_id) {
        return None;
    }
    ctx.db.game_player_spell().insert(PlayerSpell {
        id: 0,
        character_guid: guid,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        spell_id,
        inactive,
    });
    let change = if inactive {
        BookChange::Hidden
    } else {
        book_change(ctx, guid, spell_id)
    };
    if matches!(change, BookChange::Replaces { .. }) {
        upgrade_action_buttons(ctx, guid);
    }
    crate::native::book::spell_learned(ctx, guid, spell_id, &change);
    crate::skill::grant_rogue_skill_on_learn(ctx, guid, spell_id);
    crate::skill::grant_combat_skill_on_learn(ctx, guid, spell_id, start);
    if !inactive && grants_defense(ctx, spell_id) {
        crate::spell::recompute_sheet(ctx, guid);
    }
    Some(change)
}

/// vmangos `Player::AddSpell` casts an active learned passive (`IsNeedCastPassiveLikeSpellAtLearn`).
/// A retired rank's passive ends, as `RemoveNoStackAurasDueToAuraHolder` keeps the stronger rank.
fn cast_learned_passive(ctx: &ReducerContext, guid: u64, spell_id: u32, change: &BookChange) {
    let spells = ctx.db.game_spell();
    let passive = |id: u32| {
        spells
            .spell_id()
            .find(id)
            .is_some_and(|spell| spell.attributes & SPELL_ATTR_PASSIVE != 0)
    };
    let active = match change {
        BookChange::Shown => true,
        BookChange::Hidden => false,
        BookChange::Replaces { retired, shown } => {
            let ended: Vec<u32> = retired.iter().copied().filter(|&id| passive(id)).collect();
            strip_spell_auras(ctx, guid, &ended);
            *shown == spell_id
        }
    };
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let Some(spell) = spells.spell_id().find(spell_id).filter(|_| active) else {
        return;
    };
    if crate::form::binds_to_forms(ctx, &spell) {
        crate::form::project_form(ctx, guid);
    } else if spell.attributes & SPELL_ATTR_PASSIVE != 0 && places_auras(ctx, spell_id) {
        crate::spell::apply_spell_auras(ctx, spell_id, guid, unit.level as u8, 1);
        crate::spell::recompute_sheet(ctx, guid);
    }
}

/// What a learned spell does to the book the client shows.
pub(crate) enum BookChange {
    Shown,
    Hidden,
    /// The known ranks it succeeds leave the book; `shown` takes their place.
    Replaces {
        retired: Vec<u32>,
        shown: u32,
    },
}

#[derive(Default)]
struct Ranks {
    successors: BTreeMap<u32, Option<u32>>,
    first: BTreeMap<u32, u32>,
}

thread_local! {
    static RANKS: RefCell<Option<Ranks>> = const { RefCell::new(None) };
}

/// Only imported links stay fixed while spells are granted or removed.
pub(crate) fn hold_ranks() -> impl Drop {
    struct Scope(bool);
    impl Drop for Scope {
        fn drop(&mut self) {
            if self.0 {
                RANKS.take();
            }
        }
    }
    RANKS.with_borrow_mut(|held| {
        let first = held.is_none();
        held.get_or_insert_with(Ranks::default);
        Scope(first)
    })
}

/// vmangos `GetSpellBookSuccessorSpellId`: the spell that takes `spell_id`'s place in the book.
fn book_successor(ctx: &ReducerContext, spell_id: u32) -> Option<u32> {
    let find = || {
        ctx.db
            .game_spell_book_successor()
            .spell_id()
            .find(spell_id)
            .map(|row| row.successor_spell_id)
    };
    RANKS.with_borrow_mut(|held| match held {
        Some(ranks) => *ranks.successors.entry(spell_id).or_insert_with(find),
        None => find(),
    })
}

const RANKS_FOLLOWED_AT_MOST: u8 = 32;

/// The rank of `spell_id`'s family the book shows: the last successor the Character knows.
fn shown_rank(ctx: &ReducerContext, guid: u64, spell_id: u32) -> u32 {
    let mut shown = spell_id;
    for _ in 0..RANKS_FOLLOWED_AT_MOST {
        match book_successor(ctx, shown).filter(|&next| knows_spell(ctx, guid, next)) {
            Some(next) => shown = next,
            None => break,
        }
    }
    shown
}

/// vmangos `Player::AddSpell`: a spell is inactive while its book successor is known.
fn book_change(ctx: &ReducerContext, guid: u64, spell_id: u32) -> BookChange {
    let shown = shown_rank(ctx, guid, spell_id);
    let retired: Vec<u32> = ctx
        .db
        .game_spell_book_successor()
        .by_successor()
        .filter(spell_id)
        .map(|row| row.spell_id)
        .filter(|&earlier| knows_spell(ctx, guid, earlier))
        .collect();
    if !retired.is_empty() {
        BookChange::Replaces { retired, shown }
    } else if shown != spell_id {
        BookChange::Hidden
    } else {
        BookChange::Shown
    }
}

/// vmangos `Player::HasActiveSpell`: a known spell whose book successor is unknown.
pub(crate) fn knows_active_spell(ctx: &ReducerContext, guid: u64, spell_id: u32) -> bool {
    ctx.db
        .game_player_spell()
        .by_character_spell()
        .filter((guid, spell_id))
        .any(|row| !row.inactive)
        && !book_successor(ctx, spell_id).is_some_and(|next| knows_spell(ctx, guid, next))
}

/// vmangos `Player::SendInitialSpells`: the known spells that are not superseded.
pub(crate) fn active_spells(ctx: &ReducerContext, guid: u64) -> Vec<u32> {
    let known: Vec<_> = ctx
        .db
        .game_player_spell()
        .by_character()
        .filter(guid)
        .collect();
    let held: HashSet<u32> = known.iter().map(|row| row.spell_id).collect();
    known
        .into_iter()
        .filter(|row| !row.inactive)
        .map(|row| row.spell_id)
        .filter(|&spell_id| !book_successor(ctx, spell_id).is_some_and(|next| held.contains(&next)))
        .collect()
}

/// A button on a rank the book no longer shows moves to the rank it shows.
pub(crate) fn upgrade_action_buttons(ctx: &ReducerContext, guid: u64) {
    let actions = ctx.db.game_player_action();
    for mut action in actions
        .by_character()
        .filter(guid)
        .filter(|action| action.action_type == crate::action_bar::ACTION_BUTTON_SPELL)
        .collect::<Vec<_>>()
    {
        let shown = shown_rank(ctx, guid, action.action);
        if shown != action.action {
            action.action = shown;
            actions.id().update(action);
        }
    }
}

/// vmangos `Player::RemoveSpell`: the spell's Auras end with it.
pub(crate) fn forget_spell(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    forget_spells(ctx, guid, &[spell_id]);
}

pub(crate) fn forget_spells(ctx: &ReducerContext, guid: u64, removing: &[u32]) {
    for &spell_id in removing {
        remove_rank(ctx, guid, spell_id, removing);
    }
}

fn restored_rank(
    removed: u32,
    previous: u32,
    removing: &[u32],
    successor: Option<u32>,
    active: bool,
) -> Option<u32> {
    (active && previous != 0 && successor == Some(removed) && !removing.contains(&previous))
        .then_some(previous)
}

fn remove_rank(ctx: &ReducerContext, guid: u64, spell_id: u32, removing: &[u32]) {
    let spells = ctx.db.game_player_spell();
    let known: Vec<PlayerSpell> = spells
        .by_character_spell()
        .filter((guid, spell_id))
        .collect();
    if known.is_empty() {
        return;
    }
    let visible = known.iter().any(|row| !row.inactive);
    let was_active = visible && knows_active_spell(ctx, guid, spell_id);
    for row in known {
        spells.id().delete(row.id);
    }
    // Removing a talent rank also removes its hidden form passives.
    for link in ctx
        .db
        .game_spell_learn()
        .by_parent()
        .filter(spell_id)
        .filter(|link| link.inactive)
    {
        if ctx
            .db
            .game_player_spell()
            .by_character_spell()
            .filter((guid, link.learn_spell))
            .any(|row| row.inactive)
        {
            remove_rank(ctx, guid, link.learn_spell, removing);
        }
    }
    strip_spell_auras(ctx, guid, &[spell_id]);
    if was_active && grants_defense(ctx, spell_id) {
        crate::spell::recompute_sheet(ctx, guid);
    }
    if !visible {
        return;
    }
    let restored = ctx
        .db
        .game_spell_chain()
        .spell_id()
        .find(spell_id)
        .filter(|chain| was_active && chain.prev_spell != 0)
        .and_then(|chain| {
            let previous = chain.prev_spell;
            restored_rank(
                spell_id,
                previous,
                removing,
                book_successor(ctx, previous),
                knows_active_spell(ctx, guid, previous),
            )
        });
    if let Some(previous) = restored {
        let actions = ctx.db.game_player_action();
        for mut action in actions
            .by_character()
            .filter(guid)
            .filter(|action| {
                action.action_type == crate::action_bar::ACTION_BUTTON_SPELL
                    && action.action == spell_id
            })
            .collect::<Vec<_>>()
        {
            action.action = previous;
            actions.id().update(action);
        }
        cast_learned_passive(ctx, guid, previous, &BookChange::Shown);
    }
    crate::native::book::spell_forgotten(ctx, guid, spell_id, restored);
}

pub(crate) fn strip_spell_auras(ctx: &ReducerContext, guid: u64, spell_ids: &[u32]) {
    let stripped: Vec<_> = super::auras_on(ctx, guid)
        .filter(|a| spell_ids.contains(&a.spell_id))
        .collect();
    super::shed_auras(ctx, stripped);
}

/// The first rank of `spell_id`'s chain; an unranked spell is its own first rank.
pub(crate) fn first_rank(ctx: &ReducerContext, spell_id: u32) -> u32 {
    let find = || {
        ctx.db
            .game_spell_chain()
            .spell_id()
            .find(spell_id)
            .map_or(spell_id, |chain| chain.first_spell)
    };
    RANKS.with_borrow_mut(|held| match held {
        Some(ranks) => *ranks.first.entry(spell_id).or_insert_with(find),
        None => find(),
    })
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

#[table(accessor = game_spell_learn, index(accessor = by_parent, btree(columns = [parent_spell])))]
pub struct SpellLearn {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub parent_spell: u32,
    pub learn_spell: u32,
    #[default(false)]
    pub inactive: bool,
}

pub(crate) use self::learn_spell as learn_spell_with_dependents;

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

#[cfg(test)]
fn dependent_spell_ids(rows: &[(u32, u32)], parent_spell: u32) -> Vec<u32> {
    rows.iter()
        .filter(|&&(parent, _)| parent == parent_spell)
        .map(|&(_, learn)| learn)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{dependent_spell_ids, learn_order};
    use crate::seed::CREATEINFO_KIT;

    #[test]
    fn a_nested_instance_load_keeps_the_login_rank_links() {
        use super::{hold_ranks, RANKS};
        let login = hold_ranks();
        RANKS.with_borrow_mut(|held| {
            held.as_mut().unwrap().first.insert(2, 1);
        });
        {
            let _load = hold_ranks();
            RANKS.with_borrow_mut(|held| {
                let ranks = held.as_mut().unwrap();
                assert_eq!(ranks.first.get(&2), Some(&1));
                ranks.successors.insert(1, Some(2));
            });
        }
        RANKS.with_borrow(|held| assert_eq!(held.as_ref().unwrap().successors[&1], Some(2)));
        drop(login);
        RANKS.with_borrow(|held| assert!(held.is_none()));
    }

    #[test]
    fn forgetting_pet_hardiness_restores_only_a_surviving_book_predecessor() {
        use super::restored_rank;
        assert_eq!(
            restored_rank(6281, 6280, &[6281], Some(6281), true),
            Some(6280)
        );
        assert_eq!(
            restored_rank(6281, 6280, &[6281, 6280], Some(6281), true),
            None
        );
        assert_eq!(restored_rank(6281, 6280, &[6281], None, true), None);
        assert_eq!(restored_rank(6281, 6280, &[6281], Some(6281), false), None);
    }

    #[test]
    fn feline_swiftness_learns_its_hidden_form_passive_before_the_visible_rank() {
        let order = learn_order(
            17002,
            |_| false,
            |_| 0,
            |id| {
                if id == 17002 {
                    vec![(24867, true)]
                } else {
                    vec![]
                }
            },
        );
        assert_eq!(order, [(24867, true), (17002, false)]);
    }

    #[test]
    fn beast_training_announces_both_growls_before_the_parent() {
        let rows = [(5149, 1853), (5149, 14922)];
        let order = learn_order(
            5149,
            |_| false,
            |_| 0,
            |id| {
                dependent_spell_ids(&rows, id)
                    .into_iter()
                    .map(|spell| (spell, false))
                    .collect()
            },
        );
        assert_eq!(
            order.into_iter().map(|(id, _)| id).collect::<Vec<_>>(),
            [1853, 14922, 5149]
        );
    }

    #[test]
    fn nested_links_preserve_sibling_order_and_break_cycles_and_diamonds() {
        let rows = [(1, 2), (1, 3), (2, 4), (4, 1), (3, 4)];
        let order = learn_order(
            1,
            |_| false,
            |_| 0,
            |id| {
                dependent_spell_ids(&rows, id)
                    .into_iter()
                    .map(|spell| (spell, false))
                    .collect()
            },
        );
        assert_eq!(
            order.into_iter().map(|(id, _)| id).collect::<Vec<_>>(),
            [4, 2, 3, 1]
        );
    }

    #[test]
    fn a_direct_rank_grant_fills_only_missing_predecessors_first() {
        let order = learn_order(4, |id| id == 1, |id| id - 1, |_| vec![]);
        assert_eq!(
            order.into_iter().map(|(id, _)| id).collect::<Vec<_>>(),
            [2, 3, 4]
        );
    }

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
