//! File -> grid frames encoder.
//!
//! Produces:
//! - `<out>/viewer.html` (static offline viewer)
//! - `<out>/grid-data.js` (`window.OF_GRID = {..., frames:[base64,...]}`)
//! - `<out>/info.json` (summary metadata)
//! - optionally `<out>/png/frame_XXXX.png` (RGB8, integer-scaled grid frames)

use crate::frame::{build_packed_frame, xor_into, Header, TYPE_DATA, TYPE_MANIFEST, TYPE_PARITY};
use crate::geometry::Grid;
use crate::manifest::{truncate_name, Manifest};
use crate::sequence::{build_sequence_with_options, frame_counts, FrameKind};
use crate::viewer::VIEWER_HTML;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_GRID: Grid = Grid::Medium;
pub const DEFAULT_INTERVAL_MS: u32 = 120;
pub const DEFAULT_STARTUP_MS: u32 = 1200;
pub const DEFAULT_PARITY_GROUP: u32 = 8;
pub const DEFAULT_MANIFEST_EVERY: u32 = 64;
/// 1 = no interleaving (existing behavior); >= 2 interleaves DATA frames
/// across that many parity groups per block (opt-in).
pub const DEFAULT_INTERLEAVE_GROUPS: u32 = 1;

pub const MIN_INTERVAL_MS: u32 = 1;
pub const MAX_INTERVAL_MS: u32 = 60000;
pub const MIN_STARTUP_MS: u32 = 0;
pub const MAX_STARTUP_MS: u32 = 60000;
pub const MAX_PARITY_GROUP: u32 = 32;
pub const MAX_INTERLEAVE_GROUPS: u32 = 16;
pub const MAX_PNG_SCALE: u32 = 16;

#[derive(Clone, Debug)]
pub struct EncodeOptions {
    pub grid: Grid,
    pub interval_ms: u32,
    pub startup_ms: u32,
    pub parity_group: u32,
    pub manifest_every: u32,
    pub interleave_groups: u32,
    pub png_frames: bool,
    pub png_scale: Option<u32>,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        EncodeOptions {
            grid: DEFAULT_GRID,
            interval_ms: DEFAULT_INTERVAL_MS,
            startup_ms: DEFAULT_STARTUP_MS,
            parity_group: DEFAULT_PARITY_GROUP,
            manifest_every: DEFAULT_MANIFEST_EVERY,
            interleave_groups: DEFAULT_INTERLEAVE_GROUPS,
            png_frames: false,
            png_scale: None,
        }
    }
}

impl EncodeOptions {
    /// Scale used for PNG frames: explicit override or the grid default
    /// (coarse 4 / medium 3 / fine 2).
    pub fn effective_png_scale(&self) -> u32 {
        self.png_scale
            .unwrap_or_else(|| self.grid.default_png_scale())
    }
}

pub fn validate_options(options: &EncodeOptions) -> Result<(), String> {
    if options.interval_ms < MIN_INTERVAL_MS || options.interval_ms > MAX_INTERVAL_MS {
        return Err(format!(
            "--interval must be in {}..={} ms (got {})",
            MIN_INTERVAL_MS, MAX_INTERVAL_MS, options.interval_ms
        ));
    }
    if options.startup_ms > MAX_STARTUP_MS {
        return Err(format!(
            "--startup-ms must be in {}..={} ms (got {})",
            MIN_STARTUP_MS, MAX_STARTUP_MS, options.startup_ms
        ));
    }
    if options.parity_group > MAX_PARITY_GROUP {
        return Err(format!(
            "--parity-group must be in 0..={} (got {})",
            MAX_PARITY_GROUP, options.parity_group
        ));
    }
    if options.manifest_every == 0 {
        return Err("--manifest-every must be >= 1".to_string());
    }
    if !(1..=MAX_INTERLEAVE_GROUPS).contains(&options.interleave_groups) {
        return Err(format!(
            "--interleave-groups must be in 1..={} (got {})",
            MAX_INTERLEAVE_GROUPS, options.interleave_groups
        ));
    }
    if options.interleave_groups > 1 && options.parity_group == 0 {
        return Err(
            "--interleave-groups > 1 requires --parity-group > 0 (cross-group interleaving needs parity groups)"
                .to_string(),
        );
    }
    if let Some(scale) = options.png_scale {
        if !(1..=MAX_PNG_SCALE).contains(&scale) {
            return Err(format!(
                "--png-scale must be in 1..={} (got {})",
                MAX_PNG_SCALE, scale
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct EncodeReport {
    pub transfer_id: u32,
    pub grid: Grid,
    pub cols: usize,
    pub rows: usize,
    pub capacity: usize,
    pub file_size: u64,
    pub sha256_hex: String,
    pub data_frames: u32,
    pub parity_frames: u32,
    pub manifests: u32,
    pub total_frames: u32,
    pub interval_ms: u32,
    pub startup_ms: u32,
    pub parity_group: u32,
    pub manifest_every: u32,
    pub interleave_groups: u32,
    pub name: String,
    pub out_dir: PathBuf,
    pub viewer_html: PathBuf,
    pub grid_data_js: PathBuf,
    pub info_json: PathBuf,
    pub png_dir: Option<PathBuf>,
    pub png_frames_written: u32,
    pub png_scale: Option<u32>,
}

/// Derive a non-zero 32-bit transfer id from current time and pid.
pub fn derive_transfer_id() -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let mut x = nanos ^ pid.rotate_left(32).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    let id = (x ^ (x >> 32)) as u32;
    if id == 0 {
        1
    } else {
        id
    }
}

pub fn sha256_hex(sha: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for b in sha {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Escape a string as a JSON/JavaScript string literal, also escaping HTML
/// significant characters and U+2028/U+2029.
pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20
                || c == '<'
                || c == '>'
                || c == '&'
                || c == '\u{2028}'
                || c == '\u{2029}' =>
            {
                let cp = c as u32;
                if cp <= 0xFFFF {
                    out.push_str(&format!("\\u{cp:04x}"));
                } else {
                    let v = cp - 0x10000;
                    out.push_str(&format!(
                        "\\u{:04x}\\u{:04x}",
                        0xD800 + (v >> 10),
                        0xDC00 + (v & 0x3FF)
                    ));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn sha256_file(path: &Path) -> Result<([u8; 32], u64), String> {
    let mut file =
        File::open(path).map_err(|e| format!("cannot open input '{}': {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("read error on '{}': {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest[..]);
    Ok((out, total))
}

/// Render one packed frame to an RGB8 image (`cols*scale` x `rows*scale`).
/// The outer ring is pure black; inner bit 1 = black, bit 0 = white.
pub fn render_grid_rgb(
    grid: Grid,
    packed: &[u8],
    scale: usize,
    buf: &mut Vec<u8>,
    rowbuf: &mut Vec<u8>,
) -> (u32, u32) {
    let cols = grid.cols();
    let rows = grid.rows();
    let w = cols * scale;
    let h = rows * scale;
    buf.clear();
    buf.resize(w * h * 3, 255);
    rowbuf.clear();
    rowbuf.resize(w * 3, 255);
    for r in 0..rows {
        rowbuf.fill(255);
        for c in 0..cols {
            if cell_is_black(grid, packed, r, c) {
                let start = c * scale * 3;
                rowbuf[start..start + scale * 3].fill(0);
            }
        }
        for sy in 0..scale {
            let dst = (r * scale + sy) * w * 3;
            buf[dst..dst + w * 3].copy_from_slice(rowbuf);
        }
    }
    (w as u32, h as u32)
}

/// Whether the full-grid cell `(r, c)` is black: outer ring always black,
/// inner cells follow packed bit 1 = black, 0 = white.
pub fn cell_is_black(grid: Grid, packed: &[u8], r: usize, c: usize) -> bool {
    let cols = grid.cols();
    let rows = grid.rows();
    if r == 0 || r >= rows - 1 || c == 0 || c >= cols - 1 {
        return true;
    }
    let idx = (r - 1) * grid.inner_w() + (c - 1);
    match packed.get(idx >> 3) {
        Some(&byte) => (byte >> (7 - (idx & 7))) & 1 == 1,
        None => false,
    }
}

fn write_rgb_png(path: &Path, width: u32, height: u32, rgb: &[u8]) -> Result<(), String> {
    let file =
        File::create(path).map_err(|e| format!("cannot create PNG '{}': {e}", path.display()))?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder
        .write_header()
        .map_err(|e| format!("PNG header error '{}': {e}", path.display()))?;
    png_writer
        .write_image_data(rgb)
        .map_err(|e| format!("PNG write error '{}': {e}", path.display()))?;
    png_writer
        .finish()
        .map_err(|e| format!("PNG finish error '{}': {e}", path.display()))?;
    Ok(())
}

struct PngState {
    dir: PathBuf,
    scale: usize,
    buf: Vec<u8>,
    rowbuf: Vec<u8>,
}

struct Emitter<'a> {
    grid: Grid,
    w: &'a mut BufWriter<File>,
    first_frame: bool,
    png: Option<PngState>,
    frames_written: u32,
}

impl<'a> Emitter<'a> {
    fn emit(&mut self, header: &Header, payload: &[u8]) -> Result<(), String> {
        let grid = self.grid;
        let packed = build_packed_frame(grid, header, payload)?;

        if !self.first_frame {
            self.w
                .write_all(b",")
                .map_err(|e| format!("write grid-data.js: {e}"))?;
        }
        self.first_frame = false;
        let b64 = B64.encode(&packed);
        self.w
            .write_all(b"\"")
            .and_then(|_| self.w.write_all(b64.as_bytes()))
            .and_then(|_| self.w.write_all(b"\""))
            .map_err(|e| format!("write grid-data.js: {e}"))?;

        if let Some(png) = self.png.as_mut() {
            let idx = self.frames_written;
            let (w, h) = render_grid_rgb(grid, &packed, png.scale, &mut png.buf, &mut png.rowbuf);
            let path = png.dir.join(format!("frame_{idx:04}.png"));
            write_rgb_png(&path, w, h, &png.buf)?;
        }
        self.frames_written = self
            .frames_written
            .checked_add(1)
            .ok_or_else(|| "frame counter overflow".to_string())?;
        Ok(())
    }
}

fn clean_old_png_frames(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("frame_") && name.ends_with(".png") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Encode `input` into `out_dir` according to `options`.
pub fn encode_file(
    options: &EncodeOptions,
    input: &Path,
    out_dir: &Path,
) -> Result<EncodeReport, String> {
    validate_options(options)?;

    let meta =
        fs::metadata(input).map_err(|e| format!("cannot stat input '{}': {e}", input.display()))?;
    if !meta.is_file() {
        return Err(format!("input '{}' is not a regular file", input.display()));
    }
    let file_size = meta.len();

    let grid = options.grid;
    let capacity = grid.capacity();
    let data_frames_u64 = if file_size == 0 {
        0
    } else {
        file_size.div_ceil(capacity as u64)
    };
    if data_frames_u64 > u32::MAX as u64 {
        return Err(format!(
            "file too large: {data_frames_u64} data frames exceeds u32"
        ));
    }
    let data_frames = data_frames_u64 as u32;
    let counts = frame_counts(data_frames, options.manifest_every, options.parity_group)?;

    let (sha, sha_size) = sha256_file(input)?;
    if sha_size != file_size {
        return Err("input file changed while hashing".to_string());
    }
    let sha256_hexstr = sha256_hex(&sha);

    let raw_name = input
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let name = truncate_name(&raw_name);

    let manifest = Manifest {
        file_size,
        data_frames,
        capacity: capacity as u32,
        sha256: sha,
        name: name.clone(),
    };
    let manifest_payload = manifest.encode()?;

    let transfer_id = derive_transfer_id();
    let scale = options.effective_png_scale();
    let png_scale_opt = if options.png_frames {
        Some(scale)
    } else {
        None
    };

    fs::create_dir_all(out_dir)
        .map_err(|e| format!("cannot create output dir '{}': {e}", out_dir.display()))?;

    let viewer_html = out_dir.join("viewer.html");
    fs::write(&viewer_html, VIEWER_HTML)
        .map_err(|e| format!("cannot write '{}': {e}", viewer_html.display()))?;

    let grid_data_js = out_dir.join("grid-data.js");
    let info_json = out_dir.join("info.json");

    let png_state = if options.png_frames {
        let dir = out_dir.join("png");
        fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create PNG dir '{}': {e}", dir.display()))?;
        clean_old_png_frames(&dir);
        if options.interval_ms == 0 {
            // unreachable after validation
        }
        let cols = grid.cols() as u64;
        let rows = grid.rows() as u64;
        let s = scale as u64;
        let est_raw = counts.total_frames as u64 * (cols * s) * (rows * s) * 3;
        if est_raw > 512 * 1024 * 1024 {
            eprintln!(
                "warning: --png-frames will generate {} frames (~{} MiB raw pixels); \
                 this may take a long time. Consider omitting --png-frames for large files.",
                counts.total_frames,
                est_raw / (1024 * 1024)
            );
        }
        Some(PngState {
            dir,
            scale: scale as usize,
            buf: Vec::new(),
            rowbuf: Vec::new(),
        })
    } else {
        None
    };

    let gd_file = File::create(&grid_data_js)
        .map_err(|e| format!("cannot create '{}': {e}", grid_data_js.display()))?;
    let mut gd = BufWriter::new(gd_file);

    let prefix = format!(
        "window.OF_GRID = {{cols:{},rows:{},grid:{},intervalMs:{},startupMs:{},fileName:{},fileSize:{},dataFrames:{},capacity:{},transferId:{},frames:[",
        grid.cols(),
        grid.rows(),
        json_escape(grid.name()),
        options.interval_ms,
        options.startup_ms,
        json_escape(&name),
        file_size,
        data_frames,
        capacity,
        transfer_id
    );
    gd.write_all(prefix.as_bytes())
        .map_err(|e| format!("write grid-data.js: {e}"))?;

    let sequence = build_sequence_with_options(
        data_frames,
        options.manifest_every,
        options.parity_group,
        options.interleave_groups,
    );
    if sequence.len() as u32 != counts.total_frames {
        return Err(format!(
            "internal error: sequence length {} != expected {}",
            sequence.len(),
            counts.total_frames
        ));
    }

    let manifest_header = Header {
        frame_type: TYPE_MANIFEST,
        transfer_id,
        frame_index: 0,
        total_frames: data_frames,
        payload_len: manifest_payload.len() as u32,
        extra1: 0,
        extra2: 0,
    };

    {
        let mut emitter = Emitter {
            grid,
            w: &mut gd,
            first_frame: true,
            png: png_state,
            frames_written: 0,
        };

        if data_frames == 0 {
            emitter.emit(&manifest_header, &manifest_payload)?;
        } else {
            let mut reader = File::open(input)
                .map_err(|e| format!("cannot reopen input '{}': {e}", input.display()))?;
            // Parity accumulators are allocated lazily per group so opt-in
            // interleaving only keeps the groups of the current block in memory.
            let mut parity_accs: Vec<Option<Vec<u8>>> = Vec::new();
            let mut read_pos: u64 = 0;
            let mut emitted_data: u32 = 0;

            for kind in &sequence {
                match *kind {
                    FrameKind::Manifest => {
                        emitter.emit(&manifest_header, &manifest_payload)?;
                    }
                    FrameKind::Data(i) => {
                        if i >= data_frames {
                            return Err(format!(
                                "internal error: data frame index {i} >= data_frames {data_frames}"
                            ));
                        }
                        let offset = i as u64 * capacity as u64;
                        let remaining = file_size - offset;
                        let expected_len = std::cmp::min(capacity as u64, remaining) as usize;
                        if read_pos != offset {
                            reader.seek(SeekFrom::Start(offset)).map_err(|e| {
                                format!(
                                    "seek error at data frame {i} of '{}': {e}",
                                    input.display()
                                )
                            })?;
                        }
                        let mut payload = vec![0u8; expected_len];
                        reader.read_exact(&mut payload).map_err(|e| {
                            format!("read error at data frame {i} of '{}': {e}", input.display())
                        })?;
                        read_pos = offset + expected_len as u64;
                        let header = Header {
                            frame_type: TYPE_DATA,
                            transfer_id,
                            frame_index: i,
                            total_frames: data_frames,
                            payload_len: expected_len as u32,
                            extra1: 0,
                            extra2: 0,
                        };
                        emitter.emit(&header, &payload)?;
                        if options.parity_group > 0 {
                            let group = i
                                .checked_div(options.parity_group)
                                .expect("validated --parity-group > 0")
                                as usize;
                            if parity_accs.len() <= group {
                                parity_accs.resize_with(group + 1, || None);
                            }
                            let acc = parity_accs[group].get_or_insert_with(|| vec![0u8; capacity]);
                            xor_into(acc, &payload);
                        }
                        emitted_data += 1;
                    }
                    FrameKind::Parity {
                        group,
                        first,
                        count,
                    } => {
                        let payload = if options.parity_group > 0 {
                            parity_accs
                                .get_mut(group as usize)
                                .and_then(|slot| slot.take())
                                .unwrap_or_else(|| vec![0u8; capacity])
                        } else {
                            vec![0u8; capacity]
                        };
                        let header = Header {
                            frame_type: TYPE_PARITY,
                            transfer_id,
                            frame_index: group,
                            total_frames: data_frames,
                            payload_len: capacity as u32,
                            extra1: first,
                            extra2: count,
                        };
                        emitter.emit(&header, &payload)?;
                    }
                }
            }
            if emitted_data != data_frames {
                return Err(format!(
                    "internal error: emitted {emitted_data} data frames, expected {data_frames}"
                ));
            }
        }

        if emitter.frames_written != counts.total_frames {
            return Err(format!(
                "internal error: wrote {} frames, expected {}",
                emitter.frames_written, counts.total_frames
            ));
        }
        // Capture PNG count before emitter drops.
        let png_written = emitter.frames_written;
        drop(emitter);
        gd.write_all(b"]};\n")
            .map_err(|e| format!("write grid-data.js: {e}"))?;
        gd.flush().map_err(|e| format!("flush grid-data.js: {e}"))?;

        let png_dir = if options.png_frames {
            Some(out_dir.join("png"))
        } else {
            None
        };

        // Only include the opt-in interleaving field when enabled so default
        // output stays byte-for-byte compatible with earlier encoders.
        let interleave_field = if options.interleave_groups > 1 {
            format!(",\n  \"interleaveGroups\": {}", options.interleave_groups)
        } else {
            String::new()
        };
        let info = format!(
            "{{\n  \"fileName\": {},\n  \"fileSize\": {},\n  \"sha256\": {},\n  \"transferId\": {},\n  \"grid\": {},\n  \"cols\": {},\n  \"rows\": {},\n  \"capacity\": {},\n  \"dataFrames\": {},\n  \"parityFrames\": {},\n  \"manifests\": {},\n  \"totalFrames\": {},\n  \"intervalMs\": {},\n  \"parityGroup\": {},\n  \"manifestEvery\": {}{},\n  \"pngFrames\": {},\n  \"pngScale\": {}\n}}\n",
            json_escape(&name),
            file_size,
            json_escape(&sha256_hexstr),
            transfer_id,
            json_escape(grid.name()),
            grid.cols(),
            grid.rows(),
            capacity,
            data_frames,
            counts.parity_frames,
            counts.manifests,
            counts.total_frames,
            options.interval_ms,
            options.parity_group,
            options.manifest_every,
            interleave_field,
            if options.png_frames { "true" } else { "false" },
            match png_scale_opt {
                Some(s) => s.to_string(),
                None => "null".to_string(),
            }
        );
        fs::write(&info_json, info)
            .map_err(|e| format!("cannot write '{}': {e}", info_json.display()))?;

        Ok(EncodeReport {
            transfer_id,
            grid,
            cols: grid.cols(),
            rows: grid.rows(),
            capacity,
            file_size,
            sha256_hex: sha256_hexstr,
            data_frames,
            parity_frames: counts.parity_frames,
            manifests: counts.manifests,
            total_frames: counts.total_frames,
            interval_ms: options.interval_ms,
            startup_ms: options.startup_ms,
            parity_group: options.parity_group,
            manifest_every: options.manifest_every,
            interleave_groups: options.interleave_groups,
            name,
            out_dir: out_dir.to_path_buf(),
            viewer_html,
            grid_data_js,
            info_json,
            png_dir,
            png_frames_written: png_written,
            png_scale: png_scale_opt,
        })
    }
}
