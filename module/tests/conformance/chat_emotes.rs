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
fn only_allowed_animations_interrupt_channels_and_auras() {
    use lyracore_package_delta::packed_spell_effect_id;
    use lyracore_shared::spell::taxonomy::{A_MOD_HEALTH_REGEN_PCT, CAST_FLAG_CHANNELED, T_SELF};

    const BLOCK: u32 = 5_143_711;
    const SECOND_BLOCK: u32 = 5_143_712;
    const BUFF: u32 = 5_143_713;
    const CHANNEL: u32 = 5_143_714;
    const UNRELATED: u32 = 5_143_715;
    let (shard, guid, _) = fixture("emote-interrupts");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let mut own = enter(&shard, guid);
    let cast = |spell: u32| {
        shard.assert_call("debug_force_cast", &[&guid.to_string(), &spell.to_string()]);
        // Interrupts skip auras applied at the current timestamp.
        shard.assert_call("debug_advance_virtual_clock", &["1"]);
    };
    for (spell, attributes, aura, channel, flags) in [
        (BLOCK, 0x40000u32, 0u16, 0u32, 0),
        (SECOND_BLOCK, 0x40000, 0, 0, 0),
        (UNRELATED, 0, 0x2000, 0, 0),
        (BUFF, 0, 0x1000, 0, 0),
        (CHANNEL, 0, 0, 0x20, CAST_FLAG_CHANNELED),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &format!("Emote fixture {spell}")),
                ("attributes", &0x0800_0000u32), // The unrelated aura seats the player before the next cast.
                ("duration_ms", &60_000),
                ("range_yd", &30),
                ("gcd_ms", &0),
                ("attributes_ex", &attributes),
                ("aura_interrupt", &aura),
                ("channel_interrupt_flags", &channel),
                ("cast_flags", &flags),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("kind", &A_MOD_HEALTH_REGEN_PCT),
                ("target", &T_SELF),
                ("period_ms", &1_000),
            ],
        );
        cast(spell);
    }
    let held = || {
        let mut spells: Vec<u32> = shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_aura WHERE target_guid = {guid}"
            ))
            .iter()
            .map(|row| row["spell_id"].parse().unwrap())
            .filter(|id| [BUFF, CHANNEL, UNRELATED].contains(id))
            .collect();
        spells.sort_unstable();
        spells
    };
    let text = |id: u32| {
        let mut body = id.to_le_bytes().to_vec();
        body.extend(3_u32.to_le_bytes());
        body.extend(0_u64.to_le_bytes());
        body
    };
    for blocker in [BLOCK, SECOND_BLOCK] {
        assert!(send(&mut own, 0x102, 3_u32.to_le_bytes().to_vec()).is_empty());
        assert!(send(&mut own, 0x104, text(101)).is_empty());
        assert!(send(&mut own, 0x104, text(1)).is_empty());
        assert_eq!(held(), [BUFF, CHANNEL, UNRELATED]);
        shard.assert_call(
            "debug_shed_spell_auras",
            &[&guid.to_string(), &blocker.to_string()],
        );
    }

    assert!(send(&mut own, 0x102, 2_u32.to_le_bytes().to_vec()).is_empty());
    for id in [1, 59, 61, 86, 87] {
        assert_eq!(send(&mut own, 0x104, text(id)).len(), 1);
    }
    assert_eq!(held(), [BUFF, CHANNEL, UNRELATED]);
    // Command zero interrupts even though its animation is OneshotNone.
    assert!(!send(&mut own, 0x102, 0_u32.to_le_bytes().to_vec()).is_empty());
    assert_eq!(held(), [UNRELATED]);

    // Repeating the current dance still interrupts.
    for (opcode, body) in [
        (0x102, 3_u32.to_le_bytes().to_vec()),
        (0x104, text(17)),
        (0x104, text(34)),
        (0x104, text(34)),
    ] {
        cast(BUFF);
        cast(CHANNEL);
        assert_eq!(held(), [BUFF, CHANNEL, UNRELATED]);
        assert!(!send(&mut own, opcode, body).is_empty());
        assert_eq!(held(), [UNRELATED]);
    }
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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn player_commands_answer_privately_and_dismount_removes_the_mount_spell() {
    use lyracore_package_delta::packed_spell_effect_id;
    use lyracore_protocol::{codec, messages::vanilla::opcodes::ServerOpcodeMessage, world};
    use lyracore_shared::spell::taxonomy::{A_MOUNTED, P_DISPLAY_ID, T_SELF};

    const MOUNT: u32 = 5_143_716;
    let (shard, guid, _) = fixture("chat-player-commands");
    let mut own = enter(&shard, guid);
    let recipient = NativeAudience::Connection(own.connection_id());
    let mut command = |kind: u32, text: &str, reply: Option<&str>| {
        let mut body = kind.to_le_bytes().to_vec();
        body.extend(7_u32.to_le_bytes());
        body.extend(text.as_bytes());
        body.push(0);
        let result = own
            .call("native_world_receive", json!([0x95, body]))
            .unwrap();
        let mut lines = result.packets().iter().filter(|p| p.opcode == Some(0x96));
        for reply in reply.into_iter().flat_map(|text| text.split('\n')) {
            let packet = lines.next().unwrap();
            assert_eq!(packet.audience, recipient);
            let expected = world::encode(&ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
                codec::build_gm_system_message(reply.into()),
            )))
            .unwrap();
            assert_eq!(packet.body, expected.body);
        }
        assert!(lines.next().is_none());
    };
    let commands = "Commands available to you:
    account ...
    gm ...
    server ...
    commands
    dismount
    help
    save
    start
    unstuck
    wr";
    command(0, ".commands", Some(commands));
    command(
        5,
        "!help",
        Some(&format!("There is no help for that command\n{commands}")),
    );
    command(
        0,
        ".he server",
        Some("Command server have subcommands:\n    info\n    motd"),
    );
    command(
        5,
        "!s m",
        Some("Current Message of the day: \nWelcome to World of Warcraft!\nPatch 1.12: Drums of War is now live!"),
    );
    command(0, ".account", Some("Your account level is: 0"));
    command(5, "!Acc", Some("Your account level is: 0"));
    let saved_money = || {
        shard.query_rows(&format!(
            "SELECT money FROM game_character WHERE guid = {guid}"
        ))[0]["money"]
            .parse::<u32>()
            .unwrap()
    };
    shard.assert_sql(&format!(
        "UPDATE game_native_player SET next_save_micros = 0 WHERE character_guid = {guid}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 131 WHERE guid = {guid}"
    ));
    command(5, "!save", Some("Player saved."));
    assert_eq!(saved_money(), 131);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 132 WHERE guid = {guid}"
    ));
    command(0, ".sa", Some("Player saved."));
    command(0, ".save", Some("Player saved."));
    assert_eq!(
        saved_money(),
        131,
        "a repeated acknowledgement does not bypass the save timer"
    );
    command(
        0,
        ".dismount",
        Some("You are not mounted so you can't dismount."),
    );

    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &MOUNT),
            ("name", &"Chat mount"),
            ("duration_ms", &60_000),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(MOUNT, 0)),
            ("spell_id", &MOUNT),
            ("kind", &A_MOUNTED),
            ("target", &T_SELF),
            ("p_0", &2404),
            ("p_0_kind", &P_DISPLAY_ID),
        ],
    );
    shard.assert_call("debug_force_cast", &[&guid.to_string(), &MOUNT.to_string()]);
    let mounted = || {
        !shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_aura WHERE target_guid = {guid} AND spell_id = {MOUNT}"
            ))
            .is_empty()
    };
    assert!(mounted());
    command(0, "!DiS", None);
    assert!(!mounted());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn help_override_and_grant_change_only_the_requesting_accounts_listing() {
    let (shard, guid, account) = fixture("chat-help-permissions");
    let other = add_observer(&shard, 0, 0);
    let mut own = enter(&shard, guid);
    let mut observer = enter(&shard, other);
    shard.assert_call(
        "set_chat_command_help",
        &[r#""ticket close""#, "3", r#""Close a ticket""#, "4"],
    );
    let unavailable = [system_line("There is no help for that command")];
    assert_eq!(whisper_command(&mut own, ".help ticket"), unavailable);
    shard.assert_call("set_chat_help_access", &[&account, "4", "0"]);
    assert_eq!(
        whisper_command(&mut own, ".help ticket"),
        [
            system_line("Command ticket have subcommands:"),
            system_line("    close")
        ]
    );
    assert_eq!(
        whisper_command(&mut own, "!help ticket close"),
        [system_line("Close a ticket")]
    );
    assert_eq!(whisper_command(&mut observer, ".help ticket"), unavailable);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn local_chat_checks_height_and_the_configured_range_of_each_route() {
    use lyracore_shared::chat::chat_kind::{EMOTE, SAY, YELL};
    let (shard, guid, _) = fixture("local-speech-range");
    let viewer = add_observer(&shard, 35, 0);
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {guid}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_character SET z = 0 WHERE guid = {viewer}"
    ));
    let mut speaker = enter(&shard, guid);
    let listener = enter(&shard, viewer);
    let mut heard = |kind: u8| {
        let mut body = u32::from(kind).to_le_bytes().to_vec();
        body.extend(7_u32.to_le_bytes());
        body.extend(b"hello\0");
        let result = speaker
            .call("native_world_receive", json!([0x95, body]))
            .unwrap();
        let receives = |audience| {
            result.packets().iter().any(|packet| {
                packet.opcode == Some(0x96)
                    && packet.audience == NativeAudience::Connection(audience)
            })
        };
        assert!(receives(speaker.connection_id()));
        receives(listener.connection_id())
    };
    assert!(heard(SAY));
    assert!(heard(EMOTE));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET z = 35 WHERE guid = {viewer}"
    ));
    assert!(!heard(SAY));
    assert!(!heard(EMOTE));
    assert!(heard(YELL));

    for (key, value) in [
        ("ListenRange.Say", "60"),
        ("ListenRange.Yell", "80"),
        ("YellRange.LinearScale.MaxLevel", "4"),
    ] {
        shard.assert_call(
            "set_package_config",
            &[
                r#""chat""#,
                &format!(r#""{key}""#),
                &format!(r#""{value}""#),
                "true",
            ],
        );
    }
    assert!(!heard(YELL));
    assert!(
        !heard(SAY),
        "the level-one speaker's yell range also limits Say"
    );
    shard.assert_call("debug_set_level", &[&guid.to_string(), "4"]);
    assert!(heard(SAY));
    assert!(!heard(EMOTE));
    shard.assert_call(
        "set_package_config",
        &[r#""chat""#, r#""ListenRange.Say""#, r#""0""#, "true"],
    );
    assert!(!heard(SAY), "35 yards is outside the visited cells");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = 30, z = 200 WHERE guid = {viewer}"
    ));
    assert!(
        heard(SAY),
        "zero skips the distance check in the visited cell"
    );
}

fn named_chat(own: &mut ReducerConnection, kind: u32, language: u32, name: &str) -> Vec<Vec<u8>> {
    let mut body = kind.to_le_bytes().to_vec();
    body.extend(language.to_le_bytes());
    body.extend(name.as_bytes());
    body.extend(b"\0DBM\t pull \0");
    own.call("native_world_receive", json!([0x95, body]))
        .unwrap()
        .packets()
        .iter()
        .filter(|packet| packet.opcode == Some(0x96))
        .map(|packet| packet.body.clone())
        .collect()
}

fn system_line(text: &str) -> Vec<u8> {
    use lyracore_protocol::{codec, messages::vanilla::opcodes::ServerOpcodeMessage, world};
    world::encode(&ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
        codec::build_gm_system_message(text.into()),
    )))
    .unwrap()
    .body
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn muted_whispers_resolve_names_before_testing_recipient_rank() {
    let (shard, guid, _) = fixture("chat-muted-whisper");
    let observer = add_observer(&shard, 0, 0);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let mut listener = enter(&shard, observer);
    let mut own = enter(&shard, guid);
    let mut whisper = |name: &str| {
        let mut body = 6_u32.to_le_bytes().to_vec();
        body.extend(7_u32.to_le_bytes());
        body.extend(format!("{name}\0hello\0").as_bytes());
        own.call("native_world_receive", json!([0x95, body]))
            .unwrap()
            .packets()
            .iter()
            .filter_map(|packet| packet.opcode)
            .filter(|opcode| matches!(opcode, 0x96 | 0x1cb | 0x2a9))
            .collect::<Vec<_>>()
    };
    for _ in 0..10 {
        assert_eq!(whisper("Nobody"), [0x2a9]);
    }
    assert_eq!(whisper("Observer"), [0x1cb]);
    assert_eq!(whisper("Nobody"), [0x2a9]);
    shard.assert_call("set_gm_level", &[r#""Observer""#, "1"]);
    assert_eq!(whisper("Observer"), [0x2a9]);
    assert!(named_chat(&mut listener, 6, 7, "Conformance")
        .iter()
        .any(|line| line[0] == 7));
    assert!(whisper("Observer").contains(&0x96));
}

fn whisper_command(listener: &mut ReducerConnection, text: &str) -> Vec<Vec<u8>> {
    let mut body = 0_u32.to_le_bytes().to_vec();
    body.extend(7_u32.to_le_bytes());
    body.extend(text.as_bytes());
    body.push(0);
    listener
        .call("native_world_receive", json!([0x95, body]))
        .unwrap()
        .packets()
        .iter()
        .filter(|p| p.opcode == Some(0x96))
        .map(|p| p.body.clone())
        .collect::<Vec<_>>()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn staff_whispers_save_the_flag_and_off_revokes_existing_replies() {
    let (shard, guid, _) = fixture("chat-staff-preference");
    let observer = add_observer(&shard, 0, 0);
    shard.assert_call("set_gm_level", &[r#""Observer""#, "1"]);
    let mut staff = enter(&shard, observer);
    let mut player = enter(&shard, guid);
    let echo = |sender: &mut ReducerConnection, name: &str| {
        named_chat(sender, 6, 7, name)
            .iter()
            .any(|line| line[0] == 7)
    };
    assert_eq!(
        whisper_command(&mut player, ".whispers on"),
        [system_line("This command is not available to you.")]
    );
    assert_eq!(
        whisper_command(&mut staff, "!whispers on"),
        [system_line("There is no such command")]
    );
    assert_eq!(
        whisper_command(&mut staff, ".whispers"),
        [system_line("Accepting Whisper: off")]
    );
    assert!(echo(&mut staff, "Conformance"));
    assert!(echo(&mut player, "Observer"));
    assert_eq!(
        whisper_command(&mut staff, ".wh off"),
        [system_line("Accepting Whisper: OFF")]
    );
    assert!(!echo(&mut player, "Observer"));
    assert_eq!(
        whisper_command(&mut staff, ".WhIsPeRs ON extra"),
        [system_line("Accepting Whisper: ON")]
    );
    let mut replacement = enter(&shard, observer);
    assert_eq!(
        whisper_command(&mut replacement, ".whispers Off"),
        [system_line("Incorrect value, use on or off")]
    );
    assert_eq!(
        whisper_command(&mut replacement, ".whispers"),
        [system_line("Accepting Whisper: on")]
    );
    assert!(echo(&mut player, "Observer"));
    shard.assert_call(
        "set_package_config",
        &[r#""chat""#, r#""GM.WhisperingTo""#, r#""0""#, "true"],
    );
    assert!(echo(&mut player, "Observer"));
    let _closed = enter(&shard, observer);
    assert!(!echo(&mut player, "Observer"));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn staff_whispers_allow_configured_contact_and_clear_replies_on_replacement() {
    let (shard, guid, _) = fixture("chat-staff-whisper");
    let observer = add_observer(&shard, 0, 0);
    shard.assert_call("set_gm_level", &[r#""Observer""#, "1"]);
    let mut staff = enter(&shard, observer);
    let mut player = enter(&shard, guid);
    let echo = |sender: &mut ReducerConnection, name: &str| {
        named_chat(sender, 6, 7, name)
            .iter()
            .any(|line| line[0] == 7)
    };
    assert!(!echo(&mut player, "Observer"));
    shard.assert_call(
        "set_package_config",
        &[r#""chat""#, r#""WhisperRestriction""#, r#""1""#, "true"],
    );
    whisper_command(&mut player, ".wr on");
    assert!(!echo(&mut staff, "Conformance"));
    assert!(!echo(&mut player, "Observer"));
    whisper_command(&mut player, ".wr off");
    assert!(echo(&mut staff, "Conformance"));
    assert!(echo(&mut player, "Observer"));
    let _replacement = enter(&shard, observer);
    assert!(!echo(&mut player, "Observer"));
    shard.assert_call(
        "set_package_config",
        &[r#""chat""#, r#""GM.WhisperingTo""#, r#""1""#, "true"],
    );
    assert!(!echo(&mut player, "Observer"));
    let _open = enter(&shard, observer);
    assert!(echo(&mut player, "Observer"));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn whisper_restriction_checks_the_recipients_friends_and_suppresses_the_echo() {
    let (shard, guid, _) = fixture("chat-whisper-restriction");
    let observer = add_observer(&shard, 0, 0);
    let mut listener = enter(&shard, observer);
    let mut own = enter(&shard, guid);
    assert_eq!(
        whisper_command(&mut listener, ".wr"),
        [system_line("Whisper restriction is OFF")]
    );
    assert_eq!(
        whisper_command(&mut listener, "!WR on"),
        [
            system_line("Whisper restriction is ON"),
            system_line("Incorrect syntax.")
        ]
    );
    assert_eq!(
        whisper_command(&mut listener, ".wr On"),
        [system_line("Incorrect value, use on or off")]
    );
    assert_eq!(
        whisper_command(&mut listener, ".wr"),
        [system_line("Whisper restriction is ON")]
    );
    let echo = |sender: &mut ReducerConnection| {
        named_chat(sender, 6, 7, "Observer")
            .iter()
            .any(|line| line[0] == 7)
    };
    assert!(echo(&mut own), "restriction is disabled by default");
    shard.assert_call(
        "set_package_config",
        &[r#""chat""#, r#""WhisperRestriction""#, r#""1""#, "true"],
    );
    own.call(
        "native_world_receive",
        json!([0x69, b"Observer\0".to_vec()]),
    )
    .unwrap();
    assert!(named_chat(&mut own, 6, 7, "Observer").is_empty());
    assert!(echo(&mut listener), "self whisper");
    listener
        .call(
            "native_world_receive",
            json!([0x69, b"Conformance\0".to_vec()]),
        )
        .unwrap();
    assert!(echo(&mut own), "recipient added sender");
    assert_eq!(
        whisper_command(&mut listener, ".wr OFF"),
        [
            system_line("Whisper restriction is OFF"),
            system_line("Incorrect syntax.")
        ]
    );
    assert!(shard
        .query_rows("SELECT character_guid FROM game_character_whisper_restriction")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn staff_public_channel_permission_does_not_affect_custom_channels() {
    let (shard, guid, _) = fixture("staff-public-channel");
    shard.assert_call("set_gm_level", &[r#""Conformance""#, "1"]);
    let mut own = enter(&shard, guid);
    let general = "General - Elwynn Forest";
    for name in [general, "Raiders"] {
        let body = format!("{name}\0\0").into_bytes();
        own.call("native_world_receive", json!([0x97, body]))
            .unwrap();
    }
    let mut body = 14_u32.to_le_bytes().to_vec();
    body.extend(7_u32.to_le_bytes());
    body.extend(format!("{general}\0hello\0").as_bytes());
    let result = own
        .call("native_world_receive", json!([0x95, body]))
        .unwrap();
    assert!(result.packets().iter().any(|p| p.opcode == Some(0x1cb)
        && p.body.as_slice() == b"You may only send messages in private chat channels.\0"));
    assert!(!result.packets().iter().any(|p| p.opcode == Some(0x96)));
    assert_eq!(named_chat(&mut own, 14, 7, "Raiders").len(), 1);
    shard.assert_call(
        "set_package_config",
        &[r#""chat""#, r#""GM.AllowPublicChannels""#, r#""1""#, "true"],
    );
    assert_eq!(named_chat(&mut own, 14, 7, general).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn whisper_minimum_applies_in_the_same_zone_until_the_live_level_reaches_it() {
    let (shard, guid, _) = fixture("chat-whisper-level");
    let observer = add_observer(&shard, 0, 0);
    let _listener = enter(&shard, observer);
    let mut own = enter(&shard, guid);
    shard.assert_call(
        "set_package_config",
        &[
            r#""chat""#,
            r#""WhisperDiffZone.MinLevel""#,
            r#""2""#,
            "true",
        ],
    );
    assert_eq!(
        named_chat(&mut own, 6, 7, "Observer"),
        [system_line("You cannot whisper yet.")]
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 2 WHERE guid = {guid}"
    ));
    let lines = named_chat(&mut own, 6, 7, "Observer");
    assert!(lines.iter().any(|body| body[0] == 7), "sender echo");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn general_checks_account_bypass_and_custom_addon_chat_keeps_its_payload() {
    let (shard, guid, account) = fixture("chat-channel-level");
    shard.assert_call(
        "create_character",
        &[
            &account,
            r#""Veteran""#,
            "1",
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let mut own = enter(&shard, guid);
    for (key, value) in [
        ("WorldChan.MinLevel", "5"),
        ("PublicChansMute.BypassLevel", "10"),
    ] {
        shard.assert_call(
            "set_package_config",
            &[
                r#""chat""#,
                &json!(key).to_string(),
                &json!(value).to_string(),
                "true",
            ],
        );
    }
    let general = "General - Elwynn Forest";
    for name in [general, "Raiders"] {
        let body = format!("{name}\0\0").into_bytes();
        own.call("native_world_receive", json!([0x97, body]))
            .unwrap();
    }
    assert_eq!(
        named_chat(&mut own, 14, 7, general),
        [system_line("You cannot use this channel yet.")]
    );
    let addon = named_chat(&mut own, 14, u32::MAX, "Raiders");
    assert_eq!(addon.len(), 1);
    assert_eq!(&addon[0][..5], &[14, 255, 255, 255, 255]);
    assert!(addon[0].ends_with(b"DBM\t pull \0\0"));
    shard.assert_sql("UPDATE game_character SET level = 10 WHERE name = 'Veteran'");
    let lines = named_chat(&mut own, 14, 7, general);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0][0], 14);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn invalid_chat_links_disconnect_only_when_configured() {
    let (shard, guid, _) = fixture("chat-invalid-link-kick");
    let mut own = enter(&shard, guid);
    for (kick, message, closed) in [(0, "|x", false), (1, "", false), (1, "|x", true)] {
        shard.assert_call(
            "set_package_config",
            &[
                r#""chat""#,
                r#""ChatStrictLinkChecking.Kick""#,
                &format!(r#""{kick}""#),
                "true",
            ],
        );
        let mut body = 0_u32.to_le_bytes().to_vec();
        body.extend(7_u32.to_le_bytes());
        body.extend(message.as_bytes());
        body.push(0);
        let result = own
            .call("native_world_receive", json!([0x95, body]))
            .unwrap();
        assert_eq!(
            result.packets().iter().any(|packet| packet.close_after),
            closed
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn trial_whispers_require_the_recipient_to_allow_the_sender() {
    let (shard, guid, _) = fixture("chat-trial-whisper");
    let observer = add_observer(&shard, 0, 0);
    let mut listener = enter(&shard, observer);
    let mut own = enter(&shard, guid);
    shard.assert_call("set_restrict_unverified_accounts", &["true"]);
    let mut body = 6u32.to_le_bytes().to_vec();
    body.extend(7u32.to_le_bytes());
    body.extend(b"Observer\0hello\0");
    let reply = own
        .call("native_world_receive", json!([0x95, body]))
        .unwrap();
    assert!(!reply.packets().iter().any(|p| p.opcode == Some(0x96)));
    assert!(reply.packets().iter().any(|p| p.opcode == Some(0x1cb)
        && p.body.as_slice()
            == b"You may only whisper to players who have you on their friend list.\0"));
    listener
        .call(
            "native_world_receive",
            json!([0x69, b"Conformance\0".to_vec()]),
        )
        .unwrap();
    assert!(named_chat(&mut own, 6, 7, "Observer")
        .iter()
        .any(|line| line[0] == 7));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn verification_unlocks_public_chat_without_changing_private_channels() {
    let (shard, guid, account) = fixture("chat-trial-channel");
    let mut own = enter(&shard, guid);
    let general = "General - Elwynn Forest";
    for name in [general, "Raiders"] {
        let body = format!("{name}\0\0").into_bytes();
        own.call("native_world_receive", json!([0x97, body]))
            .unwrap();
    }
    shard.assert_call("set_restrict_unverified_accounts", &["true"]);
    assert!(named_chat(&mut own, 14, 7, general).is_empty());
    assert_eq!(named_chat(&mut own, 14, 7, "Raiders").len(), 1);
    shard.assert_call("set_account_verified", &[&account, "true"]);
    assert_eq!(named_chat(&mut own, 14, 7, general).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn personal_xp_is_bounded_and_expires_on_a_fresh_login() {
    let (shard, guid, _) = fixture("personal-xp-rate");
    shard.assert_call("set_gm_level", &[r#""Conformance""#, "0"]);
    let mut own = enter(&shard, guid);
    let current = || {
        shard.query_rows(&format!(
            "SELECT rate FROM game_character_xp_rate WHERE character_guid = {guid}"
        ))
    };
    assert_eq!(
        whisper_command(&mut own, ".modify xprate 1.5"),
        [system_line("You can't set XP rate above 1!")]
    );
    assert!(current().is_empty());
    shard.assert_call(
        "set_package_config",
        &[r#""world""#, r#""Rate.XP.Personal.Max""#, r#""2""#, "true"],
    );
    assert_eq!(
        whisper_command(&mut own, ".modify xprate 1.5"),
        [system_line(
            "You have changed your XP rate to 1.5 times normal experience gain."
        )]
    );
    assert_eq!(current()[0]["rate"].parse::<f32>().unwrap(), 1.5);
    let _replacement = enter(&shard, guid);
    assert!(current().is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn strict_enchant_links_accept_translations_only_for_the_named_spell() {
    use lyracore_shared::constants::localized_text::{key, SPELL_NAME};
    let (shard, guid, _) = fixture("chat-enchant-translation");
    for (spell, name) in [(599901u32, "Feu"), (599902, "Glace")] {
        shard.insert_row("game_spell", &[("spell_id", &spell), ("name", &"Fixture")]);
        shard.insert_row(
            "game_localized_text",
            &[("id", &key(SPELL_NAME, spell)), ("loc_2", &name)],
        );
    }
    for (setting, value) in [("Severity", "3"), ("Kick", "1")] {
        shard.assert_call(
            "set_package_config",
            &[
                r#""chat""#,
                &format!(r#""ChatStrictLinkChecking.{setting}""#),
                &format!("{value:?}"),
                "true",
            ],
        );
    }
    let mut own = enter(&shard, guid);
    for (caption, closed) in [("Feu", false), ("Glace", true)] {
        let mut body = 0u32.to_le_bytes().to_vec();
        body.extend(7u32.to_le_bytes());
        body.extend(format!("|cffffffff|Henchant:599901|h[{caption}]|h|r\0").as_bytes());
        let result = own
            .call("native_world_receive", json!([0x95, body]))
            .unwrap();
        assert_eq!(
            result.packets().iter().any(|packet| packet.close_after),
            closed
        );
    }
}

fn channel_notices(own: &mut ReducerConnection, opcode: u32, body: &str) -> Vec<Vec<u8>> {
    // Replay refusals through native_world_reply just as the Host does.
    super::buy_in_slot::request(own, opcode, body.as_bytes().to_vec())
        .into_iter()
        .filter_map(|(opcode, body)| (opcode == 0x99).then_some(body))
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn default_staff_channels_refuse_players_and_do_not_announce_joins() {
    let (shard, guid, _) = fixture("channel-staff");
    let observer = add_observer(&shard, 0, 0);
    let mut own = enter(&shard, guid);
    for name in [
        "Warden",
        "Anticrash",
        "Antiflood",
        "ItemsCheck",
        "GoldDupe",
        "SAC",
        "MailsAC",
        "BotsDetector",
        "ChatSpam",
        "LowLevelBots",
    ] {
        let notices = channel_notices(&mut own, 0x97, &format!("{name}\0\0"));
        assert_eq!(notices, [format!("\x04{name}\0").into_bytes()]);
    }
    shard.assert_call("set_gm_level", &[r#""Conformance""#, "1"]);
    shard.assert_call("set_gm_level", &[r#""Observer""#, "1"]);
    let mut staff = enter(&shard, observer);
    let first = channel_notices(&mut own, 0x97, "ChatSpam\0\0");
    assert_eq!(first[0][0], 2);
    let next = channel_notices(&mut staff, 0x97, "ChatSpam\0\0");
    assert_eq!(next.len(), 1);
    assert_eq!(next[0][0], 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn channel_access_survives_empty_builtin_and_sole_owner_ban() {
    let (shard, guid, _) = fixture("channel-empty");
    shard.assert_call("set_gm_level", &[r#""Conformance""#, "3"]);
    let mut own = enter(&shard, guid);
    for name in ["Trade - City", "Warden", "Raiders"] {
        channel_notices(&mut own, 0x97, &format!("{name}\0\0"));
        let password = channel_notices(&mut own, 0x9c, &format!("{name}\0secret\0"));
        assert_eq!(password[0][0], 7);
        channel_notices(&mut own, 0x98, &format!("{name}\0"));
        let retry = channel_notices(&mut own, 0x97, &format!("{name}\0\0"));
        assert_eq!(retry[0][0], if name == "Raiders" { 2 } else { 4 });
    }
    let ban = channel_notices(&mut own, 0xa5, "Raiders\0Conformance\0");
    assert_eq!(ban[0][0], 0x14);
    let retry = channel_notices(&mut own, 0x97, "Raiders\0\0");
    assert_eq!(retry, [b"\x13Raiders\0".to_vec()]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn channel_management_normalizes_every_named_target_before_lookup() {
    let (shard, guid, _) = fixture("channel-target");
    let mut own = enter(&shard, guid);
    channel_notices(&mut own, 0x97, "Raiders\0\0");
    for opcode in [0x9d, 0x9f, 0xa0, 0xa1, 0xa2, 0xa4, 0xa5, 0xa6] {
        let notices = channel_notices(&mut own, opcode, "Raiders\0élÈNE\0");
        assert_eq!(notices, ["\x09Raiders\0Élène\0".as_bytes().to_vec()]);
        assert!(channel_notices(&mut own, opcode, "Raiders\0\0").is_empty());
    }
}
