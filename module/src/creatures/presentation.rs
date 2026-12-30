use std::cell::RefCell;

use rustc_hash::FxHashMap;
use spacetimedb::{log, table, ReducerContext, Table};

use super::catalogue::TemplateEquipment;
use super::eventai::RelayFlagOperation;
use super::eventai::{
    CreaturePresentationInstruction, CreaturePresentationMount, FlagOverride, ScriptDisplay,
    ScriptDisplayAction,
};
use crate::items::invtype;
use crate::outside_writes::Derived;
use crate::{
    game_creature_ai_state, game_creature_spell_list, game_creature_template, game_encounter_equip,
    game_item_template, game_world_entity,
};
pub(crate) use lyracore_shared::constants::unit_flags::SCRIPT_UNIT_FLAGS;
use lyracore_shared::constants::unit_flags::{
    IMMUNE_TO_NPC, IMMUNE_TO_PLAYER, NOT_ATTACKABLE_1, NOT_SELECTABLE, PACIFIED, PLUS_MOB,
    SPAWNING, STUNNED,
};
use lyracore_shared::item::item_class;

// vmangos `DEFAULT_WORLD_OBJECT_SIZE`, which a display without an addon row keeps.
const DEFAULT_BOUNDING_RADIUS_YD: f32 = 0.389;

// Stun is a live flag shared with Aura handling. A later projection must not restore it.
const PRESENTATION_UNIT_FLAGS: u32 = SCRIPT_UNIT_FLAGS & !STUNNED;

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

/// Map::ScriptCommand_SetEquipment leaves negative slots untouched, including their display.
pub(crate) fn apply_equipment(
    ctx: &ReducerContext,
    creature: &crate::WorldEntity,
    change: super::eventai::relay::RelayEquipment,
) -> Result<(), String> {
    if creature.is_player() {
        return Err("equipment requires a creature".into());
    }
    if change.reset_default {
        wear_template_equipment(ctx, creature, creature.entry);
        return Ok(());
    }
    if change.main_hand < 0 && change.off_hand < 0 && change.ranged < 0 {
        return Ok(());
    }
    let mut row = ctx
        .db
        .game_encounter_equip()
        .creature_guid()
        .find(creature.guid)
        .unwrap_or_else(|| shown_equipment(creature.guid, creature.instance_id, [0; 3], [0; 3]));
    change_slots(&mut row, change, |entry| item_display(ctx, entry))?;
    row.replace(ctx);
    Ok(())
}

fn change_slots(
    row: &mut crate::EncounterEquip,
    change: super::eventai::relay::RelayEquipment,
    display_for: impl Fn(u32) -> Result<u32, String>,
) -> Result<(), String> {
    for (slot, item, display) in [
        (
            change.main_hand,
            &mut row.main_hand_item,
            &mut row.main_hand,
        ),
        (change.off_hand, &mut row.off_hand_item, &mut row.off_hand),
        (change.ranged, &mut row.ranged_item, &mut row.ranged),
    ] {
        if let Ok(entry) = u32::try_from(slot) {
            *item = entry;
            *display = display_for(entry)?;
        }
    }
    Ok(())
}

/// vmangos `Creature::LoadDefaultEquipment`: `creature` shows `event` equipment when given, else its spawn override, else a
/// choice of its template's equipment, else none; a template whose choices weigh 0 keeps the
/// current slots. A creature that wields its loot then rolls it and takes up its weapons. An item
/// the Realm lacks leaves its slot empty.
pub(crate) fn wear_default_equipment(
    ctx: &ReducerContext,
    creature: &crate::WorldEntity,
    event: Option<[u32; 3]>,
) {
    let Some(items) = event.or_else(|| super::catalogue::spawn_equipment(ctx, creature.guid))
    else {
        let choice = super::catalogue::equipment(ctx, creature.entry);
        show_equipment(ctx, creature, wield_loot(ctx, creature, choice));
        return;
    };
    show_equipment(ctx, creature, TemplateEquipment::Items(items));
}

/// `choice` with the weapons a wielder takes up from the loot it rolls now; any other
/// creature keeps `choice` and rolls nothing.
fn wield_loot(
    ctx: &ReducerContext,
    creature: &crate::WorldEntity,
    choice: TemplateEquipment,
) -> TemplateEquipment {
    if !creature.has_trait(lyracore_shared::constants::creature_traits::WIELDS_LOOT) {
        return choice;
    }
    let worn = match choice {
        TemplateEquipment::Items(items) => items,
        TemplateEquipment::NoEquipment => [0; 3],
        TemplateEquipment::Unpicked => ctx
            .db
            .game_encounter_equip()
            .creature_guid()
            .find(creature.guid)
            .map_or([0; 3], |row| {
                [row.main_hand_item, row.off_hand_item, row.ranged_item]
            }),
    };
    let loot = crate::loot::roll_wielded_loot(ctx, creature)
        .into_iter()
        .filter(|rolled| !rolled.quest_only)
        .filter_map(|rolled| held_item(ctx, rolled.item_entry));
    let taken = wielded_slots(
        worn.map(|entry| held_item(ctx, entry).unwrap_or_default()),
        loot,
    );
    let mut items = worn;
    for (slot, item) in items.iter_mut().zip(taken) {
        if let Some(item) = item {
            *slot = item.entry;
        }
    }
    if items == worn {
        choice
    } else {
        TemplateEquipment::Items(items)
    }
}

/// Only the virtual item's class determines whether a creature has a weapon.
pub(crate) fn has_weapon(ctx: &ReducerContext, guid: u64, off_hand: bool) -> bool {
    let Some(row) = ctx.db.game_encounter_equip().creature_guid().find(guid) else {
        return false;
    };
    let entry = if off_hand {
        row.off_hand_item
    } else {
        row.main_hand_item
    };
    entry != 0 && held_item(ctx, entry).is_some_and(|item| item.class == item_class::WEAPON)
}

pub(crate) fn projectile(ctx: &ReducerContext, guid: u64) -> Option<(u32, u32)> {
    let row = ctx.db.game_encounter_equip().creature_guid().find(guid)?;
    [
        (row.main_hand_item, row.main_hand),
        (row.off_hand_item, row.off_hand),
        (row.ranged_item, row.ranged),
    ]
    .into_iter()
    .filter(|(entry, _)| *entry != 0)
    .find_map(|(entry, display)| {
        let item = ctx.db.game_item_template().entry().find(entry)?;
        weapon_projectile(item.class, item.subclass, item.inventory_type, display)
    })
}

fn weapon_projectile(
    class: u8,
    subclass: u8,
    inventory_type: u8,
    display: u32,
) -> Option<(u32, u32)> {
    use crate::items::weapon_subclass as weapon;
    if class != item_class::WEAPON {
        return None;
    }
    match subclass {
        weapon::BOW | weapon::CROSSBOW => Some((5996, u32::from(invtype::AMMO))),
        weapon::GUN => Some((5998, u32::from(invtype::AMMO))),
        weapon::THROWN if display != 0 => Some((display, u32::from(inventory_type))),
        _ => None,
    }
}

/// An item a creature holds, as its virtual item info describes it; the default holds nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct HeldItem {
    entry: u32,
    class: u8,
    inventory_type: u8,
}

fn held_item(ctx: &ReducerContext, entry: u32) -> Option<HeldItem> {
    ctx.db
        .game_item_template()
        .entry()
        .find(entry)
        .map(|template| HeldItem {
            entry,
            class: template.class,
            inventory_type: template.inventory_type,
        })
}

/// vmangos `Creature::LoadDefaultEquipment`: the loot item each of main hand, off hand and ranged
/// takes over `worn`, the first that fits in roll order; `None` keeps the worn item.
fn wielded_slots(
    worn: [HeldItem; 3],
    loot: impl IntoIterator<Item = HeldItem>,
) -> [Option<HeldItem>; 3] {
    let [mut main_hand, mut off_hand, _] = worn;
    let mut taken = [None; 3];
    for item in loot {
        let main_hand_fits = matches!(
            item.inventory_type,
            invtype::WEAPON | invtype::WEAPON_MAINHAND
        ) || (item.inventory_type == invtype::TWO_HAND_WEAPON
            && off_hand.entry == 0);
        if taken[0].is_none() && main_hand_fits {
            taken[0] = Some(item);
            main_hand = item;
            continue;
        }
        let off_hand_fits = matches!(
            item.inventory_type,
            invtype::WEAPON | invtype::WEAPON_OFFHAND | invtype::SHIELD | invtype::HOLDABLE
        );
        if taken[1].is_none()
            && main_hand.inventory_type != invtype::TWO_HAND_WEAPON
            && off_hand_fits
        {
            taken[1] = Some(item);
            off_hand = item;
            continue;
        }
        let ranged_fits = item.class == item_class::WEAPON
            && matches!(
                item.inventory_type,
                invtype::RANGED | invtype::THROWN | invtype::RANGED_RIGHT
            );
        if taken[2].is_none() && ranged_fits {
            taken[2] = Some(item);
        }
    }
    taken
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
    Gossip,
    QuestGiver,
}

#[table(accessor = game_creature_presentation, name = "volatile_game_creature_presentation")]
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
    // Some(0) suppresses the spawn mount on return home.
    #[default(None::<u32>)]
    pub default_mount_override: Option<u32>,
    #[default(FlagOverride::Base)]
    pub not_attackable_1: FlagOverride,
    #[default(FlagOverride::Base)]
    pub pacified: FlagOverride,
    #[default(FlagOverride::Base)]
    pub plus_mob: FlagOverride,
    #[default(None::<Vec<Option<i32>>>)]
    pub resistance_fields: Option<Vec<Option<i32>>>,
}

impl CreaturePresentation {
    fn write_resistance(&mut self, school: u8, value: i32) -> bool {
        if !(2..=6).contains(&school) {
            return false;
        }
        self.resistance_fields.get_or_insert_with(|| vec![None; 7])[usize::from(school)] =
            Some(value);
        true
    }

    pub(crate) fn resistance(&self, school: usize) -> Option<i32> {
        self.resistance_fields
            .as_ref()?
            .get(school)
            .copied()
            .flatten()
    }
}

#[table(
    accessor = game_creature_relay_temporary_faction,
    name = "volatile_game_creature_relay_temporary_faction",
)]
pub struct CreatureRelayTemporaryFaction {
    #[primary_key]
    pub creature_guid: u64,
    #[default(false)]
    pub until_home: bool,
}

// FIELD_SET and FLAG_SET operate on the object while its corpse still exists.
fn corpse_field_write(instruction: CreaturePresentationInstruction) -> bool {
    use CreaturePresentationInstruction::*;
    matches!(
        instruction,
        SetMaxMana(_)
            | SetAttackPower(_)
            | SetResistance(_)
            | EmptyMana
            | SetNpcFlags { .. }
            | ModifyNpcFlags(_)
            | ModifyUnitFlags(_)
            | SetNotAttackable
            | ClearNotAttackable
            | SetImmuneToPlayers
            | ClearImmuneToPlayers
            | SetImmuneToCreatures
            | ClearImmuneToCreatures
            | SetImmuneToPlayersAndCreatures
            | ClearImmuneToPlayersAndCreatures
            | SetNotSelectable
    )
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
    match instruction {
        CreaturePresentationInstruction::SetEquipment(change) => {
            return apply_equipment(ctx, &entity, change).is_ok()
        }
        CreaturePresentationInstruction::ScriptDisplay(change) => {
            return script_display(ctx, &entity, change, false).is_ok()
        }
        CreaturePresentationInstruction::ShowTemplateDisplay { template_entry } => {
            return script_display(
                ctx,
                &entity,
                ScriptDisplay {
                    action: ScriptDisplayAction::Morph,
                    id: template_entry,
                    from_template: true,
                },
                false,
            )
            .is_ok();
        }
        _ => {}
    }
    if entity.is_player()
        || (entity.owner_guid != 0 && !super::guardian::is_guardian(ctx, creature_guid))
        || (entity.dead && !corpse_field_write(instruction))
    {
        return false;
    }
    let templates = ctx.db.game_creature_template();
    let Some(base) = templates.entry().find(entity.entry) else {
        return false;
    };
    let mut state = presentation_state(ctx, creature_guid, lifecycle_id, definition_revision);
    match instruction {
        CreaturePresentationInstruction::FactionUntilCombatStop { faction_template } => {
            return apply_relay_faction(ctx, creature_guid, faction_template, true).is_ok();
        }
        CreaturePresentationInstruction::SetResistance(field) => {
            if !state.write_resistance(field.school, field.value) {
                return false;
            }
        }
        CreaturePresentationInstruction::FactionUntilHome { faction_template } => {
            return faction_until_home(ctx, creature_guid, faction_template).is_ok();
        }
        CreaturePresentationInstruction::RestoreFaction => {
            ctx.db
                .game_creature_relay_temporary_faction()
                .creature_guid()
                .delete(creature_guid);
            restore_faction(ctx, creature_guid);
            return true;
        }
        CreaturePresentationInstruction::SetFaction { faction_template } => {
            // Grark's two-minute EventAI reset must not turn him hostile mid-escort.
            if entity.entry == super::grark::ENTRY
                && faction_template == 29
                && super::grark::escorting(ctx, creature_guid)
            {
                return true;
            }
            ctx.db
                .game_creature_relay_temporary_faction()
                .creature_guid()
                .delete(creature_guid);
            state.faction_template_override = faction_template;
            state.has_faction_template_override = true;
        }
        CreaturePresentationInstruction::GameObject(action) => {
            return action.apply(ctx, &entity).is_ok();
        }
        CreaturePresentationInstruction::SetGossipMenu { menu_id } => {
            return super::set_creature_gossip_menu(ctx, creature_guid, menu_id).is_ok();
        }
        CreaturePresentationInstruction::Appearance(_)
        | CreaturePresentationInstruction::ShowTemplateDisplay { .. }
        | CreaturePresentationInstruction::SetEquipment(_)
        | CreaturePresentationInstruction::ScriptDisplay(_) => {
            unreachable!("dispatched before projection")
        }
        CreaturePresentationInstruction::SetNpcFlags { flags } => {
            state.npc_flags = flags;
            state.npc_flags_override = None;
        }
        CreaturePresentationInstruction::ModifyNpcFlags(change) => {
            let super::eventai::RelayFlagChange { flags, operation } = change;
            if flags == 0 {
                return true;
            }
            if flags & !lyracore_shared::constants::npc_flags::SCRIPT_NPC_FLAGS != 0 {
                return false;
            }
            state.npc_flags_override = Some(apply_relay_flags(entity.npc_flags, flags, operation));
        }
        CreaturePresentationInstruction::SetCreatureMount { .. }
        | CreaturePresentationInstruction::SetFly(_)
        | CreaturePresentationInstruction::SetMaxMana(_)
        | CreaturePresentationInstruction::SetAttackPower(_)
        | CreaturePresentationInstruction::EmptyMana => {}
        CreaturePresentationInstruction::ClearVirtualMainHand => {
            state.virtual_main_hand_cleared = true;
            crate::EncounterEquip::clear_main_hand(ctx, creature_guid);
        }
        CreaturePresentationInstruction::ModifyUnitFlags(change) => {
            // Rift Spawn 649204 passes zero. SetFlag succeeds without changing the field.
            if change.flags == 0 {
                return true;
            }
            if change.flags & !SCRIPT_UNIT_FLAGS != 0 {
                return false;
            }
            modify_unit_flags(
                &mut state,
                entity.unit_flags,
                change.flags,
                change.operation,
            );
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
    apply_once(&mut entity, instruction);
    project(ctx, &mut entity, &base, &state);
    entity.update(ctx);
    store_presentation(ctx, state);
    true
}

fn presentation_state(
    ctx: &ReducerContext,
    creature_guid: u64,
    lifecycle_id: u64,
    definition_revision: u64,
) -> CreaturePresentation {
    let table = ctx.db.game_creature_presentation();
    table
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
            default_mount_override: None,
            not_attackable_1: FlagOverride::Base,
            pacified: FlagOverride::Base,
            plus_mob: FlagOverride::Base,
            resistance_fields: None,
        })
}

fn store_presentation(ctx: &ReducerContext, state: CreaturePresentation) {
    let table = ctx.db.game_creature_presentation();
    if table.creature_guid().find(state.creature_guid).is_some() {
        table.creature_guid().update(state);
    } else {
        table.insert(state);
    }
}

// A failed dismount stops an aborting command before it can clear the home mount.
// With continuation enabled, the default still changes even on a corpse.
fn changes_live_display(
    entity: &crate::WorldEntity,
    action: ScriptDisplayAction,
    model: u32,
    abort: bool,
) -> Result<bool, String> {
    if action == ScriptDisplayAction::Morph {
        return if entity.dead {
            Err("cannot morph a corpse".into())
        } else {
            Ok(true)
        };
    }
    if entity.dead {
        return Ok(false);
    }
    if model == 0 && entity.mount_display_id == 0 {
        if abort {
            return Err("unit is already unmounted".into());
        }
        return Ok(false);
    }
    Ok(true)
}

pub(crate) fn script_display(
    ctx: &ReducerContext,
    unit: &crate::WorldEntity,
    change: ScriptDisplay,
    abort: bool,
) -> Result<(), String> {
    let model = if change.from_template {
        let template = ctx
            .db
            .game_creature_template()
            .entry()
            .find(change.id)
            .ok_or("missing display template")?;
        super::catalogue::display(ctx, &template, ctx.random()).0
    } else {
        change.id
    };
    let live = changes_live_display(unit, change.action, model, abort)?;
    if live && change.action != ScriptDisplayAction::Morph {
        crate::spell::interrupt_on_script_mount(ctx, unit.guid, model != 0);
    }
    // Interrupts can remove auras and rewrite the unit.
    let mut entity = crate::helpers::live_entity(ctx, unit.guid)?;
    let player = entity.is_player();
    if !live && change.action != ScriptDisplayAction::DefaultMount {
        return Ok(());
    }
    if player {
        if live {
            if change.action == ScriptDisplayAction::Morph {
                entity.display_id = if model == 0 {
                    entity.native_display_id
                } else {
                    model
                };
            } else {
                entity.mount_display_id = model;
            }
            entity.update(ctx);
        }
        // Map::ScriptCommand_Mount checks the permanent flag after mounting.
        if change.action == ScriptDisplayAction::DefaultMount {
            return Err("only a creature has a default mount".into());
        }
        return Ok(());
    }
    let (life, revision) = relay_presentation_version(ctx, unit.guid);
    let mut state = presentation_state(ctx, unit.guid, life, revision);
    apply_display(&mut entity, &mut state, change.action, model);
    let entity = entity.update(ctx);
    store_presentation(ctx, state);
    if live {
        refresh_display_speed(ctx, &entity);
    }
    Ok(())
}

fn refresh_display_speed(ctx: &ReducerContext, unit: &crate::WorldEntity) {
    use lyracore_shared::constants::speeds;
    let (walk, run) = if super::pet_power::is_character_pet(unit) {
        let following = super::pet::pet_command_state(ctx, unit.owner_guid).0
            == super::pet::CMD_FOLLOW
            && !crate::combat::is_engaged(ctx, unit.guid);
        let run = if following {
            crate::modifiers::effective_move_speed(ctx, unit.owner_guid, speeds::RUN)
        } else {
            super::pet::attack_run_speed(ctx, unit.guid)
        };
        (super::pet::walk_speed(following), run)
    } else {
        let (walk, base_run) = crate::modifiers::creature_speeds(ctx, unit);
        let run = crate::modifiers::effective_move_speed(ctx, unit.guid, base_run);
        (walk, run)
    };
    crate::native::pet::display_speed_changed(ctx, unit.guid, walk, run);
}

// Choose the model once. Reprojecting faction or flags must never reroll a morph.
fn apply_display(
    entity: &mut crate::WorldEntity,
    state: &mut CreaturePresentation,
    action: ScriptDisplayAction,
    model: u32,
) {
    match action {
        ScriptDisplayAction::Morph => {
            // The persisted field also marks which creatures need their native model restored.
            state.display_template_override = model;
            entity.display_id = if model == 0 {
                entity.native_display_id
            } else {
                model
            };
        }
        ScriptDisplayAction::Mount => entity.mount_display_id = model,
        ScriptDisplayAction::DefaultMount => {
            if !entity.dead {
                entity.mount_display_id = model;
            }
            state.default_mount_override = Some(model);
            if model != 0 {
                // A mounted creature returns home even when its fight simply lapses.
                entity.traits |= lyracore_shared::constants::creature_traits::RESTS;
            }
        }
    }
}

pub(super) fn set_fly(unit: &mut crate::WorldEntity, enabled: bool) {
    use lyracore_shared::movement_flags::{FLYING, MOVED};
    if enabled {
        unit.movement_flags |= FLYING | MOVED;
    } else {
        unit.movement_flags &= !(FLYING | MOVED);
    }
}

// vmangos changes a mount or mana once, so a later override leaves what happened since.
fn apply_once(entity: &mut crate::WorldEntity, instruction: CreaturePresentationInstruction) {
    match instruction {
        CreaturePresentationInstruction::SetCreatureMount { mount } => {
            entity.mount_display_id = mount.display_id();
        }
        CreaturePresentationInstruction::ModifyUnitFlags(change) if change.flags & STUNNED != 0 => {
            entity.unit_flags =
                apply_relay_flags(entity.unit_flags, change.flags, change.operation);
        }
        CreaturePresentationInstruction::EmptyMana => entity.power = 0,
        // SetUInt32Value changes only the named field, leaving current mana intact.
        CreaturePresentationInstruction::SetFly(enabled) => set_fly(entity, enabled),
        CreaturePresentationInstruction::SetMaxMana(max) => entity.max_power = max,
        CreaturePresentationInstruction::SetAttackPower(ap) => entity.sheet_ap_base = ap,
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

fn relay_presentation_version(ctx: &ReducerContext, creature_guid: u64) -> (u64, u64) {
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
    (lifecycle_id, revision)
}

pub(crate) fn apply_relay_display(
    ctx: &ReducerContext,
    creature_guid: u64,
    display: ScriptDisplay,
) -> Result<(), String> {
    script_display(
        ctx,
        &crate::helpers::live_entity(ctx, creature_guid)?,
        display,
        false,
    )
}

pub(crate) fn apply_relay_faction(
    ctx: &ReducerContext,
    creature_guid: u64,
    faction_template: u32,
    restore_on_combat_stop: bool,
) -> Result<(), String> {
    let (lifecycle_id, revision) = relay_presentation_version(ctx, creature_guid);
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
    if restore_on_combat_stop {
        let _ = ctx.db.game_creature_relay_temporary_faction().try_insert(
            CreatureRelayTemporaryFaction {
                creature_guid,
                until_home: false,
            },
        );
    }
    Ok(())
}

pub(crate) fn faction_until_home(
    ctx: &ReducerContext,
    creature_guid: u64,
    faction_template: u32,
) -> Result<(), String> {
    apply_relay_faction(ctx, creature_guid, faction_template, false)?;
    let _ =
        ctx.db
            .game_creature_relay_temporary_faction()
            .try_insert(CreatureRelayTemporaryFaction {
                creature_guid,
                until_home: true,
            });
    Ok(())
}

pub(crate) fn clear_relay_temporary_faction(ctx: &ReducerContext, creature_guid: u64) {
    restore_temporary_faction(ctx, creature_guid, false);
}

pub(super) fn restore_temporary_faction(ctx: &ReducerContext, creature_guid: u64, at_home: bool) {
    let temporary = ctx.db.game_creature_relay_temporary_faction();
    if temporary
        .creature_guid()
        .find(creature_guid)
        .is_some_and(|row| row.until_home == at_home)
    {
        temporary.creature_guid().delete(creature_guid);
        restore_faction(ctx, creature_guid);
    }
}

pub(super) fn restore_faction(ctx: &ReducerContext, creature_guid: u64) {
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

/// vmangos `UpdateModelData`: display extents, scaled by the unit's scale over the display's.
pub(crate) fn model_extents(
    ctx: &ReducerContext,
    unit: &crate::WorldEntity,
) -> lyracore_protocol::codec::ModelExtents {
    let (combat_reach, scale) = crate::combat::reach::unit_reach_and_scale(ctx, unit);
    // A Character's display has no `game_creature_display` row.
    let bounding_radius = if unit.is_player() {
        crate::combat::reach::display(ctx, unit.display_id)
            .filter(|display| display.bounding_radius > 0.0)
            .map(|display| display.bounding_radius)
    } else {
        creature_bounding_radius(ctx, unit.display_id)
    }
    .unwrap_or(DEFAULT_BOUNDING_RADIUS_YD);
    lyracore_protocol::codec::ModelExtents {
        bounding_radius: bounding_radius * scale,
        combat_reach,
    }
}

fn creature_bounding_radius(ctx: &ReducerContext, display_id: u32) -> Option<f32> {
    use super::catalogue::game_creature_display;
    thread_local! {
        static HELD: RefCell<Derived<FxHashMap<u32, Option<f32>>>> = RefCell::default();
    }
    let displays = ctx.db.game_creature_display();
    let read = || {
        let display = displays.by_display().filter(display_id).shared().next()?;
        Some(display.bounding_radius)
    };
    let radius = HELD.with_borrow_mut(|held| {
        let held = held.at(displays.revision());
        *held.entry(display_id).or_insert_with(read)
    });
    crate::pass::audit("a creature's bounding radius", || radius, read);
    radius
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
    // Creature::UpdateEntry installs a nonzero default even during combat.
    if let Some(list) = ctx
        .db
        .game_creature_spell_list()
        .creature_entry()
        .find(entry)
    {
        super::spell_list::set_list(ctx, creature_guid, list.list_id);
    }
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
    let (display_id, scale, gender) = super::catalogue::spawn_display(
        ctx,
        template,
        super::catalogue::spawn_source(ctx, entity.guid),
    );
    entity.unit_bytes_0 =
        super::spawn::creature_bytes(template.unit_class, gender, entity.power_type());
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
    entity.unit_flags =
        template.unit_flags | in_combat | crate::spell::aura_prevention_flags(ctx, entity.guid);
    entity.base_attack_time_ms = template.base_attack_time_ms;
    // A guardian keeps the physical swing it spawned with.
    if entity.owner_guid == 0 {
        entity.melee_school = template.damage_school;
    }
    use crate::game_creature_spawn;
    let spawn = ctx.db.game_creature_spawn().guid().find(entity.guid);
    template.apply_visibility(entity, spawn.as_ref());
    let visibility = spawn.map_or(0, |spawn| spawn.visibility_trait());
    entity.traits = visibility
        | (template.traits & lyracore_shared::constants::creature_traits::ON_UNIT)
        | (entity.traits & lyracore_shared::constants::creature_traits::RESTS);
    (entity.swing_time_ms, entity.off_hand_swing_time_ms) =
        crate::combat::visible_swing_times(ctx, entity);
    let max_mana = stats.as_ref().map_or_else(
        || crate::creatures::template_mana(template, level),
        |stats| stats.mana,
    );
    let own = entity.own_pool();
    if own.power_type != lyracore_shared::packing::power_type::FOCUS {
        let is_pet = super::pet::is_pet(entity.guid, entity.owner_guid, || {
            super::guardian::is_guardian(ctx, entity.guid)
        });
        entity.init_creature_power(max_mana, is_pet);
        if own.power_type == lyracore_shared::packing::power_type::MANA && max_mana != 0 {
            entity.set_own_pool(
                mana_after_template_update(own.current, own.max, max_mana),
                max_mana,
            );
        }
    }
    entity.agility = stats.as_ref().map_or(0, |stats| stats.agility);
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

pub(crate) fn assign_npc_flags(
    ctx: &ReducerContext,
    guid: u64,
    flags: NpcFlagsProjection,
) -> Result<(), String> {
    let (life, revision) = relay_presentation_version(ctx, guid);
    apply_eventai_instruction(
        ctx,
        guid,
        life,
        revision,
        CreaturePresentationInstruction::SetNpcFlags { flags },
    )
    .then_some(())
    .ok_or_else(|| format!("cannot assign NPC flags to {guid}"))
}

pub(crate) fn apply_relay_npc_flags(
    ctx: &ReducerContext,
    creature_guid: u64,
    flags: u32,
    operation: RelayFlagOperation,
) -> Result<(), String> {
    let (lifecycle_id, revision) = relay_presentation_version(ctx, creature_guid);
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
    let (lifecycle_id, revision) = relay_presentation_version(ctx, creature_guid);
    if !apply_eventai_instruction(
        ctx,
        creature_guid,
        lifecycle_id,
        revision,
        CreaturePresentationInstruction::ModifyUnitFlags(super::eventai::RelayFlagChange {
            flags,
            operation,
        }),
    ) {
        return Err(format!(
            "relay unit-flag subject {creature_guid} refused flag change"
        ));
    }
    Ok(())
}

// One script operation produces one projection, including mixed immunity masks.
fn modify_unit_flags(
    state: &mut CreaturePresentation,
    current: u32,
    flags: u32,
    operation: RelayFlagOperation,
) {
    let next = apply_relay_flags(current, flags, operation);
    for (bit, slot) in [
        (SPAWNING, &mut state.not_attackable),
        (PLUS_MOB, &mut state.plus_mob),
        (NOT_ATTACKABLE_1, &mut state.not_attackable_1),
        (IMMUNE_TO_PLAYER, &mut state.immune_to_players),
        (IMMUNE_TO_NPC, &mut state.immune_to_creatures),
        (PACIFIED, &mut state.pacified),
        (NOT_SELECTABLE, &mut state.not_selectable),
    ] {
        if flags & bit != 0 {
            *slot = if next & bit != 0 {
                FlagOverride::Set
            } else {
                FlagOverride::Clear
            };
        }
    }
}

pub(crate) fn apply_relay_flags(current: u32, flags: u32, operation: RelayFlagOperation) -> u32 {
    match operation {
        RelayFlagOperation::Add => current | flags,
        RelayFlagOperation::Remove => current & !flags,
        // Map::ScriptCommand_ModifyFlags tests HasFlag once for the whole mask.
        RelayFlagOperation::Toggle if current & flags != 0 => current & !flags,
        RelayFlagOperation::Toggle => current | flags,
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
    entity.unit_flags |= crate::spell::aura_prevention_flags(ctx, entity.guid);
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
    entity.npc_flags = state.npc_flags_override.unwrap_or(match state.npc_flags {
        NpcFlagsProjection::Base => base.npc_flags,
        NpcFlagsProjection::Clear => 0,
        NpcFlagsProjection::Gossip => 1,
        NpcFlagsProjection::QuestGiver => 2,
        NpcFlagsProjection::GossipAndQuest => 0x0000_0003,
    });
    entity.unit_flags = project_unit_flags(entity.unit_flags, base.unit_flags, state)
        | crate::spell::aura_prevention_flags(ctx, entity.guid);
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
        entity.display_id = entity.native_display_id;
    }
    entity.npc_flags = base.npc_flags;
    entity.unit_flags = (entity.unit_flags & !PRESENTATION_UNIT_FLAGS)
        | (base.unit_flags & PRESENTATION_UNIT_FLAGS);
}

// Removing a spell must not clear the template or script's own pacification.
pub(crate) fn base_prevention_flags(ctx: &ReducerContext, unit: &crate::WorldEntity) -> u32 {
    let base = ctx
        .db
        .game_creature_template()
        .entry()
        .find(unit.entry)
        .map_or(0, |t| t.unit_flags);
    ctx.db
        .game_creature_presentation()
        .creature_guid()
        .find(unit.guid)
        .map_or(base, |state| {
            apply_flag_override(base, PACIFIED, state.pacified)
        })
        & (PACIFIED
            | lyracore_shared::constants::unit_flags::SILENCED
            | lyracore_shared::constants::unit_flags::DISARMED)
}

fn project_unit_flags(current: u32, base: u32, state: &CreaturePresentation) -> u32 {
    let mut flags = (current & !PRESENTATION_UNIT_FLAGS) | (base & PRESENTATION_UNIT_FLAGS);
    flags = apply_flag_override(flags, SPAWNING, state.not_attackable);
    flags = apply_flag_override(flags, NOT_ATTACKABLE_1, state.not_attackable_1);
    flags = apply_flag_override(flags, IMMUNE_TO_PLAYER, state.immune_to_players);
    flags = apply_flag_override(flags, IMMUNE_TO_NPC, state.immune_to_creatures);
    flags = apply_flag_override(flags, PACIFIED, state.pacified);
    flags = apply_flag_override(flags, NOT_SELECTABLE, state.not_selectable);
    if state.rajaxx_client_projection {
        flags |= PLUS_MOB;
    }
    apply_flag_override(flags, PLUS_MOB, state.plus_mob)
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
    use lyracore_shared::item::item_class::{ARMOR, WEAPON};

    #[test]
    fn equipment_preserves_negative_slots_and_replaces_item_and_display_together() {
        let mut row = shown_equipment(7, 1, [10, 20, 30], [11, 21, 31]);
        let change = super::super::eventai::relay::RelayEquipment {
            reset_default: false,
            main_hand: 2705,
            off_hand: -1,
            ranged: 0,
        };
        change_slots(&mut row, change, |id| Ok(if id == 0 { 0 } else { 500 })).unwrap();
        assert_eq!((row.main_hand_item, row.main_hand), (2705, 500));
        assert_eq!((row.off_hand_item, row.off_hand), (20, 21));
        assert_eq!((row.ranged_item, row.ranged), (0, 0));
    }

    #[test]
    fn script_flight_changes_both_flight_bits_without_losing_walk_mode() {
        let mut unit = crate::WorldEntity::blank(7, 0, 0, [0.; 4]);
        unit.movement_flags = 0x100;
        apply_once(&mut unit, CreaturePresentationInstruction::SetFly(true));
        assert_eq!(unit.movement_flags, 0x0180_0100);
        apply_once(&mut unit, CreaturePresentationInstruction::SetFly(false));
        assert_eq!(unit.movement_flags, 0x100);
    }

    #[test]
    fn obsidian_nullifier_resets_maximum_mana_without_refilling_it() {
        let mut unit = crate::WorldEntity::blank(7, 0, 0, [0.; 4]);
        unit.power = 7;
        for max in [0, 52206, 0] {
            apply_once(&mut unit, CreaturePresentationInstruction::SetMaxMana(max));
            assert_eq!((unit.power, unit.max_power), (7, max));
        }
    }

    #[test]
    fn valthalak_death_allows_attack_power_and_immunity_writes() {
        use CreaturePresentationInstruction::*;
        let mut unit = crate::WorldEntity::blank(7, 0, 0, [0.; 4]);
        unit.dead = true;
        assert!(corpse_field_write(SetImmuneToPlayers));
        assert!(corpse_field_write(SetAttackPower(754)));
        apply_once(&mut unit, SetAttackPower(754));
        assert_eq!(unit.sheet_ap_base, 754);
    }

    fn held(entry: u32, class: u8, inventory_type: u8) -> HeldItem {
        HeldItem {
            entry,
            class,
            inventory_type,
        }
    }

    fn sword(entry: u32) -> HeldItem {
        held(entry, WEAPON, invtype::WEAPON)
    }

    const NOTHING: [HeldItem; 3] = [HeldItem {
        entry: 0,
        class: 0,
        inventory_type: 0,
    }; 3];

    #[test]
    fn two_one_handers_take_both_hands_and_a_bow_the_ranged_slot() {
        let bow = held(3, WEAPON, invtype::RANGED);
        let taken = wielded_slots(
            NOTHING,
            [sword(1), sword(2), bow, held(4, WEAPON, invtype::RANGED)],
        );
        assert_eq!(taken, [Some(sword(1)), Some(sword(2)), Some(bow)]);
    }

    #[test]
    fn a_shield_takes_the_off_hand_beside_a_worn_main_hand() {
        let shield = held(5, ARMOR, invtype::SHIELD);
        let worn = [sword(9), HeldItem::default(), HeldItem::default()];
        let taken = wielded_slots(worn, [shield]);
        assert_eq!(taken, [None, Some(shield), None]);
    }

    #[test]
    fn a_two_hander_needs_an_empty_off_hand_and_then_keeps_it_empty() {
        let staff = held(6, WEAPON, invtype::TWO_HAND_WEAPON);
        let shield = held(5, ARMOR, invtype::SHIELD);
        let held_off_hand = [HeldItem::default(), shield, HeldItem::default()];
        assert_eq!(wielded_slots(held_off_hand, [staff]), [None; 3]);
        assert_eq!(
            wielded_slots(NOTHING, [staff, shield]),
            [Some(staff), None, None]
        );
        let worn_staff = [staff, HeldItem::default(), HeldItem::default()];
        assert_eq!(wielded_slots(worn_staff, [shield]), [None; 3]);
    }

    #[test]
    fn virtual_weapons_choose_ammo_by_class_and_keep_the_thrown_display() {
        use crate::items::weapon_subclass as weapon;
        let shot = |subclass| weapon_projectile(item_class::WEAPON, subclass, invtype::THROWN, 456);
        assert_eq!(shot(weapon::BOW), Some((5996, 24)));
        assert_eq!(shot(weapon::CROSSBOW), Some((5996, 24)));
        assert_eq!(shot(weapon::GUN), Some((5998, 24)));
        assert_eq!(shot(weapon::THROWN), Some((456, 25)));
        assert_eq!(weapon_projectile(0, weapon::BOW, 0, 0), None);
    }

    #[test]
    fn only_a_weapon_takes_the_ranged_slot() {
        let thrown = held(7, WEAPON, invtype::THROWN);
        let relic = held(8, ARMOR, invtype::RANGED_RIGHT);
        assert_eq!(
            wielded_slots(NOTHING, [relic, thrown]),
            [None, None, Some(thrown)]
        );
    }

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

    fn presentation() -> CreaturePresentation {
        CreaturePresentation {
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
            default_mount_override: None,
            not_attackable_1: FlagOverride::Base,
            pacified: FlagOverride::Base,
            plus_mob: FlagOverride::Base,
            resistance_fields: None,
        }
    }

    #[test]
    fn morph_and_mount_reset_independently_and_only_permanent_mounts_change_rest() {
        let mut entity = crate::WorldEntity::blank(7, 0, 0, [0.0; 4]);
        entity.native_display_id = 308;
        let mut state = presentation();
        apply_display(&mut entity, &mut state, ScriptDisplayAction::Morph, 89);
        apply_display(
            &mut entity,
            &mut state,
            ScriptDisplayAction::DefaultMount,
            239,
        );
        assert_eq!(
            (
                entity.display_id,
                entity.native_display_id,
                entity.mount_display_id
            ),
            (89, 308, 239)
        );
        apply_display(&mut entity, &mut state, ScriptDisplayAction::Mount, 0);
        assert_eq!((entity.display_id, entity.mount_display_id), (89, 0));
        assert_eq!(state.default_mount_override, Some(239));
        assert!(entity.has_trait(lyracore_shared::constants::creature_traits::RESTS));
        apply_display(&mut entity, &mut state, ScriptDisplayAction::Morph, 0);
        assert_eq!(
            (entity.display_id, state.display_template_override),
            (308, 0)
        );
        apply_display(
            &mut entity,
            &mut state,
            ScriptDisplayAction::DefaultMount,
            0,
        );
        assert_eq!(state.default_mount_override, Some(0));
    }

    #[test]
    fn aborting_an_empty_dismount_preserves_the_default_but_a_corpse_can_change_it() {
        let mut unit = crate::WorldEntity::blank(7, 0, 0, [0.; 4]);
        let mut state = presentation();
        let action = ScriptDisplayAction::DefaultMount;
        assert!(changes_live_display(&unit, action, 0, true).is_err());
        assert_eq!(changes_live_display(&unit, action, 0, false), Ok(false));
        unit.dead = true;
        assert_eq!(changes_live_display(&unit, action, 239, true), Ok(false));
        apply_display(&mut unit, &mut state, action, 239);
        assert_eq!(unit.mount_display_id, 0);
        assert_eq!(state.default_mount_override, Some(239));
        assert!(changes_live_display(&unit, ScriptDisplayAction::Morph, 89, false).is_err());
    }

    #[test]
    fn taelans_permanent_dismount_survives_a_temporary_mount_and_combat() {
        let mut entity = crate::WorldEntity::blank(7, 0, 0, [0.0; 4]);
        let mut state = presentation();
        // Movement scripts 184213 and 184232 set and clear the home mount.
        for model in [239, 0] {
            apply_display(
                &mut entity,
                &mut state,
                ScriptDisplayAction::DefaultMount,
                model,
            );
            assert_eq!(entity.mount_display_id, model);
            assert_eq!(state.default_mount_override, Some(model));
        }
        apply_display(&mut entity, &mut state, ScriptDisplayAction::Mount, 2404);
        assert_eq!(entity.mount_display_id, 2404);
        entity.leave_rest();
        assert_eq!(entity.mount_display_id, 0);
        assert_eq!(state.default_mount_override, Some(0));
    }

    #[test]
    fn spectral_stalker_loses_attack_protection_in_one_step() {
        let mut state = presentation();
        let base = 0x302 | NOT_SELECTABLE;
        modify_unit_flags(&mut state, base, 0x302, RelayFlagOperation::Remove);
        assert_eq!(project_unit_flags(base, base, &state), NOT_SELECTABLE);
        modify_unit_flags(
            &mut state,
            NOT_SELECTABLE,
            NOT_SELECTABLE | IMMUNE_TO_PLAYER,
            RelayFlagOperation::Toggle,
        );
        assert_eq!(project_unit_flags(NOT_SELECTABLE, base, &state), 0);
    }

    #[test]
    fn attack_protection_toggles_independently_of_spawning() {
        let mut state = presentation();
        state.not_attackable = FlagOverride::Base;
        modify_unit_flags(
            &mut state,
            SPAWNING,
            NOT_ATTACKABLE_1,
            RelayFlagOperation::Toggle,
        );
        let protected = project_unit_flags(SPAWNING, SPAWNING, &state);
        assert_eq!(
            protected & (SPAWNING | NOT_ATTACKABLE_1),
            SPAWNING | NOT_ATTACKABLE_1
        );
        modify_unit_flags(
            &mut state,
            protected,
            NOT_ATTACKABLE_1,
            RelayFlagOperation::Toggle,
        );
        assert_eq!(
            project_unit_flags(protected, SPAWNING, &state) & (SPAWNING | NOT_ATTACKABLE_1),
            SPAWNING
        );
    }

    #[test]
    fn in_dreams_protection_survives_projection_until_each_guard_attacks() {
        let mut state = presentation();
        let combat = lyracore_shared::constants::unit_flags::IN_COMBAT;
        modify_unit_flags(&mut state, combat, 898, RelayFlagOperation::Add);
        let protected = project_unit_flags(combat, 0, &state);
        assert_eq!(protected, combat | 898);
        assert!(!crate::combat::targetable_by(
            (0, false),
            (protected, false)
        ));
        modify_unit_flags(&mut state, protected, 642, RelayFlagOperation::Remove);
        let isillien = project_unit_flags(protected, 898, &state);
        assert_eq!(isillien, combat | IMMUNE_TO_PLAYER);
        assert!(crate::combat::targetable_by((0, false), (isillien, false)));
        assert!(!crate::combat::targetable_by((0, true), (isillien, false)));
        modify_unit_flags(&mut state, protected, 898, RelayFlagOperation::Remove);
        assert_eq!(project_unit_flags(protected, 898, &state), combat);
    }

    #[test]
    fn isillien_clears_pacification_and_both_immunities_on_return_home() {
        use lyracore_shared::constants::unit_flags::IN_COMBAT;
        let mut state = presentation();
        let current = IN_COMBAT | IMMUNE_TO_PLAYER;
        modify_unit_flags(&mut state, current, 131584, RelayFlagOperation::Add);
        let held = project_unit_flags(current, IMMUNE_TO_PLAYER, &state);
        assert_eq!(held, current | IMMUNE_TO_NPC | PACIFIED);
        assert!(crate::combat::targetable_by((0, true), (PACIFIED, false)));
        modify_unit_flags(&mut state, held, 131970, RelayFlagOperation::Remove);
        assert_eq!(project_unit_flags(held, 131970, &state), IN_COMBAT);
    }

    #[test]
    fn wyrmguard_field_writes_replace_only_the_named_resistance() {
        let mut state = presentation();
        assert_eq!(state.resistance(2), None);
        assert!(state.write_resistance(2, 302));
        assert!(state.write_resistance(6, 306));
        assert!(state.write_resistance(2, 0));
        assert_eq!(state.resistance(2), Some(0));
        assert_eq!(state.resistance(3), None);
        assert_eq!(state.resistance(6), Some(306));
        assert!(!state.write_resistance(7, 0));
    }

    #[test]
    fn emberseers_mixed_mask_projects_rank_immunity_and_selection_together() {
        let mut state = presentation();
        let mask = 33554752;
        modify_unit_flags(&mut state, 0, mask, RelayFlagOperation::Add);
        assert_eq!(
            project_unit_flags(0, 0, &state),
            PLUS_MOB | IMMUNE_TO_PLAYER | NOT_SELECTABLE
        );
        modify_unit_flags(&mut state, mask, mask, RelayFlagOperation::Toggle);
        assert_eq!(project_unit_flags(mask, mask, &state), 0);
    }

    #[test]
    fn scripted_stun_survives_projection_until_cleared() {
        let state = presentation();
        let stunned = apply_relay_flags(0, STUNNED, RelayFlagOperation::Add);
        assert_eq!(project_unit_flags(stunned, 0, &state) & STUNNED, STUNNED);
        let recovered = apply_relay_flags(stunned, STUNNED, RelayFlagOperation::Remove);
        assert_eq!(project_unit_flags(recovered, STUNNED, &state) & STUNNED, 0);
    }

    #[test]
    fn named_overrides_keep_unrelated_dynamic_flags() {
        let state = presentation();
        let combat_flag = lyracore_shared::constants::unit_flags::IN_COMBAT;
        let projected = project_unit_flags(SPAWNING | combat_flag, SPAWNING, &state);
        assert_eq!(projected & SPAWNING, 0);
        assert_ne!(projected & IMMUNE_TO_PLAYER, 0);
        assert_ne!(projected & combat_flag, 0);
    }
}
