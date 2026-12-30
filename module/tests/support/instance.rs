use lyracore_test_support::{Field, Standalone};

pub fn insert_area_portal(
    shard: &Standalone,
    trigger: u32,
    from: u32,
    to: u32,
    [x, y, z]: [f32; 3],
) {
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &trigger),
            ("map_id", &from),
            ("x", &0.0f32),
            ("y", &0.0f32),
            ("z", &0.0f32),
            ("radius", &5.0f32),
        ],
    );
    shard.insert_row(
        "game_areatrigger_teleport",
        &[
            ("trigger_id", &trigger),
            ("target_map", &to),
            ("x", &x),
            ("y", &y),
            ("z", &z),
            ("o", &0.0f32),
            ("name", &"Fixture entrance"),
        ],
    );
}

pub fn enter_trigger(shard: &Standalone, guid: u64, trigger: u32) {
    shard.assert_call(
        "debug_enter_areatrigger",
        &[&guid.to_string(), &trigger.to_string()],
    );
}

pub fn insert_ghost_spell(shard: &Standalone) {
    use lyracore_shared::spell::taxonomy::{
        A_FLAG, A_MOD_SPEED, P_FLAG, P_SPEED_KIND, SPEED_MOVE, SPEED_SWIM,
    };

    insert_aura_spell(
        shard,
        8326,
        "Ghost",
        &[
            (A_FLAG, -20, 0, P_FLAG),
            (A_MOD_SPEED, 25, i32::from(SPEED_MOVE), P_SPEED_KIND),
            (A_MOD_SPEED, 25, i32::from(SPEED_SWIM), P_SPEED_KIND),
        ],
    );
}

pub fn insert_aura_spell(
    shard: &Standalone,
    spell: u32,
    name: &str,
    effects: &[(u8, i32, i32, u8)],
) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &name),
            ("duration_ms", &4294967295u64),
            ("school_mask", &1),
        ],
    );
    for (index, (kind, amount, parameter, parameter_kind)) in effects.iter().copied().enumerate() {
        let id = (spell as u64) * 4 + index as u64;
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &id),
                ("spell_id", &spell),
                ("effect_index", &index),
                ("kind", &kind),
                ("base_points", &amount),
                ("die_sides", &1),
                ("p_0", &parameter),
                ("p_0_kind", &parameter_kind),
            ],
        );
    }
}

pub fn insert_instance_map(
    shard: &Standalone,
    map: u32,
    name: &str,
    map_type: u32,
    player_limit: u32,
    reset_delay: Option<u32>,
) {
    let mut fields: Vec<Field<'_>> = vec![
        ("id", &map),
        ("internal_name", &"Fixture"),
        ("name", &name),
        ("map_type", &map_type),
        ("player_limit", &player_limit),
    ];
    if let Some(ref delay) = reset_delay {
        fields.push(("reset_delay", delay));
    }
    shard.insert_row("game_map", &fields);
}
