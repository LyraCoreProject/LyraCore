use lyracore_protocol::codec;
use spacetimedb::{ReducerContext, Table};
use std::collections::HashMap;

use super::game_native_player;
use crate::aoi::WORLD_ENTITY;
use crate::group::{ActiveGroup, ActiveGroups};
use crate::{game_world_entity, WorldEntity};

/// A regeneration tick has already cleared pending health and cannot change Group membership.
#[derive(Clone, Copy)]
pub(crate) enum Change {
    Ordinary,
    Regeneration { groups: ActiveGroups },
}

/// A unit's health as each viewer sees it, read once for any number of viewers.
pub(super) struct VisibleHealth {
    health: u32,
    max_health: u32,
    raw_viewers: Vec<u64>,
}

impl VisibleHealth {
    pub(super) fn of(ctx: &ReducerContext, unit: &WorldEntity) -> Self {
        Self {
            health: unit.health,
            max_health: unit.max_health,
            raw_viewers: raw_viewers(ctx, health_owner(ctx, unit), unit, Change::Ordinary),
        }
    }

    pub(super) fn is_hidden_from_all_but(&self, guid: u64) -> bool {
        self.raw_viewers.iter().all(|&viewer| viewer == guid)
    }

    /// A viewer outside the unit's raid sees health as a percent of a maximum of 100, unless it
    /// holds an Empathy Aura on the unit.
    /// This follows vmangos Object::BuildValuesUpdate and Player::CanSeeHealthOf.
    pub(super) fn to(&self, viewer: u64) -> (u32, u32) {
        if self.raw_viewers.contains(&viewer) {
            (self.health, self.max_health)
        } else {
            hidden_health(self.health, self.max_health)
        }
    }
}

/// Sends `unit`'s health and maximum health to each viewer as `VisibleHealth::to` shows them.
pub(crate) fn send(ctx: &ReducerContext, unit: &WorldEntity) {
    send_change(ctx, unit, Change::Ordinary);
}

pub(crate) fn send_change(ctx: &ReducerContext, unit: &WorldEntity, change: Change) {
    send_fields(ctx, unit, change, false, codec::build_health_values);
}

pub(crate) fn send_maximum(ctx: &ReducerContext, unit: &WorldEntity) {
    send_fields(ctx, unit, Change::Ordinary, true, |guid, _, maximum| {
        let mut fields = codec::update_mask::UpdateMaskValues::new();
        fields.set_u32(codec::update_mask::idx::UNIT_MAXHEALTH, maximum);
        codec::build_values_update_raw(guid, &fields)
    });
}

fn send_fields(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    change: Change,
    maximum_only: bool,
    packet: impl Fn(u64, u32, u32) -> (u16, Vec<u8>),
) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let _recipients = super::hold_recipients();
    let owner = health_owner(ctx, unit);
    let exclude_connection = owner
        .and_then(|owner| super::recipient(ctx, owner))
        .map(|session| session.connection_id);
    let (health, max_health) = hidden_health(unit.health, unit.max_health);
    let (opcode, body) = packet(unit.guid, health, max_health);
    super::visibility::broadcast_aoi(
        ctx,
        super::NativeAoi {
            layer: WORLD_ENTITY,
            entity_guid: unit.guid,
            exclude_connection,
        },
        opcode,
        body,
    );
    let viewers = raw_viewers(ctx, owner, unit, change);
    if viewers.is_empty() {
        return;
    }
    let (opcode, body) = packet(unit.guid, unit.health, unit.max_health);
    // The raw packet follows the AOI percent, so a group member keeps the raw value.
    for viewer in viewers {
        if crate::aoi::sees_unit(ctx, viewer, unit.guid) && !super::is_world_porting(ctx, viewer) {
            if viewer == unit.guid
                && super::owner::queue_fields(viewer, |fields| {
                    use codec::update_mask::idx;
                    if !maximum_only {
                        fields.set_u32(idx::UNIT_HEALTH, unit.health);
                    }
                    fields.set_u32(idx::UNIT_MAXHEALTH, unit.max_health);
                })
            {
                continue;
            }
            super::send_raw_to_character(ctx, viewer, opcode, body.clone());
        }
    }
}

/// Refresh health, faction and player flags for group members and their controlled units.
pub(crate) fn group_changed(ctx: &ReducerContext, characters: impl IntoIterator<Item = u64>) {
    characters.into_iter().for_each(group_refresh(ctx));
}

/// Use after all membership writes, while the roster and World Sessions stay fixed.
pub(super) fn group_refresh(ctx: &ReducerContext) -> impl FnMut(u64) + '_ {
    use crate::loot::tag::game_creature_loot_tag_group;
    let native = ctx.db.game_native_player().count() != 0;
    let tapped = native && ctx.db.game_creature_loot_tag_group().count() != 0;
    let recipients = super::hold_recipients();
    let recipient = |viewer| {
        super::recipient(ctx, viewer)
            .filter(|session| !session.world_porting)
            .map(|session| session.connection_id)
    };
    let groups = ActiveGroups::read(ctx);
    let mut rosters = HashMap::new();
    let mut leaders = HashMap::new();
    let mut sight = crate::aoi::PartySight::default();
    let reads = crate::pass::hold_reads();
    use codec::update_mask::{idx, UpdateMaskValues};
    let entities = ctx.db.game_world_entity();
    move |guid| {
        let _hold = (&reads, &recipients);
        sight.refresh(ctx, guid);
        if !native {
            return;
        }
        if tapped {
            if let Some(connection) = recipient(guid) {
                super::loot::refresh_taps(ctx, guid, connection);
            }
        }
        let character = entities.guid().find(guid);
        for unit in character
            .into_iter()
            .chain(entities.by_owner_guid().filter(guid))
            .chain(crate::spell::charm::commanded_character(ctx, guid))
        {
            let mut fields = UpdateMaskValues::new();
            fields.set_u32(idx::UNIT_FACTIONTEMPLATE, unit.faction_template);
            let owner = health_owner(ctx, &unit);
            let (group, extra) = health_audience(ctx, owner, &unit, || groups);
            let flags = unit.is_player().then(|| {
                use crate::group::game_group;
                // A charmed Character keeps its own leadership flag.
                let own = if owner == Some(unit.guid) {
                    group
                } else {
                    groups.of(ctx, unit.guid)
                };
                let leads = match own {
                    Some(ActiveGroup::Group(id)) => {
                        let leader = leaders.entry(id).or_insert_with(|| {
                            ctx.db
                                .game_group()
                                .group_id()
                                .find(id)
                                .map(|row| row.leader_guid)
                        });
                        *leader == Some(unit.guid)
                    }
                    Some(ActiveGroup::BattlegroundRaid { .. }) => {
                        crate::battleground::leads_raid(ctx, unit.guid)
                    }
                    None => false,
                };
                super::view::player_flags_with_leader(ctx, &unit, leads)
            });
            // ForceValuesUpdateAtIndex coalesces the changed fields. Each viewer
            // receives just one version, including on the transition out of a party.
            let members = group.map(|group| {
                rosters.entry(group).or_insert_with(|| {
                    group
                        .members(ctx)
                        .into_iter()
                        .collect::<std::collections::HashSet<_>>()
                })
            });
            let mut packets = [[None, None], [None, None]];
            for viewer in crate::aoi::unit_viewers_in_order(ctx, unit.guid) {
                let Some(connection) = recipient(viewer) else {
                    continue;
                };
                let member = members.as_ref().is_some_and(|m| m.contains(&viewer));
                let (health, maximum) = if member || extra.contains(&viewer) {
                    (unit.health, unit.max_health)
                } else {
                    hidden_health(unit.health, unit.max_health)
                };
                let raw = (health, maximum) == (unit.health, unit.max_health);
                let shown = flags.map(|flags| {
                    super::view::VisiblePlayerFlags::for_mate(
                        flags,
                        member && owner != Some(viewer),
                    )
                });
                let masked = shown != flags;
                let (opcode, body) = packets[usize::from(raw)][usize::from(masked)]
                    .get_or_insert_with(|| {
                        if let Some(flags) = shown {
                            fields.set_u32(idx::PLAYER_FLAGS, flags);
                        }
                        fields.set_u32(idx::UNIT_HEALTH, health);
                        fields.set_u32(idx::UNIT_MAXHEALTH, maximum);
                        codec::build_values_update_raw(unit.guid, &fields)
                    });
                super::send_raw(ctx, connection, *opcode, body.clone(), false);
            }
        }
    }
}

/// The Character that answers for `unit`'s health, vmangos
/// `GetCharmerOrOwnerPlayerOrPlayerItself`: a Character's Character charmer or the Character
/// itself, or a pet's or charmed creature's Character.
fn health_owner(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
    if unit.is_player() {
        return Some(crate::spell::charm::answering_character(ctx, unit));
    }
    if unit.owner_guid == 0 {
        return None;
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(unit.owner_guid)
        .filter(WorldEntity::is_player)
        .map(|owner| owner.guid)
}

fn raw_viewers(
    ctx: &ReducerContext,
    owner: Option<u64>,
    unit: &WorldEntity,
    change: Change,
) -> Vec<u64> {
    let groups = || match change {
        Change::Ordinary if super::visibility::rosters_empty() => ActiveGroups::default(),
        Change::Ordinary => ActiveGroups::read(ctx),
        Change::Regeneration { groups } => groups,
    };
    let (group, extra) = health_audience(ctx, owner, unit, groups);
    let Some(group) = group else { return extra };
    let mut viewers = group.members(ctx);
    for viewer in extra {
        if !viewers.contains(&viewer) {
            viewers.push(viewer);
        }
    }
    viewers
}

/// The owner's group, the Character itself even while charmed, and Empathy casters.
fn health_audience(
    ctx: &ReducerContext,
    owner: Option<u64>,
    unit: &WorldEntity,
    groups: impl FnOnce() -> ActiveGroups,
) -> (Option<ActiveGroup>, Vec<u64>) {
    let group = owner.and_then(|guid| groups().of(ctx, guid));
    let mut extra: Vec<_> = owner.filter(|_| group.is_none()).into_iter().collect();
    let own = (owner.is_some() && unit.is_player()).then_some(unit.guid);
    let empaths = crate::spell::auras_on(ctx, unit.guid)
        .filter(is_empathy)
        .map(|aura| aura.caster_guid);
    for viewer in own.into_iter().chain(empaths) {
        if !extra.contains(&viewer) {
            extra.push(viewer);
        }
    }
    (group, extra)
}

pub(super) fn special_info(
    ctx: &ReducerContext,
    unit: &WorldEntity,
) -> codec::update_mask::UpdateMaskValues {
    codec::empathy_fields(
        crate::combat::main_hand_damage(ctx, unit, false),
        super::view::offhand_damage(ctx, unit),
        &super::view::defence(ctx, unit),
    )
}

pub(super) fn empathy_changed(ctx: &ReducerContext, unit: &WorldEntity, rows: &[crate::Aura]) {
    let mut packet = None;
    for viewer in rows.iter().filter(|a| is_empathy(a)).map(|a| a.caster_guid) {
        if !super::is_world_porting(ctx, viewer) && crate::aoi::sees_unit(ctx, viewer, unit.guid) {
            let (op, body) = packet.get_or_insert_with(|| {
                codec::build_values_update_raw(unit.guid, &special_info(ctx, unit))
            });
            super::send_raw_to_character(ctx, viewer, *op, body.clone());
        }
    }
}

// vmangos SPELL_AURA_EMPATHY, kept in an A_FLAG effect's p1.
const AURA_EMPATHY: i32 = 121;

/// Whether the Aura lets its caster read the unit's real health, as Beast Lore does.
pub(super) fn is_empathy(aura: &crate::Aura) -> bool {
    aura.eff_kind == crate::spell::A_FLAG && aura.eff_p1 == AURA_EMPATHY
}

fn hidden_health(health: u32, max_health: u32) -> (u32, u32) {
    if health == 0 {
        return (0, 100);
    }
    let percent = (health as f32 * 100.0 / max_health as f32) as u32;
    (percent.clamp(1, 100), 100)
}

#[cfg(test)]
mod tests {
    use super::hidden_health;

    #[test]
    fn hidden_health_truncates_to_a_percent_of_one_hundred() {
        assert_eq!(hidden_health(60, 60), (100, 100));
        assert_eq!(hidden_health(59, 60), (98, 100));
        assert_eq!(hidden_health(1, 1_000), (1, 100));
        assert_eq!(hidden_health(0, 60), (0, 100));
    }
}
