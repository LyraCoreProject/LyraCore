mod support;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::guid;
use lyracore_shared::packing::power_type::FOCUS;
use lyracore_shared::spell::taxonomy::{A_INERT, E_DAMAGE, E_SUMMON_PET, T_SELF, T_TARGET_ENEMY};
use serde_json::json;
use support::{number, ReducerConnection, Row, Standalone};

const BOAR: &str = "51008";
const TAME: &str = "50300";
/// A harmful instant at a selected enemy that costs focus and has a cooldown.
const BITE: u32 = 5_150_001;
/// A positive one-minute Aura on the pet itself, free and without a cooldown.
const HOWL: u32 = 5_150_002;
/// A spell no pet create row teaches.
const UNKNOWN: u32 = 5_150_003;
const BITE_COST: u32 = 25;
const MAX_FOCUS: u32 = 100;

const CMSG_PET_SET_ACTION: u32 = 0x0174;
const CMSG_PET_ACTION: u32 = 0x0175;
const CMSG_PET_CAST_SPELL: u32 = 0x01F0;
const CMSG_PET_CANCEL_AURA: u32 = 0x026B;
const CMSG_PET_STOP_ATTACK: u32 = 0x02EA;
const CMSG_PET_UNLEARN: u32 = 0x02F0;
const CMSG_PET_SPELL_AUTOCAST: u32 = 0x02F3;
const SMSG_PET_CAST_FAILED: u16 = 0x0138;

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
const SPELL_FAILED_NOT_KNOWN: u8 = 0x38;
const SPELL_FAILED_NOT_READY: u8 = 0x3C;
const SPELL_FAILED_NO_POWER: u8 = 0x4D;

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
    shard.insert_row(
        "game_pet_create_spell",
        &[
            ("creature_entry", &BOAR),
            ("spell_1", &BITE),
            ("spell_2", &HOWL),
            ("spell_3", &0),
            ("spell_4", &0),
        ],
    );
}

/// A level 60 Hunter in the world on a native connection, with the fixture pet spells seeded.
fn owner(name: &str) -> Owner {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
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
        guid::compose(guid::UNIT, guid::low(self.guid))
    }

    fn wild_boar(&self) -> u64 {
        let wild = "SELECT guid FROM game_world_entity WHERE entry = 51008 AND owner_guid = 0";
        let before = self.shard.query_rows(wild);
        self.shard
            .assert_call("debug_spawn_at_feet", &[&self.guid.to_string(), BOAR, "5"]);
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
    hunter
        .send(CMSG_PET_CAST_SPELL, body)
        .expect("the pet casts its known spell on itself");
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
fn spent_focus_returns_25_on_each_4_second_step() {
    let hunter = owner("pet-spells-focus-regen");
    hunter.tame();
    hunter
        .shard
        .assert_call("debug_set_power", &[&hunter.pet().to_string(), "0"]);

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

    // Call Pet is SPELL_EFFECT_SUMMON_PET with no creature entry.
    hunter.shard.assert_sql(&format!(
        "DELETE FROM game_spell_effect WHERE spell_id = {TAME} AND effect_index = 1"
    ));
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = 0, duration_ms = 0 WHERE spell_id = {TAME}"
    ));
    hunter.shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {E_SUMMON_PET}, target = {T_SELF}, p0 = 0, \
         base_points = 0, die_sides = 0 WHERE spell_id = {TAME}"
    ));
    let me = hunter.guid.to_string();
    hunter
        .shard
        .assert_call("debug_force_cast_at", &[&me, TAME, &me]);
    assert_eq!(hunter.pet_rows("guid").len(), 1, "Call Pet builds the pet");
    assert_eq!(hunter.bar()["buttons"], swapped);
    assert_eq!(hunter.focus(), MAX_FOCUS);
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
