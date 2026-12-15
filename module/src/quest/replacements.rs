//! Quest reward objects with the same location as the giver.
use crate::{
    game_gameobject,
    gameobject::{self, game_gameobject_script_start, script::ObjectSummon},
    world::Position,
};
use spacetimedb::ReducerContext;

// go_corrupted_plantAI has no partner for Songflower 174597.
fn cleansed(entry: u32) -> Option<u32> {
    Some(match entry {
        164885 => 164881,
        173324 => 173325,
        174608 => 174609,
        174684 => 174685,
        164886 => 164882,
        171939 => 171940,
        171942 => 171943,
        174594..=174596 => entry + 18,
        174598 => 174615,
        174712 | 174713 => entry + 2,
        164888 => 164883,
        173284 => 174622,
        174605..=174607 => entry + 18,
        174686 => 174687,
        164887 => 164884,
        173327 => 173326,
        174599..=174604 => entry + 17,
        174708 | 174709 => entry + 2,
        _ => return None,
    })
}

pub(crate) fn returned(ctx: &ReducerContext, object: &crate::GameObject) {
    if cleansed(object.template_entry).is_some() {
        gameobject::script::remove_owned(ctx, object.guid);
    }
}

fn replacement(entry: u32, quest: u32, map: u32, instance: u64) -> Option<ObjectSummon> {
    let (entry, seconds) = match (entry, quest, map, instance) {
        (179485, 1193, 429, 1..) => (179512, 12 * 3600),
        _ => (cleansed(entry)?, 25 * 60),
    };
    Some(ObjectSummon {
        entry,
        seconds,
        x_bits: 0,
        y_bits: 0,
        z_bits: 0,
        orientation_bits: 0,
    })
}

pub(super) fn reward(ctx: &ReducerContext, guid: u64, player: u64, quest: u32) -> bool {
    let Some(go) = ctx
        .db
        .game_gameobject()
        .guid()
        .find(guid)
        .filter(|go| !go.despawned)
    else {
        return false;
    };
    let Some(summon) = replacement(go.template_entry, quest, go.map_id, go.instance_id) else {
        // PlantQuestRewarded despawns the giver even without a mapped partner.
        if ctx
            .db
            .game_gameobject_script_start()
            .entry()
            .find(go.template_entry)
            .is_some_and(|script| script.script_name == "go_corrupted_plant")
        {
            gameobject::despawn_placement(ctx, go);
        }
        return false;
    };
    let trap = summon.entry == 179512;
    let at = Position {
        x: go.x,
        y: go.y,
        z: go.z,
        orientation: if trap { go.orientation } else { 0.0 },
    };
    let owner = if trap { player } else { guid };
    if let Err(error) = summon.place_at(ctx, (go.map_id, go.instance_id), at, owner, [0.; 4]) {
        spacetimedb::log::warn!("Quest {quest} replacement: {error}");
        if trap {
            return false;
        }
    }
    if trap {
        crate::encounter::dungeons::dire_maul::trap_repaired(ctx, go.instance_id);
        let _ = gameobject::remove_from_script(ctx, &go);
        true
    } else {
        // Zero selects the original spawn's random respawn delay. The C++ hook also
        // leaves the database reward script enabled.
        gameobject::despawn_placement(ctx, go);
        false
    }
}

#[test]
fn corrupted_plants_use_their_own_partner_and_never_invent_a_partner() {
    let partners: Vec<_> = (164885..=174713).filter_map(cleansed).collect();
    assert_eq!(partners.len(), 29);
    assert_eq!(cleansed(174597), None);
    for (entry, partner) in [
        (164885, 164881),
        (174598, 174615),
        (174604, 174621),
        (174605, 174623),
        (174709, 174711),
    ] {
        let go = replacement(entry, 0, 1, 0).unwrap();
        assert_eq!((go.entry, go.seconds), (partner, 1500));
        assert_eq!(cleansed(partner), None);
    }
}

#[test]
fn a_broken_trap_is_replaced_for_twelve_hours_only_in_dire_maul() {
    assert!(replacement(179485, 1193, 429, 0).is_none());
    assert!(replacement(179485, 1193, 0, 7).is_none());
    assert!(replacement(179485, 1194, 429, 7).is_none());
    let go = replacement(179485, 1193, 429, 7).unwrap();
    assert_eq!((go.entry, go.seconds), (179512, 43_200));
}
