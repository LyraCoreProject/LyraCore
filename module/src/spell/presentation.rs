use crate::creatures::catalogue::game_display_combat_reach;
use crate::{game_aura, game_creature_template, game_world_entity, CreatureTemplate, WorldEntity};
use lyracore_shared::faction::{team_for_race, TEAM_HORDE};
use lyracore_shared::spell::taxonomy::{A_TRANSFORM, P_ENTRY};
use spacetimedb::ReducerContext;

/// Shows the unit's transform Aura model, else its Form's model for its team, else its own model,
/// each at its scale over the unit's base scale. See docs/schema.md "Forms".
pub(crate) fn recompute_display(ctx: &ReducerContext, guid: u64) {
    show_model(ctx, guid, transform_template(ctx, guid).as_ref());
}

/// vmangos `Aura::HandleAuraTransform`: the model, and the equipment a creature wears with it.
pub(crate) fn project_transform(ctx: &ReducerContext, guid: u64) {
    let transform = transform_template(ctx, guid);
    let Some(unit) = show_model(ctx, guid, transform.as_ref()).filter(|unit| !unit.is_player())
    else {
        return;
    };
    let entry = transform.map_or(unit.entry, |template| template.entry);
    crate::creatures::presentation::wear_template_equipment(ctx, &unit, entry);
}

fn show_model(
    ctx: &ReducerContext,
    guid: u64,
    transform: Option<&CreatureTemplate>,
) -> Option<WorldEntity> {
    let mut entity = ctx.db.game_world_entity().guid().find(guid)?;
    let (display, model_scale) = transform
        .map(template_model)
        .or_else(|| form_display(ctx, &entity))
        .unwrap_or((entity.native_display_id, 1.0));
    let scale = base_scale(ctx, &entity).map_or(entity.scale_x, |base| base * model_scale);
    if entity.display_id == display && entity.scale_x == scale {
        return Some(entity);
    }
    entity.display_id = display;
    entity.scale_x = scale;
    Some(entity.update(ctx))
}

fn template_model(template: &CreatureTemplate) -> (u32, f32) {
    let scale = if template.scale > 0.0 {
        template.scale
    } else {
        1.0
    };
    (template.display_id, scale)
}

/// The creature template of the newest transform Aura that names one with a model.
fn transform_template(ctx: &ReducerContext, guid: u64) -> Option<CreatureTemplate> {
    ctx.db
        .game_aura()
        .by_target()
        .filter(&guid)
        .filter(|a| a.eff_kind == A_TRANSFORM && a.eff_p0_kind == P_ENTRY)
        .filter_map(|a| {
            let entry = u32::try_from(a.eff_p0).ok()?;
            let template = ctx.db.game_creature_template().entry().find(entry)?;
            (template.display_id != 0).then_some((a.applied_at, a.id, template))
        })
        .max_by_key(|&(applied_at, id, _)| (applied_at, id))
        .map(|(_, _, template)| template)
}

/// vmangos `Unit::InitPlayerDisplayIds`: the scale of the race's display, such as a tauren's.
pub(crate) fn native_character_scale(ctx: &ReducerContext, native_display_id: u32) -> f32 {
    ctx.db
        .game_display_combat_reach()
        .display_id()
        .find(native_display_id)
        .map(|display| display.display_scale)
        .filter(|scale| *scale > 0.0)
        .unwrap_or(1.0)
}

/// The model and scale of the unit's Form: a creature takes the Alliance model, as vmangos
/// `GetShapeshiftDisplayInfo` does.
fn form_display(ctx: &ReducerContext, unit: &WorldEntity) -> Option<(u32, f32)> {
    let form = crate::form::active_form(ctx, unit.guid)?;
    let horde = unit.is_player() && team_for_race(unit.race()) == TEAM_HORDE;
    let model = if horde {
        form.horde_display_id
    } else {
        form.alliance_display_id
    };
    (model != 0).then_some((model, form.display_scale))
}

/// The scale a model's scale multiplies: a creature's from its template, None if the template is
/// gone, and a Character's native display's.
fn base_scale(ctx: &ReducerContext, unit: &WorldEntity) -> Option<f32> {
    if unit.is_player() {
        return Some(native_character_scale(ctx, unit.native_display_id));
    }
    let template = ctx.db.game_creature_template().entry().find(unit.entry)?;
    if unit.owner_guid != 0
        && matches!(
            crate::creatures::live_pet_kind(ctx, unit.guid),
            crate::creatures::PetKind::Hunter { .. }
        )
    {
        if let Some(scale) = crate::creatures::hunter_pet::family_scale(
            ctx,
            u32::from(template.creature_family),
            unit.level,
        ) {
            return Some(scale);
        }
    }
    if let Some(scale) = crate::creatures::event_data::display_scale(ctx, unit) {
        return Some(scale);
    }
    Some(crate::creatures::catalogue::native_scale(
        ctx,
        &template,
        unit.native_display_id,
    ))
}
