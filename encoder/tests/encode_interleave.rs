//! Integration checks for opt-in interleaving and option validation.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use optical_encode_grid::encode::{
    encode_file, validate_options, EncodeOptions, MAX_INTERLEAVE_GROUPS,
};
use optical_encode_grid::frame::{decode_packed_frame, DecodedFrame};
use optical_encode_grid::geometry::Grid;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "optical-encode-test-{}-{}-{}",
        std::process::id(),
        tag,
        nanos
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn extract_frames(grid_data_path: &Path, grid: Grid) -> Vec<DecodedFrame> {
    let txt = fs::read_to_string(grid_data_path).unwrap();
    let start = txt.find("frames:[").unwrap() + "frames:[".len();
    let end = txt.rfind("]};").unwrap();
    let mut out = Vec::new();
    for part in txt[start..end].split(',') {
        let b64 = part.trim().trim_matches('"');
        if b64.is_empty() {
            continue;
        }
        let bytes = B64.decode(b64).unwrap();
        out.push(decode_packed_frame(grid, &bytes).unwrap());
    }
    out
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| ((i * 131 + 17) ^ (i >> 2)) as u8)
        .collect()
}

#[test]
fn interleave_options_validation_and_defaults() {
    let defaults = EncodeOptions::default();
    assert_eq!(defaults.interleave_groups, 1);
    assert!(validate_options(&defaults).is_ok());

    // --parity-group 0 remains a valid tuning knob.
    let mut no_parity = defaults.clone();
    no_parity.parity_group = 0;
    assert!(validate_options(&no_parity).is_ok());

    // Interleaving requires parity groups.
    let mut bad = defaults.clone();
    bad.parity_group = 0;
    bad.interleave_groups = 2;
    assert!(validate_options(&bad).is_err());

    let mut bad_range = defaults.clone();
    bad_range.interleave_groups = 0;
    assert!(validate_options(&bad_range).is_err());
    bad_range.interleave_groups = MAX_INTERLEAVE_GROUPS + 1;
    assert!(validate_options(&bad_range).is_err());

    let mut ok = defaults.clone();
    ok.parity_group = 4;
    ok.interleave_groups = MAX_INTERLEAVE_GROUPS;
    assert!(validate_options(&ok).is_ok());
}

#[test]
fn interleaved_output_keeps_frame_contents_and_counts() {
    let root = temp_dir("interleave");
    let input = root.join("sample.bin");
    let data = pattern(100_000);
    fs::write(&input, &data).unwrap();

    let base = EncodeOptions {
        grid: Grid::Coarse,
        parity_group: 2,
        manifest_every: 2,
        interleave_groups: 1,
        ..EncodeOptions::default()
    };

    let interleaved = EncodeOptions {
        interleave_groups: 2,
        ..base.clone()
    };

    let seq_dir = root.join("seq");
    let inter_dir = root.join("inter");
    let seq_report = encode_file(&base, &input, &seq_dir).unwrap();
    let inter_report = encode_file(&interleaved, &input, &inter_dir).unwrap();

    assert_eq!(seq_report.total_frames, inter_report.total_frames);
    assert_eq!(seq_report.data_frames, inter_report.data_frames);
    assert_eq!(seq_report.parity_frames, inter_report.parity_frames);
    assert_eq!(seq_report.manifests, inter_report.manifests);
    assert_eq!(seq_report.interleave_groups, 1);
    assert_eq!(inter_report.interleave_groups, 2);

    let seq_info = fs::read_to_string(seq_dir.join("info.json")).unwrap();
    let inter_info = fs::read_to_string(inter_dir.join("info.json")).unwrap();
    assert!(!seq_info.contains("interleaveGroups"));
    assert!(inter_info.contains("\"interleaveGroups\": 2"));

    let seq_frames = extract_frames(&seq_dir.join("grid-data.js"), Grid::Coarse);
    let inter_frames = extract_frames(&inter_dir.join("grid-data.js"), Grid::Coarse);
    assert_eq!(seq_frames.len(), seq_report.total_frames as usize);
    assert_eq!(inter_frames.len(), inter_report.total_frames as usize);

    // Default order has DATA frames in ascending index order.
    let seq_data_order: Vec<u32> = seq_frames
        .iter()
        .filter(|f| f.header.frame_type == 1)
        .map(|f| f.header.frame_index)
        .collect();
    let expected_order: Vec<u32> = (0..seq_report.data_frames).collect();
    assert_eq!(seq_data_order, expected_order);

    // Interleaved block 0 (2 groups of 2) round-robins DATA 0, 2, 1, 3.
    let inter_data_order: Vec<u32> = inter_frames
        .iter()
        .filter(|f| f.header.frame_type == 1)
        .map(|f| f.header.frame_index)
        .collect();
    assert_eq!(&inter_data_order[..4], &[0, 2, 1, 3]);
    assert_ne!(inter_data_order, expected_order);

    // Same set of frames with identical type/identity/extras and payloads.
    let key = |f: &DecodedFrame| {
        (
            f.header.frame_type,
            f.header.frame_index,
            f.header.total_frames,
            f.header.extra1,
            f.header.extra2,
            f.payload.clone(),
        )
    };
    let mut seq_keys: Vec<_> = seq_frames.iter().map(key).collect();
    let mut inter_keys: Vec<_> = inter_frames.iter().map(key).collect();
    seq_keys.sort();
    inter_keys.sort();
    assert_eq!(seq_keys, inter_keys);

    // Every frame still matches its manifest SHA / payload integrity path.
    assert_eq!(seq_report.sha256_hex, inter_report.sha256_hex);

    fs::remove_dir_all(&root).unwrap();
}
