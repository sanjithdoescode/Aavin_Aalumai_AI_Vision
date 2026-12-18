use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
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
    VideoFileConfig, VideoFileReader, WebcamReader, default_cctv_rtsp, mask_rtsp_url,
    record_gst_diagnostic,
};
use crossbeam_channel::Receiver;

use crate::state::{AppState, PipelineCmd};

const WORK_W: usize = 1280;
const WORK_H: usize = 720;

enum ActiveSource {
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
            Self::Sim(_) => {}
        }
    }
}

pub struct VisionPipeline {
    handle: Option<JoinHandle<()>>,
}

impl VisionPipeline {
    pub fn start(state: Arc<AppState>, cmd_rx: Receiver<PipelineCmd>, encoder: MjpegEncoder) -> Self {
        let handle = thread::Builder::new()
            .name("VisionPipeline".to_string())
            .spawn(move || run_pipeline_loop(state, cmd_rx, encoder))
            .ok();
        Self { handle }
    }

    pub fn join(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Resolve an upload filename safely inside `upload_dir` (rejects traversal).
pub fn resolve_upload_file(upload_dir: &Path, raw_name: &str) -> Option<PathBuf> {
    if raw_name.is_empty()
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
            ActiveSource::Sim(SimulationSource::new(WORK_W, WORK_H, fps)),
            "-1".to_string(),
            "Simulation (Continuous Conveyor Stream)".to_string(),
            "SIM".to_string(),
        ));
    }

    if matches!(lower.as_str(), "cctv" | "rtsp" | "network" | "hipc")
        || lower.starts_with("rtsp://")
    {
        let url = if lower.starts_with("rtsp://") {
            trimmed.to_string()
        } else {
            default_cctv_rtsp()
        };
        let masked = mask_rtsp_url(&url);
        let reader = GstRTSPReader::start(url, RtspConfig::default());
        return Ok((
            ActiveSource::Rtsp(reader),
            trimmed.to_string(),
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
        let reader = WebcamReader::start(idx, WORK_W as u32, WORK_H as u32);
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
                record_gst_diagnostic(format!("InferenceEngine init failed: {e:#}"));
                let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                rt.model_mode = format!("ERROR: {e}");
                rt.inference_provider = "error".to_string();
                None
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
                record_gst_diagnostic(format!("Initial source open failed ({e}); falling back to simulation"));
                open_source("-1", &state.cfg.upload_dir, state.cfg.max_fps).expect("sim source")
            }
        };
    {
        let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.camera_index = init_id;
        rt.active_source_label = init_label;
        rt.current_frame.pipeline_status = pipe_status.clone();
    }

    let mut last_fid = 0u64;
    let mut frame_counter = 0u64;
    let mut last_ok_frame = Instant::now();
    let mut cap_fps_ema = 0.0f64;
    let mut inf_fps_ema = 0.0f64;
    let mut last_cap_at: Option<Instant> = None;
    let mut last_inf_at: Option<Instant> = None;

    loop {
        // Handle pending control commands promptly
        let mut shutdown = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                PipelineCmd::Shutdown => {
                    shutdown = true;
                    break;
                }
                PipelineCmd::ResetShift => {
                    reg.reset();
                    motion = ConveyorMotionDetector::new(1.2, 10);
                }
                PipelineCmd::UnlockToleranceTracks => {
                    reg.unlock_tolerance_tracks();
                }
                PipelineCmd::SwitchSource { source, reply } => {
                    match open_source(&source, &state.cfg.upload_dir, state.cfg.max_fps) {
                        Ok((new_src, new_id, new_label, new_status)) => {
                            active.stop();
                            active = new_src;
                            pipe_status = new_status;
                            last_fid = 0;
                            last_ok_frame = Instant::now();
                            reg.reset();
                            motion = ConveyorMotionDetector::new(1.2, 10);
                            {
                                let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
                                rt.camera_index = new_id;
                                rt.active_source_label = new_label.clone();
                                rt.current_frame.pipeline_status = pipe_status.clone();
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
        if shutdown {
            break;
        }

        // Snapshot mutable settings once per frame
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
        let (maybe_payload, cur_decode_mode, rtsp_rec, loop_reset, cap_fid) = match &mut active {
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
                    last_fid = f.frame_id;
                    pipe_status = "LIVE".to_string();
                    (Some(f.payload), tel.decode_mode, tel.reconnect_count, false, f.frame_id)
                } else {
                    pipe_status = if tel.connected { "LIVE".to_string() } else { "STANDBY".to_string() };
                    (None, tel.decode_mode, tel.reconnect_count, false, last_fid)
                }
            }
            ActiveSource::File { reader, last_epoch } => {
                let got = reader.next_frame(Duration::from_millis(250));
                let mode = reader.decode_mode();
                if let Some(f) = got {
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
                    last_fid = f.frame_id;
                    pipe_status = "LIVE".to_string();
                    (Some(f.payload), "V4L2".to_string(), 0u64, false, f.frame_id)
                } else {
                    pipe_status = "STANDBY".to_string();
                    (None, "V4L2".to_string(), 0u64, false, last_fid)
                }
            }
        };

        let Some(payload) = maybe_payload else {
            let stalled = last_ok_frame.elapsed() > Duration::from_secs(3);
            let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.current_frame.pipeline_status = pipe_status.clone();
            rt.current_frame.decode_mode = cur_decode_mode;
            rt.current_frame.is_stalled = stalled;
            rt.current_frame.frame_age_ms = py_round(last_ok_frame.elapsed().as_secs_f64() * 1000.0, 1);
            rt.rtsp_reconnect_count = rtsp_rec;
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

        if loop_reset {
            reg.reset();
            motion = ConveyorMotionDetector::new(1.2, 10);
        }

        let need_stream = state.jpeg_hub.should_encode(false);
        let mut dt_p1 = 0.0;
        let mut dt_p2: Option<f64> = None;
        let mut dt_ov: Option<f64> = None;
        let mut host_bgr_opt: Option<BgrImage> = None;
        let mut gray_160_opt: Option<Vec<u8>> = None;
        let mut dets = Detections::empty();

        match payload {
            FramePayload::CudaNv12 { sample, info } => {
                if let Some(eng) = engine.as_mut() {
                    match MappedCudaNv12::map(&sample, &info, color) {
                        Ok(mapped) => {
                            let t_p1 = Instant::now();
                            match eng.predict_nv12_device(
                                mapped.y_ptr,
                                mapped.y_stride,
                                mapped.uv_ptr,
                                mapped.uv_stride,
                                mapped.width,
                                mapped.height,
                                WORK_W,
                                WORK_H,
                                color,
                                conf_thresh,
                            ) {
                                Ok(p1) => {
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
                                        WORK_W,
                                        WORK_H,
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
                                            dets = p1;
                                        }
                                    }
                                }
                                Err(e) => {
                                    record_gst_diagnostic(format!("Pass-1 NV12 error: {e:#}"));
                                    state.runtime.lock().unwrap_or_else(|e| e.into_inner()).capture_errors += 1;
                                }
                            }
                            if let Ok(g) = eng.extract_nv12_motion_gray_160x120(
                                mapped.y_ptr,
                                mapped.y_stride,
                                mapped.width,
                                mapped.height,
                                color.full_range,
                            ) {
                                gray_160_opt = Some(g);
                            }
                            // Only download 1280x720 BGR from VRAM when streaming or a crate is visible for snapshots
                            let has_crates = dets.classes.iter().any(|&c| c == 0 || c == 1);
                            if (need_stream || has_crates)
                                && let Ok(bgr) = eng.extract_nv12_bgr_crop(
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
                                    WORK_W,
                                    WORK_H,
                                    color,
                                )
                            {
                                host_bgr_opt = Some(bgr);
                            }
                        }
                        Err(e) => {
                            record_gst_diagnostic(format!("MappedCudaNv12 error: {e:#}"));
                            state.runtime.lock().unwrap_or_else(|e| e.into_inner()).capture_errors += 1;
                        }
                    }
                }
            }
            FramePayload::HostBgr { frame, hq_frame } => {
                if let Some(eng) = engine.as_mut() {
                    let t_p1 = Instant::now();
                    match eng.predict_bgr(&frame, conf_thresh) {
                        Ok(p1) => {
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
                                Err(_) => dets = p1,
                            }
                        }
                        Err(e) => {
                            record_gst_diagnostic(format!("Pass-1 BGR error: {e:#}"));
                            state.runtime.lock().unwrap_or_else(|e| e.into_inner()).capture_errors += 1;
                        }
                    }
                }
                host_bgr_opt = Some(frame);
            }
        }

        let t_track = Instant::now();
        let (ref_w, ref_h) = reg.get_reference_crate_size();
        let pred = reg.get_predicted_crate_centers();
        let mut crates = segment_crates_and_packets(
            &dets.boxes,
            &dets.scores,
            &dets.classes,
            WORK_W,
            WORK_H,
            DEFAULT_HUD_HEIGHT as i32,
            "auto",
            ref_w,
            ref_h,
            host_bgr_opt.as_ref(),
            Some(&pred),
        );
        let (disps, vecs) = reg.update_and_regulate(
            &mut crates,
            WORK_W,
            WORK_H,
            "auto",
            roi_margin,
            error_correction && !strict_mode,
        );
        let dt_inv = if cap_fps_ema > 1.0 { 1.0 / cap_fps_ema } else { 1.0 / 25.0 };
        if let Some(g) = gray_160_opt {
            let _ = motion.update_gray_160x120(g, WORK_W, WORK_H, &disps, Some(dt_inv), Some(&vecs));
        } else if let Some(ref bgr) = host_bgr_opt {
            let _ = motion.update(bgr, &disps, Some(dt_inv), Some(&vecs));
        }

        let axis = reg.motion_axis.clone();
        let gate_x = WORK_W as f64 * 0.50;
        let gate_y = WORK_H as f64 * 0.52;
        let active_idx = select_active_crate_idx(&crates, &axis, gate_x, gate_y);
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

        // Auto-log exited crates through SQLite WAL + Shift CSV + AsyncSnapshotWriter
        if auto_log {
            for ex in reg.collect_exited_crates(WORK_W, WORK_H, "auto", 6) {
                let ev = evaluate_crate_fields(
                    &ex.variant_counts,
                    Some(&ex.dominant_id),
                    ex.verified_packets,
                    ex.expected_packets,
                    ex.is_compensated,
                    &ex.regulation_note,
                    false,
                );
                let snap = ex.snapshot_frame.or_else(|| host_bgr_opt.clone());
                if let Err(e) = state.persist_crate_and_emit(
                    Some(ex.track_id),
                    ev.dominant_id,
                    ev.dominant_name,
                    ex.raw_optical_packets,
                    ev.verified_packets,
                    ev.expected_packets,
                    ev.total_liters,
                    ev.total_value_rs,
                    ev.is_compensated,
                    ev.overlap_note,
                    ev.verdict,
                    ev.verdict_level,
                    ex.variant_counts,
                    snap,
                ) {
                    eprintln!("[Auto-log persistence error]: {e:#}");
                }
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
                encoder.submit(bgr, now);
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

        {
            let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.source_frame_id = Some(cap_fid);
            rt.rtsp_reconnect_count = rtsp_rec;
            if annotated_for_trigger.is_some() {
                rt.annotated_frame = annotated_for_trigger;
            } else if !has_crate {
                rt.annotated_frame = None;
            }
            let st = &mut rt.current_frame;
            st.has_crate = has_crate;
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
            st.frame_age_ms = 0.0;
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
