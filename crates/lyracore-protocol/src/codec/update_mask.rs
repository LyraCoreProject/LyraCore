//! Build 5875 update field indices, from vmangos `UpdateFields_1_12_1.h`.

pub mod idx {
    pub const OBJECT_GUID: u16 = 0;
    /// Never resend OBJECT_FIELD_TYPE in partial VALUES; it can strip PLAYER and crash build 5875.
    pub const OBJECT_TYPE: u16 = 2;
    pub const OBJECT_ENTRY: u16 = 3;
    pub const OBJECT_SCALE_X: u16 = 4;

    pub const ITEM_OWNER: u16 = 6;
    pub const ITEM_CONTAINED: u16 = 8;
    pub const ITEM_CREATOR: u16 = 10;
    pub const ITEM_GIFTCREATOR: u16 = 12;
    pub const ITEM_STACK_COUNT: u16 = 14;
    pub const ITEM_DURATION: u16 = 15;
    /// Five words, one per item spell slot.
    pub const ITEM_SPELL_CHARGES: u16 = 16;
    pub const ITEM_FLAGS: u16 = 21;
    /// Seven enchantment slots of id, duration and charges words.
    pub const ITEM_ENCHANTMENT: u16 = 22;
    pub const ITEM_RANDOM_PROPERTIES_ID: u16 = 44;
    pub const ITEM_TEXT_ID: u16 = 45;
    pub const ITEM_DURABILITY: u16 = 46;
    pub const ITEM_MAXDURABILITY: u16 = 47;

    pub const CONTAINER_NUM_SLOTS: u16 = 48;
    /// 36 item GUIDs.
    pub const CONTAINER_FIELD_SLOT_1: u16 = 50;
    pub const CONTAINER_SLOTS: u16 = 36;

    pub const UNIT_CHARM: u16 = 6;
    pub const UNIT_SUMMON: u16 = 8;
    pub const UNIT_CHARMEDBY: u16 = 10;
    pub const UNIT_SUMMONEDBY: u16 = 12;
    pub const UNIT_CREATEDBY: u16 = 14;
    pub const UNIT_TARGET: u16 = 16;
    pub const UNIT_CHANNEL_OBJECT: u16 = 20;
    pub const UNIT_HEALTH: u16 = 22;
    pub const UNIT_POWER1: u16 = 23;
    pub const UNIT_MAXHEALTH: u16 = 28;
    pub const UNIT_MAXPOWER1: u16 = 29;
    pub const UNIT_LEVEL: u16 = 34;
    pub const UNIT_FACTIONTEMPLATE: u16 = 35;
    /// Packed race, class, gender and power, one byte each.
    pub const UNIT_BYTES_0: u16 = 36;
    pub const UNIT_VIRTUAL_ITEM_SLOT_DISPLAY: u16 = 37;
    /// Two words per virtual item slot.
    pub const UNIT_VIRTUAL_ITEM_INFO: u16 = 40;
    pub const UNIT_FLAGS: u16 = 46;

    pub const UNIT_AURA: u16 = 47;
    /// Eight aura-flag nibbles per u32.
    pub const UNIT_AURAFLAGS: u16 = 95;
    /// Four aura-level bytes per u32.
    pub const UNIT_AURALEVELS: u16 = 101;
    /// Four application-count bytes per u32; each stores count minus one.
    pub const UNIT_AURAAPPLICATIONS: u16 = 113;
    pub const UNIT_AURASTATE: u16 = 125;
    pub const AURA_SLOTS: u16 = 48;

    /// Main hand, then off hand, in milliseconds.
    pub const UNIT_BASEATTACKTIME: u16 = 126;
    pub const UNIT_OFFHANDATTACKTIME: u16 = 127;
    /// Private: only the owner receives it.
    pub const UNIT_RANGEDATTACKTIME: u16 = 128;
    pub const UNIT_BOUNDINGRADIUS: u16 = 129;
    pub const UNIT_COMBATREACH: u16 = 130;
    pub const UNIT_DISPLAYID: u16 = 131;
    pub const UNIT_NATIVEDISPLAYID: u16 = 132;
    pub const UNIT_MOUNTDISPLAYID: u16 = 133;
    pub const UNIT_MINDAMAGE: u16 = 134;
    pub const UNIT_MAXDAMAGE: u16 = 135;
    pub const UNIT_MINOFFHANDDAMAGE: u16 = 136;
    pub const UNIT_MAXOFFHANDDAMAGE: u16 = 137;
    /// Byte 3 carries the ghost visibility flag.
    pub const UNIT_BYTES_1: u16 = 138;
    pub const UNIT_PETNUMBER: u16 = 139;
    pub const UNIT_PET_NAME_TIMESTAMP: u16 = 140;
    pub const UNIT_PETEXPERIENCE: u16 = 141;
    pub const UNIT_PETNEXTLEVELEXP: u16 = 142;
    pub const UNIT_DYNAMIC_FLAGS: u16 = 143;
    pub const UNIT_CHANNEL_SPELL: u16 = 144;
    pub const UNIT_MOD_CAST_SPEED: u16 = 145;
    pub const UNIT_CREATED_BY_SPELL: u16 = 146;
    pub const UNIT_NPC_FLAGS: u16 = 147;
    /// The emote a unit holds until another replaces it.
    pub const UNIT_NPC_EMOTESTATE: u16 = 148;
    /// One 32-bit value, vmangos `Pet::GetDispTP`: -(points + 1), or the debt when points < 0.
    pub const UNIT_TRAINING_POINTS: u16 = 149;
    /// Strength, agility, stamina, intellect and spirit.
    pub const UNIT_STAT0: u16 = 150;
    /// Seven schools; school 0 is armor.
    pub const UNIT_RESISTANCES: u16 = 155;
    pub const UNIT_BASE_MANA: u16 = 162;
    pub const UNIT_BASE_HEALTH: u16 = 163;
    /// Byte 0 is sheath state.
    pub const UNIT_BYTES_2: u16 = 164;
    pub const UNIT_ATTACK_POWER: u16 = 165;
    /// Positive i16 in the low half, negative i16 in the high half.
    pub const UNIT_ATTACK_POWER_MODS: u16 = 166;
    pub const UNIT_ATTACK_POWER_MULTIPLIER: u16 = 167;
    pub const UNIT_RANGED_ATTACK_POWER: u16 = 168;
    pub const UNIT_RANGED_ATTACK_POWER_MODS: u16 = 169;
    pub const UNIT_RANGED_ATTACK_POWER_MULTIPLIER: u16 = 170;
    pub const UNIT_MINRANGEDDAMAGE: u16 = 171;
    pub const UNIT_MAXRANGEDDAMAGE: u16 = 172;
    /// Seven schools each.
    pub const UNIT_POWER_COST_MODIFIER: u16 = 173;
    pub const UNIT_POWER_COST_MULTIPLIER: u16 = 180;

    pub const PLAYER_DUEL_ARBITER: u16 = 188;
    pub const PLAYER_FLAGS: u16 = 190;
    pub const PLAYER_GUILDID: u16 = 191;
    pub const PLAYER_GUILDRANK: u16 = 192;
    /// Skin, face, hair style and hair colour.
    pub const PLAYER_BYTES: u16 = 193;
    /// Byte 0 is facial hair; byte 3 is rest state, 1 rested or 2 normal.
    pub const PLAYER_BYTES_2: u16 = 194;
    /// Bit 0 is gender, bits 1 to 15 the drunk value and byte 3 the Honor Rank.
    pub const PLAYER_BYTES_3: u16 = 195;
    pub const PLAYER_DUEL_TEAM: u16 = 196;
    pub const PLAYER_QUEST_LOG_1_1: u16 = 198;
    pub const QUEST_LOG_SLOTS: u16 = 20;
    /// Twelve words per equipment slot: creator GUID, entry, then enchantments from word 3.
    pub const PLAYER_VISIBLE_ITEM_1_CREATOR: u16 = 258;
    pub const VISIBLE_ITEM_WORDS: u16 = 12;
    pub const VISIBLE_ITEM_SLOTS: u16 = 19;
    /// One item GUID per inventory slot, 0 to 112.
    pub const PLAYER_FIELD_INV_SLOT_HEAD: u16 = 486;
    pub const INVENTORY_SLOTS: u16 = 113;
    pub const PLAYER_FIELD_VENDORBUYBACK_SLOT_1: u16 = 624;
    pub const PLAYER_FARSIGHT: u16 = 712;
    pub const PLAYER_FIELD_COMBO_TARGET: u16 = 714;
    pub const PLAYER_XP: u16 = 716;
    pub const PLAYER_NEXT_LEVEL_XP: u16 = 717;
    /// Three words per skill slot: line, current and maximum, then the bonuses.
    pub const PLAYER_SKILL_INFO_1_1: u16 = 718;
    pub const SKILL_SLOTS: u16 = 128;
    pub const PLAYER_CHARACTER_POINTS1: u16 = 1102;
    pub const PLAYER_CHARACTER_POINTS2: u16 = 1103;
    pub const PLAYER_TRACK_CREATURES: u16 = 1104;
    pub const PLAYER_TRACK_RESOURCES: u16 = 1105;
    pub const PLAYER_BLOCK_PERCENTAGE: u16 = 1106;
    pub const PLAYER_DODGE_PERCENTAGE: u16 = 1107;
    pub const PLAYER_PARRY_PERCENTAGE: u16 = 1108;
    pub const PLAYER_CRIT_PERCENTAGE: u16 = 1109;
    pub const PLAYER_RANGED_CRIT_PERCENTAGE: u16 = 1110;
    pub const PLAYER_EXPLORED_ZONES_1: u16 = 1111;
    pub const EXPLORED_ZONES_WORDS: u16 = 64;
    pub const PLAYER_REST_STATE_EXPERIENCE: u16 = 1175;
    pub const PLAYER_FIELD_COINAGE: u16 = 1176;
    /// Five stats each, written as floats.
    pub const PLAYER_FIELD_POSSTAT0: u16 = 1177;
    pub const PLAYER_FIELD_NEGSTAT0: u16 = 1182;
    /// Seven float schools each.
    pub const PLAYER_FIELD_RESISTANCEBUFFMODSPOSITIVE: u16 = 1187;
    pub const PLAYER_FIELD_RESISTANCEBUFFMODSNEGATIVE: u16 = 1194;
    /// Seven schools each; the percentage is a float.
    pub const PLAYER_FIELD_MOD_DAMAGE_DONE_POS: u16 = 1201;
    pub const PLAYER_FIELD_MOD_DAMAGE_DONE_NEG: u16 = 1208;
    pub const PLAYER_FIELD_MOD_DAMAGE_DONE_PCT: u16 = 1215;
    /// Bytes 0 to 3: flags, the combo points, action bars and the highest Honor Rank.
    pub const PLAYER_FIELD_BYTES: u16 = 1222;
    pub const PLAYER_AMMO_ID: u16 = 1223;
    pub const PLAYER_SELF_RES_SPELL: u16 = 1224;
    /// Twelve buyback slots each.
    pub const PLAYER_FIELD_BUYBACK_PRICE_1: u16 = 1226;
    pub const PLAYER_FIELD_BUYBACK_TIMESTAMP_1: u16 = 1238;
    /// Today's honorable kills in the low half, dishonorable kills in the high half.
    pub const PLAYER_FIELD_SESSION_KILLS: u16 = 1250;
    pub const PLAYER_FIELD_YESTERDAY_KILLS: u16 = 1251;
    pub const PLAYER_FIELD_LAST_WEEK_KILLS: u16 = 1252;
    pub const PLAYER_FIELD_THIS_WEEK_KILLS: u16 = 1253;
    pub const PLAYER_FIELD_THIS_WEEK_CONTRIBUTION: u16 = 1254;
    pub const PLAYER_FIELD_LIFETIME_HONORABLE_KILLS: u16 = 1255;
    pub const PLAYER_FIELD_LIFETIME_DISHONORABLE_KILLS: u16 = 1256;
    pub const PLAYER_FIELD_YESTERDAY_CONTRIBUTION: u16 = 1257;
    pub const PLAYER_FIELD_LAST_WEEK_CONTRIBUTION: u16 = 1258;
    /// The Character's standing in last week's honor, not a rank.
    pub const PLAYER_FIELD_LAST_WEEK_RANK: u16 = 1259;
    /// Byte 0 is the Honor Rank progress bar.
    pub const PLAYER_FIELD_BYTES2: u16 = 1260;
    pub const PLAYER_FIELD_WATCHED_FACTION_INDEX: u16 = 1261;

    pub const GAMEOBJECT_CREATED_BY: u16 = 6;
    pub const GAMEOBJECT_DISPLAYID: u16 = 8;
    pub const GAMEOBJECT_FLAGS: u16 = 9;
    /// A four-float quaternion.
    pub const GAMEOBJECT_ROTATION: u16 = 10;
    pub const GAMEOBJECT_STATE: u16 = 14;
    pub const GAMEOBJECT_POS_X: u16 = 15;
    pub const GAMEOBJECT_POS_Y: u16 = 16;
    pub const GAMEOBJECT_POS_Z: u16 = 17;
    pub const GAMEOBJECT_FACING: u16 = 18;
    pub const GAMEOBJECT_DYN_FLAGS: u16 = 19;
    pub const GAMEOBJECT_FACTION: u16 = 20;
    pub const GAMEOBJECT_TYPE_ID: u16 = 21;
    pub const GAMEOBJECT_LEVEL: u16 = 22;
    pub const GAMEOBJECT_ARTKIT: u16 = 23;
    pub const GAMEOBJECT_ANIMPROGRESS: u16 = 24;

    pub const DYNAMICOBJECT_CASTER: u16 = 6;
    pub const DYNAMICOBJECT_BYTES: u16 = 8;
    pub const DYNAMICOBJECT_SPELLID: u16 = 9;
    pub const DYNAMICOBJECT_RADIUS: u16 = 10;
    pub const DYNAMICOBJECT_POS_X: u16 = 11;
    pub const DYNAMICOBJECT_POS_Y: u16 = 12;
    pub const DYNAMICOBJECT_POS_Z: u16 = 13;
    pub const DYNAMICOBJECT_FACING: u16 = 14;

    pub const CORPSE_OWNER: u16 = 6;
    pub const CORPSE_FACING: u16 = 8;
    pub const CORPSE_POS_X: u16 = 9;
    pub const CORPSE_POS_Y: u16 = 10;
    pub const CORPSE_POS_Z: u16 = 11;
    pub const CORPSE_DISPLAY_ID: u16 = 12;
    /// One word per equipment slot.
    pub const CORPSE_ITEM: u16 = 13;
    pub const CORPSE_BYTES_1: u16 = 32;
    pub const CORPSE_BYTES_2: u16 = 33;
    pub const CORPSE_GUILD: u16 = 34;
    pub const CORPSE_FLAGS: u16 = 35;
    pub const CORPSE_DYNAMIC_FLAGS: u16 = 36;
}

/// A run of GUID fields: `count` GUIDs from `first`, each `stride` words after the last.
#[derive(Clone, Copy)]
struct GuidRun {
    first: u16,
    count: u16,
    stride: u16,
}

const fn guids(first: u16, count: u16) -> GuidRun {
    GuidRun {
        first,
        count,
        stride: 2,
    }
}

const ITEM_GUIDS: &[GuidRun] = &[guids(idx::OBJECT_GUID, 1), guids(idx::ITEM_OWNER, 4)];
const CONTAINER_GUIDS: &[GuidRun] = &[
    guids(idx::OBJECT_GUID, 1),
    guids(idx::ITEM_OWNER, 4),
    guids(idx::CONTAINER_FIELD_SLOT_1, idx::CONTAINER_SLOTS),
];
const UNIT_GUIDS: &[GuidRun] = &[guids(idx::OBJECT_GUID, 1), guids(idx::UNIT_CHARM, 8)];
const PLAYER_GUIDS: &[GuidRun] = &[
    guids(idx::OBJECT_GUID, 1),
    guids(idx::UNIT_CHARM, 8),
    guids(idx::PLAYER_DUEL_ARBITER, 1),
    GuidRun {
        first: idx::PLAYER_VISIBLE_ITEM_1_CREATOR,
        count: idx::VISIBLE_ITEM_SLOTS,
        stride: idx::VISIBLE_ITEM_WORDS,
    },
    guids(idx::PLAYER_FIELD_INV_SLOT_HEAD, idx::INVENTORY_SLOTS),
    guids(idx::PLAYER_FARSIGHT, 1),
    guids(idx::PLAYER_FIELD_COMBO_TARGET, 1),
];
const GAMEOBJECT_GUIDS: &[GuidRun] = &[
    guids(idx::OBJECT_GUID, 1),
    guids(idx::GAMEOBJECT_CREATED_BY, 1),
];
const DYNAMICOBJECT_GUIDS: &[GuidRun] = &[
    guids(idx::OBJECT_GUID, 1),
    guids(idx::DYNAMICOBJECT_CASTER, 1),
];
const CORPSE_GUIDS: &[GuidRun] = &[guids(idx::OBJECT_GUID, 1), guids(idx::CORPSE_OWNER, 1)];

/// The object type of a descriptor, which decides its field layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    Item,
    Container,
    Unit,
    Player,
    GameObject,
    DynamicObject,
    Corpse,
}

impl ObjectKind {
    /// The CREATE block's object type byte.
    pub(crate) const fn type_id(self) -> u8 {
        match self {
            Self::Item => 1,
            Self::Container => 2,
            Self::Unit => 3,
            Self::Player => 4,
            Self::GameObject => 5,
            Self::DynamicObject => 6,
            Self::Corpse => 7,
        }
    }

    /// The OBJECT_FIELD_TYPE value: OBJECT 0x01 and the type bits of every layout it extends.
    pub(crate) const fn type_mask(self) -> u32 {
        match self {
            Self::Item => 0x01 | 0x02,
            Self::Container => 0x01 | 0x02 | 0x04,
            Self::Unit => 0x01 | 0x08,
            Self::Player => 0x01 | 0x08 | 0x10,
            Self::GameObject => 0x01 | 0x20,
            Self::DynamicObject => 0x01 | 0x40,
            Self::Corpse => 0x01 | 0x80,
        }
    }

    fn guid_runs(self) -> &'static [GuidRun] {
        match self {
            Self::Item => ITEM_GUIDS,
            Self::Container => CONTAINER_GUIDS,
            Self::Unit => UNIT_GUIDS,
            Self::Player => PLAYER_GUIDS,
            Self::GameObject => GAMEOBJECT_GUIDS,
            Self::DynamicObject => DYNAMICOBJECT_GUIDS,
            Self::Corpse => CORPSE_GUIDS,
        }
    }

    /// The other half of the GUID field that `index` belongs to, if it belongs to one.
    pub(crate) fn guid_partner(self, index: u16) -> Option<u16> {
        self.guid_runs().iter().find_map(|run| {
            let offset = index.checked_sub(run.first)?;
            let (guid, word) = (offset / run.stride, offset % run.stride);
            (guid < run.count && word < 2).then(|| if word == 0 { index + 1 } else { index - 1 })
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateMaskValues {
    /// In ascending index order.
    fields: Vec<(u16, u32)>,
}

impl UpdateMaskValues {
    pub fn new() -> Self {
        Self {
            fields: Vec::with_capacity(48),
        }
    }

    /// The value of a field, which starts at zero.
    fn field(&mut self, index: u16) -> &mut u32 {
        let at = match self.fields.last() {
            Some(&(last, _)) if last >= index => self.find(index),
            _ => Err(self.fields.len()),
        };
        let at = at.unwrap_or_else(|at| {
            self.fields.insert(at, (index, 0));
            at
        });
        &mut self.fields[at].1
    }

    fn find(&self, index: u16) -> Result<usize, usize> {
        self.fields.binary_search_by_key(&index, |field| field.0)
    }

    pub fn set_u32(&mut self, index: u16, value: u32) -> &mut Self {
        *self.field(index) = value;
        self
    }

    pub fn set_u64(&mut self, index: u16, value: u64) -> &mut Self {
        self.set_u32(index, value as u32)
            .set_u32(index + 1, (value >> 32) as u32)
    }

    pub fn set_f32(&mut self, index: u16, value: f32) -> &mut Self {
        self.set_u32(index, value.to_bits())
    }

    /// A float the server keeps but the 1.12 client reads as an integer: vmangos
    /// `Object::BuildValuesUpdate` sends `uint32(value)` for the stat and resistance buff fields.
    pub fn set_f32_as_int(&mut self, index: u16, value: f32) -> &mut Self {
        self.set_u32(index, value as i32 as u32)
    }

    pub fn set_bytes(&mut self, index: u16, a: u8, b: u8, c: u8, d: u8) -> &mut Self {
        self.set_u32(index, u32::from_le_bytes([a, b, c, d]))
    }

    pub fn or_u32(&mut self, index: u16, bits: u32) -> &mut Self {
        *self.field(index) |= bits;
        self
    }

    pub fn get(&self, index: u16) -> Option<u32> {
        self.find(index).ok().map(|at| self.fields[at].1)
    }

    /// Keeps only the fields `before` does not hold with the same value.
    pub(crate) fn retain_changes(&mut self, before: &Self) {
        self.fields
            .retain(|&(index, value)| before.get(index) != Some(value));
    }

    /// The fields in ascending index order, the order a mask writes their values.
    pub fn iter(
        &self,
    ) -> impl DoubleEndedIterator<Item = (u16, u32)> + ExactSizeIterator + Clone + '_ {
        self.fields.iter().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// The fields whose value differs from `before`, which a values update sends: vmangos marks a
    /// field for the next update only when a write changes its value.
    pub fn changed_from(&self, before: &UpdateMaskValues) -> UpdateMaskValues {
        UpdateMaskValues {
            fields: self
                .iter()
                .filter(|&(index, value)| before.get(index) != Some(value))
                .collect(),
        }
    }
}

/// Writes the block count, the bit mask and the values of `fields`, which ascend by index.
pub(crate) fn write_mask(
    out: &mut Vec<u8>,
    fields: impl DoubleEndedIterator<Item = (u16, u32)> + Clone,
) {
    let blocks = fields
        .clone()
        .next_back()
        .map_or(0, |(last, _)| usize::from(last) / 32 + 1);
    debug_assert!(
        blocks <= usize::from(u8::MAX),
        "update field outside the descriptor"
    );
    out.push(blocks as u8);
    let mask = out.len();
    out.resize(mask + blocks * 4, 0);
    for (index, value) in fields {
        let word = mask + usize::from(index / 32) * 4;
        out[word + usize::from(index % 32 / 8)] |= 1 << (index % 8);
        out.extend_from_slice(&value.to_le_bytes());
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AuraSlot {
    pub slot: u8,
    pub spell_id: u32,
    pub flags: u8,
    pub level: u8,
    pub stacks: u8,
    /// Zero means the Aura has no charges.
    pub charges: u8,
}

impl AuraSlot {
    /// vmangos SpellAuraHolder::UpdateAuraApplication: charges times stacks, or stacks, minus one.
    fn applications(&self) -> u8 {
        let stacks = u32::from(self.stacks.max(1));
        let count = match self.charges {
            0 => stacks,
            charges => u32::from(charges) * stacks,
        };
        (count.min(u32::from(u8::MAX)) - 1) as u8
    }
}

/// Writes each slot once; callers merge an Aura's effect rows into one slot first.
pub fn write_auras(mask: &mut UpdateMaskValues, auras: &[AuraSlot]) {
    for a in auras {
        let slot = a.slot as u16;
        mask.set_u32(idx::UNIT_AURA + slot, a.spell_id);
        mask.or_u32(
            idx::UNIT_AURAFLAGS + slot / 8,
            ((a.flags & 0x0F) as u32) << ((slot % 8) * 4),
        );
        mask.or_u32(
            idx::UNIT_AURALEVELS + slot / 4,
            (a.level as u32) << ((slot % 4) * 8),
        );
        if a.applications() != 0 {
            mask.or_u32(
                idx::UNIT_AURAAPPLICATIONS + slot / 4,
                u32::from(a.applications()) << ((slot % 4) * 8),
            );
        }
    }
}

pub fn full_aura_mask(auras: &[AuraSlot]) -> UpdateMaskValues {
    let mut m = UpdateMaskValues::new();
    for s in 0..idx::AURA_SLOTS {
        m.set_u32(idx::UNIT_AURA + s, 0);
    }
    for w in 0..6u16 {
        m.set_u32(idx::UNIT_AURAFLAGS + w, 0);
    }
    for w in 0..12u16 {
        m.set_u32(idx::UNIT_AURALEVELS + w, 0);
        m.set_u32(idx::UNIT_AURAAPPLICATIONS + w, 0);
    }
    write_auras(&mut m, auras);
    m
}

pub const fn quest_log_field(slot: u16, sub: u16) -> u16 {
    idx::PLAYER_QUEST_LOG_1_1 + slot * 3 + sub
}

/// Vanilla packs four 6-bit counters below the state byte; later clients use byte counters.
pub fn pack_quest_counts(counts: &[u32], state: u8) -> u32 {
    let mut v = 0u32;
    for (i, &c) in counts.iter().take(4).enumerate() {
        v |= (c.min(63) & 0x3F) << (i as u32 * 6);
    }
    v | ((state as u32) << 24)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestLogSlot {
    pub slot: u8,
    pub quest_id: u32,
    pub counts: Vec<u32>,
    pub state: u8,
    pub timer: u32,
}

pub fn full_quest_log_mask(slots: &[QuestLogSlot]) -> UpdateMaskValues {
    let mut m = UpdateMaskValues::new();
    for s in 0..idx::QUEST_LOG_SLOTS {
        m.set_u32(quest_log_field(s, 0), 0);
        m.set_u32(quest_log_field(s, 1), 0);
        m.set_u32(quest_log_field(s, 2), 0);
    }
    for q in slots {
        let s = q.slot as u16;
        m.set_u32(quest_log_field(s, 0), q.quest_id);
        m.set_u32(quest_log_field(s, 1), pack_quest_counts(&q.counts, q.state));
        m.set_u32(quest_log_field(s, 2), q.timer);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask_bytes(fields: &UpdateMaskValues) -> Vec<u8> {
        let mut out = Vec::new();
        write_mask(&mut out, fields.iter());
        out
    }
    use wow_world_messages::vanilla::ServerMessage;

    #[test]
    fn matches_gtker_most_minimal_example() {
        let expected: &[u8] = &[
            2, 7, 0, 64, 0, 16, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 25, 0, 0, 0, 100, 0, 0, 0, 1, 1,
            1, 1,
        ];
        let mut m = UpdateMaskValues::new();
        m.set_u64(idx::OBJECT_GUID, 4);
        m.set_u32(idx::OBJECT_TYPE, 25);
        m.set_u32(idx::UNIT_HEALTH, 100);
        m.set_bytes(idx::UNIT_BYTES_0, 1, 1, 1, 1);
        assert_eq!(mask_bytes(&m).as_slice(), expected);
    }

    #[test]
    fn matches_gtker_small_example() {
        let expected: &[u8] = &[
            5, 23, 0, 64, 16, 28, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 24, 0, 0, 0, 4, 0, 0, 0, 0, 0,
            0, 0, 25, 0, 0, 0, 0, 0, 128, 63, 100, 0, 0, 0, 100, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0,
            1, 1, 1, 1, 50, 0, 0, 0, 50, 0, 0, 0,
        ];
        let mut m = UpdateMaskValues::new();
        m.set_u64(idx::OBJECT_GUID, 4);
        m.set_u32(idx::OBJECT_TYPE, 25);
        m.set_f32(idx::OBJECT_SCALE_X, 1.0);
        m.set_u32(idx::UNIT_HEALTH, 100);
        m.set_u32(idx::UNIT_MAXHEALTH, 100);
        m.set_u32(idx::UNIT_LEVEL, 1);
        m.set_u32(idx::UNIT_FACTIONTEMPLATE, 1);
        m.set_bytes(idx::UNIT_BYTES_0, 1, 1, 1, 1);
        m.set_u32(idx::UNIT_DISPLAYID, 50);
        m.set_u32(idx::UNIT_NATIVEDISPLAYID, 50);
        assert_eq!(mask_bytes(&m).as_slice(), expected);
    }

    #[test]
    fn reproduces_live_build_aura_values_slot0() {
        use wow_world_messages::vanilla::{Object, UpdateMask, UpdatePlayer, SMSG_UPDATE_OBJECT};
        use wow_world_messages::Guid;
        let (spell_id, level, flags) = (6673u32, 1u8, 0x09u8);

        let mut player = UpdatePlayer::builder()
            .set_unit_aura(spell_id as i32)
            .set_unit_auraflags(flags, 0, 0, 0)
            .set_unit_auralevels(level, 0, 0, 0)
            .set_unit_auraapplications(0, 0, 0, 0)
            .finalize();
        player.dirty_reset();
        player.set_unit_aura(spell_id as i32);
        player.set_unit_auraflags(flags, 0, 0, 0);
        player.set_unit_auralevels(level, 0, 0, 0);
        player.set_unit_auraapplications(0, 0, 0, 0);
        let mut packet = Vec::new();
        SMSG_UPDATE_OBJECT {
            has_transport: 0,
            objects: vec![Object::Values {
                guid1: Guid::new(0x42),
                mask1: UpdateMask::Player(player),
            }],
        }
        .write_unencrypted_server(&mut packet)
        .unwrap();

        let mut ours = UpdateMaskValues::new();
        write_auras(
            &mut ours,
            &[AuraSlot {
                slot: 0,
                spell_id,
                flags,
                level,
                stacks: 1,
                charges: 0,
            }],
        );
        ours.set_u32(idx::UNIT_AURAAPPLICATIONS, 0);
        let ours = mask_bytes(&ours);

        assert!(
            packet.ends_with(&ours),
            "live aura packet tail must equal our encoder's mask\n  ours:   {ours:?}\n  packet: {packet:?}"
        );
    }

    #[test]
    fn multi_slot_auras_target_distinct_indices() {
        let mut m = UpdateMaskValues::new();
        write_auras(
            &mut m,
            &[
                AuraSlot {
                    slot: 0,
                    spell_id: 6673,
                    flags: 0x09,
                    level: 1,
                    stacks: 1,
                    charges: 0,
                },
                AuraSlot {
                    slot: 1,
                    spell_id: 1459,
                    flags: 0x01,
                    level: 2,
                    stacks: 1,
                    charges: 0,
                },
            ],
        );
        assert_eq!(m.get(idx::UNIT_AURA), Some(6673));
        assert_eq!(m.get(idx::UNIT_AURA + 1), Some(1459));
        assert_eq!(m.get(idx::UNIT_AURAFLAGS), Some(0x19));
        assert_eq!(m.get(idx::UNIT_AURALEVELS), Some(0x0201));
    }

    fn applications(stacks: u8, charges: u8, slot: u8) -> Option<u32> {
        let mut mask = UpdateMaskValues::new();
        write_auras(
            &mut mask,
            &[AuraSlot {
                slot,
                spell_id: 7386,
                flags: 0x09,
                level: 60,
                stacks,
                charges,
            }],
        );
        mask.get(idx::UNIT_AURAAPPLICATIONS + u16::from(slot) / 4)
    }

    #[test]
    fn aura_applications_store_the_count_minus_one_in_the_slot_byte() {
        assert_eq!(applications(5, 0, 0), Some(4), "Sunder Armor x5");
        assert_eq!(
            applications(1, 3, 0),
            Some(2),
            "Lightning Shield, 3 charges"
        );
        assert_eq!(applications(2, 3, 0), Some(5), "charges times stacks");
        assert_eq!(
            applications(5, 0, 6),
            Some(4 << 16),
            "slot 6 is byte 2 of word 1"
        );
    }

    #[test]
    fn a_single_application_writes_no_applications_field() {
        assert_eq!(applications(1, 0, 0), None);
        assert_eq!(applications(0, 0, 0), None, "stacks 0 counts as one");
        assert_eq!(applications(1, 1, 0), None, "one charge left");
    }

    #[test]
    fn aura_applications_cap_at_255() {
        assert_eq!(applications(255, 0, 0), Some(254));
        assert_eq!(applications(20, 20, 0), Some(254));
    }

    #[test]
    fn a_values_mask_zeroes_the_applications_of_a_single_application() {
        let mask = full_aura_mask(&[AuraSlot {
            slot: 1,
            spell_id: 324,
            flags: 0x09,
            level: 8,
            stacks: 1,
            charges: 1,
        }]);
        for word in 0..12 {
            assert_eq!(mask.get(idx::UNIT_AURAAPPLICATIONS + word), Some(0));
        }
    }

    #[test]
    fn a_new_aura_changes_only_its_own_slot_fields() {
        let held = AuraSlot {
            slot: 0,
            spell_id: 6673,
            flags: 0x09,
            level: 60,
            stacks: 1,
            charges: 0,
        };
        let added = AuraSlot {
            slot: 9,
            spell_id: 687,
            flags: 0x0D,
            level: 60,
            ..held
        };
        let before = full_aura_mask(&[held]);
        let changed = full_aura_mask(&[held, added]).changed_from(&before);
        assert_eq!(
            changed.iter().collect::<Vec<_>>(),
            vec![
                (idx::UNIT_AURA + 9, 687),
                (idx::UNIT_AURAFLAGS + 1, 0x0D << 4),
                (idx::UNIT_AURALEVELS + 2, 60 << 8),
            ]
        );
        assert!(full_aura_mask(&[held]).changed_from(&before).is_empty());
    }

    #[test]
    fn empty_mask_is_one_zero_byte() {
        assert_eq!(mask_bytes(&UpdateMaskValues::new()), vec![0u8]);
    }

    #[test]
    fn quest_log_field_indices() {
        assert_eq!(quest_log_field(0, 0), 198);
        assert_eq!(quest_log_field(0, 1), 199);
        assert_eq!(quest_log_field(0, 2), 200);
        assert_eq!(quest_log_field(1, 0), 201);
        assert_eq!(quest_log_field(19, 0), 255);
        assert_eq!(quest_log_field(19, 2), 257);
    }

    #[test]
    fn quest_counts_pack_6bit_plus_state() {
        assert_eq!(
            pack_quest_counts(&[1, 2, 3, 4], 0),
            1 | (2 << 6) | (3 << 12) | (4 << 18)
        );
        assert_eq!(pack_quest_counts(&[], 1), 1 << 24);
        assert_eq!(pack_quest_counts(&[5], 1), 5 | (1 << 24));
        assert_eq!(pack_quest_counts(&[100], 0), 63);
        assert_eq!(pack_quest_counts(&[63, 63], 0), 63 | (63 << 6));
        assert_eq!(
            pack_quest_counts(&[1, 1, 1, 1, 1], 0),
            1 | (1 << 6) | (1 << 12) | (1 << 18)
        );
    }

    #[test]
    fn full_quest_log_mask_overlays_and_clears() {
        let m = full_quest_log_mask(&[QuestLogSlot {
            slot: 2,
            quest_id: 7,
            counts: vec![10],
            state: 1,
            timer: 0,
        }]);
        assert_eq!(m.get(quest_log_field(2, 0)), Some(7));
        assert_eq!(m.get(quest_log_field(2, 1)), Some(10 | (1 << 24)));
        assert_eq!(m.get(quest_log_field(0, 0)), Some(0));
        assert_eq!(m.get(quest_log_field(19, 2)), Some(0));
    }

    #[test]
    fn empty_quest_log_mask_clears_all_slots() {
        let m = full_quest_log_mask(&[]);
        for s in 0..idx::QUEST_LOG_SLOTS {
            assert_eq!(m.get(quest_log_field(s, 0)), Some(0));
            assert_eq!(m.get(quest_log_field(s, 1)), Some(0));
            assert_eq!(m.get(quest_log_field(s, 2)), Some(0));
        }
        assert_eq!(m.get(idx::OBJECT_TYPE), None);
        let bytes = mask_bytes(&m);
        let mut expected = Vec::new();
        expected.push(9u8);
        for w in [0u32, 0, 0, 0, 0, 0, 0xFFFF_FFC0, 0xFFFF_FFFF, 0x0000_0003] {
            expected.extend_from_slice(&w.to_le_bytes());
        }
        expected.extend(std::iter::repeat_n(0u8, 60 * 4));
        assert_eq!(
            bytes.len(),
            277,
            "empty quest-log mask must be 277 bytes (the clear-all-slots block)"
        );
        assert_eq!(
            bytes, expected,
            "empty quest-log mask bytes diverged from the traced crash payload"
        );
    }
}
