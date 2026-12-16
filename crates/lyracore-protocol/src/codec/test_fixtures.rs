use crate::codec::item::ItemInstanceView;
use crate::codec::values::SheetStatsValues;
use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;
use wow_world_messages::vanilla::SMSG_SET_PROFICIENCY;

pub(super) fn ranged_sheet_stats(
    ranged_attack_power: i32,
    ranged_dmg_min: u32,
    ranged_dmg_max: u32,
) -> SheetStatsValues {
    SheetStatsValues {
        strength: 20,
        agility: 20,
        stamina: 20,
        intellect: 20,
        spirit: 20,
        penalties: [0; 5],
        offhand: [0.0; 2],
        str_bonus: 0,
        agi_bonus: 0,
        sta_bonus: 0,
        int_bonus: 0,
        spi_bonus: 0,
        attack_power: 50,
        ap_modifiers: 0,
        ranged_ap_modifiers: 0,
        ap_multiplier: 0.0,
        ranged_ap_multiplier: 0.0,
        dmg_min: 11.0,
        dmg_max: 13.0,
        ranged_attack_power,
        ranged_dmg_min: ranged_dmg_min as f32,
        ranged_dmg_max: ranged_dmg_max as f32,
        crit_pct: 5.0,
        ranged_crit_pct: 5.0,
        track_creatures: 0,
        track_resources: 0,
        block_pct: 0.0,
        dodge_pct: 0.0,
        parry_pct: 0.0,
        ranged_attack_time_ms: 0,
    }
}

pub(super) fn worn_item(slot: u8, guid: u64, entry: u32, enchantment: u32) -> ItemInstanceView {
    ItemInstanceView {
        guid,
        entry,
        slot,
        enchantment,
        ..Default::default()
    }
}

pub(super) fn proficiency(msg: &ServerOpcodeMessage) -> &SMSG_SET_PROFICIENCY {
    match msg {
        ServerOpcodeMessage::SMSG_SET_PROFICIENCY(p) => p,
        other => panic!("expected SMSG_SET_PROFICIENCY, got {other}"),
    }
}

/// A one-block SMSG_UPDATE_OBJECT read back from its build-5875 bytes.
#[derive(Debug)]
pub(crate) struct SentUpdate {
    pub has_transport: u8,
    pub update_type: u8,
    pub guid: u64,
    pub object_type: Option<u8>,
    pub update_flags: u8,
    pub living: Option<SentLiving>,
    pub transport_progress_ms: Option<u32>,
    pub fields: std::collections::BTreeMap<u16, u32>,
}

impl SentUpdate {
    pub fn field(&self, index: u16) -> Option<u32> {
        self.fields.get(&index).copied()
    }

    pub fn float(&self, index: u16) -> Option<f32> {
        self.field(index).map(f32::from_bits)
    }
}

#[derive(Debug)]
pub(crate) struct SentLiving {
    pub movement_info: Vec<u8>,
    pub position: [f32; 3],
    /// Walk, run, run back, swim, swim back and turn rate.
    pub speeds: [f32; 6],
    pub spline: Option<SentSpline>,
}

#[derive(Debug)]
pub(crate) struct SentSpline {
    pub flags: u32,
    pub facing: Option<f32>,
    pub time_passed_ms: u32,
    pub duration_ms: u32,
    pub id: u32,
    pub nodes: Vec<[f32; 3]>,
    pub final_node: [f32; 3],
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes(&mut self, n: usize) -> &[u8] {
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        head
    }
    fn u8(&mut self) -> u8 {
        self.bytes(1)[0]
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.bytes(4).try_into().unwrap())
    }
    fn f32(&mut self) -> f32 {
        f32::from_bits(self.u32())
    }
    fn vector(&mut self) -> [f32; 3] {
        [self.f32(), self.f32(), self.f32()]
    }
    fn packed_guid(&mut self) -> u64 {
        let mask = self.u8();
        (0..8)
            .filter(|byte| mask & (1 << byte) != 0)
            .fold(0, |guid, byte| guid | u64::from(self.u8()) << (8 * byte))
    }
}

/// Reads the only block of an SMSG_UPDATE_OBJECT body, panicking on anything else.
pub(crate) fn sent(packet: &crate::world::Packet) -> SentUpdate {
    assert_eq!(packet.opcode, 0x00A9, "SMSG_UPDATE_OBJECT");
    let mut r = Reader(&packet.body);
    assert_eq!(r.u32(), 1, "one block");
    let has_transport = r.u8();
    let update_type = r.u8();
    let guid = r.packed_guid();
    let (mut object_type, mut update_flags, mut living, mut transport_progress_ms) =
        (None, 0, None, None);
    if update_type != 0 {
        assert!(matches!(update_type, 2 | 3), "CREATE update type");
        object_type = Some(r.u8());
        update_flags = r.u8();
        if update_flags & 0x20 != 0 {
            let start = r.0;
            let flags = r.u32();
            r.u32();
            let position = r.vector();
            r.f32();
            if flags & 0x0200_0000 != 0 {
                r.bytes(8 + 16);
            }
            if flags & 0x0020_0000 != 0 {
                r.u32();
            }
            r.u32();
            if flags & 0x2000 != 0 {
                r.bytes(16);
            }
            if flags & 0x0400_0000 != 0 {
                r.u32();
            }
            let movement_info = start[..start.len() - r.0.len()].to_vec();
            let speeds = std::array::from_fn(|_| r.f32());
            let spline = (flags & 0x0040_0000 != 0).then(|| {
                let flags = r.u32();
                assert_eq!(flags & 0x0003_0000, 0, "no final point or target");
                let facing = (flags & 0x0004_0000 != 0).then(|| r.f32());
                let (time_passed_ms, duration_ms, id) = (r.u32(), r.u32(), r.u32());
                let count = r.u32() as usize;
                SentSpline {
                    flags,
                    facing,
                    time_passed_ms,
                    duration_ms,
                    id,
                    nodes: (0..count).map(|_| r.vector()).collect(),
                    final_node: r.vector(),
                }
            });
            living = Some(SentLiving {
                movement_info,
                position,
                speeds,
                spline,
            });
        } else if update_flags & 0x40 != 0 {
            r.bytes(16);
        }
        assert_eq!(update_flags & 0x0C, 0, "no HIGH_GUID or MELEE_ATTACKING");
        if update_flags & 0x10 != 0 {
            assert_eq!(r.u32(), 1, "UPDATEFLAG_ALL word");
        }
        if update_flags & 0x02 != 0 {
            transport_progress_ms = Some(r.u32());
        }
    }
    let blocks = usize::from(r.u8());
    let mask: Vec<u32> = (0..blocks).map(|_| r.u32()).collect();
    let mut fields = std::collections::BTreeMap::new();
    for (block, word) in (0u16..).zip(&mask) {
        for bit in 0..32 {
            if word & (1 << bit) != 0 {
                fields.insert(block * 32 + bit, r.u32());
            }
        }
    }
    assert!(r.0.is_empty(), "trailing update bytes");
    if let Some(last) = mask.last() {
        assert_ne!(*last, 0, "the mask ends at its last field");
    }
    SentUpdate {
        has_transport,
        update_type,
        guid,
        object_type,
        update_flags,
        living,
        transport_progress_ms,
        fields,
    }
}

pub(crate) fn sent_raw((opcode, body): &(u16, Vec<u8>)) -> SentUpdate {
    sent(&crate::world::Packet {
        opcode: *opcode,
        body: body.clone(),
    })
}
