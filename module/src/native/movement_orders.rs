//! Forced movement orders live only for the controlling World Session.
use crate::game_world_entity;
use lyracore_protocol::codec::{self, ObservedSpeed};
use lyracore_protocol::messages::vanilla::opcodes::ClientOpcodeMessage;
use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

use super::game_native_player;

#[derive(SpacetimeType, Default)]
pub struct MovementOrders {
    next: u32,
    pending: Vec<MovementOrder>,
}

#[derive(SpacetimeType)]
pub struct MovementOrder {
    mover: u64,
    counter: u32,
    sent_ms: u64,
    change: MovementChange,
}

#[derive(SpacetimeType)]
pub enum MovementChange {
    Root(bool),
    WaterWalk(bool),
    KnockBack(KnockBackMotion),
    Speed(SpeedChange),
    Hover(bool),
    FeatherFall(bool),
}

#[derive(SpacetimeType, Clone, Copy)]
pub struct SpeedChange {
    opcode: u32,
    pub speed: f32,
}

/// The client moves at the last confirmed rate until it replies or the order expires.
#[derive(SpacetimeType, Default)]
pub struct ConfirmedSpeeds {
    rates: Vec<SpeedChange>,
}

impl ConfirmedSpeeds {
    fn confirm(&mut self, change: SpeedChange) {
        self.rates.retain(|old| old.opcode != change.opcode);
        self.rates.push(change);
    }

    pub(super) fn speed(&self, kind: ObservedSpeed) -> f32 {
        self.rates
            .iter()
            .find(|rate| rate.opcode == kind.opcode())
            .map_or_else(|| kind.base(), |rate| rate.speed)
    }
}

pub(crate) fn confirmed(ctx: &ReducerContext, guid: u64, kind: ObservedSpeed) -> Option<f32> {
    if lyracore_shared::guid::is_unit(guid) {
        return None;
    }
    Some(
        super::world_session(ctx, guid)?
            .confirmed_speeds?
            .speed(kind),
    )
}

const OPTIONAL_FIELDS: u32 = {
    use lyracore_shared::movement_flags::*;
    ON_TRANSPORT | JUMPING | SWIMMING | SPLINE_ELEVATION
};

/// Last accepted MovementInfo fields following orientation. The entity owns the current pose.
#[derive(SpacetimeType)]
pub struct MovementTail {
    mover: u64,
    flags: u32,
    bytes: Vec<u8>,
}

impl MovementTail {
    fn capture(mover: u64, movement: &codec::ClientMovement) -> Option<Self> {
        let mut bytes = codec::movement_info_to_bytes(movement.info()).ok()?;
        Some(Self {
            mover,
            flags: movement.flags() & OPTIONAL_FIELDS,
            bytes: bytes.split_off(24),
        })
    }

    pub(crate) fn restore(
        &self,
        mover: u64,
        flags: u32,
    ) -> Option<lyracore_protocol::messages::vanilla::MovementInfo> {
        if self.mover != mover || self.flags != flags & OPTIONAL_FIELDS {
            return None;
        }
        let mut bytes = vec![0; 24];
        bytes[..4].copy_from_slice(&flags.to_le_bytes());
        bytes.extend(&self.bytes);
        codec::bytes_to_movement_info(&bytes).ok()
    }
}

pub(crate) fn remember(
    ctx: &ReducerContext,
    controller: u64,
    mover: u64,
    old_flags: u32,
    movement: &codec::ClientMovement,
) {
    if (old_flags | movement.flags()) & OPTIONAL_FIELDS == 0 {
        return;
    }
    let Some(mut player) = super::world_session(ctx, controller) else {
        return;
    };
    player.movement_tail = if movement.carries(OPTIONAL_FIELDS) {
        MovementTail::capture(mover, movement)
    } else {
        None
    };
    ctx.db.game_native_player().connection_id().update(player);
}

pub(super) fn stored_info(
    ctx: &ReducerContext,
    entity: &crate::WorldEntity,
    tail: Option<&MovementTail>,
) -> lyracore_protocol::messages::vanilla::MovementInfo {
    let flags = entity.movement_flags;
    let mut info = tail
        .and_then(|tail| tail.restore(entity.guid, flags))
        .or_else(|| {
            codec::bytes_to_movement_info(&super::transport::passenger_movement(ctx, entity)?).ok()
        })
        .unwrap_or_else(|| {
            codec::ClientMovement::from_flags(flags & !OPTIONAL_FIELDS)
                .info()
                .clone()
        });
    info.timestamp = entity.last_move_ms;
    info
}

#[derive(SpacetimeType)]
pub struct KnockBackMotion {
    pub cos: f32,
    pub sin: f32,
    pub horizontal: f32,
    pub vertical: f32,
}

impl MovementChange {
    fn matches(&self, received: &Self) -> bool {
        match (self, received) {
            (Self::Root(a), Self::Root(b))
            | (Self::WaterWalk(a), Self::WaterWalk(b))
            | (Self::Hover(a), Self::Hover(b))
            | (Self::FeatherFall(a), Self::FeatherFall(b)) => a == b,
            (Self::Speed(a), Self::Speed(b)) => {
                a.opcode == b.opcode && (a.speed - b.speed).abs() <= 0.01
            }
            (
                Self::KnockBack(KnockBackMotion {
                    cos,
                    sin,
                    horizontal,
                    vertical,
                }),
                Self::KnockBack(KnockBackMotion {
                    cos: x,
                    sin: y,
                    horizontal: xy,
                    vertical: z,
                }),
            ) => {
                (cos - x).abs() <= 0.01
                    && (sin - y).abs() <= 0.01
                    && (horizontal - xy).abs() <= 0.01
                    && (vertical - z).abs() <= 0.01
            }
            _ => false,
        }
    }
}

// A possessed creature retains its counter when control changes hands.
#[table(
    accessor = game_creature_movement_counter,
    name = "volatile_game_creature_movement_counter",
)]
pub struct CreatureMovementCounter {
    #[primary_key]
    pub creature_guid: u64,
    pub next: u32,
}
crate::outside_table_catalog!(game_creature_movement_counter);

pub(crate) fn forget_creature_counter(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_creature_movement_counter()
        .creature_guid()
        .delete(guid);
}

fn creature_counter(ctx: &ReducerContext, creature_guid: u64) -> u32 {
    let counters = ctx.db.game_creature_movement_counter();
    if let Some(mut row) = counters.creature_guid().find(creature_guid) {
        let counter = advance(&mut row.next);
        counters.creature_guid().update(row);
        counter
    } else {
        counters.insert(CreatureMovementCounter {
            creature_guid,
            next: 1,
        });
        0
    }
}

fn advance(next: &mut u32) -> u32 {
    let counter = *next;
    *next = counter.wrapping_add(1);
    counter
}

impl MovementChange {
    fn same_kind(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Speed(a), Self::Speed(b)) => a.opcode == b.opcode,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    // MovementPacketSender::SendMovementFlagChangeToAll and SendSpeedChangeToAll.
    pub(super) fn final_packet(&self, mover: u64) -> Option<(u16, Vec<u8>)> {
        let opcode = match self {
            Self::Root(rooted) => {
                return Some(lyracore_protocol::codec::build_spline_move_root_raw(
                    mover, *rooted,
                ))
            }
            Self::WaterWalk(true) => 0x0309,
            Self::WaterWalk(false) => 0x030A,
            Self::Hover(true) => 0x0307,
            Self::Hover(false) => 0x0308,
            Self::FeatherFall(true) => 0x0305,
            Self::FeatherFall(false) => 0x0306,
            Self::KnockBack(_) => return None,
            Self::Speed(change) => {
                let kind = ObservedSpeed::ALL
                    .into_iter()
                    .find(|kind| kind.opcode() == change.opcode)?;
                let packet = super::bounded(codec::build_spline_speed(mover, kind, change.speed));
                return Some((packet.opcode, packet.body));
            }
        };
        let mut body = Vec::with_capacity(9);
        codec::write_packed_guid_u64(&mut body, mover);
        Some((opcode, body))
    }

    fn apply_flag(&self, flags: &mut u32) {
        use lyracore_shared::movement_flags as f;
        let (mask, apply) = match self {
            Self::Root(apply) => {
                if *apply {
                    *flags &= !f::MASK_MOVING;
                }
                (f::ROOT, apply)
            }
            Self::WaterWalk(apply) => (f::WATER_WALK, apply),
            Self::Hover(apply) => (f::HOVER, apply),
            Self::FeatherFall(apply) => (f::SAFE_FALL, apply),
            _ => return,
        };
        if *apply {
            *flags |= mask;
        } else {
            *flags &= !mask;
        }
    }
}

fn wait_ms(teleporting: bool) -> u64 {
    if teleporting {
        20_000
    } else {
        4_000
    }
}

impl MovementOrders {
    pub(super) fn arriving(next: u32) -> Self {
        Self {
            next,
            pending: Vec::new(),
        }
    }

    pub(super) fn teleport(&mut self, cross_map: bool) -> u32 {
        // World ports carry the next counter to the destination without a near order.
        if cross_map {
            self.next
        } else {
            advance(&mut self.next)
        }
    }

    pub(super) fn due_micros(&self, teleporting: bool) -> u64 {
        self.pending.first().map_or(u64::MAX, |order| {
            order
                .sent_ms
                .saturating_add(wait_ms(teleporting) + 1)
                .saturating_mul(1000)
        })
    }

    fn expire(
        &mut self,
        now: u64,
        teleporting: bool,
        mut resolve: impl FnMut(&MovementOrder),
    ) -> bool {
        let wait = wait_ms(teleporting);
        let mut expired = 0;
        for (index, order) in self.pending.iter().enumerate() {
            if now.saturating_sub(order.sent_ms) <= wait {
                break;
            }
            expired += 1;
            if !self.pending[index + 1..]
                .iter()
                .any(|later| later.mover == order.mover && order.change.same_kind(&later.change))
            {
                resolve(order);
            }
        }
        self.pending.drain(..expired);
        expired != 0
    }

    fn issue(
        &mut self,
        mover: u64,
        change: MovementChange,
        now: u64,
        external: Option<u32>,
    ) -> u32 {
        let counter = external.unwrap_or_else(|| advance(&mut self.next));
        self.pending.push(MovementOrder {
            mover,
            counter,
            sent_ms: now,
            change,
        });
        counter
    }

    fn consume(&mut self, mover: u64, counter: u32, change: &MovementChange) -> bool {
        let Some(index) = self.pending.iter().position(|order| {
            order.mover == mover && order.counter == counter && order.change.matches(change)
        }) else {
            return false;
        };
        // A later confirmation also retires superseded states from timeout processing.
        for i in (0..=index).rev() {
            let order = &self.pending[i];
            if order.mover == mover && order.change.same_kind(change) {
                self.pending.remove(i);
            }
        }
        true
    }
}

pub(super) fn expire(ctx: &ReducerContext, player: &mut super::NativePlayer) {
    if player.teleport == Some(super::teleport::NativeTeleport::WorldPort) {
        return;
    }
    let Some(orders) = &mut player.movement_orders else {
        return;
    };
    if orders.expire(
        crate::time::now_ms(ctx),
        player.teleport.is_some(),
        |order| {
            if order.mover != player.character_guid
                && crate::spell::charm::possessor_of(ctx, order.mover)
                    != Some(player.character_guid)
            {
                return;
            }
            let Some((opcode, body)) = order.change.final_packet(order.mover) else {
                return;
            };
            let Some(mut entity) = ctx.db.game_world_entity().guid().find(order.mover) else {
                return;
            };
            if let MovementChange::Speed(rate) = &order.change {
                player
                    .confirmed_speeds
                    .get_or_insert_default()
                    .confirm(*rate);
            }
            let old = entity.movement_flags;
            order.change.apply_flag(&mut entity.movement_flags);
            if entity.movement_flags != old {
                entity.update(ctx);
            }
            super::visibility::broadcast(ctx, order.mover, opcode, body, false);
        },
    ) {
        let pending = player.movement_orders.take();
        if let Some(mut current) = super::world_session(ctx, player.character_guid) {
            current.movement_orders = pending;
            current.confirmed_speeds = player.confirmed_speeds.take();
            *player = ctx.db.game_native_player().connection_id().update(current);
        }
    }
}

pub(super) fn force_speed(
    ctx: &ReducerContext,
    guid: u64,
    kind: lyracore_protocol::codec::ObservedSpeed,
    speed: f32,
) -> lyracore_protocol::messages::vanilla::opcodes::ServerOpcodeMessage {
    let opcode = kind.opcode();
    let counter = issue(
        ctx,
        guid,
        guid,
        MovementChange::Speed(SpeedChange { opcode, speed }),
    );
    codec::build_force_speed(guid, kind, counter, speed)
}

pub(super) fn force_root(
    ctx: &ReducerContext,
    controller: u64,
    mover: u64,
    rooted: bool,
) -> (u16, Vec<u8>) {
    let counter = issue(ctx, controller, mover, MovementChange::Root(rooted));
    lyracore_protocol::codec::build_force_move_root_raw(mover, rooted, counter)
}

pub(super) fn issue(
    ctx: &ReducerContext,
    controller: u64,
    mover: u64,
    change: MovementChange,
) -> u32 {
    let Some(mut player) = super::world_session(ctx, controller) else {
        // Delivery to an absent controller is also a no-op.
        return 0;
    };
    if matches!(change, MovementChange::Speed(_)) {
        player.confirmed_speeds.get_or_insert_default();
    }
    let external = if mover == controller {
        None
    } else if lyracore_shared::guid::is_unit(mover) {
        Some(creature_counter(ctx, mover))
    } else {
        let Some(mut other) = super::world_session(ctx, mover) else {
            return 0;
        };
        let counter = advance(&mut other.movement_orders.get_or_insert_default().next);
        ctx.db.game_native_player().connection_id().update(other);
        Some(counter)
    };
    let counter = player.movement_orders.get_or_insert_default().issue(
        mover,
        change,
        crate::time::now_ms(ctx),
        external,
    );
    super::teleport::schedule_ack(&mut player);
    ctx.db.game_native_player().connection_id().update(player);
    counter
}

pub(super) fn consume(
    ctx: &ReducerContext,
    mut player: super::NativePlayer,
    mover: u64,
    opcode: u32,
    message: &ClientOpcodeMessage,
) -> Option<MovementChange> {
    use ClientOpcodeMessage as M;
    let speed = |speed| MovementChange::Speed(SpeedChange { opcode, speed });
    let (counter, change) = match message {
        M::CMSG_FORCE_MOVE_ROOT_ACK(ack) => (ack.movement_counter, MovementChange::Root(true)),
        M::CMSG_FORCE_MOVE_UNROOT_ACK(ack) => (ack.movement_counter, MovementChange::Root(false)),
        M::CMSG_MOVE_WATER_WALK_ACK(ack) => (
            ack.movement_counter,
            MovementChange::WaterWalk(ack.apply != 0),
        ),
        M::CMSG_FORCE_RUN_SPEED_CHANGE_ACK(ack) => (ack.counter, speed(ack.new_speed)),
        M::CMSG_FORCE_RUN_BACK_SPEED_CHANGE_ACK(ack) => {
            (ack.movement_counter, speed(ack.new_speed))
        }
        M::CMSG_FORCE_WALK_SPEED_CHANGE_ACK(ack) => (ack.counter, speed(ack.new_speed)),
        M::CMSG_FORCE_SWIM_SPEED_CHANGE_ACK(ack) => (ack.counter, speed(ack.new_speed)),
        M::CMSG_FORCE_SWIM_BACK_SPEED_CHANGE_ACK(ack) => (ack.counter, speed(ack.new_speed)),
        M::CMSG_FORCE_TURN_RATE_CHANGE_ACK(ack) => (ack.counter, speed(ack.new_speed)),
        M::CMSG_MOVE_HOVER_ACK(ack) => (ack.counter, MovementChange::Hover(ack.is_applied != 0)),
        M::CMSG_MOVE_FEATHER_FALL_ACK(ack) => (
            ack.movement_counter,
            MovementChange::FeatherFall(ack.apply != 0),
        ),
        M::CMSG_MOVE_KNOCK_BACK_ACK(ack) => {
            let jump = ack.info.flags.get_jumping()?;
            (
                ack.counter,
                MovementChange::KnockBack(KnockBackMotion {
                    cos: jump.cos_angle,
                    sin: jump.sin_angle,
                    horizontal: jump.xy_speed,
                    vertical: jump.z_speed,
                }),
            )
        }
        _ => return None,
    };
    expire(ctx, &mut player);
    let orders = player.movement_orders.as_mut()?;
    if !orders.consume(mover, counter, &change) {
        return None;
    }
    if let MovementChange::Speed(rate) = &change {
        player
            .confirmed_speeds
            .get_or_insert_default()
            .confirm(*rate);
    }
    ctx.db.game_native_player().connection_id().update(player);
    Some(change)
}

#[cfg(test)]
mod tests {
    use super::{KnockBackMotion, MovementChange::*, MovementOrders};

    #[test]
    fn deadline_tracks_the_oldest_order_and_the_strict_timeout() {
        let mut orders = MovementOrders::default();
        assert_eq!(orders.due_micros(false), u64::MAX);
        let first = orders.issue(1, Root(true), 10, None);
        orders.issue(1, WaterWalk(true), 20, None);
        assert_eq!(orders.due_micros(false), 4_011_000);
        assert_eq!(orders.due_micros(true), 20_011_000);
        assert!(orders.consume(1, first, &Root(true)));
        assert_eq!(orders.due_micros(false), 4_021_000);
    }

    #[test]
    fn orders_match_the_mover_counter_and_state_once_in_any_order() {
        let mut orders = MovementOrders::default();
        assert!(!orders.consume(7, 0, &Root(true)));
        let root = orders.issue(7, Root(true), 1, None);
        let walk = orders.issue(7, WaterWalk(false), 2, None);
        assert_eq!((root, walk), (0, 1));
        assert!(!orders.consume(8, root, &Root(true)));
        assert!(!orders.consume(7, root, &Root(false)));
        assert!(!orders.consume(7, root, &WaterWalk(false)));
        assert!(!orders.consume(7, walk, &WaterWalk(true)));
        assert!(orders.consume(7, walk, &WaterWalk(false)));
        assert!(!orders.consume(7, walk, &WaterWalk(false)));
        assert!(orders.consume(7, root, &Root(true)));
        assert!(!orders.consume(7, root, &Root(true)));
    }

    #[test]
    fn six_forced_rates_wait_for_confirmation_and_preserve_the_last_accepted_pose_tail() {
        use super::{codec, ConfirmedSpeeds, MovementTail, ObservedSpeed, SpeedChange};
        let mut rates = ConfirmedSpeeds::default();
        let mut orders = MovementOrders::default();
        for (kind, opcode) in ObservedSpeed::ALL
            .into_iter()
            .zip([0x02DA, 0xE2, 0xE4, 0xE6, 0x02DC, 0x02DE])
        {
            let speed = kind.base() * 1.25;
            let change = SpeedChange {
                opcode: kind.opcode(),
                speed,
            };
            let counter = orders.issue(7, Speed(change), 1, None);
            let packet = lyracore_protocol::world::encode(&codec::build_force_speed(
                7, kind, counter, speed,
            ))
            .unwrap();
            assert_eq!(packet.opcode, opcode);
            assert_eq!(&packet.body[..2], &[1, 7]);
            assert_eq!(&packet.body[2..6], &counter.to_le_bytes());
            assert_eq!(&packet.body[6..], &speed.to_le_bytes());
            assert_eq!(rates.speed(kind), kind.base());
            assert!(orders.consume(7, counter, &Speed(change)));
            rates.confirm(change);
            assert_eq!(rates.speed(kind), speed);
        }
        let mut bytes = codec::passenger_movement_bytes(0, 20, [0.0; 4], 42, [1.0, 2.0, 3.0, 0.5]);
        let flags = lyracore_shared::movement_flags::ON_TRANSPORT
            | lyracore_shared::movement_flags::SWIMMING;
        bytes[..4].copy_from_slice(&flags.to_le_bytes());
        bytes.splice(48..48, 0.25f32.to_le_bytes());
        let accepted = codec::ClientMovement::decode(&bytes).unwrap();
        let tail = MovementTail::capture(7, &accepted).unwrap();
        assert!(tail.restore(8, flags).is_none());
        assert!(tail.restore(7, 0).is_none());
        let restored = tail.restore(7, flags).unwrap();
        assert_eq!(
            &codec::movement_info_to_bytes(&restored).unwrap()[24..],
            &bytes[24..]
        );
    }

    #[test]
    fn speed_orders_require_the_rate_counter_and_a_finite_matching_speed() {
        use lyracore_shared::opcodes::movement::{MSG_MOVE_SET_RUN_SPEED, MSG_MOVE_SET_SWIM_SPEED};
        let run = |speed| {
            Speed(super::SpeedChange {
                opcode: MSG_MOVE_SET_RUN_SPEED,
                speed,
            })
        };
        let swim = Speed(super::SpeedChange {
            opcode: MSG_MOVE_SET_SWIM_SPEED,
            speed: 7.0,
        });
        let mut orders = MovementOrders::default();
        let hover = orders.issue(7, Hover(true), 0, None);
        let counter = orders.issue(7, run(7.0), 1, None);
        assert_eq!(counter, hover + 1);
        assert!(!orders.consume(7, hover, &FeatherFall(true)));
        assert!(!orders.consume(7, hover, &run(7.0)));
        assert!(!orders.consume(7, counter, &swim));
        for speed in [f32::NAN, f32::INFINITY, 6.98, 7.02] {
            assert!(!orders.consume(7, counter, &run(speed)));
        }
        assert!(orders.consume(7, counter, &run(7.005)));
        assert!(!orders.consume(7, counter, &run(7.0)));
        assert!(orders.consume(7, hover, &Hover(true)));
    }

    #[test]
    fn knockback_checks_every_launch_component_and_expires() {
        let mut orders = MovementOrders::default();
        let launch = |[cos, sin, horizontal, vertical]: [f32; 4]| {
            KnockBack(KnockBackMotion {
                cos,
                sin,
                horizontal,
                vertical,
            })
        };
        let values = [1.0, 0.0, 25.0, -25.0];
        let counter = orders.issue(7, launch(values), 1, None);
        for i in 0..4 {
            let mut wrong = values;
            wrong[i] += 0.02;
            assert!(!orders.consume(7, counter, &launch(wrong)));
        }
        assert!(orders.consume(7, counter, &launch(values.map(|v| v + 0.005))));
        let late = orders.issue(7, launch(values), 4, None);
        assert!(orders.expire(4005, false, |order| assert!(order
            .change
            .final_packet(order.mover)
            .is_none())));
        assert!(!orders.consume(7, late, &launch(values)));
    }

    #[test]
    fn teleports_share_the_movers_counter_and_extend_only_the_latest_state() {
        let mut orders = MovementOrders::default();
        assert_eq!(orders.issue(7, Root(true), 0, None), 0);
        assert_eq!(orders.issue(8, Root(true), 0, Some(0)), 0);
        assert_eq!(orders.teleport(false), 1);
        assert_eq!(orders.issue(7, Root(false), 1, None), 2);
        assert_eq!(orders.teleport(true), 3);
        assert!(!orders.expire(20_000, true, |_| unreachable!()));
        let mut sent = Vec::new();
        assert!(orders.expire(20_001, true, |order| sent
            .push(order.change.final_packet(order.mover).unwrap())));
        assert_eq!(sent, [(0x031A, vec![1, 8])]);
        assert!(orders.expire(20_001, false, |order| sent
            .push(order.change.final_packet(order.mover).unwrap())));
        assert_eq!(sent[1], (0x0304, vec![1, 7]));
        assert!(!orders.expire(30_000, false, |_| unreachable!()));
        orders.issue(7, Hover(true), 31_000, None);
        let off = orders.issue(7, Hover(false), 31_001, None);
        assert!(orders.consume(7, off, &Hover(false)));
        assert!(!orders.expire(40_000, false, |_| unreachable!()));
    }
}
