mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::{type_mask, unit_flags};
use lyracore_shared::guid;
use lyracore_shared::spatial::cell_id_at;
use lyracore_shared::spell::taxonomy::{
    A_MOD_STAT, CAST_FLAG_AREA_AURA, CAST_FLAG_CHANNELED, CAST_FLAG_PET_AREA_AURA, E_SUMMON_PET,
    P_ENTRY, P_STAT_ID, SPELL_ATTR_PASSIVE, STAT_STR, TOTEM_TYPE, T_SELF, T_TARGET_ALLY,
};
use support::{actor, number, Standalone};

const CHARACTER: u64 = 1;
const GROUP: u64 = 13_740;
const CHARACTER_FACTION: u32 = 13_741;
const RADIUS_YD: f32 = 30.0;
// Devotion Aura 465 shape: effect 35 on the caster and permanent; two ranks form a chain.
const PARTY_AURA: u32 = 5_137_401;
/// A SQL time that no test reaches.
const NEVER: &str = "'2100-01-01T00:00:00Z'";
const PARTY_AURA_POINTS: i32 = 25;
const LOW_RANK: u32 = 5_137_402;
const LOW_RANK_POINTS: i32 = 10;
const HIGH_RANK: u32 = 5_137_403;
const HIGH_RANK_POINTS: i32 = 40;
const HIGH_RANK_LEVEL: u8 = 30;
const PET_AURA: u32 = 5_137_404;
// Strength of Earth 8076 and 8162 shape: two ranks of one name with no chain.
const WEAK_TOTEM_AURA: u32 = 5_137_405;
const WEAK_TOTEM_POINTS: i32 = 10;
const STRONG_TOTEM_AURA: u32 = 5_137_406;
const STRONG_TOTEM_POINTS: i32 = 20;
// Tauren Nature Resistance 20551 shape: a passive of the party Aura's name and no chain.
const RACIAL: u32 = 5_137_407;
const RACIAL_POINTS: i32 = 7;
const TIMED_AURA: u32 = 5_137_408;
const PERMANENT_MS: u32 = u32::MAX;
const TIMED_MS: u32 = 60_000;
const SUMMON_PET: u32 = 5_137_409;
// Tranquility 740 shape: a channelled party Aura, effect 35 on the caster.
const CHANNELLED_AURA: u32 = 5_137_410;
// CMSG_PET_ACTION data 0x07000003: a command action carrying COMMAND_DISMISS.
const DISMISS: &str = "117440515";
const TOTEM: u64 = guid::compose(guid::UNIT, 13_742);
const TRANSFER: &str = "513740";
// A second of the 50 ms virtual clock: ten area Aura passes and one tick_auras pass.
const AURA_PASS_TICKS: &str = "20";
const ONE_AREA_AURA_PASS_TICKS: &str = "2";
const PACK_LEADER: u64 = guid::compose(guid::UNIT, 13_744);
const PACKMATE: u64 = guid::compose(guid::UNIT, 13_745);
// Far past the cells a Character keeps awake.
const ASLEEP_YD: f32 = 1_000.0;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_the_caster_can_cancel_a_party_aura() {
    let shard = stage("party-aura-cancel-owner");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, PARTY_AURA);
    pass(&shard);

    assert_cancel_refused(&shard, member, PARTY_AURA);
    shard.assert_call(
        "gw_cancel_aura",
        &[&actor(CHARACTER), &PARTY_AURA.to_string()],
    );
    assert!(auras(&shard, CHARACTER).is_empty());
    assert!(auras(&shard, member).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_possessed_caster_cannot_cancel_a_buff() {
    let shard = stage("party-aura-cancel-possessed");
    cast(&shard, CHARACTER, PARTY_AURA);
    add_unit_flag(&shard, CHARACTER, unit_flags::POSSESSED);
    assert_cancel_refused(&shard, CHARACTER, PARTY_AURA);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_missing_spell_definition_prevents_aura_cancellation() {
    let shard = stage("party-aura-cancel-missing");
    cast(&shard, CHARACTER, PARTY_AURA);
    shard.assert_sql(&format!(
        "DELETE FROM game_spell WHERE spell_id = {PARTY_AURA}"
    ));
    assert_cancel_refused(&shard, CHARACTER, PARTY_AURA);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_recipient_can_cancel_an_ordinary_buff_but_only_the_caster_can_end_a_channel() {
    let shard = stage("cancel-target-buff");
    let member = character(&shard, "Member", 5.0);
    for (spell, flags) in [(TIMED_AURA, 0), (CHANNELLED_AURA, CAST_FLAG_CHANNELED)] {
        shard.assert_sql(&format!(
            "UPDATE game_spell SET cast_flags = {flags}, range_yd = 30 WHERE spell_id = {spell}"
        ));
        shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET target = {T_TARGET_ALLY} WHERE spell_id = {spell}"
        ));
        shard.assert_call(
            "debug_force_cast_at",
            &[
                &CHARACTER.to_string(),
                &spell.to_string(),
                &member.to_string(),
            ],
        );
        assert!(auras(&shard, CHARACTER).is_empty());
        assert_eq!(
            auras(&shard, member),
            vec![(spell, CHARACTER, PARTY_AURA_POINTS)]
        );
        let caller = if spell == CHANNELLED_AURA {
            assert_cancel_refused(&shard, member, spell);
            CHARACTER
        } else {
            member
        };
        shard.assert_call("gw_cancel_aura", &[&actor(caller), &spell.to_string()]);
        assert!(auras(&shard, member).is_empty());
    }
}

fn assert_cancel_refused(shard: &Standalone, caller: u64, spell: u32) {
    let before = auras(shard, caller);
    assert!(before.iter().any(|aura| aura.0 == spell));
    assert!(!shard
        .call("gw_cancel_aura", &[&actor(caller), &spell.to_string()])
        .status
        .success());
    assert_eq!(auras(shard, caller), before);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_party_member_holds_the_aura_in_range_and_loses_it_out_of_range() {
    let shard = stage("party-aura-range");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, PARTY_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, member),
        vec![(PARTY_AURA, CHARACTER, PARTY_AURA_POINTS)],
        "vmangos AreaAura::Update gives a Subgroup member in range the caster's Aura"
    );

    let (_, x, _, _) = caster_position(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {} WHERE guid = {member}",
        x + 2.0 * RADIUS_YD
    ));
    pass(&shard);
    assert!(
        auras(&shard, member).is_empty(),
        "a member past the radius loses the copy"
    );

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {x} WHERE guid = {member}"
    ));
    pass(&shard);
    assert_eq!(auras(&shard, member).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_duel_between_subgroup_members_ends_a_copy_they_already_share() {
    const ACTIVE: u8 = 2;
    let shard = stage("party-aura-duel");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, PARTY_AURA);
    pass(&shard);
    assert_eq!(auras(&shard, member).len(), 1);

    shard.insert_row(
        "game_duel",
        &[
            ("id", &1),
            ("initiator_guid", &CHARACTER),
            ("challenged_guid", &member),
            ("state", &ACTIVE),
        ],
    );
    pass(&shard);
    assert!(auras(&shard, member).is_empty());
    shard.assert_sql("DELETE FROM game_duel WHERE id = 1");
    pass(&shard);
    assert_eq!(auras(&shard, member).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_copy_goes_when_its_holder_dies_and_returns_with_life() {
    let shard = stage("party-aura-death");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, PARTY_AURA);
    pass(&shard);
    let copy = vec![(PARTY_AURA, CHARACTER, PARTY_AURA_POINTS)];
    assert_eq!(auras(&shard, member), copy);

    shard.assert_call("debug_set_health", &[&member.to_string(), "0"]);
    assert!(auras(&shard, member).is_empty(), "death ends the copy");
    pass(&shard);
    assert!(
        auras(&shard, member).is_empty(),
        "a dead member gets no copy"
    );

    shard.assert_call("debug_set_health", &[&member.to_string(), "1"]);
    pass(&shard);
    assert_eq!(auras(&shard, member), copy);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_member_who_changes_subgroup_loses_the_aura() {
    let shard = stage("party-aura-subgroup");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, PARTY_AURA);
    for (subgroup, copies) in [(0, 1), (1, 0), (0, 1)] {
        shard.assert_sql(&format!(
            "UPDATE game_group_member SET raid_slot = {subgroup} WHERE character_guid = {member}"
        ));
        pass(&shard);
        assert_eq!(auras(&shard, member).len(), copies, "subgroup {subgroup}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_holder_takes_the_higher_rank_that_a_new_level_allows() {
    let shard = stage("party-aura-level-up");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, HIGH_RANK);
    for (level, rank, points) in [
        (10, LOW_RANK, LOW_RANK_POINTS),
        (HIGH_RANK_LEVEL - 10, HIGH_RANK, HIGH_RANK_POINTS),
    ] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET level = {level} WHERE guid = {member}"
        ));
        pass(&shard);
        assert_eq!(
            auras(&shard, member),
            vec![(rank, CHARACTER, points)],
            "level {level}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stronger_aura_that_arrives_later_replaces_a_held_copy() {
    let shard = stage("party-aura-stronger");
    // The stronger Aura does not reach the weaker caster, whose own Aura would else take the copy
    // with it.
    let shaman = character(&shard, "Shaman", 50.0);
    let mate = character(&shard, "Mate", 25.0);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60 WHERE guid = {shaman}"
    ));
    group(&shard, &[CHARACTER, shaman, mate]);
    cast(&shard, CHARACTER, WEAK_TOTEM_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, mate),
        vec![(WEAK_TOTEM_AURA, CHARACTER, WEAK_TOTEM_POINTS)]
    );

    cast(&shard, shaman, STRONG_TOTEM_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, mate),
        vec![(STRONG_TOTEM_AURA, shaman, STRONG_TOTEM_POINTS)]
    );
    assert_eq!(
        auras(&shard, CHARACTER),
        vec![(WEAK_TOTEM_AURA, CHARACTER, WEAK_TOTEM_POINTS)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_called_beside_a_holder_gets_its_own_copy() {
    let shard = stage("party-aura-late-pet");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, PARTY_AURA);
    pass(&shard);
    assert_eq!(auras(&shard, member).len(), 1);

    for owner in [CHARACTER, member] {
        let pet = creature(&shard, pet_guid(owner), owner, 6.0);
        pass(&shard);
        assert_eq!(
            auras(&shard, pet),
            vec![(PARTY_AURA, CHARACTER, PARTY_AURA_POINTS)],
            "the pet of {owner}, who holds the Aura already"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_member_who_leaves_the_group_loses_the_aura() {
    let shard = stage("party-aura-leave");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, PARTY_AURA);
    pass(&shard);
    assert_eq!(auras(&shard, member).len(), 1);

    shard.assert_sql(&format!(
        "DELETE FROM game_group_member WHERE character_guid = {member}"
    ));
    pass(&shard);
    assert!(auras(&shard, member).is_empty());
    assert_eq!(
        auras(&shard, CHARACTER),
        vec![(PARTY_AURA, CHARACTER, PARTY_AURA_POINTS)],
        "the caster keeps its own Aura"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn removing_the_casters_aura_removes_every_copy_at_once() {
    let shard = stage("party-aura-cancel");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, PARTY_AURA);
    pass(&shard);
    assert_eq!(auras(&shard, member).len(), 1);

    shard.assert_call(
        "debug_shed_spell_auras",
        &[&CHARACTER.to_string(), &PARTY_AURA.to_string()],
    );
    assert!(
        auras(&shard, member).is_empty(),
        "the copy goes with the caster's Aura, before the next pass"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_totem_buffs_its_owners_party_and_its_own_aura_does_nothing() {
    let shard = stage("party-aura-totem");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET creature_type = {TOTEM_TYPE} WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let totem = creature(&shard, TOTEM, CHARACTER, 3.0);
    cast(&shard, totem, PARTY_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, totem),
        vec![(PARTY_AURA, totem, 0)],
        "vmangos AreaAura gives a totem's own party Aura SPELL_AURA_NONE"
    );
    for unit in [CHARACTER, member] {
        assert_eq!(
            auras(&shard, unit),
            vec![(PARTY_AURA, totem, PARTY_AURA_POINTS)],
            "the totem's owner and the owner's Subgroup hold the totem's Aura"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lower_level_member_gets_the_rank_fit_for_their_level() {
    let shard = stage("party-aura-rank");
    let member = character(&shard, "Member", 5.0);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 10 WHERE guid = {member}"
    ));
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, HIGH_RANK);
    pass(&shard);
    assert_eq!(
        auras(&shard, member),
        vec![(LOW_RANK, CHARACTER, LOW_RANK_POINTS)],
        "vmangos SelectAuraRankForLevel: rank 2 needs level {}, so a level 10 member gets rank 1",
        HIGH_RANK_LEVEL - 10
    );
    assert_eq!(
        auras(&shard, CHARACTER),
        vec![(HIGH_RANK, CHARACTER, HIGH_RANK_POINTS)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pets_party_aura_reaches_its_owner_without_a_group() {
    let shard = stage("party-aura-pet-caster");
    let pet = creature(&shard, pet_guid(CHARACTER), CHARACTER, 3.0);
    cast(&shard, pet, PARTY_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, CHARACTER),
        vec![(PARTY_AURA, pet, PARTY_AURA_POINTS)],
        "Blood Pact 6307 shape: with no Group the imp's Aura reaches its owner"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_area_aura_reaches_only_its_owner() {
    let shard = stage("pet-aura-owner");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    let pet = creature(&shard, pet_guid(CHARACTER), CHARACTER, 3.0);
    cast(&shard, pet, PET_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, CHARACTER),
        vec![(PET_AURA, pet, PARTY_AURA_POINTS)]
    );
    assert_cancel_refused(&shard, CHARACTER, PET_AURA);
    assert!(
        auras(&shard, member).is_empty(),
        "vmangos AREA_AURA_PET reaches the owner and no Subgroup member"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_casters_of_one_unchained_aura_leave_the_stronger_copy_and_it_stays() {
    let shard = stage("party-aura-two-casters");
    let shaman = character(&shard, "Shaman", 5.0);
    let mate = character(&shard, "Mate", 10.0);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60 WHERE guid = {shaman}"
    ));
    group(&shard, &[CHARACTER, shaman, mate]);
    cast(&shard, CHARACTER, WEAK_TOTEM_AURA);
    cast(&shard, shaman, STRONG_TOTEM_AURA);
    for _ in 0..3 {
        pass(&shard);
        assert_eq!(
            auras(&shard, mate),
            vec![(STRONG_TOTEM_AURA, shaman, STRONG_TOTEM_POINTS)],
            "the higher-level rank of one name stays on the member on every pass"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_copy_keeps_a_passive_of_the_same_name_from_another_chain() {
    let shard = stage("party-aura-racial");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, member, RACIAL);
    cast(&shard, CHARACTER, PARTY_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, member),
        vec![
            (PARTY_AURA, CHARACTER, PARTY_AURA_POINTS),
            (RACIAL, member, RACIAL_POINTS)
        ],
        "vmangos RemoveNoStackAurasDueToAuraHolder keeps a passive of another spell chain"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flagged_member_gets_no_copy_from_an_unflagged_caster() {
    let shard = stage("party-aura-pvp");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    add_unit_flag(&shard, member, unit_flags::PVP);
    cast(&shard, CHARACTER, PARTY_AURA);
    pass(&shard);
    assert!(
        auras(&shard, member).is_empty(),
        "vmangos AreaAura::Update: a PvP-flagged member needs a flagged caster"
    );

    add_unit_flag(&shard, CHARACTER, unit_flags::PVP);
    pass(&shard);
    assert_eq!(
        auras(&shard, member),
        vec![(PARTY_AURA, CHARACTER, PARTY_AURA_POINTS)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dead_members_pet_gets_no_copy() {
    let shard = stage("party-aura-dead-owner");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    let pet = creature(&shard, pet_guid(member), member, 6.0);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = true, health = 0 WHERE guid = {member}"
    ));
    cast(&shard, CHARACTER, PARTY_AURA);
    pass(&shard);
    assert!(
        auras(&shard, pet).is_empty(),
        "vmangos adds a member's pet only when the member passes the checks"
    );

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = false, health = 100 WHERE guid = {member}"
    ));
    pass(&shard);
    assert_eq!(
        auras(&shard, pet),
        vec![(PARTY_AURA, CHARACTER, PARTY_AURA_POINTS)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_recast_moves_every_copys_expiry_with_the_casters_aura() {
    let shard = stage("party-aura-refresh");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, TIMED_AURA);
    pass(&shard);
    let first = expiry(&shard, CHARACTER, TIMED_AURA);
    assert_eq!(expiry(&shard, member, TIMED_AURA), first);

    pass(&shard);
    cast(&shard, CHARACTER, TIMED_AURA);
    pass(&shard);
    let refreshed = expiry(&shard, CHARACTER, TIMED_AURA);
    assert_ne!(refreshed, first);
    assert_eq!(expiry(&shard, member, TIMED_AURA), refreshed);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_copy_whose_source_is_not_on_this_shard_goes() {
    let shard = stage("party-aura-orphan");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, PARTY_AURA);
    pass(&shard);
    assert_eq!(auras(&shard, member).len(), 1);

    shard.assert_sql("DELETE FROM game_area_aura_source");
    pass(&shard);
    assert!(auras(&shard, member).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_transfer_moves_own_auras_and_leaves_copies_behind() {
    let source = stage("party-aura-transfer-source");
    let mut destination = Standalone::start("party-aura-transfer-destination");
    destination.publish_module();
    destination.assert_call("claim_operator", &[]);
    destination.assert_call("install_guid_range", &["1000000000"]);
    let paladin = character(&source, "Paladin", 5.0);
    group(&source, &[CHARACTER, paladin]);
    cast(&source, paladin, PARTY_AURA);
    cast(&source, CHARACTER, PET_AURA);
    pass(&source);
    assert_eq!(
        auras(&source, CHARACTER),
        vec![
            (PARTY_AURA, paladin, PARTY_AURA_POINTS),
            (PET_AURA, CHARACTER, PARTY_AURA_POINTS)
        ]
    );

    source.assert_call(
        "begin_transfer",
        &[
            TRANSFER,
            &actor(CHARACTER),
            "0",
            "0",
            "1200",
            "1200",
            "50",
            "0",
            "true",
        ],
    );
    let out = source.query_rows(&format!(
        "SELECT blob FROM game_transfer_out WHERE transfer_id = {TRANSFER}"
    ));
    let blob = serde_json::to_string(out[0]["blob"].strip_prefix("0x").unwrap()).unwrap();
    destination.assert_call("import_character_blob", &[TRANSFER, &blob, &actor("0")]);
    assert_eq!(
        auras(&destination, CHARACTER),
        vec![(PET_AURA, CHARACTER, PARTY_AURA_POINTS)],
        "a copy stays with its source's Shard; vmangos drops a copy whose caster is gone"
    );
    source.assert_call("confirm_import", &[TRANSFER, &actor("0")]);
    source.assert_call("finish_transfer", &[TRANSFER, &actor("0")]);
    assert!(
        auras(&source, CHARACTER).is_empty(),
        "the copy left behind goes with the departed Character"
    );
    assert!(source
        .query_rows("SELECT aura_id FROM game_area_aura_copy")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_resummoned_pet_starts_without_its_aura_and_a_new_cast_reaches_its_owner() {
    let shard = stage("party-aura-resummon");
    let summon = || {
        cast(&shard, CHARACTER, SUMMON_PET);
        let pet = support::live_pet_guid(&shard, CHARACTER).unwrap();
        set_faction(&shard, pet, CHARACTER_FACTION);
        pet
    };
    let pet = summon();
    cast(&shard, pet, PARTY_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, CHARACTER),
        vec![(PARTY_AURA, pet, PARTY_AURA_POINTS)]
    );

    shard.assert_call("debug_pet_command", &[&CHARACTER.to_string(), DISMISS, "0"]);
    pass(&shard);
    assert!(
        auras(&shard, CHARACTER).is_empty(),
        "a dismissed pet's copy goes"
    );

    let pet = summon();
    pass(&shard);
    assert!(
        auras(&shard, CHARACTER).is_empty(),
        "vmangos removes a summoned pet's Auras when it is dismissed, so none returns"
    );

    cast(&shard, pet, PARTY_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, CHARACTER),
        vec![(PARTY_AURA, pet, PARTY_AURA_POINTS)],
        "the resummoned pet's new Aura is a source again"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channelled_party_aura_runs_on_when_a_members_copy_goes() {
    let shard = stage("party-aura-channel");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    cast(&shard, CHARACTER, CHANNELLED_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, member),
        vec![(CHANNELLED_AURA, CHARACTER, PARTY_AURA_POINTS)]
    );

    let (_, x, _, _) = caster_position(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {} WHERE guid = {member}",
        x + 2.0 * RADIUS_YD
    ));
    pass(&shard);
    assert!(auras(&shard, member).is_empty());
    assert_eq!(
        auras(&shard, CHARACTER),
        vec![(CHANNELLED_AURA, CHARACTER, PARTY_AURA_POINTS)],
        "Deliberate Deviation an_area_aura_copy_never_ends_the_channel: the channel runs on"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_sleeping_creature_spreads_its_party_aura_when_it_wakes() {
    let shard = stage("creature-aura-waking");
    pack(&shard);
    teleport_character(&shard, ASLEEP_YD);
    cast(&shard, PACK_LEADER, PARTY_AURA);
    pass(&shard);
    assert!(
        auras(&shard, PACKMATE).is_empty(),
        "vmangos updates no area Aura in an inactive cell"
    );

    teleport_character(&shard, -ASLEEP_YD);
    // The Aura pass starts the area Aura pass again.
    pass(&shard);
    shard.assert_call("debug_advance_roll_batch", &[ONE_AREA_AURA_PASS_TICKS]);
    assert_eq!(
        auras(&shard, PACKMATE),
        vec![(PARTY_AURA, PACK_LEADER, PARTY_AURA_POINTS)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_formation_aura_follows_a_spawn_copy_and_its_summon_until_a_scripted_leave() {
    let shard = stage("creature-aura-formation");
    pack(&shard);
    let source = guid::compose(guid::UNIT, 13_746);
    let summon = creature(&shard, guid::compose(guid::UNIT, 13_747), PACKMATE, 7.0);
    shard.insert_row(
        "game_patrol_member",
        &[
            ("creature_guid", &PACK_LEADER),
            ("leader_guid", &PACK_LEADER),
        ],
    );
    shard.insert_row(
        "game_creature_spawn",
        &[
            ("guid", &PACKMATE),
            ("source_guid", &source),
            ("respawn_at", &NEVER),
            ("despawn_at", &NEVER),
        ],
    );
    shard.insert_row(
        "game_creature_formation",
        &[("source_guid", &source), ("leader_guid", &PACK_LEADER)],
    );
    cast(&shard, PACK_LEADER, PARTY_AURA);
    pass(&shard);
    let copy = vec![(PARTY_AURA, PACK_LEADER, PARTY_AURA_POINTS)];
    assert_eq!(auras(&shard, PACKMATE), copy);
    assert_eq!(auras(&shard, summon), copy);
    assert!(auras(&shard, CHARACTER).is_empty());

    shard.insert_row(
        "game_patrol_member",
        &[("creature_guid", &PACKMATE), ("leader_guid", &0)],
    );
    pass(&shard);
    assert!(auras(&shard, PACKMATE).is_empty());
    assert!(auras(&shard, summon).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_active_creature_spreads_its_party_aura_with_nobody_near() {
    let shard = stage("creature-aura-active");
    pack(&shard);
    shard.insert_row(
        "game_creature_ai_state",
        &[
            ("creature_guid", &PACK_LEADER),
            ("active_object", &true),
            ("wakes_cells", &false),
        ],
    );
    teleport_character(&shard, ASLEEP_YD);
    cast(&shard, PACK_LEADER, PARTY_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, PACKMATE),
        vec![(PARTY_AURA, PACK_LEADER, PARTY_AURA_POINTS)]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn copies_go_at_once_when_a_sleeping_creature_loses_its_aura_or_dies() {
    let shard = stage("creature-aura-asleep-end");
    pack(&shard);
    let spread_then_sleep = || {
        cast(&shard, PACK_LEADER, PARTY_AURA);
        pass(&shard);
        teleport_character(&shard, ASLEEP_YD);
        pass(&shard);
        assert_eq!(
            auras(&shard, PACKMATE),
            vec![(PARTY_AURA, PACK_LEADER, PARTY_AURA_POINTS)],
            "a sleeping pack keeps the copies it has"
        );
    };
    spread_then_sleep();
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&PACK_LEADER.to_string(), &PARTY_AURA.to_string()],
    );
    assert!(auras(&shard, PACKMATE).is_empty());

    teleport_character(&shard, -ASLEEP_YD);
    spread_then_sleep();
    shard.assert_call(
        "debug_kill_creature",
        &[&CHARACTER.to_string(), &PACK_LEADER.to_string()],
    );
    assert!(auras(&shard, PACKMATE).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_who_leaves_a_creature_asleep_loses_its_copy() {
    let shard = stage("creature-aura-left-behind");
    pack(&shard);
    cast(&shard, PACK_LEADER, PARTY_AURA);
    pass(&shard);
    assert_eq!(
        auras(&shard, CHARACTER),
        vec![(PARTY_AURA, PACK_LEADER, PARTY_AURA_POINTS)],
        "the Character shares the creature's faction template"
    );

    teleport_character(&shard, ASLEEP_YD);
    shard.assert_call("debug_advance_roll_batch", &[ONE_AREA_AURA_PASS_TICKS]);
    assert!(auras(&shard, CHARACTER).is_empty());
}

/// Two creatures of the Character's faction template that no Character owns.
fn pack(shard: &Standalone) {
    creature(shard, PACK_LEADER, 0, 3.0);
    creature(shard, PACKMATE, 0, 6.0);
}

fn teleport_character(shard: &Standalone, yards: f32) {
    let (map_id, x, y, z) = caster_position(shard);
    shard.assert_call(
        "debug_teleport",
        &[
            &CHARACTER.to_string(),
            &map_id.to_string(),
            &(x + yards).to_string(),
            &y.to_string(),
            &z.to_string(),
            "0",
        ],
    );
}

fn stage(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60 WHERE guid = {CHARACTER}"
    ));
    shard.insert_row(
        "game_faction_template",
        &[
            ("id", &CHARACTER_FACTION),
            ("faction", &CHARACTER_FACTION),
            ("faction_group", &1),
            ("friend_group", &1),
            ("enemy_group", &2),
        ],
    );
    set_faction(&shard, CHARACTER, CHARACTER_FACTION);
    for fixture in &FIXTURES {
        insert_area_aura(&shard, fixture);
    }
    insert_summon_pet(&shard);
    for (spell_id, prev_spell, rank) in [(LOW_RANK, 0, 1), (HIGH_RANK, LOW_RANK, 2)] {
        shard.insert_row(
            "game_spell_chain",
            &[
                ("spell_id", &spell_id),
                ("prev_spell", &prev_spell),
                ("first_spell", &LOW_RANK),
                ("rank", &rank),
                ("req_spell", &0),
            ],
        );
    }
    shard
}

struct Fixture {
    spell_id: u32,
    // Ranks of one spell share its name, as Spell.dbc gives them.
    name: &'static str,
    spell_level: u8,
    points: i32,
    cast_flags: u32,
    attributes: u32,
    duration_ms: u32,
}

const FIXTURES: [Fixture; 9] = [
    area_fixture(PARTY_AURA, "Area aura fixture", 1, PARTY_AURA_POINTS),
    area_fixture(LOW_RANK, "Area aura fixture ranks", 1, LOW_RANK_POINTS),
    area_fixture(
        HIGH_RANK,
        "Area aura fixture ranks",
        HIGH_RANK_LEVEL,
        HIGH_RANK_POINTS,
    ),
    Fixture {
        cast_flags: CAST_FLAG_AREA_AURA | CAST_FLAG_PET_AREA_AURA,
        ..area_fixture(PET_AURA, "Area aura fixture pet", 1, PARTY_AURA_POINTS)
    },
    area_fixture(
        WEAK_TOTEM_AURA,
        "Area aura fixture totem",
        10,
        WEAK_TOTEM_POINTS,
    ),
    area_fixture(
        STRONG_TOTEM_AURA,
        "Area aura fixture totem",
        24,
        STRONG_TOTEM_POINTS,
    ),
    Fixture {
        cast_flags: 0,
        attributes: SPELL_ATTR_PASSIVE,
        ..area_fixture(RACIAL, "Area aura fixture", 1, RACIAL_POINTS)
    },
    Fixture {
        duration_ms: TIMED_MS,
        ..area_fixture(TIMED_AURA, "Area aura fixture timed", 1, PARTY_AURA_POINTS)
    },
    Fixture {
        cast_flags: CAST_FLAG_AREA_AURA | CAST_FLAG_CHANNELED,
        duration_ms: TIMED_MS,
        ..area_fixture(
            CHANNELLED_AURA,
            "Area aura fixture channel",
            1,
            PARTY_AURA_POINTS,
        )
    },
];

/// A permanent party Strength Aura on its caster that reaches units within `RADIUS_YD`.
const fn area_fixture(spell_id: u32, name: &'static str, spell_level: u8, points: i32) -> Fixture {
    Fixture {
        spell_id,
        name,
        spell_level,
        points,
        cast_flags: CAST_FLAG_AREA_AURA,
        attributes: 0,
        duration_ms: PERMANENT_MS,
    }
}

fn insert_area_aura(shard: &Standalone, fixture: &Fixture) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &fixture.spell_id),
            ("name", &fixture.name),
            ("range_yd", &0),
            ("is_negative", &false),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
            ("duration_ms", &fixture.duration_ms),
            ("spell_level", &fixture.spell_level),
            ("cast_flags", &fixture.cast_flags),
            ("attributes", &fixture.attributes),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(fixture.spell_id, 0)),
            ("spell_id", &fixture.spell_id),
            ("kind", &A_MOD_STAT),
            ("target", &T_SELF),
            ("base_points", &fixture.points),
            ("radius_yd", &RADIUS_YD),
            ("p_0", &i32::from(STAT_STR)),
            ("p_0_kind", &P_STAT_ID),
        ],
    );
}

/// A Warlock-style summon of a wolf pet at the caster's `pet_guid_for` guid.
fn insert_summon_pet(shard: &Standalone) {
    let name = "Area aura fixture summon";
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SUMMON_PET),
            ("name", &name),
            ("range_yd", &0),
            ("is_negative", &false),
            ("gcd_ms", &0),
            ("cooldown_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SUMMON_PET, 0)),
            ("spell_id", &SUMMON_PET),
            ("kind", &E_SUMMON_PET),
            ("target", &T_SELF),
            ("p_0", &TEST_WOLF_ENTRY),
            ("p_0_kind", &P_ENTRY),
        ],
    );
}

/// A Character of the fixture Account `offset` yards along +x from the caster.
fn character(shard: &Standalone, name: &str, offset: f32) -> u64 {
    let quoted = format!("\"{name}\"");
    shard.assert_call(
        "create_character",
        &["1", &quoted, "1", "1", "0", "0", "0", "0", "0", "0"],
    );
    let guid: u64 = number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))[0],
        "guid",
    );
    let (map_id, x, y, z) = caster_position(shard);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = {map_id}, x = {}, y = {y}, z = {z} WHERE guid = {guid}",
        x + offset
    ));
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    set_faction(shard, guid, CHARACTER_FACTION);
    guid
}

/// A player's pet, as `pet_guid_for` names it.
fn pet_guid(owner: u64) -> u64 {
    guid::character_pet(owner)
}

/// A creature of `owner` `offset` yards along +x from the caster.
fn creature(shard: &Standalone, creature_guid: u64, owner: u64, offset: f32) -> u64 {
    let (map_id, x, y, z) = caster_position(shard);
    let no_identity = format!("0x{}", "00".repeat(32));
    shard.insert_row(
        "game_world_entity",
        &[
            ("guid", &creature_guid),
            ("owner_identity", &no_identity),
            ("map_id", &map_id),
            ("x", &(x + offset)),
            ("y", &y),
            ("z", &z),
            ("cell", &cell_id_at(x + offset, y)),
            ("type_mask", &type_mask::CREATURE),
            ("entry", &TEST_WOLF_ENTRY),
            ("scale_x", &1.0f32),
            ("level", &60),
            ("health", &100),
            ("max_health", &100),
            ("faction_template", &CHARACTER_FACTION),
            ("owner_guid", &owner),
        ],
    );
    creature_guid
}

fn group(shard: &Standalone, members: &[u64]) {
    shard.insert_row(
        "game_group",
        &[("group_id", &GROUP), ("leader_guid", &members[0])],
    );
    let no_identity = format!("0x{}", "00".repeat(32));
    for (id, character_guid) in (GROUP * 1_000..).zip(members) {
        shard.insert_row(
            "game_group_member",
            &[
                ("id", &id),
                ("group_id", &GROUP),
                ("character_guid", character_guid),
                ("owner_identity", &no_identity),
            ],
        );
    }
}

fn cast(shard: &Standalone, caster: u64, spell_id: u32) {
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &caster.to_string(),
            &spell_id.to_string(),
            &caster.to_string(),
        ],
    );
}

fn pass(shard: &Standalone) {
    shard.assert_call("debug_advance_roll_batch", &[AURA_PASS_TICKS]);
}

/// The fixture Auras `target` holds, as (spell, caster, amount), in spell order.
fn auras(shard: &Standalone, target: u64) -> Vec<(u32, u64, i32)> {
    let mut held: Vec<(u32, u64, i32)> = shard
        .query_rows(&format!(
            "SELECT spell_id, caster_guid, amount FROM game_aura WHERE target_guid = {target}"
        ))
        .iter()
        .map(|row| {
            (
                number(row, "spell_id"),
                number(row, "caster_guid"),
                number(row, "amount"),
            )
        })
        .filter(|&(spell_id, _, _)| (PARTY_AURA..=CHANNELLED_AURA).contains(&spell_id))
        .collect();
    held.sort_unstable();
    held
}

fn caster_position(shard: &Standalone) -> (u32, f32, f32, f32) {
    let row = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    (
        number(&row, "map_id"),
        number(&row, "x"),
        number(&row, "y"),
        number(&row, "z"),
    )
}

fn set_faction(shard: &Standalone, guid: u64, faction: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
    ));
}

fn add_unit_flag(shard: &Standalone, guid: u64, flag: u32) {
    let row = shard
        .query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {guid}",
        number::<u32>(&row, "unit_flags") | flag
    ));
}

fn expiry(shard: &Standalone, target: u64, spell_id: u32) -> String {
    shard
        .query_rows(&format!(
            "SELECT expires_at FROM game_aura WHERE target_guid = {target} AND spell_id = {spell_id}"
        ))
        .remove(0)["expires_at"]
        .clone()
}

fn health_of(shard: &Standalone, unit: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {unit}"
        ))[0],
        "health",
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn grounding_redirects_one_party_hit_and_withdraws_every_copy() {
    use lyracore_shared::spell::taxonomy::{
        A_FLAG, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT, CAST_FLAG_IGNORE_RESISTANCES,
        E_DAMAGE, T_TARGET_ENEMY,
    };
    const BOLT: u32 = 5_137_411;
    let shard = stage("party-grounding");
    let member = character(&shard, "Member", 5.0);
    group(&shard, &[CHARACTER, member]);
    shard.assert_sql(&format!("UPDATE game_creature_template SET creature_type = {TOTEM_TYPE} WHERE entry = {TEST_WOLF_ENTRY}"));
    let totem = creature(&shard, TOTEM, CHARACTER, 3.0);
    let enemy = hostile_caster(&shard);
    shard.assert_sql(&format!("UPDATE game_world_entity SET health = 1000, max_health = 1000, level = 60 WHERE guid = {member}"));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET proc_charges = 1 WHERE spell_id = {PARTY_AURA}"
    ));
    shard.assert_sql(&format!("UPDATE game_spell_effect SET kind = {A_FLAG}, p_0 = 0, p_1 = 96 WHERE spell_id = {PARTY_AURA}"));
    let flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT | CAST_FLAG_IGNORE_RESISTANCES;
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &BOLT),
            ("name", &"Groundable bolt"),
            ("range_yd", &30),
            ("damage_class", &1),
            ("school_mask", &4),
            ("is_negative", &true),
            ("cast_flags", &flags),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(BOLT, 0)),
            ("spell_id", &BOLT),
            ("kind", &E_DAMAGE),
            ("base_points", &20),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    cast(&shard, totem, PARTY_AURA);
    pass(&shard);
    let bolt = || {
        shard.assert_call(
            "debug_cast_at",
            &[&enemy.to_string(), &BOLT.to_string(), &member.to_string()],
        )
    };
    for unit in [totem, CHARACTER, member] {
        assert_eq!(auras(&shard, unit).len(), 1);
    }
    bolt();
    assert_eq!(health_of(&shard, member), 1000);
    assert_eq!(health_of(&shard, totem), 80);
    for unit in [totem, CHARACTER, member] {
        assert!(auras(&shard, unit).is_empty());
    }
    bolt();
    assert_eq!(health_of(&shard, member), 980);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn soul_link_transfers_a_percentage_to_the_caster() {
    use lyracore_shared::spell::taxonomy::A_FLAG;
    let shard = stage("soul-link-transfer");
    let pet = creature(&shard, pet_guid(CHARACTER), CHARACTER, 3.0);
    let enemy = hostile_caster(&shard);
    shard.assert_sql("UPDATE game_world_entity SET health = 1000, max_health = 1000, godmode = false WHERE guid = 1");
    shard.assert_sql(&format!("UPDATE game_spell_effect SET kind = {A_FLAG}, p_0 = 127, p_1 = 81, base_points = 30 WHERE spell_id = {PET_AURA}"));
    cast(&shard, pet, PET_AURA);
    pass(&shard);
    assert_eq!(auras(&shard, CHARACTER), vec![(PET_AURA, pet, 30)]);
    shard.assert_call("debug_apply_damage", &["1", "100", &enemy.to_string()]);
    assert_eq!(
        (health_of(&shard, CHARACTER), health_of(&shard, pet)),
        (930, 70),
        "master and pet health after the hostile hit"
    );
}

fn hostile_caster(shard: &Standalone) -> u64 {
    let enemy = creature(shard, guid::compose(guid::UNIT, 13_743), 0, 6.0);
    let hostile = CHARACTER_FACTION + 1;
    shard.insert_row(
        "game_faction_template",
        &[
            ("id", &hostile),
            ("faction", &hostile),
            ("faction_group", &2),
            ("enemy_group", &1),
        ],
    );
    set_faction(shard, enemy, hostile);
    enemy
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn switching_paladin_auras_removes_its_copies_and_keeps_the_other_paladins_aura() {
    let shard = stage("paladin-aura-party");
    let other = character(&shard, "Other", 5.0);
    group(&shard, &[CHARACTER, other]);
    for spell in [PARTY_AURA, LOW_RANK, TIMED_AURA] {
        shard.assert_sql(&format!(
            "UPDATE game_spell SET family_name = 10 WHERE spell_id = {spell}"
        ));
    }
    cast(&shard, CHARACTER, PARTY_AURA);
    cast(&shard, other, LOW_RANK);
    pass(&shard);
    let retained = (LOW_RANK, other, LOW_RANK_POINTS);
    for member in [CHARACTER, other] {
        assert_eq!(
            auras(&shard, member),
            vec![(PARTY_AURA, CHARACTER, PARTY_AURA_POINTS), retained]
        );
    }
    cast(&shard, CHARACTER, TIMED_AURA);
    assert_eq!(auras(&shard, other), vec![retained]);
    pass(&shard);
    for member in [CHARACTER, other] {
        assert_eq!(
            auras(&shard, member),
            vec![retained, (TIMED_AURA, CHARACTER, PARTY_AURA_POINTS)]
        );
    }
}
