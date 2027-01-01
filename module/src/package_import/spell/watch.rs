use std::cell::RefCell;
use std::collections::BTreeMap;

use lyracore_package_delta::ids::FIXTURE_SPELL_ID_FLOOR;
use lyracore_package_delta::{is_package_spell_id, PrimaryKey, TracedRow, SPELL_FAMILY};
use spacetimedb::{reducer, ReducerContext, Table};

use crate::creatures::eventai::tables::game_creature_ai_spell_metadata;
use crate::form::{game_form, game_form_spell};
use crate::helpers::require_operator;
use crate::import_meta::game_import_meta;
use crate::operator_content::spells::game_operator_spell_source;
use crate::outside_writes::Watched;
use crate::package_import::{
    check_claims_belong_to, check_update_targets, stamp_provenance, ApplyPlan, ClaimFamily, Family,
};
use crate::spell::movement::MovementSpell;
use crate::spell::stacking::{game_spell_group, game_spell_group_rule};
use crate::spell::tables::{
    game_spell_area_mode, game_spell_form, game_spell_reagent, game_spell_tool,
};
use crate::{game_spell, game_spell_effect, game_spell_follow_up, Spell, SpellEffect};

const IMPORT_REQUIRED: &str = "the watched spell base needs a full import";

struct Applied {
    base: Option<String>,
    rows: BTreeMap<PrimaryKey, (TracedRow, Original)>,
}

enum Original {
    Spell(u32, Option<Box<Spell>>),
    Effect(u64, Option<SpellEffect>),
}

thread_local! {
    static WATCHED: Watched = Watched::default();
    static APPLIED: RefCell<Option<Applied>> = const { RefCell::new(None) };
}

pub(in crate::package_import) fn forget_base() {
    APPLIED.take();
}

fn forget<R>(_: Option<&R>, _: Option<&R>) {
    forget_base();
}

fn watch(ctx: &ReducerContext) -> bool {
    let db = &ctx.db;
    db.game_import_meta().on_write(forget)
        && db.game_spell().on_write(forget)
        && db.game_spell_effect().on_write(forget)
        && db.game_spell_reagent().on_write(forget)
        && db.game_spell_tool().on_write(forget)
        && db.game_creature_ai_spell_metadata().on_write(forget)
        && db.game_spell_follow_up().on_write(forget)
        && db.game_spell_area_mode().on_write(forget)
        && db.game_spell_form().on_write(forget)
        && db.game_operator_spell_source().on_write(forget)
        && db.game_form().on_write(forget)
        && db.game_form_spell().on_write(forget)
        && db.game_spell_group().on_write(forget)
        && db.game_spell_group_rule().on_write(forget)
}

pub(crate) fn spell_base_stamped(ctx: &ReducerContext) {
    WATCHED.with(|watched| watched.register(|| watch(ctx)));
    APPLIED.set(Some(Applied {
        base: None,
        rows: BTreeMap::new(),
    }));
}

fn edit<T>(ctx: &ReducerContext, key: PrimaryKey, write: impl FnOnce() -> T) -> T {
    let PrimaryKey::Spell { spell_id } = key else {
        return write();
    };
    let flags = || {
        ctx.db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .as_ref()
            .map(MovementSpell::of)
            .unwrap_or_default()
    };
    let before = flags();
    let result = write();
    if before != flags() {
        crate::spell::movement::forget(ctx);
    }
    result
}

impl Original {
    fn read(ctx: &ReducerContext, row: &TracedRow) -> Result<Self, String> {
        match row.key() {
            PrimaryKey::Spell { spell_id } => Ok(Self::Spell(
                spell_id,
                ctx.db.game_spell().spell_id().find(spell_id).map(Box::new),
            )),
            PrimaryKey::SpellEffect { .. } => Ok(Self::Effect(
                row.row_id(),
                ctx.db.game_spell_effect().id().find(row.row_id()),
            )),
            _ => Err(IMPORT_REQUIRED.into()),
        }
    }

    fn restore(self, ctx: &ReducerContext) {
        match self {
            Self::Spell(id, original) => {
                if let Some(spell) = original {
                    super::write_form_set(ctx, &spell);
                    ctx.db.game_spell().spell_id().update(*spell);
                } else {
                    crate::spell::delete_form_set(ctx, id);
                    ctx.db.game_spell().spell_id().delete(id);
                }
            }
            Self::Effect(id, original) => {
                let effects = ctx.db.game_spell_effect();
                if let Some(effect) = original {
                    effects.id().update(effect);
                } else {
                    effects.id().delete(id);
                }
            }
        }
    }
}

// Only the importer sets imported, immediately after replacing and stamping the whole family.
#[reducer]
pub fn apply_watched_spells(
    ctx: &ReducerContext,
    base: String,
    packed: String,
    imported: bool,
) -> Result<(), String> {
    require_operator(ctx)?;
    let plan = ApplyPlan::read(&packed)?;
    check_claims_belong_to(ClaimFamily::Spell, &plan.rows)?;
    if !WATCHED.with(Watched::holds)
        || !plan.rows.iter().all(|row| {
            matches!(row.key(),
                PrimaryKey::Spell { spell_id } | PrimaryKey::SpellEffect { spell_id, .. }
                if spell_id < FIXTURE_SPELL_ID_FLOOR || is_package_spell_id(spell_id)
            )
        })
    {
        if imported {
            return crate::package_import::apply_package_deltas(ctx, SPELL_FAMILY.into(), packed);
        }
        return Err(IMPORT_REQUIRED.into());
    }
    let meta = ctx
        .db
        .game_import_meta()
        .family()
        .find(SPELL_FAMILY.to_owned())
        .ok_or(IMPORT_REQUIRED)?;
    let mut applied = APPLIED
        .take()
        .filter(|old| {
            if imported {
                old.base.is_none()
            } else {
                old.base.as_ref() == Some(&base)
            }
        })
        .ok_or(IMPORT_REQUIRED)?;

    check_update_targets(ctx, &super::OPS, &plan)?;
    if imported {
        super::clear_package_range(ctx);
    }
    let mut rows = BTreeMap::new();
    for row in &plan.rows {
        let previous = match applied.rows.remove(&row.key()) {
            Some((old, original)) if old == *row => {
                rows.insert(row.key(), (old, original));
                continue;
            }
            other => other,
        };
        let original = edit(ctx, row.key(), || {
            if let Some((_, original)) = previous {
                original.restore(ctx);
            }
            let original = Original::read(ctx, row)?;
            super::write_row(ctx, row)?;
            Ok::<_, String>(original)
        })?;
        rows.insert(row.key(), (row.clone(), original));
    }
    for (old, original) in applied.rows.into_values() {
        edit(ctx, old.key(), || original.restore(ctx));
    }
    super::check_written_rows(ctx, &plan.rows)?;
    if !imported {
        crate::import_meta::stamp(
            ctx,
            SPELL_FAMILY,
            &meta.source_sha,
            &meta.file_hash,
            meta.row_count,
        );
    }
    stamp_provenance(ctx, Family::Claims(ClaimFamily::Spell), &plan.packages);
    APPLIED.set(Some(Applied {
        base: Some(base),
        rows,
    }));
    Ok(())
}
