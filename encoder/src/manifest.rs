//! MANIFEST payload (type=0) encoding and decoding.
//!
//! Layout:
//! - 0..8   file_size u64 BE
//! - 8..12  data_frames u32 BE
//! - 12..16 capacity u32 BE
//! - 16..48 sha256 (32 bytes)
//! - 48..50 name_len u16 BE (<= 127)
//! - 50..   name UTF-8

use crate::frame::{MANIFEST_MAX_PAYLOAD, MANIFEST_MIN_PAYLOAD};

pub const MAX_NAME_BYTES: usize = 127;
pub const MANIFEST_FIXED_LEN: usize = 50;

/// Truncate a file name to at most 127 UTF-8 bytes without splitting a code
/// point.
pub fn truncate_name(name: &str) -> String {
    if name.len() <= MAX_NAME_BYTES {
        return name.to_string();
    }
    let mut out = String::with_capacity(MAX_NAME_BYTES);
    for c in name.chars() {
        if out.len() + c.len_utf8() > MAX_NAME_BYTES {
            break;
        }
        out.push(c);
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub file_size: u64,
    pub data_frames: u32,
    pub capacity: u32,
    pub sha256: [u8; 32],
    pub name: String,
}

impl Manifest {
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        if self.name.len() > MAX_NAME_BYTES {
            return Err(format!(
                "manifest name is {} bytes, max {}",
                self.name.len(),
                MAX_NAME_BYTES
            ));
        }
        let mut p = Vec::with_capacity(MANIFEST_FIXED_LEN + self.name.len());
        p.extend_from_slice(&self.file_size.to_be_bytes());
        p.extend_from_slice(&self.data_frames.to_be_bytes());
        p.extend_from_slice(&self.capacity.to_be_bytes());
        p.extend_from_slice(&self.sha256);
        p.extend_from_slice(&(self.name.len() as u16).to_be_bytes());
        p.extend_from_slice(self.name.as_bytes());
        debug_assert_eq!(p.len(), MANIFEST_FIXED_LEN + self.name.len());
        if p.len() < MANIFEST_MIN_PAYLOAD || p.len() > MANIFEST_MAX_PAYLOAD {
            return Err(format!("invalid manifest payload length {}", p.len()));
        }
        Ok(p)
    }

    pub fn decode(payload: &[u8]) -> Result<Manifest, String> {
        if payload.len() < MANIFEST_FIXED_LEN {
            return Err(format!(
                "manifest payload too short: {} < {}",
                payload.len(),
                MANIFEST_FIXED_LEN
            ));
        }
        if payload.len() > MANIFEST_MAX_PAYLOAD {
            return Err(format!(
                "manifest payload too long: {} > {}",
                payload.len(),
                MANIFEST_MAX_PAYLOAD
            ));
        }
        let file_size = u64::from_be_bytes(payload[0..8].try_into().unwrap());
        let data_frames = u32::from_be_bytes(payload[8..12].try_into().unwrap());
        let capacity = u32::from_be_bytes(payload[12..16].try_into().unwrap());
        let mut sha256 = [0u8; 32];
        sha256.copy_from_slice(&payload[16..48]);
        let name_len = u16::from_be_bytes(payload[48..50].try_into().unwrap()) as usize;
        if name_len > MAX_NAME_BYTES {
            return Err(format!(
                "manifest name_len {name_len} exceeds {MAX_NAME_BYTES}"
            ));
        }
        if MANIFEST_FIXED_LEN + name_len != payload.len() {
            return Err(format!(
                "manifest name_len {} does not match payload length {}",
                name_len,
                payload.len()
            ));
        }
        let name = std::str::from_utf8(&payload[MANIFEST_FIXED_LEN..])
            .map_err(|_| "manifest name is not valid UTF-8".to_string())?
            .to_string();
        Ok(Manifest {
            file_size,
            data_frames,
            capacity,
            sha256,
            name,
        })
    }
}
