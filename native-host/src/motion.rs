use std::time::{Duration, Instant};

include!("native_motion_opcodes.rs");
#[allow(dead_code)] // The Module uses the rest of the shared flags.
#[path = "native_movement_flags.rs"]
mod flags;
pub(super) use flags::correct_body;
use flags::{FALLING_FAR, JUMPING, ON_TRANSPORT, SPLINE_ELEVATION, SWIMMING};
// MovementInfo: flags u32, time u32, x, y, z and orientation f32, then fall time u32.
const MOVEMENT_INFO_BYTES: usize = 28;
// Optional MovementInfo tails: swim pitch, jump velocity and spline elevation, in bytes.
const MOVEMENT_TAILS: [(u32, usize); 3] = [(SWIMMING, 4), (JUMPING, 16), (SPLINE_ELEVATION, 4)];
pub(super) const TIME_SKIPPED: u32 = 0x02ce;
const HEARTBEAT: u16 = 0x00ee;
const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
// The Module's persist drift; the melee leeway assumes its position trails by no more.
const SAMPLE_DRIFT_YD: f32 = 4.0;

pub(super) fn coalescible(opcode: u16) -> bool {
    COALESCIBLE_MOTION_OPCODES.contains(&opcode)
}

pub(super) fn is_movement(opcode: u32) -> bool {
    u16::try_from(opcode).is_ok_and(|opcode| CLIENT_MOTION_OPCODES.contains(&opcode))
}

/// The fields of a client movement message that the Host checks before relaying it.
#[derive(Clone, Copy)]
pub(super) struct Pose {
    opcode: u16,
    time_ms: u32,
    x: f32,
    y: f32,
}

/// A movement message the Host may relay: on foot, in bounds and as long as its flags require.
pub(super) fn pose(opcode: u32, body: &[u8]) -> Option<Pose> {
    let opcode = u16::try_from(opcode).ok()?;
    if !CLIENT_MOTION_OPCODES.contains(&opcode) || body.len() < MOVEMENT_INFO_BYTES {
        return None;
    }
    let word = |at: usize| u32::from_le_bytes(body[at..at + 4].try_into().unwrap_or_default());
    let float = |at: usize| f32::from_bits(word(at));
    let flags = word(0);
    let length = MOVEMENT_TAILS
        .iter()
        .filter(|(flag, _)| flags & flag != 0)
        .map(|(_, bytes)| bytes)
        .sum::<usize>()
        + MOVEMENT_INFO_BYTES;
    // The Module must see every long fall and void crossing, including a purely vertical heartbeat.
    if float(16) < -500.0
        || flags & (ON_TRANSPORT | FALLING_FAR) != 0
        || body.len() != length
        || !flags::valid_position(float(8), float(12), float(16), float(20))
    {
        return None;
    }
    Some(Pose {
        opcode,
        time_ms: word(4),
        x: float(8),
        y: float(12),
    })
}

impl Pose {
    pub(super) fn opcode(&self) -> u16 {
        self.opcode
    }
}

/// One connection's movement as the Host last accepted and sampled it.
#[derive(Default)]
pub(super) struct Mover {
    time_ms: Option<u32>,
    sampled: Option<(Instant, f32, f32)>,
}

impl Mover {
    /// Build 5875 sends an unpacked mover GUID and the skipped milliseconds.
    pub(super) fn skip_time(&mut self, permitted: Option<u64>, body: &[u8]) {
        let Ok(bytes) = <&[u8; 12]>::try_from(body) else {
            return;
        };
        if permitted.is_none_or(|guid| guid.to_le_bytes() != bytes[..8]) {
            return;
        }
        if let Some(time) = self.time_ms.as_mut().filter(|time| **time != 0) {
            *time = time.wrapping_add(u32::from_le_bytes(bytes[8..].try_into().unwrap()));
        }
    }

    /// Whether the pose is newer than the last accepted one, as the Module's Gate requires.
    pub(super) fn follows(&self, pose: &Pose) -> bool {
        match self.time_ms {
            Some(last) if last != 0 && pose.time_ms != 0 => {
                (pose.time_ms.wrapping_sub(last) as i32) > 0
            }
            _ => true,
        }
    }

    /// Records a pose; returns whether the Module should receive it as a sample.
    pub(super) fn accept(&mut self, pose: Pose, now: Instant) -> bool {
        // As in apply_movement, a zero timestamp leaves the previous clock intact.
        if pose.time_ms != 0 {
            self.time_ms = Some(pose.time_ms);
        }
        let due = pose.opcode != HEARTBEAT
            || self.sampled.is_none_or(|(at, x, y)| {
                now.duration_since(at) >= SAMPLE_INTERVAL
                    || (pose.x - x).powi(2) + (pose.y - y).powi(2) >= SAMPLE_DRIFT_YD.powi(2)
            });
        if due {
            self.sampled = Some((now, pose.x, pose.y));
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn movement(opcode: u32, flags: u32, time_ms: u32, x: f32) -> (u32, Vec<u8>) {
        let mut body = Vec::new();
        for word in [flags, time_ms, x.to_bits(), 0, 0, 0, 0] {
            body.extend(word.to_le_bytes());
        }
        (opcode, body)
    }

    fn accepted(mover: &mut Mover, (opcode, body): (u32, Vec<u8>), now: Instant) -> Option<bool> {
        let pose = pose(opcode, &body)?;
        mover.follows(&pose).then(|| mover.accept(pose, now))
    }

    #[test]
    fn skipped_time_advances_only_the_permitted_movers_nonzero_clock() {
        let mut mover = Mover::default();
        let now = Instant::now();
        let body = [7u64.to_le_bytes().as_slice(), &10u32.to_le_bytes()].concat();
        accepted(&mut mover, movement(0x0ee, 0, 0, 0.0), now);
        mover.skip_time(Some(7), &body);
        assert_eq!(mover.time_ms, None);
        accepted(&mut mover, movement(0x0ee, 0, u32::MAX - 4, 0.0), now);
        accepted(&mut mover, movement(0x0ee, 0, 0, 0.0), now);
        mover.skip_time(None, &body);
        mover.skip_time(Some(8), &body);
        mover.skip_time(Some(7), &body[..11]);
        assert_eq!(mover.time_ms, Some(u32::MAX - 4));
        mover.skip_time(Some(7), &body);
        assert_eq!(accepted(&mut mover, movement(0x0ee, 0, 5, 0.0), now), None);
        assert_eq!(
            accepted(&mut mover, movement(0x0ee, 0, 6, 0.0), now),
            Some(false)
        );
    }

    #[test]
    fn passengers_short_bodies_and_other_opcodes_stay_with_the_module() {
        let (_, body) = movement(0x0ee, ON_TRANSPORT, 1, 0.0);
        assert!(pose(0x0ee, &body).is_none());
        assert!(pose(0x0ee, &body[..20]).is_none());
        let (_, body) = movement(0x0ee, 0, 1, f32::NAN);
        assert!(pose(0x0ee, &body).is_none());
        let (_, body) = movement(0x0ee, 0, 1, 17_067.0);
        assert!(pose(0x0ee, &body).is_none());
        let (_, body) = movement(0x0c7, 0, 1, 0.0);
        assert!(pose(0x0c7, &body).is_none());
        let (_, mut body) = movement(0x0bb, 0x2000, 1, 0.0);
        assert!(pose(0x0bb, &body).is_none());
        body.extend([0; 16]);
        assert!(pose(0x0bb, &body).is_some());
        body.push(0);
        assert!(pose(0x0bb, &body).is_none());
    }

    #[test]
    fn a_void_crossing_always_reaches_the_module() {
        let (opcode, body) = movement(0x0ee, FALLING_FAR, 99, 0.0);
        assert!(pose(opcode, &body).is_none());
        let (opcode, mut body) = movement(0x0ee, 0, 100, 0.0);
        body[16..20].copy_from_slice(&(-500.0f32).to_le_bytes());
        assert!(pose(opcode, &body).is_some());
        body[16..20].copy_from_slice(&(-501.0f32).to_le_bytes());
        assert!(pose(opcode, &body).is_none());
    }

    #[test]
    fn heartbeats_are_sampled_about_once_a_second_and_other_movement_always() {
        let start = Instant::now();
        let mut mover = Mover::default();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(
            accepted(&mut mover, movement(0x0ee, 0, 100, 0.0), at(0)),
            Some(true)
        );
        assert_eq!(
            accepted(&mut mover, movement(0x0ee, 0, 600, 3.0), at(500)),
            Some(false)
        );
        assert_eq!(
            accepted(&mut mover, movement(0x0bb, 0, 700, 3.5), at(600)),
            Some(true)
        );
        assert_eq!(
            accepted(&mut mover, movement(0x0da, 0, 800, 3.5), at(700)),
            Some(true)
        );
        assert_eq!(
            accepted(&mut mover, movement(0x0ee, 0, 1200, 6.0), at(1100)),
            Some(false)
        );
        assert_eq!(
            accepted(&mut mover, movement(0x0ee, 0, 1700, 12.0), at(1600)),
            Some(true)
        );
        assert_eq!(
            accepted(&mut mover, movement(0x0ee, 0, 1700, 13.0), at(1700)),
            None
        );
    }
}
