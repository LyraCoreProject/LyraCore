use lyracore_shared::constants::go_type;
use lyracore_shared::spell::taxonomy::E_SUMMON_PLAYER;
use spacetimedb::{
    log, reducer, table, ReducerContext, ScheduleAt, SpacetimeType, Table, TimeDuration, Timestamp,
};

use crate::actor::{ActionRefusal, ActionRefusalKind};
use crate::gameobject::{
    game_gameobject, game_gameobject_query, game_gameobject_ritual, game_gameobject_template,
    GameObject, GameObjectRitual, RITUAL_BAND,
};
use crate::spell::{CastRefusalReason, SpellCastEventKind};
use crate::{game_spell, game_spell_effect, game_world_entity, SpellCastEvent, WorldEntity};

// vmangos MAX_PLAYER_SUMMON_DELAY.
pub(crate) const SUMMON_OFFER_MICROS: i64 = 120_000_000;
// Module GameObject states are the inverse of the client's READY and ACTIVE states.
const PORTAL_READY: u8 = 0;
const PORTAL_ACTIVE: u8 = 1;

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RitualPhase {
    /// The owner channels and the object waits for its participants.
    Gathering,
    /// Enough participants stay; the owner casts the ritual's spell.
    Summoning,
    /// The spell was refused; the active object stays until the owner stops channelling.
    Spent,
}

#[table(accessor = game_summoning_ritual, name = "volatile_game_summoning_ritual")]
pub struct SummoningRitual {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[unique]
    pub go_guid: u64,
    pub entry: u32,
    pub owner_guid: u64,
    pub spell_id: u32,
    pub summon_target_guid: u64,
    pub phase: RitualPhase,
    pub expires_at: Timestamp,
    #[default(0u32)]
    pub caster_level: u32,
}

#[table(
    accessor = game_summoning_ritual_participant,
    name = "volatile_game_summoning_ritual_participant",
    index(accessor = by_ritual, btree(columns = [ritual_id]))
)]
pub struct RitualParticipant {
    #[primary_key]
    pub character_guid: u64,
    pub ritual_id: u64,
}

#[table(
    accessor = game_summoning_ritual_schedule,
    name = "volatile_game_summoning_ritual_schedule",
    scheduled(advance_summoning_ritual),
    index(accessor = by_ritual, btree(columns = [ritual_id]))
)]
pub struct SummoningRitualSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub ritual_id: u64,
}

#[table(accessor = game_summon_offer, name = "volatile_game_summon_offer")]
pub struct SummonOffer {
    #[primary_key]
    pub target_guid: u64,
    pub summoner_guid: u64,
    pub map_id: u32,
    pub instance_id: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub expires_at: Timestamp,
}

crate::outside_table_catalog!(
    game_summoning_ritual,
    game_summoning_ritual_participant,
    game_summoning_ritual_schedule,
    game_summon_offer
);

fn after(ctx: &ReducerContext, micros: i64) -> Timestamp {
    let now = crate::time::now(ctx);
    now.checked_add(TimeDuration::from_micros(micros))
        .unwrap_or(now)
}

fn schedule(ctx: &ReducerContext, ritual_id: u64, due: Timestamp) {
    let schedules = ctx.db.game_summoning_ritual_schedule();
    for row in schedules.by_ritual().filter(ritual_id).collect::<Vec<_>>() {
        schedules.scheduled_id().delete(row.scheduled_id);
    }
    schedules.insert(SummoningRitualSchedule {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        ritual_id,
    });
}

fn summons_player(ctx: &ReducerContext, spell_id: u32) -> bool {
    ctx.db
        .game_spell_effect()
        .by_spell()
        .filter(spell_id)
        .any(|effect| effect.kind == E_SUMMON_PLAYER)
}

fn spell_duration_micros(ctx: &ReducerContext, spell_id: u32) -> Option<i64> {
    let duration_ms = ctx.db.game_spell().spell_id().find(spell_id)?.duration_ms;
    // DBC duration -1 imports as u32::MAX; it and 0 leave the channel to end some other way.
    (duration_ms != u32::MAX && duration_ms != 0).then_some(i64::from(duration_ms) * 1_000)
}

// GetLosHitPosition backs off from a wall by 1.5 yards, clamped at the ray origin.
fn before_wall(from: [f32; 3], hit: [f32; 3]) -> [f32; 3] {
    let distance = (hit[0] - from[0])
        .hypot(hit[1] - from[1])
        .hypot(hit[2] - from[2]);
    if distance <= 1.5 {
        return from;
    }
    std::array::from_fn(|i| hit[i] - (hit[i] - from[i]) * 1.5 / distance)
}

pub(crate) fn transmitted_position(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: &crate::Spell,
    radius: f32,
    dest: Option<(f32, f32, f32)>,
) -> crate::world::Position {
    let at = crate::world::position(ctx, caster);
    let orientation = at.orientation;
    if let Some((x, y, z)) = dest {
        return crate::world::Position {
            x,
            y,
            z,
            orientation,
        };
    }
    let (distance, angle, rise) = if radius > 0.0 && spell.speed_yps == 0.0 {
        (radius, orientation, 0.5)
    } else {
        let max = spell.range_yd as f32;
        let spread = max - spell.min_range_yd;
        let arc =
            spread / (max + crate::combat::reach::bounding_radius(ctx, caster)).max(f32::EPSILON);
        (
            spell.min_range_yd + ctx.random::<f32>() * spread,
            orientation + arc * (ctx.random::<f32>() - 0.5),
            2.0,
        )
    };
    let from = [at.x, at.y, at.z + rise];
    let to = [
        at.x + distance * angle.cos(),
        at.y + distance * angle.sin(),
        at.z,
    ];
    let [x, y, z] = crate::vmap::los_ray(ctx, caster.map_id, caster.instance_id, from, to)
        .map_or(to, |hit| before_wall(from, hit));
    crate::world::Position {
        x,
        y,
        z,
        orientation,
    }
}

/// EffectTransmitted places the object and starts a channel only for rituals.
pub(crate) fn place(
    ctx: &ReducerContext,
    caster_guid: u64,
    spell: &crate::Spell,
    effect: &crate::SpellEffect,
    dest: Option<(f32, f32, f32)>,
) -> Option<u64> {
    let spell_id = spell.spell_id;
    let entry = effect.p0.max(0) as u32;
    let kind = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(entry)
        .map(|template| template.type_id)?;
    let caster = ctx.db.game_world_entity().guid().find(caster_guid)?;
    let at = if kind == go_type::SUMMONING_RITUAL && dest.is_none() {
        crate::world::position(ctx, &caster)
    } else {
        transmitted_position(ctx, &caster, spell, effect.radius_yd, dest)
    };
    if kind != go_type::SUMMONING_RITUAL {
        let portal = crate::gameobject::script::ObjectSummon {
            entry,
            seconds: spell_duration_micros(ctx, spell_id).map_or(0, |us| (us / 1_000_000) as u32),
            x_bits: 0,
            y_bits: 0,
            z_bits: 0,
            orientation_bits: 0,
        };
        return match portal.place_by_spell(
            ctx,
            (caster.map_id, caster.instance_id),
            at,
            caster_guid,
            spell_id,
        ) {
            Ok(go) => Some(crate::gameobject::script::client_id(ctx, &go)),
            Err(error) => {
                log::warn!("spell {spell_id} failed to place object {entry}: {error}");
                None
            }
        };
    }
    if !caster.is_player() {
        return None;
    }
    let data = ctx.db.game_gameobject_ritual().entry().find(entry)?;
    let player_summon = summons_player(ctx, data.spell_id);
    leave(ctx, caster_guid);
    let rituals = ctx.db.game_summoning_ritual();
    let duration = spell_duration_micros(ctx, spell_id);
    let mut ritual = rituals.insert(SummoningRitual {
        id: 0,
        go_guid: 0,
        entry,
        owner_guid: caster_guid,
        spell_id,
        // vmangos EffectTransmitted takes the caster's selection as the summon target.
        summon_target_guid: if player_summon { caster.target_guid } else { 0 },
        caster_level: caster.level,
        phase: RitualPhase::Gathering,
        expires_at: duration.map_or_else(|| crate::time::timer_never(ctx), |us| after(ctx, us)),
    });
    let Some(go_guid) = crate::gameobject::banded_object_guid(RITUAL_BAND, caster_guid, ritual.id)
    else {
        log::warn!("Summoning Ritual {} has no free object guid", ritual.id);
        rituals.id().delete(ritual.id);
        return None;
    };
    let portal = GameObject {
        guid: go_guid,
        template_entry: entry,
        map_id: caster.map_id,
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: at.orientation,
        state: PORTAL_READY,
        created_at: crate::time::now(ctx),
        respawn_at_micros: 0,
        instance_id: caster.instance_id,
        grid_x: 0,
        grid_y: 0,
        cell: 0,
        rotation_0: 0.0,
        rotation_1: 0.0,
        rotation_2: 0.0,
        rotation_3: 0.0,
        animation_progress: 100,
        respawn_min_secs: 0,
        respawn_max_secs: 0,
        spawn_flags: 0,
        despawned: false,
    };
    if let Err(error) = portal.try_insert(ctx) {
        log::warn!(
            "Summoning Ritual {} object did not insert: {error}",
            ritual.id
        );
        rituals.id().delete(ritual.id);
        return None;
    }
    ritual.go_guid = go_guid;
    let ritual = rituals.id().update(ritual);
    schedule(ctx, ritual.id, ritual.expires_at);
    join(ctx, &ritual, caster_guid, spell_id);
    Some(go_guid)
}

fn join(ctx: &ReducerContext, ritual: &SummoningRitual, character_guid: u64, channel_spell: u32) {
    ctx.db
        .game_summoning_ritual_participant()
        .insert(RitualParticipant {
            character_guid,
            ritual_id: ritual.id,
        });
    if channel_spell == 0 {
        return;
    }
    let duration_ms = spell_duration_micros(ctx, channel_spell).map_or(u32::MAX, |us| {
        (us / 1_000).clamp(0, i64::from(u32::MAX)) as u32
    });
    // GameObject::AddUniqueUse triggers the helper's visual, even when it uses the owner's spell.
    crate::spell::record_channel_origin(
        ctx,
        character_guid,
        channel_spell,
        character_guid != ritual.owner_guid,
    );
    crate::native::aura::channel_started(ctx, character_guid, channel_spell, duration_ms);
}

fn participants(ctx: &ReducerContext, ritual_id: u64) -> Vec<RitualParticipant> {
    ctx.db
        .game_summoning_ritual_participant()
        .by_ritual()
        .filter(ritual_id)
        .collect()
}

// Permanent altars have no summoner. All participants channel the object visual.
fn assist_altar(ctx: &ReducerContext, guid: u64, portal: &GameObject) -> Result<(), String> {
    let user = crate::helpers::live_entity(ctx, guid)?;
    if !user.is_player() || user.instance_id != portal.instance_id || user.map_id != portal.map_id {
        return Err("only a player at the altar can participate".into());
    }
    if portal.map_id == 70 {
        crate::encounter::dungeons::uldaman::altar_ready(ctx, &user, portal.template_entry)?;
    }
    let data = ctx
        .db
        .game_gameobject_ritual()
        .entry()
        .find(portal.template_entry)
        .ok_or("the altar has no ritual data")?;
    let rituals = ctx.db.game_summoning_ritual();
    if let Some(row) = ctx
        .db
        .game_summoning_ritual_participant()
        .character_guid()
        .find(guid)
    {
        if rituals
            .id()
            .find(row.ritual_id)
            .is_some_and(|r| r.go_guid == portal.guid)
        {
            return Ok(());
        }
    }
    crate::spell::break_channel(ctx, guid);
    let ritual = rituals.go_guid().find(portal.guid).unwrap_or_else(|| {
        rituals.insert(SummoningRitual {
            id: 0,
            go_guid: portal.guid,
            entry: portal.template_entry,
            owner_guid: 0,
            spell_id: data.spell_id,
            summon_target_guid: 0,
            caster_level: 0,
            phase: RitualPhase::Gathering,
            expires_at: crate::time::timer_never(ctx),
        })
    });
    join(ctx, &ritual, guid, data.anim_spell_id);
    let users = participants(ctx, ritual.id);
    if users.len() >= data.required_participants as usize {
        for participant in users {
            leave(ctx, participant.character_guid);
        }
        crate::spell::cast_triggered(ctx, guid, data.spell_id, user.level as u8, guid)?;
        if portal.map_id == 30 {
            crate::creatures::alterac_troops::call_boss(ctx, portal, &user)?;
        }
    }
    Ok(())
}

/// A participant uses the ritual object, as vmangos `GameObject::Use` for a summoning ritual.
pub(crate) fn assist(
    ctx: &ReducerContext,
    user_guid: u64,
    mut portal: GameObject,
) -> Result<(), String> {
    if portal.instance_id != 0
        && matches!(
            (portal.map_id, portal.template_entry),
            (70, 130511 | 133234) | (30, 178465 | 178670)
        )
    {
        return assist_altar(ctx, user_guid, &portal);
    }
    let ritual = ctx
        .db
        .game_summoning_ritual()
        .go_guid()
        .find(portal.guid)
        .ok_or("this Summoning Ritual has ended")?;
    let data = ctx
        .db
        .game_gameobject_ritual()
        .entry()
        .find(ritual.entry)
        .ok_or("this GameObject has no Summoning Ritual data")?;
    if user_guid == ritual.owner_guid {
        return Err("the ritual's owner already channels it".into());
    }
    if data.casters_grouped && !crate::group::same_group(ctx, user_guid, ritual.owner_guid) {
        return Err("only the owner's party or raid can join the ritual".into());
    }
    let participants = ctx.db.game_summoning_ritual_participant();
    if participants
        .character_guid()
        .find(ritual.owner_guid)
        .is_none_or(|owner| owner.ritual_id != ritual.id)
    {
        return Err("the ritual's owner no longer channels it".into());
    }
    if participants
        .character_guid()
        .find(user_guid)
        .is_some_and(|row| row.ritual_id == ritual.id)
    {
        return Ok(());
    }
    crate::spell::break_channel(ctx, user_guid);
    join(ctx, &ritual, user_guid, data.anim_spell_id);
    let count = self::participants(ctx, ritual.id).len();
    if count < data.required_participants as usize
        || data.spell_id == 0
        || ritual.phase != RitualPhase::Gathering
    {
        return Ok(());
    }
    portal.state = PORTAL_ACTIVE;
    portal.update(ctx);
    let Some(owner) = ctx.db.game_world_entity().guid().find(ritual.owner_guid) else {
        return Ok(());
    };
    // vmangos Spell::prepare refuses the ritual spell before its cast bar starts.
    if let Err(reason) = check_ritual_target(ctx, &owner, &ritual, &data) {
        crate::native::summon::cast_refused(ctx, owner.guid, data.spell_id, reason);
        ctx.db.game_summoning_ritual().id().update(SummoningRitual {
            phase: RitualPhase::Spent,
            ..ritual
        });
        return Ok(());
    }
    let cast_ms = ctx
        .db
        .game_spell()
        .spell_id()
        .find(data.spell_id)
        .map_or(0, |spell| spell.cast_time_ms);
    let ritual = ctx.db.game_summoning_ritual().id().update(SummoningRitual {
        phase: RitualPhase::Summoning,
        ..ritual
    });
    schedule(ctx, ritual.id, after(ctx, i64::from(cast_ms) * 1_000));
    SpellCastEvent::insert(
        ctx,
        SpellCastEvent {
            target_guid: if summons_player(ctx, data.spell_id) {
                ritual.summon_target_guid
            } else {
                crate::native::object::client_id(ctx, ritual.go_guid)
            },
            cast_time_ms: cast_ms,
            ..SpellCastEvent::signal_at(ctx, &owner, data.spell_id, SpellCastEventKind::Start)
        },
    );
    Ok(())
}

/// The spell a Character channels for its Summoning Ritual: the owner's spell or the object's.
pub(crate) fn channel_spell(ctx: &ReducerContext, character_guid: u64) -> Option<u32> {
    let row = ctx
        .db
        .game_summoning_ritual_participant()
        .character_guid()
        .find(character_guid)?;
    let ritual = ctx.db.game_summoning_ritual().id().find(row.ritual_id)?;
    if ritual.owner_guid == character_guid {
        return Some(ritual.spell_id);
    }
    ctx.db
        .game_gameobject_ritual()
        .entry()
        .find(ritual.entry)
        .map(|data| data.anim_spell_id)
        .filter(|&spell_id| spell_id != 0)
}

/// vmangos `RemoveUniqueUse` after the `Spell::cancel` failure; returns whether it had a channel.
pub(crate) fn leave(ctx: &ReducerContext, character_guid: u64) -> bool {
    let participants = ctx.db.game_summoning_ritual_participant();
    let Some(row) = participants.character_guid().find(character_guid) else {
        return false;
    };
    let channelled = channel_spell(ctx, character_guid);
    participants.character_guid().delete(character_guid);
    crate::native::aura::channel_ended(ctx, character_guid);
    if let Some(spell_id) = channelled {
        crate::spell::channel_cancelled(ctx, character_guid, spell_id, None);
    }
    let Some(ritual) = ctx.db.game_summoning_ritual().id().find(row.ritual_id) else {
        return true;
    };
    let data = ctx.db.game_gameobject_ritual().entry().find(ritual.entry);
    if ritual.owner_guid == 0 {
        if self::participants(ctx, ritual.id).is_empty() {
            ctx.db.game_summoning_ritual().id().delete(ritual.id);
        }
        return true;
    }
    let required = data.as_ref().map_or(0, |data| data.required_participants) as usize;
    let summoning = ritual.phase == RitualPhase::Summoning;
    if character_guid != ritual.owner_guid
        && !(summoning && self::participants(ctx, ritual.id).len() < required)
    {
        return true;
    }
    let owner = ctx.db.game_world_entity().guid().find(ritual.owner_guid);
    if let (true, Some(owner)) = (summoning, owner) {
        let spell_id = data.as_ref().map_or(0, |data| data.spell_id);
        SpellCastEvent::insert(
            ctx,
            SpellCastEvent {
                is_interrupted: true,
                failure_reason: CastRefusalReason::Interrupted.failure_code(),
                ..SpellCastEvent::signal_at(ctx, &owner, spell_id, SpellCastEventKind::Interrupt)
            },
        );
    }
    if data.is_some_and(|data| data.persistent) {
        rest(ctx, ritual);
    } else {
        end(ctx, ritual);
    }
    true
}

/// A persistent ritual object returns to waiting for participants.
fn rest(ctx: &ReducerContext, ritual: SummoningRitual) {
    if let Some(mut portal) = ctx.db.game_gameobject().guid().find(ritual.go_guid) {
        portal.state = PORTAL_READY;
        portal.update(ctx);
    }
    let ritual = ctx.db.game_summoning_ritual().id().update(SummoningRitual {
        phase: RitualPhase::Gathering,
        ..ritual
    });
    schedule(ctx, ritual.id, ritual.expires_at);
}

/// Removes the ritual object and ends every participant's channel. vmangos `Spell::update` cancels
/// a helper's visual channel once its ritual object is gone, so a helper also sees it fail.
fn end(ctx: &ReducerContext, ritual: SummoningRitual) {
    for row in participants(ctx, ritual.id) {
        let helper_channel = (row.character_guid != ritual.owner_guid)
            .then(|| channel_spell(ctx, row.character_guid))
            .flatten();
        ctx.db
            .game_summoning_ritual_participant()
            .character_guid()
            .delete(row.character_guid);
        crate::native::aura::channel_ended(ctx, row.character_guid);
        if let Some(spell_id) = helper_channel {
            crate::spell::channel_cancelled(ctx, row.character_guid, spell_id, None);
        }
    }
    let schedules = ctx.db.game_summoning_ritual_schedule();
    for row in schedules.by_ritual().filter(ritual.id).collect::<Vec<_>>() {
        schedules.scheduled_id().delete(row.scheduled_id);
    }
    ctx.db.game_summoning_ritual().id().delete(ritual.id);
    GameObject::delete(ctx, ritual.go_guid);
}

#[reducer]
pub fn advance_summoning_ritual(ctx: &ReducerContext, row: SummoningRitualSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_summoning_ritual_schedule()
        .scheduled_id()
        .delete(row.scheduled_id);
    let Some(ritual) = ctx.db.game_summoning_ritual().id().find(row.ritual_id) else {
        return;
    };
    let data = ctx.db.game_gameobject_ritual().entry().find(ritual.entry);
    match (ritual.phase, data) {
        (RitualPhase::Summoning, Some(data)) => finish(ctx, ritual, &data),
        _ => end(ctx, ritual),
    }
}

fn check_ritual_target(
    ctx: &ReducerContext,
    owner: &WorldEntity,
    ritual: &SummoningRitual,
    data: &GameObjectRitual,
) -> Result<(), CastRefusalReason> {
    if summons_player(ctx, data.spell_id) {
        summon_refusal(ctx, owner, ritual.summon_target_guid)?;
    }
    Ok(())
}

/// The ritual spell completes, as vmangos `Spell::cast` and `GameObject::FinishRitual`.
fn finish(ctx: &ReducerContext, ritual: SummoningRitual, data: &GameObjectRitual) {
    let entities = ctx.db.game_world_entity();
    let portal = ctx.db.game_gameobject().guid().find(ritual.go_guid);
    let (Some(owner), Some(portal)) = (entities.guid().find(ritual.owner_guid), portal) else {
        end(ctx, ritual);
        return;
    };
    if let Err(reason) = check_ritual_target(ctx, &owner, &ritual, data) {
        SpellCastEvent::insert(
            ctx,
            SpellCastEvent {
                is_interrupted: true,
                failure_reason: reason.failure_code(),
                ..SpellCastEvent::signal_at(
                    ctx,
                    &owner,
                    data.spell_id,
                    SpellCastEventKind::Interrupt,
                )
            },
        );
        let ritual = ctx.db.game_summoning_ritual().id().update(SummoningRitual {
            phase: RitualPhase::Spent,
            ..ritual
        });
        schedule(ctx, ritual.id, ritual.expires_at);
        return;
    }
    if summons_player(ctx, data.spell_id) {
        SpellCastEvent::insert(
            ctx,
            SpellCastEvent {
                target_guid: ritual.summon_target_guid,
                is_completion: true,
                ..SpellCastEvent::signal_at(ctx, &owner, data.spell_id, SpellCastEventKind::Go)
            },
        );
        offer(ctx, &owner, ritual.summon_target_guid, Some(&portal));
    } else {
        // EffectSummonDemon uses the ritual object's location, even if the owner moved.
        let mut request = crate::spell::CastRequest::new(
            owner.guid,
            data.spell_id,
            owner.level as u8,
            owner.guid,
        );
        request.item_target = Some(portal.guid);
        request.dest = Some((portal.x, portal.y, portal.z));
        if let Err(error) = crate::spell::cast::resolve::cast_trigger_request(ctx, &request) {
            log::warn!("ritual {} failed: {error}", ritual.spell_id);
            end(ctx, ritual);
            return;
        }
    }
    // GameObject::FinishRitual chooses among all unique users, including the owner.
    // End the channels before a participant's death can cancel the completed cast.
    let secondary = ctx
        .db
        .game_gameobject_query()
        .entry()
        .find(ritual.entry)
        .and_then(|query| query.data.get(4).copied())
        .filter(|&spell| spell > 0)
        .and_then(|spell| {
            let users = participants(ctx, ritual.id);
            let index = (ctx.random::<u32>() as usize).checked_rem(users.len())?;
            let user = entities.guid().find(users[index].character_guid)?;
            Some((user.guid, user.level as u8, spell as u32))
        });
    if let Some(spell) = ctx.db.game_spell().spell_id().find(ritual.spell_id) {
        if !crate::spell::cast::cooldown::activate(ctx, owner.guid, &spell) {
            crate::spell::start_spell_cooldown(ctx, owner.guid, spell.spell_id, spell.cooldown_ms);
        }
    }
    if data.persistent {
        let ritual = ctx.db.game_summoning_ritual().id().update(SummoningRitual {
            phase: RitualPhase::Spent,
            ..ritual
        });
        schedule(ctx, ritual.id, ritual.expires_at);
    } else {
        end(ctx, ritual);
    }
    if let Some((guid, level, spell)) = secondary {
        if let Err(error) = crate::spell::cast_triggered(ctx, guid, spell, level, guid) {
            log::warn!("ritual participant spell {spell} failed: {error}");
        }
    }
}

/// vmangos `Spell::CheckCast` for SPELL_EFFECT_SUMMON_PLAYER.
pub(crate) fn summon_refusal(
    ctx: &ReducerContext,
    summoner: &WorldEntity,
    target_guid: u64,
) -> Result<(), CastRefusalReason> {
    if !summoner.is_player() {
        return Err(CastRefusalReason::BadTargets);
    }
    let target = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target_guid)
        .filter(|target| target.is_player() && target.guid != summoner.guid)
        .ok_or(CastRefusalReason::BadTargets)?;
    if !crate::group::same_group(ctx, summoner.guid, target.guid) {
        return Err(CastRefusalReason::BadTargets);
    }
    if crate::instance::is_dungeon_map(summoner.map_id) {
        if (target.map_id, target.instance_id) != (summoner.map_id, summoner.instance_id) {
            return Err(CastRefusalReason::TargetNotInInstance);
        }
    } else if crate::battleground::participates(ctx, summoner.guid) {
        return Err(CastRefusalReason::NotHere);
    }
    Ok(())
}

/// An `E_SUMMON_PLAYER` effect cast outside a ritual offers a landing beside its caster.
pub(crate) fn summon_to_caster(ctx: &ReducerContext, caster_guid: u64, target_guid: u64) {
    let Some(caster) = ctx.db.game_world_entity().guid().find(caster_guid) else {
        return;
    };
    if let Err(reason) = summon_refusal(ctx, &caster, target_guid) {
        log::info!("summon of {target_guid} by {caster_guid} refused: {reason:?}");
        return;
    }
    offer(ctx, &caster, target_guid, None);
}

// EffectSummonPlayer hides Evil Twin from the summoner. The cast still completes.
fn suppresses_summon(mut aura_spells: impl Iterator<Item = u32>) -> bool {
    aura_spells.any(|spell| spell == 23445)
}

fn offer(
    ctx: &ReducerContext,
    summoner: &WorldEntity,
    target_guid: u64,
    portal: Option<&GameObject>,
) {
    if suppresses_summon(crate::spell::auras_on(ctx, target_guid).map(|aura| aura.spell_id)) {
        return;
    }
    let Some(mut target) = ctx.db.game_world_entity().guid().find(target_guid) else {
        return;
    };
    let (center, at, radius) = match portal {
        Some(portal) => (
            portal.guid,
            crate::world::Position {
                x: portal.x,
                y: portal.y,
                z: portal.z,
                orientation: portal.orientation,
            },
            0.388_888_9, // DEFAULT_WORLD_OBJECT_SIZE
        ),
        None => (
            summoner.guid,
            crate::world::position(ctx, summoner),
            crate::combat::reach::bounding_radius(ctx, summoner),
        ),
    };
    // GetClosePoint searches the destination map with the arriving unit's radius.
    // Only the local snapshot changes. Travel waits for the target's reply.
    target.map_id = summoner.map_id;
    target.instance_id = summoner.instance_id;
    let (x, y, z) = crate::world::near_point(ctx, center, at, radius, &target, 0.0);
    let offers = ctx.db.game_summon_offer();
    offers.target_guid().delete(target_guid);
    let offer = offers.insert(SummonOffer {
        target_guid,
        summoner_guid: summoner.guid,
        map_id: summoner.map_id,
        instance_id: summoner.instance_id,
        x,
        y,
        z,
        expires_at: after(ctx, SUMMON_OFFER_MICROS),
    });
    crate::native::summon::offered(ctx, &offer, summoner.zone_id);
}

// Build 5875 declines by silence. SummonIfPossible compares time_t in whole
// seconds and still accepts a response during the expiry second.
fn active_offer(
    pending: Option<SummonOffer>,
    now: Timestamp,
) -> Result<Option<SummonOffer>, ActionRefusal> {
    let offer = pending
        .ok_or_else(|| ActionRefusal::new(ActionRefusalKind::MissingTarget, "no Summon Offer"))?;
    Ok((offer
        .expires_at
        .to_micros_since_unix_epoch()
        .div_euclid(1_000_000)
        >= now.to_micros_since_unix_epoch().div_euclid(1_000_000))
    .then_some(offer))
}

/// HandleSummonResponseOpcode accepts the current offer even if the packet names an older one.
pub(crate) fn accept(ctx: &ReducerContext, target_guid: u64) -> Result<(), ActionRefusal> {
    let offers = ctx.db.game_summon_offer();
    let pending = offers.target_guid().find(target_guid);
    let Some(offer) = active_offer(pending, crate::time::now(ctx))? else {
        offers.target_guid().delete(target_guid);
        return Ok(());
    };
    let target = crate::helpers::live_entity(ctx, target_guid)?;
    if target.dead || target.unit_flags & lyracore_shared::constants::unit_flags::IN_COMBAT != 0 {
        return Err(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            "a dead Character or one in combat cannot accept a summon",
        ));
    }
    let orientation = crate::world::position(ctx, &target).orientation;
    crate::taxi::end_flight(ctx, target_guid);
    offers.target_guid().delete(target_guid);
    let pose = [offer.x, offer.y, offer.z, orientation];
    if offer.instance_id != 0
        && crate::raid_lockout::destination(ctx, target_guid, offer.map_id)
            .is_some_and(|(_, host)| host != ctx.database_identity())
    {
        // Remote dungeon imports consume an admission lease. Trigger zero
        // identifies a summon, whose authority is the spent offer above.
        if crate::native::instance_shard::enter(ctx, target_guid, 0, offer.map_id, pose) {
            return Ok(());
        }
        return Err(ActionRefusal::new(
            ActionRefusalKind::CannotAct,
            "the saved raid host is unavailable",
        ));
    }
    crate::world::teleport(ctx, target_guid, offer.map_id, offer.instance_id, pose)
}

/// Drops the Character's ritual channel and Summon Offer when it leaves its map or Instance.
pub(crate) fn character_left(ctx: &ReducerContext, character_guid: u64) {
    leave(ctx, character_guid);
    ctx.db
        .game_summon_offer()
        .target_guid()
        .delete(character_guid);
}

#[cfg(test)]
mod tests {
    use super::{active_offer, Timestamp};

    #[test]
    fn only_evil_twin_silently_suppresses_the_summon_effect() {
        assert!(!super::suppresses_summon([23444, 23446].into_iter()));
        assert!(super::suppresses_summon([23444, 23445, 23446].into_iter()));
    }

    #[test]
    fn unanswered_summons_lapse_and_missing_offers_cannot_start_travel() {
        let at = Timestamp::from_micros_since_unix_epoch;
        let offer = || {
            Some(super::SummonOffer {
                target_guid: 1,
                summoner_guid: 2,
                map_id: 0,
                instance_id: 0,
                x: 0.,
                y: 0.,
                z: 0.,
                expires_at: at(120_000_000),
            })
        };
        assert!(active_offer(offer(), at(120_999_999)).unwrap().is_some());
        assert!(active_offer(offer(), at(121_000_000)).unwrap().is_none());
        assert!(active_offer(None, at(0)).is_err());
    }

    #[test]
    fn a_portal_stops_short_of_the_wall_without_backtracking_through_its_owner() {
        let at = [1.0, 2.0, 3.0];
        assert_eq!(super::before_wall(at, [2.0, 2.0, 3.0]), at);
        assert_eq!(super::before_wall(at, [1.0, 6.0, 3.0]), [1.0, 4.5, 3.0]);
    }
}
