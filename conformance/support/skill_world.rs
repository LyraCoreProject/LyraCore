// See conformance/README.md#skill-unlearning-data for provenance and scope.
pub const STATEMENTS: &[&str] = &[
    "DELETE FROM game_spell WHERE spell_id = 2575",
    "DELETE FROM game_spell_effect WHERE spell_id = 2575",
    "INSERT INTO game_spell (spell_id,name,power_type,cost,cast_time_ms,gcd_ms,cooldown_ms,range_yd,duration_ms,school_mask,dispel_type,mechanic,max_stacks,aura_interrupt,attributes,spell_level,max_level,is_negative,cast_flags,stances,family_name,family_flags,proc_flags,proc_chance,proc_charges,max_duration_ms,custom_flags,min_target_level,single_target_key,duration_index,damage_class,gcd_category,interrupt_flags,channel_interrupt_flags,prevention_type,attributes_ex,attributes_ex_2,visual_id) VALUES (2575,'Fixture spell 2575',0,0,3200,0,0,5,0,1,0,0,0,0,65680,0,0,false,0,0,0,0,0,101,0,0,0,0,0,0,0,0,31,0,0,0,0,93)",
    "INSERT INTO game_spell_effect (id,spell_id,effect_index,kind,base_points,die_sides,per_level,period_ms,target,radius_yd,chain_targets,trigger_spell,effect_mechanic,p0,p0_kind,p1,script_id,enters_combat,points_per_combo,bonus_coefficient) VALUES (10301,2575,1,57,1,1,0.0,0,2,0.0,0,0,0,186,18,0,0,false,0.0,-1.0)",
    "DELETE FROM game_skill_ability WHERE id = 1568",
    "INSERT INTO game_skill_ability (id,spell_id,skill_line,race_mask,class_mask,min_skill,acquire_method,gray,green,training_points) VALUES (1568,2580,186,0,0,1,1,0,0,0)",
    "DELETE FROM game_skill_ability WHERE id = 1569",
    "INSERT INTO game_skill_ability (id,spell_id,skill_line,race_mask,class_mask,min_skill,acquire_method,gray,green,training_points) VALUES (1569,2575,186,0,0,1,0,0,0,0)",
    "DELETE FROM game_skill_ability WHERE id = 1597",
    "INSERT INTO game_skill_ability (id,spell_id,skill_line,race_mask,class_mask,min_skill,acquire_method,gray,green,training_points) VALUES (1597,2656,186,0,0,1,1,0,0,0)",
    "DELETE FROM game_skill_ability WHERE id = 3324",
    "INSERT INTO game_skill_ability (id,spell_id,skill_line,race_mask,class_mask,min_skill,acquire_method,gray,green,training_points) VALUES (3324,2657,186,0,0,1,1,70,25,0)",
    "DELETE FROM game_skill_availability WHERE id = 29",
    "INSERT INTO game_skill_availability (id,skill_line,race_mask,class_mask,flags,min_level) VALUES (29,186,511,1503,160,0)",
];
