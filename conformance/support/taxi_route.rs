#[path = "taxi_geometry.rs"]
mod geometry;
pub use geometry::STORMWIND_CELL;
use geometry::{AREA_CELLS, NODES, POINTS};

const MOUNT_DISPLAY: u32 = 6852;

pub fn stormwind_area_statement() -> &'static str {
    "INSERT INTO game_area \
     (id,map_id,parent_area_id,area_bit,flags,exploration_level,faction_group,name) \
     VALUES (1519,0,0,1,312,10,2,'Stormwind City')"
}

/// One flat map 0 terrain cell without liquid, as `debug_put_terrain_cells` takes it.
pub fn terrain_cell(area: u32, (x, y): (u16, u16)) -> String {
    format!(
        r#"{{"cell_x":{x},"cell_y":{y},"heights":[{heights}],"liquid_level":0,"has_liquid":false,"area_id":{area},"deep_water_tiles":0}}"#,
        heights = ["0"; 145].join(",")
    )
}

pub fn stormwind_terrain_cells() -> String {
    format!("[{}]", terrain_cell(1519, STORMWIND_CELL))
}

pub fn terrain_cells() -> String {
    let cells: Vec<_> = AREA_CELLS
        .iter()
        .flat_map(|(area, cells)| cells.iter().map(move |cell| terrain_cell(*area, *cell)))
        .collect();
    format!("[{}]", cells.join(","))
}

pub fn statements(scenario: &wire_client::scenario::Scenario) -> anyhow::Result<Vec<String>> {
    use anyhow::Context;
    use wire_client::scenario::FixtureVerb;

    let flight_master = scenario.fixtures.iter().find_map(|fixture| match fixture {
        FixtureVerb::Creature { id, entry, .. } if id == "flight_master" => Some(entry),
        _ => None,
    });
    let flight_master = flight_master.context("taxi scenario flight master fixture")?;
    let mut statements = Vec::new();
    statements.push(stormwind_area_statement().into());
    statements.push(
        "INSERT INTO game_area \
         (id,map_id,parent_area_id,area_bit,flags,exploration_level,faction_group,name) \
         VALUES (12,0,0,2,64,0,2,'Elwynn Forest'),(40,0,0,3,64,0,2,'Westfall')"
            .into(),
    );
    for (id, [x, y, z]) in NODES {
        statements.push(format!(
            "INSERT INTO game_taxi_node \
             (id,client_node_id,map_id,x,y,z,name,mount_display_horde,mount_display_alliance,\
             own_mount_horde,own_mount_alliance,in_taxi_network) \
             VALUES ({id},{id},0,{x},{y},{z},'Route fixture',0,{MOUNT_DISPLAY},false,true,true)"
        ));
    }
    statements.push("INSERT INTO game_taxi_path (id,source_node_id,destination_node_id,fare) VALUES (6,2,4,110)".into());
    let rows = POINTS
        .iter()
        .enumerate()
        .map(|(index, (id, [x, y, z]))| format!("({id},6,{index},0,{x},{y},{z},0,0)"))
        .collect::<Vec<_>>()
        .join(",");
    statements.push(format!(
        "INSERT INTO game_taxi_path_node (id,path_id,node_index,map_id,x,y,z,flags,delay_ms) VALUES {rows}"
    ));
    statements.push(
        format!("INSERT INTO game_creature_template \
         (entry,name,subname,display_id,level,health,faction_template,npc_flags,unit_flags,\
          creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,money_min,\
          money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,\
          pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class) \
         VALUES ({flight_master},'Flight fixture','',1,1,100,35,8,0,7,0,0,0,1,2000,0,0,1,100,0,0,0,0,0,0,0,0)"),
    );
    Ok(statements)
}

#[test]
fn route_fixture_matches_every_recorded_route_point_and_mount() -> anyhow::Result<()> {
    use anyhow::Context;
    use wire_client::trace::RecordedField;

    let golden = wire_client::catalogue::get("taxi_single_hop")?;
    let fixture = statements(golden.scenario())?;
    assert!(fixture
        .iter()
        .any(|statement| statement.contains("VALUES (523,'Flight fixture'")));
    let spline = golden
        .trace()
        .packets
        .iter()
        .find(|packet| packet.checkpoint == "flight" && packet.opcode == 0x00DD)
        .context("Golden Trace passenger spline")?;
    let point = |coordinates: [f64; 3]| {
        RecordedField::Object(
            ["x", "y", "z"]
                .into_iter()
                .zip(coordinates)
                .map(|(axis, value)| (axis.into(), RecordedField::Float(value)))
                .collect(),
        )
    };
    assert_eq!(spline.fields["position"], point(NODES[0].1));
    // The wire spline starts at the passenger; its destinations omit DBC vertex zero.
    assert_eq!(
        spline.fields["points"],
        RecordedField::List(
            POINTS[1..]
                .iter()
                .map(|(_, coordinates)| point(*coordinates))
                .collect()
        )
    );
    let passenger = &spline.fields["guid"];
    let mounted = golden
        .trace()
        .packets
        .iter()
        .filter(|packet| packet.checkpoint == "flight" && packet.opcode == 0x00A9)
        .any(|packet| {
            let Some(RecordedField::List(objects)) = packet.fields.get("objects") else {
                return false;
            };
            objects.iter().any(|object| {
                let RecordedField::Object(object) = object else {
                    return false;
                };
                let Some(RecordedField::Object(values)) = object.get("values") else {
                    return false;
                };
                object.get("guid") == Some(passenger)
                    && values.get("field_133")
                        == Some(&RecordedField::Unsigned(MOUNT_DISPLAY.into()))
            })
        });
    assert!(
        mounted,
        "Golden Trace passenger must use the fixture mount display"
    );
    Ok(())
}

// The recorded passenger has three explored bits and 110 XP at reconnect. The
// fixture assigns one bit to the flight master's area. Its level-10 exploration
// awards a level-1 warrior 55 XP, leaving 55 XP and two bits from before staging.
// As in Player::_LoadIntoDataField, the earlier discoveries need no live terrain.
pub const STORMWIND_BIT: i32 = 688;
const PRIOR_DISCOVERIES: [i32; 2] = [125, 196];
const PRIOR_XP: u32 = 55;

pub fn seed_passenger_history(shard: &lyracore_test_support::Standalone, guid: u64) {
    shard.assert_sql(&format!(
        "UPDATE game_character SET xp = {PRIOR_XP} WHERE guid = {guid}"
    ));
    for bit in PRIOR_DISCOVERIES {
        shard.insert_row(
            "game_character_explored",
            &[("character_guid", &guid), ("area_bit", &bit)],
        );
    }
}

#[test]
fn the_passenger_brings_two_discoveries_and_discovers_stormwind_before_flying() {
    use lyracore_protocol::codec::update_mask::idx::{
        EXPLORED_ZONES_WORDS, PLAYER_EXPLORED_ZONES_1,
    };

    let mut words = [0u32; EXPLORED_ZONES_WORDS as usize];
    for bit in PRIOR_DISCOVERIES.into_iter().chain([STORMWIND_BIT]) {
        words[bit as usize / 32] |= 1 << (bit % 32);
    }
    let fields = (PLAYER_EXPLORED_ZONES_1..)
        .zip(words)
        .filter(|(_, word)| *word != 0)
        .collect::<Vec<_>>();
    assert_eq!(fields, [(1114, 1 << 29), (1117, 1 << 4), (1132, 1 << 16)]);
}
