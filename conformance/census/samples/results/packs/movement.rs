// 1.12.1 movement replies. See opening.md for the client dispatcher and emitter addresses.
use anyhow::{ensure, Context, Result};

#[derive(Default)]
pub struct Mover {
    // MovementInfo, including optional transport, pitch, jump and elevation fields.
    status: Vec<u8>,
    answered: std::collections::BTreeSet<(u32, [u8; 12])>,
}

pub fn relevant(op: u16) -> bool {
    matches!(
        op,
        0x236 | 0x3e | 0xc7 | 0xde | 0xdf | 0xe2 | 0xe4 | 0xe6 | 0xe8 | 0xea | 0xef | 0xf2
            ..=0xf5 | 0x2da | 0x2dc | 0x2de
    )
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

fn fall_offset(flags: u32) -> usize {
    24 + if flags & 0x02000000 != 0 { 24 } else { 0 } + if flags & 0x00200000 != 0 { 4 } else { 0 }
}

impl Mover {
    fn update(&mut self, data: &[u8]) -> Result<()> {
        ensure!(data.len() >= 28, "short movement status");
        let flags = word(data);
        let size = fall_offset(flags)
            + 4
            + if flags & 0x2000 != 0 { 16 } else { 0 }
            + if flags & 0x04000000 != 0 { 4 } else { 0 };
        self.status = data
            .get(..size)
            .context("truncated movement status")?
            .to_vec();
        Ok(())
    }

    // Older runners can answer teleport and some force packets themselves. Suppress
    // only the duplicate of an order already answered by this connection.
    pub fn outgoing(&mut self, op: u32, body: &[u8]) -> Result<bool> {
        if matches!(op, 0xb5..=0xc3 | 0xc9..=0xcb | 0xd9..=0xdb | 0xee) && body.len() >= 28 {
            self.update(body)?;
        }
        if matches!(
            op,
            0xc7 | 0xe3
                | 0xe5
                | 0xe7
                | 0xe9
                | 0xeb
                | 0xf0
                | 0xf6
                | 0x2cf
                | 0x2d0
                | 0x2db
                | 0x2dd
                | 0x2df
        ) && body.len() >= 12
        {
            return Ok(self.answered.insert((op, body[..12].try_into().unwrap())));
        }
        Ok(true)
    }

    pub fn receive(
        &mut self,
        guid: u64,
        op: u16,
        data: &[u8],
        now: u32,
    ) -> Result<Option<(u32, Vec<u8>)>> {
        if !relevant(op) || guid == 0 {
            return Ok(None);
        }
        if matches!(op, 0x236 | 0x3e) {
            self.status = vec![0; 28];
            self.status[8..24].copy_from_slice(data.get(4..20).context("missing world position")?);
            self.answered.clear();
            return Ok(None);
        }
        let (&mask, mut rest) = data.split_first().context("missing mover")?;
        let mut owner = [0; 8];
        for (i, byte) in owner.iter_mut().enumerate() {
            if mask & (1 << i) != 0 {
                let (&next, remaining) = rest.split_first().context("short packed mover")?;
                *byte = next;
                rest = remaining;
            }
        }
        if u64::from_le_bytes(owner) != guid {
            return Ok(None);
        }
        let mut ack = owner.to_vec();
        ack.extend(rest.get(..4).context("missing movement counter")?);
        rest = &rest[4..];
        if op == 0xc7 {
            self.update(rest)?;
            ack.extend(now.to_le_bytes());
            return Ok(Some((0xc7, ack)));
        }
        ensure!(
            !self.status.is_empty(),
            "movement order before world position"
        );
        let mut flags = word(&self.status);
        let mut value = None;
        let reply = match op {
            0xe2 | 0xe4 | 0xe6 | 0x2da | 0x2dc | 0x2de => {
                ensure!(rest.len() == 4, "invalid speed change");
                value = Some(word(rest));
                u32::from(op) + 1
            }
            0xe8 => {
                flags = (flags & !0xff) | 0x1000;
                0xe9
            }
            0xea => {
                flags &= !0x1000;
                0xeb
            }
            0xde | 0xdf | 0xf2..=0xf5 => {
                let (bit, reply) = match op {
                    0xde | 0xdf => (0x10000000, 0x2d0),
                    0xf2 | 0xf3 => (0x20000000, 0x2cf),
                    _ => (0x40000000, 0xf6),
                };
                let enabled = op & 1 == 0;
                if enabled {
                    flags |= bit
                } else {
                    flags &= !bit
                }
                value = Some(if enabled { 1.0f32.to_bits() } else { 0 });
                reply
            }
            0xef => {
                ensure!(rest.len() == 16, "invalid knockback");
                let offset = fall_offset(flags);
                self.status[offset..offset + 4].fill(0);
                let start = offset + 4;
                let end = start + if flags & 0x2000 != 0 { 16 } else { 0 };
                self.status
                    .splice(start..end, rest[12..].iter().chain(&rest[..12]).copied());
                flags |= 0x2000;
                0xf0
            }
            _ => unreachable!(),
        };
        self.status[..4].copy_from_slice(&flags.to_le_bytes());
        self.status[4..8].copy_from_slice(&now.to_le_bytes());
        ack.extend(&self.status);
        if let Some(bits) = value {
            ack.extend(bits.to_le_bytes())
        }
        Ok(Some((reply, ack)))
    }
}
