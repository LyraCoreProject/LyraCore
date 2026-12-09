// A learned later rank retires the earlier one against vmangos d9173eca Player::AddSpell,
// SpellMgr::GetSpellBookSuccessorSpellId, Player::SendInitialSpells and HandleCastSpellOpcode.
mod support;

use std::io::Cursor;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{A_INERT, T_SELF};
use lyracore_test_support::NativePacket;
use serde_json::json;
use support::{ReducerConnection, Standalone};
use wow_world_messages::vanilla::{
    ClientMessage, SpellCastTargets, SpellCastTargets_SpellCastTargetFlags, CMSG_CAST_SPELL,
};

const PLAYER: u64 = 1;
const CMSG_CAST_SPELL_OPCODE: u32 = 0x012E;
const SMSG_INITIAL_SPELLS: u16 = 0x012A;
const SMSG_LEARNED_SPELL: u16 = 0x012B;
const SMSG_SUPERCEDED_SPELL: u16 = 0x012C;
const BUTTON: u8 = 1;
const BUTTON_ROW: u64 = 5_090_500;

/// Two ranks, joined by a SkillLineAbility forward link when `linked`, with the
/// `game_spell_chain` rows `(spell, prev_spell, first_spell, rank)`.
struct Family {
    earlier: u32,
    later: u32,
    chain: &'static [(u32, u32, u32, u8)],
    linked: bool,
    power_type: u8,
}

// Devotion Aura 465 to 10290: both ranks in a chain, neither passive, power type 0.
const AURA_LINE: Family = Family {
    earlier: 50_810,
    later: 50_811,
    chain: &[(50_810, 0, 50_810, 1), (50_811, 50_810, 50_810, 2)],
    linked: true,
    power_type: 0,
};
// Apprentice Mining 2575 to Journeyman Mining 2576: no chain row at all.
const PROFESSION_RANK: Family = Family {
    earlier: 50_820,
    later: 50_821,
    chain: &[],
    linked: true,
    power_type: 0,
};
// Scare Beast 1513 to 1528: the earlier rank is a spell_chain first rank, the later has no row.
const SCARE_BEAST: Family = Family {
    earlier: 50_830,
    later: 50_831,
    chain: &[(50_830, 0, 50_830, 1)],
    linked: true,
    power_type: 0,
};
const LATE_LEARNED: Family = Family {
    earlier: 50_840,
    later: 50_841,
    chain: &[],
    linked: true,
    power_type: 0,
};

// Rank rows in a spell_chain with a power type other than mana and no forward link, as Life Tap.
const UNLINKED_RANKS: Family = Family {
    earlier: 50_850,
    later: 50_851,
    chain: &[(50_850, 0, 50_850, 1), (50_851, 50_850, 50_850, 2)],
    linked: false,
    power_type: 3,
};

fn seed(shard: &Standalone, family: &Family) {
    for spell in [family.earlier, family.later] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &format!("Rank fixture {spell}")),
                ("duration_ms", &600_000),
                ("gcd_ms", &0),
                ("power_type", &family.power_type),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("effect_index", &0u8),
                ("kind", &A_INERT),
                ("base_points", &0),
                ("target", &T_SELF),
            ],
        );
    }
    if family.linked {
        shard.insert_row(
            "game_spell_book_successor",
            &[
                ("spell_id", &family.earlier),
                ("successor_spell_id", &family.later),
            ],
        );
    }
    for &(spell, previous, first, rank) in family.chain {
        shard.insert_row(
            "game_spell_chain",
            &[
                ("spell_id", &spell),
                ("prev_spell", &previous),
                ("first_spell", &first),
                ("rank", &rank),
            ],
        );
    }
}

fn stage(name: &str, families: &[&Family]) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    for family in families {
        seed(&shard, family);
    }
    shard
}

fn enter_world(shard: &Standalone) -> ReducerConnection {
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([PLAYER]))
        .unwrap();
    wire
}

fn spell_list_packets(packets: Vec<NativePacket>) -> Vec<(u16, Vec<u8>)> {
    packets
        .into_iter()
        .filter_map(|packet| Some((packet.opcode?, packet.body)))
        .filter(|(opcode, _)| {
            [
                SMSG_INITIAL_SPELLS,
                SMSG_LEARNED_SPELL,
                SMSG_SUPERCEDED_SPELL,
            ]
            .contains(opcode)
        })
        .collect()
}

/// What the client hears when the Character learns `spell`.
fn learn(wire: &mut ReducerConnection, spell: u32) -> Vec<(u16, Vec<u8>)> {
    wire.drain_packets();
    wire.call("debug_learn_spell", json!([PLAYER, spell]))
        .unwrap();
    spell_list_packets(wire.drain_packets())
}

fn cast(wire: &mut ReducerConnection, spell: u32) -> Result<(), String> {
    let mut frame = Vec::new();
    CMSG_CAST_SPELL {
        spell,
        targets: SpellCastTargets {
            target_flags: SpellCastTargets_SpellCastTargetFlags::empty(),
        },
    }
    .write_unencrypted_client(&mut Cursor::new(&mut frame))
    .unwrap();
    // A client frame is a two-byte size and a four-byte opcode before the body.
    let result = wire.call(
        "native_world_receive",
        json!([CMSG_CAST_SPELL_OPCODE, &frame[6..]]),
    );
    wire.drain_packets();
    result.map(|_| ())
}

fn rows_of(shard: &Standalone, spell: u32) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_player_spell WHERE character_guid = {PLAYER} \
             AND spell_id = {spell}"
        ))
        .len()
}

fn aura_count(shard: &Standalone, spell: u32) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {PLAYER} AND spell_id = {spell}"
        ))
        .len()
}

fn learned(spell: u32) -> (u16, Vec<u8>) {
    (SMSG_LEARNED_SPELL, spell.to_le_bytes().to_vec())
}

/// SMSG_SUPERCEDED_SPELL names the old rank and then the new one, each as a 16-bit id.
fn superseded(old: u32, new: u32) -> (u16, Vec<u8>) {
    let mut body = (old as u16).to_le_bytes().to_vec();
    body.extend((new as u16).to_le_bytes());
    (SMSG_SUPERCEDED_SPELL, body)
}

fn listed_at_login(packets: Vec<NativePacket>) -> Vec<u32> {
    let (_, body) = spell_list_packets(packets)
        .into_iter()
        .find(|(opcode, _)| *opcode == SMSG_INITIAL_SPELLS)
        .expect("world entry sends the initial spells");
    let count = usize::from(u16::from_le_bytes([body[1], body[2]]));
    (0..count)
        .map(|index| {
            let at = 3 + 4 * index;
            u32::from(u16::from_le_bytes([body[at], body[at + 1]]))
        })
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_later_rank_answers_superseded_and_leaves_the_earlier_rank_known_but_uncastable() {
    let shard = stage(
        "spellbook-successor-learn",
        &[
            &AURA_LINE,
            &PROFESSION_RANK,
            &SCARE_BEAST,
            &LATE_LEARNED,
            &UNLINKED_RANKS,
        ],
    );
    let mut wire = enter_world(&shard);
    for (shape, family) in [
        ("an aura line", &AURA_LINE),
        ("a profession rank", &PROFESSION_RANK),
        ("Scare Beast", &SCARE_BEAST),
    ] {
        assert_eq!(
            learn(&mut wire, family.earlier),
            [learned(family.earlier)],
            "{shape}: the first rank is learned"
        );
        assert_eq!(
            learn(&mut wire, family.later),
            [superseded(family.earlier, family.later)],
            "{shape}: vmangos Player::AddSpell sends SMSG_SUPERCEDED_SPELL, not SMSG_LEARNED_SPELL"
        );
        assert_eq!(
            [
                rows_of(&shard, family.earlier),
                rows_of(&shard, family.later)
            ],
            [1, 1],
            "{shape}: the inactive rank stays known, as HasSpell sees it"
        );
        cast(&mut wire, family.earlier)
            .expect_err("vmangos HandleCastSpellOpcode refuses an inactive spell");
        assert_eq!(aura_count(&shard, family.earlier), 0, "{shape}");
        cast(&mut wire, family.later).unwrap();
        assert_eq!(aura_count(&shard, family.later), 1, "{shape}");
    }

    assert_eq!(
        learn(&mut wire, LATE_LEARNED.later),
        [learned(LATE_LEARNED.later)]
    );
    assert_eq!(
        learn(&mut wire, LATE_LEARNED.earlier),
        Vec::<(u16, Vec<u8>)>::new(),
        "a rank learned under its known successor is never shown"
    );
    cast(&mut wire, LATE_LEARNED.earlier).expect_err("the earlier rank is inactive on arrival");
    assert_eq!(aura_count(&shard, LATE_LEARNED.earlier), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn ranks_in_a_chain_without_a_forward_link_are_both_learned_shown_and_castable() {
    let shard = stage("spellbook-unlinked-ranks", &[&UNLINKED_RANKS]);
    let mut wire = enter_world(&shard);
    for spell in [UNLINKED_RANKS.earlier, UNLINKED_RANKS.later] {
        assert_eq!(
            learn(&mut wire, spell),
            [learned(spell)],
            "vmangos answers SMSG_SUPERCEDED_SPELL only for a SkillLineAbility forward link"
        );
        cast(&mut wire, spell).unwrap();
        assert_eq!(aura_count(&shard, spell), 1);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn login_lists_only_the_rank_the_book_shows_and_moves_a_button_off_the_other() {
    let shard = stage(
        "spellbook-successor-login",
        &[&AURA_LINE, &PROFESSION_RANK, &SCARE_BEAST, &UNLINKED_RANKS],
    );
    for family in [&AURA_LINE, &PROFESSION_RANK, &SCARE_BEAST, &UNLINKED_RANKS] {
        shard.assert_call("debug_learn_spell", &["1", &family.earlier.to_string()]);
        shard.assert_call("debug_learn_spell", &["1", &family.later.to_string()]);
    }
    shard.assert_sql(&format!(
        "DELETE FROM game_player_action WHERE character_guid = {PLAYER} AND button = {BUTTON}"
    ));
    shard.insert_row(
        "game_player_action",
        &[
            ("id", &BUTTON_ROW),
            ("character_guid", &PLAYER),
            ("button", &BUTTON),
            ("action", &AURA_LINE.earlier),
        ],
    );

    let mut wire = enter_world(&shard);
    let listed = listed_at_login(wire.drain_packets());
    assert!(
        listed.contains(&UNLINKED_RANKS.earlier) && listed.contains(&UNLINKED_RANKS.later),
        "both ranks of a chain without a forward link are listed: {listed:?}"
    );
    for (shape, family) in [
        ("an aura line", &AURA_LINE),
        ("a profession rank", &PROFESSION_RANK),
        ("Scare Beast", &SCARE_BEAST),
    ] {
        assert!(
            listed.contains(&family.later),
            "{shape}: the later rank is listed: {listed:?}"
        );
        assert!(
            !listed.contains(&family.earlier),
            "{shape}: vmangos SendInitialSpells skips an inactive spell: {listed:?}"
        );
        assert_eq!(rows_of(&shard, family.earlier), 1, "{shape}");
    }
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT action FROM game_player_action WHERE character_guid = {PLAYER} \
             AND button = {BUTTON}"
        ))[0]["action"],
        AURA_LINE.later.to_string()
    );
}
