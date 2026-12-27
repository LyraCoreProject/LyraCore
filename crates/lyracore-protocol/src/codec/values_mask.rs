// Only leading VALUES blocks are decoded; CREATE and MOVEMENT payloads cannot be skipped.

#[derive(Debug, Clone, PartialEq)]
pub struct ValuesUpdate {
    pub guid: u64,
    pub fields: Vec<(u16, u32)>,
}

pub fn parse_values_updates(body: &[u8]) -> Vec<ValuesUpdate> {
    let mut out = Vec::new();
    let mut r = Reader { b: body, i: 0 };
    let Some(count) = r.u32() else { return out };
    if r.u8().is_none() {
        return out;
    }
    for _ in 0..count {
        match r.u8() {
            Some(0) => {}
            _ => break,
        }
        let Some(guid) = r.packed_guid() else { break };
        let Some(n_blocks) = r.u8() else { break };
        let mut mask = Vec::with_capacity(n_blocks as usize);
        for _ in 0..n_blocks {
            match r.u32() {
                Some(w) => mask.push(w),
                None => return out,
            }
        }
        let mut fields = Vec::new();
        for (block_i, &word) in mask.iter().enumerate() {
            for bit in 0..32u16 {
                if word & (1 << bit) != 0 {
                    let Some(v) = r.u32() else { return out };
                    fields.push((block_i as u16 * 32 + bit, v));
                }
            }
        }
        out.push(ValuesUpdate { guid, fields });
    }
    out
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.i)?;
        self.i += 1;
        Some(v)
    }
    fn u32(&mut self) -> Option<u32> {
        let s = self.b.get(self.i..self.i + 4)?;
        self.i += 4;
        Some(u32::from_le_bytes(s.try_into().unwrap()))
    }
    fn packed_guid(&mut self) -> Option<u64> {
        let mask = self.u8()?;
        let mut guid = 0u64;
        for byte_i in 0..8 {
            if mask & (1 << byte_i) != 0 {
                guid |= (self.u8()? as u64) << (8 * byte_i);
            }
        }
        Some(guid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_or_foreign_blocks_never_panic() {
        // One block, no transport, VALUES, packed guid 9, one mask word: UNIT_HEALTH (22) is 41.
        let mut body = [1, 0, 0, 0, 0, 0, 1, 9, 1, 0, 0, 0x40, 0, 41, 0, 0, 0];
        assert_eq!(parse_values_updates(&body)[0].fields, [(22, 41)]);
        for cut in 0..body.len() {
            assert!(parse_values_updates(&body[..cut]).is_empty(), "{cut} bytes");
        }
        body[5] = 2;
        assert!(parse_values_updates(&body).is_empty());
    }
}
