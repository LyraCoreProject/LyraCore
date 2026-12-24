//! Diagnostic samples only. The pinned wire-harness comparator (645b27e,
//! src/compare.rs:3084–3100) reports `white_melee_sample` for every TCP
//! candidate, even with a valid roll_check. This collector accepts an arbitrary
//! pair and swing count. It cannot attest to the level 60 and 63 fixtures or
//! their 50,000 swings each. See docs/adr/0007-statistical-roll-conformance.md.
use std::collections::BTreeMap;
use std::io::BufRead;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use wire_client::decode::{decode, Field};
use wire_client::rolls::{Counts, CATEGORIES};
use wire_client::WireClient;

type Fields = BTreeMap<String, Field>;

#[derive(Clone, Copy)]
struct Pose {
    x: f64,
    y: f64,
    orientation: f64,
}

fn stationary(fields: &Fields) -> Option<Pose> {
    if !matches!(fields.get("flags"), None | Some(Field::Unsigned(0))) {
        return None;
    }
    let Field::Object(position) = fields.get("position")? else {
        return None;
    };
    let (Field::Float(x), Field::Float(y), Field::Float(orientation)) = (
        position.get("x")?,
        position.get("y")?,
        fields.get("orientation")?,
    ) else {
        return None;
    };
    Some(Pose {
        x: *x,
        y: *y,
        orientation: *orientation,
    })
}

#[derive(Default)]
struct Sample {
    poses: [Option<Pose>; 2],
    started: bool,
    stopped: bool,
    swings: u32,
    outcomes: BTreeMap<&'static str, BTreeMap<&'static str, Counts>>,
}

impl Sample {
    // SpellCaster.cpp:553 at d9173eca tests the victim's arc. Don't infer it
    // from the absence of a parry or from the attacker's facing.
    fn arc(&self) -> &'static str {
        let [Some(a), Some(v)] = self.poses else {
            return "unknown";
        };
        let (sin, cos) = v.orientation.sin_cos();
        let dot = (a.x - v.x) * cos + (a.y - v.y) * sin;
        if dot.abs() < 0.0001 {
            "unknown"
        } else if dot < 0.0 {
            "rear"
        } else {
            "front"
        }
    }

    fn observe(&mut self, pair: [u64; 2], opcode: u16, body: &[u8]) -> Result<()> {
        match opcode {
            0xa9 | 0x1f6 => {
                let packet = decode(opcode, body)?;
                let Some(Field::List(objects)) = packet.fields.get("objects") else {
                    bail!("missing update objects")
                };
                for object in objects {
                    let Field::Object(fields) = object else {
                        bail!("invalid update")
                    };
                    for (guid, pose) in pair.into_iter().zip(&mut self.poses) {
                        let id = Field::Guid(guid);
                        if matches!(fields.get("guids"), Some(Field::List(ids)) if ids.contains(&id))
                        {
                            *pose = None;
                        }
                        if fields.get("guid") == Some(&id) {
                            if let Some(Field::Object(movement)) = fields.get("movement") {
                                *pose = stationary(movement);
                            }
                        }
                    }
                }
                return Ok(());
            }
            0xaa | 0xdd | 0xb5 | 0xb7 | 0xc5 | 0xee => {
                let packet = decode(opcode, body)?;
                for (guid, pose) in pair.into_iter().zip(&mut self.poses) {
                    if packet.fields.get("guid") == Some(&Field::Guid(guid)) {
                        *pose = stationary(&packet.fields);
                    }
                }
                return Ok(());
            }
            0x143 | 0x144 | 0x14a => (),
            // Other movement messages or compressed moves can invalidate either snapshot.
            0xb6 | 0xb8..=0xc4 | 0xc6..=0xdb | 0x2fb => {
                self.poses = [None; 2];
                return Ok(());
            }
            _ => return Ok(()),
        }
        let mut packet = decode(opcode, body)?;
        let [attacker, victim] = pair;
        if packet.fields.get("attacker") != Some(&Field::Guid(attacker)) {
            return Ok(());
        }
        ensure!(
            packet.fields.get("victim") == Some(&Field::Guid(victim)),
            "changed melee target"
        );
        if opcode == 0x143 {
            ensure!(!self.started, "repeated attack start");
            self.started = true;
            return Ok(());
        }
        ensure!(self.started && !self.stopped, "outside attack window");
        if opcode == 0x144 {
            ensure!(
                packet.fields.get("dead") == Some(&Field::Unsigned(0)),
                "target died"
            );
            self.stopped = true;
            return Ok(());
        }
        let Some(Field::Unsigned(flags)) = packet.fields.get_mut("hit_info") else {
            bail!("missing hit info")
        };
        // DamageStructs.h:117, d9173eca. The pinned classifier only accepts
        // main hand. Partition first and clear only LEFTSWING on this local copy.
        let hand = if *flags & 4 != 0 {
            "offhand"
        } else {
            "unmarked"
        };
        *flags &= !4;
        let arc = self.arc();
        let counts = self
            .outcomes
            .entry(arc)
            .or_default()
            .entry(hand)
            .or_default();
        ensure!(
            counts.observe(&packet, attacker, victim)?,
            "unclassified swing"
        );
        self.swings = self.swings.checked_add(1).context("too many swings")?;
        Ok(())
    }

    fn report(&self) -> Result<serde_json::Value> {
        ensure!(self.stopped && self.swings > 0, "incomplete melee sample");
        Ok(serde_json::json!({
            "diagnostic_only": true, "categories": CATEGORIES,
            "swings": self.swings, "outcomes": self.outcomes
        }))
    }
}

pub fn replay(attacker: u64, victim: u64, input: impl BufRead) -> Result<serde_json::Value> {
    ensure!(
        attacker != 0 && victim != 0 && attacker != victim,
        "invalid pair"
    );
    let mut sample = Sample::default();
    for line in input.lines() {
        let (opcode, body): (u16, Vec<u8>) = serde_json::from_str(&line?)?;
        sample.observe([attacker, victim], opcode, &body)?;
    }
    sample.report()
}

pub fn collect(
    adapter: &str,
    account: &str,
    character: &str,
    victim: u64,
    requested: u32,
) -> Result<serde_json::Value> {
    ensure!(requested > 0, "need at least one swing");
    let (login, world) = match adapter {
        "lyracore" => ("127.0.0.1:3724", "127.0.0.1:8085"),
        "vmangos" => ("127.0.0.1:13724", "127.0.0.1:18085"),
        _ => bail!("unknown local adapter"),
    };
    let mut password = String::new();
    std::io::stdin().read_line(&mut password)?;
    let (key, _) = wire_client::logon_at(login, account, password.trim_end())?;
    let mut client = WireClient::connect_world(world, account, key)?;
    let (attacker, _, _) = client
        .char_enum()?
        .into_iter()
        .find(|(_, name, _)| name == character)
        .context("missing prepared Character")?;
    ensure!(victim != 0 && victim != attacker, "invalid target");
    client.start_player_login(attacker)?;
    client.set_recv_timeout(Duration::from_secs(10))?;
    let mut sample = Sample::default();
    let mut attacking = false;
    let mut stopping = false;
    let result = (|| -> Result<_> {
        let mut deadline = Instant::now() + Duration::from_secs(30);
        while !sample.stopped {
            ensure!(Instant::now() < deadline, "melee capture stalled");
            let (opcode, body) = client.recv_raw()?;
            let before = sample.swings;
            sample.observe([attacker, victim], opcode, &body)?;
            if !attacking && sample.poses.iter().all(Option::is_some) {
                ensure!(!sample.started, "already attacking");
                client.send_raw(0x141, &victim.to_le_bytes())?;
                attacking = true;
            }
            if sample.swings != before {
                deadline = Instant::now() + Duration::from_secs(30);
                if sample.swings == requested {
                    client.send_raw(0x142, &[])?;
                    stopping = true;
                }
            }
        }
        ensure!(attacking && stopping, "attack stopped early");
        sample.report()
    })();
    if attacking && !stopping {
        client.send_raw(0x142, &[])?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    type Frame = (u16, Vec<u8>);

    fn positions(facing: f32) -> Frame {
        let mut body = vec![2, 0, 0, 0, 0];
        for (guid, x, angle) in [(1, 0.0_f32, 0.0), (2, 2.0, facing)] {
            // Movement update, packed GUID, HAS_POSITION, x/y/z/o.
            body.extend([1, 1, guid, 0x40]);
            for value in [x, 0.0, 0.0, angle] {
                body.extend(value.to_le_bytes());
            }
        }
        (0xa9, body)
    }

    fn start() -> Frame {
        (0x143, [1_u64.to_le_bytes(), 2_u64.to_le_bytes()].concat())
    }

    fn stop() -> Frame {
        (0x144, vec![1, 1, 1, 2, 0, 0, 0, 0])
    }

    fn swing(flags: u32, damage: u32, state: u32) -> Frame {
        let mut body = flags.to_le_bytes().to_vec();
        body.extend([1, 1, 1, 2]);
        body.extend(damage.to_le_bytes());
        body.push(1);
        for word in [0, (damage as f32).to_bits(), damage, 0, 0, state, 0, 0, 0] {
            body.extend(word.to_le_bytes());
        }
        (0x14a, body)
    }

    fn measure(frames: &[Frame]) -> Result<serde_json::Value> {
        let mut input = Vec::new();
        for frame in frames {
            serde_json::to_writer(&mut input, frame)?;
            input.push(b'\n');
        }
        replay(1, 2, input.as_slice())
    }

    #[test]
    fn decodes_both_hands_and_tracks_the_victims_arc() -> Result<()> {
        let mut retaliation = swing(2, 10, 1);
        retaliation.1.swap(5, 7);
        let report = measure(&[
            positions(0.0),
            start(),
            retaliation,
            swing(0x86, 20, 1),
            swing(0x102, 0, 2),
            positions(std::f32::consts::PI),
            swing(0x14, 0, 0),
            swing(0x302, 0, 3),
            (0xaa, 2_u64.to_le_bytes().to_vec()),
            swing(0x4002, 5, 1),
            stop(),
        ])?;
        assert_eq!(report["swings"], 5);
        assert_eq!(
            report["outcomes"],
            serde_json::json!({
                "rear": {"offhand": [0,0,0,0,0,1,0], "unmarked": [0,1,0,0,0,0,0]},
                "front": {"offhand": [1,0,0,0,0,0,0], "unmarked": [0,0,1,0,0,0,0]},
                "unknown": {"unmarked": [0,0,0,0,1,0,0]}
            })
        );
        Ok(())
    }

    #[test]
    fn movement_invalidates_facing_until_another_stationary_update() -> Result<()> {
        let mut movement = vec![1, 2];
        movement.extend([0; 16]);
        movement.push(1); // Monster move stop gives no orientation.
        let report = measure(&[
            positions(0.0),
            start(),
            (0xdd, movement),
            swing(2, 10, 1),
            positions(std::f32::consts::PI),
            swing(0x806, 0, 5),
            stop(),
        ])?;
        assert_eq!(
            report["outcomes"],
            serde_json::json!({
                "unknown": {"unmarked": [0,0,0,0,0,0,1]},
                "front": {"offhand": [0,0,0,1,0,0,0]}
            })
        );
        Ok(())
    }

    #[test]
    fn rejects_incomplete_or_contaminated_samples() {
        let hit = swing(6, 10, 1);
        let mut changed = hit.clone();
        changed.1[7] = 3;
        let mut spell = hit.clone();
        let end = spell.1.len();
        spell.1[end - 8] = 1;
        for bad in [
            changed,
            spell,
            swing(0x84, 0, 2),
            swing(0x24, 10, 1),
            (0x14a, vec![4]),
        ] {
            assert!(measure(&[start(), bad, stop()]).is_err());
        }
        assert!(measure(&[start(), stop()]).is_err());
        assert!(measure(&[hit.clone(), stop()]).is_err());
        assert!(measure(&[start(), hit.clone()]).is_err());
        assert!(measure(&[start(), hit.clone(), stop(), hit]).is_err());
    }
}
