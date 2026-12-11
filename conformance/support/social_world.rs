// See conformance/README.md#climb-lane-l12-data for provenance and scope.
pub const FACTIONS: &[&str] = &[
    "DELETE FROM game_faction_template WHERE id = 1",
    "DELETE FROM game_faction_template WHERE id = 12",
    "INSERT INTO game_faction_template (id,faction,faction_group,friend_group,enemy_group,enemy_0,enemy_1,enemy_2,enemy_3,friend_0,friend_1,friend_2,friend_3,flags) VALUES (1,1,3,2,12,0,0,0,0,0,0,0,0,72)",
    "INSERT INTO game_faction_template (id,faction,faction_group,friend_group,enemy_group,enemy_0,enemy_1,enemy_2,enemy_3,friend_0,friend_1,friend_2,friend_3,flags) VALUES (12,72,2,2,4,0,0,0,0,72,0,0,0,0)",
];
pub const ACTIONS: &[&str] = &[
    "DELETE FROM game_createinfo_action WHERE class = 1",
    "DELETE FROM game_createinfo_spell WHERE class = 1",
    "INSERT INTO game_createinfo_action (row_id,race,class,button,action,action_type) VALUES (900000,1,1,72,6603,0)",
    "INSERT INTO game_createinfo_action (row_id,race,class,button,action,action_type) VALUES (900001,1,1,73,78,0)",
    "INSERT INTO game_createinfo_action (row_id,race,class,button,action,action_type) VALUES (900002,1,1,83,117,128)",
    "INSERT INTO game_createinfo_spell (id,race,class,spell_id) VALUES (900100,1,1,78)",
    "INSERT INTO game_createinfo_spell (id,race,class,spell_id) VALUES (900101,1,1,6603)",
];
pub const GUILD: &[&str] = &[
    "DELETE FROM game_creature_template WHERE entry = 4974",
    "INSERT INTO game_creature_template (entry,name,subname,display_id,level,health,faction_template,npc_flags,unit_flags,creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,money_min,money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class,mechanic_immune_mask,call_for_help_range,school_immune_mask,mana,max_level_mana,unit_class,civilian,racial_leader,damage_school,immunity_flags,traits) VALUES (4974,'Fixture creature 4974','Fixture subname 4974',2974,50,2769,12,1537,0,7,0,0,0,1.0,2000,0,0,50,2769,0,1,2,2936,0,0,0,0,0,5.0,0,0,0,1,false,false,0,0,0)",
    "DELETE FROM game_creature_display WHERE entry = 4974",
    "INSERT INTO game_creature_display (id,entry,display_id,scale,weight,gender,bounding_radius) VALUES (904974,4974,2974,1.0,1,0,0.306)",
    "DELETE FROM game_display_combat_reach WHERE display_id = 2974",
    "INSERT INTO game_display_combat_reach (display_id,combat_reach,display_scale) VALUES (2974,1.5,1.0)",
    "DELETE FROM game_item_template WHERE entry = 5863",
    "INSERT INTO game_item_template (entry,class,subclass,name,display_id,quality,inventory_type,item_level,required_level,max_durability,buy_price,sell_price,max_stack,damage_min,damage_max,delay_ms,stat_strength,stat_agility,stat_stamina,stat_intellect,stat_spirit,stat_crit,stat_hit,stat_armor,block_value,restores_power,spellid_1,spelltrigger_1,spellid_2,spelltrigger_2,container_slots,sheath,bonding,holy_res,fire_res,nature_res,frost_res,shadow_res,arcane_res,spellid_3,spelltrigger_3,spellid_4,spelltrigger_4,spellid_5,spelltrigger_5,required_skill,required_skill_rank,required_reputation_faction,required_reputation_rank,max_count,item_flags,page_text,start_quest,bag_family,buy_count,food_type,allowed_class,allowed_race,random_property,spellppmrate_1,spellppmrate_2,spellppmrate_3,spellppmrate_4,spellppmrate_5) VALUES (5863,15,0,'Fixture item 5863',16161,1,0,0,0,0,0,0,1,0.0,0.0,0,0,0,0,0,0,0,0,0,0,false,0,0,0,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,8192,0,0,0,1,0,1503,255,0,0.0,0.0,0.0,0.0,0.0)",
];
pub const MAIL: &[&str] = &[
    "DELETE FROM game_gameobject_template WHERE entry = 142075",
    "INSERT INTO game_gameobject_template (entry,type_id,display_id,name,data0,data1,gather_skill_line,respawn_secs,gather_gray,lock_id,size,money_min,money_max) VALUES (142075,19,1907,'Fixture gameobject 142075',0,0,0,0,0,0,1.0,0,0)",
    "DELETE FROM game_gameobject_template WHERE entry = 142089",
    "INSERT INTO game_gameobject_template (entry,type_id,display_id,name,data0,data1,gather_skill_line,respawn_secs,gather_gray,lock_id,size,money_min,money_max) VALUES (142089,19,1907,'Fixture gameobject 142089',0,0,0,0,0,0,1.0,0,0)",
    "DELETE FROM game_item_template WHERE entry = 8383",
    "INSERT INTO game_item_template (entry,class,subclass,name,display_id,quality,inventory_type,item_level,required_level,max_durability,buy_price,sell_price,max_stack,damage_min,damage_max,delay_ms,stat_strength,stat_agility,stat_stamina,stat_intellect,stat_spirit,stat_crit,stat_hit,stat_armor,block_value,restores_power,spellid_1,spelltrigger_1,spellid_2,spelltrigger_2,container_slots,sheath,bonding,holy_res,fire_res,nature_res,frost_res,shadow_res,arcane_res,spellid_3,spelltrigger_3,spellid_4,spelltrigger_4,spellid_5,spelltrigger_5,required_skill,required_skill_rank,required_reputation_faction,required_reputation_rank,max_count,item_flags,page_text,start_quest,bag_family,buy_count,food_type,allowed_class,allowed_race,random_property,spellppmrate_1,spellppmrate_2,spellppmrate_3,spellppmrate_4,spellppmrate_5) VALUES (8383,15,0,'Fixture item 8383',7798,1,0,0,0,0,0,0,1,0.0,0.0,0,0,0,0,0,0,0,0,0,0,false,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,0,1503,255,0,0.0,0.0,0.0,0.0,0.0)",
];
pub const MEETING_STONES: &[&str] = &[
    "DELETE FROM game_gameobject_template WHERE entry = 178825",
    "INSERT INTO game_gameobject_template (entry,type_id,display_id,name,data0,data1,gather_skill_line,respawn_secs,gather_gray,lock_id,size,money_min,money_max) VALUES (178825,23,5491,'Fixture gameobject 178825',29,38,0,0,0,0,1.0,0,0)",
    "DELETE FROM game_meeting_stone WHERE entry = 178825",
    "INSERT INTO game_meeting_stone (entry,min_level,max_level,area_id) VALUES (178825,29,38,491)",
    "DELETE FROM game_gameobject_template WHERE entry = 178828",
    "INSERT INTO game_gameobject_template (entry,type_id,display_id,name,data0,data1,gather_skill_line,respawn_secs,gather_gray,lock_id,size,money_min,money_max) VALUES (178828,23,5494,'Fixture gameobject 178828',24,32,0,0,0,0,1.0,0,0)",
    "DELETE FROM game_meeting_stone WHERE entry = 178828",
    "INSERT INTO game_meeting_stone (entry,min_level,max_level,area_id) VALUES (178828,24,32,719)",
    "DELETE FROM game_level_stats WHERE race_class_level = 65822",
    "INSERT INTO game_level_stats (race_class_level,race,class,level,strength,agility,stamina,intellect,spirit) VALUES (65822,1,1,30,62,44,57,24,31)",
    "DELETE FROM game_class_level_stats WHERE class_level = 286",
    "INSERT INTO game_class_level_stats (class_level,class,level,base_health,base_mana) VALUES (286,1,30,374,0)",
];
pub const PAGES: &[&str] = &[
    "DELETE FROM game_item_template WHERE entry = 745",
    "INSERT INTO game_item_template (entry,class,subclass,name,display_id,quality,inventory_type,item_level,required_level,max_durability,buy_price,sell_price,max_stack,damage_min,damage_max,delay_ms,stat_strength,stat_agility,stat_stamina,stat_intellect,stat_spirit,stat_crit,stat_hit,stat_armor,block_value,restores_power,spellid_1,spelltrigger_1,spellid_2,spelltrigger_2,container_slots,sheath,bonding,holy_res,fire_res,nature_res,frost_res,shadow_res,arcane_res,spellid_3,spelltrigger_3,spellid_4,spelltrigger_4,spellid_5,spelltrigger_5,required_skill,required_skill_rank,required_reputation_faction,required_reputation_rank,max_count,item_flags,page_text,start_quest,bag_family,buy_count,food_type,allowed_class,allowed_race,random_property,spellppmrate_1,spellppmrate_2,spellppmrate_3,spellppmrate_4,spellppmrate_5) VALUES (745,12,0,'Fixture item 745',1102,1,0,1,0,0,0,0,1,0.0,0.0,0,0,0,0,0,0,0,0,0,0,false,0,0,0,0,0,0,4,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,0,209,0,0,1,0,1503,255,0,0.0,0.0,0.0,0.0,0.0)",
    "DELETE FROM game_item_template WHERE entry = 12564",
    "INSERT INTO game_item_template (entry,class,subclass,name,display_id,quality,inventory_type,item_level,required_level,max_durability,buy_price,sell_price,max_stack,damage_min,damage_max,delay_ms,stat_strength,stat_agility,stat_stamina,stat_intellect,stat_spirit,stat_crit,stat_hit,stat_armor,block_value,restores_power,spellid_1,spelltrigger_1,spellid_2,spelltrigger_2,container_slots,sheath,bonding,holy_res,fire_res,nature_res,frost_res,shadow_res,arcane_res,spellid_3,spelltrigger_3,spellid_4,spelltrigger_4,spellid_5,spelltrigger_5,required_skill,required_skill_rank,required_reputation_faction,required_reputation_rank,max_count,item_flags,page_text,start_quest,bag_family,buy_count,food_type,allowed_class,allowed_race,random_property,spellppmrate_1,spellppmrate_2,spellppmrate_3,spellppmrate_4,spellppmrate_5) VALUES (12564,12,0,'Fixture item 12564',22771,1,0,23,23,0,0,0,1,0.0,0.0,0,0,0,0,0,0,0,0,0,0,false,0,0,0,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,2048,1771,4881,0,1,0,1503,255,0,0.0,0.0,0.0,0.0,0.0)",
    "DELETE FROM game_page_text WHERE page_id = 209",
    "INSERT INTO game_page_text (page_id,text,next_page) VALUES (209,'Fixture page 209.',210)",
    "DELETE FROM game_page_text WHERE page_id = 210",
    "INSERT INTO game_page_text (page_id,text,next_page) VALUES (210,'Fixture page 210.',211)",
    "DELETE FROM game_page_text WHERE page_id = 211",
    "INSERT INTO game_page_text (page_id,text,next_page) VALUES (211,'Fixture page 211.',212)",
    "DELETE FROM game_page_text WHERE page_id = 212",
    "INSERT INTO game_page_text (page_id,text,next_page) VALUES (212,'Fixture page 212.',0)",
    "DELETE FROM game_page_text WHERE page_id = 1771",
    "INSERT INTO game_page_text (page_id,text,next_page) VALUES (1771,'Fixture page 1771.',0)",
];
pub const QUERIES: &[&str] = &[
    "DELETE FROM game_creature_template WHERE entry = 295",
    "INSERT INTO game_creature_template (entry,name,subname,display_id,level,health,faction_template,npc_flags,unit_flags,creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,money_min,money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class,mechanic_immune_mask,call_for_help_range,school_immune_mask,mana,max_level_mana,unit_class,civilian,racial_leader,damage_school,immunity_flags,traits) VALUES (295,'Fixture creature 295','Fixture subname 295',1291,30,1003,12,135,0,7,0,0,0,1.0,1000,0,0,30,1003,0,1,2,348,0,0,0,0,0,5.0,0,0,0,1,false,false,0,0,0)",
    "DELETE FROM game_creature_display WHERE entry = 295",
    "INSERT INTO game_creature_display (id,entry,display_id,scale,weight,gender,bounding_radius) VALUES (900295,295,1291,1.0,1,0,0.306)",
    "DELETE FROM game_display_combat_reach WHERE display_id = 1291",
    "INSERT INTO game_display_combat_reach (display_id,combat_reach,display_scale) VALUES (1291,1.5,1.0)",
    "DELETE FROM game_gameobject_template WHERE entry = 1731",
    "INSERT INTO game_gameobject_template (entry,type_id,display_id,name,data0,data1,gather_skill_line,respawn_secs,gather_gray,lock_id,size,money_min,money_max) VALUES (1731,3,310,'Fixture gameobject 1731',38,1502,0,0,0,0,0.5,0,0)",
    "DELETE FROM game_gameobject_client_data WHERE entry = 1731",
    "INSERT INTO game_gameobject_client_data (entry,data) VALUES (1731,0x26000000de05000000000000010000000200000004000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000)",
    "DELETE FROM game_item_client_info WHERE entry = 25",
    "INSERT INTO game_item_client_info (entry,allowable_class,allowable_race,description,ammo_type,range_mod,required_city_rank,page_language,page_material,material,area_bound,map_bound,spell_cooldown_1,spell_category_1,spell_category_cooldown_1,spell_cooldown_2,spell_category_2,spell_category_cooldown_2,spell_cooldown_3,spell_category_3,spell_category_cooldown_3,spell_cooldown_4,spell_category_4,spell_category_cooldown_4,spell_cooldown_5,spell_category_5,spell_category_cooldown_5) VALUES (25,4294967295,4294967295,'',0,0.0,0,1,0,1,0,0,-1,0,-1,-1,0,-1,-1,0,-1,-1,0,-1,0,0,0)",
    "DELETE FROM game_item_client_info WHERE entry = 6948",
    "INSERT INTO game_item_client_info (entry,allowable_class,allowable_race,description,ammo_type,range_mod,required_city_rank,page_language,page_material,material,area_bound,map_bound,spell_cooldown_1,spell_category_1,spell_category_cooldown_1,spell_cooldown_2,spell_category_2,spell_category_cooldown_2,spell_cooldown_3,spell_category_3,spell_category_cooldown_3,spell_cooldown_4,spell_category_4,spell_category_cooldown_4,spell_cooldown_5,spell_category_5,spell_category_cooldown_5) VALUES (6948,4294967295,4294967295,'',0,0.0,0,0,0,0,0,0,0,89,3600000,-1,0,-1,-1,0,-1,-1,0,-1,0,0,0)",
];
pub const ZONELESS_START: &[&str] = &[
    "DELETE FROM game_start_position WHERE race_class = 257",
    "INSERT INTO game_start_position (race_class,race,class,map_id,zone_id,x,y,z,orientation,display_id) VALUES (257,1,1,0,0,-8949.95,-132.493,83.5312,0.0,49)",
];
