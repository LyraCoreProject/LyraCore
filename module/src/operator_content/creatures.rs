use std::collections::BTreeMap;

use lyracore_package_delta::ids::{
    is_fixture_reserved_creature_id, is_fixture_reserved_loot_id, is_operator_template_id,
    is_package_cast_id, is_package_creature_id, is_package_loot_id, FIXTURE_RESERVED_ID_CEIL,
    MAX_CREATURE_GUID_COMPONENT, OPERATOR_TEMPLATE_ID_FLOOR, PACKAGE_CAST_ID_CEIL,
    PACKAGE_LOOT_ID_CEIL,
};
use lyracore_protocol::messages::vanilla::{Class, CreatureFamily};
use spacetimedb::{reducer, ReducerContext, SpacetimeType, Table};

use crate::creatures::catalogue::{game_creature_display, CreatureDisplay as DisplayRow};
use crate::faction::game_faction_template;
use crate::game_item_template;
use crate::{
    game_creature_cast, game_creature_spawn, game_creature_spell, game_creature_template,
    CreatureCast, CreatureSpell as SpellRow, CreatureTemplate,
};
use crate::{
    game_creature_loot, game_pickpocket_loot, game_skinning_loot, CreatureLoot, GamePickpocketLoot,
    GameSkinningLoot,
};
use crate::{
    game_creature_spell_list, game_creature_spell_list_slot, CreatureSpellList,
    CreatureSpellListSlot,
};
use crate::{game_spell, game_world_entity};

const MAX_EDITS: usize = 64;
const MAX_LIST_ROWS: usize = 128;
const MAX_BATCH_ROWS: usize = 512;
// See docs/operator-content-api.md for the measured respawn budget.
const MAX_RESPAWNS: usize = 2_000;
const MAX_TEXT_BYTES: usize = 255;

// Exhaustive construction makes a new template column a compile failure here.
macro_rules! creature_fields {
    ($($field:ident: $ty:ty),* $(,)?) => {
        #[derive(SpacetimeType, Clone, Default)]
        pub struct CreatureFields { $(pub $field: $ty,)* }

        impl CreatureFields {
            // The Operator Content API does not edit these columns, so they come from `kept`.
            fn into_template(self, kept: &CreatureTemplate) -> CreatureTemplate {
                CreatureTemplate {
                    entry: kept.entry,
                    mechanic_immune_mask: kept.mechanic_immune_mask,
                    call_for_help_range: kept.call_for_help_range,
                    school_immune_mask: kept.school_immune_mask,
                    mana: kept.mana,
                    max_level_mana: kept.max_level_mana,
                    unit_class: kept.unit_class,
                    civilian: kept.civilian,
                    racial_leader: kept.racial_leader,
                    run_speed_rate: kept.run_speed_rate,
                    walk_speed_rate: kept.walk_speed_rate,
                    totem_spell_id: kept.totem_spell_id,
                    visibility_mod: kept.visibility_mod,
                    combat_ping: kept.combat_ping,
                    force_raid_combat: kept.force_raid_combat,
                    calls_guards: kept.calls_guards,
                    training_dummy: kept.training_dummy,
                    creator_loot: kept.creator_loot,
                    no_owner_threat: kept.no_owner_threat,
                    inhabit_type: kept.inhabit_type,
                    extra_flags: kept.extra_flags,
                    aggro_shortfall: if self.aggro_range == kept.aggro_range { kept.aggro_shortfall } else { 0. },
                    xp_multiplier: kept.xp_multiplier,
                    leash_range: kept.leash_range,
                    movement_type: kept.movement_type,
                    $($field: self.$field,)*
                }
            }

            fn of_template(row: &CreatureTemplate) -> Self {
                Self { $($field: row.$field.clone(),)* }
            }

            fn changes(&self, old: Option<&CreatureTemplate>) -> String {
                let mut changes = Vec::new();
                $(if old.is_none_or(|old| old.$field != self.$field) {
                    changes.push(format!("{} {:?} -> {:?}",
                        stringify!($field), old.map(|old| &old.$field), self.$field));
                })*
                changes.join(", ")
            }
        }
    };
}

creature_fields! {
    name: String,
    subname: String,
    display_id: u32,
    level: u32,
    health: u32,
    faction_template: u32,
    npc_flags: u32,
    unit_flags: u32,
    creature_type: u8,
    creature_family: u8,
    type_flags: u32,
    rank: u8,
    scale: f32,
    base_attack_time_ms: u32,
    money_min: u32,
    money_max: u32,
    max_level: u32,
    max_level_health: u32,
    aggro_range: u32,
    damage_min: u32,
    damage_max: u32,
    armor: u32,
    pickpocket_loot_id: u32,
    skin_loot_id: u32,
    trainer_type: u8,
    trainer_class: u8,
    trainer_race: u8,
    trainer_spell: u32,
    mount_display_id: u32,
    aura_1: u32,
    aura_2: u32,
    aura_3: u32,
    aura_4: u32,
    damage_school: u8,
    immunity_flags: u32,
    spawn_spell_id: u32,
    traits: u32,
}

#[derive(SpacetimeType, Clone)]
pub struct CreatureCreate {
    pub fields: CreatureFields,
}

#[derive(SpacetimeType, Clone)]
pub struct CreatureUpdate {
    pub entry: u32,
    pub fields: CreatureFields,
}

#[derive(SpacetimeType, Clone, Debug)]
#[sats(name = "OperatorCreatureDisplay")]
pub struct CreatureDisplay {
    pub display_id: u32,
    pub scale: f32,
    pub weight: u32,
    pub gender: u8,
    pub bounding_radius: f32,
}

#[derive(SpacetimeType, Clone)]
pub struct CreatureDisplays {
    pub entry: u32,
    pub displays: Vec<CreatureDisplay>,
}

#[derive(SpacetimeType, Clone, Debug)]
pub struct LootRow {
    pub item_entry: u32,
    pub chance_bp: u32,
    // Zero keeps the stack fixed at `count`.
    pub min_count: u32,
    pub count: u32,
    pub group_id: u32,
    pub condition_id: u32,
    pub quest_only: bool,
}

#[derive(SpacetimeType, Clone)]
pub struct CreatureLootRows {
    pub creature_entry: u32,
    pub rows: Vec<LootRow>,
}

#[derive(SpacetimeType, Clone, Debug)]
pub struct SkinRow {
    pub item_entry: u32,
    pub chance_bp: u32,
    // Zero keeps the stack fixed at `count`.
    pub min_count: u32,
    pub count: u32,
    pub group_id: u32,
    pub condition_id: u32,
}

#[derive(SpacetimeType, Clone)]
pub struct SkinningLootRows {
    pub skin_loot_id: u32,
    pub rows: Vec<SkinRow>,
}

#[derive(SpacetimeType, Clone, Debug)]
#[sats(name = "OperatorCreatureSpell")]
pub struct CreatureSpell {
    pub spell_id: u32,
    pub priority: u8,
    pub condition: u8,
    pub condition_value: u8,
}

#[derive(SpacetimeType, Clone)]
pub struct CreatureSpells {
    pub creature_entry: u32,
    pub spells: Vec<CreatureSpell>,
}

#[derive(SpacetimeType, Clone)]
pub struct CreatureSpellListEdit {
    pub creature_entry: u32,
    pub list_id: u32,
    pub slots: Vec<CreatureSpellListSlot>,
}

#[derive(SpacetimeType, Clone)]
pub struct CreatureCastEdit {
    pub creature_entry: u32,
    pub spell_id: Option<u32>,
}

#[derive(SpacetimeType, Clone)]
pub struct CreatureHonorFlags {
    pub creature_entry: u32,
    pub civilian: bool,
    pub racial_leader: bool,
}

#[derive(SpacetimeType, Clone)]
pub enum CreatureEdit {
    CreateCreature(CreatureCreate),
    UpdateCreature(CreatureUpdate),
    SetCreatureDisplays(CreatureDisplays),
    SetCreatureLoot(CreatureLootRows),
    SetPickpocketLoot(CreatureLootRows),
    SetSkinningLoot(SkinningLootRows),
    SetCreatureSpells(CreatureSpells),
    SetCreatureCast(CreatureCastEdit),
    SetCreatureHonorFlags(CreatureHonorFlags),
    SetCreatureSpellList(CreatureSpellListEdit),
}

/// Applies edits in order; a Refusal rolls back rows, despawns and queued packets.
#[reducer]
pub fn operator_apply_creature_edits(
    ctx: &ReducerContext,
    edits: Vec<CreatureEdit>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    check_batch(&edits)?;
    let mut ids = CreatureIds::default();
    let mut changed = BTreeMap::new();
    let mut changes = Vec::with_capacity(edits.len());
    for (index, edit) in edits.into_iter().enumerate() {
        let (change, entry) = apply(ctx, &mut ids, edit)
            .map_err(|reason| format!("creature edit {index}: {reason}"))?;
        if let Some(entry) = entry {
            changed.insert(entry, index);
        }
        changes.push(change);
    }
    respawn_changed(ctx, &changed)?;
    for (entry, index) in changed {
        crate::native::query::broadcast_creature_query(ctx, entry)
            .map_err(|reason| format!("creature edit {index}: {reason}"))?;
    }
    for change in changes {
        super::log_change(ctx, &change);
    }
    Ok(())
}

fn check_batch(edits: &[CreatureEdit]) -> Result<(), String> {
    if edits.len() > MAX_EDITS {
        return Err(format!(
            "creature edit {MAX_EDITS}: a batch holds at most {MAX_EDITS} edits"
        ));
    }
    let mut total = 0;
    for (index, edit) in edits.iter().enumerate() {
        let rows = match edit {
            CreatureEdit::SetCreatureDisplays(edit) => edit.displays.len(),
            CreatureEdit::SetCreatureLoot(edit) | CreatureEdit::SetPickpocketLoot(edit) => {
                edit.rows.len()
            }
            CreatureEdit::SetSkinningLoot(edit) => edit.rows.len(),
            CreatureEdit::SetCreatureSpells(edit) => edit.spells.len(),
            CreatureEdit::SetCreatureSpellList(edit) => edit.slots.len(),
            _ => 0,
        };
        if rows > MAX_LIST_ROWS {
            return Err(format!(
                "creature edit {index}: a list holds at most {MAX_LIST_ROWS} rows"
            ));
        }
        total += rows;
        if total > MAX_BATCH_ROWS {
            return Err(format!(
                "creature edit {index}: a batch holds at most {MAX_BATCH_ROWS} list rows"
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum RowBand {
    Display,
    CreatureLoot,
    Loot,
    Cast,
}

impl RowBand {
    fn protected(self, id: u64) -> bool {
        is_fixture_reserved_loot_id(id)
            || match self {
                Self::Display => lyracore_shared::guid::is_creature(id),
                Self::CreatureLoot => false,
                Self::Loot => is_package_loot_id(id),
                Self::Cast => is_package_cast_id(id),
            }
    }

    fn next(self, last: u64) -> Result<u64, String> {
        let mut next = last.checked_add(1).ok_or("row id exhausted")?;
        if is_fixture_reserved_loot_id(next) {
            next = u64::from(FIXTURE_RESERVED_ID_CEIL) + 1;
        }
        match self {
            Self::Loot if is_package_loot_id(next) => next = PACKAGE_LOOT_ID_CEIL + 1,
            Self::Cast if is_package_cast_id(next) => next = PACKAGE_CAST_ID_CEIL + 1,
            // A source display row is `entry << 3 | slot` with its entry below the Operator Template
            // Range, so an Operator display numbered from here never meets one an import writes.
            Self::Display => next = next.max(OPERATOR_DISPLAY_ID_FLOOR),
            _ => {}
        }
        Ok(next)
    }
}

const OPERATOR_DISPLAY_ID_FLOOR: u64 = (OPERATOR_TEMPLATE_ID_FLOOR as u64) << 3;

#[derive(Default)]
struct CreatureIds {
    template: Option<u32>,
    display: Option<u64>,
    loot: Option<u64>,
    pickpocket: Option<u64>,
    skinning: Option<u64>,
    spell: Option<u64>,
}

fn next_row_id(
    cursor: &mut Option<u64>,
    band: RowBand,
    existing: impl FnOnce() -> Vec<u64>,
) -> Result<u64, String> {
    let last = *cursor.get_or_insert_with(|| {
        existing()
            .into_iter()
            .filter(|id| !band.protected(*id))
            .max()
            .unwrap_or(0)
    });
    let next = band.next(last)?;
    *cursor = Some(next);
    Ok(next)
}

fn editable_creature(ctx: &ReducerContext, entry: u32) -> Result<CreatureTemplate, String> {
    if entry == 0 || entry > MAX_CREATURE_GUID_COMPONENT {
        return Err(format!("creature entry {entry} must be in 1..=16777215"));
    }
    if is_package_creature_id(entry) {
        return Err(format!(
            "creature {entry} belongs to the Package Creature Range"
        ));
    }
    if is_fixture_reserved_creature_id(entry) {
        return Err(format!("creature {entry} is Fixture-Reserved"));
    }
    ctx.db
        .game_creature_template()
        .entry()
        .find(entry)
        .ok_or_else(|| format!("creature template {entry} does not exist"))
}

fn apply(
    ctx: &ReducerContext,
    ids: &mut CreatureIds,
    edit: CreatureEdit,
) -> Result<(String, Option<u32>), String> {
    match edit {
        CreatureEdit::CreateCreature(create) => {
            check_fields(ctx, &create.fields, None)?;
            let last = *ids.template.get_or_insert_with(|| {
                ctx.db
                    .game_creature_template()
                    .iter()
                    .map(|row| row.entry)
                    .filter(|entry| is_operator_template_id(*entry))
                    .max()
                    .unwrap_or(OPERATOR_TEMPLATE_ID_FLOOR - 1)
            });
            let entry = super::next_template_id(last)?;
            ids.template = Some(entry);
            let change = create.fields.changes(None);
            ctx.db
                .game_creature_template()
                .try_insert(
                    create
                        .fields
                        .into_template(&CreatureTemplate::blank(entry, "")),
                )
                .map_err(|reason| format!("creature {entry} cannot be inserted: {reason}"))?;
            Ok((format!("create creature {entry}: {change}"), Some(entry)))
        }
        CreatureEdit::UpdateCreature(update) => {
            let old = editable_creature(ctx, update.entry)?;
            check_fields(
                ctx,
                &update.fields,
                Some(&CreatureFields::of_template(&old)),
            )?;
            let change = update.fields.changes(Some(&old));
            ctx.db
                .game_creature_template()
                .entry()
                .update(update.fields.into_template(&old));
            Ok((
                format!("update creature {}: {change}", update.entry),
                Some(update.entry),
            ))
        }
        CreatureEdit::SetCreatureDisplays(edit) => replace_displays(ctx, ids, edit),
        CreatureEdit::SetCreatureLoot(edit) => {
            replace_creature_loot(ctx, ids, edit).map(|log| (log, None))
        }
        CreatureEdit::SetPickpocketLoot(edit) => {
            replace_pickpocket_loot(ctx, ids, edit).map(|log| (log, None))
        }
        CreatureEdit::SetSkinningLoot(edit) => {
            replace_skinning_loot(ctx, ids, edit).map(|log| (log, None))
        }
        CreatureEdit::SetCreatureSpells(edit) => {
            replace_spells(ctx, ids, edit).map(|log| (log, None))
        }
        CreatureEdit::SetCreatureSpellList(edit) => {
            replace_spell_list(ctx, edit).map(|log| (log, None))
        }
        CreatureEdit::SetCreatureHonorFlags(edit) => {
            let entry = edit.creature_entry;
            let mut row = editable_creature(ctx, entry)?;
            let change = format!(
                "creature {entry}: civilian {} -> {}, racial_leader {} -> {}",
                row.civilian, edit.civilian, row.racial_leader, edit.racial_leader
            );
            row.civilian = edit.civilian;
            row.racial_leader = edit.racial_leader;
            ctx.db.game_creature_template().entry().update(row);
            Ok((change, Some(entry)))
        }
        CreatureEdit::SetCreatureCast(edit) => {
            editable_creature(ctx, edit.creature_entry)?;
            if is_package_cast_id(u64::from(edit.creature_entry)) {
                return Err("cast belongs to the Package Cast Range".into());
            }
            if let Some(spell) = edit.spell_id {
                check_spell(ctx, spell)?;
            }
            let table = ctx.db.game_creature_cast();
            let old = table
                .creature_entry()
                .find(edit.creature_entry)
                .map(|row| row.spell_id);
            table.creature_entry().delete(edit.creature_entry);
            if let Some(spell_id) = edit.spell_id {
                table
                    .try_insert(CreatureCast {
                        creature_entry: edit.creature_entry,
                        spell_id,
                    })
                    .map_err(|reason| format!("cast cannot be inserted: {reason}"))?;
            }
            Ok((
                format!(
                    "creature {} cast {old:?} -> {:?}",
                    edit.creature_entry, edit.spell_id
                ),
                None,
            ))
        }
    }
}

fn check_fields(
    ctx: &ReducerContext,
    fields: &CreatureFields,
    old: Option<&CreatureFields>,
) -> Result<(), String> {
    if let Some(reason) = violations(fields, old).into_iter().next() {
        return Err(reason);
    }
    let spells = |row: &CreatureFields| {
        [
            row.trainer_spell,
            row.spawn_spell_id,
            row.aura_1,
            row.aura_2,
            row.aura_3,
            row.aura_4,
        ]
    };
    let previous = old.map(spells).unwrap_or_default();
    for (spell, was) in spells(fields).into_iter().zip(previous) {
        if spell != 0 && spell != was {
            check_spell(ctx, spell)?;
        }
    }
    if old.is_none_or(|old| old.faction_template != fields.faction_template)
        && ctx
            .db
            .game_faction_template()
            .id()
            .find(fields.faction_template)
            .is_none()
    {
        return Err(format!(
            "faction template {} does not exist",
            fields.faction_template
        ));
    }
    Ok(())
}

fn violations(fields: &CreatureFields, old: Option<&CreatureFields>) -> Vec<String> {
    let mut out = Vec::new();
    macro_rules! check {
        ($valid:expr, $message:expr, $($field:ident),+) => {
            if old.is_none_or(|old| $(old.$field != fields.$field)||+) && !($valid) {
                out.push($message.to_string());
            }
        };
    }
    check!(
        !fields.name.trim().is_empty()
            && fields.name.len() <= MAX_TEXT_BYTES
            && !fields.name.contains('\0'),
        "name must contain text, no NUL, and at most 255 UTF-8 bytes",
        name
    );
    check!(
        fields.subname.len() <= MAX_TEXT_BYTES && !fields.subname.contains('\0'),
        "subname must contain no NUL and at most 255 UTF-8 bytes",
        subname
    );
    check!(
        fields.display_id != 0,
        "display_id must be nonzero",
        display_id
    );
    if old.is_none_or(|old| old.scale.to_bits() != fields.scale.to_bits())
        && (!fields.scale.is_finite() || fields.scale <= 0.0)
    {
        out.push("scale must be finite and positive".into());
    }
    check!(
        fields.level > 0 && fields.level <= fields.max_level && fields.max_level <= 255,
        "levels must satisfy 1 <= level <= max_level <= 255",
        level,
        max_level
    );
    check!(fields.health > 0, "health must be positive", health);
    check!(
        fields.max_level_health > 0,
        "max_level_health must be positive",
        max_level_health
    );
    check!(
        fields.damage_min <= fields.damage_max,
        "damage_min must not exceed damage_max",
        damage_min,
        damage_max
    );
    check!(
        fields.money_min <= fields.money_max,
        "money_min must not exceed money_max",
        money_min,
        money_max
    );
    check!(
        (1..=10).contains(&fields.creature_type),
        "creature_type must be in 1..=10",
        creature_type
    );
    check!(
        CreatureFamily::try_from(fields.creature_family).is_ok(),
        "unsupported creature_family",
        creature_family
    );
    check!(
        fields.damage_school <= 6,
        "damage_school must be in 0..=6",
        damage_school
    );
    check!(fields.rank <= 4, "rank must be in 0..=4", rank);
    check!(
        fields.trainer_type <= 3,
        "trainer_type must be in 0..=3",
        trainer_type
    );
    check!(
        fields.trainer_class == 0 || Class::try_from(fields.trainer_class).is_ok(),
        "unsupported trainer_class",
        trainer_class
    );
    check!(
        fields.trainer_race <= 8,
        "unsupported trainer_race",
        trainer_race
    );
    check!(
        fields.base_attack_time_ms > 0,
        "base_attack_time_ms must be positive",
        base_attack_time_ms
    );
    out
}

fn respawn_changed(ctx: &ReducerContext, changed: &BTreeMap<u32, usize>) -> Result<(), String> {
    let mut spawns = Vec::new();
    for (&entry, index) in changed {
        for entity in ctx.db.game_world_entity().by_entry().filter(entry) {
            if entity.instance_id != 0 || entity.owner_guid != 0 {
                continue;
            }
            let Some(spawn) = ctx.db.game_creature_spawn().guid().find(entity.guid) else {
                continue;
            };
            if spawn.instance_id != 0 || spawn.source_guid != 0 {
                continue;
            }
            if is_package_creature_id(lyracore_shared::guid::creature_spawn_id(spawn.guid)) {
                continue;
            }
            spawns.push(spawn);
            if spawns.len() > MAX_RESPAWNS {
                return Err(format!(
                    "creature edit {index}: entry {entry} exceeds the batch limit; a batch may respawn at most {MAX_RESPAWNS} creatures"
                ));
            }
        }
    }
    for mut spawn in spawns {
        crate::creatures::despawn_creature_entity(ctx, spawn.guid);
        super::rearm_respawn(ctx, &mut spawn);
        ctx.db.game_creature_spawn().guid().update(spawn);
    }
    Ok(())
}

fn check_displays(displays: &[CreatureDisplay]) -> Result<(), String> {
    for display in displays {
        if display.display_id == 0
            || !display.scale.is_finite()
            || display.scale <= 0.0
            || display.gender > 2
            || !display.bounding_radius.is_finite()
            || display.bounding_radius < 0.0
        {
            return Err("displays need a nonzero id, finite positive scale, gender 0..=2 and finite nonnegative radius".into());
        }
    }
    let total: u64 = displays
        .iter()
        .map(|display| u64::from(display.weight))
        .sum();
    if !displays.is_empty() && (total == 0 || total > u64::from(u32::MAX)) {
        return Err("a nonempty display list needs total weight in 1..=4294967295".into());
    }
    Ok(())
}

fn replace_displays(
    ctx: &ReducerContext,
    ids: &mut CreatureIds,
    edit: CreatureDisplays,
) -> Result<(String, Option<u32>), String> {
    let mut template = editable_creature(ctx, edit.entry)?;
    check_displays(&edit.displays)?;
    let table = ctx.db.game_creature_display();
    let old: Vec<_> = table
        .by_entry()
        .filter(edit.entry)
        .filter(|row| !lyracore_shared::guid::is_creature(row.id))
        .collect();
    if old.iter().any(|row| RowBand::Display.protected(row.id)) {
        return Err("the list contains Fixture-Reserved rows".into());
    }
    let mut rows = Vec::new();
    for display in &edit.displays {
        rows.push(DisplayRow {
            id: next_row_id(&mut ids.display, RowBand::Display, || {
                table.iter().map(|row| row.id).collect()
            })?,
            entry: edit.entry,
            display_id: display.display_id,
            scale: display.scale,
            weight: display.weight,
            gender: display.gender,
            bounding_radius: display.bounding_radius,
        });
    }
    let old_model = (template.display_id, template.scale);
    if let Some(first) = edit.displays.first() {
        template.display_id = first.display_id;
        template.scale = first.scale;
    }
    let new_model = (template.display_id, template.scale);
    ctx.db.game_creature_template().entry().update(template);
    crate::aoi::held::forget(ctx);
    for row in &old {
        table.id().delete(row.id);
    }
    for row in rows {
        table
            .try_insert(row)
            .map_err(|reason| format!("display cannot be inserted: {reason}"))?;
    }
    let old: Vec<_> = old
        .into_iter()
        .map(|row| CreatureDisplay {
            display_id: row.display_id,
            scale: row.scale,
            weight: row.weight,
            gender: row.gender,
            bounding_radius: row.bounding_radius,
        })
        .collect();
    Ok((format!("creature {} displays {old:?} -> {:?}; template display/scale {old_model:?} -> {new_model:?}", edit.entry, edit.displays), Some(edit.entry)))
}

impl From<&SkinRow> for LootRow {
    fn from(row: &SkinRow) -> Self {
        Self {
            item_entry: row.item_entry,
            chance_bp: row.chance_bp,
            min_count: row.min_count,
            count: row.count,
            group_id: row.group_id,
            condition_id: row.condition_id,
            quest_only: false,
        }
    }
}

fn check_loot(ctx: &ReducerContext, rows: impl Iterator<Item = LootRow>) -> Result<(), String> {
    let mut groups = BTreeMap::<u32, u32>::new();
    for LootRow {
        item_entry: item,
        chance_bp: chance,
        min_count,
        count,
        group_id: group,
        condition_id,
        ..
    } in rows
    {
        if ctx.db.game_item_template().entry().find(item).is_none() {
            return Err(format!("item {item} does not exist"));
        }
        super::check_condition(ctx, condition_id)?;
        if chance > 10_000 || count == 0 {
            return Err("loot needs chance_bp <= 10000 and a positive count".into());
        }
        if min_count > count {
            return Err(format!(
                "loot for item {item} needs min_count {min_count} <= count {count}"
            ));
        }
        if group != 0 {
            let total = groups.entry(group).or_default();
            *total += chance;
            if *total > 10_000 {
                return Err(format!("loot group {group} exceeds 10000 basis points"));
            }
        }
    }
    Ok(())
}

// Allocate before deleting: imported explicit ids do not advance auto_inc.
macro_rules! replace_rows {
    ($table:ident, $old:ident, $rows:ident, $cursor:expr, $band:expr, $build:expr) => {{
        if $old.iter().any(|row| $band.protected(row.id)) {
            return Err("the list contains Package or Fixture-Reserved rows".into());
        }
        let mut replacements = Vec::new();
        for row in &$rows {
            let id = next_row_id($cursor, $band, || $table.iter().map(|row| row.id).collect())?;
            replacements.push($build(id, row));
        }
        for row in &$old {
            $table.id().delete(row.id);
        }
        for row in replacements {
            $table
                .try_insert(row)
                .map_err(|reason| format!("list row cannot be inserted: {reason}"))?;
        }
    }};
}

impl LootRow {
    fn creature_loot(&self, id: u64, entry: u32) -> CreatureLoot {
        CreatureLoot {
            id,
            creature_entry: entry,
            item_entry: self.item_entry,
            chance_bp: self.chance_bp,
            count: self.count,
            group_id: self.group_id,
            condition_id: self.condition_id,
            quest_only: self.quest_only,
            min_count: self.min_count,
            event_entry: 0,
            event_reversed: false,
            equal_chance: false,
        }
    }
}

fn replace_creature_loot(
    ctx: &ReducerContext,
    ids: &mut CreatureIds,
    edit: CreatureLootRows,
) -> Result<String, String> {
    let entry = edit.creature_entry;
    editable_creature(ctx, entry)?;
    let rows = edit.rows;
    check_loot(ctx, rows.iter().cloned())?;
    let table = ctx.db.game_creature_loot();
    let old: Vec<_> = table.by_creature().filter(entry).collect();
    replace_rows!(
        table,
        old,
        rows,
        &mut ids.loot,
        RowBand::CreatureLoot,
        |id, row: &LootRow| row.creature_loot(id, entry)
    );
    let old: Vec<_> = old
        .into_iter()
        .map(|row| LootRow {
            item_entry: row.item_entry,
            chance_bp: row.chance_bp,
            min_count: row.min_count,
            count: row.count,
            group_id: row.group_id,
            condition_id: row.condition_id,
            quest_only: row.quest_only,
        })
        .collect();
    Ok(format!("creature {entry} loot {old:?} -> {rows:?}"))
}

fn replace_pickpocket_loot(
    ctx: &ReducerContext,
    ids: &mut CreatureIds,
    edit: CreatureLootRows,
) -> Result<String, String> {
    let entry = edit.creature_entry;
    editable_creature(ctx, entry)?;
    let rows = edit.rows;
    check_loot(ctx, rows.iter().cloned())?;
    let table = ctx.db.game_pickpocket_loot();
    let old: Vec<_> = table.by_creature().filter(entry).collect();
    replace_rows!(
        table,
        old,
        rows,
        &mut ids.pickpocket,
        RowBand::Loot,
        |id, row: &LootRow| GamePickpocketLoot {
            id,
            creature_entry: entry,
            item_entry: row.item_entry,
            chance_bp: row.chance_bp,
            count: row.count,
            group_id: row.group_id,
            condition_id: row.condition_id,
            quest_only: row.quest_only,
            min_count: row.min_count,
            equal_chance: false,
        }
    );
    let old: Vec<_> = old
        .into_iter()
        .map(|row| LootRow {
            item_entry: row.item_entry,
            chance_bp: row.chance_bp,
            min_count: row.min_count,
            count: row.count,
            group_id: row.group_id,
            condition_id: row.condition_id,
            quest_only: row.quest_only,
        })
        .collect();
    Ok(format!(
        "creature {entry} pickpocket loot {old:?} -> {rows:?}"
    ))
}

fn replace_skinning_loot(
    ctx: &ReducerContext,
    ids: &mut CreatureIds,
    edit: SkinningLootRows,
) -> Result<String, String> {
    let skin = edit.skin_loot_id;
    if skin == 0 {
        return Err("skin_loot_id must be nonzero".into());
    }
    let rows = edit.rows;
    check_loot(ctx, rows.iter().map(LootRow::from))?;
    let table = ctx.db.game_skinning_loot();
    let old: Vec<_> = table.by_skin().filter(skin).collect();
    replace_rows!(
        table,
        old,
        rows,
        &mut ids.skinning,
        RowBand::Loot,
        |id, row: &SkinRow| GameSkinningLoot {
            id,
            skin_loot_id: skin,
            item_entry: row.item_entry,
            chance_bp: row.chance_bp,
            count: row.count,
            group_id: row.group_id,
            condition_id: row.condition_id,
            min_count: row.min_count,
            equal_chance: false,
            quest_only: old
                .iter()
                .any(|previous| previous.item_entry == row.item_entry
                    && previous.group_id == row.group_id
                    && previous.quest_only),
        }
    );
    let old: Vec<_> = old
        .into_iter()
        .map(|row| SkinRow {
            item_entry: row.item_entry,
            chance_bp: row.chance_bp,
            min_count: row.min_count,
            count: row.count,
            group_id: row.group_id,
            condition_id: row.condition_id,
        })
        .collect();
    Ok(format!("skin loot {skin} {old:?} -> {rows:?}"))
}

pub(super) fn check_spell(ctx: &ReducerContext, spell: u32) -> Result<(), String> {
    if ctx.db.game_spell().spell_id().find(spell).is_none() {
        return Err(format!("spell {spell} does not exist"));
    }
    Ok(())
}

fn replace_spell_list(ctx: &ReducerContext, edit: CreatureSpellListEdit) -> Result<String, String> {
    let CreatureSpellListEdit {
        creature_entry,
        list_id,
        slots,
    } = edit;
    editable_creature(ctx, creature_entry)?;
    let links = ctx.db.game_creature_spell_list();
    let table = ctx.db.game_creature_spell_list_slot();
    let previous = links
        .creature_entry()
        .find(creature_entry)
        .map(|link| link.list_id);
    let count = slots.len();
    if slots.is_empty() {
        if !crate::creatures::spell_list::list_exists(ctx, list_id) {
            return Err(format!("creature spell list {list_id} does not exist"));
        }
    } else {
        let mut seen = std::collections::BTreeSet::new();
        for slot in &slots {
            crate::creatures::spell_list::validate_slot(slot)?;
            if slot.list_id != list_id
                || !seen.insert(slot.slot)
                || RowBand::Cast.protected(slot.id)
            {
                return Err("mismatched, duplicate or reserved creature spell list slot".into());
            }
            check_spell(ctx, slot.spell_id)?;
        }
        let old: Vec<_> = table
            .by_list()
            .filter(list_id)
            .map(|slot| slot.id)
            .collect();
        if old.iter().any(|&id| RowBand::Cast.protected(id)) {
            return Err("the spell list contains Package or Fixture-Reserved rows".into());
        }
        for id in old {
            table.id().delete(id);
        }
        for slot in slots {
            table
                .try_insert(slot)
                .map_err(|e| format!("cannot insert spell list slot: {e}"))?;
        }
    }
    links.creature_entry().delete(creature_entry);
    if list_id != 0 {
        links.insert(CreatureSpellList {
            creature_entry,
            list_id,
        });
    }
    Ok(format!(
        "creature {creature_entry} spell list {previous:?} -> {list_id}, {count} slots written"
    ))
}

fn replace_spells(
    ctx: &ReducerContext,
    ids: &mut CreatureIds,
    edit: CreatureSpells,
) -> Result<String, String> {
    let entry = edit.creature_entry;
    editable_creature(ctx, entry)?;
    let rows = edit.spells;
    for row in &rows {
        check_spell(ctx, row.spell_id)?;
        if row.condition > 3 || (row.condition == 1 && row.condition_value > 100) {
            return Err("spell conditions must be 0..=3; health percent must be 0..=100".into());
        }
    }
    let table = ctx.db.game_creature_spell();
    let old: Vec<_> = table.by_entry().filter(entry).collect();
    replace_rows!(
        table,
        old,
        rows,
        &mut ids.spell,
        RowBand::Cast,
        |id, row: &CreatureSpell| SpellRow {
            id,
            creature_entry: entry,
            spell_id: row.spell_id,
            priority: row.priority,
            condition: row.condition,
            condition_value: row.condition_value,
        }
    );
    let old: Vec<_> = old
        .into_iter()
        .map(|row| CreatureSpell {
            spell_id: row.spell_id,
            priority: row.priority,
            condition: row.condition,
            condition_value: row.condition_value,
        })
        .collect();
    Ok(format!("creature {entry} spells {old:?} -> {rows:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_edits_set_and_clear_rest_and_combat_fields() {
        let edit = CreatureFields {
            mount_display_id: 15,
            aura_4: 42,
            damage_school: 6,
            immunity_flags: 3,
            spawn_spell_id: 99,
            traits: 8,
            ..fields()
        };
        let row = edit.into_template(&CreatureTemplate::blank(10, ""));
        assert_eq!(
            (
                row.mount_display_id,
                row.aura_4,
                row.damage_school,
                row.immunity_flags,
                row.spawn_spell_id,
                row.traits
            ),
            (15, 42, 6, 3, 99, 8)
        );
        let cleared = fields().into_template(&row);
        assert_eq!(
            (
                cleared.mount_display_id,
                cleared.aura_4,
                cleared.spawn_spell_id
            ),
            (0, 0, 0)
        );
    }

    fn fields() -> CreatureFields {
        CreatureFields {
            name: "Creature".into(),
            display_id: 100,
            level: 1,
            max_level: 1,
            health: 10,
            max_level_health: 10,
            scale: 1.0,
            creature_type: 1,
            base_attack_time_ms: 2000,
            ..Default::default()
        }
    }

    #[test]
    fn repeated_loot_in_one_group_keeps_each_rows_condition() {
        for group_id in [0, 7] {
            let rows = [2, 3, 0].map(|condition_id| SkinRow {
                item_entry: 16836,
                chance_bp: 3000,
                min_count: 1,
                count: 1,
                group_id,
                condition_id,
            });
            let stored = rows
                .each_ref()
                .map(|row| LootRow::from(row).creature_loot(1, 12056));
            assert_eq!(stored.map(|row| row.condition_id), [2, 3, 0]);
        }
    }

    #[test]
    fn loot_row_allocation_refuses_exhaustion() {
        assert!(RowBand::Loot.next(u64::MAX).is_err());
    }

    #[test]
    fn row_allocation_skips_owned_bands_and_ignores_their_high_water() {
        assert_eq!(RowBand::Loot.next(5_089_999), Ok(5_100_000));
        assert_eq!(RowBand::Loot.next(8_999_999), Ok(10_000_000));
        assert_eq!(RowBand::Cast.next(9_999_999), Ok(11_000_000));
        assert_eq!(RowBand::CreatureLoot.next(8_999_999), Ok(9_000_000));
        let mut cursor = None;
        assert_eq!(
            next_row_id(&mut cursor, RowBand::Loot, || vec![
                42, 5_090_000, 9_999_999
            ]),
            Ok(43)
        );
        assert_eq!(next_row_id(&mut cursor, RowBand::Loot, Vec::new), Ok(44));
    }

    #[test]
    fn an_operator_display_row_is_numbered_above_every_source_display_id() {
        assert_eq!(
            next_row_id(&mut None, RowBand::Display, || vec![
                lyracore_shared::guid::creature(123, 1)
            ])
            .unwrap(),
            OPERATOR_DISPLAY_ID_FLOOR
        );
        let last_source = (u64::from(OPERATOR_TEMPLATE_ID_FLOOR - 1) << 3) | 7;
        assert_eq!(RowBand::Display.next(145_600), Ok(last_source + 1));
        assert_eq!(RowBand::Display.next(last_source + 5), Ok(last_source + 6));
        let mut cursor = None;
        assert_eq!(
            next_row_id(&mut cursor, RowBand::Display, || vec![145_599, 145_600]),
            Ok(41_604_000)
        );
        assert_eq!(
            next_row_id(&mut cursor, RowBand::Display, Vec::new),
            Ok(41_604_001)
        );
    }

    #[test]
    fn template_gates_check_new_values_and_preserve_unchanged_imported_values() {
        assert!(violations(&fields(), None).is_empty());
        let invalid = [
            CreatureFields {
                name: "bad\0name".into(),
                ..fields()
            },
            CreatureFields {
                subname: "x".repeat(256),
                ..fields()
            },
            CreatureFields {
                scale: f32::NAN,
                ..fields()
            },
            CreatureFields {
                display_id: 0,
                ..fields()
            },
            CreatureFields {
                max_level: 0,
                ..fields()
            },
            CreatureFields {
                level: 256,
                max_level: 256,
                ..fields()
            },
            CreatureFields {
                health: 0,
                ..fields()
            },
            CreatureFields {
                max_level_health: 0,
                ..fields()
            },
            CreatureFields {
                damage_min: 2,
                damage_max: 1,
                ..fields()
            },
            CreatureFields {
                money_min: 2,
                money_max: 1,
                ..fields()
            },
            CreatureFields {
                creature_type: 11,
                ..fields()
            },
            CreatureFields {
                creature_family: 255,
                ..fields()
            },
            CreatureFields {
                rank: 5,
                ..fields()
            },
            CreatureFields {
                trainer_type: 4,
                ..fields()
            },
            CreatureFields {
                trainer_race: 9,
                ..fields()
            },
            CreatureFields {
                trainer_class: 10,
                ..fields()
            },
            CreatureFields {
                base_attack_time_ms: 0,
                ..fields()
            },
        ];
        for fields in invalid {
            assert!(!violations(&fields, None).is_empty());
            let renamed = CreatureFields {
                name: "Renamed".into(),
                ..fields.clone()
            };
            assert!(violations(&renamed, Some(&fields)).is_empty());
        }
        let imported = CreatureFields {
            creature_type: 11,
            ..fields()
        };
        let changed_invalid = CreatureFields {
            creature_type: 12,
            ..imported.clone()
        };
        assert!(!violations(&changed_invalid, Some(&imported)).is_empty());
    }

    #[test]
    fn displays_need_reachable_weights_and_finite_model_dimensions() {
        let display = CreatureDisplay {
            display_id: 100,
            scale: 1.0,
            weight: 1,
            gender: 0,
            bounding_radius: 0.389,
        };
        assert!(check_displays(&[]).is_ok());
        assert!(check_displays(std::slice::from_ref(&display)).is_ok());
        for invalid in [
            CreatureDisplay {
                display_id: 0,
                ..display.clone()
            },
            CreatureDisplay {
                scale: f32::INFINITY,
                ..display.clone()
            },
            CreatureDisplay {
                bounding_radius: -0.1,
                ..display.clone()
            },
            CreatureDisplay {
                gender: 3,
                ..display.clone()
            },
            CreatureDisplay {
                weight: 0,
                ..display.clone()
            },
        ] {
            assert!(check_displays(&[invalid]).is_err());
        }
        assert!(check_displays(&[
            CreatureDisplay {
                weight: u32::MAX,
                ..display.clone()
            },
            display,
        ])
        .is_err());
    }

    #[test]
    fn log_names_only_changed_columns_and_escapes_line_breaks() {
        let old = fields().into_template(&CreatureTemplate::blank(42, ""));
        let renamed = CreatureFields {
            name: "New\nname".into(),
            ..fields()
        };
        assert_eq!(
            renamed.changes(Some(&old)),
            "name Some(\"Creature\") -> \"New\\nname\""
        );
    }
}
