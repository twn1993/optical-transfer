//! CRC32C (Castagnoli, reflected polynomial 0x82F63B78).
//!
//! Init 0xFFFFFFFF, final XOR 0xFFFFFFFF.
//! Check vector: `"123456789" -> 0xE3069283`, `"" -> 0`.

const POLY: u32 = 0x82F6_3B78;

const fn make_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut j = 0;
        while j < 8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ POLY;
            } else {
                crc >>= 1;
            }
            j += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

static TABLE: [u32; 256] = make_table();

/// Feed `data` into an in-progress CRC32C register (pre-conditioned with
/// `0xFFFFFFFF`, without the final XOR).
pub fn crc32c_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        let idx = ((crc ^ b as u32) & 0xFF) as usize;
        crc = TABLE[idx] ^ (crc >> 8);
    }
    crc
}

/// CRC32C over one or more chunks as if concatenated.
pub fn crc32c_chunks(chunks: &[&[u8]]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for chunk in chunks {
        crc = crc32c_update(crc, chunk);
    }
    crc ^ 0xFFFF_FFFF
}

/// CRC32C of a byte slice.
pub fn crc32c(data: &[u8]) -> u32 {
    crc32c_chunks(&[data])
}
