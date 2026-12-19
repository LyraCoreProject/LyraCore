use super::entity::{ModelExtents, SkillSlot};
use super::item::ItemInstanceView;
use super::update_mask::{idx, UpdateMaskValues};
use super::update_object::{ObjectCreate, UpdateObject};
use wow_world_messages::vanilla::SMSG_UPDATE_AURA_DURATION;

fn values(guid: u64, set: impl FnOnce(&mut UpdateMaskValues)) -> (u16, Vec<u8>) {
    let mut fields = UpdateMaskValues::new();
    set(&mut fields);
    build_values_update_raw(guid, &fields)
}

pub fn build_watched_faction_values(guid: u64, reputation_index: i32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(
            idx::PLAYER_FIELD_WATCHED_FACTION_INDEX,
            reputation_index as u32,
        );
    })
}

/// vmangos Unit::SetHealth and SetMaxHealth always send both fields together.
pub fn build_health_values(guid: u64, health: u32, max_health: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields
            .set_u32(idx::UNIT_HEALTH, health)
            .set_u32(idx::UNIT_MAXHEALTH, max_health);
    })
}

pub fn build_player_flags_values(
    guid: u64,
    player_flags: Option<u32>,
    unit_bytes_1: Option<u32>,
) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        if let Some(flags) = player_flags {
            fields.set_u32(idx::PLAYER_FLAGS, flags);
        }
        if let Some(bytes) = unit_bytes_1 {
            fields.set_u32(idx::UNIT_BYTES_1, bytes);
        }
    })
}

pub fn build_rested_xp_values(guid: u64, balance: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::PLAYER_REST_STATE_EXPERIENCE, balance);
    })
}

pub fn build_bank_bag_slots_values(guid: u64, player_bytes_2: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(
            idx::PLAYER_BYTES_2,
            super::entity::client_player_bytes_2(player_bytes_2),
        );
    })
}

/// PLAYER_BYTES_3: bit 0 is gender, bits 1 to 15 the drunk value and byte 3 the Honor Rank.
pub fn build_player_bytes_3_values(guid: u64, player_bytes_3: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::PLAYER_BYTES_3, player_bytes_3);
    })
}

pub fn build_values_update_raw(guid: u64, mask: &UpdateMaskValues) -> (u16, Vec<u8>) {
    let packet = UpdateObject::new().values(guid, mask).packet();
    (packet.opcode, packet.body)
}

pub(super) fn set_channel(fields: &mut UpdateMaskValues, object: Option<u64>, spell_id: u32) {
    if let Some(object) = object {
        fields.set_u64(idx::UNIT_CHANNEL_OBJECT, object);
    }
    fields.set_u32(idx::UNIT_CHANNEL_SPELL, spell_id);
}

/// `None` leaves the target unchanged. `Some(0)` clears it when the channel ends.
pub fn build_channel_values(
    guid: u64,
    channel_object: Option<u64>,
    spell_id: u32,
) -> (u16, Vec<u8>) {
    values(guid, |fields| set_channel(fields, channel_object, spell_id))
}

pub fn build_guild_values(guid: u64, guild_id: u32, rank_id: u32) -> (u16, Vec<u8>) {
    build_changed_guild_values(guid, Some(guild_id), Some(rank_id))
}

pub fn build_changed_guild_values(
    guid: u64,
    guild_id: Option<u32>,
    rank_id: Option<u32>,
) -> (u16, Vec<u8>) {
    let mut mask = UpdateMaskValues::new();
    if let Some(id) = guild_id {
        mask.set_u32(idx::PLAYER_GUILDID, id);
    }
    if let Some(rank) = rank_id {
        mask.set_u32(idx::PLAYER_GUILDRANK, rank);
    }
    build_values_update_raw(guid, &mask)
}

/// Player::LoadFromDB restores the owner's explored words before its CREATE.
pub fn set_create_explored_zones(
    create: &mut ObjectCreate,
    words: &[u32; idx::EXPLORED_ZONES_WORDS as usize],
) {
    let fields = create.fields_mut();
    for (index, &word) in (idx::PLAYER_EXPLORED_ZONES_1..).zip(words) {
        if word != 0 {
            fields.set_u32(index, word);
        }
    }
}

pub fn build_explored_zones_values(guid: u64, word_idx: u16, word_value: u32) -> (u16, Vec<u8>) {
    let mut mask = UpdateMaskValues::new();
    mask.set_u32(idx::PLAYER_EXPLORED_ZONES_1 + word_idx, word_value);
    build_values_update_raw(guid, &mask)
}

/// Replaces all of PLAYER_FIELD_BYTES, so it also carries the action bar toggles in byte 2 and the
/// highest Honor Rank in byte 3.
pub fn build_combo_points_values(
    guid: u64,
    target_guid: u64,
    bytes: PlayerFieldBytes,
) -> (u16, Vec<u8>) {
    let mut mask = UpdateMaskValues::new();
    mask.set_u64(idx::PLAYER_FIELD_COMBO_TARGET, target_guid);
    set_player_field_bytes(&mut mask, bytes);
    build_values_update_raw(guid, &mask)
}

/// One logout's VALUES. `pose` is UNIT_FIELD_FLAGS and UNIT_FIELD_BYTES_1, absent for a Character
/// that cannot move. Only its own client takes `own`.
pub fn build_logout_values(
    guid: u64,
    pose: Option<(u32, u32)>,
    own: Option<PlayerFieldBytes>,
) -> (u16, Vec<u8>) {
    let mut mask = UpdateMaskValues::new();
    if let Some((unit_flags, unit_bytes_1)) = pose {
        mask.set_u32(idx::UNIT_FLAGS, unit_flags)
            .set_u32(idx::UNIT_BYTES_1, unit_bytes_1);
    }
    if let Some(own) = own {
        set_player_field_bytes(&mut mask, own);
    }
    build_values_update_raw(guid, &mask)
}

/// Only the Character's own CREATE may include PLAYER_FIELD_BYTES.
pub fn set_create_player_field_bytes(create: &mut ObjectCreate, bytes: PlayerFieldBytes) {
    set_player_field_bytes(create.fields_mut(), bytes);
}

pub(super) fn set_player_field_bytes(fields: &mut UpdateMaskValues, bytes: PlayerFieldBytes) {
    const CONTROLLING_PET: u8 = 0x01;
    const TRACK_STEALTHED: u8 = 0x02;
    const LOGGING_OUT: u8 = 0x04;
    const RELEASE_TIMER: u8 = 0x08;
    let flags = (u8::from(bytes.controlling_pet) * CONTROLLING_PET)
        | (u8::from(bytes.track_stealthed) * TRACK_STEALTHED)
        | (u8::from(bytes.logging_out) * LOGGING_OUT)
        | (u8::from(bytes.release_timer) * RELEASE_TIMER);
    fields.set_bytes(
        idx::PLAYER_FIELD_BYTES,
        flags,
        bytes.combo_points,
        bytes.action_bars,
        bytes.highest_honor_rank,
    );
}

/// PLAYER_FIELD_BYTES alone, for the Character's own client.
pub fn build_player_field_bytes_values(guid: u64, bytes: PlayerFieldBytes) -> (u16, Vec<u8>) {
    build_logout_values(guid, None, Some(bytes))
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PlayerFieldBytes {
    /// vmangos `Unit::SetPet` sets PLAYER_FIELD_BYTE_CONTROLLING_PET while a pet is out.
    pub controlling_pet: bool,
    pub track_stealthed: bool,
    /// Visibility flags in byte 1 of PLAYER_FIELD_BYTES2, next to rank progress.
    pub aura_flags: u8,
    pub release_timer: bool,
    pub logging_out: bool,
    pub combo_points: u8,
    pub action_bars: u8,
    pub highest_honor_rank: u8,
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

pub fn build_dynamic_flags_values(guid: u64, dynamic_flags: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::UNIT_DYNAMIC_FLAGS, dynamic_flags);
    })
}

pub fn build_aura_state_values(guid: u64, state: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::UNIT_AURASTATE, state);
    })
}

pub fn build_unit_flags_values(guid: u64, unit_flags: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::UNIT_FLAGS, unit_flags);
    })
}

pub fn build_taxi_presentation_values(
    guid: u64,
    mount_display_id: u32,
    unit_flags: u32,
) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields
            .set_u32(idx::UNIT_MOUNTDISPLAYID, mount_display_id)
            .set_u32(idx::UNIT_FLAGS, unit_flags);
    })
}

pub fn build_mount_display_values(guid: u64, mount_display_id: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::UNIT_MOUNTDISPLAYID, mount_display_id);
    })
}

pub fn build_display_values(guid: u64, display_id: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::UNIT_DISPLAYID, display_id);
    })
}

pub fn build_model_extents_values(guid: u64, extents: ModelExtents) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields
            .set_f32(idx::UNIT_BOUNDINGRADIUS, extents.bounding_radius)
            .set_f32(idx::UNIT_COMBATREACH, extents.combat_reach);
    })
}

/// A creature's stand state byte and UNIT_NPC_EMOTESTATE; `None` leaves a field out.
pub fn build_creature_pose_values(
    guid: u64,
    unit_bytes_1: Option<u32>,
    emote_state: Option<u32>,
) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        if let Some(bytes) = unit_bytes_1 {
            fields.set_u32(idx::UNIT_BYTES_1, bytes);
        }
        if let Some(emote) = emote_state {
            fields.set_u32(idx::UNIT_NPC_EMOTESTATE, emote);
        }
    })
}

pub fn build_sheath_values(guid: u64, unit_bytes_2: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::UNIT_BYTES_2, unit_bytes_2);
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
    build_values_update_raw(guid, &power_fields(unit_bytes_0, pools))
}

pub fn power_fields(unit_bytes_0: Option<u32>, pools: &[PowerFields]) -> UpdateMaskValues {
    let mut mask = UpdateMaskValues::new();
    if let Some(bytes) = unit_bytes_0 {
        mask.set_u32(idx::UNIT_BYTES_0, bytes);
    }
    for pool in pools.iter().filter(|pool| pool.power_type < 5) {
        let offset = u16::from(pool.power_type);
        if let Some(current) = pool.current {
            mask.set_u32(idx::UNIT_POWER1 + offset, current);
        }
        if let Some(max) = pool.max {
            mask.set_u32(idx::UNIT_MAXPOWER1 + offset, max);
        }
    }
    mask
}

/// vmangos d9173eca marks both attack time fields public; the private ranged one rides the sheet.
pub fn build_swing_time_values(
    guid: u64,
    main_hand_ms: Option<u32>,
    off_hand_ms: Option<u32>,
) -> (u16, Vec<u8>) {
    build_values_update_raw(guid, &swing_time_fields(main_hand_ms, off_hand_ms))
}

pub fn swing_time_fields(main_hand_ms: Option<u32>, off_hand_ms: Option<u32>) -> UpdateMaskValues {
    let mut fields = UpdateMaskValues::new();
    if let Some(delay) = main_hand_ms {
        fields.set_u32(idx::UNIT_BASEATTACKTIME, delay);
    }
    if let Some(delay) = off_hand_ms {
        fields.set_u32(idx::UNIT_OFFHANDATTACKTIME, delay);
    }
    fields
}

pub fn build_target_values(guid: u64, target: u64) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u64(idx::UNIT_TARGET, target);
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
    let display = idx::UNIT_VIRTUAL_ITEM_SLOT_DISPLAY;
    let info = idx::UNIT_VIRTUAL_ITEM_INFO;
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
    let mut mask = UpdateMaskValues::new();
    for (index, value) in virtual_item_fields(items) {
        mask.set_u32(index, value);
    }
    build_values_update_raw(guid, &mask)
}

/// Resistance by school: the total, and the client's green buff and red malus fields.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResistanceValues {
    pub total: [u32; 7],
    pub buff: [f32; 7],
    pub malus: [f32; 7],
}

pub fn build_player_resistance_values(guid: u64, resistances: &ResistanceValues) -> (u16, Vec<u8>) {
    build_values_update_raw(guid, &resistance_fields(resistances))
}

/// Each school's total, green buff and red malus.
pub fn resistance_fields(resistances: &ResistanceValues) -> UpdateMaskValues {
    let mut fields = UpdateMaskValues::new();
    for (school, offset) in (0..7).zip(0u16..) {
        fields.set_u32(idx::UNIT_RESISTANCES + offset, resistances.total[school]);
    }
    set_resistance_buff_mods(&mut fields, resistances);
    fields
}

/// The green buff and red malus of each school, which the 1.12 client reads as integers.
pub fn set_resistance_buff_mods(fields: &mut UpdateMaskValues, resistances: &ResistanceValues) {
    for (school, offset) in (0..7).zip(0u16..) {
        fields
            .set_f32_as_int(
                idx::PLAYER_FIELD_RESISTANCEBUFFMODSPOSITIVE + offset,
                resistances.buff[school],
            )
            .set_f32_as_int(
                idx::PLAYER_FIELD_RESISTANCEBUFFMODSNEGATIVE + offset,
                resistances.malus[school],
            );
    }
}

#[derive(Debug, PartialEq)]
pub struct SheetStatsValues {
    pub strength: u32,
    pub agility: u32,
    pub stamina: u32,
    pub intellect: u32,
    pub spirit: u32,
    pub penalties: [i32; 5],
    pub offhand: [f32; 2],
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
    pub dmg_min: f32,
    pub dmg_max: f32,
    pub ranged_attack_power: i32,
    pub ranged_dmg_min: f32,
    pub ranged_dmg_max: f32,
    pub track_creatures: u32,
    pub track_resources: u32,
    pub block_pct: f32,
    pub dodge_pct: f32,
    pub parry_pct: f32,
    pub crit_pct: f32,
    pub ranged_crit_pct: f32,
    /// 0 leaves UNIT_FIELD_RANGEDATTACKTIME unset, which the client reads as 0.
    pub ranged_attack_time_ms: u32,
}

/// vmangos keeps PLAYER_FIELD_POSSTAT and NEGSTAT as floats and sends them as integers.
pub fn set_sheet_stats(fields: &mut UpdateMaskValues, s: &SheetStatsValues) {
    let stats = [s.strength, s.agility, s.stamina, s.intellect, s.spirit];
    let bonuses = [
        s.str_bonus,
        s.agi_bonus,
        s.sta_bonus,
        s.int_bonus,
        s.spi_bonus,
    ];
    if s.offhand != [0.0; 2] {
        write_offhand_damage(fields, s.offhand);
    }
    for ((stat, bonus), offset) in stats.into_iter().zip(bonuses).zip(0u16..) {
        let penalty = s.penalties[usize::from(offset)].min(bonus.min(0));
        fields
            .set_u32(idx::UNIT_STAT0 + offset, stat)
            .set_f32_as_int(
                idx::PLAYER_FIELD_POSSTAT0 + offset,
                bonus.saturating_sub(penalty) as f32,
            )
            .set_f32_as_int(idx::PLAYER_FIELD_NEGSTAT0 + offset, penalty as f32);
    }
    fields
        .set_u32(idx::UNIT_ATTACK_POWER, s.attack_power as u32)
        .set_u32(idx::UNIT_ATTACK_POWER_MODS, s.ap_modifiers)
        .set_f32(idx::UNIT_ATTACK_POWER_MULTIPLIER, s.ap_multiplier)
        .set_f32(idx::UNIT_MINDAMAGE, s.dmg_min)
        .set_f32(idx::UNIT_MAXDAMAGE, s.dmg_max)
        .set_u32(idx::UNIT_RANGED_ATTACK_POWER, s.ranged_attack_power as u32)
        .set_f32(
            idx::UNIT_RANGED_ATTACK_POWER_MULTIPLIER,
            s.ranged_ap_multiplier,
        )
        .set_u32(idx::UNIT_RANGED_ATTACK_POWER_MODS, s.ranged_ap_modifiers)
        .set_f32(idx::UNIT_MINRANGEDDAMAGE, s.ranged_dmg_min)
        .set_f32(idx::UNIT_MAXRANGEDDAMAGE, s.ranged_dmg_max)
        .set_f32(idx::PLAYER_CRIT_PERCENTAGE, s.crit_pct)
        .set_f32(idx::PLAYER_RANGED_CRIT_PERCENTAGE, s.ranged_crit_pct);
    for (field, value) in [
        (idx::PLAYER_TRACK_CREATURES, s.track_creatures),
        (idx::PLAYER_TRACK_RESOURCES, s.track_resources),
        (idx::PLAYER_BLOCK_PERCENTAGE, s.block_pct.to_bits()),
        (idx::PLAYER_DODGE_PERCENTAGE, s.dodge_pct.to_bits()),
        (idx::PLAYER_PARRY_PERCENTAGE, s.parry_pct.to_bits()),
    ] {
        if value != 0 {
            fields.set_u32(field, value);
        }
    }
    if s.ranged_attack_time_ms != 0 {
        fields.set_u32(idx::UNIT_RANGEDATTACKTIME, s.ranged_attack_time_ms);
    }
}

pub fn build_sheet_stats_values(guid: u64, stats: &SheetStatsValues) -> (u16, Vec<u8>) {
    values(guid, |fields| set_sheet_stats(fields, stats))
}

/// The owner's sheet update from `old` to `new`, with PLAYER_AMMO_ID when the ammunition choice
/// caused it. vmangos marks a field for update only when its value changes.
pub fn build_sheet_change_values(
    guid: u64,
    old: &SheetStatsValues,
    new: &SheetStatsValues,
    ammo_entry: Option<u32>,
) -> Option<(u16, Vec<u8>)> {
    let changed = sheet_change_fields(old, new, ammo_entry);
    (!changed.is_empty()).then(|| build_values_update_raw(guid, &changed))
}

pub fn sheet_change_fields(
    old: &SheetStatsValues,
    new: &SheetStatsValues,
    ammo_entry: Option<u32>,
) -> UpdateMaskValues {
    let mut before = UpdateMaskValues::new();
    set_sheet_stats(&mut before, old);
    let mut changed = UpdateMaskValues::new();
    set_sheet_stats(&mut changed, new);
    // A sparse CREATE omits zeros. A transition to zero must explicitly clear the field.
    for (index, _) in before.iter() {
        if changed.get(index).is_none() {
            changed.set_u32(index, 0);
        }
    }
    changed.retain_changes(&before);
    if let Some(ammo_entry) = ammo_entry {
        changed.set_u32(idx::PLAYER_AMMO_ID, ammo_entry);
    }
    changed
}

pub fn build_coinage_values(guid: u64, money: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::PLAYER_FIELD_COINAGE, money);
    })
}

pub fn build_bank_purchase_values(guid: u64, money: u32, player_bytes_2: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::PLAYER_FIELD_COINAGE, money).set_u32(
            idx::PLAYER_BYTES_2,
            super::entity::client_player_bytes_2(player_bytes_2),
        );
    })
}

pub fn build_player_ammo_id_values(guid: u64, ammo_entry: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::PLAYER_AMMO_ID, ammo_entry);
    })
}

pub fn set_create_ammo(create: &mut ObjectCreate, ammo_entry: u32) {
    create.fields_mut().set_u32(idx::PLAYER_AMMO_ID, ammo_entry);
}

pub fn build_self_res_spell_values(guid: u64, spell_id: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::PLAYER_SELF_RES_SPELL, spell_id);
    })
}

pub fn build_owner_summon_values(owner_guid: u64, pet_guid: u64) -> (u16, Vec<u8>) {
    values(owner_guid, |fields| {
        fields.set_u64(idx::UNIT_SUMMON, pet_guid);
    })
}

/// UNIT_FIELD_SUMMON with the owner's own PLAYER_FIELD_BYTES, whose controlling-pet bit
/// vmangos `Unit::SetPet` changes in the same update.
pub fn build_owner_pet_values(
    owner_guid: u64,
    pet_guid: u64,
    bytes: PlayerFieldBytes,
) -> (u16, Vec<u8>) {
    values(owner_guid, |fields| {
        fields.set_u64(idx::UNIT_SUMMON, pet_guid);
        set_player_field_bytes(fields, bytes);
    })
}

/// UNIT_FIELD_CHARM of a charmer; zero when its charm ends.
pub fn build_charm_values(charmer_guid: u64, charmed_guid: u64) -> (u16, Vec<u8>) {
    values(charmer_guid, |fields| {
        fields.set_u64(idx::UNIT_CHARM, charmed_guid);
    })
}

/// UNIT_FIELD_CHARMEDBY, faction and unit flags of a charmed unit; a zero `charmer_guid` ends it.
pub fn build_charmed_values(
    charmed_guid: u64,
    charmer_guid: u64,
    faction_template: u32,
    unit_flags: u32,
) -> (u16, Vec<u8>) {
    values(charmed_guid, |fields| {
        fields
            .set_u64(idx::UNIT_CHARMEDBY, charmer_guid)
            .set_u32(idx::UNIT_FACTIONTEMPLATE, faction_template)
            .set_u32(idx::UNIT_FLAGS, unit_flags);
    })
}

/// PLAYER_FARSIGHT: the unit a Character's camera follows; zero returns it to the Character.
pub fn build_far_sight_values(guid: u64, viewed_guid: u64) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u64(idx::PLAYER_FARSIGHT, viewed_guid);
    })
}

/// `None` for a slot beyond the Character's 128 skill slots.
pub fn build_skill_values(guid: u64, slot: u8, skill: SkillSlot) -> Option<(u16, Vec<u8>)> {
    let field = skill_field(slot)?;
    Some(values(guid, |fields| {
        for (offset, word) in (0..).zip(skill.words()) {
            fields.set_u32(field + offset, word);
        }
    }))
}

/// A training cast updates only the changed words of a skill alongside the fee.
pub fn add_skill_change(
    fields: &mut UpdateMaskValues,
    slot: u8,
    before: SkillSlot,
    after: SkillSlot,
) {
    let Some(field) = skill_field(slot) else {
        return;
    };
    for (offset, (old, new)) in (0..).zip(before.words().into_iter().zip(after.words())) {
        if old != new {
            fields.set_u32(field + offset, new);
        }
    }
}

pub(super) fn skill_field(slot: u8) -> Option<u16> {
    let slot = u16::from(slot);
    (slot < idx::SKILL_SLOTS).then_some(idx::PLAYER_SKILL_INFO_1_1 + slot * 3)
}

pub fn build_talent_reset_values(guid: u64, points: u32, money: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::PLAYER_CHARACTER_POINTS1, points);
        fields.set_u32(idx::PLAYER_FIELD_COINAGE, money);
    })
}

pub fn build_talent_points_values(guid: u64, points: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::PLAYER_CHARACTER_POINTS1, points);
    })
}

pub fn build_free_primary_professions_values(guid: u64, free: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::PLAYER_CHARACTER_POINTS2, free);
    })
}

pub fn build_player_xp_values(
    guid: u64,
    xp: Option<u32>,
    next_level_xp: Option<u32>,
) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        if let Some(xp) = xp {
            fields.set_u32(idx::PLAYER_XP, xp);
        }
        if let Some(next_level_xp) = next_level_xp {
            fields.set_u32(idx::PLAYER_NEXT_LEVEL_XP, next_level_xp);
        }
    })
}

pub fn build_aura_duration(slot: u8, duration_ms: u32) -> SMSG_UPDATE_AURA_DURATION {
    SMSG_UPDATE_AURA_DURATION {
        aura_slot: slot,
        aura_duration: duration_ms,
    }
}

/// Only top-level items have player inventory fields. Buyback has its own projection.
pub fn build_inv_slot_values(player_guid: u64, slot: u8, item_guid: u64) -> Option<(u16, Vec<u8>)> {
    let field = inventory_field(slot)?;
    Some(values(player_guid, |fields| {
        fields.set_u64(field, item_guid);
    }))
}

pub fn inventory_field(slot: u8) -> Option<u16> {
    if super::bag_content_parts(slot).is_some() {
        return None;
    }
    let slot = u16::from(slot);
    (slot < idx::INVENTORY_SLOTS).then_some(idx::PLAYER_FIELD_INV_SLOT_HEAD + slot * 2)
}

/// `None` for a slot outside the 19 equipment slots.
pub fn build_visible_item_values(
    player_guid: u64,
    slot: u8,
    item: &ItemInstanceView,
) -> Option<(u16, Vec<u8>)> {
    let field = visible_item_field(slot)?;
    Some(values(player_guid, |fields| {
        set_visible_item(fields, field, item);
    }))
}

pub fn build_visible_item_change_values(
    guid: u64,
    slot: u8,
    before: &ItemInstanceView,
    after: &ItemInstanceView,
) -> Option<(u16, Vec<u8>)> {
    let changed = visible_item_changes(slot, before, after)?;
    Some(build_values_update_raw(guid, &changed))
}

pub fn visible_item_changes(
    slot: u8,
    before: &ItemInstanceView,
    after: &ItemInstanceView,
) -> Option<UpdateMaskValues> {
    let field = visible_item_field(slot)?;
    let mask = |view| {
        let mut fields = UpdateMaskValues::new();
        set_visible_item(&mut fields, field, view);
        fields
    };
    let changed = mask(after).changed_from(&mask(before));
    (!changed.is_empty()).then_some(changed)
}

#[test]
fn storing_a_shield_clears_only_its_entry_and_replacing_it_clears_old_enchants() {
    let empty = ItemInstanceView::default();
    let shield = ItemInstanceView {
        entry: 2362,
        ..Default::default()
    };
    assert_eq!(
        build_visible_item_change_values(4, 16, &shield, &empty),
        Some(values(4, |m| {
            m.set_u32(452, 0);
        }))
    );
    assert_eq!(
        build_visible_item_change_values(4, 16, &shield, &shield),
        None
    );
    let enchanted = ItemInstanceView {
        entry: 4560,
        enchantment: 42,
        ..Default::default()
    };
    assert_eq!(
        build_visible_item_change_values(4, 16, &enchanted, &shield),
        Some(values(4, |m| {
            m.set_u32(452, 2362).set_u32(453, 0);
        }))
    );
}

pub fn write_offhand_damage(fields: &mut UpdateMaskValues, damage: [f32; 2]) {
    fields
        .set_f32(idx::UNIT_MINOFFHANDDAMAGE, damage[0])
        .set_f32(idx::UNIT_MAXOFFHANDDAMAGE, damage[1]);
}

pub fn set_create_offhand_damage(create: &mut ObjectCreate, damage: [f32; 2]) {
    if damage != [0.0; 2] {
        write_offhand_damage(create.fields_mut(), damage);
    }
}

pub fn visible_item_field(slot: u8) -> Option<u16> {
    let slot = u16::from(slot);
    (slot < idx::VISIBLE_ITEM_SLOTS)
        .then_some(idx::PLAYER_VISIBLE_ITEM_1_CREATOR + slot * idx::VISIBLE_ITEM_WORDS)
}

/// Writes a slot's creator, entry, permanent and temporary enchantment, property and pad words.
pub(super) fn set_visible_item(fields: &mut UpdateMaskValues, field: u16, item: &ItemInstanceView) {
    fields
        .set_u64(field, 0)
        .set_u32(field + 2, item.entry)
        .set_u32(field + 3, item.enchantment)
        .set_u32(field + 4, 0)
        .set_u32(field + 10, item.random_property_id)
        .set_u32(field + 11, 0);
}

/// Only the changed values are `Some`.
pub fn build_item_values(
    guid: u64,
    stack_count: Option<u32>,
    durability: Option<u32>,
) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        if let Some(stack_count) = stack_count {
            fields.set_u32(idx::ITEM_STACK_COUNT, stack_count.max(1));
        }
        if let Some(durability) = durability {
            fields.set_u32(idx::ITEM_DURABILITY, durability);
        }
    })
}

pub fn build_item_enchantment_values(guid: u64, client_enchant_id: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::ITEM_ENCHANTMENT, client_enchant_id);
    })
}

pub fn build_container_slot_values(
    bag_guid: u64,
    slot_in_bag: u8,
    item_guid: u64,
) -> (u16, Vec<u8>) {
    let mut mask = UpdateMaskValues::new();
    let field = idx::CONTAINER_FIELD_SLOT_1 + u16::from(slot_in_bag) * 2;
    mask.set_u64(field, item_guid);
    build_values_update_raw(bag_guid, &mask)
}

pub fn build_level_values(guid: u64, level: u32) -> (u16, Vec<u8>) {
    values(guid, |fields| {
        fields.set_u32(idx::UNIT_LEVEL, level);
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

pub(super) fn set_damage_bonuses(fields: &mut UpdateMaskValues, bonuses: &DamageBonusValues) {
    for (school, offset) in (0..7).zip(0u16..) {
        fields
            .set_u32(
                idx::PLAYER_FIELD_MOD_DAMAGE_DONE_POS + offset,
                bonuses.positive[school] as u32,
            )
            .set_u32(
                idx::PLAYER_FIELD_MOD_DAMAGE_DONE_NEG + offset,
                bonuses.negative[school] as u32,
            )
            .set_f32(
                idx::PLAYER_FIELD_MOD_DAMAGE_DONE_PCT + offset,
                bonuses.percent[school],
            );
    }
}

pub fn build_damage_bonus_values(guid: u64, bonuses: &DamageBonusValues) -> (u16, Vec<u8>) {
    values(guid, |fields| set_damage_bonuses(fields, bonuses))
}

/// The power cost fields by school; the client multiplies a cost by 1 + `multiplier`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PowerCostValues {
    pub modifier: [i32; 7],
    pub multiplier: [f32; 7],
}

pub(super) fn set_power_costs(fields: &mut UpdateMaskValues, costs: &PowerCostValues) {
    for (school, offset) in (0..7).zip(0u16..) {
        fields
            .set_u32(
                idx::UNIT_POWER_COST_MODIFIER + offset,
                costs.modifier[school] as u32,
            )
            .set_f32(
                idx::UNIT_POWER_COST_MULTIPLIER + offset,
                costs.multiplier[school],
            );
    }
}

pub fn build_power_cost_values(guid: u64, costs: &PowerCostValues) -> (u16, Vec<u8>) {
    values(guid, |fields| set_power_costs(fields, costs))
}

#[cfg(test)]
mod tests;
