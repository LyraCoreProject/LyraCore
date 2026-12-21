mod support;

use std::collections::BTreeMap;

use lyracore_package_delta::fixture_ids::{
    FIXTURE_MOUNT_SPELL, SCENARIO_VENDOR_ENTRY, TEST_WOLF_ENTRY,
};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_protocol::codec::update_mask::idx;
use lyracore_protocol::codec::values_mask::parse_values_updates;
use lyracore_shared::guid;
use lyracore_shared::spell::taxonomy::{
    A_INERT, A_MOD_COMBAT, A_MOD_STAT, A_PERIODIC_TRIGGER, CAST_FLAG_CHANNELED,
    COMBAT_ATTACK_POWER_PCT, E_SCRIPTED, E_SUMMON_PET, E_TAME_CREATURE, P_ENTRY, P_STAT_ID,
    STAT_INT, STAT_STA, T_CASTER_PET, T_SELF, T_TARGET_ENEMY,
};
use serde_json::json;
use support::{number, NativeAudience, NativePacket, ReducerConnection, Row, Standalone};

const BOAR: &str = "51008";
const BOAR_LEVEL: u32 = 5;
/// CreatureFamily.dbc: the skill line of the fixture Boar family.
const BOAR_SKILL_LINE: u32 = 211;
const RIDING_SKILL_LINE: u32 = 762;
/// vmangos `Pet::InitStatsForLevel`: every Hunter pet reads the `pet_levelstats` rows of entry 1.
const HUNTER_PET_STATS_ENTRY: u32 = 1;
const TAME: &str = "50300";
/// A two-second channel whose one periodic trigger casts `TAME_CHILD`, as Tame Beast (1515) does.
const TAME_CHANNEL: u32 = 5_160_001;
const TAME_CHILD: u32 = 5_160_002;
/// Four ranks of one pet spell and the spells that teach them.
const CLAW: [u32; 4] = [5_160_011, 5_160_012, 5_160_013, 5_160_014];
const TEACH_CLAW: [u32; 4] = [5_160_021, 5_160_022, 5_160_023, 5_160_024];
/// Pet spells of four further chains.
const BITE: u32 = 5_160_031;
const HOWL: u32 = 5_160_032;
const DASH: u32 = 5_160_033;
const DIVE: u32 = 5_160_034;
const TEACH_DIVE: u32 = 5_160_044;
/// A passive the Boar skill line grants with the skill.
const THICK_HIDE: u32 = 5_160_051;
/// An Aura on the owner, and the Aura its pet takes while the owner holds it.
const OWNER_AURA: u32 = 5_160_052;
const PET_AURA: u32 = 5_160_053;
/// The spells that teach `HOWL` and a passive create spell to another Hunter's pet.
const LEARN_HOWL: u32 = 5_160_061;
const LEARN_PASSIVE: u32 = 5_160_062;
const CREATE_PASSIVE: u32 = 5_160_063;
/// Summons the fixture wolf as the caster's pet.
const SUMMON: u32 = 5_160_071;
const UNTRAIN_OPTION: u32 = 5_160_081;
/// One-minute Auras the owner casts on its pet: 10 Stamina and 20 Intellect.
const STAMINA_BUFF: u32 = 5_160_091;
const INTELLECT_BUFF: u32 = 5_160_092;
/// A Boar family passive of 10 Stamina, as Great Stamina is.
const STAMINA_PASSIVE: u32 = 5_160_093;
/// A one-minute Aura the owner casts on its pet: 50 percent more attack power.
const ATTACK_POWER_BUFF: u32 = 5_160_094;

const CMSG_PET_SET_ACTION: u32 = 0x0174;
const CMSG_PET_CAST_SPELL: u32 = 0x01F0;
const CMSG_REQUEST_PET_INFO: u32 = 0x0279;
const CMSG_PET_ACTION: u32 = 0x0175;
const CMSG_GOSSIP_HELLO: u32 = 0x017B;
const CMSG_GOSSIP_SELECT_OPTION: u32 = 0x017C;
const CMSG_PET_UNLEARN: u32 = 0x02F0;
const SMSG_UPDATE_OBJECT: u16 = 0x00A9;
const SMSG_AI_REACTION: u16 = 0x013C;
const SMSG_PET_SPELLS: u16 = 0x0179;
const SMSG_PET_MODE: u16 = 0x017A;
const SMSG_BUY_FAILED: u16 = 0x01A5;
const SMSG_PET_UNLEARN_CONFIRM: u16 = 0x02F1;

// vmangos `ActiveStates`, `CommandStates` and `ReactStates`.
const ACT_PASSIVE: u32 = 0x01;
const ACT_DISABLED: u32 = 0x81;
const ACT_COMMAND: u32 = 0x07;
const ACT_REACTION: u32 = 0x06;
const COMMAND_STAY: u32 = 0;
const COMMAND_FOLLOW: u32 = 1;
const COMMAND_ATTACK: u32 = 2;
const REACT_PASSIVE: u32 = 0;
const REACT_DEFENSIVE: u32 = 1;
const REACT_AGGRESSIVE: u32 = 2;
const EMPTY: u32 = button(0, ACT_DISABLED);
/// SPELL_ATTR_EX2_NO_ACTIVE_PETS and SPELL_ATTR_EX2_SPECIAL_TAMING_FLAG, as Tame Beast carries.
const TAMING_ATTRIBUTES: u32 = 0x0001_0400;
const SPELL_ATTR_PASSIVE: u32 = 0x40;
/// SkillLineAbility.dbc `ABILITY_LEARNED_ON_GET_RACE_OR_CLASS_SKILL`.
const LEARNED_WITH_THE_SKILL: i32 = 2;
/// vmangos `GOSSIP_OPTION_UNLEARNPETSKILLS` and `TRAINER_TYPE_PETS`.
const GOSSIP_OPTION_UNLEARNPETSKILLS: u32 = 17;
const TRAINER_TYPE_PETS: u8 = 3;
const CLASS_HUNTER: u8 = 3;
const GOSSIP_NPC_FLAG: u32 = 1;
const SILVER: u32 = 100;

type Field<'a> = (&'a str, &'a dyn std::fmt::Display);

const fn button(action: u32, state: u32) -> u32 {
    action | state << 24
}

/// vmangos `Pet::GetDispTP`: what UNIT_TRAINING_POINTS holds for unspent points.
const fn shown_points(unspent: u32) -> u32 {
    !unspent
}

/// An array column as `query_rows` writes it: its elements run together with nothing between.
fn column(values: &[u32]) -> String {
    values.iter().map(u32::to_string).collect()
}

/// The ten buttons of a bar with `spells` on its four spell buttons.
fn bar_with(spells: [u32; 4]) -> String {
    let [first, second, third, fourth] = spells;
    column(&[
        button(COMMAND_ATTACK, ACT_COMMAND),
        button(COMMAND_FOLLOW, ACT_COMMAND),
        button(COMMAND_STAY, ACT_COMMAND),
        first,
        second,
        third,
        fourth,
        button(REACT_AGGRESSIVE, ACT_REACTION),
        button(REACT_DEFENSIVE, ACT_REACTION),
        button(REACT_PASSIVE, ACT_REACTION),
    ])
}

fn seed_spell(shard: &Standalone, spell_id: u32, name: &str, columns: &[Field]) {
    let mut row: Vec<Field> = vec![("spell_id", &spell_id), ("name", &name), ("gcd_ms", &0)];
    row.extend_from_slice(columns);
    shard.insert_row("game_spell", &row);
}

fn seed_effect(shard: &Standalone, spell_id: u32, columns: &[Field]) {
    let id = packed_spell_effect_id(spell_id, 0);
    let mut row: Vec<Field> = vec![("id", &id), ("spell_id", &spell_id), ("effect_index", &0)];
    row.extend_from_slice(columns);
    shard.insert_row("game_spell_effect", &row);
}

/// A spell a pet casts on itself for a one-minute Aura, or holds as a passive.
fn seed_pet_spell(shard: &Standalone, spell_id: u32, name: &str, attributes: u32) {
    seed_spell(
        shard,
        spell_id,
        name,
        &[
            ("attributes", &attributes),
            ("duration_ms", &60_000),
            ("is_negative", &false),
        ],
    );
    seed_effect(shard, spell_id, &[("kind", &A_INERT), ("target", &T_SELF)]);
}

/// A Beast Training spell: SPELL_EFFECT_LEARN_SPELL aimed at the caster's pet, as the `spell`
/// Import Family writes it.
fn seed_teach_spell(shard: &Standalone, spell_id: u32, taught: u32, spell_level: u8) {
    seed_spell(
        shard,
        spell_id,
        "Teach fixture",
        &[("spell_level", &spell_level)],
    );
    seed_effect(
        shard,
        spell_id,
        &[
            ("kind", &E_SCRIPTED),
            ("target", &T_CASTER_PET),
            ("trigger_spell", &taught),
        ],
    );
}

/// A SkillLineAbility.dbc row: `spell_id` belongs to `skill_line` for `training_points`.
fn seed_ability(
    shard: &Standalone,
    spell_id: u32,
    skill_line: u32,
    training_points: u32,
    acquire_method: i32,
) {
    shard.insert_row(
        "game_skill_ability",
        &[
            ("id", &(u64::from(spell_id) + 9_000_000_000)),
            ("spell_id", &spell_id),
            ("skill_line", &skill_line),
            ("acquire_method", &acquire_method),
            ("training_points", &training_points),
        ],
    );
}

/// The four Claw ranks: one chain, costing 4, 8, 20 and 0 training points on the Boar skill line.
fn seed_claw_ranks(shard: &Standalone) {
    for (rank, (spell_id, cost)) in (1u8..).zip(CLAW.into_iter().zip([4, 8, 20, 0])) {
        seed_pet_spell(shard, spell_id, "Claw fixture", 0);
        seed_ability(shard, spell_id, BOAR_SKILL_LINE, cost, 0);
        let previous = if rank == 1 {
            0
        } else {
            CLAW[usize::from(rank) - 2]
        };
        shard.insert_row(
            "game_spell_chain",
            &[
                ("spell_id", &spell_id),
                ("prev_spell", &previous),
                ("first_spell", &CLAW[0]),
                ("rank", &rank),
            ],
        );
    }
    // The teach spell of rank 4 asks for a pet of level 6; the fixture boar is level 5.
    for (teach, (taught, spell_level)) in TEACH_CLAW
        .into_iter()
        .zip(CLAW.into_iter().zip([0, 0, 0, 6]))
    {
        seed_teach_spell(shard, teach, taught, spell_level);
    }
}

fn seed_create_spells(shard: &Standalone, entry: &dyn std::fmt::Display, spells: [u32; 4]) {
    let [first, second, third, fourth] = spells;
    shard.insert_row(
        "game_pet_create_spell",
        &[
            ("creature_entry", entry),
            ("spell_1", &first),
            ("spell_2", &second),
            ("spell_3", &third),
            ("spell_4", &fourth),
        ],
    );
}

/// A `pet_levelstats` row: Strength, Agility, Stamina, Intellect and Spirit in `stats`.
fn seed_level_row(
    shard: &Standalone,
    entry: u32,
    level: u32,
    health: u32,
    armor: u32,
    stats: [u32; 5],
) {
    let [strength, agility, stamina, intellect, spirit] = stats;
    shard.insert_row(
        "game_pet_level_stats",
        &[
            ("id", &((u64::from(entry) << 8) | u64::from(level))),
            ("entry", &entry),
            ("level", &level),
            ("health", &health),
            ("armor", &armor),
            ("strength", &strength),
            ("agility", &agility),
            ("stamina", &stamina),
            ("intellect", &intellect),
            ("spirit", &spirit),
        ],
    );
}

struct Hunter {
    shard: Standalone,
    connection: ReducerConnection,
    guid: u64,
}

/// A level 60 Hunter in the world on a native connection, on a clock only the test advances.
fn hunter(name: &str) -> Hunter {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.insert_row(
        "game_map",
        &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
    );
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"PETTRAINER\"", &credentials, &credentials],
    );
    let account = shard.query_rows("SELECT id FROM game_account WHERE username = 'PETTRAINER'")[0]
        ["id"]
        .clone();
    // Race 3 (Dwarf) with class 3 (Hunter); the remaining arguments are appearance.
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Pettrainer\"",
            "3",
            "3",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let guid: u64 = number(
        &shard.query_rows("SELECT guid FROM game_character WHERE name = 'Pettrainer'")[0],
        "guid",
    );
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    shard.assert_call("debug_set_level", &[&guid.to_string(), "60"]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = true WHERE guid = {guid}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET gcd_ms = 0, cooldown_ms = 0 WHERE spell_id = {TAME}"
    ));
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    Hunter {
        shard,
        connection,
        guid,
    }
}

impl Hunter {
    fn pet(&self) -> u64 {
        support::live_pet_guid(&self.shard, self.guid)
            .unwrap_or_else(|| guid::character_pet(self.guid))
    }

    fn wild_boar_at(&self, offset_yd: u32) -> u64 {
        let wild = "SELECT guid FROM game_world_entity WHERE entry = 51008 AND owner_guid = 0";
        let before = self.shard.query_rows(wild);
        self.shard.assert_call(
            "debug_spawn_at_feet",
            &[&self.guid.to_string(), BOAR, &offset_yd.to_string()],
        );
        let added: Vec<Row> = self
            .shard
            .query_rows(wild)
            .into_iter()
            .filter(|row| !before.contains(row))
            .collect();
        assert_eq!(added.len(), 1);
        number(&added[0], "guid")
    }

    /// Tames a level 5 boar with the fixture Tame Beast, which resolves at once.
    fn tame(&self) {
        let wild = self.wild_boar_at(5);
        self.shard.assert_call(
            "debug_force_cast_at",
            &[&self.guid.to_string(), TAME, &wild.to_string()],
        );
        assert_eq!(self.pet_rows("guid").len(), 1, "the tame builds the pet");
    }

    fn pet_rows(&self, columns: &str) -> Vec<Row> {
        self.shard.query_rows(&format!(
            "SELECT {columns} FROM game_world_entity WHERE guid = {}",
            self.pet()
        ))
    }

    /// The live pet's value in each of `columns`.
    fn pet_values<const N: usize>(&self, columns: [&str; N]) -> [u32; N] {
        let row = self.pet_rows(&columns.join(", ")).remove(0);
        columns.map(|column| number(&row, column))
    }

    fn hunter_pet(&self, columns: &str) -> Row {
        self.shard
            .query_rows(&format!(
                "SELECT {columns} FROM game_hunter_pet WHERE owner_guid = {}",
                self.guid
            ))
            .remove(0)
    }

    fn set_loyalty_level(&self, loyalty_level: u8) {
        self.shard.assert_sql(&format!(
            "UPDATE game_hunter_pet SET loyalty_level = {loyalty_level} WHERE owner_guid = {}",
            self.guid
        ));
    }

    fn bar(&self) -> Row {
        let mut rows = self.shard.query_rows(&format!(
            "SELECT buttons, spells FROM game_pet_bar WHERE owner_guid = {} \
             AND hunter_pet_id != 0",
            self.guid
        ));
        assert_eq!(rows.len(), 1, "one bar for the one Hunter pet: {rows:?}");
        rows.remove(0)
    }

    fn holds(&self, unit: u64, spell: u32) -> bool {
        !self
            .shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {unit} AND spell_id = {spell}"
            ))
            .is_empty()
    }

    fn knows(&self, spell: u32) -> bool {
        !self
            .shard
            .query_rows(&format!(
                "SELECT id FROM game_player_spell WHERE character_guid = {} \
                 AND spell_id = {spell}",
                self.guid
            ))
            .is_empty()
    }

    fn money(&self) -> u32 {
        number(
            &self.shard.query_rows(&format!(
                "SELECT money FROM game_world_entity WHERE guid = {}",
                self.guid
            ))[0],
            "money",
        )
    }

    fn react(&self) -> u32 {
        self.shard
            .query_rows(&format!(
                "SELECT react FROM game_pet_command WHERE owner_guid = {}",
                self.guid
            ))
            .first()
            .map_or(REACT_DEFENSIVE, |row| number(row, "react"))
    }

    fn attacking(&self) -> bool {
        !self
            .shard
            .query_rows(&format!(
                "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {}",
                self.pet()
            ))
            .is_empty()
    }

    fn advance_seconds(&self, seconds: u32) {
        self.shard
            .assert_call("debug_advance_roll_batch", &[&(seconds * 20).to_string()]);
    }

    /// Runs a reducer on the Hunter's World Session and returns the packets it wrote, in order.
    fn step(&mut self, reducer: &str, args: serde_json::Value) -> Vec<NativePacket> {
        let rows = self
            .connection
            .call(reducer, args)
            .unwrap_or_else(|error| panic!("{reducer} failed: {error}"));
        let mut packets = rows.packets().to_vec();
        packets.sort_by_key(|packet| packet.id);
        packets
    }

    /// Casts `spell` at `target`; the packets are what the cast sent.
    fn cast_at(&mut self, spell: u32, target: u64) -> Vec<NativePacket> {
        self.step("debug_force_cast_at", json!([self.guid, spell, target]))
    }

    fn cast(&mut self, spell: u32) -> Vec<NativePacket> {
        self.cast_at(spell, self.guid)
    }

    fn assert_refused(&self, spell: u32, target: u64, reason: &str) {
        let output = self.shard.call(
            "debug_force_cast_at",
            &[
                &self.guid.to_string(),
                &spell.to_string(),
                &target.to_string(),
            ],
        );
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && text.contains(reason),
            "the cast of {spell} must be refused because {reason}: {text}"
        );
    }

    /// Sends one client request the Shard does not refuse and returns the packets it answered.
    fn send(&mut self, opcode: u32, body: Vec<u8>) -> Vec<NativePacket> {
        self.step("native_world_receive", json!([opcode, body]))
    }

    /// CMSG_PET_ACTION: the pet, the button and the target.
    fn press(&mut self, data: u32, target: u64) -> Vec<NativePacket> {
        let mut body = self.pet().to_le_bytes().to_vec();
        body.extend_from_slice(&data.to_le_bytes());
        body.extend_from_slice(&target.to_le_bytes());
        self.send(CMSG_PET_ACTION, body)
    }

    fn unlearn(&mut self) -> Vec<NativePacket> {
        self.send(CMSG_PET_UNLEARN, self.pet().to_le_bytes().to_vec())
    }

    /// Shows the pet to its owner again and returns what the replay sent.
    fn replay(&mut self) -> Vec<NativePacket> {
        self.step("debug_regrant_unit", json!([self.pet(), false, 0, 1]))
    }

    /// The pet tab fields a replay of the pet sends its owner.
    fn sheet(&mut self) -> BTreeMap<u16, u32> {
        let pet = self.pet();
        sheet_fields(&self.replay(), pet)
    }

    fn dismiss(&self) {
        self.shard
            .assert_call("debug_dismiss_pet", &[&self.guid.to_string()]);
        assert!(self.pet_rows("guid").is_empty(), "the pet left the world");
    }

    /// Casts Call Pet: the fixture Tame Beast as SPELL_EFFECT_SUMMON_PET with no entry.
    fn call_pet(&self) {
        self.shard.assert_sql(&format!(
            "UPDATE game_spell SET cast_flags = 0, duration_ms = 0 WHERE spell_id = {TAME}"
        ));
        self.shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET kind = {E_SUMMON_PET}, target = {T_SELF}, p0 = 0, \
             base_points = 0, die_sides = 0 WHERE spell_id = {TAME}"
        ));
        let me = self.guid.to_string();
        self.shard
            .assert_call("debug_force_cast_at", &[&me, TAME, &me]);
        assert_eq!(self.pet_rows("guid").len(), 1, "Call Pet builds the pet");
    }

    /// A pet trainer of Hunters two yards away whose one gossip option untrains a pet.
    fn pet_trainer(&self) -> u64 {
        let shard = &self.shard;
        shard.assert_call(
            "debug_spawn_at_feet",
            &[
                &self.guid.to_string(),
                &SCENARIO_VENDOR_ENTRY.to_string(),
                "2",
            ],
        );
        let npc: u64 = number(
            &shard.query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE entry = {SCENARIO_VENDOR_ENTRY}"
            ))[0],
            "guid",
        );
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET npc_flags = {GOSSIP_NPC_FLAG} WHERE guid = {npc}"
        ));
        shard.assert_sql(&format!(
            "UPDATE game_creature_template SET trainer_type = {TRAINER_TYPE_PETS}, \
             trainer_class = {CLASS_HUNTER} WHERE entry = {SCENARIO_VENDOR_ENTRY}"
        ));
        shard.insert_row(
            "game_gossip_option",
            &[
                ("row_id", &UNTRAIN_OPTION),
                ("entry", &SCENARIO_VENDOR_ENTRY),
                ("text", &"I wish to untrain my pet."),
                ("action", &GOSSIP_OPTION_UNLEARNPETSKILLS),
            ],
        );
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET movement_flags = 0 WHERE guid = {}",
            self.guid
        ));
        npc
    }

    /// Greets the pet trainer and picks its first gossip option; the packets answer the pick.
    fn ask_to_untrain(&mut self, npc: u64) -> Vec<NativePacket> {
        self.send(CMSG_GOSSIP_HELLO, npc.to_le_bytes().to_vec());
        let mut body = npc.to_le_bytes().to_vec();
        body.extend_from_slice(&0u32.to_le_bytes());
        self.send(CMSG_GOSSIP_SELECT_OPTION, body)
    }
}

/// The fields of every VALUES update for `unit` in `packets`, a later update over an earlier.
fn sheet_fields(packets: &[NativePacket], unit: u64) -> BTreeMap<u16, u32> {
    packets
        .iter()
        .filter(|packet| packet.opcode == Some(SMSG_UPDATE_OBJECT))
        .filter(|packet| !matches!(packet.audience, NativeAudience::Grant(_)))
        .flat_map(|packet| parse_values_updates(&packet.body))
        .filter(|update| update.guid == unit)
        .flat_map(|update| update.fields)
        .collect()
}

fn bodies(packets: &[NativePacket], opcode: u16) -> Vec<Vec<u8>> {
    packets
        .iter()
        .filter(|packet| packet.opcode == Some(opcode))
        .map(|packet| packet.body.clone())
        .collect()
}

/// SMSG_PET_MODE: the pet, its react and command states, and 8 for a disabled bar.
fn pet_mode(pet: u64, react: u32, command: u32, bar_enabled: bool) -> Vec<u8> {
    let mut body = pet.to_le_bytes().to_vec();
    body.extend([
        react as u8,
        command as u8,
        0,
        if bar_enabled { 0 } else { 8 },
    ]);
    body
}

fn untrain_confirm(pet: u64, cost: u32) -> Vec<u8> {
    let mut body = pet.to_le_bytes().to_vec();
    body.extend_from_slice(&cost.to_le_bytes());
    body
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn tame_beast_tames_at_the_end_of_its_channel_and_a_beast_being_tamed_refuses_a_second_channel() {
    let mut hunter = hunter("pet-training-tame-channel");
    // The boar cannot keep a Hunter watching the opening cinematic as its victim.
    hunter.send(0xfc, vec![]); // CMSG_COMPLETE_CINEMATIC
    seed_spell(
        &hunter.shard,
        TAME_CHANNEL,
        "Tame channel fixture",
        &[
            ("duration_ms", &2_000),
            ("cast_flags", &CAST_FLAG_CHANNELED),
            ("attributes_ex_2", &TAMING_ATTRIBUTES),
            ("range_yd", &30),
            ("is_negative", &true),
        ],
    );
    seed_effect(
        &hunter.shard,
        TAME_CHANNEL,
        &[
            ("kind", &A_PERIODIC_TRIGGER),
            ("target", &T_TARGET_ENEMY),
            ("period_ms", &2_000),
            ("trigger_spell", &TAME_CHILD),
        ],
    );
    seed_spell(
        &hunter.shard,
        TAME_CHILD,
        "Tame effect fixture",
        &[("range_yd", &30)],
    );
    seed_effect(
        &hunter.shard,
        TAME_CHILD,
        &[("kind", &E_TAME_CREATURE), ("target", &T_TARGET_ENEMY)],
    );
    // Far enough that the boar cannot reach the Hunter before the channel ends.
    let boar = hunter.wild_boar_at(25);

    hunter.cast_at(TAME_CHANNEL, boar);
    assert!(
        hunter.holds(boar, TAME_CHANNEL),
        "the channel's Aura sits on the beast"
    );
    assert!(
        hunter.pet_rows("guid").is_empty(),
        "nothing is tamed when the channel starts"
    );
    hunter.assert_refused(TAME_CHANNEL, boar, "already being tamed");

    hunter.advance_seconds(1);
    assert!(
        hunter.holds(boar, TAME_CHANNEL),
        "the channel is still active halfway through"
    );
    assert!(
        hunter.pet_rows("guid").is_empty(),
        "nothing is tamed half way through the channel"
    );
    hunter.advance_seconds(2);

    assert_eq!(
        hunter.pet_values(["entry", "level"]),
        [BOAR.parse().unwrap(), BOAR_LEVEL],
        "the trigger at the channel's end tames the channel target"
    );
    assert!(
        hunter
            .shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {boar}"
            ))
            .is_empty(),
        "the wild boar is gone"
    );
    let family = hunter
        .shard
        .query_rows("SELECT name FROM game_creature_family WHERE family_id = 5")
        .remove(0);
    let pet = hunter.hunter_pet("name, level, loyalty_level, loyalty_progress, happiness");
    assert_eq!(
        pet["name"], family["name"],
        "a new pet is named after its family"
    );
    // vmangos `Pet::CreateBaseAtCreature`: loyalty level 1 with 1000 points, happiness 166500.
    assert_eq!(
        ["level", "loyalty_level", "loyalty_progress", "happiness"]
            .map(|column| number::<u32>(&pet, column)),
        [BOAR_LEVEL, 1, 1_000, 166_500]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hunter_pet_takes_its_level_rows_stats_and_its_owner_is_sent_the_armor_and_swing_they_give() {
    let mut hunter = hunter("pet-training-level-stats");
    seed_level_row(
        &hunter.shard,
        HUNTER_PET_STATS_ENTRY,
        BOAR_LEVEL,
        180,
        300,
        [40, 50, 60, 20, 30],
    );
    seed_level_row(
        &hunter.shard,
        HUNTER_PET_STATS_ENTRY,
        12,
        420,
        700,
        [70, 80, 90, 25, 35],
    );
    // SPELL_SCHOOL_FIRE.
    hunter.shard.assert_sql(&format!(
        "UPDATE game_creature_template SET damage_school = 2 WHERE entry = {BOAR}"
    ));
    assert_eq!(
        hunter.shard.query_rows(&format!(
            "SELECT damage_school FROM game_creature_template WHERE entry = {BOAR}"
        ))[0]["damage_school"],
        "2"
    );
    hunter.tame();
    assert_eq!(
        hunter.pet_values(["melee_school"]),
        [0],
        "vmangos Pet::InitStatsForLevel: a 1.12 pet swings physical"
    );

    let stats = [
        "level",
        "max_health",
        "armor",
        "strength",
        "agility",
        "stamina",
        "intellect",
        "spirit",
    ];
    assert_eq!(
        hunter.pet_values(stats),
        [BOAR_LEVEL, 180, 300, 40, 50, 60, 20, 30],
        "vmangos Pet::InitStatsForLevel reads pet_levelstats entry 1 for every Hunter pet"
    );
    let sheet = hunter.sheet();
    let field = |index: u16| sheet.get(&index).copied();
    assert_eq!(
        [0u16, 1, 2, 3, 4].map(|stat| field(idx::UNIT_STAT0 + stat)),
        [40, 50, 60, 20, 30].map(Some)
    );
    assert_eq!(
        field(idx::UNIT_RESISTANCES),
        Some(300 + 2 * 50),
        "vmangos Pet::UpdateArmor adds two armor for each point of a Hunter pet's Agility"
    );
    assert_eq!(
        field(idx::UNIT_ATTACK_POWER),
        Some(2 * 40 - 20),
        "vmangos Pet::UpdateAttackPowerAndDamage: twice its Strength less 20"
    );
    // Level 5 on a 2 s swing is 5 * 1.05 * 1.15 to 5 * 1.05 * 1.45; a new pet is unhappy and
    // deals three quarters of it, fractions kept.
    let shown = [idx::UNIT_MINDAMAGE, idx::UNIT_MAXDAMAGE]
        .map(|index| field(index).map_or(0.0, f32::from_bits));
    let expected = [5.0 * 1.05 * 1.15 * 0.75, 5.0 * 1.05 * 1.45 * 0.75];
    assert!(
        shown
            .iter()
            .zip(expected)
            .all(|(shown, expected)| (shown - expected).abs() < 0.01),
        "vmangos Pet::UpdateDamagePhysical: {shown:?}, not {expected:?}"
    );

    hunter.dismiss();
    hunter.shard.assert_sql(&format!(
        "UPDATE game_hunter_pet SET level = 12 WHERE owner_guid = {}",
        hunter.guid
    ));
    hunter.call_pet();
    assert_eq!(
        hunter.pet_values(stats),
        [12, 420, 700, 70, 80, 90, 25, 35],
        "a called pet takes the row of the level it holds"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hunter_pet_that_gains_a_level_takes_the_new_levels_stats_at_full_health() {
    let hunter = hunter("pet-training-level-up");
    seed_level_row(
        &hunter.shard,
        HUNTER_PET_STATS_ENTRY,
        BOAR_LEVEL,
        180,
        300,
        [40, 50, 60, 20, 30],
    );
    seed_level_row(
        &hunter.shard,
        HUNTER_PET_STATS_ENTRY,
        BOAR_LEVEL + 1,
        210,
        340,
        [43, 54, 65, 21, 31],
    );
    hunter.tame();
    let owner = hunter.guid.to_string();
    // A level 5 boar is worth experience to a level 10 Hunter, and its pet is 1 short of level 6.
    hunter.shard.assert_call("debug_set_level", &[&owner, "10"]);
    hunter.shard.assert_sql(&format!(
        "UPDATE game_hunter_pet SET pet_xp = 699 WHERE owner_guid = {owner}"
    ));
    hunter.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 90 WHERE guid = {}",
        hunter.pet()
    ));
    let prey = hunter.wild_boar_at(5);
    for table in ["game_creature_quest_tap", "game_creature_quest_tap_member"] {
        hunter.shard.insert_row(
            table,
            &[("creature_guid", &prey), ("character_guid", &hunter.guid)],
        );
    }

    hunter
        .shard
        .assert_call("debug_kill_creature", &[&owner, &prey.to_string()]);

    assert_eq!(
        number::<u32>(&hunter.hunter_pet("level"), "level"),
        BOAR_LEVEL + 1
    );
    assert_eq!(
        hunter.pet_values([
            "level",
            "health",
            "max_health",
            "armor",
            "strength",
            "agility",
            "stamina",
            "intellect",
            "spirit",
        ]),
        [BOAR_LEVEL + 1, 210, 210, 340, 43, 54, 65, 21, 31],
        "vmangos Pet::GivePetLevel runs InitStatsForLevel, which ends at full health"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_summoned_pet_takes_its_owners_level_when_summoned_and_when_its_owner_gains_one() {
    let mut warlock = hunter("pet-training-summoned-level");
    let owner = warlock.guid.to_string();
    warlock
        .shard
        .assert_call("debug_set_level", &[&owner, "20"]);
    seed_summon(&warlock.shard);
    seed_level_row(
        &warlock.shard,
        TEST_WOLF_ENTRY,
        20,
        457,
        910,
        [50, 40, 60, 70, 84],
    );
    seed_level_row(
        &warlock.shard,
        TEST_WOLF_ENTRY,
        21,
        481,
        955,
        [52, 41, 63, 73, 88],
    );
    let stats = [
        "level",
        "health",
        "max_health",
        "armor",
        "strength",
        "agility",
        "stamina",
        "intellect",
        "spirit",
    ];

    warlock.cast(SUMMON);
    assert_eq!(
        warlock.pet_values(stats),
        [20, 457, 457, 910, 50, 40, 60, 70, 84]
    );
    assert_eq!(
        warlock.sheet().get(&idx::UNIT_RESISTANCES),
        Some(&(910 + 40)),
        "vmangos Pet::UpdateArmor adds one armor for each point of a summoned pet's Agility"
    );

    warlock
        .shard
        .assert_call("debug_set_level", &[&owner, "21"]);
    assert_eq!(
        warlock.pet_values(stats),
        [21, 481, 481, 955, 52, 41, 63, 73, 88],
        "vmangos Pet::SynchronizeLevelWithOwner"
    );

    warlock
        .shard
        .assert_call("debug_set_level", &[&owner, "22"]);
    assert_eq!(
        warlock.pet_values(stats),
        [22, 481, 481, 955, 52, 41, 63, 73, 88],
        "vmangos Pet::InitStatsForLevel gives the pet its owner's level without a level row; the \
         fixture template has no level stats, so its stats stay"
    );
}

fn seed_summon(shard: &Standalone) {
    seed_spell(shard, SUMMON, "Summon wolf fixture", &[]);
    seed_effect(
        shard,
        SUMMON,
        &[
            ("kind", &E_SUMMON_PET),
            ("target", &T_SELF),
            ("p_0", &TEST_WOLF_ENTRY),
            ("p_0_kind", &P_ENTRY),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pets_owner_is_sent_the_attack_power_multiplier_as_an_aura_adds_it() {
    let mut warlock = hunter("pet-training-attack-power-multiplier");
    let owner = warlock.guid.to_string();
    warlock
        .shard
        .assert_call("debug_set_level", &[&owner, "20"]);
    seed_summon(&warlock.shard);
    seed_level_row(
        &warlock.shard,
        TEST_WOLF_ENTRY,
        20,
        457,
        910,
        [50, 40, 60, 70, 84],
    );
    seed_spell(
        &warlock.shard,
        ATTACK_POWER_BUFF,
        "Attack power fixture",
        &[
            ("duration_ms", &60_000),
            ("is_negative", &false),
            ("range_yd", &30),
        ],
    );
    seed_effect(
        &warlock.shard,
        ATTACK_POWER_BUFF,
        &[
            ("kind", &A_MOD_COMBAT),
            ("target", &T_CASTER_PET),
            ("base_points", &50),
            ("p_0", &i32::from(COMBAT_ATTACK_POWER_PCT)),
        ],
    );
    warlock.cast(SUMMON);
    warlock.replay();
    let pet = warlock.pet();

    let buffed = warlock.cast(ATTACK_POWER_BUFF);

    assert_eq!(
        sheet_fields(&buffed, pet).get(&idx::UNIT_ATTACK_POWER_MULTIPLIER),
        Some(&0.5f32.to_bits()),
        "vmangos writes AP_MOD_PCT - 1"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pets_maximum_health_and_mana_follow_the_stamina_and_intellect_its_auras_add() {
    let mut warlock = hunter("pet-training-pools");
    let owner = warlock.guid.to_string();
    warlock
        .shard
        .assert_call("debug_set_level", &[&owner, "20"]);
    seed_summon(&warlock.shard);
    for (level, health, mana, stats) in [
        (20u32, 457, 643, [50, 40, 60, 70, 84]),
        (21, 481, 680, [52, 41, 63, 73, 88]),
    ] {
        seed_level_row(&warlock.shard, TEST_WOLF_ENTRY, level, health, 910, stats);
        warlock.shard.assert_sql(&format!(
            "UPDATE game_pet_level_stats SET mana = {mana} WHERE id = {}",
            (u64::from(TEST_WOLF_ENTRY) << 8) | u64::from(level)
        ));
    }
    seed_pool_buffs(&warlock.shard);
    let pools = ["max_health", "health", "max_power", "power"];

    warlock.cast(SUMMON);
    assert_eq!(warlock.pet_values(pools), [457, 457, 643, 643]);

    warlock.cast(STAMINA_BUFF);
    warlock.cast(INTELLECT_BUFF);
    assert_eq!(
        warlock.pet_values(pools),
        [457 + 10 * 10, 457, 643 + 20 * 15, 643],
        "vmangos Creature::UpdateMaxHealth and UpdateMaxPower: 10 health for each point of \
         Stamina and 15 mana for each point of Intellect above the create stat; what the pet \
         has stays"
    );

    warlock
        .shard
        .assert_call("debug_set_level", &[&owner, "21"]);
    assert_eq!(
        warlock.pet_values(pools),
        [481 + 100, 481 + 100, 680 + 300, 680 + 300],
        "the new level's pools take the Auras in, full"
    );

    warlock.shard.assert_call(
        "debug_shed_spell_auras",
        &[&warlock.pet().to_string(), &STAMINA_BUFF.to_string()],
    );
    assert_eq!(warlock.pet_values(["max_health", "health"]), [481, 481]);
}

fn seed_pool_buffs(shard: &Standalone) {
    // Two names: one name would make the second buff displace the first as another rank.
    for (spell, name, stat, points) in [
        (STAMINA_BUFF, "Stamina fixture", STAT_STA, 10),
        (INTELLECT_BUFF, "Intellect fixture", STAT_INT, 20),
    ] {
        seed_spell(
            shard,
            spell,
            name,
            &[
                ("duration_ms", &60_000),
                ("is_negative", &false),
                ("range_yd", &30),
            ],
        );
        seed_effect(
            shard,
            spell,
            &[
                ("kind", &A_MOD_STAT),
                ("target", &T_CASTER_PET),
                ("base_points", &points),
                ("p_0", &i32::from(stat)),
                ("p_0_kind", &P_STAT_ID),
            ],
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_summon_without_level_rows_refolds_buffs_over_its_original_template_roll() {
    let mut warlock = hunter("pet-training-template-pools");
    let owner = warlock.guid.to_string();
    warlock
        .shard
        .assert_call("debug_set_level", &[&owner, "20"]);
    // This template supplies the summon’s mana without any level rows.
    warlock.shard.assert_sql(&format!(
        "UPDATE game_creature_template SET unit_class = 8, mana = 120 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    seed_summon(&warlock.shard);
    seed_pool_buffs(&warlock.shard);
    warlock.cast(SUMMON);
    let pools = ["max_health", "max_power"];
    let [health, mana] = warlock.pet_values(pools);
    assert_eq!(mana, 120);
    warlock.cast(STAMINA_BUFF);
    warlock.cast(INTELLECT_BUFF);
    assert_eq!(warlock.pet_values(pools), [health + 100, mana + 300]);
    warlock
        .shard
        .assert_call("debug_set_level", &[&owner, "21"]);
    assert_eq!(warlock.pet_values(pools), [health + 100, mana + 300]);
    for spell in [STAMINA_BUFF, INTELLECT_BUFF] {
        warlock.shard.assert_call(
            "debug_shed_spell_auras",
            &[&warlock.pet().to_string(), &spell.to_string()],
        );
    }
    assert_eq!(warlock.pet_values(pools), [health, mana]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn beast_training_spends_training_points_replaces_a_lower_rank_and_refuses_what_the_pet_cannot_take(
) {
    let mut hunter = hunter("pet-training-learn");
    let shard = &hunter.shard;
    seed_claw_ranks(shard);
    for spell_id in [BITE, HOWL, DASH, DIVE] {
        seed_pet_spell(shard, spell_id, "Pet spell fixture", 0);
    }
    seed_ability(shard, DIVE, BOAR_SKILL_LINE, 0, 0);
    seed_teach_spell(shard, TEACH_DIVE, DIVE, 0);
    seed_create_spells(shard, &BOAR, [BITE, HOWL, DASH, 0]);
    let [claw_1, claw_2, claw_3, claw_4] = TEACH_CLAW;
    let me = hunter.guid;

    hunter.assert_refused(claw_1, me, "no live pet");
    hunter.tame();
    let came_with = [BITE, HOWL, DASH].map(|spell| button(spell, ACT_DISABLED));
    assert_eq!(
        hunter.sheet().get(&idx::UNIT_TRAINING_POINTS),
        Some(&shown_points(0)),
        "a pet at loyalty level 1 has earned no training points"
    );
    hunter.assert_refused(claw_1, me, "too few training points");

    // vmangos: a pet earns its level in training points for each loyalty level above the first.
    hunter.set_loyalty_level(3);
    assert_eq!(
        hunter.sheet().get(&idx::UNIT_TRAINING_POINTS),
        Some(&shown_points(2 * BOAR_LEVEL))
    );

    let pet = hunter.pet();
    let learned = hunter.cast(claw_1);
    let bars = bodies(&learned, SMSG_PET_SPELLS);
    assert_eq!(
        bars.len(),
        2,
        "LearnSpell and EffectLearnPetSpell each send the bar"
    );
    assert_eq!(bars[0], bars[1]);
    assert_eq!(
        sheet_fields(&learned, pet).get(&idx::UNIT_TRAINING_POINTS),
        Some(&shown_points(6)),
        "the owner is sent the points left as the pet learns: rank 1 costs 4 of 10"
    );
    let known = |extra: u32| {
        let mut spells = came_with.to_vec();
        spells.push(button(extra, ACT_DISABLED));
        column(&spells)
    };
    let buttons = |fourth: u32| {
        let [first, second, third] = came_with;
        bar_with([first, second, third, button(fourth, ACT_DISABLED)])
    };
    let bar = hunter.bar();
    assert_eq!(
        (&bar["spells"], &bar["buttons"]),
        (&known(CLAW[0]), &buttons(CLAW[0]))
    );

    hunter.cast(claw_2);
    let bar = hunter.bar();
    assert_eq!(
        (&bar["spells"], &bar["buttons"]),
        (&known(CLAW[1]), &buttons(CLAW[1])),
        "vmangos Pet::AddSpell: a higher rank takes the place of the lower one on the bar"
    );
    assert_eq!(
        hunter.sheet().get(&idx::UNIT_TRAINING_POINTS),
        Some(&shown_points(2)),
        "vmangos Pet::GetTPForSpell: rank 2 costs 8 less the 4 its rank 1 cost"
    );

    hunter.assert_refused(claw_3, me, "too few training points");
    hunter.assert_refused(claw_4, me, "level is too low");
    hunter.assert_refused(TEACH_DIVE, me, "no room for another active spell");
    let bar = hunter.bar();
    assert_eq!(
        (&bar["spells"], &bar["buttons"]),
        (&known(CLAW[1]), &buttons(CLAW[1])),
        "a refused teaching changes nothing"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_direct_create_spell_is_free_and_a_taught_one_costs_points() {
    let mut hunter = hunter("pet-training-create-cost");
    let shard = &hunter.shard;
    seed_claw_ranks(shard);
    seed_pet_spell(shard, HOWL, "Howl fixture", 0);
    seed_ability(shard, HOWL, BOAR_SKILL_LINE, 1, 0);
    seed_teach_spell(shard, LEARN_HOWL, HOWL, 0);
    seed_create_spells(shard, &BOAR, [CLAW[0], HOWL, 0, 0]);
    let boar: u64 = BOAR.parse().unwrap();
    shard.insert_row(
        "game_pet_teach_spell",
        &[
            ("id", &((boar << 32) | u64::from(HOWL))),
            ("creature_entry", &boar),
            ("pet_spell", &HOWL),
            ("learn_spell", &LEARN_HOWL),
        ],
    );
    hunter.tame();
    assert_eq!(
        hunter.sheet().get(&idx::UNIT_TRAINING_POINTS),
        Some(&1),
        "the pet owes only the one point for Howl"
    );
    hunter.set_loyalty_level(3);
    hunter.cast(TEACH_CLAW[1]);
    assert_eq!(
        hunter.sheet().get(&idx::UNIT_TRAINING_POINTS),
        Some(&shown_points(5)),
        "10 earned less 1 for Howl and 4 to upgrade the free Claw"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn untraining_costs_10_silver_then_50_empties_the_spell_buttons_and_returns_the_training_points() {
    let mut hunter = hunter("pet-training-untrain");
    let shard = &hunter.shard;
    seed_claw_ranks(shard);
    for spell_id in [BITE, HOWL, DIVE] {
        seed_pet_spell(shard, spell_id, "Pet spell fixture", 0);
    }
    seed_ability(shard, DIVE, BOAR_SKILL_LINE, 0, 0);
    seed_teach_spell(shard, TEACH_DIVE, DIVE, 0);
    seed_create_spells(shard, &BOAR, [BITE, HOWL, 0, 0]);
    hunter.tame();
    hunter.set_loyalty_level(3);
    hunter.cast(TEACH_CLAW[0]);
    let pet = hunter.pet();
    let npc = hunter.pet_trainer();
    let taught = hunter.bar();
    assert_eq!(
        hunter.sheet().get(&idx::UNIT_TRAINING_POINTS),
        Some(&shown_points(6))
    );

    // vmangos `Player::SendPetSkillWipeConfirm`: the pet and the cost of its first untraining.
    assert_eq!(
        bodies(&hunter.ask_to_untrain(npc), SMSG_PET_UNLEARN_CONFIRM),
        [untrain_confirm(pet, 10 * SILVER)]
    );
    assert_eq!(
        bodies(&hunter.unlearn(), SMSG_BUY_FAILED).len(),
        1,
        "vmangos HandlePetUnlearnOpcode answers a Hunter short of the cost with a buy failure"
    );
    assert_eq!(hunter.bar(), taught, "and untrains nothing");

    let owner = hunter.guid.to_string();
    hunter
        .shard
        .assert_call("debug_set_money", &[&owner, "20000"]);
    let untrained = hunter.unlearn();
    assert!(bodies(&untrained, SMSG_BUY_FAILED).is_empty());
    assert_eq!(
        sheet_fields(&untrained, pet).get(&idx::UNIT_TRAINING_POINTS),
        Some(&shown_points(10)),
        "the points its spells cost return"
    );
    let bar = hunter.bar();
    assert_eq!(
        (bar["spells"].as_str(), &bar["buttons"]),
        ("", &bar_with([EMPTY; 4])),
        "the pet forgets every spell and its spell buttons empty"
    );
    assert_eq!(hunter.money(), 20_000 - 10 * SILVER);

    hunter.unlearn();
    assert_eq!(
        hunter.money(),
        20_000 - 10 * SILVER,
        "vmangos offers no untraining to a pet with at most one spell"
    );
    assert!(bodies(&hunter.ask_to_untrain(npc), SMSG_PET_UNLEARN_CONFIRM).is_empty());

    hunter.dismiss();
    hunter.call_pet();
    assert_eq!(
        hunter.bar()["spells"],
        "",
        "an untrained pet does not learn its create spells again"
    );

    hunter.cast(TEACH_CLAW[0]);
    hunter.cast(TEACH_DIVE);
    assert_eq!(
        bodies(&hunter.ask_to_untrain(npc), SMSG_PET_UNLEARN_CONFIRM),
        [untrain_confirm(hunter.pet(), 50 * SILVER)],
        "vmangos Pet::GetResetTalentsCost: 50 silver within a day of the first"
    );
    hunter.unlearn();
    assert_eq!(hunter.money(), 20_000 - 60 * SILVER);
    assert_eq!(hunter.bar()["spells"], "");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_mounted_owners_pet_bar_is_disabled_and_its_orders_are_dropped_until_the_owner_dismounts() {
    let mut hunter = hunter("pet-training-mounted");
    seed_pet_spell(&hunter.shard, HOWL, "Howl fixture", 0);
    seed_create_spells(&hunter.shard, &BOAR, [HOWL, 0, 0, 0]);
    hunter.tame();
    let owner = hunter.guid.to_string();
    hunter.shard.assert_call(
        "debug_set_skill",
        &[&owner, &RIDING_SKILL_LINE.to_string(), "75"],
    );
    let pet = hunter.pet();
    let boar = hunter.wild_boar_at(15);
    // The replay shows the pet to its owner, so the owner is sent what changes on it.
    assert!(bodies(&hunter.replay(), SMSG_PET_MODE).is_empty());

    let mounted = hunter.cast(FIXTURE_MOUNT_SPELL);
    assert_eq!(
        bodies(&mounted, SMSG_PET_MODE),
        [pet_mode(pet, REACT_DEFENSIVE, COMMAND_FOLLOW, false)],
        "vmangos Pet::SetEnabled sends SMSG_PET_MODE with 8 for a disabled bar"
    );
    hunter.press(button(COMMAND_ATTACK, ACT_COMMAND), boar);
    assert!(
        !hunter.attacking(),
        "vmangos HandlePetAction drops a request while the bar is disabled"
    );
    let mut remove = pet.to_le_bytes().to_vec();
    remove.extend_from_slice(&3_u32.to_le_bytes());
    remove.extend_from_slice(&EMPTY.to_le_bytes());
    let before = hunter.bar();
    hunter.send(CMSG_PET_SET_ACTION, remove.clone());
    assert_eq!(
        hunter.bar(),
        before,
        "the mounted owner cannot edit the bar"
    );
    let replay = hunter.replay();
    let info = hunter.send(CMSG_REQUEST_PET_INFO, Vec::new());
    assert!(bodies(&replay, SMSG_PET_MODE).is_empty());
    assert!(bodies(&info, SMSG_PET_MODE).is_empty());
    let bars = bodies(&info, SMSG_PET_SPELLS);
    assert_eq!(bars.len(), 1);
    assert_eq!(&bars[0][..8], &pet.to_le_bytes());
    assert_eq!(bars[0][15], 8, "the bar itself is disabled");
    // debug_regrant_unit first destroys the visible unit, which clears the old bar.
    // Its CREATE must then restore exactly the bar returned by the direct request.
    assert_eq!(
        bodies(&replay, SMSG_PET_SPELLS),
        [vec![0; 8], bars[0].clone()]
    );

    hunter.press(button(HOWL, ACT_DISABLED), 0);
    assert!(!hunter.holds(pet, HOWL));
    let mut direct = pet.to_le_bytes().to_vec();
    direct.extend_from_slice(&HOWL.to_le_bytes());
    direct.extend_from_slice(&0_u16.to_le_bytes());
    let cast = hunter.send(CMSG_PET_CAST_SPELL, direct);
    assert!(hunter.holds(pet, HOWL));
    let mut reaction = pet.to_le_bytes().to_vec();
    reaction.extend_from_slice(&2_u32.to_le_bytes());
    assert_eq!(bodies(&cast, SMSG_AI_REACTION), [reaction]);

    let dismounted = hunter.step(
        "debug_shed_spell_auras",
        json!([hunter.guid, FIXTURE_MOUNT_SPELL]),
    );
    assert_eq!(
        bodies(&dismounted, SMSG_PET_MODE),
        [pet_mode(pet, REACT_DEFENSIVE, COMMAND_FOLLOW, true)]
    );
    hunter.send(CMSG_PET_SET_ACTION, remove);
    assert_ne!(
        hunter.bar(),
        before,
        "the same edit succeeds after dismount"
    );
    hunter.press(button(COMMAND_ATTACK, ACT_COMMAND), boar);
    let attacks = (0..5).any(|_| {
        let attacking = hunter.attacking();
        if !attacking {
            hunter.advance_seconds(1);
        }
        attacking
    });
    assert!(attacks, "the bar takes orders again");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_pet_keeps_its_own_react_state_through_a_dismissal() {
    let mut hunter = hunter("pet-training-react");
    seed_summon(&hunter.shard);
    hunter.tame();
    assert_eq!(hunter.react(), REACT_DEFENSIVE);
    hunter.press(button(REACT_AGGRESSIVE, ACT_REACTION), 0);
    assert_eq!(hunter.react(), REACT_AGGRESSIVE);

    hunter.dismiss();
    hunter.call_pet();
    assert_eq!(
        hunter.react(),
        REACT_AGGRESSIVE,
        "vmangos saves character_pet.reactstate for each pet"
    );

    // A summon with a creature entry replaces the Hunter pet.
    hunter.cast(SUMMON);
    assert_eq!(hunter.pet_values(["entry"]), [TEST_WOLF_ENTRY]);
    assert_eq!(
        hunter.react(),
        REACT_DEFENSIVE,
        "another pet starts with its own react state"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_built_pet_takes_its_familys_passives_and_the_aura_of_an_owner_aura_and_drops_a_removed_spell()
{
    let mut hunter = hunter("pet-training-passives");
    let shard = &hunter.shard;
    seed_pet_spell(shard, THICK_HIDE, "Thick Hide fixture", SPELL_ATTR_PASSIVE);
    seed_ability(
        shard,
        THICK_HIDE,
        BOAR_SKILL_LINE,
        0,
        LEARNED_WITH_THE_SKILL,
    );
    for spell_id in [OWNER_AURA, PET_AURA, BITE, HOWL] {
        seed_pet_spell(shard, spell_id, "Aura fixture", 0);
    }
    shard.insert_row(
        "game_pet_owner_aura",
        &[
            ("id", &(u64::from(OWNER_AURA) << 32)),
            ("spell_id", &OWNER_AURA),
            ("pet_entry", &0),
            ("aura_spell", &PET_AURA),
        ],
    );
    seed_create_spells(shard, &BOAR, [BITE, HOWL, 0, 0]);
    hunter.cast(OWNER_AURA);
    assert!(hunter.holds(hunter.guid, OWNER_AURA));

    hunter.tame();
    let pet = hunter.pet();
    assert!(
        hunter.holds(pet, THICK_HIDE),
        "vmangos Pet::LearnPetPassives applies the passives of the family's skill line"
    );
    assert!(
        hunter.holds(pet, PET_AURA),
        "vmangos Pet::CastPetAuras gives the pet the Aura of an Aura its owner holds"
    );
    let (bite, howl) = (button(BITE, ACT_DISABLED), button(HOWL, ACT_DISABLED));
    let bar = hunter.bar();
    assert_eq!(
        (&bar["spells"], &bar["buttons"]),
        (
            &column(&[bite, howl]),
            &bar_with([bite, howl, EMPTY, EMPTY])
        ),
        "a family passive is never stored among the pet's spells"
    );

    hunter.dismiss();
    hunter
        .shard
        .assert_sql(&format!("DELETE FROM game_spell WHERE spell_id = {BITE}"));
    hunter.call_pet();
    let bar = hunter.bar();
    assert_eq!(
        (&bar["spells"], &bar["buttons"]),
        (&column(&[howl]), &bar_with([EMPTY, howl, EMPTY, EMPTY])),
        "vmangos Pet::_LoadSpells drops a spell that no longer exists and its button empties"
    );
    assert!(hunter.holds(hunter.pet(), THICK_HIDE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_with_a_stamina_passive_is_built_and_called_back_at_its_full_health() {
    let hunter = hunter("pet-training-stamina-passive");
    let shard = &hunter.shard;
    seed_level_row(
        shard,
        HUNTER_PET_STATS_ENTRY,
        BOAR_LEVEL,
        180,
        300,
        [40, 50, 60, 20, 30],
    );
    seed_spell(
        shard,
        STAMINA_PASSIVE,
        "Stamina passive fixture",
        &[("attributes", &SPELL_ATTR_PASSIVE), ("is_negative", &false)],
    );
    seed_effect(
        shard,
        STAMINA_PASSIVE,
        &[
            ("kind", &A_MOD_STAT),
            ("target", &T_SELF),
            ("base_points", &10),
            ("p_0", &i32::from(STAT_STA)),
            ("p_0_kind", &P_STAT_ID),
        ],
    );
    seed_ability(
        shard,
        STAMINA_PASSIVE,
        BOAR_SKILL_LINE,
        0,
        LEARNED_WITH_THE_SKILL,
    );
    let full = 180 + 10 * 10;

    hunter.tame();
    assert!(hunter.holds(hunter.pet(), STAMINA_PASSIVE));
    assert_eq!(
        hunter.pet_values(["max_health", "health"]),
        [full, full],
        "vmangos Pet::LoadPetFromDB fills health once the passives are on"
    );

    hunter.dismiss();
    hunter.call_pet();
    assert_eq!(
        hunter.pet_values(["max_health", "health"]),
        [full, full],
        "a pet dismissed at full health comes back at full health"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn soul_link_grants_the_mapped_pet_aura_without_an_owner_aura() {
    let mut hunter = hunter("pet-training-soul-link");
    let shard = &hunter.shard;
    seed_spell(shard, 19028, "Soul Link", &[]);
    seed_effect(
        shard,
        19028,
        &[("kind", &E_SCRIPTED), ("target", &T_CASTER_PET)],
    );
    seed_pet_spell(shard, 25228, "Soul Link pet aura", 0);
    shard.insert_row(
        "game_pet_owner_aura",
        &[
            ("id", &(19028u64 << 32)),
            ("spell_id", &19028),
            ("pet_entry", &0),
            ("aura_spell", &25228),
        ],
    );
    seed_summon(shard);
    hunter.cast(SUMMON);
    let pet = hunter.pet();
    assert!(!hunter.holds(pet, 25228));
    hunter.cast(19028);
    assert!(hunter.holds(pet, 25228));
    assert!(!hunter.holds(hunter.guid, 19028));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_owner_who_gains_or_loses_an_owner_pet_aura_gives_its_aura_to_or_takes_it_from_the_pet_out() {
    let mut hunter = hunter("pet-training-live-owner-aura");
    for spell_id in [OWNER_AURA, PET_AURA] {
        seed_pet_spell(&hunter.shard, spell_id, "Aura fixture", 0);
    }
    hunter.shard.insert_row(
        "game_pet_owner_aura",
        &[
            ("id", &(u64::from(OWNER_AURA) << 32)),
            ("spell_id", &OWNER_AURA),
            ("pet_entry", &0),
            ("aura_spell", &PET_AURA),
        ],
    );
    hunter.tame();
    let pet = hunter.pet();
    assert!(!hunter.holds(pet, PET_AURA));

    hunter.cast(OWNER_AURA);
    assert!(
        hunter.holds(pet, PET_AURA),
        "vmangos Unit::AddPetAura casts the Aura on the pet that is out"
    );

    hunter.shard.assert_call(
        "debug_shed_spell_auras",
        &[&hunter.guid.to_string(), &OWNER_AURA.to_string()],
    );
    assert!(!hunter.holds(hunter.guid, OWNER_AURA));
    assert!(
        !hunter.holds(pet, PET_AURA),
        "vmangos Unit::RemovePetAura removes it from the pet"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hunter_learns_the_teaching_spell_of_a_passive_at_the_tame_and_of_a_cast_spell_by_chance() {
    let mut hunter = hunter("pet-training-owner-learns");
    let shard = &hunter.shard;
    seed_pet_spell(shard, HOWL, "Howl fixture", 0);
    seed_pet_spell(shard, CREATE_PASSIVE, "Passive fixture", SPELL_ATTR_PASSIVE);
    seed_teach_spell(shard, LEARN_HOWL, HOWL, 0);
    seed_teach_spell(shard, LEARN_PASSIVE, CREATE_PASSIVE, 0);
    seed_create_spells(shard, &BOAR, [HOWL, CREATE_PASSIVE, 0, 0]);
    let boar: u64 = BOAR.parse().unwrap();
    for (pet_spell, learn_spell) in [(HOWL, LEARN_HOWL), (CREATE_PASSIVE, LEARN_PASSIVE)] {
        shard.insert_row(
            "game_pet_teach_spell",
            &[
                ("id", &((boar << 32) | u64::from(pet_spell))),
                ("creature_entry", &boar),
                ("pet_spell", &pet_spell),
                ("learn_spell", &learn_spell),
            ],
        );
    }

    hunter.tame();
    assert!(
        hunter.knows(LEARN_PASSIVE),
        "vmangos Pet::InitPetCreateSpells teaches the owner a passive's learn spell at once"
    );
    assert!(
        !hunter.knows(LEARN_HOWL),
        "a spell the pet casts is learned from its casts"
    );

    // vmangos `Pet::CheckLearning` teaches on a roll below 10 of 101; a held draw places it.
    let hold_draw = |hunter: &Hunter, draw: u32| {
        hunter.shard.assert_sql(&format!(
            "DELETE FROM game_conformance_held_spell_draw WHERE caster_guid = {}",
            hunter.pet()
        ));
        hunter.shard.insert_row(
            "game_conformance_held_spell_draw",
            &[
                ("caster_guid", &hunter.pet()),
                ("target_guid", &u64::MAX),
                ("draw", &draw),
            ],
        );
    };
    hold_draw(&hunter, 10);
    hunter.press(button(HOWL, ACT_DISABLED), 0);
    assert!(hunter.holds(hunter.pet(), HOWL), "the pet casts Howl");
    assert!(!hunter.knows(LEARN_HOWL), "a draw of 10 teaches nothing");
    hold_draw(&hunter, 9);
    hunter.press(button(HOWL, ACT_DISABLED), 0);
    assert!(
        hunter.knows(LEARN_HOWL),
        "a draw of 9 teaches the learn spell"
    );
    assert!(hunter.holds(hunter.pet(), HOWL));
    assert_eq!(
        hunter.bar()["spells"],
        column(&[
            button(HOWL, ACT_DISABLED),
            button(CREATE_PASSIVE, ACT_PASSIVE)
        ])
    );
}
