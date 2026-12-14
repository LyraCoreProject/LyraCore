//! Compare individual replies with the pinned traces without starting a Shard.
use anyhow::Result;
use lyracore_protocol::codec;
use wire_client::{catalogue, decode, scenario::Observation, trace::Trace};

fn compare_reply(id: &str, checkpoint: &str, (opcode, body): (u16, Vec<u8>)) -> Result<()> {
    let golden = catalogue::get(id)?;
    let trace = golden.trace();
    let replies: Vec<_> = trace
        .packets
        .iter()
        .filter(|p| p.checkpoint == checkpoint && p.opcode == opcode)
        .collect();
    let [expected] = replies.as_slice() else {
        anyhow::bail!("expected one {opcode:#06x} at {id}/{checkpoint}")
    };
    let observation = Observation {
        character: expected.character.clone(),
        received_after_ms: expected.received_after_ms,
        checkpoint: checkpoint.to_owned(),
        stream: expected.stream.clone(),
        packet: decode::decode(opcode, &body)?,
    };
    let actual = Trace::record(trace.header.clone(), &[observation])?;
    assert_eq!(
        actual.packets[0].fields, expected.fields,
        "{id}/{checkpoint}"
    );
    Ok(())
}

#[test]
fn warsong_queue_reply_matches_the_first_alliance_join() -> Result<()> {
    compare_reply(
        "battleground_entry",
        "join_a1",
        codec::build_battlefield_status(&codec::BattlefieldStatus {
            queue_slot: 0,
            map_id: 489,
            bracket: 255,
            client_instance: 0,
            status: 1,
            time_1: 0,
            time_2: 0,
        }),
    )
}

#[test]
fn warsong_scoreboard_and_empty_positions_match_both_entrants() -> Result<()> {
    let golden = catalogue::get("battleground_state")?;
    let scores = ["a1", "h1"].map(|id| codec::BattlegroundScore {
        guid: golden.trace().header.characters[id],
        extra: vec![0, 0],
        ..Default::default()
    });
    compare_reply(
        "battleground_state",
        "scoreboard",
        codec::build_pvp_log_data(None, &scores),
    )?;
    compare_reply(
        "battleground_state",
        "positions",
        codec::build_battleground_player_positions(&[], &[]),
    )
}

#[test]
fn ragefire_level_refusal_matches_the_recorded_message() -> Result<()> {
    compare_reply(
        "portal_entry",
        "below_level",
        codec::build_area_trigger_message("You must be at least level 8 to enter."),
    )
}

#[test]
fn lions_strength_drink_returns_the_recorded_success_and_spell() -> Result<()> {
    compare_reply(
        "item_use",
        "drink",
        (0x130, codec::build_cast_result_ok(2367)),
    )
}
