//! The build-5875 SMSG_UPDATE_OBJECT writer; see docs/benilla-compatibility.md#update-objects.

use super::movement_info::{bytes_to_movement_info, SIMPLE_MOVE_MASK};
use super::update_mask::{idx, write_mask, ObjectKind, UpdateMaskValues};
use super::values::write_packed_guid_u64;
use crate::world::Packet;
use anyhow::{bail, ensure, Result};
use lyracore_shared::constants::speeds;
use wow_world_messages::vanilla::Vector3d;

pub const SMSG_UPDATE_OBJECT_OPCODE: u16 = 0x00A9;

const UPDATETYPE_VALUES: u8 = 0;
const UPDATETYPE_CREATE_OBJECT: u8 = 2;
const UPDATETYPE_CREATE_OBJECT2: u8 = 3;
const UPDATETYPE_OUT_OF_RANGE_OBJECTS: u8 = 4;

const UPDATEFLAG_SELF: u8 = 0x01;
const UPDATEFLAG_TRANSPORT: u8 = 0x02;
const UPDATEFLAG_MELEE_ATTACKING: u8 = 0x04;
const UPDATEFLAG_ALL: u8 = 0x10;
const UPDATEFLAG_LIVING: u8 = 0x20;
const UPDATEFLAG_HAS_POSITION: u8 = 0x40;

pub(crate) const MOVEFLAG_SPLINE_ENABLED: u32 = 0x0040_0000;

const GAMEOBJECT_TYPE_TRANSPORT: u32 = 11;
const GAMEOBJECT_TYPE_MO_TRANSPORT: u32 = 15;

/// `New` writes CREATE_OBJECT2 for an object that has just appeared, `Known` CREATE_OBJECT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateFreshness {
    New,
    Known,
}

/// A spline a unit is part way along as it is created.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SplineBlock {
    pub leg: Option<super::movement::CreaturePathMode>,
    pub time_passed_ms: u32,
    pub duration_ms: u32,
    pub id: u32,
    pub nodes: Vec<Vector3d>,
    pub final_node: Vector3d,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CreateMovement {
    /// A unit: its MovementInfo from the flag word through the fall time and its tails.
    Living {
        is_self: bool,
        melee_victim: Option<u64>,
        movement_info: Vec<u8>,
        ground_speeds: [f32; 2],
        spline: Option<SplineBlock>,
    },
    /// A placed object; a Transport adds its path progress.
    Position {
        position: Vector3d,
        orientation: f32,
        transport_progress_ms: Option<u32>,
    },
    /// An item, which has no position.
    None,
}

impl CreateMovement {
    pub(crate) fn living(
        is_self: bool,
        flags: u32,
        timestamp: u32,
        position: Vector3d,
        orientation: f32,
        ground_speeds: [f32; 2],
        spline: Option<SplineBlock>,
    ) -> Self {
        let mut movement_info = Vec::with_capacity(28);
        for word in [
            flags,
            timestamp,
            position.x.to_bits(),
            position.y.to_bits(),
            position.z.to_bits(),
            orientation.to_bits(),
            0,
        ] {
            movement_info.extend_from_slice(&word.to_le_bytes());
        }
        Self::Living {
            is_self,
            melee_victim: None,
            movement_info,
            ground_speeds,
            spline,
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Living {
                is_self,
                melee_victim,
                movement_info,
                ground_speeds,
                spline,
            } => {
                // vmangos also flags a unit HAS_POSITION; the client reads LIVING first.
                let self_flag = if *is_self { UPDATEFLAG_SELF } else { 0 };
                let attacking = if melee_victim.is_some() {
                    UPDATEFLAG_MELEE_ATTACKING
                } else {
                    0
                };
                out.push(
                    UPDATEFLAG_HAS_POSITION
                        | UPDATEFLAG_LIVING
                        | UPDATEFLAG_ALL
                        | self_flag
                        | attacking,
                );
                out.extend_from_slice(movement_info);
                for speed in [
                    ground_speeds[0],
                    ground_speeds[1],
                    speeds::RUN_BACK,
                    speeds::SWIM,
                    speeds::SWIM_BACK,
                    speeds::TURN_RATE,
                ] {
                    out.extend_from_slice(&speed.to_le_bytes());
                }
                if let Some(spline) = spline {
                    let mode = spline.leg.unwrap_or(super::movement::CreaturePathMode {
                        run: true,
                        flying: true,
                        facing: None,
                    });
                    let flags = (u32::from(mode.run) << 8)
                        | (u32::from(mode.flying) << 9)
                        | (u32::from(mode.facing.is_some()) << 18);
                    out.extend_from_slice(&flags.to_le_bytes());
                    if let Some(angle) = mode.facing {
                        out.extend_from_slice(&angle.to_le_bytes());
                    }
                    for word in [
                        spline.time_passed_ms,
                        spline.duration_ms,
                        spline.id,
                        spline.nodes.len() as u32,
                    ] {
                        out.extend_from_slice(&word.to_le_bytes());
                    }
                    for node in spline.nodes.iter().chain([&spline.final_node]) {
                        write_vector(out, node);
                    }
                }
                out.extend_from_slice(&1u32.to_le_bytes());
                if let Some(victim) = melee_victim {
                    write_packed_guid_u64(out, *victim);
                }
            }
            Self::Position {
                position,
                orientation,
                transport_progress_ms,
            } => {
                let transport_flag = if transport_progress_ms.is_some() {
                    UPDATEFLAG_TRANSPORT
                } else {
                    0
                };
                out.push(UPDATEFLAG_HAS_POSITION | UPDATEFLAG_ALL | transport_flag);
                write_vector(out, position);
                out.extend_from_slice(&orientation.to_le_bytes());
                out.extend_from_slice(&1u32.to_le_bytes());
                if let Some(progress) = transport_progress_ms {
                    out.extend_from_slice(&progress.to_le_bytes());
                }
            }
            Self::None => {
                out.push(UPDATEFLAG_ALL);
                out.extend_from_slice(&1u32.to_le_bytes());
            }
        }
    }
}

fn write_vector(out: &mut Vec<u8>, vector: &Vector3d) {
    for value in [vector.x, vector.y, vector.z] {
        out.extend_from_slice(&value.to_le_bytes());
    }
}

/// One object's CREATE block: its type, movement and descriptor fields.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectCreate {
    guid: u64,
    kind: ObjectKind,
    freshness: CreateFreshness,
    movement: CreateMovement,
    fields: UpdateMaskValues,
}

impl ObjectCreate {
    pub(crate) fn new(
        guid: u64,
        kind: ObjectKind,
        freshness: CreateFreshness,
        movement: CreateMovement,
        mut fields: UpdateMaskValues,
    ) -> Self {
        fields.set_u64(idx::OBJECT_GUID, guid);
        fields.set_u32(idx::OBJECT_TYPE, kind.type_mask());
        Self {
            guid,
            kind,
            freshness,
            movement,
            fields,
        }
    }

    pub fn guid(&self) -> u64 {
        self.guid
    }

    /// The descriptor word before the CREATE mask omits zero values.
    pub fn field_value(&self, index: u16) -> u32 {
        self.fields.get(index).unwrap_or_default()
    }

    pub fn set_melee_victim(&mut self, victim: u64) {
        if let CreateMovement::Living { melee_victim, .. } = &mut self.movement {
            *melee_victim = (victim != 0).then_some(victim);
        }
    }

    pub fn set_freshness(&mut self, freshness: CreateFreshness) {
        self.freshness = freshness;
    }

    pub(crate) fn fields_mut(&mut self) -> &mut UpdateMaskValues {
        &mut self.fields
    }

    /// Replaces a unit's initial movement with a Passenger's build-5875 MovementInfo.
    pub fn set_passenger_movement(&mut self, movement: &[u8]) -> Result<()> {
        bytes_to_movement_info(movement)?;
        let CreateMovement::Living {
            movement_info,
            spline,
            ..
        } = &mut self.movement
        else {
            bail!("expected a living CREATE");
        };
        let flags = u32::from_le_bytes(movement_info[..4].try_into()?);
        let deck_leg = spline.as_ref().is_some_and(|s| s.leg.is_some());
        ensure!(
            flags & !SIMPLE_MOVE_MASK == 0 || deck_leg,
            "initial CREATE already has conditional movement"
        );
        *movement_info = movement.to_vec();
        if deck_leg {
            let passenger = u32::from_le_bytes(movement[..4].try_into()?);
            movement_info[..4]
                .copy_from_slice(&((passenger & !SIMPLE_MOVE_MASK) | flags).to_le_bytes());
        }
        Ok(())
    }

    pub fn packet(&self) -> Packet {
        UpdateObject::new().create(self).packet()
    }

    /// The vmangos `_SetCreateBits` rule; see docs/benilla-compatibility.md#update-objects.
    fn sends(&self, index: u16, value: u32) -> bool {
        value != 0
            || self
                .kind
                .guid_partner(index)
                .and_then(|partner| self.fields.get(partner))
                .is_some_and(|partner| partner != 0)
            || index == idx::GAMEOBJECT_DYN_FLAGS && self.forces_dynamic_flags()
    }

    fn forces_dynamic_flags(&self) -> bool {
        self.kind == ObjectKind::GameObject
            && !matches!(
                self.fields.get(idx::GAMEOBJECT_TYPE_ID),
                Some(GAMEOBJECT_TYPE_TRANSPORT | GAMEOBJECT_TYPE_MO_TRANSPORT)
            )
    }

    /// The fields the CREATE block writes, in ascending index order.
    pub fn sent_fields(&self) -> Vec<(u16, u32)> {
        let fields = self.fields.iter();
        let mut sent = Vec::with_capacity(fields.len() + 1);
        sent.extend(
            fields
                .filter(|&(index, value)| self.sends(index, value))
                .map(|(index, value)| {
                    // Object::BuildValuesUpdate clamps casting speed after selecting the mask.
                    if index == idx::UNIT_MOD_CAST_SPEED
                        && matches!(self.kind, ObjectKind::Unit | ObjectKind::Player)
                        && f32::from_bits(value) < 0.001
                    {
                        (index, 0)
                    } else {
                        (index, value)
                    }
                }),
        );
        if self.forces_dynamic_flags() {
            if let Err(at) = sent.binary_search_by_key(&idx::GAMEOBJECT_DYN_FLAGS, |&(i, _)| i) {
                sent.insert(at, (idx::GAMEOBJECT_DYN_FLAGS, 0));
            }
        }
        sent
    }

    fn write_block(&self, out: &mut Vec<u8>) {
        out.push(match self.freshness {
            CreateFreshness::New => UPDATETYPE_CREATE_OBJECT2,
            CreateFreshness::Known => UPDATETYPE_CREATE_OBJECT,
        });
        write_packed_guid_u64(out, self.guid);
        out.push(self.kind.type_id());
        self.movement.write(out);
        write_mask(out, self.sent_fields().into_iter());
    }

    fn has_transport(&self) -> bool {
        matches!(
            self.movement,
            CreateMovement::Position {
                transport_progress_ms: Some(_),
                ..
            }
        )
    }
}

/// Where a unit is, which a held CREATE does not know.
pub struct HeldPlace {
    pub flags: u32,
    pub timestamp: u32,
    pub pose: [f32; 4],
    pub spline: Option<super::entity::CreateSpline>,
}

/// A finished CREATE without the place of its unit, or the whole CREATE of another object.
pub struct HeldCreate {
    guid: u64,
    speeds: [f32; 2],
    kind: u8,
    unit: bool,
    always_known: bool,
    /// A unit's field mask and values, or the whole body.
    rest: Box<[u8]>,
}

impl ObjectCreate {
    pub fn held(&self, always_known: bool) -> HeldCreate {
        let (unit, speeds, rest) = match &self.movement {
            CreateMovement::Living { ground_speeds, .. } => {
                let mut rest = Vec::new();
                write_mask(&mut rest, self.sent_fields().into_iter());
                (true, *ground_speeds, rest)
            }
            _ => (false, [0.0; 2], self.packet().body),
        };
        HeldCreate {
            guid: self.guid,
            speeds,
            kind: self.kind.type_id(),
            unit,
            always_known,
            rest: rest.into(),
        }
    }
}

impl HeldCreate {
    pub fn is_unit(&self) -> bool {
        self.unit
    }

    pub fn bytes(&self) -> usize {
        self.rest.len()
    }

    pub fn packet(&self, freshness: CreateFreshness, place: Option<HeldPlace>) -> Option<Packet> {
        let block = match freshness {
            CreateFreshness::New if !self.always_known => UPDATETYPE_CREATE_OBJECT2,
            _ => UPDATETYPE_CREATE_OBJECT,
        };
        let Some(place) = place else {
            let mut body = self.rest.to_vec();
            body[5] = block;
            return Some(Packet {
                opcode: SMSG_UPDATE_OBJECT_OPCODE,
                body,
            });
        };
        let spline = match &place.spline {
            Some(spline) => Some(super::entity::spline_block(spline).ok()?),
            None => None,
        };
        let path = spline.as_ref().map_or(0, |s| 24 + 12 * (s.nodes.len() + 1));
        let mut body = Vec::with_capacity(5 + 11 + 57 + path + self.rest.len());
        body.extend_from_slice(&[1, 0, 0, 0, 0, block]);
        write_packed_guid_u64(&mut body, self.guid);
        body.push(self.kind);
        let spline_flag = if spline.is_some() {
            MOVEFLAG_SPLINE_ENABLED
        } else {
            0
        };
        let flags = place.flags
            & (SIMPLE_MOVE_MASK
                | lyracore_shared::movement_flags::FLYING
                | lyracore_shared::movement_flags::MOVED)
            | spline_flag;
        let [x, y, z, orientation] = place.pose;
        CreateMovement::living(
            false,
            flags,
            place.timestamp,
            Vector3d { x, y, z },
            orientation,
            self.speeds,
            spline,
        )
        .write(&mut body);
        body.extend_from_slice(&self.rest);
        Some(Packet {
            opcode: SMSG_UPDATE_OBJECT_OPCODE,
            body,
        })
    }
}

/// An SMSG_UPDATE_OBJECT body under construction, one block after another.
#[derive(Debug)]
pub struct UpdateObject {
    body: Vec<u8>,
    blocks: u32,
}

impl Default for UpdateObject {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateObject {
    pub fn new() -> Self {
        // A whole CREATE block fits without growing.
        let mut body = Vec::with_capacity(512);
        body.resize(5, 0);
        Self { body, blocks: 0 }
    }

    pub fn create(mut self, create: &ObjectCreate) -> Self {
        if create.has_transport() {
            self.body[4] = 1;
        }
        create.write_block(&mut self.body);
        self.blocks += 1;
        self
    }

    pub fn out_of_range(self, guid: u64) -> Self {
        self.out_of_range_guids(&[guid])
    }

    pub fn remove_transports(mut self, guids: &[u64]) -> Self {
        if !guids.is_empty() {
            self.body[4] = 1;
        }
        self.out_of_range_guids(guids)
    }

    pub fn out_of_range_guids(mut self, guids: &[u64]) -> Self {
        if guids.is_empty() {
            return self;
        }
        self.body.push(UPDATETYPE_OUT_OF_RANGE_OBJECTS);
        self.body
            .extend_from_slice(&(guids.len() as u32).to_le_bytes());
        for &guid in guids {
            write_packed_guid_u64(&mut self.body, guid);
        }
        self.blocks += 1;
        self
    }

    pub fn values(mut self, guid: u64, fields: &UpdateMaskValues) -> Self {
        self.push_values(guid, fields);
        self
    }

    /// Partial VALUES must not carry OBJECT_FIELD_TYPE; build 5875 crashes at null+0x110.
    pub fn push_values(&mut self, guid: u64, fields: &UpdateMaskValues) {
        debug_assert!(
            fields.get(idx::OBJECT_TYPE).is_none(),
            "VALUES must not set OBJECT_FIELD_TYPE"
        );
        self.body.push(UPDATETYPE_VALUES);
        write_packed_guid_u64(&mut self.body, guid);
        write_mask(&mut self.body, fields.iter());
        self.blocks += 1;
    }

    pub fn packet(mut self) -> Packet {
        self.body[..4].copy_from_slice(&self.blocks.to_le_bytes());
        Packet {
            opcode: SMSG_UPDATE_OBJECT_OPCODE,
            body: self.body,
        }
    }
}

#[cfg(test)]
mod tests;
