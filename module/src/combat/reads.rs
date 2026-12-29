//! Imported rows are constant during combat. Keep them only until this call's reads end.

use std::collections::BTreeMap;
use std::rc::Rc;

use spacetimedb::ReducerContext;

use crate::creatures::catalogue::{game_creature_defense, CreatureDefense};
use crate::faction::{game_faction, game_faction_template, Faction, FactionTemplate};
use crate::form::{game_form, Form};
use crate::spell::tables::SpellThreat;
use crate::{game_creature_template, game_spell, CreatureTemplate, Spell};

type Rows<T> = BTreeMap<u32, Option<Rc<T>>>;
type Requirements = ([u32; 2], Vec<(u32, u32)>);

#[derive(Default)]
pub(crate) struct Catalogue {
    pub(crate) settings: Option<crate::nav::Settings>,
    pub(crate) requirements: BTreeMap<u32, Requirements>,
    pub(crate) area_modes: BTreeMap<u64, u8>,
    pub(crate) spell_forms: BTreeMap<(u32, Option<u32>), crate::spell::FormRequirement>,
    pub(crate) skill_flags: BTreeMap<(u8, u8, u32), Option<i32>>,
    spells: Rows<Spell>,
    forms: Rows<Form>,
    threat: Rows<SpellThreat>,
    templates: Rows<FactionTemplate>,
    factions: Rows<Faction>,
    creatures: Rows<CreatureTemplate>,
    defenses: Rows<CreatureDefense>,
}

pub(crate) fn value<K: Ord, T: Clone + PartialEq + std::fmt::Debug>(
    key: K,
    rows: impl FnOnce(&mut Catalogue) -> &mut BTreeMap<K, T>,
    find: impl Fn() -> T,
) -> T {
    let Some(held) =
        crate::pass::with_catalogue(|c| rows(c).entry(key).or_insert_with(&find).clone())
    else {
        return find();
    };
    crate::pass::audit(std::any::type_name::<T>(), || held.clone(), find);
    held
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

pub(crate) fn form(ctx: &ReducerContext, id: u32) -> Option<Rc<Form>> {
    read(
        id,
        |c| &mut c.forms,
        || ctx.db.game_form().form_id().find(id),
    )
}

pub(crate) fn spell_threat(
    id: u32,
    find: impl Fn() -> Option<SpellThreat>,
) -> Option<Rc<SpellThreat>> {
    read(id, |c| &mut c.threat, find)
}

#[cfg(test)]
mod tests {
    use super::spell_threat;

    #[test]
    fn a_missing_threat_row_is_shared_with_nested_casts_and_expires_with_the_pass() {
        let calls = std::cell::Cell::new(0);
        let read = || {
            spell_threat(1, || {
                calls.set(calls.get() + 1);
                None
            })
        };
        {
            let _pass = crate::pass::hold_reads();
            assert!(read().is_none());
            let _spell = crate::pass::hold_reads();
            assert!(read().is_none());
        }
        let _next = crate::pass::hold_reads();
        assert!(read().is_none());
        // A fixture build also compares each answer with a fresh read.
        let audits = if cfg!(feature = "conformance_test_fixture") {
            3
        } else {
            0
        };
        assert_eq!(calls.get(), 2 + audits);
    }

    #[test]
    fn a_cast_charging_extra_reagents_does_not_change_the_recipe() {
        let _reads = crate::pass::hold_reads();
        let load = || super::value(1, |c| &mut c.requirements, || ([0, 0], vec![(7, 2)]));
        let (_, mut items) = load();
        items[0].1 += 1;
        assert_eq!(load().1, [(7, 2)]);
    }
}
