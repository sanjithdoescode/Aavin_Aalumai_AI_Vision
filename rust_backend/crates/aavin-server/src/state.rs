use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aavin_core::{
    APP_VERSION, AlertRecord, BgrImage, BoothState, CrateRecord, DiagnosticsData, FrameStatus,
    ProductionStats, ShiftTotalsUpdate, default_booth_state, default_variant_counts, py_round,
};
use aavin_store::{
    AsyncSnapshotWriter, DataDirLock, InspectionOutbox, OUTBOX_CAPACITY, OUTBOX_WARN_THRESHOLD,
    OutboxFrame, PendingOutboxEntry, ProductionDB, SnapshotBatchItem, SnapshotEncoder,
    SnapshotPayload, append_crate_to_shift_log, classify_shift_now, reconcile_db_to_shift_logs,
};
use aavin_video::{JpegStreamHub, check_gstreamer_capabilities, get_gst_diagnostics, mask_rtsp_url};
use anyhow::Result;
use chrono::Local;
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, select};
use tokio::sync::{broadcast, watch};

use crate::auth::OperatorAuth;
use crate::config::{ServerConfig, is_isolated_data_dir, source_is_production_eligible};
use crate::telemetry::{GpuTelemetry, StageTimings};

static CRATE_ID_SEQ: AtomicU64 = AtomicU64::new(1);
static INSTANCE_TAG: OnceLock<String> = OnceLock::new();
static BOOT_ID: OnceLock<String> = OnceLock::new();

fn sample_entropy_u128() -> u128 {
    use std::io::Read;
    let mut lo = (std::process::id() as u64).rotate_left(13);
    let mut hi = (std::process::id() as u64).rotate_left(29);
    if let Ok(d) = SystemTime::now().duration_since(UNIX_EPOCH) {
        let nanos = d.as_nanos();
        lo ^= (nanos as u64).rotate_left(17);
        hi ^= ((nanos >> 64) as u64).wrapping_add(nanos as u64);
    }
    let mut buf = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom")
        && f.read_exact(&mut buf).is_ok()
    {
        lo ^= u64::from_le_bytes(buf[..8].try_into().unwrap());
        hi ^= u64::from_le_bytes(buf[8..].try_into().unwrap());
    }
    ((hi as u128) << 64) | (lo as u128)
}

fn process_instance_tag() -> &'static str {
    INSTANCE_TAG
        .get_or_init(|| format!("{:04x}", (sample_entropy_u128() & 0xFFFF) as u16))
        .as_str()
}

/// Stable per-process identifier exposed on `/livez` so unmanned kiosk clients
/// can distinguish server restarts from transient stream reconnects.
pub fn server_boot_id() -> &'static str {
    BOOT_ID
        .get_or_init(|| format!("{:032x}", sample_entropy_u128()))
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
/// Bounded in-memory staging channel capacity between `VisionPipeline` and `InspectionWriter`.
///
/// Crash-window trade-off: Exits accepted into this channel are compressed and persisted to
/// `pending_inspections.db` asynchronously by `InspectionWriter`. An abrupt process kill
/// (`SIGKILL`) or sudden power loss before the worker flushes the channel can lose exits
/// staged in the last few milliseconds. Graceful shutdown (`SIGINT`/`SIGTERM`) drains the
/// entire staging channel into `pending_inspections.db` before exiting.
pub const STAGING_CAPACITY: usize = 32;
/// Bounded micro-batch size drained per iteration by `InspectionWriter`.
pub const PERSISTENCE_DRAIN_BATCH_SIZE: usize = 16;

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
        generation: u64,
        expires_at: Instant,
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
    NonProductionSource(String),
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
    pub annotated_frame: Option<Arc<BgrImage>>,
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
    pub source_generation: u64,
    pub source_state: String,
    pub active_track_id: Option<i64>,
    pub active_track_logged: bool,
    pub source_logging_eligible: bool,
    pub logged_tracks: HashSet<(u64, i64)>,
    pub logged_tracks_order: VecDeque<(u64, i64)>,
}

#[derive(Debug, Clone)]
pub enum AdmissionOutcome {
    Admitted(Box<CrateRecord>),
    StaleEpoch,
    DuplicateTrack,
}

#[derive(Debug, Clone)]
pub struct FrozenExit {
    pub crate_id: String,
    pub observed: chrono::DateTime<Local>,
    pub shift_id: i64,
    pub shift_epoch: u64,
    pub session_id: u64,
    pub exit: aavin_track::ExitRecord,
    pub fallback_frame: Option<Arc<BgrImage>>,
}

struct StagedExit {
    shift_id: i64,
    observed: chrono::DateTime<Local>,
    record: CrateRecord,
    frame: Option<Arc<BgrImage>>,
}

struct QuiesceState {
    requested: bool,
    paused: bool,
}

struct QuiesceGuard<'a>(&'a AppState);

impl Drop for QuiesceGuard<'_> {
    fn drop(&mut self) {
        let mut qs = self.0.quiesce_state.lock().unwrap_or_else(|e| e.into_inner());
        qs.requested = false;
        self.0.quiesce_cv.notify_all();
    }
}

pub struct AppState {
    pub cfg: ServerConfig,
    _data_lock: DataDirLock,
    pub db: ProductionDB,
    pub outbox: InspectionOutbox,
    // Admission serializes in-memory eligibility checks, logged_tracks reservation,
    // and shift_epoch updates. It is ALWAYS released before any disk, SQLite, or CSV I/O.
    admission: Mutex<()>,
    reset_lock: Mutex<()>,
    staging_tx: Sender<StagedExit>,
    staging_rx: Receiver<StagedExit>,
    worker_wake_tx: Sender<()>,
    worker_wake_rx: Receiver<()>,
    staging_pending: AtomicUsize,
    staging_backpressure_events: AtomicU64,
    staging_retries: AtomicU64,
    staging_flush_lock: Mutex<()>,
    staging_retry: Mutex<VecDeque<PendingOutboxEntry>>,
    pub journal_blocked: AtomicBool,
    journal_warn_sent: AtomicBool,
    worker_failed: AtomicBool,
    csv_reconcile_dirty_gen: AtomicU64,
    csv_reconcile_reconciled_gen: AtomicU64,
    csv_reconcile_lock: Mutex<()>,
    pub shutdown_admission_failed: AtomicBool,
    quiesce_state: Mutex<QuiesceState>,
    quiesce_cv: Condvar,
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
    pub unlock_tolerance_epoch: AtomicU64,
    pub settings_revision: AtomicU64,
    pub next_source_generation: AtomicU64,
    pub fatal_inference_exit: AtomicBool,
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

        let data_lock = DataDirLock::acquire(&cfg.data_dir)?;
        let db = ProductionDB::open(&cfg.db_path)?;
        let mut startup_csv_reconcile_failed = false;
        if let Err(e) = reconcile_db_to_shift_logs(&cfg.logs_dir, &db, None) {
            startup_csv_reconcile_failed = true;
            eprintln!("[Startup CSV Reconcile Note]: {e}");
        }
        let auth = OperatorAuth::load_or_init(&cfg.data_dir)?;
        let (def_cv, def_v) = ProductionDB::default_crate_and_variant_maps();
        let shift = db.get_or_create_active_shift(&def_cv, &def_v)?;
        let booth = db.get_or_init_booth(&default_booth_state())?;
        let recent_crates_vec = db.get_recent_crates(shift.shift_id, RECENT_CRATES_CAP)?;
        let recent_alerts_vec = db.get_recent_alerts(shift.shift_id, RECENT_ALERTS_CAP)?;
        let saved_ec = db.get_setting("error_correction_enabled")?;
        let saved_strict = db.get_setting("strict_counting")?;
        let saved_roi = db.get_setting("roi_margin")?;
        let error_correction_enabled = saved_ec
            .map(|v| {
                let low = v.trim().to_ascii_lowercase();
                low != "0" && low != "false" && low != "no"
            })
            .unwrap_or(cfg.error_correction_default);
        let strict_counting = saved_strict
            .map(|v| {
                let low = v.trim().to_ascii_lowercase();
                low == "1" || low == "true" || low == "yes"
            })
            .unwrap_or(cfg.strict_counting_default);
        let roi_margin = saved_roi
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.08, 0.35))
            .unwrap_or(cfg.roi_margin_default);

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
            strict_counting,
            error_correction_enabled,
            roi_margin,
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
            source_generation: 0,
            source_state: "opening".to_string(),
            active_track_id: None,
            active_track_logged: false,
            source_logging_eligible: source_is_production_eligible(&cfg.initial_camera_source),
            logged_tracks: HashSet::new(),
            logged_tracks_order: VecDeque::with_capacity(2048),
        };

        let (staging_tx, staging_rx) = bounded::<StagedExit>(STAGING_CAPACITY);
        let (worker_wake_tx, worker_wake_rx) = bounded::<()>(1);

        Ok(Arc::new(Self {
            outbox: InspectionOutbox::open(&cfg.data_dir)?,
            _data_lock: data_lock,
            admission: Mutex::new(()),
            reset_lock: Mutex::new(()),
            staging_tx,
            staging_rx,
            worker_wake_tx,
            worker_wake_rx,
            staging_pending: AtomicUsize::new(0),
            staging_backpressure_events: AtomicU64::new(0),
            staging_retries: AtomicU64::new(0),
            staging_flush_lock: Mutex::new(()),
            staging_retry: Mutex::new(VecDeque::new()),
            journal_blocked: AtomicBool::new(false),
            journal_warn_sent: AtomicBool::new(false),
            worker_failed: AtomicBool::new(false),
            csv_reconcile_dirty_gen: AtomicU64::new(u64::from(startup_csv_reconcile_failed)),
            csv_reconcile_reconciled_gen: AtomicU64::new(0),
            csv_reconcile_lock: Mutex::new(()),
            shutdown_admission_failed: AtomicBool::new(false),
            quiesce_state: Mutex::new(QuiesceState {
                requested: false,
                paused: false,
            }),
            quiesce_cv: Condvar::new(),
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
            unlock_tolerance_epoch: AtomicU64::new(0),
            settings_revision: AtomicU64::new(0),
            next_source_generation: AtomicU64::new(0),
            fatal_inference_exit: AtomicBool::new(false),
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

    pub fn is_csv_reconcile_needed(&self) -> bool {
        let reconciled = self.csv_reconcile_reconciled_gen.load(Ordering::Acquire);
        let dirty = self.csv_reconcile_dirty_gen.load(Ordering::Acquire);
        dirty != reconciled
    }

    pub fn mark_csv_reconcile_needed(&self) {
        self.csv_reconcile_dirty_gen.fetch_add(1, Ordering::AcqRel);
    }

    pub fn reconcile_shift_logs_if_needed(&self) -> Result<usize> {
        self.reconcile_shift_logs_if_needed_with(|| {
            reconcile_db_to_shift_logs(&self.cfg.logs_dir, &self.db, None)
        })
    }

    fn reconcile_shift_logs_if_needed_with<F>(&self, reconcile_fn: F) -> Result<usize>
    where
        F: FnOnce() -> Result<usize>,
    {
        if !self.is_csv_reconcile_needed() {
            return Ok(0);
        }
        let _guard = self
            .csv_reconcile_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let target_gen = self.csv_reconcile_dirty_gen.load(Ordering::Acquire);
        let done_gen = self.csv_reconcile_reconciled_gen.load(Ordering::Acquire);
        if target_gen == done_gen {
            return Ok(0);
        }
        let repaired = reconcile_fn()?;
        self.csv_reconcile_reconciled_gen
            .store(target_gen, Ordering::Release);
        Ok(repaired)
    }

    pub fn effective_allow_replay_persistence(&self) -> bool {
        self.cfg.allow_replay_persistence
            && is_isolated_data_dir(&self.cfg.project_root, &self.cfg.data_dir)
    }

    pub fn is_logging_allowed(&self) -> bool {
        let eligible = self
            .runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .source_logging_eligible;
        eligible || self.effective_allow_replay_persistence()
    }

    /// Signal SSE/MJPEG streams and pipeline workers to terminate promptly.
    pub fn request_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        {
            let mut qs = self.quiesce_state.lock().unwrap_or_else(|e| e.into_inner());
            qs.requested = false;
            self.quiesce_cv.notify_all();
        }
        self.wake_persistence_worker();
        let _ = self.shutdown_tx.send(true);
        self.jpeg_hub.close();
        let _ = self.cmd_tx.try_send(PipelineCmd::Shutdown);
    }

    pub fn staging_depth(&self) -> usize {
        self.staging_pending.load(Ordering::Acquire)
    }

    pub fn staging_backpressure_events(&self) -> u64 {
        self.staging_backpressure_events.load(Ordering::Relaxed)
    }

    pub fn staging_retries(&self) -> u64 {
        self.staging_retries.load(Ordering::Relaxed)
    }

    pub fn wake_persistence_worker(&self) {
        let _ = self.worker_wake_tx.try_send(());
    }

    /// Called by VisionPipeline at frame boundaries to pause cleanly during shift rotation.
    pub fn pipeline_quiesce_checkpoint(&self) {
        let mut qs = self.quiesce_state.lock().unwrap_or_else(|e| e.into_inner());
        if !qs.requested {
            return;
        }
        qs.paused = true;
        self.quiesce_cv.notify_all();
        while qs.requested && !self.shutting_down.load(Ordering::Acquire) {
            qs = self.quiesce_cv.wait(qs).unwrap_or_else(|e| e.into_inner());
        }
        qs.paused = false;
        self.quiesce_cv.notify_all();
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
        let _reset_guard = self.reset_lock.lock().unwrap_or_else(|e| e.into_inner());
        let pipeline_live = self.pipeline_started.load(Ordering::Acquire)
            && !self.pipeline_exited.load(Ordering::Acquire)
            && !self.shutting_down.load(Ordering::Acquire);
        let _quiesce_guard = if pipeline_live {
            let mut qs = self.quiesce_state.lock().unwrap_or_else(|e| e.into_inner());
            qs.requested = true;
            let deadline = Instant::now() + Duration::from_secs(2);
            while !qs.paused
                && self.pipeline_started.load(Ordering::Acquire)
                && !self.pipeline_exited.load(Ordering::Acquire)
                && !self.shutting_down.load(Ordering::Acquire)
            {
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    break;
                }
                let (next_qs, timeout) = self
                    .quiesce_cv
                    .wait_timeout(qs, rem)
                    .unwrap_or_else(|e| e.into_inner());
                qs = next_qs;
                if timeout.timed_out() {
                    break;
                }
            }
            drop(qs);
            Some(QuiesceGuard(self))
        } else {
            None
        };

        // If healthy in-flight exits were just staged right before quiesce, flush staging
        // and drain them cleanly into the old shift WITHOUT holding self.admission.
        if (self.staging_depth() > 0 || self.outbox.depth() > 0) && pipeline_live {
            let db_unhealthy = self.journal_blocked.load(Ordering::Acquire)
                || self.worker_failed.load(Ordering::Acquire)
                || self
                    .runtime
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .consecutive_db_failures
                    > 0;
            if !db_unhealthy {
                let _ = self.flush_staging_to_outbox()?;
                while self.outbox.depth() > 0 {
                    if !self.drain_one()? {
                        break;
                    }
                }
            }
        }

        // Hold persist_lock across start_new_shift, but acquire self.admission ONLY for
        // the brief in-memory shift_epoch + RuntimeState reset (never across SQLite or alert I/O).
        {
            let _persist_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
            let (def_cv, def_v) = ProductionDB::default_crate_and_variant_maps();
            anyhow::ensure!(
                self.staging_depth() == 0
                    && self.outbox.depth() == 0
                    && self.outbox.quarantined_count() == 0
                    && !self.journal_blocked.load(Ordering::Acquire),
                "waiting for pending inspections before shift reset"
            );
            let next = self.db.start_new_shift(&def_cv, &def_v)?;
            {
                let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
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

    fn unreserve_logged_track(&self, key: (u64, i64)) {
        let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
        let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        if rt.logged_tracks.remove(&key)
            && let Some(pos) = rt.logged_tracks_order.iter().position(|k| *k == key)
        {
            rt.logged_tracks_order.remove(pos);
        }
        if rt.source_session_id == key.0 && rt.active_track_id == Some(key.1) {
            rt.active_track_logged = false;
            rt.current_frame.active_is_logged = false;
        }
    }

    pub fn trigger_manual_inspection(&self) -> std::result::Result<CrateRecord, ManualTriggerError> {
        // Phase 1: Brief admission lock for in-memory eligibility checks and logged_tracks reservation.
        let (
            expected_epoch,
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
            let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
            let allow_replay = self.effective_allow_replay_persistence();
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if !rt.source_logging_eligible && !allow_replay {
                return Err(ManualTriggerError::NonProductionSource(
                    "Replay and simulation sources are not eligible for production logging"
                        .to_string(),
                ));
            }
            if let Some(tid) = rt.active_track_id
                && (rt.active_track_logged
                    || rt.logged_tracks.contains(&(rt.source_session_id, tid)))
            {
                return Err(ManualTriggerError::AlreadyLogged);
            }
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
            if rt.active_track_id.is_none()
                || !rt.current_frame.inspection_ready
                || rt.captured_at.is_some_and(|t| t.elapsed().as_millis() > 2500)
            {
                return Err(ManualTriggerError::StaleFrame(
                    "Waiting for a stable crate in the inspection gate".into(),
                ));
            }
            let tid = rt.active_track_id;
            let sid = rt.source_session_id;
            let epoch = self.shift_epoch.load(Ordering::Acquire);
            // Reserve the track under self.admission before releasing the lock so concurrent
            // auto-exits or duplicate manual clicks cannot double-count this crate.
            if let Some(t) = tid {
                Self::record_logged_track(&mut rt, sid, t);
            }
            (
                epoch,
                // Move the frame out instead of cloning 2.76 MB while holding self.admission.
                rt.annotated_frame.take(),
                tid,
                sid,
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
        // self.admission is now RELEASED before any snapshot sync_all, SQLite commit, or CSV append.

        let track_key = track_id.map(|tid| (session_id, tid));
        let outcome = self.persist_direct_reserved(
            Some(expected_epoch),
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
        );
        let rec = match outcome {
            Ok(AdmissionOutcome::Admitted(rec)) => *rec,
            Ok(AdmissionOutcome::DuplicateTrack) => return Err(ManualTriggerError::AlreadyLogged),
            Ok(AdmissionOutcome::StaleEpoch) => {
                if let Some(key) = track_key {
                    self.unreserve_logged_track(key);
                }
                return Err(ManualTriggerError::StaleFrame(
                    "Shift rotated during manual inspection".to_string(),
                ));
            }
            Err(e) => {
                if let Some(key) = track_key {
                    self.unreserve_logged_track(key);
                }
                return Err(ManualTriggerError::DbError(e));
            }
        };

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
        // Phase 1: Brief admission lock for in-memory eligibility & track reservation.
        {
            let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(exp) = expected_shift_epoch
                && self.shift_epoch.load(Ordering::Acquire) != exp
            {
                return Ok(None);
            }
            let allow_replay = self.effective_allow_replay_persistence();
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if !rt.source_logging_eligible && !allow_replay {
                anyhow::bail!("Refusing persistence from non-production replay/simulation source");
            }
            if let Some(key) = track_session_key {
                if rt.logged_tracks.contains(&key) {
                    return Ok(None);
                }
                Self::record_logged_track(&mut rt, key.0, key.1);
            }
        }
        // self.admission is released before snapshot/SQLite/CSV I/O.

        let res = self.persist_direct_reserved(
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
            snapshot_frame.map(Arc::new),
        );
        match res {
            Ok(AdmissionOutcome::Admitted(rec)) => Ok(Some(*rec)),
            Ok(AdmissionOutcome::StaleEpoch) => {
                if let Some(key) = track_session_key {
                    self.unreserve_logged_track(key);
                }
                Ok(None)
            }
            Ok(AdmissionOutcome::DuplicateTrack) => Ok(None),
            Err(e) => {
                if let Some(key) = track_session_key {
                    self.unreserve_logged_track(key);
                }
                Err(e)
            }
        }
    }

    pub fn freeze_exit(
        &self,
        epoch: u64,
        session: u64,
        mut ex: aavin_track::ExitRecord,
        fallback: Option<&BgrImage>,
        fallback_shared: Option<&Arc<BgrImage>>,
    ) -> FrozenExit {
        let now_dt = Local::now();
        let shift_id = self.runtime.lock().unwrap_or_else(|e| e.into_inner()).shift_id;
        let crate_id = generate_unique_crate_id(now_dt, Some(ex.track_id));
        // Move owned Arc<BgrImage> without copying the 2.76 MB BGR buffer.
        let fallback_frame = ex
            .snapshot_frame
            .take()
            .or_else(|| fallback_shared.map(Arc::clone))
            .or_else(|| fallback.cloned().map(Arc::new));
        FrozenExit {
            crate_id,
            observed: now_dt,
            shift_id,
            shift_epoch: epoch,
            session_id: session,
            fallback_frame,
            exit: ex,
        }
    }

    /// Stage an exited crate onto the bounded in-memory channel for off-thread JPEG
    /// compression and `InspectionOutbox` persistence. Performs zero SQLite calls,
    /// zero `sync_all` calls, and zero JPEG compression on the calling vision thread.
    pub(crate) fn stage_frozen_exit(&self, frozen: &FrozenExit) -> Result<AdmissionOutcome> {
        let ev = aavin_core::evaluate_crate_fields(
            &frozen.exit.variant_counts,
            Some(&frozen.exit.dominant_id),
            frozen.exit.verified_packets,
            frozen.exit.expected_packets,
            frozen.exit.is_compensated,
            &frozen.exit.regulation_note,
            false,
        );
        let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
        if self.shift_epoch.load(Ordering::Acquire) != frozen.shift_epoch {
            return Ok(AdmissionOutcome::StaleEpoch);
        }
        let allow_replay = self.effective_allow_replay_persistence();
        let track_session_key = (frozen.session_id, frozen.exit.track_id);
        {
            let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if !rt.source_logging_eligible && !allow_replay {
                anyhow::bail!("Refusing persistence from non-production replay/simulation source");
            }
            if rt.logged_tracks.contains(&track_session_key) {
                return Ok(AdmissionOutcome::DuplicateTrack);
            }
        }

        let outbox_depth = self.outbox.depth();
        let staged_depth = self.staging_pending.load(Ordering::Acquire);
        if outbox_depth.saturating_add(staged_depth) >= OUTBOX_CAPACITY {
            self.journal_blocked.store(true, Ordering::Release);
            self.staging_backpressure_events.fetch_add(1, Ordering::Relaxed);
            anyhow::bail!("inspection journal full");
        }

        let snap_filename = format!("crate_{}.jpg", frozen.crate_id);
        let thumb_filename = format!("thumb_{}.jpg", frozen.crate_id);
        let rec = CrateRecord {
            crate_id: frozen.crate_id.clone(),
            timestamp: frozen.observed.format("%H:%M:%S").to_string(),
            dominant_name: ev.dominant_name,
            dominant_id: ev.dominant_id,
            raw_optical_packets: frozen.exit.raw_optical_packets,
            verified_packets: ev.verified_packets,
            total_packets: ev.verified_packets,
            is_compensated: ev.is_compensated,
            overlap_note: ev.overlap_note,
            expected_packets: ev.expected_packets,
            total_liters: py_round(ev.total_liters, 2),
            total_value_rs: py_round(ev.total_value_rs, 2),
            verdict: ev.verdict,
            verdict_level: ev.verdict_level,
            breakdown: frozen.exit.variant_counts.clone(),
            snapshot_url: frozen
                .fallback_frame
                .as_ref()
                .map_or_else(String::new, |_| format!("/snapshots/{snap_filename}")),
            thumbnail_url: frozen
                .fallback_frame
                .as_ref()
                .map_or_else(String::new, |_| format!("/snapshots/{thumb_filename}")),
            db_row_id: None,
            id_ambiguous: None,
        };

        let staged = StagedExit {
            shift_id: frozen.shift_id,
            observed: frozen.observed,
            record: rec.clone(),
            // O(1) Arc refcount clone; avoids copying 2.76 MB raw BGR pixels on the vision thread.
            frame: frozen.fallback_frame.clone(),
        };

        // Increment staging_pending BEFORE try_send? No: only on Ok so count stays exact;
        // self.admission serializes producers and the worker decrements only after outbox.push_entry.
        match self.staging_tx.try_send(staged) {
            Ok(()) => {
                self.staging_pending.fetch_add(1, Ordering::AcqRel);
                let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
                Self::record_logged_track(&mut rt, track_session_key.0, track_session_key.1);
                Ok(AdmissionOutcome::Admitted(Box::new(rec)))
            }
            Err(TrySendError::Full(_)) => {
                self.journal_blocked.store(true, Ordering::Release);
                self.staging_backpressure_events.fetch_add(1, Ordering::Relaxed);
                anyhow::bail!("staging channel full")
            }
            Err(TrySendError::Disconnected(_)) => {
                self.journal_blocked.store(true, Ordering::Release);
                self.staging_backpressure_events.fetch_add(1, Ordering::Relaxed);
                anyhow::bail!("staging channel disconnected")
            }
        }
    }

    pub(crate) fn stage_exit(
        &self,
        epoch: u64,
        session: u64,
        ex: aavin_track::ExitRecord,
        fallback: Option<&BgrImage>,
    ) -> Result<AdmissionOutcome> {
        let frozen = self.freeze_exit(epoch, session, ex, fallback, None);
        self.stage_frozen_exit(&frozen)
    }

    pub fn record_unresolved_shutdown_exit(&self, frozen: &FrozenExit, reason: &str) {
        self.shutdown_admission_failed.store(true, Ordering::Release);
        self.journal_blocked.store(true, Ordering::Release);
        let ev = aavin_core::evaluate_crate_fields(
            &frozen.exit.variant_counts,
            Some(&frozen.exit.dominant_id),
            frozen.exit.verified_packets,
            frozen.exit.expected_packets,
            frozen.exit.is_compensated,
            &frozen.exit.regulation_note,
            false,
        );
        let rec = CrateRecord {
            crate_id: frozen.crate_id.clone(),
            timestamp: frozen.observed.format("%H:%M:%S").to_string(),
            dominant_name: ev.dominant_name,
            dominant_id: ev.dominant_id,
            raw_optical_packets: frozen.exit.raw_optical_packets,
            verified_packets: ev.verified_packets,
            total_packets: ev.verified_packets,
            is_compensated: ev.is_compensated,
            overlap_note: ev.overlap_note,
            expected_packets: ev.expected_packets,
            total_liters: py_round(ev.total_liters, 2),
            total_value_rs: py_round(ev.total_value_rs, 2),
            verdict: ev.verdict,
            verdict_level: ev.verdict_level,
            breakdown: frozen.exit.variant_counts.clone(),
            snapshot_url: String::new(),
            thumbnail_url: String::new(),
            db_row_id: None,
            id_ambiguous: None,
        };
        if let Err(e) = self.outbox.record_unresolved_exit(
            &frozen.crate_id,
            frozen.shift_id,
            frozen.observed,
            &rec,
            reason,
        ) {
            eprintln!("[CRITICAL] Failed writing unresolved_exits DB table for {}: {e:#}", frozen.crate_id);
        }
        let jsonl = self.cfg.data_dir.join("unresolved_exits.jsonl");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&jsonl)
            && let Ok(line) = serde_json::to_string(&serde_json::json!({
                "crate_id": frozen.crate_id,
                "shift_id": frozen.shift_id,
                "observed": frozen.observed.to_rfc3339(),
                "reason": reason,
                "record": rec,
            }))
        {
            let _ = writeln!(f, "{line}");
        }
        self.add_alert(
            format!("Unresolved exit {} at shutdown ({reason})", frozen.crate_id),
            "defect",
            Some(&frozen.crate_id),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_direct_reserved(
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
        snapshot_frame: Option<Arc<BgrImage>>,
    ) -> Result<AdmissionOutcome> {
        let (result, should_reconcile) = {
            let _persist_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(exp) = expected_shift_epoch
                && self.shift_epoch.load(Ordering::Acquire) != exp
            {
                return Ok(AdmissionOutcome::StaleEpoch);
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
                snapshot_url: snapshot_frame
                    .as_ref()
                    .map_or_else(String::new, |_| format!("/snapshots/{snap_filename}")),
                thumbnail_url: snapshot_frame
                    .as_ref()
                    .map_or_else(String::new, |_| format!("/snapshots/{thumb_filename}")),
                db_row_id: None,
                id_ambiguous: None,
            };

            self.write_evidence(&crate_id, snapshot_frame)?;
            let result = self.commit_record(rec, now_dt, track_session_key);
            // A manual retry gets a new ID. Do not retain unreferenced photos if
            // the transaction failed. Automatic retries keep the same journal ID.
            if result.is_err() {
                for prefix in ["crate", "thumb"] {
                    let _ = std::fs::remove_file(
                        self.cfg.snapshot_dir.join(format!("{prefix}_{crate_id}.jpg")),
                    );
                }
            }
            match result {
                Ok((rec_opt, csv_ok)) => (Ok(rec_opt), csv_ok),
                Err(e) => (Err(e), false),
            }
        };
        if should_reconcile
            && let Err(e) = self.reconcile_shift_logs_if_needed()
        {
            eprintln!("[Shift CSV Reconcile Note]: {e}");
        }
        Ok(match result? {
            Some(r) => AdmissionOutcome::Admitted(Box::new(r)),
            None => AdmissionOutcome::DuplicateTrack,
        })
    }

    fn write_evidence(&self, id: &str, frame: Option<Arc<BgrImage>>) -> Result<()> {
        if let Some(frame) = frame {
            self.snapshot_writer.write(
                self.cfg.snapshot_dir.join(format!("crate_{id}.jpg")),
                self.cfg.snapshot_dir.join(format!("thumb_{id}.jpg")),
                frame,
            )?;
        }
        Ok(())
    }

    /// Compress staged frames off the vision thread and flush all queued in-memory
    /// staged exits into `InspectionOutbox` (`pending_inspections.db`).
    pub fn flush_staging_to_outbox(&self) -> Result<usize> {
        let mut encoder = SnapshotEncoder::new().ok();
        self.flush_staging_to_outbox_with_encoder(&mut encoder)
    }

    fn compress_staged_exit(
        staged: StagedExit,
        encoder: &mut Option<SnapshotEncoder>,
    ) -> Result<PendingOutboxEntry> {
        let frame = match staged.frame {
            None => None,
            Some(bgr) => {
                if encoder.is_none() {
                    *encoder = SnapshotEncoder::new().ok();
                }
                let enc = encoder
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("JPEG compressor unavailable"))?;
                let (snap_jpeg, thumb_jpeg) = enc.encode(&bgr)?;
                Some(OutboxFrame::CompressedJpeg {
                    width: bgr.width,
                    height: bgr.height,
                    snap_jpeg,
                    thumb_jpeg,
                })
            }
        };
        Ok(PendingOutboxEntry {
            shift_id: staged.shift_id,
            observed: staged.observed,
            record: staged.record,
            frame,
        })
    }

    fn prepend_staging_retry(&self, entries: Vec<PendingOutboxEntry>) {
        if entries.is_empty() {
            return;
        }
        let mut retry = self
            .staging_retry
            .lock()
            .unwrap_or_else(|l| l.into_inner());
        for entry in entries.into_iter().rev() {
            retry.push_front(entry);
        }
    }

    fn flush_staging_to_outbox_with_encoder(
        &self,
        encoder: &mut Option<SnapshotEncoder>,
    ) -> Result<usize> {
        self.flush_staged_batch_starting_with(None, encoder)
    }

    fn flush_staged_batch_starting_with(
        &self,
        first_staged: Option<StagedExit>,
        encoder: &mut Option<SnapshotEncoder>,
    ) -> Result<usize> {
        let _flush_guard = self
            .staging_flush_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let mut batch: Vec<PendingOutboxEntry> = {
            let mut retry = self
                .staging_retry
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            retry.drain(..).collect()
        };

        if let Some(staged) = first_staged {
            match Self::compress_staged_exit(staged, encoder) {
                Ok(entry) => batch.push(entry),
                Err(e) => {
                    self.prepend_staging_retry(batch);
                    return Err(e);
                }
            }
        }

        while let Ok(staged) = self.staging_rx.try_recv() {
            match Self::compress_staged_exit(staged, encoder) {
                Ok(entry) => batch.push(entry),
                Err(e) => {
                    self.prepend_staging_retry(batch);
                    return Err(e);
                }
            }
        }

        if batch.is_empty() {
            return Ok(0);
        }

        let available = OUTBOX_CAPACITY.saturating_sub(self.outbox.depth());
        if available == 0 {
            self.prepend_staging_retry(batch);
            self.journal_blocked.store(true, Ordering::Release);
            self.staging_retries.fetch_add(1, Ordering::Relaxed);
            anyhow::bail!("inspection journal full");
        }
        if batch.len() > available {
            let overflow = batch.split_off(available);
            self.prepend_staging_retry(overflow);
        }

        match self.outbox.push_entries_batch(&batch) {
            Ok(pushed) => {
                self.staging_pending.fetch_sub(pushed, Ordering::AcqRel);
                self.on_outbox_push_success();
                Ok(pushed)
            }
            Err(e) => {
                self.prepend_staging_retry(batch);
                self.journal_blocked.store(true, Ordering::Release);
                self.staging_retries.fetch_add(1, Ordering::Relaxed);
                Err(e)
            }
        }
    }

    fn on_outbox_push_success(&self) {
        let depth = self.outbox.depth();
        if depth < OUTBOX_CAPACITY && self.staging_tx.len() < STAGING_CAPACITY {
            self.journal_blocked.store(false, Ordering::Release);
        }
        if depth >= OUTBOX_WARN_THRESHOLD {
            if !self.journal_warn_sent.swap(true, Ordering::AcqRel) {
                self.add_alert(
                    format!(
                        "Inspection journal nearing capacity ({depth}/{OUTBOX_CAPACITY}) — pause conveyor soon"
                    ),
                    "warn",
                    None,
                );
            }
        } else {
            self.journal_warn_sent.store(false, Ordering::Release);
        }
    }

    fn has_staging_retry(&self) -> bool {
        !self
            .staging_retry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    fn update_journal_flags_after_ack(&self) {
        let depth = self.outbox.depth();
        if depth < OUTBOX_WARN_THRESHOLD {
            self.journal_warn_sent.store(false, Ordering::Release);
        }
        if depth < OUTBOX_CAPACITY && self.staging_tx.len() < STAGING_CAPACITY {
            self.journal_blocked.store(false, Ordering::Release);
        }
    }

    pub fn drain_one(&self) -> Result<bool> {
        self.drain_batch(1).map(|n| n > 0)
    }

    pub fn drain_batch(&self, max_batch: usize) -> Result<usize> {
        self.drain_batch_with_encoder(max_batch, None)
    }

    fn drain_batch_with_encoder(
        &self,
        max_batch: usize,
        encoder: Option<&mut Option<SnapshotEncoder>>,
    ) -> Result<usize> {
        if max_batch == 0 {
            return Ok(0);
        }
        if self.staging_depth() > 0 {
            if let Some(enc) = encoder {
                self.flush_staging_to_outbox_with_encoder(enc)?;
            } else {
                self.flush_staging_to_outbox()?;
            }
        }

        let (committed_count, should_reconcile, batch_err) = {
            let _persist = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
            let items = self.outbox.next_valid_entries_or_quarantine(max_batch)?;
            if items.is_empty() {
                return Ok(0);
            }

            let all_ids: Vec<String> = items
                .iter()
                .map(|item| item.record.crate_id.clone())
                .collect();
            let existing = self.db.get_crates_by_ids(&all_ids)?;
            let current_shift = self.runtime.lock().unwrap_or_else(|e| e.into_inner()).shift_id;

            let mut to_process: Vec<PendingOutboxEntry> = Vec::with_capacity(items.len());
            let mut snapshot_items: Vec<SnapshotBatchItem> = Vec::new();
            let mut shift_err: Option<anyhow::Error> = None;

            for mut item in items {
                let already_in_db = existing.contains_key(&item.record.crate_id);
                if !already_in_db && current_shift != item.shift_id {
                    shift_err = Some(anyhow::anyhow!(
                        "pending inspection belongs to a different shift"
                    ));
                    break;
                }
                if !already_in_db
                    && let Some(frame) = item.frame.take()
                {
                    let payload = match frame {
                        OutboxFrame::RawBgr(img) => SnapshotPayload::RawBgr(Arc::new(img)),
                        OutboxFrame::CompressedJpeg {
                            snap_jpeg,
                            thumb_jpeg,
                            ..
                        } => SnapshotPayload::Precompressed {
                            snap_jpeg,
                            thumb_jpeg,
                        },
                    };
                    let id = &item.record.crate_id;
                    snapshot_items.push(SnapshotBatchItem {
                        snap_path: self.cfg.snapshot_dir.join(format!("crate_{id}.jpg")),
                        thumb_path: self.cfg.snapshot_dir.join(format!("thumb_{id}.jpg")),
                        payload,
                    });
                }
                to_process.push(item);
            }

            // Write all batch snapshots with one directory sync BEFORE any ProductionDB commit.
            if !snapshot_items.is_empty()
                && let Err(snap_err) = self.snapshot_writer.write_batch(snapshot_items)
            {
                let already_committed: Vec<String> = to_process
                    .iter()
                    .filter(|item| existing.contains_key(&item.record.crate_id))
                    .map(|item| item.record.crate_id.clone())
                    .collect();
                if !already_committed.is_empty() {
                    let _ = self.outbox.acknowledge_batch(&already_committed);
                    self.update_journal_flags_after_ack();
                }
                return Err(snap_err);
            }

            let mut committed_ids: Vec<String> = Vec::with_capacity(to_process.len());
            let mut any_csv_ok = false;
            let mut first_err: Option<anyhow::Error> = None;

            for item in to_process {
                let id = item.record.crate_id.clone();
                if existing.contains_key(&id) {
                    // A crash may leave a committed row whose journal acknowledgement was lost.
                    committed_ids.push(id);
                    continue;
                }
                match self.commit_record(item.record, item.observed, None) {
                    Ok((_, appended)) => {
                        any_csv_ok |= appended;
                        committed_ids.push(id);
                    }
                    Err(e) => {
                        first_err = Some(e);
                        break;
                    }
                }
            }

            if !committed_ids.is_empty() {
                self.outbox.acknowledge_batch(&committed_ids)?;
                self.update_journal_flags_after_ack();
            }

            (committed_ids.len(), any_csv_ok, first_err.or(shift_err))
        };

        if should_reconcile
            && let Err(e) = self.reconcile_shift_logs_if_needed()
        {
            eprintln!("[Shift CSV Reconcile Note]: {e}");
        }

        if let Some(e) = batch_err {
            return Err(e);
        }
        Ok(committed_count)
    }

    pub fn run_persistence_worker(&self) {
        let mut encoder = SnapshotEncoder::new().ok();
        let mut backoff_ms = 50u64;
        while !self.shutting_down.load(Ordering::Acquire) {
            if let Err(e) = self.flush_staging_to_outbox_with_encoder(&mut encoder) {
                self.worker_failed.store(true, Ordering::Release);
                eprintln!("Staging flush to outbox failed, retrying in {backoff_ms}ms: {e:#}");
                select! {
                    recv(self.worker_wake_rx) -> _ => {}
                    default(Duration::from_millis(backoff_ms)) => {}
                }
                backoff_ms = (backoff_ms * 2).min(1000);
                continue;
            }

            if self.outbox.depth() > 0 {
                match self.drain_batch_with_encoder(PERSISTENCE_DRAIN_BATCH_SIZE, Some(&mut encoder))
                {
                    Ok(_) => {
                        self.worker_failed.store(false, Ordering::Release);
                        backoff_ms = 50;
                    }
                    Err(e) => {
                        self.worker_failed.store(true, Ordering::Release);
                        self.staging_retries.fetch_add(1, Ordering::Relaxed);
                        eprintln!("Pending inspection retained, retrying in {backoff_ms}ms: {e:#}");
                        // During ProductionDB backoff, still wake immediately on newly staged exits
                        // so they compress and flush into pending_inspections.db promptly.
                        select! {
                            recv(self.staging_rx) -> msg => {
                                if let Ok(staged) = msg {
                                    let _ = self.flush_staged_batch_starting_with(Some(staged), &mut encoder);
                                }
                            }
                            recv(self.worker_wake_rx) -> _ => {}
                            default(Duration::from_millis(backoff_ms)) => {}
                        }
                        backoff_ms = (backoff_ms * 2).min(1000);
                    }
                }
                continue;
            }

            // Idle: wake immediately on channel delivery or explicit wake (shutdown / quarantine replay).
            if self.has_staging_retry() {
                select! {
                    recv(self.worker_wake_rx) -> _ => {}
                    default(Duration::from_millis(backoff_ms)) => {}
                }
            } else {
                select! {
                    recv(self.staging_rx) -> msg => {
                        if let Ok(staged) = msg
                            && let Err(e) = self.flush_staged_batch_starting_with(Some(staged), &mut encoder)
                        {
                            self.worker_failed.store(true, Ordering::Release);
                            eprintln!("Staging flush to outbox failed: {e:#}");
                        }
                    }
                    recv(self.worker_wake_rx) -> _ => {}
                }
            }
        }
        // Graceful shutdown: drain all remaining in-memory staged exits into pending_inspections.db.
        if let Err(e) = self.flush_staging_to_outbox_with_encoder(&mut encoder) {
            eprintln!("[InspectionWriter Shutdown Flush Warning]: {e:#}");
        }
    }

    fn commit_record(
        &self, rec: CrateRecord, now_dt: chrono::DateTime<Local>, track_session_key: Option<(u64, i64)>,
    ) -> Result<(Option<CrateRecord>, bool)> {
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

        let csv_append_ok = match append_crate_to_shift_log(&self.cfg.logs_dir, now_dt.naive_local(), &rec) {
            Ok(_) => true,
            Err(e) => {
                self.mark_csv_reconcile_needed();
                let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
                rt.audit_errors += 1;
                eprintln!("[Shift CSV Log Note]: {e}");
                false
            }
        };

        if let Ok(json) = serde_json::to_string(&rec) {
            let _ = self.sse_tx.send(SseEvent::Crate(json));
        }
        if let Some(ref al) = alert
            && let Ok(json) = serde_json::to_string(al)
        {
            let _ = self.sse_tx.send(SseEvent::Alert(json));
        }

        Ok((Some(rec), csv_append_ok))
    }

    pub fn build_stats_payload(&self) -> ProductionStats {
        let gpu = self.gpu.cached_sample();
        let subs = self.jpeg_hub.subscriber_count();
        let enc_fps = self.jpeg_hub.encode_fps();
        let allow_replay = self.effective_allow_replay_persistence();
        let outbox_depth = self.outbox.depth();
        let staging_depth = self.staging_depth();
        let total_pending = outbox_depth.saturating_add(staging_depth);
        let quarantined_cnt = self.outbox.quarantined_count();
        let unresolved_cnt = self.outbox.unresolved_count();
        let journal_blocked = self.journal_blocked.load(Ordering::Acquire);
        let worker_failed = self.worker_failed.load(Ordering::Acquire);
        let pipeline_exited = self.pipeline_exited.load(Ordering::Acquire);
        let shutting_down = self.shutting_down.load(Ordering::Acquire);
        let settings_revision = self.settings_revision.load(Ordering::Acquire);
        let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        let mut frame = rt.current_frame.clone();
        let age_ms = rt.captured_at.map_or(rt.current_frame.frame_age_ms, |t| {
            py_round(t.elapsed().as_secs_f64() * 1e3, 1)
        });
        frame.frame_age_ms = age_ms;
        let is_active_status = matches!(
            frame.pipeline_status.as_str(),
            "LIVE" | "SIM" | "REPLAY"
        );
        if is_active_status && age_ms > 5000.0 {
            frame.is_stalled = true;
        }
        frame.logging_eligible = rt.source_logging_eligible || allow_replay;
        frame.stream_subscribers = subs;
        frame.encode_fps = py_round(enc_fps, 1);
        frame.stream_fps = if subs > 0 {
            py_round(enc_fps, 1)
        } else {
            0.0
        };
        let journal_paused = total_pending >= OUTBOX_CAPACITY || journal_blocked;
        let persistence_ok = rt.consecutive_db_failures < 3
            && !journal_blocked
            && !worker_failed
            && quarantined_cnt == 0
            && unresolved_cnt == 0;
        let infer_ok = self.cfg.no_infer
            || matches!(
                rt.inference_provider.as_str(),
                "TensorRtFp16" | "Cuda"
            );
        let counting_active = !shutting_down
            && !pipeline_exited
            && infer_ok
            && persistence_ok
            && !journal_paused
            && is_active_status
            && rt.source_frame_id.is_some()
            && !frame.is_stalled
            && age_ms <= 5000.0;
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
            strict_counting: rt.strict_counting,
            error_correction_enabled: rt.error_correction_enabled,
            effective_error_correction: rt.error_correction_enabled && !rt.strict_counting,
            ready: counting_active,
            counting_active,
            persistence_ok,
            journal_blocked,
            journal_paused,
            pending_inspections: total_pending,
            quarantined_outbox_count: quarantined_cnt,
            unresolved_exits: unresolved_cnt,
            source_frame_id: rt.source_frame_id,
            source_generation: rt.source_generation,
            source_state: rt.source_state.clone(),
            inference_ready: infer_ok && !self.cfg.no_infer,
            settings_revision,
            app_version: APP_VERSION.to_string(),
        }
    }

    pub fn build_health_payload(&self) -> (bool, serde_json::Value) {
        self.build_health_payload_with_quarantine(|| {
            serde_json::to_value(self.outbox.list_quarantined().unwrap_or_default())
                .unwrap_or_else(|_| serde_json::json!([]))
        })
    }

    fn build_health_payload_with_quarantine<F>(&self, list_quarantined: F) -> (bool, serde_json::Value)
    where
        F: FnOnce() -> serde_json::Value,
    {
        let gpu = self.gpu.cached_sample();
        let subs = self.jpeg_hub.subscriber_count();
        let enc_fps = py_round(self.jpeg_hub.encode_fps(), 1);
        let (p50_ms, p95_ms) = self.timings.inference_p50_p95();
        let stages = self.timings.snapshot();
        let pipe_err = self
            .pipeline_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let pipeline_started = self.pipeline_started.load(Ordering::Acquire);
        let pipeline_exited = self.pipeline_exited.load(Ordering::Acquire);
        let shutting_down = self.shutting_down.load(Ordering::Acquire);
        let journal_blocked = self.journal_blocked.load(Ordering::Acquire);
        let worker_failed = self.worker_failed.load(Ordering::Acquire);
        let settings_revision = self.settings_revision.load(Ordering::Acquire);
        let outbox_depth = self.outbox.depth();
        let staging_depth = self.staging_depth();
        let total_pending = outbox_depth.saturating_add(staging_depth);
        let quarantined_cnt = self.outbox.quarantined_count();
        let unresolved_cnt = self.outbox.unresolved_count();
        let allow_replay = self.effective_allow_replay_persistence();

        let (healthy, mut payload) = {
            let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            let pipeline_status = rt.current_frame.pipeline_status.clone();
            let infer_ok = self.cfg.no_infer
                || matches!(
                    rt.inference_provider.as_str(),
                    "TensorRtFp16" | "Cuda"
                );
            let persistence_ok = rt.consecutive_db_failures < 3
                && !journal_blocked
                && !worker_failed
                && quarantined_cnt == 0
                && unresolved_cnt == 0;
            let status_ok = (matches!(pipeline_status.as_str(), "LIVE" | "SIM" | "REPLAY")
                && rt.source_frame_id.is_some())
                || (self.cfg.no_infer && !pipeline_started && pipeline_status == "starting");
            let age_ms = rt.captured_at.map_or(rt.current_frame.frame_age_ms, |t| {
                t.elapsed().as_secs_f64() * 1e3
            });
            let frame_fresh = !rt.current_frame.is_stalled
                && (!matches!(pipeline_status.as_str(), "LIVE" | "SIM" | "REPLAY")
                    || age_ms <= 5000.0);
            let healthy = !shutting_down
                && !pipeline_exited
                && infer_ok
                && persistence_ok
                && status_ok
                && frame_fresh;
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
                "frame_age_ms": py_round(age_ms, 1),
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
            payload["pending_inspections"] = total_pending.into();
            payload["staging_queue_depth"] = staging_depth.into();
            payload["staging_capacity"] = STAGING_CAPACITY.into();
            payload["staging_backpressure_events"] = self.staging_backpressure_events().into();
            payload["staging_retries"] = self.staging_retries().into();
            payload["journal_capacity"] = OUTBOX_CAPACITY.into();
            payload["journal_warning"] = (total_pending >= OUTBOX_WARN_THRESHOLD).into();
            payload["journal_paused"] = (total_pending >= OUTBOX_CAPACITY || journal_blocked).into();
            payload["journal_blocked"] = journal_blocked.into();
            payload["quarantined_outbox_count"] = quarantined_cnt.into();
            payload["unresolved_exits"] = unresolved_cnt.into();
            payload["settings_revision"] = settings_revision.into();
            payload["source_generation"] = rt.source_generation.into();
            payload["source_state"] = rt.source_state.clone().into();
            payload["counting_active"] =
                (healthy && matches!(pipeline_status.as_str(), "LIVE" | "SIM" | "REPLAY")).into();
            payload["snapshot_failures"] = self.snapshot_writer.failure_count().into();
            payload["logging_eligible"] = (rt.source_logging_eligible || allow_replay).into();
            payload["effective_error_correction"] =
                (rt.error_correction_enabled && !rt.strict_counting).into();
            payload["conveyor_axis"] = self.cfg.conveyor_axis.clone().into();
            payload["belt_direction"] = self.cfg.belt_direction.clone().into();
            (healthy, payload)
        };

        // Release `self.runtime` before any synchronous SQLite outbox query.
        payload["corrupt_pending"] = if quarantined_cnt > 0 {
            list_quarantined()
        } else {
            serde_json::json!([])
        };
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

/// Spawn a background task that refreshes cached NVML GPU telemetry on `spawn_blocking`
/// every `period` and exits promptly when `state.shutdown_tx` signals shutdown.
pub fn spawn_gpu_poller(state: Arc<AppState>, period: Duration) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut shutdown_rx = state.shutdown_tx.subscribe();
        if *shutdown_rx.borrow() {
            return;
        }
        let start = tokio::time::Instant::now() + period;
        let mut interval = tokio::time::interval_at(start, period);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                    let poll_state = state.clone();
                    let mut blocking = tokio::task::spawn_blocking(move || {
                        poll_state.gpu.refresh();
                    });
                    tokio::select! {
                        biased;
                        changed = shutdown_rx.changed() => {
                            if changed.is_err() || *shutdown_rx.borrow() {
                                break;
                            }
                        }
                        _ = &mut blocking => {}
                    }
                }
            }
        }
    })
}

impl Drop for AppState {
    fn drop(&mut self) {
        if self.staging_depth() > 0 {
            let _ = self.flush_staging_to_outbox();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Barrier;

    fn test_state(tag: &str) -> (Arc<AppState>, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "aavin_state_unit_{tag}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = ServerConfig::for_test(dir.clone(), dir.clone());
        let hub = Arc::new(JpegStreamHub::new());
        let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(4);
        let state = AppState::init(cfg, hub, cmd_tx).expect("AppState::init");
        (state, dir)
    }

    #[test]
    fn reconcile_helper_skips_when_healthy() {
        let (state, dir) = test_state("healthy");
        assert!(!state.is_csv_reconcile_needed());
        let calls = AtomicUsize::new(0);
        let repaired = state
            .reconcile_shift_logs_if_needed_with(|| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(5)
            })
            .unwrap();
        assert_eq!(repaired, 0);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        drop(state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconcile_helper_serializes_concurrent_repairs() {
        let (state, dir) = test_state("serialize");
        state.mark_csv_reconcile_needed();
        assert!(state.is_csv_reconcile_needed());

        let calls = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));

        let s1 = state.clone();
        let c1 = calls.clone();
        let e1 = entered.clone();
        let r1 = release.clone();
        let t1 = std::thread::spawn(move || {
            s1.reconcile_shift_logs_if_needed_with(|| {
                c1.fetch_add(1, Ordering::SeqCst);
                e1.wait();
                r1.wait();
                Ok(3)
            })
            .unwrap()
        });

        entered.wait();
        let s2 = state.clone();
        let c2 = calls.clone();
        let t2 = std::thread::spawn(move || {
            s2.reconcile_shift_logs_if_needed_with(|| {
                c2.fetch_add(1, Ordering::SeqCst);
                Ok(99)
            })
            .unwrap()
        });

        std::thread::sleep(Duration::from_millis(25));
        release.wait();

        let r_first = t1.join().unwrap();
        let r_second = t2.join().unwrap();
        assert_eq!(r_first, 3);
        assert_eq!(r_second, 0);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!state.is_csv_reconcile_needed());

        drop(state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconcile_helper_preserves_dirty_state_on_concurrent_failure_or_error() {
        let (state, dir) = test_state("concurrent_fail");
        state.mark_csv_reconcile_needed();

        // Failing reconciliation must keep dirty state set
        let err = state.reconcile_shift_logs_if_needed_with(|| Err(anyhow::anyhow!("disk full")));
        assert!(err.is_err());
        assert!(state.is_csv_reconcile_needed());

        // New failure during an in-flight reconciliation must not be erased
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let s1 = state.clone();
        let e1 = entered.clone();
        let r1 = release.clone();
        let t1 = std::thread::spawn(move || {
            s1.reconcile_shift_logs_if_needed_with(|| {
                e1.wait();
                r1.wait();
                Ok(1)
            })
            .unwrap()
        });

        entered.wait();
        state.mark_csv_reconcile_needed();
        release.wait();
        assert_eq!(t1.join().unwrap(), 1);
        assert!(
            state.is_csv_reconcile_needed(),
            "dirty state must stay set when a second failure occurred during reconciliation"
        );

        let second = state.reconcile_shift_logs_if_needed_with(|| Ok(1)).unwrap();
        assert_eq!(second, 1);
        assert!(!state.is_csv_reconcile_needed());

        drop(state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_health_payload_releases_runtime_lock_before_outbox_query() {
        let (state, dir) = test_state("health_lock_release");

        // Insert a corrupt pending row and pop once so it moves into quarantine (quarantined_cnt > 0).
        {
            let conn = rusqlite::Connection::open(dir.join("pending_inspections.db")).unwrap();
            conn.execute(
                "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr)
                 VALUES (1, 'CR-LOCK-TEST', 1, ?, '{bad-json', 0, 0, NULL)",
                [chrono::Local::now().to_rfc3339()],
            )
            .unwrap();
        }
        let _ = state.outbox.next_valid_or_quarantine().unwrap();
        assert_eq!(state.outbox.quarantined_count(), 1);

        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let state_bg = state.clone();
        let e_bg = entered.clone();
        let r_bg = release.clone();
        let handle = std::thread::spawn(move || {
            state_bg.build_health_payload_with_quarantine(|| {
                e_bg.wait();
                r_bg.wait();
                serde_json::to_value(state_bg.outbox.list_quarantined().unwrap_or_default())
                    .unwrap_or_else(|_| serde_json::json!([]))
            })
        });

        // Wait until `build_health_payload` has reached the outbox query callback.
        entered.wait();
        assert!(
            state.runtime.try_lock().is_ok(),
            "self.runtime must be released before outbox.list_quarantined() runs"
        );
        release.wait();

        let (healthy, payload) = handle.join().unwrap();
        assert!(!healthy);
        assert_eq!(payload["quarantined_outbox_count"], 1);
        assert_eq!(
            payload["corrupt_pending"].as_array().map(|a| a.len()),
            Some(1)
        );

        drop(state);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
