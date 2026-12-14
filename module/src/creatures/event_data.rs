// vmangos `game_event_creature_data` on creatures; read docs/schema.md#game-events first.

use spacetimedb::{log, ReducerContext};

use crate::game_events::{creature_data_worn, GameEventCreatureData};
use crate::game_spell;
use crate::spell::cast::resolve::{cast_self_aura, CastOrigin};
use crate::{
    game_creature_spawn, game_creature_template, game_encounter_equip, game_world_entity,
    CreatureTemplate, WorldEntity,
};

/// The template a creature of its own entry `own_entry` takes while it wears `worn`, if another:
/// the first that a row names and the Realm holds.
fn worn_template(
    ctx: &ReducerContext,
    worn: &[GameEventCreatureData],
    own_entry: u32,
) -> Option<CreatureTemplate> {
    let template = worn
        .iter()
        .filter(|data| data.creature_entry != 0)
        .find_map(|data| {
            ctx.db
                .game_creature_template()
                .entry()
                .find(data.creature_entry)
        })
        .or_else(|| {
            let entry = crate::game_events::dragon_entry(ctx, own_entry)?;
            ctx.db.game_creature_template().entry().find(entry)
        })?;
    (template.entry != own_entry).then_some(template)
}

pub(crate) fn worn_equipment(
    ctx: &ReducerContext,
    worn: &[GameEventCreatureData],
) -> Option<[u32; 3]> {
    worn.iter().find_map(|data| data.equipment(ctx))
}

fn worn_display(worn: &[GameEventCreatureData]) -> Option<&GameEventCreatureData> {
    worn.iter().find(|row| row.display_id != 0)
}

fn shows_model(entity: &WorldEntity, data: &GameEventCreatureData) -> bool {
    entity.native_display_id == data.display_id
        || (data.alternate_display_id != 0 && entity.native_display_id == data.alternate_display_id)
}

fn addon_scale(ctx: &ReducerContext, display_id: u32) -> Option<f32> {
    use super::catalogue::game_display_combat_reach;
    ctx.db
        .game_display_combat_reach()
        .display_id()
        .find(display_id)
        .map(|addon| {
            if addon.display_scale > 0.0 {
                addon.display_scale
            } else {
                1.0
            }
        })
}

/// Creature::InitEntry chooses scale before rolling the alternate gender.
fn wear_display(
    ctx: &ReducerContext,
    entity: &mut WorldEntity,
    (data, scale): (&GameEventCreatureData, f32),
) {
    let display = if data.alternate_display_id != 0
        && ctx.random::<bool>()
        && addon_scale(ctx, data.alternate_display_id).is_some()
    {
        data.alternate_display_id
    } else {
        data.display_id
    };
    entity.display_id = display;
    entity.native_display_id = display;
    entity.scale_x = scale;
}

/// A transform or form coming off must recover the event model's scale, even if the
/// template uses the same model at a different scale.
pub(crate) fn display_scale(ctx: &ReducerContext, entity: &WorldEntity) -> Option<f32> {
    let spawn = ctx.db.game_creature_spawn().guid().find(entity.guid)?;
    let worn = creature_data_worn(ctx, source_guid(&spawn));
    if let Some(data) = worn_display(&worn).filter(|row| shows_model(entity, row)) {
        return addon_scale(ctx, data.display_id);
    }
    super::catalogue::addon_display(ctx, source_guid(&spawn))
        .filter(|row| row.display_id == entity.native_display_id)
        .map(|row| row.scale)
}

fn source_guid(spawn: &crate::CreatureSpawn) -> u64 {
    if spawn.source_guid == 0 {
        spawn.guid
    } else {
        spawn.source_guid
    }
}

/// Gives a creature about to enter the world the template of the event data its spawn wears, as
/// vmangos `Creature::LoadFromDB` does; `cast_at_spawn` finishes it once it is in the world.
pub(crate) fn wear_at_spawn(
    ctx: &ReducerContext,
    entity: &mut WorldEntity,
) -> Option<Vec<GameEventCreatureData>> {
    let Some(spawn) = ctx.db.game_creature_spawn().guid().find(entity.guid) else {
        return Some(Vec::new());
    };
    let worn = creature_data_worn(ctx, source_guid(&spawn));
    let model = match worn_display(&worn) {
        Some(data) => Some((data, addon_scale(ctx, data.display_id)?)),
        None => None,
    };
    if let Some(template) = worn_template(ctx, &worn, entity.entry) {
        let mount = spawn.rest_mount(&template);
        if mount != entity.mount_display_id {
            super::rest::remember_event_mount(ctx, entity.guid, mount);
        }
        super::presentation::take_template(ctx, entity, &template);
        entity.leave_rest();
        entity.take_rest(&spawn, &template, |spell_id| {
            super::rest::holds_aura(ctx, spell_id)
        });
    }
    if let Some(model) = model {
        wear_display(ctx, entity, model);
    }
    Some(worn)
}

pub(crate) fn cast_at_spawn(
    ctx: &ReducerContext,
    creature_guid: u64,
    worn: &[GameEventCreatureData],
) {
    for data in worn {
        cast_on_itself(ctx, creature_guid, data.start_spell);
    }
}

/// vmangos `GameEventMgr::UpdateCreatureData` for `data` as its event starts (`running`) or stops,
/// with `worn` the spawn's rows of running events; returns the creatures it changed. A start spell
/// whose aura the creature already has, from its spawn, is not cast again.
pub(crate) fn follow_event(
    ctx: &ReducerContext,
    data: &GameEventCreatureData,
    running: bool,
    worn: &[GameEventCreatureData],
) -> usize {
    let spawns = ctx.db.game_creature_spawn();
    let creatures: Vec<(u64, u32)> = spawns
        .guid()
        .find(data.spawn_guid)
        .into_iter()
        .chain(spawns.by_source_guid().filter(data.spawn_guid))
        .map(|spawn| (spawn.guid, spawn.entry))
        .collect();
    creatures
        .into_iter()
        .filter(|&(guid, own_entry)| follow_one(ctx, guid, own_entry, data, running, worn))
        .count()
}

fn follow_one(
    ctx: &ReducerContext,
    creature_guid: u64,
    own_entry: u32,
    data: &GameEventCreatureData,
    running: bool,
    worn: &[GameEventCreatureData],
) -> bool {
    let Some(entity) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return false;
    };
    let model = match worn_display(worn) {
        Some(row) => {
            let Some(scale) = addon_scale(ctx, row.display_id) else {
                return false;
            };
            Some((row, scale))
        }
        None => None,
    };
    let mut changed = false;
    let entry = worn_template(ctx, worn, own_entry).map_or(own_entry, |template| template.entry);
    if entity.entry != entry {
        let result = if entity.dead {
            update_corpse(ctx, entity, entry)
        } else {
            super::presentation::update_entry(ctx, creature_guid, entry)
        };
        match result {
            Ok(()) => changed = true,
            Err(reason) => {
                log::warn!("game events: creature {creature_guid} keeps its entry: {reason}")
            }
        }
    }
    // A template change always resets the model. Otherwise only the first
    // display row can change what the creature wears on a start or stop.
    let update_display = match model {
        Some((winner, _)) => changed || (data.display_id != 0 && data.data_id <= winner.data_id),
        None => !changed && !running && data.display_id != 0,
    };
    if update_display {
        changed |= follow_display(ctx, creature_guid, model, data);
    }
    changed |= match worn_equipment(ctx, worn) {
        Some(items) => wear_equipment(ctx, creature_guid, items),
        None => take_off_equipment(ctx, creature_guid, data),
    };
    // An overlapping event can still own the same aura.
    let remove = if running {
        data.end_spell
    } else {
        data.start_spell
    };
    if !worn.iter().any(|row| row.start_spell == remove) {
        changed |= take_off_spell(ctx, creature_guid, remove);
    }
    if running {
        changed |= !has_aura(ctx, creature_guid, data.start_spell)
            && cast_on_itself(ctx, creature_guid, data.start_spell);
    } else {
        changed |= cast_on_itself(ctx, creature_guid, data.end_spell);
    }
    changed
}

fn follow_display(
    ctx: &ReducerContext,
    guid: u64,
    model: Option<(&GameEventCreatureData, f32)>,
    data: &GameEventCreatureData,
) -> bool {
    let Some(mut creature) = ctx.db.game_world_entity().guid().find(guid) else {
        return false;
    };
    if let Some(model) = model {
        wear_display(ctx, &mut creature, model);
    } else {
        // A template change already chose its normal model. A display-only stop
        // makes that choice without resetting stats or reviving a corpse.
        if !shows_model(&creature, data) {
            return false;
        }
        let Some(template) = ctx.db.game_creature_template().entry().find(creature.entry) else {
            return false;
        };
        let (display, scale, gender) = super::catalogue::spawn_display(
            ctx,
            &template,
            super::catalogue::spawn_source(ctx, guid),
        );
        creature.unit_bytes_0 =
            super::spawn::creature_bytes(template.unit_class, gender, creature.power_type());
        creature.display_id = display;
        creature.native_display_id = display;
        creature.scale_x = scale;
    }
    creature.update(ctx);
    true
}

/// The map worker also visits corpses. Change their appearance without restarting AI,
/// restoring health, or moving the despawn deadline. Wielders replace their loot.
fn update_corpse(ctx: &ReducerContext, mut corpse: WorldEntity, entry: u32) -> Result<(), String> {
    let template = ctx
        .db
        .game_creature_template()
        .entry()
        .find(entry)
        .ok_or_else(|| format!("creature template {entry} is missing"))?;
    super::presentation::take_template(ctx, &mut corpse, &template);
    corpse.health = 0;
    let corpse = corpse.update(ctx);
    super::presentation::wear_default_equipment(ctx, &corpse, None);
    crate::loot::wielded::equip_corpse(ctx, &corpse);
    Ok(())
}

fn shown_equipment(ctx: &ReducerContext, creature_guid: u64) -> Option<[u32; 3]> {
    ctx.db
        .game_encounter_equip()
        .creature_guid()
        .find(creature_guid)
        .map(|row| [row.main_hand_item, row.off_hand_item, row.ranged_item])
}

fn wear_equipment(ctx: &ReducerContext, creature_guid: u64, items: [u32; 3]) -> bool {
    if shown_equipment(ctx, creature_guid) == Some(items) {
        return false;
    }
    let [main_hand, off_hand, ranged] = items;
    if let Err(reason) =
        super::presentation::equip_swap(ctx, creature_guid, main_hand, off_hand, ranged)
    {
        log::warn!("game events: creature {creature_guid} keeps its equipment: {reason}");
        return false;
    }
    true
}

/// Restore the default equipment only if the creature still wears an event set.
fn take_off_equipment(
    ctx: &ReducerContext,
    creature_guid: u64,
    data: &GameEventCreatureData,
) -> bool {
    if !shown_equipment(ctx, creature_guid).is_some_and(|items| data.includes_equipment(items)) {
        return false;
    }
    let Some(creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return false;
    };
    super::presentation::wear_default_equipment(ctx, &creature, None);
    if creature.dead {
        crate::loot::wielded::equip_corpse(ctx, &creature);
    }
    true
}

/// Unit::AddSpellAuraHolder accepts death-persistent and dead-target spells.
/// SpellEntry::IsDeathOnlySpell also recognizes ghost-only spells and Waiting to Resurrect.
fn admits_corpse(spell: &crate::Spell) -> bool {
    const ALLOW_DEAD_TARGET: u32 = 0x1;
    const ONLY_ON_GHOSTS: u32 = 0x1000;
    const ALLOW_AURA_WHILE_DEAD: u32 = 0x0010_0000;
    spell.attributes_ex_2 & ALLOW_DEAD_TARGET != 0
        || spell.attributes_ex_3 & (ONLY_ON_GHOSTS | ALLOW_AURA_WHILE_DEAD) != 0
        || spell.spell_id == 2584
}

/// vmangos `CastSpell(this, spell, true)`: a triggered cast on itself.
fn cast_on_itself(ctx: &ReducerContext, creature_guid: u64, spell_id: u32) -> bool {
    if spell_id == 0 {
        return false;
    }
    let Some(creature) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return false;
    };
    let level = creature.level as u8;
    let result = if creature.dead
        && ctx
            .db
            .game_spell()
            .spell_id()
            .find(spell_id)
            .as_ref()
            .is_some_and(admits_corpse)
    {
        cast_self_aura(
            ctx,
            creature_guid,
            spell_id,
            level,
            CastOrigin::DeadCreatureCallbackTriggered,
        )
    } else {
        crate::spell::cast_triggered(ctx, creature_guid, spell_id, level, creature_guid)
    };
    if let Err(reason) = result {
        log::warn!("game events: creature {creature_guid} cannot cast {spell_id}: {reason}");
        return false;
    }
    true
}

fn has_aura(ctx: &ReducerContext, creature_guid: u64, spell_id: u32) -> bool {
    spell_id != 0
        && crate::spell::auras_on(ctx, creature_guid).any(|aura| aura.spell_id == spell_id)
}

fn take_off_spell(ctx: &ReducerContext, creature_guid: u64, spell_id: u32) -> bool {
    if !has_aura(ctx, creature_guid, spell_id) {
        return false;
    }
    crate::spell::spellbook::strip_spell_auras(ctx, creature_guid, &[spell_id]);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpse_event_casts_require_death_persistence_or_permission_to_target_the_dead() {
        let mut spell = crate::Spell::blank(1, "Event costume");
        assert!(!admits_corpse(&spell));
        spell.attributes_ex_3 = 0x0010_0000;
        assert!(admits_corpse(&spell));
        spell.attributes_ex_3 = 0x1000;
        assert!(admits_corpse(&spell));
        spell.attributes_ex_3 = 0;
        spell.attributes_ex_2 = 1;
        assert!(admits_corpse(&spell));
        spell.attributes_ex_2 = 2;
        assert!(!admits_corpse(&spell));
        spell.spell_id = 2584;
        assert!(admits_corpse(&spell));
    }
}
