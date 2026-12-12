use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_test_support::Standalone;

pub const LIGHT_LEATHER: u32 = 2318;
pub const SKIN_LOOT_ID: u32 = 9_164_004;

pub fn give_wolf_skinning_loot(shard: &Standalone, chance_bp: u32) {
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &LIGHT_LEATHER),
            ("name", &"Light Leather"),
            ("max_stack", &20),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET skin_loot_id = {SKIN_LOOT_ID} WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.insert_row(
        "game_skinning_loot",
        &[
            ("id", &SKIN_LOOT_ID),
            ("skin_loot_id", &SKIN_LOOT_ID),
            ("item_entry", &LIGHT_LEATHER),
            ("chance_bp", &chance_bp),
            ("count", &1),
        ],
    );
}
