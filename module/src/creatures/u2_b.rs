//! Stormwind's waypoint groups are temporary. Justin and Aedis disband them at
//! stops, then the next join reuses the same residents at their authored offsets.
use super::patrol::{CreatureFormation, FORMATION_MOVE};
use crate::WorldEntity;
use spacetimedb::{table, ReducerContext, Table};

#[table(accessor = game_patrol_member, index(accessor = by_leader, btree(columns = [leader_guid])))]
pub struct PatrolMember {
    #[primary_key]
    pub creature_guid: u64,
    pub leader_guid: u64,
    pub distance: f32,
    pub angle: f32,
}
crate::outside_table_catalog!(game_patrol_member);

impl PatrolMember {
    fn slot(self) -> CreatureFormation {
        CreatureFormation {
            source_guid: self.creature_guid,
            leader_guid: self.leader_guid,
            distance: self.distance,
            angle: self.angle,
            options: FORMATION_MOVE,
            respawn_in_formation: false,
        }
    }
}

pub(super) fn join(
    ctx: &ReducerContext,
    member: WorldEntity,
    leader: WorldEntity,
    offset: super::eventai::FollowInstruction,
) -> Result<(), String> {
    if member.is_player() || leader.is_player() || member.guid == leader.guid {
        return Err("patrol needs two distinct creatures".into());
    }
    let members = ctx.db.game_patrol_member();
    if members.creature_guid().find(member.guid).is_none() {
        members.insert(PatrolMember {
            creature_guid: member.guid,
            leader_guid: leader.guid,
            distance: f32::from_bits(offset.offset_bits),
            angle: f32::from_bits(offset.angle_bits),
        });
    }
    Ok(())
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    let members = ctx.db.game_patrol_member();
    members.creature_guid().delete(guid);
    members.by_leader().delete(guid);
}

pub(super) fn formation(ctx: &ReducerContext, member: &WorldEntity) -> Option<CreatureFormation> {
    if !matches!(member.entry, 1370 | 1371 | 1477) {
        return None;
    }
    let slot = ctx
        .db
        .game_patrol_member()
        .creature_guid()
        .find(member.guid)?;
    crate::pass::unit(ctx, slot.leader_guid)
        .filter(|u| {
            !u.dead && crate::helpers::in_same_partition(u, member.map_id, member.instance_id)
        })
        .map(|_| slot.slot())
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
        }
        .slot();
        assert_eq!((slot.source_guid, slot.leader_guid), (member, leader));
        assert_eq!((slot.distance, slot.angle), (distance, angle));
        assert_eq!(slot.options, 1);
        assert!(!slot.respawn_in_formation);
    }
}
