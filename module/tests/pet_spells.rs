mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::unit_flags;
use lyracore_shared::guid;
use lyracore_shared::nav::{
    obs_raise, sub_center, walk_set, OBS_BYTES, OBS_DIM, OBS_NONE, WALK_BYTES, WALK_DIM,
};
use lyracore_shared::packing::power_type::FOCUS;
use lyracore_shared::spell::taxonomy::{
    A_INERT, A_PERIODIC_DAMAGE, CAST_FLAG_ALWAYS_HIT, E_DAMAGE, E_DISPEL, E_HEAL, E_SCRIPTED,
    E_SUMMON_PET, P_ENTRY, T_CASTER_PET, T_SELF, T_TARGET_ANY, T_TARGET_ENEMY,
};
use lyracore_shared::terrain::cell_index;
use serde_json::json;
use support::{distance, number, position, ReducerConnection, Row, Standalone};

const BOAR: &str = "51008";
const TAME: &str = "50300";
/// A harmful instant at a selected enemy that costs focus and has a cooldown.
const BITE: u32 = 5_150_001;
/// A positive one-minute Aura on the pet itself, free and without a cooldown.
const HOWL: u32 = 5_150_002;
/// A spell no pet create row teaches.
const UNKNOWN: u32 = 5_150_003;
/// Summons the fixture wolf as the caster's pet.
const SUMMON: u32 = 5_150_004;
/// A harmful two-second cast at a selected enemy, free and without a cooldown, as Firebolt is.
const FIREBOLT: u32 = 5_150_005;
/// A harmful instant at a selected enemy with a 5 s cooldown and a 1.5 s global cooldown.
const TORMENT: u32 = 5_150_006;
const DEVOUR: u32 = 19505;
const DEVOUR_HEAL: u32 = 19658;
/// A dispel of one magic Aura from the caster, and a negative magic Aura it removes.
const CLEANSE: u32 = 5_150_008;
const HEX: u32 = 5_150_009;
/// The owner's faction, and one hostile to it that the wolf's template holds, as a demon's does.
const OWNER_FACTION: u32 = 13_751;
const ENEMY_FACTION: u32 = 13_752;
const BITE_COST: u32 = 25;
const MAX_FOCUS: u32 = 100;

const CMSG_CAST_SPELL: u32 = 0x012E;
const CMSG_PET_SET_ACTION: u32 = 0x0174;
const CMSG_PET_ACTION: u32 = 0x0175;
const CMSG_PET_CAST_SPELL: u32 = 0x01F0;
const CMSG_PET_CANCEL_AURA: u32 = 0x026B;
const CMSG_PET_STOP_ATTACK: u32 = 0x02EA;
const CMSG_PET_UNLEARN: u32 = 0x02F0;
const CMSG_PET_SPELL_AUTOCAST: u32 = 0x02F3;
const SMSG_CAST_RESULT: u16 = 0x0130;
const SMSG_PET_CAST_FAILED: u16 = 0x0138;
const SMSG_CLEAR_COOLDOWN: u16 = 0x01DE;

// vmangos `ActiveStates` and 1.12.1 `SpellCastResult` values.
const ACT_PASSIVE: u32 = 0x01;
const ACT_DISABLED: u32 = 0x81;
const ACT_ENABLED: u32 = 0xC1;
const ACT_COMMAND: u32 = 0x07;
const ACT_REACTION: u32 = 0x06;
const COMMAND_STAY: u32 = 0;
const COMMAND_FOLLOW: u32 = 1;
const COMMAND_ATTACK: u32 = 2;
const REACT_PASSIVE: u32 = 0;
const REACT_DEFENSIVE: u32 = 1;
const REACT_AGGRESSIVE: u32 = 2;
const EMPTY: u32 = button(0, ACT_DISABLED);
const SPELL_FAILED_BAD_IMPLICIT_TARGETS: u8 = 0x09;
const SPELL_FAILED_BAD_TARGETS: u8 = 0x0A;
const SPELL_FAILED_NOT_KNOWN: u8 = 0x38;
const SPELL_FAILED_NOT_READY: u8 = 0x3C;
const SPELL_FAILED_NO_POWER: u8 = 0x4D;
const SPELL_FAILED_NOTHING_TO_DISPEL: u8 = 0x4E;
/// vmangos `DISPEL_MAGIC`.
const DISPEL_MAGIC: i32 = 1;

type Packet = (u16, Vec<u8>);

const fn button(action: u32, state: u32) -> u32 {
    action | state << 24
}

fn pet_cast_failed(spell: u32, result: u8) -> Packet {
    let mut body = spell.to_le_bytes().to_vec();
    body.extend([2, result]);
    (SMSG_PET_CAST_FAILED, body)
}

struct Owner {
    shard: Standalone,
    connection: ReducerConnection,
    guid: u64,
}

fn seed_spell(
    shard: &Standalone,
    spell_id: u32,
    name: &str,
    columns: &[(&str, &dyn std::fmt::Display)],
) {
    let mut row: Vec<(&str, &dyn std::fmt::Display)> =
        vec![("spell_id", &spell_id), ("name", &name), ("gcd_ms", &0)];
    row.extend_from_slice(columns);
    shard.insert_row("game_spell", &row);
}

fn seed_effect(shard: &Standalone, spell_id: u32, columns: &[(&str, &dyn std::fmt::Display)]) {
    let id = packed_spell_effect_id(spell_id, 0);
    let mut row: Vec<(&str, &dyn std::fmt::Display)> =
        vec![("id", &id), ("spell_id", &spell_id), ("effect_index", &0)];
    row.extend_from_slice(columns);
    shard.insert_row("game_spell_effect", &row);
}

fn seed_pet_spells(shard: &Standalone) {
    seed_spell(
        shard,
        BITE,
        "Bite fixture",
        &[
            ("power_type", &FOCUS),
            ("cost", &BITE_COST),
            ("cooldown_ms", &10_000),
            ("range_yd", &30),
            ("is_negative", &true),
        ],
    );
    seed_effect(
        shard,
        BITE,
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &1),
        ],
    );
    seed_spell(
        shard,
        HOWL,
        "Howl fixture",
        &[("duration_ms", &60_000), ("is_negative", &false)],
    );
    seed_effect(shard, HOWL, &[("kind", &A_INERT), ("target", &T_SELF)]);
    seed_spell(
        shard,
        UNKNOWN,
        "Unknown fixture",
        &[("is_negative", &false)],
    );
    seed_effect(shard, UNKNOWN, &[("kind", &A_INERT), ("target", &T_SELF)]);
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
    for (entry, second) in [(BOAR.to_string(), HOWL), (TEST_WOLF_ENTRY.to_string(), 0)] {
        shard.insert_row(
            "game_pet_create_spell",
            &[
                ("creature_entry", &entry),
                ("spell_1", &BITE),
                ("spell_2", &second),
                ("spell_3", &0),
                ("spell_4", &0),
            ],
        );
    }
}

/// A level 60 Hunter in the world on a native connection, with the fixture pet spells seeded.
fn owner(name: &str) -> Owner {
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
        &["\"PETOWNER\"", &credentials, &credentials],
    );
    let account = shard.query_rows("SELECT id FROM game_account WHERE username = 'PETOWNER'")[0]
        ["id"]
        .clone();
    // Race 3 (Dwarf) with class 3 (Hunter); the remaining arguments are appearance.
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Petowner\"",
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
        &shard.query_rows("SELECT guid FROM game_character WHERE name = 'Petowner'")[0],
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
    // Time passes only when a test advances it, so focus and cooldowns hold between requests.
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    seed_pet_spells(&shard);
    Owner {
        shard,
        connection,
        guid,
    }
}

impl Owner {
    fn pet(&self) -> u64 {
        support::live_pet_guid(&self.shard, self.guid)
            .unwrap_or_else(|| guid::character_pet(self.guid))
    }

    fn wild_boar(&self) -> u64 {
        self.wild_boar_at(5)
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

    fn tame(&self) {
        let wild = self.wild_boar();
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

    fn focus(&self) -> u32 {
        number(&self.pet_rows("power")[0], "power")
    }

    fn bar(&self) -> Row {
        let mut rows = self.shard.query_rows(&format!(
            "SELECT buttons, spells FROM game_pet_bar WHERE owner_guid = {}",
            self.guid
        ));
        assert_eq!(rows.len(), 1, "one bar for the one pet: {rows:?}");
        rows.remove(0)
    }

    fn on_cooldown(&self, spell: u32) -> bool {
        !self
            .shard
            .query_rows(&format!(
                "SELECT id FROM game_spell_cd WHERE caster_guid = {} AND spell_id = {spell}",
                self.pet()
            ))
            .is_empty()
    }

    /// When each cast the pet has in progress began; a cast-time spell is one row until it ends.
    fn casts_in_progress(&self) -> Vec<String> {
        self.shard
            .query_rows(&format!(
                "SELECT began_at_micros FROM game_pending_cast WHERE caster_guid = {}",
                self.pet()
            ))
            .into_iter()
            .map(|row| row["began_at_micros"].clone())
            .collect()
    }

    fn ally_deadline(&self) -> u64 {
        let rows = self.shard.query_rows(&format!(
            "SELECT allies_due_micros FROM game_pet_autocast WHERE pet_guid = {}",
            self.pet()
        ));
        number(&rows[0], "allies_due_micros")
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

    fn stored_position(&self, unit: u64) -> (f32, f32, f32) {
        position(
            &self.shard.query_rows(&format!(
                "SELECT x, y, z FROM game_world_entity WHERE guid = {unit}"
            ))[0],
        )
    }

    /// Where the pet's leg ends, or where the pet stands when it is on none.
    fn pet_destination(&self) -> (f32, f32, f32) {
        let legs = self.shard.query_rows(&format!(
            "SELECT dx, dy, dz FROM game_creature_spline WHERE guid = {}",
            self.pet()
        ));
        match legs.first() {
            Some(leg) => (number(leg, "dx"), number(leg, "dy"), number(leg, "dz")),
            None => self.stored_position(self.pet()),
        }
    }

    fn pet_holds(&self, spell: u32) -> bool {
        !self
            .shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {spell}",
                self.pet()
            ))
            .is_empty()
    }

    /// Sends one client request; a Refusal returns the packets it answered with.
    fn send(&mut self, opcode: u32, body: Vec<u8>) -> Result<(), Vec<Packet>> {
        match self
            .connection
            .call("native_world_receive", json!([opcode, body]))
        {
            Ok(_) => Ok(()),
            Err(reason) => Err(serde_json::from_str(
                reason.strip_prefix("native_reply:").expect(&reason),
            )
            .unwrap()),
        }
    }

    fn pet_request(&self, tail: &[u8]) -> Vec<u8> {
        let mut body = self.pet().to_le_bytes().to_vec();
        body.extend_from_slice(tail);
        body
    }

    /// CMSG_PET_ACTION: the pet, the button and the target.
    fn press(&mut self, data: u32, target: u64) -> Result<(), Vec<Packet>> {
        let mut tail = data.to_le_bytes().to_vec();
        tail.extend_from_slice(&target.to_le_bytes());
        self.send(CMSG_PET_ACTION, self.pet_request(&tail))
    }

    fn set_autocast(&mut self, spell: u32, on: bool) {
        let mut tail = spell.to_le_bytes().to_vec();
        tail.push(u8::from(on));
        self.send(CMSG_PET_SPELL_AUTOCAST, self.pet_request(&tail))
            .expect("vmangos answers an autocast change with nothing");
    }

    fn set_actions(&mut self, changes: &[(u32, u32)]) {
        let mut tail = Vec::new();
        for (position, data) in changes {
            tail.extend_from_slice(&position.to_le_bytes());
            tail.extend_from_slice(&data.to_le_bytes());
        }
        self.send(CMSG_PET_SET_ACTION, self.pet_request(&tail))
            .expect("vmangos answers a bar change with nothing");
    }

    fn advance_seconds(&self, seconds: u32) {
        self.shard
            .assert_call("debug_advance_roll_batch", &[&(seconds * 20).to_string()]);
    }

    /// Casts the fixture spell on the owner; it resolves at once.
    fn cast_on_self(&self, spell: &str) {
        let me = self.guid.to_string();
        self.shard
            .assert_call("debug_force_cast_at", &[&me, spell, &me]);
    }

    /// Casts Call Pet: the fixture Tame Beast as SPELL_EFFECT_SUMMON_PET with no entry.
    fn call_pet(&self) {
        self.shard.assert_sql(&format!(
            "DELETE FROM game_spell_effect WHERE spell_id = {TAME} AND effect_index = 1"
        ));
        self.shard.assert_sql(&format!(
            "UPDATE game_spell SET cast_flags = 0, duration_ms = 0 WHERE spell_id = {TAME}"
        ));
        self.shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET kind = {E_SUMMON_PET}, target = {T_SELF}, p0 = 0, \
             base_points = 0, die_sides = 0 WHERE spell_id = {TAME}"
        ));
        self.cast_on_self(TAME);
        assert_eq!(self.pet_rows("guid").len(), 1, "Call Pet builds the pet");
    }

    fn set_faction(&self, unit: u64, faction: u32) {
        self.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {unit}"
        ));
    }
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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_tamed_pet_shows_a_full_focus_pool_and_its_create_spells_on_a_new_bar() {
    let hunter = owner("pet-spells-new-bar");
    hunter.tame();

    let row = &hunter.pet_rows("power, max_power, unit_bytes_0")[0];
    let bytes: u32 = number(row, "unit_bytes_0");
    assert_eq!(
        (
            number::<u32>(row, "power"),
            number::<u32>(row, "max_power"),
            bytes >> 24
        ),
        (MAX_FOCUS, MAX_FOCUS, u32::from(FOCUS)),
        "vmangos Pet::CreateBaseAtCreature gives a Hunter pet a focus pool"
    );
    let bar = hunter.bar();
    let (bite, howl) = (button(BITE, ACT_DISABLED), button(HOWL, ACT_DISABLED));
    assert_eq!(
        bar["spells"],
        column(&[bite, howl]),
        "vmangos Pet::AddSpell leaves autocast off"
    );
    assert_eq!(bar["buttons"], bar_with([bite, howl, EMPTY, EMPTY]));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_button_casts_the_spell_pays_its_focus_and_starts_its_cooldown() {
    let mut hunter = owner("pet-spells-button-cast");
    hunter.tame();
    let boar = hunter.wild_boar();

    hunter
        .press(button(BITE, ACT_DISABLED), boar)
        .expect("the pet casts its known spell at the selected enemy");
    assert_eq!(hunter.focus(), MAX_FOCUS - BITE_COST);
    assert!(hunter.on_cooldown(BITE));

    assert_eq!(
        hunter.press(button(BITE, ACT_DISABLED), boar),
        Err(vec![pet_cast_failed(BITE, SPELL_FAILED_NOT_READY)]),
        "vmangos HandlePetAction answers a spell on cooldown with SPELL_FAILED_NOT_READY"
    );
    assert_eq!(hunter.focus(), MAX_FOCUS - BITE_COST);

    let pet = hunter.pet();
    let reset = hunter
        .connection
        .call(
            "debug_run_script_step",
            json!(["source>source", "remove-cooldown:0", pet, 0]),
        )
        .unwrap();
    assert!(!hunter.on_cooldown(BITE));
    let clears: Vec<_> = reset
        .packets()
        .iter()
        .filter(|p| p.opcode == Some(0x01E1))
        .map(|p| {
            assert!(matches!(p.audience, support::NativeAudience::Connection(id) if id == hunter.connection.connection_id()));
            p.body.clone()
        })
        .collect();
    assert_eq!(clears, vec![pet.to_le_bytes().to_vec()]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_short_of_focus_is_refused_and_keeps_what_it_has() {
    let mut hunter = owner("pet-spells-no-power");
    hunter.tame();
    let boar = hunter.wild_boar();
    hunter
        .shard
        .assert_call("debug_set_power", &[&hunter.pet().to_string(), "10"]);

    assert_eq!(
        hunter.press(button(BITE, ACT_DISABLED), boar),
        Err(vec![pet_cast_failed(BITE, SPELL_FAILED_NO_POWER)]),
        "vmangos Spell::CheckPower refuses a pet whose pool is short"
    );
    assert_eq!(hunter.focus(), 10);
    assert!(!hunter.on_cooldown(BITE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_unknown_spell_and_a_missing_target_are_refused_with_their_own_results() {
    let mut hunter = owner("pet-spells-refusals");
    hunter.tame();

    assert_eq!(
        hunter.press(button(UNKNOWN, ACT_DISABLED), 0),
        Err(vec![pet_cast_failed(UNKNOWN, SPELL_FAILED_NOT_KNOWN)])
    );
    assert_eq!(
        hunter.press(button(BITE, ACT_DISABLED), 0),
        Err(vec![pet_cast_failed(
            BITE,
            SPELL_FAILED_BAD_IMPLICIT_TARGETS
        )])
    );
    assert_eq!(hunter.focus(), MAX_FOCUS);
    assert!(!hunter.pet_holds(UNKNOWN));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dispel_at_a_unit_holding_nothing_it_removes_is_refused_with_nothing_to_dispel() {
    let mut hunter = owner("pet-spells-nothing-to-dispel");
    seed_spell(
        &hunter.shard,
        DEVOUR,
        "Devour fixture",
        &[
            ("range_yd", &30),
            ("damage_class", &1),
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
        ],
    );
    seed_effect(
        &hunter.shard,
        DEVOUR,
        &[
            ("kind", &E_DISPEL),
            ("target", &T_TARGET_ANY),
            ("p_0", &DISPEL_MAGIC),
        ],
    );
    hunter.shard.assert_sql(&format!(
        "UPDATE game_pet_create_spell SET spell_3 = {DEVOUR} WHERE creature_entry = {BOAR}"
    ));
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell SET dispel_type = {DISPEL_MAGIC} WHERE spell_id = {HOWL}"
    ));
    hunter.tame();
    let boar = hunter.wild_boar_at(10);
    seed_spell(&hunter.shard, DEVOUR_HEAL, "Devour Magic Effect", &[]);
    seed_effect(
        &hunter.shard,
        DEVOUR_HEAL,
        &[("kind", &E_HEAL), ("target", &T_SELF), ("base_points", &10)],
    );
    hunter.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 1 WHERE guid = {}",
        hunter.pet()
    ));
    let devour = button(DEVOUR, ACT_DISABLED);

    assert_eq!(
        hunter.press(devour, boar),
        Err(vec![pet_cast_failed(
            DEVOUR,
            SPELL_FAILED_NOTHING_TO_DISPEL
        )]),
        "vmangos Spell::CheckCast refuses a dispel that finds no Aura to remove"
    );

    assert_eq!(number::<u32>(&hunter.pet_rows("health")[0], "health"), 1);
    let boar_guid = boar.to_string();
    hunter.shard.assert_call(
        "debug_force_cast_at",
        &[&boar_guid, &HOWL.to_string(), &boar_guid],
    );
    assert!(holds_howl(&hunter.shard, boar));
    hunter
        .press(devour, boar)
        .expect("a positive magic Aura on an enemy is something to dispel");
    assert!(!holds_howl(&hunter.shard, boar), "the dispel removes it");
    assert!(
        number::<u32>(&hunter.pet_rows("health")[0], "health") > 1,
        "Devour Magic heals the dispelling pet"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dispel_takes_one_stack_from_each_effect_of_the_same_aura_holder() {
    let hunter = owner("pet-spells-stacked-dispel");
    seed_spell(
        &hunter.shard,
        CLEANSE,
        "Cleanse",
        &[("cast_flags", &CAST_FLAG_ALWAYS_HIT)],
    );
    seed_effect(
        &hunter.shard,
        CLEANSE,
        &[
            ("kind", &E_DISPEL),
            ("target", &T_SELF),
            ("p_0", &DISPEL_MAGIC),
        ],
    );
    seed_spell(
        &hunter.shard,
        HEX,
        "Stacking Hex",
        &[
            ("duration_ms", &60_000),
            ("is_negative", &true),
            ("dispel_type", &DISPEL_MAGIC),
            ("max_stacks", &2),
        ],
    );
    for index in 0..2 {
        hunter.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(HEX, index)),
                ("spell_id", &HEX),
                ("effect_index", &index),
                ("kind", &A_INERT),
                ("target", &T_SELF),
            ],
        );
    }
    let held = format!(
        "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {HEX}",
        hunter.guid
    );
    let rows = |stacks: u8| {
        hunter
            .shard
            .query_rows(&format!("{held} AND stacks = {stacks}"))
            .len()
    };
    hunter.cast_on_self(&HEX.to_string());
    hunter.cast_on_self(&HEX.to_string());
    assert_eq!(rows(2), 2);
    hunter.cast_on_self(&CLEANSE.to_string());
    assert_eq!(rows(1), 2);
    hunter.cast_on_self(&CLEANSE.to_string());
    assert!(hunter.shard.query_rows(&held).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_suppressed_dispel_refusal_reports_ok_without_committing_the_cast() {
    let mut hunter = owner("spell-packets-suppressed");
    seed_spell(
        &hunter.shard,
        CLEANSE,
        "Quiet dispel",
        &[
            ("attributes_ex_2", &0x80),
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
        ],
    );
    seed_effect(
        &hunter.shard,
        CLEANSE,
        &[
            ("kind", &E_DISPEL),
            ("target", &T_SELF),
            ("p_0", &DISPEL_MAGIC),
        ],
    );
    hunter.shard.assert_call(
        "debug_learn_spell",
        &[&hunter.guid.to_string(), &CLEANSE.to_string()],
    );
    let mut request = CLEANSE.to_le_bytes().to_vec();
    request.extend([0, 0]);
    let refused = hunter
        .send(CMSG_CAST_SPELL, request)
        .expect_err("nothing to dispel");
    let mut result = CLEANSE.to_le_bytes().to_vec();
    result.push(0);
    assert_eq!(refused, [(SMSG_CAST_RESULT, result)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dispel_a_character_casts_on_itself_without_a_target_checks_its_own_auras() {
    let mut hunter = owner("pet-spells-self-dispel");
    seed_spell(
        &hunter.shard,
        CLEANSE,
        "Cleanse fixture",
        &[
            ("is_negative", &false),
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
        ],
    );
    seed_effect(
        &hunter.shard,
        CLEANSE,
        &[
            ("kind", &E_DISPEL),
            ("target", &T_SELF),
            ("p_0", &DISPEL_MAGIC),
        ],
    );
    seed_spell(
        &hunter.shard,
        HEX,
        "Hex fixture",
        &[
            ("duration_ms", &60_000),
            ("is_negative", &true),
            ("dispel_type", &DISPEL_MAGIC),
        ],
    );
    seed_effect(
        &hunter.shard,
        HEX,
        &[("kind", &A_INERT), ("target", &T_SELF)],
    );
    hunter.shard.assert_call(
        "debug_learn_spell",
        &[&hunter.guid.to_string(), &CLEANSE.to_string()],
    );
    // CMSG_CAST_SPELL with no target flags: the client's self cast names no unit.
    let mut self_cast = CLEANSE.to_le_bytes().to_vec();
    self_cast.extend([0, 0]);

    let refused = hunter
        .send(CMSG_CAST_SPELL, self_cast.clone())
        .expect_err("the caster holds nothing to dispel");
    let mut nothing_to_dispel = CLEANSE.to_le_bytes().to_vec();
    nothing_to_dispel.extend([2, SPELL_FAILED_NOTHING_TO_DISPEL]);
    assert!(
        refused.contains(&(SMSG_CAST_RESULT, nothing_to_dispel)),
        "vmangos aims a cast that names no target at its caster: {refused:?}"
    );

    hunter.cast_on_self(&HEX.to_string());
    let hexed = format!(
        "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {HEX}",
        hunter.guid
    );
    assert_eq!(hunter.shard.query_rows(&hexed).len(), 1);
    hunter
        .send(CMSG_CAST_SPELL, self_cast)
        .expect("a negative magic Aura on the caster is something to dispel");
    assert!(
        hunter.shard.query_rows(&hexed).is_empty(),
        "the dispel removes it"
    );
}

fn holds_howl(shard: &Standalone, unit: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {unit} AND spell_id = {HOWL}"
        ))
        .is_empty()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cmsg_pet_cast_spell_casts_a_known_spell_and_drops_an_unknown_one_unanswered() {
    let mut hunter = owner("pet-spells-cast-spell");
    hunter.tame();

    // A spell id and an empty SpellCastTargets mask, which aims at the pet.
    let request = |spell: u32| {
        let mut tail = spell.to_le_bytes().to_vec();
        tail.extend_from_slice(&0u16.to_le_bytes());
        tail
    };
    let body = hunter.pet_request(&request(HOWL));
    let rows = hunter
        .connection
        .call("native_world_receive", json!([CMSG_PET_CAST_SPELL, body]))
        .expect("the pet casts its known spell on itself");
    let packet_id = |opcode| {
        rows.packets()
            .iter()
            .find(|packet| packet.opcode == Some(opcode))
            .unwrap()
            .id
    };
    assert!(
        packet_id(0x013C) < packet_id(0x0131),
        "AI reaction precedes SPELL_START"
    );
    assert!(hunter.pet_holds(HOWL));

    let body = hunter.pet_request(&request(UNKNOWN));
    hunter
        .send(CMSG_PET_CAST_SPELL, body)
        .expect("vmangos HandlePetCastSpellOpcode drops a spell the pet does not know");
    assert!(!hunter.pet_holds(UNKNOWN));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn autocast_is_stored_on_the_spell_and_its_button_and_only_for_a_known_spell() {
    let mut hunter = owner("pet-spells-autocast-state");
    hunter.tame();

    hunter.set_autocast(BITE, true);
    let bar = hunter.bar();
    let (on, off) = (button(BITE, ACT_ENABLED), button(BITE, ACT_DISABLED));
    let howl = button(HOWL, ACT_DISABLED);
    assert_eq!(bar["spells"], column(&[on, howl]));
    assert_eq!(bar["buttons"], bar_with([on, howl, EMPTY, EMPTY]));

    hunter.set_autocast(BITE, false);
    hunter.set_autocast(UNKNOWN, true);
    let bar = hunter.bar();
    assert_eq!(bar["spells"], column(&[off, howl]));
    assert_eq!(bar["buttons"], bar_with([off, howl, EMPTY, EMPTY]));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_autocasts_a_buff_on_itself_out_of_combat_and_an_attack_spell_at_its_victim() {
    let mut hunter = owner("pet-spells-autocast-ai");
    hunter.tame();
    hunter.set_autocast(HOWL, true);
    for _ in 0..10 {
        hunter.advance_seconds(1);
        if hunter.pet_holds(HOWL) {
            break;
        }
    }
    assert!(
        hunter.pet_holds(HOWL),
        "vmangos PetAI::UpdateAI casts a positive spell without a cooldown out of combat"
    );
    assert_eq!(hunter.focus(), MAX_FOCUS, "no victim, so no attack spell");

    hunter.set_autocast(BITE, true);
    let boar = hunter.wild_boar();
    hunter
        .press(button(COMMAND_ATTACK, ACT_COMMAND), boar)
        .expect("the attack order");
    for _ in 0..15 {
        hunter.advance_seconds(1);
        if hunter.on_cooldown(BITE) {
            break;
        }
    }
    assert!(
        hunter.on_cooldown(BITE),
        "vmangos PetAI::UpdateAI casts an enabled attack spell at the pet's victim"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn fire_shield_skips_an_idle_target_but_accepts_one_with_a_victim() {
    let mut hunter = owner("pet-spells-fire-shield");
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell SET family_name = 5, family_flags = 8388608, visual_id = 289 WHERE spell_id = {HOWL}"
    ));
    hunter.tame();
    hunter.set_autocast(HOWL, true);
    hunter.advance_seconds(1);
    assert!(!hunter.pet_holds(HOWL));

    let boar = hunter.wild_boar_at(20);
    hunter
        .press(button(COMMAND_ATTACK, ACT_COMMAND), boar)
        .expect("the attack order");
    hunter.advance_seconds(1);
    assert!(hunter.pet_holds(HOWL));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_idle_pet_refreshes_allies_without_an_autocast_search() {
    let hunter = owner("pet-spells-idle-allies");
    hunter.tame();
    let first = hunter.ally_deadline();
    hunter.advance_seconds(11);
    assert!((first + 10_000_000..=first + 11_000_000).contains(&hunter.ally_deadline()));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_autocast_bar_edit_preserves_the_ten_second_ally_refresh() {
    let mut hunter = owner("pet-spells-allies");
    hunter.tame();
    let first = hunter.ally_deadline();
    hunter.advance_seconds(1);
    hunter.set_autocast(HOWL, true);
    hunter.advance_seconds(8);
    assert_eq!(hunter.ally_deadline(), first);
    hunter.advance_seconds(2);
    assert!((first + 10_000_000..=first + 11_000_000).contains(&hunter.ally_deadline()));
}

/// A Hunter whose pet has `spell` on autocast and an order to attack a boar 20 yd away.
fn autocast_fight(name: &str, spell: u32) -> Owner {
    let mut hunter = owner(name);
    for (spell_id, title, cast_time_ms, cooldown_ms) in [
        (FIREBOLT, "Firebolt fixture", 2_000, 0),
        (TORMENT, "Torment fixture", 0, 5_000),
    ] {
        seed_spell(
            &hunter.shard,
            spell_id,
            title,
            &[
                ("cast_time_ms", &cast_time_ms),
                ("cooldown_ms", &cooldown_ms),
                ("range_yd", &30),
                ("is_negative", &true),
            ],
        );
        seed_effect(
            &hunter.shard,
            spell_id,
            &[
                ("kind", &E_DAMAGE),
                ("target", &T_TARGET_ENEMY),
                ("base_points", &1),
            ],
        );
    }
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell SET gcd_ms = 1500, gcd_category = 133 WHERE spell_id = {TORMENT}"
    ));
    hunter.shard.assert_sql(&format!(
        "UPDATE game_pet_create_spell SET spell_3 = {spell} WHERE creature_entry = {BOAR}"
    ));
    hunter.tame();
    hunter.set_autocast(spell, true);
    let boar = hunter.wild_boar_at(20);
    for unit in [boar, hunter.pet()] {
        hunter.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET health = 1000000, max_health = 1000000 \
             WHERE guid = {unit}"
        ));
    }
    hunter
        .press(button(COMMAND_ATTACK, ACT_COMMAND), boar)
        .expect("the attack order");
    assert!(
        hunter.attacking(),
        "vmangos Unit::HandlePetCommand starts the attack at the order"
    );
    hunter
}

/// A fight in which the pet autocasts the fixture Firebolt, and when its first cast began.
fn firebolt_fight(name: &str) -> (Owner, std::collections::BTreeSet<String>) {
    let hunter = autocast_fight(name, FIREBOLT);
    hunter.advance_seconds(1);
    let begun: std::collections::BTreeSet<String> =
        hunter.casts_in_progress().into_iter().collect();
    assert_eq!(
        begun.len(),
        1,
        "the pet starts its first cast in the firing after the order"
    );
    (hunter, begun)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_defensive_pet_reacts_to_the_hit_without_an_attack_row_or_sense_tick() {
    let hunter = owner("pet-spells-defend-owner");
    hunter.tame();
    let attacker = hunter.wild_boar();
    hunter.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false WHERE guid = {}",
        hunter.guid
    ));
    hunter.shard.assert_call(
        "debug_apply_damage",
        &[&hunter.guid.to_string(), "1", &attacker.to_string()],
    );
    assert_eq!(
        number::<u64>(&hunter.pet_rows("target_guid")[0], "target_guid"),
        attacker
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn losing_a_victim_interrupts_firebolt_without_waiting_for_a_sense_tick() {
    let (hunter, _) = firebolt_fight("pet-spells-victim-death");
    let victim = hunter.pet_rows("target_guid")[0]["target_guid"].clone();
    hunter
        .shard
        .assert_call("debug_kill_creature", &[&hunter.guid.to_string(), &victim]);
    assert!(hunter.casts_in_progress().is_empty());
    assert!(!hunter.attacking());
    assert_eq!(hunter.pet_rows("target_guid")[0]["target_guid"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_protected_victim_stops_the_attack_and_cast_on_the_next_update() {
    let (hunter, _) = firebolt_fight("pet-spells-protected-victim");
    let victim = hunter.pet_rows("target_guid")[0]["target_guid"].clone();
    hunter.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {victim}",
        unit_flags::NOT_ATTACKABLE_1
    ));
    hunter.advance_seconds(1);
    assert!(hunter.casts_in_progress().is_empty());
    assert!(!hunter.attacking());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_casts_a_two_second_autocast_spell_back_to_back_between_sense_ticks() {
    let (hunter, mut begun) = firebolt_fight("pet-spells-autocast-cadence");
    // Samples one second apart see every two-second cast.
    for _ in 0..12 {
        hunter.advance_seconds(1);
        begun.extend(hunter.casts_in_progress());
    }
    assert!(
        begun.len() >= 6,
        "vmangos PetAI::UpdateAI starts the next cast when one ends, six in these 12 s; a cast \
         that waits for the pet's own 500 ms run of the cycle leaves five: {begun:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_whose_cast_is_cut_short_casts_again_at_the_next_firing() {
    let (hunter, begun) = firebolt_fight("pet-spells-autocast-cut-short");
    hunter
        .shard
        .assert_call("debug_cancel_cast", &[&hunter.pet().to_string()]);
    assert!(
        hunter.casts_in_progress().is_empty(),
        "the cast is cut short"
    );

    // 250 ms: the cut cast had a second left.
    hunter.shard.assert_call("debug_advance_roll_batch", &["5"]);
    let next = hunter.casts_in_progress();
    assert!(
        next.len() == 1 && !begun.contains(&next[0]),
        "vmangos PetAI::UpdateAI casts again on the update after an interrupt: {next:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chain_casting_pet_told_to_follow_drops_its_cast_and_its_victim_and_walks_back() {
    let (mut hunter, _) = firebolt_fight("pet-spells-autocast-follow");
    hunter
        .press(button(COMMAND_FOLLOW, ACT_COMMAND), 0)
        .expect("the follow order");
    for second in 0..=6 {
        assert!(
            hunter.casts_in_progress().is_empty() && !hunter.attacking(),
            "vmangos Unit::HandlePetCommand ends the attack and the cast at the order, and the \
             pet starts neither again ({second} s after it)"
        );
        hunter.advance_seconds(1);
    }
    let from_owner = distance(
        hunter.pet_destination(),
        hunter.stored_position(hunter.guid),
    );
    assert!(
        from_owner < 4.0,
        "the pet comes back to its owner's side: {from_owner} yd"
    );
}

fn micros(row: &Row, column: &str) -> i64 {
    spacetimedb::Timestamp::parse_from_rfc3339(&row[column])
        .unwrap_or_else(|_| panic!("{column} is not a timestamp in {row:?}"))
        .to_micros_since_unix_epoch()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_casts_a_spell_with_a_cooldown_and_a_global_cooldown_each_time_the_cooldown_ends() {
    let hunter = autocast_fight("pet-spells-autocast-cooldown", TORMENT);
    let mut ready_at = std::collections::BTreeSet::new();
    for _ in 0..12 {
        hunter.advance_seconds(1);
        ready_at.extend(
            hunter
                .shard
                .query_rows(&format!(
                    "SELECT ready_at FROM game_spell_cd WHERE caster_guid = {} \
                     AND spell_id = {TORMENT}",
                    hunter.pet()
                ))
                .iter()
                .map(|row| micros(row, "ready_at")),
        );
    }
    let ready_at: Vec<i64> = ready_at.into_iter().collect();
    let intervals: Vec<i64> = ready_at.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert!(
        intervals.len() >= 2
            && intervals
                .iter()
                .all(|gap| (5_000_000..=5_125_000).contains(gap)),
        "each cast starts within one 125 ms firing of the 5 s cooldown's end: {intervals:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_without_an_autocast_row_gets_one_at_the_next_sense_tick() {
    let mut hunter = owner("pet-spells-autocast-watch");
    hunter.tame();
    hunter.set_autocast(HOWL, true);
    let rows = "SELECT due_micros FROM game_pet_autocast WHERE pet_guid";
    hunter.shard.assert_sql(&format!(
        "DELETE FROM game_pet_autocast WHERE pet_guid = {}",
        hunter.pet()
    ));
    for _ in 0..5 {
        hunter.advance_seconds(1);
        if hunter.pet_holds(HOWL) {
            break;
        }
    }
    assert_eq!(
        hunter
            .shard
            .query_rows(&format!("{rows} = {}", hunter.pet()))
            .len(),
        1,
        "a pet that was out when the table was added gets its row"
    );
    assert!(hunter.pet_holds(HOWL), "and then autocasts");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_attack_preserves_the_victim_and_a_repeated_order_is_silent() {
    let mut hunter = owner("pet-command-attack");
    hunter.tame();
    let boar = hunter.wild_boar();
    use support::NativeAudience;
    let pet = hunter.pet();
    let (viewer, observer) = support::enter_viewer_beside(&hunter.shard, "Watcher", hunter.guid);
    for recipient in [hunter.guid, viewer] {
        assert_eq!(hunter.shard.query_rows(&format!(
            "SELECT id FROM game_aoi_grant WHERE viewer_guid = {recipient} AND layer = 0 AND entity_guid = {pet}"
        )).len(), 1);
    }
    let attack = |hunter: &mut Owner, target: u64| {
        let mut tail = button(COMMAND_ATTACK, ACT_COMMAND).to_le_bytes().to_vec();
        tail.extend_from_slice(&target.to_le_bytes());
        let body = hunter.pet_request(&tail);
        let rows = hunter
            .connection
            .call("native_world_receive", json!([CMSG_PET_ACTION, body]))
            .unwrap();
        let mut packets = rows.packets().to_vec();
        packets.sort_by_key(|packet| packet.id);
        let view = |connection| {
            packets
                .iter()
                .filter(|packet| match packet.audience {
                    NativeAudience::Connection(id) => id == connection,
                    NativeAudience::Aoi {
                        layer: 0,
                        entity_guid,
                        exclude_connection,
                    } => entity_guid == pet && exclude_connection != Some(connection),
                    _ => false,
                })
                .filter_map(|packet| {
                    let opcode = packet.opcode?;
                    matches!(opcode, 0x013C | 0x0143 | 0x0144 | 0x02C6 | 0x0324)
                        .then(|| (opcode, packet.body.clone()))
                })
                .collect::<Vec<Packet>>()
        };
        (
            view(hunter.connection.connection_id()),
            view(observer.connection_id()),
        )
    };
    let accepted = |target: u64, previous: Option<u64>| {
        let mut public = Vec::<Packet>::new();
        if let Some(old) = previous {
            let mut stop = Vec::new();
            lyracore_protocol::codec::write_packed_guid_u64(&mut stop, pet);
            lyracore_protocol::codec::write_packed_guid_u64(&mut stop, old);
            stop.extend_from_slice(&0u32.to_le_bytes());
            public.push((0x0144, stop));
        }
        let mut reaction = pet.to_le_bytes().to_vec();
        reaction.extend_from_slice(&2_u32.to_le_bytes());
        public.push((0x013C, reaction.clone()));
        public.push((0x0143, [pet.to_le_bytes(), target.to_le_bytes()].concat()));
        let mut owner = public.clone();
        owner.push((0x013C, reaction));
        (owner, public)
    };
    assert_eq!(attack(&mut hunter, boar), accepted(boar, None));
    for (target, code) in [(0, 2), (u64::MAX, 2), (hunter.guid, 3), (hunter.pet(), 3)] {
        assert_eq!(
            attack(&mut hunter, target),
            (vec![(0x02C6, vec![code])], vec![])
        );
        assert!(hunter.attacking());
        assert_eq!(attack(&mut hunter, boar), (vec![], vec![]));
    }
    let other = hunter.wild_boar();
    hunter
        .press(button(COMMAND_ATTACK + 256, ACT_COMMAND), other)
        .unwrap();
    assert_eq!(
        attack(&mut hunter, boar),
        (vec![], vec![]),
        "the full action id matters"
    );
    assert_eq!(attack(&mut hunter, other), accepted(other, Some(boar)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn attack_and_follow_broadcast_the_pets_run_walk_and_swim_speeds() {
    let mut hunter = owner("pet-command-speed");
    hunter.tame();
    let boar = hunter.wild_boar_at(25);
    let mut speeds = |command, target: u64| {
        let mut tail = button(command, ACT_COMMAND).to_le_bytes().to_vec();
        tail.extend_from_slice(&target.to_le_bytes());
        let body = hunter.pet_request(&tail);
        let rows = hunter
            .connection
            .call("native_world_receive", json!([CMSG_PET_ACTION, body]))
            .unwrap();
        rows.packets()
            .iter()
            .filter_map(|packet| {
                let opcode = packet.opcode?;
                matches!(opcode, 0x02FE | 0x0300 | 0x0301).then(|| {
                    let bytes = &packet.body[packet.body.len() - 4..];
                    (opcode, f32::from_le_bytes(bytes.try_into().unwrap()))
                })
            })
            .collect::<Vec<_>>()
    };
    // The pet_commands Golden Trace sends run, walk, then swim at both steps.
    let attack = speeds(COMMAND_ATTACK, boar);
    assert_eq!(attack.len(), 3);
    assert_eq!(
        (attack[0].0, attack[1].0, attack[2].0),
        (0x02FE, 0x0301, 0x0300)
    );
    assert!((attack[0].1 - 8.00002).abs() < 0.00001);
    assert!((attack[1].1 - 2.85715).abs() < 0.00001);
    assert!((attack[2].1 - 5.39684).abs() < 0.00001);
    assert!(speeds(COMMAND_ATTACK, boar).is_empty());
    let follow = speeds(COMMAND_FOLLOW, 0);
    assert_eq!(follow.len(), 3);
    assert_eq!(follow[0], (0x02FE, 7.0));
    assert_eq!(follow[1], (0x0301, 2.5));
    assert_eq!(follow[2].0, 0x0300);
    assert!((follow[2].1 - 4.72222).abs() < 0.00001);
    assert!(speeds(COMMAND_FOLLOW, 0).is_empty());
    assert!(
        distance(
            hunter.pet_destination(),
            hunter.stored_position(hunter.guid)
        ) < 4.0,
        "Follow cancels the outbound chase even when the pet is still beside its owner"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn attack_starts_a_chase_before_the_next_creature_tick() {
    let mut hunter = owner("pet-command-chase");
    hunter.tame();
    let boar = hunter.wild_boar_at(25);
    let target = hunter.stored_position(boar);
    let gap = distance(hunter.pet_destination(), target);
    assert!(gap > 10.0);
    hunter
        .press(button(COMMAND_ATTACK, ACT_COMMAND), boar)
        .unwrap();
    assert!(distance(hunter.pet_destination(), target) < gap);
    let resume_follow = |hunter: &Owner| {
        let rows = hunter.shard.query_rows(&format!(
            "SELECT resume_follow FROM game_pet_command WHERE owner_guid = {}",
            hunter.guid
        ));
        rows[0]["resume_follow"] == "true"
    };
    assert!(resume_follow(&hunter));
    hunter
        .send(CMSG_PET_STOP_ATTACK, hunter.pet_request(&[]))
        .unwrap();
    assert!(
        resume_follow(&hunter),
        "losing the victim preserves the return"
    );
    hunter.press(button(COMMAND_STAY, ACT_COMMAND), 0).unwrap();
    assert!(!resume_follow(&hunter), "Stay supersedes the return");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_following_pet_replans_when_its_owner_reverses_between_sense_ticks() {
    let mut hunter = owner("pet-command-replan");
    hunter.tame();
    hunter
        .press(button(COMMAND_FOLLOW, ACT_COMMAND), 0)
        .unwrap();
    let (x, y, z) = hunter.stored_position(hunter.guid);
    for offset in [15.0, -15.0] {
        let target = (x + offset, y, z);
        hunter
            .shard
            .move_viewer(hunter.guid, &format!("x = {}", target.0));
        hunter.advance_seconds(1);
        assert!(distance(hunter.pet_destination(), target) < 4.0);
    }
}

/// Navigation cells around `center` that are open where `open` holds and walled everywhere else.
fn walled_cells(
    center: (f32, f32, f32),
    open: impl Fn(f32, f32, f32) -> bool,
) -> serde_json::Value {
    let [cx, cy] = [center.0, center.1].map(|at| cell_index(at).unwrap());
    let mut cells = Vec::new();
    for (cell_x, cell_y) in (cx - 1..=cx + 1).flat_map(|x| (cy - 1..=cy + 1).map(move |y| (x, y))) {
        let mut walk = vec![0; WALK_BYTES];
        for (nx, ny) in (0..WALK_DIM).flat_map(|x| (0..WALK_DIM).map(move |y| (x, y))) {
            let at = [(cell_x, nx), (cell_y, ny)].map(|(cell, i)| sub_center(cell, i, WALK_DIM));
            walk_set(&mut walk, nx, ny, open(at[0], at[1], 0.0));
        }
        let mut obs = vec![OBS_NONE; OBS_BYTES];
        for (ox, oy) in (0..OBS_DIM).flat_map(|x| (0..OBS_DIM).map(move |y| (x, y))) {
            let at = [(cell_x, ox), (cell_y, oy)].map(|(cell, i)| sub_center(cell, i, OBS_DIM));
            if !open(at[0], at[1], 1.5) {
                obs_raise(&mut obs, center.2, ox, oy, center.2 + 10.0);
            }
        }
        cells.push(json!({
            "cell_x": cell_x, "cell_y": cell_y, "base_z": center.2, "walk": walk, "obs": obs,
        }));
    }
    json!(cells)
}

/// Half the width of a corridor, and how far off its middle an owner stands in the wall's margin.
const CORRIDOR_HALF: f32 = 1.5;
const IN_WALL_MARGIN: f32 = CORRIDOR_HALF + 0.8;

/// A Hunter whose pet follows and has come to rest, and where the pet stands.
fn followed_owner(name: &str) -> (Owner, (f32, f32, f32)) {
    let mut hunter = owner(name);
    hunter.tame();
    hunter
        .press(button(COMMAND_FOLLOW, ACT_COMMAND), 0)
        .unwrap();
    hunter.advance_seconds(8);
    let pet = hunter.stored_position(hunter.pet());
    (hunter, pet)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_following_pet_reaches_an_owner_whose_side_is_blocked() {
    for (name, off_middle) in [("side-blocked", 0.0), ("in-wall-margin", IN_WALL_MARGIN)] {
        let (hunter, pet) = followed_owner(name);
        let stand = (pet.0 + 12.0, pet.1 + 10.0 + off_middle, pet.2);
        // Two corridors meet at a corner, and the owner's left side faces a wall.
        let cells = walled_cells(pet, |x, y, margin| {
            let (dx, dy, half) = (x - pet.0, y - pet.1, CORRIDOR_HALF + margin);
            let first = dx.abs() <= half && (-half..=10.0 + half).contains(&dy);
            let second = (dy - 10.0).abs() <= half && (-half..=16.0 + half).contains(&dx);
            first || second
        });
        hunter
            .shard
            .assert_call("debug_put_navigation_cells", &["0", &cells.to_string()]);
        hunter.shard.move_viewer(
            hunter.guid,
            &format!("x = {}, y = {}, orientation = 0", stand.0, stand.1),
        );
        hunter.advance_seconds(20);
        let gap = distance(hunter.stored_position(hunter.pet()), stand);
        assert!(gap < 4.0, "{name}: the pet stopped {gap} yd from its owner");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_staying_pet_returns_to_its_point_by_a_long_detour() {
    let (mut hunter, stay) = followed_owner("stay-detour");
    hunter.press(button(COMMAND_STAY, ACT_COMMAND), 0).unwrap();
    // A wall with one opening 28 yd away divides a closed yard between the pet and its point.
    let cells = walled_cells(stay, |x, y, margin| {
        let (dx, dy) = (x - stay.0, y - stay.1);
        let in_wall = (1.5 + margin..=6.5 - margin).contains(&dx) && dy < 28.0 - margin;
        dx.abs().max(dy.abs()) <= 31.0 + margin && !in_wall
    });
    hunter
        .shard
        .assert_call("debug_put_navigation_cells", &["0", &cells.to_string()]);
    hunter.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {} WHERE guid = {}",
        stay.0 + 8.0,
        hunter.pet()
    ));
    hunter.advance_seconds(30);
    let gap = distance(hunter.stored_position(hunter.pet()), stay);
    assert!(gap < 0.1, "the pet stopped {gap} yd from its Stay point");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_keeps_its_plain_offset_from_an_owner_on_a_transport_over_blocked_ground() {
    use lyracore_shared::movement_flags::ON_TRANSPORT;
    for (name, flags, plain) in [("ashore", 0, false), ("aboard", ON_TRANSPORT, true)] {
        let (hunter, pet) = followed_owner(name);
        // Blocked ground without a wall, so a straight step reaches a blocked spot.
        let mut cells = walled_cells(pet, |_, y, _| (y - pet.1).abs() <= CORRIDOR_HALF);
        for cell in cells.as_array_mut().unwrap() {
            cell["obs"] = json!([]);
        }
        hunter
            .shard
            .assert_call("debug_put_navigation_cells", &["0", &cells.to_string()]);
        let columns = format!(
            "x = {}, y = {}, orientation = 0, movement_flags = {flags}",
            pet.0 + 12.0,
            pet.1
        );
        hunter.shard.move_viewer(hunter.guid, &columns);
        hunter.advance_seconds(8);
        let to_the_left = hunter.stored_position(hunter.pet()).1 - pet.1;
        assert_eq!(to_the_left > 2.0, plain, "{name}: {to_the_left} yd");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_following_pet_keeps_up_with_an_owner_running_beside_a_wall() {
    use lyracore_shared::opcodes::movement::{MSG_MOVE_HEARTBEAT, MSG_MOVE_START_FORWARD};
    for (name, off_middle) in [("run-mid-corridor", 0.0), ("run-in-margin", IN_WALL_MARGIN)] {
        let (mut hunter, pet) = followed_owner(name);
        let cells = walled_cells(pet, |x, y, margin| {
            let half = CORRIDOR_HALF + margin;
            (y - pet.1).abs() <= half && (-half..=32.0).contains(&(x - pet.0))
        });
        hunter
            .shard
            .assert_call("debug_put_navigation_cells", &["0", &cells.to_string()]);
        let start = (pet.0 + 2.0, pet.1 + off_middle, pet.2);
        hunter.shard.move_viewer(
            hunter.guid,
            &format!("x = {}, y = {}, orientation = 0", start.0, start.1),
        );
        for step in 0..=8u32 {
            // Half a second at 7 yd/s.
            let at = (start.0 + 3.5 * step as f32, start.1, start.2);
            let opcode = if step == 0 {
                MSG_MOVE_START_FORWARD
            } else {
                MSG_MOVE_HEARTBEAT
            };
            let mut info = Vec::new();
            info.extend(lyracore_shared::movement_flags::FORWARD.to_le_bytes());
            info.extend((1_000 + 500 * step).to_le_bytes());
            for value in [at.0, at.1, at.2, 0.0] {
                info.extend(value.to_le_bytes());
            }
            info.extend(0u32.to_le_bytes());
            hunter.send(opcode, info).unwrap();
            hunter
                .shard
                .assert_call("debug_advance_roll_batch", &["10"]);
            let gap = distance(hunter.pet_destination(), at);
            assert!(
                gap < 8.0,
                "{name}: at step {step} the pet heads {gap} yd from its owner"
            );
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn stay_stops_a_moving_pet_and_stop_attack_keeps_it_at_stay() {
    let mut hunter = owner("pet-command-stay");
    hunter.tame();
    let (x, y, z) = hunter.stored_position(hunter.pet());
    hunter.shard.assert_call(
        "debug_encounter_move",
        &[
            &hunter.pet().to_string(),
            &(x + 20.0).to_string(),
            &y.to_string(),
            &z.to_string(),
            "false",
        ],
    );
    hunter.shard.assert_call("debug_advance_roll_batch", &["5"]);
    let destination = hunter.pet_destination();
    assert!(distance(hunter.stored_position(hunter.pet()), destination) > 1.0);
    hunter.press(button(COMMAND_STAY, ACT_COMMAND), 0).unwrap();
    let stopped = hunter.stored_position(hunter.pet());
    assert!(distance(stopped, destination) > 0.1);
    assert!(distance(stopped, hunter.pet_destination()) < 0.01);
    let boar = hunter.wild_boar();
    hunter
        .press(button(COMMAND_ATTACK, ACT_COMMAND), hunter.guid)
        .unwrap();
    assert!(!hunter.attacking());
    hunter
        .press(button(COMMAND_ATTACK, ACT_COMMAND), boar)
        .unwrap();
    assert!(hunter.attacking());
    let info = hunter
        .connection
        .call("native_world_receive", json!([0x0279, []]))
        .unwrap();
    let bar = info
        .packets()
        .iter()
        .find(|p| p.opcode == Some(0x0179))
        .unwrap();
    assert_eq!(
        bar.body[13], 0,
        "the bar still shows Stay during the attack"
    );
    hunter
        .send(CMSG_PET_STOP_ATTACK, hunter.pet_request(&[]))
        .unwrap();
    assert!(!hunter.attacking());
    let orders = hunter.shard.query_rows(&format!(
        "SELECT command FROM game_pet_command WHERE owner_guid = {}",
        hunter.guid
    ));
    assert_eq!(orders[0]["command"], "0");

    // Displace the pet after the attack order has been cleared. It must return to
    // the point where Stay stopped the first leg.
    hunter.shard.assert_call(
        "debug_encounter_move",
        &[
            &hunter.pet().to_string(),
            &(stopped.0 + 6.0).to_string(),
            &stopped.1.to_string(),
            &stopped.2.to_string(),
            "true",
        ],
    );
    assert!(distance(stopped, hunter.pet_destination()) > 5.0);
    for _ in 0..8 {
        hunter.advance_seconds(1);
    }
    assert!(distance(stopped, hunter.stored_position(hunter.pet())) < 0.1);
    assert!(distance(stopped, hunter.pet_destination()) < 0.1);

    hunter.shard.assert_call(
        "debug_encounter_move",
        &[
            &hunter.pet().to_string(),
            &(stopped.0 + 20.0).to_string(),
            &stopped.1.to_string(),
            &stopped.2.to_string(),
            "true",
        ],
    );
    assert!(distance(stopped, hunter.pet_destination()) > 10.0);
    hunter
        .press(button(COMMAND_FOLLOW, ACT_COMMAND), 0)
        .unwrap();
    let owner = hunter.stored_position(hunter.guid);
    assert!(
        distance(owner, hunter.pet_destination()) < 4.0,
        "Follow replaces the outgoing leg at the command"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn spent_focus_returns_25_on_each_4_second_step() {
    let hunter = owner("pet-spells-focus-regen");
    hunter.advance_seconds(3); // Tame one second before the shared clock crosses four seconds.
    hunter.tame();
    hunter
        .shard
        .assert_call("debug_set_power", &[&hunter.pet().to_string(), "0"]);

    hunter.advance_seconds(3);
    assert_eq!(hunter.focus(), 0, "no focus before the pet's fourth second");
    let mut gains = Vec::new();
    let mut last = 0;
    for _ in 0..20 {
        hunter.advance_seconds(1);
        let focus = hunter.focus();
        if focus != last {
            gains.push(focus - last);
            last = focus;
        }
        if gains.len() == 2 {
            break;
        }
    }
    assert_eq!(
        gains,
        [25, 25],
        "vmangos Pet::RegenerateFocus adds 25 focus every 4 s"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn bar_buttons_swap_and_the_bar_outlives_a_dismissal() {
    let mut hunter = owner("pet-spells-set-action");
    hunter.tame();
    let (bite, howl) = (button(BITE, ACT_DISABLED), button(HOWL, ACT_DISABLED));
    assert_eq!(
        hunter.bar()["buttons"],
        bar_with([bite, howl, EMPTY, EMPTY])
    );

    hunter.set_actions(&[(3, howl), (4, bite)]);
    let swapped = bar_with([howl, bite, EMPTY, EMPTY]);
    assert_eq!(hunter.bar()["buttons"], swapped);

    // A lone change that carries a command button, and a position past the bar.
    hunter.set_actions(&[(4, button(COMMAND_ATTACK, ACT_COMMAND))]);
    hunter.set_actions(&[(10, bite)]);
    assert_eq!(hunter.bar()["buttons"], swapped);

    hunter
        .shard
        .assert_call("debug_dismiss_pet", &[&hunter.guid.to_string()]);
    assert!(hunter.pet_rows("guid").is_empty());
    assert_eq!(
        hunter.bar()["buttons"],
        swapped,
        "vmangos saves the bar with the pet in character_pet.action_bar_data"
    );

    hunter.call_pet();
    assert_eq!(hunter.bar()["buttons"], swapped);
    assert_eq!(hunter.focus(), MAX_FOCUS);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cancel_aura_reports_a_dead_pet_only_for_a_spell_entry_on_the_owners_map() {
    let mut hunter = owner("pet-dead-feedback");
    hunter.tame();
    let pet = hunter.pet();
    hunter.shard.assert_call(
        "debug_kill_creature",
        &[&hunter.guid.to_string(), &pet.to_string()],
    );
    let cancel = |hunter: &mut Owner, spell: u32| {
        // A corpse is absent from live_pet_guid. Use the actual GUID from before death.
        let mut body = pet.to_le_bytes().to_vec();
        body.extend_from_slice(&spell.to_le_bytes());
        let rows = hunter
            .connection
            .call("native_world_receive", json!([CMSG_PET_CANCEL_AURA, body]))
            .unwrap();
        rows.packets()
            .iter()
            .filter(|packet| packet.opcode == Some(0x02C6))
            .map(|packet| packet.body.clone())
            .collect::<Vec<_>>()
    };
    assert!(cancel(&mut hunter, u32::MAX).is_empty());
    assert_eq!(cancel(&mut hunter, HOWL), vec![vec![1]]);
    hunter.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET instance_id = 77 WHERE guid = {pet}"
    ));
    assert!(cancel(&mut hunter, HOWL).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_button_cannot_target_another_instance_or_command_a_pet_left_there() {
    let mut hunter = owner("pet-instance-commands");
    hunter.tame();
    let boar = hunter.wild_boar();
    hunter.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET instance_id = 77 WHERE guid = {boar}"
    ));
    assert_eq!(
        hunter.press(button(BITE, ACT_DISABLED), boar),
        Err(vec![pet_cast_failed(
            BITE,
            SPELL_FAILED_BAD_IMPLICIT_TARGETS
        )])
    );
    assert_eq!(hunter.focus(), MAX_FOCUS);

    let bar = hunter.bar();
    hunter.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET instance_id = 77 WHERE guid = {}",
        hunter.pet()
    ));
    hunter.press(button(HOWL, ACT_DISABLED), 0).unwrap();
    hunter.set_autocast(BITE, true);
    hunter.set_actions(&[(3, EMPTY)]);
    assert!(!hunter.pet_holds(HOWL));
    assert_eq!(hunter.bar(), bar);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn stop_attack_drops_the_victim_and_cancel_aura_removes_a_buff_the_owner_may_cancel() {
    let mut hunter = owner("pet-spells-stop-cancel");
    hunter.tame();
    let boar = hunter.wild_boar();
    hunter
        .press(button(COMMAND_ATTACK, ACT_COMMAND), boar)
        .expect("the attack order");
    let attacking = |hunter: &Owner| {
        !hunter
            .shard
            .query_rows(&format!(
                "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {}",
                hunter.pet()
            ))
            .is_empty()
    };
    for _ in 0..10 {
        hunter.advance_seconds(1);
        if attacking(&hunter) {
            break;
        }
    }
    assert!(attacking(&hunter), "the pet takes the ordered victim");

    let body = hunter.pet_request(&[]);
    hunter
        .send(CMSG_PET_STOP_ATTACK, body)
        .expect("vmangos answers a stop-attack with nothing");
    assert!(!attacking(&hunter));

    hunter
        .press(button(HOWL, ACT_DISABLED), 0)
        .expect("the pet buffs itself");
    assert!(hunter.pet_holds(HOWL));
    let body = hunter.pet_request(&HOWL.to_le_bytes());
    hunter
        .send(CMSG_PET_CANCEL_AURA, body)
        .expect("vmangos answers a pet Aura cancellation with nothing");
    assert!(!hunter.pet_holds(HOWL));

    let body = hunter.pet_request(&[]);
    hunter
        .send(CMSG_PET_UNLEARN, body)
        .expect("a pet with nothing to unlearn gets no answer");
    assert_eq!(
        hunter.bar()["spells"],
        column(&[button(BITE, ACT_DISABLED), button(HOWL, ACT_DISABLED)])
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_passive_create_spell_is_applied_to_the_pet_and_kept_off_the_bar() {
    let hunter = owner("pet-spells-passive");
    // SPELL_ATTR_PASSIVE (0x40).
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 64 WHERE spell_id = {HOWL}"
    ));
    hunter.tame();

    assert!(hunter.pet_holds(HOWL), "vmangos Pet::AddSpell casts it");
    let bar = hunter.bar();
    let bite = button(BITE, ACT_DISABLED);
    assert_eq!(bar["spells"], column(&[bite, button(HOWL, ACT_PASSIVE)]));
    assert_eq!(bar["buttons"], bar_with([bite, EMPTY, EMPTY, EMPTY]));
}

fn seed_opposing_factions(shard: &Standalone) {
    for (faction, own_group, enemy_group) in [(OWNER_FACTION, 1, 2), (ENEMY_FACTION, 2, 1)] {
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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_aggressive_pet_needs_its_pvp_flag_to_seek_a_flagged_enemy_character() {
    let mut hunter = owner("pet-command-pvp");
    hunter.tame();
    seed_opposing_factions(&hunter.shard);
    hunter.set_faction(hunter.guid, OWNER_FACTION);
    hunter.set_faction(hunter.pet(), OWNER_FACTION);
    const ENEMY: u64 = 1;
    hunter
        .shard
        .assert_call("debug_spawn_player_entity", &[&ENEMY.to_string()]);
    let at = &hunter.pet_rows("map_id, instance_id, cell, grid_x, grid_y, x, y, z, unit_flags")[0];
    hunter.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = {}, instance_id = {}, cell = {}, grid_x = {}, grid_y = {}, \
         x = {}, y = {}, z = {}, faction_template = {ENEMY_FACTION}, unit_flags = {}, godmode = false, health = 10000, max_health = 10000 WHERE guid = {ENEMY}",
        at["map_id"], at["instance_id"], at["cell"], at["grid_x"], at["grid_y"],
        at["x"], at["y"], at["z"], unit_flags::PVP
    ));
    let flags = number::<u32>(at, "unit_flags") & !unit_flags::PVP;
    let set_flags = |hunter: &Owner, value: u32| {
        hunter.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET unit_flags = {value} WHERE guid = {}",
            hunter.pet()
        ))
    };
    set_flags(&hunter, flags);
    hunter
        .press(button(REACT_AGGRESSIVE, ACT_REACTION), 0)
        .unwrap();
    hunter.advance_seconds(5);
    assert!(!hunter.attacking());
    set_flags(&hunter, flags | unit_flags::PVP);
    hunter.advance_seconds(5);
    assert_eq!(
        number::<u64>(&hunter.pet_rows("target_guid")[0], "target_guid"),
        ENEMY
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_summoned_pet_takes_its_owners_faction_so_its_attack_spares_a_friend_and_lands_on_an_enemy() {
    let mut warlock = owner("pet-spells-owner-faction");
    seed_opposing_factions(&warlock.shard);
    // Give the summon a mana pool at creation. Funding the default wolf
    // after summoning would fill rage instead.
    warlock.shard.assert_sql(&format!(
        "UPDATE game_creature_template SET unit_class = 8, mana = 120, faction_template = {ENEMY_FACTION} \
         WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    warlock.set_faction(warlock.guid, OWNER_FACTION);
    warlock.cast_on_self(&SUMMON.to_string());
    let pet = &warlock.pet_rows("faction_template, entry")[0];
    assert_eq!(
        (
            number::<u32>(pet, "entry"),
            number::<u32>(pet, "faction_template")
        ),
        (TEST_WOLF_ENTRY, OWNER_FACTION),
        "vmangos Unit::SummonPet gives the pet its owner's faction"
    );

    // Only this summon pays mana for Bite. Hunter pets still pay focus.
    let mana = lyracore_shared::packing::power_type::MANA;
    warlock.shard.assert_sql(&format!(
        "UPDATE game_spell SET power_type = {mana} WHERE spell_id = {BITE}"
    ));
    const FRIEND: u64 = 1;
    warlock
        .shard
        .assert_call("debug_spawn_player_entity", &[&FRIEND.to_string()]);
    let at = warlock
        .shard
        .query_rows(&format!(
            "SELECT map_id, instance_id, x, y, z FROM game_world_entity WHERE guid = {}",
            warlock.guid
        ))
        .remove(0);
    let flags: u32 = number(
        &warlock.shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {FRIEND}"
        ))[0],
        "unit_flags",
    );
    warlock.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = {}, instance_id = {}, x = {}, y = {}, z = {}, \
         faction_template = {OWNER_FACTION}, unit_flags = {} WHERE guid = {FRIEND}",
        at["map_id"],
        at["instance_id"],
        at["x"],
        at["y"],
        at["z"],
        flags | unit_flags::PVP
    ));
    assert_eq!(
        warlock.press(button(BITE, ACT_DISABLED), FRIEND),
        Err(vec![pet_cast_failed(BITE, SPELL_FAILED_BAD_TARGETS)]),
        "the pet may not harm a Character of its owner's faction"
    );
    assert!(!warlock.on_cooldown(BITE));

    let enemy = warlock.wild_boar();
    warlock.set_faction(enemy, ENEMY_FACTION);
    warlock
        .press(button(BITE, ACT_DISABLED), enemy)
        .expect("the pet's attack lands on a unit hostile to its owner");
    assert!(warlock.on_cooldown(BITE));

    let attack = button(COMMAND_ATTACK, ACT_COMMAND);
    warlock
        .press(button(COMMAND_FOLLOW, ACT_COMMAND), 0)
        .unwrap();
    warlock.press(attack, FRIEND).unwrap();
    assert!(!warlock.attacking());
    warlock.set_faction(FRIEND, ENEMY_FACTION);
    warlock.press(attack, FRIEND).unwrap();
    assert!(
        warlock.attacking(),
        "the owner can attack a PvP-flagged enemy"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cmsg_pet_cast_spell_refuses_a_harmful_spell_aimed_at_the_pet_itself() {
    let mut hunter = owner("pet-spells-self-harm");
    hunter.tame();

    // An empty SpellCastTargets mask aims the spell at the pet.
    let mut tail = BITE.to_le_bytes().to_vec();
    tail.extend_from_slice(&0u16.to_le_bytes());
    let body = hunter.pet_request(&tail);
    let mut cleared = BITE.to_le_bytes().to_vec();
    cleared.extend_from_slice(&hunter.pet().to_le_bytes());
    assert_eq!(
        hunter.send(CMSG_PET_CAST_SPELL, body),
        Err(vec![
            pet_cast_failed(BITE, SPELL_FAILED_BAD_TARGETS),
            (SMSG_CLEAR_COOLDOWN, cleared)
        ]),
        "vmangos Spell::CheckPetCast refuses a pet as its own attack target"
    );
    assert_eq!(hunter.focus(), MAX_FOCUS);
    assert!(!hunter.on_cooldown(BITE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_keeps_its_cooldowns_through_a_dismissal_and_another_pet_starts_without_them() {
    let mut hunter = owner("pet-spells-cooldown-owner");
    hunter.tame();
    let boar = hunter.wild_boar();
    hunter
        .press(button(BITE, ACT_DISABLED), boar)
        .expect("the pet casts its known spell");
    assert!(hunter.on_cooldown(BITE));

    hunter
        .shard
        .assert_call("debug_dismiss_pet", &[&hunter.guid.to_string()]);
    hunter.call_pet();
    assert!(
        hunter.on_cooldown(BITE),
        "vmangos saves a pet's cooldowns in pet_spell_cooldown"
    );

    // A summon with a creature entry replaces the Hunter pet.
    hunter.cast_on_self(&SUMMON.to_string());
    assert_eq!(
        number::<u32>(&hunter.pet_rows("entry")[0], "entry"),
        TEST_WOLF_ENTRY
    );
    assert!(
        !hunter.on_cooldown(BITE),
        "the new pet knows the same spell and owes no cooldown for it"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn switching_summons_restores_only_the_returning_pets_cooldowns() {
    let mut owner = owner("pet-spells-cooldown-swap");
    owner.shard.assert_sql(&format!(
        "UPDATE game_spell SET cost = 0, is_negative = false, duration_ms = 60000 WHERE spell_id = {BITE}"
    ));
    owner.shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {A_INERT}, target = {T_SELF} WHERE spell_id = {BITE}"
    ));
    owner.cast_on_self(&SUMMON.to_string());
    owner.press(button(BITE, ACT_DISABLED), 0).unwrap();
    assert!(owner.on_cooldown(BITE));
    for (entry, cooling) in [
        (BOAR.to_string(), false),
        (TEST_WOLF_ENTRY.to_string(), true),
    ] {
        owner.shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET p0 = {entry} WHERE spell_id = {SUMMON}"
        ));
        owner.cast_on_self(&SUMMON.to_string());
        assert_eq!(owner.pet_rows("entry")[0]["entry"], entry);
        assert_eq!(owner.on_cooldown(BITE), cooling);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_request_that_names_another_unit_as_the_pet_is_dropped() {
    let mut hunter = owner("pet-spells-wrong-pet");
    hunter.tame();
    let boar = hunter.wild_boar();
    let named = |tail: &[u8]| {
        let mut body = boar.to_le_bytes().to_vec();
        body.extend_from_slice(tail);
        body
    };

    let mut attack = button(COMMAND_ATTACK, ACT_COMMAND).to_le_bytes().to_vec();
    attack.extend_from_slice(&boar.to_le_bytes());
    hunter
        .send(CMSG_PET_ACTION, named(&attack))
        .expect("vmangos drops a command for a unit that is not the sender's pet");
    let mut autocast = BITE.to_le_bytes().to_vec();
    autocast.push(1);
    hunter
        .send(CMSG_PET_SPELL_AUTOCAST, named(&autocast))
        .expect("vmangos drops an autocast change for another unit");
    let mut swap = 3u32.to_le_bytes().to_vec();
    swap.extend_from_slice(&EMPTY.to_le_bytes());
    hunter
        .send(CMSG_PET_SET_ACTION, named(&swap))
        .expect("vmangos drops a bar change for another unit");

    let orders = hunter.shard.query_rows(&format!(
        "SELECT command FROM game_pet_command WHERE owner_guid = {}",
        hunter.guid
    ));
    assert!(
        orders.iter().all(|row| row["command"] != "2"),
        "no attack order: {orders:?}"
    );
    let (bite, howl) = (button(BITE, ACT_DISABLED), button(HOWL, ACT_DISABLED));
    let bar = hunter.bar();
    assert_eq!(bar["spells"], column(&[bite, howl]));
    assert_eq!(bar["buttons"], bar_with([bite, howl, EMPTY, EMPTY]));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sacrificing_an_imp_grants_burning_wish_until_the_next_summon() {
    let owner = owner("warlock-sacrifice");
    let shard = &owner.shard;
    seed_spell(shard, 18788, "Demonic Sacrifice", &[]);
    seed_effect(
        shard,
        18788,
        &[("kind", &E_SCRIPTED), ("target", &T_CASTER_PET)],
    );
    seed_spell(shard, 18789, "Burning Wish", &[("duration_ms", &1_800_000)]);
    seed_effect(shard, 18789, &[("kind", &A_INERT), ("target", &T_SELF)]);
    owner.cast_on_self(&SUMMON.to_string());
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET entry = 416 WHERE guid = {}",
        owner.pet()
    ));
    let imp = owner.pet();
    owner.cast_on_self("18788");
    // Demonic Sacrifice kills the pet normally. Its corpse remains until decay or replacement.
    let body = || {
        shard.query_rows(&format!(
            "SELECT dead, health FROM game_world_entity WHERE guid = {imp}"
        ))
    };
    let corpse = body();
    assert_eq!(corpse.len(), 1);
    assert_eq!(corpse[0]["dead"], "true");
    assert_eq!(corpse[0]["health"], "0");
    let buff = format!(
        "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = 18789",
        owner.guid
    );
    assert_eq!(shard.query_rows(&buff).len(), 1);
    owner.cast_on_self(&SUMMON.to_string());
    assert!(
        body().is_empty(),
        "the next summon replaces the sacrificed imp's corpse"
    );
    assert_ne!(owner.pet(), imp);
    assert_eq!(owner.pet_rows("guid").len(), 1);
    assert!(shard.query_rows(&buff).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn conflagrate_requires_and_consumes_only_the_casters_immolate() {
    let owner = owner("warlock-conflagrate");
    let shard = &owner.shard;
    for (id, kind, period) in [(5_150_100, A_PERIODIC_DAMAGE, 3000), (17962, E_DAMAGE, 0)] {
        seed_spell(
            shard,
            id,
            "Warlock fixture",
            &[
                ("range_yd", &30),
                ("is_negative", &true),
                ("duration_ms", &60_000),
                ("family_name", &5),
                ("family_flags", &4),
                ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
            ],
        );
        seed_effect(
            shard,
            id,
            &[
                ("kind", &kind),
                ("target", &T_TARGET_ENEMY),
                ("base_points", &1),
                ("period_ms", &period),
            ],
        );
    }
    owner.tame();
    let target = owner.wild_boar_at(10).to_string();
    let caster = owner.guid.to_string();
    let conflagrate = [caster.as_str(), "17962", target.as_str()];
    shard.assert_call(
        "debug_force_cast_at",
        &[&owner.pet().to_string(), "5150100", &target],
    );
    let held = format!(
        "SELECT caster_guid FROM game_aura WHERE target_guid = {target} AND spell_id = 5150100"
    );
    assert_eq!(shard.query_rows(&held).len(), 1);
    assert!(!shard
        .call("debug_force_cast_at", &conflagrate)
        .status
        .success());
    shard.assert_call("debug_force_cast_at", &[&caster, "5150100", &target]);
    assert_eq!(shard.query_rows(&held).len(), 2);
    shard.assert_call("debug_force_cast_at", &conflagrate);
    let remaining = shard.query_rows(&held);
    assert_eq!(remaining.len(), 1);
    assert_eq!(number::<u64>(&remaining[0], "caster_guid"), owner.pet());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_checks_combat_before_an_invalid_self_target() {
    let mut hunter = owner("pet-command-combat-before-target");
    hunter.tame();
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 268435456 WHERE spell_id = {BITE}"
    ));
    hunter.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {}",
        unit_flags::IN_COMBAT,
        hunter.pet()
    ));
    let mut tail = BITE.to_le_bytes().to_vec();
    tail.extend_from_slice(&0u16.to_le_bytes());
    let mut cleared = BITE.to_le_bytes().to_vec();
    cleared.extend_from_slice(&hunter.pet().to_le_bytes());
    assert_eq!(
        hunter.send(CMSG_PET_CAST_SPELL, hunter.pet_request(&tail)),
        Err(vec![
            pet_cast_failed(BITE, 0x00),
            (SMSG_CLEAR_COOLDOWN, cleared)
        ])
    );
    assert_eq!(hunter.focus(), MAX_FOCUS);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_cannot_pay_a_spell_cost_from_an_absent_energy_pool() {
    let mut hunter = owner("pet-absent-energy");
    hunter.tame();
    let boar = hunter.wild_boar();
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell SET power_type = 3 WHERE spell_id = {BITE}"
    ));
    assert_eq!(
        hunter.press(button(BITE, ACT_DISABLED), boar),
        Err(vec![pet_cast_failed(BITE, SPELL_FAILED_NO_POWER)])
    );
    assert_eq!(hunter.focus(), MAX_FOCUS);
    assert!(!hunter.on_cooldown(BITE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_inside_minimum_combat_range_is_too_close() {
    let mut hunter = owner("pet-minimum-range");
    hunter.tame();
    let boar = hunter.wild_boar();
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell SET min_range_yd = 25 WHERE spell_id = {BITE}"
    ));
    assert_eq!(
        hunter.press(button(BITE, ACT_DISABLED), boar),
        Err(vec![pet_cast_failed(BITE, 0x76)])
    );
    assert_eq!(hunter.focus(), MAX_FOCUS);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_silenced_pet_reports_the_prevention_reason_without_paying_or_starting_cooldown() {
    use lyracore_shared::spell::taxonomy::{
        A_FLAG, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_IGNORE_RESISTANCES,
    };
    let mut hunter = owner("pet-spells-silence");
    hunter.tame();
    let boar = hunter.wild_boar();
    let pet = hunter.pet();
    const SILENCE: u32 = 5_124_205;
    seed_spell(
        &hunter.shard,
        SILENCE,
        "Silence",
        &[
            ("duration_ms", &5000),
            ("is_negative", &true),
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES),
            ),
        ],
    );
    seed_effect(
        &hunter.shard,
        SILENCE,
        &[("kind", &A_FLAG), ("target", &T_TARGET_ENEMY), ("p_1", &27)],
    );
    // Use the known button and give its fixture the prevention type of a pet spell like Firebolt.
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell SET prevention_type = 1 WHERE spell_id = {BITE}"
    ));
    let observer = hunter.connection.connection_id();
    let check_flags = |packets: &[support::NativePacket], silenced| {
        // Build 5875 UNIT_FIELD_FLAGS on the pet as seen by its owner.
        let seen = support::object_updates(packets, observer, pet)
            .into_iter()
            .filter_map(|(_, values)| values.get("field_46").copied())
            .next_back();
        assert_eq!(seen.map(|flags| flags & 0x2000 != 0), Some(silenced));
    };
    let applied = hunter
        .connection
        .call("debug_force_cast_at", json!([boar, SILENCE, pet]))
        .unwrap();
    check_flags(applied.packets(), true);
    assert_eq!(
        hunter.press(button(BITE, ACT_DISABLED), boar),
        Err(vec![pet_cast_failed(BITE, 0x60)])
    );
    assert_eq!(hunter.focus(), MAX_FOCUS);
    assert!(!hunter.on_cooldown(BITE));
    let removed = hunter
        .connection
        .call("debug_shed_spell_auras", json!([pet, SILENCE]))
        .unwrap();
    check_flags(removed.packets(), false);
    hunter
        .press(button(BITE, ACT_DISABLED), boar)
        .expect("pet can cast after silence ends");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_attack_order_uses_the_owners_war_preference() {
    let mut hunter = owner("pet-reputation-order");
    hunter.tame();
    let boar = hunter.wild_boar();
    hunter
        .shard
        .insert_row("game_faction_template", &[("id", &474), ("faction", &369)]);
    hunter.shard.insert_row(
        "game_faction",
        &[
            ("faction_id", &369),
            ("reputation_index", &54),
            ("reputation_flags_1", &1),
        ],
    );
    hunter.set_faction(boar, 474);
    let attack = button(COMMAND_ATTACK, ACT_COMMAND);
    hunter.press(attack, boar).unwrap();
    assert!(!hunter.attacking());
    hunter
        .send(0x125, [54u32.to_le_bytes().as_slice(), &[1]].concat())
        .unwrap();
    hunter.press(attack, boar).unwrap();
    assert!(hunter.attacking());
}
