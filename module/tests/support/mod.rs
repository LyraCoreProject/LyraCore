#![allow(dead_code)]

mod character;

pub use character::{create_warrior, enter_test_character, provision_test_account};

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spatial::{grid_cell, GRID_CELL_SIZE, MAP_COORD_MAX};
use lyracore_shared::spell::taxonomy::{A_FLAG, T_SELF};
pub use lyracore_test_support::*;
use serde_json::json;
use wire_client::decode;
use wow_world_messages::vanilla::{ClientMessage, CMSG_AUTH_SESSION};

/// Report a fall from above the Character's current position, then land back there.
pub fn fall(shard: &Standalone, guid: u64, height: f32, duration: u32, time: u32) {
    use lyracore_shared::movement_flags::FALLING_FAR;
    use lyracore_shared::opcodes::movement::{MSG_MOVE_FALL_LAND, MSG_MOVE_HEARTBEAT};

    let rows = shard.query_rows(&format!(
        "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
    ));
    let [x, y, z] = ["x", "y", "z"].map(|axis| number::<f32>(&rows[0], axis));
    for (opcode, flags, altitude, timestamp, elapsed) in [
        (MSG_MOVE_HEARTBEAT, FALLING_FAR, z + height, time - 1, 0),
        (MSG_MOVE_FALL_LAND, 0, z, time, duration),
    ] {
        let mut body = flags.to_le_bytes().to_vec();
        body.resize(24, 0);
        body.extend_from_slice(&elapsed.to_le_bytes());
        shard.assert_call(
            "gw_movement_update",
            &[
                &actor(guid),
                &opcode.to_string(),
                &json!(body).to_string(),
                &x.to_string(),
                &y.to_string(),
                &altitude.to_string(),
                "1.0",
                &timestamp.to_string(),
            ],
        );
    }
}

/// Skip the trade delay without advancing unrelated timers in inventory and cast fixtures.
pub fn expire_trade_delay(shard: &Standalone) {
    shard.assert_sql(
        "UPDATE game_trade_session SET initiator_accept_after = 0, target_accept_after = 0",
    );
}

pub const LEG_YD: f32 = 20.0;

/// The SATS JSON identity of `database`; `st_module` stores it as a u256 that SQL prints in decimal.
pub fn database_identity(shard: &Standalone, database: &str) -> String {
    let decimal = &shard.query_database_rows(database, "SELECT database_identity FROM st_module")
        [0]["database_identity"];
    let mut limbs = [0u64; 4];
    for digit in decimal.bytes() {
        let mut carry = u128::from(digit - b'0');
        for limb in limbs.iter_mut().rev() {
            let wide = u128::from(*limb) * 10 + carry;
            *limb = wide as u64;
            carry = wide >> 64;
        }
    }
    let hex: String = limbs.iter().map(|limb| format!("{limb:016x}")).collect();
    format!(r#"{{"__identity__":"0x{hex}"}}"#)
}

// SHA-1 for CONFORMANCE, client seed 0, server seed 42 and key [0x5a; 40].
pub const CONFORMANCE_PROOF: [u8; 20] = [
    0, 219, 190, 39, 108, 63, 12, 6, 223, 186, 9, 97, 43, 173, 114, 133, 133, 42, 164, 178,
];
const CMSG_AUTH_SESSION_OPCODE: u32 = 0x1ed;
pub fn provision_conformance_account(shard: &Standalone, database: &str) -> String {
    provision_test_account(shard, database, "CONFORMANCE")
}

pub fn establish_conformance_session(shard: &Standalone, account: &str) {
    shard.assert_call(
        "establish_session",
        &[
            account,
            &serde_json::to_string(&vec![0x5au8; 40]).unwrap(),
            r#"{"__identity__":"0x1234"}"#,
        ],
    );
}

/// Authenticates a new world connection for the CONFORMANCE Account on the Realm Shard.
pub fn authenticate_conformance_account(shard: &Standalone, account: &str) -> ReducerConnection {
    establish_conformance_session(shard, account);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    let mut frame = Vec::new();
    CMSG_AUTH_SESSION {
        build: 5875,
        server_id: 0,
        username: "CONFORMANCE".into(),
        client_seed: 0,
        client_proof: CONFORMANCE_PROOF,
        addon_info: vec![],
    }
    .write_unencrypted_client(&mut std::io::Cursor::new(&mut frame))
    .unwrap();
    wire.call(
        "native_world_receive",
        json!([CMSG_AUTH_SESSION_OPCODE, &frame[6..]]),
    )
    .unwrap();
    wire
}

pub type Row = BTreeMap<String, String>;

/// A world creature spawn as the base import loads it, with its runtime columns zero.
pub fn world_spawn(
    guid: u64,
    entry: u32,
    map_id: u32,
    [x, y, z]: [f32; 3],
    movement_type: u8,
    respawn_secs: u32,
) -> lyracore_module::CreatureSpawn {
    lyracore_module::CreatureSpawn {
        guid,
        entry,
        map_id,
        x,
        y,
        z,
        orientation: 0.0,
        respawn_at: spacetimedb::Timestamp::UNIX_EPOCH,
        despawn_at: spacetimedb::Timestamp::UNIX_EPOCH,
        movement_type,
        respawn_secs,
        life_seq: 0,
        source_guid: 0,
        instance_id: 0,
        wander_distance: 0.0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        health_percent: 100,
        mana_percent: 100,
        stand_state: 0,
        sheath_state: 1,
        emote_state: 0,
        mount_display_id: -1,
        aura_1: 0,
        aura_2: 0,
        aura_3: 0,
        aura_4: 0,
        visibility_mod: 0.0,
        has_addon: false,
    }
}

/// A world gameobject placement as the base import loads it, with its runtime columns zero.
pub fn world_placement(
    guid: u64,
    template_entry: u32,
    map_id: u32,
    [x, y, z]: [f32; 3],
    state: u8,
) -> lyracore_module::GameObject {
    lyracore_module::GameObject {
        guid,
        template_entry,
        map_id,
        x,
        y,
        z,
        orientation: 0.0,
        state,
        created_at: spacetimedb::Timestamp::UNIX_EPOCH,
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
}

pub fn load_spawns(shard: &Standalone, mode: &str, spawns: &[lyracore_module::CreatureSpawn]) {
    let rows = spacetimedb::sats::bsatn::to_vec(spawns).unwrap();
    shard.assert_load_rows("creatures", "game_creature_spawn", mode, &rows);
}

pub fn load_placements(shard: &Standalone, mode: &str, placements: &[lyracore_module::GameObject]) {
    let rows = spacetimedb::sats::bsatn::to_vec(placements).unwrap();
    shard.assert_load_rows("gameobjects", "game_gameobject", mode, &rows);
}

/// A flat terrain cell without liquid, as `debug_put_terrain_cells` takes it.
pub fn flat_terrain_cell(cell_x: u16, cell_y: u16, height: f32, area_id: u32) -> serde_json::Value {
    json!({
        "cell_x": cell_x,
        "cell_y": cell_y,
        "heights": vec![height; 145],
        "liquid_level": 0.0,
        "has_liquid": false,
        "area_id": area_id,
        "deep_water_tiles": 0,
    })
}

/// A flat terrain cell staged through the real import reducers.
pub struct TerrainCellRow {
    pub map_id: u32,
    pub cell_x: u16,
    pub cell_y: u16,
    pub height: f32,
    pub area_id: u32,
}

impl TerrainCellRow {
    /// The BSATN of its `game_terrain_cell` row, in the declared column order.
    fn bsatn(&self, generation_id: u64) -> Vec<u8> {
        let key = lyracore_shared::terrain::cell_key(self.map_id, self.cell_x, self.cell_y);
        let mut row = Vec::new();
        row.extend(generation_id.to_le_bytes());
        row.extend(key.to_le_bytes());
        row.extend(145u32.to_le_bytes());
        for _ in 0..145 {
            row.extend(self.height.to_le_bytes());
        }
        row.extend(0.0f32.to_le_bytes());
        row.push(0);
        row.extend(self.area_id.to_le_bytes());
        row.extend(0u64.to_le_bytes());
        row.push(1); // liquid_samples = None for a scalar surface
        row.extend(0u64.to_le_bytes()); // magma
        row
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A navigation cell staged through the real import reducers: all walkable or all blocked, with
/// no obstruction grid.
pub struct NavigationCellRow {
    pub map_id: u32,
    pub cell_x: u16,
    pub cell_y: u16,
    pub base_z: f32,
    pub walkable: bool,
}

impl NavigationCellRow {
    /// The BSATN of its `game_navigation_cell` row, in the declared column order.
    fn bsatn(&self, generation_id: u64) -> Vec<u8> {
        let key = lyracore_shared::terrain::cell_key(self.map_id, self.cell_x, self.cell_y);
        let mut row = Vec::new();
        row.extend(generation_id.to_le_bytes());
        row.extend(key.to_le_bytes());
        row.extend(self.base_z.to_le_bytes());
        let walk_bytes = lyracore_shared::nav::WALK_BYTES;
        row.extend((walk_bytes as u32).to_le_bytes());
        row.extend(std::iter::repeat_n(
            if self.walkable { 0xff } else { 0 },
            walk_bytes,
        ));
        row.extend(0u32.to_le_bytes());
        row.push(1); // None, no Detour mesh
        row
    }
}

/// The `kind` codes `stage_geometry_generation` takes.
pub const TERRAIN: u8 = 0;
pub const NAVIGATION: u8 = 1;

pub fn stage_geometry_generation(
    shard: &Standalone,
    generation_id: u64,
    kind: u8,
    map_id: u32,
    expected_cells: u32,
) {
    shard.assert_call(
        "stage_geometry_generation",
        &[
            &generation_id.to_string(),
            &kind.to_string(),
            &map_id.to_string(),
            &expected_cells.to_string(),
            &json!(hex(&[generation_id as u8; 32])).to_string(),
            "\"test\"",
        ],
    );
}

pub fn append_terrain_cells(shard: &Standalone, generation_id: u64, cells: &[TerrainCellRow]) {
    let mut rows = (cells.len() as u32).to_le_bytes().to_vec();
    for cell in cells {
        rows.extend(cell.bsatn(generation_id));
    }
    shard.assert_call(
        "append_terrain_cells",
        &[&generation_id.to_string(), &json!(hex(&rows)).to_string()],
    );
}

pub fn append_navigation_cells(
    shard: &Standalone,
    generation_id: u64,
    cells: &[NavigationCellRow],
) {
    let mut rows = (cells.len() as u32).to_le_bytes().to_vec();
    for cell in cells {
        rows.extend(cell.bsatn(generation_id));
    }
    shard.assert_call(
        "append_navigation_cells",
        &[&generation_id.to_string(), &json!(hex(&rows)).to_string()],
    );
}

/// Stages, fills and activates navigation generation `generation_id` of the cells' one map.
pub fn import_navigation_generation(
    shard: &Standalone,
    generation_id: u64,
    cells: &[NavigationCellRow],
) {
    let map_id = cells[0].map_id;
    stage_geometry_generation(shard, generation_id, NAVIGATION, map_id, cells.len() as u32);
    append_navigation_cells(shard, generation_id, cells);
    shard.assert_call(
        "activate_geometry_generation",
        &[&generation_id.to_string()],
    );
}

/// Activate one encoded collision cell through the import reducers.
pub fn import_vmap_cell(
    shard: &Standalone,
    id: u64,
    map_id: u32,
    (cell_x, cell_y): (u16, u16),
    blob: &[u8],
) {
    let key = lyracore_shared::terrain::cell_key(map_id, cell_x, cell_y);
    let mut digest = blake3::Hasher::new();
    digest.update(b"lyracore-vmap-manifest-v1");
    digest.update(&key.to_le_bytes());
    digest.update(&0u32.to_le_bytes());
    digest.update(&(blob.len() as u32).to_le_bytes());
    digest.update(blob);
    let vmap = id.to_string();
    shard.assert_call(
        "stage_vmap_generation",
        &[
            &vmap,
            &map_id.to_string(),
            "1",
            &blob.len().to_string(),
            &json!(digest.finalize().to_hex().to_string()).to_string(),
            "\"fixture-client\"",
            &json!(format!("fixture-cell-{id}")).to_string(),
        ],
    );
    let hex = hex(blob);
    let packed = format!("0,{map_id},{cell_x},{cell_y},{hex}");
    shard.assert_call(
        "append_vmap_generation_chunks",
        &[&vmap, &json!(packed).to_string()],
    );
    shard.assert_call("verify_vmap_generation", &[&vmap]);
    shard.assert_call("activate_vmap_generation", &[&vmap]);
}

/// Stages, fills and activates terrain generation `generation_id` of the cells' one map.
pub fn import_terrain_generation(shard: &Standalone, generation_id: u64, cells: &[TerrainCellRow]) {
    let map_id = cells[0].map_id;
    stage_geometry_generation(shard, generation_id, TERRAIN, map_id, cells.len() as u32);
    append_terrain_cells(shard, generation_id, cells);
    shard.assert_call(
        "activate_geometry_generation",
        &[&generation_id.to_string()],
    );
}

/// Writes `cells` into the fixture terrain of `map_id`.
pub fn put_terrain_cells(shard: &Standalone, map_id: u32, cells: &[serde_json::Value]) {
    put_database_terrain_cells(shard, shard.shard_name(), map_id, cells);
}

fn put_database_terrain_cells(
    shard: &Standalone,
    database: &str,
    map_id: u32,
    cells: &[serde_json::Value],
) {
    shard.assert_call_database(
        database,
        "debug_put_terrain_cells",
        &[
            &map_id.to_string(),
            &serde_json::Value::from(cells.to_vec()).to_string(),
        ],
    );
}

const SUBSCRIPTION_MARKER: u64 = 509_9999;

pub fn subscribe_with_fence(shard: &Standalone, queries: &[&str]) -> TableSubscription {
    shard.assert_sql(&format!(
        "DELETE FROM game_package_config WHERE id = {SUBSCRIPTION_MARKER}"
    ));
    shard.insert_row(
        "game_package_config",
        &[
            ("id", &SUBSCRIPTION_MARKER),
            ("package_name", &"fixture.subscription"),
            ("key", &"transaction"),
            ("value", &"initial"),
        ],
    );
    let marker_query =
        format!("SELECT * FROM game_package_config WHERE id = {SUBSCRIPTION_MARKER}");
    let mut queries = queries.to_vec();
    queries.push(&marker_query);
    shard.subscribe(&queries)
}

// A marker on the same stream proves all earlier committed updates reached the recorder.
pub fn fence_subscription(shard: &Standalone, subscription: &TableSubscription) {
    static NEXT_MARKER: AtomicU64 = AtomicU64::new(1);
    let marker = NEXT_MARKER.fetch_add(1, Ordering::Relaxed).to_string();
    shard.assert_sql(&format!(
        "UPDATE game_package_config SET value = '{marker}' WHERE id = {SUBSCRIPTION_MARKER}"
    ));
    assert!(
        poll_until(POLL_TIMEOUT, || {
            subscription
                .inserts("game_package_config")
                .iter()
                .any(|row| row["id"] == SUBSCRIPTION_MARKER && row["value"] == marker)
        }),
        "the subscription did not receive transaction marker {marker}"
    );
}

pub fn event_rows(subscription: &TableSubscription, table: &str) -> Vec<Row> {
    subscription
        .inserts(table)
        .into_iter()
        .map(|row| {
            row.as_object()
                .expect("event row is an object")
                .iter()
                .map(|(column, value)| {
                    let value = if let Some(micros) =
                        value["__timestamp_micros_since_unix_epoch__"].as_i64()
                    {
                        spacetimedb::Timestamp::from_micros_since_unix_epoch(micros)
                            .to_rfc3339()
                            .expect("event timestamp is representable")
                    } else {
                        value
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| value.to_string())
                    };
                    (column.clone(), value)
                })
                .collect()
        })
        .collect()
}

pub fn wait_for_event_rows(subscription: &TableSubscription, table: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    assert!(
        poll_until(POLL_TIMEOUT, || {
            rows = event_rows(subscription, table);
            !rows.is_empty()
        }),
        "no inserts arrived for {table}"
    );
    rows
}

/// Read the GUID from the world instead of predicting it from the durable owner.
pub fn live_pet_guid(shard: &Standalone, owner: u64) -> Option<u64> {
    use lyracore_shared::guid;
    shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE owner_guid = {owner} AND dead = false"
        ))
        .iter()
        .map(|row| number::<u64>(row, "guid"))
        .find(|&unit| {
            guid::high(unit) == guid::PET && unit != (guid::character_pet(owner) | (1 << 46))
        })
}

pub fn number<T: std::str::FromStr>(row: &Row, column: &str) -> T {
    row[column]
        .parse()
        .unwrap_or_else(|_| panic!("{column} is not a number in {row:?}"))
}

pub fn output_text(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[track_caller]
pub fn refused(shard: &Standalone, reducer: &str, args: &[&str], tag: &str) {
    let output = shard.call(reducer, args);
    let text = output_text(&output);
    assert!(
        !output.status.success() && text.contains(tag),
        "{reducer} should refuse with {tag}: {text}"
    );
}

pub fn guild_op_refused(realm: &Standalone, args: &[&str], tag: &str) {
    refused(realm, "realm_guild_op", args, tag);
}

pub fn roster_revision(node: &Standalone) -> u64 {
    node.query_rows("SELECT revision FROM game_group_roster_revision")[0]["revision"]
        .parse()
        .unwrap()
}

pub fn group_op_args(op: &str, actor_guid: u64, target_guid: u64, arg_a: u8) -> Vec<String> {
    vec![
        op.to_string(),
        actor(actor_guid),
        target_guid.to_string(),
        arg_a.to_string(),
        "0".to_string(),
        "0".to_string(),
    ]
}

pub fn group_op(node: &Standalone, op: &str, actor_guid: u64, target_guid: u64, arg_a: u8) {
    let args = group_op_args(op, actor_guid, target_guid, arg_a);
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    node.assert_call("realm_group_op", &args);
}

/// Enters the world as a new human on its own Account; an Account holds one World Session.
pub fn enter_viewer(shard: &Standalone, name: &str) -> (u64, ReducerConnection) {
    enter_viewer_at(shard, name, None)
}

/// As `enter_viewer`, but the human enters where the unit `beside` stands.
pub fn enter_viewer_beside(
    shard: &Standalone,
    name: &str,
    beside: u64,
) -> (u64, ReducerConnection) {
    enter_viewer_at(shard, name, Some(beside))
}

fn enter_viewer_at(
    shard: &Standalone,
    name: &str,
    beside: Option<u64>,
) -> (u64, ReducerConnection) {
    let account = provision_test_account(shard, shard.shard_name(), &name.to_uppercase());
    let guid = create_warrior(shard, &account, name, "1");
    if let Some(beside) = beside {
        let at = &shard.query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {beside}"
        ))[0];
        shard.assert_sql(&format!(
            "UPDATE game_character SET map_id = {}, x = {}, y = {}, z = {} WHERE guid = {guid}",
            at["map_id"], at["x"], at["y"], at["z"]
        ));
    }
    let connection = enter_test_character(shard, guid);
    (guid, connection)
}

pub fn entity_position(shard: &Standalone, guid: u64) -> (u32, f32, f32, f32) {
    let row = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    (
        number(&row, "map_id"),
        number(&row, "x"),
        number(&row, "y"),
        number(&row, "z"),
    )
}

pub fn spawn_character_beside(shard: &Standalone, guid: u64, anchor: u64, offset: f32) {
    let (map_id, x, y, z) = entity_position(shard, anchor);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = {map_id}, x = {}, y = {y}, z = {z} WHERE guid = {guid}",
        x + offset
    ));
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
}

pub fn insert_test_group(shard: &Standalone, group: u64, members: &[u64]) {
    shard.insert_row(
        "game_group",
        &[("group_id", &group), ("leader_guid", &members[0])],
    );
    let no_identity = format!("0x{}", "00".repeat(32));
    for (id, character_guid) in (group * 1_000..).zip(members) {
        shard.insert_row(
            "game_group_member",
            &[
                ("id", &id),
                ("group_id", &group),
                ("character_guid", character_guid),
                ("owner_identity", &no_identity),
            ],
        );
    }
}

pub fn kill_wolf(shard: &Standalone, killer: u64) {
    shard.assert_call(
        "debug_kill_nearest",
        &[&killer.to_string(), &TEST_WOLF_ENTRY.to_string()],
    );
}

pub fn insert_hostile_faction_templates(shard: &Standalone, first: u32, second: u32) {
    shard.insert_rows(
        "game_faction_template",
        &[
            &[
                ("id", &first),
                ("faction", &first),
                ("faction_group", &1),
                ("friend_group", &1),
                ("enemy_group", &2),
            ],
            &[
                ("id", &second),
                ("faction", &second),
                ("faction_group", &2),
                ("friend_group", &2),
                ("enemy_group", &1),
            ],
        ],
    );
}

pub fn assign_hostile_factions(shard: &Standalone, first: (u64, u32), second: (u64, u32)) {
    insert_hostile_faction_templates(shard, first.1, second.1);
    for (guid, faction) in [first, second] {
        set_entity_faction(shard, guid, faction);
    }
}

pub fn set_entity_faction(shard: &Standalone, guid: u64, faction: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
    ));
}

pub fn entity_health(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "health",
    )
}

pub fn face_each_other(standalone: &Standalone, caster: u64, target: u64, distance_yd: f32) {
    let target_row = standalone.query_rows(&format!(
        "SELECT x, y FROM game_world_entity WHERE guid = {target}"
    ));
    let target_x: f32 = target_row[0]["x"].parse().unwrap();
    let target_y: f32 = target_row[0]["y"].parse().unwrap();
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET orientation = 0 WHERE guid = {target}"
    ));
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {}, y = {target_y}, orientation = {} WHERE guid = {caster}",
        target_x + distance_yd,
        std::f32::consts::PI
    ));
}

pub fn seed_caster(standalone: &Standalone, caster: u64, target: u64, state: u64) {
    standalone.insert_row(
        "game_conformance_spell_random",
        &[
            ("character_guid", &caster),
            ("target_guid", &target),
            ("state", &state),
        ],
    );
}

pub fn reseed_caster(standalone: &Standalone, caster: u64, state: u64) {
    standalone.assert_sql(&format!(
        "UPDATE game_conformance_spell_random SET state = {state} WHERE character_guid = {caster}"
    ));
}

pub fn newest_creature(shard: &Standalone, entry: u32) -> u64 {
    shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {entry}"
        ))
        .iter()
        .map(|row| number(row, "guid"))
        .max()
        .expect("the spawned creature must exist")
}

pub fn virtual_clock_player(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard
}

pub fn seed_wolf_hostility(shard: &Standalone) {
    for (id, faction, group, friends, enemies) in [(1, 1, 3, 2, 12), (14, 16, 8, 0, 1)] {
        shard.assert_sql(&format!(
            "DELETE FROM game_faction_template WHERE id = {id}"
        ));
        shard.insert_row(
            "game_faction_template",
            &[
                ("id", &id),
                ("faction", &faction),
                ("faction_group", &group),
                ("friend_group", &friends),
                ("enemy_group", &enemies),
            ],
        );
    }
}

pub fn import_entry_script(shard: &Standalone, entry: u32, rules: &str) {
    let subject = &format!("entry:{entry}");
    shard.assert_call(
        "import_creature_ai_definitions",
        &[&lyracore_shared::eventai::encode_definition(subject, rules)],
    );
}

pub fn world_entity(shard: &Standalone, guid: u64) -> Row {
    shard
        .query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {guid}"
        ))
        .pop()
        .unwrap_or_else(|| panic!("unit {guid} must be in the world"))
}

pub fn swings_by(events: &TableSubscription, attacker: u64) -> Vec<Row> {
    event_rows(events, "game_combat_event_live")
        .into_iter()
        .filter(|row| row["attacker_guid"] == attacker.to_string())
        .collect()
}

pub fn spell_go_row(events: &TableSubscription, spell_id: u32) -> Option<Row> {
    event_rows(events, "game_spell_cast_event_live")
        .into_iter()
        .find(|row| row["spell_id"] == spell_id.to_string() && row["kind"] == "2")
}

pub fn packets_until(
    wire: &mut ReducerConnection,
    timeout: std::time::Duration,
    matches: impl Fn(&NativePacket) -> bool,
) -> Vec<NativePacket> {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + timeout;
    let mut packets = wire.wait_for_packets(Duration::from_secs(1)).unwrap();
    while !packets.iter().any(&matches) && Instant::now() < deadline {
        packets.extend(wire.wait_for_packets(Duration::from_secs(1)).unwrap());
    }
    packets
}

const SMSG_UPDATE_OBJECT: u16 = 0x00a9;
const SMSG_COMPRESSED_UPDATE_OBJECT: u16 = 0x01f6;

/// The update kind and unsigned values of each object update for `guid` that `connection` sees.
pub fn object_updates(
    packets: &[NativePacket],
    connection: u128,
    guid: u64,
) -> Vec<(u64, BTreeMap<String, u64>)> {
    let mut packets = packets.to_vec();
    packets.sort_by_key(|packet| packet.id);
    packets
        .into_iter()
        .filter(|packet| match packet.audience {
            NativeAudience::Grant(recipient) => recipient.connection == connection,
            NativeAudience::Aoi { entity_guid, .. } => entity_guid == guid,
            NativeAudience::Connection(recipient) => recipient == connection,
            _ => false,
        })
        .filter(|packet| {
            matches!(
                packet.opcode,
                Some(SMSG_UPDATE_OBJECT | SMSG_COMPRESSED_UPDATE_OBJECT)
            )
        })
        .flat_map(|packet| {
            let decoded = decode::decode(packet.opcode.unwrap(), &packet.body).unwrap();
            let Some(decode::Field::List(objects)) = decoded.fields.get("objects") else {
                panic!("an object update carries objects: {decoded:?}");
            };
            objects.clone()
        })
        .filter_map(|object| {
            let decode::Field::Object(object) = object else {
                return None;
            };
            let unsigned = |field: Option<&decode::Field>| match field {
                Some(decode::Field::Unsigned(value) | decode::Field::Guid(value)) => Some(*value),
                _ => None,
            };
            if unsigned(object.get("guid")) != Some(guid) {
                return None;
            }
            let Some(decode::Field::Object(values)) = object.get("values") else {
                return None;
            };
            let values = values
                .iter()
                .filter_map(|(name, field)| {
                    unsigned(Some(field)).map(|value| (name.clone(), value))
                })
                .collect();
            Some((unsigned(object.get("kind"))?, values))
        })
        .collect()
}

pub fn stage_group(realm: &Standalone, leader: u64, members: &[u64]) {
    realm.assert_call(
        "debug_stage_meeting_stone_group",
        &[&leader.to_string(), &json!(members).to_string(), "false"],
    );
}

pub fn wolves(shard: &mut Standalone, offsets: &[f32]) -> Vec<Row> {
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    for offset in offsets {
        shard.assert_call(
            "debug_spawn_at_feet",
            &["1", &TEST_WOLF_ENTRY.to_string(), &offset.to_string()],
        );
    }
    shard.assert_sql("DELETE FROM game_world_entity WHERE guid = 1");
    let mut wolves = shard.query_rows(&format!(
        "SELECT * FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    assert_eq!(wolves.len(), offsets.len(), "{wolves:?}");
    wolves.sort_by_key(|wolf| number::<u64>(wolf, "guid"));
    wolves
}

pub fn wolves_beside(shard: &Standalone, character: &str, offsets: &[f32]) -> Vec<String> {
    creatures_beside(shard, character, TEST_WOLF_ENTRY, offsets)
}

pub fn creatures_beside(
    shard: &Standalone,
    character: &str,
    entry: u32,
    offsets: &[f32],
) -> Vec<String> {
    shard.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE entry = {entry}"
    ));
    for offset in offsets {
        shard.assert_call(
            "debug_spawn_at_feet",
            &[character, &entry.to_string(), &offset.to_string()],
        );
    }
    let mut guids: Vec<u64> = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {entry}"
        ))
        .iter()
        .map(|wolf| number(wolf, "guid"))
        .collect();
    assert_eq!(guids.len(), offsets.len(), "{guids:?}");
    guids.sort_unstable();
    guids.iter().map(u64::to_string).collect()
}

pub fn spawn_at_feet(shard: &Standalone, character: u64, entry: u32, distance: &str) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&character.to_string(), &entry.to_string(), distance],
    );
    newest_creature(shard, entry)
}

pub fn lone_wolf(shard: &mut Standalone) -> Row {
    wolves(shard, &[5.0]).remove(0)
}

pub fn leg_destination(at: &Row) -> (f32, f32, f32) {
    let (x, y, z): (f32, f32, f32) = (number(at, "x"), number(at, "y"), number(at, "z"));
    let (grid_x, _) = grid_cell(x, y);
    let centre_x = MAP_COORD_MAX - (grid_x as f32 + 0.5) * GRID_CELL_SIZE;
    let destination = (x + LEG_YD.copysign(centre_x - x), y, z);
    assert_eq!(grid_cell(destination.0, y), grid_cell(x, y));
    destination
}

pub fn leg(shard: &Standalone, guid: &str) -> Row {
    let mut legs = shard.query_rows(&format!(
        "SELECT sx, sy, sz, dx, dy, dz, start_micros, dur_ms, spline_id FROM game_creature_spline \
         WHERE guid = {guid}"
    ));
    assert_eq!(legs.len(), 1, "{legs:?}");
    legs.remove(0)
}

pub fn position(row: &Row) -> (f32, f32, f32) {
    (number(row, "x"), number(row, "y"), number(row, "z"))
}

/// Where the client draws the mover of a straight `leg` row at `at_micros`.
pub fn leg_point(leg: &Row, at_micros: i64) -> (f32, f32, f32) {
    let started: i64 = number(leg, "start_micros");
    let dur_ms: u32 = number(leg, "dur_ms");
    let walked = if dur_ms == 0 {
        1.0
    } else {
        ((at_micros - started) as f32 / (dur_ms as f32 * 1_000.0)).clamp(0.0, 1.0)
    };
    let lerp = |from: &str, to: &str| {
        let (from, to): (f32, f32) = (number(leg, from), number(leg, to));
        from + (to - from) * walked
    };
    (lerp("sx", "dx"), lerp("sy", "dy"), lerp("sz", "dz"))
}

/// Where the client draws `guid` at the virtual clock's time: along its straight leg while one
/// moves it, else at its stored position, which a leg writes only at its start, a cell crossing
/// or its end.
pub fn drawn_at_virtual_now(shard: &Standalone, guid: &str) -> (f32, f32, f32) {
    let now: i64 = number(
        &shard.query_rows("SELECT now_micros FROM game_conformance_clock WHERE id = 0")[0],
        "now_micros",
    );
    let legs = shard.query_rows(&format!(
        "SELECT sx, sy, sz, dx, dy, dz, start_micros, dur_ms FROM game_creature_spline \
         WHERE guid = {guid} AND dur_ms > 0 AND facing = false"
    ));
    match legs.first() {
        Some(leg) => leg_point(leg, now),
        None => position(
            &shard.query_rows(&format!(
                "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
            ))[0],
        ),
    }
}

pub fn distance(a: (f32, f32, f32), b: (f32, f32, f32)) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2) + (a.2 - b.2).powi(2)).sqrt()
}

pub fn assert_near(actual: (f32, f32, f32), expected: (f32, f32, f32), what: &str) {
    assert!(
        (actual.0 - expected.0).abs() < 0.01
            && (actual.1 - expected.1).abs() < 0.01
            && (actual.2 - expected.2).abs() < 0.01,
        "{what}: expected {expected:?}, got {actual:?}"
    );
}

/// Refuses when a Character's stored sheet differs from a fresh fold.
pub fn assert_sheets_fresh(shard: &Standalone) {
    for row in shard.query_rows("SELECT guid FROM game_character") {
        shard.assert_call("debug_audit_sheet", &[&row["guid"]]);
    }
}

pub fn learn_defense(shard: &Standalone, guid: u64, kind: u8) {
    use lyracore_shared::spell::taxonomy::{E_BLOCK, E_PARRY, SPELL_ATTR_PASSIVE};

    let (spell, name) = match kind {
        E_PARRY => (3127u32, "Parry"),
        E_BLOCK => (107, "Block"),
        _ => panic!("unknown defense {kind}"),
    };
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &name),
            ("attributes", &SPELL_ATTR_PASSIVE),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("kind", &kind),
            ("target", &T_SELF),
        ],
    );
    shard.assert_call(
        "debug_learn_spell",
        &[&guid.to_string(), &spell.to_string()],
    );
}

pub const HONORLESS_TARGET: u32 = 2479;

/// Honorless Target as the spell import shapes it: a 30 s Aura whose p1 names NO_PVP_CREDIT.
pub fn honorless_target_spell(shard: &Standalone, database: &str) {
    const AURA_NO_PVP_CREDIT: i32 = 159;
    shard.insert_row_database(
        database,
        "game_spell",
        &[
            ("spell_id", &HONORLESS_TARGET),
            ("name", &"Honorless Target"),
            ("aura_interrupt", &0x400u16), // AURA_INTERRUPT_ATTACKING_CANCELS
            ("duration_ms", &30_000),
            ("spell_level", &1),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row_database(
        database,
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(HONORLESS_TARGET, 0)),
            ("spell_id", &HONORLESS_TARGET),
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_1", &AURA_NO_PVP_CREDIT),
        ],
    );
}

pub fn holds_honorless_target(
    shard: &Standalone,
    database: &str,
    guid: impl std::fmt::Display,
) -> bool {
    let query = format!(
        "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = {HONORLESS_TARGET}"
    );
    !shard.query_database_rows(database, &query).is_empty()
}

/// Puts Orgrimmar, a Horde capital, under the terrain cell of `map_id` that holds `x`, `y`.
pub fn orgrimmar(shard: &Standalone, database: &str, map_id: u32, [x, y, z]: [f32; 3]) {
    const ORGRIMMAR: u32 = 1637;
    // DBCEnums.h AREA_FLAG_CAPITAL 0x100 and the AreaTable.dbc Horde team 4.
    shard.insert_row_database(
        database,
        "game_area",
        &[
            ("id", &ORGRIMMAR),
            ("area_bit", &1),
            ("flags", &312),
            ("faction_group", &4),
            ("name", &"Orgrimmar"),
        ],
    );
    let cell = |at: f32| lyracore_shared::terrain::cell_index(at).unwrap();
    put_database_terrain_cells(
        shard,
        database,
        map_id,
        &[flat_terrain_cell(cell(x), cell(y), z, ORGRIMMAR)],
    );
}

/// Give a creature an active mana pool without changing its other identity bytes.
pub fn give_active_mana(shard: &Standalone, guid: u64, mana: u32) {
    let bytes = shard.query_rows(&format!(
        "SELECT unit_bytes_0 FROM game_world_entity WHERE guid = {guid}"
    ))[0]["unit_bytes_0"]
        .parse::<u32>()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = {}, power = {mana}, max_power = {mana} WHERE guid = {guid}",
        bytes & 0x00ff_ffff
    ));
}

/// A split Realm: a Realm Shard and two World Shards on one Host.
pub struct SplitRealm {
    pub shard: Standalone,
    pub realm: String,
    /// The default World Shard.
    pub first: String,
    pub second: String,
}

impl SplitRealm {
    /// Publishes the three Shards and claims each one's Operator; none lists another yet.
    pub fn publish(name: &str) -> Self {
        let mut shard = Standalone::start_persistent(name);
        shard.publish_module();
        let realm = shard.shard_name().to_owned();
        let first = format!("{realm}-first");
        let second = format!("{realm}-second");
        for world in [&first, &second] {
            shard.publish_named_module_bytes(world, module_bytes());
        }
        let split = Self {
            shard,
            realm,
            first,
            second,
        };
        for database in [&split.realm, &split.first, &split.second] {
            split.call(database, "claim_operator", &[]);
        }
        split
    }

    /// World Shards with the same Characters refuse each other's profiles and never report names.
    pub fn delete_starting_characters(&self) {
        for world in [&self.first, &self.second] {
            for row in self
                .shard
                .query_database_rows(world, "SELECT guid FROM game_character")
            {
                self.call(world, "debug_delete_character", &[&row["guid"]]);
            }
        }
    }

    /// Lists both World Shards on the Realm Shard and gives it the Realm role.
    pub fn list_worlds(&self) {
        for world in [&self.first, &self.second] {
            self.list_peer(&self.realm, world, "world");
        }
        self.set_role(&self.realm, "realm", &self.first);
    }

    /// Joins both World Shards to the Realm Shard; the second owns map 1.
    pub fn join_worlds(&self) {
        self.list_worlds();
        self.call(
            &self.realm,
            "operator_set_map_owner",
            &["1", &self.id(&self.second)],
        );
        for world in [&self.first, &self.second] {
            self.list_peer(world, &self.realm, "realm");
            self.set_role(world, "world", &self.realm);
        }
    }

    pub fn list_peer(&self, database: &str, peer: &str, name: &str) {
        self.call(
            database,
            "operator_add_peer_shard",
            &[&self.id(peer), &format!("{name:?}")],
        );
    }

    /// `role` is `realm` or `world`; `peer` must already be listed on `database`.
    pub fn set_role(&self, database: &str, role: &str, peer: &str) {
        self.call(
            database,
            "operator_set_shard_role",
            &[&format!(r#"{{"some":{{"{role}":{}}}}}"#, self.id(peer))],
        );
    }

    pub fn id(&self, database: &str) -> String {
        database_identity(&self.shard, database)
    }

    pub fn call(&self, database: &str, reducer: &str, args: &[&str]) {
        self.shard.assert_call_database(database, reducer, args);
    }

    pub fn count(&self, database: &str, query: &str) -> usize {
        self.shard.query_database_rows(database, query).len()
    }
}

pub fn named_test_account(shard: &Standalone, name: &str) -> String {
    provision_test_account(shard, shard.shard_name(), &name.to_uppercase())
}

pub mod instance;
