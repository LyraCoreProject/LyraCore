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

/// What the reconnect shows of the Character itself: its level 1 stats and the food and
/// Hearthstone in its backpack.
pub const RECONNECT_CHARACTER: &[&str] = &[
    "DELETE FROM game_level_stats WHERE race_class_level = 65793",
    "INSERT INTO game_level_stats (race_class_level,race,class,level,strength,agility,stamina,intellect,spirit) VALUES (65793,1,1,1,23,20,22,20,20)",
    "DELETE FROM game_class_level_stats WHERE class_level = 257",
    "INSERT INTO game_class_level_stats (class_level,class,level,base_health,base_mana) VALUES (257,1,1,20,0)",
    "DELETE FROM game_item_template WHERE entry = 117",
    "INSERT INTO game_item_template (entry,class,subclass,name,display_id,quality,inventory_type,item_level,required_level,max_durability,buy_price,sell_price,max_stack,damage_min,damage_max,delay_ms,stat_strength,stat_agility,stat_stamina,stat_intellect,stat_spirit,stat_crit,stat_hit,stat_armor,block_value,restores_power,spellid_1,spelltrigger_1,spellid_2,spelltrigger_2,container_slots,sheath,bonding,holy_res,fire_res,nature_res,frost_res,shadow_res,arcane_res,spellid_3,spelltrigger_3,spellid_4,spelltrigger_4,spellid_5,spelltrigger_5,required_skill,required_skill_rank,required_reputation_faction,required_reputation_rank,max_count,item_flags,page_text,start_quest,bag_family,buy_count,food_type,allowed_class,allowed_race,random_property,spellppmrate_1,spellppmrate_2,spellppmrate_3,spellppmrate_4,spellppmrate_5) VALUES (117,0,0,'Fixture item 117',2473,1,0,5,1,0,25,1,20,0.0,0.0,0,0,0,0,0,0,0,0,0,0,false,433,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,5,1,1503,255,0,0.0,0.0,0.0,0.0,0.0)",
    "DELETE FROM game_item_template WHERE entry = 6948",
    "INSERT INTO game_item_template (entry,class,subclass,name,display_id,quality,inventory_type,item_level,required_level,max_durability,buy_price,sell_price,max_stack,damage_min,damage_max,delay_ms,stat_strength,stat_agility,stat_stamina,stat_intellect,stat_spirit,stat_crit,stat_hit,stat_armor,block_value,restores_power,spellid_1,spelltrigger_1,spellid_2,spelltrigger_2,container_slots,sheath,bonding,holy_res,fire_res,nature_res,frost_res,shadow_res,arcane_res,spellid_3,spelltrigger_3,spellid_4,spelltrigger_4,spellid_5,spelltrigger_5,required_skill,required_skill_rank,required_reputation_faction,required_reputation_rank,max_count,item_flags,page_text,start_quest,bag_family,buy_count,food_type,allowed_class,allowed_race,random_property,spellppmrate_1,spellppmrate_2,spellppmrate_3,spellppmrate_4,spellppmrate_5) VALUES (6948,15,0,'Fixture item 6948',6418,1,0,1,0,0,0,0,1,0.0,0.0,0,0,0,0,0,0,0,0,0,0,false,8690,0,0,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,64,0,0,0,1,0,1503,255,0,0.0,0.0,0.0,0.0,0.0)",
    "INSERT INTO game_start_item (id,race_class,item_entry,count) VALUES (25705,257,117,4)",
    "INSERT INTO game_start_item (id,race_class,item_entry,count) VALUES (25706,257,6948,1)",
];
