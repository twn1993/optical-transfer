//! CLI for the Optical Transfer Grid (protocol v2) encoder.
//!
//! Help is grouped by topic so the default `--help` only prints an index and
//! callers expand the topic they need (for example `--help parameters`).

use optical_encode_grid::encode::{
    encode_file, validate_options, EncodeOptions, DEFAULT_INTERLEAVE_GROUPS, DEFAULT_INTERVAL_MS,
    DEFAULT_MANIFEST_EVERY, DEFAULT_PARITY_GROUP, DEFAULT_STARTUP_MS, MAX_INTERLEAVE_GROUPS,
    MAX_INTERVAL_MS, MAX_PARITY_GROUP, MAX_PNG_SCALE, MAX_STARTUP_MS, MIN_INTERVAL_MS,
};
use optical_encode_grid::geometry::Grid;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

const VERSION_STR: &str = concat!("optical-encode-grid ", env!("CARGO_PKG_VERSION"));

const HELP_INDEX: &str = "\
optical-encode-grid - Optical Transfer Grid encoder (protocol v2)

Encode a file into binary pixel-grid frames that can be shown full-screen in a
browser and captured by a receiver application through screen capture.

USAGE:
  optical-encode-grid --input <FILE> --out <DIR> [OPTIONS]
  optical-encode-grid --help [TOPIC]
  optical-encode-grid help [TOPIC]
  optical-encode-grid --version

HELP TOPICS (only the requested topic is expanded):
  principles      How the grid carrier works: geometry, bits, header, CRC,
                  parity, manifest, and the transmission model.
  parameters      All options with defaults, ranges, and what they change.
  usage           End-to-end workflow: build, encode, display, capture, verify.
  examples        Ready-to-run command examples for common scenarios.
  troubleshooting What to change when frames are missed, stuttering, slow, or
                  when verification fails.
  all             Print every topic at once.

Run 'optical-encode-grid --help <TOPIC>' (for example: --help parameters) to
expand a topic. '--help' without a topic only prints this index.

QUICK START:
  optical-encode-grid --input file.bin --out ./out --grid fine --interval 120
";

const HELP_PRINCIPLES: &str = "\
HELP TOPIC: principles

1. CARRIER
   The viewer shows a black/white grid on a white full-screen page. Each grid
   cell is one bit (1 = black, 0 = white). The outer one-cell ring is always
   black and acts as a locator frame. A receiver captures the screen, finds the
   ring, samples every cell center, and reconstructs the bit stream.

2. GRID PRESETS
   coarse  472 x 262 cells, 15,179 bytes per frame
   medium  629 x 349 cells, 27,100 bytes per frame
   fine    944 x 524 cells, 61,369 bytes per frame
   The viewer draws the grid on a canvas with one pixel per cell and scales it
   by the largest integer factor that fits the window, so cells stay crisp.
   The receiver auto-detects coarse/medium/fine and the locator frame.

3. FRAME CONTENT (INSIDE THE BLACK RING)
   - 768 header cells: a 32-byte header, each bit stored three times. The
     receiver majority-decodes each bit group.
   - Payload cells immediately after: payload bytes, MSB-first per byte.
   - Header fields: magic \"OG\", version 2, type (0=manifest, 1=data,
     2=parity), transfer id, frame index, total data frames, payload length,
     type-specific extras, and CRC32C over the header fields plus payload.
   - Any frame failing length, field, or CRC checks is discarded.

4. FILE CHANNEL
   - DATA frames carry consecutive slices of the file (frame capacity bytes
     each; the last frame may be shorter).
   - MANIFEST frames carry file name, total size, data frame count, grid
     capacity, and SHA-256 of the full file. They repeat periodically so a
     receiver can join late.
   - PARITY frames (optional; default one per 8 data frames) are the XOR of
     all data frames in a group (short frames zero-padded). If exactly one
     frame of a group is missing, the receiver can rebuild it. If two or more
     are missing, the group must wait for a later loop.
   - Optional cross-group interleaving (--interleave-groups K, default 1=off):
     DATA frames of K consecutive parity groups are sent round-robin within a
     block so adjacent DATA frames belong to different groups. Frame contents
     and the receiver protocol are unchanged.

5. TRANSMISSION MODEL
   Frames loop continuously. There is no back-channel: the sender does not
   know what the receiver has captured. Each frame lives at least --interval
   milliseconds. The viewer holds frame 0 for --startup-ms first so the
   full-screen switch and first paint settle before cycling starts. Playback
   is cyclic, so a missed frame can be received on a later pass.

6. INTEGRITY
   CRC32C rejects damaged frames. Group XOR parity recovers a single missing
   frame per group. The receiver verifies SHA-256 over the complete file and
   refuses to deliver a file on mismatch.
";

const HELP_PARAMETERS: &str = "\
HELP TOPIC: parameters

USAGE FORM:
  optical-encode-grid --input <FILE> --out <DIR> [OPTIONS]

REQUIRED:
  --input <FILE>
      Input file to encode. Any binary content is accepted, including empty
      files, single-byte files, and files containing 0x00/0xFF bytes.

  --out <DIR>
      Output directory. Created if needed. Existing viewer.html, grid-data.js,
      info.json, and png/frame_*.png files may be overwritten. Files written
      by this run:
        viewer.html      offline full-screen player (keep next to grid-data.js)
        grid-data.js     frame bitstreams and playback parameters
        info.json        human-readable run metadata
        png/             only when --png-frames is passed

OPTIONS - CARRIER:
  --grid <coarse|medium|fine>                    (default: medium)
      Number of cells and payload per frame:
        coarse  472x262 cells, 15,179 B/frame (largest cells, most robust)
        medium  629x349 cells, 27,100 B/frame (balanced)
        fine    944x524 cells, 61,369 B/frame (fastest, needs a sharp capture)
      The receiver detects the preset automatically. A higher-density preset
      reduces total frames and time, but requires the captured grid to remain
      readable (avoid non-integer window scaling or blur).

OPTIONS - TIMING:
  --interval <MS>                                (default: 120)
      Time in milliseconds that each frame remains on screen after it has been
      rendered. Range: 1..=60000. The actual frame period is render time plus
      this dwell. Increase it when capture is unreliable or the viewer
      stutters:
        250-300 ms  recommended for stutter / low early recognition
        150-200 ms  after the chain is stable
        100-120 ms  fastest, only with a stable capture
      While the viewer is running, '+'/'-' change this value live in 10 ms
      steps.

  --startup-ms <MS>                              (default: 1200)
      Warm-up hold for frame 0 (MANIFEST) after full-screen playback starts.
      Range: 0..=60000; 0 disables the warm-up. The viewer keeps frame 0 for
      max(startup-ms, interval) before cycling. Use 1500-3000 if the browser
      needs more time to finish the full-screen transition or first paint.
      The receiver can already read the manifest during this hold.

OPTIONS - RELIABILITY / LAYOUT:
  --parity-group <N>                             (default: 8; 0 disables)
      Group size for XOR parity frames. Range: 0..=32. For every N data frames
      one PARITY frame is inserted after the group (zero-padded to frame
      capacity). It can recover exactly one missing data frame in that group.
      N=8 adds about 12.5% frames; N=0 removes the overhead (fastest, but a
      missing frame then costs a full replay loop). N=1 copies every data
      frame into a parity frame.

  --manifest-every <N>                           (default: 64; N >= 1)
      Insert a MANIFEST frame before every N-th data frame (including frame 0).
      A smaller N helps a receiver that joins late or misses the first
      manifest, at the cost of extra manifest frames. For example, N=16 adds
      about 4% overhead compared with the default N=64.

  --interleave-groups <K>                        (default: 1 = off; 1..=16)
      Opt-in cross-group interleaving of DATA frames for burst-loss resilience.
      K=1 keeps the existing sequential order unchanged. With K>=2 (requires
      --parity-group > 0), DATA frames of K consecutive parity groups are sent
      round-robin in a block, then the block's PARITY frames are sent. Adjacent
      DATA frames then belong to different parity groups, so a short burst of
      missed frames spreads over several groups. Frame format, frame counts,
      manifest placement and the receiver are unchanged; PARITY frames keep
      their group first/count fields.

OPTIONS - DEBUG / TESTING:
  --png-frames
      Also write each frame as an integer-scaled RGB8 PNG under <out>/png/.
      Intended for testing and small files. Large files produce many PNGs and
      take significant time/disk. A stderr warning is printed when raw PNG
      output would exceed 512 MiB.

  --png-scale <N>                                (default: coarse 4, medium 3, fine 2)
      Pixels per cell for --png-frames. Range: 1..=16. Ignored without
      --png-frames.

OTHER:
  -h, --help [TOPIC]     Show the help index, or expand one topic.
  -V, --version          Show version and exit.
  help [TOPIC]           Alias for --help [TOPIC].

DEFAULTS SUMMARY:
  grid=medium  interval=120  startup-ms=1200  parity-group=8  manifest-every=64
  interleave-groups=1
";

const HELP_USAGE: &str = "\
HELP TOPIC: usage

1. BUILD THE ENCODER
   cd encoder
   cargo build --release
   The binary is ./target/release/optical-encode-grid. Cargo downloads the
   Rust dependencies on the first build (Rust 1.88 or newer).

2. ENCODE
   ./target/release/optical-encode-grid \\
     --input /path/to/file.bin --out ./out_dir \\
     --grid fine --interval 120 --startup-ms 1200

   This writes:
     out_dir/viewer.html
     out_dir/grid-data.js
     out_dir/info.json
   Keep viewer.html and grid-data.js together. The encoder prints the input
   SHA-256, transfer id, grid, frame counts, timing, and output paths.

3. OPEN THE WINDOWS RECEIVER FIRST
   Open decoder/receiver.html directly in Edge or Chrome on Windows (for
   example by double-clicking it). If your browser blocks screen capture from
   file://, serve the decoder folder on localhost instead, for example:
     python -m http.server 8766 --bind 127.0.0.1 --directory decoder
   and open http://127.0.0.1:8766/receiver.html in Edge or Chrome.
   Click \"Select screen/window and start recognition\" and choose the Linux
   screen or window that will display the grid. Keep the receiver tab visible.

4. PLAY THE GRID ON LINUX
   Open out_dir/viewer.html in a browser on Linux and click the start button
   (it requests full-screen). The page becomes a white background with only
   the grid; no text or controls are shown during playback.

5. WAIT FOR COMPLETION
   The receiver shows the detected grid preset, data frames received / total,
   recovered frames, and missing frame numbers. When all DATA frames and the
   MANIFEST are present it verifies SHA-256, reports success, and downloads
   the original file. A mismatch is reported and no file is delivered.

6. PLAYER HOTKEYS
   Space       pause / resume
   Left/Right  previous / next frame
   + / -       adjust interval by 10 ms
   F           toggle full-screen
   R           reset back to the start overlay
   Esc         leave full-screen (browser)

NOTES:
   - The receiver auto-detects coarse/medium/fine and the locator frame.
   - Start the Windows capture before clicking start on Linux, so the warm-up
     hold of frame 0 (MANIFEST) can be captured as well.
   - Keep the receiver tab visible; hidden tabs are throttled by the browser.
   - For 20 MB files, fine + 120 ms is about 47 s in the ideal case; if frames
     are missed, increase --interval or switch to medium (see troubleshooting).
   - The frame bitstream and received data are kept in memory; the demo is
     tuned for files up to about 20 MB.
";

const HELP_EXAMPLES: &str = "\
HELP TOPIC: examples

# 20 MB, fastest (default reliability):
optical-encode-grid --input /tmp/file20m.bin --out ./out_20mb \\
  --grid fine --interval 120 --startup-ms 1200

# 20 MB, recommended stable start (more dwell, longer warm-up):
optical-encode-grid --input /tmp/file20m.bin --out ./out_20mb_stable \\
  --grid fine --interval 250 --startup-ms 2000

# If the viewer still stutters / early frames are missed:
optical-encode-grid --input /tmp/file20m.bin --out ./out_20mb_medium \\
  --grid medium --interval 250 --startup-ms 2500

# Maximum speed, no XOR parity (only when capture is very reliable):
optical-encode-grid --input /tmp/file20m.bin --out ./out_20mb_fast \\
  --grid fine --interval 120 --parity-group 0

# More frequent manifests for late joining / unreliable startup:
optical-encode-grid --input /tmp/file20m.bin --out ./out_20mb_manifest \\
  --grid fine --interval 200 --manifest-every 16

# Opt-in cross-group interleaving (burst-loss resilience; default off):
optical-encode-grid --input /tmp/file20m.bin --out ./out_20mb_interleaved \\
  --grid fine --interval 120 --parity-group 8 --interleave-groups 2

# Small regression test with PNG frames (for the image-file decoder path):
optical-encode-grid --input /tmp/test.bin --out ./out_png_test \\
  --grid medium --png-frames

# Empty or single-byte files are valid:
optical-encode-grid --input /tmp/empty.bin --out ./out_empty
optical-encode-grid --input /tmp/one.bin --out ./out_one --grid coarse

# Help topics:
optical-encode-grid --help
optical-encode-grid --help principles
optical-encode-grid --help parameters
optical-encode-grid --help usage
optical-encode-grid --help examples
optical-encode-grid --help troubleshooting
optical-encode-grid --help all
";

const HELP_TROUBLESHOOTING: &str = "\
HELP TOPIC: troubleshooting

Symptom: The Linux viewer page stutters right after starting and early frames
         are often missed.
  - Raise --startup-ms to 2000-3000 so the full-screen transition and first
    render finish before cycling starts.
  - Raise --interval to 250-300 ms so each frame has time to be captured.
  - If stutter comes from per-frame drawing, lower the grid to medium (about
    44% of fine's canvas pixels) and use --interval 250.

Symptom: Receiver stays at 0 frames or reports geometry/bbox failures.
  - Make sure the selected capture source is the screen/window showing
    viewer.html, in full-screen, with no window decoration or overlay covering
    the black locator ring.
  - Use an integer window/display scale (100% scaling is safest). Avoid
    non-integer scaling or blur.
  - Try --grid coarse (largest cells) and --interval 250.
  - Check that the receiver page is visible and not minimized.

Symptom: Many missing frames, low progress in the first pass.
  - Increase --interval (250-300 ms) and/or --startup-ms.
  - Keep --parity-group 8 (do not set 0) so single missing frames can be
    recovered immediately.
  - For short bursts of consecutive missed frames, try opt-in interleaving:
    --interleave-groups 2 (requires --parity-group > 0). Adjacent DATA frames
    then belong to different parity groups.
  - Reduce --manifest-every (for example 16) if the manifest is often missed.
  - Wait for the next loop: playback is cyclic; parity and later passes fill
    the gaps.

Symptom: Too slow.
  - Verify the chain with --grid fine first. If it is reliable:
      lower --interval toward 150 ms, then 100 ms (watch missing frames);
      keep --parity-group 8 for safety, or use 0 only if capture is rock solid;
      reduce --manifest-every only if late joining is not a concern.
  - Coarser grids are more robust but slower; fine is fastest.

Symptom: SHA-256 mismatch or delivered file is wrong.
  - The receiver never delivers on mismatch; reset the receiver and retry with
    a larger --interval / --startup-ms or a coarser grid.
  - Make sure the receiver is capturing the correct transfer (new runs use a
    new transfer id and reset receiver state).
";

/// Return the requested help text. `None` prints only the compact index.
fn help_text(topic: Option<&str>) -> Result<String, String> {
    let Some(raw) = topic else {
        return Ok(HELP_INDEX.to_string());
    };
    match raw.to_ascii_lowercase().as_str() {
        "principles" | "principle" | "how-it-works" => Ok(HELP_PRINCIPLES.to_string()),
        "parameters" | "params" | "options" => Ok(HELP_PARAMETERS.to_string()),
        "usage" | "workflow" => Ok(HELP_USAGE.to_string()),
        "examples" | "example" => Ok(HELP_EXAMPLES.to_string()),
        "troubleshooting" | "trouble" => Ok(HELP_TROUBLESHOOTING.to_string()),
        "index" | "topics" => Ok(HELP_INDEX.to_string()),
        "all" => Ok(format!(
            "{HELP_INDEX}\n{HELP_PRINCIPLES}\n{HELP_PARAMETERS}\n{HELP_USAGE}\n{HELP_EXAMPLES}\n{HELP_TROUBLESHOOTING}"
        )),
        _ => Err(format!(
            "unknown help topic '{raw}'. Available topics: principles, parameters, usage, examples, troubleshooting, all"
        )),
    }
}

struct Cli {
    input: PathBuf,
    out: PathBuf,
    options: EncodeOptions,
}

enum ParseOutcome {
    Run(Cli),
    Help(Option<String>),
    Version,
}

fn parse_u32(flag: &str, raw: &str) -> Result<u32, String> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "invalid value for {flag}: '{raw}' (expected a non-negative integer)"
        ));
    }
    raw.parse::<u32>()
        .map_err(|_| format!("invalid value for {flag}: '{raw}' (out of range)"))
}

/// Pull an optional help topic from the remaining arguments. A following
/// option (starting with '-') is treated as "no topic" so `--help --input ...`
/// still prints the index.
fn take_help_topic<I: Iterator<Item = OsString>>(iter: &mut I) -> Option<String> {
    let next = iter.next()?;
    let s = next.to_string_lossy().into_owned();
    if s.starts_with('-') {
        None
    } else {
        Some(s)
    }
}

fn parse_args(args: Vec<OsString>) -> Result<ParseOutcome, String> {
    let mut input: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut grid = Grid::Medium;
    let mut interval_ms = DEFAULT_INTERVAL_MS;
    let mut startup_ms = DEFAULT_STARTUP_MS;
    let mut parity_group = DEFAULT_PARITY_GROUP;
    let mut manifest_every = DEFAULT_MANIFEST_EVERY;
    let mut interleave_groups = DEFAULT_INTERLEAVE_GROUPS;
    let mut png_frames = false;
    let mut png_scale: Option<u32> = None;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let arg_str = arg.to_string_lossy().into_owned();
        match arg_str.as_str() {
            "-h" | "--help" | "help" => {
                let topic = take_help_topic(&mut iter);
                return Ok(ParseOutcome::Help(topic));
            }
            s if s.starts_with("--help=") => {
                let topic = &s["--help=".len()..];
                let topic = if topic.is_empty() {
                    None
                } else {
                    Some(topic.to_string())
                };
                return Ok(ParseOutcome::Help(topic));
            }
            "-V" | "--version" => return Ok(ParseOutcome::Version),
            "--input" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--input requires a file path".to_string())?;
                if v.is_empty() {
                    return Err("--input requires a non-empty file path".to_string());
                }
                input = Some(PathBuf::from(v));
            }
            "--out" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--out requires a directory path".to_string())?;
                if v.is_empty() {
                    return Err("--out requires a non-empty directory path".to_string());
                }
                out = Some(PathBuf::from(v));
            }
            "--grid" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--grid requires a value (coarse|medium|fine)".to_string())?;
                let s = v.to_string_lossy();
                grid = Grid::parse(&s).ok_or_else(|| {
                    format!("invalid value for --grid: '{s}' (expected coarse|medium|fine)")
                })?;
            }
            "--interval" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--interval requires a value in milliseconds".to_string())?;
                let s = v.to_string_lossy();
                interval_ms = parse_u32("--interval", &s)?;
            }
            "--startup-ms" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--startup-ms requires a value in milliseconds".to_string())?;
                let s = v.to_string_lossy();
                startup_ms = parse_u32("--startup-ms", &s)?;
            }
            "--parity-group" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--parity-group requires a value (0..=32)".to_string())?;
                let s = v.to_string_lossy();
                parity_group = parse_u32("--parity-group", &s)?;
            }
            "--manifest-every" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--manifest-every requires a value (>=1)".to_string())?;
                let s = v.to_string_lossy();
                manifest_every = parse_u32("--manifest-every", &s)?;
            }
            "--interleave-groups" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--interleave-groups requires a value (1..=16)".to_string())?;
                let s = v.to_string_lossy();
                interleave_groups = parse_u32("--interleave-groups", &s)?;
            }
            "--png-frames" => {
                png_frames = true;
            }
            "--png-scale" => {
                let v = iter
                    .next()
                    .ok_or_else(|| "--png-scale requires a value (1..=16)".to_string())?;
                let s = v.to_string_lossy();
                png_scale = Some(parse_u32("--png-scale", &s)?);
            }
            other => {
                if other.starts_with('-') {
                    return Err(format!("unknown option: '{other}' (try --help)"));
                }
                return Err(format!(
                    "unexpected positional argument: '{other}' (use --input <file> --out <dir>)"
                ));
            }
        }
    }

    let input = input.ok_or_else(|| "missing required option --input <file>".to_string())?;
    let out = out.ok_or_else(|| "missing required option --out <dir>".to_string())?;
    let options = EncodeOptions {
        grid,
        interval_ms,
        startup_ms,
        parity_group,
        manifest_every,
        interleave_groups,
        png_frames,
        png_scale,
    };
    validate_options(&options)?;
    if options.interval_ms < MIN_INTERVAL_MS || options.interval_ms > MAX_INTERVAL_MS {
        unreachable!();
    }
    if options.startup_ms > MAX_STARTUP_MS {
        unreachable!();
    }
    if options.parity_group > MAX_PARITY_GROUP {
        unreachable!();
    }
    if !(1..=MAX_INTERLEAVE_GROUPS).contains(&options.interleave_groups) {
        unreachable!();
    }
    if let Some(s) = options.png_scale {
        if !(1..=MAX_PNG_SCALE).contains(&s) {
            unreachable!();
        }
    }
    Ok(ParseOutcome::Run(Cli {
        input,
        out,
        options,
    }))
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let outcome = match parse_args(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            eprintln!("Usage: optical-encode-grid --input <file> --out <dir> [options]");
            eprintln!("Run 'optical-encode-grid --help' for details.");
            return ExitCode::from(2);
        }
    };

    match outcome {
        ParseOutcome::Help(topic) => match help_text(topic.as_deref()) {
            Ok(text) => {
                print!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                eprintln!("Run 'optical-encode-grid --help' to list help topics.");
                ExitCode::from(2)
            }
        },
        ParseOutcome::Version => {
            println!("{VERSION_STR}");
            ExitCode::SUCCESS
        }
        ParseOutcome::Run(cli) => match encode_file(&cli.options, &cli.input, &cli.out) {
            Ok(r) => {
                println!("sha256: {}", r.sha256_hex);
                println!("transfer_id: {}", r.transfer_id);
                println!("grid: {} ({}x{})", r.grid.name(), r.cols, r.rows);
                println!("capacity: {}", r.capacity);
                println!("data_frames: {}", r.data_frames);
                println!("parity_frames: {}", r.parity_frames);
                println!("manifests: {}", r.manifests);
                println!("total_frames: {}", r.total_frames);
                if r.interleave_groups > 1 {
                    println!("interleave_groups: {}", r.interleave_groups);
                }
                println!("interval_ms: {}", r.interval_ms);
                println!("startup_ms: {}", r.startup_ms);
                println!("out_dir: {}", r.out_dir.display());
                println!("viewer_html: {}", r.viewer_html.display());
                println!("grid_data_js: {}", r.grid_data_js.display());
                println!("info_json: {}", r.info_json.display());
                if let Some(png_dir) = &r.png_dir {
                    println!(
                        "png_dir: {} ({} frames, scale {})",
                        png_dir.display(),
                        r.png_frames_written,
                        r.png_scale.unwrap_or(0)
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::from(1)
            }
        },
    }
}
