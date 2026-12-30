//! Scripted group changes belong to one map copy. Keep the imported formation intact.
use super::patrol::{game_creature_formation, CreatureFormation, FORMATION_MOVE};
use crate::{game_creature_spawn, game_world_entity, WorldEntity};
use spacetimedb::{table, ReducerContext, Table};

#[table(
    accessor = game_patrol_member,
    name = "volatile_game_patrol_member",
    index(accessor = by_leader, btree(columns = [leader_guid])),
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct PatrolMember {
    #[primary_key]
    pub creature_guid: u64,
    /// Zero hides an authored membership after a leave or disband.
    pub leader_guid: u64,
    pub distance: f32,
    pub angle: f32,
    #[default(0)]
    pub instance_id: u64,
    #[default(0)]
    pub source_guid: u64,
    #[default(1)]
    pub options: u32,
    #[default(false)]
    pub respawn_in_formation: bool,
}
crate::outside_table_catalog!(game_patrol_member);

impl PatrolMember {
    fn slot(self) -> CreatureFormation {
        CreatureFormation {
            source_guid: if self.source_guid == 0 {
                self.creature_guid
            } else {
                self.source_guid
            },
            leader_guid: self.leader_guid,
            distance: self.distance,
            angle: self.angle,
            options: self.options,
            respawn_in_formation: self.respawn_in_formation,
        }
    }
}

fn local(ctx: &ReducerContext, instance: u64, source: u64) -> Option<u64> {
    let spawns = ctx.db.game_creature_spawn();
    if let Some(copy) = spawns
        .by_source_guid()
        .filter(source)
        .find(|s| s.instance_id == instance)
    {
        return Some(copy.guid);
    }
    // Never write a missing instance copy's override onto the open-world source.
    if let Some(spawn) = spawns.guid().find(source) {
        return (spawn.instance_id == instance).then_some(source);
    }
    crate::pass::unit(ctx, source)
        .filter(|unit| unit.instance_id == instance)
        .map(|unit| unit.guid)
}

fn source(ctx: &ReducerContext, guid: u64) -> u64 {
    ctx.db
        .game_creature_spawn()
        .guid()
        .find(guid)
        .as_ref()
        .map_or(guid, super::source_of)
}

pub(crate) fn slot(ctx: &ReducerContext, guid: u64) -> Option<CreatureFormation> {
    let spawn = ctx.db.game_creature_spawn().guid().find(guid);
    slot_at(ctx, guid, spawn.as_ref())
}

pub(super) fn slot_at(
    ctx: &ReducerContext,
    guid: u64,
    spawn: Option<&crate::CreatureSpawn>,
) -> Option<CreatureFormation> {
    effective_slot(
        ctx.db.game_patrol_member().creature_guid().find(guid),
        || spawn.is_some_and(|spawn| super::students::unlinked(ctx, spawn)),
        || super::patrol::imported_slot(ctx, super::source_of(spawn?)),
    )
}

// A scripted leave shadows the imported group until this map copy is cleared.
fn effective_slot(
    change: Option<PatrolMember>,
    broken_up: impl FnOnce() -> bool,
    imported: impl FnOnce() -> Option<CreatureFormation>,
) -> Option<CreatureFormation> {
    match change {
        None if broken_up() => None,
        None => imported(),
        Some(row) => (row.leader_guid != 0).then(|| row.slot()),
    }
}

pub(crate) fn members(ctx: &ReducerContext, instance: u64, leader: u64) -> Vec<CreatureFormation> {
    let changes = ctx.db.game_patrol_member();
    let mut rows: Vec<_> = ctx
        .db
        .game_creature_formation()
        .by_leader()
        .filter(leader)
        .filter(|row| {
            local(ctx, instance, row.source_guid)
                .is_some_and(|guid| changes.creature_guid().find(guid).is_none())
        })
        .collect();
    rows.extend(
        changes
            .by_leader()
            .filter(leader)
            .filter(|row| row.instance_id == instance)
            .map(PatrolMember::slot),
    );
    rows.sort_unstable_by_key(|row| row.source_guid);
    rows
}

/// Whether a script changed the group of this creature.
pub(super) fn changed(ctx: &ReducerContext, guid: u64) -> bool {
    let changes = ctx.db.game_patrol_member();
    changes.creature_guid().find(guid).is_some()
}

fn store(ctx: &ReducerContext, instance_id: u64, row: CreatureFormation) {
    let Some(creature_guid) = local(ctx, instance_id, row.source_guid) else {
        return;
    };
    let changes = ctx.db.game_patrol_member();
    changes.creature_guid().delete(creature_guid);
    changes.insert(PatrolMember {
        creature_guid,
        instance_id,
        source_guid: row.source_guid,
        leader_guid: row.leader_guid,
        distance: row.distance,
        angle: row.angle,
        options: row.options,
        respawn_in_formation: row.respawn_in_formation,
    });
}

fn reset_motion(ctx: &ReducerContext, guid: u64) {
    if let Some(mut unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|unit| !unit.dead)
    {
        super::eventai::movement::initialize_group_motion(ctx, guid);
        super::leg::stop(ctx, &mut unit);
        unit.update(ctx);
    }
}

pub(super) fn join(
    ctx: &ReducerContext,
    member: WorldEntity,
    target: WorldEntity,
    offset: super::eventai::FollowInstruction,
    options: u32,
) -> Result<(), String> {
    if member.is_player() || target.is_player() {
        return Err("group needs two creatures".into());
    }
    if slot(ctx, member.guid).is_some() {
        return Ok(());
    }
    let instance = member.instance_id;
    let target_slot = slot(ctx, target.guid);
    let leader = target_slot
        .as_ref()
        .map_or_else(|| source(ctx, target.guid), |s| s.leader_guid);
    let id = source(ctx, member.guid);
    let rows = if target_slot.is_some() {
        members(ctx, instance, leader)
    } else {
        Vec::new()
    };
    let (rows, combined) = add_member(rows, leader, id, offset, options);
    for row in rows {
        store(ctx, instance, row);
    }
    if combined & FORMATION_MOVE != 0 {
        reset_motion(ctx, member.guid);
    }
    Ok(())
}

fn add_member(
    mut rows: Vec<CreatureFormation>,
    leader: u64,
    id: u64,
    offset: super::eventai::FollowInstruction,
    options: u32,
) -> (Vec<CreatureFormation>, u32) {
    if !rows.iter().any(|r| r.source_guid == leader) {
        rows.push(CreatureFormation {
            source_guid: leader,
            leader_guid: leader,
            distance: 0.0,
            angle: 0.0,
            options: 0,
            respawn_in_formation: false,
        });
    }
    if id != leader {
        rows.push(CreatureFormation {
            source_guid: id,
            leader_guid: leader,
            distance: f32::from_bits(offset.offset_bits),
            angle: f32::from_bits(offset.angle_bits),
            options,
            respawn_in_formation: options & FORMATION_MOVE != 0,
        });
    }
    // AddMember ORs flags into the group. RemoveMember never subtracts them.
    let combined = rows.iter().fold(0, |flags, row| flags | row.options);
    for row in &mut rows {
        row.options = combined;
    }
    (rows, combined)
}

fn departing_members(
    slot: CreatureFormation,
    group: impl FnOnce(u64) -> Vec<CreatureFormation>,
) -> Vec<CreatureFormation> {
    if slot.source_guid == slot.leader_guid {
        group(slot.leader_guid)
    } else {
        vec![slot]
    }
}

pub(super) fn leave(ctx: &ReducerContext, member: WorldEntity) -> Result<(), String> {
    if member.is_player() {
        return Err("group leave needs a creature".into());
    }
    let Some(slot) = slot(ctx, member.guid) else {
        return Ok(());
    };
    let instance = member.instance_id;
    let disband = slot.source_guid == slot.leader_guid;
    let departing = departing_members(slot, |leader| members(ctx, instance, leader));
    for mut row in departing {
        let Some(guid) = local(ctx, instance, row.source_guid) else {
            continue;
        };
        if disband && row.moves_in_formation() && guid != member.guid {
            reset_motion(ctx, guid);
        }
        if ctx
            .db
            .game_creature_formation()
            .source_guid()
            .find(row.source_guid)
            .is_some()
        {
            row.leader_guid = 0;
            store(ctx, instance, row);
        } else {
            ctx.db.game_patrol_member().creature_guid().delete(guid);
        }
    }
    Ok(())
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    // A persistent spawn keeps its group across death and respawn.
    if ctx.db.game_creature_spawn().guid().find(guid).is_some() {
        return;
    }
    let members = ctx.db.game_patrol_member();
    members.creature_guid().delete(guid);
    members.by_leader().delete(guid);
}

pub(crate) fn clear(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_patrol_member().by_instance().delete(instance);
}

#[test]
fn stormwind_patrol_slots_preserve_each_offset_without_linking_combat() {
    for (member, leader, distance, angle) in [
        (79817, 79815, 2.19769, 1.9),
        (79816, 79815, 2.19769, 4.50248),
        (79753, 79752, 1.1, 1.57),
    ] {
        let slot = PatrolMember {
            creature_guid: member,
            leader_guid: leader,
            distance,
            angle,
            instance_id: 0,
            source_guid: 0,
            options: 1,
            respawn_in_formation: false,
        }
        .slot();
        assert_eq!((slot.source_guid, slot.leader_guid), (member, leader));
        assert_eq!((slot.distance, slot.angle), (distance, angle));
        assert_eq!(slot.options, 1);
        assert!(!slot.respawn_in_formation);
    }
}

#[test]
fn joining_a_member_shares_options_but_keeps_each_respawn_offset() {
    let offset = super::eventai::FollowInstruction {
        offset_bits: 2.5_f32.to_bits(),
        angle_bits: (-1.0_f32).to_bits(),
        random_angle: false,
    };
    let (first, _) = add_member(Vec::new(), 100, 101, offset, 1);
    let leader = first[1].leader_guid;
    let (mut rows, flags) = add_member(first, leader, 102, offset, 0x82);
    assert_eq!(flags, 0x83);
    assert_eq!(rows.len(), 3);
    assert!(rows
        .iter()
        .all(|row| row.leader_guid == 100 && row.options == flags));
    assert!(rows[1].respawn_in_formation);
    assert!(!rows[2].respawn_in_formation);
    assert_eq!((rows[1].distance, rows[1].angle), (2.5, -1.0));
    rows.retain(|row| row.source_guid != 101);
    assert!(rows.iter().all(CreatureFormation::moves_in_formation));
}

#[test]
fn only_the_original_leader_disbands_the_whole_formation() {
    let slot = |id| CreatureFormation {
        source_guid: id,
        leader_guid: 10,
        distance: 0.0,
        angle: 0.0,
        options: 3,
        respawn_in_formation: false,
    };
    let group = |leader| {
        assert_eq!(leader, 10);
        vec![slot(10), slot(11), slot(12)]
    };
    let departed = |id| {
        departing_members(slot(id), group)
            .into_iter()
            .map(|row| row.source_guid)
            .collect::<Vec<_>>()
    };
    assert_eq!(departed(11), [11]);
    assert_eq!(departed(10), [10, 11, 12]);
}

#[test]
fn scripted_join_and_leave_override_the_condition_leader_for_one_copy() {
    let changed = |leader_guid| PatrolMember {
        creature_guid: 3001,
        source_guid: 101,
        instance_id: 3,
        leader_guid,
        distance: 0.0,
        angle: 0.0,
        options: 2,
        respawn_in_formation: false,
    };
    let imported = || Some(changed(100).slot());
    let slot = |change| effective_slot(change, || false, imported);
    assert_eq!(slot(None).unwrap().leader_guid, 100);
    assert!(slot(Some(changed(0))).is_none());
    let joined = slot(Some(changed(200))).unwrap();
    assert_eq!((joined.source_guid, joined.leader_guid), (101, 200));
    let departing = departing_members(joined, |_| panic!("a follower cannot disband the group"));
    assert_eq!(departing.len(), 1);
    assert_eq!(departing[0].source_guid, 101);
}

// A room that breaks up a group writes none of the rows that end a note.
#[test]
fn a_group_broken_up_by_its_room_concerns_no_creature_with_a_standing_note() {
    let joined = |leader_guid| PatrolMember {
        creature_guid: 3001,
        source_guid: 101,
        instance_id: 3,
        leader_guid,
        distance: 0.0,
        angle: 0.0,
        options: 2,
        respawn_in_formation: false,
    };
    for change in [None, Some(0), Some(200)] {
        for imported in [None, Some(joined(100).slot())] {
            let group = |broken_up| effective_slot(change.map(joined), || broken_up, || imported);
            let (before, after) = (group(false), group(true));
            assert!(after.is_none() || after == before, "a room only removes");
            assert_eq!(super::quiet::can_stand(before.as_ref()), before.is_none());
        }
    }
}
