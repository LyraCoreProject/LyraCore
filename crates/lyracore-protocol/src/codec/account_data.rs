//! Account data: the macros, key bindings and settings a 1.12 client saves on the server.

use std::io::Read;

use flate2::read::ZlibEncoder;
use flate2::{Compression, Decompress, FlushDecompress};
use md5::{Digest, Md5};

pub const ACCOUNT_DATA_TYPES: u8 = 8;
/// vmangos refuses a larger decompressed section.
const MAX_ACCOUNT_DATA_LEN: usize = 0xFFFF;
pub const SMSG_UPDATE_ACCOUNT_DATA_OPCODE: u16 = 0x020C;

/// vmangos `NewAccountData::GLOBAL_CACHE_MASK`: the global settings, bindings and macros belong to
/// the Account, every other section to one Character.
pub fn is_account_wide(data_type: u8) -> bool {
    matches!(data_type, 0 | 2 | 4)
}

/// CMSG_UPDATE_ACCOUNT_DATA: the section and its text, empty to erase it. None where vmangos
/// `HandleUpdateAccountData` ignores the request.
pub fn parse_update_account_data(body: &[u8]) -> Option<(u8, Vec<u8>)> {
    let (data_type, rest) = body.split_first_chunk::<4>()?;
    let (size, compressed) = rest.split_first_chunk::<4>()?;
    let data_type = u8::try_from(u32::from_le_bytes(*data_type))
        .ok()
        .filter(|data_type| *data_type < ACCOUNT_DATA_TYPES)?;
    let size = u32::from_le_bytes(*size) as usize;
    if size == 0 {
        return Some((data_type, Vec::new()));
    }
    if size > MAX_ACCOUNT_DATA_LEN {
        return None;
    }
    // A client may leave out the Adler-32 checksum, so the stream need not end.
    // One byte over, so that a stream longer than it says does not pass.
    let mut data = Vec::with_capacity(size + 1);
    Decompress::new(true)
        .decompress_vec(compressed, &mut data, FlushDecompress::Sync)
        .ok()?;
    (data.len() == size).then_some((data_type, data))
}

/// SMSG_UPDATE_ACCOUNT_DATA, the answer to CMSG_REQUEST_ACCOUNT_DATA; None for an unknown section.
pub fn build_account_data(data_type: u32, data: &[u8]) -> Option<(u16, Vec<u8>)> {
    if data_type >= u32::from(ACCOUNT_DATA_TYPES) {
        return None;
    }
    let mut body = data_type.to_le_bytes().to_vec();
    body.extend_from_slice(&(data.len() as u32).to_le_bytes());
    if !data.is_empty() {
        ZlibEncoder::new(data, Compression::default())
            .read_to_end(&mut body)
            .ok()?;
    }
    Some((SMSG_UPDATE_ACCOUNT_DATA_OPCODE, body))
}

/// SMSG_ACCOUNT_DATA_TIMES: the MD5 of each section, all zeros for an empty one. The client asks
/// for a section whose digest differs from its own copy.
pub fn account_data_digests(section: impl Fn(u8) -> Vec<u8>) -> [u32; 32] {
    let mut words = [0; 32];
    for (data_type, digest) in (0..ACCOUNT_DATA_TYPES).zip(words.chunks_exact_mut(4)) {
        let data = section(data_type);
        if data.is_empty() {
            continue;
        }
        for (word, bytes) in digest.iter_mut().zip(Md5::digest(&data).chunks_exact(4)) {
            *word = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(data_type: u32, size: u32, compressed: &[u8]) -> Vec<u8> {
        [
            &data_type.to_le_bytes()[..],
            &size.to_le_bytes(),
            compressed,
        ]
        .concat()
    }

    #[test]
    fn a_saved_section_reads_back_as_it_was_sent() {
        let text = b"SET autoLootDefault \"1\"\n";
        let (opcode, reply) = build_account_data(1, text).unwrap();
        assert_eq!(opcode, 0x020C);
        assert_eq!(parse_update_account_data(&reply), Some((1, text.to_vec())));
        // Without its Adler-32 checksum the section still reads.
        assert_eq!(
            parse_update_account_data(&reply[..reply.len() - 4]),
            Some((1, text.to_vec()))
        );
    }

    #[test]
    fn an_empty_section_erases_and_a_bad_request_is_ignored() {
        assert_eq!(
            parse_update_account_data(&update(1, 0, &[])),
            Some((1, Vec::new()))
        );
        assert_eq!(parse_update_account_data(&update(8, 0, &[])), None);
        assert_eq!(parse_update_account_data(&update(1, 0x1_0000, &[])), None);
        assert_eq!(parse_update_account_data(&update(1, 4, &[1, 2, 3])), None);
    }

    #[test]
    fn only_a_stored_section_has_a_digest() {
        let digests = account_data_digests(|data_type| {
            if data_type == 1 {
                b"abc".to_vec()
            } else {
                Vec::new()
            }
        });
        // MD5("abc") = 90015098 3cd24fb0 d6963f7d 28e17f72.
        assert_eq!(
            &digests[4..8],
            &[0x9850_0190, 0xb04f_d23c, 0x7d3f_96d6, 0x727f_e128]
        );
        assert_eq!(digests.iter().filter(|word| **word != 0).count(), 4);
    }
}
