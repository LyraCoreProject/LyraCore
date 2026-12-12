use lyracore_test_support::{NativeAudience, NativePacket, ReducerConnection};
use serde_json::json;

use super::{add_observer, enter, fixture};

fn send(connection: &mut ReducerConnection, opcode: u32, body: Vec<u8>) -> Vec<NativePacket> {
    connection.drain_packets();
    connection
        .call("native_world_receive", json!([opcode, body]))
        .unwrap();
    connection
        .drain_packets()
        .into_iter()
        .filter(|packet| matches!(packet.opcode, Some(0x103 | 0x105)))
        .collect()
}

fn assert_animation(packet: &NativePacket, guid: u64, animation: u32) {
    assert_eq!(packet.opcode, Some(0x103));
    assert!(matches!(packet.audience, NativeAudience::Aoi {
        entity_guid, exclude_connection: None, ..
    } if entity_guid == guid));
    let mut expected = animation.to_le_bytes().to_vec();
    expected.extend(guid.to_le_bytes());
    assert_eq!(packet.body, expected);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_wave_and_zero_are_direct_emote_commands() {
    let (shard, guid, _) = fixture("direct-emotes");
    let mut own = enter(&shard, guid);
    for id in [3_u32, 0] {
        let replies = send(&mut own, 0x102, id.to_le_bytes().to_vec());
        assert_eq!(replies.len(), 1);
        assert_animation(&replies[0], guid, id);
    }
    assert!(send(&mut own, 0x102, 2_u32.to_le_bytes().to_vec()).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn animation_precedes_text_and_has_its_own_audience() {
    let (shard, guid, _) = fixture("text-emotes");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {guid}"
    ));
    let viewer = add_observer(&shard, 35, 0);
    shard.assert_sql(&format!(
        "UPDATE game_character SET z = 0 WHERE guid = {viewer}"
    ));
    let mut own = enter(&shard, guid);
    let emote = |own: &mut ReducerConnection, id: u32| {
        let mut body = id.to_le_bytes().to_vec();
        body.extend(77_u32.to_le_bytes());
        body.extend(viewer.to_le_bytes());
        send(own, 0x104, body)
    };

    let bow = emote(&mut own, 17);
    assert_eq!(bow.len(), 2);
    assert_animation(&bow[0], guid, 2);
    assert_eq!(&bow[1].body[16..], &[1, 0, 0, 0, 0]);

    let other = enter(&shard, viewer);
    let wave = emote(&mut own, 101);
    assert_eq!(wave.len(), 3);
    assert_animation(&wave[0], guid, 3);
    for connection in [own.connection_id(), other.connection_id()] {
        let text = wave[1..]
            .iter()
            .find(|p| p.audience == NativeAudience::Connection(connection))
            .unwrap();
        assert_eq!(text.opcode, Some(0x105));
        assert_eq!(&text.body[8..12], &101_u32.to_le_bytes());
        assert_eq!(&text.body[12..16], &77_u32.to_le_bytes());
        assert_eq!(&text.body[20..], b"Observer\0");
    }

    // Still visible, but more than 40 yards away in three dimensions.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET z = 35 WHERE guid = {viewer}"
    ));
    let wave = emote(&mut own, 101);
    assert_eq!(wave.len(), 2);
    assert_animation(&wave[0], guid, 3);
    assert_eq!(
        wave[1].audience,
        NativeAudience::Connection(own.connection_id())
    );
    for id in [1, 59, 86, 87] {
        let text_only = emote(&mut own, id);
        assert_eq!(text_only.len(), 1);
        assert_eq!(text_only[0].opcode, Some(0x105));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn whisper_language_precedes_lookup_and_unknown_names_use_player_case() {
    let (shard, guid, _) = fixture("whisper-language");
    let mut own = enter(&shard, guid);
    let mut whisper = |language: u32, target: &str| {
        let mut body = 6_u32.to_le_bytes().to_vec();
        body.extend(language.to_le_bytes());
        body.extend(target.as_bytes());
        body.extend(b"\0psst\0");
        own.call("native_world_receive", json!([0x95, body]))
            .unwrap()
            .packets()
            .iter()
            .filter(|p| matches!(p.opcode, Some(0x96 | 0x1cb | 0x2a9)))
            .map(|p| (p.opcode.unwrap(), p.body.clone()))
            .collect::<Vec<_>>()
    };
    assert!(whisper(0, "nOBODY").is_empty());
    assert_eq!(
        whisper(1, "nOBODY"),
        [(0x1cb, b"You don't know that language\0".to_vec())]
    );
    assert_eq!(whisper(7, "nOBODY"), [(0x2a9, b"Nobody\0".to_vec())]);
    assert_eq!(
        whisper(7, "aBCDEFGHIJKLMNOP"),
        [(0x2a9, b"aBCDEFGHIJKLMNOP\0".to_vec())]
    );
}
