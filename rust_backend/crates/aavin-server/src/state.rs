use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use aavin_core::{
    APP_VERSION, AlertRecord, BgrImage, BoothState, CrateRecord, DiagnosticsData, FrameStatus,
    ProductionStats, ShiftTotalsUpdate, default_booth_state, default_variant_counts, py_round,
};
use aavin_store::{
    AsyncSnapshotWriter, InspectionOutbox, PendingInspection, ProductionDB, append_crate_to_shift_log, classify_shift_now,
};
use aavin_video::{JpegStreamHub, check_gstreamer_capabilities, get_gst_diagnostics, mask_rtsp_url};
use anyhow::Result;
use chrono::Local;
use crossbeam_channel::Sender;
use tokio::sync::{broadcast, watch};

use crate::auth::OperatorAuth;
use crate::config::ServerConfig;
use crate::telemetry::{GpuTelemetry, StageTimings};

static CRATE_ID_SEQ: AtomicU64 = AtomicU64::new(1);
static INSTANCE_TAG: OnceLock<String> = OnceLock::new();

fn process_instance_tag() -> &'static str {
    INSTANCE_TAG
        .get_or_init(|| {
            use std::io::Read;
            let mut entropy = std::process::id() as u64;
            if let Ok(d) = SystemTime::now().duration_since(UNIX_EPOCH) {
                entropy ^= (d.as_nanos() as u64).rotate_left(17);
            }
            let mut buf = [0u8; 4];
            if let Ok(mut f) = std::fs::File::open("/dev/urandom")
                && f.read_exact(&mut buf).is_ok()
            {
                let rand_u32 = u32::from_le_bytes(buf) as u64;
                entropy ^= rand_u32.rotate_left(7);
            }
            format!("{:04x}", (entropy & 0xFFFF))
        })
        .as_str()
}

pub fn generate_unique_crate_id(now_dt: chrono::DateTime<Local>, track_id: Option<i64>) -> String {
    let seq = CRATE_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    let inst = process_instance_tag();
    let tid_suffix = track_id.map(|t| format!("-T{t}")).unwrap_or_default();
    format!(
        "CR-{}-{inst}{seq:04x}{tid_suffix}",
        now_dt.format("%Y%m%d-%H%M%S%3f")
    )
}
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
    MarkTrackLogged {
        session_id: u64,
        track_id: i64,
    },
    Shutdown,
}

#[derive(Debug)]
pub enum ManualTriggerError {
    NoCrate,
    StaleFrame(String),
    AlreadyLogged,
    DbError(anyhow::Error),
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
    pub consecutive_db_failures: u64,
    pub last_persist_error: Option<String>,
    pub skipped_live_frames: u64,
    pub source_frame_id: Option<u64>,
    pub captured_at: Option<std::time::Instant>,
    pub rtsp_reconnect_count: u64,
    pub source_session_id: u64,
    pub active_track_id: Option<i64>,
    pub active_track_logged: bool,
    pub logged_tracks: HashSet<(u64, i64)>,
    pub logged_tracks_order: VecDeque<(u64, i64)>,
}

pub struct AppState {
    pub cfg: ServerConfig,
    pub db: ProductionDB,
    pub outbox: InspectionOutbox,
    // Admission serializes auto exits against manual logging and reset. The
    // background worker only takes persist_lock, never admission.
    admission: Mutex<()>,
    pub journal_blocked: AtomicBool,
    worker_failed: AtomicBool,
    pub auth: OperatorAuth,
    pub snapshot_writer: AsyncSnapshotWriter,
    pub jpeg_hub: Arc<JpegStreamHub>,
    pub sse_tx: broadcast::Sender<SseEvent>,
    pub gpu: GpuTelemetry,
    pub timings: StageTimings,
    pub runtime: Mutex<RuntimeState>,
    pub persist_lock: Mutex<()>,
    pub(crate) upload_lock: tokio::sync::Mutex<()>,
    pub shift_epoch: AtomicU64,
    pub pipeline_started: AtomicBool,
    pub pipeline_exited: AtomicBool,
    pub pipeline_error: Mutex<Option<String>>,
    pub shutting_down: AtomicBool,
    pub shutdown_tx: watch::Sender<bool>,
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
        let auth = OperatorAuth::load_or_init(&cfg.data_dir)?;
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
        let (shutdown_tx, _) = watch::channel(false);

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
            camera_index: mask_rtsp_url(&cfg.initial_camera_source),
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
            consecutive_db_failures: 0,
            last_persist_error: None,
            skipped_live_frames: 0,
            source_frame_id: None,
            captured_at: None,
            rtsp_reconnect_count: 0,
            source_session_id: 1,
            active_track_id: None,
            active_track_logged: false,
            logged_tracks: HashSet::new(),
            logged_tracks_order: VecDeque::with_capacity(2048),
        };

        Ok(Arc::new(Self {
            outbox: InspectionOutbox::open(&cfg.data_dir)?,
            admission: Mutex::new(()),
            journal_blocked: AtomicBool::new(false),
            worker_failed: AtomicBool::new(false),
            cfg,
            db,
            auth,
            snapshot_writer,
            jpeg_hub,
            sse_tx,
            gpu: GpuTelemetry::new(),
            timings: StageTimings::new(),
            runtime: Mutex::new(runtime),
            persist_lock: Mutex::new(()),
            upload_lock: tokio::sync::Mutex::new(()),
            shift_epoch: AtomicU64::new(0),
            pipeline_started: AtomicBool::new(false),
            pipeline_exited: AtomicBool::new(false),
            pipeline_error: Mutex::new(None),
            shutting_down: AtomicBool::new(false),
            shutdown_tx,
            cmd_tx,
        }))
    }

    pub fn api_token(&self) -> &str {
        self.auth.token()
    }

    /// Signal SSE/MJPEG streams and pipeline workers to terminate promptly.
    pub fn request_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        let _ = self.shutdown_tx.send(true);
        self.jpeg_hub.close();
        let _ = self.cmd_tx.try_send(PipelineCmd::Shutdown);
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
        let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
        let _persist_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (def_cv, def_v) = ProductionDB::default_crate_and_variant_maps();
        anyhow::ensure!(self.outbox.depth() == 0 && !self.journal_blocked.load(Ordering::Acquire),
                        "waiting for pending inspections before shift reset");
        let next = self.db.start_new_shift(&def_cv, &def_v)?;
        {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            self.shift_epoch.fetch_add(1, Ordering::AcqRel);
            rt.current_frame = FrameStatus::default();
            rt.annotated_frame = None;
            rt.captured_at = None;
            rt.source_frame_id = None;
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
            rt.consecutive_db_failures = 0;
            rt.last_persist_error = None;
            rt.source_session_id = rt.source_session_id.saturating_add(1);
            rt.active_track_id = None;
            rt.active_track_logged = false;
            rt.logged_tracks.clear();
            rt.logged_tracks_order.clear();
        }
        self.timings.reset();
        let _ = self.cmd_tx.try_send(PipelineCmd::ResetShift);
        let _ = self.sse_tx.send(SseEvent::Reset);
        self.add_alert("Shift statistics have been reset.".to_string(), "info", None);
        Ok(())
    }

    pub fn record_logged_track(rt: &mut RuntimeState, session_id: u64, track_id: i64) {
        let key = (session_id, track_id);
        if rt.logged_tracks.insert(key) {
            if rt.logged_tracks_order.len() >= 2048
                && let Some(oldest) = rt.logged_tracks_order.pop_front()
            {
                rt.logged_tracks.remove(&oldest);
            }
            rt.logged_tracks_order.push_back(key);
        }
        if rt.source_session_id == session_id && rt.active_track_id == Some(track_id) {
            rt.active_track_logged = true;
            rt.current_frame.active_is_logged = true;
            rt.current_frame.inspection_ready = false;
        }
    }

    pub fn trigger_manual_inspection(&self) -> std::result::Result<CrateRecord, ManualTriggerError> {
        let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
        let _persist_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (
            snap,
            track_id,
            session_id,
            dom_id,
            dom_name,
            raw_pkts,
            verif_pkts,
            exp_pkts,
            liters,
            value_rs,
            is_comp,
            note,
            verdict,
            verdict_level,
            breakdown,
        ) = {
            let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if !rt.current_frame.has_crate || rt.annotated_frame.is_none() {
                return Err(ManualTriggerError::NoCrate);
            }
            if rt.current_frame.is_stalled
                || matches!(
                    rt.current_frame.pipeline_status.as_str(),
                    "STALE" | "STANDBY" | "ERROR"
                )
                || rt.current_frame.frame_age_ms > 2500.0
            {
                return Err(ManualTriggerError::StaleFrame(
                    "Camera feed is stale or paused; cannot log outdated frame".to_string(),
                ));
            }
            if let Some(tid) = rt.active_track_id
                && (rt.active_track_logged
                    || rt.logged_tracks.contains(&(rt.source_session_id, tid)))
            {
                return Err(ManualTriggerError::AlreadyLogged);
            }
            if rt.active_track_id.is_none() || !rt.current_frame.inspection_ready
                || rt.captured_at.is_some_and(|t| t.elapsed().as_millis() > 2500)
            {
                return Err(ManualTriggerError::StaleFrame("Waiting for a stable crate in the inspection gate".into()));
            }
            (
                rt.annotated_frame.clone(),
                rt.active_track_id,
                rt.source_session_id,
                rt.current_frame.dominant_id.clone(),
                rt.current_frame.dominant_name.clone(),
                rt.current_frame.raw_optical_packets,
                rt.current_frame.verified_packets,
                rt.current_frame.expected_packets,
                rt.current_frame.total_liters,
                rt.current_frame.total_value_rs,
                rt.current_frame.is_compensated,
                rt.current_frame.overlap_note.clone(),
                rt.current_frame.verdict.clone(),
                rt.current_frame.verdict_level.clone(),
                rt.current_frame.breakdown.clone(),
            )
        };

        let track_key = track_id.map(|tid| (session_id, tid));
        let rec = self
            .persist_crate_locked(
                false,
                None,
                track_id,
                track_key,
                dom_id,
                dom_name,
                raw_pkts,
                verif_pkts,
                exp_pkts,
                liters,
                value_rs,
                is_comp,
                note,
                verdict,
                verdict_level,
                breakdown,
                snap,
            )
            .map_err(ManualTriggerError::DbError)?
            .ok_or(ManualTriggerError::AlreadyLogged)?;

        if let Some(tid) = track_id {
            let _ = self.cmd_tx.try_send(PipelineCmd::MarkTrackLogged {
                session_id,
                track_id: tid,
            });
        }
        Ok(rec)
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
        self.persist_crate_checked(
            None,
            track_id,
            None,
            dominant_id,
            dominant_name,
            raw_optical_packets,
            verified_packets,
            expected_packets,
            total_liters,
            total_value_rs,
            is_compensated,
            overlap_note,
            verdict,
            verdict_level,
            breakdown,
            snapshot_frame,
        )?
        .ok_or_else(|| anyhow::anyhow!("Shift changed during inspection persist"))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn persist_crate_checked(
        &self,
        expected_shift_epoch: Option<u64>,
        track_id: Option<i64>,
        track_session_key: Option<(u64, i64)>,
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
    ) -> Result<Option<CrateRecord>> {
        let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
        let _persist_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.persist_crate_locked(
            false,
            expected_shift_epoch,
            track_id,
            track_session_key,
            dominant_id,
            dominant_name,
            raw_optical_packets,
            verified_packets,
            expected_packets,
            total_liters,
            total_value_rs,
            is_compensated,
            overlap_note,
            verdict,
            verdict_level,
            breakdown,
            snapshot_frame,
        )
    }

    pub(crate) fn stage_exit(
        &self, epoch: u64, session: u64, ex: aavin_track::ExitRecord, fallback: Option<&BgrImage>,
    ) -> Result<()> {
        let ev = aavin_core::evaluate_crate_fields(
            &ex.variant_counts, Some(&ex.dominant_id), ex.verified_packets, ex.expected_packets,
            ex.is_compensated, &ex.regulation_note, false,
        );
        let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
        self.persist_crate_locked(
            true, Some(epoch), Some(ex.track_id), Some((session, ex.track_id)),
            ev.dominant_id, ev.dominant_name, ex.raw_optical_packets, ev.verified_packets,
            ev.expected_packets, ev.total_liters, ev.total_value_rs, ev.is_compensated,
            ev.overlap_note, ev.verdict, ev.verdict_level, ex.variant_counts,
            ex.snapshot_frame.or_else(|| fallback.cloned()),
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_crate_locked(
        &self,
        defer: bool,
        expected_shift_epoch: Option<u64>,
        track_id: Option<i64>,
        track_session_key: Option<(u64, i64)>,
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
    ) -> Result<Option<CrateRecord>> {
        if let Some(exp) = expected_shift_epoch
            && self.shift_epoch.load(Ordering::Acquire) != exp
        {
            return Ok(None);
        }
        if let Some(key) = track_session_key {
            let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if rt.logged_tracks.contains(&key) {
                return Ok(None);
            }
        }

        let now_dt = Local::now();
        let crate_id = generate_unique_crate_id(now_dt, track_id);
        let snap_filename = format!("crate_{crate_id}.jpg");
        let thumb_filename = format!("thumb_{crate_id}.jpg");
        let rec = CrateRecord {
            crate_id: crate_id.clone(),
            timestamp: now_dt.format("%H:%M:%S").to_string(),
            dominant_name,
            dominant_id,
            raw_optical_packets,
            verified_packets,
            total_packets: verified_packets,
            is_compensated,
            overlap_note,
            expected_packets,
            total_liters: py_round(total_liters, 2),
            total_value_rs: py_round(total_value_rs, 2),
            verdict,
            verdict_level,
            breakdown,
            snapshot_url: snapshot_frame.as_ref().map_or_else(String::new, |_| format!("/snapshots/{snap_filename}")),
            thumbnail_url: snapshot_frame.as_ref().map_or_else(String::new, |_| format!("/snapshots/{thumb_filename}")),
        };

        if defer {
            let shift_id = self.runtime.lock().unwrap_or_else(|e| e.into_inner()).shift_id;
            let item = PendingInspection { shift_id, record: rec, observed: now_dt, frame: snapshot_frame };
            if let Err(e) = self.outbox.push(&item) {
                self.journal_blocked.store(true, Ordering::Release);
                return Err(e);
            }
            self.journal_blocked.store(false, Ordering::Release);
            if let Some((session, tid)) = track_session_key {
                let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
                Self::record_logged_track(&mut rt, session, tid);
            }
            return Ok(Some(item.record));
        }
        self.write_evidence(&crate_id, snapshot_frame)?;
        let result = self.commit_record(rec, now_dt, track_session_key);
        // A manual retry gets a new ID. Do not retain unreferenced photos if
        // the transaction failed. Automatic retries keep the same journal ID.
        if result.is_err() {
            for prefix in ["crate", "thumb"] {
                let _ = std::fs::remove_file(self.cfg.snapshot_dir.join(format!("{prefix}_{crate_id}.jpg")));
            }
        }
        result
    }

    fn write_evidence(&self, id: &str, frame: Option<BgrImage>) -> Result<()> {
        if let Some(frame) = frame {
            self.snapshot_writer.write(
                self.cfg.snapshot_dir.join(format!("crate_{id}.jpg")),
                self.cfg.snapshot_dir.join(format!("thumb_{id}.jpg")),
                frame,
            )?;
        }
        Ok(())
    }

    pub fn drain_one(&self) -> Result<bool> {
        let _persist = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some(item) = self.outbox.front()? else { return Ok(false) };
        let id = item.record.crate_id.clone();
        // A crash may leave a committed row whose journal acknowledgement was lost.
        if self.db.get_crates_by_ids(std::slice::from_ref(&id))?.is_empty() {
            let shift = self.runtime.lock().unwrap_or_else(|e| e.into_inner()).shift_id;
            anyhow::ensure!(shift == item.shift_id, "pending inspection belongs to a different shift");
            self.write_evidence(&id, item.frame)?;
            self.commit_record(item.record, item.observed, None)?;
        }
        self.outbox.acknowledge(&id)?;
        Ok(true)
    }

    pub fn run_persistence_worker(&self) {
        let mut backoff_ms = 50;
        while !self.shutting_down.load(Ordering::Acquire) {
            if self.outbox.depth() == 0 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                continue;
            }
            match self.drain_one() {
                Ok(_) => {
                    self.worker_failed.store(false, Ordering::Release);
                    backoff_ms = 50;
                }
                Err(e) => {
                    self.worker_failed.store(true, Ordering::Release);
                    eprintln!("Pending inspection retained, retrying in {backoff_ms}ms: {e:#}");
                    std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
                    backoff_ms = (backoff_ms * 2).min(1000);
                }
            }
        }
    }

    fn commit_record(
        &self, rec: CrateRecord, now_dt: chrono::DateTime<Local>, track_session_key: Option<(u64, i64)>,
    ) -> Result<Option<CrateRecord>> {
        let crate_id = &rec.crate_id;
        let verdict = &rec.verdict;
        let verdict_level = &rec.verdict_level;
        let verified_packets = rec.verified_packets;
        let passed = verdict_level == "pass";
        let alert = if passed {
            None
        } else {
            Some(Self::make_alert(
                format!("Defect on {crate_id}: {verdict}"),
                verdict_level,
                Some(crate_id),
            ))
        };

        let (shift_id, totals, booth_next) = {
            let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            let mut cv = rt.crate_variant_counts.clone();
            if rec.dominant_id != "none" && rec.dominant_id != "empty_crate" {
                *cv.entry(rec.dominant_id.clone()).or_insert(0) += 1;
            }
            let mut v = rt.variant_counts.clone();
            let mut booth = rt.booth.clone();
            // Match Python log_crate: verified inventory belongs to the dominant SKU.
            // Preserve the optical breakdown on the record for mixed-crate diagnostics.
            if let Some(count) = v.get_mut(&rec.dominant_id) {
                *count += verified_packets;
            } else {
                for (sku, count) in &rec.breakdown {
                    *v.entry(sku.clone()).or_default() += count;
                }
            }
            if let Some(count) = booth.loaded.get_mut(&rec.dominant_id) {
                *count += verified_packets;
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

        if let Err(e) =
            self.db
                .persist_inspection_at(shift_id, &rec, &totals, &booth_next, alert.as_ref(), now_dt)
        {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.audit_errors += 1;
            rt.consecutive_db_failures += 1;
            rt.last_persist_error = Some(e.to_string());
            return Err(e);
        }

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
            rt.consecutive_db_failures = 0;
            rt.last_persist_error = None;
            if let Some((sid, tid)) = track_session_key {
                Self::record_logged_track(&mut rt, sid, tid);
            }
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

        if let Ok(json) = serde_json::to_string(&rec) {
            let _ = self.sse_tx.send(SseEvent::Crate(json));
        }
        if let Some(ref al) = alert
            && let Ok(json) = serde_json::to_string(al)
        {
            let _ = self.sse_tx.send(SseEvent::Alert(json));
        }

        Ok(Some(rec))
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
        let pipeline_started = self.pipeline_started.load(Ordering::Acquire);
        let pipeline_exited = self.pipeline_exited.load(Ordering::Acquire);
        let shutting_down = self.shutting_down.load(Ordering::Acquire);
        let infer_ok = self.cfg.no_infer
            || matches!(
                rt.inference_provider.as_str(),
                "TensorRtFp16" | "Cuda"
            );
        let persistence_ok = rt.consecutive_db_failures < 3
            && !self.journal_blocked.load(Ordering::Acquire)
            && !self.worker_failed.load(Ordering::Acquire);
        let status_ok = (matches!(pipeline_status.as_str(), "LIVE" | "SIM") && rt.source_frame_id.is_some())
            || (self.cfg.no_infer && !pipeline_started && pipeline_status == "starting");
        let age_ms = rt.captured_at.map_or(rt.current_frame.frame_age_ms, |t| t.elapsed().as_secs_f64() * 1e3);
        let frame_fresh = !rt.current_frame.is_stalled
            && (!matches!(pipeline_status.as_str(), "LIVE" | "SIM")
                || age_ms <= 5000.0);
        let healthy = !shutting_down
            && !pipeline_exited
            && infer_ok
            && persistence_ok
            && status_ok
            && frame_fresh;
        let pipe_err = self
            .pipeline_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut payload = serde_json::json!({
            "status": if healthy { "ok" } else { "degraded" },
            "ready": healthy,
            "live": !shutting_down && !pipeline_exited,
            "pipeline_status": pipeline_status,
            "decode_mode": rt.current_frame.decode_mode,
            "capture_fps": rt.current_frame.capture_fps,
            "source_fps": if pipeline_status == "STANDBY" { 0.0 } else { rt.current_frame.capture_fps },
            "processed_fps": rt.current_frame.inference_fps,
            "skipped_live_frames": rt.skipped_live_frames,
            "source_frame_id": rt.source_frame_id,
            "inference_provider": rt.inference_provider,
            "inference_ready": infer_ok && !self.cfg.no_infer,
            "persistence_ok": persistence_ok,
            "consecutive_db_failures": rt.consecutive_db_failures,
            "last_persist_error": rt.last_persist_error,
            "pipeline_error": pipe_err,
            "gpu_pipeline": rt.gpu_pipeline,
            "stage_timings_ms": stages,
            "capture_errors": rt.capture_errors,
            "audit_errors": rt.audit_errors,
            "inference_fps": rt.current_frame.inference_fps,
            "inference_p50_ms": p50_ms,
            "inference_p95_ms": p95_ms,
            "encode_fps": enc_fps,
            "stream_fps": if subs > 0 { enc_fps } else { 0.0 },
            "frame_age_ms": age_ms,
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
            "source_kind": match rt.camera_index.as_str() {
                "cctv" => "cctv",
                "-1" => "sim",
                s if s.starts_with("file:") => "video",
                s if s.starts_with("rtsp://") => "cctv",
                _ => "camera",
            },
            "active_source": rt.active_source_label,
            "app_version": APP_VERSION,
        });
        payload["pending_inspections"] = self.outbox.depth().into();
        payload["journal_blocked"] = self.journal_blocked.load(Ordering::Acquire).into();
        payload["snapshot_failures"] = self.snapshot_writer.failure_count().into();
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
            camera_source: serde_json::Value::String(mask_rtsp_url(&rt.camera_index)),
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
