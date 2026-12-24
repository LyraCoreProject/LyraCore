// See conformance/README.md#corpse-interaction-and-spell-cast-data for provenance and scope.
pub const STATEMENTS: &[&str] = &[
    "DELETE FROM game_gameobject_template WHERE entry = 175611",
    "INSERT INTO game_gameobject_template (entry,type_id,display_id,name,data0,data1,gather_skill_line,respawn_secs,gather_gray,lock_id,size,money_min,money_max,flags) VALUES (175611,0,3811,'Fixture gate 175611',0,0,0,0,0,0,1.01,0,0,32)",
    "DELETE FROM game_gameobject_template WHERE entry = 175612",
    "INSERT INTO game_gameobject_template (entry,type_id,display_id,name,data0,data1,gather_skill_line,respawn_secs,gather_gray,lock_id,size,money_min,money_max,flags) VALUES (175612,0,3811,'Fixture gate 175612',0,0,0,0,0,0,0.980582,0,0,32)",
    "DELETE FROM game_gameobject_template WHERE entry = 175613",
    "INSERT INTO game_gameobject_template (entry,type_id,display_id,name,data0,data1,gather_skill_line,respawn_secs,gather_gray,lock_id,size,money_min,money_max,flags) VALUES (175613,0,3811,'Fixture gate 175613',0,0,0,0,0,0,1.01,0,0,32)",
];
