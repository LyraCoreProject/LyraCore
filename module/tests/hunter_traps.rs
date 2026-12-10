mod support;

use lyracore_package_delta::fixture_ids::{PROFESSION_TRAINER_ENTRY, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::go_type;
use lyracore_shared::spatial::{grid_cell, grid_cell_id};
use lyracore_shared::spell::taxonomy::{
    A_FLAG, A_INERT, A_PERIODIC_DAMAGE, A_PROC_TRIGGER, CAST_FLAG_ALWAYS_HIT,
    CAST_FLAG_IGNORE_RESISTANCES, E_PLACE_TRAP, P_FLAG, P_GAMEOBJECT_ENTRY, SPELL_ATTR_PASSIVE,
    T_AREA_ENEMY, T_SELF, T_TARGET_ENEMY,
};
use support::{number, Field, Row, Standalone};

const CHARACTER: u64 = 1;
const WOLF_HEALTH: u32 = 100_000;
const FIRE: u32 = 0x04;
const TRAP_ENTRY: u32 = 5_124_001;
const PLACE_TRAP: u32 = 5_124_002;
const TRAP_EFFECT: u32 = 5_124_003;
const SHORT_TRAP: u32 = 5_124_004;
// A Proc on the Character that each trap activation adds a stack of TRAP_ACTIVATED to.
const TRAP_ACTIVATION_PROC: u32 = 5_124_005;
const TRAP_ACTIVATED: u32 = 5_124_006;
// vmangos PROC_FLAG_ON_TRAP_ACTIVATION.
const ON_TRAP_ACTIVATION: u32 = 0x20_0000;
// A Detect Traps shape: vmangos SPELL_AURA_MOD_INVISIBILITY_DETECTION (19) with misc value 3.
const DETECT_TRAPS: u32 = 5_124_007;
const AURA_MOD_INVISIBILITY_DETECTION: i32 = 19;
const DETECT_TRAP: i32 = 3;
// Detect Traps (2836) as a trainer teaches it: a passive of no duration.
const TRAINED_DETECT_TRAPS: u32 = 5_124_008;
const DETECT_TRAPS_OFFER: u32 = 5_124_009;
// The seeded fixture Stealth.
const STEALTH: u32 = 1784;
const GAME_OBJECT_LAYER: u8 = 1;
const SPELL_FAMILY_HUNTER: u8 = 9;
// vmangos CF_HUNTER_FIRE_TRAP_EFFECTS and CF_HUNTER_FREEZING_TRAP_EFFECT.
const FIRE_TRAP_EFFECTS: u64 = 0x4;
const FREEZING_TRAP_EFFECT: u64 = 0x8;
// Frost Trap's TARGET_LOCATION_CASTER_FRONT radius.
const FRONT_YD: f32 = 2.0;
const TRAP_DURATION_MS: u32 = 60_000;
const SHORT_DURATION_MS: u32 = 1_000;
const TICK_DAMAGE: i32 = 10;
const PERIOD_MS: u32 = 3_000;
// 50 ms scheduler ticks: past one 100 ms trap pass, and past the short trap's expiry.
const ONE_PASS_TICKS: &str = "3";
const PAST_SHORT_EXPIRY_TICKS: &str = "25";
const AWAY_YD: f32 = 40.0;
const AREA_RADIUS_YD: f32 = 8.0;
const WALL_YD: f32 = 3.0;
const CHARACTER_FACTION: u32 = 9_201;
const WOLF_FACTION: u32 = 9_202;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hunter_places_a_trap_in_front_that_waits_while_no_enemy_is_near() {
    let (shard, wolf) = stage("hunter-trap-placed");

    place_trap(&shard, PLACE_TRAP);

    let (guid, at) = placed_trap(&shard);
    let (x, y, _) = position(&shard, CHARACTER);
    let reach = ((at.0 - x).powi(2) + (at.1 - y).powi(2)).sqrt();
    assert!(
        (reach - FRONT_YD).abs() < 0.01,
        "vmangos TARGET_LOCATION_CASTER_FRONT: the trap stands 2 yd ahead, not {reach}"
    );
    shard.assert_call("debug_advance_roll_batch", &[ONE_PASS_TICKS]);
    assert_eq!(placed_trap(&shard).0, guid, "no enemy springs the trap");
    assert!(auras(&shard, wolf, TRAP_EFFECT).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_enemy_that_walks_into_a_trap_takes_its_spell_from_the_hunter_and_the_trap_goes() {
    let (shard, wolf) = stage("hunter-trap-fires");
    place_trap(&shard, PLACE_TRAP);
    let (_, at) = placed_trap(&shard);

    move_unit(&shard, wolf, (at.0, at.1));
    shard.assert_call("debug_advance_roll_batch", &[ONE_PASS_TICKS]);

    let hits = shard.query_rows(&format!(
        "SELECT caster_guid FROM game_aura WHERE target_guid = {wolf} \
         AND spell_id = {TRAP_EFFECT}"
    ));
    assert_eq!(hits.len(), 1, "the trap's spell lands on the wolf");
    assert_eq!(
        number::<u64>(&hits[0], "caster_guid"),
        CHARACTER,
        "vmangos GameObject::Update: the trap's owner casts its spell"
    );
    assert_trap_gone(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_second_trap_replaces_the_hunters_first() {
    let (shard, _) = stage("hunter-trap-replaced");
    place_trap(&shard, PLACE_TRAP);
    let (first, _) = placed_trap(&shard);

    place_trap(&shard, PLACE_TRAP);

    let (second, _) = placed_trap(&shard);
    assert_ne!(first, second, "the second trap is a new object");
    assert!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_gameobject WHERE guid = {first}"
            ))
            .is_empty(),
        "vmangos EffectSummonObject removes the slot's earlier object"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trap_no_enemy_springs_goes_at_the_end_of_its_duration() {
    let (shard, wolf) = stage("hunter-trap-expires");
    place_trap(&shard, SHORT_TRAP);
    let (_, at) = placed_trap(&shard);

    shard.assert_call("debug_advance_roll_batch", &[PAST_SHORT_EXPIRY_TICKS]);

    assert_trap_gone(&shard);
    move_unit(&shard, wolf, (at.0, at.1));
    shard.assert_call("debug_advance_roll_batch", &[ONE_PASS_TICKS]);
    assert!(auras(&shard, wolf, TRAP_EFFECT).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fire_trap_activates_its_hunters_trap_proc_and_a_freezing_trap_does_not() {
    for (name, family_flags, activations) in [
        ("hunter-trap-fire-proc", FIRE_TRAP_EFFECTS, 1),
        ("hunter-trap-freezing-proc", FREEZING_TRAP_EFFECT, 0),
    ] {
        let (shard, wolf) = stage(name);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET family_flags = {family_flags} WHERE spell_id = {TRAP_EFFECT}"
        ));
        insert_trap_activation_proc(&shard);
        // A Proc fires only from a request after the one that applied it.
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
        place_trap(&shard, PLACE_TRAP);
        let (_, at) = placed_trap(&shard);

        move_unit(&shard, wolf, (at.0, at.1));
        shard.assert_call("debug_advance_roll_batch", &[ONE_PASS_TICKS]);

        assert_eq!(auras(&shard, wolf, TRAP_EFFECT).len(), 1);
        assert_eq!(
            trap_activations(&shard),
            activations,
            "vmangos prepareDataForTriggerSystem: a trap's spell triggers only as a fire trap \
             effect or Frost Trap Aura, family flags {family_flags:#x}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_traps_area_reaches_a_unit_the_trap_sees_and_the_hunter_does_not() {
    let (shard, wolf) = stage("hunter-trap-sight");
    let trap_effect = packed_spell_effect_id(TRAP_EFFECT, 0);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET target = {T_AREA_ENEMY}, radius_yd = {AREA_RADIUS_YD} \
         WHERE id = {trap_effect}"
    ));
    place_trap(&shard, PLACE_TRAP);
    let (_, at) = placed_trap(&shard);
    // A wall stands between the Hunter and the trap.
    move_unit(&shard, CHARACTER, (at.0 + 2.0 * WALL_YD, at.1));
    shard.assert_call(
        "debug_raise_wall",
        &[&CHARACTER.to_string(), &(-WALL_YD).to_string()],
    );

    move_unit(&shard, wolf, (at.0, at.1));
    shard.assert_call("debug_advance_roll_batch", &[ONE_PASS_TICKS]);

    assert_eq!(
        auras(&shard, wolf, TRAP_EFFECT).len(),
        1,
        "vmangos SpellNotifierCreatureAndPlayer checks sight from the trap that casts"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_placed_trap_shows_to_its_owner_and_a_friend_and_hides_from_an_enemy() {
    let (shard, _) = stage("hunter-trap-hidden");
    place_trap(&shard, PLACE_TRAP);
    let (trap, at) = placed_trap(&shard);

    let friend = character_at(&shard, "Friend", CHARACTER_FACTION, at);
    let enemy = character_at(&shard, "Enemy", WOLF_FACTION, at);
    shard.assert_call("debug_register_aoi_viewer", &[&CHARACTER.to_string()]);

    assert!(sees(&shard, CHARACTER, trap), "the owner sees the trap");
    assert!(
        sees(&shard, friend, trap),
        "a unit not hostile to the owner sees it"
    );
    assert!(
        !sees(&shard, enemy, trap),
        "vmangos GameObject::IsVisibleForInState hides a stealthed trap from a hostile unit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_enemy_sees_a_placed_trap_while_it_detects_traps() {
    let (shard, _) = stage("hunter-trap-detected");
    insert_detect_traps(&shard, DETECT_TRAPS, &[("duration_ms", &600_000)]);
    let (x, y, _) = position(&shard, CHARACTER);
    let enemy = character_at(&shard, "Enemy", WOLF_FACTION, (x, y));
    place_trap(&shard, PLACE_TRAP);
    let (trap, _) = placed_trap(&shard);
    assert!(
        !sees(&shard, enemy, trap),
        "the trap stays hidden as it is placed"
    );

    let enemy_guid = enemy.to_string();
    let detect = DETECT_TRAPS.to_string();
    shard.assert_call("debug_force_cast_at", &[&enemy_guid, &detect, &enemy_guid]);
    assert!(
        sees(&shard, enemy, trap),
        "vmangos: bit 3 of m_detectInvisibilityMask, Detect Trap, shows a stealthed trap"
    );

    shard.assert_call("debug_shed_spell_auras", &[&enemy_guid, &detect]);
    assert!(
        !sees(&shard, enemy, trap),
        "the trap hides once detection ends"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stealthed_enemy_springs_a_trap() {
    let (shard, wolf) = stage("hunter-trap-stealthed");
    shard.assert_call(
        "debug_force_cast",
        &[&wolf.to_string(), &STEALTH.to_string()],
    );
    assert_eq!(
        auras(&shard, wolf, STEALTH).len(),
        1,
        "the wolf is stealthed"
    );
    place_trap(&shard, PLACE_TRAP);
    let (_, at) = placed_trap(&shard);

    move_unit(&shard, wolf, (at.0, at.1));
    shard.assert_call("debug_advance_roll_batch", &[ONE_PASS_TICKS]);

    assert_eq!(
        auras(&shard, wolf, TRAP_EFFECT).len(),
        1,
        "vmangos HunterTrapTargetSelectorCheck's CanSeeInWorld compares only world masks"
    );
    assert_trap_gone(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_traps_spell_ends_the_stealth_of_the_enemy_it_lands_on_before_its_first_tick() {
    let (shard, wolf) = stage("hunter-trap-reveals");
    shard.assert_call(
        "debug_force_cast",
        &[&wolf.to_string(), &STEALTH.to_string()],
    );
    place_trap(&shard, PLACE_TRAP);
    let (_, at) = placed_trap(&shard);

    move_unit(&shard, wolf, (at.0, at.1));
    shard.assert_call("debug_advance_roll_batch", &[ONE_PASS_TICKS]);

    assert_eq!(auras(&shard, wolf, TRAP_EFFECT).len(), 1);
    assert_eq!(
        health(&shard, wolf),
        WOLF_HEALTH,
        "the trap's first tick is 3 s away"
    );
    assert!(
        auras(&shard, wolf, STEALTH).is_empty(),
        "vmangos Spell::DoSpellHitOnUnit: the owner's trap spell ends the wolf's stealth at the hit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_enemy_that_trains_detect_traps_sees_a_placed_trap() {
    let (shard, _) = stage("hunter-trap-trained-detection");
    insert_detect_traps(
        &shard,
        TRAINED_DETECT_TRAPS,
        &[("attributes", &SPELL_ATTR_PASSIVE), ("duration_ms", &0)],
    );
    shard.insert_row(
        "game_trainer_spell",
        &[
            ("id", &DETECT_TRAPS_OFFER),
            ("trainer_entry", &PROFESSION_TRAINER_ENTRY),
            ("spell_id", &TRAINED_DETECT_TRAPS),
            ("cost", &0),
            ("required_level", &1),
        ],
    );
    let (x, y, _) = position(&shard, CHARACTER);
    let enemy = character_at(&shard, "Enemy", WOLF_FACTION, (x, y));
    place_trap(&shard, PLACE_TRAP);
    let (trap, _) = placed_trap(&shard);
    assert!(!sees(&shard, enemy, trap), "the trap hides from the enemy");

    // The seeded Profession Trainer stands 7 yd from the Character's start.
    shard.assert_call(
        "debug_buy_trainer_spell",
        &[
            &enemy.to_string(),
            &PROFESSION_TRAINER_ENTRY.to_string(),
            &TRAINED_DETECT_TRAPS.to_string(),
        ],
    );
    assert_eq!(
        auras(&shard, enemy, TRAINED_DETECT_TRAPS).len(),
        1,
        "vmangos Player::AddSpell casts a passive spell as it is learned"
    );
    assert!(
        sees(&shard, enemy, trap),
        "the trained passive shows the stealthed trap"
    );
}

fn stage(name: &str) -> (Standalone, u64) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&CHARACTER.to_string(), &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false, level = 60 WHERE guid = {CHARACTER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, level = 60, \
         health = {WOLF_HEALTH}, max_health = {WOLF_HEALTH} WHERE guid = {wolf}"
    ));
    hostile_factions(&shard, wolf);
    let (x, y, _) = position(&shard, CHARACTER);
    move_unit(&shard, wolf, (x + AWAY_YD, y + AWAY_YD));
    insert_trap(&shard);
    (shard, wolf)
}

// The bare Standalone has no faction rows; these make the Character and the wolf enemies.
fn hostile_factions(shard: &Standalone, wolf: u64) {
    shard.insert_rows(
        "game_faction_template",
        &[
            &[
                ("id", &CHARACTER_FACTION),
                ("faction", &CHARACTER_FACTION),
                ("faction_group", &1),
                ("friend_group", &1),
                ("enemy_group", &2),
            ],
            &[
                ("id", &WOLF_FACTION),
                ("faction", &WOLF_FACTION),
                ("faction_group", &2),
                ("friend_group", &2),
                ("enemy_group", &1),
            ],
        ],
    );
    for (guid, faction) in [(CHARACTER, CHARACTER_FACTION), (wolf, WOLF_FACTION)] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
        ));
    }
}

/// A Frost Trap shape: a type 6 template whose spell is an Immolation Trap Effect shape, and two
/// placing spells of different durations.
fn insert_trap(shard: &Standalone) {
    let name = "Hunter trap fixture";
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &TRAP_ENTRY),
            ("type_id", &go_type::TRAP),
            ("display_id", &0),
            ("name", &name),
            ("data_0", &0),
            ("data_1", &0),
        ],
    );
    shard.insert_row(
        "game_gameobject_trap",
        &[
            ("entry", &TRAP_ENTRY),
            ("spell_id", &TRAP_EFFECT),
            ("cooldown_secs", &0),
        ],
    );
    for (spell_id, duration_ms) in [
        (PLACE_TRAP, TRAP_DURATION_MS),
        (SHORT_TRAP, SHORT_DURATION_MS),
    ] {
        insert_spell(
            shard,
            spell_id,
            &[("is_negative", &false), ("duration_ms", &duration_ms)],
            &[
                ("kind", &E_PLACE_TRAP),
                ("target", &T_SELF),
                ("p_0", &TRAP_ENTRY),
                ("p_0_kind", &P_GAMEOBJECT_ENTRY),
                ("radius_yd", &FRONT_YD),
            ],
        );
    }
    insert_spell(
        shard,
        TRAP_EFFECT,
        &[
            ("duration_ms", &15_000),
            (
                "cast_flags",
                &(CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_ALWAYS_HIT),
            ),
            ("family_name", &SPELL_FAMILY_HUNTER),
            ("family_flags", &FIRE_TRAP_EFFECTS),
        ],
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &TICK_DAMAGE),
            ("period_ms", &PERIOD_MS),
        ],
    );
}

// A zero range skips the range check, and without a speed a direct hit lands in its cast.
fn insert_spell(shard: &Standalone, spell_id: u32, spell: &[Field], effect: &[Field]) {
    let name = format!("Hunter trap fixture {spell_id}");
    let mut spell_row: Vec<Field> = vec![
        ("spell_id", &spell_id),
        ("name", &name),
        ("school_mask", &FIRE),
        ("range_yd", &0),
        ("is_negative", &true),
        ("gcd_ms", &0),
        ("cooldown_ms", &0),
        ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
    ];
    spell_row.retain(|(column, _)| !spell.iter().any(|(given, _)| given == column));
    spell_row.extend_from_slice(spell);
    shard.insert_row("game_spell", &spell_row);
    let effect_id = packed_spell_effect_id(spell_id, 0);
    let mut effect_row: Vec<Field> = vec![("id", &effect_id), ("spell_id", &spell_id)];
    effect_row.extend_from_slice(effect);
    shard.insert_row("game_spell_effect", &effect_row);
}

/// Gives the Character a Proc on trap activation that always adds a stack of TRAP_ACTIVATED.
fn insert_trap_activation_proc(shard: &Standalone) {
    insert_spell(
        shard,
        TRAP_ACTIVATION_PROC,
        &[
            ("is_negative", &false),
            ("duration_ms", &600_000),
            ("proc_flags", &ON_TRAP_ACTIVATION),
            ("proc_chance", &100u8),
        ],
        &[
            ("kind", &A_PROC_TRIGGER),
            ("target", &T_SELF),
            ("trigger_spell", &TRAP_ACTIVATED),
        ],
    );
    insert_spell(
        shard,
        TRAP_ACTIVATED,
        &[
            ("is_negative", &false),
            ("max_stacks", &10u8),
            ("duration_ms", &600_000),
        ],
        &[("kind", &A_INERT), ("target", &T_SELF)],
    );
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &TRAP_ACTIVATION_PROC.to_string(),
            &CHARACTER.to_string(),
        ],
    );
    assert_eq!(auras(shard, CHARACTER, TRAP_ACTIVATION_PROC).len(), 1);
}

fn insert_detect_traps(shard: &Standalone, spell_id: u32, spell: &[Field]) {
    let mut header: Vec<Field> = vec![("is_negative", &false)];
    header.extend_from_slice(spell);
    insert_spell(
        shard,
        spell_id,
        &header,
        &[
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_0", &DETECT_TRAP),
            ("p_0_kind", &P_FLAG),
            ("p_1", &AURA_MOD_INVISIBILITY_DETECTION),
        ],
    );
}

/// A new Character of `faction` at `at` beside the Character, registered as an AOI viewer.
fn character_at(shard: &Standalone, name: &str, faction: u32, at: (f32, f32)) -> u64 {
    shard.assert_call(
        "create_character",
        &[
            "1",
            &format!("\"{name}\""),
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
    let guid: u64 = number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))[0],
        "guid",
    );
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    let home = shard
        .query_rows(&format!(
            "SELECT map_id, instance_id FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = {}, instance_id = {}, faction_template = {faction}, \
         godmode = false WHERE guid = {guid}",
        home["map_id"], home["instance_id"]
    ));
    move_unit(shard, guid, at);
    shard.assert_call("debug_register_aoi_viewer", &[&guid.to_string()]);
    guid
}

fn sees(shard: &Standalone, viewer: u64, object: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT id FROM game_aoi_grant WHERE viewer_guid = {viewer} \
             AND layer = {GAME_OBJECT_LAYER} AND entity_guid = {object}"
        ))
        .is_empty()
}

fn trap_activations(shard: &Standalone) -> u32 {
    shard
        .query_rows(&format!(
            "SELECT stacks FROM game_aura WHERE target_guid = {CHARACTER} \
             AND spell_id = {TRAP_ACTIVATED}"
        ))
        .first()
        .map_or(0, |row| number(row, "stacks"))
}

fn place_trap(shard: &Standalone, spell_id: u32) {
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &spell_id.to_string(),
            &CHARACTER.to_string(),
        ],
    );
}

/// The guid and position of the Character's one placed trap.
fn placed_trap(shard: &Standalone) -> (u64, (f32, f32)) {
    let traps = shard.query_rows(&format!(
        "SELECT go_guid FROM game_hunter_trap WHERE owner_guid = {CHARACTER}"
    ));
    assert_eq!(traps.len(), 1, "the Character holds one trap: {traps:?}");
    let guid: u64 = number(&traps[0], "go_guid");
    let objects = shard.query_rows(&format!(
        "SELECT template_entry, x, y FROM game_gameobject WHERE guid = {guid}"
    ));
    assert_eq!(objects.len(), 1, "the trap shows its object");
    assert_eq!(number::<u32>(&objects[0], "template_entry"), TRAP_ENTRY);
    (guid, (number(&objects[0], "x"), number(&objects[0], "y")))
}

fn assert_trap_gone(shard: &Standalone) {
    assert!(
        shard
            .query_rows("SELECT id FROM game_hunter_trap")
            .is_empty(),
        "the trap ends"
    );
    assert!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_gameobject WHERE template_entry = {TRAP_ENTRY}"
            ))
            .is_empty(),
        "the trap's object goes with it"
    );
}

fn auras(shard: &Standalone, unit: u64, spell_id: u32) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT id FROM game_aura WHERE target_guid = {unit} AND spell_id = {spell_id}"
    ))
}

// The pass finds units by their packed cell, so a move must update it with the position.
fn move_unit(shard: &Standalone, guid: u64, (x, y): (f32, f32)) {
    let (grid_x, grid_y) = grid_cell(x, y);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {x}, y = {y}, grid_x = {grid_x}, grid_y = {grid_y}, \
         cell = {} WHERE guid = {guid}",
        grid_cell_id(grid_x, grid_y)
    ));
}

fn position(shard: &Standalone, guid: u64) -> (f32, f32, f32) {
    let row = shard
        .query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    (number(&row, "x"), number(&row, "y"), number(&row, "z"))
}

fn health(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "health",
    )
}
