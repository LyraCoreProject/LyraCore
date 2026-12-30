use std::cell::RefCell;

use spacetimedb::{table, ReducerContext, Table, Timestamp};

use crate::areatrigger::AreaTriggerVolume;
use crate::outside_writes::Remembered;
use crate::world::WorldEntity;
use crate::{
    game_area, game_area_trigger, game_character, game_tavern_area_trigger, game_world_entity,
    GameArea,
};
use lyracore_shared::{constants::player_flags, packing};

pub(crate) fn rest_state_after_bonus(previous: u8, bonus: u32, fraction: f32, level: u8) -> u8 {
    let bonus = bonus as f32 + fraction;
    if u32::from(level) >= crate::xp::LEVEL_CAP || bonus <= 1.0 {
        packing::REST_STATE_NORMAL
    } else if bonus > 10.0 || previous == packing::REST_STATE_RESTED {
        packing::REST_STATE_RESTED
    } else {
        packing::REST_STATE_NORMAL
    }
}

pub(crate) fn set_rest_state_byte(mover: &mut WorldEntity, rest_state: u8) {
    mover.player_bytes_2 = (mover.player_bytes_2 & 0x00FF_FFFF) | ((rest_state as u32) << 24);
}

/// vmangos `Player::UpdateZone`: a capital that does not enforce PvP on the Character rests it.
fn is_rest_city(zone: &GameArea, pvp_enforced: bool) -> bool {
    zone.flags & crate::pvp::AREA_FLAG_CAPITAL != 0 && !pvp_enforced
}

struct Tavern {
    map_id: u32,
    origin: [f32; 3],
    volume: AreaTriggerVolume,
}

impl Tavern {
    fn of(trigger: &crate::config::GameAreaTrigger) -> Self {
        Self {
            map_id: trigger.map_id,
            origin: [trigger.x, trigger.y, trigger.z],
            volume: AreaTriggerVolume::of(trigger),
        }
    }

    fn contains(&self, map_id: u32, point: [f32; 3]) -> bool {
        self.map_id == map_id && self.volume.contains(self.origin, point)
    }

    /// Whether it can contain a point at most `half` away from `x` and from `y`.
    fn may_reach(&self, map_id: u32, (x, y): (f32, f32), half: f32) -> bool {
        let reach = half + self.volume.reach() + 0.1;
        self.map_id == map_id
            && (self.origin[0] - x).abs() <= reach
            && (self.origin[1] - y).abs() <= reach
    }
}

thread_local! {
    static TAVERNS: RefCell<Remembered<Vec<Tavern>>> = RefCell::default();
}

/// Every write to an area trigger or a tavern in the Module calls this.
pub(crate) fn forget_taverns(ctx: &ReducerContext) {
    TAVERNS.with_borrow_mut(|held| held.forget(ctx.timestamp));
}

pub(crate) fn start_over() {
    TAVERNS.take();
}

fn taverns(ctx: &ReducerContext) -> Vec<Tavern> {
    let triggers = ctx.db.game_area_trigger();
    ctx.db
        .game_tavern_area_trigger()
        .iter()
        .filter_map(|tavern| triggers.id().find(tavern.trigger_id))
        .map(|trigger| Tavern::of(&trigger))
        .collect()
}

/// Whether a tavern reaches into a square of the map.
pub(crate) fn has_tavern(ctx: &ReducerContext, map: u32, middle: (f32, f32), half: f32) -> bool {
    TAVERNS.with_borrow_mut(|held| {
        let mut taverns = held.read(ctx.timestamp, || taverns(ctx)).iter();
        taverns.any(|tavern| tavern.may_reach(map, middle, half))
    })
}

/// A taxi flyer enters no tavern.
fn in_tavern(ctx: &ReducerContext, mover: &WorldEntity) -> bool {
    if mover.is_flying() {
        return false;
    }
    let at = crate::world::position(ctx, mover);
    let inside = |tavern: &Tavern| tavern.contains(mover.map_id, [at.x, at.y, at.z]);
    let near = crate::ground::under(ctx, mover.map_id, at.x, at.y)
        .is_none_or(|ground| ground.has_tavern(ctx));
    let resting = near
        && TAVERNS
            .with_borrow_mut(|held| held.read(ctx.timestamp, || taverns(ctx)).iter().any(inside));
    #[cfg(feature = "conformance_test_fixture")]
    assert_eq!(resting, taverns(ctx).iter().any(inside));
    resting
}

#[table(accessor = game_rest_state_event, name = "volatile_game_rest_state_event", public)]
pub struct RestStateEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub player_bytes_2: u32,
    pub created_at: Timestamp,
}

crate::character_owned!(delete, fn sweep_delete_game_rest_state_event(ctx, character_guid) {
    let ev = ctx.db.game_rest_state_event();
    for r in ev.iter().filter(|r| r.character_guid == character_guid).collect::<Vec<_>>() {
        ev.id().delete(r.id);
    }
});
crate::character_owned!(not_transported, fn sweep_transfer_game_rest_state_event());

/// Settles a Character on the ground at `area`: a tavern or a rest city rests it, and an arena area
/// makes it FFA PvP.
pub(crate) fn check_rest_state(
    ctx: &ReducerContext,
    mover: &mut WorldEntity,
    area: Option<&GameArea>,
) {
    let zone = zone_around(ctx, area);
    let pvp_enforced = crate::pvp::update_zone(ctx, mover, zone.as_deref());
    let resting =
        zone.is_some_and(|zone| is_rest_city(&zone, pvp_enforced)) || in_tavern(ctx, mover);
    set_resting(ctx, mover, resting);
    crate::pvp::update_area(ctx, mover, area);
}

fn zone_around(
    ctx: &ReducerContext,
    area: Option<&GameArea>,
) -> Option<impl std::ops::Deref<Target = GameArea>> {
    let zones = ctx.db.game_area().id();
    area.and_then(|area| zones.find_shared(crate::terrain::zone_of(area)))
}

/// Whether [`check_rest_state`] would change nothing.
pub(crate) fn is_settled(
    ctx: &ReducerContext,
    mover: &WorldEntity,
    area: Option<&GameArea>,
) -> bool {
    let zone = zone_around(ctx, area);
    let Some(pvp_enforced) = crate::pvp::settled_in_zone(ctx, mover, zone.as_deref()) else {
        return false;
    };
    let resting =
        zone.is_some_and(|zone| is_rest_city(&zone, pvp_enforced)) || in_tavern(ctx, mover);
    let shown = mover.player_flags & player_flags::RESTING != 0;
    (mover.resting, shown) == (resting, resting) && crate::pvp::settled_in_area(ctx, mover, area)
}

/// vmangos keeps a flyer's tavern rest until landing, unless a rest city replaces it.
pub(crate) fn check_flight_rest_state(
    ctx: &ReducerContext,
    mover: &mut WorldEntity,
    area: &GameArea,
    left_zone_id: u32,
) {
    let zone_id = crate::terrain::zone_of(area);
    let zone = ctx.db.game_area().id().find(zone_id);
    let pvp_enforced = crate::pvp::update_zone(ctx, mover, zone.as_ref());
    let in_city = zone.is_some_and(|zone| is_rest_city(&zone, pvp_enforced));
    let left_a_rest_city = || {
        zone_id != left_zone_id
            && ctx
                .db
                .game_area()
                .id()
                .find(left_zone_id)
                .is_some_and(|left| {
                    is_rest_city(&left, crate::pvp::in_enforced_zone(ctx, mover, &left))
                })
    };
    // Outside a rest city, a rest the flyer did not just carry out of one is a tavern's.
    let resting = in_city || (mover.resting && !left_a_rest_city());
    set_resting(ctx, mover, resting);
    crate::pvp::update_area(ctx, mover, Some(area));
}

/// vmangos `HandleAreaTriggerOpcode`: a tavern's AreaTrigger rests the Character at once and does
/// nothing else. Returns whether `trigger_id` is one.
pub(crate) fn enter_tavern(ctx: &ReducerContext, character_guid: u64, trigger_id: u32) -> bool {
    let taverns = ctx.db.game_tavern_area_trigger();
    if taverns.trigger_id().find(trigger_id).is_none() {
        return false;
    }
    if let Some(mut entity) = ctx.db.game_world_entity().guid().find(character_guid) {
        set_resting(ctx, &mut entity, true);
        if crate::pvp::is_ffa_realm(ctx) {
            entity.player_flags &= !player_flags::FFA_PVP;
        }
        entity.update(ctx);
    }
    true
}

fn set_resting(ctx: &ReducerContext, mover: &mut WorldEntity, now_resting: bool) {
    if now_resting {
        mover.player_flags |= player_flags::RESTING;
    } else {
        mover.player_flags &= !player_flags::RESTING;
    }
    if now_resting == mover.resting {
        return;
    }
    mover.resting = now_resting;

    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let chars = ctx.db.game_character();
    if let Some(mut c) = chars.guid().find(mover.guid) {
        if now_resting {
            c.rested_since_micros = now as u64;
        } else {
            let previous = c.rested_xp;
            accrue_due(&mut c, mover.level, now as u64 / 1_000_000);
            if previous != c.rested_xp {
                crate::native::rested_xp_changed(ctx, mover.guid, c.rested_xp);
            }
            c.rested_since_micros = 0;
        }
        c.rest_state = rest_state_after_bonus(
            c.rest_state,
            c.rested_xp,
            c.rested_fraction,
            mover.level as u8,
        );
        set_rest_state_byte(mover, c.rest_state);
        chars.guid().update(c);
    }
}

pub(crate) fn materialize_on_logout(c: &mut crate::character::Character, now_micros: i64) {
    if c.rested_since_micros == 0 {
        return;
    }
    let level = u32::from(c.level);
    accrue_due(c, level, now_micros as u64 / 1_000_000);
    c.rested_since_micros = 0;
}

const REST_SECONDS: u64 = 10;

fn elapsed_rest(since_micros: u64, now_secs: u64) -> Option<u64> {
    let elapsed = now_secs.saturating_sub(since_micros / 1_000_000);
    (since_micros != 0 && elapsed >= REST_SECONDS).then_some(elapsed)
}

pub(crate) fn accrue_due(c: &mut crate::Character, level: u32, now_secs: u64) {
    let Some(elapsed) = elapsed_rest(c.rested_since_micros, now_secs) else {
        return;
    };
    let previous = (c.rested_xp, c.rested_fraction);
    c.rested_xp = crate::xp::rest_pool_after(
        c.rested_xp,
        &mut c.rested_fraction,
        elapsed * 1_000_000,
        level,
    );
    if previous != (c.rested_xp, c.rested_fraction) {
        c.rested_since_micros = now_secs * 1_000_000;
    }
    c.rest_state =
        rest_state_after_bonus(c.rest_state, c.rested_xp, c.rested_fraction, level as u8);
}

#[cfg(feature = "debug_reducers")]
#[spacetimedb::reducer]
#[expect(
    clippy::disallowed_fields,
    reason = "a debug reducer stands the unit at a point"
)]
pub fn debug_check_rest_at(
    ctx: &ReducerContext,
    guid: u64,
    map_id: u32,
    x: f32,
    y: f32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut e = crate::helpers::live_entity(ctx, guid)?;
    e.map_id = map_id;
    e.x = x;
    e.y = y;
    let area = crate::terrain::area_at_height(ctx, e.map_id, e.x, e.y, e.z);
    check_rest_state(ctx, &mut e, area.as_deref());
    e.update(ctx);
    Ok(())
}

crate::game_tick_pass!(fn rested_accrue_pass(ctx) {
    let now = crate::time::now_secs(ctx);
    let cutoff = (now.saturating_sub(REST_SECONDS) + 1) * 1_000_000;
    let chars = ctx.db.game_character();
    let resting: Vec<_> = chars
        .by_rest_since()
        .filter(1u64..cutoff)
        .filter(|c| c.resting)
        .filter(|c| !crate::transfer::is_in_transit(ctx, c.guid))
        .collect();
    for mut c in resting {
        let Some(mut entity) = ctx.db.game_world_entity().guid().find(c.guid) else {
            continue;
        };
        let previous = c.rest_state;
        let balance = c.rested_xp;
        let since = c.rested_since_micros;
        accrue_due(&mut c, entity.level, now);
        if c.rested_since_micros != since || c.rest_state != previous {
            if balance != c.rested_xp {
                crate::native::rested_xp_changed(ctx, c.guid, c.rested_xp);
            }
            if c.rest_state != previous {
                set_rest_state_byte(&mut entity, c.rest_state);
                entity = entity.update(ctx);
            }
            chars.guid().update(c);
            crate::character::checkpoint_entity(ctx, &entity);
        }
    }
});

pub(crate) fn sweep_expired(ctx: &ReducerContext) {
    crate::gc::reap_expired!(ctx, game_rest_state_event, crate::EVENT_TTL_MICROS);
}

#[cfg(test)]
mod tests {
    use super::{rest_state_after_bonus, Tavern};
    use lyracore_shared::packing::{REST_STATE_NORMAL, REST_STATE_RESTED};

    #[test]
    fn tavern_rest_ends_at_the_volume_edge_even_in_the_same_cell() {
        let trigger = crate::config::GameAreaTrigger {
            map_id: 1,
            x: 12.,
            y: 12.,
            z: 6.,
            radius: 3.,
            id: 7,
            box_length: 0.,
            box_width: 0.,
            box_height: 0.,
            box_yaw: 0.,
            cooldown: 0,
            condition_id: 0,
            script_id: 0,
            script_name: String::new(),
        };
        let tavern = Tavern::of(&trigger);
        assert!(tavern.contains(1, [15., 12., 6.]));
        assert!(!tavern.contains(1, [15.01, 12., 6.]));
        assert!(!tavern.contains(1, [12., 12., 9.01]));
        assert!(!tavern.contains(0, [12., 12., 6.]));
    }

    #[test]
    fn inn_clock_follows_the_character_and_fractional_thresholds() {
        assert_eq!(super::elapsed_rest(13_750_000, 22), None);
        assert_eq!(super::elapsed_rest(13_750_000, 23), Some(10));
        assert_eq!(super::elapsed_rest(0, 23), None);
        assert_eq!(
            rest_state_after_bonus(REST_STATE_NORMAL, 10, 0.1, 1),
            REST_STATE_RESTED
        );
        assert_eq!(
            rest_state_after_bonus(REST_STATE_RESTED, 1, 0.1, 1),
            REST_STATE_RESTED
        );
    }

    #[test]
    fn rest_state_follows_bonus_thresholds_and_holds_between_them() {
        assert_eq!(
            rest_state_after_bonus(REST_STATE_NORMAL, 11, 0.0, 1),
            REST_STATE_RESTED
        );
        assert_eq!(
            rest_state_after_bonus(REST_STATE_RESTED, 10, 0.0, 1),
            REST_STATE_RESTED
        );
        assert_eq!(
            rest_state_after_bonus(REST_STATE_RESTED, 2, 0.0, 1),
            REST_STATE_RESTED
        );
        assert_eq!(
            rest_state_after_bonus(REST_STATE_RESTED, 1, 0.0, 1),
            REST_STATE_NORMAL
        );
        assert_eq!(
            rest_state_after_bonus(REST_STATE_NORMAL, 10, 0.0, 1),
            REST_STATE_NORMAL
        );
        assert_eq!(rest_state_after_bonus(0, 5, 0.0, 1), REST_STATE_NORMAL);
        assert_eq!(
            rest_state_after_bonus(REST_STATE_RESTED, 100, 0.0, 60),
            REST_STATE_NORMAL
        );
    }
}
