use lyracore_protocol::codec::{
    self,
    update_mask::{idx, UpdateMaskValues},
};
use spacetimedb::{ReducerContext, Table};

use super::game_native_player;
use crate::aoi::{game_aoi_grant, WORLD_ENTITY};
use crate::{game_aura, game_world_entity, WorldEntity};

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
            raw_viewers: raw_viewers(ctx, health_owner(ctx, unit), unit),
        }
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
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let owner = health_owner(ctx, unit);
    let exclude_connection = owner
        .and_then(|owner| super::world_session(ctx, owner))
        .map(|session| session.connection_id);
    let (health, max_health) = hidden_health(unit.health, unit.max_health);
    let (opcode, body) = codec::build_health_values(unit.guid, health, max_health);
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
    let viewers = raw_viewers(ctx, owner, unit);
    if viewers.is_empty() {
        return;
    }
    let (opcode, body) = codec::build_health_values(unit.guid, unit.health, unit.max_health);
    // The raw packet follows the AOI percent, so a group member keeps the raw value.
    for viewer in viewers {
        let sees_unit = ctx
            .db
            .game_aoi_grant()
            .by_viewer()
            .filter((viewer, WORLD_ENTITY, unit.guid))
            .next()
            .is_some();
        if sees_unit && !super::is_world_porting(ctx, viewer) {
            super::send_raw_to_character(ctx, viewer, opcode, body.clone());
        }
    }
}

/// Resends what a Group change alters for `characters` and their pets: health, maximum health,
/// faction template and Player Flags, in one update per unit. vmangos
/// `Group::BroadcastGroupUpdate`.
pub(crate) fn group_changed(ctx: &ReducerContext, characters: impl IntoIterator<Item = u64>) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let entities = ctx.db.game_world_entity();
    for guid in characters {
        if let Some(character) = entities.guid().find(guid) {
            send_group_values(ctx, &character);
        }
        for pet in entities.by_owner_guid().filter(guid) {
            send_group_values(ctx, &pet);
        }
    }
}

/// A kick does not trigger vmangos's Group broadcast. Refresh health only across the
/// former membership boundary so neither side keeps the other's exact values.
pub(crate) fn member_removed(
    ctx: &ReducerContext,
    removed: u64,
    others: impl Iterator<Item = u64>,
) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let others: Vec<_> = others.collect();
    for owner in std::iter::once(removed).chain(others.iter().copied()) {
        let character = entities.guid().find(owner);
        for unit in character
            .into_iter()
            .chain(entities.by_owner_guid().filter(owner))
        {
            let health = VisibleHealth::of(ctx, &unit);
            for viewer in viewers(ctx, &unit) {
                if (owner == removed && others.contains(&viewer))
                    || (owner != removed && viewer == removed)
                {
                    let (shown, max) = health.to(viewer);
                    if (shown, max) != (unit.health, unit.max_health) {
                        let (opcode, body) = codec::build_health_values(unit.guid, shown, max);
                        super::send_raw_to_character(ctx, viewer, opcode, body);
                    }
                }
            }
        }
    }
}

fn send_group_values(ctx: &ReducerContext, unit: &WorldEntity) {
    let health = VisibleHealth::of(ctx, unit);
    let flags = unit
        .is_player()
        .then(|| unit.player_flags | crate::group::leader_flag(ctx, unit.guid));
    for viewer in viewers(ctx, unit) {
        let (shown, shown_max) = health.to(viewer);
        let mut mask = UpdateMaskValues::new();
        mask.set_u32(idx::UNIT_HEALTH, shown)
            .set_u32(idx::UNIT_MAXHEALTH, shown_max)
            .set_u32(idx::UNIT_FACTIONTEMPLATE, unit.faction_template);
        if let Some(flags) = flags {
            mask.set_u32(idx::PLAYER_FLAGS, flags);
        }
        let (opcode, body) = codec::build_values_update_raw(unit.guid, &mask);
        super::send_raw_to_character(ctx, viewer, opcode, body);
    }
}

/// Sends the Player Flags of a Character that gained or lost its Group's leadership.
pub(crate) fn leader_flag_changed(ctx: &ReducerContext, character_guid: u64) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    let Some(character) = ctx.db.game_world_entity().guid().find(character_guid) else {
        return;
    };
    let flags = character.player_flags | crate::group::leader_flag(ctx, character_guid);
    let (opcode, body) = codec::build_player_flags_values(character_guid, Some(flags), None);
    for viewer in viewers(ctx, &character) {
        super::send_raw_to_character(ctx, viewer, opcode, body.clone());
    }
}

/// Every Character in the World that holds `unit`: a Character itself, and its observers.
fn viewers(ctx: &ReducerContext, unit: &WorldEntity) -> Vec<u64> {
    let mut viewers: Vec<u64> = ctx
        .db
        .game_aoi_grant()
        .by_subject()
        .filter((WORLD_ENTITY, unit.guid))
        .map(|grant| grant.viewer_guid)
        .collect();
    if unit.is_player() && !viewers.contains(&unit.guid) {
        viewers.push(unit.guid);
    }
    viewers.retain(|viewer| !super::is_world_porting(ctx, *viewer));
    viewers
}

/// The Character that answers for `unit`'s health, vmangos
/// `GetCharmerOrOwnerPlayerOrPlayerItself`: a Character's Character charmer or the Character
/// itself, or a pet's or charmed creature's Character.
fn health_owner(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
    if unit.is_player() {
        return Some(crate::spell::charm::answering_character(ctx, unit));
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(unit.owner_guid)
        .filter(WorldEntity::is_player)
        .map(|owner| owner.guid)
}

/// The owner's group, a charmed Character, which still sees its own health, and every caster of an
/// Empathy Aura on the unit (vmangos `Player::CanSeeSpecialInfoOf`).
fn raw_viewers(ctx: &ReducerContext, owner: Option<u64>, unit: &WorldEntity) -> Vec<u64> {
    let mut viewers = match owner.map(|owner| (owner, crate::group::group_of(ctx, owner))) {
        Some((_, Some(member))) => crate::group::members_of(ctx, member.group_id)
            .into_iter()
            .map(|member| member.character_guid)
            .collect(),
        Some((owner, None)) => vec![owner],
        None => Vec::new(),
    };
    let own = (owner.is_some() && unit.is_player()).then_some(unit.guid);
    let empaths = ctx
        .db
        .game_aura()
        .by_target()
        .filter(unit.guid)
        .filter(is_empathy)
        .map(|aura| aura.caster_guid);
    for viewer in own.into_iter().chain(empaths) {
        if !viewers.contains(&viewer) {
            viewers.push(viewer);
        }
    }
    viewers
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
