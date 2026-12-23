#[path = "trainer_professions/class_lessons.rs"]
mod class_lessons;
mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_MOUNT_SPELL, PROFESSION_TRAINER_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{A_MOD_SKILL, T_SELF};
use serde_json::json;
use support::{actor, Standalone};

fn fixture(name: &str) -> (Standalone, String) {
    fixture_with_trainer_offset(name, 2)
}

fn fixture_with_trainer_offset(name: &str, offset: u32) -> (Standalone, String) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_set_level", &["1", "60"]);
    shard.assert_call("debug_set_money", &["1", "1000000"]);
    // Spawn 1 is the seeded trainer outside interaction range.
    let npc = spawn_trainer(&shard, offset, 2);
    (shard, npc)
}

fn spawn_trainer(shard: &Standalone, offset: u32, spawn_id: u32) -> String {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[
            "1",
            &PROFESSION_TRAINER_ENTRY.to_string(),
            &offset.to_string(),
        ],
    );
    lyracore_package_delta::packed_creature_spawn_guid(PROFESSION_TRAINER_ENTRY, spawn_id)
        .to_string()
}

fn offer(shard: &Standalone, id: u32, spell: u32, line: u32, cap: u32) {
    offer_requiring(shard, id, spell, (line, cap), (0, 0));
}

fn offer_requiring(
    shard: &Standalone,
    id: u32,
    spell: u32,
    (line, cap): (u32, u32),
    (required_skill, required_skill_value): (u32, u32),
) {
    shard.insert_row(
        "game_trainer_spell",
        &[
            ("id", &id),
            ("trainer_entry", &PROFESSION_TRAINER_ENTRY),
            ("spell_id", &spell),
            ("cost", &10),
            ("required_level", &1),
            ("learn_skill_line", &line),
            ("learn_skill_cap", &cap),
            ("required_skill", &required_skill),
            ("required_skill_value", &required_skill_value),
        ],
    );
}

fn wrapper(shard: &Standalone, wrapper: u32, trigger: u32) {
    let id = packed_spell_effect_id(wrapper, 0);
    let kind = lyracore_shared::spell::taxonomy::E_LEARN_SPELL;
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &id),
            ("spell_id", &wrapper),
            ("kind", &kind),
            ("trigger_spell", &trigger),
        ],
    );
}

fn assert_learned(shard: &Standalone, spell: u32, line: u32, cap: u32) {
    assert_eq!(shard.query_rows(&format!("SELECT spell_id FROM game_player_spell WHERE character_guid = 1 AND spell_id = {spell}")).len(), 1);
    let skill = shard.query_rows(&format!("SELECT current,max_rank FROM game_player_skill WHERE character_guid = 1 AND skill_line = {line}"));
    assert_eq!(skill.len(), 1);
    assert_eq!(skill[0]["current"], "1");
    assert_eq!(skill[0]["max_rank"], cap.to_string());
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn profession_wrappers_teach_the_spell_at_every_skill_tier() {
    let (shard, npc) = fixture("trainer-profession-wrappers");
    for (profession, (line, spells)) in [
        (171, [2259, 3101, 3464, 11611]),
        (356, [7620, 7731, 7732, 18248]),
        (186, [2575, 2576, 3564, 10248]),
    ]
    .into_iter()
    .enumerate()
    {
        for (tier, spell) in spells.into_iter().enumerate() {
            let id = 5_090_800 + (profession * 4 + tier) as u32;
            let cap = (tier as u32 + 1) * 75;
            wrapper(&shard, id, spell);
            offer(&shard, id, id, line, cap);
            shard.insert_row(
                "game_skill_ability",
                &[("id", &id), ("spell_id", &spell), ("skill_line", &line)],
            );
            shard.assert_call("gw_trainer_buy", &[&actor("1"), &npc, &id.to_string()]);
            assert_learned(&shard, spell, line, cap);
            assert!(shard.query_rows(&format!("SELECT spell_id FROM game_player_spell WHERE character_guid = 1 AND spell_id = {id}")).is_empty());
        }
    }
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_known_taught_spell_makes_a_skill_grant_gray_even_without_the_skill() {
    use lyracore_shared::trainer::TrainerRefusal;
    let (shard, npc) = fixture("trainer-known-without-skill");
    wrapper(&shard, 5_090_900, 2259);
    offer(&shard, 5_090_900, 5_090_900, 171, 75);
    let mut wire = open_world(&shard);
    shard.assert_call("debug_learn_spell", &["1", "2259"]);
    assert_eq!(listed_entry(&mut wire, &npc, 5_090_900).1, 2);
    refused_buy(
        &shard,
        &npc,
        5_090_900,
        TrainerRefusal::AlreadyKnown.as_tag(),
    );
    assert!(skill_row(&shard, 171).is_empty());
}

fn money(shard: &Standalone) -> u64 {
    shard.query_rows("SELECT money FROM game_world_entity WHERE guid = 1")[0]["money"]
        .parse()
        .unwrap()
}

fn buy(shard: &Standalone, npc: &str, spell: u32) {
    shard.assert_call("gw_trainer_buy", &[&actor("1"), npc, &spell.to_string()]);
}

fn refused_buy(shard: &Standalone, npc: &str, spell: u32, tag: &str) {
    let money_before = money(shard);
    let output = shard.call("gw_trainer_buy", &[&actor("1"), npc, &spell.to_string()]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.status.success(), "{text}");
    assert!(text.contains(tag), "{text}");
    assert_eq!(money(shard), money_before);
}

fn knows(shard: &Standalone, spell: u32) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_player_spell WHERE character_guid = 1 AND spell_id = {spell}"
        ))
        .is_empty()
}

fn skill_row(shard: &Standalone, line: u32) -> Vec<std::collections::BTreeMap<String, String>> {
    shard.query_rows(&format!(
        "SELECT current,max_rank FROM game_player_skill WHERE character_guid = 1 AND skill_line = {line}"
    ))
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_recipe_is_refused_below_its_skill_requirement_and_learnable_at_it() {
    use lyracore_shared::trainer::TrainerRefusal;
    const RECIPE: u32 = 5_091_101;
    const TAILORING: u32 = 197;
    let (shard, npc) = fixture("trainer-recipe-skill");
    offer_requiring(&shard, 5_091_101, RECIPE, (0, 75), (TAILORING, 50));

    refused_buy(&shard, &npc, RECIPE, TrainerRefusal::SkillTooLow.as_tag());
    shard.assert_call("debug_set_skill", &["1", "197", "49"]);
    refused_buy(&shard, &npc, RECIPE, TrainerRefusal::SkillTooLow.as_tag());
    assert!(!knows(&shard, RECIPE));

    shard.assert_call("debug_set_skill", &["1", "197", "50"]);
    let money_before = money(&shard);
    buy(&shard, &npc, RECIPE);
    assert!(knows(&shard, RECIPE));
    assert_eq!(money(&shard), money_before - 10);
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_permanent_skill_bonus_counts_toward_a_required_skill() {
    use lyracore_shared::trainer::TrainerRefusal;
    const RECIPE: u32 = 5_091_111;
    const BONUS: u32 = 5_091_112;
    const TAILORING: u32 = 197;
    let (shard, npc) = fixture("trainer-permanent-skill-bonus");
    offer_requiring(&shard, 5_091_111, RECIPE, (0, 75), (TAILORING, 50));
    shard.assert_call("debug_set_skill", &["1", "197", "45"]);
    refused_buy(&shard, &npc, RECIPE, TrainerRefusal::SkillTooLow.as_tag());

    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &BONUS),
            ("name", &"Trainer permanent skill bonus fixture"),
            ("duration_ms", &600_000),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(BONUS, 0)),
            ("spell_id", &BONUS),
            ("kind", &A_MOD_SKILL),
            ("base_points", &10),
            ("target", &T_SELF),
            ("p_0", &TAILORING),
            ("p_1", &1),
        ],
    );
    shard.assert_call("debug_force_cast", &["1", &BONUS.to_string()]);
    buy(&shard, &npc, RECIPE);
    assert!(knows(&shard, RECIPE));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_third_primary_profession_is_refused_while_a_secondary_one_and_a_later_rank_are_not() {
    use lyracore_shared::trainer::TrainerRefusal;
    const ALCHEMY: (u32, u32) = (171, 75);
    const BLACKSMITHING: (u32, u32) = (164, 75);
    const MINING: (u32, u32) = (186, 75);
    const COOKING: (u32, u32) = (185, 75);
    const JOURNEYMAN_ALCHEMY: (u32, u32) = (171, 150);
    let (shard, npc) = fixture("trainer-primary-limit");
    let offers = [
        (5_091_201, ALCHEMY),
        (5_091_202, BLACKSMITHING),
        (5_091_203, MINING),
        (5_091_204, COOKING),
        (5_091_205, JOURNEYMAN_ALCHEMY),
    ];
    for (spell, line_and_cap) in offers {
        offer_requiring(&shard, spell, spell, line_and_cap, (0, 0));
    }

    buy(&shard, &npc, 5_091_201);
    buy(&shard, &npc, 5_091_202);
    refused_buy(
        &shard,
        &npc,
        5_091_203,
        TrainerRefusal::PrimaryProfessionLimit.as_tag(),
    );
    assert!(skill_row(&shard, 186).is_empty());

    buy(&shard, &npc, 5_091_204);
    assert_eq!(skill_row(&shard, 185).len(), 1);
    buy(&shard, &npc, 5_091_205);
    assert_eq!(skill_row(&shard, 171)[0]["max_rank"], "150");
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_line_zero_wrapper_uses_the_taught_profession_rank_for_listing_and_purchase() {
    use lyracore_shared::spell::taxonomy::E_SCRIPTED;
    use lyracore_shared::trainer::TrainerRefusal;
    let (shard, npc) = fixture("trainer-taught-profession");
    for (id, spell, line, first, rank) in [
        (5_091_211, 2259, 171, 2259, 1),
        (5_091_212, 2575, 186, 2575, 1),
        (5_091_213, 3101, 171, 2259, 2),
        (5_091_214, 2550, 185, 2550, 1),
    ] {
        wrapper(&shard, id, spell);
        offer(&shard, id, id, 0, 75);
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 1)),
                ("spell_id", &spell),
                ("effect_index", &1),
                ("kind", &E_SCRIPTED),
                ("base_points", &rank),
                ("p_0", &line),
                ("p_1", &118),
            ],
        );
        shard.insert_row(
            "game_spell_chain",
            &[
                ("spell_id", &spell),
                ("prev_spell", &if rank == 1 { 0 } else { first }),
                ("first_spell", &first),
                ("rank", &rank),
            ],
        );
    }
    let mut wire = open_world(&shard);
    shard.assert_call("debug_learn_profession", &["1", "164", "75"]);
    assert_eq!(listed_entry(&mut wire, &npc, 5_091_211).4, [1, 1]);
    buy(&shard, &npc, 5_091_211);
    assert_learned(&shard, 2259, 171, 75);
    let mining = listed_entry(&mut wire, &npc, 5_091_212);
    assert_eq!((mining.1, mining.4), (0, [0, 1]));
    refused_buy(
        &shard,
        &npc,
        5_091_212,
        TrainerRefusal::PrimaryProfessionLimit.as_tag(),
    );
    assert!(!knows(&shard, 2575));
    assert!(skill_row(&shard, 186).is_empty());
    for id in [5_091_213, 5_091_214] {
        assert_eq!(listed_entry(&mut wire, &npc, id).4, [0, 0]);
        buy(&shard, &npc, id);
    }
    assert_learned(&shard, 3101, 171, 150);
    assert_learned(&shard, 2550, 185, 75);
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_higher_rank_is_refused_until_the_previous_rank_is_known() {
    use lyracore_shared::trainer::TrainerRefusal;
    const FIRST: u32 = 5_091_301;
    const SECOND: u32 = 5_091_302;
    let (shard, npc) = fixture("trainer-previous-rank");
    offer(&shard, 5_091_301, FIRST, 0, 75);
    offer(&shard, 5_091_302, SECOND, 0, 75);
    shard.insert_row(
        "game_spell_chain",
        &[
            ("spell_id", &SECOND),
            ("prev_spell", &FIRST),
            ("first_spell", &FIRST),
            ("rank", &2),
        ],
    );

    refused_buy(
        &shard,
        &npc,
        SECOND,
        TrainerRefusal::PreviousRankMissing.as_tag(),
    );
    buy(&shard, &npc, FIRST);
    buy(&shard, &npc, SECOND);
    assert!(knows(&shard, SECOND));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn an_offer_is_refused_until_its_required_additional_spell_is_known() {
    use lyracore_shared::trainer::TrainerRefusal;
    const GREATER: u32 = 5_091_501;
    const LESSER: u32 = 5_091_502;
    let (shard, npc) = fixture("trainer-required-spell");
    offer(&shard, 5_091_501, GREATER, 0, 75);
    shard.insert_row(
        "game_spell_chain",
        &[
            ("spell_id", &GREATER),
            ("prev_spell", &0),
            ("first_spell", &GREATER),
            ("rank", &1),
            ("req_spell", &LESSER),
        ],
    );

    refused_buy(
        &shard,
        &npc,
        GREATER,
        TrainerRefusal::RequiredSpellMissing.as_tag(),
    );
    assert!(!knows(&shard, GREATER));

    shard.assert_call("debug_learn_spell", &["1", &LESSER.to_string()]);
    buy(&shard, &npc, GREATER);
    assert!(knows(&shard, GREATER));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_pet_learn_wrapper_is_refused_without_charging_or_teaching_the_character() {
    use lyracore_shared::spell::taxonomy::{E_SCRIPTED, T_CASTER_PET};
    use lyracore_shared::trainer::TrainerRefusal;
    // vmangos spell 23100 Dash teaches 23099 to the pet.
    const WRAPPER: u32 = 5_091_401;
    const TRIGGER: u32 = 5_091_402;
    let (shard, npc) = fixture("trainer-pet-learn");
    offer(&shard, 5_091_401, WRAPPER, 0, 0);
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(WRAPPER, 0)),
            ("spell_id", &WRAPPER),
            ("kind", &E_SCRIPTED),
            ("target", &T_CASTER_PET),
            ("trigger_spell", &TRIGGER),
        ],
    );
    let mut wire = open_world(&shard);
    let spells_before =
        shard.query_rows("SELECT spell_id FROM game_player_spell WHERE character_guid = 1");

    assert!(listed_among(&mut wire, &npc, &[WRAPPER]).is_empty());
    refused_buy(&shard, &npc, WRAPPER, TrainerRefusal::Unavailable.as_tag());
    assert_failed_learning_cast(&shard, &mut wire, &npc, WRAPPER);

    assert_eq!(
        shard.query_rows("SELECT spell_id FROM game_player_spell WHERE character_guid = 1"),
        spells_before
    );
}

const TRAINER_TEMPLATE: u32 = 5_091_601;
const STORMWIND_FACTION: u32 = 72;
const FIXTURE_FACTION: u32 = 50900;
const NON_CAPITAL_FACTION: u32 = 5_091_602;
const CMSG_TRAINER_LIST: u32 = 0x1b0;
const SMSG_TRAINER_LIST: u16 = 0x1b1;
const SMSG_GOSSIP_MESSAGE: u16 = 0x17d;
const TRAINER_SPELL_BYTES: usize = 38;
const TRAINER_LIST_HEADER_BYTES: usize = 16;

fn trainer_serves_for(shard: &Standalone, npc: &str, faction: u32) {
    shard.insert_row(
        "game_faction_template",
        &[("id", &TRAINER_TEMPLATE), ("faction", &faction)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {TRAINER_TEMPLATE} WHERE guid = {npc}"
    ));
}

fn price(shard: &Standalone, offer_id: u32, cost: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_trainer_spell SET cost = {cost} WHERE id = {offer_id}"
    ));
}

fn set_money(shard: &Standalone, money: u32) {
    shard.assert_call("debug_set_money", &["1", &money.to_string()]);
}

type Listed = (u32, u8, u32, [u32; 3], [u32; 2], u8);

fn open_world(shard: &Standalone) -> support::ReducerConnection {
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    wire.drain_packets();
    wire
}

/// The trainer's list as (spell, state, cost, required spells, profession flags, level). The connection stays open:
/// dropping it logs the Character out.
fn listed(wire: &mut support::ReducerConnection, npc: &str) -> Vec<Listed> {
    let npc: u64 = npc.parse().unwrap();
    let packets = wire
        .call(
            "native_world_receive",
            json!([CMSG_TRAINER_LIST, npc.to_le_bytes().to_vec()]),
        )
        .unwrap()
        .packets()
        .to_vec();
    let list = packets
        .iter()
        .find(|packet| packet.opcode == Some(SMSG_TRAINER_LIST))
        .expect("the trainer answers with its list");
    let word = |at: usize| u32::from_le_bytes(list.body[at..at + 4].try_into().unwrap());
    let count = word(12) as usize;
    (0..count)
        .map(|index| {
            let at = TRAINER_LIST_HEADER_BYTES + index * TRAINER_SPELL_BYTES;
            (
                word(at),
                list.body[at + 4],
                word(at + 5),
                [word(at + 26), word(at + 30), word(at + 34)],
                [word(at + 9), word(at + 13)],
                list.body[at + 17],
            )
        })
        .collect()
}

fn listed_entry(wire: &mut support::ReducerConnection, npc: &str, spell: u32) -> Listed {
    listed(wire, npc)
        .into_iter()
        .find(|entry| entry.0 == spell)
        .unwrap_or_else(|| panic!("the list offers spell {spell}"))
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_trainer_uses_its_own_greeting_then_the_server_default_and_keeps_offer_order() {
    let (shard, npc) = fixture("trainer-greeting");
    offer(&shard, 5_091_880, 5_091_882, 0, 75);
    offer(&shard, 5_091_881, 5_091_881, 0, 75);
    let mut wire = open_world(&shard);
    let request = npc.parse::<u64>().unwrap().to_le_bytes();
    let greeting = |wire: &mut support::ReducerConnection| {
        let result = wire
            .call("native_world_receive", json!([CMSG_TRAINER_LIST, request]))
            .unwrap();
        let body = &result
            .packets()
            .iter()
            .find(|packet| packet.opcode == Some(SMSG_TRAINER_LIST))
            .unwrap()
            .body;
        let count = u32::from_le_bytes(body[12..16].try_into().unwrap()) as usize;
        body[TRAINER_LIST_HEADER_BYTES + count * TRAINER_SPELL_BYTES..].to_vec()
    };
    assert_eq!(greeting(&mut wire), b"Hello! Ready for some training?\0");
    shard.insert_row(
        "game_trainer_greeting",
        &[("trainer_entry", &0), ("greeting", &"Ready?")],
    );
    assert_eq!(greeting(&mut wire), b"Ready?\0");
    shard.insert_row(
        "game_trainer_greeting",
        &[
            ("trainer_entry", &PROFESSION_TRAINER_ENTRY),
            ("greeting", &"Welcome, $N!"),
        ],
    );
    assert_eq!(greeting(&mut wire), b"Welcome, $N!\0");
    assert_eq!(
        listed_among(&mut wire, &npc, &[5_091_881, 5_091_882]),
        [5_091_882, 5_091_881]
    );
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_profession_trainer_requires_its_specialization_before_listing_or_teaching() {
    const OFFER: u32 = 5_092_201;
    const TAUGHT: u32 = 5_092_202;
    let (shard, npc) = fixture("trainer-specialization");
    taught_offer(&shard, OFFER, TAUGHT);
    shard.insert_row(
        "game_trainer_prerequisite",
        &[
            ("trainer_entry", &PROFESSION_TRAINER_ENTRY),
            ("spell_id", &9787),
        ],
    );
    let mut wire = open_world(&shard);
    let mut request = npc.parse::<u64>().unwrap().to_le_bytes().to_vec();
    let mut menu = request.clone();
    menu.extend(11031_u32.to_le_bytes());
    menu.extend([0; 8]);
    let result = wire
        .call("native_world_receive", json!([CMSG_TRAINER_LIST, request]))
        .unwrap();
    assert!(result
        .packets()
        .iter()
        .any(|packet| packet.opcode == Some(SMSG_GOSSIP_MESSAGE) && packet.body == menu));
    assert!(!result
        .packets()
        .iter()
        .any(|packet| packet.opcode == Some(SMSG_TRAINER_LIST)));

    let before = money(&shard);
    request.extend(OFFER.to_le_bytes());
    let error = wire
        .call(
            "native_world_receive",
            json!([CMSG_TRAINER_BUY_SPELL, request]),
        )
        .expect_err("missing Weaponsmith");
    let replies: Vec<(u16, Vec<u8>)> =
        serde_json::from_str(error.strip_prefix("native_reply:").expect(&error)).unwrap();
    request.extend(TRAIN_FAIL_UNAVAILABLE.to_le_bytes());
    assert_eq!(
        replies,
        [
            (SMSG_GOSSIP_MESSAGE, menu),
            (SMSG_TRAINER_BUY_FAILED, request)
        ]
    );
    assert_eq!(money(&shard), before);
    assert!(!knows(&shard, TAUGHT));

    // An authored restriction overrides the source prerequisite until cleared.
    shard.assert_sql(&format!("UPDATE game_creature_template SET trainer_spell = 9788 WHERE entry = {PROFESSION_TRAINER_ENTRY}"));
    shard.assert_call("debug_learn_spell", &["1", "9787"]);
    refused_buy(
        &shard,
        &npc,
        OFFER,
        lyracore_shared::trainer::TrainerRefusal::Unavailable.as_tag(),
    );
    shard.assert_sql(&format!("UPDATE game_creature_template SET trainer_spell = 0 WHERE entry = {PROFESSION_TRAINER_ENTRY}"));
    assert_eq!(listed_entry(&mut wire, &npc, OFFER).1, 0);
    buy(&shard, &npc, OFFER);
    assert!(knows(&shard, TAUGHT));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_zero_level_offer_uses_the_taught_spells_level_for_list_and_purchase() {
    const OFFER: u32 = 5_092_203;
    const TAUGHT: u32 = 5_092_204;
    let (shard, npc) = fixture("trainer-taught-level");
    taught_offer(&shard, OFFER, TAUGHT);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &TAUGHT),
            ("name", &"Trainer ability"),
            ("spell_level", &20),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_trainer_spell SET required_level = 0 WHERE id = {OFFER}"
    ));
    let mut wire = open_world(&shard);
    shard.assert_call("debug_set_level", &["1", "19"]);
    let entry = listed_entry(&mut wire, &npc, OFFER);
    assert_eq!((entry.1, entry.5), (1, 20));
    refused_crafted_buy(&shard, &mut wire, &npc, OFFER);
    assert!(!knows(&shard, TAUGHT));
    shard.assert_call("debug_set_level", &["1", "20"]);
    assert_eq!(listed_entry(&mut wire, &npc, OFFER).1, 0);
    buy(&shard, &npc, OFFER);
    assert!(knows(&shard, TAUGHT));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_trainer_without_offers_sends_no_list_or_class_refusal() {
    let (shard, npc) = fixture("trainer-empty");
    let mut wire = open_world(&shard);
    let guid = npc.parse::<u64>().unwrap().to_le_bytes().to_vec();
    assert!(!listed(&mut wire, &npc).is_empty());
    shard.assert_sql(&format!(
        "DELETE FROM game_trainer_spell WHERE trainer_entry = {PROFESSION_TRAINER_ENTRY}"
    ));
    for trainer_type in [2, 0] {
        shard.assert_sql(&format!("UPDATE game_creature_template SET trainer_type = {trainer_type}, trainer_class = 8 WHERE entry = {PROFESSION_TRAINER_ENTRY}"));
        let reply = wire
            .call("native_world_receive", json!([CMSG_TRAINER_LIST, guid]))
            .unwrap();
        assert!(!reply
            .packets()
            .iter()
            .any(|packet| matches!(packet.opcode, Some(SMSG_TRAINER_LIST | SMSG_GOSSIP_MESSAGE))));
    }
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn an_honored_character_buys_and_lists_a_spell_for_ten_percent_less() {
    use lyracore_shared::trainer::TrainerRefusal;
    const SPELL: u32 = 5_091_601;
    let (shard, npc) = fixture("trainer-honored-discount");
    trainer_serves_for(&shard, &npc, FIXTURE_FACTION);
    offer(&shard, 5_091_601, SPELL, 0, 75);
    price(&shard, 5_091_601, 1000);
    set_money(&shard, 950);
    let mut wire = open_world(&shard);

    assert_eq!(listed_entry(&mut wire, &npc, SPELL).2, 1000);
    refused_buy(&shard, &npc, SPELL, TrainerRefusal::NotEnoughMoney.as_tag());

    shard.assert_call(
        "debug_grant_reputation",
        &["1", &FIXTURE_FACTION.to_string(), "9000"],
    );
    assert_eq!(
        listed_entry(&mut wire, &npc, SPELL).2,
        900,
        "vmangos SendTrainerSpellHelper"
    );
    buy(&shard, &npc, SPELL);
    assert!(knows(&shard, SPELL));
    assert_eq!(money(&shard), 50, "vmangos HandleTrainerBuySpellOpcode");
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_rank_three_character_pays_a_capital_trainer_ten_percent_less() {
    const SECOND_RANK_SPELL: u32 = 5_091_611;
    const THIRD_RANK_SPELL: u32 = 5_091_612;
    let (shard, npc) = fixture("trainer-rank-discount");
    trainer_serves_for(&shard, &npc, STORMWIND_FACTION);
    for (id, spell) in [
        (5_091_611, SECOND_RANK_SPELL),
        (5_091_612, THIRD_RANK_SPELL),
    ] {
        offer(&shard, id, spell, 0, 75);
        price(&shard, id, 1000);
    }
    set_money(&shard, 100_000);

    // Rank byte 6, the second rank, pays the full cost.
    shard.assert_call("debug_set_honor", &["1", "2000.0", "0", "0"]);
    buy(&shard, &npc, SECOND_RANK_SPELL);
    assert_eq!(money(&shard), 99_000);

    shard.assert_call("debug_set_honor", &["1", "5000.0", "0", "0"]);
    buy(&shard, &npc, THIRD_RANK_SPELL);
    assert_eq!(money(&shard), 99_000 - 900);
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_trainer_outside_the_capitals_gives_no_rank_discount() {
    const SPELL: u32 = 5_091_621;
    let (shard, npc) = fixture("trainer-rank-other-faction");
    trainer_serves_for(&shard, &npc, NON_CAPITAL_FACTION);
    offer(&shard, 5_091_621, SPELL, 0, 75);
    price(&shard, 5_091_621, 1000);
    set_money(&shard, 100_000);
    shard.assert_call("debug_set_honor", &["1", "10000.0", "0", "0"]);

    buy(&shard, &npc, SPELL);
    assert_eq!(money(&shard), 99_000);
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_skill_line_offer_lists_and_enforces_its_required_spell() {
    use lyracore_shared::trainer::TrainerRefusal;
    const OFFER: u32 = 5_091_631;
    const TRIGGER: u32 = 5_091_632;
    const LESSER: u32 = 5_091_633;
    const ALCHEMY: u32 = 171;
    let (shard, npc) = fixture("trainer-skill-line-required-spell");
    wrapper(&shard, OFFER, TRIGGER);
    offer(&shard, 5_091_631, OFFER, ALCHEMY, 75);
    shard.insert_row(
        "game_skill_ability",
        &[
            ("id", &OFFER),
            ("spell_id", &TRIGGER),
            ("skill_line", &ALCHEMY),
        ],
    );
    shard.insert_row(
        "game_spell_chain",
        &[
            ("spell_id", &TRIGGER),
            ("prev_spell", &0),
            ("first_spell", &TRIGGER),
            ("rank", &1),
            ("req_spell", &LESSER),
        ],
    );

    let mut wire = open_world(&shard);
    let listed = listed_entry(&mut wire, &npc, OFFER);
    assert_eq!(listed.1, 1, "an unmet required spell lists the offer red");
    assert_eq!(listed.3, [LESSER, 0, 0], "vmangos SendTrainerSpellHelper");
    refused_buy(
        &shard,
        &npc,
        OFFER,
        TrainerRefusal::RequiredSpellMissing.as_tag(),
    );
    assert!(!knows(&shard, TRIGGER));

    shard.assert_call("debug_learn_spell", &["1", &LESSER.to_string()]);
    assert_eq!(listed_entry(&mut wire, &npc, OFFER).1, 0);
    buy(&shard, &npc, OFFER);
    assert!(knows(&shard, TRIGGER));
    assert_eq!(skill_row(&shard, ALCHEMY).len(), 1);
}

fn riding_fixture(name: &str) -> (Standalone, String) {
    const APPRENTICE: u32 = 33389;
    const APPRENTICE_TAUGHT: u32 = 33388;
    const JOURNEYMAN: u32 = 33392;
    const JOURNEYMAN_TAUGHT: u32 = 33391;
    let (shard, npc) = fixture(name);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET trainer_type = {} WHERE entry = {PROFESSION_TRAINER_ENTRY}",
        lyracore_shared::trainer::trainer_type::MOUNTS
    ));
    wrapper(&shard, APPRENTICE, APPRENTICE_TAUGHT);
    wrapper(&shard, JOURNEYMAN, JOURNEYMAN_TAUGHT);
    offer(&shard, 5_091_641, APPRENTICE, RIDING, 75);
    offer(&shard, 5_091_642, JOURNEYMAN, RIDING, 150);
    shard.insert_row(
        "game_spell_chain",
        &[
            ("spell_id", &JOURNEYMAN_TAUGHT),
            ("prev_spell", &APPRENTICE_TAUGHT),
            ("first_spell", &APPRENTICE_TAUGHT),
            ("rank", &2),
            ("req_spell", &0),
        ],
    );
    (shard, npc)
}

const RIDING: u32 = 762;

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_profession_trainer_neither_lists_nor_sells_riding() {
    const OFFER: u32 = 5_091_643;
    let (shard, npc) = fixture("trainer-wrong-riding");
    offer(&shard, OFFER, OFFER, RIDING, 75);
    let mut wire = open_world(&shard);
    assert!(listed_among(&mut wire, &npc, &[OFFER]).is_empty());
    refused_purchase(&shard, &mut wire, &npc, OFFER, TRAIN_FAIL_UNAVAILABLE);
    assert!(!knows(&shard, OFFER));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn journeyman_riding_is_bought_after_apprentice_riding_taught_its_spell() {
    use lyracore_shared::trainer::TrainerRefusal;
    let (shard, npc) = riding_fixture("trainer-riding-tiers");

    refused_buy(
        &shard,
        &npc,
        33392,
        TrainerRefusal::PreviousRankMissing.as_tag(),
    );
    buy(&shard, &npc, 33389);
    assert!(
        knows(&shard, 33388),
        "vmangos: Apprentice Riding teaches 33388"
    );
    buy(&shard, &npc, 33392);
    assert!(knows(&shard, 33391));
    assert_eq!(skill_row(&shard, RIDING)[0]["max_rank"], "150");
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn riding_skill_alone_neither_marks_apprentice_known_nor_unlocks_journeyman() {
    use lyracore_shared::trainer::TrainerRefusal;
    let (shard, npc) = riding_fixture("trainer-riding-skill-only");
    let mut wire = open_world(&shard);
    shard.assert_call("debug_learn_riding", &["1", "75"]);
    assert!(!knows(&shard, 33388));
    assert_eq!(listed_entry(&mut wire, &npc, 33389).1, 0);
    assert_eq!(listed_entry(&mut wire, &npc, 33392).1, 1);
    refused_buy(
        &shard,
        &npc,
        33392,
        TrainerRefusal::PreviousRankMissing.as_tag(),
    );
    assert_eq!(skill_row(&shard, RIDING)[0]["max_rank"], "75");
    buy(&shard, &npc, 33389);
    assert_eq!(listed_entry(&mut wire, &npc, 33389).1, 2);
    buy(&shard, &npc, 33392);
    assert_eq!(skill_row(&shard, RIDING)[0]["max_rank"], "150");
}

fn mount_auras(shard: &Standalone) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = {FIXTURE_MOUNT_SPELL}"
        ))
        .len()
}

fn mount_display(shard: &Standalone) -> String {
    shard.query_rows("SELECT mount_display_id FROM game_world_entity WHERE guid = 1")[0]
        ["mount_display_id"]
        .clone()
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_trainer_purchase_dismounts_the_buyer() {
    const RECIPE: u32 = 5_091_901;
    let (shard, npc) = fixture("trainer-dismount");
    offer(&shard, RECIPE, RECIPE, 0, 75);
    let mut wire = open_world(&shard);
    shard.assert_call("debug_force_cast", &["1", &FIXTURE_MOUNT_SPELL.to_string()]);
    assert_eq!(mount_auras(&shard), 2);

    let money_before = money(&shard);
    set_money(&shard, 0);
    refused_purchase(&shard, &mut wire, &npc, RECIPE, TRAIN_FAIL_NOT_ENOUGH_MONEY);
    assert_eq!(mount_auras(&shard), 2);
    set_money(&shard, money_before as u32);
    buy(&shard, &npc, RECIPE);
    assert_eq!(mount_auras(&shard), 0);
    assert_eq!(mount_display(&shard), "0");
    assert_eq!(money(&shard), money_before - 10);
}

fn two_learn_wrapper(shard: &Standalone, spell: u32, first: u32, second: u32) {
    wrapper(shard, spell, first);
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 1)),
            ("spell_id", &spell),
            ("effect_index", &1),
            ("kind", &lyracore_shared::spell::taxonomy::E_LEARN_SPELL),
            ("trigger_spell", &second),
        ],
    );
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_two_learn_offer_teaches_both_spells_and_unlocks_the_second_spells_next_rank() {
    use lyracore_shared::trainer::TrainerRefusal;
    const WRAPPER: u32 = 5_092_001;
    const FIRST: u32 = 5_092_002;
    const SECOND: u32 = 5_092_003;
    const NEXT_RANK: u32 = 5_092_004;
    let (shard, npc) = fixture("trainer-two-learn");
    two_learn_wrapper(&shard, WRAPPER, FIRST, SECOND);
    offer(&shard, WRAPPER, WRAPPER, 0, 75);
    offer(&shard, NEXT_RANK, NEXT_RANK, 0, 75);
    shard.insert_row(
        "game_spell_chain",
        &[
            ("spell_id", &NEXT_RANK),
            ("prev_spell", &SECOND),
            ("first_spell", &SECOND),
            ("rank", &2),
        ],
    );

    buy(&shard, &npc, WRAPPER);
    assert!(knows(&shard, FIRST));
    assert!(knows(&shard, SECOND));
    refused_buy(&shard, &npc, WRAPPER, TrainerRefusal::AlreadyKnown.as_tag());
    buy(&shard, &npc, NEXT_RANK);
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn the_publish_repair_teaches_a_holder_the_learn_target_its_purchase_missed() {
    // Judgement's offer, one of the two the repair reads.
    const WRAPPER: u32 = 10321;
    const FIRST: u32 = 20271;
    const SECOND: u32 = 21084;
    let (shard, _) = fixture("trainer-learn-repair");
    two_learn_wrapper(&shard, WRAPPER, FIRST, SECOND);

    shard.assert_call("debug_repair_after_publish", &[]);
    assert!(
        !knows(&shard, SECOND),
        "a Character without the first learns nothing"
    );

    shard.assert_call("debug_learn_spell", &["1", &FIRST.to_string()]);
    shard.assert_call("debug_repair_after_publish", &[]);
    assert!(knows(&shard, SECOND));
}

fn assert_failed_learning_cast(
    shard: &Standalone,
    wire: &mut support::ReducerConnection,
    npc: &str,
    spell: u32,
) {
    shard.assert_call("debug_force_cast", &["1", &FIXTURE_MOUNT_SPELL.to_string()]);
    assert_eq!(mount_auras(shard), 2);
    let money_before = money(shard);
    let mut request = npc.parse::<u64>().unwrap().to_le_bytes().to_vec();
    request.extend(spell.to_le_bytes());
    let result = wire
        .call(
            "native_world_receive",
            json!([CMSG_TRAINER_BUY_SPELL, request.clone()]),
        )
        .expect("the interaction commits even though the learning cast fails");
    request.extend(TRAIN_FAIL_UNAVAILABLE.to_le_bytes());
    assert!(result
        .packets()
        .iter()
        .any(|packet| packet.opcode == Some(SMSG_TRAINER_BUY_FAILED) && packet.body == request));
    assert_eq!(money(shard), money_before);
    assert_eq!(mount_auras(shard), 0);
    assert_eq!(mount_display(shard), "0");
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_failed_learning_cast_dismounts_without_charging_or_teaching() {
    const OFFER: u32 = 5_092_101;
    const TAUGHT: u32 = 5_092_102;
    let (shard, npc) = fixture("trainer-cast-failed");
    taught_offer(&shard, OFFER, TAUGHT);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &OFFER),
            ("name", &"Trainer learning spell"),
            ("min_target_level", &61),
        ],
    );
    let mut wire = open_world(&shard);
    assert_failed_learning_cast(&shard, &mut wire, &npc, OFFER);
    assert!(!knows(&shard, TAUGHT));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET min_target_level = 1 WHERE spell_id = {OFFER}"
    ));
    buy(&shard, &npc, OFFER);
    assert!(knows(&shard, TAUGHT));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_dead_buyer_cannot_cast_a_self_taught_lesson() {
    const OFFER: u32 = 5_092_105;
    const TAUGHT: u32 = 5_092_106;
    let (shard, npc) = fixture("trainer-dead");
    taught_offer(&shard, OFFER, TAUGHT);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &OFFER),
            ("name", &"Lesson"),
            ("visual_id", &222),
        ],
    );
    let mut wire = open_world(&shard);
    // Allow ghosts to interact with this trainer so the self-cast reaches the caster check.
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET type_flags = 2 WHERE entry = {PROFESSION_TRAINER_ENTRY}"
    ));
    shard.assert_sql("UPDATE game_world_entity SET dead = true, health = 0 WHERE guid = 1");
    assert_eq!(listed_entry(&mut wire, &npc, OFFER).1, 0);
    refused_buy(
        &shard,
        &npc,
        OFFER,
        lyracore_shared::trainer::TrainerRefusal::Unavailable.as_tag(),
    );
    assert!(!knows(&shard, TAUGHT));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_collision_wall_blocks_training_before_dismount_or_payment() {
    use lyracore_shared::terrain::cell_index;
    use lyracore_shared::vmap::{encode, TriClass, VmapTri};
    const OFFER: u32 = 5_092_107;
    let (shard, npc) = fixture("trainer-collision");
    offer(&shard, OFFER, OFFER, 0, 75);
    let mut wire = open_world(&shard);
    let player =
        &shard.query_rows("SELECT map_id, x, y, z FROM game_world_entity WHERE guid = 1")[0];
    let [x, y, z] = ["x", "y", "z"].map(|axis| support::number::<f32>(player, axis));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {}, y = {y} WHERE guid = {npc}",
        x + 4.0
    ));
    let wall = x + 2.0;
    let cell = (cell_index(wall).unwrap(), cell_index(y).unwrap());
    // A ray between feet passes under this wall. The trainer's sight ray hits it.
    let blob = encode(&[VmapTri {
        verts: [
            [wall, y - 5.0, z + 0.25],
            [wall, y + 5.0, z + 0.25],
            [wall, y, z + 10.0],
        ],
        class: TriClass::Wmo {
            group_id: 1,
            mogp_flags: 0,
        },
    }]);
    support::import_vmap_cell(&shard, 901, support::number(player, "map_id"), cell, &blob);
    shard.assert_call("approve_initial_vmap_import", &["[901]"]);
    assert_eq!(listed_entry(&mut wire, &npc, OFFER).1, 0);
    shard.assert_call("debug_force_cast", &["1", &FIXTURE_MOUNT_SPELL.to_string()]);
    assert_eq!(mount_auras(&shard), 2);
    refused_purchase(&shard, &mut wire, &npc, OFFER, TRAIN_FAIL_UNAVAILABLE);
    assert_eq!(mount_auras(&shard), 2);
    assert!(!knows(&shard, OFFER));

    // Keep the distance and the active models, but put the trainer on the clear side.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {} WHERE guid = {npc}",
        x - 4.0
    ));
    buy(&shard, &npc, OFFER);
    assert!(knows(&shard, OFFER));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_trainer_in_interaction_range_teaches_through_a_blocked_sight_grid() {
    const OFFER: u32 = 5_092_103;
    const TAUGHT: u32 = 5_092_104;
    let (shard, npc) = fixture_with_trainer_offset("trainer-wall", 4);
    // A SQL move beyond the home leash can leave a return spline active across later SQL moves.
    let far_npc = spawn_trainer(&shard, 20, 3);
    taught_offer(&shard, OFFER, TAUGHT);
    shard.insert_row("game_spell", &[("spell_id", &OFFER), ("name", &"Lesson")]);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET target = {} WHERE spell_id = {OFFER}",
        lyracore_shared::spell::taxonomy::T_TARGET_ALLY
    ));
    let mut wire = open_world(&shard);
    refused_purchase(&shard, &mut wire, &far_npc, OFFER, TRAIN_FAIL_UNAVAILABLE);
    assert!(!knows(&shard, TAUGHT));

    shard.assert_call("debug_raise_wall", &["1", "2.0"]);
    // Global rays still fall back to the blocked grid on a map without collision models.
    shard.assert_sql("UPDATE game_config SET vmap_enabled = true WHERE id = 0");
    let (_, state, cost, ..) = listed_entry(&mut wire, &npc, OFFER);
    assert_eq!((state, cost), (0, 10));
    let before = money(&shard);
    let mut request = npc.parse::<u64>().unwrap().to_le_bytes().to_vec();
    request.extend(OFFER.to_le_bytes());
    let result = wire
        .call(
            "native_world_receive",
            json!([CMSG_TRAINER_BUY_SPELL, request]),
        )
        .unwrap();
    let packets = result.packets();
    assert!(packets.iter().any(|packet| {
        packet.opcode == Some(SMSG_TRAINER_BUY_SUCCEEDED) && packet.body == request
    }));
    for opcode in [0x0131, 0x0132] {
        // SMSG_SPELL_START and SMSG_SPELL_GO
        assert!(packets.iter().any(|packet| packet.opcode == Some(opcode)));
    }
    assert_eq!(money(&shard), before - u64::from(cost));
    assert!(knows(&shard, TAUGHT));
    assert_eq!(listed_entry(&mut wire, &npc, OFFER).1, 2);
}

const TRAIN_FAIL_UNAVAILABLE: u32 = 0;
const TRAIN_FAIL_NOT_ENOUGH_MONEY: u32 = 1;
const CMSG_TRAINER_BUY_SPELL: u32 = 0x1b2;
const SMSG_TRAINER_BUY_SUCCEEDED: u16 = 0x1b3;
const SMSG_TRAINER_BUY_FAILED: u16 = 0x1b4;
const TRAIN_FAIL_NOT_ENOUGH_SKILL: u32 = 2;
const HUMAN: u8 = 1;
const ORC: u8 = 2;
const NIGHT_ELF: u8 = 4;
const WARRIOR: u8 = 1;
const PRIEST: u8 = 5;
const SHAMAN: u8 = 7;
const MAGE: u8 = 8;

fn set_race_and_class(shard: &Standalone, race: u8, class: u8) {
    let bytes = u32::from(race) | u32::from(class) << 8;
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = {bytes} WHERE guid = 1"
    ));
}

fn taught_offer(shard: &Standalone, offer_spell: u32, taught: u32) {
    wrapper(shard, offer_spell, taught);
    offer(shard, offer_spell, offer_spell, 0, 75);
}

fn skill_ability(
    shard: &Standalone,
    id: u32,
    spell: u32,
    line: u32,
    (race_mask, class_mask): (u32, u32),
) {
    shard.insert_row(
        "game_skill_ability",
        &[
            ("id", &id),
            ("spell_id", &spell),
            ("skill_line", &line),
            ("race_mask", &race_mask),
            ("class_mask", &class_mask),
        ],
    );
}

/// Which of `offers` the trainer lists, in the list's spell order.
fn listed_among(wire: &mut support::ReducerConnection, npc: &str, offers: &[u32]) -> Vec<u32> {
    listed(wire, npc)
        .into_iter()
        .map(|entry| entry.0)
        .filter(|spell| offers.contains(spell))
        .collect()
}

/// A crafted CMSG_TRAINER_BUY_SPELL for a hidden offer gets vmangos's refusal and changes nothing.
fn refused_crafted_buy(
    shard: &Standalone,
    wire: &mut support::ReducerConnection,
    npc: &str,
    spell: u32,
) {
    refused_purchase(shard, wire, npc, spell, TRAIN_FAIL_NOT_ENOUGH_SKILL);
}

fn refused_purchase(
    shard: &Standalone,
    wire: &mut support::ReducerConnection,
    npc: &str,
    spell: u32,
    reason: u32,
) {
    let money_before = money(shard);
    let mut request = npc.parse::<u64>().unwrap().to_le_bytes().to_vec();
    request.extend(spell.to_le_bytes());
    let error = wire
        .call(
            "native_world_receive",
            json!([CMSG_TRAINER_BUY_SPELL, request.clone()]),
        )
        .expect_err("the purchase is refused");
    let replies: Vec<(u16, Vec<u8>)> =
        serde_json::from_str(error.strip_prefix("native_reply:").expect(&error)).unwrap();
    request.extend(reason.to_le_bytes());
    assert_eq!(replies, [(SMSG_TRAINER_BUY_FAILED, request)]);
    assert_eq!(money(shard), money_before);
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_trainer_lists_and_sells_each_race_only_the_spells_it_can_learn() {
    use lyracore_shared::trainer::TrainerRefusal;
    // The race masks of Desperate Prayer and Starshards.
    const HUMAN_OR_DWARF: u32 = 0b101;
    const NIGHT_ELF_ONLY: u32 = 0b1000;
    const PRIESTS: u32 = 0b1_0000;
    const DISCIPLINE: u32 = 613;
    const PRAYER: u32 = 5_092_101;
    const STARSHARDS: u32 = 5_092_102;
    const TWO_ROWS: u32 = 5_092_103;
    const NO_MASK: u32 = 5_092_104;
    const NO_ROW: u32 = 5_092_105;
    const OFFERS: [u32; 5] = [PRAYER, STARSHARDS, TWO_ROWS, NO_MASK, NO_ROW];
    let taught = |offer_spell: u32| offer_spell + 100;
    let (shard, npc) = fixture("trainer-race-limits");
    for offer_spell in OFFERS {
        taught_offer(&shard, offer_spell, taught(offer_spell));
    }
    for (id, offer_spell, masks) in [
        (5_092_301, PRAYER, (HUMAN_OR_DWARF, PRIESTS)),
        (5_092_302, STARSHARDS, (NIGHT_ELF_ONLY, PRIESTS)),
        (5_092_303, TWO_ROWS, (NIGHT_ELF_ONLY, PRIESTS)),
        (5_092_304, TWO_ROWS, (HUMAN_OR_DWARF, PRIESTS)),
        (5_092_305, NO_MASK, (0, 0)),
    ] {
        skill_ability(&shard, id, taught(offer_spell), DISCIPLINE, masks);
    }
    let mut wire = open_world(&shard);

    set_race_and_class(&shard, HUMAN, PRIEST);
    assert_eq!(
        listed_among(&mut wire, &npc, &OFFERS),
        [PRAYER, TWO_ROWS, NO_MASK, NO_ROW]
    );
    refused_crafted_buy(&shard, &mut wire, &npc, STARSHARDS);
    refused_buy(
        &shard,
        &npc,
        STARSHARDS,
        TrainerRefusal::ClosedToCharacter.as_tag(),
    );
    assert!(!knows(&shard, taught(STARSHARDS)));
    buy(&shard, &npc, PRAYER);
    assert!(knows(&shard, taught(PRAYER)));

    set_race_and_class(&shard, NIGHT_ELF, PRIEST);
    assert_eq!(
        listed_among(&mut wire, &npc, &OFFERS),
        [STARSHARDS, TWO_ROWS, NO_MASK, NO_ROW]
    );
    buy(&shard, &npc, STARSHARDS);
    assert!(knows(&shard, taught(STARSHARDS)));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_trainer_hides_a_weapon_the_class_cannot_use_or_may_not_train() {
    // Two-Handed Axes: its class mask, and the line no trainer teaches a Shaman.
    const TWO_HANDED_AXES: u32 = 172;
    const AXE_CLASSES: u32 = 0b100_0111;
    const EVERY_RACE: u32 = 0xFF;
    const SHAMANS: u32 = 0b100_0000;
    const NOT_TRAINABLE: u32 = 0x100;
    const OFFER: u32 = 5_092_401;
    const TAUGHT: u32 = 5_092_402;
    let (shard, npc) = fixture("trainer-class-limits");
    taught_offer(&shard, OFFER, TAUGHT);
    skill_ability(&shard, OFFER, TAUGHT, TWO_HANDED_AXES, (0, AXE_CLASSES));
    shard.insert_row(
        "game_skill_availability",
        &[
            ("id", &OFFER),
            ("skill_line", &TWO_HANDED_AXES),
            ("race_mask", &EVERY_RACE),
            ("class_mask", &SHAMANS),
            ("flags", &NOT_TRAINABLE),
        ],
    );
    let mut wire = open_world(&shard);

    for (race, class) in [(HUMAN, MAGE), (ORC, SHAMAN)] {
        set_race_and_class(&shard, race, class);
        assert!(listed_among(&mut wire, &npc, &[OFFER]).is_empty());
        refused_crafted_buy(&shard, &mut wire, &npc, OFFER);
        assert!(!knows(&shard, TAUGHT));
    }

    set_race_and_class(&shard, ORC, WARRIOR);
    assert_eq!(listed_among(&mut wire, &npc, &[OFFER]), [OFFER]);
    buy(&shard, &npc, OFFER);
    assert!(knows(&shard, TAUGHT));
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_trainer_hides_an_offer_below_its_skill_lines_minimum_level() {
    // Feral Combat opens to a Druid at level 10.
    const FERAL_COMBAT: u32 = 134;
    const DRUIDS: u32 = 0b100_0000_0000;
    const EVERY_RACE: u32 = 0xFF;
    const MINIMUM_LEVEL: u32 = 10;
    const DRUID: u8 = 11;
    const OFFER: u32 = 5_092_501;
    const TAUGHT: u32 = 5_092_502;
    let (shard, npc) = fixture("trainer-skill-minimum-level");
    taught_offer(&shard, OFFER, TAUGHT);
    skill_ability(&shard, OFFER, TAUGHT, FERAL_COMBAT, (0, DRUIDS));
    shard.insert_row(
        "game_skill_availability",
        &[
            ("id", &OFFER),
            ("skill_line", &FERAL_COMBAT),
            ("race_mask", &EVERY_RACE),
            ("class_mask", &DRUIDS),
            ("min_level", &MINIMUM_LEVEL),
        ],
    );
    let mut wire = open_world(&shard);
    shard.assert_call("debug_set_level", &["1", "9"]);
    set_race_and_class(&shard, NIGHT_ELF, DRUID);

    assert!(listed_among(&mut wire, &npc, &[OFFER]).is_empty());
    refused_crafted_buy(&shard, &mut wire, &npc, OFFER);
    assert!(!knows(&shard, TAUGHT));

    shard.assert_call("debug_set_level", &["1", "10"]);
    set_race_and_class(&shard, NIGHT_ELF, DRUID);
    assert_eq!(listed_among(&mut wire, &npc, &[OFFER]), [OFFER]);
    buy(&shard, &npc, OFFER);
    assert!(knows(&shard, TAUGHT));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn trainers_show_their_refusal_text_and_pet_trainers_serve_hunters() {
    use lyracore_shared::trainer::trainer_type::{CLASS, PETS};
    const HUNTER: u8 = 3;
    const OFFER: u32 = 5_092_211;
    const TAUGHT: u32 = 5_092_212;
    let (shard, npc) = fixture("trainer-class-menus");
    taught_offer(&shard, OFFER, TAUGHT);
    let mut wire = open_world(&shard);
    let request = npc.parse::<u64>().unwrap().to_le_bytes();
    for (kind, class, text) in [
        (CLASS, 1, 4985_u32),
        (CLASS, 2, 1635),
        (CLASS, 3, 10090),
        (CLASS, 4, 4797),
        (CLASS, 5, 4436),
        (CLASS, 7, 5003),
        (CLASS, 8, 328),
        (CLASS, 9, 5836),
        (CLASS, 11, 4913),
        (PETS, HUNTER, 3620),
    ] {
        set_race_and_class(
            &shard,
            NIGHT_ELF,
            if class == WARRIOR { PRIEST } else { WARRIOR },
        );
        shard.assert_sql(&format!("UPDATE game_creature_template SET trainer_type = {kind}, trainer_class = {class} WHERE entry = {PROFESSION_TRAINER_ENTRY}"));
        let result = wire
            .call("native_world_receive", json!([CMSG_TRAINER_LIST, request]))
            .unwrap();
        let mut menu = request.to_vec();
        menu.extend(text.to_le_bytes());
        menu.extend([0; 8]);
        let replies: Vec<_> = result
            .packets()
            .iter()
            .filter(|p| matches!(p.opcode, Some(SMSG_GOSSIP_MESSAGE | SMSG_TRAINER_LIST)))
            .map(|p| (p.opcode, p.body.as_slice()))
            .collect();
        assert_eq!(replies, [(Some(SMSG_GOSSIP_MESSAGE), menu.as_slice())]);
    }
    refused_buy(
        &shard,
        &npc,
        OFFER,
        lyracore_shared::trainer::TrainerRefusal::Unavailable.as_tag(),
    );
    assert!(!knows(&shard, TAUGHT));
    set_race_and_class(&shard, NIGHT_ELF, HUNTER);
    assert_eq!(listed_entry(&mut wire, &npc, OFFER).1, 0);
    buy(&shard, &npc, OFFER);
    assert!(knows(&shard, TAUGHT));
}
