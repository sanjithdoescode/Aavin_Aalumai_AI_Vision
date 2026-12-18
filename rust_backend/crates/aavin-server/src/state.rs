use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use aavin_core::{
    APP_VERSION, AlertRecord, BgrImage, BoothState, CrateRecord, DiagnosticsData, FrameStatus,
    ProductionStats, ShiftTotalsUpdate, default_booth_state, default_variant_counts, py_round,
};
use aavin_store::{
    AsyncSnapshotWriter, ProductionDB, append_crate_to_shift_log, classify_shift_now,
};
use aavin_video::{JpegStreamHub, check_gstreamer_capabilities, get_gst_diagnostics};
use anyhow::Result;
use chrono::Local;
use crossbeam_channel::Sender;
use tokio::sync::broadcast;

use crate::config::ServerConfig;
use crate::telemetry::{GpuTelemetry, StageTimings};

pub const RECENT_CRATES_CAP: usize = 50;
pub const RECENT_ALERTS_CAP: usize = 40;

#[derive(Debug, Clone)]
pub enum SseEvent {
    Tick(String),
    Crate(String),
    Alert(String),
    Reset,
}

#[derive(Debug)]
pub enum PipelineCmd {
    SwitchSource {
        source: String,
        reply: Sender<Result<String, String>>,
    },
    ResetShift,
    UnlockToleranceTracks,
    Shutdown,
}

pub struct RuntimeState {
    pub shift_id: i64,
    pub shift_start: String,
    pub total_crates: i64,
    pub passed_crates: i64,
    pub defect_crates: i64,
    pub total_packets: i64,
    pub total_liters: f64,
    pub total_value_rs: f64,
    pub crate_variant_counts: BTreeMap<String, i64>,
    pub variant_counts: BTreeMap<String, i64>,
    pub booth: BoothState,
    pub recent_crates: VecDeque<CrateRecord>,
    pub alerts: VecDeque<AlertRecord>,
    pub current_frame: FrameStatus,
    pub annotated_frame: Option<BgrImage>,
    pub camera_index: String,
    pub active_source_label: String,
    pub confidence_threshold: f64,
    pub auto_log_enabled: bool,
    pub strict_counting: bool,
    pub error_correction_enabled: bool,
    pub roi_margin: f64,
    pub model_mode: String,
    pub inference_provider: String,
    pub gpu_pipeline: String,
    pub capture_errors: u64,
    pub audit_errors: u64,
    pub skipped_live_frames: u64,
    pub source_frame_id: Option<u64>,
    pub rtsp_reconnect_count: u64,
}

pub struct AppState {
    pub cfg: ServerConfig,
    pub db: ProductionDB,
    pub snapshot_writer: AsyncSnapshotWriter,
    pub jpeg_hub: Arc<JpegStreamHub>,
    pub sse_tx: broadcast::Sender<SseEvent>,
    pub gpu: GpuTelemetry,
    pub timings: StageTimings,
    pub runtime: Mutex<RuntimeState>,
    pub cmd_tx: Sender<PipelineCmd>,
}

impl AppState {
    pub fn init(
        cfg: ServerConfig,
        jpeg_hub: Arc<JpegStreamHub>,
        cmd_tx: Sender<PipelineCmd>,
    ) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&cfg.data_dir)?;
        std::fs::create_dir_all(&cfg.snapshot_dir)?;
        std::fs::create_dir_all(&cfg.upload_dir)?;
        std::fs::create_dir_all(&cfg.logs_dir)?;

        let db = ProductionDB::open(&cfg.db_path)?;
        let (def_cv, def_v) = ProductionDB::default_crate_and_variant_maps();
        let shift = db.get_or_create_active_shift(&def_cv, &def_v)?;
        let booth = db.get_or_init_booth(&default_booth_state())?;
        let recent_crates_vec = db.get_recent_crates(shift.shift_id, RECENT_CRATES_CAP)?;
        let recent_alerts_vec = db.get_recent_alerts(shift.shift_id, RECENT_ALERTS_CAP)?;
        let error_correction_enabled = db
            .get_setting("error_correction_enabled")?
            .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true);

        let snapshot_writer =
            AsyncSnapshotWriter::start(&cfg.snapshot_dir, 7, 5 * 1024 * 1024 * 1024);
        let (sse_tx, _) = broadcast::channel::<SseEvent>(256);

        let runtime = RuntimeState {
            shift_id: shift.shift_id,
            shift_start: shift.started_at,
            total_crates: shift.total_crates,
            passed_crates: shift.passed_crates,
            defect_crates: shift.defect_crates,
            total_packets: shift.total_packets,
            total_liters: shift.total_liters,
            total_value_rs: shift.total_value_rs,
            crate_variant_counts: shift.crate_variant_counts,
            variant_counts: shift.variant_counts,
            booth,
            recent_crates: recent_crates_vec.into_iter().collect(),
            alerts: recent_alerts_vec.into_iter().collect(),
            current_frame: FrameStatus::default(),
            annotated_frame: None,
            camera_index: cfg.initial_camera_source.clone(),
            active_source_label: "Initializing...".to_string(),
            confidence_threshold: 0.40,
            auto_log_enabled: true,
            strict_counting: false,
            error_correction_enabled,
            roi_margin: 0.20,
            model_mode: if cfg.no_infer {
                "NO-INFER (API Test)".to_string()
            } else {
                "Initializing TensorRT...".to_string()
            },
            inference_provider: if cfg.no_infer {
                "disabled".to_string()
            } else {
                "initializing".to_string()
            },
            gpu_pipeline: if cfg.no_infer {
                "disabled".to_string()
            } else if cfg.batched_tta {
                "cuda_nv12_zero_copy_b2_tta".to_string()
            } else {
                "cuda_nv12_zero_copy".to_string()
            },
            capture_errors: 0,
            audit_errors: 0,
            skipped_live_frames: 0,
            source_frame_id: None,
            rtsp_reconnect_count: 0,
        };

        Ok(Arc::new(Self {
            cfg,
            db,
            snapshot_writer,
            jpeg_hub,
            sse_tx,
            gpu: GpuTelemetry::new(),
            timings: StageTimings::new(),
            runtime: Mutex::new(runtime),
            cmd_tx,
        }))
    }

    pub fn make_alert(message: String, level: &str, crate_id: Option<&str>) -> AlertRecord {
        AlertRecord {
            timestamp: Local::now().format("%H:%M:%S").to_string(),
            message,
            level: level.to_string(),
            crate_id: Some(crate_id.unwrap_or("N/A").to_string()),
        }
    }

    pub fn add_alert(&self, message: String, level: &str, crate_id: Option<&str>) {
        let alert = Self::make_alert(message, level, crate_id);
        let shift_id = {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if rt.alerts.len() >= RECENT_ALERTS_CAP {
                rt.alerts.pop_back();
            }
            rt.alerts.push_front(alert.clone());
            rt.shift_id
        };
        if let Err(e) = self.db.insert_alert(shift_id, &alert) {
            eprintln!("[DB Alert Note]: {e}");
        }
        if let Ok(json) = serde_json::to_string(&alert) {
            let _ = self.sse_tx.send(SseEvent::Alert(json));
        }
    }

    pub fn reset_shift(&self) -> Result<()> {
        let (def_cv, def_v) = ProductionDB::default_crate_and_variant_maps();
        let next = self.db.start_new_shift(&def_cv, &def_v)?;
        {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.shift_id = next.shift_id;
            rt.shift_start = next.started_at;
            rt.total_crates = 0;
            rt.passed_crates = 0;
            rt.defect_crates = 0;
            rt.total_packets = 0;
            rt.total_liters = 0.0;
            rt.total_value_rs = 0.0;
            rt.crate_variant_counts = default_variant_counts();
            rt.variant_counts = default_variant_counts();
            rt.recent_crates.clear();
            rt.alerts.clear();
        }
        self.timings.reset();
        let _ = self.cmd_tx.try_send(PipelineCmd::ResetShift);
        let _ = self.sse_tx.send(SseEvent::Reset);
        self.add_alert("Shift statistics have been reset.".to_string(), "info", None);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn persist_crate_and_emit(
        &self,
        track_id: Option<i64>,
        dominant_id: String,
        dominant_name: String,
        raw_optical_packets: i64,
        verified_packets: i64,
        expected_packets: i64,
        total_liters: f64,
        total_value_rs: f64,
        is_compensated: bool,
        overlap_note: String,
        verdict: String,
        verdict_level: String,
        breakdown: BTreeMap<String, i64>,
        snapshot_frame: Option<BgrImage>,
    ) -> Result<CrateRecord> {
        let now_dt = Local::now();
        let tid_suffix = track_id
            .map(|t| format!("-T{t}"))
            .unwrap_or_default();
        let crate_id = format!("CR-{}{tid_suffix}", now_dt.format("%H%M%S"));
        let snap_filename = format!("crate_{crate_id}.jpg");
        let thumb_filename = format!("thumb_{crate_id}.jpg");
        let snap_path = self.cfg.snapshot_dir.join(&snap_filename);
        let thumb_path = self.cfg.snapshot_dir.join(&thumb_filename);

        let rec = CrateRecord {
            crate_id: crate_id.clone(),
            timestamp: now_dt.format("%H:%M:%S").to_string(),
            dominant_name,
            dominant_id: dominant_id.clone(),
            raw_optical_packets,
            verified_packets,
            total_packets: verified_packets,
            is_compensated,
            overlap_note,
            expected_packets,
            total_liters: py_round(total_liters, 2),
            total_value_rs: py_round(total_value_rs, 2),
            verdict: verdict.clone(),
            verdict_level: verdict_level.clone(),
            breakdown: breakdown.clone(),
            snapshot_url: format!("/snapshots/{snap_filename}"),
            thumbnail_url: format!("/snapshots/{thumb_filename}"),
        };

        let passed = verdict_level == "pass";
        let alert = if passed {
            None
        } else {
            Some(Self::make_alert(
                format!("Defect on {crate_id}: {verdict}"),
                &verdict_level,
                Some(&crate_id),
            ))
        };

        let (shift_id, totals, booth_next) = {
            let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            let mut cv = rt.crate_variant_counts.clone();
            if dominant_id != "none" && dominant_id != "empty_crate" {
                *cv.entry(dominant_id).or_insert(0) += 1;
            }
            let mut v = rt.variant_counts.clone();
            let mut booth = rt.booth.clone();
            for (k, cnt) in &breakdown {
                if *cnt > 0 {
                    *v.entry(k.clone()).or_insert(0) += *cnt;
                    *booth.loaded.entry(k.clone()).or_insert(0) += *cnt;
                }
            }
            let totals = ShiftTotalsUpdate {
                total_crates: rt.total_crates + 1,
                passed_crates: rt.passed_crates + i64::from(passed),
                defect_crates: rt.defect_crates + i64::from(!passed),
                total_packets: rt.total_packets + verified_packets,
                total_liters: py_round(rt.total_liters + rec.total_liters, 2),
                total_value_rs: py_round(rt.total_value_rs + rec.total_value_rs, 2),
                crate_variant_counts: cv,
                variant_counts: v,
            };
            (rt.shift_id, totals, booth)
        };

        self.db
            .persist_inspection(shift_id, &rec, &totals, &booth_next, alert.as_ref())?;

        // Update in-memory snapshot only after atomic SQLite commit succeeds
        {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.total_crates = totals.total_crates;
            rt.passed_crates = totals.passed_crates;
            rt.defect_crates = totals.defect_crates;
            rt.total_packets = totals.total_packets;
            rt.total_liters = totals.total_liters;
            rt.total_value_rs = totals.total_value_rs;
            rt.crate_variant_counts = totals.crate_variant_counts;
            rt.variant_counts = totals.variant_counts;
            rt.booth = booth_next;
            if rt.recent_crates.len() >= RECENT_CRATES_CAP {
                rt.recent_crates.pop_back();
            }
            rt.recent_crates.push_front(rec.clone());
            if let Some(ref al) = alert {
                if rt.alerts.len() >= RECENT_ALERTS_CAP {
                    rt.alerts.pop_back();
                }
                rt.alerts.push_front(al.clone());
            }
        }

        if let Err(e) = append_crate_to_shift_log(&self.cfg.logs_dir, now_dt.naive_local(), &rec) {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.audit_errors += 1;
            eprintln!("[Shift CSV Log Note]: {e}");
        }

        if let Some(frame) = snapshot_frame {
            self.snapshot_writer.enqueue(snap_path, thumb_path, frame);
        }

        if let Ok(json) = serde_json::to_string(&rec) {
            let _ = self.sse_tx.send(SseEvent::Crate(json));
        }
        if let Some(ref al) = alert
            && let Ok(json) = serde_json::to_string(al)
        {
            let _ = self.sse_tx.send(SseEvent::Alert(json));
        }

        Ok(rec)
    }

    pub fn build_stats_payload(&self) -> ProductionStats {
        let gpu = self.gpu.sample(false);
        let subs = self.jpeg_hub.subscriber_count();
        let enc_fps = self.jpeg_hub.encode_fps();
        let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        let mut frame = rt.current_frame.clone();
        frame.stream_subscribers = subs;
        frame.encode_fps = py_round(enc_fps, 1);
        frame.stream_fps = if subs > 0 {
            py_round(enc_fps, 1)
        } else {
            0.0
        };
        let pass_rate = if rt.total_crates > 0 {
            py_round((rt.passed_crates as f64 / rt.total_crates as f64) * 100.0, 1)
        } else {
            100.0
        };
        ProductionStats {
            shift_start: rt.shift_start.clone(),
            server_time: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            current_shift: classify_shift_now(),
            total_crates: rt.total_crates,
            passed_crates: rt.passed_crates,
            defect_crates: rt.defect_crates,
            pass_rate_pct: pass_rate,
            total_packets: rt.total_packets,
            total_liters: py_round(rt.total_liters, 2),
            total_value_rs: py_round(rt.total_value_rs, 2),
            crate_variant_counts: rt.crate_variant_counts.clone(),
            variant_counts: rt.variant_counts.clone(),
            current_frame: frame,
            model_mode: rt.model_mode.clone(),
            gpu_vram_mb: gpu.used_mb,
            gpu_total_mb: gpu.total_mb,
            gpu_name: gpu.name,
            camera_index: serde_json::Value::String(rt.camera_index.clone()),
            confidence_threshold: rt.confidence_threshold,
            auto_log_enabled: rt.auto_log_enabled,
            error_correction_enabled: rt.error_correction_enabled,
            app_version: APP_VERSION.to_string(),
        }
    }

    pub fn build_health_payload(&self) -> (bool, serde_json::Value) {
        let gpu = self.gpu.sample(false);
        let subs = self.jpeg_hub.subscriber_count();
        let enc_fps = py_round(self.jpeg_hub.encode_fps(), 1);
        let (p50_ms, p95_ms) = self.timings.inference_p50_p95();
        let stages = self.timings.snapshot();
        let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        let pipeline_status = rt.current_frame.pipeline_status.clone();
        let healthy = matches!(
            pipeline_status.as_str(),
            "LIVE" | "SIM" | "STANDBY" | "starting"
        );
        let payload = serde_json::json!({
            "status": if healthy { "ok" } else { "degraded" },
            "pipeline_status": pipeline_status,
            "decode_mode": rt.current_frame.decode_mode,
            "capture_fps": rt.current_frame.capture_fps,
            "source_fps": if pipeline_status == "STANDBY" { 0.0 } else { rt.current_frame.capture_fps },
            "processed_fps": rt.current_frame.inference_fps,
            "skipped_live_frames": rt.skipped_live_frames,
            "source_frame_id": rt.source_frame_id,
            "inference_provider": rt.inference_provider,
            "gpu_pipeline": rt.gpu_pipeline,
            "stage_timings_ms": stages,
            "capture_errors": rt.capture_errors,
            "audit_errors": rt.audit_errors,
            "inference_fps": rt.current_frame.inference_fps,
            "inference_p50_ms": p50_ms,
            "inference_p95_ms": p95_ms,
            "encode_fps": enc_fps,
            "stream_fps": if subs > 0 { enc_fps } else { 0.0 },
            "frame_age_ms": rt.current_frame.frame_age_ms,
            "rtsp_reconnect_count": rt.rtsp_reconnect_count,
            "snapshot_queue_depth": self.snapshot_writer.queue_depth(),
            "db_write_ms": self.db.last_write_ms(),
            "strict_counting": rt.strict_counting,
            "error_correction_enabled": rt.error_correction_enabled,
            "roi_margin": rt.roi_margin,
            "gpu_vram_mb": gpu.used_mb,
            "gpu_total_mb": gpu.total_mb,
            "gpu_name": gpu.name,
            "model_mode": rt.model_mode,
            "subscribers": subs,
            "active_source": rt.active_source_label,
            "app_version": APP_VERSION,
        });
        (healthy, payload)
    }

    pub fn build_diagnostics_payload(&self) -> DiagnosticsData {
        let gpu = self.gpu.sample(true);
        let subs = self.jpeg_hub.subscriber_count();
        let stages = self.timings.snapshot();
        let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        DiagnosticsData {
            gstreamer_caps: check_gstreamer_capabilities(),
            gstreamer_logs: get_gst_diagnostics(),
            gpu_vram_mb: gpu.used_mb,
            gpu_total_mb: gpu.total_mb,
            gpu_name: gpu.name,
            model_mode: rt.model_mode.clone(),
            camera_source: serde_json::Value::String(rt.camera_index.clone()),
            active_source_label: rt.active_source_label.clone(),
            pipeline_status: rt.current_frame.pipeline_status.clone(),
            decode_mode: rt.current_frame.decode_mode.clone(),
            stream_subscribers: subs,
            app_version: APP_VERSION.to_string(),
            stage_timings_ms: Some(stages),
            db_last_write_ms: Some(self.db.last_write_ms()),
        }
    }
}
