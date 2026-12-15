mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spatial::{grid_cell, grid_cell_id, GRID_CELL_SIZE, MAP_COORD_MAX};
use lyracore_shared::spell::taxonomy::{
    A_INERT, A_PERIODIC_DAMAGE, A_PROC_TRIGGER, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT,
    CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE, E_HEAL, T_AREA_ALLY, T_AREA_ENEMY,
    T_AREA_ENEMY_AT_CASTER, T_CONE_ENEMY, T_PARTY_AREA, T_SELF, T_TARGET_ENEMY,
};
use support::{
    event_rows, fence_subscription, leg, number, refused, subscribe_with_fence, Field, Standalone,
};

const CHARACTER: u64 = 1;
const WOLF_HEALTH: u32 = 100_000;
const AREA_BURST: u32 = 5_129_001;
const CAPPED_BURST: u32 = 5_129_002;
const CAPPED_TARGETS: u32 = 1;
const PARTY_HEAL: u32 = 5_129_003;
const FRIENDLY_HEAL: u32 = 5_129_004;
const CONE_BURST: u32 = 5_129_005;
const REAR_CONE_BURST: u32 = 5_129_006;
const CASTER_AREA_BURST: u32 = 5_129_007;
const SINGLE_BOLT: u32 = 5_129_008;
const AREA_SORE: u32 = 5_129_009;
// Tail Sweep 15847's spell_cone width: the 120 degrees behind the caster.
const REAR_CONE_DEGREES: i16 = -120;
// vmangos UnitDefines.h UNIT_FLAG_IMMUNE_TO_PLAYER.
const IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
// vmangos UnitDefines.h UNIT_FLAG_NOT_SELECTABLE.
const NOT_SELECTABLE: u32 = 0x0200_0000;
const SWIPE_LIKE: u32 = 5_129_010;
const MELEE_ABILITY_PROC: u32 = 5_129_011;
const MELEE_ABILITY_STACK: u32 = 5_129_012;
const HARMFUL_SPELL_PROC: u32 = 5_129_013;
const HARMFUL_SPELL_STACK: u32 = 5_129_014;
// vmangos PROC_FLAG_DEAL_MELEE_ABILITY and PROC_FLAG_DEAL_HARMFUL_SPELL.
const DEAL_MELEE_ABILITY: u32 = 0x10;
const DEAL_HARMFUL_SPELL: u32 = 0x1_0000;
const DAMAGE_CLASS_MELEE: u8 = 2;
// vmangos SPELL_ATTR_NO_ACTIVE_DEFENSE: the target cannot dodge, parry or block it.
const NO_ACTIVE_DEFENSE: u32 = 0x0020_0000;
const PARTY: u64 = 9_216;
const AREA_RADIUS_YD: f32 = 10.0;
// One wolf more than a cap of 20 units would hit.
const PULL_SIZE: usize = 21;
const CHARACTER_FACTION: u32 = 9_211;
const WOLF_FACTION: u32 = 9_212;
// Neutral to the Character; the last two are reputation factions.
const NEUTRAL_FACTION: u32 = 9_213;
const NEUTRAL_REPUTATION_FACTION: u32 = 9_214;
const HOSTILE_REPUTATION_FACTION: u32 = 9_215;
// A base standing at Hostile puts a Character at war with the faction.
const HOSTILE_STANDING: i32 = -6_000;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instant_area_spell_hits_a_neutral_beast_and_draws_it_into_combat() {
    let (shard, wolf) = stage("instant-area-neutral-beast");
    set_faction(&shard, wolf, NEUTRAL_FACTION);

    cast(&shard, AREA_BURST);

    assert!(health(&shard, wolf) < WOLF_HEALTH);
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_threat WHERE creature_guid = {wolf} \
                 AND source_guid = {CHARACTER}"
            ))
            .len(),
        1,
        "vmangos DoSpellHitOnUnit: a unit the spell harms attacks its caster"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instant_area_spell_spares_a_neutral_town_guard_and_hits_a_faction_at_war() {
    let (shard, guard) = stage("instant-area-reputation");
    let enemy = spawn_wolf(&shard, 2.0);
    set_faction(&shard, guard, NEUTRAL_REPUTATION_FACTION);
    set_faction(&shard, enemy, HOSTILE_REPUTATION_FACTION);

    cast(&shard, AREA_BURST);

    assert_eq!(
        health(&shard, guard),
        WOLF_HEALTH,
        "a town guard at Neutral is spared"
    );
    assert!(
        health(&shard, enemy) < WOLF_HEALTH,
        "a faction the Character is at war with is hit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instant_area_spell_spares_an_evading_creature() {
    let (shard, homing) = stage("instant-area-evade");
    let fighting = spawn_wolf(&shard, 2.0);
    shard.assert_call("debug_stage_creature_return", &[&homing.to_string()]);

    cast(&shard, AREA_BURST);

    assert_eq!(
        health(&shard, homing),
        WOLF_HEALTH,
        "vmangos AddUnitTarget: SPELL_MISS_EVADE"
    );
    assert!(health(&shard, fighting) < WOLF_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instant_area_spell_logs_the_damage_it_deals_each_unit() {
    let (shard, wolf) = stage("instant-area-damage-logs");
    let second = spawn_wolf(&shard, 2.0);
    let logs = subscribe_with_fence(
        &shard,
        &[&format!(
            "SELECT * FROM game_spell_cast_event_live WHERE caster_guid = {CHARACTER} \
             AND is_proc_log = true"
        )],
    );

    cast(&shard, AREA_BURST);
    fence_subscription(&shard, &logs);

    // The seeded trainer and flight master stand in the area too, neutral without faction rows.
    let mut logged: Vec<(u64, u32)> = event_rows(&logs, "game_spell_cast_event_live")
        .iter()
        .map(|row| (number(row, "target_guid"), number(row, "damage")))
        .filter(|&(guid, _)| guid == wolf || guid == second)
        .collect();
    logged.sort_unstable();
    let mut dealt = [wolf, second].map(|guid| (guid, WOLF_HEALTH - health(&shard, guid)));
    dealt.sort_unstable();
    assert_eq!(
        logged, dealt,
        "vmangos DoSpellHitOnUnit sends SMSG_SPELLNONMELEEDAMAGELOG for each unit the spell hits"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instant_area_spell_without_max_affected_targets_hits_every_unit_in_a_large_pull() {
    let (shard, wolf) = stage("instant-area-large-pull");
    let mut pull = vec![wolf];
    while pull.len() < PULL_SIZE {
        pull.push(spawn_wolf(&shard, 2.0));
    }

    cast(&shard, AREA_BURST);

    let spared: Vec<u64> = pull
        .into_iter()
        .filter(|&guid| health(&shard, guid) == WOLF_HEALTH)
        .collect();
    assert!(
        spared.is_empty(),
        "every wolf in the area is hit: {spared:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instant_area_spell_with_max_affected_targets_hits_only_that_many_and_keeps_its_target() {
    let (shard, wolf) = stage("instant-area-max-affected-targets");
    let target = spawn_wolf(&shard, 2.0);
    let third = spawn_wolf(&shard, 3.0);

    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &CAPPED_BURST.to_string(),
            &target.to_string(),
        ],
    );

    assert!(
        health(&shard, target) < WOLF_HEALTH,
        "the cast's target is kept"
    );
    assert_eq!(
        [wolf, third]
            .into_iter()
            .filter(|&guid| health(&shard, guid) < WOLF_HEALTH)
            .count(),
        0,
        "MaxAffectedTargets {CAPPED_TARGETS} leaves room for the target alone"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_melee_area_spell_raises_the_melee_ability_flag_on_its_first_unit_only() {
    let (shard, wolf) = stage("melee-area-first-unit");
    let second = spawn_wolf(&shard, 2.0);
    // The demo wolf shares their entry and can wander into the area.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {CHARACTER_FACTION} \
         WHERE guid != {wolf} AND guid != {second}"
    ));
    insert_burst(
        &shard,
        SWIPE_LIKE,
        T_AREA_ENEMY,
        &[
            ("school_mask", &0x01),
            ("damage_class", &DAMAGE_CLASS_MELEE),
            ("attributes", &NO_ACTIVE_DEFENSE),
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
        ],
    );
    insert_proc(
        &shard,
        MELEE_ABILITY_PROC,
        DEAL_MELEE_ABILITY,
        MELEE_ABILITY_STACK,
    );
    insert_proc(
        &shard,
        HARMFUL_SPELL_PROC,
        DEAL_HARMFUL_SPELL,
        HARMFUL_SPELL_STACK,
    );
    // A Proc fires only from a request after the one that applied it.
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);

    cast(&shard, SWIPE_LIKE);

    assert!(health(&shard, wolf) < WOLF_HEALTH && health(&shard, second) < WOLF_HEALTH);
    assert_eq!(
        stacks(&shard, MELEE_ABILITY_STACK),
        1,
        "vmangos DoAllEffectOnTarget: the melee ability flag on the first unit only"
    );
    assert_eq!(
        stacks(&shard, HARMFUL_SPELL_STACK),
        1,
        "the second unit gives its attacker a harmful spell hit instead"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn holy_nova_heals_the_party_once_with_zero_or_multiple_enemies() {
    let (shard, wolf) = stage("holy-nova");
    let member = provision_group_member(&shard);
    insert_burst(&shard, 15237, T_AREA_ENEMY, &[]);
    insert_heal(&shard, 23455, T_PARTY_AREA);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = {CAST_FLAG_CANNOT_CRIT} WHERE spell_id = 23455"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {CHARACTER_FACTION}"
    ));
    wound(&shard, member);
    wound(&shard, wolf);
    let before = health(&shard, member);

    cast(&shard, 15237);
    let healed = health(&shard, member) - before;
    assert!(healed > 0);
    assert_eq!(health(&shard, wolf), WOLF_HEALTH / 2);

    set_faction(&shard, wolf, WOLF_FACTION);
    let second = spawn_wolf(&shard, 2.0);
    shard.assert_call("debug_force_cast_at", &["1", "15237", &wolf.to_string()]);
    assert!(health(&shard, wolf) < WOLF_HEALTH / 2);
    assert!(health(&shard, second) < WOLF_HEALTH);
    assert_eq!(health(&shard, member), before + 2 * healed);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_party_area_spell_heals_the_casters_group_and_spares_every_other_unit() {
    let (shard, wolf) = stage("party-area-group");
    let member = provision_group_member(&shard);
    let friend = spawn_wolf(&shard, 2.0);
    set_faction(&shard, friend, CHARACTER_FACTION);
    set_faction(&shard, wolf, NEUTRAL_FACTION);
    for guid in [member, friend, wolf] {
        wound(&shard, guid);
    }
    let before = [member, friend, wolf].map(|guid| health(&shard, guid));

    cast(&shard, PARTY_HEAL);

    assert!(
        health(&shard, member) > before[0],
        "the Group member is healed"
    );
    assert_eq!(
        [health(&shard, friend), health(&shard, wolf)],
        [before[1], before[2]],
        "vmangos FillRaidOrPartyTargets: a unit outside the Group is spared"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_friendly_area_spell_heals_a_friendly_unit_and_spares_a_neutral_one() {
    let (shard, wolf) = stage("friendly-area-neutral");
    let friend = spawn_wolf(&shard, 2.0);
    set_faction(&shard, friend, CHARACTER_FACTION);
    set_faction(&shard, wolf, NEUTRAL_FACTION);
    wound(&shard, friend);
    wound(&shard, wolf);

    cast(&shard, FRIENDLY_HEAL);

    assert!(health(&shard, friend) > WOLF_HEALTH / 2);
    assert_eq!(
        health(&shard, wolf),
        WOLF_HEALTH / 2,
        "vmangos SPELL_TARGETS_FRIENDLY"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instant_area_spell_hits_a_walking_creature_where_its_leg_has_taken_it() {
    let (shard, near) = stage("instant-area-leg-position");
    let far = spawn_wolf(&shard, 2.0);
    let caster = shard
        .query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    let (x, y, z): (f32, f32, f32) = (
        number(&caster, "x"),
        number(&caster, "y"),
        number(&caster, "z"),
    );
    // Toward the centre of the caster's cell, so both stored positions stay in its cell.
    let (grid_x, _) = grid_cell(x, y);
    let toward_centre = (MAP_COORD_MAX - (grid_x as f32 + 0.5) * GRID_CELL_SIZE - x).signum();
    let along = |yards: f32| x + toward_centre * yards;
    stand(&shard, near, along(1.0), y, z);
    stand(&shard, far, along(12.0), y, z);
    // Halfway along each leg: the near wolf has walked 14 yd out, the far one back to the caster.
    walk_halfway(&shard, near, (along(29.0), y, z));
    walk_halfway(&shard, far, (along(-12.0), y, z));

    cast(&shard, AREA_BURST);

    assert_eq!(
        health(&shard, near),
        WOLF_HEALTH,
        "stored 1 yd from the caster, its leg has taken it 15 yd away, outside the 10 yd area"
    );
    assert!(
        health(&shard, far) < WOLF_HEALTH,
        "stored 12 yd from the caster, outside the area, its leg has brought it to the caster"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cone_hits_the_enemies_ahead_within_its_radius_and_spares_the_rest() {
    let (shard, ahead) = stage("cone-ahead");
    let [behind, aside, beyond] = [2.0, 2.0, 2.0].map(|offset| spawn_wolf(&shard, offset));
    let (x, y) = face_east(&shard);
    move_unit(&shard, ahead, (x + 4.0, y));
    move_unit(&shard, behind, (x - 4.0, y));
    // 45 degrees off the facing, outside the 60 degree cone of a spell without a spell_cone row.
    move_unit(&shard, aside, (x + 3.0, y + 3.0));
    move_unit(&shard, beyond, (x + AREA_RADIUS_YD + 4.0, y));

    cast(&shard, CONE_BURST);

    assert!(health(&shard, ahead) < WOLF_HEALTH, "vmangos PUSH_IN_CONE");
    assert_eq!(
        [behind, aside, beyond].map(|guid| health(&shard, guid)),
        [WOLF_HEALTH; 3],
        "a unit behind, beside or past the radius is spared"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creatures_cone_named_at_a_friendly_unselectable_unit_still_hits_the_enemies_in_it() {
    let (shard, breather) = stage("cone-named-friend");
    let named = spawn_wolf(&shard, 2.0);
    let (x, y) = face_east(&shard);
    move_unit(&shard, breather, (x - 4.0, y));
    move_unit(&shard, named, (x - 2.0, y + 0.5));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET orientation = 0.0 WHERE guid = {breather}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {NOT_SELECTABLE} WHERE guid = {named}"
    ));
    let before = health(&shard, CHARACTER);

    shard.assert_call(
        "debug_force_cast_at",
        &[
            &breather.to_string(),
            &CONE_BURST.to_string(),
            &named.to_string(),
        ],
    );

    assert!(
        health(&shard, CHARACTER) < before,
        "vmangos CheckCast judges the named unit of an explicit negative target only"
    );
    assert_eq!(health(&shard, named), WOLF_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cone_with_a_negative_spell_cone_width_hits_only_behind_the_caster() {
    let (shard, ahead) = stage("cone-behind");
    let behind = spawn_wolf(&shard, 2.0);
    let (x, y) = face_east(&shard);
    move_unit(&shard, ahead, (x + 4.0, y));
    move_unit(&shard, behind, (x - 4.0, y));

    cast(&shard, REAR_CONE_BURST);

    assert_eq!(health(&shard, ahead), WOLF_HEALTH);
    assert!(
        health(&shard, behind) < WOLF_HEALTH,
        "vmangos PUSH_IN_CONE: a negative angle is the cone behind"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_enemy_area_around_the_caster_hits_every_enemy_near_it_whatever_unit_the_cast_names() {
    let (shard, ahead) = stage("caster-area");
    let [behind, named] = [2.0, 2.0].map(|offset| spawn_wolf(&shard, offset));
    let (x, y) = face_east(&shard);
    move_unit(&shard, ahead, (x + 4.0, y));
    move_unit(&shard, behind, (x - 4.0, y));
    move_unit(&shard, named, (x + AREA_RADIUS_YD + 4.0, y));

    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &CASTER_AREA_BURST.to_string(),
            &named.to_string(),
        ],
    );

    assert!(health(&shard, ahead) < WOLF_HEALTH);
    assert!(health(&shard, behind) < WOLF_HEALTH);
    assert_eq!(
        health(&shard, named),
        WOLF_HEALTH,
        "vmangos PUSH_SELF_CENTER measures from the caster, not the named unit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instant_area_spell_spares_a_unit_behind_a_wall() {
    let (shard, sheltered) = stage("instant-area-wall");
    let exposed = spawn_wolf(&shard, 2.0);
    let (x, y) = face_east(&shard);
    move_unit(&shard, sheltered, (x + 6.0, y));
    move_unit(&shard, exposed, (x - 4.0, y));
    shard.assert_call("debug_raise_wall", &[&CHARACTER.to_string(), "3.0"]);

    cast(&shard, AREA_BURST);

    assert_eq!(
        health(&shard, sheltered),
        WOLF_HEALTH,
        "vmangos SpellNotifierCreatureAndPlayer: IsWithinLOSInMap"
    );
    assert!(health(&shard, exposed) < WOLF_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instant_area_spell_spares_a_character_in_godmode() {
    let (shard, wolf) = stage("instant-area-godmode");
    // Keep godmode on for both casts. The GM flag controls hostile area targeting.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = true, player_flags = {} WHERE guid = {CHARACTER}",
        lyracore_shared::constants::player_flags::GM
    ));
    let cast_by_wolf = || {
        shard.assert_call(
            "debug_force_cast_at",
            &[&wolf.to_string(), &AREA_SORE.to_string(), &wolf.to_string()],
        );
    };

    cast_by_wolf();
    assert_eq!(
        sores(&shard, CHARACTER),
        0,
        "vmangos IsTargetableBy refuses a harmful spell on a game master"
    );

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 0 WHERE guid = {CHARACTER}"
    ));
    cast_by_wolf();
    assert_eq!(sores(&shard, CHARACTER), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_single_target_spell_is_refused_on_a_creature_immune_to_players_that_an_area_spares() {
    let (shard, wolf) = stage("single-target-immune-to-players");
    let immune = spawn_wolf(&shard, 2.0);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {IMMUNE_TO_PLAYER} WHERE guid = {immune}"
    ));

    refused(
        &shard,
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &SINGLE_BOLT.to_string(),
            &immune.to_string(),
        ],
        "targets enemies",
    );
    cast(&shard, AREA_BURST);

    assert_eq!(
        health(&shard, immune),
        WOLF_HEALTH,
        "vmangos CheckCast: IsValidAttackTarget fails with SPELL_FAILED_BAD_TARGETS"
    );
    let after_area = health(&shard, wolf);
    assert!(after_area < WOLF_HEALTH);
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &SINGLE_BOLT.to_string(),
            &wolf.to_string(),
        ],
    );
    assert!(health(&shard, wolf) < after_area);
}

/// Faces the Character along +X and returns where it stands.
fn face_east(shard: &Standalone) -> (f32, f32) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET orientation = 0.0 WHERE guid = {CHARACTER}"
    ));
    let row = shard
        .query_rows(&format!(
            "SELECT x, y FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    (number(&row, "x"), number(&row, "y"))
}

// The area finds units by their packed cell, so a move must update it with the position.
fn move_unit(shard: &Standalone, guid: u64, (x, y): (f32, f32)) {
    let (grid_x, grid_y) = grid_cell(x, y);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {x}, y = {y}, grid_x = {grid_x}, grid_y = {grid_y}, \
         cell = {} WHERE guid = {guid}",
        grid_cell_id(grid_x, grid_y)
    ));
}

fn sores(shard: &Standalone, guid: u64) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = {AREA_SORE}"
        ))
        .len()
}

fn stand(shard: &Standalone, guid: u64, x: f32, y: f32, z: f32) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {x}, y = {y}, z = {z} WHERE guid = {guid}"
    ));
}

/// Sends the wolf on a 100 s leg to the given point that started 50 s ago, so it is halfway there.
fn walk_halfway(shard: &Standalone, guid: u64, (x, y, z): (f32, f32, f32)) {
    shard.assert_call(
        "debug_encounter_move",
        &[
            &guid.to_string(),
            &x.to_string(),
            &y.to_string(),
            &z.to_string(),
            "false",
        ],
    );
    let started: u64 = number(&leg(shard, &guid.to_string()), "start_micros");
    let started = started - 50_000_000;
    shard.assert_sql(&format!(
        "UPDATE game_creature_spline SET start_micros = {started}, dur_ms = 100000 WHERE guid = {guid}"
    ));
}

fn stage(name: &str) -> (Standalone, u64) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60 WHERE guid = {CHARACTER}"
    ));
    factions(&shard);
    set_faction(&shard, CHARACTER, CHARACTER_FACTION);
    let wolf = spawn_wolf(&shard, 1.0);
    insert_burst(&shard, AREA_BURST, T_AREA_ENEMY, &[]);
    insert_burst(
        &shard,
        CAPPED_BURST,
        T_AREA_ENEMY,
        &[("max_affected_targets", &CAPPED_TARGETS)],
    );
    insert_burst(&shard, CONE_BURST, T_CONE_ENEMY, &[]);
    insert_burst(&shard, REAR_CONE_BURST, T_CONE_ENEMY, &[]);
    shard.insert_row(
        "game_spell_cone",
        &[
            ("spell_id", &REAR_CONE_BURST),
            ("cone_degrees", &REAR_CONE_DEGREES),
            ("turn_degrees", &0_i16),
        ],
    );
    insert_burst(&shard, CASTER_AREA_BURST, T_AREA_ENEMY_AT_CASTER, &[]);
    insert_burst(&shard, SINGLE_BOLT, T_TARGET_ENEMY, &[]);
    insert_sore(&shard);
    insert_heal(&shard, PARTY_HEAL, T_PARTY_AREA);
    insert_heal(&shard, FRIENDLY_HEAL, T_AREA_ALLY);
    (shard, wolf)
}

// A second Character of the fixture Account beside the caster, in one Group with it.
fn provision_group_member(shard: &Standalone) -> u64 {
    shard.assert_call(
        "create_character",
        &["1", "\"Member\"", "1", "1", "0", "0", "0", "0", "0", "0"],
    );
    let member: u64 = number(
        &shard.query_rows("SELECT guid FROM game_character WHERE name = 'Member'")[0],
        "guid",
    );
    let caster = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = {}, x = {}, y = {}, z = {} WHERE guid = {member}",
        caster["map_id"],
        number::<f32>(&caster, "x") + 1.0,
        caster["y"],
        caster["z"]
    ));
    shard.assert_call("debug_spawn_player_entity", &[&member.to_string()]);
    set_faction(shard, member, CHARACTER_FACTION);
    shard.insert_row(
        "game_group",
        &[("group_id", &PARTY), ("leader_guid", &CHARACTER)],
    );
    let no_identity = format!("0x{}", "00".repeat(32));
    for (id, guid) in [(9_216_001u64, CHARACTER), (9_216_002, member)] {
        shard.insert_row(
            "game_group_member",
            &[
                ("id", &id),
                ("group_id", &PARTY),
                ("character_guid", &guid),
                ("owner_identity", &no_identity),
            ],
        );
    }
    member
}

fn wound(shard: &Standalone, guid: u64) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {}, max_health = {WOLF_HEALTH} WHERE guid = {guid}",
        WOLF_HEALTH / 2
    ));
}

fn insert_heal(shard: &Standalone, spell_id: u32, target: u8) {
    let name = format!("Area heal fixture {spell_id}");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &name),
            ("school_mask", &0x02),
            ("range_yd", &0),
            ("is_negative", &false),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 0)),
            ("spell_id", &spell_id),
            ("kind", &E_HEAL),
            ("target", &target),
            ("base_points", &10),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
}

// The bare Standalone has no faction rows; the wolves are the Character's enemies.
fn factions(shard: &Standalone) {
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
    for id in [
        NEUTRAL_FACTION,
        NEUTRAL_REPUTATION_FACTION,
        HOSTILE_REPUTATION_FACTION,
    ] {
        shard.insert_row(
            "game_faction_template",
            &[
                ("id", &id),
                ("faction", &id),
                ("faction_group", &4),
                ("friend_group", &0),
                ("enemy_group", &0),
            ],
        );
    }
    for (faction_id, reputation_index, base_standing) in [
        (NEUTRAL_REPUTATION_FACTION, 40, 0),
        (HOSTILE_REPUTATION_FACTION, 41, HOSTILE_STANDING),
    ] {
        shard.insert_row(
            "game_faction",
            &[
                ("faction_id", &faction_id),
                ("reputation_index", &reputation_index),
                ("base_standing", &base_standing),
            ],
        );
    }
}

fn set_faction(shard: &Standalone, guid: u64, faction: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
    ));
}

/// A hostile wolf `offset` yards ahead of the Character, well inside the area.
fn spawn_wolf(shard: &Standalone, offset: f32) -> u64 {
    let wolves = |shard: &Standalone| -> Vec<u64> {
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
            ))
            .iter()
            .map(|row| number(row, "guid"))
            .collect()
    };
    let before = wolves(shard);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[
            &CHARACTER.to_string(),
            &TEST_WOLF_ENTRY.to_string(),
            &offset.to_string(),
        ],
    );
    let wolf = wolves(shard)
        .into_iter()
        .find(|guid| !before.contains(guid))
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, level = 60, \
         health = {WOLF_HEALTH}, max_health = {WOLF_HEALTH} WHERE guid = {wolf}"
    ));
    set_faction(shard, wolf, WOLF_FACTION);
    wolf
}

// No range check and no speed, so no flight; CAST_FLAG_IGNORE_RESISTANCES never misses.
fn insert_burst(shard: &Standalone, spell_id: u32, target: u8, extra: &[Field]) {
    let name = format!("Instant area fixture {spell_id}");
    let mut spell_row: Vec<Field> = vec![
        ("spell_id", &spell_id),
        ("name", &name),
        ("school_mask", &0x04),
        ("range_yd", &0),
        ("is_negative", &true),
        ("gcd_ms", &0),
        ("cooldown_ms", &0),
        ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
    ];
    spell_row.retain(|(column, _)| !extra.iter().any(|(given, _)| given == column));
    spell_row.extend_from_slice(extra);
    shard.insert_row("game_spell", &spell_row);
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 0)),
            ("spell_id", &spell_id),
            ("kind", &E_DAMAGE),
            ("target", &target),
            ("base_points", &10),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
}

// An instant area Aura that lasts a minute, so its row stays to be counted.
fn insert_sore(shard: &Standalone) {
    let name = format!("Instant area Aura fixture {AREA_SORE}");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &AREA_SORE),
            ("name", &name),
            ("school_mask", &0x20),
            ("range_yd", &0),
            ("is_negative", &true),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
            ("duration_ms", &60_000),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(AREA_SORE, 0)),
            ("spell_id", &AREA_SORE),
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_AREA_ENEMY),
            ("base_points", &1),
            ("period_ms", &3_000),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
}

/// The Character holds a Proc on `proc_flags` that always adds a stack of `stack_spell` to it.
fn insert_proc(shard: &Standalone, spell_id: u32, proc_flags: u32, stack_spell: u32) {
    insert_buff(
        shard,
        spell_id,
        &[("proc_flags", &proc_flags), ("proc_chance", &100u8)],
    );
    insert_buff(shard, stack_spell, &[("max_stacks", &10u8)]);
    for (id, kind, trigger_spell) in [
        (spell_id, A_PROC_TRIGGER, stack_spell),
        (stack_spell, A_INERT, 0),
    ] {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &kind),
                ("target", &T_SELF),
                ("trigger_spell", &trigger_spell),
            ],
        );
    }
    cast(shard, spell_id);
    assert_eq!(stacks(shard, spell_id), 1, "the Proc must land");
}

fn insert_buff(shard: &Standalone, spell_id: u32, extra: &[Field]) {
    let name = format!("Melee area proc fixture {spell_id}");
    let mut spell_row: Vec<Field> = vec![
        ("spell_id", &spell_id),
        ("name", &name),
        ("is_negative", &false),
        ("duration_ms", &600_000),
        ("gcd_ms", &0),
        ("cooldown_ms", &0),
    ];
    spell_row.extend_from_slice(extra);
    shard.insert_row("game_spell", &spell_row);
}

fn stacks(shard: &Standalone, spell_id: u32) -> u32 {
    shard
        .query_rows(&format!(
            "SELECT stacks FROM game_aura WHERE target_guid = {CHARACTER} \
             AND spell_id = {spell_id}"
        ))
        .first()
        .map_or(0, |row| number(row, "stacks"))
}

fn cast(shard: &Standalone, spell_id: u32) {
    shard.assert_call(
        "debug_force_cast",
        &[&CHARACTER.to_string(), &spell_id.to_string()],
    );
}

fn health(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard
            .query_rows(&format!(
                "SELECT health FROM game_world_entity WHERE guid = {guid}"
            ))
            .remove(0),
        "health",
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn direct_harm_preserves_unaffiliated_targets_and_creature_initiative() {
    let (shard, wolf) = stage("direct-neutral-initiative");
    set_faction(&shard, wolf, NEUTRAL_FACTION);
    let guard = spawn_wolf(&shard, 2.0);
    set_faction(&shard, guard, NEUTRAL_REPUTATION_FACTION);
    let flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES;
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = {flags} WHERE spell_id = {SINGLE_BOLT}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 1000, max_health = 1000 WHERE guid = {CHARACTER}"
    ));
    for (caster, target) in [(CHARACTER, wolf), (guard, CHARACTER)] {
        let before = health(&shard, target);
        shard.assert_call(
            "debug_force_cast_at",
            &[
                &caster.to_string(),
                &SINGLE_BOLT.to_string(),
                &target.to_string(),
            ],
        );
        assert!(health(&shard, target) < before);
    }
}
