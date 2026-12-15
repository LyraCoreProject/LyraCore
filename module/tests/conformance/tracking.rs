use super::buy_in_slot::{delivered_while, request, stage};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{A_FLAG, P_FLAG, T_SELF};
use lyracore_test_support::{poll_until, ReducerConnection, POLL_TIMEOUT};

fn field(packets: &[(u16, Vec<u8>)], guid: u64, key: u16) -> Option<u32> {
    values(packets, guid, key).last().copied()
}

fn values(packets: &[(u16, Vec<u8>)], guid: u64, key: u16) -> Vec<u32> {
    packets
        .iter()
        .flat_map(|(op, body)| super::properties::updates(*op, body).unwrap())
        .filter(|update| update.guid == guid)
        .filter_map(|update| update.fields.get(&key).copied())
        .collect()
}

fn cast(connection: &mut ReducerConnection, id: u32) -> Vec<(u16, Vec<u8>)> {
    let mut body = id.to_le_bytes().to_vec();
    body.extend([0, 0]);
    request(connection, 0x12e, body)
}

// vmangos d9173eca SpellAuras.cpp HandleAuraTrackCreatures, Resources and Stealthed.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn selected_tracking_reuses_the_slot_and_follows_relogin_cancellation_and_death() {
    let (shard, mut connection, guid, _) = stage("native-tracking");
    for (id, source, misc) in [
        (1494u32, 44, 1),
        (19882, 44, 5),
        (2383, 45, 2),
        (2580, 45, 3),
        (2481, 45, 6),
        (19885, 151, 0),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &format!("Tracking {id}")),
                ("attributes", &0x01000000u32),
                ("spell_level", &1),
                ("school_mask", &1),
                ("visual_id", &1),
                ("duration_ms", &u32::MAX),
            ],
        );
        for (index, kind) in [(0u8, source), (1, 17)] {
            if index == 1 && id != 19885 {
                continue;
            }
            shard.insert_row(
                "game_spell_effect",
                &[
                    ("id", &packed_spell_effect_id(id, index)),
                    ("spell_id", &id),
                    ("effect_index", &index),
                    ("kind", &A_FLAG),
                    ("target", &T_SELF),
                    ("p_0", &misc),
                    ("p_0_kind", &P_FLAG),
                    ("p_1", &kind),
                ],
            );
        }
        shard.assert_call("debug_learn_spell", &[&guid.to_string(), &id.to_string()]);
    }
    let slots = |id: u32| {
        shard.query_rows(&format!(
            "SELECT slot FROM game_aura WHERE target_guid = {guid} AND spell_id = {id}"
        ))
    };
    assert_eq!(field(&cast(&mut connection, 1494), guid, 1104), Some(1));
    let slot = slots(1494)[0]["slot"].clone();
    assert_eq!(values(&cast(&mut connection, 19882), guid, 1104), [16]);
    assert!(slots(1494).is_empty());
    assert_eq!(slots(19882)[0]["slot"], slot);
    drop(connection);
    assert!(poll_until(POLL_TIMEOUT, || shard
        .query_rows("SELECT * FROM game_native_player")
        .is_empty()));
    let mut connection = super::enter(&shard, guid);
    let login = delivered_while(&mut connection, vec![], |p| field(p, guid, 1104).is_none());
    assert_eq!(field(&login, guid, 1104), Some(16));
    for (id, mask) in [(2383, 2), (2580, 4), (2481, 32)] {
        let packets = cast(&mut connection, id);
        if id == 2383 {
            assert_eq!(field(&packets, guid, 1104), Some(0));
        }
        assert_eq!(values(&packets, guid, 1105), [mask]);
    }
    let hidden = cast(&mut connection, 19885);
    assert_eq!(field(&hidden, guid, 1105), Some(0));
    assert_eq!(field(&hidden, guid, 1222).unwrap() & 2, 2);
    assert_eq!(slots(19885).len(), 2);
    let beasts = cast(&mut connection, 1494);
    assert_eq!(field(&beasts, guid, 1222).unwrap() & 2, 0);
    assert!(slots(19885).is_empty());
    let cancel = request(&mut connection, 0x136, 1494u32.to_le_bytes().to_vec());
    assert_eq!(field(&cancel, guid, 1104), Some(0));
    assert_eq!(field(&cast(&mut connection, 19882), guid, 1104), Some(16));
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    let death = delivered_while(&mut connection, vec![], |p| field(p, guid, 1104) != Some(0));
    assert_eq!(field(&death, guid, 1104), Some(0));
    assert!(slots(19882).is_empty());
}
