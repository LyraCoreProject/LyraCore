// See conformance/README.md#scenario-batch-s1-data for provenance and scope.
pub const STATEMENTS: &[&str] = &[
    "DELETE FROM game_graveyard WHERE id = 489",
    "INSERT INTO game_graveyard (id,map_id,x,y,z,o,name) VALUES (489,0,-3347.72,-856.713,1.05955,4.92183,'Fixture graveyard 489')",
    "INSERT INTO game_graveyard_zone (row_id,safe_loc_id,zone_id,faction) VALUES (900000,489,11,469)",
    "DELETE FROM game_spell WHERE spell_id = 8326",
    "DELETE FROM game_spell_effect WHERE spell_id = 8326",
    "INSERT INTO game_spell (spell_id,name,power_type,cost,cast_time_ms,gcd_ms,cooldown_ms,range_yd,duration_ms,school_mask,dispel_type,mechanic,max_stacks,aura_interrupt,attributes,spell_level,max_level,is_negative,cast_flags,stances,family_name,family_flags,proc_flags,proc_chance,proc_charges,max_duration_ms,custom_flags,min_target_level,single_target_key,duration_index,damage_class,gcd_category,interrupt_flags,channel_interrupt_flags,prevention_type,attributes_ex,attributes_ex_2,attributes_ex_3,visual_id) VALUES (8326,'Fixture spell 8326',0,0,0,0,0,0,4294967295,1,0,0,0,0,763363584,0,0,true,0,0,0,0,0,101,0,4294967295,0,0,0,21,0,0,0,0,0,1024,0,1048576,886)",
    "INSERT INTO game_spell_effect (id,spell_id,effect_index,kind,base_points,die_sides,per_level,period_ms,target,radius_yd,chain_targets,trigger_spell,effect_mechanic,p0,p0_kind,p1,script_id,enters_combat,points_per_combo,bonus_coefficient) VALUES (33304,8326,0,190,-20,1,0.0,0,0,0,0,0,0,0,7,95,0,false,0,0)",
    "INSERT INTO game_spell_effect (id,spell_id,effect_index,kind,base_points,die_sides,per_level,period_ms,target,radius_yd,chain_targets,trigger_spell,effect_mechanic,p0,p0_kind,p1,script_id,enters_combat,points_per_combo,bonus_coefficient) VALUES (33305,8326,1,164,25,1,0.0,0,0,0,0,0,0,0,6,0,0,false,0,0)",
    "INSERT INTO game_spell_effect (id,spell_id,effect_index,kind,base_points,die_sides,per_level,period_ms,target,radius_yd,chain_targets,trigger_spell,effect_mechanic,p0,p0_kind,p1,script_id,enters_combat,points_per_combo,bonus_coefficient) VALUES (33306,8326,2,164,25,1,0.0,0,0,0,0,0,0,4,6,0,0,false,0,1.0)",
];
