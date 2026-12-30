pub(crate) mod plaguelands;
pub(crate) mod silithyst;

use std::cell::RefCell;
use std::rc::Rc;

use lyracore_shared::constants::{player_flags, realm_type, unit_flags};
use lyracore_shared::faction;
use spacetimedb::{table, ReducerContext, ScheduleAt, Table, Timestamp};

use crate::compact::special;
use crate::outside_writes::Derived;
use crate::spell::tables::{SPELL_ATTR_EX2_NO_INITIAL_THREAT, SPELL_ATTR_EX_NO_THREAT};
use crate::{game_area, game_realm, game_world_entity, Character, GameArea, WorldEntity};

// vmangos Player::UpdatePvP restarts the countdown at 300 000 ms.
const PVP_FLAG_MS: u64 = 300_000;
// DBCEnums.h AREA_FLAG_ARENA, AREA_FLAG_CAPITAL and the AreaTable.dbc team values.
const AREA_FLAG_ARENA: u32 = 0x0000_0080;
pub(crate) const AREA_FLAG_CAPITAL: u32 = 0x0000_0100;
const AREA_TEAM_NONE: u32 = 0;
const AREA_TEAM_ALLIANCE: u32 = 2;
const AREA_TEAM_HORDE: u32 = 4;

// Player::UpdatePvPContested counts only time outside PvP combat.
const CONTESTED_MS: u64 = 30_000;

#[table(
    accessor = game_contested_pvp_timer,
    name = "volatile_game_contested_pvp_timer",
    scheduled(expire_contested_pvp),
)]
pub struct ContestedPvpTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    #[unique]
    pub character_guid: u64,
    pub scheduled_at: ScheduleAt,
    pub paused_ms: Option<u64>,
    #[default(false)]
    pub transient: bool,
}

crate::outside_table_catalog!(game_contested_pvp_timer);
crate::character_owned!(delete, fn sweep_delete_game_contested_pvp_timer(ctx, character_guid) {
    forget_contested(ctx, character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_contested_pvp_timer());

pub(crate) fn forget_contested(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_contested_pvp_timer()
        .character_guid()
        .delete(guid);
}

fn arm_contested(ctx: &ReducerContext, guid: u64, remaining_ms: u64, paused: bool) {
    schedule_contested(ctx, guid, Some(remaining_ms), paused);
}

// No combat timer means the bare flag clears on the next update. A real
// timer resumed at zero still owes viewers a clear.
fn schedule_contested(ctx: &ReducerContext, guid: u64, duration: Option<u64>, paused: bool) {
    let remaining_ms = duration.unwrap_or_default();
    forget_contested(ctx, guid);
    // The host rejects the far-future sentinel used by unscheduled rows.
    // Combat exit resumes the exact remainder. Long fights renew this wakeup.
    let due = after_ms(ctx, if paused { CONTESTED_MS } else { remaining_ms });
    ctx.db.game_contested_pvp_timer().insert(ContestedPvpTimer {
        scheduled_id: 0,
        character_guid: guid,
        scheduled_at: crate::time::schedule_time(ctx, due),
        paused_ms: paused.then_some(remaining_ms),
        transient: duration.is_none(),
    });
}

fn after_ms(ctx: &ReducerContext, ms: u64) -> Timestamp {
    let micros = crate::time::now_micros(ctx).saturating_add(ms.saturating_mul(1000));
    Timestamp::from_micros_since_unix_epoch(micros.min(i64::MAX as u64) as i64)
}

/// Unit::SetPvPContested sets the bit directly. The next player update clears
/// it if no earlier combat timer is still running.
pub(crate) fn mark_contested(ctx: &ReducerContext, guid: u64) {
    let Some(mut player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|u| u.is_player())
    else {
        return;
    };
    if player.player_flags & player_flags::CONTESTED_PVP == 0 {
        player.player_flags |= player_flags::CONTESTED_PVP;
        if ctx
            .db
            .game_contested_pvp_timer()
            .character_guid()
            .find(guid)
            .is_none()
        {
            // SetPvPContested without a combat timer lasts until Player::Update,
            // before the map flushes fields. Keep the server bit for guard AI.
            schedule_contested(ctx, guid, None, false);
            player.update_unshown(ctx);
        } else {
            player.update(ctx);
        }
    }
}

pub(crate) fn transient_contested(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_contested_pvp_timer()
        .character_guid()
        .find(guid)
        .is_some_and(|row| row.transient)
}

fn pause_contested(ctx: &ReducerContext, guid: u64) {
    let Some(timer) = ctx
        .db
        .game_contested_pvp_timer()
        .character_guid()
        .find(guid)
    else {
        return;
    };
    if !timer.transient && timer.paused_ms.is_none() {
        let ScheduleAt::Time(at) = timer.scheduled_at else {
            return;
        };
        let due = crate::time::scheduled_time(ctx, at).to_micros_since_unix_epoch();
        let remaining = (due.max(0) as u64 / 1000).saturating_sub(crate::time::now_ms(ctx));
        arm_contested(ctx, guid, remaining, true);
    }
}

/// Combat can start before or after the pulse. A later PvE fight must not pause the timer.
pub(crate) fn update_contested(ctx: &ReducerContext, old: &WorldEntity, new: &mut WorldEntity) {
    if new.player_flags & player_flags::CONTESTED_PVP == 0 {
        return;
    }
    if new.dead || new.godmode || old.map_id != new.map_id || old.instance_id != new.instance_id {
        forget_contested(ctx, new.guid);
        new.player_flags &= !player_flags::CONTESTED_PVP;
    } else if old.in_combat() && !new.in_combat() {
        if let Some(ms) = ctx
            .db
            .game_contested_pvp_timer()
            .character_guid()
            .find(new.guid)
            .and_then(|timer| timer.paused_ms)
        {
            arm_contested(ctx, new.guid, ms, false);
        }
    }
}

#[spacetimedb::reducer]
pub fn expire_contested_pvp(ctx: &ReducerContext, timer: ContestedPvpTimer) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_contested_pvp_timer()
        .scheduled_id()
        .delete(timer.scheduled_id);
    if let Some(remaining) = timer.paused_ms {
        arm_contested(ctx, timer.character_guid, remaining, true);
        return;
    }
    if let Some(mut character) = ctx.db.game_world_entity().guid().find(timer.character_guid) {
        character.player_flags &= !player_flags::CONTESTED_PVP;
        if timer.transient {
            character.update_unshown(ctx);
        } else {
            character.update(ctx);
        }
    }
}

/// The countdown that drops a Character's PvP Flag; [`expire_pvp_flag`] re-arms a held one.
#[table(
    accessor = game_pvp_flag_timer,
    name = "volatile_game_pvp_flag_timer",
    scheduled(expire_pvp_flag),
)]
pub struct PvpFlagTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    #[unique]
    pub character_guid: u64,
    pub scheduled_at: ScheduleAt,
    /// The last PvP combat pulse, cleared when a later combat begins; vmangos `inPvPCombat`.
    pub last_pvp_pulse_ms: Option<u64>,
    /// Whether the last zone check held the flag: a PvP-enforced zone outside a taxi flight.
    pub in_enforced_zone: bool,
    /// Frozen remainder while carrying a flag. The scheduled wakeup only renews the hold.
    #[default(None::<u64>)]
    pub carrier_remaining_ms: Option<u64>,
}

/// The countdown time left while a far teleport or a Transfer keeps the Character out of the world.
#[table(accessor = game_pvp_countdown_pause, name = "volatile_game_pvp_countdown_pause")]
pub struct PvpCountdownPause {
    #[primary_key]
    pub character_guid: u64,
    pub remaining_ms: u64,
    #[default(false)]
    pub in_enforced_zone: bool,
}

crate::outside_table_catalog!(game_pvp_flag_timer, game_pvp_countdown_pause);

crate::character_owned!(delete, fn sweep_delete_game_pvp_flag_timer(ctx, character_guid) {
    ctx.db.game_pvp_flag_timer().character_guid().delete(character_guid);
});
// A Transfer carries the pause; with none, the destination starts a fresh countdown.
crate::character_owned!(not_transported, fn sweep_transfer_game_pvp_flag_timer());
crate::character_owned!(delete, fn sweep_delete_game_pvp_countdown_pause(ctx, character_guid) {
    ctx.db.game_pvp_countdown_pause().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_pvp_countdown_pause(ctx, character_guid, io) {
    table = game_pvp_countdown_pause,
    primary_key = character_guid,
});

/// What holds a PvP Flag past its countdown, besides `PVP_DESIRED`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Hold {
    last_pvp_pulse_ms: Option<u64>,
    in_enforced_zone: bool,
    carrier_remaining_ms: Option<u64>,
}

impl PvpFlagTimer {
    fn hold(&self) -> Hold {
        Hold {
            last_pvp_pulse_ms: self.last_pvp_pulse_ms,
            in_enforced_zone: self.in_enforced_zone,
            carrier_remaining_ms: self.carrier_remaining_ms,
        }
    }

    fn remaining_ms(&self, ctx: &ReducerContext) -> u64 {
        if self.in_enforced_zone {
            return PVP_FLAG_MS;
        }
        if let Some(remaining) = self.carrier_remaining_ms {
            return remaining;
        }
        let ScheduleAt::Time(at) = self.scheduled_at else {
            return PVP_FLAG_MS;
        };
        let due = crate::time::scheduled_time(ctx, at).to_micros_since_unix_epoch();
        (due.max(0) as u64 / 1000)
            .saturating_sub(crate::time::now_ms(ctx))
            .min(PVP_FLAG_MS)
    }
}

/// HandleAuraModEffectImmunity freezes a running timer without enabling PvP.
pub(crate) fn carrier_changed(ctx: &ReducerContext, guid: u64, applied: bool) {
    let Some(timer) = ctx.db.game_pvp_flag_timer().character_guid().find(guid) else {
        return;
    };
    if applied == timer.carrier_remaining_ms.is_some() {
        return;
    }
    let remaining = timer.remaining_ms(ctx);
    let mut held = timer.hold();
    held.carrier_remaining_ms = applied.then_some(remaining);
    schedule(ctx, guid, remaining, held);
}

fn hold(ctx: &ReducerContext, character_guid: u64) -> Hold {
    ctx.db
        .game_pvp_flag_timer()
        .character_guid()
        .find(character_guid)
        .map_or_else(Hold::default, |timer| timer.hold())
}

pub(crate) fn is_flagged(unit: &WorldEntity) -> bool {
    unit.unit_flags & unit_flags::PVP != 0
}

fn is_ffa(character: &WorldEntity) -> bool {
    character.player_flags & player_flags::FFA_PVP != 0
}

/// vmangos `Unit::SetPvP`: sets or clears the flag on `character`, and on every unit it owns (Hunter
/// pets, demons, guardians). The caller saves `character`.
fn set_flag(ctx: &ReducerContext, character: &mut WorldEntity, flagged: bool) {
    let changed = flagged != is_flagged(character);
    if flagged {
        character.unit_flags |= unit_flags::PVP;
    } else {
        character.unit_flags &= !unit_flags::PVP;
    }
    if changed && is_ffa_realm(ctx) {
        let area = area_at(ctx, character);
        update_area(ctx, character, area.as_deref());
    }
    let owned: Vec<WorldEntity> = ctx
        .db
        .game_world_entity()
        .by_owner_guid()
        .filter(character.guid)
        .filter(|unit| is_flagged(unit) != flagged)
        .collect();
    for mut unit in owned {
        inherit_flag(character, &mut unit);
        unit.update(ctx);
    }
}

/// vmangos `Pet::InitStatsForLevel` and the summon effects: a unit its owner summons takes the
/// owner's flag.
pub(crate) fn inherit_flag(owner: &WorldEntity, unit: &mut WorldEntity) {
    unit.unit_flags = (owner.unit_flags & unit_flags::PVP) | (unit.unit_flags & !unit_flags::PVP);
}

/// The Character a unit acts for, as vmangos `GetAffectingPlayer`: itself, its Character charmer
/// or its owner; none for a Character a creature charms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Combatant {
    pub(crate) guid: u64,
    pub(crate) flagged: bool,
    pub(crate) ffa: bool,
}

impl Combatant {
    /// vmangos `IsFFAPvP() && IsFFAPvP()` on the two controlling Characters.
    pub(crate) fn both_ffa(self, other: Self) -> bool {
        self.ffa && other.ffa
    }
}

pub(crate) fn affecting_character(ctx: &ReducerContext, unit: &WorldEntity) -> Option<Combatant> {
    let of = |character: &WorldEntity| Combatant {
        guid: character.guid,
        flagged: is_flagged(character),
        ffa: is_ffa(character),
    };
    if unit.is_player() {
        return match crate::spell::charm::affecting_character(ctx, unit) {
            Some(guid) if guid == unit.guid => Some(of(unit)),
            Some(charmer) => ctx
                .db
                .game_world_entity()
                .guid()
                .find(charmer)
                .map(|c| of(&c)),
            None => None,
        };
    }
    if unit.owner_guid == 0 {
        return None;
    }
    ctx.db
        .game_world_entity()
        .guid()
        .find(unit.owner_guid)
        .filter(WorldEntity::is_player)
        .map(|owner| of(&owner))
}

/// vmangos `WorldObject::GetReactionTo`: two FFA PvP Characters, and their units, are hostile
/// unless one Character controls both or the two share a group.
pub(crate) fn ffa_rivals(ctx: &ReducerContext, by: Combatant, of: Combatant) -> bool {
    by.both_ffa(of) && by.guid != of.guid && !crate::group::same_group(ctx, by.guid, of.guid)
}

pub(crate) fn rival_units(ctx: &ReducerContext, unit: &WorldEntity, other: &WorldEntity) -> bool {
    let can_have_controller = |unit: &WorldEntity| unit.is_player() || unit.has_character_owner();
    if !can_have_controller(unit) || !can_have_controller(other) {
        return false;
    }
    let has_duels = crate::duel::has_duels(ctx);
    let Some(by) = affecting_character(ctx, unit).filter(|by| has_duels || by.ffa) else {
        return false;
    };
    affecting_character(ctx, other).is_some_and(|of| {
        (has_duels && crate::duel::active_opponents(ctx, by.guid, of.guid))
            || ffa_rivals(ctx, by, of)
    })
}

/// Arena areas grant FFA independently of ordinary PvP. On an FFA realm the zone
/// check also grants it to flagged players outside rest areas.
pub(crate) fn update_area(
    ctx: &ReducerContext,
    character: &mut WorldEntity,
    area: Option<&GameArea>,
) {
    if fights_all_in(ctx, character, area) {
        character.player_flags |= player_flags::FFA_PVP;
    } else {
        character.player_flags &= !player_flags::FFA_PVP;
    }
}

fn fights_all_in(ctx: &ReducerContext, character: &WorldEntity, area: Option<&GameArea>) -> bool {
    let arena = area.is_some_and(|area| area.flags & AREA_FLAG_ARENA != 0);
    let realm_ffa = is_flagged(character)
        && character.player_flags & player_flags::RESTING == 0
        && is_ffa_realm(ctx);
    !character.godmode && (arena || realm_ffa)
}

/// Whether [`update_area`] would change nothing.
pub(crate) fn settled_in_area(
    ctx: &ReducerContext,
    character: &WorldEntity,
    area: Option<&GameArea>,
) -> bool {
    fights_all_in(ctx, character, area) == is_ffa(character)
}

/// vmangos `WorldSession::HandleTogglePvP`: sets `PVP_DESIRED` to `desired`, or toggles it.
pub(crate) fn toggle(ctx: &ReducerContext, character_guid: u64, desired: Option<bool>) {
    let Some(mut character) = ctx.db.game_world_entity().guid().find(character_guid) else {
        return;
    };
    let was_desired = character.player_flags & player_flags::PVP_DESIRED != 0;
    if desired.unwrap_or(!was_desired) {
        character.player_flags |= player_flags::PVP_DESIRED;
        let held = hold(ctx, character_guid);
        refresh(ctx, &mut character, held);
    } else {
        character.player_flags &= !player_flags::PVP_DESIRED;
        // Clearing the wish lets a held countdown run; an already running one keeps its time.
        if was_desired && is_flagged(&character) {
            arm(ctx, &character, hold(ctx, character_guid));
        }
    }
    character.update(ctx);
}

/// vmangos `Player::UpdateZone`: entering a PvP-enforced zone flags the Character unless it
/// flies a taxi, the zone holds the flag, and leaving starts the countdown. Writes only on a
/// change; returns whether the zone enforces PvP. The caller saves `character`.
pub(crate) fn update_zone(
    ctx: &ReducerContext,
    character: &mut WorldEntity,
    zone: Option<&GameArea>,
) -> bool {
    let enforced = zone.is_some_and(|zone| in_enforced_zone(ctx, character, zone));
    let held = hold(ctx, character.guid);
    if enforced && !character.is_flying() {
        if !is_flagged(character) || !held.in_enforced_zone {
            let held = Hold {
                in_enforced_zone: true,
                ..held
            };
            refresh(ctx, character, held);
        }
    } else if held.in_enforced_zone {
        let held = Hold {
            in_enforced_zone: false,
            ..held
        };
        if is_flagged(character) {
            arm(ctx, character, held);
        } else {
            ctx.db
                .game_pvp_flag_timer()
                .character_guid()
                .delete(character.guid);
        }
    }
    enforced
}

/// What [`update_zone`] returns, if it would change nothing.
pub(crate) fn settled_in_zone(
    ctx: &ReducerContext,
    character: &WorldEntity,
    zone: Option<&GameArea>,
) -> Option<bool> {
    let enforced = zone.is_some_and(|zone| in_enforced_zone(ctx, character, zone));
    let held = special::ask(ctx, character.guid, special::PVP_TIMER, || {
        hold(ctx, character.guid).in_enforced_zone
    });
    let settled = if enforced && !character.is_flying() {
        held && is_flagged(character)
    } else {
        !held
    };
    settled.then_some(enforced)
}

/// Restores the saved PvP Flag and `PVP_DESIRED`, then runs the zone check, before viewers build
/// the CREATE. With `resume_paused`, an arrival resumes the paused countdown, as vmangos
/// `Player::Update` counts it only in world. Without it the countdown starts fresh, as vmangos
/// `Player::LoadFromDB` calls `UpdatePvP(true)`.
pub(crate) fn enter_world(
    ctx: &ReducerContext,
    saved: &Character,
    character: &mut WorldEntity,
    resume_paused: bool,
) {
    let timers = ctx.db.game_pvp_flag_timer();
    if !resume_paused {
        timers.character_guid().delete(character.guid);
    }
    let pauses = ctx.db.game_pvp_countdown_pause();
    let paused = pauses
        .character_guid()
        .find(character.guid)
        .filter(|_| resume_paused);
    pauses.character_guid().delete(character.guid);
    if saved.pvp_desired {
        character.player_flags |= player_flags::PVP_DESIRED;
    }
    if saved.pvp_flagged {
        set_flag(ctx, character, true);
        if paused.is_some() || timers.character_guid().find(character.guid).is_none() {
            let remaining = paused
                .as_ref()
                .map_or(PVP_FLAG_MS, |pause| pause.remaining_ms);
            let held = Hold {
                in_enforced_zone: paused.is_some_and(|pause| pause.in_enforced_zone),
                carrier_remaining_ms: crate::spell::carries_flag(ctx, character.guid)
                    .then_some(remaining),
                ..Hold::default()
            };
            schedule(ctx, character.guid, remaining, held);
        }
    }
    // Player::UpdateZone returns before touching the previous enforcement
    // state if the destination has no AreaTable entry.
    if let Some(zone) = zone_at(ctx, character) {
        update_zone(ctx, character, Some(&zone));
    }
    crate::honor::enter_world(ctx, character);
}

/// Whether a countdown stopped by [`pause_countdown`] still waits for its arrival.
pub(crate) fn countdown_paused(ctx: &ReducerContext, character_guid: u64) -> bool {
    let pauses = ctx.db.game_pvp_countdown_pause();
    pauses.character_guid().find(character_guid).is_some()
}

/// Stops the countdown of a Character that leaves the world on a far teleport or a Transfer.
pub(crate) fn pause_countdown(ctx: &ReducerContext, character_guid: u64) {
    let timers = ctx.db.game_pvp_flag_timer();
    let Some(timer) = timers.character_guid().find(character_guid) else {
        return;
    };
    let remaining_ms = timer.remaining_ms(ctx);
    timers.scheduled_id().delete(timer.scheduled_id);
    let pauses = ctx.db.game_pvp_countdown_pause();
    pauses.character_guid().delete(character_guid);
    pauses.insert(PvpCountdownPause {
        character_guid,
        remaining_ms,
        in_enforced_zone: timer.in_enforced_zone,
    });
}

/// vmangos `DELAYED_CAST_HONORLESS_TARGET` and `FlightPathMovementGenerator::Finalize`: an arrival
/// by teleport, WorldPort or taxi of a living Character in a PvP-enforced area casts 2479. The spell
/// has no visual, so vmangos `Spell::IsNeedSendToClient` sends no cast packets for it.
pub(crate) fn landed(ctx: &ReducerContext, character_guid: u64) {
    let Some(character) = ctx.db.game_world_entity().guid().find(character_guid) else {
        return;
    };
    // vmangos `Unit::AddSpellAuraHolder` gives a dead unit no Aura.
    if character.dead
        || !zone_at(ctx, &character).map_or_else(
            || hold(ctx, character_guid).in_enforced_zone,
            |zone| in_enforced_zone(ctx, &character, &zone),
        )
    {
        return;
    }
    let level = character.level.min(u32::from(u8::MAX)) as u8;
    let spell = crate::honor::HONORLESS_TARGET_SPELL;
    if let Err(cause) = crate::spell::cast_unseen_on_self(ctx, character_guid, spell, level) {
        spacetimedb::log::info!("Honorless Target on {character_guid} refused: {cause}");
    }
}

/// vmangos `Player::UpdateCharacterFlags`: the Character row keeps the PvP Flag and `PVP_DESIRED`.
pub(crate) fn save(character: &WorldEntity, saved: &mut Character) {
    saved.pvp_flagged = is_flagged(character);
    saved.pvp_desired = character.player_flags & player_flags::PVP_DESIRED != 0;
}

/// vmangos `Player::ActivateTaxiPathTo` calls `UpdatePvP(false, true)`: take-off drops the PvP Flag
/// and its countdown unless the Character wants PvP. The caller saves `character`.
pub(crate) fn take_off(ctx: &ReducerContext, character: &mut WorldEntity) {
    if character.player_flags & player_flags::PVP_DESIRED != 0 {
        return;
    }
    clear_flag(ctx, character);
}

fn clear_flag(ctx: &ReducerContext, character: &mut WorldEntity) {
    set_flag(ctx, character, false);
    ctx.db
        .game_pvp_flag_timer()
        .character_guid()
        .delete(character.guid);
}

/// Runs the zone and area checks where a near teleport left the Character; movement's own check
/// skips it.
pub(crate) fn recheck_zone(ctx: &ReducerContext, character_guid: u64) {
    let Some(mut character) = ctx.db.game_world_entity().guid().find(character_guid) else {
        return;
    };
    let flags = (character.unit_flags, character.player_flags);
    let area = area_at(ctx, &character);
    let zone = area
        .as_ref()
        .and_then(|area| ctx.db.game_area().id().find(crate::terrain::zone_of(area)));
    update_zone(ctx, &mut character, zone.as_ref());
    update_area(ctx, &mut character, area.as_deref());
    if (character.unit_flags, character.player_flags) != flags {
        character.update(ctx);
    }
}

fn area_at(ctx: &ReducerContext, character: &WorldEntity) -> Option<Rc<GameArea>> {
    let at = crate::world::position(ctx, character);
    crate::terrain::area_at_height(ctx, character.map_id, at.x, at.y, at.z)
}

fn zone_at(ctx: &ReducerContext, character: &WorldEntity) -> Option<Rc<GameArea>> {
    area_at(ctx, character).and_then(|area| {
        ctx.db
            .game_area()
            .id()
            .find_shared(crate::terrain::zone_of(&area))
    })
}

/// vmangos `Player::UpdateZone`: an enemy capital enforces PvP, a battleground does for its
/// Characters, and on a PvP Realm so does every zone the Character's team does not control.
pub(crate) fn in_enforced_zone(
    ctx: &ReducerContext,
    character: &WorldEntity,
    zone: &GameArea,
) -> bool {
    let team = faction::team_for_race(character.race());
    let enemy_ground =
        |owner: u32| team != owner && (zone.flags & AREA_FLAG_CAPITAL != 0 || is_pvp_realm(ctx));
    match zone.faction_group {
        AREA_TEAM_ALLIANCE => enemy_ground(faction::TEAM_ALLIANCE),
        AREA_TEAM_HORDE => enemy_ground(faction::TEAM_HORDE),
        AREA_TEAM_NONE => {
            is_pvp_realm(ctx) || crate::battleground::participates(ctx, character.guid)
        }
        _ => false,
    }
}

fn in_enforced_area(ctx: &ReducerContext, character: &WorldEntity) -> bool {
    zone_at(ctx, character).is_some_and(|zone| in_enforced_zone(ctx, character, &zone))
}

pub(crate) fn is_ffa_realm(ctx: &ReducerContext) -> bool {
    ctx.db
        .game_realm()
        .iter()
        .any(|realm| realm.realm_type == realm_type::FFA_PVP)
}

fn is_pvp_realm(ctx: &ReducerContext) -> bool {
    thread_local! {
        static HELD: RefCell<Derived<Option<bool>>> = RefCell::default();
    }
    let realms = ctx.db.game_realm();
    let load = || {
        realms.iter().any(|realm| {
            matches!(
                realm.realm_type,
                realm_type::PVP | realm_type::RP_PVP | realm_type::FFA_PVP
            )
        })
    };
    let held = HELD.with_borrow_mut(|held| *held.at(realms.revision()).get_or_insert_with(load));
    crate::pass::audit("PvP Realm", || held, load);
    held
}

fn rivals(ctx: &ReducerContext, by: Combatant, of: Combatant) -> bool {
    by.guid != of.guid && !by.both_ffa(of) && !crate::duel::active_opponents(ctx, by.guid, of.guid)
}

/// EffectOpenLock touches the trap owner without starting combat or refreshing the victim.
pub(crate) fn disarmed_trap(ctx: &ReducerContext, caster: &WorldEntity, owner: u64) {
    let Some(victim) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(owner)
        .filter(is_flagged)
    else {
        return;
    };
    let Some(by) = affecting_character(ctx, caster) else {
        return;
    };
    let of = affecting_character(ctx, &victim);
    if of.is_none_or(|of| rivals(ctx, by, of)) {
        pulse(ctx, by.guid, false, of.is_some());
    }
}

/// vmangos `Unit::TogglePlayerPvPFlagOnAttackVictim` and `Unit::SetInCombatWithAggressor`: harm
/// to a flagged unit flags the attacker's Character, and harm from a flagged one keeps the victim's
/// Character flagged. Neither counts between one Character's units, Duel opponents or two FFA PvP
/// Characters.
pub(crate) fn harmed(ctx: &ReducerContext, attacker: &WorldEntity, victim: &WorldEntity) {
    let by = affecting_character(ctx, attacker);
    let of = affecting_character(ctx, victim);
    if let Some(by) = by {
        let victim_flagged = is_flagged(victim) || of.is_some_and(|of| of.flagged);
        if victim_flagged && of.is_none_or(|of| rivals(ctx, by, of)) {
            pulse(ctx, by.guid, true, of.is_some());
        }
    }
    if let (Some(by), Some(of)) = (by, of) {
        if (is_flagged(attacker) || by.flagged) && rivals(ctx, by, of) {
            pulse(ctx, of.guid, true, false);
        }
    }
}

/// vmangos `Unit::SetInCombatWithAssisted`: `assist` is help to a unit in combat, otherwise a flag only.
fn helped(ctx: &ReducerContext, helper: &WorldEntity, target: &WorldEntity, assist: bool) {
    let (Some(by), Some(of)) = (
        affecting_character(ctx, helper),
        affecting_character(ctx, target),
    ) else {
        return;
    };
    if !is_flagged(target) {
        return;
    }
    if assist {
        if by.guid != of.guid {
            let contested = if of.guid == target.guid {
                target.player_flags & player_flags::CONTESTED_PVP != 0
            } else {
                ctx.db
                    .game_world_entity()
                    .guid()
                    .find(of.guid)
                    .is_some_and(|owner| owner.player_flags & player_flags::CONTESTED_PVP != 0)
            };
            pulse(
                ctx,
                by.guid,
                hold(ctx, of.guid).last_pvp_pulse_ms.is_some(),
                contested,
            );
        }
    } else if of.guid != helper.guid {
        pulse(ctx, by.guid, false, false);
    }
}

/// vmangos `DoSpellHitOnUnit`: NO_THREAT falls to the target-kind check; NO_INITIAL_THREAT flags none.
pub(crate) fn spell_targeted(
    ctx: &ReducerContext,
    caster_guid: u64,
    target_guid: u64,
    spell: &crate::Spell,
    e: &crate::SpellEffect,
) {
    if e.kind == lyracore_shared::spell::taxonomy::E_DUEL {
        return;
    }
    let (Some(caster), Some(target)) = (
        crate::pass::unit(ctx, caster_guid),
        crate::pass::unit(ctx, target_guid),
    ) else {
        return;
    };
    match crate::combat::relation(ctx, &caster, &target) {
        crate::combat::Relation::SelfUnit => {}
        crate::combat::Relation::Friendly => {
            if target.in_combat() && spell.attributes_ex & SPELL_ATTR_EX_NO_THREAT == 0 {
                if spell.attributes_ex_2 & SPELL_ATTR_EX2_NO_INITIAL_THREAT == 0 {
                    helped(ctx, &caster, &target, true);
                }
            } else if crate::spell::helps_units(e.target) {
                helped(ctx, &caster, &target, false);
            }
        }
        crate::combat::Relation::Neutral | crate::combat::Relation::Hostile => {
            harmed(ctx, &caster, &target)
        }
    }
}

/// A new combat ends the PvP combat of an earlier pulse; a pulse in this transaction stays.
pub(crate) fn combat_began(ctx: &ReducerContext, character_guid: u64) {
    let timers = ctx.db.game_pvp_flag_timer();
    let Some(mut timer) = timers.character_guid().find(character_guid) else {
        return;
    };
    let Some(pulse_ms) = timer.last_pvp_pulse_ms else {
        return;
    };
    if pulse_ms >= crate::time::now_ms(ctx) {
        pause_contested(ctx, character_guid);
        return;
    }
    timer.last_pvp_pulse_ms = None;
    timers.scheduled_id().update(timer);
}

/// vmangos `Player::UpdatePvPFlagTimer`: the flag drops when the countdown ends, unless the
/// Character carries a flag, wants PvP, fights in PvP combat or stands in a PvP-enforced zone.
#[spacetimedb::reducer]
pub fn expire_pvp_flag(ctx: &ReducerContext, timer: PvpFlagTimer) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_pvp_flag_timer()
        .scheduled_id()
        .delete(timer.scheduled_id);
    let Some(mut character) = ctx.db.game_world_entity().guid().find(timer.character_guid) else {
        return;
    };
    if !is_flagged(&character) {
        return;
    }
    let held = timer.hold();
    // A teleport or a death can leave the zone with no zone check; that counts as leaving now.
    if held.in_enforced_zone && (character.is_flying() || !in_enforced_area(ctx, &character)) {
        let held = Hold {
            in_enforced_zone: false,
            ..held
        };
        arm(ctx, &character, held);
        return;
    }
    if held.carrier_remaining_ms.is_some() {
        schedule(ctx, character.guid, PVP_FLAG_MS, held);
        return;
    }
    let frozen = (held.last_pvp_pulse_ms.is_some() && character.in_combat())
        || held.in_enforced_zone
        || character.player_flags & player_flags::PVP_DESIRED != 0;
    if frozen {
        arm(ctx, &character, held);
        return;
    }
    set_flag(ctx, &mut character, false);
    character.update(ctx);
}

/// Script command 86 overrides the countdown but leaves the player's PvP preference alone.
pub(crate) fn script_flag(ctx: &ReducerContext, mut player: WorldEntity, enabled: bool) {
    if enabled {
        let held = hold(ctx, player.guid);
        refresh(ctx, &mut player, held);
    } else {
        clear_flag(ctx, &mut player);
    }
    player.update(ctx);
}

/// Player::AddQuest refreshes the PvP flag without starting PvP combat.
pub(crate) fn accepted_pvp_quest(ctx: &ReducerContext, character_guid: u64) {
    pulse(ctx, character_guid, false, false);
}

fn pulse(ctx: &ReducerContext, character_guid: u64, pvp_combat: bool, contested: bool) {
    let Some(mut character) = ctx.db.game_world_entity().guid().find(character_guid) else {
        return;
    };
    // A real attack during the transient mark must still publish the new flag.
    if contested
        && !character.dead
        && !character.godmode
        && transient_contested(ctx, character_guid)
    {
        character.player_flags &= !player_flags::CONTESTED_PVP;
        character = character.update_unshown(ctx);
    }
    let previous = (character.unit_flags, character.player_flags);
    let mut held = hold(ctx, character_guid);
    if pvp_combat {
        held.last_pvp_pulse_ms = Some(crate::time::now_ms(ctx));
    }
    if contested && !character.dead && !character.godmode {
        character.player_flags |= player_flags::CONTESTED_PVP;
        arm_contested(
            ctx,
            character_guid,
            CONTESTED_MS,
            character.in_combat() && held.last_pvp_pulse_ms.is_some(),
        );
    } else if pvp_combat
        && character.in_combat()
        && character.player_flags & player_flags::CONTESTED_PVP != 0
    {
        pause_contested(ctx, character_guid);
    }
    refresh(ctx, &mut character, held);
    if previous != (character.unit_flags, character.player_flags) {
        character.update(ctx);
    }
}

/// vmangos `Player::UpdatePvP(true)`: flags `character` and restarts its countdown; the caller
/// saves `character`.
fn refresh(ctx: &ReducerContext, character: &mut WorldEntity, mut held: Hold) {
    if !is_flagged(character) && crate::spell::carries_flag(ctx, character.guid) {
        held.carrier_remaining_ms = Some(PVP_FLAG_MS);
    }
    set_flag(ctx, character, true);
    arm(ctx, character, held);
}

fn arm(ctx: &ReducerContext, character: &WorldEntity, mut held: Hold) {
    held.carrier_remaining_ms = held.carrier_remaining_ms.map(|_| PVP_FLAG_MS);
    let now_ms = crate::time::now_ms(ctx);
    let start_ms = countdown_start_ms(
        now_ms,
        held.last_pvp_pulse_ms,
        character.in_combat(),
        character.combat_until_ms,
    );
    let delay_ms = start_ms.saturating_sub(now_ms).saturating_add(PVP_FLAG_MS);
    schedule(ctx, character.guid, delay_ms, held);
}

fn schedule(ctx: &ReducerContext, character_guid: u64, delay_ms: u64, held: Hold) {
    let timers = ctx.db.game_pvp_flag_timer();
    timers.character_guid().delete(character_guid);
    let due = after_ms(
        ctx,
        if held.carrier_remaining_ms.is_some() {
            PVP_FLAG_MS
        } else {
            delay_ms
        },
    );
    timers.insert(PvpFlagTimer {
        scheduled_id: 0,
        character_guid,
        scheduled_at: crate::time::schedule_time(ctx, due),
        last_pvp_pulse_ms: held.last_pvp_pulse_ms,
        in_enforced_zone: held.in_enforced_zone,
        carrier_remaining_ms: held.carrier_remaining_ms,
    });
}

/// vmangos freezes the countdown in PvP combat; a pulse now keeps combat for `COMBAT_DROP_MS`.
fn countdown_start_ms(
    now_ms: u64,
    last_pvp_pulse_ms: Option<u64>,
    in_combat: bool,
    combat_until_ms: u64,
) -> u64 {
    match last_pvp_pulse_ms {
        None => now_ms,
        Some(pulse_ms) if pulse_ms == now_ms => {
            combat_until_ms.max(now_ms + crate::combat::COMBAT_DROP_MS)
        }
        Some(_) if in_combat => combat_until_ms.max(now_ms),
        Some(_) => now_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::countdown_start_ms;
    use crate::combat::COMBAT_DROP_MS;

    #[test]
    fn the_countdown_starts_now_outside_pvp_combat() {
        assert_eq!(countdown_start_ms(1_000, None, true, 9_000), 1_000);
        assert_eq!(countdown_start_ms(1_000, Some(400), false, 9_000), 1_000);
    }

    #[test]
    fn pvp_combat_holds_the_countdown_until_combat_ends() {
        assert_eq!(countdown_start_ms(1_000, Some(400), true, 9_000), 9_000);
        assert_eq!(countdown_start_ms(1_000, Some(400), true, 0), 1_000);
        assert_eq!(
            countdown_start_ms(1_000, Some(1_000), false, 0),
            1_000 + COMBAT_DROP_MS
        );
        assert_eq!(countdown_start_ms(1_000, Some(1_000), true, 90_000), 90_000);
    }
}
