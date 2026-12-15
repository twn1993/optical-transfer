//! Frame header, triple-repeated header cells, payload bit layout and parity.

use crate::crc32c::crc32c_chunks;
use crate::geometry::{Grid, HEADER_CELLS, HEADER_LEN};

pub const MAGIC: [u8; 2] = [0x4F, 0x47]; // "OG"
pub const VERSION: u8 = 2;

pub const TYPE_MANIFEST: u8 = 0;
pub const TYPE_DATA: u8 = 1;
pub const TYPE_PARITY: u8 = 2;

pub const MANIFEST_MIN_PAYLOAD: usize = 50;
pub const MANIFEST_MAX_PAYLOAD: usize = 177;

pub const HEADER_BYTES: usize = HEADER_LEN;
pub const HEADER_BIT_COUNT: usize = HEADER_BYTES * 8; // 256

/// 32-byte frame header fields (big-endian on the wire).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub frame_type: u8,
    pub transfer_id: u32,
    pub frame_index: u32,
    pub total_frames: u32,
    pub payload_len: u32,
    pub extra1: u32,
    pub extra2: u32,
}

impl Header {
    /// Encode the 28 defined bytes; bytes 28..32 (crc32c) are left zero.
    pub fn encode_28(&self) -> [u8; HEADER_BYTES] {
        let mut b = [0u8; HEADER_BYTES];
        b[0..2].copy_from_slice(&MAGIC);
        b[2] = VERSION;
        b[3] = self.frame_type;
        b[4..8].copy_from_slice(&self.transfer_id.to_be_bytes());
        b[8..12].copy_from_slice(&self.frame_index.to_be_bytes());
        b[12..16].copy_from_slice(&self.total_frames.to_be_bytes());
        b[16..20].copy_from_slice(&self.payload_len.to_be_bytes());
        b[20..24].copy_from_slice(&self.extra1.to_be_bytes());
        b[24..28].copy_from_slice(&self.extra2.to_be_bytes());
        b
    }

    /// Encode all 32 header bytes with CRC32C over bytes 0..27 + payload.
    pub fn bytes_with_crc(&self, payload: &[u8]) -> [u8; HEADER_BYTES] {
        let mut b = self.encode_28();
        let crc = crc32c_chunks(&[&b[..28], payload]);
        b[28..32].copy_from_slice(&crc.to_be_bytes());
        b
    }
}

/// Insert a bit into a packed bit buffer (MSB->LSB per byte).
#[inline]
pub fn set_cell_bit(packed: &mut [u8], cell: usize, bit: u8) {
    let byte = &mut packed[cell >> 3];
    let mask = 1u8 << (7 - (cell & 7));
    if bit != 0 {
        *byte |= mask;
    } else {
        *byte &= !mask;
    }
}

/// Read a cell bit from a packed bit buffer (MSB->LSB per byte).
#[inline]
pub fn get_cell_bit(packed: &[u8], cell: usize) -> u8 {
    match packed.get(cell >> 3) {
        Some(&b) => (b >> (7 - (cell & 7))) & 1,
        None => 0,
    }
}

/// Build the packed internal-cell bits for one frame.
///
/// Layout:
/// - Header bit `hb` (0..255) occupies cells `3*hb, 3*hb+1, 3*hb+2`.
/// - Payload bit `pb = p*8 + (7-j)` occupies cell `768 + pb`.
/// - Remaining cells are zero.
pub fn build_packed_frame(grid: Grid, header: &Header, payload: &[u8]) -> Result<Vec<u8>, String> {
    let capacity = grid.capacity();
    if payload.len() > capacity {
        return Err(format!(
            "payload_len {} exceeds capacity {} for grid {}",
            payload.len(),
            capacity,
            grid.name()
        ));
    }
    if header.payload_len as usize != payload.len() {
        return Err(format!(
            "header payload_len {} does not match payload length {}",
            header.payload_len,
            payload.len()
        ));
    }
    if !matches!(header.frame_type, TYPE_MANIFEST | TYPE_DATA | TYPE_PARITY) {
        return Err(format!("invalid frame type {}", header.frame_type));
    }

    let mut packed = vec![0u8; grid.packed_bytes()];
    let hb = header.bytes_with_crc(payload);

    for bit_index in 0..HEADER_BIT_COUNT {
        let bit = (hb[bit_index >> 3] >> (7 - (bit_index & 7))) & 1;
        let base = bit_index * 3;
        set_cell_bit(&mut packed, base, bit);
        set_cell_bit(&mut packed, base + 1, bit);
        set_cell_bit(&mut packed, base + 2, bit);
    }

    // The header occupies exactly cells 0..HEADER_CELLS (768 cells = 96
    // bytes), and the payload bit order (MSB-first per byte) matches the
    // packed byte layout, so payload bytes can be copied directly.
    let payload_start = HEADER_CELLS / 8;
    packed[payload_start..payload_start + payload.len()].copy_from_slice(payload);
    Ok(packed)
}

/// A decoded frame (header + payload) after majority vote and CRC check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedFrame {
    pub header: Header,
    pub payload: Vec<u8>,
}

/// Recover the 32 header bytes by majority vote over each group of 3 cells.
pub fn decode_header_bytes(grid: Grid, packed: &[u8]) -> Result<[u8; HEADER_BYTES], String> {
    let needed = grid.packed_bytes();
    if packed.len() < needed {
        return Err(format!(
            "packed frame too short: {} bytes, need {} for grid {}",
            packed.len(),
            needed,
            grid.name()
        ));
    }
    let mut out = [0u8; HEADER_BYTES];
    for bit_index in 0..HEADER_BIT_COUNT {
        let base = bit_index * 3;
        let ones = get_cell_bit(packed, base)
            + get_cell_bit(packed, base + 1)
            + get_cell_bit(packed, base + 2);
        if ones >= 2 {
            out[bit_index >> 3] |= 1 << (7 - (bit_index & 7));
        }
    }
    Ok(out)
}

fn be_u32(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Decode one packed frame: majority header, field validation, payload
/// extraction, CRC32C check and per-type protocol constraints.
pub fn decode_packed_frame(grid: Grid, packed: &[u8]) -> Result<DecodedFrame, String> {
    let capacity = grid.capacity();
    let inner = grid.inner_cells();
    let hb = decode_header_bytes(grid, packed)?;

    if hb[0..2] != MAGIC {
        return Err(format!("bad magic {:02X} {:02X}", hb[0], hb[1]));
    }
    if hb[2] != VERSION {
        return Err(format!("unsupported version {}", hb[2]));
    }
    let frame_type = hb[3];
    if !matches!(frame_type, TYPE_MANIFEST | TYPE_DATA | TYPE_PARITY) {
        return Err(format!("invalid frame type {frame_type}"));
    }
    let header = Header {
        frame_type,
        transfer_id: be_u32(&hb, 4),
        frame_index: be_u32(&hb, 8),
        total_frames: be_u32(&hb, 12),
        payload_len: be_u32(&hb, 16),
        extra1: be_u32(&hb, 20),
        extra2: be_u32(&hb, 24),
    };
    let crc_expected = be_u32(&hb, 28);
    let payload_len = header.payload_len as usize;
    if payload_len > capacity {
        return Err(format!(
            "payload_len {} exceeds capacity {}",
            payload_len, capacity
        ));
    }
    if HEADER_CELLS + payload_len * 8 > inner {
        return Err("payload does not fit in inner cells".to_string());
    }

    let mut payload = vec![0u8; payload_len];
    for (p, slot) in payload.iter_mut().enumerate() {
        let mut byte = 0u8;
        for j in 0..8 {
            let cell = HEADER_CELLS + p * 8 + j;
            byte |= get_cell_bit(packed, cell) << (7 - j);
        }
        *slot = byte;
    }

    let crc_actual = crc32c_chunks(&[&hb[..28], &payload]);
    if crc_actual != crc_expected {
        return Err(format!(
            "crc32c mismatch: header 0x{crc_expected:08X}, computed 0x{crc_actual:08X}"
        ));
    }

    validate_constraints(grid, &header, &payload)?;

    Ok(DecodedFrame { header, payload })
}

/// Protocol constraints from section 3.
fn validate_constraints(grid: Grid, header: &Header, payload: &[u8]) -> Result<(), String> {
    let capacity = grid.capacity();
    match header.frame_type {
        TYPE_MANIFEST => {
            if header.frame_index != 0 {
                return Err("MANIFEST frame_index must be 0".to_string());
            }
            if payload.len() < MANIFEST_MIN_PAYLOAD || payload.len() > MANIFEST_MAX_PAYLOAD {
                return Err(format!(
                    "MANIFEST payload_len {} outside [50,177]",
                    payload.len()
                ));
            }
            let data_frames = be_u32(payload, 8);
            if data_frames != header.total_frames {
                return Err(format!(
                    "MANIFEST data_frames {} != header total_frames {}",
                    data_frames, header.total_frames
                ));
            }
        }
        TYPE_DATA => {
            if header.frame_index >= header.total_frames {
                return Err(format!(
                    "DATA frame_index {} >= total_frames {}",
                    header.frame_index, header.total_frames
                ));
            }
            if header.frame_index < header.total_frames - 1 {
                if payload.len() != capacity {
                    return Err(format!(
                        "non-final DATA payload_len {} != capacity {}",
                        payload.len(),
                        capacity
                    ));
                }
            } else if payload.is_empty() {
                return Err("final DATA payload_len must be >= 1".to_string());
            }
        }
        TYPE_PARITY => {
            if payload.len() != capacity {
                return Err(format!(
                    "PARITY payload_len {} != capacity {}",
                    payload.len(),
                    capacity
                ));
            }
            if header.extra2 < 1 {
                return Err("PARITY extra2 (group count) must be >= 1".to_string());
            }
            let end = header
                .extra1
                .checked_add(header.extra2)
                .ok_or_else(|| "PARITY extra1 + extra2 overflow".to_string())?;
            if end > header.total_frames {
                return Err(format!(
                    "PARITY extra1+extra2 {} > total_frames {}",
                    end, header.total_frames
                ));
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

/// XOR `payload` into `acc` (bytes past `payload.len()` are unaffected, i.e.
/// a short frame contributes zeros).
pub fn xor_into(acc: &mut [u8], payload: &[u8]) {
    for (a, &b) in acc.iter_mut().zip(payload.iter()) {
        *a ^= b;
    }
}

/// Compute the PARITY payload over one group of DATA payloads.
/// Short frames contribute zeros beyond their length; result length = capacity.
pub fn compute_parity(capacity: usize, frames: &[&[u8]]) -> Result<Vec<u8>, String> {
    let mut out = vec![0u8; capacity];
    for (i, frame) in frames.iter().enumerate() {
        if frame.len() > capacity {
            return Err(format!(
                "frame {i} length {} exceeds capacity {}",
                frame.len(),
                capacity
            ));
        }
        xor_into(&mut out, frame);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;

    /// Original bit-by-bit payload writer kept as the layout reference.
    fn reference_build_packed_frame(grid: Grid, header: &Header, payload: &[u8]) -> Vec<u8> {
        assert!(payload.len() <= grid.capacity());
        let mut packed = vec![0u8; grid.packed_bytes()];
        let hb = header.bytes_with_crc(payload);
        for bit_index in 0..HEADER_BIT_COUNT {
            let bit = (hb[bit_index >> 3] >> (7 - (bit_index & 7))) & 1;
            let base = bit_index * 3;
            set_cell_bit(&mut packed, base, bit);
            set_cell_bit(&mut packed, base + 1, bit);
            set_cell_bit(&mut packed, base + 2, bit);
        }
        for (p, &byte) in payload.iter().enumerate() {
            for j in 0..8 {
                let bit = (byte >> (7 - j)) & 1;
                if bit != 0 {
                    set_cell_bit(&mut packed, HEADER_CELLS + p * 8 + j, 1);
                }
            }
        }
        packed
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| ((i * 37 + 11) ^ (i >> 3)) as u8).collect()
    }

    fn header(frame_type: u8, payload_len: usize) -> Header {
        Header {
            frame_type,
            transfer_id: 0x1234_5678,
            frame_index: 0,
            total_frames: 1,
            payload_len: payload_len as u32,
            extra1: 0,
            extra2: 0,
        }
    }

    #[test]
    fn byte_copy_matches_reference_bit_layout() {
        for grid in Grid::ALL {
            let cap = grid.capacity();
            let lengths = [0usize, 1, 7, 32, cap - 1, cap];
            for len in lengths {
                let payload = pattern(len);
                let hdr = header(TYPE_DATA, len);
                let got = build_packed_frame(grid, &hdr, &payload).unwrap();
                let want = reference_build_packed_frame(grid, &hdr, &payload);
                assert_eq!(got, want, "grid {} len {len}", grid.name());

                // Payload bytes are copied verbatim at cell 768 / byte 96.
                let start = HEADER_CELLS / 8;
                assert_eq!(start, 96);
                assert_eq!(&got[start..start + len], &payload[..]);
                assert!(got[start + len..].iter().all(|&b| b == 0));
            }
        }
    }

    #[test]
    fn roundtrip_data_manifest_and_parity() {
        for grid in Grid::ALL {
            let cap = grid.capacity();

            // DATA: full non-final capacity payload.
            let mut data_hdr = header(TYPE_DATA, cap);
            data_hdr.total_frames = 2;
            data_hdr.frame_index = 0;
            let data = pattern(cap);
            let packed = build_packed_frame(grid, &data_hdr, &data).unwrap();
            let decoded = decode_packed_frame(grid, &packed).unwrap();
            assert_eq!(decoded.header, data_hdr);
            assert_eq!(decoded.payload, data);

            // DATA: short final payload.
            let short = pattern(13);
            let mut short_hdr = header(TYPE_DATA, short.len());
            short_hdr.total_frames = 2;
            short_hdr.frame_index = 1;
            let packed = build_packed_frame(grid, &short_hdr, &short).unwrap();
            let decoded = decode_packed_frame(grid, &packed).unwrap();
            assert_eq!(decoded.header, short_hdr);
            assert_eq!(decoded.payload, short);

            // MANIFEST: uses a valid manifest payload.
            let manifest = Manifest {
                file_size: 12345,
                data_frames: 1,
                capacity: cap as u32,
                sha256: [0x5A; 32],
                name: "sample.bin".to_string(),
            };
            let manifest_payload = manifest.encode().unwrap();
            let mut manifest_hdr = header(TYPE_MANIFEST, manifest_payload.len());
            manifest_hdr.total_frames = 1;
            let packed = build_packed_frame(grid, &manifest_hdr, &manifest_payload).unwrap();
            let decoded = decode_packed_frame(grid, &packed).unwrap();
            assert_eq!(decoded.header, manifest_hdr);
            assert_eq!(decoded.payload, manifest_payload);

            // PARITY: full capacity payload with group extras.
            let parity = pattern(cap);
            let mut parity_hdr = header(TYPE_PARITY, cap);
            parity_hdr.total_frames = 1;
            parity_hdr.extra1 = 0;
            parity_hdr.extra2 = 1;
            let packed = build_packed_frame(grid, &parity_hdr, &parity).unwrap();
            let decoded = decode_packed_frame(grid, &packed).unwrap();
            assert_eq!(decoded.header, parity_hdr);
            assert_eq!(decoded.payload, parity);
        }
    }

    #[test]
    fn corrupt_payload_is_rejected_by_crc() {
        let grid = Grid::Coarse;
        let payload = pattern(64);
        let hdr = header(TYPE_DATA, payload.len());
        let mut packed = build_packed_frame(grid, &hdr, &payload).unwrap();
        let start = HEADER_CELLS / 8;
        packed[start] ^= 0x01;
        let err = decode_packed_frame(grid, &packed).unwrap_err();
        assert!(err.contains("crc32c mismatch"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_invalid_payload_lengths_and_type() {
        let grid = Grid::Coarse;
        let cap = grid.capacity();
        let oversized = pattern(cap + 1);
        let hdr = header(TYPE_DATA, cap + 1);
        assert!(build_packed_frame(grid, &hdr, &oversized).is_err());

        let payload = pattern(8);
        let mut hdr = header(TYPE_DATA, 7);
        assert!(build_packed_frame(grid, &hdr, &payload).is_err());
        hdr.payload_len = 8;
        hdr.frame_type = 9;
        assert!(build_packed_frame(grid, &hdr, &payload).is_err());
    }

    #[test]
    fn capacity_fits_packed_buffer_for_all_grids() {
        for grid in Grid::ALL {
            let start = HEADER_CELLS / 8;
            assert!(start + grid.capacity() <= grid.packed_bytes());
            assert_eq!(grid.capacity(), (grid.inner_cells() - HEADER_CELLS) / 8);
        }
    }
}
