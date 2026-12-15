use spacetimedb::{table, Identity, ReducerContext, Table, Timestamp};

use lyracore_shared::trade::event_kind;

use crate::world::Position;

use crate::{
    game_faction_template, game_item_instance, game_item_template, game_world_entity, WorldEntity,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlayerInteractionDenied {
    ActorDead,
    ActorStunned,
    ActorLogout,
    ActorFlying,
    NoTarget,
    TargetNotPlayer,
    TargetDead,
    TargetFlying,
    TargetStunned,
    TargetLogout,
    DifferentPartition,
    OutOfRange,
}

const TRADE_DISTANCE: f32 = 11.11;

fn player_interaction_gate(
    actor: &WorldEntity,
    target: Option<&WorldEntity>,
    position_of: impl Fn(&WorldEntity) -> Position,
    in_flight: impl Fn(&WorldEntity) -> bool,
    stunned: impl Fn(u64) -> bool,
    logging_out: impl Fn(u64) -> bool,
) -> Result<(), PlayerInteractionDenied> {
    if actor.dead {
        return Err(PlayerInteractionDenied::ActorDead);
    }
    if stunned(actor.guid) {
        return Err(PlayerInteractionDenied::ActorStunned);
    }
    if logging_out(actor.guid) {
        return Err(PlayerInteractionDenied::ActorLogout);
    }
    if in_flight(actor) {
        return Err(PlayerInteractionDenied::ActorFlying);
    }
    let Some(target) = target else {
        return Err(PlayerInteractionDenied::NoTarget);
    };
    if !target.is_player() {
        return Err(PlayerInteractionDenied::TargetNotPlayer);
    }
    if target.dead {
        return Err(PlayerInteractionDenied::TargetDead);
    }
    if in_flight(target) {
        return Err(PlayerInteractionDenied::TargetFlying);
    }
    if !crate::helpers::in_same_partition(target, actor.map_id, actor.instance_id) {
        return Err(PlayerInteractionDenied::DifferentPartition);
    }
    if stunned(target.guid) {
        return Err(PlayerInteractionDenied::TargetStunned);
    }
    if logging_out(target.guid) {
        return Err(PlayerInteractionDenied::TargetLogout);
    }
    if position_of(actor).dist_sq(&position_of(target)) > TRADE_DISTANCE * TRADE_DISTANCE {
        return Err(PlayerInteractionDenied::OutOfRange);
    }
    Ok(())
}

#[table(accessor = game_trade_session,
        index(accessor = by_initiator, btree(columns = [initiator_guid])),
        index(accessor = by_target, btree(columns = [target_guid])))]
pub struct TradeSession {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub initiator_guid: u64,
    pub target_guid: u64,
    pub open: bool,
    pub initiator_accepted: bool,
    pub target_accepted: bool,
    pub initiator_gold: u32,
    pub target_gold: u32,
    pub created_at: Timestamp,
    #[default(0u64)]
    pub initiator_accept_after: u64,
    #[default(0u64)]
    pub target_accept_after: u64,
}

crate::character_owned!(delete, fn sweep_delete_game_trade_session(ctx, character_guid) {
    let sessions = ctx.db.game_trade_session();
    for s in sessions.by_initiator().filter(&character_guid).collect::<Vec<_>>() {
        remove_session(ctx, &s);
    }
    for s in sessions.by_target().filter(&character_guid).collect::<Vec<_>>() {
        remove_session(ctx, &s);
    }
});
crate::character_owned!(not_transported, fn sweep_transfer_game_trade_session());

#[table(accessor = game_trade_slot, index(accessor = by_session, btree(columns = [session_id])))]
pub struct TradeSlot {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub session_id: u64,
    pub owner_guid: u64,
    pub trade_slot: u8,
    pub item_guid: u64,
    // The partner's spell is bound to this non-transferred item. Replacing or
    // clearing the slot discards the spell along with the old target.
    #[default(0u32)]
    pub partner_spell: u32,
    #[default(0u64)]
    pub partner_cast_item: u64,
}

crate::character_owned!(delete, fn sweep_delete_game_trade_slot(ctx, character_guid) {
    let slots = ctx.db.game_trade_slot();
    let owned: Vec<u64> = slots
.iter()
.filter(|s| s.owner_guid == character_guid)
.map(|s| s.id)
.collect();
    for id in owned {
        slots.id().delete(id);
    }
});
crate::character_owned!(not_transported, fn sweep_transfer_game_trade_slot());

#[table(accessor = game_trade_event, public)]
pub struct TradeEvent {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub recipient_identity: Identity,
    pub kind: u8,
    pub other_guid: u64,
    pub created_at: Timestamp,
    pub recipient_guid: u64,
    pub payload: String,
}

fn push_trade_event(ctx: &ReducerContext, recipient_guid: u64, kind: u8, other_guid: u64) {
    let payload = match kind {
        event_kind::GOLD_FAIL_SELF => Some(801),
        event_kind::INV_FULL_SELF => Some(802),
        event_kind::INV_FULL_PARTNER => Some(803),
        _ => None,
    }
    .map_or_else(String::new, |id| {
        crate::native::locale::system(ctx, recipient_guid, id)
    });
    push_trade_event_payload(ctx, recipient_guid, kind, other_guid, payload);
}

fn push_trade_event_payload(
    ctx: &ReducerContext,
    recipient_guid: u64,
    kind: u8,
    other_guid: u64,
    payload: String,
) {
    let event = ctx.db.game_trade_event().insert(TradeEvent {
        id: 0,
        recipient_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        kind,
        other_guid,
        created_at: crate::time::now(ctx),
        recipient_guid,
        payload,
    });
    crate::native::trade::event(ctx, &event);
}

pub(crate) fn session_involving(ctx: &ReducerContext, guid: u64) -> Option<TradeSession> {
    let sessions = ctx.db.game_trade_session();
    sessions
        .by_initiator()
        .filter(&guid)
        .next()
        .or_else(|| sessions.by_target().filter(&guid).next())
}

pub(crate) fn item_is_offered(ctx: &ReducerContext, owner_guid: u64, item_guid: u64) -> bool {
    offered_items(ctx, owner_guid).contains(&item_guid)
}

pub(crate) fn offered_items(ctx: &ReducerContext, owner_guid: u64) -> Vec<u64> {
    session_involving(ctx, owner_guid).map_or_else(Vec::new, |session| {
        ctx.db
            .game_trade_slot()
            .by_session()
            .filter(&session.id)
            .filter(|slot| slot.owner_guid == owner_guid)
            .map(|slot| slot.item_guid)
            .collect()
    })
}

fn remove_session(ctx: &ReducerContext, session: &TradeSession) {
    let slots = ctx.db.game_trade_slot();
    for slot in slots.by_session().filter(&session.id).collect::<Vec<_>>() {
        slots.id().delete(slot.id);
    }
    ctx.db.game_trade_session().id().delete(session.id);
}

pub(crate) fn gate_refusal_kind(denied: PlayerInteractionDenied) -> u8 {
    match denied {
        PlayerInteractionDenied::ActorDead => event_kind::YOU_DEAD,
        PlayerInteractionDenied::NoTarget | PlayerInteractionDenied::TargetNotPlayer => {
            event_kind::NO_TARGET
        }
        PlayerInteractionDenied::TargetDead => event_kind::TARGET_DEAD,
        PlayerInteractionDenied::ActorStunned => event_kind::YOU_STUNNED,
        PlayerInteractionDenied::ActorLogout => event_kind::YOU_LOGOUT,
        PlayerInteractionDenied::TargetStunned => event_kind::TARGET_STUNNED,
        PlayerInteractionDenied::TargetLogout => event_kind::TARGET_LOGOUT,
        PlayerInteractionDenied::ActorFlying
        | PlayerInteractionDenied::TargetFlying
        | PlayerInteractionDenied::DifferentPartition
        | PlayerInteractionDenied::OutOfRange => event_kind::TARGET_TO_FAR,
    }
}

fn initiate_verdict(
    gate: Result<(), PlayerInteractionDenied>,
    friendly: bool,
    target_busy: bool,
) -> Result<(), u8> {
    use PlayerInteractionDenied as D;
    match gate {
        Err(
            denied @ (D::ActorDead
            | D::ActorStunned
            | D::ActorLogout
            | D::ActorFlying
            | D::NoTarget
            | D::TargetNotPlayer),
        ) => Err(gate_refusal_kind(denied)),
        _ if target_busy => Err(event_kind::BUSY),
        Ok(()) | Err(D::OutOfRange) if !friendly => Err(event_kind::WRONG_FACTION),
        result => result.map_err(gate_refusal_kind),
    }
}

pub(crate) fn apply_initiate_trade(
    ctx: &ReducerContext,
    actor: WorldEntity,
    target_guid: u64,
) -> Result<(), crate::Refusal> {
    if session_involving(ctx, actor.guid).is_some() {
        return Ok(());
    }
    let target = crate::helpers::acting_entity_by_guid(ctx, target_guid);
    let friendly = ctx.db.game_faction_template().count() == 0
        || target.as_ref().is_none_or(|t| {
            crate::faction::is_friendly(ctx, actor.faction_template, t.faction_template)
        });
    let verdict = initiate_verdict(
        player_interaction_gate(
            &actor,
            target.as_ref(),
            |unit| crate::world::position(ctx, unit),
            |unit| crate::taxi::is_in_flight(ctx, unit.guid),
            // Logout sets the visible STUNNED flag without applying a stun aura.
            |guid| crate::spell::is_stunned(ctx, guid),
            |guid| crate::native::logout::is_logging_out(ctx, guid),
        ),
        friendly,
        actor.guid == target_guid || session_involving(ctx, target_guid).is_some(),
    );
    match verdict {
        Err(kind) => push_trade_event(ctx, actor.guid, kind, target_guid),
        Ok(())
            if crate::auth::trial_restricted(ctx, actor.guid)
                || crate::auth::trial_restricted(ctx, target_guid) =>
        {
            push_trade_event(ctx, actor.guid, event_kind::TRIAL_ACCOUNT, target_guid);
        }
        Ok(()) => {
            ctx.db.game_trade_session().insert(TradeSession {
                id: 0,
                initiator_guid: actor.guid,
                target_guid,
                open: false,
                initiator_accepted: false,
                target_accepted: false,
                initiator_gold: 0,
                target_gold: 0,
                created_at: crate::time::now(ctx),
                initiator_accept_after: 0,
                target_accept_after: 0,
            });
            push_trade_event(ctx, target_guid, event_kind::BEGIN_TRADE, actor.guid);
        }
    }
    Ok(())
}

// Client slot 6 is visible to the partner but never changes ownership.
pub(crate) const WILL_NOT_BE_TRADED_SLOT: u8 = 6;

fn enchant_slot(open: bool, requested: u64, partner: u64, owner: u64, slot: u8) -> bool {
    open && requested == u64::from(WILL_NOT_BE_TRADED_SLOT)
        && owner == partner
        && slot == WILL_NOT_BE_TRADED_SLOT
}

fn trade_target(
    ctx: &ReducerContext,
    session: &TradeSession,
    caster: u64,
    requested: u64,
) -> Option<TradeSlot> {
    let partner = if caster == session.initiator_guid {
        session.target_guid
    } else if caster == session.target_guid {
        session.initiator_guid
    } else {
        return None;
    };
    ctx.db
        .game_trade_slot()
        .by_session()
        .filter(session.id)
        .find(|row| {
            enchant_slot(
                session.open,
                requested,
                partner,
                row.owner_guid,
                row.trade_slot,
            )
        })
}

pub(crate) fn is_enchant_target(
    ctx: &ReducerContext,
    caster: u64,
    item: &crate::ItemInstance,
) -> bool {
    session_involving(ctx, caster)
        .and_then(|session| trade_target(ctx, &session, caster, WILL_NOT_BE_TRADED_SLOT.into()))
        .is_some_and(|slot| slot.item_guid == item.guid && slot.owner_guid == item.owner_guid)
}

fn offered_spell(ctx: &ReducerContext, session: &TradeSession, caster: u64) -> u32 {
    trade_target(ctx, session, caster, WILL_NOT_BE_TRADED_SLOT.into())
        .map_or(0, |row| row.partner_spell)
}

pub(crate) fn offer_spell(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    spell: u32,
    slot: u64,
    cast_item: Option<u64>,
) -> Result<(), crate::spell::CastGateRefusal> {
    use crate::spell::{CastGateRefusal, CastRefusalReason};
    let missing =
        || CastGateRefusal::other(CastRefusalReason::ItemNotReady, "missing non-traded item");
    let session = session_involving(ctx, caster.guid).ok_or_else(missing)?;
    let mut target = trade_target(ctx, &session, caster.guid, slot).ok_or_else(missing)?;
    let item = ctx
        .db
        .game_item_instance()
        .guid()
        .find(target.item_guid)
        .filter(|item| item.owner_guid == target.owner_guid)
        .ok_or_else(missing)?;
    crate::spell::cast::resolve::trade_spell(ctx, caster, spell, &item, cast_item, false)?;
    target.partner_cast_item = cast_item.unwrap_or(0);
    target.partner_spell = spell;
    ctx.db.game_trade_slot().id().update(target);
    let mut session = reset_accepts(ctx, session);
    delay_accepts(ctx, &mut session);
    let session = touch_session(ctx, session);
    push_offer_events(ctx, &session, caster.guid, true);
    Ok(())
}

pub(crate) fn offer_slot_view(
    trade_slot: u8,
    inst: &crate::ItemInstance,
    tmpl: &crate::ItemTemplate,
    dynflags: Option<crate::items::dynflags::DynFlags>,
    spent: u32,
    creator_guid: u64,
) -> lyracore_shared::trade::OfferSlot {
    lyracore_shared::trade::OfferSlot {
        wrapped: dynflags.is_some_and(|flags| flags.wrapped_entry != 0),
        creator_guid: if inst.item_text_id == 0 {
            dynflags.map_or(0, |flags| flags.crafter_guid)
        } else {
            creator_guid
        },
        gift_creator_guid: dynflags.map_or(0, |flags| flags.gift_creator_guid),
        // SendUpdateTrade writes the signed first spell charge as a uint32.
        spell_charges: crate::items::displayed_charges(tmpl, spent)[0] as u32,
        lock_id: tmpl.lock_id,
        trade_slot,
        entry: inst.entry,
        display_id: tmpl.display_id,
        stack_count: inst.stack_count,
        enchantment: inst.enchant_id,
        durability: inst.durability,
        max_durability: tmpl.max_durability,
        random_property_id: inst.random_property_id,
    }
}

fn touch_session(ctx: &ReducerContext, mut session: TradeSession) -> TradeSession {
    session.created_at = crate::time::now(ctx);
    ctx.db.game_trade_session().id().update(session)
}

fn push_offer_events(
    ctx: &ReducerContext,
    session: &TradeSession,
    offerer_guid: u64,
    refresh_owner: bool,
) {
    let slots = ctx.db.game_trade_slot();
    let mut views = Vec::new();
    for row in slots.by_session().filter(&session.id).collect::<Vec<_>>() {
        if row.owner_guid != offerer_guid {
            continue;
        }
        let resolved = ctx
            .db
            .game_item_instance()
            .guid()
            .find(row.item_guid)
            .and_then(|inst| {
                ctx.db
                    .game_item_template()
                    .entry()
                    .find(inst.entry)
                    .map(|tmpl| {
                        let dynflags = crate::items::dynflags::carried(ctx, inst.guid);
                        offer_slot_view(
                            row.trade_slot,
                            &inst,
                            &tmpl,
                            dynflags,
                            crate::items::spent_charges(ctx, inst.guid),
                            crate::mail_text::creator(ctx, inst.item_text_id),
                        )
                    })
            });
        match resolved {
            Some(view) => views.push(view),
            None => discard_slot(ctx, session, row),
        }
    }
    views.sort_by_key(|v| v.trade_slot);
    let gold = if offerer_guid == session.initiator_guid {
        session.initiator_gold
    } else {
        session.target_gold
    };
    let mut payload = lyracore_shared::trade::encode_offer(gold, &views);
    let spell = offered_spell(ctx, session, offerer_guid);
    if spell != 0 {
        payload = format!("{spell}#{payload}");
    }
    let partner = if offerer_guid == session.initiator_guid {
        session.target_guid
    } else {
        session.initiator_guid
    };
    // External item writes also refresh the owner's window, since they did not edit the offer.
    if refresh_owner {
        push_trade_event_payload(
            ctx,
            offerer_guid,
            event_kind::OFFER_SELF,
            partner,
            payload.clone(),
        );
    }
    push_trade_event_payload(
        ctx,
        partner,
        event_kind::OFFER_PARTNER,
        offerer_guid,
        payload,
    );
}

fn reset_accepts(ctx: &ReducerContext, mut session: TradeSession) -> TradeSession {
    session.initiator_accepted = false;
    session.target_accepted = false;
    push_trade_event(
        ctx,
        session.initiator_guid,
        event_kind::BACK_TO_TRADE,
        session.target_guid,
    );
    push_trade_event(
        ctx,
        session.target_guid,
        event_kind::BACK_TO_TRADE,
        session.initiator_guid,
    );
    session
}

// The 200 ms guard in HandleAcceptTradeOpcode measures elapsed time in whole seconds.
fn delay_accepts(ctx: &ReducerContext, session: &mut TradeSession) {
    session.initiator_accept_after = crate::time::now_secs(ctx) + 1;
    session.target_accept_after = session.initiator_accept_after;
}

// TradeHandler resets the partner before TradeData checks whether the offer changed.
fn edit_offer(ctx: &ReducerContext, mut session: TradeSession, owner: u64, changed: bool) {
    let partner = if owner == session.initiator_guid {
        session.target_accepted = false;
        session.target_guid
    } else {
        session.initiator_accepted = false;
        session.initiator_guid
    };
    push_trade_event(ctx, partner, event_kind::BACK_TO_TRADE, owner);
    delay_accepts(ctx, &mut session);
    if changed {
        session = reset_accepts(ctx, session);
    }
    let session = touch_session(ctx, session);
    if changed {
        push_offer_events(ctx, &session, owner, false);
    }
}

fn refresh_offer(ctx: &ReducerContext, owner_guid: u64) {
    if let Some(session) = session_involving(ctx, owner_guid) {
        let session = reset_accepts(ctx, session);
        let session = touch_session(ctx, session);
        push_offer_events(ctx, &session, owner_guid, true);
    }
}

/// Resets the accepts when a write changes an offered item's trade window view or soulbound state.
pub(crate) fn offered_item_written(
    ctx: &ReducerContext,
    previous: &crate::ItemInstance,
    current: Option<&crate::ItemInstance>,
) {
    let seen = |item: &crate::ItemInstance| {
        (
            item.owner_guid,
            item.entry,
            item.stack_count,
            item.enchant_id,
            item.durability,
            item.random_property_id,
            item.soulbound,
        )
    };
    if current.is_none_or(|current| seen(current) != seen(previous))
        && item_is_offered(ctx, previous.owner_guid, previous.guid)
    {
        refresh_offer(ctx, previous.owner_guid);
    }
}

fn discard_slot(ctx: &ReducerContext, session: &TradeSession, row: TradeSlot) {
    ctx.db.game_trade_slot().id().delete(row.id);
    if row.partner_spell != 0 {
        let enchanter = if row.owner_guid == session.initiator_guid {
            session.target_guid
        } else {
            session.initiator_guid
        };
        push_offer_events(ctx, session, enchanter, true);
    }
}

// vmangos sends TRADE_CANCELED to the offerer only: the Trade Session and partner window stay.
pub(crate) fn apply_set_trade_item(
    ctx: &ReducerContext,
    actor: WorldEntity,
    trade_slot: u8,
    inv_slot: u8,
) -> Result<(), crate::Refusal> {
    let Some(session) = session_involving(ctx, actor.guid) else {
        return Ok(());
    };
    let trade_slot_valid = trade_slot <= WILL_NOT_BE_TRADED_SLOT;
    let partner = if actor.guid == session.initiator_guid {
        session.target_guid
    } else {
        session.initiator_guid
    };
    let slots = ctx.db.game_trade_slot();
    let offered = (trade_slot_valid && crate::items::is_carried_slot(inv_slot))
        .then(|| crate::items::item_in_slot(ctx, actor.guid, inv_slot))
        .flatten()
        .filter(|inst| trade_slot == WILL_NOT_BE_TRADED_SLOT || tradeable(ctx, inst))
        .filter(|inst| {
            !slots
                .by_session()
                .filter(&session.id)
                .any(|row| row.owner_guid == actor.guid && row.item_guid == inst.guid)
        });
    let Some(inst) = offered else {
        push_trade_event(ctx, actor.guid, event_kind::TRADE_CANCELED, partner);
        return Ok(());
    };
    for row in slots.by_session().filter(&session.id).collect::<Vec<_>>() {
        if row.owner_guid == actor.guid && row.trade_slot == trade_slot {
            discard_slot(ctx, &session, row);
        }
    }
    slots.insert(TradeSlot {
        id: 0,
        session_id: session.id,
        owner_guid: actor.guid,
        trade_slot,
        item_guid: inst.guid,
        partner_spell: 0,
        partner_cast_item: 0,
    });
    edit_offer(ctx, session, actor.guid, true);
    Ok(())
}

pub(crate) fn apply_clear_trade_item(
    ctx: &ReducerContext,
    actor: WorldEntity,
    trade_slot: u8,
) -> Result<(), crate::Refusal> {
    let Some(session) = session_involving(ctx, actor.guid) else {
        return Ok(());
    };
    if trade_slot > WILL_NOT_BE_TRADED_SLOT {
        return Ok(());
    }
    let slots = ctx.db.game_trade_slot();
    let mut removed = false;
    for row in slots.by_session().filter(&session.id).collect::<Vec<_>>() {
        if row.owner_guid == actor.guid && row.trade_slot == trade_slot {
            discard_slot(ctx, &session, row);
            removed = true;
        }
    }
    edit_offer(ctx, session, actor.guid, removed);
    Ok(())
}

pub(crate) fn apply_set_trade_gold(
    ctx: &ReducerContext,
    actor: WorldEntity,
    copper: u32,
) -> Result<(), crate::Refusal> {
    let Some(mut session) = session_involving(ctx, actor.guid) else {
        return Ok(());
    };
    if copper > actor.money {
        return Ok(());
    }
    let current = if actor.guid == session.initiator_guid {
        &mut session.initiator_gold
    } else {
        &mut session.target_gold
    };
    let changed = *current != copper;
    *current = copper;
    edit_offer(ctx, session, actor.guid, changed);
    Ok(())
}

pub(crate) fn apply_begin_trade(
    ctx: &ReducerContext,
    actor: WorldEntity,
) -> Result<(), crate::Refusal> {
    let Some(mut session) = session_involving(ctx, actor.guid) else {
        return Ok(());
    };
    session.open = true;
    let (initiator, target) = (session.initiator_guid, session.target_guid);
    touch_session(ctx, session);
    push_trade_event(ctx, initiator, event_kind::OPEN_WINDOW, target);
    push_trade_event(ctx, target, event_kind::OPEN_WINDOW, initiator);
    Ok(())
}

pub(crate) fn apply_cancel_trade(
    ctx: &ReducerContext,
    actor: WorldEntity,
) -> Result<(), crate::Refusal> {
    cancel_trade_for(ctx, actor.guid);
    Ok(())
}

pub(crate) const TRADE_IDLE_TTL_MICROS: i64 = crate::INVITE_TTL_MICROS;

pub(crate) fn session_is_stale(last_action_micros: i64, now_micros: i64) -> bool {
    now_micros - last_action_micros > TRADE_IDLE_TTL_MICROS
}

pub(crate) fn apply_busy_trade(
    ctx: &ReducerContext,
    actor: WorldEntity,
) -> Result<(), crate::Refusal> {
    cancel_trade_with_status(ctx, actor.guid, event_kind::BUSY);
    Ok(())
}

pub(crate) fn apply_ignore_trade(
    ctx: &ReducerContext,
    actor: WorldEntity,
) -> Result<(), crate::Refusal> {
    cancel_trade_with_status(ctx, actor.guid, event_kind::IGNORE_YOU);
    Ok(())
}

const MAX_MONEY: u32 = 0x7fff_fffe;

fn gold_after(balance: u32, outgoing: u32, incoming: u32) -> Option<u32> {
    balance
        .checked_sub(outgoing)?
        .checked_add(incoming)
        .filter(|&sum| sum <= MAX_MONEY)
}

#[derive(Debug)]
enum CommitRefusal {
    InventoryFull { side: u64 },
    OfferGone { side: u64, item_guid: u64 },
}

pub(crate) fn apply_accept_trade(
    ctx: &ReducerContext,
    actor: WorldEntity,
) -> Result<(), crate::Refusal> {
    let Some(mut session) = session_involving(ctx, actor.guid) else {
        return Ok(());
    };
    let initiator = actor.guid == session.initiator_guid;
    let (partner_guid, mine, theirs, accept_after) = if initiator {
        (
            session.target_guid,
            session.initiator_gold,
            session.target_gold,
            &mut session.initiator_accept_after,
        )
    } else {
        (
            session.initiator_guid,
            session.target_gold,
            session.initiator_gold,
            &mut session.target_accept_after,
        )
    };
    let now = crate::time::now_secs(ctx);
    if now < *accept_after {
        push_trade_event(ctx, actor.guid, event_kind::BACK_TO_TRADE, partner_guid);
        return Ok(());
    }
    *accept_after = now + 1;
    if initiator {
        session.initiator_accepted = true;
    } else {
        session.target_accepted = true;
    }
    // The reference keeps the accept on range, cap and tradeability refusals.
    let partner = crate::helpers::acting_entity_by_guid(ctx, partner_guid);
    // HandleAcceptTradeOpcode checks the existing partner's distance. Death
    // prevents a new invitation but does not break an existing trade.
    let Some(partner) = partner.filter(WorldEntity::is_player) else {
        touch_session(ctx, session);
        push_trade_event(ctx, actor.guid, event_kind::NO_TARGET, partner_guid);
        return Ok(());
    };
    if !crate::helpers::in_same_partition(&partner, actor.map_id, actor.instance_id)
        || crate::world::distance_sq(ctx, &actor, &partner) > TRADE_DISTANCE * TRADE_DISTANCE
    {
        touch_session(ctx, session);
        push_trade_event(ctx, actor.guid, event_kind::TARGET_TO_FAR, partner_guid);
        return Ok(());
    }
    for (side, offered, other) in [(&actor, mine, partner.guid), (&partner, theirs, actor.guid)] {
        if offered > side.money {
            if side.guid == session.initiator_guid {
                session.initiator_accepted = false;
            } else {
                session.target_accepted = false;
            }
            touch_session(ctx, session);
            push_trade_event(ctx, side.guid, event_kind::GOLD_FAIL_SELF, other);
            push_trade_event(ctx, other, event_kind::BACK_TO_TRADE, side.guid);
            return Ok(());
        }
    }
    if gold_after(actor.money, mine, theirs).is_none()
        || gold_after(partner.money, theirs, mine).is_none()
        || offers_untradeable(ctx, &session)
    {
        touch_session(ctx, session);
        push_trade_event(ctx, actor.guid, event_kind::TRADE_CANCELED, partner.guid);
        return Ok(());
    }
    push_trade_event(ctx, partner.guid, event_kind::TRADE_ACCEPT, actor.guid);
    if session.initiator_accepted && session.target_accepted {
        run_trade_commit(ctx, session, &actor, &partner, mine, theirs)?;
    } else {
        touch_session(ctx, session);
    }
    Ok(())
}

fn offers_untradeable(ctx: &ReducerContext, session: &TradeSession) -> bool {
    ctx.db
        .game_trade_slot()
        .by_session()
        .filter(&session.id)
        .filter(|row| row.trade_slot < WILL_NOT_BE_TRADED_SLOT)
        .filter_map(|row| ctx.db.game_item_instance().guid().find(row.item_guid))
        .any(|item| !tradeable(ctx, &item))
}

pub(crate) fn apply_unaccept_trade(
    ctx: &ReducerContext,
    actor: WorldEntity,
) -> Result<(), crate::Refusal> {
    let Some(mut session) = session_involving(ctx, actor.guid) else {
        return Ok(());
    };
    // Clear even after rollback because the client can still believe it accepted.
    let i_am_initiator = actor.guid == session.initiator_guid;
    if i_am_initiator {
        session.initiator_accepted = false;
    } else {
        session.target_accepted = false;
    }
    let partner = if i_am_initiator {
        session.target_guid
    } else {
        session.initiator_guid
    };
    let me = actor.guid;
    touch_session(ctx, session);
    push_trade_event(ctx, partner, event_kind::BACK_TO_TRADE, me);
    Ok(())
}

// vmangos Item::CanBeTraded, checked when an item is offered and again at accept.
fn tradeable(ctx: &ReducerContext, item: &crate::ItemInstance) -> bool {
    let equipped_bag = crate::items::is_equipped_bag_slot(item.slot);
    let equipped = item.slot <= crate::items::equip_slot::END;
    !item.soulbound
        && !equipped_bag
        && (!equipped || crate::mail::can_unequip_now(ctx, item.owner_guid, item))
        && !crate::loot::has_generated_loot(ctx, item.guid)
}

fn offer_to_commit(
    ctx: &ReducerContext,
    session: &TradeSession,
    owner_guid: u64,
) -> Result<Vec<crate::ItemInstance>, CommitRefusal> {
    let mut slots: Vec<_> = ctx
        .db
        .game_trade_slot()
        .by_session()
        .filter(&session.id)
        .filter(|row| row.owner_guid == owner_guid && row.trade_slot < WILL_NOT_BE_TRADED_SLOT)
        .collect();
    slots.sort_by_key(|row| row.trade_slot);
    let mut items = Vec::new();
    for row in slots {
        let inst = ctx
            .db
            .game_item_instance()
            .guid()
            .find(row.item_guid)
            .filter(|inst| inst.owner_guid == owner_guid)
            .ok_or(CommitRefusal::OfferGone {
                side: owner_guid,
                item_guid: row.item_guid,
            })?;
        items.push(inst);
    }
    Ok(items)
}

// Player::CanStoreItems reserves a partial stack only if it takes the whole offer slot.
// MoveItems can then spread the actual delivery across partial stacks before using a free slot.
fn can_receive_offer(
    ctx: &ReducerContext,
    owner: u64,
    outgoing: &[crate::ItemInstance],
    incoming: &[crate::ItemInstance],
) -> bool {
    if incoming.is_empty() {
        return true;
    }
    let owned: Vec<_> = ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(&owner)
        .collect();
    let mut partials: Vec<_> = owned
        .iter()
        .filter(|item| crate::items::is_unequipped_carried_slot(item.slot))
        .filter(|item| outgoing.iter().all(|gone| gone.guid != item.guid))
        .map(|item| (item, item.stack_count))
        .collect();
    // Keyring, backpack, then bags in equipment and position order.
    partials.sort_by_key(
        |(item, _)| match lyracore_shared::item::bag_content_parts(item.slot) {
            Some((bag, position)) => (2, bag, position),
            None => (
                u8::from(!lyracore_shared::item::CARRIED_SLOTS[1].contains(&item.slot)),
                0,
                item.slot,
            ),
        },
    );
    let mut needs_slot = Vec::new();
    for item in incoming {
        let Some(template) = ctx.db.game_item_template().entry().find(item.entry) else {
            // Delivery rolls back a missing template.
            continue;
        };
        if template.max_count != 0 {
            // CanStoreItems checks each slot before either side leaves. MoveItems checks
            // again after removal, with earlier deliveries included. Refuse either failure
            // before writing so the entire exchange stays atomic.
            let count = |items: &[crate::ItemInstance]| {
                items
                    .iter()
                    .filter(|stack| stack.entry == item.entry)
                    .map(|stack| u64::from(stack.stack_count))
                    .sum::<u64>()
            };
            let current = count(&owned);
            let limit = u64::from(template.max_count);
            if current + u64::from(item.stack_count) > limit
                || current + count(incoming) > limit + count(outgoing)
            {
                return false;
            }
        }
        if let Some((_, count)) = partials.iter_mut().find(|(stack, count)| {
            stack.entry == item.entry
                && template.max_stack.saturating_sub(*count) >= item.stack_count
                && !crate::loot::has_generated_loot(ctx, stack.guid)
        }) {
            *count += item.stack_count;
        } else {
            needs_slot.push(item.clone());
        }
    }
    crate::items::can_receive(ctx, owner, outgoing, &needs_slot)
}

struct Leaving {
    lifetime: Option<crate::items::lifetime::ItemLifetime>,
    spent_charges: u32,
    enchantment: Option<crate::items::temporary_enchantment::PausedEnchantment>,
    dynflags: Option<crate::items::dynflags::DynFlags>,
}

fn deliver_item(
    ctx: &ReducerContext,
    recipient: &WorldEntity,
    mut inst: crate::ItemInstance,
    leaving: Leaving,
) -> Result<(), String> {
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(inst.entry)
        .ok_or_else(|| format!("trade commit: missing item template {}", inst.entry))?;
    // A changed template must never split or truncate an accepted offer.
    if !(1..=tmpl.max_stack.max(1)).contains(&inst.stack_count) {
        return Err(format!(
            "trade commit: invalid stack count for item {}",
            inst.guid
        ));
    }
    let giver = inst.owner_guid;
    inst.owner_guid = recipient.guid;
    let guid = inst.guid;
    let mut plan = crate::items::ItemStoragePlan::read(ctx, recipient.guid);
    let retained = plan.restore(ctx, &tmpl, &inst).map_err(String::from)?;
    if retained {
        if let Some(row) = leaving.lifetime {
            crate::items::lifetime::restore_trade(ctx, row, recipient.guid);
        }
        crate::items::dynflags::restore(
            ctx,
            guid,
            recipient.guid,
            leaving.dynflags.map(|flags| flags.given_by(giver)),
        );
    }
    // Player::MoveItemToInventory restores an existing item without a loot receipt.
    plan.commit_restored(ctx).map_err(String::from)?;
    if !retained {
        return Ok(());
    }
    crate::items::record_spent(ctx, guid, recipient.guid, leaving.spent_charges);
    crate::items::show_spent_charges(ctx, guid, 0);
    if let Some(paused) = &leaving.enchantment {
        let item = ctx
            .db
            .game_item_instance()
            .guid()
            .find(guid)
            .ok_or("trade commit: delivered item vanished")?;
        crate::items::temporary_enchantment::resume(ctx, &item, paused);
    }
    Ok(())
}

#[derive(spacetimedb::SpacetimeType)]
pub struct TradeTransactionItem {
    pub owner_guid: u64,
    pub slot: u8,
    pub item_guid: u64,
    pub entry: u32,
    pub count: u32,
}

#[table(accessor = game_trade_transaction)]
pub struct TradeTransaction {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub recorded_at: Timestamp,
    pub session_id: u64,
    pub initiator_guid: u64,
    pub target_guid: u64,
    pub initiator_gold: u32,
    pub target_gold: u32,
    pub initiator_spell: u32,
    pub target_spell: u32,
    pub items: Vec<TradeTransactionItem>,
}
crate::outside_table_catalog!(game_trade_transaction);

// TradeData::FillTransactionLog captures the six exchange slots before the bag checks.
fn log_transaction(ctx: &ReducerContext, session: &TradeSession) {
    if !crate::package_config::enabled(ctx, "trade", "LogsDB.Transactions") {
        return;
    }
    let mut items = Vec::new();
    for slot in ctx.db.game_trade_slot().by_session().filter(session.id) {
        if slot.trade_slot >= WILL_NOT_BE_TRADED_SLOT {
            continue;
        }
        if let Some(item) = ctx.db.game_item_instance().guid().find(slot.item_guid) {
            items.push(TradeTransactionItem {
                owner_guid: slot.owner_guid,
                slot: slot.trade_slot,
                item_guid: item.guid,
                entry: item.entry,
                count: item.stack_count,
            });
        }
    }
    items.sort_by_key(|item| (item.owner_guid, item.slot));
    ctx.db.game_trade_transaction().insert(TradeTransaction {
        id: 0,
        recorded_at: crate::time::now(ctx),
        session_id: session.id,
        initiator_guid: session.initiator_guid,
        target_guid: session.target_guid,
        initiator_gold: session.initiator_gold,
        target_gold: session.target_gold,
        initiator_spell: offered_spell(ctx, session, session.initiator_guid),
        target_spell: offered_spell(ctx, session, session.target_guid),
        items,
    });
}

fn run_trade_commit(
    ctx: &ReducerContext,
    session: TradeSession,
    acceptor: &WorldEntity,
    partner: &WorldEntity,
    mine: u32,
    theirs: u32,
) -> Result<(), String> {
    log_transaction(ctx, &session);
    let verdict = offer_to_commit(ctx, &session, acceptor.guid).and_then(|acceptor_items| {
        let partner_items = offer_to_commit(ctx, &session, partner.guid)?;
        for (side, outgoing, incoming) in [
            (acceptor.guid, &acceptor_items, &partner_items),
            (partner.guid, &partner_items, &acceptor_items),
        ] {
            if !can_receive_offer(ctx, side, outgoing, incoming) {
                return Err(CommitRefusal::InventoryFull { side });
            }
        }
        Ok((acceptor_items, partner_items))
    });
    match verdict {
        Err(CommitRefusal::OfferGone { side, item_guid }) => {
            spacetimedb::log::warn!(
                "trade commit: Trade Session {} offers item {item_guid} that Character {side} \
                 no longer holds; cancelling the trade",
                session.id
            );
            cancel_trade_for(ctx, acceptor.guid);
            Ok(())
        }
        Err(CommitRefusal::InventoryFull { side }) => {
            let (full, other) = if side == acceptor.guid {
                (acceptor.guid, partner.guid)
            } else {
                (partner.guid, acceptor.guid)
            };
            push_trade_event(ctx, full, event_kind::INV_FULL_SELF, other);
            push_trade_event(ctx, other, event_kind::INV_FULL_PARTNER, full);
            let mut session = reset_accepts(ctx, session);
            delay_accepts(ctx, &mut session);
            touch_session(ctx, session);
            Ok(())
        }
        Ok((acceptor_items, partner_items)) => {
            // Validate both participants before spending anything. An unexpected failure
            // during the subsequent writes aborts the whole trade reducer.
            let mut spells = Vec::new();
            for caster in [acceptor, partner] {
                let Some(mut slot) =
                    trade_target(ctx, &session, caster.guid, WILL_NOT_BE_TRADED_SLOT.into())
                        .filter(|slot| slot.partner_spell != 0)
                else {
                    continue;
                };
                let Some(item) = ctx
                    .db
                    .game_item_instance()
                    .guid()
                    .find(slot.item_guid)
                    .filter(|item| item.owner_guid == slot.owner_guid)
                else {
                    cancel_trade_for(ctx, acceptor.guid);
                    return Ok(());
                };
                let cast_item = (slot.partner_cast_item != 0).then_some(slot.partner_cast_item);
                if let Err(error) = crate::spell::cast::resolve::trade_spell(
                    ctx,
                    caster,
                    slot.partner_spell,
                    &item,
                    cast_item,
                    false,
                ) {
                    crate::native::summon::cast_refused(
                        ctx,
                        caster.guid,
                        slot.partner_spell,
                        error.reason,
                    );
                    slot.partner_spell = 0;
                    slot.partner_cast_item = 0;
                    ctx.db.game_trade_slot().id().update(slot);
                    edit_offer(ctx, session, caster.guid, true);
                    return Ok(());
                }
                spells.push((caster, slot.partner_spell, item, cast_item));
            }
            let mut enchanted = Vec::new();
            for (caster, spell, item, cast_item) in spells {
                let effect = crate::spell::cast::resolve::trade_spell(
                    ctx, caster, spell, &item, cast_item, true,
                )
                .map_err(String::from)?;
                let train = cast_item.is_none()
                    && matches!(
                        effect,
                        crate::spell::cast::resolve::TradeEnchant::Permanent(_)
                    );
                if matches!(effect, crate::spell::cast::resolve::TradeEnchant::Picked) {
                    continue;
                }
                enchanted.push((item, spell, caster.guid, effect));
                if !train {
                    continue;
                }
                crate::skill::gain_profession_skill(
                    ctx,
                    caster.guid,
                    crate::skill::skill_line::ENCHANTING,
                    1,
                    0,
                );
            }
            let leaving = |items: &[crate::ItemInstance]| -> Vec<Leaving> {
                items
                    .iter()
                    .map(|inst| Leaving {
                        lifetime: crate::items::lifetime::carried(ctx, inst.guid),
                        spent_charges: crate::items::spent_charges(ctx, inst.guid),
                        enchantment: crate::items::temporary_enchantment::pause(ctx, inst.guid),
                        dynflags: crate::items::dynflags::carried(ctx, inst.guid),
                    })
                    .collect()
            };
            let (acceptor_leaving, partner_leaving) =
                (leaving(&acceptor_items), leaving(&partner_items));
            // Removed before its offered items, so their removal cannot refresh the Trade Session.
            remove_session(ctx, &session);
            for (mut item, spell, caster, effect) in enchanted {
                use crate::spell::cast::resolve::TradeEnchant;
                match effect {
                    TradeEnchant::Picked => continue,
                    TradeEnchant::Permanent(enchant) => {
                        if item.enchant_id != enchant {
                            crate::native::inventory::enchantment_log(
                                ctx,
                                caster,
                                &item,
                                item.enchant_id,
                                enchant,
                            );
                        }
                        item.enchant_id = enchant;
                        item.update(ctx);
                    }
                    TradeEnchant::Temporary {
                        enchant,
                        duration_ms,
                    } => {
                        crate::items::temporary_enchantment::enchant_from(
                            ctx,
                            caster,
                            &item,
                            spell,
                            enchant,
                            duration_ms,
                        );
                    }
                }
            }
            // Remove both outgoing offers first; their freed slots count toward space.
            for inst in acceptor_items.iter().chain(partner_items.iter()) {
                crate::native::inventory::item_detached(ctx, inst);
                if !crate::ItemInstance::delete(ctx, inst.guid) {
                    return Err(format!("trade commit: missing outgoing item {}", inst.guid));
                }
            }
            for (inst, leaving) in acceptor_items.into_iter().zip(acceptor_leaving) {
                deliver_item(ctx, partner, inst, leaving)?;
            }
            for (inst, leaving) in partner_items.into_iter().zip(partner_leaving) {
                deliver_item(ctx, acceptor, inst, leaving)?;
            }
            let entities = ctx.db.game_world_entity();
            let mut acceptor_row = entities
                .guid()
                .find(acceptor.guid)
                .ok_or("trade commit: acceptor vanished mid-transaction")?;
            acceptor_row.money = gold_after(acceptor_row.money, mine, theirs)
                .ok_or("trade commit: gold arithmetic refused")?;
            acceptor_row.update(ctx);
            let mut partner_row = entities
                .guid()
                .find(partner.guid)
                .ok_or("trade commit: partner vanished mid-transaction")?;
            partner_row.money = gold_after(partner_row.money, theirs, mine)
                .ok_or("trade commit: gold arithmetic refused")?;
            partner_row.update(ctx);

            push_trade_event(ctx, acceptor.guid, event_kind::TRADE_COMPLETE, partner.guid);
            push_trade_event(ctx, partner.guid, event_kind::TRADE_COMPLETE, acceptor.guid);
            Ok(())
        }
    }
}

// Player::SetPosition uses INTERACTION_DISTANCE, shorter than the invitation range.
pub(crate) fn check_trade_distance(ctx: &ReducerContext, mover: &WorldEntity) {
    if ctx.db.game_trade_session().count() == 0 {
        return;
    }
    let Some(session) = session_involving(ctx, mover.guid) else {
        return;
    };
    let other = if mover.guid == session.initiator_guid {
        session.target_guid
    } else {
        session.initiator_guid
    };
    let nearby = ctx
        .db
        .game_world_entity()
        .guid()
        .find(other)
        .is_some_and(|partner| {
            crate::helpers::in_same_partition(&partner, mover.map_id, mover.instance_id)
                && crate::npc_interaction::in_range(ctx, mover, &partner)
        });
    if !nearby {
        cancel_trade_for(ctx, mover.guid);
    }
}

pub(crate) fn cancel_trade_for(ctx: &ReducerContext, guid: u64) {
    cancel_trade_with_status(ctx, guid, event_kind::TRADE_CANCELED);
}

fn cancel_trade_with_status(ctx: &ReducerContext, guid: u64, kind: u8) {
    let Some(session) = session_involving(ctx, guid) else {
        return;
    };
    remove_session(ctx, &session);
    push_trade_event(ctx, session.initiator_guid, kind, session.target_guid);
    push_trade_event(ctx, session.target_guid, kind, session.initiator_guid);
}

pub(crate) fn sweep_expired(ctx: &ReducerContext) {
    crate::gc::reap_expired!(ctx, game_trade_event, crate::EVENT_TTL_MICROS);
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let stale: Vec<u64> = ctx
        .db
        .game_trade_session()
        .iter()
        .filter(|session| session_is_stale(session.created_at.to_micros_since_unix_epoch(), now))
        .map(|session| session.initiator_guid)
        .collect();
    for guid in stale {
        cancel_trade_for(ctx, guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player_at(guid: u64, x: f32) -> WorldEntity {
        let mut e = crate::helpers::tests::entity(guid, 0, 0, 0, 0);
        e.type_mask = lyracore_shared::constants::type_mask::PLAYER_BIT;
        e.x = x;
        e
    }

    fn gate(
        actor: &WorldEntity,
        target: Option<&WorldEntity>,
    ) -> Result<(), PlayerInteractionDenied> {
        player_interaction_gate(
            actor,
            target,
            Position::stored,
            |_| false,
            |_| false,
            |_| false,
        )
    }

    #[test]
    fn stun_and_logout_refusals_name_the_affected_trader_in_check_order() {
        let actor = player_at(1, 0.0);
        let partner = player_at(2, 3.0);
        let refusal = |stunned, logging_out, flying| {
            player_interaction_gate(
                &actor,
                Some(&partner),
                Position::stored,
                |unit| unit.guid == flying,
                |guid| guid == stunned,
                |guid| guid == logging_out,
            )
            .map_err(gate_refusal_kind)
        };
        assert_eq!(refusal(1, 1, 1), Err(event_kind::YOU_STUNNED));
        assert_eq!(refusal(2, 1, 1), Err(event_kind::YOU_LOGOUT));
        assert_eq!(refusal(2, 2, 2), Err(event_kind::TARGET_TO_FAR));
        assert_eq!(refusal(2, 2, 0), Err(event_kind::TARGET_STUNNED));
        assert_eq!(refusal(0, 2, 0), Err(event_kind::TARGET_LOGOUT));
        assert_eq!(refusal(0, 0, 0), Ok(()));
    }

    #[test]
    fn a_flying_character_neither_opens_a_trade_nor_is_asked_into_one() {
        let (actor, partner) = (player_at(1, 0.0), player_at(2, 3.0));
        let with_flyer = |flyer: u64, target: Option<&WorldEntity>| {
            player_interaction_gate(
                &actor,
                target,
                Position::stored,
                |unit| unit.guid == flyer,
                |_| false,
                |_| false,
            )
        };
        assert_eq!(
            with_flyer(1, None),
            Err(PlayerInteractionDenied::ActorFlying)
        );
        assert_eq!(
            with_flyer(2, Some(&partner)),
            Err(PlayerInteractionDenied::TargetFlying)
        );
        for denied in [
            PlayerInteractionDenied::ActorFlying,
            PlayerInteractionDenied::TargetFlying,
        ] {
            assert_eq!(gate_refusal_kind(denied), event_kind::TARGET_TO_FAR);
        }
    }

    #[test]
    fn a_living_player_next_to_a_living_player_passes_and_an_absent_partner_is_no_target() {
        let actor = player_at(1, 0.0);
        let partner = player_at(2, 3.0);
        assert_eq!(gate(&actor, Some(&partner)), Ok(()));
        assert_eq!(gate(&actor, None), Err(PlayerInteractionDenied::NoTarget));
    }

    #[test]
    fn the_gate_names_the_specific_refusal_and_holds_the_range_boundary_and_precedence() {
        let actor = player_at(1, 0.0);

        let mut dead_actor = player_at(1, 0.0);
        dead_actor.dead = true;
        let partner = player_at(2, 3.0);
        assert_eq!(
            gate(&dead_actor, Some(&partner)),
            Err(PlayerInteractionDenied::ActorDead)
        );
        assert_eq!(
            gate(&dead_actor, None),
            Err(PlayerInteractionDenied::ActorDead)
        );

        let mut creature = player_at(2, 3.0);
        creature.type_mask = 0;
        assert_eq!(
            gate(&actor, Some(&creature)),
            Err(PlayerInteractionDenied::TargetNotPlayer)
        );

        let mut dead_partner = player_at(2, 3.0);
        dead_partner.dead = true;
        assert_eq!(
            gate(&actor, Some(&dead_partner)),
            Err(PlayerInteractionDenied::TargetDead)
        );

        let mut other_map = player_at(2, 3.0);
        other_map.map_id = 1;
        assert_eq!(
            gate(&actor, Some(&other_map)),
            Err(PlayerInteractionDenied::DifferentPartition)
        );
        let mut other_instance = player_at(2, 3.0);
        other_instance.instance_id = 7;
        assert_eq!(
            gate(&actor, Some(&other_instance)),
            Err(PlayerInteractionDenied::DifferentPartition)
        );

        let at_boundary = player_at(2, TRADE_DISTANCE);
        assert_eq!(gate(&actor, Some(&at_boundary)), Ok(()));
        let mut past_boundary = player_at(2, TRADE_DISTANCE);
        past_boundary.z = 1.0;
        assert_eq!(
            gate(&actor, Some(&past_boundary)),
            Err(PlayerInteractionDenied::OutOfRange)
        );
    }

    #[test]
    fn gold_after_checks_the_net_balance_against_the_player_cap() {
        assert_eq!(gold_after(100, 101, 100), None);
        assert_eq!(gold_after(MAX_MONEY - 1, 0, 1), Some(MAX_MONEY));
        assert_eq!(gold_after(MAX_MONEY, 0, 1), None);
        assert_eq!(gold_after(MAX_MONEY, 10, 10), Some(MAX_MONEY));
        assert_eq!(gold_after(u32::MAX, 0, 1), None);
    }

    #[test]
    fn a_trade_enchant_resolves_only_the_open_partners_nontransferred_slot() {
        assert!(enchant_slot(true, 6, 42, 42, 6));
        assert!(!enchant_slot(false, 6, 42, 42, 6));
        assert!(!enchant_slot(true, 6, 42, 7, 6));
        assert!(!enchant_slot(true, 6, 42, 42, 5));
        assert!(!enchant_slot(true, 5, 42, 42, 6));
        assert!(!enchant_slot(true, 262, 42, 42, 6));
    }

    #[test]
    fn offer_slot_view_joins_instance_state_with_template_identity() {
        let mut tmpl = crate::items::tests::blank_template(2589);
        tmpl.display_id = 7026;
        tmpl.max_stack = 1;
        tmpl.spellid_1 = 123;
        tmpl.spellcharges_1 = -3;
        tmpl.lock_id = 42;
        tmpl.max_durability = 40;
        let inst = crate::ItemInstance {
            guid: 0x4000_0001,
            entry: 2589,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            owner_guid: 1,
            slot: 23,
            stack_count: 1,
            durability: 34,
            created_at: Timestamp::UNIX_EPOCH,
            enchant_id: 2564,
            soulbound: false,
            random_property_id: 117,
            bank_position: 0,
            item_text_id: 0,
        };
        let gift = crate::items::dynflags::DynFlags {
            crafter_guid: 11,
            unlocked: false,
            wrapped_entry: 25,
            wrapped_unlocked: false,
            gift_creator_guid: 9,
        };
        assert_eq!(
            offer_slot_view(6, &inst, &tmpl, Some(gift), 2, 0),
            lyracore_shared::trade::OfferSlot {
                wrapped: true,
                gift_creator_guid: 9,
                creator_guid: 11,
                spell_charges: u32::MAX,
                lock_id: 42,
                trade_slot: 6,
                entry: 2589,
                display_id: 7026,
                stack_count: 1,
                enchantment: 2564,
                durability: 34,
                max_durability: 40,
                random_property_id: 117,
            }
        );
    }

    #[test]
    fn initiate_verdict_names_each_refusal_and_holds_the_check_order() {
        use PlayerInteractionDenied as D;
        assert_eq!(initiate_verdict(Ok(()), true, false), Ok(()));
        assert_eq!(
            initiate_verdict(Err(D::ActorDead), false, true),
            Err(event_kind::YOU_DEAD)
        );
        assert_eq!(
            initiate_verdict(Err(D::NoTarget), false, true),
            Err(event_kind::NO_TARGET)
        );
        assert_eq!(
            initiate_verdict(Err(D::TargetDead), false, true),
            Err(event_kind::BUSY)
        );
        assert_eq!(
            initiate_verdict(Err(D::TargetDead), false, false),
            Err(event_kind::TARGET_DEAD)
        );
        assert_eq!(
            initiate_verdict(Err(D::OutOfRange), false, false),
            Err(event_kind::WRONG_FACTION)
        );
        assert_eq!(
            initiate_verdict(Err(D::OutOfRange), true, false),
            Err(event_kind::TARGET_TO_FAR)
        );
    }
}
