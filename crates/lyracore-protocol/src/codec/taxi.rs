use wow_world_messages::vanilla::{
    ActivateTaxiReply, SMSG_ACTIVATETAXIREPLY, SMSG_SHOWTAXINODES, SMSG_TAXINODE_STATUS,
};
use wow_world_messages::Guid;

pub const TAXI_MASK_WORDS: usize =
    lyracore_shared::constants::taxi_protocol::NODE_MASK_WORDS as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaxiNodeStatusView {
    pub npc_guid: u64,
    pub known: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaxiMapView {
    pub npc_guid: u64,
    pub source_client_node_id: u32,
    pub available_client_node_ids: Vec<u32>,
}

pub fn activate_taxi_reply(result_code: u8) -> ActivateTaxiReply {
    use lyracore_shared::constants::taxi_protocol as result;
    match result_code {
        result::ACTIVATE_OK => ActivateTaxiReply::Ok,
        result::ACTIVATE_NO_SUCH_PATH => ActivateTaxiReply::NoSuchPath,
        result::ACTIVATE_NOT_ENOUGH_MONEY => ActivateTaxiReply::NotEnoughMoney,
        result::ACTIVATE_TOO_FAR_AWAY => ActivateTaxiReply::TooFarAway,
        result::ACTIVATE_PLAYER_BUSY => ActivateTaxiReply::PlayerBusy,
        result::ACTIVATE_PLAYER_ALREADY_MOUNTED => ActivateTaxiReply::PlayerAlreadyMounted,
        result::ACTIVATE_PLAYER_SHAPE_SHIFTED => ActivateTaxiReply::PlayerShapeShifted,
        _ => ActivateTaxiReply::UnspecifiedServerError,
    }
}

pub fn build_activate_taxi_reply(result_code: u8) -> SMSG_ACTIVATETAXIREPLY {
    SMSG_ACTIVATETAXIREPLY {
        reply: activate_taxi_reply(result_code),
    }
}

/// Node ids are one-based; the wire holds eight little-endian u32 words.
pub fn build_taxi_mask(ids: impl IntoIterator<Item = u32>) -> [u32; TAXI_MASK_WORDS] {
    let mut words = [0u32; TAXI_MASK_WORDS];
    for id in ids {
        if !(lyracore_shared::constants::taxi_protocol::CLIENT_NODE_ID_MIN
            ..=lyracore_shared::constants::taxi_protocol::CLIENT_NODE_ID_MAX)
            .contains(&id)
        {
            continue;
        }
        let bit = id - 1;
        words[(bit / 32) as usize] |= 1u32 << (bit % 32);
    }
    words
}

pub fn build_taxi_node_status(view: TaxiNodeStatusView) -> SMSG_TAXINODE_STATUS {
    SMSG_TAXINODE_STATUS {
        guid: Guid::new(view.npc_guid),
        taxi_mask_node_known: view.known,
    }
}

pub fn build_show_taxi_nodes(view: &TaxiMapView) -> SMSG_SHOWTAXINODES {
    SMSG_SHOWTAXINODES {
        unknown1: 1,
        guid: Guid::new(view.npc_guid),
        nearest_node: view.source_client_node_id,
        nodes: build_taxi_mask(view.available_client_node_ids.iter().copied()).to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_based_node_ids_cross_word_boundaries_correctly() {
        let mask = build_taxi_mask([0, 1, 32, 33, 255, 256, 257]);
        assert_eq!(mask.len(), 8);
        assert_eq!(mask[0], 0x8000_0001);
        assert_eq!(mask[1], 0x0000_0001);
        assert_eq!(mask[6], 0);
        assert_eq!(mask[7], 0xC000_0000);
    }

    #[test]
    fn show_nodes_is_always_the_vanilla_eight_word_mask() {
        let message = build_show_taxi_nodes(&TaxiMapView {
            npc_guid: 99,
            source_client_node_id: 255,
            available_client_node_ids: vec![255, 256],
        });
        assert_eq!(message.unknown1, 1);
        assert_eq!(message.nearest_node, 255);
        assert_eq!(message.nodes.len(), 8);
        assert_eq!(message.nodes[7], 0xC000_0000);
    }

    #[test]
    fn every_stable_activation_result_maps_without_prose() {
        use lyracore_shared::constants::taxi_protocol as result;
        let cases = [
            (result::ACTIVATE_OK, ActivateTaxiReply::Ok),
            (
                result::ACTIVATE_UNSPECIFIED_SERVER_ERROR,
                ActivateTaxiReply::UnspecifiedServerError,
            ),
            (result::ACTIVATE_NO_SUCH_PATH, ActivateTaxiReply::NoSuchPath),
            (
                result::ACTIVATE_NOT_ENOUGH_MONEY,
                ActivateTaxiReply::NotEnoughMoney,
            ),
            (result::ACTIVATE_TOO_FAR_AWAY, ActivateTaxiReply::TooFarAway),
            (result::ACTIVATE_PLAYER_BUSY, ActivateTaxiReply::PlayerBusy),
            (
                result::ACTIVATE_PLAYER_ALREADY_MOUNTED,
                ActivateTaxiReply::PlayerAlreadyMounted,
            ),
            (
                result::ACTIVATE_PLAYER_SHAPE_SHIFTED,
                ActivateTaxiReply::PlayerShapeShifted,
            ),
        ];
        for (code, expected) in cases {
            assert_eq!(activate_taxi_reply(code), expected, "code {code}");
        }
        assert_eq!(
            activate_taxi_reply(u8::MAX),
            ActivateTaxiReply::UnspecifiedServerError
        );
    }
}
