//! Joins neighbouring object updates and deflates them; docs/benilla-compatibility.md has the rules.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashSet;
use std::io::Write;

use flate2::{write::ZlibEncoder, Compression};

const SMSG_UPDATE_OBJECT: u16 = 0x00a9;
const SMSG_COMPRESSED_UPDATE_OBJECT: u16 = 0x01f6;
const VALUES: u8 = 0;
const CREATE_OBJECT: u8 = 2;
const CREATE_OBJECT2: u8 = 3;
const FRAME_HEADER_BYTES: usize = 4;
// u32 block count, u8 transport flag.
const UPDATE_HEADER_BYTES: usize = 5;
// Deflate takes some 15 us for a smaller run and saves some 300 bytes.
pub(super) const MIN_COMPRESSED_BYTES: usize = 1024;
const LEVEL: Compression = Compression::new(3);
const MAX_JOINED_BYTES: usize = 16 * 1024;

thread_local! {
    // A new encoder takes some 300 KB, which costs more than the compression of a packet.
    static ENCODER: RefCell<ZlibEncoder<Vec<u8>>> =
        RefCell::new(ZlibEncoder::new(Vec::new(), LEVEL));
}

pub(super) type Frame<'a> = (u16, Cow<'a, [u8]>);

/// Returns the frames to send for `packets`, with the same object blocks in the same order.
pub(super) fn compress<'a>(packets: &[(u16, &'a [u8])]) -> Vec<Frame<'a>> {
    let mut frames = Vec::with_capacity(packets.len());
    let mut run = Run::default();
    for &(opcode, body) in packets {
        if opcode != SMSG_UPDATE_OBJECT {
            run.finish(&mut frames);
            frames.push((opcode, Cow::Borrowed(body)));
            continue;
        }
        let object = only_object(body);
        if !run.accepts(object, body) {
            run.finish(&mut frames);
        }
        run.push(object, body);
        if object.is_none() {
            run.finish(&mut frames);
        }
    }
    run.finish(&mut frames);
    frames
}

/// The packed GUID of a lone CREATE or VALUES block. The client reads an out-of-range list only as
/// the first block, so a packet with one, or with several blocks, stays by itself.
fn only_object(body: &[u8]) -> Option<&[u8]> {
    let (&[1, 0, 0, 0, _, VALUES | CREATE_OBJECT | CREATE_OBJECT2], guid) =
        body.split_first_chunk::<6>()?
    else {
        return None;
    };
    guid.get(..1 + guid.first()?.count_ones() as usize)
}

/// Neighbouring object updates that one packet can carry.
#[derive(Default)]
struct Run<'a> {
    bodies: Vec<&'a [u8]>,
    // The client writes every block before it notifies any, so an object appears once.
    objects: HashSet<&'a [u8]>,
    bytes: usize,
}

impl<'a> Run<'a> {
    fn accepts(&self, object: Option<&[u8]>, body: &[u8]) -> bool {
        self.bodies.is_empty()
            || object.is_some_and(|object| !self.objects.contains(object))
                && self.bytes + body.len() <= MAX_JOINED_BYTES
    }

    fn push(&mut self, object: Option<&'a [u8]>, body: &'a [u8]) {
        self.objects.extend(object);
        self.bodies.push(body);
        self.bytes += body.len();
    }

    fn finish(&mut self, frames: &mut Vec<Frame<'a>>) {
        if self.bodies.is_empty() {
            return;
        }
        let run = std::mem::take(self);
        let plain_bytes = run.bytes + FRAME_HEADER_BYTES * run.bodies.len();
        let deflated = (run.bytes >= MIN_COMPRESSED_BYTES)
            .then(|| deflate(&run.bodies))
            .flatten()
            .filter(|body| body.len() + FRAME_HEADER_BYTES < plain_bytes);
        match deflated {
            Some(body) => frames.push((SMSG_COMPRESSED_UPDATE_OBJECT, Cow::Owned(body))),
            None => frames.extend(
                run.bodies
                    .into_iter()
                    .map(|body| (SMSG_UPDATE_OBJECT, Cow::Borrowed(body))),
            ),
        }
    }
}

/// The compressed body: a u32 length of the plain body, then that body as a zlib stream.
fn deflate(bodies: &[&[u8]]) -> Option<Vec<u8>> {
    let mut blocks = 0u32;
    let mut transport = 0;
    let mut plain_bytes = UPDATE_HEADER_BYTES;
    for body in bodies {
        let (&[a, b, c, d, flag], rest) = body.split_first_chunk::<UPDATE_HEADER_BYTES>()?;
        blocks = blocks.checked_add(u32::from_le_bytes([a, b, c, d]))?;
        transport |= flag;
        plain_bytes += rest.len();
    }
    let size = u32::try_from(plain_bytes).ok()?;
    ENCODER.with_borrow_mut(|encoder| {
        encoder.get_mut().extend(size.to_le_bytes());
        encoder.write_all(&blocks.to_le_bytes()).ok()?;
        encoder.write_all(&[transport]).ok()?;
        for body in bodies {
            encoder.write_all(&body[UPDATE_HEADER_BYTES..]).ok()?;
        }
        encoder.reset(Vec::new()).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    const MONSTER_MOVE: u16 = 0x00dd;
    const OUT_OF_RANGE: u8 = 4;

    /// A packet with one CREATE block of about 400 bytes for a two-byte GUID.
    fn create(low: u8, transport: u8) -> Vec<u8> {
        let mut body = vec![1, 0, 0, 0, transport, CREATE_OBJECT, 0b11, low, 1];
        let fields = (0..195).cycle().take(390);
        body.extend(fields.map(|index| if index % 7 == 0 { low } else { index % 5 }));
        body
    }

    fn out_of_range() -> Vec<u8> {
        vec![1, 0, 0, 0, 0, OUT_OF_RANGE, 1, 0, 0, 0, 1, 9]
    }

    fn compressed(packets: &[(u16, Vec<u8>)]) -> Vec<(u16, Vec<u8>)> {
        let packets: Vec<_> = packets.iter().map(|(op, body)| (*op, &body[..])).collect();
        compress(&packets)
            .into_iter()
            .map(|(opcode, body)| (opcode, body.into_owned()))
            .collect()
    }

    fn inflate(body: &[u8]) -> Vec<u8> {
        let mut plain = Vec::new();
        flate2::read::ZlibDecoder::new(&body[4..])
            .read_to_end(&mut plain)
            .unwrap();
        assert_eq!(body[..4], (plain.len() as u32).to_le_bytes());
        plain
    }

    fn opcodes(frames: &[(u16, Vec<u8>)]) -> Vec<u16> {
        frames.iter().map(|(opcode, _)| *opcode).collect()
    }

    fn updates(bodies: &[Vec<u8>]) -> Vec<(u16, Vec<u8>)> {
        bodies
            .iter()
            .map(|body| (SMSG_UPDATE_OBJECT, body.clone()))
            .collect()
    }

    #[test]
    fn neighbours_become_one_compressed_update_with_every_block_in_order() {
        let bodies = [create(1, 0), create(2, 1), create(3, 0)];
        let frames = compressed(&updates(&bodies));
        assert_eq!(opcodes(&frames), [SMSG_COMPRESSED_UPDATE_OBJECT]);
        let mut expected = vec![3, 0, 0, 0, 1];
        for body in &bodies {
            expected.extend(&body[5..]);
        }
        assert_eq!(inflate(&frames[0].1), expected);
        assert!(frames[0].1.len() * 2 < expected.len());
    }

    #[test]
    fn another_opcode_keeps_its_place_and_its_bytes() {
        let motion = (MONSTER_MOVE, vec![7; 2000]);
        let mut packets = updates(&[create(1, 0), create(2, 0), create(3, 0)]);
        packets.push(motion.clone());
        packets.extend(updates(&[create(4, 0), create(5, 0), create(6, 0)]));
        let frames = compressed(&packets);
        assert_eq!(
            opcodes(&frames),
            [
                SMSG_COMPRESSED_UPDATE_OBJECT,
                MONSTER_MOVE,
                SMSG_COMPRESSED_UPDATE_OBJECT
            ]
        );
        assert_eq!(frames[1], motion);
        assert_eq!(inflate(&frames[2].1)[7..9], [4, 1]);
    }

    #[test]
    fn a_small_run_and_an_incompressible_update_stay_plain() {
        let small = updates(&[create(1, 0), create(2, 0)]);
        assert_eq!(compressed(&small), small);
        let mut noise = vec![1, 0, 0, 0, 0, CREATE_OBJECT, 1, 1];
        let mut state = 1u32;
        noise.extend((0..2000).map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        }));
        let noise = updates(&[noise]);
        assert!(compressed(&noise) == noise);
    }

    #[test]
    fn an_object_appears_once_in_a_joined_update() {
        let bodies = [1, 2, 3, 1, 4, 5].map(|low| create(low, 0));
        let frames = compressed(&updates(&bodies));
        let blocks: Vec<_> = frames.iter().map(|(_, body)| inflate(body)[0]).collect();
        assert_eq!(blocks, [3, 3]);
    }

    #[test]
    fn an_out_of_range_list_and_a_batch_stay_alone() {
        let mut batch = create(8, 0);
        batch.extend(&create(9, 0)[5..]);
        batch.extend(&create(10, 0)[5..]);
        batch[0] = 3;
        let mut packets = updates(&[create(1, 0), create(2, 0), create(3, 0)]);
        packets.extend(updates(&[out_of_range(), batch.clone()]));
        packets.extend(updates(&[create(4, 0), create(5, 0), create(6, 0)]));
        let frames = compressed(&packets);
        assert_eq!(
            opcodes(&frames),
            [
                SMSG_COMPRESSED_UPDATE_OBJECT,
                SMSG_UPDATE_OBJECT,
                SMSG_COMPRESSED_UPDATE_OBJECT,
                SMSG_COMPRESSED_UPDATE_OBJECT
            ]
        );
        assert_eq!(frames[1].1, out_of_range());
        assert_eq!(inflate(&frames[2].1), batch);
    }

    #[test]
    fn a_joined_update_stays_below_its_bound() {
        let bodies: Vec<_> = (0..=255).map(|low| create(low, 0)).collect();
        let frames = compressed(&updates(&bodies));
        let plain: Vec<_> = frames.iter().map(|(_, body)| inflate(body)).collect();
        assert!(plain.len() > 1);
        assert!(plain.iter().all(|body| body.len() <= MAX_JOINED_BYTES));
        let joined: Vec<u8> = plain.iter().flat_map(|body| body[5..].to_vec()).collect();
        let expected: Vec<u8> = bodies.iter().flat_map(|body| body[5..].to_vec()).collect();
        assert_eq!(joined, expected);
    }
}
