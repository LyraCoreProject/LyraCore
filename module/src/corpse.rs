use spacetimedb::{table, ReducerContext, Table, Timestamp};

use lyracore_shared::battleground::status;
use lyracore_shared::constants::player_flags;
use lyracore_shared::guid;
use lyracore_shared::packing::unpack4;

use crate::guild::game_guild_member;
use crate::world::power_pool::resurrected_power;
use crate::{game_item_template, game_world_entity};

pub(crate) fn corpse_guid_for(owner_guid: u64) -> u64 {
    guid::compose(guid::CORPSE, guid::low(owner_guid))
}

// vmangos Player::CreateCorpse: the item's display id, with its inventory type in the top byte.
pub(crate) fn worn_item_field(display_id: u32, inventory_type: u8) -> u32 {
    display_id | (u32::from(inventory_type) << 24)
}

fn worn_items(ctx: &ReducerContext, owner_guid: u64) -> Vec<u32> {
    let mut worn = vec![0; usize::from(crate::items::equip_slot::END) + 1];
    for item in crate::items::equipped_items(ctx, owner_guid) {
        if let Some(template) = ctx.db.game_item_template().entry().find(item.entry) {
            worn[usize::from(item.slot)] =
                worn_item_field(template.display_id, template.inventory_type);
        }
    }
    worn
}

/// The guild, hidden gear flags and worn items vmangos `Player::CreateCorpse` copies from the owner.
pub(crate) fn corpse_dress(
    ctx: &ReducerContext,
    owner: &crate::WorldEntity,
) -> (u32, u32, Option<Vec<u32>>) {
    let guild_id = ctx
        .db
        .game_guild_member()
        .character_guid()
        .find(owner.guid)
        .map_or(0, |member| member.guild_id);
    (
        guild_id,
        owner.player_flags & player_flags::HIDE_EQUIPMENT,
        Some(worn_items(ctx, owner.guid)),
    )
}

// WorldObject::IsWithinDist includes both bounding radii and excludes the boundary.
fn within_reclaim_range(distance_sq: f32, player_radius: f32) -> bool {
    const CORPSE_RADIUS: f32 = 0.389;
    distance_sq < (39.0 + (player_radius + CORPSE_RADIUS)).powi(2)
}

pub const CORPSE_RECLAIM_DELAY_SECS: [i64; 3] = [30, 60, 120];

const STREAK_RUNG_MICROS: i64 = 300 * 1_000_000;

const MAX_STREAK_RUNGS: i64 = CORPSE_RECLAIM_DELAY_SECS.len() as i64;

// vmangos Corpse::IsExpired: a resurrectable Corpse expires after 3 days.
pub(crate) const CORPSE_EXPIRY_MICROS: i64 = 3 * 24 * 3600 * 1_000_000;

// vmangos Bones.ExpireMinutes.
pub(crate) const BONES_EXPIRY_MICROS: i64 = 60 * 60 * 1_000_000;

// vmangos compares time_t values. A release in the same second as death
// still sees the full first period, even if the reducers ran milliseconds apart.
pub(crate) fn reclaim_time(at: Timestamp) -> i64 {
    at.to_micros_since_unix_epoch().div_euclid(1_000_000) * 1_000_000
}

// Player::UpdateCorpseReclaimDelay counts even a partial period and starts
// the new streak at death. Both PvE and PvP escalation default to enabled.
pub(crate) fn death_expiry(previous: i64, now: i64) -> i64 {
    let periods = if previous > now {
        ((previous - now) / STREAK_RUNG_MICROS + 2).min(MAX_STREAK_RUNGS)
    } else {
        1
    };
    now + periods * STREAK_RUNG_MICROS
}

// Player::GetCorpseReclaimDelay counts only full periods still outstanding.
pub(crate) fn reclaim_delay(expiry: i64, now: i64) -> i64 {
    let rung = ((expiry - now) / STREAK_RUNG_MICROS).clamp(0, MAX_STREAK_RUNGS - 1);
    CORPSE_RECLAIM_DELAY_SECS[rung as usize] * 1_000_000
}

// CORPSE_FIELD_BYTES_1 packs race<<8, gender<<16 and skin<<24, unlike PLAYER_BYTES.
pub(crate) fn corpse_appearance_bytes(
    unit_bytes_0: u32,
    player_bytes: u32,
    player_bytes_2: u32,
) -> (u32, u32) {
    let (race, _, gender, _) = unpack4(unit_bytes_0);
    let (skin, face, hairstyle, haircolor) = unpack4(player_bytes);
    let (facialhair, _, _, _) = unpack4(player_bytes_2);
    let (race, gender, skin) = (race as u32, gender as u32, skin as u32);
    let (face, hairstyle, haircolor, facialhair) = (
        face as u32,
        hairstyle as u32,
        haircolor as u32,
        facialhair as u32,
    );
    let bytes_1 = (race << 8) | (gender << 16) | (skin << 24);
    let bytes_2 = face | (hairstyle << 8) | (haircolor << 16) | (facialhair << 24);
    (bytes_1, bytes_2)
}

#[table(accessor = game_corpse, public,
    index(accessor = by_cell, btree(columns = [map_id, instance_id, cell])),
    index(accessor = by_instance, btree(columns = [instance_id])),
    index(accessor = by_created_at, btree(columns = [created_at]))
)]
pub struct Corpse {
    #[primary_key]
    pub guid: u64,
    pub owner_guid: u64,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    pub display_id: u32,
    pub bytes_1: u32,
    pub bytes_2: u32,
    // Bones: when the Corpse became bones.
    pub created_at: Timestamp,

    #[default(30_000_000i64)]
    pub reclaim_delay_micros: i64,

    #[default(false)]
    pub is_bones: bool,

    #[default(0u64)]
    pub instance_id: u64,
    #[default(0i64)]
    pub cell: i64,

    #[default(0u32)]
    pub guild_id: u32,
    // PLAYER_FLAGS_HIDE_HELM and PLAYER_FLAGS_HIDE_CLOAK of the owner at death; bones carry none.
    #[default(0u32)]
    pub hide_equipment_flags: u32,
    // CORPSE_FIELD_ITEM values by equipment slot; None for bones and for a Corpse made before this column.
    #[default(None::<Vec<u32>>)]
    pub worn_items: Option<Vec<u32>>,
    // On a body, the enemy can remove its insignia. On bones, loot remains.
    #[default(false)]
    pub insignia: bool,
}

// Carry the corpse with its owner, keeping the original map, run and release time.
crate::character_owned!(delete, fn sweep_delete_game_corpse(ctx, character_guid) {
    Corpse::delete(ctx, corpse_guid_for(character_guid));
});
crate::character_owned!(transfer, fn sweep_transfer_game_corpse(ctx, character_guid, io) {
    crate::transfer::move_rows(ctx, io,
        || ctx.db.game_corpse().guid().find(corpse_guid_for(character_guid))
            .into_iter().collect::<Vec<_>>(),
        |ctx, corpse| { corpse.insert(ctx); },
    );
});

impl Corpse {
    pub(crate) fn position_cell(&self) -> i64 {
        let (x, y) = lyracore_shared::spatial::grid_cell(self.x, self.y);
        lyracore_shared::spatial::grid_cell_id(x, y)
    }

    pub(crate) fn insert(mut self, ctx: &ReducerContext) -> Self {
        self.cell = self.position_cell();
        let row = ctx.db.game_corpse().insert(self);
        #[cfg(feature = "conformance_test_fixture")]
        crate::native::debug::record_birth(ctx, row.guid, row.map_id, row.instance_id, row.cell);
        crate::aoi::corpse_changed(ctx, &row, true);
        row
    }

    pub(crate) fn update(mut self, ctx: &ReducerContext) -> Self {
        self.cell = self.position_cell();
        let previous = ctx.db.game_corpse().guid().find(self.guid);
        let row = ctx.db.game_corpse().guid().update(self);
        let turned_to_bones = previous.is_some_and(|old| !old.is_bones && row.is_bones);
        // vmangos Map::RemoveCorpses: DESTROY the body, then CREATE bones under the same GUID.
        if turned_to_bones {
            crate::aoi::remove_subject(ctx, crate::aoi::CORPSE, row.guid);
            #[cfg(feature = "conformance_test_fixture")]
            crate::native::debug::record_birth(
                ctx,
                row.guid,
                row.map_id,
                row.instance_id,
                row.cell,
            );
        }
        crate::aoi::corpse_changed(ctx, &row, turned_to_bones);
        row
    }

    pub(crate) fn delete(ctx: &ReducerContext, guid: u64) {
        if ctx
            .db
            .game_corpse()
            .guid()
            .find(guid)
            .is_some_and(|body| body.is_bones && body.insignia)
        {
            crate::loot::reap_corpse_loot_family(ctx, guid);
        }
        ctx.db.game_corpse().guid().delete(guid);
        crate::aoi::remove_subject(ctx, crate::aoi::CORPSE, guid);
    }
}

pub(crate) fn apply_reclaim_corpse(
    ctx: &ReducerContext,
    player: crate::WorldEntity,
) -> Result<(), crate::Refusal> {
    let corpses = ctx.db.game_corpse();

    if !player.dead || player.player_flags & player_flags::GHOST == 0 {
        return Err("caller is not a ghost".into());
    }
    // The request GUID is advisory; reclaim always selects the Actor's own corpse.
    let corpse_guid = corpse_guid_for(player.guid);
    let corpse = corpses
        .guid()
        .find(corpse_guid)
        .ok_or_else(|| "no such corpse".to_string())?;
    if corpse.map_id != player.map_id {
        return Err("corpse on another map".into());
    }
    if corpse.instance_id != player.instance_id {
        return Err("corpse in another instance".into());
    }
    if corpse.is_bones {
        return Err("corpse has decayed to bones".into());
    }
    let at = crate::world::position(ctx, &player);
    let (dx, dy, dz) = (corpse.x - at.x, corpse.y - at.y, corpse.z - at.z);
    let radius = crate::combat::reach::bounding_radius(ctx, &player);
    if !within_reclaim_range(dx * dx + dy * dy + dz * dz, radius) {
        return Err("too far from corpse".into());
    }
    let now = reclaim_time(crate::time::now(ctx));
    let elapsed = now - reclaim_time(corpse.created_at);
    // The delay advertised on release is an upper bound as the streak decays.
    let delay = crate::ghost::reclaim_delay(ctx, &player, now).min(corpse.reclaim_delay_micros);
    if elapsed < delay {
        return Err("corpse reclaim delay not elapsed".into());
    }

    // vmangos `HandleReclaimCorpseOpcode`: only a battle in progress allows it, at full health.
    let percent = match crate::battleground::participation(ctx, player.guid) {
        None => 50,
        Some((battleground, _)) if u32::from(battleground.status) == status::IN_PROGRESS => 100,
        Some(_) => return Err("the battleground is not in progress".into()),
    };
    revive_at(ctx, player, percent);
    Ok(())
}

/// Resurrects `player` with `percent` of its health and power.
pub(crate) fn revive_at(ctx: &ReducerContext, mut player: crate::WorldEntity, percent: u32) {
    let health = u64::from(player.max_health) * u64::from(percent) / 100;
    player.health = (health as u32).max(1);
    player.set_each_pool(|pool| resurrected_power(pool, percent));
    let player_guid = player.guid;
    player.update(ctx);
    crate::ghost::finish_resurrection(ctx, player_guid);
}

/// The map of the Character's corpse, if it has one that is not yet bones.
pub(crate) fn resurrectable_corpse_map(ctx: &ReducerContext, owner_guid: u64) -> Option<u32> {
    ctx.db
        .game_corpse()
        .guid()
        .find(corpse_guid_for(owner_guid))
        .filter(|corpse| !corpse.is_bones)
        .map(|corpse| corpse.map_id)
}

/// vmangos `Player::TeleportTo`: a ghost bound for the instanceable map of its corpse revives.
pub(crate) fn revive_ghost_bound_for_corpse_map(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
) {
    if !crate::instance::is_instanceable(ctx, map_id)
        || crate::ghost::death(ctx, character_guid).is_some_and(|row| row.accepted.is_some())
    {
        return;
    }
    let Some(player) = ctx.db.game_world_entity().guid().find(character_guid) else {
        return;
    };
    if !player.dead || player.player_flags & player_flags::GHOST == 0 || player.map_id == map_id {
        return;
    }
    if resurrectable_corpse_map(ctx, character_guid) == Some(map_id) {
        revive_at(ctx, player, 50);
    }
}

// Player::CreateCorpse never saves a battleground body to the character database.
// Keep it during a live port. A fresh login will revive a ghost without a body.
fn keep_body_on_entry(ghost: bool, entry: crate::character::WorldEntry, map: u32) -> bool {
    ghost
        && (entry == crate::character::WorldEntry::WorldPort
            || lyracore_shared::battleground::kind_of_map(map).is_none())
}

pub(crate) fn restore_body(
    ctx: &ReducerContext,
    character: &crate::Character,
    entry: crate::character::WorldEntry,
) {
    if resurrectable_corpse_map(ctx, character.guid)
        .is_some_and(|map| !keep_body_on_entry(character.pending_ghost, entry, map))
    {
        Corpse::delete(ctx, corpse_guid_for(character.guid));
    }
}

/// vmangos `Player::LoadCorpse`: a ghost that logs in without a resurrectable corpse revives.
pub(crate) fn revive_ghost_without_corpse(ctx: &ReducerContext, character_guid: u64) -> bool {
    let has_resurrectable_corpse = resurrectable_corpse_map(ctx, character_guid).is_some();
    let Some(player) = ctx.db.game_world_entity().guid().find(character_guid) else {
        return false;
    };
    if has_resurrectable_corpse || !player.dead || player.player_flags & player_flags::GHOST == 0 {
        return false;
    }
    revive_at(ctx, player, 50);
    true
}

pub(crate) fn convert_to_bones(ctx: &ReducerContext, corpse_guid: u64) {
    make_bones(ctx, corpse_guid, false);
}

pub(crate) fn make_bones(ctx: &ReducerContext, corpse_guid: u64, insignia: bool) {
    let Some(mut corpse) = ctx.db.game_corpse().guid().find(corpse_guid) else {
        return;
    };
    if corpse.is_bones {
        return;
    }
    corpse.is_bones = true;
    corpse.insignia = insignia;
    corpse.hide_equipment_flags = 0;
    corpse.worn_items = None;
    corpse.created_at = crate::time::now(ctx);
    corpse.update(ctx);
}

pub(crate) fn delete_resurrectable_corpse(ctx: &ReducerContext, owner_guid: u64) {
    if resurrectable_corpse_map(ctx, owner_guid).is_some() {
        Corpse::delete(ctx, corpse_guid_for(owner_guid));
    }
}

// Corpse::IsExpired compares whole seconds with a strict inequality.
fn expired_before(now: Timestamp, lifetime: i64) -> std::ops::RangeTo<Timestamp> {
    ..Timestamp::from_micros_since_unix_epoch(reclaim_time(now).saturating_sub(lifetime))
}

pub(crate) fn corpse_expires_at(created: Timestamp) -> i64 {
    reclaim_time(created).saturating_add(CORPSE_EXPIRY_MICROS + 1_000_000)
}

pub(crate) fn sweep_corpse_expiry(ctx: &ReducerContext) {
    let t = ctx.db.game_corpse();
    let now = crate::time::now(ctx);
    let expired: Vec<u64> = t
        .by_created_at()
        .filter(expired_before(now, CORPSE_EXPIRY_MICROS))
        .filter(|c| !c.is_bones)
        .map(|c| c.guid)
        .collect();
    for guid in expired {
        convert_to_bones(ctx, guid);
    }
    let to_despawn: Vec<u64> = t
        .by_created_at()
        .filter(expired_before(now, BONES_EXPIRY_MICROS))
        .filter(|c| c.is_bones)
        .map(|c| c.guid)
        .collect();
    for guid in to_despawn {
        Corpse::delete(ctx, guid);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        corpse_appearance_bytes, corpse_guid_for, death_expiry, guid, reclaim_delay,
        STREAK_RUNG_MICROS,
    };

    #[test]
    fn corpse_and_bones_survive_the_last_whole_second_of_their_lifetime() {
        use super::{
            corpse_expires_at, expired_before, Timestamp, BONES_EXPIRY_MICROS, CORPSE_EXPIRY_MICROS,
        };
        let at = Timestamp::from_micros_since_unix_epoch;
        let created = at(2_250_000);
        for lifetime in [CORPSE_EXPIRY_MICROS, BONES_EXPIRY_MICROS] {
            assert!(!expired_before(at(2_999_999 + lifetime), lifetime).contains(&created));
            assert!(expired_before(at(3_000_000 + lifetime), lifetime).contains(&created));
        }
        assert_eq!(corpse_expires_at(created), 3_000_000 + CORPSE_EXPIRY_MICROS);
    }

    #[test]
    fn a_battleground_body_survives_a_live_port_but_not_a_fresh_login() {
        use crate::character::WorldEntry::{Login, WorldPort};
        use lyracore_shared::battleground::WARSONG_GULCH_MAP;
        assert!(super::keep_body_on_entry(
            true,
            WorldPort,
            WARSONG_GULCH_MAP
        ));
        assert!(!super::keep_body_on_entry(true, Login, WARSONG_GULCH_MAP));
        assert!(super::keep_body_on_entry(true, Login, 409));
        assert!(!super::keep_body_on_entry(false, Login, 409));
    }

    #[test]
    fn a_dungeon_corpse_keeps_its_map_run_and_release_time_across_transfer() {
        assert!(crate::transfer::manifest()
            .iter()
            .any(|entry| entry.table == "game_corpse"));
        let created_at = spacetimedb::Timestamp::from_micros_since_unix_epoch(1_000_000);
        let corpse = super::Corpse {
            guid: corpse_guid_for(7),
            owner_guid: 7,
            map_id: 409,
            instance_id: 91,
            x: 1.,
            y: 2.,
            z: 3.,
            orientation: 4.,
            cell: 0,
            display_id: 1,
            bytes_1: 0,
            bytes_2: 0,
            created_at,
            reclaim_delay_micros: 30_000_000,
            is_bones: false,
            insignia: false,
            guild_id: 0,
            hide_equipment_flags: 0,
            worn_items: None,
        };
        let bytes = crate::transfer::encode_rows(vec![corpse]).unwrap();
        let mut result = Ok(());
        let rows = crate::transfer::decode_rows::<super::Corpse>(&bytes, &mut result);
        result.unwrap();
        assert_eq!((rows[0].map_id, rows[0].instance_id), (409, 91));
        assert_eq!(rows[0].created_at, created_at);
        assert!(!rows[0].is_bones);
    }

    #[test]
    fn reclaim_includes_both_radii_but_excludes_the_outer_boundary() {
        let limit = 39.0_f32 + (0.5 + 0.389);
        assert!(super::within_reclaim_range(39.8_f32.powi(2), 0.5));
        assert!(!super::within_reclaim_range(limit.powi(2), 0.5));
        assert!(!super::within_reclaim_range(39.8_f32.powi(2), 0.3));
    }

    #[test]
    fn corpse_guid_puts_highguid_in_the_top_16_and_keeps_the_owner_low_48() {
        assert_eq!(corpse_guid_for(42), 0xF101_0000_0000_002A);
        assert_eq!(guid::high(corpse_guid_for(42)), guid::CORPSE);
        assert_eq!(corpse_guid_for(42) & 0x0000_FFFF_FFFF_FFFF, 42);
        let owner = (0xABCD_u64 << 48) | 7;
        assert_eq!(corpse_guid_for(owner), 0xF101_0000_0000_0007);
        assert_eq!(
            corpse_guid_for(0x0000_FFFF_FFFF_FFFF),
            guid::compose(guid::CORPSE, guid::LOW_MASK)
        );
    }

    #[test]
    #[allow(clippy::identity_op)]
    fn corpse_bytes_put_race_gender_in_the_right_slots() {
        let unit_bytes_0 = 1 | (1 << 8) | (0 << 16) | (1 << 24);
        let player_bytes = 5 | (6 << 8) | (7 << 16) | (8 << 24);
        let player_bytes_2 = 9;
        let (b1, b2) = corpse_appearance_bytes(unit_bytes_0, player_bytes, player_bytes_2);
        assert_eq!(b1 & 0xFF, 0);
        assert_eq!((b1 >> 8) & 0xFF, 1, "byte1 must be race");
        assert_eq!((b1 >> 16) & 0xFF, 0, "byte2 must be gender");
        assert_eq!((b1 >> 24) & 0xFF, 5, "byte3 must be skin");
        assert_eq!(b2 & 0xFF, 6);
        assert_eq!((b2 >> 8) & 0xFF, 7);
        assert_eq!((b2 >> 16) & 0xFF, 8);
        assert_eq!((b2 >> 24) & 0xFF, 9);
    }

    #[test]
    fn death_restarts_the_streak_with_at_most_three_periods() {
        let step = STREAK_RUNG_MICROS;
        let first = death_expiry(0, 1);
        assert_eq!(first, 1 + step);
        let second = death_expiry(first, step);
        assert_eq!(second, 3 * step);
        let third = death_expiry(second, step + 1);
        assert_eq!(third, 4 * step + 1);
        assert_eq!(death_expiry(third, step + 2), 4 * step + 2);
        assert_eq!(death_expiry(third, third), third + step);
    }

    #[test]
    fn waiting_to_release_or_reclaim_drops_each_elapsed_period() {
        let step = STREAK_RUNG_MICROS;
        let expiry = 3 * step;
        assert_eq!(reclaim_delay(expiry, step), 120_000_000);
        assert_eq!(reclaim_delay(expiry, step + 1), 60_000_000);
        assert_eq!(reclaim_delay(expiry, 2 * step), 60_000_000);
        assert_eq!(reclaim_delay(expiry, 2 * step + 1), 30_000_000);
        assert_eq!(reclaim_delay(expiry, 4 * step), 30_000_000);
    }
}
