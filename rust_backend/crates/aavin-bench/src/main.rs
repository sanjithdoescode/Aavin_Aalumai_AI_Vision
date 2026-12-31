use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use aavin_core::{BgrImage, evaluate_crate_fields};
use aavin_infer::{
    EngineConfig, InferenceEngine, MOTION_GRAY_LEN, Nv12ColorSpec, Nv12ReadbackOptions,
    RefineOptions, refine_small_crates_bgr, refine_small_crates_bgr_with_upload,
    refine_small_crates_nv12, resolve_refine_motion_axis,
};
use aavin_track::{ConveyorMotionDetector, CrateAccuracyRegulator, Detections};
use aavin_video::MappedCudaNv12;
use anyhow::{Context, Result, bail};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
struct ReplayOracle {
    demo_720p: ClipOracle,
    cctv_5mp_mkv: ClipOracle,
}

#[derive(Deserialize)]
struct ClipOracle {
    video_rel: String,
    fps: f64,
    frames_count: usize,
    logged_crates: Vec<LoggedCrateOracle>,
    frames: Vec<FrameOracle>,
}

#[derive(Deserialize)]
struct FrameOracle {
    frame_idx: usize,
    pass1: DetSet,
    pass2: DetSet,
    outcome: Outcome,
}

#[derive(Deserialize)]
struct DetSet {
    boxes: Vec<[f32; 4]>,
    scores: Vec<f32>,
    classes: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LoggedCrateOracle {
    dominant_id: String,
    verified_packets: i64,
    verdict: String,
    verdict_level: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Outcome {
    crates_in_view: usize,
    dominant_id: String,
    raw_optical_packets: i64,
    verified_packets: i64,
    expected_packets: i64,
    verdict: String,
    active_in_roi: bool,
    active_in_gate: bool,
    active_is_scanning: bool,
}

fn project_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("project root")
        .to_path_buf()
}

fn percentile(vals: &mut [f64], p: f64) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let idx = ((vals.len() - 1) as f64 * p).round() as usize;
    vals[idx.min(vals.len() - 1)]
}

fn read_frames_ffmpeg(
    video: &Path,
    width: usize,
    height: usize,
    max_frames: usize,
) -> Result<Vec<BgrImage>> {
    let mut child = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-i",
            &video.to_string_lossy(),
            "-frames:v",
            &max_frames.to_string(),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "bgr24",
            "-",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .context("spawn ffmpeg")?;
    let mut stdout = child.stdout.take().context("ffmpeg stdout")?;
    let frame_bytes = width * height * 3;
    let mut frames = Vec::with_capacity(max_frames);
    loop {
        if frames.len() >= max_frames {
            break;
        }
        let mut buf = vec![0u8; frame_bytes];
        match stdout.read_exact(&mut buf) {
            Ok(()) => frames.push(BgrImage {
                width,
                height,
                data: buf,
            }),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::ensure!(child.wait()?.success(), "ffmpeg failed");
    anyhow::ensure!(
        frames.len() == max_frames,
        "truncated clip: decoded {} of {max_frames}",
        frames.len()
    );
    Ok(frames)
}

fn probe_video_size(video: &Path) -> Result<(usize, usize)> {
    anyhow::ensure!(
        video.is_file(),
        "Missing prerequisite video file: {}",
        video.display()
    );
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0:s=x",
            &video.to_string_lossy(),
        ])
        .output()
        .with_context(|| format!("spawn ffprobe on {}", video.display()))?;
    anyhow::ensure!(
        out.status.success(),
        "ffprobe failed on {} (status {:?}): {}",
        video.display(),
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    let s = String::from_utf8_lossy(&out.stdout);
    let mut parts = s.trim().split('x');
    let w: usize = parts
        .next()
        .filter(|v| !v.is_empty())
        .with_context(|| format!("missing video width from ffprobe for {}", video.display()))?
        .parse()?;
    let h: usize = parts
        .next()
        .filter(|v| !v.is_empty())
        .with_context(|| format!("missing video height from ffprobe for {}", video.display()))?
        .parse()?;
    Ok((w, h))
}

#[derive(Debug, Clone)]
struct BenchCli {
    mode: String,
    strict: bool,
    strict_raw: bool,
    warmup_frames: usize,
    batched_tta_override: Option<bool>,
    axis_override: String,
    ort_lib: Option<PathBuf>,
    onnx: Option<PathBuf>,
    trt_cache: Option<PathBuf>,
    dyn_pass2_onnx: Option<PathBuf>,
    dyn_pass2_cache: Option<PathBuf>,
    json_report: Option<PathBuf>,
    clip_overrides: BTreeMap<String, PathBuf>,
}

impl BenchCli {
    fn parse(args: &[String]) -> Result<Self> {
        let mut cli = Self {
            mode: "all".to_string(),
            strict: false,
            strict_raw: false,
            warmup_frames: 5,
            batched_tta_override: None,
            axis_override: std::env::var("AAVIN_CONVEYOR_AXIS")
                .unwrap_or_else(|_| "auto".to_string()),
            ort_lib: None,
            onnx: None,
            trt_cache: None,
            dyn_pass2_onnx: None,
            dyn_pass2_cache: None,
            json_report: None,
            clip_overrides: BTreeMap::new(),
        };
        let mut mode_set = false;
        let mut i = 1usize;
        while i < args.len() {
            match args[i].as_str() {
                "--strict" => cli.strict = true,
                "--strict-raw" => {
                    cli.strict = true;
                    cli.strict_raw = true;
                }
                "--batched-tta" => cli.batched_tta_override = Some(true),
                "--no-batched-tta" => cli.batched_tta_override = Some(false),
                "--warmup-frames" => {
                    let val = args
                        .get(i + 1)
                        .context("missing value for --warmup-frames")?;
                    cli.warmup_frames = val.parse().context("invalid --warmup-frames")?;
                    i += 1;
                }
                "--axis" => {
                    cli.axis_override =
                        args.get(i + 1).context("missing value for --axis")?.clone();
                    i += 1;
                }
                "--ort-lib" => {
                    cli.ort_lib = Some(PathBuf::from(
                        args.get(i + 1).context("missing value for --ort-lib")?,
                    ));
                    i += 1;
                }
                "--onnx" => {
                    cli.onnx = Some(PathBuf::from(
                        args.get(i + 1).context("missing value for --onnx")?,
                    ));
                    i += 1;
                }
                "--trt-cache" => {
                    cli.trt_cache = Some(PathBuf::from(
                        args.get(i + 1).context("missing value for --trt-cache")?,
                    ));
                    i += 1;
                }
                "--dyn-pass2-onnx" => {
                    cli.dyn_pass2_onnx = Some(PathBuf::from(
                        args.get(i + 1)
                            .context("missing value for --dyn-pass2-onnx")?,
                    ));
                    i += 1;
                }
                "--dyn-pass2-cache" => {
                    cli.dyn_pass2_cache = Some(PathBuf::from(
                        args.get(i + 1)
                            .context("missing value for --dyn-pass2-cache")?,
                    ));
                    i += 1;
                }
                "--json-report" => {
                    cli.json_report = Some(PathBuf::from(
                        args.get(i + 1).context("missing value for --json-report")?,
                    ));
                    i += 1;
                }
                "--clip-path" => {
                    let spec = args
                        .get(i + 1)
                        .context("missing value for --clip-path (<name>=<path>)")?;
                    let (k, v) = spec
                        .split_once('=')
                        .context("--clip-path expects <name>=<path>")?;
                    cli.clip_overrides.insert(k.to_string(), PathBuf::from(v));
                    i += 1;
                }
                other if !other.starts_with('-') && !mode_set => {
                    cli.mode = other.to_string();
                    mode_set = true;
                }
                other => bail!("unknown argument: {other}"),
            }
            i += 1;
        }
        Ok(cli)
    }
}

fn verify_optional_sha256(path: &Path, env_var: &str) -> Result<()> {
    let Ok(expected) = std::env::var(env_var) else {
        return Ok(());
    };
    let expected = expected.trim().to_ascii_lowercase();
    if expected.is_empty() {
        return Ok(());
    }
    let out = Command::new("sha256sum")
        .arg(path)
        .output()
        .with_context(|| format!("run sha256sum on {}", path.display()))?;
    anyhow::ensure!(
        out.status.success(),
        "sha256sum failed on {}",
        path.display()
    );
    let actual = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    anyhow::ensure!(
        actual == expected,
        "checksum mismatch for {} ({env_var}): expected {expected}, got {actual}",
        path.display()
    );
    Ok(())
}

fn resolve_clip_video_path(
    root: &Path,
    name: &str,
    video_rel: &str,
    overrides: &BTreeMap<String, PathBuf>,
) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(p) = overrides.get(name) {
        candidates.push(p.clone());
    }
    if name == "cctv_5mp_mkv"
        && let Ok(env_p) = std::env::var("AAVIN_5MP_TEST_MKV")
        && !env_p.trim().is_empty()
    {
        candidates.push(PathBuf::from(env_p.trim()));
    }
    candidates.push(root.join(video_rel));
    if let Some(fname) = Path::new(video_rel).file_name() {
        candidates.push(
            root.join("recordings/session_2026-12-15_17-09-14")
                .join(fname),
        );
    }
    for cand in &candidates {
        if cand.is_file() {
            if name == "cctv_5mp_mkv" {
                verify_optional_sha256(cand, "AAVIN_5MP_TEST_MKV_SHA256")?;
            } else if name == "demo_720p" {
                verify_optional_sha256(cand, "AAVIN_DEMO_CLIP_SHA256")?;
            }
            return Ok(cand.clone());
        }
    }
    bail!(
        "Missing benchmark prerequisite clip '{name}'; checked: {}",
        candidates
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
}

fn outcomes_match_verified(got: &Outcome, exp: &Outcome) -> bool {
    got.crates_in_view == exp.crates_in_view
        && got.dominant_id == exp.dominant_id
        && got.verified_packets == exp.verified_packets
        && got.expected_packets == exp.expected_packets
        && got.verdict == exp.verdict
        && got.active_in_roi == exp.active_in_roi
        && got.active_in_gate == exp.active_in_gate
        && got.active_is_scanning == exp.active_is_scanning
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ClipGate {
    name: String,
    frames_total: usize,
    dom_match: usize,
    verified_match: usize,
    raw_exact_match: usize,
    dropped: usize,
    logged_match: bool,
    strict_ok: bool,
    raw_exact: bool,
}

#[derive(Debug, Clone, Serialize)]
struct BenchReport {
    status: String,
    error: Option<String>,
    mode: String,
    strict: bool,
    strict_raw: bool,
    requested_batched_tta: Option<bool>,
    actual_batched_tta: Option<bool>,
    batched_pairs: u64,
    primary_rechecks: u64,
    provider: Option<String>,
    ort_lib: String,
    onnx: String,
    onnx_sha256: Option<String>,
    dyn_pass2_onnx_sha256: Option<String>,
    dyn_pass2_onnx: Option<String>,
    strict_ok: bool,
    raw_exact: bool,
    clips: Vec<ClipGate>,
}

fn validate_requested_tta_config(
    batched_tta_override: Option<bool>,
    dyn_pass2_onnx: Option<&Path>,
) -> Result<()> {
    if batched_tta_override == Some(true) {
        let Some(path) = dyn_pass2_onnx else {
            bail!("--batched-tta requested, but no dynamic Pass-2 ONNX model path is configured");
        };
        if !path.is_file() {
            bail!(
                "--batched-tta requested, but dynamic Pass-2 ONNX model does not exist at {}",
                path.display()
            );
        }
    }
    Ok(())
}

fn validate_requested_tta_mode(
    batched_tta_override: Option<bool>,
    actual_batched_tta: bool,
    dyn_pass2_onnx: Option<&Path>,
) -> Result<()> {
    validate_requested_tta_config(batched_tta_override, dyn_pass2_onnx)?;
    match batched_tta_override {
        Some(true) if !actual_batched_tta => {
            let disp = dyn_pass2_onnx
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "<unset>".to_string());
            bail!(
                "--batched-tta requested, but InferenceEngine fell back to sequential inference (unusable dynamic Pass-2 ONNX at {disp})"
            );
        }
        Some(false) if actual_batched_tta => {
            bail!("--no-batched-tta requested, but InferenceEngine enabled batched TTA");
        }
        _ => Ok(()),
    }
}

fn evaluate_clip_gate(
    name: &str,
    frames_total: usize,
    dom_match: usize,
    verified_match: usize,
    raw_exact_match: usize,
    dropped: usize,
    logged_match: bool,
) -> ClipGate {
    let strict_ok = logged_match
        && frames_total > 0
        && dom_match == frames_total
        && verified_match == frames_total
        && dropped == 0;
    let raw_exact = frames_total > 0 && raw_exact_match == frames_total;
    ClipGate {
        name: name.to_string(),
        frames_total,
        dom_match,
        verified_match,
        raw_exact_match,
        dropped,
        logged_match,
        strict_ok,
        raw_exact,
    }
}

fn downscale_bgr_area(src: &BgrImage, dst_w: usize, dst_h: usize) -> BgrImage {
    if src.width == dst_w && src.height == dst_h {
        return src.clone();
    }
    let scale_x = src.width as f64 / dst_w as f64;
    let scale_y = src.height as f64 / dst_h as f64;
    let mut data = vec![0u8; dst_w * dst_h * 3];
    for dy in 0..dst_h {
        let sy0 = dy as f64 * scale_y;
        let sy1 = (dy + 1) as f64 * scale_y;
        let iy0 = sy0.floor() as usize;
        let iy1 = (sy1.ceil() as usize).min(src.height);
        for dx in 0..dst_w {
            let sx0 = dx as f64 * scale_x;
            let sx1 = (dx + 1) as f64 * scale_x;
            let ix0 = sx0.floor() as usize;
            let ix1 = (sx1.ceil() as usize).min(src.width);
            let mut b = 0.0f64;
            let mut g = 0.0f64;
            let mut r = 0.0f64;
            let mut wsum = 0.0f64;
            for sy in iy0..iy1 {
                let wy = (sy1.min((sy + 1) as f64) - sy0.max(sy as f64)).max(0.0);
                for sx in ix0..ix1 {
                    let wx = (sx1.min((sx + 1) as f64) - sx0.max(sx as f64)).max(0.0);
                    let w = wx * wy;
                    let px = src.pixel(sx, sy);
                    b += px[0] as f64 * w;
                    g += px[1] as f64 * w;
                    r += px[2] as f64 * w;
                    wsum += w;
                }
            }
            let inv = if wsum > 0.0 { 1.0 / wsum } else { 0.0 };
            let i = (dy * dst_w + dx) * 3;
            data[i] = (b * inv).round().clamp(0.0, 255.0) as u8;
            data[i + 1] = (g * inv).round().clamp(0.0, 255.0) as u8;
            data[i + 2] = (r * inv).round().clamp(0.0, 255.0) as u8;
        }
    }
    BgrImage {
        width: dst_w,
        height: dst_h,
        data,
    }
}

fn crate_pkt_counts(classes: &[i32]) -> (usize, usize) {
    let crates = classes.iter().filter(|&&c| c == 0 || c == 1).count();
    (crates, classes.len() - crates)
}

#[allow(clippy::too_many_arguments)]
fn step_pipeline_with_gray_slice(
    reg: &mut CrateAccuracyRegulator,
    motion: &mut ConveyorMotionDetector,
    dets: &Detections,
    img_w: usize,
    img_h: usize,
    fps: f64,
    raw_frame: Option<&BgrImage>,
    gray_160: Option<&[u8]>,
) -> (Outcome, Vec<LoggedCrateOracle>) {
    let mut seg_ws = aavin_track::SegmentationWorkspace::default();
    let mut pred_buf = Vec::with_capacity(16);
    let (crates, active_idx, _, _, _) = aavin_server::step_tracking_for_frame_with_workspace(
        dets,
        img_w,
        img_h,
        raw_frame,
        gray_160,
        reg,
        motion,
        "auto",
        0.20,
        false,
        1.0 / fps,
        &mut seg_ws,
        &mut pred_buf,
    );
    let crates_in_view = crates.len();
    let outcome = if let Some(active) = active_idx.map(|idx| &crates[idx]) {
        let ev = evaluate_crate_fields(
            &active.variant_counts,
            if active.dominant_id.is_empty() {
                None
            } else {
                Some(&active.dominant_id)
            },
            active.verified_packets,
            active.expected_packets,
            active.is_compensated,
            &active.regulation_note,
            active.is_scanning,
        );
        Outcome {
            crates_in_view,
            dominant_id: ev.dominant_id,
            raw_optical_packets: active.raw_optical_packets,
            verified_packets: ev.verified_packets,
            expected_packets: ev.expected_packets,
            verdict: ev.verdict,
            active_in_roi: active.in_roi,
            active_in_gate: active.in_center_gate,
            active_is_scanning: active.is_scanning,
        }
    } else {
        Outcome {
            crates_in_view: 0,
            dominant_id: "none".to_string(),
            raw_optical_packets: 0,
            verified_packets: 0,
            expected_packets: 24,
            verdict: "WAITING FOR CRATE ON CONVEYOR".to_string(),
            active_in_roi: false,
            active_in_gate: false,
            active_is_scanning: false,
        }
    };

    let mut logged = Vec::new();
    for ex in reg.collect_exited_crates(img_w, img_h, "auto", 6) {
        let ev = evaluate_crate_fields(
            &ex.variant_counts,
            Some(&ex.dominant_id),
            ex.verified_packets,
            ex.expected_packets,
            ex.is_compensated,
            &ex.regulation_note,
            false,
        );
        reg.mark_logged(Some(ex.track_id));
        logged.push(LoggedCrateOracle {
            dominant_id: ev.dominant_id,
            verified_packets: ev.verified_packets,
            verdict: ev.verdict,
            verdict_level: ev.verdict_level,
        });
    }
    (outcome, logged)
}

#[allow(clippy::too_many_arguments)]
fn step_pipeline(
    reg: &mut CrateAccuracyRegulator,
    motion: &mut ConveyorMotionDetector,
    dets: &Detections,
    img_w: usize,
    img_h: usize,
    fps: f64,
    raw_frame: Option<&BgrImage>,
    gray_160: Option<Vec<u8>>,
) -> (Outcome, Vec<LoggedCrateOracle>) {
    step_pipeline_with_gray_slice(
        reg,
        motion,
        dets,
        img_w,
        img_h,
        fps,
        raw_frame,
        gray_160.as_deref(),
    )
}

fn validate_clip(clip: &ClipOracle) -> Result<()> {
    anyhow::ensure!(
        clip.frames_count > 0 && clip.frames_count == clip.frames.len(),
        "invalid frame count"
    );
    for (idx, frame) in clip.frames.iter().enumerate() {
        anyhow::ensure!(frame.frame_idx == idx, "out of sequence at frame {idx}");
        for dets in [&frame.pass1, &frame.pass2] {
            anyhow::ensure!(
                dets.classes.len() == dets.boxes.len() && dets.scores.len() == dets.boxes.len(),
                "invalid detection lengths at frame {idx}"
            );
        }
    }
    Ok(())
}

fn run_oracle_clip(
    engine: Option<&mut InferenceEngine>,
    root: &Path,
    name: &str,
    clip: &ClipOracle,
    cli: &BenchCli,
) -> Result<ClipGate> {
    validate_clip(clip)?;
    let video_path = resolve_clip_video_path(root, name, &clip.video_rel, &cli.clip_overrides)?;
    let (vw, vh) = probe_video_size(&video_path)?;
    let raw_frames = read_frames_ffmpeg(&video_path, vw, vh, clip.frames_count)?;
    println!(
        "\n=== ORACLE REPLAY [{name}]: {} ({vw}x{vh}, {} frames) ===",
        video_path.display(),
        raw_frames.len()
    );

    // A) Pure Rust pipeline parity against Python's EXACT recorded pass2 detections (compare all fields)
    let mut reg_det = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut mot_det = ConveyorMotionDetector::new(1.2, 10);
    let mut outcomes_exact = 0usize;
    let mut logged_det = Vec::new();
    for (i, frame_raw) in raw_frames.iter().enumerate() {
        let norm = if vw > 1280 {
            downscale_bgr_area(frame_raw, 1280, 720)
        } else {
            frame_raw.clone()
        };
        let fo = &clip.frames[i];
        let p2 = Detections {
            boxes: fo.pass2.boxes.clone(),
            scores: fo.pass2.scores.clone(),
            classes: fo.pass2.classes.clone(),
        };
        let (out, l) = step_pipeline(
            &mut reg_det,
            &mut mot_det,
            &p2,
            norm.width,
            norm.height,
            clip.fps,
            Some(&norm),
            None,
        );
        if out == fo.outcome {
            outcomes_exact += 1;
        } else if outcomes_exact == i {
            println!(
                "  [oracle-det diff frame {i}]: got={out:?} exp={:?}",
                fo.outcome
            );
        }
        logged_det.extend(l);
    }
    println!(
        "  [A] Rust track/eval fed Python pass2: outcome_exact={}/{} | logged={} (exp {})",
        outcomes_exact,
        raw_frames.len(),
        logged_det.len(),
        clip.logged_crates.len()
    );

    anyhow::ensure!(
        outcomes_exact == clip.frames_count && logged_det == clip.logged_crates,
        "{name}: recorded detection replay changed, logs={logged_det:?}"
    );
    let Some(engine) = engine else {
        return Ok(evaluate_clip_gate(
            name,
            raw_frames.len(),
            raw_frames.len(),
            raw_frames.len(),
            outcomes_exact,
            0,
            true,
        ));
    };

    // Warm up inference / CUDA kernels cleanly on frame 0 before timing.
    if let Some(first_raw) = raw_frames.first() {
        let first_norm = if vw > 1280 {
            downscale_bgr_area(first_raw, 1280, 720)
        } else {
            first_raw.clone()
        };
        let first_hq = if vw > 1280 { Some(first_raw) } else { None };
        let is_cctv = name == "cctv_5mp_mkv";
        for _ in 0..cli.warmup_frames {
            let p1 = engine.predict_bgr(&first_norm, 0.40)?;
            let _ = refine_small_crates_bgr(
                engine,
                &first_norm,
                first_hq,
                &p1,
                &[],
                &BTreeMap::new(),
                RefineOptions {
                    conf_thresh: 0.40,
                    max_crops: 1,
                    enable_crop_enhance: false,
                    enable_tta: true,
                    allow_tta: true,
                    disable_refine: false,
                    roi_margin: 0.20,
                    motion_axis: resolve_refine_motion_axis(&cli.axis_override, is_cctv, "auto"),
                },
            )?;
        }
    }

    // B) Full end-to-end Rust TensorRT FP16 Pass-1 + Pass-2 + Track/Eval parity & latency
    let is_cctv = name == "cctv_5mp_mkv";
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut mot = ConveyorMotionDetector::new(1.2, 10);
    let mut p1_crate_match = 0usize;
    let mut p1_pkt_diffs = Vec::new();
    let mut p2_crate_match = 0usize;
    let mut p2_pkt_diffs = Vec::new();
    let mut outcome_dom_match = 0usize;
    let mut outcome_verified = 0usize;
    let mut outcome_exact = 0usize;
    let mut logged_rt = Vec::new();

    let mut t_p1 = Vec::new();
    let mut t_p2 = Vec::new();
    let mut t_track = Vec::new();
    let mut t_tot = Vec::new();
    engine.reset_bgr_upload_stats();
    engine.reset_stream_sync_count();
    let t_wall = Instant::now();

    for (i, frame_raw) in raw_frames.iter().enumerate() {
        let norm = if vw > 1280 {
            downscale_bgr_area(frame_raw, 1280, 720)
        } else {
            frame_raw.clone()
        };
        let hq = if vw > 1280 { Some(frame_raw) } else { None };
        let fo = &clip.frames[i];

        let t0 = Instant::now();
        let (p1, uploaded_base) = engine.predict_bgr_scoped(&norm, 0.40)?;
        let dt_p1 = t0.elapsed().as_secs_f64() * 1000.0;

        let (locked, hints) = reg.get_locked_and_dom_hints();
        let t1 = Instant::now();
        let p2 = refine_small_crates_bgr_with_upload(
            engine,
            &norm,
            hq,
            Some(&uploaded_base),
            &p1,
            &locked,
            &hints,
            RefineOptions {
                conf_thresh: 0.40,
                max_crops: 1,
                enable_crop_enhance: false,
                enable_tta: true,
                allow_tta: i % 2 == 0,
                disable_refine: false,
                roi_margin: 0.20,
                motion_axis: resolve_refine_motion_axis(
                    &cli.axis_override,
                    is_cctv,
                    &reg.motion_axis,
                ),
            },
        )?;
        let dt_p2 = t1.elapsed().as_secs_f64() * 1000.0;

        let t2 = Instant::now();
        let (out, l) = step_pipeline(
            &mut reg,
            &mut mot,
            &p2,
            norm.width,
            norm.height,
            clip.fps,
            Some(&norm),
            None,
        );
        let dt_tr = t2.elapsed().as_secs_f64() * 1000.0;
        let dt_all = t0.elapsed().as_secs_f64() * 1000.0;

        t_p1.push(dt_p1);
        t_p2.push(dt_p2);
        t_track.push(dt_tr);
        t_tot.push(dt_all);

        let (rc1, rp1) = crate_pkt_counts(&p1.classes);
        let (oc1, op1) = crate_pkt_counts(&fo.pass1.classes);
        if rc1 == oc1 {
            p1_crate_match += 1;
        }
        p1_pkt_diffs.push((rp1 as isize - op1 as isize).abs());

        let (rc2, rp2) = crate_pkt_counts(&p2.classes);
        let (oc2, op2) = crate_pkt_counts(&fo.pass2.classes);
        if rc2 == oc2 {
            p2_crate_match += 1;
        }
        p2_pkt_diffs.push((rp2 as isize - op2 as isize).abs());

        if out.dominant_id == fo.outcome.dominant_id {
            outcome_dom_match += 1;
        }
        if outcomes_match_verified(&out, &fo.outcome) {
            outcome_verified += 1;
        }
        if out == fo.outcome {
            outcome_exact += 1;
        }
        logged_rt.extend(l);
    }

    let wall_secs = t_wall.elapsed().as_secs_f64().max(1e-6);
    let n = raw_frames.len().max(1);
    let actual_fps = n as f64 / wall_secs;
    let dropped = clip.frames_count.saturating_sub(raw_frames.len());
    let mae = |v: &[isize]| v.iter().sum::<isize>() as f64 / n as f64;
    let mx = |v: &[isize]| v.iter().copied().max().unwrap_or(0);
    println!(
        "  [B] Rust E2E TRT FP16 (warmup={}): P1 crates={p1_crate_match}/{n} pkt_diff(mean={:.2}, max={}) | P2 crates={p2_crate_match}/{n} pkt_diff(mean={:.2}, max={})",
        cli.warmup_frames,
        mae(&p1_pkt_diffs),
        mx(&p1_pkt_diffs),
        mae(&p2_pkt_diffs),
        mx(&p2_pkt_diffs)
    );
    println!(
        "      outcome dom={outcome_dom_match}/{n} verified={outcome_verified}/{n} raw_exact={outcome_exact}/{n} dropped={dropped} | logged={} (exp {})",
        logged_rt.len(),
        clip.logged_crates.len()
    );
    if logged_rt != clip.logged_crates {
        println!(
            "      logged diff: got={logged_rt:?} exp={:?}",
            clip.logged_crates
        );
    }
    println!(
        "      latency ms (p50/p95/p99): Pass1={:.2}/{:.2}/{:.2} | Pass2+TTA={:.2}/{:.2}/{:.2} | Track+Flow={:.2}/{:.2}/{:.2} | Total={:.2}/{:.2}/{:.2} (median_fps={:.1}, actual_fps={actual_fps:.1})",
        percentile(&mut t_p1, 0.50),
        percentile(&mut t_p1, 0.95),
        percentile(&mut t_p1, 0.99),
        percentile(&mut t_p2, 0.50),
        percentile(&mut t_p2, 0.95),
        percentile(&mut t_p2, 0.99),
        percentile(&mut t_track, 0.50),
        percentile(&mut t_track, 0.95),
        percentile(&mut t_track, 0.99),
        percentile(&mut t_tot, 0.50),
        percentile(&mut t_tot, 0.95),
        percentile(&mut t_tot, 0.99),
        1000.0 / percentile(&mut t_tot, 0.50).max(0.01),
    );
    let (bgr_calls, bgr_bytes) = engine.bgr_upload_stats();
    println!(
        "      transfers: bgr_uploads={bgr_calls} ({:.2} MiB) | stream_syncs={}",
        bgr_bytes as f64 / (1024.0 * 1024.0),
        engine.stream_sync_count(),
    );
    let logged_match = logged_rt == clip.logged_crates;
    let gate = evaluate_clip_gate(
        name,
        n,
        outcome_dom_match,
        outcome_verified,
        outcome_exact,
        dropped,
        logged_match,
    );
    Ok(gate)
}

struct StopOnDrop(gst::Pipeline);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

fn run_nvdec_5mp_bench(
    engine: &mut InferenceEngine,
    root: &Path,
    clip: &ClipOracle,
    cli: &BenchCli,
) -> Result<ClipGate> {
    validate_clip(clip)?;
    gst::init()?;
    let video_path =
        resolve_clip_video_path(root, "cctv_5mp_mkv", &clip.video_rel, &cli.clip_overrides)?;
    let pipe_str = "filesrc name=input ! matroskademux ! h265parse ! nvh265dec ! video/x-raw(memory:CUDAMemory),format=NV12 ! appsink name=sink sync=false max-buffers=4 drop=false";
    let pipeline = gst::parse::launch(pipe_str)?
        .downcast::<gst::Pipeline>()
        .map_err(|_| anyhow::anyhow!("not a pipeline"))?;
    pipeline
        .by_name("input")
        .context("missing file source")?
        .set_property("location", video_path.to_str().context("invalid filename")?);
    let appsink = pipeline
        .by_name("sink")
        .context("missing appsink")?
        .downcast::<gst_app::AppSink>()
        .map_err(|_| anyhow::anyhow!("not an appsink"))?;
    let _stop = StopOnDrop(pipeline.clone());
    pipeline.set_state(gst::State::Playing)?;

    println!(
        "\n=== ZERO-COPY 5MP NVDEC BENCH (batched_tta={}, warmup={}) ===",
        engine.has_batched_tta(),
        cli.warmup_frames
    );
    let color = Nv12ColorSpec::default(); // Studio-range BT.601 matching OpenCV untagged MKV parity

    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut mot = ConveyorMotionDetector::new(1.2, 10);

    let mut t_p1 = Vec::new();
    let mut t_p2 = Vec::new();
    let mut t_mot = Vec::new();
    let mut t_tot = Vec::new();
    let mut p2_fired = 0usize;
    let mut p1_crate_match = 0usize;
    let mut p2_crate_match = 0usize;
    let mut p1_pkt_diffs = Vec::new();
    let mut p2_pkt_diffs = Vec::new();
    let mut frame_idx = 0usize;
    let mut dom_match = 0usize;
    let mut verified_match = 0usize;
    let mut exact = 0usize;
    let mut logged = Vec::new();
    let mut warmed = false;
    let mut t_wall = Instant::now();
    let mut motion_gray_scratch: Vec<u8> = Vec::with_capacity(MOTION_GRAY_LEN);

    while frame_idx < clip.frames_count {
        let Some(sample) = appsink.try_pull_sample(gst::ClockTime::from_seconds(3)) else {
            break;
        };
        let caps = sample.caps().context("missing caps")?;
        let info = gst_video::VideoInfo::from_caps(caps)?;
        if !warmed && cli.warmup_frames > 0 {
            let mapped = MappedCudaNv12::map(&sample, &info, color)?;
            let (y_p, ys, uv_p, uvs) = (
                mapped.y_ptr,
                mapped.y_stride,
                mapped.uv_ptr,
                mapped.uv_stride,
            );
            let (w, h) = (mapped.width, mapped.height);
            for _ in 0..cli.warmup_frames {
                let p1_w = engine.predict_nv12_device(
                    y_p,
                    ys,
                    uv_p,
                    uvs,
                    w,
                    h,
                    1280,
                    720,
                    color,
                    0.40,
                    Nv12ReadbackOptions {
                        readback_motion_gray: true,
                        readback_work_bgr: false,
                    },
                )?;
                let _ = engine.take_nv12_motion_gray_into(&mut motion_gray_scratch)?;
                let _ = refine_small_crates_nv12(
                    engine,
                    y_p,
                    ys,
                    uv_p,
                    uvs,
                    w as usize,
                    h as usize,
                    1280,
                    720,
                    color,
                    &p1_w,
                    &[],
                    &BTreeMap::new(),
                    RefineOptions {
                        conf_thresh: 0.40,
                        max_crops: 1,
                        enable_crop_enhance: false,
                        enable_tta: true,
                        allow_tta: true,
                        disable_refine: false,
                        roi_margin: 0.20,
                        motion_axis: resolve_refine_motion_axis(&cli.axis_override, true, "auto"),
                    },
                )?;
                engine.finish_nv12_frame()?;
            }
            warmed = true;
            engine.reset_stream_sync_count();
            t_wall = Instant::now();
        }
        let fo = &clip.frames[frame_idx];

        let t0 = Instant::now();
        let (p1, p2, has_gray, bgr, dt_p1, dt_p2, did_crop) = {
            let mapped = MappedCudaNv12::map(&sample, &info, color)?;
            let (y_p, ys, uv_p, uvs) = (
                mapped.y_ptr,
                mapped.y_stride,
                mapped.uv_ptr,
                mapped.uv_stride,
            );
            let (w, h) = (mapped.width, mapped.height);
            let p1 = engine.predict_nv12_device(
                y_p,
                ys,
                uv_p,
                uvs,
                w,
                h,
                1280,
                720,
                color,
                0.40,
                Nv12ReadbackOptions {
                    readback_motion_gray: true,
                    readback_work_bgr: false,
                },
            )?;
            let dt_p1 = t0.elapsed().as_secs_f64() * 1000.0;
            let has_gray = engine.take_nv12_motion_gray_into(&mut motion_gray_scratch)?;
            anyhow::ensure!(has_gray, "missing piggybacked NV12 motion gray");
            if !p1.is_empty() {
                engine
                    .enqueue_nv12_work_bgr_readback(y_p, ys, uv_p, uvs, w, h, 1280, 720, color)?;
            }

            let (locked, hints) = reg.get_locked_and_dom_hints();
            let t1 = Instant::now();
            let (p2, did_crop) = refine_small_crates_nv12(
                engine,
                y_p,
                ys,
                uv_p,
                uvs,
                w as usize,
                h as usize,
                1280,
                720,
                color,
                &p1,
                &locked,
                &hints,
                RefineOptions {
                    conf_thresh: 0.40,
                    max_crops: 1,
                    enable_crop_enhance: false,
                    enable_tta: true,
                    allow_tta: frame_idx.is_multiple_of(2),
                    disable_refine: false,
                    roi_margin: 0.20,
                    motion_axis: resolve_refine_motion_axis(
                        &cli.axis_override,
                        true,
                        &reg.motion_axis,
                    ),
                },
            )?;
            let dt_p2 = t1.elapsed().as_secs_f64() * 1000.0;

            let bgr = if p2.is_empty() {
                None
            } else {
                match engine.take_nv12_work_bgr(1280, 720)? {
                    Some(img) => Some(img),
                    None => Some(engine.extract_nv12_bgr_crop(
                        y_p, ys, uv_p, uvs, w, h, 0, 0, w, h, 1280, 720, color,
                    )?),
                }
            };
            engine.finish_nv12_frame()?;
            (p1, p2, has_gray, bgr, dt_p1, dt_p2, did_crop)
        };

        let t2 = Instant::now();
        let (out, events) = step_pipeline_with_gray_slice(
            &mut reg,
            &mut mot,
            &p2,
            1280,
            720,
            clip.fps,
            bgr.as_ref(),
            if has_gray {
                Some(motion_gray_scratch.as_slice())
            } else {
                None
            },
        );
        if out.dominant_id == fo.outcome.dominant_id {
            dom_match += 1;
        }
        if outcomes_match_verified(&out, &fo.outcome) {
            verified_match += 1;
        }
        exact += usize::from(out == fo.outcome);
        logged.extend(events);
        let dt_m = t2.elapsed().as_secs_f64() * 1000.0;
        let dt_all = t0.elapsed().as_secs_f64() * 1000.0;

        if did_crop {
            p2_fired += 1;
        }
        t_p1.push(dt_p1);
        t_p2.push(dt_p2);
        t_mot.push(dt_m);
        t_tot.push(dt_all);

        let (rc1, rp1) = crate_pkt_counts(&p1.classes);
        let (oc1, op1) = crate_pkt_counts(&fo.pass1.classes);
        if rc1 == oc1 {
            p1_crate_match += 1;
        }
        p1_pkt_diffs.push((rp1 as isize - op1 as isize).abs());

        let (rc2, rp2) = crate_pkt_counts(&p2.classes);
        let (oc2, op2) = crate_pkt_counts(&fo.pass2.classes);
        if rc2 == oc2 {
            p2_crate_match += 1;
        }
        p2_pkt_diffs.push((rp2 as isize - op2 as isize).abs());

        frame_idx += 1;
    }

    let wall_secs = t_wall.elapsed().as_secs_f64().max(1e-6);
    pipeline.set_state(gst::State::Null)?;
    let dropped = clip.frames_count.saturating_sub(frame_idx);
    anyhow::ensure!(
        frame_idx == clip.frames_count,
        "NVDEC stopped after {frame_idx} frames (dropped={dropped})"
    );
    let n = frame_idx;
    let actual_fps = n as f64 / wall_secs;
    println!(
        "  NVDEC outcomes dom={dom_match}/{n} verified={verified_match}/{n} raw_exact={exact}/{n}, logged={logged:?}"
    );
    let mae = |v: &[isize]| v.iter().sum::<isize>() as f64 / n as f64;
    let mx = |v: &[isize]| v.iter().copied().max().unwrap_or(0);
    println!(
        "  Decoded & processed {frame_idx} frames (dropped={dropped}, Pass-2 fired on {p2_fired}/{frame_idx})"
    );
    println!(
        "  Parity vs 5MP Python oracle: P1 crates={p1_crate_match}/{n} pkt_diff(mean={:.2}, max={}) | P2 crates={p2_crate_match}/{n} pkt_diff(mean={:.2}, max={})",
        mae(&p1_pkt_diffs),
        mx(&p1_pkt_diffs),
        mae(&p2_pkt_diffs),
        mx(&p2_pkt_diffs)
    );
    println!(
        "  Latency ms (p50/p95/p99): Pass1_NV12={:.2}/{:.2}/{:.2} | Pass2_NV12+TTA={:.2}/{:.2}/{:.2} | Motion+Track={:.2}/{:.2}/{:.2} | Total={:.2}/{:.2}/{:.2} (median_fps={:.1}, actual_fps={actual_fps:.1})",
        percentile(&mut t_p1, 0.50),
        percentile(&mut t_p1, 0.95),
        percentile(&mut t_p1, 0.99),
        percentile(&mut t_p2, 0.50),
        percentile(&mut t_p2, 0.95),
        percentile(&mut t_p2, 0.99),
        percentile(&mut t_mot, 0.50),
        percentile(&mut t_mot, 0.95),
        percentile(&mut t_mot, 0.99),
        percentile(&mut t_tot, 0.50),
        percentile(&mut t_tot, 0.95),
        percentile(&mut t_tot, 0.99),
        1000.0 / percentile(&mut t_tot, 0.50).max(0.01),
    );
    let logged_match = logged == clip.logged_crates;
    let gate = evaluate_clip_gate(
        "cctv_5mp_mkv_nvdec",
        n,
        dom_match,
        verified_match,
        exact,
        dropped,
        logged_match,
    );
    Ok(gate)
}

fn model_digest(path: &Path) -> Result<String> {
    let file =
        std::fs::File::open(path).with_context(|| format!("open model {}", path.display()))?;
    let output = Command::new("sha256sum")
        .stdin(file)
        .output()
        .context("run sha256sum")?;
    anyhow::ensure!(output.status.success(), "could not hash {}", path.display());
    let hex = std::str::from_utf8(&output.stdout)?
        .split_whitespace()
        .next()
        .unwrap_or("");
    anyhow::ensure!(
        hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid model digest"
    );
    Ok(hex.to_owned())
}

fn write_json_report(path: Option<&Path>, report: &BenchReport) -> Result<()> {
    use std::io::Write;
    let Some(path) = path else { return Ok(()) };
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let temp = parent.join(format!(
        ".bench-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mut file = std::fs::File::create_new(&temp)?;
    let result = (|| -> Result<()> {
        serde_json::to_writer_pretty(&mut file, report)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        std::fs::rename(&temp, path)?;
        std::fs::File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result.with_context(|| format!("publish benchmark evidence {}", path.display()))
}

fn main() -> Result<()> {
    let root = project_root();
    let args: Vec<String> = std::env::args().collect();
    let cli = BenchCli::parse(&args)?;

    let t_init = Instant::now();
    let mut cfg = EngineConfig::resolve_for_root(&root, cli.batched_tta_override);
    if let Some(ref p) = cli.ort_lib {
        cfg.ort_lib_path = p.clone();
    }
    if let Some(ref p) = cli.onnx {
        cfg.onnx_path = p.clone();
    }
    if let Some(ref p) = cli.trt_cache {
        cfg.trt_cache_dir = p.clone();
    }
    if cli.batched_tta_override != Some(false)
        && let Some(ref p) = cli.dyn_pass2_onnx
    {
        cfg.dyn_pass2_onnx = Some(p.clone());
    }
    if let Some(ref p) = cli.dyn_pass2_cache {
        cfg.dyn_pass2_cache_dir = Some(p.clone());
    }

    let mut report = BenchReport {
        status: "running".to_string(),
        error: None,
        mode: cli.mode.clone(),
        strict: cli.strict,
        strict_raw: cli.strict_raw,
        requested_batched_tta: cli.batched_tta_override,
        actual_batched_tta: None,
        batched_pairs: 0,
        primary_rechecks: 0,
        provider: None,
        ort_lib: cfg.ort_lib_path.display().to_string(),
        onnx: cfg.onnx_path.display().to_string(),
        onnx_sha256: None,
        dyn_pass2_onnx_sha256: None,
        dyn_pass2_onnx: cfg.dyn_pass2_onnx.as_ref().map(|p| p.display().to_string()),
        strict_ok: false,
        raw_exact: false,
        clips: Vec::new(),
    };

    let path = cli.json_report.as_deref();
    // Invalidate any previous successful run even if this run is interrupted.
    let initial = write_json_report(path, &report);
    let run = (|| -> Result<()> {
        if cli.mode != "replay" {
            report.onnx_sha256 = Some(model_digest(&cfg.onnx_path)?);
            report.dyn_pass2_onnx_sha256 = cfg
                .dyn_pass2_onnx
                .as_deref()
                .map(model_digest)
                .transpose()?;
        }
        let oracle: ReplayOracle = serde_json::from_str(&std::fs::read_to_string(
            root.join("rust_backend/fixtures/video_replay_oracle.json"),
        )?)?;
        if cli.mode == "replay" {
            report.clips.push(run_oracle_clip(
                None,
                &root,
                "demo_720p",
                &oracle.demo_720p,
                &cli,
            )?);
            report.clips.push(run_oracle_clip(
                None,
                &root,
                "cctv_5mp_mkv",
                &oracle.cctv_5mp_mkv,
                &cli,
            )?);
            report.strict_ok = report.clips.iter().all(|g| g.strict_ok);
            report.raw_exact = report.clips.iter().all(|g| g.raw_exact);
            return Ok(());
        }
        anyhow::ensure!(
            matches!(cli.mode.as_str(), "oracle" | "all" | "nvdec"),
            "expected replay, oracle, nvdec or all"
        );
        validate_requested_tta_config(cli.batched_tta_override, cfg.dyn_pass2_onnx.as_deref())?;
        let mut engine = InferenceEngine::new(&cfg)?;
        report.actual_batched_tta = Some(engine.has_batched_tta());
        report.provider = Some(engine.provider.display_label().to_string());
        validate_requested_tta_mode(
            cli.batched_tta_override,
            engine.has_batched_tta(),
            cfg.dyn_pass2_onnx.as_deref(),
        )?;
        println!(
            "Engine initialized: {} | batched_tta={} | ort={} | onnx={} | cache={} | init={:.3}s",
            engine.provider.display_label(),
            engine.has_batched_tta(),
            cfg.ort_lib_path.display(),
            cfg.onnx_path.display(),
            cfg.trt_cache_dir.display(),
            t_init.elapsed().as_secs_f64()
        );

        if cli.mode == "oracle" || cli.mode == "all" {
            report.clips.push(run_oracle_clip(
                Some(&mut engine),
                &root,
                "demo_720p",
                &oracle.demo_720p,
                &cli,
            )?);
            report.clips.push(run_oracle_clip(
                Some(&mut engine),
                &root,
                "cctv_5mp_mkv",
                &oracle.cctv_5mp_mkv,
                &cli,
            )?);
        }
        if cli.mode == "nvdec" || cli.mode == "all" {
            report.clips.push(run_nvdec_5mp_bench(
                &mut engine,
                &root,
                &oracle.cctv_5mp_mkv,
                &cli,
            )?);
        }
        let (pairs, rechecks) = engine.tta_stats();
        report.batched_pairs = pairs;
        report.primary_rechecks = rechecks;
        anyhow::ensure!(
            !cli.strict || cli.batched_tta_override != Some(true) || pairs > 0,
            "strict batched replay did not exercise any batched refinement pairs"
        );
        println!("Batched refinement pairs={pairs}, primary model checks={rechecks}");
        if let Some(clip) = report.clips.iter().find(|clip| !clip.logged_match) {
            bail!("{}: GPU crate log mismatch", clip.name);
        }
        let strict_ok = report.clips.iter().all(|g| g.strict_ok);
        let raw_exact = report.clips.iter().all(|g| g.raw_exact);
        report.strict_ok = strict_ok;
        report.raw_exact = raw_exact;

        if !raw_exact {
            eprintln!(
                "Note: raw single-frame optical packet counts differ from batch=1 Python fixture on at least one clip"
            );
        }
        anyhow::ensure!(
            !cli.strict || strict_ok,
            "strict GPU parity failed (verified outcome or crate log mismatch)"
        );
        anyhow::ensure!(
            !cli.strict_raw || raw_exact,
            "strict raw per-frame parity failed"
        );
        Ok(())
    })();
    report.status = if run.is_ok() { "passed" } else { "failed" }.into();
    report.error = run.as_ref().err().map(|e| format!("{e:#}"));
    let publication = write_json_report(path, &report).and(initial);
    match (run, publication) {
        (Err(e), Err(write)) => bail!("{e:#}, report error: {write:#}"),
        (result, output) => result.and(output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requested_batched_tta_rejects_missing_or_unusable_dyn_model() {
        assert!(validate_requested_tta_mode(Some(true), false, None).is_err());

        let missing = Path::new("/tmp/nonexistent_rfdetr_dyn_model.onnx");
        assert!(validate_requested_tta_mode(Some(true), false, Some(missing)).is_err());

        let dir = std::env::temp_dir().join(format!("aavin_bench_o02_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake_dyn = dir.join("rfdetr-nano-544-dyn.onnx");
        std::fs::write(&fake_dyn, b"corrupt-or-unusable-dyn-onnx").unwrap();

        // Even when the dyn file exists, silent fallback to sequential (actual=false) MUST fail!
        let fallback_err = validate_requested_tta_mode(Some(true), false, Some(&fake_dyn));
        assert!(fallback_err.is_err());

        // Valid batched TTA succeeds when actual=true and dyn model file exists.
        assert!(validate_requested_tta_mode(Some(true), true, Some(&fake_dyn)).is_ok());

        // Opt-out rejects unexpected batched TTA activation.
        assert!(validate_requested_tta_mode(Some(false), true, Some(&fake_dyn)).is_err());
        assert!(validate_requested_tta_mode(Some(false), false, None).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn strict_qualification_rejects_single_verified_discrepancy_and_keeps_strict_raw_separate() {
        // Even 1 frame verified mismatch out of 90 MUST fail strict qualification (no batched TTA waiver).
        let mismatch = evaluate_clip_gate("demo_720p", 90, 90, 89, 89, 0, true);
        assert!(!mismatch.strict_ok);
        assert!(!mismatch.raw_exact);

        // Verified parity passes strict_ok while raw_exact remains independent for --strict-raw.
        let verified_ok = evaluate_clip_gate("demo_720p", 90, 90, 90, 88, 0, true);
        assert!(verified_ok.strict_ok);
        assert!(!verified_ok.raw_exact);

        // Dropped frame or crate log mismatch always fails strict_ok.
        assert!(!evaluate_clip_gate("nvdec", 90, 90, 90, 90, 1, true).strict_ok);
        assert!(!evaluate_clip_gate("nvdec", 90, 90, 90, 90, 0, false).strict_ok);
    }

    #[test]
    fn cli_parses_json_report_and_batched_flags() {
        let args = vec![
            "aavin-bench".to_string(),
            "all".to_string(),
            "--strict".to_string(),
            "--batched-tta".to_string(),
            "--json-report".to_string(),
            "/tmp/bench.json".to_string(),
        ];
        let cli = BenchCli::parse(&args).unwrap();
        assert_eq!(cli.mode, "all");
        assert!(cli.strict);
        assert_eq!(cli.batched_tta_override, Some(true));
        assert_eq!(cli.json_report, Some(PathBuf::from("/tmp/bench.json")));
    }
}
