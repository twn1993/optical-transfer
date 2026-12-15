//! Fixed grid geometry for protocol v2.
//!
//! The outer ring (1 cell wide) is always black. The inner `Iw x Ih` cells
//! carry the packed frame bits in row-major order. The first 768 cells are
//! the triple-repeated 32-byte header; the remaining cells are payload bits.
//! `capacity = floor((Iw*Ih - 768) / 8)`.

pub const HEADER_LEN: usize = 32;
pub const HEADER_BITS: usize = HEADER_LEN * 8; // 256
pub const HEADER_CELLS: usize = HEADER_BITS * 3; // 768

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grid {
    Coarse,
    Medium,
    Fine,
}

impl Grid {
    pub const ALL: [Grid; 3] = [Grid::Coarse, Grid::Medium, Grid::Fine];

    pub fn name(self) -> &'static str {
        match self {
            Grid::Coarse => "coarse",
            Grid::Medium => "medium",
            Grid::Fine => "fine",
        }
    }

    pub fn parse(s: &str) -> Option<Grid> {
        match s {
            "coarse" => Some(Grid::Coarse),
            "medium" => Some(Grid::Medium),
            "fine" => Some(Grid::Fine),
            _ => None,
        }
    }

    pub fn cols(self) -> usize {
        match self {
            Grid::Coarse => 472,
            Grid::Medium => 629,
            Grid::Fine => 944,
        }
    }

    pub fn rows(self) -> usize {
        match self {
            Grid::Coarse => 262,
            Grid::Medium => 349,
            Grid::Fine => 524,
        }
    }

    pub fn inner_w(self) -> usize {
        self.cols() - 2
    }

    pub fn inner_h(self) -> usize {
        self.rows() - 2
    }

    pub fn inner_cells(self) -> usize {
        self.inner_w() * self.inner_h()
    }

    /// Payload capacity in bytes: `floor((Iw*Ih - 768) / 8)`.
    pub fn capacity(self) -> usize {
        (self.inner_cells() - HEADER_CELLS) / 8
    }

    /// Packed frame bytes: `ceil(Iw*Ih / 8)`.
    pub fn packed_bytes(self) -> usize {
        self.inner_cells().div_ceil(8)
    }

    /// Default integer PNG scale (for 1080p): coarse 4, medium 3, fine 2.
    pub fn default_png_scale(self) -> u32 {
        match self {
            Grid::Coarse => 4,
            Grid::Medium => 3,
            Grid::Fine => 2,
        }
    }
}
