//! Frame sequence ordering (section 4).
//!
//! - MANIFEST is inserted before every DATA frame whose index is a multiple of
//!   `manifest_every` (including 0), and for an empty file the sequence is just
//!   `[MANIFEST]`.
//! - With parity enabled (`G >= 1`), a PARITY frame is inserted at the end of
//!   each parity group (group g covers `first = g*G`, `count = min(G, N-first)`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    Manifest,
    Data(u32),
    Parity { group: u32, first: u32, count: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameCounts {
    pub data_frames: u32,
    pub manifests: u32,
    pub parity_frames: u32,
    pub total_frames: u32,
}

/// Count frames without materializing the full sequence.
pub fn frame_counts(
    data_frames: u32,
    manifest_every: u32,
    parity_group: u32,
) -> Result<FrameCounts, String> {
    if manifest_every == 0 {
        return Err("manifest_every must be >= 1".to_string());
    }
    let n = data_frames as u64;
    let manifests = if data_frames == 0 {
        1u64
    } else {
        (n + manifest_every as u64 - 1) / manifest_every as u64
    };
    let parity_frames = if parity_group > 0 && data_frames > 0 {
        (n + parity_group as u64 - 1) / parity_group as u64
    } else {
        0
    };
    let total = n + manifests + parity_frames;
    if total > u32::MAX as u64 {
        return Err(format!("total frame count {total} exceeds u32"));
    }
    Ok(FrameCounts {
        data_frames,
        manifests: manifests as u32,
        parity_frames: parity_frames as u32,
        total_frames: total as u32,
    })
}

/// Build the ordered frame sequence for one playback loop.
pub fn build_sequence(data_frames: u32, manifest_every: u32, parity_group: u32) -> Vec<FrameKind> {
    let mut seq = Vec::new();
    if data_frames == 0 {
        seq.push(FrameKind::Manifest);
        return seq;
    }
    debug_assert!(manifest_every >= 1);
    for i in 0..data_frames {
        if i % manifest_every == 0 {
            seq.push(FrameKind::Manifest);
        }
        seq.push(FrameKind::Data(i));
        if parity_group > 0 && ((i + 1) % parity_group == 0 || i + 1 == data_frames) {
            let first = (i / parity_group) * parity_group;
            let count = i - first + 1;
            seq.push(FrameKind::Parity {
                group: i / parity_group,
                first,
                count,
            });
        }
    }
    seq
}
