//! What a Realm holds in a Module built for tests. No other build seeds an Account, a Character, a
//! creature or an object.

use crate::{
    game_account, game_character, game_creature_loot, game_creature_spawn, game_creature_template,
    game_creature_waypoint, game_gameobject_pool, game_gameobject_pool_member,
    game_gameobject_template, game_item_template, game_taxi_node, game_taxi_path,
    game_taxi_path_node, Account, Character, CreatureLoot, CreatureSpawn, CreatureTemplate,
    CreatureWaypoint, GameObject, GameObjectPool, GameObjectPoolMember, GameObjectTemplate,
    GameTaxiNode, GameTaxiPath, GameTaxiPathNode, ItemTemplate,
};
use lyracore_package_delta::fixture_ids::{
    BATTERED_BUCKLER, BATTERED_CHEST, DEMO_COPPER_VEIN, DEMO_PEACEBLOOM, DEMO_TEMPERED_BLADE,
    DEMO_TOUGH_JERKY, PROFESSION_TRAINER_ENTRY, RECRUITS_TUNIC, SUSPICIOUS_LEVER, TEST_WOLF_ENTRY,
};
use lyracore_package_delta::{packed_creature_spawn_guid, packed_gameobject_spawn_guid};
use lyracore_shared::constants::start_human_warrior as hw;
use spacetimedb::{ReducerContext, Table};

use super::fixtures::{
    profession_trainer_template, tempered_blade_template, test_wolf_template, tough_jerky_template,
};

/// Runs after `seed_curated_content`, which writes the starting spell kit the Tester learns.
pub(super) fn seed(ctx: &ReducerContext) {
    seed_tester(ctx);
    crate::creatures::seed_on_aggro_fixtures(ctx);
    seed_taxi_fixture(ctx);
    seed_demo_content(ctx);
}

fn seed_tester(ctx: &ReducerContext) {
    let account = ctx.db.game_account().insert(Account {
        id: 0,
        username: "TEST".to_string(),
        salt: vec![0u8; 32],
        verifier: vec![0u8; 32],
        identity: None,
        banned: false,
        alpha_test_tools: true,
        gm_level: 0,
    });

    let tester = ctx.db.game_character().insert(Character {
        guid: 1,
        account_id: account.id,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        name: "Tester".to_string(),
        race: hw::RACE,
        class: hw::CLASS,
        gender: 0,
        skin: 0,
        face: 0,
        hair_style: 0,
        hair_color: 0,
        facial_hair: 0,
        level: 1,
        xp: 0,
        next_level_xp: crate::xp::xp_to_next_level(1),
        map_id: hw::MAP_ID,
        zone_id: hw::ZONE_ID,
        x: hw::X,
        y: hw::Y,
        z: hw::Z,
        orientation: hw::ORIENTATION,
        first_login: true,
        online: false,
        money: 0,
        rested_xp: 0,
        last_logout_micros: 0,
        home_map: hw::MAP_ID,
        home_zone: hw::ZONE_ID,
        home_x: hw::X,
        home_y: hw::Y,
        home_z: hw::Z,
        played_total_secs: 0,
        session_start_micros: 0,
        health: 0,
        power: 0,
        respec_count: 0,
        last_respec_secs: 0,
        rename_required: false,
        home_area: 0,
        rested_fraction: 0.0,
        death_expire_micros: 0,
        pending_instance_id: 0,
        gm_level: 0,
        pending_ghost: false,
        resting: false,
        rested_since_micros: 0,
        pending_godmode: false,
        pending_run_speed_mult_bp: crate::character::RUN_SPEED_BP_1X,
        bank_bag_slots: 0,
        watched_faction_index: -1,
        rest_state: lyracore_shared::packing::REST_STATE_NORMAL,
        drunk_value: 0,
        hide_equipment_flags: 0,
        pvp_flagged: false,
        pvp_desired: false,
        form_power: 0,
        form_power_type: u8::MAX,
        // Tester is already staged for play, like sparse operator fixtures.
        hidden_energy: 100,
        level_played_start_secs: 0,
        saved_at_micros: crate::time::now(ctx).to_micros_since_unix_epoch() as u64,
    });
    crate::character::index_character_name(ctx, tester.guid, &tester.name);
    crate::spell::spellbook::grant_createinfo_spells(
        ctx,
        tester.guid,
        hw::RACE,
        hw::CLASS,
        crate::skill::SkillStart::Starting,
    );
    crate::action_bar::grant_createinfo_actions(ctx, tester.guid, hw::RACE, hw::CLASS);
}

fn seed_taxi_fixture(ctx: &ReducerContext) {
    use lyracore_shared::constants::taxi_fixture as taxi;

    let points = ctx.db.game_taxi_path_node();
    ctx.db.game_taxi_node().insert(GameTaxiNode {
        id: taxi::SOURCE_NODE_STORAGE_ID,
        client_node_id: taxi::SOURCE_CLIENT_NODE_ID,
        map_id: taxi::MAP_ID,
        x: taxi::SOURCE_X,
        y: taxi::SOURCE_Y,
        z: taxi::SOURCE_Z,
        name: taxi::SOURCE_NAME.to_string(),
        mount_display_horde: taxi::MOUNT_DISPLAY_HORDE,
        mount_display_alliance: taxi::MOUNT_DISPLAY_ALLIANCE,
        own_mount_horde: true,
        own_mount_alliance: true,
        in_taxi_network: true,
    });
    ctx.db.game_taxi_node().insert(GameTaxiNode {
        id: taxi::DESTINATION_NODE_STORAGE_ID,
        client_node_id: taxi::DESTINATION_CLIENT_NODE_ID,
        map_id: taxi::MAP_ID,
        x: taxi::DESTINATION_X,
        y: taxi::DESTINATION_Y,
        z: taxi::DESTINATION_Z,
        name: taxi::DESTINATION_NAME.to_string(),
        mount_display_horde: taxi::MOUNT_DISPLAY_HORDE,
        mount_display_alliance: taxi::MOUNT_DISPLAY_ALLIANCE,
        own_mount_horde: true,
        own_mount_alliance: true,
        in_taxi_network: true,
    });
    ctx.db.game_taxi_path().insert(GameTaxiPath {
        id: taxi::PATH_ID,
        source_node_id: taxi::SOURCE_NODE_STORAGE_ID,
        destination_node_id: taxi::DESTINATION_NODE_STORAGE_ID,
        fare: taxi::FARE,
    });
    for (id, node_index, x, y, z) in [
        (
            taxi::POINT_IDS[0],
            0,
            taxi::SOURCE_X,
            taxi::SOURCE_Y,
            taxi::SOURCE_Z,
        ),
        (
            taxi::POINT_IDS[1],
            1,
            taxi::MIDPOINT_X,
            taxi::MIDPOINT_Y,
            taxi::MIDPOINT_Z,
        ),
        (
            taxi::POINT_IDS[2],
            2,
            taxi::DESTINATION_X,
            taxi::DESTINATION_Y,
            taxi::DESTINATION_Z,
        ),
    ] {
        points.insert(GameTaxiPathNode {
            id,
            path_id: taxi::PATH_ID,
            node_index,
            map_id: taxi::MAP_ID,
            x,
            y,
            z,
            flags: 0,
            delay_ms: 0,
        });
    }

    let template = CreatureTemplate {
        subname: "Flight Master".to_string(),
        display_id: 3167,
        level: 30,
        health: 1500,
        faction_template: 35,
        npc_flags: lyracore_shared::constants::npc_flags::GOSSIP
            | lyracore_shared::constants::npc_flags::TAXI,
        creature_type: 7,
        scale: 1.0,
        base_attack_time_ms: 2000,
        ..CreatureTemplate::blank(taxi::FLIGHT_MASTER_ENTRY, "Test Flight Master")
    };
    let templates = ctx.db.game_creature_template();
    templates.insert(template);

    let spawns = ctx.db.game_creature_spawn();
    spawns.insert(CreatureSpawn::temporary(
        ctx,
        taxi::FLIGHT_MASTER_GUID,
        taxi::FLIGHT_MASTER_ENTRY,
        taxi::MAP_ID,
        0,
        [taxi::SOURCE_X, taxi::SOURCE_Y, taxi::SOURCE_Z, 0.0],
    ));
}

#[allow(clippy::too_many_lines)]
fn seed_demo_content(ctx: &ReducerContext) {
    const CHICKEN_ENTRY: u32 = 620;
    ctx.db.game_creature_template().insert(CreatureTemplate {
        display_id: 304,
        level: 1,
        health: 42,
        faction_template: 14,
        creature_type: 8,
        scale: 1.0,
        base_attack_time_ms: 1500,
        money_min: 5,
        money_max: 20,
        aggro_range: 8,
        ..CreatureTemplate::blank(CHICKEN_ENTRY, "Chicken")
    });

    let chicken_guid: u64 = packed_creature_spawn_guid(CHICKEN_ENTRY, 1);

    ctx.db.game_creature_spawn().insert(CreatureSpawn {
        guid: chicken_guid,
        entry: CHICKEN_ENTRY,
        map_id: hw::MAP_ID,
        x: hw::X + 15.0,
        y: hw::Y,
        z: hw::Z,
        orientation: 0.0,
        // The Shard Start places a creature whose spawn has no respawn time.
        respawn_at: crate::time::timer_never(ctx),
        despawn_at: crate::time::timer_never(ctx),
        respawn_secs: 60,
        movement_type: crate::creatures::MOVEMENT_RANDOM,
        ..crate::world_rows::defaulted(chicken_guid)
    });

    crate::creatures::patrol::forget_imported(ctx.timestamp);
    for (wx, wy) in [(hw::X + 15.0, hw::Y), (hw::X + 15.0, hw::Y + 8.0)] {
        ctx.db.game_creature_waypoint().insert(CreatureWaypoint {
            id: 0,
            creature_guid: chicken_guid,
            x: wx,
            y: wy,
            z: hw::Z,
            wait_ms: 0,
            orientation: 0.0,
            wander_yd: 0.0,
            script_id: 0,
            source_point: 0,
        });
    }

    ctx.db
        .game_item_template()
        .insert(tempered_blade_template(DEMO_TEMPERED_BLADE));

    ctx.db.game_item_template().insert(ItemTemplate {
        class: 4,
        subclass: 1,
        display_id: 1542,
        quality: 1,
        inventory_type: 5,
        item_level: 5,
        required_level: 1,
        max_durability: 40,
        buy_price: 200,
        sell_price: 40,
        max_stack: 1,
        bonding: crate::items::bonding::NONE,
        ..ItemTemplate::blank(RECRUITS_TUNIC, "Recruit's Tunic")
    });
    ctx.db
        .game_item_template()
        .insert(tough_jerky_template(DEMO_TOUGH_JERKY));

    ctx.db.game_creature_template().insert(test_wolf_template());
    let wolf_guid: u64 = packed_creature_spawn_guid(TEST_WOLF_ENTRY, 1);
    ctx.db.game_creature_spawn().insert(CreatureSpawn {
        guid: wolf_guid,
        entry: TEST_WOLF_ENTRY,
        map_id: hw::MAP_ID,
        x: hw::X + 10.0,
        y: hw::Y + 5.0,
        z: hw::Z,
        orientation: 0.0,
        respawn_at: crate::time::timer_never(ctx),
        despawn_at: crate::time::timer_never(ctx),
        respawn_secs: 60,
        movement_type: crate::creatures::MOVEMENT_RANDOM,
        ..crate::world_rows::defaulted(wolf_guid)
    });

    ctx.db
        .game_creature_template()
        .insert(profession_trainer_template());
    let trainer_guid: u64 = packed_creature_spawn_guid(PROFESSION_TRAINER_ENTRY, 1);
    ctx.db.game_creature_spawn().insert(CreatureSpawn {
        guid: trainer_guid,
        entry: PROFESSION_TRAINER_ENTRY,
        map_id: hw::MAP_ID,
        x: hw::X - 5.0,
        y: hw::Y + 5.0,
        z: hw::Z,
        orientation: 0.0,
        respawn_at: crate::time::timer_never(ctx),
        despawn_at: crate::time::timer_never(ctx),
        respawn_secs: 60,
        movement_type: crate::creatures::MOVEMENT_IDLE,
        ..crate::world_rows::defaulted(trainer_guid)
    });

    ctx.db.game_item_template().insert(ItemTemplate {
        class: 4,
        subclass: 6,
        display_id: 1542,
        quality: 1,
        inventory_type: 14,
        item_level: 5,
        required_level: 1,
        max_durability: 60,
        buy_price: 300,
        sell_price: 60,
        max_stack: 1,
        block_value: 25,
        bonding: crate::items::bonding::NONE,
        ..ItemTemplate::blank(BATTERED_BUCKLER, "Battered Buckler")
    });

    ctx.db.game_creature_loot().insert(CreatureLoot {
        id: 0,
        creature_entry: CHICKEN_ENTRY,
        item_entry: DEMO_TOUGH_JERKY,
        chance_bp: 10000,
        count: 1,
        group_id: 0,
        quest_only: false,
        min_count: 0,
        event_entry: 0,
        event_reversed: false,
        equal_chance: false,
        condition_id: 0,
    });
    ctx.db.game_creature_loot().insert(CreatureLoot {
        id: 0,
        creature_entry: CHICKEN_ENTRY,
        item_entry: RECRUITS_TUNIC,
        chance_bp: 5000,
        count: 1,
        group_id: 0,
        quest_only: false,
        min_count: 0,
        event_entry: 0,
        event_reversed: false,
        equal_chance: false,
        condition_id: 0,
    });
    ctx.db.game_creature_loot().insert(CreatureLoot {
        id: 0,
        creature_entry: CHICKEN_ENTRY,
        item_entry: 769,
        chance_bp: 10000,
        count: 1,
        group_id: 0,
        quest_only: false,
        min_count: 0,
        event_entry: 0,
        event_reversed: false,
        equal_chance: false,
        condition_id: 0,
    });

    ctx.db
        .game_gameobject_template()
        .insert(GameObjectTemplate {
            entry: BATTERED_CHEST,
            type_id: lyracore_shared::constants::go_type::CHEST,
            display_id: 259,
            name: "Battered Chest".to_string(),
            data0: DEMO_TOUGH_JERKY,
            data1: 0,
            gather_skill_line: 0,
            respawn_secs: 0,
            gather_gray: 0,
            lock_id: 0,
            size: 0.0,
            money_min: 0,
            money_max: 0,
            flags: 0,
            bound_min_x: 0.0,
            bound_min_y: 0.0,
            bound_min_z: 0.0,
            bound_max_x: 0.0,
            bound_max_y: 0.0,
            bound_max_z: 0.0,
        });
    GameObject {
        guid: packed_gameobject_spawn_guid(1),
        template_entry: BATTERED_CHEST,
        map_id: hw::MAP_ID,
        x: hw::X + 5.0,
        y: hw::Y,
        z: hw::Z,
        orientation: 0.0,
        state: 0,
        created_at: crate::time::now(ctx),
        respawn_at_micros: 0,
        instance_id: 0,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: 0.0,
        rotation_1: 0.0,
        rotation_2: 0.0,
        rotation_3: 0.0,
        animation_progress: 100,
        respawn_min_secs: 0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        despawned: false,
    }
    .insert(ctx);
    ctx.db
        .game_gameobject_template()
        .insert(GameObjectTemplate {
            entry: SUSPICIOUS_LEVER,
            type_id: lyracore_shared::constants::go_type::GOOBER,
            display_id: 259,
            name: "Suspicious Lever".to_string(),
            data0: 0,
            data1: 0,
            gather_skill_line: 0,
            respawn_secs: 0,
            gather_gray: 0,
            lock_id: 0,
            size: 0.0,
            money_min: 0,
            money_max: 0,
            flags: 0,
            bound_min_x: 0.0,
            bound_min_y: 0.0,
            bound_min_z: 0.0,
            bound_max_x: 0.0,
            bound_max_y: 0.0,
            bound_max_z: 0.0,
        });
    GameObject {
        guid: packed_gameobject_spawn_guid(2),
        template_entry: SUSPICIOUS_LEVER,
        map_id: hw::MAP_ID,
        x: hw::X + 8.0,
        y: hw::Y,
        z: hw::Z,
        orientation: 0.0,
        state: 0,
        created_at: crate::time::now(ctx),
        respawn_at_micros: 0,
        instance_id: 0,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: 0.0,
        rotation_1: 0.0,
        rotation_2: 0.0,
        rotation_3: 0.0,
        animation_progress: 100,
        respawn_min_secs: 0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        despawned: false,
    }
    .insert(ctx);

    ctx.db
        .game_gameobject_template()
        .insert(GameObjectTemplate {
            entry: DEMO_COPPER_VEIN,
            type_id: lyracore_shared::constants::go_type::GATHER,
            display_id: 259,
            name: "Copper Vein".to_string(),
            data0: 2770,
            data1: 1,
            gather_skill_line: crate::skill::skill_line::MINING,
            respawn_secs: 0,
            gather_gray: 0,
            lock_id: 0,
            size: 0.0,
            money_min: 0,
            money_max: 0,
            flags: 0,
            bound_min_x: 0.0,
            bound_min_y: 0.0,
            bound_min_z: 0.0,
            bound_max_x: 0.0,
            bound_max_y: 0.0,
            bound_max_z: 0.0,
        });
    GameObject {
        guid: packed_gameobject_spawn_guid(3),
        template_entry: DEMO_COPPER_VEIN,
        map_id: hw::MAP_ID,
        x: hw::X + 6.0,
        y: hw::Y,
        z: hw::Z,
        orientation: 0.0,
        state: 0,
        created_at: crate::time::now(ctx),
        respawn_at_micros: 0,
        instance_id: 0,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: 0.0,
        rotation_1: 0.0,
        rotation_2: 0.0,
        rotation_3: 0.0,
        animation_progress: 100,
        respawn_min_secs: 0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        despawned: false,
    }
    .insert(ctx);
    ctx.db
        .game_gameobject_template()
        .insert(GameObjectTemplate {
            entry: DEMO_PEACEBLOOM,
            type_id: lyracore_shared::constants::go_type::GATHER,
            display_id: 259,
            name: "Peacebloom".to_string(),
            data0: 2447,
            data1: 1,
            gather_skill_line: crate::skill::skill_line::HERBALISM,
            respawn_secs: 0,
            gather_gray: 0,
            lock_id: 0,
            size: 0.0,
            money_min: 0,
            money_max: 0,
            flags: 0,
            bound_min_x: 0.0,
            bound_min_y: 0.0,
            bound_min_z: 0.0,
            bound_max_x: 0.0,
            bound_max_y: 0.0,
            bound_max_z: 0.0,
        });
    GameObject {
        guid: packed_gameobject_spawn_guid(4),
        template_entry: DEMO_PEACEBLOOM,
        map_id: hw::MAP_ID,
        x: hw::X + 7.0,
        y: hw::Y,
        z: hw::Z,
        orientation: 0.0,
        state: 0,
        created_at: crate::time::now(ctx),
        respawn_at_micros: 0,
        instance_id: 0,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: 0.0,
        rotation_1: 0.0,
        rotation_2: 0.0,
        rotation_3: 0.0,
        animation_progress: 100,
        respawn_min_secs: 0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        despawned: false,
    }
    .insert(ctx);

    for (e, name, item, req) in [
        (1731u32, "Copper Vein", 2770u32, 1u32),
        (1732u32, "Tin Vein", 2771u32, 65u32),
    ] {
        if ctx.db.game_gameobject_template().entry().find(e).is_none() {
            ctx.db
                .game_gameobject_template()
                .insert(GameObjectTemplate {
                    entry: e,
                    type_id: lyracore_shared::constants::go_type::GATHER,
                    display_id: 259,
                    name: name.to_string(),
                    data0: item,
                    data1: req,
                    gather_skill_line: crate::skill::skill_line::MINING,
                    respawn_secs: 300,
                    gather_gray: 0,
                    lock_id: 0,
                    size: 0.0,
                    money_min: 0,
                    money_max: 0,
                    flags: 0,
                    bound_min_x: 0.0,
                    bound_min_y: 0.0,
                    bound_min_z: 0.0,
                    bound_max_x: 0.0,
                    bound_max_y: 0.0,
                    bound_max_z: 0.0,
                });
        }
    }
    const TIER_POOL_ID: u32 = 2;
    ctx.db.game_gameobject_pool().insert(GameObjectPool {
        pool_id: TIER_POOL_ID,
        max_active: 1,
        in_place: true,
    });
    for (entry, weight) in [(1731u32, 85u32), (1732u32, 15u32)] {
        ctx.db
            .game_gameobject_pool_member()
            .insert(GameObjectPoolMember {
                point_id: 0,
                pool_id: TIER_POOL_ID,
                template_entry: entry,
                map_id: hw::MAP_ID,
                x: -9620.11,
                y: -46.3336,
                z: 47.3641,
                orientation: 2.04204,
                weight,
                rotation_0: 0.0,
                rotation_1: 0.0,
                rotation_2: 0.0,
                rotation_3: 0.0,
                animation_progress: 100,
                respawn_min_secs: 0,
                respawn_max_secs: 0,
                spawn_flags: 0,
            });
    }
    crate::gameobject::arm_pool(ctx, TIER_POOL_ID);
}
