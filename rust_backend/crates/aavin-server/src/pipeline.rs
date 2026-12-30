use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aavin_core::{BgrImage, evaluate_crate_fields, py_round};
use aavin_infer::{
    EngineConfig, InferenceEngine, Nv12ColorSpec, Nv12ReadbackOptions, RefineOptions,
    refine_small_crates_bgr_with_upload, refine_small_crates_nv12,
};
use aavin_track::{
    ConveyorMotionDetector, CrateAccuracyRegulator, Detections, SegmentationWorkspace,
    SegmentedCrate, segment_crates_and_packets_with_workspace,
};
use aavin_video::{
    CrateOverlayItem, DEFAULT_HUD_HEIGHT, FramePayload, GstRTSPReader, HudOverlayInput,
    HudRenderer, MappedCudaNv12, MjpegEncoder, PacketOverlayItem, RtspConfig, SimulationSource,
    VideoFileConfig, VideoFileReader, WebcamReader, compute_work_dimensions, default_cctv_rtsp,
    has_cctv_credentials, mask_rtsp_url, record_gst_diagnostic,
};
use crossbeam_channel::Receiver;

use crate::state::{AdmissionOutcome, AppState, FrozenExit, ManualSlotOutcome, PipelineCmd};

const DEFAULT_WORK_W: usize = 1280;
const DEFAULT_WORK_H: usize = 720;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InferenceFailureDecision {
    pub prolonged_loss: bool,
    pub should_reinit: bool,
    pub exhausted: bool,
}

#[derive(Debug, Clone)]
pub struct InferenceRecoveryTracker {
    prolonged_threshold: u32,
    max_reinit_attempts: u32,
    consecutive_failures: u32,
    reinit_attempts: u32,
    prolonged_notified: bool,
}

impl InferenceRecoveryTracker {
    pub fn new(prolonged_threshold: u32, max_reinit_attempts: u32) -> Self {
        Self {
            prolonged_threshold: prolonged_threshold.max(1),
            max_reinit_attempts: max_reinit_attempts.max(1),
            consecutive_failures: 0,
            reinit_attempts: 0,
            prolonged_notified: false,
        }
    }

    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    pub fn reinit_attempts(&self) -> u32 {
        self.reinit_attempts
    }

    pub fn on_success(&mut self) {
        self.consecutive_failures = 0;
        self.reinit_attempts = 0;
        self.prolonged_notified = false;
    }

    pub fn on_failure(&mut self) -> InferenceFailureDecision {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let prolonged = self.consecutive_failures >= self.prolonged_threshold;
        if prolonged && !self.prolonged_notified {
            self.prolonged_notified = true;
        }
        let should_reinit = prolonged && self.reinit_attempts < self.max_reinit_attempts;
        InferenceFailureDecision {
            prolonged_loss: prolonged,
            should_reinit,
            exhausted: prolonged && self.reinit_attempts >= self.max_reinit_attempts,
        }
    }

    pub fn record_reinit_success(&mut self) {
        self.consecutive_failures = 0;
        self.reinit_attempts = self.reinit_attempts.saturating_add(1);
        self.prolonged_notified = false;
    }

    pub fn record_reinit_failure(&mut self) -> InferenceFailureDecision {
        self.reinit_attempts = self.reinit_attempts.saturating_add(1);
        InferenceFailureDecision {
            prolonged_loss: true,
            should_reinit: false,
            exhausted: self.reinit_attempts >= self.max_reinit_attempts,
        }
    }
}

fn build_engine_config(state: &AppState) -> EngineConfig {
    EngineConfig {
        ort_lib_path: state.cfg.ort_lib_path.clone(),
        onnx_path: state.cfg.onnx_path.clone(),
        trt_cache_dir: state.cfg.trt_cache_dir.clone(),
        dyn_pass2_onnx: state.cfg.dyn_pass2_onnx.clone(),
        dyn_pass2_cache_dir: state.cfg.dyn_pass2_cache_dir.clone(),
        device_id: state.cfg.device_id,
    }
}

fn source_state_for_opened(active: &ActiveSource, pipe_status: &str) -> String {
    if pipe_status == "STANDBY" && matches!(active, ActiveSource::Unavailable) {
        "standby".to_string()
    } else if matches!(active, ActiveSource::Unavailable) {
        "error".to_string()
    } else {
        "opening".to_string()
    }
}

#[inline]
pub(crate) fn initial_frame_validity(no_infer: bool) -> bool {
    no_infer
}
pub fn should_allow_tta(processed_frame_idx: u64) -> bool {
    processed_frame_idx.is_multiple_of(2)
}

/// Compute inspection gate coordinates relative to the active frame's working dimensions.
pub fn compute_gate_coords(work_w: usize, work_h: usize) -> (f64, f64) {
    (work_w as f64 * 0.50, work_h as f64 * 0.52)
}

/// Run segmentation, tracker regulation, motion estimation, and gate selection using a frame's
/// true `(work_w, work_h)` coordinate space so software-decoded non-720p videos align consistently.
#[allow(clippy::too_many_arguments)]
pub fn step_tracking_for_frame(
    dets: &Detections,
    work_w: usize,
    work_h: usize,
    host_bgr_opt: Option<&BgrImage>,
    gray_160_opt: Option<Vec<u8>>,
    reg: &mut CrateAccuracyRegulator,
    motion: &mut ConveyorMotionDetector,
    roi_margin: f64,
    enable_compensation: bool,
    dt_inv: f64,
) -> (Vec<SegmentedCrate>, Option<usize>, String, f64, f64) {
    step_tracking_for_frame_core(
        dets,
        work_w,
        work_h,
        host_bgr_opt,
        gray_160_opt,
        None,
        reg,
        motion,
        "auto",
        roi_margin,
        enable_compensation,
        dt_inv,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn step_tracking_for_frame_with_axis(
    dets: &Detections,
    work_w: usize,
    work_h: usize,
    host_bgr_opt: Option<&BgrImage>,
    gray_160_opt: Option<Vec<u8>>,
    reg: &mut CrateAccuracyRegulator,
    motion: &mut ConveyorMotionDetector,
    axis_hint: &str,
    roi_margin: f64,
    enable_compensation: bool,
    dt_inv: f64,
) -> (Vec<SegmentedCrate>, Option<usize>, String, f64, f64) {
    step_tracking_for_frame_core(
        dets,
        work_w,
        work_h,
        host_bgr_opt,
        gray_160_opt,
        None,
        reg,
        motion,
        axis_hint,
        roi_margin,
        enable_compensation,
        dt_inv,
    )
}

/// Borrow a caller-owned reusable 160x120 grayscale slice for optical-flow updates
/// without per-frame heap allocation.
#[allow(clippy::too_many_arguments)]
pub fn step_tracking_for_frame_with_gray_slice(
    dets: &Detections,
    work_w: usize,
    work_h: usize,
    host_bgr_opt: Option<&BgrImage>,
    gray_160_slice: Option<&[u8]>,
    reg: &mut CrateAccuracyRegulator,
    motion: &mut ConveyorMotionDetector,
    axis_hint: &str,
    roi_margin: f64,
    enable_compensation: bool,
    dt_inv: f64,
) -> (Vec<SegmentedCrate>, Option<usize>, String, f64, f64) {
    let mut seg_ws = SegmentationWorkspace::default();
    let mut pred_buf = Vec::new();
    step_tracking_for_frame_core_with_ws(
        dets,
        work_w,
        work_h,
        host_bgr_opt,
        None,
        gray_160_slice,
        reg,
        motion,
        axis_hint,
        roi_margin,
        enable_compensation,
        dt_inv,
        &mut seg_ws,
        &mut pred_buf,
    )
}

/// Zero-alloc variant reusing caller-owned segmentation & predicted-center scratch buffers.
#[allow(clippy::too_many_arguments)]
pub fn step_tracking_for_frame_with_workspace(
    dets: &Detections,
    work_w: usize,
    work_h: usize,
    host_bgr_opt: Option<&BgrImage>,
    gray_160_slice: Option<&[u8]>,
    reg: &mut CrateAccuracyRegulator,
    motion: &mut ConveyorMotionDetector,
    axis_hint: &str,
    roi_margin: f64,
    enable_compensation: bool,
    dt_inv: f64,
    seg_ws: &mut SegmentationWorkspace,
    pred_buf: &mut Vec<(i64, (f64, f64))>,
) -> (Vec<SegmentedCrate>, Option<usize>, String, f64, f64) {
    step_tracking_for_frame_core_with_ws(
        dets,
        work_w,
        work_h,
        host_bgr_opt,
        None,
        gray_160_slice,
        reg,
        motion,
        axis_hint,
        roi_margin,
        enable_compensation,
        dt_inv,
        seg_ws,
        pred_buf,
    )
}

#[allow(clippy::too_many_arguments)]
fn step_tracking_for_frame_core(
    dets: &Detections,
    work_w: usize,
    work_h: usize,
    host_bgr_opt: Option<&BgrImage>,
    gray_160_opt: Option<Vec<u8>>,
    gray_160_slice: Option<&[u8]>,
    reg: &mut CrateAccuracyRegulator,
    motion: &mut ConveyorMotionDetector,
    axis_hint: &str,
    roi_margin: f64,
    enable_compensation: bool,
    dt_inv: f64,
) -> (Vec<SegmentedCrate>, Option<usize>, String, f64, f64) {
    let mut seg_ws = SegmentationWorkspace::default();
    let mut pred_buf = Vec::new();
    step_tracking_for_frame_core_with_ws(
        dets,
        work_w,
        work_h,
        host_bgr_opt,
        gray_160_opt,
        gray_160_slice,
        reg,
        motion,
        axis_hint,
        roi_margin,
        enable_compensation,
        dt_inv,
        &mut seg_ws,
        &mut pred_buf,
    )
}

#[allow(clippy::too_many_arguments)]
fn step_tracking_for_frame_core_with_ws(
    dets: &Detections,
    work_w: usize,
    work_h: usize,
    host_bgr_opt: Option<&BgrImage>,
    gray_160_opt: Option<Vec<u8>>,
    gray_160_slice: Option<&[u8]>,
    reg: &mut CrateAccuracyRegulator,
    motion: &mut ConveyorMotionDetector,
    axis_hint: &str,
    roi_margin: f64,
    enable_compensation: bool,
    dt_inv: f64,
    seg_ws: &mut SegmentationWorkspace,
    pred_buf: &mut Vec<(i64, (f64, f64))>,
) -> (Vec<SegmentedCrate>, Option<usize>, String, f64, f64) {
    let hud_h = (DEFAULT_HUD_HEIGHT as i32).min((work_h as i32 / 4).max(1));
    let (ref_w, ref_h) = reg.get_reference_crate_size();
    reg.fill_predicted_crate_centers(pred_buf);
    let split_axis_hint = if axis_hint == "horizontal" || axis_hint == "vertical" {
        axis_hint
    } else if reg.motion_axis == "horizontal" || reg.motion_axis == "vertical" {
        reg.motion_axis.as_str()
    } else {
        "auto"
    };
    let mut crates = segment_crates_and_packets_with_workspace(
        &dets.boxes,
        &dets.scores,
        &dets.classes,
        work_w,
        work_h,
        hud_h,
        split_axis_hint,
        ref_w,
        ref_h,
        host_bgr_opt,
        Some(pred_buf.as_slice()),
        seg_ws,
    );
    let (disps, vecs) = reg.update_and_regulate(
        &mut crates,
        work_w,
        work_h,
        axis_hint,
        roi_margin,
        enable_compensation,
    );
    if let Some(g_slice) = gray_160_slice {
        let _ = motion.update_gray_160x120_slice(
            g_slice,
            work_w,
            work_h,
            &disps,
            Some(dt_inv),
            Some(&vecs),
        );
    } else if let Some(g) = gray_160_opt {
        let _ = motion.update_gray_160x120(g, work_w, work_h, &disps, Some(dt_inv), Some(&vecs));
    } else if let Some(bgr) = host_bgr_opt {
        let _ = motion.update(bgr, &disps, Some(dt_inv), Some(&vecs));
    }
    let axis = reg.motion_axis.clone();
    let (gate_x, gate_y) = compute_gate_coords(work_w, work_h);
    let active_idx = select_active_crate_idx(&crates, &axis, gate_x, gate_y);
    (crates, active_idx, axis, gate_x, gate_y)
}

enum ActiveSource {
    Unavailable,
    Rtsp(GstRTSPReader),
    File {
        reader: VideoFileReader,
        last_epoch: u64,
    },
    Webcam(WebcamReader),
    Sim(SimulationSource),
}

impl ActiveSource {
    fn is_production_eligible(&self) -> bool {
        matches!(self, Self::Rtsp(_) | Self::Webcam(_))
    }

    fn stop(&mut self) {
        match self {
            Self::Rtsp(r) => r.stop(),
            Self::File { reader, .. } => reader.stop(),
            Self::Webcam(w) => w.stop(),
            Self::Sim(_) | Self::Unavailable => {}
        }
    }
}

pub struct VisionPipeline {
    handle: Option<JoinHandle<()>>,
}

impl VisionPipeline {
    pub fn start(
        state: Arc<AppState>,
        cmd_rx: Receiver<PipelineCmd>,
        encoder: MjpegEncoder,
    ) -> anyhow::Result<Self> {
        state.pipeline_started.store(true, Ordering::Release);
        let st_guard = Arc::clone(&state);
        let handle = thread::Builder::new()
            .name("VisionPipeline".to_string())
            .spawn(move || run_pipeline_loop(st_guard, cmd_rx, encoder))
            .map_err(|e| {
                state.pipeline_exited.store(true, Ordering::Release);
                *state
                    .pipeline_error
                    .lock()
                    .unwrap_or_else(|l| l.into_inner()) =
                    Some(format!("Failed to spawn VisionPipeline thread: {e}"));
                anyhow::anyhow!("Failed to spawn VisionPipeline thread: {e}")
            })?;
        Ok(Self {
            handle: Some(handle),
        })
    }

    pub fn join(&mut self) -> anyhow::Result<()> {
        if let Some(h) = self.handle.take()
            && h.join().is_err()
        {
            anyhow::bail!("VisionPipeline thread panicked");
        }
        Ok(())
    }
}

pub fn flush_auto_log_exits(
    state: &AppState,
    reg: &mut CrateAccuracyRegulator,
    fallback_frame: Option<&BgrImage>,
    img_w: usize,
    img_h: usize,
    shift_epoch: u64,
    session_id: u64,
) -> anyhow::Result<()> {
    flush_auto_log_exits_with_dir(
        state,
        reg,
        fallback_frame,
        img_w,
        img_h,
        shift_epoch,
        session_id,
        "auto",
    )
}

#[allow(clippy::too_many_arguments)]
pub fn flush_auto_log_exits_with_dir(
    state: &AppState,
    reg: &mut CrateAccuracyRegulator,
    fallback_frame: Option<&BgrImage>,
    img_w: usize,
    img_h: usize,
    shift_epoch: u64,
    session_id: u64,
    belt_direction: &str,
) -> anyhow::Result<()> {
    let mut frozen_queue: Vec<FrozenExit> = reg
        .collect_exited_crates(img_w, img_h, belt_direction, 6)
        .into_iter()
        .map(|ex| state.freeze_exit(shift_epoch, session_id, ex, fallback_frame, None))
        .collect();
    flush_frozen_queue_inner(state, reg, &mut frozen_queue, true)
}

/// Freeze qualified exits once per detection, perform bounded retries under shutdown,
/// and persist an explicit unresolved audit record if admission remains blocked.
#[allow(clippy::too_many_arguments)]
pub fn flush_exits_with_shutdown_policy(
    state: &AppState,
    reg: &mut CrateAccuracyRegulator,
    fallback_frame: Option<&BgrImage>,
    img_w: usize,
    img_h: usize,
    shift_epoch: u64,
    session_id: u64,
    belt_direction: &str,
) -> anyhow::Result<()> {
    let mut frozen_queue: Vec<FrozenExit> = reg
        .collect_exited_crates(img_w, img_h, belt_direction, 6)
        .into_iter()
        .map(|ex| state.freeze_exit(shift_epoch, session_id, ex, fallback_frame, None))
        .collect();
    flush_frozen_queue_inner(state, reg, &mut frozen_queue, true)
}

fn flush_frozen_queue_inner(
    state: &AppState,
    reg: &mut CrateAccuracyRegulator,
    frozen_queue: &mut Vec<FrozenExit>,
    wait_on_pending_manual: bool,
) -> anyhow::Result<()> {
    let mut idx = 0usize;
    while idx < frozen_queue.len() {
        let tid = frozen_queue[idx].exit.track_id;
        match state.stage_frozen_exit(&frozen_queue[idx]) {
            Ok(AdmissionOutcome::Admitted(_)) | Ok(AdmissionOutcome::DuplicateTrack) => {
                frozen_queue.remove(idx);
                reg.mark_logged(Some(tid));
            }
            Ok(AdmissionOutcome::StaleEpoch) => {
                frozen_queue.remove(idx);
            }
            Ok(AdmissionOutcome::PendingManual(slot)) => {
                if !wait_on_pending_manual {
                    if slot.current() == ManualSlotOutcome::Committed {
                        frozen_queue.remove(idx);
                        reg.mark_logged(Some(tid));
                    } else if slot.current() == ManualSlotOutcome::Pending {
                        idx += 1;
                    }
                    continue;
                }
                match slot.wait_resolved(&state.shutting_down) {
                    ManualSlotOutcome::Committed => {
                        frozen_queue.remove(idx);
                        reg.mark_logged(Some(tid));
                    }
                    ManualSlotOutcome::Failed | ManualSlotOutcome::StaleEpoch => {
                        // Loop immediately on the same `idx`: stage_frozen_exit will now
                        // either admit the automatic exit or reject StaleEpoch cleanly.
                    }
                    ManualSlotOutcome::Pending => {
                        // Only possible if shutting_down became true while manual is still pending.
                        if state.shutting_down.load(Ordering::Acquire) {
                            let rem: Vec<FrozenExit> = frozen_queue.drain(idx..).collect();
                            let _ = state.record_unresolved_shutdown_exits_batch(
                                &rem,
                                "shutdown occurred while competing manual inspection was pending",
                            );
                            anyhow::bail!(
                                "Shutdown occurred while competing manual inspection was pending"
                            );
                        }
                    }
                }
            }
            Err(err) => {
                if state.shutting_down.load(Ordering::Acquire) {
                    let mut last_err = err.to_string();
                    let mut attempts = 0usize;
                    while attempts < 2
                        && state.remaining_sql_shutdown_budget() >= Duration::from_millis(250)
                    {
                        attempts += 1;
                        let _ = state.flush_staging_to_outbox();
                        let _ = state.drain_one();
                        match state.stage_frozen_exit(&frozen_queue[idx]) {
                            Ok(AdmissionOutcome::Admitted(_))
                            | Ok(AdmissionOutcome::DuplicateTrack) => {
                                frozen_queue.remove(idx);
                                reg.mark_logged(Some(tid));
                                last_err.clear();
                                break;
                            }
                            Ok(AdmissionOutcome::StaleEpoch) => {
                                frozen_queue.remove(idx);
                                last_err.clear();
                                break;
                            }
                            Ok(AdmissionOutcome::PendingManual(slot)) => {
                                if slot.wait_resolved(&state.shutting_down)
                                    == ManualSlotOutcome::Committed
                                {
                                    frozen_queue.remove(idx);
                                    reg.mark_logged(Some(tid));
                                    last_err.clear();
                                    break;
                                }
                                last_err = "competing manual inspection still pending".to_string();
                            }
                            Err(retry_err) => {
                                last_err = retry_err.to_string();
                                if state.remaining_sql_shutdown_budget()
                                    >= Duration::from_millis(400)
                                {
                                    thread::sleep(Duration::from_millis(50));
                                }
                            }
                        }
                    }
                    if !last_err.is_empty() {
                        let rem: Vec<FrozenExit> = frozen_queue.drain(idx..).collect();
                        if let Err(fb_err) =
                            state.record_unresolved_shutdown_exits_batch(&rem, &last_err)
                        {
                            last_err = format!(
                                "{last_err}; emergency fallback write also failed: {fb_err:#}"
                            );
                        }
                        anyhow::bail!(
                            "Journal admission failed across bounded shutdown retries: {last_err}"
                        );
                    }
                } else {
                    return Err(err);
                }
            }
        }
    }
    Ok(())
}

struct PipelineExitGuard {
    state: Arc<AppState>,
}

impl Drop for PipelineExitGuard {
    fn drop(&mut self) {
        if !self.state.shutting_down.load(Ordering::Acquire) {
            self.state.pipeline_exited.store(true, Ordering::Release);
            // Keep this signal for late subscribers during startup.
            self.state.shutdown_tx.send_replace(true);
        }
        self.state.notify_pipeline_exited();
        self.state.wake_persistence_worker();
    }
}

fn is_allowed_video_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp4" | "avi" | "mov" | "mkv" | "webm" | "ts" | "m4v"
            )
        })
        .unwrap_or(false)
}

/// Resolve an upload filename safely inside `upload_dir` (rejects traversal & non-video files).
pub fn resolve_upload_file(upload_dir: &Path, raw_name: &str) -> Option<PathBuf> {
    if raw_name.is_empty()
        || raw_name.contains('\0')
        || raw_name.contains('/')
        || raw_name.contains('\\')
        || raw_name.contains("..")
    {
        return None;
    }
    let rel = Path::new(raw_name);
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) || !is_allowed_video_ext(rel) {
        return None;
    }
    let root = std::fs::canonicalize(upload_dir).ok()?;
    let candidate = std::fs::canonicalize(root.join(rel)).ok()?;
    if !candidate.starts_with(&root) || !candidate.is_file() {
        return None;
    }
    Some(candidate)
}

fn open_source(
    source_id: &str,
    upload_dir: &Path,
    max_fps: Option<f64>,
    video_max_loops: Option<u64>,
    prefer_nvdec: bool,
) -> Result<(ActiveSource, String, String, String), String> {
    let trimmed = source_id.trim();
    let lower = trimmed.to_ascii_lowercase();

    if lower == "-1" || lower == "sim" || lower == "simulation" {
        let fps = max_fps.unwrap_or(25.0).clamp(1.0, 60.0);
        return Ok((
            ActiveSource::Sim(SimulationSource::new(DEFAULT_WORK_W, DEFAULT_WORK_H, fps)),
            "-1".to_string(),
            "Simulation (Continuous Conveyor Stream)".to_string(),
            "SIM".to_string(),
        ));
    }

    if matches!(lower.as_str(), "cctv" | "rtsp" | "network" | "hipc")
        || lower.starts_with("rtsp://")
    {
        let is_alias = matches!(lower.as_str(), "cctv" | "rtsp" | "network" | "hipc");
        let url = if is_alias {
            default_cctv_rtsp()
        } else {
            trimmed.to_string()
        };
        if is_alias && !has_cctv_credentials(&url) {
            return Err(
                "CCTV credentials not configured: set AAVIN_CCTV_RTSP or AAVIN_CCTV_PASS"
                    .to_string(),
            );
        }
        let masked = mask_rtsp_url(&url);
        let stored_index = if is_alias {
            "cctv".to_string()
        } else {
            masked.clone()
        };
        let reader = GstRTSPReader::start(url, RtspConfig::default())
            .map_err(|e| format!("RTSP reader failed to start: {e:#}"))?;
        return Ok((
            ActiveSource::Rtsp(reader),
            stored_index,
            format!("CCTV RTSP ({masked})"),
            "LIVE".to_string(),
        ));
    }

    if let Some(fname) = trimmed.strip_prefix("file:") {
        let path = resolve_upload_file(upload_dir, fname)
            .ok_or_else(|| format!("Video file not found or invalid path: {fname}"))?;
        let reader = VideoFileReader::start(
            path.clone(),
            VideoFileConfig {
                paced: true,
                max_loops: video_max_loops,
                prefer_nvdec,
            },
        )
        .map_err(|e| format!("Video file reader failed to start: {e:#}"))?;
        return Ok((
            ActiveSource::File {
                reader,
                last_epoch: 0,
            },
            format!("file:{fname}"),
            format!("Video Loop: {fname}"),
            "REPLAY".to_string(),
        ));
    }

    if let Ok(idx) = trimmed.parse::<u32>() {
        let reader = WebcamReader::start(idx, DEFAULT_WORK_W as u32, DEFAULT_WORK_H as u32)
            .map_err(|e| format!("Webcam reader failed to start: {e:#}"))?;
        return Ok((
            ActiveSource::Webcam(reader),
            idx.to_string(),
            format!("Hardware Camera {idx} (/dev/video{idx})"),
            "STANDBY".to_string(),
        ));
    }

    Err(format!("Unsupported camera source: '{trimmed}'"))
}

fn run_pipeline_loop(
    state: Arc<AppState>,
    cmd_rx: Receiver<PipelineCmd>,
    mut encoder: MjpegEncoder,
) {
    let _exit_guard = PipelineExitGuard {
        state: Arc::clone(&state),
    };

    let mut engine = if state.cfg.no_infer {
        None
    } else {
        let ecfg = build_engine_config(&state);
        match InferenceEngine::new(&ecfg) {
            Ok(eng) => {
                let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                rt.model_mode = eng.provider.display_label().to_string();
                rt.inference_provider = format!("{:?}", eng.provider);
                rt.gpu_pipeline = if eng.has_batched_tta() {
                    "cuda_nv12_zero_copy_b2_tta".to_string()
                } else {
                    "cuda_nv12_zero_copy".to_string()
                };
                Some(eng)
            }
            Err(e) => {
                let msg = format!("InferenceEngine init failed: {e:#}");
                record_gst_diagnostic(&msg);
                {
                    let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                    rt.model_mode = format!("ERROR: {e}");
                    rt.inference_provider = "error".to_string();
                    rt.current_frame.pipeline_status = "ERROR".to_string();
                    rt.current_frame.decode_mode = "ERROR".to_string();
                    rt.current_frame.has_crate = false;
                }
                *state
                    .pipeline_error
                    .lock()
                    .unwrap_or_else(|l| l.into_inner()) = Some(msg);
                // Bounded retry (up to cfg.infer_init_max_retries attempts spaced by cfg.infer_init_retry_delay)
                // while keeping /livez=200 & /healthz=503 until exhausted.
                let mut recovered: Option<InferenceEngine> = None;
                let mut init_retries = 0u32;
                let mut last_attempt = Instant::now();
                let mut shutdown_requested = false;
                if state.cfg.infer_init_max_retries == 0 {
                    state.fatal_inference_exit.store(true, Ordering::Release);
                    state.request_shutdown();
                    shutdown_requested = true;
                }
                while !shutdown_requested && !state.shutting_down.load(Ordering::Acquire) {
                    if init_retries < state.cfg.infer_init_max_retries
                        && last_attempt.elapsed() >= state.cfg.infer_init_retry_delay
                    {
                        init_retries += 1;
                        last_attempt = Instant::now();
                        match InferenceEngine::new(&build_engine_config(&state)) {
                            Ok(eng) => {
                                {
                                    let mut rt =
                                        state.runtime.lock().unwrap_or_else(|l| l.into_inner());
                                    rt.model_mode = eng.provider.display_label().to_string();
                                    rt.inference_provider = format!("{:?}", eng.provider);
                                    rt.gpu_pipeline = if eng.has_batched_tta() {
                                        "cuda_nv12_zero_copy_b2_tta".to_string()
                                    } else {
                                        "cuda_nv12_zero_copy".to_string()
                                    };
                                }
                                *state
                                    .pipeline_error
                                    .lock()
                                    .unwrap_or_else(|l| l.into_inner()) = None;
                                recovered = Some(eng);
                                break;
                            }
                            Err(retry_err) => {
                                let rmsg = format!(
                                    "InferenceEngine retry {init_retries}/{} failed: {retry_err:#}",
                                    state.cfg.infer_init_max_retries
                                );
                                record_gst_diagnostic(&rmsg);
                                *state
                                    .pipeline_error
                                    .lock()
                                    .unwrap_or_else(|l| l.into_inner()) = Some(rmsg);
                                if init_retries >= state.cfg.infer_init_max_retries {
                                    state.fatal_inference_exit.store(true, Ordering::Release);
                                    state.request_shutdown();
                                    shutdown_requested = true;
                                    break;
                                }
                            }
                        }
                    }
                    let cmd = match cmd_rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(cmd) => cmd,
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                        Err(_) => {
                            shutdown_requested = true;
                            break;
                        }
                    };
                    match cmd {
                        PipelineCmd::Shutdown => {
                            shutdown_requested = true;
                            break;
                        }
                        PipelineCmd::SwitchSource { reply, .. } => {
                            let _ = reply
                                .send(Err("Inference engine failed to initialize".to_string()));
                        }
                        _ => {}
                    }
                }
                if shutdown_requested
                    || state.shutting_down.load(Ordering::Acquire)
                    || recovered.is_none()
                {
                    encoder.stop();
                    return;
                }
                recovered
            }
        }
    };

    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let hud = HudRenderer::new();
    let color = Nv12ColorSpec::default();

    let (mut active, init_id, init_label, mut pipe_status) = match open_source(
        &state.cfg.initial_camera_source,
        &state.cfg.upload_dir,
        state.cfg.max_fps,
        state.cfg.video_max_loops,
        !state.cfg.no_infer,
    ) {
        Ok(v) => v,
        Err(e) => {
            record_gst_diagnostic(format!("Initial source open failed: {e}"));
            (
                ActiveSource::Unavailable,
                mask_rtsp_url(&state.cfg.initial_camera_source),
                "Source unavailable".into(),
                "ERROR".into(),
            )
        }
    };
    let init_eligible = active.is_production_eligible();
    {
        let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.camera_index = init_id;
        rt.active_source_label = init_label;
        rt.source_logging_eligible = init_eligible;
        rt.source_state = source_state_for_opened(&active, &pipe_status);
        rt.current_frame.pipeline_status = pipe_status.clone();
        rt.current_frame.logging_eligible =
            init_eligible || state.effective_allow_replay_persistence();
    }

    let mut last_fid = 0u64;
    let mut last_reconnect_epoch = 0u64;
    let mut was_stalled = false;
    let mut last_work_w = DEFAULT_WORK_W;
    let mut last_work_h = DEFAULT_WORK_H;
    let mut source_session_id = {
        state
            .runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .source_session_id
    };
    let mut frame_counter = 0u64;
    let mut last_ok_frame = Instant::now();
    let mut cap_fps_ema = 0.0f64;
    let mut inf_fps_ema = 0.0f64;
    let mut last_cap_at: Option<Instant> = None;
    let mut last_inf_at: Option<Instant> = None;
    let mut last_src_captured: Option<(u64, Instant)> = None;
    let mut infer_recovery = InferenceRecoveryTracker::new(5, 3);

    let mut tracker_epoch = state.shift_epoch.load(Ordering::Acquire);
    let mut tracker_unlock_epoch = state.unlock_tolerance_epoch.load(Ordering::Acquire);
    let mut tracker_marks_seq = state.committed_marks_seq();
    let mut next_frame = Instant::now();
    let mut frozen_pending: Vec<FrozenExit> = Vec::new();
    let mut bgr_pool = BgrBufferPool::new(BGR_BUFFER_POOL_CAP);
    let mut last_stream_frame: Option<Arc<BgrImage>> = None;
    let mut motion_gray_scratch: Vec<u8> = Vec::with_capacity(aavin_infer::MOTION_GRAY_LEN);
    let mut seg_ws = SegmentationWorkspace::default();
    let mut pred_centers_scratch: Vec<(i64, (f64, f64))> = Vec::with_capacity(16);
    loop {
        if state.is_quiesce_requested() && !frozen_pending.is_empty() {
            let _ = flush_frozen_queue_inner(&state, &mut reg, &mut frozen_pending, true);
        }
        state.pipeline_quiesce_checkpoint();
        let cur_marks_seq = state.committed_marks_seq();
        if cur_marks_seq != tracker_marks_seq {
            for tid in state.logged_tracks_for_session(source_session_id) {
                reg.mark_logged(Some(tid));
            }
            tracker_marks_seq = cur_marks_seq;
        }
        // Handle pending control commands promptly
        let mut shutdown = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                PipelineCmd::Shutdown => {
                    shutdown = true;
                    break;
                }
                PipelineCmd::ResetShift => {} // Epoch check below also covers a full command queue.
                PipelineCmd::UnlockToleranceTracks => {
                    reg.unlock_tolerance_tracks();
                }
                PipelineCmd::MarkTrackLogged {
                    session_id,
                    track_id,
                } => {
                    if session_id == source_session_id {
                        reg.mark_logged(Some(track_id));
                    }
                }
                PipelineCmd::SwitchSource {
                    source,
                    generation,
                    expires_at,
                    reply,
                } => {
                    if state.is_switch_stale_or_cancelled(generation, expires_at) {
                        state.clear_switch_token(generation);
                        let _ = reply.send(Err(
                            "Timed out or superseded switching camera source (expired in queue)"
                                .to_string(),
                        ));
                        continue;
                    }
                    if !state.cfg.test_switch_open_delay.is_zero() {
                        thread::sleep(state.cfg.test_switch_open_delay);
                    }
                    match open_source(
                        &source,
                        &state.cfg.upload_dir,
                        state.cfg.max_fps,
                        state.cfg.video_max_loops,
                        !state.cfg.no_infer,
                    ) {
                        Ok((mut new_src, new_id, new_label, new_status)) => {
                            if state.is_switch_stale_or_cancelled(generation, expires_at) {
                                new_src.stop();
                                state.clear_switch_token(generation);
                                let _ = reply.send(Err(
                                    "Timed out or superseded switching camera source before commit"
                                        .to_string(),
                                ));
                                continue;
                            }
                            if !frozen_pending.is_empty() {
                                let _ = flush_frozen_queue_inner(
                                    &state,
                                    &mut reg,
                                    &mut frozen_pending,
                                    false,
                                );
                            }
                            active.stop();
                            active = new_src;
                            pipe_status = new_status;
                            let new_eligible = active.is_production_eligible();
                            last_fid = 0;
                            last_reconnect_epoch = 0;
                            was_stalled = false;
                            last_ok_frame = Instant::now();
                            cap_fps_ema = 0.0;
                            inf_fps_ema = 0.0;
                            last_cap_at = None;
                            last_inf_at = None;
                            last_src_captured = None;
                            frame_counter = 0;
                            state.timings.reset();
                            reg.reset();
                            motion = ConveyorMotionDetector::new(1.2, 10);
                            let prev_annotated = {
                                let mut rt =
                                    state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                                source_session_id = state.advance_session(&mut rt);
                                rt.source_generation = generation;
                                rt.source_state = source_state_for_opened(&active, &pipe_status);
                                rt.source_logging_eligible = new_eligible;
                                rt.active_track_id = None;
                                rt.active_track_logged = false;
                                rt.source_frame_id = None;
                                rt.captured_at = None;
                                rt.current_frame = Default::default();
                                rt.camera_index = new_id;
                                rt.active_source_label = new_label.clone();
                                rt.current_frame.pipeline_status = pipe_status.clone();
                                rt.current_frame.logging_eligible =
                                    new_eligible || state.effective_allow_replay_persistence();
                                rt.current_frame.has_crate = false;
                                rt.current_frame.active_track_id = None;
                                rt.current_frame.active_is_logged = false;
                                rt.annotated_frame.take()
                            };
                            if let Some(prev) = last_stream_frame.take() {
                                bgr_pool.recycle_arc(prev);
                            }
                            if let Some(prev) = prev_annotated {
                                bgr_pool.recycle_arc(prev);
                            }
                            state.clear_switch_token(generation);
                            state.add_alert(
                                format!("Switched camera source: {}", mask_rtsp_url(&new_label)),
                                "info",
                                None,
                            );
                            let _ = reply.send(Ok(format!("Switched to {new_label}")));
                        }
                        Err(err) => {
                            state.clear_switch_token(generation);
                            state.add_alert(
                                "Failed to switch camera source".to_string(),
                                "warn",
                                None,
                            );
                            let _ = reply.send(Err(err));
                        }
                    }
                }
            }
        }
        if shutdown || state.shutting_down.load(Ordering::Acquire) {
            break;
        }

        // Snapshot mutable settings once per frame
        let frame_shift_epoch = state.shift_epoch.load(Ordering::Acquire);
        if frame_shift_epoch != tracker_epoch {
            reg.reset();
            frozen_pending.clear();
            motion = ConveyorMotionDetector::new(1.2, 10);
            source_session_id = state
                .runtime
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .source_session_id;
            if let Some(prev) = last_stream_frame.take() {
                bgr_pool.recycle_arc(prev);
            }
            tracker_epoch = frame_shift_epoch;
        }
        let frame_unlock_epoch = state.unlock_tolerance_epoch.load(Ordering::Acquire);
        if frame_unlock_epoch != tracker_unlock_epoch {
            reg.unlock_tolerance_tracks();
            tracker_unlock_epoch = frame_unlock_epoch;
        }
        let (conf_thresh, auto_log, strict_mode, error_correction, roi_margin) = {
            let rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            (
                rt.confidence_threshold as f32,
                rt.auto_log_enabled,
                rt.strict_counting,
                rt.error_correction_enabled,
                rt.roi_margin,
            )
        };

        if !matches!(active, ActiveSource::Sim(_))
            && let Some(rate) = state.cfg.max_fps.filter(|v| v.is_finite() && *v > 0.0)
        {
            let now = Instant::now();
            if now < next_frame {
                thread::sleep((next_frame - now).min(Duration::from_millis(10)));
                continue;
            }
            next_frame = now + Duration::from_secs_f64(1.0 / rate.clamp(0.1, 1000.0));
        }
        let t_frame_start = Instant::now();
        let mut captured_at = None;
        let (maybe_payload, cur_decode_mode, rtsp_rec, loop_reset, cap_fid) = match &mut active {
            ActiveSource::Unavailable => {
                thread::sleep(Duration::from_millis(100));
                (None, "ERROR".into(), 0, false, last_fid)
            }
            ActiveSource::Sim(sim) => {
                let (img, fid) = sim.next_frame();
                (
                    Some(FramePayload::HostBgr {
                        frame: img,
                        hq_frame: None,
                    }),
                    "SIM".to_string(),
                    0u64,
                    false,
                    fid,
                )
            }
            ActiveSource::Rtsp(r) => {
                let tel = r.telemetry();
                let got = r.wait_for_frame(last_fid, Duration::from_millis(250));
                if let Some(f) = got {
                    captured_at = Some(f.captured_at);
                    let rec_reset = f.reconnect_epoch != last_reconnect_epoch;
                    last_reconnect_epoch = f.reconnect_epoch;
                    last_fid = f.frame_id;
                    pipe_status = "LIVE".to_string();
                    (
                        Some(f.payload),
                        tel.decode_mode,
                        tel.reconnect_count,
                        rec_reset,
                        f.frame_id,
                    )
                } else {
                    pipe_status = if last_fid > 0 {
                        "STALE".to_string()
                    } else if tel.connected {
                        "LIVE".to_string()
                    } else {
                        "STANDBY".to_string()
                    };
                    (None, tel.decode_mode, tel.reconnect_count, false, last_fid)
                }
            }
            ActiveSource::File { reader, last_epoch } => {
                let got = reader.next_frame(Duration::from_millis(250));
                let mode = reader.decode_mode();
                if let Some(f) = got {
                    captured_at = Some(f.captured_at);
                    let reset = f.loop_epoch != *last_epoch;
                    *last_epoch = f.loop_epoch;
                    pipe_status = "REPLAY".to_string();
                    (Some(f.payload), mode, 0u64, reset, f.frame_id)
                } else {
                    (None, mode, 0u64, false, last_fid)
                }
            }
            ActiveSource::Webcam(w) => {
                let got = w.wait_for_frame(last_fid, Duration::from_millis(250));
                if let Some(f) = got {
                    captured_at = Some(f.captured_at);
                    let rec_reset = f.reconnect_epoch != last_reconnect_epoch;
                    last_reconnect_epoch = f.reconnect_epoch;
                    last_fid = f.frame_id;
                    pipe_status = "LIVE".to_string();
                    (
                        Some(f.payload),
                        "V4L2".to_string(),
                        0u64,
                        rec_reset,
                        f.frame_id,
                    )
                } else {
                    pipe_status = if last_fid > 0 {
                        "STALE".to_string()
                    } else {
                        "STANDBY".to_string()
                    };
                    (None, "V4L2".to_string(), 0u64, false, last_fid)
                }
            }
        };

        let Some(payload) = maybe_payload else {
            let stalled = last_ok_frame.elapsed() > Duration::from_secs(3);
            if stalled {
                was_stalled = true;
                cap_fps_ema = 0.0;
                inf_fps_ema = 0.0;
                last_cap_at = None;
                last_inf_at = None;
            }
            let prev_annotated = {
                let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                rt.current_frame.pipeline_status =
                    if stalled && matches!(pipe_status.as_str(), "LIVE" | "REPLAY") {
                        "STALE".to_string()
                    } else {
                        pipe_status.clone()
                    };
                rt.current_frame.decode_mode = cur_decode_mode;
                rt.current_frame.is_stalled = stalled;
                rt.current_frame.frame_age_ms =
                    py_round(last_ok_frame.elapsed().as_secs_f64() * 1000.0, 1);
                rt.rtsp_reconnect_count = rtsp_rec;
                if stalled || pipe_status == "STANDBY" {
                    let prev = rt.annotated_frame.take();
                    rt.active_track_id = None;
                    rt.active_track_logged = false;
                    let st = &mut rt.current_frame;
                    st.has_crate = false;
                    st.inspection_ready = false;
                    st.crates_in_view = 0;
                    st.raw_optical_packets = 0;
                    st.temporal_smoothed_packets = 0;
                    st.verified_packets = 0;
                    st.total_packets = 0;
                    st.total_liters = 0.0;
                    st.total_value_rs = 0.0;
                    st.breakdown.clear();
                    st.active_is_passed_locked = false;
                    st.active_track_id = None;
                    st.active_is_logged = false;
                    st.capture_fps = 0.0;
                    st.inference_fps = 0.0;
                    st.fps = 0.0;
                    st.verdict = if stalled {
                        "CAMERA FEED PAUSED".to_string()
                    } else {
                        "CAMERA STANDBY".to_string()
                    };
                    st.verdict_level = "warn".to_string();
                    prev
                } else {
                    None
                }
            };
            if stalled || pipe_status == "STANDBY" {
                if let Some(prev) = last_stream_frame.take() {
                    bgr_pool.recycle_arc(prev);
                }
                if let Some(prev) = prev_annotated {
                    bgr_pool.recycle_arc(prev);
                }
            }
            continue;
        };

        let dt_decode_ms = t_frame_start.elapsed().as_secs_f64() * 1000.0;
        let now = Instant::now();
        let captured_at = captured_at.unwrap_or(now);
        let queue_wait_ms = now.saturating_duration_since(captured_at).as_secs_f64() * 1000.0;
        if let Some((prev_fid, prev_t)) = last_src_captured
            && !loop_reset
        {
            let dt = captured_at.saturating_duration_since(prev_t).as_secs_f64();
            if dt > 0.001 && captured_at > prev_t {
                let df = cap_fid.saturating_sub(prev_fid).max(1) as f64;
                let f = (df / dt).clamp(0.1, 240.0);
                cap_fps_ema = if cap_fps_ema <= 0.0 {
                    f
                } else {
                    cap_fps_ema * 0.8 + f * 0.2
                };
            } else if let Some(prev) = last_cap_at {
                let cdt = now.duration_since(prev).as_secs_f64();
                if cdt > 0.0 {
                    let f = (1.0 / cdt).clamp(0.1, 240.0);
                    cap_fps_ema = if cap_fps_ema <= 0.0 {
                        f
                    } else {
                        cap_fps_ema * 0.8 + f * 0.2
                    };
                }
            }
        }
        last_src_captured = Some((cap_fid, captured_at));
        last_cap_at = Some(now);
        last_ok_frame = now;

        if loop_reset || was_stalled {
            let prev_annotated = if matches!(active, ActiveSource::File { .. }) {
                reg.reset();
                let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                source_session_id = state.advance_session(&mut rt);
                rt.active_track_id = None;
                rt.active_track_logged = false;
                rt.annotated_frame.take()
            } else {
                reg.on_camera_reconnect_or_stall(
                    last_work_w,
                    last_work_h,
                    &state.cfg.belt_direction,
                );
                let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                rt.active_track_id = None;
                rt.active_track_logged = false;
                rt.annotated_frame.take()
            };
            if let Some(prev) = last_stream_frame.take() {
                bgr_pool.recycle_arc(prev);
            }
            if let Some(prev) = prev_annotated {
                bgr_pool.recycle_arc(prev);
            }
            motion = ConveyorMotionDetector::new(1.2, 10);
            cap_fps_ema = 0.0;
            inf_fps_ema = 0.0;
            last_cap_at = None;
            last_inf_at = None;
            last_src_captured = None;
            was_stalled = false;
        }

        let need_stream = state.jpeg_hub.should_encode(false);
        let mut dt_p1 = 0.0;
        let mut dt_p2: Option<f64> = None;
        let mut dt_ov: Option<f64> = None;
        let mut host_bgr_opt: Option<BgrImage> = None;
        let mut has_gray_160 = false;
        let mut dets = Detections::empty();
        let mut valid = initial_frame_validity(state.cfg.no_infer);
        let refine_motion_axis = aavin_infer::resolve_refine_motion_axis(
            state.cfg.conveyor_axis.as_str(),
            matches!(active, ActiveSource::Rtsp(_)),
            reg.motion_axis.as_str(),
        );
        let (work_w, work_h): (usize, usize) = match payload {
            FramePayload::CudaNv12 { sample, info } => {
                let Some((ww, wh)) =
                    compute_work_dimensions(info.width() as usize, info.height() as usize)
                else {
                    continue;
                };
                if let Some(eng) = engine.as_mut() {
                    match MappedCudaNv12::map(&sample, &info, color) {
                        Ok(mapped) => {
                            let Some((mww, mwh)) = compute_work_dimensions(
                                mapped.width as usize,
                                mapped.height as usize,
                            ) else {
                                continue;
                            };
                            let t_p1 = Instant::now();
                            match eng.predict_nv12_device(
                                mapped.y_ptr,
                                mapped.y_stride,
                                mapped.uv_ptr,
                                mapped.uv_stride,
                                mapped.width,
                                mapped.height,
                                mww,
                                mwh,
                                color,
                                conf_thresh,
                                Nv12ReadbackOptions {
                                    readback_motion_gray: true,
                                    readback_work_bgr: need_stream,
                                },
                            ) {
                                Ok(p1) => {
                                    valid = true;
                                    dt_p1 = t_p1.elapsed().as_secs_f64() * 1000.0;
                                    match eng.take_nv12_motion_gray_into(&mut motion_gray_scratch) {
                                        Ok(true) => has_gray_160 = true,
                                        Ok(false) => {
                                            record_gst_diagnostic(
                                                "NV12 motion extraction missing after Pass-1",
                                            );
                                            valid = false;
                                        }
                                        Err(e) => {
                                            record_gst_diagnostic(format!(
                                                "NV12 motion extraction failed: {e:#}"
                                            ));
                                            valid = false;
                                        }
                                    }
                                    // When streaming is inactive but Pass-1 found detections,
                                    // enqueue the working BGR DtoH before Pass-2 so batched
                                    // Pass-2 shares a single synchronization barrier.
                                    if valid
                                        && !need_stream
                                        && !p1.is_empty()
                                        && let Err(e) = eng.enqueue_nv12_work_bgr_readback(
                                            mapped.y_ptr,
                                            mapped.y_stride,
                                            mapped.uv_ptr,
                                            mapped.uv_stride,
                                            mapped.width,
                                            mapped.height,
                                            mww,
                                            mwh,
                                            color,
                                        )
                                    {
                                        record_gst_diagnostic(format!(
                                            "NV12 BGR enqueue failed: {e:#}"
                                        ));
                                        valid = false;
                                    }
                                    let (locked, hints) = reg.get_locked_and_dom_hints();
                                    let t_p2 = Instant::now();
                                    match refine_small_crates_nv12(
                                        eng,
                                        mapped.y_ptr,
                                        mapped.y_stride,
                                        mapped.uv_ptr,
                                        mapped.uv_stride,
                                        mapped.width as usize,
                                        mapped.height as usize,
                                        mww,
                                        mwh,
                                        color,
                                        &p1,
                                        &locked,
                                        &hints,
                                        RefineOptions {
                                            conf_thresh,
                                            max_crops: 1,
                                            enable_crop_enhance: false,
                                            enable_tta: true,
                                            allow_tta: should_allow_tta(frame_counter),
                                            disable_refine: false,
                                            roi_margin,
                                            motion_axis: refine_motion_axis,
                                        },
                                    ) {
                                        Ok((p2, did_crop)) => {
                                            if did_crop {
                                                dt_p2 = Some(t_p2.elapsed().as_secs_f64() * 1000.0);
                                            }
                                            dets = p2;
                                        }
                                        Err(e) => {
                                            record_gst_diagnostic(format!(
                                                "Pass-2 NV12 error: {e:#}"
                                            ));
                                            valid = false;
                                        }
                                    }
                                }
                                Err(e) => {
                                    record_gst_diagnostic(format!("Pass-1 NV12 error: {e:#}"));
                                }
                            }
                            // Packet-only clusters also need divider evidence, even without a viewer.
                            if valid && (need_stream || !dets.is_empty()) {
                                if let Some(prev) = last_stream_frame.take() {
                                    bgr_pool.recycle_arc(prev);
                                }
                                let needed = mww.saturating_mul(mwh).saturating_mul(3);
                                let mut buf = bgr_pool.checkout(needed);
                                let bgr_res = match eng.take_nv12_work_bgr_into(mww, mwh, &mut buf)
                                {
                                    Ok(true) => Ok(BgrImage {
                                        width: mww,
                                        height: mwh,
                                        data: buf,
                                    }),
                                    Ok(false) => match eng.extract_nv12_bgr_crop_into(
                                        mapped.y_ptr,
                                        mapped.y_stride,
                                        mapped.uv_ptr,
                                        mapped.uv_stride,
                                        mapped.width,
                                        mapped.height,
                                        0,
                                        0,
                                        mapped.width,
                                        mapped.height,
                                        mww,
                                        mwh,
                                        color,
                                        &mut buf,
                                    ) {
                                        Ok(()) => Ok(BgrImage {
                                            width: mww,
                                            height: mwh,
                                            data: buf,
                                        }),
                                        Err(e) => {
                                            bgr_pool.recycle_vec(buf);
                                            Err(e)
                                        }
                                    },
                                    Err(e) => {
                                        bgr_pool.recycle_vec(buf);
                                        Err(e)
                                    }
                                };
                                match bgr_res {
                                    Ok(bgr) => host_bgr_opt = Some(bgr),
                                    Err(e) => {
                                        record_gst_diagnostic(format!(
                                            "NV12 BGR extraction failed: {e:#}"
                                        ));
                                        valid &= dets.is_empty();
                                    }
                                }
                            }
                            if let Err(e) = eng.finish_nv12_frame() {
                                record_gst_diagnostic(format!("NV12 stream drain failed: {e:#}"));
                                valid = false;
                            }
                            (mww, mwh)
                        }
                        Err(e) => {
                            record_gst_diagnostic(format!("MappedCudaNv12 error: {e:#}"));
                            (ww, wh)
                        }
                    }
                } else {
                    (ww, wh)
                }
            }
            FramePayload::HostBgr { frame, hq_frame } => {
                let expected_len = frame.width.saturating_mul(frame.height).saturating_mul(3);
                if frame.width < 2 || frame.height < 2 || frame.data.len() < expected_len {
                    continue;
                }
                let dims = (frame.width, frame.height);
                if let Some(eng) = engine.as_mut() {
                    let t_p1 = Instant::now();
                    match eng.predict_bgr_scoped(&frame, conf_thresh) {
                        Ok((p1, uploaded_base)) => {
                            valid = true;
                            dt_p1 = t_p1.elapsed().as_secs_f64() * 1000.0;
                            let (locked, hints) = reg.get_locked_and_dom_hints();
                            let t_p2 = Instant::now();
                            match refine_small_crates_bgr_with_upload(
                                eng,
                                &frame,
                                hq_frame.as_ref(),
                                Some(&uploaded_base),
                                &p1,
                                &locked,
                                &hints,
                                RefineOptions {
                                    conf_thresh,
                                    max_crops: 1,
                                    enable_crop_enhance: false,
                                    enable_tta: true,
                                    allow_tta: should_allow_tta(frame_counter),
                                    disable_refine: false,
                                    roi_margin,
                                    motion_axis: refine_motion_axis,
                                },
                            ) {
                                Ok(p2) => {
                                    dt_p2 = Some(t_p2.elapsed().as_secs_f64() * 1000.0);
                                    dets = p2;
                                }
                                Err(e) => {
                                    record_gst_diagnostic(format!("Pass-2 BGR error: {e:#}"));
                                    valid = false;
                                }
                            }
                        }
                        Err(e) => {
                            record_gst_diagnostic(format!("Pass-1 BGR error: {e:#}"));
                        }
                    }
                }
                host_bgr_opt = Some(frame);
                dims
            }
        };

        if !valid {
            if let Some(unused) = host_bgr_opt.take() {
                bgr_pool.recycle_image(unused);
            }
            if let Some(prev) = last_stream_frame.take() {
                bgr_pool.recycle_arc(prev);
            }
            let decision = infer_recovery.on_failure();
            if infer_recovery.consecutive_failures() == 5 {
                reg.on_camera_reconnect_or_stall(
                    last_work_w,
                    last_work_h,
                    &state.cfg.belt_direction,
                );
                state.add_alert(
                    "Inference degraded: prolonged failures (preserving crate occupancy)"
                        .to_string(),
                    "warn",
                    None,
                );
            }
            // A failed inference is not an observation of an empty conveyor.
            let prev_annotated = {
                let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                rt.capture_errors += 1;
                rt.current_frame.pipeline_status = "ERROR".into();
                rt.current_frame.is_stalled = true;
                rt.current_frame.has_crate = false;
                rt.current_frame.inspection_ready = false;
                rt.current_frame.verdict = "INFERENCE ERROR".into();
                rt.current_frame.verdict_level = "defect".into();
                rt.active_track_id = None;
                rt.annotated_frame.take()
            };
            if let Some(prev) = prev_annotated {
                bgr_pool.recycle_arc(prev);
            }
            if decision.should_reinit && !state.cfg.no_infer {
                engine = None;
                let ecfg = build_engine_config(&state);
                match InferenceEngine::new(&ecfg) {
                    Ok(new_eng) => {
                        infer_recovery.record_reinit_success();
                        {
                            let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                            rt.model_mode = new_eng.provider.display_label().to_string();
                            rt.inference_provider = format!("{:?}", new_eng.provider);
                        }
                        *state
                            .pipeline_error
                            .lock()
                            .unwrap_or_else(|l| l.into_inner()) = None;
                        engine = Some(new_eng);
                        state.add_alert("Inference engine recovered".to_string(), "info", None);
                    }
                    Err(e) => {
                        let msg = format!("Inference reinit failed: {e:#}");
                        record_gst_diagnostic(&msg);
                        *state
                            .pipeline_error
                            .lock()
                            .unwrap_or_else(|l| l.into_inner()) = Some(msg);
                        let d2 = infer_recovery.record_reinit_failure();
                        {
                            let mut rt = state.runtime.lock().unwrap_or_else(|l| l.into_inner());
                            rt.model_mode = format!("ERROR: {e}");
                            rt.inference_provider = "error".to_string();
                        }
                        if d2.exhausted {
                            state.fatal_inference_exit.store(true, Ordering::Release);
                            state.request_shutdown();
                            break;
                        }
                    }
                }
            } else if decision.exhausted {
                state.fatal_inference_exit.store(true, Ordering::Release);
                state.request_shutdown();
                break;
            }
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        infer_recovery.on_success();
        last_work_w = work_w;
        last_work_h = work_h;

        let t_track = Instant::now();
        let dt_inv = if cap_fps_ema > 1.0 {
            1.0 / cap_fps_ema
        } else {
            1.0 / 25.0
        };
        let cfg_axis = state.cfg.conveyor_axis.as_str();
        let axis_hint = if cfg_axis == "horizontal" || cfg_axis == "vertical" {
            cfg_axis
        } else if matches!(active, ActiveSource::Rtsp(_)) {
            "horizontal"
        } else {
            "auto"
        };
        let (crates, active_idx, axis, gate_x, gate_y) = step_tracking_for_frame_with_workspace(
            &dets,
            work_w,
            work_h,
            host_bgr_opt.as_ref(),
            if has_gray_160 {
                Some(motion_gray_scratch.as_slice())
            } else {
                None
            },
            &mut reg,
            &mut motion,
            axis_hint,
            roi_margin,
            error_correction && !strict_mode,
            dt_inv,
            &mut seg_ws,
            &mut pred_centers_scratch,
        );
        let crates_in_view = crates.len();

        let (
            has_crate,
            dom_id,
            dom_name,
            dom_sku,
            raw_pkts,
            smooth_pkts,
            verif_pkts,
            exp_pkts,
            liters,
            value_rs,
            is_comp,
            comp_type,
            reg_note,
            reg_conf,
            verdict,
            verdict_level,
            banner_bgr,
            breakdown,
            active_locked,
        ) = if let Some(ai) = active_idx {
            let c = &crates[ai];
            let ev = evaluate_crate_fields(
                &c.variant_counts,
                if c.dominant_id.is_empty() {
                    None
                } else {
                    Some(&c.dominant_id)
                },
                c.verified_packets,
                c.expected_packets,
                c.is_compensated,
                &c.regulation_note,
                c.is_scanning,
            );
            (
                true,
                ev.dominant_id,
                ev.dominant_name,
                ev.dominant_sku,
                c.raw_optical_packets,
                c.temporal_smoothed_packets,
                ev.verified_packets,
                ev.expected_packets,
                ev.total_liters,
                ev.total_value_rs,
                ev.is_compensated,
                c.compensation_type.clone(),
                c.regulation_note.clone(),
                c.regulation_confidence,
                ev.verdict,
                ev.verdict_level,
                ev.color_bgr,
                c.variant_counts.clone(),
                c.is_passed_locked,
            )
        } else {
            (
                false,
                "none".to_string(),
                "None".to_string(),
                "None".to_string(),
                0,
                0,
                0,
                24,
                0.0,
                0.0,
                false,
                "DIRECT".to_string(),
                "No Crate Present".to_string(),
                1.0,
                "WAITING FOR CRATE ON CONVEYOR".to_string(),
                "normal".to_string(),
                [15, 23, 42],
                Default::default(),
                false,
            )
        };

        // In headless mode (!need_stream), hud.draw never mutates the frame, so wrap it once
        // in an Arc<BgrImage> and share via Arc::clone across ROI snapshots, fallback exits,
        // and annotated_for_trigger without cloning 2.76 MB. In streaming mode, lazily clone a
        // clean copy before hud.draw mutates bgr.
        let mut shared_clean_frame: Option<Arc<BgrImage>> = if !need_stream {
            host_bgr_opt.take().map(Arc::new)
        } else {
            None
        };
        update_roi_snapshots(
            &crates,
            active_idx,
            gate_x,
            gate_y,
            &mut reg,
            host_bgr_opt.as_ref(),
            &mut shared_clean_frame,
            &mut bgr_pool,
        );

        // Never advance the tracker or reset it while an accepted exit is
        // still only in memory. A full journal degrades readiness immediately.
        let logging_allowed =
            active.is_production_eligible() || state.effective_allow_replay_persistence();
        let belt_dir = state.cfg.belt_direction.as_str();
        if auto_log && logging_allowed {
            let new_exits = reg.collect_exited_crates(work_w, work_h, belt_dir, 6);
            for ex in new_exits {
                if !frozen_pending
                    .iter()
                    .any(|f| f.exit.track_id == ex.track_id && f.session_id == source_session_id)
                {
                    if ex.snapshot_frame.is_none()
                        && shared_clean_frame.is_none()
                        && let Some(ref frame) = host_bgr_opt
                    {
                        shared_clean_frame = Some(Arc::new(frame.clone()));
                    }
                    frozen_pending.push(state.freeze_exit(
                        frame_shift_epoch,
                        source_session_id,
                        ex,
                        host_bgr_opt.as_ref(),
                        shared_clean_frame.as_ref(),
                    ));
                }
            }
            while let Err(e) =
                flush_frozen_queue_inner(&state, &mut reg, &mut frozen_pending, false)
            {
                if state.shutting_down.load(Ordering::Acquire) {
                    eprintln!("Shutdown exited with unresolved inspections: {e:#}");
                    break;
                }
                eprintln!("Inspection journal unavailable, pausing tracking: {e:#}");
                thread::sleep(Duration::from_millis(500));
            }
        } else {
            // Match Python's explicit pause semantics and isolate replay/sim sources.
            // Never backfill a paused or replay exit when logging becomes eligible again.
            for ex in reg.collect_exited_crates(work_w, work_h, belt_dir, 6) {
                reg.mark_logged(Some(ex.track_id));
            }
        }

        let dt_track_ms = t_track.elapsed().as_secs_f64() * 1000.0;

        // Render HUD & submit to turbojpeg encoder ONLY when active MJPEG subscribers exist
        let mut annotated_for_trigger: Option<Arc<BgrImage>> = None;
        if need_stream {
            if let Some(mut bgr) = host_bgr_opt.take() {
                let t_ov = Instant::now();
                let overlay_crates: Vec<CrateOverlayItem> = crates
                    .iter()
                    .enumerate()
                    .map(|(ci, c)| {
                        let is_active = Some(ci) == active_idx;
                        let (dominant_name, verified_packets, crate_verdict, color_bgr) =
                            if is_active {
                                (dom_name.clone(), verif_pkts, verdict.clone(), banner_bgr)
                            } else {
                                let ev = evaluate_crate_fields(
                                    &c.variant_counts,
                                    if c.dominant_id.is_empty() {
                                        None
                                    } else {
                                        Some(&c.dominant_id)
                                    },
                                    c.verified_packets,
                                    c.expected_packets,
                                    c.is_compensated,
                                    &c.regulation_note,
                                    c.is_scanning,
                                );
                                (
                                    ev.dominant_name,
                                    ev.verified_packets,
                                    ev.verdict,
                                    ev.color_bgr,
                                )
                            };
                        CrateOverlayItem {
                            bbox: c.bbox,
                            is_active,
                            is_passed_locked: c.is_passed_locked,
                            track_id: (c.track_id > 0).then_some(c.track_id as u64),
                            dominant_name,
                            verified_packets,
                            verdict: crate_verdict,
                            gate_status: if c.is_passed_locked {
                                "PASSED LOCKED".to_string()
                            } else if c.in_roi {
                                "IN ROI".to_string()
                            } else {
                                "QUEUE [STANDBY]".to_string()
                            },
                            color_bgr,
                            packets: c
                                .packets
                                .iter()
                                .map(|p| PacketOverlayItem {
                                    bbox: p.bbox,
                                    score: p.score,
                                    class_id: p.class_id,
                                })
                                .collect(),
                        }
                    })
                    .collect();
                hud.draw(
                    &mut bgr,
                    &HudOverlayInput {
                        axis: &axis,
                        gate_x: gate_x as f32,
                        gate_y: gate_y as f32,
                        hud_height: DEFAULT_HUD_HEIGHT,
                        crates: &overlay_crates,
                        verdict: &verdict,
                        verified_packets: verif_pkts,
                        verified_liters: liters,
                        verified_value: value_rs,
                        latency_ms: dt_p1 + dt_p2.unwrap_or(0.0),
                        banner_color_bgr: banner_bgr,
                        conveyor_state: motion.current_state.as_str(),
                        is_stalled: false,
                    },
                );
                dt_ov = Some(t_ov.elapsed().as_secs_f64() * 1000.0);
                let shared = Arc::new(bgr);
                if has_crate {
                    annotated_for_trigger = Some(Arc::clone(&shared));
                }
                encoder.submit_for_session(Arc::clone(&shared), captured_at, source_session_id);
                if let Some(prev) = last_stream_frame.replace(shared) {
                    bgr_pool.recycle_arc(prev);
                }
            }
        } else if let Some(shared) = shared_clean_frame.take() {
            if has_crate {
                annotated_for_trigger = Some(shared);
            } else {
                bgr_pool.recycle_arc(shared);
            }
        }
        if let Some(unused) = host_bgr_opt.take() {
            bgr_pool.recycle_image(unused);
        }
        if let Some(unused_shared) = shared_clean_frame.take() {
            bgr_pool.recycle_arc(unused_shared);
        }

        let dt_total_ms = t_frame_start.elapsed().as_secs_f64() * 1000.0;
        let inf_now = Instant::now();
        if let Some(prev) = last_inf_at {
            let dt = inf_now.duration_since(prev).as_secs_f64();
            if dt > 0.0 {
                let f = 1.0 / dt;
                inf_fps_ema = if inf_fps_ema <= 0.0 {
                    f
                } else {
                    inf_fps_ema * 0.8 + f * 0.2
                };
            }
        }
        last_inf_at = Some(inf_now);
        state.timings.record_with_queue(
            queue_wait_ms,
            dt_decode_ms,
            dt_p1,
            dt_p2,
            dt_track_ms,
            dt_ov,
            dt_total_ms,
        );

        let active_tid = active_idx.map(|ai| crates[ai].track_id);
        let active_logged_in_reg = active_idx.is_some_and(|ai| crates[ai].is_logged);

        let prev_annotated = {
            let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if frame_shift_epoch != state.shift_epoch.load(Ordering::Acquire) {
                drop(rt);
                if let Some(unused) = annotated_for_trigger {
                    bgr_pool.recycle_arc(unused);
                }
                continue;
            }
            rt.source_state = "ready".to_string();
            if !loop_reset
                && matches!(active, ActiveSource::Rtsp(_) | ActiveSource::Webcam(_))
                && let Some(prev) = rt.source_frame_id
            {
                rt.skipped_live_frames += cap_fid.saturating_sub(prev.saturating_add(1));
            }
            rt.captured_at = Some(captured_at);
            let active_logged = active_logged_in_reg
                || active_tid
                    .is_some_and(|tid| rt.logged_tracks.contains(&(source_session_id, tid)));
            rt.source_frame_id = Some(cap_fid);
            rt.rtsp_reconnect_count = rtsp_rec;
            rt.active_track_id = active_tid;
            rt.active_track_logged = active_logged;
            let prev = std::mem::replace(&mut rt.annotated_frame, annotated_for_trigger);
            let st = &mut rt.current_frame;
            st.has_crate = has_crate;
            st.logging_eligible = logging_allowed;
            st.inspection_ready = logging_allowed
                && active_idx.is_some_and(|i| {
                    let c = &crates[i];
                    !c.is_scanning
                        && c.in_center_gate
                        && !active_logged
                        && reg
                            .tracks
                            .get(&c.track_id)
                            .is_some_and(|tr| tr.locked_result.is_some())
                });
            st.active_track_id = active_tid;
            st.active_is_logged = active_logged;
            st.conveyor_state = motion.current_state.as_str().to_string();
            st.conveyor_speed_px = py_round(motion.current_speed_px, 2);
            st.crates_in_view = crates_in_view;
            st.raw_optical_packets = raw_pkts;
            st.temporal_smoothed_packets = smooth_pkts;
            st.verified_packets = verif_pkts;
            st.total_packets = verif_pkts;
            st.total_liters = liters;
            st.total_value_rs = value_rs;
            st.is_compensated = is_comp;
            st.compensation_type = comp_type;
            st.regulation_note = reg_note.clone();
            st.regulation_confidence = py_round(reg_conf, 3);
            st.overlap_note = reg_note;
            st.dominant_sku = dom_sku;
            st.dominant_name = dom_name;
            st.dominant_id = dom_id;
            st.expected_packets = exp_pkts;
            st.verdict = verdict;
            st.verdict_level = verdict_level;
            st.breakdown = breakdown;
            st.fps = py_round(inf_fps_ema, 1);
            st.capture_fps = py_round(cap_fps_ema, 1);
            st.inference_fps = py_round(inf_fps_ema, 1);
            st.latency_ms = py_round(dt_total_ms, 1);
            st.is_stalled = false;
            st.frame_age_ms = captured_at.elapsed().as_secs_f64() * 1e3;
            st.pipeline_status = pipe_status.clone();
            st.decode_mode = cur_decode_mode;
            st.active_is_passed_locked = active_locked;
            prev
        };
        if let Some(prev) = prev_annotated {
            bgr_pool.recycle_arc(prev);
        }

        frame_counter += 1;
        state.processed_frames.fetch_add(1, Ordering::Relaxed);
    }

    if !frozen_pending.is_empty()
        && let Err(e) = flush_frozen_queue_inner(&state, &mut reg, &mut frozen_pending, true)
    {
        eprintln!("Shutdown exited with unresolved pipeline inspections: {e:#}");
    }
    active.stop();
    encoder.stop();
}

/// Maximum number of working BGR frame buffers retained on the vision loop thread.
const BGR_BUFFER_POOL_CAP: usize = 4;

/// Bounded single-thread recycle pool for working BGR frame buffers (`1280x720x3` = 2.76 MB).
///
/// Reuses `Vec<u8>` heap allocations across steady-state frames without ever blocking if
/// downstream consumers (JPEG encoder, ROI track snapshots, manual trigger) still hold an `Arc`.
struct BgrBufferPool {
    buffers: Vec<Vec<u8>>,
    cap: usize,
}

impl BgrBufferPool {
    fn new(cap: usize) -> Self {
        Self {
            buffers: Vec::with_capacity(cap),
            cap,
        }
    }

    fn checkout(&mut self, needed_bytes: usize) -> Vec<u8> {
        if let Some(mut buf) = self.buffers.pop() {
            buf.clear();
            if buf.capacity() < needed_bytes {
                buf.reserve_exact(needed_bytes);
            } else if needed_bytes > 0 && buf.capacity() > needed_bytes.saturating_mul(2) {
                buf.shrink_to(needed_bytes);
            }
            buf
        } else {
            Vec::with_capacity(needed_bytes)
        }
    }

    fn recycle_vec(&mut self, mut buf: Vec<u8>) {
        if self.buffers.len() < self.cap && buf.capacity() > 0 {
            buf.clear();
            self.buffers.push(buf);
        }
    }

    fn recycle_image(&mut self, img: BgrImage) {
        self.recycle_vec(img.data);
    }

    fn recycle_arc(&mut self, arc: Arc<BgrImage>) {
        if let Ok(img) = Arc::try_unwrap(arc) {
            self.recycle_image(img);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.buffers.len()
    }
}

/// Update `best_snapshot_frame` for active unlogged ROI tracks.
///
/// When `shared_clean_frame` is already populated (headless mode), reuses it via `Arc::clone`
/// with zero frame cloning. Otherwise (streaming mode), lazily clones `host_bgr_opt` once per
/// frame only when at least one unlogged ROI track improves its snapshot score.
#[allow(clippy::too_many_arguments)]
fn update_roi_snapshots(
    crates: &[SegmentedCrate],
    active_idx: Option<usize>,
    gate_x: f64,
    gate_y: f64,
    reg: &mut CrateAccuracyRegulator,
    host_bgr_opt: Option<&BgrImage>,
    shared_clean_frame: &mut Option<Arc<BgrImage>>,
    bgr_pool: &mut BgrBufferPool,
) {
    if shared_clean_frame.is_none() && host_bgr_opt.is_none() {
        return;
    }
    for (ci, c) in crates.iter().enumerate() {
        if !c.in_roi || c.is_logged {
            continue;
        }
        if let Some(tr) = reg.tracks.get_mut(&c.track_id)
            && !tr.is_logged
        {
            let dist = (c.center.0 - gate_x).hypot(c.center.1 - gate_y);
            let score = roi_snapshot_score(
                Some(ci) == active_idx,
                c.verified_packets,
                c.raw_optical_packets,
                !c.is_scanning || c.in_center_gate,
                dist,
            );
            if score > tr.best_snapshot_score {
                tr.best_snapshot_score = score;
                let arc = if let Some(ref existing) = *shared_clean_frame {
                    Arc::clone(existing)
                } else if let Some(frame) = host_bgr_opt {
                    let created = Arc::new(frame.clone());
                    *shared_clean_frame = Some(Arc::clone(&created));
                    created
                } else {
                    continue;
                };
                if let Some(prev) = tr.best_snapshot_frame.replace(arc) {
                    bgr_pool.recycle_arc(prev);
                }
            }
        }
    }
}

/// Score tuple for retaining the cleanest ROI snapshot without cloning on every consecutive frame.
///
/// Replaces monotonic `frames_in_roi` with a binary stability flag (`!is_scanning || in_center_gate`)
/// and quantizes gate distance into 48 px buckets so small jitter does not trigger repeated 2.76 MB copies.
#[inline]
fn roi_snapshot_score(
    is_active: bool,
    verified_packets: i64,
    raw_optical_packets: i64,
    is_stable_or_center: bool,
    dist_to_gate_px: f64,
) -> (i64, i64, i64, i64, f64) {
    let dist_bucket = if dist_to_gate_px.is_finite() {
        -((dist_to_gate_px.max(0.0) / 48.0).floor())
    } else {
        -1e9
    };
    (
        i64::from(is_active),
        verified_packets,
        raw_optical_packets,
        i64::from(is_stable_or_center),
        dist_bucket,
    )
}

fn select_active_crate_idx(
    crates: &[SegmentedCrate],
    axis: &str,
    gate_x: f64,
    gate_y: f64,
) -> Option<usize> {
    crates
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let rank = |c: &SegmentedCrate| -> (u8, f64) {
                let r = if c.in_roi && !c.is_passed_locked {
                    0
                } else if c.in_roi {
                    1
                } else if !c.is_scanning {
                    2
                } else {
                    3
                };
                let d = if axis == "horizontal" {
                    (c.center.0 - gate_x).abs()
                } else if axis == "vertical" {
                    (c.center.1 - gate_y).abs()
                } else {
                    (c.center.0 - gate_x).hypot(c.center.1 - gate_y)
                };
                (r, d)
            };
            let ra = rank(a);
            let rb = rank(b);
            ra.0.cmp(&rb.0).then_with(|| ra.1.total_cmp(&rb.1))
        })
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::{
        BGR_BUFFER_POOL_CAP, BgrBufferPool, roi_snapshot_score, step_tracking_for_frame_with_axis,
        update_roi_snapshots,
    };
    use crate::config::ServerConfig;
    use crate::state::AppState;
    use aavin_core::BgrImage;
    use aavin_track::{ConveyorMotionDetector, CrateAccuracyRegulator, Detections, ExitRecord};
    use aavin_video::JpegStreamHub;
    use crossbeam_channel::bounded;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    #[test]
    fn bgr_buffer_pool_reuses_pointer_and_capacity_and_respects_cap() {
        const FRAME_BYTES: usize = 1280 * 720 * 3;
        let mut pool = BgrBufferPool::new(BGR_BUFFER_POOL_CAP);

        let mut buf = pool.checkout(FRAME_BYTES);
        let ptr = buf.as_ptr();
        let cap = buf.capacity();
        assert!(cap >= FRAME_BYTES);
        buf.resize(FRAME_BYTES, 0x5A);

        // Recycling via Arc::try_unwrap when strong count == 1 returns the exact allocation.
        let arc = Arc::new(BgrImage {
            width: 1280,
            height: 720,
            data: buf,
        });
        pool.recycle_arc(arc);
        assert_eq!(pool.len(), 1);

        let reused = pool.checkout(FRAME_BYTES);
        assert_eq!(
            reused.as_ptr(),
            ptr,
            "steady-state checkout must reuse pooled buffer"
        );
        assert_eq!(reused.capacity(), cap);
        assert!(reused.is_empty(), "checked-out buffer must be cleared");
        pool.recycle_vec(reused);

        // When strong count > 1 (held by slow encoder or track snapshot), recycle_arc must not block
        // and checkout must allocate a fresh buffer.
        let held = Arc::new(BgrImage {
            width: 1280,
            height: 720,
            data: pool.checkout(FRAME_BYTES),
        });
        let held_clone = Arc::clone(&held);
        pool.recycle_arc(held);
        assert_eq!(
            pool.len(),
            0,
            "shared Arc must not be reclaimed while still referenced"
        );

        let fresh = pool.checkout(FRAME_BYTES);
        assert_ne!(
            fresh.as_ptr(),
            ptr,
            "must allocate fresh buffer when pool is empty"
        );
        assert!(fresh.capacity() >= FRAME_BYTES);
        pool.recycle_vec(fresh);
        drop(held_clone);

        // Pool cap enforcement: recycling more than cap buffers retains at most cap.
        for _ in 0..(BGR_BUFFER_POOL_CAP + 3) {
            pool.recycle_vec(Vec::with_capacity(FRAME_BYTES));
        }
        assert_eq!(pool.len(), BGR_BUFFER_POOL_CAP);
    }

    #[test]
    fn bgr_buffer_pool_resizes_on_resolution_change() {
        let mut pool = BgrBufferPool::new(BGR_BUFFER_POOL_CAP);

        // Grow from 640x360 to 1280x720
        let small = Vec::with_capacity(640 * 360 * 3);
        pool.recycle_vec(small);
        let grown = pool.checkout(1280 * 720 * 3);
        assert!(grown.capacity() >= 1280 * 720 * 3);
        pool.recycle_vec(grown);

        // Shrink significantly from 1280x720 to 320x180
        let shrunk = pool.checkout(320 * 180 * 3);
        assert!(shrunk.capacity() >= 320 * 180 * 3);
        assert!(
            shrunk.capacity() <= (320 * 180 * 3) * 2,
            "oversized buffer must shrink after large resolution drop"
        );
    }

    #[test]
    fn headless_mode_shares_single_arc_across_roi_snapshot_exit_and_trigger() {
        let tmp = std::env::temp_dir().join(format!(
            "aavin_headless_arc_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let cfg = ServerConfig::for_test(tmp.clone(), tmp.clone());
        let hub = Arc::new(JpegStreamHub::new());
        let (tx, _rx) = bounded(8);
        let state = AppState::init(cfg, hub, tx).expect("AppState::init");

        let mut reg = CrateAccuracyRegulator::default();
        let mut motion = ConveyorMotionDetector::new(1.2, 10);
        let dets = Detections {
            boxes: vec![[500.0, 200.0, 780.0, 520.0]],
            scores: vec![0.95],
            classes: vec![1], // crate
        };
        let (tracked, active_idx, _axis, gate_x, gate_y) = step_tracking_for_frame_with_axis(
            &dets,
            1280,
            720,
            None,
            None,
            &mut reg,
            &mut motion,
            "horizontal",
            0.20,
            true,
            1.0 / 25.0,
        );
        assert_eq!(tracked.len(), 1);
        let tid = tracked[0].track_id;

        let mut pool = BgrBufferPool::new(BGR_BUFFER_POOL_CAP);
        let mut buf = pool.checkout(1280 * 720 * 3);
        buf.resize(1280 * 720 * 3, 42);
        let raw_ptr = buf.as_ptr();
        let bgr = BgrImage {
            width: 1280,
            height: 720,
            data: buf,
        };

        // Headless (!need_stream): wrap once in Arc<BgrImage>
        let mut shared_clean = Some(Arc::new(bgr));
        let expected_arc_ptr = Arc::as_ptr(shared_clean.as_ref().unwrap());

        update_roi_snapshots(
            &tracked,
            active_idx,
            gate_x,
            gate_y,
            &mut reg,
            None,
            &mut shared_clean,
            &mut pool,
        );

        let tr_snap = reg
            .tracks
            .get(&tid)
            .and_then(|t| t.best_snapshot_frame.as_ref())
            .expect("ROI track must capture snapshot");
        assert_eq!(
            Arc::as_ptr(tr_snap),
            expected_arc_ptr,
            "headless ROI snapshot must share the exact same Arc<BgrImage> without cloning"
        );
        assert_eq!(tr_snap.data.as_ptr(), raw_ptr);

        // Fallback exit with snapshot_frame == None must also reuse the same Arc
        let ex = ExitRecord {
            track_id: tid,
            center: [640.0, 360.0],
            crate_height: 320.0,
            frames_in_roi: 10,
            dominant_id: "green".to_string(),
            raw_optical_packets: 24,
            temporal_smoothed_packets: 24,
            verified_packets: 24,
            expected_packets: 24,
            is_compensated: false,
            compensation_type: "DIRECT".to_string(),
            regulation_note: "OK".to_string(),
            regulation_confidence: 1.0,
            variant_counts: BTreeMap::new(),
            snapshot_frame: None,
        };
        let frozen = state.freeze_exit(1, 1, ex, None, shared_clean.as_ref());
        let exit_snap = frozen
            .fallback_frame
            .as_ref()
            .expect("fallback exit must receive shared Arc");
        assert_eq!(
            Arc::as_ptr(exit_snap),
            expected_arc_ptr,
            "freeze_exit fallback must share the same Arc<BgrImage> without cloning"
        );

        // Moving shared_clean into annotated_for_trigger keeps the same Arc
        let annotated_for_trigger = shared_clean.take().unwrap();
        assert_eq!(Arc::as_ptr(&annotated_for_trigger), expected_arc_ptr);
        assert_eq!(Arc::strong_count(&annotated_for_trigger), 3);

        // Once all consumers drop their refs, recycling the final Arc returns the original buffer
        drop(frozen);
        reg.tracks.get_mut(&tid).unwrap().best_snapshot_frame = None;
        pool.recycle_arc(annotated_for_trigger);
        assert_eq!(pool.len(), 1);
        let reclaimed = pool.checkout(1280 * 720 * 3);
        assert_eq!(reclaimed.as_ptr(), raw_ptr);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn streaming_mode_clones_clean_roi_snapshot_isolated_from_hud_mutation() {
        let mut reg = CrateAccuracyRegulator::default();
        let mut motion = ConveyorMotionDetector::new(1.2, 10);
        let dets = Detections {
            boxes: vec![[500.0, 200.0, 780.0, 520.0]],
            scores: vec![0.95],
            classes: vec![1],
        };
        let (tracked, active_idx, _axis, gate_x, gate_y) = step_tracking_for_frame_with_axis(
            &dets,
            1280,
            720,
            None,
            None,
            &mut reg,
            &mut motion,
            "horizontal",
            0.20,
            true,
            1.0 / 25.0,
        );
        let tid = tracked[0].track_id;

        let mut pool = BgrBufferPool::new(BGR_BUFFER_POOL_CAP);
        let mut bgr = BgrImage::new(64, 64, 10);
        let mut shared_clean: Option<Arc<BgrImage>> = None;

        update_roi_snapshots(
            &tracked,
            active_idx,
            gate_x,
            gate_y,
            &mut reg,
            Some(&bgr),
            &mut shared_clean,
            &mut pool,
        );

        // Simulate HUD mutation on bgr after snapshot capture
        bgr.data.fill(250);
        let tr_snap = reg
            .tracks
            .get(&tid)
            .and_then(|t| t.best_snapshot_frame.as_ref())
            .expect("streaming ROI track must capture clean snapshot");
        assert_eq!(
            tr_snap.data[0], 10,
            "streaming ROI snapshot must remain clean and unaffected by HUD mutation"
        );
    }

    #[test]
    fn roi_snapshot_score_does_not_churn_on_consecutive_frames() {
        // Consecutive ROI frames with minor position jitter (< 48px bucket) and unchanged counts
        // must produce identical scores so VisionPipeline does not clone 2.76 MB every frame.
        let s1 = roi_snapshot_score(true, 24, 24, true, 62.0);
        let s2 = roi_snapshot_score(true, 24, 24, true, 54.0);
        let s3 = roi_snapshot_score(true, 24, 24, true, 49.0);
        assert_eq!(s1, s2);
        assert_eq!(s2, s3);

        // Meaningful improvements must strictly increase the score:
        // 1. Moving into a closer 48px distance bucket
        let closer = roi_snapshot_score(true, 24, 24, true, 30.0);
        assert!(closer > s1);
        // 2. Transitioning from scanning to stable / center gate
        let scanning = roi_snapshot_score(true, 24, 24, false, 30.0);
        assert!(closer > scanning);
        // 3. Higher raw optical packet count
        let more_raw = roi_snapshot_score(true, 24, 25, false, 120.0);
        assert!(more_raw > closer);
        // 4. Higher verified packet count
        let more_verified = roi_snapshot_score(true, 25, 24, false, 120.0);
        assert!(more_verified > more_raw);
        // 5. Becoming active crate
        let inactive = roi_snapshot_score(false, 25, 25, true, 0.0);
        assert!(s1 > inactive);
    }

    #[test]
    fn bug07_engine_none_in_infer_mode_does_not_mark_frame_valid() {
        assert!(super::initial_frame_validity(true));
        assert!(
            !super::initial_frame_validity(false),
            "non-no_infer mode must NEVER treat missing engine as valid frame"
        );
    }

    #[test]
    fn perf05_bgr_pool_120_frame_stress_with_faults_and_slow_consumers_plateaus_capacity() {
        let mut pool = BgrBufferPool::new(BGR_BUFFER_POOL_CAP);
        const HD_BYTES: usize = 1280 * 720 * 3;
        const FHD_BYTES: usize = 1920 * 1080 * 3;
        const QVGA_BYTES: usize = 320 * 240 * 3;

        // Warm 4 buffers so pool stabilizes at capacity cap.
        let mut seed_arcs = Vec::new();
        for _ in 0..BGR_BUFFER_POOL_CAP {
            let mut b = pool.checkout(HD_BYTES);
            b.resize(HD_BYTES, 0x20);
            seed_arcs.push(Arc::new(BgrImage {
                width: 1280,
                height: 720,
                data: b,
            }));
        }
        for a in seed_arcs {
            pool.recycle_arc(a);
        }
        assert_eq!(pool.len(), BGR_BUFFER_POOL_CAP);

        let mut steady_ptrs = std::collections::HashSet::new();
        let mut live_slow_clones = std::collections::HashSet::new();
        for i in 0..120usize {
            let mut buf = pool.checkout(HD_BYTES);
            let ptr = buf.as_ptr() as usize;
            buf.resize(HD_BYTES, (i & 0xFF) as u8);
            let arc = Arc::new(BgrImage {
                width: 1280,
                height: 720,
                data: buf,
            });
            if i % 19 == 0 {
                // Simulate downstream slow subscriber holding an Arc across one frame,
                // causing pool to serve a 5th buffer while live, then recycling it cleanly.
                let slow_clone = Arc::clone(&arc);
                pool.recycle_arc(arc);
                let backup = pool.checkout(HD_BYTES);
                live_slow_clones.insert(ptr);
                pool.recycle_vec(backup);
                pool.recycle_arc(slow_clone);
            } else {
                steady_ptrs.insert(ptr);
                pool.recycle_arc(arc);
            }
            assert!(pool.len() <= BGR_BUFFER_POOL_CAP);
        }
        assert!(
            steady_ptrs.len() <= BGR_BUFFER_POOL_CAP,
            "120 steady-state frames must stabilize within pooled buffers (saw {} unique pointers)",
            steady_ptrs.len()
        );
        assert!(
            !live_slow_clones.is_empty(),
            "slow-consumer branch must exercise non-blocking Arc ownership"
        );

        // Transient resolution jump (1080p) and shrink (QVGA) remain bounded cleanly.
        let mut big = pool.checkout(FHD_BYTES);
        assert!(big.capacity() >= FHD_BYTES);
        big.resize(FHD_BYTES, 0x77);
        pool.recycle_vec(big);
        let small = pool.checkout(QVGA_BYTES);
        assert!(small.capacity() >= QVGA_BYTES);
        assert!(small.capacity() <= QVGA_BYTES * 2);
        pool.recycle_vec(small);
        assert!(pool.len() <= BGR_BUFFER_POOL_CAP);
    }
}
