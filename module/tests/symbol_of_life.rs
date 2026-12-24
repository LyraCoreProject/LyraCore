mod support;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::{creature_spawn_flags, npc_flags, unit_dynamic_flags};
use lyracore_shared::guid;
use lyracore_shared::quest::quest_role;
use lyracore_shared::spell::taxonomy::{E_SCRIPTED, T_SCRIPTED};
use serde_json::json;
use support::{enter_viewer, load_spawns, number, world_spawn, ReducerConnection, Standalone};

const SYMBOL_OF_LIFE: u32 = 8593;
const CMSG_QUESTGIVER_HELLO: u32 = 0x184;
const SMSG_QUESTGIVER_OFFER_REWARD: u16 = 0x18d;
const SMSG_QUESTGIVER_QUEST_DETAILS: u16 = 0x188;

fn spawn_giver(shard: &Standalone, caster: u64, entry: u32, first: u32, next: u32) -> u64 {
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &entry),
            ("level", &8),
            ("health", &200),
            ("faction_template", &35),
            ("npc_flags", &npc_flags::QUESTGIVER),
        ],
    );
    for (quest, role) in [(first, quest_role::END), (next, quest_role::START)] {
        shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &quest),
                ("title", &"The Tome of Divinity"),
                ("quest_level", &1),
            ],
        );
        shard.insert_row(
            "game_creature_quest",
            &[
                ("id", &quest),
                ("creature_entry", &entry),
                ("quest_entry", &quest),
                ("role", &role),
            ],
        );
    }
    shard.insert_row(
        "game_quest_prerequisite",
        &[
            ("id", &next),
            ("quest_entry", &next),
            ("prev_quest_entry", &first),
        ],
    );
    let at = &shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {caster}"
    ))[0];
    let position = [
        number::<f32>(at, "x") + 2.0,
        number(at, "y"),
        number(at, "z"),
    ];
    let giver = guid::creature(entry, 900_001);
    let mut spawn = world_spawn(giver, entry, number(at, "map_id"), position, 0, 0);
    spawn.spawn_flags = creature_spawn_flags::DEAD;
    load_spawns(shard, "insert", &[spawn]);
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    giver
}

fn greeting(wire: &mut ReducerConnection, giver: u64) -> Option<(u16, u32)> {
    let reply = wire
        .call(
            "native_world_receive",
            json!([CMSG_QUESTGIVER_HELLO, giver.to_le_bytes()]),
        )
        .unwrap();
    reply.packets().iter().find_map(|packet| {
        let opcode = packet.opcode?;
        matches!(
            opcode,
            SMSG_QUESTGIVER_OFFER_REWARD | SMSG_QUESTGIVER_QUEST_DETAILS
        )
        .then(|| {
            (
                opcode,
                u32::from_le_bytes(packet.body[8..12].try_into().unwrap()),
            )
        })
    })
}

fn continue_chain(
    shard: &Standalone,
    wire: &mut ReducerConnection,
    actor: u64,
    giver: u64,
    first: u32,
    next: u32,
) {
    assert_eq!(
        greeting(wire, giver),
        Some((SMSG_QUESTGIVER_OFFER_REWARD, first))
    );
    shard.assert_call(
        "debug_turn_in_quest",
        &[
            &actor.to_string(),
            &giver.to_string(),
            &first.to_string(),
            "0",
        ],
    );
    assert_eq!(
        greeting(wire, giver),
        Some((SMSG_QUESTGIVER_QUEST_DETAILS, next))
    );
    shard.assert_call(
        "debug_accept_quest",
        &[&actor.to_string(), &giver.to_string(), &next.to_string()],
    );
    let accepted = shard.query_rows(&format!(
        "SELECT id FROM game_character_quest WHERE character_guid = {actor} AND quest_entry = {next}"
    ));
    assert_eq!(accepted.len(), 1);
}

fn assert_corpse(shard: &Standalone, giver: u64) {
    let unit = &shard.query_rows(&format!(
        "SELECT dead, health, unit_bytes_1, dynamic_flags FROM game_world_entity WHERE guid = {giver}"
    ))[0];
    assert_eq!(unit["dead"], "true");
    assert_eq!(unit["health"], "0");
    assert_eq!(number::<u32>(unit, "unit_bytes_1") & 0xff, 7);
    assert_eq!(
        number::<u32>(unit, "dynamic_flags"),
        unit_dynamic_flags::DEAD
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn both_faulks_serve_the_caster_and_a_later_visitor_then_can_be_revived_again() {
    let mut shard = Standalone::start("symbol-of-life");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SYMBOL_OF_LIFE),
            ("name", &"Symbol of Life"),
            ("school_mask", &2),
            ("range_yd", &10),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SYMBOL_OF_LIFE, 0)),
            ("spell_id", &SYMBOL_OF_LIFE),
            ("kind", &E_SCRIPTED),
            ("target", &T_SCRIPTED),
        ],
    );
    let (caster, mut wire) = enter_viewer(&shard, "Caster");
    for (entry, first, next, name) in [(6172, 1786, 1787, "Visitor"), (6177, 1783, 1784, "Helper")]
    {
        let giver = spawn_giver(&shard, caster, entry, first, next);
        let grant_first = |actor: u64| {
            shard.assert_call(
                "debug_grant_quest",
                &[&actor.to_string(), &first.to_string()],
            );
        };
        let revive = |actor: u64| {
            shard.assert_call(
                "debug_force_cast_at",
                &[
                    &actor.to_string(),
                    &SYMBOL_OF_LIFE.to_string(),
                    &giver.to_string(),
                ],
            );
            let unit = &shard.query_rows(&format!(
                "SELECT dead, health FROM game_world_entity WHERE guid = {giver}"
            ))[0];
            assert_eq!(unit["dead"], "false");
            assert!(number::<u32>(unit, "health") > 0);
        };
        assert_corpse(&shard, giver);
        grant_first(caster);
        assert_eq!(greeting(&mut wire, giver), None);
        revive(caster);
        continue_chain(&shard, &mut wire, caster, giver, first, next);
        shard.assert_call("debug_advance_roll_batch", &["2400"]);
        let (visitor, mut second) = enter_viewer(&shard, name);
        grant_first(visitor);
        continue_chain(&shard, &mut second, visitor, giver, first, next);
        shard.assert_call("debug_advance_roll_batch", &["20"]);
        assert_corpse(&shard, giver);
        revive(visitor);
    }
}
