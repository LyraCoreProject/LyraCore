// Every value comes from the World Source snapshot at database commit
// `464179081673cfd240f7ffe7f0daf96bca0b5a70` (highest patch at or below 10, highest build at or
// below 5875) or the 1.12 client DBCs, converted as the importer converts it.

/// Sprint (2983) for `movement_receipts`.
pub const SPRINT_STATEMENTS: &[&str] = &[
    "INSERT INTO game_spell (spell_id,name,power_type,cost,cast_time_ms,gcd_ms,cooldown_ms,range_yd,duration_ms,school_mask,dispel_type,mechanic,max_stacks,aura_interrupt,attributes,spell_level,max_level,is_negative,cast_flags,stances,family_name,family_flags,proc_flags,proc_chance,proc_charges,max_duration_ms,custom_flags,min_target_level,single_target_key,duration_index,damage_class,gcd_category,interrupt_flags,channel_interrupt_flags,prevention_type,attributes_ex,attributes_ex_2,visual_id) VALUES (2983,'Fixture spell 2983',3,0,0,0,300000,0,15000,1,0,0,0,0,65552,10,0,false,0,0,8,64,0,101,0,15000,0,0,0,8,0,0,0,0,0,32,0,6)",
    "INSERT INTO game_spell_effect (id,spell_id,effect_index,kind,base_points,die_sides,per_level,period_ms,target,radius_yd,chain_targets,trigger_spell,effect_mechanic,p0,p0_kind,p1,script_id,enters_combat,points_per_combo,bonus_coefficient) VALUES (990001,2983,0,164,50,1,0.0,0,0,0.0,0,0,0,0,6,0,0,false,0.0,0.0)",
];
