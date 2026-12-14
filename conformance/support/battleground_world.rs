// The battlegrounds Import Family rows the battleground scenarios need, as pinned vmangos database
// commit 464179081673cfd240f7ffe7f0daf96bca0b5a70 has them at patch 10: Warsong Gulch, its three
// battlemasters and its two start locations (WorldSafeLocs.dbc positions, facing from
// world_safe_locs_facing).
pub const STATEMENTS: &[&str] = &[
    "INSERT INTO game_battleground_template (kind,map_id,min_players_per_team,max_players_per_team,min_level,max_level,alliance_win_spell,alliance_lose_spell,horde_win_spell,horde_lose_spell,alliance_start_loc,horde_start_loc,alliance_start_o,horde_start_o,player_loot_id) VALUES (2,489,4,10,10,60,24951,24950,24951,24950,769,770,3.14159,0.0,0)",
    "INSERT INTO game_graveyard (id,map_id,x,y,z,o,name) VALUES (769,489,1519.530273,1481.868408,352.023743,3.14159,'Warsong Gulch Alliance start')",
    "INSERT INTO game_graveyard (id,map_id,x,y,z,o,name) VALUES (770,489,933.331482,1433.723999,345.535675,0.0,'Warsong Gulch Horde start')",
    "INSERT INTO game_area (id,map_id,parent_area_id,area_bit,flags,exploration_level,faction_group,name) VALUES (3277,489,0,1025,0,0,0,'Warsong Gulch')",
    "INSERT INTO game_battlemaster (creature_entry,kind) VALUES (2302,2)",
    "INSERT INTO game_battlemaster (creature_entry,kind) VALUES (2804,2)",
    "INSERT INTO game_battlemaster (creature_entry,kind) VALUES (14981,2)",
    "DELETE FROM game_faction_template WHERE id = 1514 OR id = 1515",
    "INSERT INTO game_faction_template (id,faction,faction_group,friend_group,enemy_group,enemy_0,enemy_1,enemy_2,enemy_3,friend_0,friend_1,friend_2,friend_3,flags) VALUES (1514,890,2,2,4,0,0,0,0,0,0,0,0,33)",
    "INSERT INTO game_faction_template (id,faction,faction_group,friend_group,enemy_group,enemy_0,enemy_1,enemy_2,enemy_3,friend_0,friend_1,friend_2,friend_3,flags) VALUES (1515,889,4,4,2,0,0,0,0,0,0,0,0,33)",
    "INSERT INTO game_creature_template (entry,name,subname,display_id,level,health,faction_template,npc_flags,unit_flags,creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,money_min,money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class,mechanic_immune_mask,call_for_help_range,school_immune_mask,mana,max_level_mana,unit_class,civilian,racial_leader,damage_school,immunity_flags,traits) VALUES (2302,'Aethalas','Warsong Gulch Battlemaster',14873,61,5000,1514,2049,0,7,0,0,1,1.0,2000,0,0,61,5000,0,100,150,3000,0,0,0,0,0,5.0,0,0,0,1,false,false,0,0,384)",
    "INSERT INTO game_creature_template (entry,name,subname,display_id,level,health,faction_template,npc_flags,unit_flags,creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,money_min,money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class,mechanic_immune_mask,call_for_help_range,school_immune_mask,mana,max_level_mana,unit_class,civilian,racial_leader,damage_school,immunity_flags,traits) VALUES (2804,'Kurden Bloodclaw','Warsong Gulch Battlemaster',1871,61,5000,1515,2049,0,7,0,0,1,1.0,2000,0,0,61,5000,0,100,150,3000,0,0,0,0,0,5.0,0,0,0,1,false,false,0,0,384)",
    "INSERT INTO game_creature_template (entry,name,subname,display_id,level,health,faction_template,npc_flags,unit_flags,creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,money_min,money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class,mechanic_immune_mask,call_for_help_range,school_immune_mask,mana,max_level_mana,unit_class,civilian,racial_leader,damage_school,immunity_flags,traits) VALUES (14981,'Elfarran','Warsong Gulch Battlemaster',15098,61,5000,1514,2049,0,7,0,0,1,1.0,2000,0,0,61,5000,0,100,150,3000,0,0,0,0,0,5.0,0,0,0,1,false,false,0,0,384)",
];

// Both WorldSafeLocs starts must resolve to Warsong Gulch on the world port.
pub fn start_cells() -> String {
    let cells = [(466, 467), (484, 468)].map(|cell| super::taxi_route::terrain_cell(3277, cell));
    format!("[{},{}]", cells[0], cells[1])
}

#[test]
fn warsong_starts_match_world_safe_locs_and_land_in_zone_3277() {
    use lyracore_shared::terrain::cell_index;
    let cells: serde_json::Value = serde_json::from_str(&start_cells()).unwrap();
    for (i, expected) in [
        [1519.5303_f32, 1481.8684, 352.02374],
        [933.3315, 1433.724, 345.53568],
    ]
    .into_iter()
    .enumerate()
    {
        let values = STATEMENTS[i + 1].split_once("VALUES (").unwrap().1;
        let mut fields = values.split(',').skip(2);
        let xyz: [f32; 3] = std::array::from_fn(|_| fields.next().unwrap().parse::<f32>().unwrap());
        assert_eq!(xyz, expected);
        assert_eq!(cells[i]["cell_x"], cell_index(xyz[0]).unwrap());
        assert_eq!(cells[i]["cell_y"], cell_index(xyz[1]).unwrap());
        assert_eq!(cells[i]["area_id"], 3277);
    }
}
