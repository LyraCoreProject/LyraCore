pub(crate) use opcodes::is_client_motion;

#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "the Host reads the coalescible list; a Module test pins it"
    )
)]
mod opcodes {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../native-host/src/motion_opcodes.rs"
    ));

    /// A movement message the client sends with its own MovementInfo.
    pub(crate) fn is_client_motion(opcode: u32) -> bool {
        u16::try_from(opcode).is_ok_and(|opcode| CLIENT_MOTION_OPCODES.contains(&opcode))
    }

    #[cfg(test)]
    mod tests {
        use super::{CLIENT_MOTION_OPCODES, COALESCIBLE_MOTION_OPCODES};
        use lyracore_shared::opcodes::movement as m;

        #[test]
        fn only_heartbeat_facing_and_pitch_are_coalescible() {
            for &op in m::SLICE_MOVE_OPCODES
                .iter()
                .chain(m::ACKNOWLEDGED_MOVE_OPCODES)
            {
                let coalescible = COALESCIBLE_MOTION_OPCODES.contains(&(op as u16));
                let expected = [
                    m::MSG_MOVE_HEARTBEAT,
                    m::MSG_MOVE_SET_FACING,
                    m::MSG_MOVE_SET_PITCH,
                ]
                .contains(&op);
                assert_eq!(
                    coalescible, expected,
                    "0x{op:03X}: only HEARTBEAT, SET_FACING and SET_PITCH coalesce"
                );
            }
        }

        #[test]
        fn the_host_relays_exactly_the_client_movement_opcodes() {
            let shared: Vec<_> = m::SLICE_MOVE_OPCODES.iter().map(|&op| op as u16).collect();
            assert_eq!(CLIENT_MOTION_OPCODES.to_vec(), shared);
        }
    }
}
