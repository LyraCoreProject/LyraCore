// Every value comes from the World Source snapshot at database commit
// `464179081673cfd240f7ffe7f0daf96bca0b5a70` (highest patch at or below 10, highest build at or
// below 5875) or the 1.12 client DBCs, converted as the importer converts it.

/// Sprint (2983) for `movement_receipts`.
pub const SPRINT_STATEMENTS: &[&str] = &[
    "INSERT INTO game_spell (spell_id,name,power_type,cost,cast_time_ms,gcd_ms,cooldown_ms,range_yd,duration_ms,school_mask,dispel_type,mechanic,max_stacks,aura_interrupt,attributes,spell_level,max_level,is_negative,cast_flags,stances,family_name,family_flags,proc_flags,proc_chance,proc_charges,max_duration_ms,custom_flags,min_target_level,single_target_key,duration_index,damage_class,gcd_category,interrupt_flags,channel_interrupt_flags,prevention_type,attributes_ex,attributes_ex_2,visual_id) VALUES (2983,'Fixture spell 2983',3,0,0,0,300000,0,15000,1,0,0,0,0,65552,10,0,false,0,0,8,64,0,101,0,15000,0,0,0,8,0,0,0,0,0,32,0,6)",
    "INSERT INTO game_spell_effect (id,spell_id,effect_index,kind,base_points,die_sides,per_level,period_ms,target,radius_yd,chain_targets,trigger_spell,effect_mechanic,p0,p0_kind,p1,script_id,enters_combat,points_per_combo,bonus_coefficient) VALUES (990001,2983,0,164,50,1,0.0,0,0,0.0,0,0,0,0,6,0,0,false,0.0,0.0)",
];

/// Summon Felsteed (5784) and the Felsteed it rides, for `mount_flourish`.
pub const FELSTEED_STATEMENTS: &[&str] = &[
    // The rider's mana: a level 40 human warlock.
    "DELETE FROM game_level_stats WHERE race_class_level = 67880",
    "INSERT INTO game_level_stats (race_class_level,race,class,level,strength,agility,stamina,intellect,spirit) VALUES (67880,1,9,40,34,37,46,72,78)",
    "DELETE FROM game_class_level_stats WHERE class_level = 2344",
    "INSERT INTO game_class_level_stats (class_level,class,level,base_health,base_mana) VALUES (2344,9,40,634,923)",
    "INSERT INTO game_spell (spell_id,name,power_type,cost,cast_time_ms,gcd_ms,cooldown_ms,range_yd,duration_ms,school_mask,dispel_type,mechanic,max_stacks,aura_interrupt,attributes,spell_level,max_level,is_negative,cast_flags,stances,family_name,family_flags,proc_flags,proc_chance,proc_charges,max_duration_ms,custom_flags,min_target_level,single_target_key,duration_index,damage_class,gcd_category,interrupt_flags,channel_interrupt_flags,prevention_type,attributes_ex,attributes_ex_2,visual_id) VALUES (5784,'Fixture spell 5784',0,100,3000,1500,0,0,4294967295,32,0,21,0,0,269582336,40,0,false,0,0,0,0,0,101,0,4294967295,0,0,0,21,1,133,15,0,1,131072,0,656)",
    "INSERT INTO game_spell_effect (id,spell_id,effect_index,kind,base_points,die_sides,per_level,period_ms,target,radius_yd,chain_targets,trigger_spell,effect_mechanic,p0,p0_kind,p1,script_id,enters_combat,points_per_combo,bonus_coefficient) VALUES (990002,5784,0,179,0,0,0.0,0,0,0.0,0,0,0,304,14,0,0,false,0.0,0.0),(990003,5784,1,164,60,1,0.0,0,0,0.0,0,0,0,3,6,0,0,false,0.0,0.0),(990004,5784,2,15,0,0,0.0,0,0,0.0,0,0,0,0,0,0,0,false,0.0,0.0)",
    "INSERT INTO game_creature_template (entry,name,subname,display_id,level,health,faction_template,npc_flags,unit_flags,creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,money_min,money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class) VALUES (304,'Fixture creature 304','',2346,1,1,35,0,0,3,0,0,0,1.0,2000,0,2,1,1,0,0,0,0,0,0,0,0)",
];

/// AreaTrigger 2230, Ragefire Chasm's entrance, for `portal_entry`.
pub const PORTAL_STATEMENTS: &[&str] = &[
    "INSERT INTO game_area_trigger (id,map_id,x,y,z,radius,box_length,box_width,box_height,box_yaw) VALUES (2230,1,1818.4,-4427.26,-10.4478,0.0,21.69,11.83,21.22,0.576)",
    "INSERT INTO game_areatrigger_teleport (trigger_id,target_map,x,y,z,o,name,condition_id) VALUES (2230,389,0.797643,-8.23429,-15.5288,4.71239,'Ragefire Chasm - Entrance',0)",
    "INSERT INTO game_areatrigger_requirement (trigger_id,required_level,message) VALUES (2230,8,'You must be at least level 8 to enter.')",
];

/// The two innkeepers of `home_binding`.
pub const INNKEEPER_STATEMENTS: &[&str] = &[
    "DELETE FROM game_creature_template WHERE entry = 295",
    "DELETE FROM game_creature_template WHERE entry = 6740",
    "INSERT INTO game_creature_template (entry,name,subname,display_id,level,health,faction_template,npc_flags,unit_flags,creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,money_min,money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class) VALUES (295,'Fixture creature 295','',1291,30,1,12,135,0,7,0,0,0,0.0,1000,0,0,30,1,0,0,0,0,0,0,0,0),(6740,'Fixture creature 6740','',5444,30,1,12,135,0,7,0,0,0,0.0,1000,0,0,30,1,0,0,0,0,0,0,0,0)",
    "DELETE FROM game_item_template WHERE entry = 6948",
    "INSERT INTO game_item_template (entry,class,subclass,name,display_id,quality,inventory_type,item_level,required_level,max_durability,buy_price,sell_price,max_stack,damage_min,damage_max,delay_ms,stat_strength,stat_agility,stat_stamina,stat_intellect,stat_spirit,stat_crit,stat_hit,stat_armor,block_value,restores_power,spellid_1,spelltrigger_1,spellid_2,spelltrigger_2,container_slots,sheath,bonding,holy_res,fire_res,nature_res,frost_res,shadow_res,arcane_res,spellid_3,spelltrigger_3,spellid_4,spelltrigger_4,spellid_5,spelltrigger_5,required_skill,required_skill_rank,required_reputation_faction,required_reputation_rank,max_count,item_flags,page_text,start_quest,bag_family,buy_count,food_type,allowed_class,allowed_race,random_property,spellppmrate_1,spellppmrate_2,spellppmrate_3,spellppmrate_4,spellppmrate_5) VALUES (6948,15,0,'Fixture item 6948',6418,1,0,1,0,0,0,0,1,0.0,0.0,0,0,0,0,0,0,0,0,0,0,false,8690,0,0,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,64,0,0,0,1,0,1503,255,0,0.0,0.0,0.0,0.0,0.0)",
    // The reference Character already holds a Hearthstone, so the bind creates none.
    "INSERT INTO game_start_item (id,race_class,item_entry,count) VALUES (25706,257,6948,1)",
];
