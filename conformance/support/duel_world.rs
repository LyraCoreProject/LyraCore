// See conformance/README.md#scenario-batch-s1-data for provenance and scope.
pub const STATEMENTS: &[&str] = &[
    "DELETE FROM game_gameobject_template WHERE entry = 21680",
    "INSERT INTO game_gameobject_template (entry,type_id,display_id,name,data0,data1,gather_skill_line,respawn_secs,gather_gray,lock_id,size,money_min,money_max) VALUES (21680,16,787,'Fixture gameobject 21680',0,0,0,0,0,0,1,0,0)",
    "DELETE FROM game_spell WHERE spell_id = 7266",
    "DELETE FROM game_spell_effect WHERE spell_id = 7266",
    "INSERT INTO game_spell (spell_id,name,power_type,cost,cast_time_ms,gcd_ms,cooldown_ms,range_yd,duration_ms,school_mask,dispel_type,mechanic,max_stacks,aura_interrupt,attributes,spell_level,max_level,is_negative,cast_flags,stances,family_name,family_flags,proc_flags,proc_chance,proc_charges,max_duration_ms,custom_flags,min_target_level,single_target_key,duration_index,damage_class,gcd_category,interrupt_flags,channel_interrupt_flags,prevention_type,attributes_ex,attributes_ex_2,visual_id) VALUES (7266,'Fixture spell 7266',0,0,0,0,0,10,4294967295,1,0,0,0,0,268435856,0,0,false,0,0,0,0,0,101,0,4294967295,0,0,0,21,0,0,0,0,0,525704,0,0)",
    "INSERT INTO game_spell_effect (id,spell_id,effect_index,kind,base_points,die_sides,per_level,period_ms,target,radius_yd,chain_targets,trigger_spell,effect_mechanic,p0,p0_kind,p1,script_id,enters_combat,points_per_combo,bonus_coefficient) VALUES (29064,7266,0,34,1,0,0.0,0,3,3.0,0,0,0,21680,13,0,0,false,0,0)",
    "DELETE FROM game_spell WHERE spell_id = 7267",
    "DELETE FROM game_spell_effect WHERE spell_id = 7267",
    "INSERT INTO game_spell (spell_id,name,power_type,cost,cast_time_ms,gcd_ms,cooldown_ms,range_yd,duration_ms,school_mask,dispel_type,mechanic,max_stacks,aura_interrupt,attributes,spell_level,max_level,is_negative,cast_flags,stances,family_name,family_flags,proc_flags,proc_chance,proc_charges,max_duration_ms,custom_flags,min_target_level,single_target_key,duration_index,damage_class,gcd_category,interrupt_flags,channel_interrupt_flags,prevention_type,attributes_ex,attributes_ex_2,visual_id) VALUES (7267,'Fixture spell 7267',0,0,0,0,0,0,3000,1,0,0,0,0,201326736,0,0,true,0,0,0,0,0,101,0,3000,0,0,0,27,0,0,0,0,0,132096,0,655)",
    "INSERT INTO game_spell_effect (id,spell_id,effect_index,kind,base_points,die_sides,per_level,period_ms,target,radius_yd,chain_targets,trigger_spell,effect_mechanic,p0,p0_kind,p1,script_id,enters_combat,points_per_combo,bonus_coefficient) VALUES (29068,7267,0,176,1,0,0.0,0,0,0,0,0,0,1,3,12,0,false,0,0)",
    "INSERT INTO game_createinfo_spell (id,race,class,spell_id) VALUES (900100,1,1,7266)",
    "INSERT INTO game_createinfo_spell (id,race,class,spell_id) VALUES (900101,1,1,7267)",
];
