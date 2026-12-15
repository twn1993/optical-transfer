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
        n.div_ceil(manifest_every as u64)
    };
    let parity_frames = if parity_group > 0 && data_frames > 0 {
        n.div_ceil(parity_group as u64)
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

/// Build the ordered frame sequence with optional cross-group interleaving.
///
/// `interleave_groups <= 1` or `parity_group == 0` produces exactly the same
/// sequence as [`build_sequence`].
///
/// With `interleave_groups = K >= 2` and `parity_group = G >= 1`, DATA frames
/// are emitted in blocks of up to `K` consecutive parity groups. Inside a
/// block, round `r` emits DATA frame `first + r` of each group in group order
/// before moving to round `r + 1`. After all rounds of the block, the PARITY
/// frame of every group in the block is emitted. This keeps adjacent DATA
/// frames in different parity groups (for blocks with more than one group) so
/// burst losses spread across groups. Frame contents, header fields, MANIFEST
/// placement rules (`before every data frame whose index is a multiple of
/// `manifest_every``) and counts are unchanged.
pub fn build_sequence_with_options(
    data_frames: u32,
    manifest_every: u32,
    parity_group: u32,
    interleave_groups: u32,
) -> Vec<FrameKind> {
    if data_frames == 0 || interleave_groups <= 1 || parity_group == 0 {
        return build_sequence(data_frames, manifest_every, parity_group);
    }
    debug_assert!(manifest_every >= 1);
    let mut seq = Vec::new();
    let total_groups = (data_frames as u64).div_ceil(parity_group as u64);
    let mut g0: u64 = 0;
    while g0 < total_groups {
        let g1 = std::cmp::min(g0 + interleave_groups as u64, total_groups);
        let mut max_count: u64 = 0;
        for grp in g0..g1 {
            let first = grp * parity_group as u64;
            let count = std::cmp::min(parity_group as u64, data_frames as u64 - first);
            if count > max_count {
                max_count = count;
            }
        }
        for round in 0..max_count {
            for grp in g0..g1 {
                let first = grp * parity_group as u64;
                let count = std::cmp::min(parity_group as u64, data_frames as u64 - first);
                if round < count {
                    let idx = (first + round) as u32;
                    if idx.is_multiple_of(manifest_every) {
                        seq.push(FrameKind::Manifest);
                    }
                    seq.push(FrameKind::Data(idx));
                }
            }
        }
        for grp in g0..g1 {
            let first = grp * parity_group as u64;
            let count = std::cmp::min(parity_group as u64, data_frames as u64 - first);
            seq.push(FrameKind::Parity {
                group: grp as u32,
                first: first as u32,
                count: count as u32,
            });
        }
        g0 = g1;
    }
    seq
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_indices(seq: &[FrameKind]) -> Vec<u32> {
        seq.iter()
            .filter_map(|k| match k {
                FrameKind::Data(i) => Some(*i),
                _ => None,
            })
            .collect()
    }

    fn parity_frames(seq: &[FrameKind]) -> Vec<(u32, u32, u32)> {
        seq.iter()
            .filter_map(|k| match k {
                FrameKind::Parity {
                    group,
                    first,
                    count,
                } => Some((*group, *first, *count)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn interleave_off_matches_default_sequence() {
        for data_frames in [0u32, 1, 7, 8, 9, 64, 130] {
            for parity_group in [0u32, 1, 4, 8, 32] {
                for manifest_every in [1u32, 16, 64] {
                    let want = build_sequence(data_frames, manifest_every, parity_group);
                    for k in [0u32, 1] {
                        let got = build_sequence_with_options(
                            data_frames,
                            manifest_every,
                            parity_group,
                            k,
                        );
                        assert_eq!(got, want);
                    }
                }
            }
        }
    }

    #[test]
    fn interleaved_sequence_keeps_counts_and_members() {
        for data_frames in [1u32, 2, 7, 8, 9, 10, 16, 17, 64, 65, 130] {
            for parity_group in [1u32, 2, 4, 8, 32] {
                for manifest_every in [1u32, 16, 64] {
                    for k in [2u32, 3, 4, 8, 16] {
                        let counts =
                            frame_counts(data_frames, manifest_every, parity_group).unwrap();
                        let seq = build_sequence_with_options(
                            data_frames,
                            manifest_every,
                            parity_group,
                            k,
                        );
                        assert_eq!(
                            seq.len() as u32,
                            counts.total_frames,
                            "n={data_frames} g={parity_group} m={manifest_every} k={k}"
                        );
                        let manifests = seq
                            .iter()
                            .filter(|f| matches!(f, FrameKind::Manifest))
                            .count() as u32;
                        assert_eq!(manifests, counts.manifests);
                        assert_eq!(parity_frames(&seq).len() as u32, counts.parity_frames);

                        // Every DATA index appears exactly once.
                        let mut idxs = data_indices(&seq);
                        idxs.sort_unstable();
                        let expected: Vec<u32> = (0..data_frames).collect();
                        assert_eq!(idxs, expected);

                        // First transmitted frame is MANIFEST before DATA 0.
                        assert!(matches!(seq[0], FrameKind::Manifest));
                        assert!(matches!(seq[1], FrameKind::Data(0)));

                        // Each MANIFEST directly precedes a DATA index divisible by
                        // manifest_every, and every such DATA has a manifest before it.
                        let mut manifest_for = Vec::new();
                        for (pos, kind) in seq.iter().enumerate() {
                            if matches!(kind, FrameKind::Manifest) {
                                match seq.get(pos + 1) {
                                    Some(FrameKind::Data(i)) => manifest_for.push(*i),
                                    other => panic!("manifest not before data: {other:?}"),
                                }
                            }
                        }
                        let mut expected_manifest_for: Vec<u32> = (0..data_frames)
                            .filter(|i| i % manifest_every == 0)
                            .collect();
                        let mut manifest_for_sorted = manifest_for.clone();
                        manifest_for_sorted.sort_unstable();
                        expected_manifest_for.sort_unstable();
                        assert_eq!(manifest_for_sorted, expected_manifest_for);
                        assert_eq!(manifest_for.len(), expected_manifest_for.len());

                        // Parity group fields are correct and each parity follows all
                        // DATA frames of its group in transmission order.
                        let mut seen_parity = std::collections::HashSet::new();
                        for (pos, kind) in seq.iter().enumerate() {
                            let FrameKind::Parity {
                                group,
                                first,
                                count,
                            } = *kind
                            else {
                                continue;
                            };
                            assert!(seen_parity.insert(group), "duplicate parity group {group}");
                            let expect_first = group * parity_group;
                            let expect_count =
                                std::cmp::min(parity_group, data_frames - expect_first);
                            assert_eq!(first, expect_first);
                            assert_eq!(count, expect_count);
                            for idx in first..first + count {
                                let data_pos = seq
                                    .iter()
                                    .position(|f| matches!(f, FrameKind::Data(i) if *i == idx))
                                    .unwrap();
                                assert!(data_pos < pos);
                            }
                        }
                        assert_eq!(seen_parity.len() as u32, counts.parity_frames);
                    }
                }
            }
        }
    }

    #[test]
    fn interleaved_round_robin_and_partial_group() {
        // G=4, K=2, N=10, no manifests at the default cadence.
        let seq = build_sequence_with_options(10, 64, 4, 2);
        let got: Vec<FrameKind> = seq
            .into_iter()
            .filter(|f| !matches!(f, FrameKind::Manifest))
            .collect();
        let want = vec![
            FrameKind::Data(0),
            FrameKind::Data(4),
            FrameKind::Data(1),
            FrameKind::Data(5),
            FrameKind::Data(2),
            FrameKind::Data(6),
            FrameKind::Data(3),
            FrameKind::Data(7),
            FrameKind::Parity {
                group: 0,
                first: 0,
                count: 4,
            },
            FrameKind::Parity {
                group: 1,
                first: 4,
                count: 4,
            },
            FrameKind::Data(8),
            FrameKind::Data(9),
            FrameKind::Parity {
                group: 2,
                first: 8,
                count: 2,
            },
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn adjacent_data_frames_span_distinct_groups_within_full_blocks() {
        let data_frames = 64u32;
        let g = 8u32;
        let k = 3u32;
        let seq = build_sequence_with_options(data_frames, 1000, g, k);
        let mut last_group = None;
        for kind in seq {
            if let FrameKind::Data(i) = kind {
                let group = i / g;
                if let Some(prev) = last_group {
                    assert_ne!(group, prev, "adjacent data frames share group {group}");
                }
                last_group = Some(group);
            }
        }
    }
}
