//! Imported rows are constant during combat. Keep them only until this call's reads end.

use std::collections::HashMap;
use std::rc::Rc;

use spacetimedb::ReducerContext;

use crate::creatures::catalogue::{game_creature_defense, CreatureDefense};
use crate::faction::{game_faction, game_faction_template, Faction, FactionTemplate};
use crate::{game_creature_template, game_spell, CreatureTemplate, Spell};

type Rows<T> = HashMap<u32, Option<Rc<T>>>;

#[derive(Default)]
pub(crate) struct Catalogue {
    spells: Rows<Spell>,
    templates: Rows<FactionTemplate>,
    factions: Rows<Faction>,
    creatures: Rows<CreatureTemplate>,
    defenses: Rows<CreatureDefense>,
}

fn read<T: spacetimedb::sats::Serialize>(
    id: u32,
    rows: impl FnOnce(&mut Catalogue) -> &mut Rows<T>,
    find: impl Fn() -> Option<T>,
) -> Option<Rc<T>> {
    let Some(held) = crate::pass::with_catalogue(|catalogue| {
        rows(catalogue)
            .entry(id)
            .or_insert_with(|| find().map(Rc::new))
            .clone()
    }) else {
        return find().map(Rc::new);
    };
    let encoded =
        |row: Option<&T>| row.map(|row| spacetimedb::sats::bsatn::to_vec(row).unwrap_or_default());
    crate::pass::audit(
        std::any::type_name::<T>(),
        || encoded(held.as_deref()),
        || encoded(find().as_ref()),
    );
    held
}

pub(crate) fn spell(ctx: &ReducerContext, id: u32) -> Option<Rc<Spell>> {
    read(
        id,
        |c| &mut c.spells,
        || ctx.db.game_spell().spell_id().find(id),
    )
}

pub(crate) fn faction_template(ctx: &ReducerContext, id: u32) -> Option<Rc<FactionTemplate>> {
    read(
        id,
        |c| &mut c.templates,
        || ctx.db.game_faction_template().id().find(id),
    )
}

pub(crate) fn faction(ctx: &ReducerContext, id: u32) -> Option<Rc<Faction>> {
    read(
        id,
        |c| &mut c.factions,
        || ctx.db.game_faction().faction_id().find(id),
    )
}

pub(crate) fn creature(ctx: &ReducerContext, entry: u32) -> Option<Rc<CreatureTemplate>> {
    read(
        entry,
        |c| &mut c.creatures,
        || ctx.db.game_creature_template().entry().find(entry),
    )
}

pub(crate) fn defense(ctx: &ReducerContext, entry: u32) -> Option<Rc<CreatureDefense>> {
    read(
        entry,
        |c| &mut c.defenses,
        || ctx.db.game_creature_defense().entry().find(entry),
    )
}
