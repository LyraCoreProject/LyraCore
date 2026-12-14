use super::update_mask::{idx, ObjectKind, UpdateMaskValues};
use super::update_object::{CreateFreshness, CreateMovement, ObjectCreate};
use anyhow::{anyhow, Result};
use wow_world_messages::vanilla::{MSG_CORPSE_QUERY_Server, Map, Vector3d};

#[derive(Clone, Debug, Default)]
pub struct CorpseView {
    pub guid: u64,
    pub owner_guid: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub display_id: u32,
    pub bytes_1: u32,
    pub bytes_2: u32,
    pub is_bones: bool,
    pub insignia: bool,
    pub guild_id: u32,
    pub hide_helm: bool,
    pub hide_cloak: bool,
    /// CORPSE_FIELD_ITEM values, one per equipment slot; zero leaves a slot empty.
    pub worn_items: Vec<u32>,
}

const CORPSE_FLAG_BONES: u32 = 0x01;
const CORPSE_FLAG_UNK2: u32 = 0x04;
const CORPSE_FLAG_HIDE_HELM: u32 = 0x08;
const CORPSE_FLAG_HIDE_CLOAK: u32 = 0x10;
const EQUIPMENT_SLOTS: usize = 19;

pub fn build_corpse_query_response(
    loc: Option<(u32, [f32; 3], u32)>,
) -> Result<MSG_CORPSE_QUERY_Server> {
    match loc {
        None => Ok(MSG_CORPSE_QUERY_Server::NotFound),
        Some((map_id, [x, y, z], corpse_map_id)) => {
            let map = Map::try_from(map_id).map_err(|_| anyhow!("invalid marker map {map_id}"))?;
            Ok(MSG_CORPSE_QUERY_Server::Found {
                corpse_map: Map::try_from(corpse_map_id)
                    .map_err(|_| anyhow!("invalid corpse map {corpse_map_id}"))?,
                map,
                position: Vector3d { x, y, z },
            })
        }
    }
}

pub fn build_corpse_create_object(corpse: &CorpseView) -> ObjectCreate {
    // A zero display id makes build 5875 dereference a null corpse model.
    let display_id = if corpse.display_id == 0 {
        49
    } else {
        corpse.display_id
    };
    let mut flags = CORPSE_FLAG_UNK2;
    if corpse.is_bones {
        flags |= CORPSE_FLAG_BONES;
    } else if corpse.insignia {
        flags |= 0x20; // CORPSE_FLAG_LOOTABLE
    }
    if corpse.hide_helm {
        flags |= CORPSE_FLAG_HIDE_HELM;
    }
    if corpse.hide_cloak {
        flags |= CORPSE_FLAG_HIDE_CLOAK;
    }
    let mut fields = UpdateMaskValues::new();
    if corpse.is_bones && corpse.insignia {
        fields.set_u32(idx::CORPSE_DYNAMIC_FLAGS, 1);
    }
    fields
        .set_f32(idx::OBJECT_SCALE_X, 1.0)
        .set_u64(idx::CORPSE_OWNER, corpse.owner_guid)
        .set_u32(idx::CORPSE_DISPLAY_ID, display_id)
        .set_f32(idx::CORPSE_POS_X, corpse.x)
        .set_f32(idx::CORPSE_POS_Y, corpse.y)
        .set_f32(idx::CORPSE_POS_Z, corpse.z)
        .set_f32(idx::CORPSE_FACING, corpse.orientation)
        .set_u32(idx::CORPSE_BYTES_1, corpse.bytes_1)
        .set_u32(idx::CORPSE_BYTES_2, corpse.bytes_2)
        .set_u32(idx::CORPSE_FLAGS, flags)
        .set_u32(idx::CORPSE_GUILD, corpse.guild_id);
    for (offset, &item) in (0..).zip(corpse.worn_items.iter().take(EQUIPMENT_SLOTS)) {
        fields.set_u32(idx::CORPSE_ITEM + offset, item);
    }
    ObjectCreate::new(
        corpse.guid,
        ObjectKind::Corpse,
        CreateFreshness::New,
        CreateMovement::Position {
            position: Vector3d {
                x: corpse.x,
                y: corpse.y,
                z: corpse.z,
            },
            orientation: corpse.orientation,
            transport_progress_ms: None,
        },
        fields,
    )
}

// Build 5875 has separate sickness and reclaim-delay bytes after the sized caster name.
pub fn build_resurrect_request_raw(caster_guid: u64, caster_name: &str) -> (u16, Vec<u8>) {
    let mut body = caster_guid.to_le_bytes().to_vec();
    body.extend_from_slice(&((caster_name.len() + 1) as u32).to_le_bytes());
    body.extend_from_slice(caster_name.as_bytes());
    body.extend_from_slice(&[0, 0, 0]);
    (0x015b, body)
}

// Build 5875 sends milliseconds, unlike the generated Seconds field.
pub fn build_corpse_reclaim_delay_raw(delay: std::time::Duration) -> (u16, Vec<u8>) {
    let millis = delay.as_millis().min(u128::from(u32::MAX)) as u32;
    (0x0269, millis.to_le_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::test_fixtures::{sent, SentUpdate};

    #[test]
    fn battleground_body_offers_insignia_then_bones_offer_loot() {
        let body = CorpseView {
            guid: lyracore_shared::guid::compose(lyracore_shared::guid::CORPSE, 1),
            insignia: true,
            ..Default::default()
        };
        assert_eq!(created(&body).field(idx::CORPSE_FLAGS), Some(0x24));
        assert_eq!(created(&body).field(idx::CORPSE_DYNAMIC_FLAGS), None);
        let bones = CorpseView {
            is_bones: true,
            ..body
        };
        assert_eq!(created(&bones).field(idx::CORPSE_FLAGS), Some(5));
        assert_eq!(created(&bones).field(idx::CORPSE_DYNAMIC_FLAGS), Some(1));
        let empty = CorpseView {
            insignia: false,
            ..bones
        };
        assert_eq!(created(&empty).field(idx::CORPSE_DYNAMIC_FLAGS), None);
    }

    fn created(corpse: &CorpseView) -> SentUpdate {
        sent(&build_corpse_create_object(corpse).packet())
    }

    #[test]
    fn reclaim_delay_is_milliseconds() {
        assert_eq!(
            build_corpse_reclaim_delay_raw(std::time::Duration::from_secs(30)),
            (0x0269, vec![0x30, 0x75, 0, 0])
        );
    }

    #[test]
    fn corpse_create_is_a_corpse_object_with_race_in_bytes1() {
        let bytes_1 = (1u32 << 8) | (1u32 << 16) | (5u32 << 24);
        let create = created(&CorpseView {
            guid: lyracore_shared::guid::compose(lyracore_shared::guid::CORPSE, 1),
            owner_guid: 1,
            x: -8949.0,
            y: -132.0,
            z: 83.0,
            orientation: 0.0,
            display_id: 49,
            bytes_1,
            bytes_2: 0,
            is_bones: false,
            ..Default::default()
        });
        assert_eq!(create.update_type, 3, "CREATE_OBJECT2");
        assert_eq!(create.object_type, Some(7), "must be a CORPSE object");
        assert_eq!(
            create.field(idx::OBJECT_TYPE),
            Some(0x81),
            "OBJECT | CORPSE"
        );
        assert_eq!(
            create.field(idx::CORPSE_BYTES_1),
            Some(bytes_1),
            "corpse BYTES_1 must carry race in byte 1 (not the player_bytes layout)"
        );
    }

    #[test]
    fn corpse_create_object_flags_a_body_and_its_bones_apart() {
        let live = CorpseView {
            guid: 1,
            owner_guid: 1,
            display_id: 49,
            is_bones: false,
            ..Default::default()
        };
        assert_eq!(
            created(&live).field(idx::CORPSE_FLAGS),
            Some(0x04),
            "a live body must carry CORPSE_FLAG_UNK2 (0x04)"
        );
        let bones = CorpseView {
            is_bones: true,
            ..live
        };
        assert_eq!(
            created(&bones).field(idx::CORPSE_FLAGS),
            Some(0x05),
            "vmangos Map::RemoveCorpses gives bones CORPSE_FLAG_UNK2 | CORPSE_FLAG_BONES"
        );
    }

    #[test]
    fn corpse_create_carries_guild_hidden_gear_flags_and_worn_items() {
        let mut worn_items = vec![0; 19];
        worn_items[0] = 1_234 | (1 << 24);
        worn_items[18] = 0x0A0B_0C0D;
        let create = created(&CorpseView {
            guid: 1,
            owner_guid: 1,
            display_id: 49,
            guild_id: 7,
            hide_helm: true,
            hide_cloak: true,
            worn_items,
            ..Default::default()
        });
        assert_eq!(create.field(idx::CORPSE_GUILD), Some(7));
        assert_eq!(
            create.field(idx::CORPSE_FLAGS),
            Some(0x04 | 0x08 | 0x10),
            "CORPSE_FLAG_UNK2 | CORPSE_FLAG_HIDE_HELM | CORPSE_FLAG_HIDE_CLOAK"
        );
        assert_eq!(create.field(idx::CORPSE_ITEM), Some(1_234 | (1 << 24)));
        assert_eq!(
            create.field(idx::CORPSE_ITEM + 18),
            Some(0x0A0B_0C0D),
            "CORPSE_FIELD_ITEM + 18 must reach the CREATE"
        );
    }

    #[test]
    fn corpse_create_leaves_guild_and_items_out_when_empty() {
        let create = created(&CorpseView {
            guid: 1,
            owner_guid: 1,
            display_id: 49,
            worn_items: vec![0; 19],
            ..Default::default()
        });
        assert_eq!(create.field(idx::CORPSE_GUILD), None);
        assert!((0..19).all(|slot| create.field(idx::CORPSE_ITEM + slot).is_none()));
        assert_eq!(create.field(idx::CORPSE_FLAGS), Some(0x04));
    }

    #[test]
    fn corpse_query_distinguishes_the_entrance_from_the_corpse_map() {
        match build_corpse_query_response(Some((0, [-8949.0, -132.0, 83.0], 36))).unwrap() {
            MSG_CORPSE_QUERY_Server::Found {
                map,
                position,
                corpse_map,
            } => {
                assert_eq!(map, Map::try_from(0_u32).unwrap());
                assert_eq!(corpse_map, Map::try_from(36_u32).unwrap());
                assert_eq!(position.x, -8949.0);
            }
            other => panic!("expected Found, got {other:?}"),
        }
        assert!(matches!(
            build_corpse_query_response(None).unwrap(),
            MSG_CORPSE_QUERY_Server::NotFound
        ));
    }

    #[test]
    fn resurrect_request_names_the_caster_without_sickness_or_delay() {
        let (opcode, body) = build_resurrect_request_raw(42, "Priestly");
        assert_eq!(opcode, 0x015b);
        assert_eq!(
            body,
            [
                42, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, b'P', b'r', b'i', b'e', b's', b't', b'l',
                b'y', 0, 0, 0
            ]
        );
    }

    #[test]
    fn corpse_create_object_falls_back_to_display_49_when_zero() {
        let corpse = CorpseView {
            guid: 1,
            owner_guid: 1,
            display_id: 0,
            ..Default::default()
        };
        assert_eq!(
            created(&corpse).field(idx::CORPSE_DISPLAY_ID),
            Some(49),
            "display_id 0 must fall back to 49"
        );
        let real = CorpseView {
            display_id: 304,
            ..corpse
        };
        assert_eq!(created(&real).field(idx::CORPSE_DISPLAY_ID), Some(304));
    }
}
