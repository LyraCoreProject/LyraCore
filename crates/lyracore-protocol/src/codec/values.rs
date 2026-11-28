//! Finalize, dirty_reset, then reset changed fields to exclude OBJECT_FIELD_TYPE from VALUES.

use super::item::ItemInstanceView;
use super::update_mask;
use lyracore_shared::packing::unpack4;
use wow_world_messages::vanilla::{
    ItemSlot, Object, SkillInfo, SkillInfoIndex, UpdateItem, UpdateMask, UpdatePlayer, UpdateUnit,
    SMSG_UPDATE_AURA_DURATION, SMSG_UPDATE_OBJECT,
};
use wow_world_messages::Guid;

pub(super) fn unit_values(guid: u64, apply: impl FnOnce(&mut UpdateUnit)) -> SMSG_UPDATE_OBJECT {
    let mut unit = UpdateUnit::builder().finalize();
    unit.dirty_reset();
    apply(&mut unit);
    SMSG_UPDATE_OBJECT {
        has_transport: 0,
        objects: vec![Object::Values {
            guid1: Guid::new(guid),
            mask1: UpdateMask::Unit(unit),
        }],
    }
}

fn player_values(guid: u64, apply: impl FnOnce(&mut UpdatePlayer)) -> SMSG_UPDATE_OBJECT {
    let mut player = UpdatePlayer::builder().finalize();
    player.dirty_reset();
    apply(&mut player);
    SMSG_UPDATE_OBJECT {
        has_transport: 0,
        objects: vec![Object::Values {
            guid1: Guid::new(guid),
            mask1: UpdateMask::Player(player),
        }],
    }
}

pub fn build_watched_faction_values(guid: u64, reputation_index: i32) -> SMSG_UPDATE_OBJECT {
    player_values(guid, |player| {
        player.set_player_field_watched_faction_index(reputation_index);
    })
}

/// vmangos Unit::SetHealth and SetMaxHealth always send both fields together.
pub fn build_health_values(guid: u64, health: u32, max_health: u32) -> SMSG_UPDATE_OBJECT {
    unit_values(guid, |unit| {
        unit.set_unit_health(health as i32);
        unit.set_unit_maxhealth(max_health as i32);
    })
}

pub fn build_player_flags_values(
    guid: u64,
    player_flags: Option<u32>,
    unit_bytes_1: Option<u32>,
) -> SMSG_UPDATE_OBJECT {
    player_values(guid, |player| {
        if let Some(flags) = player_flags {
            player.set_player_flags(flags as i32);
        }
        if let Some(bytes) = unit_bytes_1 {
            let (b1a, b1b, b1c, b1d) = unpack4(bytes);
            player.set_unit_bytes_1(b1a, b1b, b1c, b1d);
        }
    })
}

pub fn build_bank_bag_slots_values(guid: u64, player_bytes_2: u32) -> SMSG_UPDATE_OBJECT {
    let (a, b, c, d) = unpack4(super::entity::client_player_bytes_2(player_bytes_2));
    player_values(guid, |player| {
        player.set_player_bytes_2(a, b, c, d);
    })
}

/// PLAYER_BYTES_3: bit 0 is gender and bits 1 to 15 the drunk value the client draws its tier from.
pub fn build_player_bytes_3_values(guid: u64, player_bytes_3: u32) -> SMSG_UPDATE_OBJECT {
    let (a, b, c, d) = unpack4(player_bytes_3);
    player_values(guid, |player| {
        player.set_player_bytes_3(a, b, c, d);
    })
}

pub const SMSG_UPDATE_OBJECT_OPCODE: u16 = 0x00A9;

pub fn build_values_update_raw(guid: u64, mask: &update_mask::UpdateMaskValues) -> (u16, Vec<u8>) {
    // OBJECT_FIELD_TYPE in partial VALUES can strip PLAYER and crash build 5875 at null+0x110.
    debug_assert!(
        mask.get(update_mask::idx::OBJECT_TYPE).is_none(),
        "raw VALUES update must NOT set OBJECT_FIELD_TYPE (5875 null+0x110 crash trap)"
    );
    let mut body = Vec::new();
    body.extend_from_slice(&1u32.to_le_bytes());
    body.push(0u8);
    body.push(0u8);
    write_packed_guid_u64(&mut body, guid);
    mask.write_to(&mut body);
    (SMSG_UPDATE_OBJECT_OPCODE, body)
}

pub fn build_guild_values(guid: u64, guild_id: u32, rank_id: u32) -> (u16, Vec<u8>) {
    let mut mask = update_mask::UpdateMaskValues::new();
    mask.set_u32(update_mask::idx::PLAYER_GUILDID, guild_id);
    mask.set_u32(update_mask::idx::PLAYER_GUILDRANK, rank_id);
    build_values_update_raw(guid, &mask)
}

pub fn build_explored_zones_values(guid: u64, word_idx: u16, word_value: u32) -> (u16, Vec<u8>) {
    let mut mask = update_mask::UpdateMaskValues::new();
    mask.set_u32(
        update_mask::idx::PLAYER_EXPLORED_ZONES_1 + word_idx,
        word_value,
    );
    build_values_update_raw(guid, &mask)
}

/// Replaces all of PLAYER_FIELD_BYTES; the Module never sets its bytes 0, 2 and 3.
pub fn build_combo_points_values(guid: u64, target_guid: u64, points: u8) -> (u16, Vec<u8>) {
    let mut mask = update_mask::UpdateMaskValues::new();
    mask.set_u64(update_mask::idx::PLAYER_FIELD_COMBO_TARGET, target_guid);
    mask.set_bytes(update_mask::idx::PLAYER_FIELD_BYTES, 0, points, 0, 0);
    build_values_update_raw(guid, &mask)
}

pub fn write_packed_guid_u64(out: &mut Vec<u8>, guid: u64) {
    let bytes = guid.to_le_bytes();
    let mut bit_pattern: u8 = 0;
    let mut data: Vec<u8> = Vec::with_capacity(8);
    for (i, &b) in bytes.iter().enumerate() {
        if b != 0 {
            bit_pattern |= 1 << i;
            data.push(b);
        }
    }
    out.push(bit_pattern);
    out.extend_from_slice(&data);
}

pub fn build_dynamic_flags_values(guid: u64, dynamic_flags: u32) -> SMSG_UPDATE_OBJECT {
    unit_values(guid, |unit| {
        unit.set_unit_dynamic_flags(dynamic_flags as i32);
    })
}

pub fn build_unit_flags_values(guid: u64, unit_flags: u32) -> SMSG_UPDATE_OBJECT {
    unit_values(guid, |unit| {
        unit.set_unit_flags(unit_flags as i32);
    })
}

pub fn build_taxi_presentation_values(
    guid: u64,
    mount_display_id: u32,
    unit_flags: u32,
) -> SMSG_UPDATE_OBJECT {
    unit_values(guid, |unit| {
        unit.set_unit_mountdisplayid(mount_display_id as i32);
        unit.set_unit_flags(unit_flags as i32);
    })
}

pub fn build_mount_display_values(guid: u64, mount_display_id: u32) -> SMSG_UPDATE_OBJECT {
    unit_values(guid, |unit| {
        unit.set_unit_mountdisplayid(mount_display_id as i32);
    })
}

pub fn build_display_values(guid: u64, display_id: u32) -> SMSG_UPDATE_OBJECT {
    unit_values(guid, |unit| {
        unit.set_unit_displayid(display_id as i32);
    })
}

pub fn build_sheath_values(guid: u64, unit_bytes_2: u32) -> SMSG_UPDATE_OBJECT {
    let (b2a, b2b, b2c, b2d) = unpack4(unit_bytes_2);
    unit_values(guid, |unit| {
        unit.set_unit_bytes_2(b2a, b2b, b2c, b2d);
    })
}

/// One pool's `UNIT_FIELD_POWERn` and `UNIT_FIELD_MAXPOWERn`, n = power type + 1; `None` leaves the
/// field out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerFields {
    pub power_type: u8,
    pub current: Option<u32>,
    pub max: Option<u32>,
}

/// vmangos d9173eca marks UNIT_FIELD_BYTES_0 and every POWERn and MAXPOWERn public, so one VALUES
/// update serves the owner and peers. A power type beyond POWER5 is left out.
pub fn build_power_values(
    guid: u64,
    unit_bytes_0: Option<u32>,
    pools: &[PowerFields],
) -> (u16, Vec<u8>) {
    let mut mask = update_mask::UpdateMaskValues::new();
    if let Some(bytes) = unit_bytes_0 {
        mask.set_u32(update_mask::idx::UNIT_BYTES_0, bytes);
    }
    for pool in pools.iter().filter(|pool| pool.power_type < 5) {
        let offset = u16::from(pool.power_type);
        if let Some(current) = pool.current {
            mask.set_u32(update_mask::idx::UNIT_POWER1 + offset, current);
        }
        if let Some(max) = pool.max {
            mask.set_u32(update_mask::idx::UNIT_MAXPOWER1 + offset, max);
        }
    }
    build_values_update_raw(guid, &mask)
}

pub fn build_target_values(guid: u64, target: u64) -> SMSG_UPDATE_OBJECT {
    unit_values(guid, |unit| {
        unit.set_unit_target(Guid::new(target));
    })
}

/// What a creature's virtual item slot shows: the item's display and the facts vmangos
/// `Creature::SetVirtualItem` writes beside it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VirtualItemView {
    pub display_id: u32,
    pub class: u8,
    pub subclass: u8,
    pub material: u8,
    pub inventory_type: u8,
    pub sheath: u8,
}

impl VirtualItemView {
    // UNIT_VIRTUAL_ITEM_INFO pair: class, subclass, material and inventory type, then sheath.
    fn info(&self) -> [u32; 2] {
        [
            u32::from_le_bytes([
                self.class,
                self.subclass,
                self.material,
                self.inventory_type,
            ]),
            u32::from(self.sheath),
        ]
    }
}

pub fn virtual_item_fields(items: &[VirtualItemView; 3]) -> [(u16, u32); 9] {
    let display = update_mask::idx::UNIT_VIRTUAL_ITEM_SLOT_DISPLAY;
    let info = update_mask::idx::UNIT_VIRTUAL_ITEM_INFO;
    let mut fields = [(0, 0); 9];
    for (slot, item) in (0u16..).zip(items) {
        let [first, second] = item.info();
        fields[usize::from(slot)] = (display + slot, item.display_id);
        fields[usize::from(3 + slot * 2)] = (info + slot * 2, first);
        fields[usize::from(4 + slot * 2)] = (info + slot * 2 + 1, second);
    }
    fields
}

pub fn build_virtual_item_values(guid: u64, items: &[VirtualItemView; 3]) -> (u16, Vec<u8>) {
    let mut mask = update_mask::UpdateMaskValues::new();
    for (index, value) in virtual_item_fields(items) {
        mask.set_u32(index, value);
    }
    build_values_update_raw(guid, &mask)
}

/// Resistance by school: the total, and the client's green buff and red malus fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResistanceValues {
    pub total: [u32; 7],
    pub buff: [i32; 7],
    pub malus: [i32; 7],
}

// RESISTANCES 155, RESISTANCEBUFFMODSPOSITIVE 1187 and NEGATIVE 1194; school 0 is armor.
pub fn resistance_mask(values: &ResistanceValues) -> update_mask::UpdateMaskValues {
    let mut mask = update_mask::UpdateMaskValues::new();
    for school in 0..7usize {
        let field = school as u16;
        mask.set_u32(155 + field, values.total[school]);
        mask.set_u32(1187 + field, values.buff[school] as u32);
        mask.set_u32(1194 + field, values.malus[school] as u32);
    }
    mask
}

pub fn build_player_resistance_values(guid: u64, values: &ResistanceValues) -> (u16, Vec<u8>) {
    build_values_update_raw(guid, &resistance_mask(values))
}

#[derive(Debug, PartialEq)]
pub struct SheetStatsValues {
    pub strength: u32,
    pub agility: u32,
    pub stamina: u32,
    pub intellect: u32,
    pub spirit: u32,
    pub str_bonus: i32,
    pub agi_bonus: i32,
    pub sta_bonus: i32,
    pub int_bonus: i32,
    pub spi_bonus: i32,
    pub attack_power: i32,
    // Positive i16 in the low half, negative i16 in the high half.
    pub ap_modifiers: u32,
    pub ranged_ap_modifiers: u32,
    pub ap_multiplier: f32,
    pub ranged_ap_multiplier: f32,
    pub dmg_min: u32,
    pub dmg_max: u32,
    pub ranged_attack_power: i32,
    pub ranged_dmg_min: f32,
    pub ranged_dmg_max: f32,
    pub crit_pct: f32,
    pub ranged_crit_pct: f32,
}

pub fn build_sheet_stats_values(guid: u64, s: &SheetStatsValues) -> SMSG_UPDATE_OBJECT {
    player_values(guid, |p| {
        p.set_unit_strength(s.strength as i32);
        p.set_unit_agility(s.agility as i32);
        p.set_unit_stamina(s.stamina as i32);
        p.set_unit_intellect(s.intellect as i32);
        p.set_unit_spirit(s.spirit as i32);
        p.set_player_field_posstat0(s.str_bonus.max(0));
        p.set_player_field_posstat1(s.agi_bonus.max(0));
        p.set_player_field_posstat2(s.sta_bonus.max(0));
        p.set_player_field_posstat3(s.int_bonus.max(0));
        p.set_player_field_posstat4(s.spi_bonus.max(0));
        p.set_player_field_negstat0(s.str_bonus.min(0));
        p.set_player_field_negstat1(s.agi_bonus.min(0));
        p.set_player_field_negstat2(s.sta_bonus.min(0));
        p.set_player_field_negstat3(s.int_bonus.min(0));
        p.set_player_field_negstat4(s.spi_bonus.min(0));
        p.set_unit_attack_power(s.attack_power);
        // gtker writes its first short argument into the high half.
        p.set_unit_attack_power_mods((s.ap_modifiers >> 16) as u16, s.ap_modifiers as u16);
        p.set_unit_attack_power_multiplier(s.ap_multiplier);
        p.set_unit_mindamage(s.dmg_min as f32);
        p.set_unit_maxdamage(s.dmg_max as f32);
        p.set_unit_ranged_attack_power(s.ranged_attack_power);
        p.set_unit_ranged_attack_power_multiplier(s.ranged_ap_multiplier);
        p.set_unit_ranged_attack_power_mods(
            (s.ranged_ap_modifiers >> 16) as u16,
            s.ranged_ap_modifiers as u16,
        );
        p.set_unit_minrangeddamage(s.ranged_dmg_min);
        p.set_unit_maxrangeddamage(s.ranged_dmg_max);
        p.set_player_crit_percentage(s.crit_pct);
        p.set_player_ranged_crit_percentage(s.ranged_crit_pct);
    })
}

pub fn build_resistance_values(guid: u64, total: [u32; 7]) -> SMSG_UPDATE_OBJECT {
    unit_values(guid, |unit| {
        unit.set_unit_normal_resistance(total[0] as i32);
        unit.set_unit_holy_resistance(total[1] as i32);
        unit.set_unit_fire_resistance(total[2] as i32);
        unit.set_unit_nature_resistance(total[3] as i32);
        unit.set_unit_frost_resistance(total[4] as i32);
        unit.set_unit_shadow_resistance(total[5] as i32);
        unit.set_unit_arcane_resistance(total[6] as i32);
    })
}

pub fn build_coinage_values(guid: u64, money: u32) -> SMSG_UPDATE_OBJECT {
    player_values(guid, |player| {
        player.set_player_field_coinage(money as i32);
    })
}

pub fn build_bank_purchase_values(
    guid: u64,
    money: u32,
    player_bytes_2: u32,
) -> SMSG_UPDATE_OBJECT {
    let (a, b, c, d) = unpack4(super::entity::client_player_bytes_2(player_bytes_2));
    player_values(guid, |fields| {
        fields.set_player_field_coinage(money as i32);
        fields.set_player_bytes_2(a, b, c, d);
    })
}

pub fn build_player_ammo_id_values(guid: u64, ammo_entry: u32) -> SMSG_UPDATE_OBJECT {
    player_values(guid, |player| {
        player.set_player_ammo_id(ammo_entry as i32);
    })
}

pub fn build_self_res_spell_values(guid: u64, spell_id: u32) -> SMSG_UPDATE_OBJECT {
    player_values(guid, |player| {
        player.set_player_self_res_spell(spell_id as i32);
    })
}

pub fn build_owner_summon_values(owner_guid: u64, pet_guid: u64) -> SMSG_UPDATE_OBJECT {
    player_values(owner_guid, |player| {
        player.set_unit_summon(Guid::new(pet_guid));
    })
}

pub fn build_skill_values(guid: u64, slot: u8, skill: SkillInfo) -> Option<SMSG_UPDATE_OBJECT> {
    let idx = SkillInfoIndex::try_from(slot).ok()?;
    Some(player_values(guid, |player| {
        player.set_player_skill_info(skill, idx);
    }))
}

pub fn build_talent_points_values(guid: u64, points: u32) -> SMSG_UPDATE_OBJECT {
    player_values(guid, |player| {
        player.set_player_character_points1(points as i32);
    })
}

pub fn build_free_primary_professions_values(guid: u64, free: u32) -> SMSG_UPDATE_OBJECT {
    player_values(guid, |player| {
        player.set_player_character_points2(free as i32);
    })
}

pub fn build_player_xp_values(
    guid: u64,
    xp: Option<u32>,
    next_level_xp: Option<u32>,
) -> SMSG_UPDATE_OBJECT {
    player_values(guid, |player| {
        if let Some(xp) = xp {
            player.set_player_xp(xp as i32);
        }
        if let Some(next_level_xp) = next_level_xp {
            player.set_player_next_level_xp(next_level_xp as i32);
        }
    })
}

pub fn build_aura_duration(slot: u8, duration_ms: u32) -> SMSG_UPDATE_AURA_DURATION {
    SMSG_UPDATE_AURA_DURATION {
        aura_slot: slot,
        aura_duration: duration_ms,
    }
}

pub fn build_inv_slot_values(
    player_guid: u64,
    slot: u8,
    item_guid: u64,
) -> Option<SMSG_UPDATE_OBJECT> {
    let s = ItemSlot::try_from(slot).ok()?;
    Some(player_values(player_guid, |player| {
        player.set_player_field_inv(s, Guid::new(item_guid));
    }))
}

pub fn build_visible_item_values(
    player_guid: u64,
    slot: u8,
    item: &ItemInstanceView,
) -> Option<SMSG_UPDATE_OBJECT> {
    let vi_index = super::entity::visible_item_index(slot)?;
    Some(player_values(player_guid, |player| {
        player.set_player_visible_item(super::entity::visible_item_of(item), vi_index);
    }))
}

pub fn build_item_values(guid: u64, stack_count: u32, durability: u32) -> SMSG_UPDATE_OBJECT {
    let mut item = UpdateItem::builder().finalize();
    item.dirty_reset();
    item.set_item_stack_count(stack_count.max(1) as i32);
    item.set_item_durability(durability as i32);
    SMSG_UPDATE_OBJECT {
        has_transport: 0,
        objects: vec![Object::Values {
            guid1: Guid::new(guid),
            mask1: UpdateMask::Item(item),
        }],
    }
}

pub fn build_item_enchantment_values(guid: u64, client_enchant_id: u32) -> SMSG_UPDATE_OBJECT {
    let mut item = UpdateItem::builder().finalize();
    item.dirty_reset();
    item.set_item_enchantment(client_enchant_id as i32);
    SMSG_UPDATE_OBJECT {
        has_transport: 0,
        objects: vec![Object::Values {
            guid1: Guid::new(guid),
            mask1: UpdateMask::Item(item),
        }],
    }
}

pub fn build_container_slot_values(
    bag_guid: u64,
    slot_in_bag: u8,
    item_guid: u64,
) -> (u16, Vec<u8>) {
    let mut mask = update_mask::UpdateMaskValues::new();
    let field = update_mask::idx::CONTAINER_FIELD_SLOT_1 + u16::from(slot_in_bag) * 2;
    mask.set_u64(field, item_guid);
    build_values_update_raw(bag_guid, &mask)
}

pub fn build_level_values(guid: u64, level: u32) -> SMSG_UPDATE_OBJECT {
    player_values(guid, |player| {
        player.set_unit_level(level as i32);
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct DamageBonusValues {
    pub positive: [i32; 7],
    pub negative: [i32; 7],
    pub percent: [f32; 7],
}

impl Default for DamageBonusValues {
    fn default() -> Self {
        Self {
            positive: [0; 7],
            negative: [0; 7],
            percent: [1.0; 7],
        }
    }
}

pub fn damage_bonus_mask(values: &DamageBonusValues) -> update_mask::UpdateMaskValues {
    let mut mask = update_mask::UpdateMaskValues::new();
    for school in 0..7u16 {
        mask.set_u32(1201 + school, values.positive[school as usize] as u32);
        mask.set_u32(1208 + school, values.negative[school as usize] as u32);
        mask.set_f32(1215 + school, values.percent[school as usize]);
    }
    mask
}

pub fn build_damage_bonus_values(guid: u64, values: &DamageBonusValues) -> (u16, Vec<u8>) {
    build_values_update_raw(guid, &damage_bonus_mask(values))
}

/// The power cost fields by school; the client multiplies a cost by 1 + `multiplier`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PowerCostValues {
    pub modifier: [i32; 7],
    pub multiplier: [f32; 7],
}

pub fn power_cost_mask(values: &PowerCostValues) -> update_mask::UpdateMaskValues {
    let mut mask = update_mask::UpdateMaskValues::new();
    for school in 0..7u16 {
        mask.set_u32(173 + school, values.modifier[school as usize] as u32);
        mask.set_f32(180 + school, values.multiplier[school as usize]);
    }
    mask
}

pub fn build_power_cost_values(guid: u64, values: &PowerCostValues) -> (u16, Vec<u8>) {
    build_values_update_raw(guid, &power_cost_mask(values))
}

#[cfg(test)]
mod tests;
