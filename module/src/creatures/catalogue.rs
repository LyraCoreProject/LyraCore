use spacetimedb::{table, ReducerContext};

use crate::CreatureTemplate;

/// The client needs the list ID even if none of its spells can be learned.
#[table(accessor = game_creature_pet_spell_list)]
pub struct CreaturePetSpellList {
    #[primary_key]
    pub entry: u32,
    pub list_id: u32,
}

#[table(accessor = game_creature_defense, public)]
pub struct CreatureDefense {
    #[primary_key]
    pub entry: u32,
    pub no_parry: bool,
    pub no_block: bool,
    pub no_defense: bool,
    // vmangos `immunity_flags` CREATURE_IMMUNITY_AOE: area spells pass over the creature.
    #[default(false)]
    pub immune_to_area: bool,
    #[default(false)]
    pub no_spell_defense: bool,
    // Signed create resistances. Holy is always zero in Creature::UpdateResistances.
    #[default(0i32)]
    pub fire_res: i32,
    #[default(0i32)]
    pub nature_res: i32,
    #[default(0i32)]
    pub frost_res: i32,
    #[default(0i32)]
    pub shadow_res: i32,
    #[default(0i32)]
    pub arcane_res: i32,
}

#[table(accessor = game_creature_level_stats, public, index(accessor = by_entry, btree(columns = [entry])))]
#[derive(Clone, Copy)]
pub struct CreatureLevelStats {
    #[primary_key]
    pub id: u64,
    pub entry: u32,
    pub level: u32,
    pub health: u32,
    pub damage_min: u32,
    pub damage_max: u32,
    pub armor: u32,
    #[default(0u32)]
    pub mana: u32,
    #[default(0u32)]
    pub intellect: u32,
    #[default(0u32)]
    pub spirit: u32,
    #[default(0u32)]
    pub agility: u32,
    #[default(0u32)]
    pub base_health: u32,
    #[default(0u32)]
    pub base_mana: u32,
    #[default(0u32)]
    pub strength: u32,
    #[default(0u32)]
    pub attack_power: u32,
    #[default(0u32)]
    pub ranged_attack_power: u32,
    #[default(0u32)]
    pub stamina: u32,
}

/// The spells a pet of this entry casts from its first tame or summon; zero ends the list.
#[table(accessor = game_pet_create_spell)]
pub struct PetCreateSpell {
    #[primary_key]
    pub creature_entry: u32,
    pub spell_1: u32,
    pub spell_2: u32,
    pub spell_3: u32,
    pub spell_4: u32,
}

impl PetCreateSpell {
    pub(crate) fn spells(&self) -> impl Iterator<Item = u32> {
        [self.spell_1, self.spell_2, self.spell_3, self.spell_4]
            .into_iter()
            .take_while(|&spell| spell != 0)
    }
}

/// A pet's stats at a level, as vmangos `pet_levelstats` holds them: a summoned pet's under its
/// own entry, every Hunter pet's under `HUNTER_PET_STATS_ENTRY`.
#[table(accessor = game_pet_level_stats)]
pub struct PetLevelStats {
    /// `entry << 8 | level`.
    #[primary_key]
    pub id: u64,
    pub entry: u32,
    pub level: u32,
    pub health: u32,
    pub mana: u32,
    pub armor: u32,
    pub intellect: u32,
    pub spirit: u32,
    #[default(0u32)]
    pub strength: u32,
    #[default(0u32)]
    pub agility: u32,
    #[default(0u32)]
    pub stamina: u32,
    /// The swing range of a summoned pet; zero in either leaves the creature's own range.
    #[default(0.0f32)]
    pub damage_min: f32,
    #[default(0.0f32)]
    pub damage_max: f32,
}

/// vmangos `Pet::InitStatsForLevel`: every Hunter pet reads the rows of entry 1.
pub(crate) const HUNTER_PET_STATS_ENTRY: u32 = 1;

/// The Aura a pet takes while its owner knows or holds `spell_id`, as vmangos `spell_pet_auras`
/// holds it; `pet_entry` 0 is every pet.
#[table(accessor = game_pet_owner_aura, index(accessor = by_spell, btree(columns = [spell_id])))]
pub struct PetOwnerAura {
    /// `spell_id << 32 | pet_entry`.
    #[primary_key]
    pub id: u64,
    pub spell_id: u32,
    pub pet_entry: u32,
    pub aura_spell: u32,
}

/// The learn spell a pet of `creature_entry` came with for one of its create spells: vmangos
/// `Pet::InitPetCreateSpells` makes it a teach spell of the tamed pet.
#[table(accessor = game_pet_teach_spell)]
pub struct PetTeachSpell {
    /// `creature_entry << 32 | pet_spell`.
    #[primary_key]
    pub id: u64,
    pub creature_entry: u32,
    pub pet_spell: u32,
    pub learn_spell: u32,
}

pub(crate) fn pet_teach_key(creature_entry: u32, pet_spell: u32) -> u64 {
    (u64::from(creature_entry) << 32) | u64::from(pet_spell)
}

/// One candidate of one of a creature's four charm spell slots; docs/schema.md#charm.
#[table(accessor = game_creature_charm_spell, index(accessor = by_creature_entry, btree(columns = [creature_entry])))]
pub struct CreatureCharmSpell {
    /// `creature_entry << 8 | slot << 4 | ordinal`.
    #[primary_key]
    pub id: u64,
    pub creature_entry: u32,
    pub slot: u8,
    pub availability: f32,
    pub spell_id: u32,
    pub cooldown_min_secs: u32,
    pub cooldown_max_secs: u32,
    /// vmangos `onlyselfcast`: every implicit target A of the spell is the caster or none.
    pub only_self_cast: bool,
}

#[table(accessor = game_pet_name_part, index(accessor = by_entry, btree(columns = [creature_entry])))]
pub struct PetNamePart {
    #[primary_key]
    pub id: u32,
    pub creature_entry: u32,
    pub second: bool,
    pub word: String,
}

crate::outside_table_catalog!(
    game_pet_name_part,
    game_creature_charm_spell,
    game_pet_create_spell,
    game_pet_level_stats,
    game_pet_owner_aura,
    game_pet_teach_spell
);

pub(crate) fn pet_level_stats(
    ctx: &ReducerContext,
    entry: u32,
    level: u32,
) -> Option<PetLevelStats> {
    (level <= 255)
        .then(|| {
            ctx.db
                .game_pet_level_stats()
                .id()
                .find((u64::from(entry) << 8) | u64::from(level))
        })
        .flatten()
}

#[table(accessor = game_creature_display, public, index(accessor = by_entry, btree(columns = [entry])), index(accessor = by_display, btree(columns = [display_id])))]
pub struct CreatureDisplay {
    #[primary_key]
    pub id: u64,
    pub entry: u32,
    pub display_id: u32,
    pub scale: f32,
    pub weight: u32,
    #[default(0u8)]
    pub gender: u8,
    #[default(0.389f32)]
    pub bounding_radius: f32,
}

/// One of a template's virtual equipment choices, by item entry; one is chosen by weight at spawn,
/// and a choice of weight 0 never is. Fixed spawn overrides use the packed
/// source GUID as their id and do not participate in template rolls.
#[table(accessor = game_creature_equipment, public, index(accessor = by_entry, btree(columns = [entry])))]
pub struct CreatureEquipment {
    #[primary_key]
    pub id: u64,
    pub entry: u32,
    pub weight: u32,
    pub main_hand: u32,
    pub off_hand: u32,
    pub ranged: u32,
}

/// A display's combat reach and bounding radius in yards, measured at `display_scale`, its
/// CreatureDisplayInfo.dbc scale.
#[derive(Clone, Copy, Debug, PartialEq)]
#[table(accessor = game_display_combat_reach, public)]
pub struct DisplayCombatReach {
    #[primary_key]
    pub display_id: u32,
    pub combat_reach: f32,
    pub display_scale: f32,
    #[default(0.389f32)]
    pub bounding_radius: f32,
    #[default(2.0f32)]
    pub collision_height: f32,
    // Older display rows supplied only model extents.
    #[default(-1.0f32)]
    pub run_speed_rate: f32,
    #[default(1.0f32)]
    pub walk_speed_rate: f32,
}

crate::outside_table_catalog!(
    game_creature_pet_spell_list,
    game_creature_defense,
    game_creature_level_stats,
    game_creature_display,
    game_creature_equipment,
    game_display_combat_reach
);

pub(crate) fn display_gender(ctx: &ReducerContext, display_id: u32) -> u8 {
    ctx.db
        .game_creature_display()
        .by_display()
        .filter(display_id)
        .next()
        .map_or(0, |display| display.gender)
}

pub(crate) fn level_stats(
    ctx: &ReducerContext,
    template: &CreatureTemplate,
    level: u32,
) -> Option<CreatureLevelStats> {
    let table = ctx.db.game_creature_level_stats();
    // Presence preserves the imported stat convention through Package template edits.
    let levels: Vec<_> = table.by_entry().filter(template.entry).collect();
    if levels.is_empty() || level < template.level || level > template.max_level.max(template.level)
    {
        return None;
    }
    let key = |level| (u64::from(template.entry) << 8) | u64::from(level);
    let read = |level| {
        let id = key(level);
        levels
            .iter()
            .find(|row| row.id == id)
            .copied()
            .or_else(|| table.id().find(id))
    };
    if level <= 255 && template.level <= 255 && template.max_level <= 255 {
        if let (Some(base), Some(last)) = (read(template.level), read(template.max_level)) {
            if base.health == template.health
                && last.health == template.max_level_health
                && base.damage_min == template.damage_min
                && base.damage_max == template.damage_max
                && base.armor == template.armor
                && base.mana == template.mana
                && last.mana == template.max_level_mana
            {
                return read(level);
            }
        }
    }
    let (_, health) = super::rolled_creature_stats(
        template.level,
        template.max_level,
        template.health,
        template.max_level_health,
        level.saturating_sub(template.level),
    );
    let imported = (level <= 255).then(|| read(level)).flatten();
    Some(CreatureLevelStats {
        id: key(level),
        entry: template.entry,
        level,
        health,
        damage_min: template.damage_min,
        damage_max: template.damage_max,
        armor: template.armor,
        mana: super::template_mana(template, level),
        intellect: imported.as_ref().map_or(0, |stats| stats.intellect),
        spirit: imported.as_ref().map_or(0, |stats| stats.spirit),
        agility: imported.as_ref().map_or(0, |stats| stats.agility),
        base_health: imported.as_ref().map_or(0, |stats| stats.base_health),
        base_mana: imported.as_ref().map_or(0, |stats| stats.base_mana),
        stamina: imported.as_ref().map_or(0, |stats| stats.stamina),
        strength: imported.as_ref().map_or(0, |stats| stats.strength),
        attack_power: imported.as_ref().map_or(0, |stats| stats.attack_power),
        ranged_attack_power: imported
            .as_ref()
            .map_or(0, |stats| stats.ranged_attack_power),
    })
}

fn select_display(displays: &[CreatureDisplay], roll: u32) -> Option<&CreatureDisplay> {
    let total: u64 = displays.iter().map(|d| u64::from(d.weight)).sum();
    if total == 0 {
        return None;
    }
    let mut roll = u64::from(roll) % total;
    for display in displays {
        if roll < u64::from(display.weight) {
            return Some(display);
        }
        roll -= u64::from(display.weight);
    }
    None
}

/// What a template's equipment gives a creature, as vmangos `Creature::LoadEquipment` reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TemplateEquipment {
    NoEquipment,
    /// The template has choices but their weights total 0, so the current slots stay.
    Unpicked,
    Items([u32; 3]),
}

/// vmangos `EquipmentTemplate::ChooseEquipmentEntry`: a choice of template `entry`'s equipment,
/// by weight.
pub(crate) fn equipment(ctx: &ReducerContext, entry: u32) -> TemplateEquipment {
    let mut choices: Vec<_> = ctx
        .db
        .game_creature_equipment()
        .by_entry()
        .filter(entry)
        .filter(|choice| !lyracore_shared::guid::is_creature(choice.id))
        .collect();
    if choices.is_empty() {
        return TemplateEquipment::NoEquipment;
    }
    choices.sort_by_key(|choice| choice.id);
    let total: u64 = choices.iter().map(|choice| u64::from(choice.weight)).sum();
    if total == 0 {
        return TemplateEquipment::Unpicked;
    }
    let mut roll = u64::from(ctx.random::<u32>()) % total;
    for choice in choices {
        if roll < u64::from(choice.weight) {
            return TemplateEquipment::Items([choice.main_hand, choice.off_hand, choice.ranged]);
        }
        roll -= u64::from(choice.weight);
    }
    TemplateEquipment::Unpicked
}

/// The template's display rows when the first one repeats the template's own display and scale.
fn template_displays(ctx: &ReducerContext, template: &CreatureTemplate) -> Vec<CreatureDisplay> {
    let mut displays: Vec<_> = ctx
        .db
        .game_creature_display()
        .by_entry()
        .filter(template.entry)
        .filter(|display| !lyracore_shared::guid::is_creature(display.id))
        .collect();
    displays.sort_by_key(|d| d.id);
    if displays
        .first()
        .is_none_or(|d| d.display_id != template.display_id || d.scale != template.scale)
    {
        displays.clear();
    }
    displays
}

// Template choices use small sequential keys. Only authored source GUIDs
// can address spawn overrides, including copies in other instances.
pub(super) fn spawn_override<T>(source: u64, lookup: impl FnOnce(u64) -> Option<T>) -> Option<T> {
    if !lyracore_shared::guid::is_creature(source) {
        return None;
    }
    lookup(source)
}

pub(super) fn spawn_source(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    use crate::game_creature_spawn;
    ctx.db
        .game_creature_spawn()
        .guid()
        .find(guid)
        .map(|spawn| super::source_of(&spawn))
}

pub(super) fn spawn_equipment(ctx: &ReducerContext, guid: u64) -> Option<[u32; 3]> {
    spawn_override(spawn_source(ctx, guid)?, |id| {
        let choice = ctx.db.game_creature_equipment().id().find(id)?;
        Some([choice.main_hand, choice.off_hand, choice.ranged])
    })
}

pub(super) fn addon_display(ctx: &ReducerContext, source: u64) -> Option<CreatureDisplay> {
    spawn_override(source, |id| ctx.db.game_creature_display().id().find(id))
}

pub(super) fn spawn_display(
    ctx: &ReducerContext,
    template: &CreatureTemplate,
    source: Option<u64>,
) -> (u32, f32, u8) {
    source.and_then(|id| addon_display(ctx, id)).map_or_else(
        || display(ctx, template, ctx.random()),
        |row| (row.display_id, row.scale, row.gender),
    )
}

pub(crate) fn display(
    ctx: &ReducerContext,
    template: &CreatureTemplate,
    roll: u32,
) -> (u32, f32, u8) {
    let fallback = (template.display_id, template.scale, 0);
    select_display(&template_displays(ctx, template), roll)
        .map_or(fallback, |d| (d.display_id, d.scale, d.gender))
}

/// The scale of a creature of `template` whose native model is `display_id`, as `display` chose it
/// at spawn; scale 0 reads as 1, as vmangos `CheckValidScale` does.
pub(crate) fn native_scale(
    ctx: &ReducerContext,
    template: &CreatureTemplate,
    display_id: u32,
) -> f32 {
    scale_of_display(&template_displays(ctx, template), template, display_id)
}

fn scale_of_display(
    displays: &[CreatureDisplay],
    template: &CreatureTemplate,
    display_id: u32,
) -> f32 {
    let scale = displays
        .iter()
        .find(|d| d.display_id == display_id)
        .map_or(template.scale, |d| d.scale);
    if scale > 0.0 {
        scale
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_weights_keep_the_selected_models_scale() {
        let rows = [
            CreatureDisplay {
                id: 1,
                entry: 10,
                display_id: 100,
                scale: 0.5,
                weight: 1,
                gender: 0,
                bounding_radius: 0.389,
            },
            CreatureDisplay {
                id: 2,
                entry: 10,
                display_id: 200,
                scale: 2.0,
                weight: 3,
                gender: 1,
                bounding_radius: 0.389,
            },
            CreatureDisplay {
                id: 3,
                entry: 10,
                display_id: 300,
                scale: 1.0,
                weight: 0,
                gender: 2,
                bounding_radius: 0.389,
            },
        ];
        let outcomes: Vec<_> = (0..4)
            .map(|roll| {
                let d = select_display(&rows, roll).unwrap();
                (d.display_id, d.scale)
            })
            .collect();
        assert_eq!(outcomes, [(100, 0.5), (200, 2.0), (200, 2.0), (200, 2.0)]);
    }

    fn big_template() -> CreatureTemplate {
        CreatureTemplate {
            display_id: 100,
            scale: 2.0,
            ..CreatureTemplate::blank(10, "Giant")
        }
    }

    #[test]
    fn a_native_scale_without_matching_display_rows_is_the_templates() {
        assert_eq!(scale_of_display(&[], &big_template(), 100), 2.0);
        assert_eq!(scale_of_display(&[], &big_template(), 777), 2.0);
        let unscaled = CreatureTemplate {
            scale: 0.0,
            ..big_template()
        };
        assert_eq!(scale_of_display(&[], &unscaled, 100), 1.0);
    }

    #[test]
    fn a_native_scale_with_display_rows_is_the_scale_of_its_model() {
        let row = |id, display_id, scale| CreatureDisplay {
            id,
            entry: 10,
            display_id,
            scale,
            weight: 1,
            gender: 0,
            bounding_radius: 0.389,
        };
        let rows = [row(1, 100, 2.0), row(2, 200, 0.5)];
        assert_eq!(scale_of_display(&rows, &big_template(), 200), 0.5);
        assert_eq!(scale_of_display(&rows, &big_template(), 100), 2.0);
    }
}
