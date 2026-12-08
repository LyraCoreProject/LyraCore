use spacetimedb::{log, table, ReducerContext, Table};

use super::catalogue::TemplateEquipment;
use super::eventai::RelayFlagOperation;
use super::eventai::{CreaturePresentationInstruction, CreaturePresentationMount, FlagOverride};
use crate::{
    game_creature_ai_state, game_creature_template, game_item_template, game_world_entity,
};

// vmangos `DEFAULT_WORLD_OBJECT_SIZE`, which a display without an addon row keeps.
const DEFAULT_BOUNDING_RADIUS_YD: f32 = 0.389;

const NOT_ATTACKABLE: u32 = 0x0000_0002;
const IMMUNE_TO_PLAYERS: u32 = 0x0000_0100;
const IMMUNE_TO_CREATURES: u32 = 0x0000_0200;
const RAJAXX_CLIENT_PROJECTION: u32 = 0x0000_0040;
const NOT_SELECTABLE: u32 = 0x0200_0000;
const PRESENTATION_UNIT_FLAGS: u32 = NOT_ATTACKABLE
    | IMMUNE_TO_PLAYERS
    | IMMUNE_TO_CREATURES
    | RAJAXX_CLIENT_PROJECTION
    | NOT_SELECTABLE;

/// Shows the virtual equipment of three item entries on a creature; entry 0 clears a slot.
pub(crate) fn equip_swap(
    ctx: &ReducerContext,
    creature_guid: u64,
    main_hand: u32,
    off_hand: u32,
    ranged: u32,
) -> Result<(), String> {
    let e = crate::helpers::live_entity(ctx, creature_guid)
        .map_err(|_| format!("no live entity {creature_guid}"))?;
    if e.is_player() {
        return Err("equip_swap targets creatures only".to_string());
    }
    let items = [main_hand, off_hand, ranged];
    shown_equipment(
        creature_guid,
        e.instance_id,
        items,
        equipment_displays(ctx, items)?,
    )
    .replace(ctx);
    Ok(())
}

/// vmangos `Creature::LoadDefaultEquipment`: `creature` shows `event` equipment when given, else a
/// choice of its template's equipment, else none; a template whose choices weigh 0 keeps the
/// current slots. An item the Realm lacks leaves its slot empty.
pub(crate) fn wear_default_equipment(
    ctx: &ReducerContext,
    creature: &crate::WorldEntity,
    event: Option<[u32; 3]>,
) {
    let Some(items) = event else {
        wear_template_equipment(ctx, creature, creature.entry);
        return;
    };
    show_equipment(ctx, creature, TemplateEquipment::Items(items));
}

/// Shows a choice of template `entry`'s equipment, else none (vmangos `Creature::LoadEquipment`).
pub(crate) fn wear_template_equipment(
    ctx: &ReducerContext,
    creature: &crate::WorldEntity,
    entry: u32,
) {
    show_equipment(ctx, creature, super::catalogue::equipment(ctx, entry));
}

fn show_equipment(ctx: &ReducerContext, creature: &crate::WorldEntity, choice: TemplateEquipment) {
    let items = match choice {
        TemplateEquipment::Items(items) => items,
        TemplateEquipment::Unpicked => return,
        TemplateEquipment::NoEquipment => {
            crate::EncounterEquip::delete(ctx, creature.guid);
            return;
        }
    };
    let displays = items.map(|entry| {
        item_display(ctx, entry).unwrap_or_else(|reason| {
            log::warn!("creature {} shows an empty slot: {reason}", creature.guid);
            0
        })
    });
    shown_equipment(creature.guid, creature.instance_id, items, displays).replace(ctx);
}

fn shown_equipment(
    creature_guid: u64,
    instance_id: u64,
    [main_hand_item, off_hand_item, ranged_item]: [u32; 3],
    [main_hand, off_hand, ranged]: [u32; 3],
) -> crate::EncounterEquip {
    crate::EncounterEquip {
        creature_guid,
        instance_id,
        main_hand,
        off_hand,
        ranged,
        main_hand_item,
        off_hand_item,
        ranged_item,
    }
}

/// The item display ids virtual equipment shows for main hand, off hand and ranged item entries.
pub(crate) fn equipment_displays(
    ctx: &ReducerContext,
    items: [u32; 3],
) -> Result<[u32; 3], String> {
    Ok([
        item_display(ctx, items[0])?,
        item_display(ctx, items[1])?,
        item_display(ctx, items[2])?,
    ])
}

fn item_display(ctx: &ReducerContext, entry: u32) -> Result<u32, String> {
    if entry == 0 {
        return Ok(0);
    }
    ctx.db
        .game_item_template()
        .entry()
        .find(entry)
        .map(|item| item.display_id)
        .ok_or_else(|| format!("virtual equipment item {entry} is missing"))
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, Eq, PartialEq)]
pub enum NpcFlagsProjection {
    Base,
    Clear,
    GossipAndQuest,
}

#[table(accessor = game_creature_presentation)]
pub struct CreaturePresentation {
    #[primary_key]
    pub creature_guid: u64,
    pub lifecycle_id: u64,
    pub definition_revision: u64,
    pub faction_template_override: u32,
    pub has_faction_template_override: bool,
    pub display_template_override: u32,
    // Unread, like `mana_emptied`: auto-migrate cannot drop a column.
    pub creature_mount: CreaturePresentationMount,
    pub npc_flags: NpcFlagsProjection,
    pub not_attackable: FlagOverride,
    pub immune_to_players: FlagOverride,
    pub immune_to_creatures: FlagOverride,
    pub not_selectable: FlagOverride,
    pub rajaxx_client_projection: bool,
    pub mana_emptied: bool,
    pub virtual_main_hand_cleared: bool,
    #[default(None::<u32>)]
    pub npc_flags_override: Option<u32>,
}

#[table(accessor = game_creature_relay_temporary_faction)]
pub struct CreatureRelayTemporaryFaction {
    #[primary_key]
    pub creature_guid: u64,
}

pub(crate) fn apply_eventai_instruction(
    ctx: &ReducerContext,
    creature_guid: u64,
    lifecycle_id: u64,
    definition_revision: u64,
    instruction: CreaturePresentationInstruction,
) -> bool {
    let entities = ctx.db.game_world_entity();
    let Some(entity) = entities.guid().find(creature_guid) else {
        return false;
    };
    if entity.is_player()
        || (entity.owner_guid != 0 && !super::guardian::is_guardian(ctx, creature_guid))
        || entity.dead
    {
        return false;
    }
    let templates = ctx.db.game_creature_template();
    let Some(base) = templates.entry().find(entity.entry) else {
        return false;
    };
    let table = ctx.db.game_creature_presentation();
    let mut state = table
        .creature_guid()
        .find(creature_guid)
        .filter(|state| {
            state.lifecycle_id == lifecycle_id && state.definition_revision == definition_revision
        })
        .unwrap_or(CreaturePresentation {
            creature_guid,
            lifecycle_id,
            definition_revision,
            faction_template_override: 0,
            has_faction_template_override: false,
            display_template_override: 0,
            creature_mount: CreaturePresentationMount::Clear,
            npc_flags: NpcFlagsProjection::Base,
            not_attackable: FlagOverride::Base,
            immune_to_players: FlagOverride::Base,
            immune_to_creatures: FlagOverride::Base,
            not_selectable: FlagOverride::Base,
            rajaxx_client_projection: false,
            mana_emptied: false,
            virtual_main_hand_cleared: false,
            npc_flags_override: None,
        });
    match instruction {
        CreaturePresentationInstruction::SetFaction { faction_template } => {
            state.faction_template_override = faction_template;
            state.has_faction_template_override = true;
        }
        CreaturePresentationInstruction::ShowTemplateDisplay { template_entry } => {
            if templates.entry().find(template_entry).is_none() {
                return false;
            }
            state.display_template_override = template_entry;
        }
        CreaturePresentationInstruction::SetNpcFlags { flags } => {
            state.npc_flags = flags;
            state.npc_flags_override = None;
        }
        CreaturePresentationInstruction::ModifyNpcFlags(change) => {
            let super::eventai::RelayFlagChange { flags, operation } = change;
            if flags == 0 || flags & !3 != 0 {
                return false;
            }
            state.npc_flags_override = Some(apply_relay_flags(entity.npc_flags, flags, operation));
        }
        CreaturePresentationInstruction::SetCreatureMount { .. }
        | CreaturePresentationInstruction::EmptyMana => {}
        CreaturePresentationInstruction::ClearVirtualMainHand => {
            state.virtual_main_hand_cleared = true;
            crate::EncounterEquip::clear_main_hand(ctx, creature_guid);
        }
        CreaturePresentationInstruction::SetNotAttackable => {
            state.not_attackable = FlagOverride::Set;
        }
        CreaturePresentationInstruction::ClearNotAttackable => {
            state.not_attackable = FlagOverride::Clear;
        }
        CreaturePresentationInstruction::SetImmuneToPlayers => {
            state.immune_to_players = FlagOverride::Set;
        }
        CreaturePresentationInstruction::ClearImmuneToPlayers => {
            state.immune_to_players = FlagOverride::Clear;
        }
        CreaturePresentationInstruction::SetImmuneToCreatures => {
            state.immune_to_creatures = FlagOverride::Set;
        }
        CreaturePresentationInstruction::ClearImmuneToCreatures => {
            state.immune_to_creatures = FlagOverride::Clear;
        }
        CreaturePresentationInstruction::SetImmuneToPlayersAndCreatures => {
            state.immune_to_players = FlagOverride::Set;
            state.immune_to_creatures = FlagOverride::Set;
        }
        CreaturePresentationInstruction::ClearImmuneToPlayersAndCreatures => {
            state.immune_to_players = FlagOverride::Clear;
            state.immune_to_creatures = FlagOverride::Clear;
        }
        CreaturePresentationInstruction::SetNotSelectable => {
            state.not_selectable = FlagOverride::Set;
        }
        CreaturePresentationInstruction::SetRajaxxSpawnProtection(_) => {
            state.immune_to_players = FlagOverride::Set;
            state.immune_to_creatures = FlagOverride::Set;
            state.rajaxx_client_projection = true;
        }
    }
    let Some(mut entity) = entities.guid().find(creature_guid) else {
        return false;
    };
    project(ctx, &mut entity, &base, &state);
    apply_once(&mut entity, instruction);
    entity.update(ctx);
    if table.creature_guid().find(creature_guid).is_some() {
        table.creature_guid().update(state);
    } else {
        table.insert(state);
    }
    true
}

// vmangos changes a mount or mana once, so a later override leaves what happened since.
fn apply_once(entity: &mut crate::WorldEntity, instruction: CreaturePresentationInstruction) {
    match instruction {
        CreaturePresentationInstruction::SetCreatureMount { mount } => {
            entity.mount_display_id = mount.display_id();
        }
        CreaturePresentationInstruction::EmptyMana => entity.power = 0,
        _ => {}
    }
}

pub(crate) fn clear_eventai_presentation(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_relay_temporary_faction()
        .creature_guid()
        .delete(creature_guid);
    clear_if(ctx, creature_guid, |_| true);
}

pub(crate) fn clear_for_definition_revision(
    ctx: &ReducerContext,
    creature_guid: u64,
    definition_revision: u64,
) {
    clear_if(ctx, creature_guid, |state| {
        state.definition_revision != definition_revision
    });
}

pub(crate) fn apply_relay_faction(
    ctx: &ReducerContext,
    creature_guid: u64,
    faction_template: u32,
    restore_on_combat_stop: bool,
) -> Result<(), String> {
    let lifecycle_id = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(creature_guid)
        .map_or_else(
            || crate::creatures::current_life_seq(ctx, creature_guid),
            |state| state.lifecycle_id,
        );
    let revision = super::eventai::current_definition_revision(ctx, creature_guid).value;
    if !apply_eventai_instruction(
        ctx,
        creature_guid,
        lifecycle_id,
        revision,
        CreaturePresentationInstruction::SetFaction { faction_template },
    ) {
        return Err(format!(
            "relay faction subject {creature_guid} refused faction change"
        ));
    }
    let temporary = ctx.db.game_creature_relay_temporary_faction();
    if restore_on_combat_stop {
        if temporary.creature_guid().find(creature_guid).is_none() {
            temporary.insert(CreatureRelayTemporaryFaction { creature_guid });
        }
    } else {
        temporary.creature_guid().delete(creature_guid);
    }
    Ok(())
}

pub(crate) fn clear_relay_temporary_faction(ctx: &ReducerContext, creature_guid: u64) {
    if !ctx
        .db
        .game_creature_relay_temporary_faction()
        .creature_guid()
        .delete(creature_guid)
    {
        return;
    }
    let table = ctx.db.game_creature_presentation();
    let Some(mut state) = table.creature_guid().find(creature_guid) else {
        return;
    };
    state.has_faction_template_override = false;
    state.faction_template_override = 0;
    let entities = ctx.db.game_world_entity();
    let Some(mut entity) = entities.guid().find(creature_guid) else {
        return;
    };
    let Some(base) = ctx.db.game_creature_template().entry().find(entity.entry) else {
        return;
    };
    project(ctx, &mut entity, &base, &state);
    entity.update(ctx);
    table.creature_guid().update(state);
}

/// vmangos `UpdateModelData`: display extents, scaled by creature scale over display scale.
pub(crate) fn model_extents(
    ctx: &ReducerContext,
    creature: &crate::WorldEntity,
) -> lyracore_protocol::codec::ModelExtents {
    use super::catalogue::game_creature_display;
    let (combat_reach, scale) = crate::combat::reach::creature_reach_and_scale(ctx, creature);
    let bounding_radius = ctx
        .db
        .game_creature_display()
        .by_display()
        .filter(creature.display_id)
        .next()
        .map_or(DEFAULT_BOUNDING_RADIUS_YD, |display| {
            display.bounding_radius
        });
    lyracore_protocol::codec::ModelExtents {
        bounding_radius: bounding_radius * scale,
        combat_reach,
    }
}

pub(crate) fn apply_relay_stand_state(
    ctx: &ReducerContext,
    creature_guid: u64,
    stand_state: u8,
) -> Result<(), String> {
    let entities = ctx.db.game_world_entity();
    let mut entity = entities
        .guid()
        .find(creature_guid)
        .filter(|entity| !entity.is_player())
        .ok_or_else(|| format!("relay stand-state subject {creature_guid} is unavailable"))?;
    entity.unit_bytes_1 = (entity.unit_bytes_1 & !0xFF) | u32::from(stand_state);
    entity.update(ctx);
    Ok(())
}

/// vmangos `Creature::UpdateEntry` on a live creature: it takes template `entry` in place.
pub(crate) fn update_entry(
    ctx: &ReducerContext,
    creature_guid: u64,
    entry: u32,
) -> Result<(), String> {
    let template = ctx
        .db
        .game_creature_template()
        .entry()
        .find(entry)
        .ok_or_else(|| format!("creature template {entry} is missing"))?;
    let entities = ctx.db.game_world_entity();
    let old = entities
        .guid()
        .find(creature_guid)
        .filter(|entity| !entity.is_player() && !entity.dead)
        .ok_or_else(|| format!("template subject {creature_guid} is unavailable"))?;
    if old.entry == entry {
        return Ok(());
    }
    let left = ctx.db.game_creature_template().entry().find(old.entry);

    clear_eventai_presentation(ctx, creature_guid);
    clear_relay_temporary_faction(ctx, creature_guid);
    let mut entity = entities
        .guid()
        .find(creature_guid)
        .ok_or_else(|| format!("template subject {creature_guid} disappeared"))?;
    take_template(ctx, &mut entity, &template);
    let entity = entity.update(ctx);
    wear_default_equipment(ctx, &entity, None);
    crate::creatures::clear_gossip_menu_override(ctx, creature_guid);
    if let Some(left) = left {
        super::rest::follow_template(ctx, creature_guid, &left);
    }
    Ok(())
}

/// Gives `entity` `template`'s entry, stats and flags, a new model and the same share of health
/// and mana.
pub(crate) fn take_template(
    ctx: &ReducerContext,
    entity: &mut crate::WorldEntity,
    template: &crate::CreatureTemplate,
) {
    let (level, base_health) = crate::creatures::rolled_creature_stats(
        template.level,
        template.max_level,
        template.health,
        template.max_level_health,
        ctx.random(),
    );
    let stats = super::catalogue::level_stats(ctx, template, level);
    let max_health = stats
        .as_ref()
        .map_or_else(
            || crate::creatures::scale_health_for_rank(base_health, template.rank),
            |stats| stats.health,
        )
        .max(1);
    let (display_id, scale) = super::catalogue::display(ctx, template, ctx.random());
    let health = health_after_template_update(entity.health, entity.max_health, max_health);
    let in_combat = entity.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT;
    entity.entry = template.entry;
    entity.scale_x = if scale > 0.0 { scale } else { 1.0 };
    entity.display_id = display_id;
    entity.native_display_id = display_id;
    entity.level = level;
    entity.health = health;
    entity.max_health = max_health;
    entity.faction_template = template.faction_template;
    entity.npc_flags = template.npc_flags;
    entity.unit_flags = template.unit_flags | in_combat;
    entity.base_attack_time_ms = template.base_attack_time_ms;
    // A guardian keeps the physical swing it spawned with.
    if entity.owner_guid == 0 {
        entity.melee_school = template.damage_school;
    }
    entity.traits = (template.traits & lyracore_shared::constants::creature_traits::ON_UNIT)
        | (entity.traits & lyracore_shared::constants::creature_traits::RESTS);
    (entity.swing_time_ms, entity.off_hand_swing_time_ms) =
        crate::combat::visible_swing_times(ctx, entity);
    let max_mana = stats.as_ref().map_or_else(
        || crate::creatures::template_mana(template, level),
        |stats| stats.mana,
    );
    let own = entity.own_pool();
    if own.power_type == lyracore_shared::packing::power_type::MANA {
        entity.set_own_pool(
            mana_after_template_update(own.current, own.max, max_mana),
            max_mana,
        );
    }
    entity.armor = stats.map_or(template.armor, |stats| stats.armor);
}

// vmangos `Creature::UpdateEntry` keeps the share of mana, and fills a creature that held none.
fn mana_after_template_update(old_mana: u32, old_max_mana: u32, new_max_mana: u32) -> u32 {
    if old_max_mana == 0 {
        return new_max_mana;
    }
    (u64::from(old_mana) * u64::from(new_max_mana) / u64::from(old_max_mana))
        .min(u64::from(new_max_mana)) as u32
}

fn health_after_template_update(old_health: u32, old_max_health: u32, new_max_health: u32) -> u32 {
    if old_max_health == 0 {
        return new_max_health;
    }
    (u64::from(old_health) * u64::from(new_max_health) / u64::from(old_max_health))
        .clamp(1, u64::from(new_max_health)) as u32
}

pub(crate) fn apply_relay_npc_flags(
    ctx: &ReducerContext,
    creature_guid: u64,
    flags: u32,
    operation: RelayFlagOperation,
) -> Result<(), String> {
    let lifecycle_id = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(creature_guid)
        .map_or_else(
            || crate::creatures::current_life_seq(ctx, creature_guid),
            |state| state.lifecycle_id,
        );
    let revision = super::eventai::current_definition_revision(ctx, creature_guid).value;
    if !apply_eventai_instruction(
        ctx,
        creature_guid,
        lifecycle_id,
        revision,
        CreaturePresentationInstruction::ModifyNpcFlags(super::eventai::RelayFlagChange {
            flags,
            operation,
        }),
    ) {
        return Err(format!(
            "relay NPC-flag subject {creature_guid} refused flag change"
        ));
    }
    Ok(())
}

pub(crate) fn apply_relay_unit_flags(
    ctx: &ReducerContext,
    creature_guid: u64,
    flags: u32,
    operation: RelayFlagOperation,
) -> Result<(), String> {
    if flags == 0 || flags & !(IMMUNE_TO_PLAYERS | IMMUNE_TO_CREATURES) != 0 {
        return Err(format!("relay unit flags {flags:#x} are not named"));
    }
    let entity = ctx
        .db
        .game_world_entity()
        .guid()
        .find(creature_guid)
        .ok_or_else(|| format!("relay unit-flag subject {creature_guid} is unavailable"))?;
    let lifecycle_id = ctx
        .db
        .game_creature_ai_state()
        .creature_guid()
        .find(creature_guid)
        .map_or_else(
            || crate::creatures::current_life_seq(ctx, creature_guid),
            |state| state.lifecycle_id,
        );
    let revision = super::eventai::current_definition_revision(ctx, creature_guid).value;
    for (bit, set, clear) in [
        (
            IMMUNE_TO_PLAYERS,
            CreaturePresentationInstruction::SetImmuneToPlayers,
            CreaturePresentationInstruction::ClearImmuneToPlayers,
        ),
        (
            IMMUNE_TO_CREATURES,
            CreaturePresentationInstruction::SetImmuneToCreatures,
            CreaturePresentationInstruction::ClearImmuneToCreatures,
        ),
    ] {
        if flags & bit == 0 {
            continue;
        }
        let enabled = match operation {
            RelayFlagOperation::Add => true,
            RelayFlagOperation::Remove => false,
            RelayFlagOperation::Toggle => entity.unit_flags & bit == 0,
        };
        if !apply_eventai_instruction(
            ctx,
            creature_guid,
            lifecycle_id,
            revision,
            if enabled { set } else { clear },
        ) {
            return Err(format!(
                "relay unit-flag subject {creature_guid} refused flag change"
            ));
        }
    }
    Ok(())
}

fn apply_relay_flags(current: u32, flags: u32, operation: RelayFlagOperation) -> u32 {
    match operation {
        RelayFlagOperation::Add => current | flags,
        RelayFlagOperation::Remove => current & !flags,
        RelayFlagOperation::Toggle => current ^ flags,
    }
}

fn clear_if(
    ctx: &ReducerContext,
    creature_guid: u64,
    predicate: impl FnOnce(&CreaturePresentation) -> bool,
) {
    let table = ctx.db.game_creature_presentation();
    let Some(state) = table.creature_guid().find(creature_guid) else {
        return;
    };
    if !predicate(&state) {
        return;
    }
    table.creature_guid().delete(creature_guid);
    let entities = ctx.db.game_world_entity();
    let Some(mut entity) = entities.guid().find(creature_guid) else {
        return;
    };
    let Some(base) = ctx.db.game_creature_template().entry().find(entity.entry) else {
        return;
    };
    restore_base(ctx, &mut entity, &base, &state);
    entity.update(ctx);
}

fn project(
    ctx: &ReducerContext,
    entity: &mut crate::WorldEntity,
    base: &crate::CreatureTemplate,
    state: &CreaturePresentation,
) {
    entity.faction_template = if state.has_faction_template_override {
        state.faction_template_override
    } else {
        base_faction(ctx, entity, base)
    };
    if state.display_template_override != 0 {
        let display = ctx
            .db
            .game_creature_template()
            .entry()
            .find(state.display_template_override)
            .map_or(base.display_id, |template| template.display_id);
        entity.display_id = display;
        entity.native_display_id = display;
    }
    entity.npc_flags = state.npc_flags_override.unwrap_or(match state.npc_flags {
        NpcFlagsProjection::Base => base.npc_flags,
        NpcFlagsProjection::Clear => 0,
        NpcFlagsProjection::GossipAndQuest => 0x0000_0003,
    });
    entity.unit_flags = project_unit_flags(entity.unit_flags, base.unit_flags, state);
}

/// A unit's faction without an override: its summoner's or owner's, else its template's.
fn base_faction(
    ctx: &ReducerContext,
    entity: &crate::WorldEntity,
    base: &crate::CreatureTemplate,
) -> u32 {
    super::guardian::faction(ctx, entity.guid)
        .or_else(|| super::pet::owner_faction(ctx, entity))
        .unwrap_or(base.faction_template)
}

fn restore_base(
    ctx: &ReducerContext,
    entity: &mut crate::WorldEntity,
    base: &crate::CreatureTemplate,
    cleared: &CreaturePresentation,
) {
    entity.faction_template = base_faction(ctx, entity, base);
    if cleared.display_template_override != 0 {
        entity.display_id = base.display_id;
        entity.native_display_id = base.display_id;
    }
    entity.npc_flags = base.npc_flags;
    entity.unit_flags = (entity.unit_flags & !PRESENTATION_UNIT_FLAGS)
        | (base.unit_flags & PRESENTATION_UNIT_FLAGS);
}

fn project_unit_flags(current: u32, base: u32, state: &CreaturePresentation) -> u32 {
    let mut flags = (current & !PRESENTATION_UNIT_FLAGS) | (base & PRESENTATION_UNIT_FLAGS);
    flags = apply_flag_override(flags, NOT_ATTACKABLE, state.not_attackable);
    flags = apply_flag_override(flags, IMMUNE_TO_PLAYERS, state.immune_to_players);
    flags = apply_flag_override(flags, IMMUNE_TO_CREATURES, state.immune_to_creatures);
    flags = apply_flag_override(flags, NOT_SELECTABLE, state.not_selectable);
    if state.rajaxx_client_projection {
        flags |= RAJAXX_CLIENT_PROJECTION;
    }
    flags
}

fn apply_flag_override(flags: u32, bit: u32, override_state: FlagOverride) -> u32 {
    match override_state {
        FlagOverride::Base => flags,
        FlagOverride::Set => flags | bit,
        FlagOverride::Clear => flags & !bit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_update_preserves_health_percent_with_live_bounds() {
        assert_eq!(health_after_template_update(50, 100, 240), 120);
        assert_eq!(health_after_template_update(1, 100, 1), 1);
        assert_eq!(health_after_template_update(100, 0, 240), 240);
    }

    #[test]
    fn template_update_keeps_the_share_of_mana_and_fills_a_creature_without_mana() {
        assert_eq!(mana_after_template_update(150, 300, 600), 300);
        assert_eq!(mana_after_template_update(0, 300, 600), 0);
        assert_eq!(mana_after_template_update(0, 0, 600), 600);
    }

    #[test]
    fn named_overrides_keep_unrelated_dynamic_flags() {
        let state = CreaturePresentation {
            creature_guid: 1,
            lifecycle_id: 1,
            definition_revision: 1,
            faction_template_override: 0,
            has_faction_template_override: false,
            display_template_override: 0,
            creature_mount: CreaturePresentationMount::Clear,
            npc_flags: NpcFlagsProjection::Base,
            not_attackable: FlagOverride::Clear,
            immune_to_players: FlagOverride::Set,
            immune_to_creatures: FlagOverride::Base,
            not_selectable: FlagOverride::Base,
            rajaxx_client_projection: false,
            mana_emptied: false,
            virtual_main_hand_cleared: false,
            npc_flags_override: None,
        };
        let combat_flag = lyracore_shared::constants::unit_flags::IN_COMBAT;
        let projected = project_unit_flags(NOT_ATTACKABLE | combat_flag, NOT_ATTACKABLE, &state);
        assert_eq!(projected & NOT_ATTACKABLE, 0);
        assert_ne!(projected & IMMUNE_TO_PLAYERS, 0);
        assert_ne!(projected & combat_flag, 0);
    }
}
