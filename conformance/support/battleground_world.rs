// The battlegrounds Import Family rows the battleground scenarios need, as pinned vmangos database
// commit 464179081673cfd240f7ffe7f0daf96bca0b5a70 has them at patch 10: Warsong Gulch, its three
// battlemasters and its two start locations (WorldSafeLocs.dbc positions, facing from
// world_safe_locs_facing).
pub const STATEMENTS: &[&str] = &[
    "INSERT INTO game_battleground_template (kind,map_id,min_players_per_team,max_players_per_team,min_level,max_level,alliance_win_spell,alliance_lose_spell,horde_win_spell,horde_lose_spell,alliance_start_loc,horde_start_loc,alliance_start_o,horde_start_o) VALUES (2,489,4,10,10,60,24951,24950,24951,24950,769,770,3.14159,0.0)",
    "INSERT INTO game_graveyard (id,map_id,x,y,z,o,name) VALUES (769,489,1519.5302734375,1481.868408203125,352.02374267578125,3.14159,'Warsong Gulch Alliance start')",
    "INSERT INTO game_graveyard (id,map_id,x,y,z,o,name) VALUES (770,489,933.3314819335938,1433.7239990234375,345.5356750488281,0.0,'Warsong Gulch Horde start')",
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

// Starting positions and Battle Stance action bars for the human and orc warriors.
pub const WARRIORS: &[&str] = &[
    "DELETE FROM game_start_position WHERE race_class = 257 OR race_class = 513",
    "INSERT INTO game_start_position (race_class,race,class,map_id,zone_id,x,y,z,orientation,display_id) VALUES (257,1,1,0,12,-8949.95,-132.493,83.5312,0.0,49),(513,2,1,1,14,-618.518,-4251.67,38.718,0.0,51)",
    "DELETE FROM game_createinfo_action WHERE class = 1",
    "INSERT INTO game_createinfo_action (row_id,race,class,button,action,action_type) VALUES (920000,1,1,72,6603,0),(920001,1,1,73,78,0),(920002,1,1,83,117,128),(920003,2,1,72,6603,0),(920004,2,1,73,78,0),(920005,2,1,74,20572,0),(920006,2,1,83,117,128)",
];
