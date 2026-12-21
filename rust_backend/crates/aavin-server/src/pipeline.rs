use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aavin_core::{BgrImage, evaluate_crate_fields, py_round};
use aavin_infer::{
    EngineConfig, InferenceEngine, Nv12ColorSpec, RefineOptions, refine_small_crates_bgr,
    refine_small_crates_nv12,
};
use aavin_track::{
    ConveyorMotionDetector, CrateAccuracyRegulator, Detections, SegmentedCrate,
    segment_crates_and_packets,
};
use aavin_video::{
    CrateOverlayItem, DEFAULT_HUD_HEIGHT, FramePayload, GstRTSPReader, HudOverlayInput,
    HudRenderer, MappedCudaNv12, MjpegEncoder, PacketOverlayItem, RtspConfig, SimulationSource,
    VideoFileConfig, VideoFileReader, WebcamReader, compute_work_dimensions, default_cctv_rtsp,
    has_cctv_credentials, mask_rtsp_url, record_gst_diagnostic,
};
use crossbeam_channel::Receiver;

use crate::state::{AppState, PipelineCmd};

const DEFAULT_WORK_W: usize = 1280;
const DEFAULT_WORK_H: usize = 720;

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
    step_tracking_for_frame_with_axis(
        dets,
        work_w,
        work_h,
        host_bgr_opt,
        gray_160_opt,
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
    let hud_h = (DEFAULT_HUD_HEIGHT as i32).min((work_h as i32 / 4).max(1));
    let (ref_w, ref_h) = reg.get_reference_crate_size();
    let pred = reg.get_predicted_crate_centers();
    let split_axis_hint = if axis_hint == "horizontal" || axis_hint == "vertical" {
        axis_hint
    } else if reg.motion_axis == "horizontal" || reg.motion_axis == "vertical" {
        reg.motion_axis.as_str()
    } else {
        "auto"
    };
    let mut crates = segment_crates_and_packets(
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
        Some(&pred),
    );
    let (disps, vecs) = reg.update_and_regulate(
        &mut crates,
        work_w,
        work_h,
        axis_hint,
        roi_margin,
        enable_compensation,
    );
    if let Some(g) = gray_160_opt {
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
                *state.pipeline_error.lock().unwrap_or_else(|l| l.into_inner()) =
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
    for ex in reg.collect_exited_crates(img_w, img_h, "auto", 6) {
        let tid = ex.track_id;
        state.stage_exit(shift_epoch, session_id, ex, fallback_frame)?;
        reg.mark_logged(Some(tid));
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
            let mut err = self
                .state
                .pipeline_error
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if err.is_none() {
                *err = Some("VisionPipeline loop terminated unexpectedly".to_string());
            }
        }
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
    if rel
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
        || !is_allowed_video_ext(rel)
    {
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
        let reader = GstRTSPReader::start(url, RtspConfig::default());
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
                max_loops: None,
                prefer_nvdec: true,
            },
        );
        return Ok((
            ActiveSource::File {
                reader,
                last_epoch: 0,
            },
            format!("file:{fname}"),
            format!("Video Loop: {fname}"),
            "LIVE".to_string(),
        ));
    }

    if let Ok(idx) = trimmed.parse::<u32>() {
        let reader = WebcamReader::start(idx, DEFAULT_WORK_W as u32, DEFAULT_WORK_H as u32);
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
        let ecfg = EngineConfig {
            ort_lib_path: state.cfg.ort_lib_path.clone(),
            onnx_path: state.cfg.onnx_path.clone(),
            trt_cache_dir: state.cfg.trt_cache_dir.clone(),
            dyn_pass2_onnx: state.cfg.dyn_pass2_onnx.clone(),
            dyn_pass2_cache_dir: state.cfg.dyn_pass2_cache_dir.clone(),
            device_id: 0,
        };
        match InferenceEngine::new(&ecfg) {
            Ok(eng) => {
                let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                rt.model_mode = eng.provider.display_label().to_string();
                rt.inference_provider = format!("{:?}", eng.provider);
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
                *state.pipeline_error.lock().unwrap_or_else(|l| l.into_inner()) = Some(msg);
                // Keep thread alive only to process control/shutdown cleanly while /healthz returns 503
                while !state.shutting_down.load(Ordering::Acquire) {
                    let cmd = match cmd_rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(cmd) => cmd,
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                        Err(_) => break,
                    };
                    match cmd {
                        PipelineCmd::Shutdown => break,
                        PipelineCmd::SwitchSource { reply, .. } => {
                            let _ = reply.send(Err("Inference engine failed to initialize".to_string()));
                        }
                        _ => {}
                    }
                }
                encoder.stop();
                return;
            }
        }
    };

    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let hud = HudRenderer::new();
    let color = Nv12ColorSpec::default();

    let (mut active, init_id, init_label, mut pipe_status) =
        match open_source(&state.cfg.initial_camera_source, &state.cfg.upload_dir, state.cfg.max_fps) {
            Ok(v) => v,
            Err(e) => {
                record_gst_diagnostic(format!("Initial source open failed: {e}"));
                (ActiveSource::Unavailable, mask_rtsp_url(&state.cfg.initial_camera_source),
                 "Source unavailable".into(), "ERROR".into())
            }
        };
    {
        let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.camera_index = init_id;
        rt.active_source_label = init_label;
        rt.current_frame.pipeline_status = pipe_status.clone();
    }

    let mut last_fid = 0u64;
    let mut last_reconnect_epoch = 0u64;
    let mut was_stalled = false;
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

    let mut tracker_epoch = state.shift_epoch.load(Ordering::Acquire);
    loop {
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
                PipelineCmd::SwitchSource { source, reply } => {
                    match open_source(&source, &state.cfg.upload_dir, state.cfg.max_fps) {
                        Ok((new_src, new_id, new_label, new_status)) => {
                            active.stop();
                            active = new_src;
                            pipe_status = new_status;
                            last_fid = 0;
                            last_reconnect_epoch = 0;
                            was_stalled = false;
                            last_ok_frame = Instant::now();
                            cap_fps_ema = 0.0;
                            inf_fps_ema = 0.0;
                            last_cap_at = None;
                            last_inf_at = None;
                            reg.reset();
                            motion = ConveyorMotionDetector::new(1.2, 10);
                            {
                                let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                                rt.source_session_id = rt.source_session_id.saturating_add(1);
                                source_session_id = rt.source_session_id;
                                rt.active_track_id = None;
                                rt.active_track_logged = false;
                                rt.source_frame_id = None;
                                rt.captured_at = None;
                                rt.current_frame = Default::default();
                                rt.camera_index = new_id;
                                rt.active_source_label = new_label.clone();
                                rt.current_frame.pipeline_status = pipe_status.clone();
                                rt.current_frame.has_crate = false;
                                rt.current_frame.active_track_id = None;
                                rt.current_frame.active_is_logged = false;
                                rt.annotated_frame = None;
                            }
                            state.add_alert(format!("Switched camera source: {new_label}"), "info", None);
                            let _ = reply.send(Ok(format!("Switched to {new_label}")));
                        }
                        Err(err) => {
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
            motion = ConveyorMotionDetector::new(1.2, 10);
            source_session_id = state.runtime.lock().unwrap_or_else(|e| e.into_inner()).source_session_id;
            tracker_epoch = frame_shift_epoch;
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
                    (Some(f.payload), tel.decode_mode, tel.reconnect_count, rec_reset, f.frame_id)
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
                    pipe_status = "LIVE".to_string();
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
                    (Some(f.payload), "V4L2".to_string(), 0u64, rec_reset, f.frame_id)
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
            let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.current_frame.pipeline_status = if stalled && pipe_status == "LIVE" {
                "STALE".to_string()
            } else {
                pipe_status.clone()
            };
            rt.current_frame.decode_mode = cur_decode_mode;
            rt.current_frame.is_stalled = stalled;
            rt.current_frame.frame_age_ms = py_round(last_ok_frame.elapsed().as_secs_f64() * 1000.0, 1);
            rt.rtsp_reconnect_count = rtsp_rec;
            if stalled || pipe_status == "STANDBY" {
                rt.annotated_frame = None;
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
            }
            continue;
        };

        let dt_decode_ms = t_frame_start.elapsed().as_secs_f64() * 1000.0;
        let now = Instant::now();
        if let Some(prev) = last_cap_at {
            let dt = now.duration_since(prev).as_secs_f64();
            if dt > 0.0 {
                let f = 1.0 / dt;
                cap_fps_ema = if cap_fps_ema <= 0.0 { f } else { cap_fps_ema * 0.8 + f * 0.2 };
            }
        }
        last_cap_at = Some(now);
        last_ok_frame = now;

        if loop_reset || was_stalled {
            reg.reset();
            motion = ConveyorMotionDetector::new(1.2, 10);
            cap_fps_ema = 0.0;
            inf_fps_ema = 0.0;
            last_cap_at = None;
            last_inf_at = None;
            was_stalled = false;
            let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.source_session_id = rt.source_session_id.saturating_add(1);
            source_session_id = rt.source_session_id;
            rt.active_track_id = None;
            rt.active_track_logged = false;
            rt.annotated_frame = None;
        }

        let captured_at = captured_at.unwrap_or(now);
        let need_stream = state.jpeg_hub.should_encode(false);
        let mut dt_p1 = 0.0;
        let mut dt_p2: Option<f64> = None;
        let mut dt_ov: Option<f64> = None;
        let mut host_bgr_opt: Option<BgrImage> = None;
        let mut gray_160_opt: Option<Vec<u8>> = None;
        let mut dets = Detections::empty();
        let mut valid = engine.is_none();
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
                            ) {
                                Ok(p1) => {
                                    valid = true;
                                    dt_p1 = t_p1.elapsed().as_secs_f64() * 1000.0;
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
                                            allow_tta: frame_counter.is_multiple_of(2),
                                            disable_refine: false,
                                        },
                                    ) {
                                        Ok((p2, did_crop)) => {
                                            if did_crop {
                                                dt_p2 = Some(t_p2.elapsed().as_secs_f64() * 1000.0);
                                            }
                                            dets = p2;
                                        }
                                        Err(e) => {
                                            record_gst_diagnostic(format!("Pass-2 NV12 error: {e:#}"));
                                            valid = false;
                                        }
                                    }
                                }
                                Err(e) => {
                                    record_gst_diagnostic(format!("Pass-1 NV12 error: {e:#}"));
                                }
                            }
                            match eng.extract_nv12_motion_gray_160x120(
                                mapped.y_ptr,
                                mapped.y_stride,
                                mapped.width,
                                mapped.height,
                                color.full_range,
                            ) {
                                Ok(g) => gray_160_opt = Some(g),
                                Err(e) => {
                                    record_gst_diagnostic(format!("NV12 motion extraction failed: {e:#}"));
                                    valid = false;
                                }
                            }
                            // Packet-only clusters also need divider evidence, even without a viewer.
                            if need_stream || !dets.is_empty() {
                                let bgr_res = match eng.take_nv12_work_bgr(mww, mwh) {
                                    Ok(Some(bgr)) => Ok(bgr),
                                    Ok(None) => eng.extract_nv12_bgr_crop(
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
                                    ),
                                    Err(e) => Err(e),
                                };
                                match bgr_res {
                                    Ok(bgr) => host_bgr_opt = Some(bgr),
                                    Err(e) => {
                                        record_gst_diagnostic(format!("NV12 BGR extraction failed: {e:#}"));
                                        valid &= dets.is_empty();
                                    }
                                }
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
                    match eng.predict_bgr(&frame, conf_thresh) {
                        Ok(p1) => {
                            valid = true;
                            dt_p1 = t_p1.elapsed().as_secs_f64() * 1000.0;
                            let (locked, hints) = reg.get_locked_and_dom_hints();
                            let t_p2 = Instant::now();
                            match refine_small_crates_bgr(
                                eng,
                                &frame,
                                hq_frame.as_ref(),
                                &p1,
                                &locked,
                                &hints,
                                RefineOptions {
                                    conf_thresh,
                                    max_crops: 1,
                                    enable_crop_enhance: false,
                                    enable_tta: true,
                                    allow_tta: frame_counter.is_multiple_of(2),
                                    disable_refine: false,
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
            // A failed inference is not an observation of an empty conveyor.
            let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.capture_errors += 1;
            rt.current_frame = Default::default();
            rt.current_frame.pipeline_status = "ERROR".into();
            rt.current_frame.is_stalled = true;
            rt.active_track_id = None;
            rt.annotated_frame = None;
            continue;
        }
        let t_track = Instant::now();
        let dt_inv = if cap_fps_ema > 1.0 { 1.0 / cap_fps_ema } else { 1.0 / 25.0 };
        let axis_hint = if matches!(active, ActiveSource::Rtsp(_)) { "horizontal" } else { "auto" };
        let (crates, active_idx, axis, gate_x, gate_y) = step_tracking_for_frame_with_axis(
            &dets,
            work_w,
            work_h,
            host_bgr_opt.as_ref(),
            gray_160_opt,
            &mut reg,
            &mut motion,
            axis_hint,
            roi_margin,
            error_correction && !strict_mode,
            dt_inv,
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

        // Keep best clean snapshot for active unlogged ROI tracks
        if let Some(ref frame) = host_bgr_opt {
            for (ci, c) in crates.iter().enumerate() {
                if !c.in_roi || c.is_logged {
                    continue;
                }
                if let Some(tr) = reg.tracks.get_mut(&c.track_id)
                    && !tr.is_logged
                {
                    let is_act = i64::from(Some(ci) == active_idx);
                    let dist = (c.center.0 - gate_x).hypot(c.center.1 - gate_y);
                    let score = (is_act, c.verified_packets, c.raw_optical_packets, c.frames_in_roi, -dist);
                    if score > tr.best_snapshot_score {
                        tr.best_snapshot_score = score;
                        tr.best_snapshot_frame = Some(frame.clone());
                    }
                }
            }
        }

        // Never advance the tracker or reset it while an accepted exit is
        // still only in memory. A full journal degrades readiness immediately.
        if auto_log {
            while let Err(e) = flush_auto_log_exits(
                &state,
                &mut reg,
                host_bgr_opt.as_ref(),
                work_w,
                work_h,
                frame_shift_epoch,
                source_session_id,
            ) {
                eprintln!("Inspection journal unavailable, pausing tracking: {e:#}");
                if state.shutting_down.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(500));
            }
        } else {
            // Match Python's explicit pause semantics. Never backfill a paused
            // exit when the operator enables automatic logging again.
            for ex in reg.collect_exited_crates(work_w, work_h, "auto", 6) {
                reg.mark_logged(Some(ex.track_id));
            }
        }

        let dt_track_ms = t_track.elapsed().as_secs_f64() * 1000.0;

        // Render HUD & submit to turbojpeg encoder ONLY when active MJPEG subscribers exist
        let mut annotated_for_trigger: Option<BgrImage> = None;
        if let Some(mut bgr) = host_bgr_opt
            && (need_stream || has_crate)
        {
            if need_stream {
                let t_ov = Instant::now();
                let overlay_crates: Vec<CrateOverlayItem> = crates
                    .iter()
                    .enumerate()
                    .map(|(ci, c)| {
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
                        CrateOverlayItem {
                            bbox: c.bbox,
                            is_active: Some(ci) == active_idx,
                            is_passed_locked: c.is_passed_locked,
                            track_id: (c.track_id > 0).then_some(c.track_id as u64),
                            dominant_name: ev.dominant_name,
                            verified_packets: ev.verified_packets,
                            verdict: ev.verdict,
                            gate_status: if c.is_passed_locked {
                                "PASSED LOCKED".to_string()
                            } else if c.in_roi {
                                "IN ROI".to_string()
                            } else {
                                "QUEUE [STANDBY]".to_string()
                            },
                            color_bgr: ev.color_bgr,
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
                if has_crate {
                    annotated_for_trigger = Some(bgr.clone());
                }
                encoder.submit(bgr, captured_at);
            } else if has_crate {
                annotated_for_trigger = Some(bgr);
            }
        }

        let dt_total_ms = t_frame_start.elapsed().as_secs_f64() * 1000.0;
        let inf_now = Instant::now();
        if let Some(prev) = last_inf_at {
            let dt = inf_now.duration_since(prev).as_secs_f64();
            if dt > 0.0 {
                let f = 1.0 / dt;
                inf_fps_ema = if inf_fps_ema <= 0.0 { f } else { inf_fps_ema * 0.8 + f * 0.2 };
            }
        }
        last_inf_at = Some(inf_now);
        state
            .timings
            .record(dt_decode_ms, dt_p1, dt_p2, dt_track_ms, dt_ov, dt_total_ms);

        let active_tid = active_idx.map(|ai| crates[ai].track_id);
        let active_logged_in_reg = active_idx.is_some_and(|ai| crates[ai].is_logged);

        {
            let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if frame_shift_epoch != state.shift_epoch.load(Ordering::Acquire) {
                continue;
            }
            if !loop_reset && matches!(active, ActiveSource::Rtsp(_) | ActiveSource::Webcam(_))
                && let Some(prev) = rt.source_frame_id
            {
                rt.skipped_live_frames += cap_fid.saturating_sub(prev.saturating_add(1));
            }
            rt.captured_at = Some(captured_at);
            let active_logged = active_logged_in_reg
                || active_tid.is_some_and(|tid| rt.logged_tracks.contains(&(source_session_id, tid)));
            rt.source_frame_id = Some(cap_fid);
            rt.rtsp_reconnect_count = rtsp_rec;
            rt.active_track_id = active_tid;
            rt.active_track_logged = active_logged;
            rt.annotated_frame = annotated_for_trigger;
            let st = &mut rt.current_frame;
            st.has_crate = has_crate;
            st.inspection_ready = active_idx.is_some_and(|i| {
                let c = &crates[i];
                !c.is_scanning && c.in_center_gate && !active_logged
                    && reg.tracks.get(&c.track_id).is_some_and(|tr| tr.locked_result.is_some())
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
        }

        frame_counter += 1;
    }

    active.stop();
    encoder.stop();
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
