//! Forced movement orders live only for the controlling World Session.
use lyracore_protocol::messages::vanilla::opcodes::ClientOpcodeMessage;
use spacetimedb::{ReducerContext, SpacetimeType};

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
            (Self::Root(a), Self::Root(b)) | (Self::WaterWalk(a), Self::WaterWalk(b)) => a == b,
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

impl MovementOrders {
    // vmangos defaults Movement.PendingAckResponseTime to four seconds. Gameplay already
    // applied these changes, so expire unanswered orders lazily without resending them.
    fn expire(&mut self, now: u64) {
        self.pending
            .retain(|order| now.saturating_sub(order.sent_ms) <= 4000);
    }

    fn issue(&mut self, mover: u64, change: MovementChange, now: u64) -> u32 {
        self.expire(now);
        let counter = self.next;
        self.next = counter.wrapping_add(1);
        self.pending.push(MovementOrder {
            mover,
            counter,
            sent_ms: now,
            change,
        });
        counter
    }

    fn consume(&mut self, mover: u64, counter: u32, change: MovementChange, now: u64) -> bool {
        self.expire(now);
        let Some(index) = self.pending.iter().position(|order| {
            order.mover == mover && order.counter == counter && order.change.matches(&change)
        }) else {
            return false;
        };
        self.pending.swap_remove(index);
        true
    }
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
    let counter = player.movement_orders.get_or_insert_default().issue(
        mover,
        change,
        crate::time::now_ms(ctx),
    );
    ctx.db.game_native_player().connection_id().update(player);
    counter
}

pub(super) fn consume(
    ctx: &ReducerContext,
    mut player: super::NativePlayer,
    mover: u64,
    message: &ClientOpcodeMessage,
) -> bool {
    use ClientOpcodeMessage as M;
    let (counter, change) = match message {
        M::CMSG_FORCE_MOVE_ROOT_ACK(ack) => (ack.movement_counter, MovementChange::Root(true)),
        M::CMSG_FORCE_MOVE_UNROOT_ACK(ack) => (ack.movement_counter, MovementChange::Root(false)),
        M::CMSG_MOVE_WATER_WALK_ACK(ack) => (
            ack.movement_counter,
            MovementChange::WaterWalk(ack.apply != 0),
        ),
        M::CMSG_MOVE_KNOCK_BACK_ACK(ack) => {
            let Some(jump) = ack.info.flags.get_jumping() else {
                return false;
            };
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
        _ => return false,
    };
    let Some(orders) = &mut player.movement_orders else {
        return false;
    };
    if !orders.consume(mover, counter, change, crate::time::now_ms(ctx)) {
        return false;
    }
    ctx.db.game_native_player().connection_id().update(player);
    true
}

#[cfg(test)]
mod tests {
    use super::{KnockBackMotion, MovementChange::*, MovementOrders};

    #[test]
    fn orders_match_the_mover_counter_and_state_once_in_any_order() {
        let mut orders = MovementOrders::default();
        assert!(!orders.consume(7, 0, Root(true), 0));
        let root = orders.issue(7, Root(true), 1);
        let walk = orders.issue(7, WaterWalk(false), 2);
        assert_eq!((root, walk), (0, 1));
        assert!(!orders.consume(8, root, Root(true), 3));
        assert!(!orders.consume(7, root, Root(false), 3));
        assert!(!orders.consume(7, root, WaterWalk(false), 3));
        assert!(!orders.consume(7, walk, WaterWalk(true), 3));
        assert!(orders.consume(7, walk, WaterWalk(false), 4));
        assert!(!orders.consume(7, walk, WaterWalk(false), 5));
        assert!(orders.consume(7, root, Root(true), 6));
        assert!(!orders.consume(7, root, Root(true), 7));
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
        let counter = orders.issue(7, launch(values), 1);
        for i in 0..4 {
            let mut wrong = values;
            wrong[i] += 0.02;
            assert!(!orders.consume(7, counter, launch(wrong), 2));
        }
        assert!(orders.consume(7, counter, launch(values.map(|v| v + 0.005)), 3));
        let late = orders.issue(7, launch(values), 4);
        assert!(!orders.consume(7, late, launch(values), 4005));
    }
}
