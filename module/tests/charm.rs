mod support;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lyracore_package_delta::fixture_ids::{TEST_TAME_BEAST_SPELL, TEST_TAME_BOAR_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::creature_traits::{NO_MELEE, RESTS, SESSILE};
use lyracore_shared::constants::unit_flags::{PLAYER_CONTROLLED, POSSESSED, PVP};
use lyracore_shared::movement_flags::{FORWARD, ROOT};
use lyracore_shared::opcodes::movement as m;
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_INERT, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CHANNELED, CAST_FLAG_IGNORE_RESISTANCES,
    E_DAMAGE, E_SUMMON_POSSESSED, M_CHARM, M_FEAR, M_POLY, M_STUN, P_ENTRY, P_MECHANIC,
    SPELL_ATTR_PASSIVE, T_CASTER_PET, T_SELF, T_TARGET_ENEMY,
};
use lyracore_test_support::{NativeAudience, NativePacket, ReducerConnection};
use serde_json::json;
use support::{enter_viewer_beside, number, object_updates, position, refused, Row, Standalone};

/// SPELL_AURA_MOD_CHARM for five minutes on a creature of level 30 or lower.
const CHARM: u32 = 5_160_001;
/// SPELL_AURA_MOD_POSSESS for one minute.
const POSSESS: u32 = 5_160_002;
/// The boar's first charm spell slot: a harmful instant at a selected enemy.
const CLAW: u32 = 5_160_003;
/// The boar's second charm spell slot: a passive Aura.
const HIDE: u32 = 5_160_004;
/// POSSESS channelled, as Mind Control is.
const MIND_CONTROL: u32 = 5_160_005;
/// SPELL_AURA_MOD_STUN for one minute.
const STUN: u32 = 5_160_006;
/// SPELL_AURA_MOD_FEAR for one minute.
const FEAR: u32 = 5_160_007;
/// SPELL_AURA_MOD_POSSESS_PET on the caster's pet for one minute, as Eyes of the Beast (1002).
const EYES: u32 = 5_160_008;
const CONFUSE: u32 = 5_160_009;
const CHARM_LEVEL_CAP: u32 = 30;
const CLAW_COOLDOWN_SECS: u32 = 8;
/// The charmer's faction, and one hostile to it that the boar holds.
const OWN_FACTION: u32 = 13_761;
const ENEMY_FACTION: u32 = 13_762;

const AURA_MOD_POSSESS: u32 = 2;
const AURA_MOD_CHARM: u32 = 6;
const AURA_MOD_FEAR: u32 = 7;
const AURA_MOD_STUN: u32 = 12;
const AURA_MOD_POSSESS_PET: u32 = 128;
const SPELL_ATTR_HEARTBEAT_RESIST: u32 = 0x4000_0000;

const CMSG_CANCEL_AURA: u32 = 0x0136;
const CMSG_PET_ACTION: u32 = 0x0175;
const CMSG_REQUEST_PET_INFO: u32 = 0x0279;
const CMSG_SET_ACTIVE_MOVER: u32 = 0x026A;
const CMSG_FORCE_MOVE_ROOT_ACK: u32 = 0x00E9;
const SMSG_FORCE_MOVE_ROOT: u16 = 0x00E8;
const SMSG_FORCE_MOVE_UNROOT: u16 = 0x00EA;
const SMSG_SPLINE_MOVE_ROOT: u16 = 0x031A;
const SMSG_CLIENT_CONTROL_UPDATE: u16 = 0x0159;
const SMSG_PET_SPELLS: u16 = 0x0179;
/// SMSG_UPDATE_OBJECT kind 0, a VALUES update; a CREATE is 2 or 3.
const VALUES: u64 = 0;
// Build 5875 UNIT_FIELD_CHARM, UNIT_FIELD_CHARMEDBY and UNIT_FIELD_SUMMONEDBY, each two words.
const UNIT_CHARM: u16 = 6;
const UNIT_CHARMEDBY: u16 = 10;
const UNIT_SUMMONEDBY: u16 = 12;

// vmangos `ActiveStates`, `CommandStates` and `ReactStates`.
const ACT_PASSIVE: u32 = 0x01;
const ACT_DISABLED: u32 = 0x81;
const ACT_COMMAND: u32 = 0x07;
const ACT_REACTION: u32 = 0x06;
const COMMAND_STAY: u32 = 0;
const COMMAND_FOLLOW: u32 = 1;
const COMMAND_ATTACK: u32 = 2;
const COMMAND_DISMISS: u32 = 3;
const REACT_PASSIVE: u32 = 0;
const REACT_DEFENSIVE: u32 = 1;
const REACT_AGGRESSIVE: u32 = 2;

const fn button(action: u32, state: u32) -> u32 {
    action | state << 24
}

/// An array column as `query_rows` writes it: its elements run together with nothing between.
fn column(values: &[u32]) -> String {
    values.iter().map(u32::to_string).collect()
}

struct Charmer {
    shard: Standalone,
    connection: ReducerConnection,
    guid: u64,
    time: u32,
}

fn seed_spell(
    shard: &Standalone,
    spell_id: u32,
    name: &str,
    columns: &[(&str, &dyn std::fmt::Display)],
    effect: &[(&str, &dyn std::fmt::Display)],
) {
    let mut row: Vec<(&str, &dyn std::fmt::Display)> =
        vec![("spell_id", &spell_id), ("name", &name), ("gcd_ms", &0)];
    row.extend_from_slice(columns);
    shard.insert_row("game_spell", &row);
    let id = packed_spell_effect_id(spell_id, 0);
    let mut row: Vec<(&str, &dyn std::fmt::Display)> =
        vec![("id", &id), ("spell_id", &spell_id), ("effect_index", &0)];
    row.extend_from_slice(effect);
    shard.insert_row("game_spell_effect", &row);
}

fn seed_charm_fixtures(shard: &Standalone) {
    let always_hits = CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_ALWAYS_HIT;
    let channelled = always_hits | CAST_FLAG_CHANNELED;
    for (spell_id, name, source_aura, duration_ms, cast_flags) in [
        (
            CHARM,
            "Charm fixture",
            AURA_MOD_CHARM,
            300_000,
            &always_hits,
        ),
        (
            POSSESS,
            "Possess fixture",
            AURA_MOD_POSSESS,
            60_000,
            &always_hits,
        ),
        (
            MIND_CONTROL,
            "Mind Control fixture",
            AURA_MOD_POSSESS,
            60_000,
            &channelled,
        ),
    ] {
        seed_spell(
            shard,
            spell_id,
            name,
            &[
                ("duration_ms", &duration_ms),
                ("range_yd", &30),
                ("is_negative", &true),
                ("attributes", &SPELL_ATTR_HEARTBEAT_RESIST),
                ("cast_flags", cast_flags),
            ],
            &[
                ("kind", &A_CONTROL),
                ("target", &T_TARGET_ENEMY),
                ("p_0", &M_CHARM),
                ("p_0_kind", &P_MECHANIC),
                ("p_1", &source_aura),
                ("base_points", &CHARM_LEVEL_CAP),
            ],
        );
    }
    for (spell_id, name, mechanic, source_aura, target, is_negative) in [
        (
            STUN,
            "Stun fixture",
            M_STUN,
            AURA_MOD_STUN,
            T_TARGET_ENEMY,
            true,
        ),
        (
            FEAR,
            "Fear fixture",
            M_FEAR,
            AURA_MOD_FEAR,
            T_TARGET_ENEMY,
            true,
        ),
        (CONFUSE, "Confuse fixture", M_POLY, 5, T_TARGET_ENEMY, true),
        (
            EYES,
            "Eyes fixture",
            M_CHARM,
            AURA_MOD_POSSESS_PET,
            T_CASTER_PET,
            false,
        ),
    ] {
        seed_spell(
            shard,
            spell_id,
            name,
            &[
                ("duration_ms", &60_000),
                ("range_yd", &30),
                ("is_negative", &is_negative),
                ("cast_flags", &always_hits),
            ],
            &[
                ("kind", &A_CONTROL),
                ("target", &target),
                ("p_0", &mechanic),
                ("p_0_kind", &P_MECHANIC),
                ("p_1", &source_aura),
            ],
        );
    }
    seed_spell(
        shard,
        CLAW,
        "Claw fixture",
        &[
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_flags", &always_hits),
        ],
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &1),
        ],
    );
    seed_spell(
        shard,
        HIDE,
        "Hide fixture",
        &[("attributes", &SPELL_ATTR_PASSIVE), ("is_negative", &false)],
        &[("kind", &A_INERT), ("target", &T_SELF)],
    );
    for (slot, spell_id, cooldown_secs) in [(0u32, CLAW, CLAW_COOLDOWN_SECS), (1, HIDE, 0)] {
        shard.insert_row(
            "game_creature_charm_spell",
            &[
                (
                    "id",
                    &(u64::from(TEST_TAME_BOAR_ENTRY) << 8 | u64::from(slot) << 4),
                ),
                ("creature_entry", &TEST_TAME_BOAR_ENTRY),
                ("slot", &slot),
                ("availability", &100.0f32),
                ("spell_id", &spell_id),
                ("cooldown_min_secs", &cooldown_secs),
                ("cooldown_max_secs", &cooldown_secs),
            ],
        );
    }
    for (faction, own_group, enemy_group) in [(OWN_FACTION, 1, 2), (ENEMY_FACTION, 2, 1)] {
        shard.insert_row(
            "game_faction_template",
            &[
                ("id", &faction),
                ("faction", &faction),
                ("faction_group", &own_group),
                ("friend_group", &own_group),
                ("enemy_group", &enemy_group),
            ],
        );
    }
}

/// A level 60 Character of `OWN_FACTION` in the world on a native connection.
fn charmer(name: &str) -> Charmer {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    // The Dwarf Hunter shares the Human spawn and needs a valid home map at login.
    shard.insert_row(
        "game_map",
        &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
    );
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"CHARMER\"", &credentials, &credentials],
    );
    let account =
        shard.query_rows("SELECT id FROM game_account WHERE username = 'CHARMER'")[0]["id"].clone();
    // Race 3 (Dwarf) with class 3 (Hunter); the remaining arguments are appearance.
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Charmer\"",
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
        &shard.query_rows("SELECT guid FROM game_character WHERE name = 'Charmer'")[0],
        "guid",
    );
    // A returning Hunter has finished the opening cinematic. During it hostile
    // targeted spells and movement are unavailable, even with godmode off.
    shard.assert_sql(&format!(
        "UPDATE game_character SET played_total_secs = 1 WHERE guid = {guid}"
    ));
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    shard.assert_call("debug_set_level", &[&guid.to_string(), "60"]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = true, faction_template = {OWN_FACTION} \
         WHERE guid = {guid}"
    ));
    // Time passes only when a test advances it, so a charm lasts until a test ends it.
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    seed_charm_fixtures(&shard);
    Charmer {
        shard,
        connection,
        guid,
        time: 0,
    }
}

impl Charmer {
    /// A wild boar of `ENEMY_FACTION` and `level`, `offset_yd` from the Character.
    fn boar(&self, offset_yd: u32, level: u32) -> u64 {
        let boars =
            format!("SELECT guid FROM game_world_entity WHERE entry = {TEST_TAME_BOAR_ENTRY}");
        let before = self.shard.query_rows(&boars);
        self.shard.assert_call(
            "debug_spawn_at_feet",
            &[
                &self.guid.to_string(),
                &TEST_TAME_BOAR_ENTRY.to_string(),
                &offset_yd.to_string(),
            ],
        );
        let added: Vec<Row> = self
            .shard
            .query_rows(&boars)
            .into_iter()
            .filter(|row| !before.contains(row))
            .collect();
        assert_eq!(added.len(), 1, "one boar is new: {added:?}");
        let guid: u64 = number(&added[0], "guid");
        self.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {ENEMY_FACTION}, level = {level} \
             WHERE guid = {guid}"
        ));
        guid
    }

    fn cast(&self, spell: u32, target: u64) {
        self.shard.assert_call(
            "debug_begin_cast",
            &[
                &self.guid.to_string(),
                &spell.to_string(),
                &target.to_string(),
            ],
        );
        self.finish_control_batch(self.guid, spell);
    }

    fn finish_control_batch(&self, caster: u64, spell: u32) {
        // Player crowd control lands at the next 400 ms boundary. Mind Control
        // is channelled and a creature cast is immediate.
        if caster == self.guid && matches!(spell, CHARM | POSSESS | EYES) {
            self.shard.assert_call("debug_advance_roll_batch", &["8"]);
        }
    }

    fn cast_is_refused(&self, spell: u32, target: u64, cause: &str) {
        refused(
            &self.shard,
            "debug_begin_cast",
            &[
                &self.guid.to_string(),
                &spell.to_string(),
                &target.to_string(),
            ],
            cause,
        );
    }

    fn force_cast(&self, caster: u64, spell: u32, target: u64) {
        self.shard.assert_call(
            "debug_force_cast_at",
            &[&caster.to_string(), &spell.to_string(), &target.to_string()],
        );
        self.finish_control_batch(caster, spell);
    }

    /// Tames a boar beside the Character into its Hunter pet and returns the pet.
    fn tame(&self) -> u64 {
        let wild = self.boar(5, CHARM_LEVEL_CAP);
        self.force_cast(self.guid, TEST_TAME_BEAST_SPELL, wild);
        let pet = support::live_pet_guid(&self.shard, self.guid).unwrap();
        assert!(self.in_world(pet), "the tame builds the pet");
        pet
    }

    fn in_world(&self, guid: u64) -> bool {
        !self
            .shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {guid}"
            ))
            .is_empty()
    }

    fn end_aura(&self, unit: u64, spell: u32) {
        self.shard.assert_call(
            "debug_shed_spell_auras",
            &[&unit.to_string(), &spell.to_string()],
        );
    }

    fn unit(&self, guid: u64) -> Row {
        let mut rows = self.shard.query_rows(&format!(
            "SELECT owner_guid, faction_template, unit_flags, player_flags, dead, x, y, z \
             FROM game_world_entity WHERE guid = {guid}"
        ));
        assert_eq!(rows.len(), 1, "unit {guid} is in the world");
        rows.remove(0)
    }

    fn charms(&self) -> Vec<Row> {
        self.shard.query_rows(
            "SELECT charmed_guid, charmer_guid, spell_id, kind, own_faction FROM game_charm",
        )
    }

    /// The Pet Bar of each charm this Character holds, under the keys `buttons` and `spells`.
    fn bars(&self) -> Vec<Row> {
        self.shard
            .query_rows(&format!(
                "SELECT bar_buttons, bar_spells FROM game_charm WHERE charmer_guid = {}",
                self.guid
            ))
            .into_iter()
            .map(|row| {
                Row::from([
                    ("buttons".to_owned(), row["bar_buttons"].clone()),
                    ("spells".to_owned(), row["bar_spells"].clone()),
                ])
            })
            .collect()
    }

    /// The Character whose Loot Tag `creature` carries.
    fn tagger(&self, creature: u64) -> Option<u64> {
        self.shard
            .query_rows(&format!(
                "SELECT character_guid FROM game_creature_quest_tap WHERE creature_guid = {creature}"
            ))
            .first()
            .map(|row| number(row, "character_guid"))
    }

    fn damage(&self, target: u64, attacker: u64) {
        self.shard.assert_call(
            "debug_apply_damage",
            &[&target.to_string(), "1", &attacker.to_string()],
        );
    }

    /// A second Character of level `CHARM_LEVEL_CAP` beside this one, with no connection.
    fn rival(&self) -> u64 {
        const RIVAL: u64 = 5_160_101;
        let at = &self.shard.query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {}",
            self.guid
        ))[0];
        self.shard.assert_call(
            "debug_stage_meeting_stone_character",
            &[
                &RIVAL.to_string(),
                &RIVAL.to_string(),
                "1",
                "1",
                &CHARM_LEVEL_CAP.to_string(),
                &at["map_id"],
                &at["x"],
                &at["y"],
                &at["z"],
            ],
        );
        RIVAL
    }

    fn holds(&self, unit: u64, spell: u32) -> bool {
        !self
            .shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {unit} AND spell_id = {spell}"
            ))
            .is_empty()
    }

    fn threat(&self, creature: u64, source: u64) -> Vec<i64> {
        self.shard
            .query_rows(&format!(
                "SELECT threat FROM game_threat WHERE creature_guid = {creature} \
                 AND source_guid = {source}"
            ))
            .iter()
            .map(|row| number(row, "threat"))
            .collect()
    }

    /// The unit the Motion Permit of the one World Session names; `None` without a permit.
    fn permitted_mover(&self) -> Option<u64> {
        self.shard
            .query_rows("SELECT character_guid FROM game_native_motion_permit")
            .first()
            .map(|row| number(row, "character_guid"))
    }

    fn advance_seconds(&self, seconds: u32) {
        self.shard
            .assert_call("debug_advance_roll_batch", &[&(seconds * 20).to_string()]);
    }

    fn send(&mut self, opcode: u32, body: Vec<u8>) {
        self.connection
            .call("native_world_receive", json!([opcode, body]))
            .unwrap();
    }

    /// CMSG_PET_ACTION: the unit, the button and the target.
    fn press(&mut self, unit: u64, data: u32, target: u64) {
        let mut body = unit.to_le_bytes().to_vec();
        body.extend_from_slice(&data.to_le_bytes());
        body.extend_from_slice(&target.to_le_bytes());
        self.send(CMSG_PET_ACTION, body);
    }

    /// The unit `attacker` swings at, if any.
    fn melee_target(&self, attacker: u64) -> Option<u64> {
        self.shard
            .query_rows(&format!(
                "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {attacker}"
            ))
            .first()
            .map(|row| number(row, "target_guid"))
    }

    fn take_mover(&mut self, unit: u64) {
        self.send(CMSG_SET_ACTIVE_MOVER, unit.to_le_bytes().to_vec());
    }

    fn assert_body_moves_while_attacked_by(&mut self, boar: u64) {
        assert_eq!(self.melee_target(boar), Some(self.guid));
        assert_eq!(self.permitted_mover(), None, "the Module handles the chase");

        let boar_at = position(&self.unit(boar));
        let (x, y, z) = position(&self.unit(self.guid));
        let destination = (x + 3.5, y, z);
        self.time += 500;
        self.send(
            m::MSG_MOVE_HEARTBEAT,
            movement_info(FORWARD, self.time, destination),
        );
        assert_eq!(position(&self.unit(self.guid)), destination);
        assert_eq!(position(&self.unit(boar)), boar_at);
        assert_eq!(self.permitted_mover(), None);
    }

    /// Sends a stop at `at` with a later client time than the last movement.
    fn stop_at(&mut self, at: (f32, f32, f32)) {
        self.time += 100;
        let info = movement_info(0, self.time, at);
        self.send(m::MSG_MOVE_STOP, info);
    }

    /// Every packet the connection receives until it has been quiet for a second: a reducer the
    /// CLI called has committed when the call returns, but its packets reach the socket later.
    fn settled(&mut self) -> Vec<NativePacket> {
        let mut packets = Vec::new();
        loop {
            let batch = self
                .connection
                .wait_for_packets(Duration::from_secs(1))
                .unwrap();
            if batch.is_empty() {
                packets.sort_by_key(|packet: &NativePacket| packet.id);
                return packets;
            }
            packets.extend(batch);
        }
    }

    /// The packets sent to the Character's own connection since the last call.
    fn own_packets(&mut self, opcode: u16) -> Vec<Vec<u8>> {
        let own = NativeAudience::Connection(self.connection.connection_id());
        self.settled()
            .into_iter()
            .filter(|packet| packet.audience == own && packet.opcode == Some(opcode))
            .map(|packet| packet.body)
            .collect()
    }
}

// 1.12 MovementInfo without Transport, swim pitch or jump: flags, time, x, y, z, facing, fall time.
fn movement_info(flags: u32, time: u32, (x, y, z): (f32, f32, f32)) -> Vec<u8> {
    let mut info = Vec::new();
    info.extend(flags.to_le_bytes());
    info.extend(time.to_le_bytes());
    for value in [x, y, z, 0.0] {
        info.extend(value.to_le_bytes());
    }
    info.extend(0u32.to_le_bytes());
    info
}

/// A packed GUID as SMSG_CLIENT_CONTROL_UPDATE carries it.
fn packed(guid: u64) -> Vec<u8> {
    let bytes = guid.to_le_bytes();
    let mask = bytes
        .iter()
        .enumerate()
        .fold(0u8, |mask, (bit, byte)| mask | u8::from(*byte != 0) << bit);
    let mut out = vec![mask];
    out.extend(bytes.iter().filter(|byte| **byte != 0));
    out
}

/// SMSG_FORCE_MOVE_ROOT and UNROOT: the packed GUID and the movement counter.
fn move_root(guid: u64, counter: u32) -> Vec<u8> {
    let mut body = packed(guid);
    body.extend(counter.to_le_bytes());
    body
}

/// The fields of the one CREATE `viewer` receives for each of `guids`.
fn creates(viewer: &mut ReducerConnection, guids: &[u64]) -> Vec<BTreeMap<String, u64>> {
    let connection = viewer.connection_id();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut packets = viewer.drain_packets();
    loop {
        let found: Vec<Vec<_>> = guids
            .iter()
            .map(|&guid| {
                object_updates(&packets, connection, guid)
                    .into_iter()
                    .filter(|(kind, _)| *kind != VALUES)
                    .map(|(_, values)| values)
                    .collect()
            })
            .collect();
        if found.iter().all(|creates| creates.len() == 1) {
            return found.into_iter().flatten().collect();
        }
        assert!(
            Instant::now() < deadline,
            "the viewer receives one CREATE for each unit, got {found:?}"
        );
        packets.extend(viewer.wait_for_packets(Duration::from_secs(1)).unwrap());
    }
}

/// The GUID a CREATE holds in the two words from `index`; zero when it is not sent.
fn guid_field(values: &BTreeMap<String, u64>, index: u16) -> u64 {
    let word = |index: u16| values.get(&format!("field_{index}")).copied().unwrap_or(0);
    word(index) | word(index + 1) << 32
}

fn client_control(guid: u64, allowed: bool) -> Vec<u8> {
    let mut body = packed(guid);
    body.push(u8::from(allowed));
    body
}

fn flags(row: &Row) -> u32 {
    number(row, "unit_flags")
}

/// The ten buttons of a charm's bar with `spells` on its four spell buttons.
fn charm_bar(spells: [u32; 4]) -> String {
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

const EMPTY: u32 = button(0, ACT_DISABLED);

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charmed_creature_takes_its_charmers_faction_and_a_bar_of_its_charm_spell_slots() {
    let mut warlock = charmer("charm-lands");
    let boar = warlock.boar(5, CHARM_LEVEL_CAP);
    warlock.settled();

    warlock.cast(CHARM, boar);

    let unit = warlock.unit(boar);
    assert_eq!(number::<u64>(&unit, "owner_guid"), warlock.guid);
    assert_eq!(number::<u32>(&unit, "faction_template"), OWN_FACTION);
    assert_ne!(
        flags(&unit) & PLAYER_CONTROLLED,
        0,
        "vmangos HandleModCharm sets UNIT_FLAG_PLAYER_CONTROLLED for a Character's charm"
    );
    let charms = warlock.charms();
    assert_eq!(charms.len(), 1, "{charms:?}");
    assert_eq!(number::<u64>(&charms[0], "charmed_guid"), boar);
    assert_eq!(number::<u64>(&charms[0], "charmer_guid"), warlock.guid);
    assert_eq!(number::<u32>(&charms[0], "spell_id"), CHARM);
    assert_eq!(number::<u32>(&charms[0], "kind"), AURA_MOD_CHARM);
    assert_eq!(number::<u32>(&charms[0], "own_faction"), ENEMY_FACTION);
    assert!(
        warlock.threat(boar, warlock.guid).is_empty(),
        "vmangos empties the threat list of a charmed creature"
    );

    let bars = warlock.bars();
    assert_eq!(bars.len(), 1, "one bar for the one charm: {bars:?}");
    let claw = button(CLAW, ACT_DISABLED);
    assert_eq!(
        bars[0]["spells"],
        column(&[claw, button(HIDE, ACT_PASSIVE)]),
        "vmangos InitCharmCreateSpells knows every slot spell, a passive one as passive"
    );
    assert_eq!(
        bars[0]["buttons"],
        charm_bar([claw, EMPTY, EMPTY, EMPTY]),
        "a harmful slot spell takes the first spell button with autocast off"
    );
    assert!(warlock.holds(boar, HIDE), "a passive slot spell is applied");

    let own = NativeAudience::Connection(warlock.connection.connection_id());
    let packets: Vec<_> = warlock
        .settled()
        .into_iter()
        .filter(|p| {
            p.audience == own
                && matches!(p.opcode, Some(SMSG_CLIENT_CONTROL_UPDATE | SMSG_PET_SPELLS))
        })
        .collect();
    assert_eq!(
        packets.iter().filter_map(|p| p.opcode).collect::<Vec<_>>(),
        [SMSG_CLIENT_CONTROL_UPDATE, SMSG_PET_SPELLS]
    );
    assert_eq!(packets[0].body, client_control(boar, true));
    let packet = &packets[1].body;
    assert_eq!(packet[..8], boar.to_le_bytes());
    let duration = u32::from_le_bytes(packet[8..12].try_into().unwrap());
    assert!(
        (1..=300_000).contains(&duration),
        "vmangos CharmSpellInitialize sends what is left of the charm Aura: {duration}"
    );
    assert_eq!(
        packet[12..14],
        [REACT_DEFENSIVE as u8, COMMAND_FOLLOW as u8],
        "a charm follows and defends"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_freed_from_a_charm_returns_to_its_faction_and_attacks_its_former_charmer() {
    let mut warlock = charmer("charm-ends");
    let boar = warlock.boar(5, CHARM_LEVEL_CAP);
    warlock.cast(CHARM, boar);
    let max_health: i64 = number(
        &warlock.shard.query_rows(&format!(
            "SELECT max_health FROM game_world_entity WHERE guid = {boar}"
        ))[0],
        "max_health",
    );
    warlock.settled();

    assert_eq!(warlock.tagger(boar), None);
    warlock
        .shard
        .assert_call("debug_stage_creature_return", &[&boar.to_string()]);
    warlock.end_aura(boar, CHARM);
    assert_eq!(warlock.tagger(boar), None, "retaliation deals no damage");
    assert_eq!(warlock.melee_target(boar), Some(warlock.guid));

    let unit = warlock.unit(boar);
    assert_eq!(number::<u64>(&unit, "owner_guid"), 0);
    assert_eq!(number::<u32>(&unit, "faction_template"), ENEMY_FACTION);
    assert_eq!(flags(&unit) & PLAYER_CONTROLLED, 0);
    assert!(warlock.charms().is_empty());
    assert!(warlock.bars().is_empty(), "the charm's bar goes with it");
    assert_eq!(
        warlock.threat(boar, warlock.guid),
        vec![max_health],
        "vmangos AddThreat(caster, GetMaxHealth()) when a charm ends"
    );
    let cleared = warlock.own_packets(SMSG_PET_SPELLS);
    assert_eq!(
        cleared,
        vec![0u64.to_le_bytes().to_vec()],
        "vmangos RemovePetActionBar sends an empty SMSG_PET_SPELLS"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charm_is_refused_above_its_level_cap_and_while_the_caster_holds_another_charm() {
    let warlock = charmer("charm-gates");
    let strong = warlock.boar(5, CHARM_LEVEL_CAP + 1);
    warlock.cast_is_refused(CHARM, strong, "the target's level is above the charm's");
    assert!(warlock.charms().is_empty());

    let first = warlock.boar(6, CHARM_LEVEL_CAP);
    warlock.cast(CHARM, first);
    let second = warlock.boar(7, CHARM_LEVEL_CAP);
    warlock.cast_is_refused(CHARM, second, "the caster holds a charm");

    let charms = warlock.charms();
    assert_eq!(charms.len(), 1, "{charms:?}");
    assert_eq!(number::<u64>(&charms[0], "charmed_guid"), first);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charmed_creature_casts_its_slot_spell_by_its_button_and_obeys_dismiss() {
    let mut warlock = charmer("charm-commands");
    let boar = warlock.boar(5, CHARM_LEVEL_CAP);
    let victim = warlock.boar(8, CHARM_LEVEL_CAP);
    warlock.cast(CHARM, boar);

    warlock.press(boar, button(CLAW, ACT_DISABLED), victim);
    let cooldowns = warlock.shard.query_rows(&format!(
        "SELECT spell_id FROM game_spell_cd WHERE caster_guid = {boar} AND spell_id = {CLAW}"
    ));
    assert_eq!(
        cooldowns.len(),
        1,
        "the cast starts the cooldown of the charm spell slot, which the spell itself lacks"
    );

    warlock.press(boar, button(COMMAND_DISMISS, ACT_COMMAND), 0);
    assert!(
        warlock.charms().is_empty(),
        "vmangos HandlePetCommand frees a charm on COMMAND_DISMISS"
    );
    assert!(!warlock.holds(boar, CHARM));
    assert_eq!(number::<u64>(&warlock.unit(boar), "owner_guid"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_wild_creatures_zero_slot_overrides_normal_spell_recovery() {
    let warlock = charmer("wild-slot");
    let boar = warlock.boar(5, CHARM_LEVEL_CAP);
    warlock.shard.assert_sql(&format!(
        "UPDATE game_creature_charm_spell SET cooldown_min_secs = 0, cooldown_max_secs = 0 WHERE spell_id = {CLAW}"
    ));
    warlock.shard.assert_sql(&format!(
        "UPDATE game_spell SET cooldown_ms = 60000 WHERE spell_id = {CLAW}"
    ));
    for _ in 0..2 {
        warlock.shard.assert_call(
            "debug_begin_cast",
            &[
                &boar.to_string(),
                &CLAW.to_string(),
                &warlock.guid.to_string(),
            ],
        );
    }
    assert!(warlock
        .shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_spell_cd WHERE caster_guid = {boar} AND spell_id = {CLAW}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_timed_charm_spell_starts_its_slot_recovery_only_when_it_finishes() {
    const SMSG_SPELL_COOLDOWN: u16 = 0x0134;
    let mut warlock = charmer("charm-recovery");
    warlock.shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 2000, cooldown_ms = 60000 WHERE spell_id = {CLAW}"
    ));
    let boar = warlock.boar(5, CHARM_LEVEL_CAP);
    let victim = warlock.boar(8, CHARM_LEVEL_CAP);
    warlock.cast(CHARM, boar);
    warlock.settled();
    warlock.press(boar, button(CLAW, ACT_DISABLED), victim);
    let timers = format!(
        "SELECT spell_id FROM game_spell_cd WHERE caster_guid = {boar} AND spell_id = {CLAW}"
    );
    assert_eq!(
        warlock
            .shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_pending_cast WHERE caster_guid = {boar}"
            ))
            .len(),
        1
    );
    assert!(warlock.shard.query_rows(&timers).is_empty());
    warlock.advance_seconds(3);
    assert_eq!(warlock.shard.query_rows(&timers).len(), 1);
    let mut expected = boar.to_le_bytes().to_vec();
    expected.extend(CLAW.to_le_bytes());
    expected.extend((CLAW_COOLDOWN_SECS * 1000).to_le_bytes());
    assert_eq!(warlock.own_packets(SMSG_SPELL_COOLDOWN), [expected]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_heartbeat_breaks_a_charm_its_creature_resists_and_spares_one_it_cannot_resist() {
    let warlock = charmer("charm-heartbeat");
    let boar = warlock.boar(5, CHARM_LEVEL_CAP);
    warlock.cast(CHARM, boar);

    // ALWAYS_HIT exempts this cast even if the spell definition and the target change later.
    warlock.shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = {CAST_FLAG_IGNORE_RESISTANCES} WHERE spell_id = {CHARM}"
    ));
    warlock.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 73 WHERE guid = {boar}"
    ));
    warlock.shard.insert_row(
        "game_conformance_held_spell_draw",
        &[
            ("caster_guid", &warlock.guid),
            ("target_guid", &boar),
            ("draw", &0u32),
        ],
    );
    warlock.advance_seconds(5);
    assert!(warlock.holds(boar, CHARM));
    warlock.shard.assert_call(
        "debug_kill_creature",
        &[&warlock.guid.to_string(), &boar.to_string()],
    );

    // A second cast skips initial resistance but still has a 1% heartbeat. A level
    // change after landing would raise that to 78% if the chance were recomputed.
    let boar = warlock.boar(6, CHARM_LEVEL_CAP);
    warlock.cast(CHARM, boar);
    warlock.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 73 WHERE guid = {boar}"
    ));
    warlock.shard.assert_sql(&format!(
        "UPDATE game_conformance_held_spell_draw SET target_guid = {boar}, draw = 100 WHERE caster_guid = {}",
        warlock.guid
    ));
    warlock.advance_seconds(5);
    assert!(
        warlock.holds(boar, CHARM),
        "a draw equal to the chance holds"
    );
    let heartbeat = warlock.shard.query_rows(&format!(
        "SELECT heartbeat_due_ms FROM game_charm WHERE charmed_guid = {boar}"
    ));
    assert_eq!(
        number::<u32>(&heartbeat[0], "heartbeat_due_ms"),
        10_000,
        "the first roll must have consumed the equal draw before it changes"
    );
    warlock.shard.assert_sql(&format!(
        "UPDATE game_conformance_held_spell_draw SET draw = 99 WHERE caster_guid = {}",
        warlock.guid
    ));
    warlock.advance_seconds(4);
    assert!(warlock.holds(boar, CHARM));
    warlock.advance_seconds(1);
    assert!(
        warlock.charms().is_empty(),
        "a draw below the chance breaks at five seconds"
    );
    assert!(!warlock.holds(boar, CHARM));
    assert_eq!(
        number::<u32>(&warlock.unit(boar), "faction_template"),
        ENEMY_FACTION
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn mind_control_checks_range_without_rolling_resistance_before_five_seconds() {
    let priest = charmer("possession-heartbeat");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    let flags = CAST_FLAG_CHANNELED | CAST_FLAG_IGNORE_RESISTANCES;
    priest.shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = {flags} WHERE spell_id = {MIND_CONTROL}"
    ));
    priest.cast(MIND_CONTROL, boar);
    priest.shard.insert_row(
        "game_conformance_held_spell_draw",
        &[
            ("caster_guid", &priest.guid),
            ("target_guid", &boar),
            ("draw", &0u32),
        ],
    );
    priest.advance_seconds(4);
    assert!(priest.holds(boar, MIND_CONTROL));
    priest.advance_seconds(1);
    assert!(!priest.holds(boar, MIND_CONTROL));
    assert!(priest.charms().is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charmed_creature_that_dies_leaves_its_own_corpse_and_its_charmers_death_frees_a_charm() {
    let warlock = charmer("charm-deaths");
    let boar = warlock.boar(5, CHARM_LEVEL_CAP);
    warlock.cast(CHARM, boar);
    warlock.shard.assert_call(
        "debug_kill_creature",
        &[&warlock.guid.to_string(), &boar.to_string()],
    );
    let corpse = warlock.unit(boar);
    assert_eq!(corpse["dead"], "true", "the creature stays as a corpse");
    assert_eq!(number::<u64>(&corpse, "owner_guid"), 0);
    assert_eq!(number::<u32>(&corpse, "faction_template"), ENEMY_FACTION);
    assert!(warlock.charms().is_empty());
    assert!(warlock.bars().is_empty());
    assert!(
        warlock.threat(boar, warlock.guid).is_empty(),
        "a creature that death freed does not turn on its charmer"
    );

    let second = warlock.boar(6, CHARM_LEVEL_CAP);
    warlock.cast(CHARM, second);
    warlock.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false WHERE guid = {}",
        warlock.guid
    ));
    warlock
        .shard
        .assert_call("debug_set_health", &[&warlock.guid.to_string(), "0"]);
    assert!(
        warlock.charms().is_empty(),
        "vmangos Player death calls Unit::Uncharm"
    );
    assert_eq!(number::<u64>(&warlock.unit(second), "owner_guid"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_walking_possessor_switches_an_idle_running_creature_to_walk() {
    const SET_WALK: u16 = 0x030e;
    let mut priest = charmer("possession-walk");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    priest.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET movement_flags = 0 WHERE guid = {boar}"
    ));
    priest.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET movement_flags = {} WHERE guid = {}",
        lyracore_shared::movement_flags::WALK_MODE,
        priest.guid
    ));
    priest.settled();
    priest.cast(POSSESS, boar);
    assert!(priest.settled().iter().any(|packet| {
        packet.opcode == Some(SET_WALK)
            && matches!(packet.audience, NativeAudience::Aoi { entity_guid, .. } if entity_guid == boar)
    }));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_possessor_moves_the_creature_only_after_its_client_takes_the_mover() {
    let mut priest = charmer("possession-mover");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    priest.stop_at(position(&priest.unit(priest.guid)));
    assert_eq!(priest.permitted_mover(), Some(priest.guid));
    priest.settled();

    priest.cast(POSSESS, boar);

    let unit = priest.unit(boar);
    assert_ne!(flags(&unit) & POSSESSED, 0);
    assert_eq!(number::<u32>(&unit, "faction_template"), OWN_FACTION);
    assert_eq!(
        priest.own_packets(SMSG_CLIENT_CONTROL_UPDATE),
        vec![client_control(boar, true)],
        "vmangos Unit::UpdateControl hands the possessor's client the unit"
    );
    assert_eq!(
        priest.permitted_mover(),
        Some(priest.guid),
        "vmangos GetConfirmedMover lets the client move its own body until it takes the unit"
    );
    let bars = priest.bars();
    assert_eq!(bars.len(), 1, "{bars:?}");
    let mut possess_bar = vec![
        button(COMMAND_ATTACK, ACT_COMMAND),
        button(CLAW, ACT_PASSIVE),
    ];
    possess_bar.resize(10, button(0, ACT_PASSIVE));
    assert_eq!(
        bars[0]["buttons"],
        column(&possess_bar),
        "vmangos InitPossessCreateSpells: Attack, then each slot spell that is not passive"
    );

    // A movement the client sends before it takes the unit moves its own body, not the unit.
    let (start_at, boar_at) = (
        position(&priest.unit(priest.guid)),
        position(&priest.unit(boar)),
    );
    let body_at = (start_at.0 + 1.0, start_at.1, start_at.2);
    priest.stop_at(body_at);
    assert_eq!(position(&priest.unit(priest.guid)), body_at);
    assert_eq!(position(&priest.unit(boar)), boar_at);
    let stray = (boar_at.0 + 20.0, boar_at.1, boar_at.2);

    priest.take_mover(boar);
    assert_eq!(priest.permitted_mover(), Some(boar));
    priest.settled();
    let driven = (boar_at.0 + 3.0, boar_at.1, boar_at.2);
    priest.time += 100;
    let info = movement_info(FORWARD, priest.time, driven);
    priest.send(m::MSG_MOVE_START_FORWARD, info.clone());
    assert_eq!(position(&priest.unit(boar)), driven);
    assert_eq!(
        position(&priest.unit(priest.guid)),
        body_at,
        "the possessor's body stands"
    );
    let relays: Vec<NativePacket> = priest
        .connection
        .drain_packets()
        .into_iter()
        .filter(|packet| packet.opcode == Some(m::MSG_MOVE_START_FORWARD as u16))
        .collect();
    assert_eq!(relays.len(), 1, "{relays:?}");
    assert_eq!(
        relays[0].audience,
        NativeAudience::Aoi {
            layer: 0,
            entity_guid: boar,
            exclude_connection: Some(priest.connection.connection_id()),
        },
        "observers of the creature see it move, and its possessor's client is not told again"
    );
    assert!(relays[0].body.ends_with(&info));

    priest.end_aura(boar, POSSESS);
    assert_eq!(flags(&priest.unit(boar)) & POSSESSED, 0);
    assert_eq!(
        priest.own_packets(SMSG_CLIENT_CONTROL_UPDATE),
        vec![
            client_control(priest.guid, true),
            client_control(boar, false)
        ],
        "vmangos ModPossess unapply: UpdateControl gives the possessor its body, then takes the unit"
    );
    assert_eq!(
        priest.permitted_mover(),
        None,
        "the body is not moved by a packet the client sent for the creature"
    );
    priest.stop_at(stray);
    assert_eq!(position(&priest.unit(priest.guid)), body_at);
    priest.take_mover(priest.guid);
    priest.assert_body_moves_while_attacked_by(boar);

    priest
        .shard
        .assert_call("debug_set_health", &[&boar.to_string(), "0"]);
    assert_eq!(priest.melee_target(boar), None);
    assert_eq!(priest.permitted_mover(), Some(priest.guid));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charmed_character_loses_its_client_and_acts_under_its_charmers_faction() {
    let mut victim = charmer("charmed-character");
    let boar = victim.boar(5, CHARM_LEVEL_CAP);
    // The charm's level cap holds for a creature caster too, vmangos SPELL_FAILED_HIGHLEVEL.
    victim.shard.assert_call(
        "debug_set_level",
        &[&victim.guid.to_string(), &CHARM_LEVEL_CAP.to_string()],
    );
    let at = position(&victim.unit(victim.guid));
    victim.stop_at(at);
    assert_eq!(victim.permitted_mover(), Some(victim.guid));
    victim.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false WHERE guid = {}",
        victim.guid
    ));
    victim.settled();

    victim.shard.assert_call(
        "debug_force_cast_at",
        &[
            &boar.to_string(),
            &CHARM.to_string(),
            &victim.guid.to_string(),
        ],
    );

    let unit = victim.unit(victim.guid);
    assert_eq!(number::<u32>(&unit, "faction_template"), ENEMY_FACTION);
    assert_eq!(
        flags(&unit) & PLAYER_CONTROLLED,
        0,
        "vmangos removes UNIT_FLAG_PLAYER_CONTROLLED from a Character a creature charms"
    );
    assert_eq!(number::<u64>(&unit, "owner_guid"), 0);
    assert_eq!(
        victim.own_packets(SMSG_CLIENT_CONTROL_UPDATE),
        vec![client_control(victim.guid, false)]
    );
    assert_eq!(victim.permitted_mover(), None);
    victim.stop_at((at.0 + 5.0, at.1, at.2));
    assert_eq!(
        position(&victim.unit(victim.guid)),
        at,
        "a charmed Character's client moves nothing"
    );

    victim.end_aura(victim.guid, CHARM);
    let unit = victim.unit(victim.guid);
    assert_eq!(number::<u32>(&unit, "faction_template"), OWN_FACTION);
    assert_ne!(flags(&unit) & PLAYER_CONTROLLED, 0);
    assert_eq!(
        victim.own_packets(SMSG_CLIENT_CONTROL_UPDATE),
        vec![client_control(victim.guid, true)]
    );
    assert_eq!(victim.permitted_mover(), Some(victim.guid));
    assert!(victim.charms().is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_a_creature_charms_attacks_one_it_fights_and_goes_free_when_it_stops() {
    let victim = charmer("charmed-character-fights");
    let boar = victim.boar(5, CHARM_LEVEL_CAP);
    victim.shard.assert_call(
        "debug_set_level",
        &[&victim.guid.to_string(), &CHARM_LEVEL_CAP.to_string()],
    );
    let ally = victim.boar(6, CHARM_LEVEL_CAP);
    victim.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {OWN_FACTION} WHERE guid = {ally}"
    ));
    victim.shard.insert_row(
        "game_threat",
        &[
            ("id", &9_001),
            ("creature_guid", &boar),
            ("source_guid", &ally),
            ("threat", &100),
        ],
    );

    victim.shard.assert_call(
        "debug_force_cast_at",
        &[
            &boar.to_string(),
            &CHARM.to_string(),
            &victim.guid.to_string(),
        ],
    );
    assert_eq!(
        victim.melee_target(victim.guid),
        Some(ally),
        "vmangos PlayerControlledAI turns the body on a unit its creature charmer fights"
    );

    victim.shard.assert_sql(&format!(
        "DELETE FROM game_threat WHERE creature_guid = {boar}"
    ));
    victim.shard.assert_sql(&format!(
        "DELETE FROM game_melee_attack WHERE attacker_guid = {boar}"
    ));
    victim.advance_seconds(2);
    assert!(
        victim.charms().is_empty(),
        "vmangos PlayerControlledAI ends the charm when its creature charmer leaves combat"
    );
    assert_eq!(
        number::<u32>(&victim.unit(victim.guid), "faction_template"),
        OWN_FACTION
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_mind_controlled_mob_keeps_its_loot_tag_and_its_attackers_turn_on_the_priest() {
    let priest = charmer("charm-tag-threat");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    priest.damage(boar, priest.guid);
    priest.cast(CHARM, boar);
    assert_eq!(
        priest.tagger(boar),
        Some(priest.guid),
        "vmangos keeps the loot recipient through a charm"
    );

    let wolf = priest.boar(9, CHARM_LEVEL_CAP);
    priest
        .shard
        .assert_call("debug_engage", &[&wolf.to_string(), &boar.to_string()]);
    priest.shard.insert_row(
        "game_threat",
        &[
            ("id", &9_002),
            ("creature_guid", &wolf),
            ("source_guid", &boar),
            ("threat", &500),
        ],
    );
    priest.end_aura(boar, CHARM);
    // HandleModCharm explicitly deletes hostile references after RemoveAttackersThreat.
    assert!(priest.threat(wolf, boar).is_empty());
    assert_eq!(priest.tagger(wolf), None);
    assert_eq!(
        priest.threat(wolf, priest.guid),
        vec![1],
        "vmangos RemoveAttackersThreat moves each attacker onto the charmer with 1 threat"
    );

    let rival = priest.rival();
    // vmangos `IsValidAttackTarget`: the rival may harm what the priest controls once the rival is
    // hostile to it and the priest is flagged for PvP.
    let flagged = flags(&priest.unit(priest.guid)) | PVP;
    priest.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {flagged} WHERE guid = {}",
        priest.guid
    ));
    priest.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {ENEMY_FACTION} WHERE guid = {rival}"
    ));
    let mob = priest.boar(6, CHARM_LEVEL_CAP);
    priest.cast(CHARM, mob);
    priest.damage(mob, rival);
    assert_eq!(
        priest.tagger(mob),
        Some(rival),
        "vmangos tags a charmed creature that is not a pet on damage"
    );
    priest.shard.assert_call(
        "debug_kill_creature",
        &[&rival.to_string(), &mob.to_string()],
    );
    let eligible = priest.shard.query_rows(&format!(
        "SELECT eligible_guid FROM game_corpse_loot_eligible WHERE corpse_guid = {mob}"
    ));
    assert_eq!(
        eligible
            .iter()
            .map(|row| number::<u64>(row, "eligible_guid"))
            .collect::<Vec<_>>(),
        vec![rival],
        "the killer's side loots the charmed creature"
    );
    let xp: u32 = number(
        &priest.shard.query_rows(&format!(
            "SELECT xp FROM game_world_entity WHERE guid = {rival}"
        ))[0],
        "xp",
    );
    assert!(xp > 0, "the killer's side gets the experience");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_possessor_ends_its_channelled_possession_by_cancelling_its_harmful_aura() {
    let mut priest = charmer("possession-cancel");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    priest.cast(MIND_CONTROL, boar);
    assert_eq!(priest.charms().len(), 1);

    priest.send(CMSG_CANCEL_AURA, MIND_CONTROL.to_le_bytes().to_vec());
    assert!(
        priest.charms().is_empty(),
        "vmangos HandleCancelAuraOpcode lets a client that moves another unit end a possess spell"
    );
    assert!(!priest.holds(boar, MIND_CONTROL));
    assert_eq!(
        number::<u32>(&priest.unit(boar), "faction_template"),
        ENEMY_FACTION
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_charmed_creature_leaves_its_rest_and_melees_and_chases_whatever_its_template_traits_say() {
    const SITTING: u32 = 1;
    const WORKING: u32 = 69;
    const MOUNT_DISPLAY: u32 = 2_404;
    let mut warlock = charmer("charm-rest-traits");
    let boar = warlock.boar(5, CHARM_LEVEL_CAP);
    let victim = warlock.boar(12, 10);
    warlock.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_1 = {SITTING}, emote_state = {WORKING}, \
         mount_display_id = {MOUNT_DISPLAY}, traits = {} WHERE guid = {boar}",
        RESTS | NO_MELEE | SESSILE
    ));
    let rest = |shard: &Standalone, guid: u64| {
        let row = &shard.query_rows(&format!(
            "SELECT unit_bytes_1, emote_state, mount_display_id, traits, health \
             FROM game_world_entity WHERE guid = {guid}"
        ))[0];
        (
            number::<u32>(row, "unit_bytes_1") & 0xFF,
            number::<u32>(row, "emote_state"),
            number::<u32>(row, "mount_display_id"),
            number::<u32>(row, "traits") & RESTS,
            number::<u32>(row, "health"),
        )
    };
    let victim_health = rest(&warlock.shard, victim).4;

    warlock.cast(CHARM, boar);
    let (stand_state, emote_state, mount, rests, _) = rest(&warlock.shard, boar);
    assert_eq!(
        (stand_state, emote_state, mount),
        (0, 0, 0),
        "vmangos OnEnterCombat stands, unmounts and stills a creature a charm's hit engages"
    );
    assert_eq!(rests, RESTS, "the creature rests again once it evades home");

    // Before the first 5 s heartbeat roll; the victim stands out of the boar's reach.
    warlock.press(boar, button(COMMAND_ATTACK, ACT_COMMAND), victim);
    warlock.advance_seconds(4);
    assert!(
        rest(&warlock.shard, victim).4 < victim_health,
        "vmangos PetAI chases and swings whatever its template's SESSILE and NO_MELEE say"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_possessors_client_is_rooted_while_its_possessed_creature_is_held() {
    let mut priest = charmer("possession-root");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    let stunner = priest.boar(8, CHARM_LEVEL_CAP);
    priest.cast(POSSESS, boar);
    priest.take_mover(boar);
    assert_eq!(priest.permitted_mover(), Some(boar));
    priest.settled();

    priest.force_cast(stunner, STUN, boar);
    assert_eq!(
        priest.own_packets(SMSG_FORCE_MOVE_ROOT),
        vec![move_root(boar, 0)],
        "vmangos SetRooted queues the root for the client that moves the unit"
    );
    assert_eq!(priest.permitted_mover(), None);

    priest.end_aura(boar, STUN);
    assert_eq!(
        priest.own_packets(SMSG_FORCE_MOVE_UNROOT),
        vec![move_root(boar, 1)]
    );
    assert_eq!(priest.permitted_mover(), Some(boar));

    priest.force_cast(stunner, STUN, boar);
    priest.settled();
    priest.take_mover(boar);
    assert_eq!(
        priest.own_packets(SMSG_FORCE_MOVE_ROOT),
        vec![move_root(boar, 3)],
        "vmangos HandleSetActiveMoverOpcode roots a held creature its client takes"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_possessed_character_flees_and_stops_when_the_fear_ends() {
    let mut priest = charmer("possessed-fear");
    let rival = priest.rival();
    let scarer = priest.boar(8, CHARM_LEVEL_CAP);
    let flagged = flags(&priest.unit(rival)) | PVP;
    priest.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {ENEMY_FACTION}, unit_flags = {flagged}, godmode = false WHERE guid = {rival}"
    ));
    priest.shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 0 WHERE spell_id = {POSSESS}"
    ));
    priest.force_cast(priest.guid, POSSESS, rival);
    priest.take_mover(rival);
    assert_eq!(priest.permitted_mover(), Some(rival));
    let start = position(&priest.unit(rival));
    priest.force_cast(scarer, FEAR, rival);
    assert_eq!(priest.permitted_mover(), None);
    priest.advance_seconds(1);
    assert_ne!(position(&priest.unit(rival)), start);
    priest.end_aura(rival, FEAR);
    assert_eq!(priest.permitted_mover(), Some(rival));
    let stopped = position(&priest.unit(rival));
    priest.advance_seconds(1);
    assert_eq!(position(&priest.unit(rival)), stopped);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn confusion_takes_control_without_rooting_the_possessed_creature() {
    let mut priest = charmer("possession-confuse");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    let caster = priest.boar(8, CHARM_LEVEL_CAP);
    priest.cast(POSSESS, boar);
    priest.take_mover(boar);
    priest.settled();
    priest.force_cast(caster, CONFUSE, boar);
    priest.take_mover(boar);
    assert_eq!(priest.permitted_mover(), None);
    let packets = priest.settled();
    assert!(packets.iter().any(|packet| {
        packet.opcode == Some(SMSG_CLIENT_CONTROL_UPDATE)
            && packet.body == client_control(boar, false)
    }));
    assert!(!packets.iter().any(|packet| {
        matches!(
            packet.opcode,
            Some(SMSG_FORCE_MOVE_ROOT | SMSG_SPLINE_MOVE_ROOT)
        )
    }));
    let start = position(&priest.unit(boar));
    priest.advance_seconds(3);
    assert_ne!(position(&priest.unit(boar)), start);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_last_fear_leg_blocks_steering_until_the_possessed_creature_lands() {
    let mut priest = charmer("fear-landing");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    let scarer = priest.boar(8, CHARM_LEVEL_CAP);
    priest.cast(POSSESS, boar);
    priest.take_mover(boar);
    priest.force_cast(scarer, FEAR, boar);
    priest.advance_seconds(1);
    priest.end_aura(boar, FEAR);
    assert_eq!(priest.permitted_mover(), None);
    let at = position(&priest.unit(boar));
    priest.stop_at((at.0 + 2.0, at.1, at.2));
    assert_eq!(position(&priest.unit(boar)), at);
    priest.advance_seconds(6);
    assert_ne!(position(&priest.unit(boar)), at);
    assert_eq!(priest.permitted_mover(), Some(boar));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_feared_possessed_creature_flees_on_its_own_and_its_possessor_steers_it_after() {
    let mut priest = charmer("possession-fear");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    let scarer = priest.boar(8, CHARM_LEVEL_CAP);
    priest.cast(POSSESS, boar);
    priest.take_mover(boar);
    priest.settled();

    priest.force_cast(scarer, FEAR, boar);
    assert_eq!(
        priest.own_packets(SMSG_CLIENT_CONTROL_UPDATE),
        vec![client_control(boar, false)],
        "vmangos FearMovementGenerator::Initialize calls Unit::UpdateControl"
    );
    assert_eq!(priest.permitted_mover(), None);
    let held_at = position(&priest.unit(boar));
    priest.time += 100;
    let steered = (held_at.0 + 3.0, held_at.1, held_at.2);
    priest.send(
        m::MSG_MOVE_START_FORWARD,
        movement_info(FORWARD, priest.time, steered),
    );
    assert_eq!(
        position(&priest.unit(boar)),
        held_at,
        "the possessor's packets move nothing while the unit flees"
    );
    // The first fear leg spans 0.8–1.3 times 28 yd. At 7 yd/s it can take 5.2 s
    // plus the initial cycle delay. Within a grid cell the stored pose changes on landing.
    priest.advance_seconds(1);
    assert_eq!(
        priest
            .shard
            .query_rows(&format!(
                "SELECT guid FROM game_creature_spline WHERE guid = {boar}"
            ))
            .len(),
        1,
        "fear starts a server-controlled leg"
    );
    priest.advance_seconds(6);
    let fled_at = position(&priest.unit(boar));
    assert_ne!(fled_at, held_at, "the creature cycle moves the feared unit");

    priest.end_aura(boar, FEAR);
    assert_eq!(
        priest.own_packets(SMSG_CLIENT_CONTROL_UPDATE),
        vec![client_control(boar, true)],
        "FearMovementGenerator::Finalize gives the possessor the unit back"
    );
    // The control packet arrives before the last server spline finishes.
    priest.advance_seconds(7);
    assert_eq!(priest.permitted_mover(), Some(boar));
    let landed = position(&priest.unit(boar));
    let driven = (landed.0 + 1.0, landed.1, landed.2);
    priest.stop_at(driven);
    assert_eq!(
        position(&priest.unit(boar)),
        driven,
        "the possessor's client clock still moves the unit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_possessor_sees_from_where_the_leg_of_its_creature_draws_it() {
    let mut priest = charmer("possession-leg-sight");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    priest.cast(POSSESS, boar);
    priest.take_mover(boar);
    let (x, y, z) = position(&priest.unit(boar));
    priest.stop_at((x + 2.0, y, z));
    let [ahead, y, z] = [x + 12.0, y, z].map(|axis| axis.to_string());
    priest.shard.assert_call(
        "debug_encounter_move",
        &[&boar.to_string(), &ahead, &y, &z, "false"],
    );
    let viewer = &priest.shard.query_rows(&format!(
        "SELECT focus, remote FROM game_aoi_viewer WHERE guid = {}",
        priest.guid
    ))[0];
    assert_eq!(
        (&viewer["focus"][..], &viewer["remote"][..]),
        ("0", "false"),
        "a stored move of the creature leaves only its cell in the viewer row"
    );
    // The stored position trails the leg until the next creature pass.
    let drawn = x + 130.0;
    priest.shard.assert_sql(&format!(
        "UPDATE game_creature_spline SET sx = {drawn}, dx = {drawn}, dur_ms = 600000 \
         WHERE guid = {boar}"
    ));

    let beside_the_body = priest.boar(1, CHARM_LEVEL_CAP);

    assert!(priest
        .shard
        .query_rows(&format!(
            "SELECT id FROM game_aoi_grant WHERE viewer_guid = {} AND layer = 0 \
             AND entity_guid = {beside_the_body}",
            priest.guid
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_possessed_creature_keeps_its_rest_until_its_possessor_first_moves_it() {
    const SITTING: u32 = 1;
    const WORKING: u32 = 69;
    const MOUNT_DISPLAY: u32 = 2_404;
    let mut priest = charmer("possession-rest");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    priest.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_1 = {SITTING}, emote_state = {WORKING}, \
         mount_display_id = {MOUNT_DISPLAY}, traits = {RESTS} WHERE guid = {boar}"
    ));
    let rest = |shard: &Standalone| {
        let row = &shard.query_rows(&format!(
            "SELECT unit_bytes_1, emote_state, mount_display_id FROM game_world_entity \
             WHERE guid = {boar}"
        ))[0];
        (
            number::<u32>(row, "unit_bytes_1") & 0xFF,
            number::<u32>(row, "emote_state"),
            number::<u32>(row, "mount_display_id"),
        )
    };

    priest.cast(POSSESS, boar);
    assert_eq!(
        rest(&priest.shard),
        (SITTING, WORKING, MOUNT_DISPLAY),
        "vmangos Spell::DoSpellHitOnUnit does not engage a creature a possession hits"
    );

    priest.take_mover(boar);
    let at = position(&priest.unit(boar));
    priest.time += 100;
    priest.send(
        m::MSG_MOVE_START_FORWARD,
        movement_info(FORWARD, priest.time, (at.0 + 1.0, at.1, at.2)),
    );
    assert_eq!(
        rest(&priest.shard),
        (0, 0, MOUNT_DISPLAY),
        "vmangos HandleInterruptsOnMovement stands the creature up and ends its emote state"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn eyes_of_the_beast_dismisses_a_pet_out_of_range_when_its_client_takes_the_character_back() {
    let mut hunter = charmer("eyes-of-the-beast-range");
    let pet = hunter.tame();
    hunter.stop_at(position(&hunter.unit(hunter.guid)));

    hunter.cast(EYES, pet);
    hunter.take_mover(pet);
    assert_eq!(hunter.permitted_mover(), Some(pet));
    let near = position(&hunter.unit(pet));
    hunter.stop_at((near.0 + 20.0, near.1, near.2));
    hunter.end_aura(pet, EYES);
    hunter.take_mover(hunter.guid);
    assert!(hunter.in_world(pet), "a pet within the map's 100 yd stays");

    hunter.cast(EYES, pet);
    hunter.take_mover(pet);
    let at = position(&hunter.unit(pet));
    hunter.stop_at((at.0 + 150.0, at.1, at.2));
    hunter.take_mover(hunter.guid);
    assert!(hunter.in_world(pet));
    assert_eq!(
        hunter.permitted_mover(),
        Some(pet),
        "vmangos HandleSetActiveMoverOpcode refuses the Character while it moves its pet"
    );
    hunter.end_aura(pet, EYES);
    assert!(hunter.in_world(pet), "the possession's end leaves the pet");
    hunter.take_mover(hunter.guid);
    assert!(
        !hunter.in_world(pet),
        "vmangos HandleSetActiveMoverOpcode dismisses a pet beyond the grid activation distance"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_viewer_that_meets_charmers_later_sees_charm_and_charmed_by_and_no_creature_summoner() {
    let warlock = charmer("charm-later-viewer");
    let boar = warlock.boar(5, CHARM_LEVEL_CAP);
    warlock.cast(CHARM, boar);
    let master = warlock.boar(6, CHARM_LEVEL_CAP);
    let thrall = warlock.boar(7, CHARM_LEVEL_CAP);
    warlock.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {OWN_FACTION} WHERE guid = {thrall}"
    ));
    warlock.force_cast(master, CHARM, thrall);
    assert_eq!(warlock.charms().len(), 2);

    let (_, mut viewer) = enter_viewer_beside(&warlock.shard, "Watcher", warlock.guid);
    let created = creates(&mut viewer, &[warlock.guid, boar, master, thrall]);

    assert_eq!(
        guid_field(&created[0], UNIT_CHARM),
        boar,
        "vmangos UNIT_FIELD_CHARM is public, so a later CREATE carries it"
    );
    assert_eq!(guid_field(&created[1], UNIT_CHARMEDBY), warlock.guid);
    assert_eq!(guid_field(&created[1], UNIT_SUMMONEDBY), 0);
    assert_eq!(guid_field(&created[2], UNIT_CHARM), thrall);
    assert_eq!(guid_field(&created[3], UNIT_CHARMEDBY), master);
    assert_eq!(
        guid_field(&created[3], UNIT_SUMMONEDBY),
        0,
        "vmangos HandleModCharm names a creature charmer only in UNIT_FIELD_CHARMEDBY"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_possessors_root_ack_places_its_creature_and_observers_see_it_rooted_there() {
    let mut priest = charmer("possession-root-ack");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    let stunner = priest.boar(8, CHARM_LEVEL_CAP);
    priest.cast(POSSESS, boar);
    priest.take_mover(boar);
    priest.settled();

    priest.force_cast(stunner, STUN, boar);
    let splines = priest
        .settled()
        .into_iter()
        .filter(|packet| packet.opcode == Some(SMSG_SPLINE_MOVE_ROOT))
        .count();
    assert_eq!(
        splines, 0,
        "vmangos SetRooted sends a possessed unit's root to its controller only"
    );

    let at = position(&priest.unit(boar));
    let acked = (at.0 + 2.0, at.1, at.2);
    priest.time += 100;
    let info = movement_info(ROOT, priest.time, acked);
    let mut ack = boar.to_le_bytes().to_vec();
    ack.extend(0u32.to_le_bytes());
    ack.extend(&info);
    priest.send(CMSG_FORCE_MOVE_ROOT_ACK, ack);
    assert_eq!(
        position(&priest.unit(boar)),
        acked,
        "vmangos HandleMoveRootAck relocates the mover"
    );
    let relays: Vec<NativePacket> = priest
        .settled()
        .into_iter()
        .filter(|packet| packet.opcode == Some(m::MSG_MOVE_ROOT as u16))
        .collect();
    assert_eq!(relays.len(), 1, "{relays:?}");
    assert_eq!(
        relays[0].audience,
        NativeAudience::Aoi {
            layer: 0,
            entity_guid: boar,
            exclude_connection: Some(priest.connection.connection_id()),
        },
        "SendMovementFlagChangeToObservers skips the controller"
    );
    assert!(relays[0].body.ends_with(&info));

    priest.time += 100;
    let mut repeat = boar.to_le_bytes().to_vec();
    repeat.extend(0u32.to_le_bytes());
    repeat.extend(movement_info(ROOT, priest.time, at));
    priest.send(CMSG_FORCE_MOVE_ROOT_ACK, repeat);
    assert_eq!(position(&priest.unit(boar)), acked);
    assert!(!priest
        .settled()
        .iter()
        .any(|packet| packet.opcode == Some(m::MSG_MOVE_ROOT as u16)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn eyes_of_the_beast_can_be_cast_again_on_the_same_pet() {
    let hunter = charmer("eyes-of-the-beast-refresh");
    let pet = hunter.tame();
    hunter.cast(EYES, pet);
    hunter.cast(EYES, pet);
    let charms = hunter.charms();
    assert_eq!(charms.len(), 1);
    assert_eq!(number::<u64>(&charms[0], "charmed_guid"), pet);
    assert_eq!(number::<u64>(&charms[0], "charmer_guid"), hunter.guid);
    assert_ne!(flags(&hunter.unit(pet)) & POSSESSED, 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn eyes_of_the_beast_on_a_held_pet_roots_its_hunters_client_when_it_lands() {
    let mut hunter = charmer("eyes-of-the-beast-root");
    let pet = hunter.tame();
    let stunner = hunter.boar(8, CHARM_LEVEL_CAP);
    hunter.force_cast(stunner, STUN, pet);
    hunter.settled();

    hunter.cast(EYES, pet);
    assert_eq!(
        hunter.own_packets(SMSG_FORCE_MOVE_ROOT),
        vec![move_root(pet, 0)],
        "vmangos Player::ModPossessPet roots a rooted pet for its controller"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_feared_possessor_gets_its_body_back_only_when_its_fear_ends() {
    let mut priest = charmer("possessor-fear");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    let scarer = priest.boar(8, CHARM_LEVEL_CAP);
    priest.cast(POSSESS, boar);
    priest.take_mover(boar);
    priest.force_cast(scarer, FEAR, priest.guid);
    priest.settled();

    priest.end_aura(boar, POSSESS);
    assert_eq!(
        priest.own_packets(SMSG_CLIENT_CONTROL_UPDATE),
        vec![
            client_control(priest.guid, false),
            client_control(boar, false)
        ],
        "vmangos UpdateControl keeps a fleeing Character's client from moving it"
    );

    priest.end_aura(priest.guid, FEAR);
    assert_eq!(
        priest.own_packets(SMSG_CLIENT_CONTROL_UPDATE),
        vec![client_control(priest.guid, true)],
        "FearMovementGenerator::Finalize gives the client its Character back"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn possession_release_zeros_existing_attacker_threat_without_tagging_either_creature() {
    let priest = charmer("possession-threat");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    let wolf = priest.boar(9, CHARM_LEVEL_CAP);
    priest.cast(POSSESS, boar);
    priest
        .shard
        .assert_call("debug_engage", &[&wolf.to_string(), &boar.to_string()]);
    priest.shard.insert_row(
        "game_threat",
        &[
            ("id", &9_002),
            ("creature_guid", &wolf),
            ("source_guid", &boar),
            ("threat", &500),
        ],
    );
    priest.end_aura(boar, POSSESS);
    assert_eq!(priest.threat(wolf, boar), vec![0]);
    assert_eq!(priest.threat(wolf, priest.guid), vec![1]);
    assert_eq!(priest.tagger(wolf), None);
    assert_eq!(priest.tagger(boar), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_empty_mover_stops_input_and_a_wrong_mover_selects_the_server_mover() {
    let mut priest = charmer("possession-mover-correction");
    let boar = priest.boar(5, CHARM_LEVEL_CAP);
    let other = priest.boar(9, CHARM_LEVEL_CAP);
    priest.cast(POSSESS, boar);
    priest.take_mover(0);
    assert_eq!(priest.permitted_mover(), None);
    priest.take_mover(other);
    assert_eq!(priest.permitted_mover(), Some(boar));
    priest.end_aura(boar, POSSESS);
    assert_eq!(priest.permitted_mover(), None);
    priest.take_mover(boar);
    priest.assert_body_moves_while_attacked_by(boar);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn eyes_of_the_beast_counts_both_bounding_radii_when_returning_control() {
    let mut hunter = charmer("eyes-of-the-beast-radii");
    let pet = hunter.tame();
    let at = position(&hunter.unit(hunter.guid));
    hunter.cast(EYES, pet);
    hunter.take_mover(pet);
    hunter.stop_at((at.0 + 100.5, at.1, at.2));
    assert_eq!(position(&hunter.unit(pet)), (at.0 + 100.5, at.1, at.2));
    hunter.end_aura(pet, EYES);
    hunter.take_mover(hunter.guid);
    assert!(hunter.in_world(pet));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn requesting_a_charmed_characters_bar_reports_its_current_orders() {
    let mut priest = charmer("charm-character-bar");
    let rival = priest.rival();
    let flagged = flags(&priest.unit(rival)) | PVP;
    priest.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {ENEMY_FACTION}, unit_flags = {flagged}, godmode = false WHERE guid = {rival}"
    ));
    priest.force_cast(priest.guid, CHARM, rival);
    priest.press(rival, button(COMMAND_STAY, ACT_COMMAND), 0);
    priest.press(rival, button(REACT_PASSIVE, ACT_REACTION), 0);
    priest.settled();
    priest.send(CMSG_REQUEST_PET_INFO, Vec::new());
    let bars = priest.own_packets(SMSG_PET_SPELLS);
    assert_eq!(bars.len(), 1);
    assert_eq!(bars[0][..8], rival.to_le_bytes());
    assert_eq!(bars[0][12..14], [REACT_PASSIVE as u8, COMMAND_STAY as u8]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn ffa_hostility_uses_the_charmers_flag_instead_of_the_charmed_players() {
    use lyracore_shared::constants::player_flags::FFA_PVP;

    let priest = charmer("charm-ffa");
    let rival = priest.rival();
    let (fighter, _connection) = enter_viewer_beside(&priest.shard, "Fighter", priest.guid);
    let flagged = flags(&priest.unit(rival)) | PVP;
    priest.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {ENEMY_FACTION}, unit_flags = {flagged}, godmode = false WHERE guid = {rival}"
    ));
    priest.force_cast(priest.guid, CHARM, rival);
    for guid in [fighter, priest.guid] {
        priest.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {OWN_FACTION}, player_flags = {FFA_PVP}, godmode = false WHERE guid = {guid}"
        ));
    }
    assert_eq!(
        number::<u32>(&priest.unit(rival), "player_flags") & FFA_PVP,
        0
    );
    assert_eq!(
        number::<u32>(&priest.unit(rival), "faction_template"),
        OWN_FACTION
    );
    priest.force_cast(fighter, CLAW, rival);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn rc_tank_control_possesses_the_summoned_tonk() {
    use lyracore_shared::spell::taxonomy::{E_SCRIPTED, P_ENTRY};
    let owner = charmer("rc-tank-control");
    let shard = &owner.shard;
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &15328),
            ("name", &"Steam Tonk"),
            ("level", &20),
            ("max_level", &20),
            ("health", &100),
            ("max_level_health", &100),
            ("scale", &1),
            ("faction_template", &14),
            ("base_attack_time_ms", &2000),
            ("creature_type", &9),
        ],
    );
    seed_spell(
        shard,
        24934,
        "RC Tank",
        &[("duration_ms", &300000), ("range_yd", &100)],
        &[
            ("kind", &E_SCRIPTED),
            ("target", &T_SELF),
            ("p_0", &15328),
            ("p_0_kind", &P_ENTRY),
            ("p_1", &112),
        ],
    );
    seed_spell(
        shard,
        24936,
        "RC Tank Control",
        &[],
        &[("kind", &E_SCRIPTED), ("target", &T_SELF), ("p_1", &77)],
    );
    seed_spell(
        shard,
        24937,
        "Possess Tonk",
        &[
            ("duration_ms", &60000),
            ("range_yd", &30),
            (
                "cast_flags",
                &(CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_ALWAYS_HIT),
            ),
        ],
        &[
            ("kind", &A_CONTROL),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &M_CHARM),
            ("p_0_kind", &P_MECHANIC),
            ("p_1", &AURA_MOD_POSSESS),
        ],
    );
    owner.force_cast(owner.guid, 24934, owner.guid);
    let tanks = shard.query_rows("SELECT guid FROM game_world_entity WHERE entry = 15328");
    assert_eq!(tanks.len(), 1);
    owner.force_cast(owner.guid, 24936, owner.guid);
    shard.assert_call("debug_advance_roll_batch", &["8"]);
    let rows = owner.charms();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["charmed_guid"], tanks[0]["guid"]);
    assert_eq!(rows[0]["charmer_guid"], owner.guid.to_string());
    assert_eq!(rows[0]["spell_id"], "24937");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn warlock_demon_charm_replays_pet_identity_and_clears_the_number() {
    let mut warlock = charmer("charm-demon-fields");
    let demon = warlock.boar(5, CHARM_LEVEL_CAP);
    warlock.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = 2305 WHERE guid = {}",
        warlock.guid
    ));
    warlock.shard.assert_sql(&format!(
        "UPDATE game_creature_template SET creature_type = 3 WHERE entry = {TEST_TAME_BOAR_ENTRY}"
    ));
    warlock.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = 0 WHERE guid = {demon}"
    ));
    warlock.settled();
    warlock.cast(CHARM, demon);
    let connection = warlock.connection.connection_id();
    let fields = |packets: &[NativePacket]| {
        object_updates(packets, connection, demon)
            .into_iter()
            .filter(|(kind, _)| *kind == VALUES)
            .flat_map(|(_, values)| values)
            .collect::<BTreeMap<_, _>>()
    };
    let shown = fields(&warlock.settled());
    assert_eq!(shown["field_36"] & 0xff00, 8 << 8);
    assert_ne!(shown["field_139"], 0);
    assert_ne!(shown["field_140"], 0);
    let (_, mut viewer) = enter_viewer_beside(&warlock.shard, "Watcher", warlock.guid);
    let created = creates(&mut viewer, &[demon]);
    for key in ["field_139", "field_140"] {
        assert_eq!(created[0][key], shown[key]);
    }
    warlock.end_aura(demon, CHARM);
    assert_eq!(fields(&warlock.settled())["field_139"], 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_pet_that_made_way_for_a_possessed_minion_returns_when_the_possession_ends() {
    const EYE_OF_KILROGG: u32 = 126;
    let hunter = charmer("charm-minion-pet");
    hunter.tame();
    seed_spell(
        &hunter.shard,
        EYE_OF_KILROGG,
        "Eye of Kilrogg",
        &[("duration_ms", &45_000)],
        &[
            ("kind", &E_SUMMON_POSSESSED),
            ("target", &T_SELF),
            ("p_0", &TEST_TAME_BOAR_ENTRY),
            ("p_0_kind", &P_ENTRY),
        ],
    );
    let pet = || support::live_pet_guid(&hunter.shard, hunter.guid);
    assert!(pet().is_some());

    hunter.force_cast(hunter.guid, EYE_OF_KILROGG, hunter.guid);
    let charms = hunter.charms();
    assert_eq!(charms.len(), 1, "{charms:?}");
    assert_eq!(pet(), None);

    hunter.end_aura(number(&charms[0], "charmed_guid"), EYE_OF_KILROGG);
    assert!(hunter.charms().is_empty());
    assert!(pet().is_some());
}
