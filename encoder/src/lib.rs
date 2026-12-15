//! Optical Transfer Grid (protocol v2) encoder library.
//!
//! Modules:
//! - [`geometry`]: fixed grid geometry (`coarse` / `medium` / `fine`)
//! - [`crc32c`]: Castagnoli CRC32C
//! - [`frame`]: 32-byte header, triple-repeated header cells, packed frame bits
//! - [`manifest`]: MANIFEST payload encoding/decoding
//! - [`sequence`]: frame sequence ordering (MANIFEST / DATA / PARITY)
//! - [`encode`]: file -> grid-data.js + viewer.html (+ optional PNG frames)
//! - [`viewer`]: static offline viewer HTML

pub mod crc32c;
pub mod encode;
pub mod frame;
pub mod geometry;
pub mod manifest;
pub mod sequence;
pub mod viewer;
