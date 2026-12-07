//! Build 5875 MovementInfo flag bits.

pub const FORWARD: u32 = 0x1;
pub const BACKWARD: u32 = 0x2;
pub const STRAFE_LEFT: u32 = 0x4;
pub const STRAFE_RIGHT: u32 = 0x8;
pub const TURN_LEFT: u32 = 0x10;
pub const TURN_RIGHT: u32 = 0x20;
pub const PITCH_UP: u32 = 0x40;
pub const PITCH_DOWN: u32 = 0x80;
pub const WALK_MODE: u32 = 0x100;
pub const LEVITATING: u32 = 0x400;
pub const FIXED_Z: u32 = 0x800;
// vmangos `MOVEFLAG_ROOT`: the client holds the unit in place.
pub const ROOT: u32 = 0x1000;
pub const JUMPING: u32 = 0x2000;
pub const FALLING_FAR: u32 = 0x4000;
// SWIMMING also applies at the surface; combine it with the liquid height.
pub const SWIMMING: u32 = 0x0020_0000;
pub const SPLINE_ELEVATION: u32 = 0x0400_0000;
pub const FLYING: u32 = 0x0100_0000;
pub const ON_TRANSPORT: u32 = 0x0200_0000;
// The flag `SMSG_MOVE_FEATHER_FALL` sets.
pub const SAFE_FALL: u32 = 0x2000_0000;
pub const HOVER: u32 = 0x4000_0000;

/// Forward, backward and strafe: the movement a root forbids.
pub const STEERING: u32 = FORWARD | BACKWARD | STRAFE_LEFT | STRAFE_RIGHT;
/// Steering plus jumping and falling far: "any movement" for a break-on-move aura or a swing.
pub const MOVING: u32 = STEERING | JUMPING | FALLING_FAR;
/// vmangos `MOVEFLAG_MASK_MOVING`: `MOVING` plus pitch and spline elevation.
pub const MASK_MOVING: u32 = MOVING | PITCH_UP | PITCH_DOWN | SPLINE_ELEVATION;
/// vmangos `MOVEFLAG_MASK_MOVING_OR_TURN`.
pub const MASK_MOVING_OR_TURN: u32 = MASK_MOVING | TURN_LEFT | TURN_RIGHT;
/// Jumping or falling far: the client is in the air under gravity.
pub const AIRBORNE: u32 = JUMPING | FALLING_FAR;
