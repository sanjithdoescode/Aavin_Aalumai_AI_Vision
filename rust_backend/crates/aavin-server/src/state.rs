use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aavin_core::{
    APP_VERSION, AlertRecord, BgrImage, BoothState, CrateRecord, DiagnosticsData, FrameStatus,
    KioskDisplayStatus, ProductionStats, ShiftTotalsUpdate, default_booth_state,
    default_variant_counts, py_round,
};
use aavin_store::{
    AsyncSnapshotWriter, DEFAULT_SHUTDOWN_SQL_SAFETY_MARGIN, DataDirLock, InspectionOutbox,
    OUTBOX_CAPACITY, OUTBOX_WARN_THRESHOLD, OutboxFrame, PendingOutboxEntry, ProductionDB,
    ShutdownControl, SnapshotBatchItem, SnapshotEncoder, SnapshotPayload, UnresolvedFallbackEntry,
    append_crates_to_shift_logs, classify_shift_now, reconcile_db_to_shift_logs,
    reconcile_db_to_shift_logs_scoped, sync_dir_best_effort,
};
use aavin_video::{
    JpegStreamHub, check_gstreamer_capabilities, get_gst_diagnostics, mask_rtsp_url,
};
use anyhow::Result;
use chrono::Local;
use crossbeam_channel::{Receiver, Sender, bounded, select};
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
pub const KIOSK_DISPLAY_ONLINE_TTL_MS: u64 = 30_000;
const KIOSK_DISPLAY_RETAIN_SECS: u64 = 24 * 3600;
const KIOSK_DISPLAY_MAX_CLIENTS: usize = 64;
const ALERT_QUEUE_CAPACITY: usize = 256;

#[derive(Debug, Clone)]
pub struct KioskHeartbeatInput {
    pub client_id: String,
    pub page: String,
    pub visible: bool,
    pub focused: bool,
    pub fullscreen: bool,
    pub live: bool,
    pub camera_ok: bool,
    pub kiosk_locked: bool,
}

#[derive(Debug, Clone)]
struct KioskDisplayEntry {
    client_id: String,
    client_ip: String,
    network_scope: String,
    page: String,
    visible: bool,
    focused: bool,
    fullscreen: bool,
    live: bool,
    camera_ok: bool,
    kiosk_locked: bool,
    user_agent: String,
    last_seen_instant: Instant,
    last_seen_iso: String,
}

#[derive(Debug, Default)]
pub struct KioskDisplayRegistry {
    entries: HashMap<String, KioskDisplayEntry>,
}

/// Classify a client IP string into a coarse network scope purely for operator display.
/// Never used for authentication or authorization.
pub fn classify_network_scope(ip_str: &str) -> &'static str {
    let trimmed = ip_str.trim();
    if trimmed.eq_ignore_ascii_case("localhost") || trimmed.eq_ignore_ascii_case("unix") {
        return "loopback";
    }
    let Ok(ip) = trimmed.parse::<std::net::IpAddr>() else {
        return "other";
    };
    match ip {
        std::net::IpAddr::V4(v4) => {
            let octets = v4.octets();
            if v4.is_loopback() {
                "loopback"
            } else if octets[0] == 100 && (64..=127).contains(&octets[1]) {
                // RFC 6598 CGNAT range used by Tailscale
                "tailscale"
            } else if v4.is_private() || v4.is_link_local() {
                "lan"
            } else {
                "other"
            }
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return classify_network_scope(&v4.to_string());
            }
            let segs = v6.segments();
            if v6.is_loopback() {
                "loopback"
            } else if segs[0] == 0xfd7a && segs[1] == 0x115c && segs[2] == 0xa1e0 {
                // Tailscale ULA prefix fd7a:115c:a1e0::/48
                "tailscale"
            } else if (segs[0] & 0xfe00) == 0xfc00 || (segs[0] & 0xffc0) == 0xfe80 {
                "lan"
            } else {
                "other"
            }
        }
    }
}
pub(crate) const MAX_CONCURRENT_CSV_EXPORTS: usize = 4;

struct CommittedInspection {
    observed: chrono::NaiveDateTime,
    record: CrateRecord,
    alert: Option<AlertRecord>,
}

enum AlertCmd {
    Write {
        shift_id: i64,
        created_at: String,
        alert: AlertRecord,
    },
    Flush(Sender<()>),
    Shutdown,
}
/// Bounded in-memory staging channel capacity between `VisionPipeline` and `InspectionWriter`.
///
/// The raw record is committed independently before publishing an admission.
pub const STAGING_CAPACITY: usize = 32;
/// Bounded micro-batch size drained per iteration by `InspectionWriter`.
pub const PERSISTENCE_DRAIN_BATCH_SIZE: usize = 16;

#[derive(Debug, Clone)]
pub enum SseEvent {
    Tick(Arc<str>),
    Crate(Arc<str>),
    Alert(Arc<str>),
    Reset,
}

impl SseEvent {
    pub fn tick(json: impl Into<Arc<str>>) -> Self {
        Self::Tick(json.into())
    }

    pub fn crate_event(json: impl Into<Arc<str>>) -> Self {
        Self::Crate(json.into())
    }

    pub fn alert(json: impl Into<Arc<str>>) -> Self {
        Self::Alert(json.into())
    }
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

#[derive(Debug)]
pub enum ResetShiftError {
    Busy(String),
    Internal(anyhow::Error),
}

impl std::fmt::Display for ResetShiftError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy(msg) => write!(f, "{msg}"),
            Self::Internal(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ResetShiftError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Busy(_) => None,
            Self::Internal(err) => Some(err.as_ref()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManualSlotOutcome {
    Pending,
    Committed,
    Failed,
    StaleEpoch,
}

#[derive(Debug)]
pub struct ManualInFlightSlot {
    outcome: Mutex<ManualSlotOutcome>,
    cv: Condvar,
}

impl ManualInFlightSlot {
    fn new() -> Self {
        Self {
            outcome: Mutex::new(ManualSlotOutcome::Pending),
            cv: Condvar::new(),
        }
    }

    pub fn current(&self) -> ManualSlotOutcome {
        *self.outcome.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn resolve(&self, next: ManualSlotOutcome) {
        let mut g = self.outcome.lock().unwrap_or_else(|e| e.into_inner());
        if *g == ManualSlotOutcome::Pending {
            *g = next;
        }
        self.cv.notify_all();
    }

    fn wake_for_shutdown(&self) {
        self.cv.notify_all();
    }

    pub fn wait_resolved(&self, shutting_down: &AtomicBool) -> ManualSlotOutcome {
        let mut g = self.outcome.lock().unwrap_or_else(|e| e.into_inner());
        while *g == ManualSlotOutcome::Pending && !shutting_down.load(Ordering::Acquire) {
            let (next, _) = self
                .cv
                .wait_timeout(g, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner());
            g = next;
        }
        *g
    }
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
    pub inflight_manual: HashMap<(u64, u64, i64), Arc<ManualInFlightSlot>>,
}

#[derive(Debug, Clone)]
pub enum AdmissionOutcome {
    Admitted(Box<CrateRecord>),
    StaleEpoch,
    DuplicateTrack,
    PendingManual(Arc<ManualInFlightSlot>),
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

enum StagingItem {
    Raw(StagedExit),
    Compressed(PendingOutboxEntry),
}

enum StagingFlushErr {
    Compress(anyhow::Error),
    Outbox(anyhow::Error),
}

impl StagingFlushErr {
    fn into_anyhow(self) -> anyhow::Error {
        match self {
            Self::Compress(e) | Self::Outbox(e) => e,
        }
    }
}

struct StagingQueue {
    items: VecDeque<StagingItem>,
    inflight_count: usize,
}

enum WorkerCmd {
    Wake,
    FlushStaging {
        reply: Sender<Result<usize>>,
    },
    DrainBatch {
        max_batch: usize,
        reply: Sender<Result<usize>>,
    },
    DrainAll {
        reply: Sender<std::result::Result<(), ResetShiftError>>,
    },
}

struct QuiesceState {
    requested: bool,
    generation: u64,
    paused_generation: Option<u64>,
}

struct QuiesceGuard<'a>(&'a AppState);

impl Drop for QuiesceGuard<'_> {
    fn drop(&mut self) {
        let mut qs = self
            .0
            .quiesce_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        qs.requested = false;
        qs.paused_generation = None;
        self.0.quiesce_cv.notify_all();
    }
}

struct ResetTransitionGuard<'a>(&'a AppState);

impl Drop for ResetTransitionGuard<'_> {
    fn drop(&mut self) {
        self.0.reset_in_progress.store(false, Ordering::Release);
    }
}

struct WorkerActiveGuard<'a>(&'a AppState);

impl Drop for WorkerActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.worker_active.store(false, Ordering::Release);
    }
}

struct ReplayReserveGuard<'a>(&'a AppState, bool);

impl Drop for ReplayReserveGuard<'_> {
    fn drop(&mut self) {
        if self.1 {
            let _cap = self
                .0
                .capacity_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let prev = self.0.replay_reserved.load(Ordering::Acquire);
            self.0
                .replay_reserved
                .store(prev.saturating_sub(1), Ordering::Release);
        }
    }
}

struct ManualReservationGuard<'a> {
    state: &'a AppState,
    key: (u64, u64, i64),
    slot: Arc<ManualInFlightSlot>,
    prev_inspection_ready: bool,
    resolved: bool,
}

impl ManualReservationGuard<'_> {
    fn commit(mut self) {
        self.resolved = true;
        self.slot.resolve(ManualSlotOutcome::Committed);
        let _admit = self
            .state
            .admission
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut rt = self.state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cur) = rt.inflight_manual.get(&self.key)
            && Arc::ptr_eq(cur, &self.slot)
        {
            rt.inflight_manual.remove(&self.key);
        }
        if self.state.shift_epoch.load(Ordering::Acquire) == self.key.0 {
            AppState::record_logged_track(&mut rt, self.key.1, self.key.2);
            self.state
                .committed_marks_seq
                .fetch_add(1, Ordering::AcqRel);
        }
    }

    fn stale(mut self) {
        self.resolved = true;
        self.slot.resolve(ManualSlotOutcome::StaleEpoch);
        let _admit = self
            .state
            .admission
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut rt = self.state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cur) = rt.inflight_manual.get(&self.key)
            && Arc::ptr_eq(cur, &self.slot)
        {
            rt.inflight_manual.remove(&self.key);
        }
    }
}

impl Drop for ManualReservationGuard<'_> {
    fn drop(&mut self) {
        if self.resolved {
            return;
        }
        self.slot.resolve(ManualSlotOutcome::Failed);
        let _admit = self
            .state
            .admission
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut rt = self.state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cur) = rt.inflight_manual.get(&self.key)
            && Arc::ptr_eq(cur, &self.slot)
        {
            rt.inflight_manual.remove(&self.key);
        }
        if rt.source_session_id == self.key.1
            && rt.active_track_id == Some(self.key.2)
            && !rt.active_track_logged
            && !rt.current_frame.is_stalled
        {
            rt.current_frame.inspection_ready = self.prev_inspection_ready
                && (rt.source_logging_eligible || self.state.effective_allow_replay_persistence());
        }
    }
}

pub struct AppState {
    pub cfg: ServerConfig,
    _data_lock: DataDirLock,
    pub db: ProductionDB,
    pub outbox: InspectionOutbox,
    admissions: crate::admission::Journal,
    // Admission serializes in-memory eligibility checks, logged_tracks reservation,
    // and shift_epoch updates. Automatic exits also sync their journal here.
    // Snapshot encoding, SQLite and CSV writes run outside this lock.
    admission: Mutex<()>,
    capacity_lock: Mutex<()>,
    reset_lock: Mutex<()>,
    reset_in_progress: AtomicBool,
    drain_owner_lock: Mutex<()>,
    worker_active: AtomicBool,
    wake_queued: AtomicBool,
    staging: Mutex<StagingQueue>,
    worker_cmd_tx: Sender<WorkerCmd>,
    worker_cmd_rx: Receiver<WorkerCmd>,
    staging_pending: AtomicUsize,
    replay_reserved: AtomicUsize,
    staging_backpressure_events: AtomicU64,
    staging_retries: AtomicU64,
    pub journal_blocked: AtomicBool,
    journal_warn_sent: AtomicBool,
    worker_failed: AtomicBool,
    shutdown_flush_error: Mutex<Option<String>>,
    committed_marks_seq: AtomicU64,
    csv_reconcile_dirty_gen: AtomicU64,
    csv_reconcile_reconciled_gen: AtomicU64,
    dirty_reconcile_shifts: Mutex<BTreeSet<i64>>,
    dirty_reconcile_full: AtomicBool,
    pub(crate) export_semaphore: Arc<tokio::sync::Semaphore>,
    alert_tx: Mutex<Option<Sender<AlertCmd>>>,
    alert_dropped: AtomicU64,
    alert_writer_handle: Mutex<Option<JoinHandle<()>>>,
    alert_done: Arc<(Mutex<bool>, Condvar)>,
    pub shutdown_admission_failed: AtomicBool,
    shutdown_ctrl: Arc<ShutdownControl>,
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
    pub(crate) settings_lock: tokio::sync::Mutex<()>,
    pub(crate) upload_lock: tokio::sync::Mutex<()>,
    pub(crate) kiosk_control_lock: tokio::sync::Mutex<()>,
    pub(crate) kiosk_last_restart: Mutex<Option<Instant>>,
    pub shift_epoch: AtomicU64,
    pub unlock_tolerance_epoch: AtomicU64,
    pub settings_revision: AtomicU64,
    pub next_source_generation: AtomicU64,
    pub processed_frames: AtomicU64,
    switch_submit_lock: Mutex<()>,
    switch_tokens: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    pub fatal_inference_exit: AtomicBool,
    pub pipeline_started: AtomicBool,
    pub pipeline_exited: AtomicBool,
    pub pipeline_error: Mutex<Option<String>>,
    kiosk_displays: Mutex<KioskDisplayRegistry>,
    pub shutting_down: AtomicBool,
    pub shutdown_tx: watch::Sender<bool>,
    pub cmd_tx: Sender<PipelineCmd>,
}

type SourceSwitchSubscription = (
    u64,
    crossbeam_channel::Receiver<std::result::Result<String, String>>,
    Arc<AtomicBool>,
);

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
        anyhow::ensure!(
            !cfg.data_dir.join(".restore_swap_plan.json").exists(),
            "Incomplete restore. Recover the swap before starting."
        );
        let shutdown_ctrl = ShutdownControl::new();
        let db = ProductionDB::open_with_shutdown(&cfg.db_path, Arc::clone(&shutdown_ctrl))?;
        let outbox =
            InspectionOutbox::open_with_shutdown(&cfg.data_dir, Arc::clone(&shutdown_ctrl))?;
        let fallback_reconcile = outbox.reconcile_unresolved_jsonl(
            &cfg.data_dir.join("unresolved_exits.jsonl"),
            |ids| {
                let found = db.get_crates_by_ids(ids)?;
                Ok(found.into_keys().collect())
            },
        )?;
        if fallback_reconcile.imported > 0 || fallback_reconcile.corrupt > 0 {
            eprintln!(
                "[Startup Fallback Reconcile]: imported={} already_present={} corrupt={} unresolved_total={}",
                fallback_reconcile.imported,
                fallback_reconcile.already_present,
                fallback_reconcile.corrupt,
                outbox.unresolved_count()
            );
        }
        let admissions = crate::admission::Journal::recover(&cfg.data_dir, &outbox, &db)?;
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
        let mut recent_alerts_vec = db.get_recent_alerts(shift.shift_id, RECENT_ALERTS_CAP)?;
        if fallback_reconcile.imported > 0 || fallback_reconcile.corrupt > 0 {
            let msg = format!(
                "Recovered {} unresolved shutdown fallback exit(s) on startup — review required",
                fallback_reconcile.imported
            );
            recent_alerts_vec.insert(0, Self::make_alert(msg, "defect", None));
            if recent_alerts_vec.len() > RECENT_ALERTS_CAP {
                recent_alerts_vec.truncate(RECENT_ALERTS_CAP);
            }
        }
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
            AsyncSnapshotWriter::start(&cfg.snapshot_dir, 7, 5 * 1024 * 1024 * 1024)?;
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
            inflight_manual: HashMap::new(),
        };

        let (worker_cmd_tx, worker_cmd_rx) = bounded::<WorkerCmd>(64);

        let db_for_alerts = db.clone();
        let alert_ctrl = Arc::clone(&shutdown_ctrl);
        let alert_done = Arc::new((Mutex::new(false), Condvar::new()));
        let alert_done_worker = Arc::clone(&alert_done);
        let (alert_tx, alert_rx) = bounded::<AlertCmd>(ALERT_QUEUE_CAPACITY);
        let alert_writer_handle = std::thread::Builder::new()
            .name("AavinAlertWriter".into())
            .spawn(move || {
                struct SignalDone(Arc<(Mutex<bool>, Condvar)>);
                impl Drop for SignalDone {
                    fn drop(&mut self) {
                        let mut g = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
                        *g = true;
                        self.0.1.notify_all();
                    }
                }
                let _done_signal = SignalDone(alert_done_worker);
                while let Ok(cmd) = alert_rx.recv() {
                    match cmd {
                        AlertCmd::Write {
                            shift_id,
                            created_at,
                            alert,
                        } => {
                            if let Err(e) =
                                db_for_alerts.insert_alert_at(shift_id, &created_at, &alert)
                            {
                                eprintln!("[DB Alert Note]: {e}");
                            }
                        }
                        AlertCmd::Flush(ack) => {
                            let _ = ack.send(());
                        }
                        AlertCmd::Shutdown => {
                            while let Ok(rest) = alert_rx.try_recv() {
                                match rest {
                                    AlertCmd::Write {
                                        shift_id,
                                        created_at,
                                        alert,
                                    } => {
                                        if alert_ctrl
                                            .remaining_sql_budget(
                                                DEFAULT_SHUTDOWN_SQL_SAFETY_MARGIN,
                                            )
                                            .is_zero()
                                        {
                                            break;
                                        }
                                        if let Err(e) = db_for_alerts.insert_alert_at(
                                            shift_id,
                                            &created_at,
                                            &alert,
                                        ) {
                                            eprintln!("[DB Alert Note]: {e}");
                                            if alert_ctrl.is_shutting_down() {
                                                break;
                                            }
                                        }
                                    }
                                    AlertCmd::Flush(ack) => {
                                        let _ = ack.send(());
                                    }
                                    AlertCmd::Shutdown => {}
                                }
                            }
                            break;
                        }
                    }
                }
            })?;

        Ok(Arc::new(Self {
            outbox,
            admissions,
            _data_lock: data_lock,
            shutdown_ctrl,
            admission: Mutex::new(()),
            capacity_lock: Mutex::new(()),
            reset_lock: Mutex::new(()),
            reset_in_progress: AtomicBool::new(false),
            drain_owner_lock: Mutex::new(()),
            worker_active: AtomicBool::new(false),
            wake_queued: AtomicBool::new(false),
            staging: Mutex::new(StagingQueue {
                items: VecDeque::new(),
                inflight_count: 0,
            }),
            worker_cmd_tx,
            worker_cmd_rx,
            staging_pending: AtomicUsize::new(0),
            replay_reserved: AtomicUsize::new(0),
            staging_backpressure_events: AtomicU64::new(0),
            staging_retries: AtomicU64::new(0),
            journal_blocked: AtomicBool::new(false),
            journal_warn_sent: AtomicBool::new(false),
            worker_failed: AtomicBool::new(false),
            shutdown_flush_error: Mutex::new(None),
            committed_marks_seq: AtomicU64::new(0),
            csv_reconcile_dirty_gen: AtomicU64::new(u64::from(startup_csv_reconcile_failed)),
            csv_reconcile_reconciled_gen: AtomicU64::new(0),
            dirty_reconcile_shifts: Mutex::new(BTreeSet::new()),
            dirty_reconcile_full: AtomicBool::new(startup_csv_reconcile_failed),
            export_semaphore: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_CSV_EXPORTS)),
            alert_tx: Mutex::new(Some(alert_tx)),
            alert_dropped: AtomicU64::new(0),
            alert_writer_handle: Mutex::new(Some(alert_writer_handle)),
            alert_done,
            shutdown_admission_failed: AtomicBool::new(false),
            quiesce_state: Mutex::new(QuiesceState {
                requested: false,
                generation: 0,
                paused_generation: None,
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
            settings_lock: tokio::sync::Mutex::new(()),
            upload_lock: tokio::sync::Mutex::new(()),
            kiosk_control_lock: tokio::sync::Mutex::new(()),
            kiosk_last_restart: Mutex::new(None),
            shift_epoch: AtomicU64::new(0),
            unlock_tolerance_epoch: AtomicU64::new(0),
            settings_revision: AtomicU64::new(0),
            next_source_generation: AtomicU64::new(0),
            processed_frames: AtomicU64::new(0),
            switch_submit_lock: Mutex::new(()),
            switch_tokens: Mutex::new(HashMap::new()),
            fatal_inference_exit: AtomicBool::new(false),
            pipeline_started: AtomicBool::new(false),
            pipeline_exited: AtomicBool::new(false),
            pipeline_error: Mutex::new(None),
            kiosk_displays: Mutex::new(KioskDisplayRegistry::default()),
            shutting_down: AtomicBool::new(false),
            shutdown_tx,
            cmd_tx,
        }))
    }

    pub fn api_token(&self) -> &str {
        self.auth.token()
    }

    /// Serialize source-switch enqueueing and allocate `next_source_generation` ONLY if
    /// `cmd_tx.try_send` succeeds. Rejected or shutting-down callers never advance generation.
    pub fn reserve_and_send_switch_source(
        &self,
        source: String,
        ttl: Duration,
    ) -> std::result::Result<SourceSwitchSubscription, (bool, String)> {
        let _submit_guard = self
            .switch_submit_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.shutting_down.load(Ordering::Acquire) {
            return Err((false, "Server is shutting down".to_string()));
        }
        let next_gen = self
            .next_source_generation
            .load(Ordering::Acquire)
            .saturating_add(1);
        let expires_at = std::time::Instant::now() + ttl;
        let cancel_flag = Arc::new(AtomicBool::new(false));
        {
            let mut tokens = self.switch_tokens.lock().unwrap_or_else(|e| e.into_inner());
            tokens.retain(|&g, _| g.saturating_add(64) >= next_gen);
            tokens.insert(next_gen, Arc::clone(&cancel_flag));
        }
        let (rtx, rrx) = bounded(1);
        match self.cmd_tx.try_send(PipelineCmd::SwitchSource {
            source,
            generation: next_gen,
            expires_at,
            reply: rtx,
        }) {
            Ok(()) => {
                self.next_source_generation
                    .store(next_gen, Ordering::Release);
                Ok((next_gen, rrx, cancel_flag))
            }
            Err(crossbeam_channel::TrySendError::Full(_)) => {
                self.switch_tokens
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&next_gen);
                Err((
                    false,
                    "Pipeline busy processing another command; try switching source again"
                        .to_string(),
                ))
            }
            Err(crossbeam_channel::TrySendError::Disconnected(_)) => {
                self.switch_tokens
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&next_gen);
                Err((false, "Vision pipeline offline".to_string()))
            }
        }
    }

    pub fn is_switch_stale_or_cancelled(
        &self,
        generation: u64,
        expires_at: std::time::Instant,
    ) -> bool {
        if self.shutting_down.load(Ordering::Acquire)
            || std::time::Instant::now() >= expires_at
            || generation < self.next_source_generation.load(Ordering::Acquire)
        {
            return true;
        }
        self.switch_tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&generation)
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }

    pub fn clear_switch_token(&self, generation: u64) {
        self.switch_tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&generation);
    }

    pub fn is_csv_reconcile_needed(&self) -> bool {
        let reconciled = self.csv_reconcile_reconciled_gen.load(Ordering::Acquire);
        let dirty = self.csv_reconcile_dirty_gen.load(Ordering::Acquire);
        dirty != reconciled
    }

    pub fn mark_csv_reconcile_needed(&self) {
        self.dirty_reconcile_full.store(true, Ordering::Release);
        self.csv_reconcile_dirty_gen.fetch_add(1, Ordering::AcqRel);
    }

    pub fn mark_csv_reconcile_shift(&self, shift_id: i64) {
        self.dirty_reconcile_shifts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(shift_id);
        self.csv_reconcile_dirty_gen.fetch_add(1, Ordering::AcqRel);
    }

    pub fn reconcile_shift_logs_if_needed(&self) -> Result<usize> {
        self.reconcile_shift_logs_if_needed_with(|| {
            let full = self.dirty_reconcile_full.swap(false, Ordering::AcqRel);
            let shifts: Vec<i64> = {
                let mut set = self
                    .dirty_reconcile_shifts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let v: Vec<i64> = set.iter().copied().collect();
                set.clear();
                v
            };
            let res = if !full && !shifts.is_empty() {
                reconcile_db_to_shift_logs_scoped(&self.cfg.logs_dir, &self.db, Some(&shifts))
            } else {
                reconcile_db_to_shift_logs(&self.cfg.logs_dir, &self.db, None)
            };
            if res.is_err() {
                if full {
                    self.dirty_reconcile_full.store(true, Ordering::Release);
                }
                if !shifts.is_empty() {
                    let mut set = self
                        .dirty_reconcile_shifts
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    set.extend(shifts);
                }
            }
            res
        })
    }

    fn reconcile_shift_logs_if_needed_with<F>(&self, reconcile_fn: F) -> Result<usize>
    where
        F: FnOnce() -> Result<usize>,
    {
        if !self.is_csv_reconcile_needed() {
            return Ok(0);
        }
        // Keep the repair's DB scan and CSV writes outside the gap between
        // an inspection commit and its CSV append. Both persistence paths
        // hold this lock across that entire interval.
        let _persist = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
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

    /// Anchor the monotonic stop deadline so SQLite busy handlers and shutdown
    /// persistence flushes never overrun the systemd stop budget.
    pub fn set_shutdown_deadline(&self, deadline: Instant) {
        self.shutdown_ctrl.set_deadline(deadline);
        self.shutting_down.store(true, Ordering::Release);
    }

    pub fn remaining_sql_shutdown_budget(&self) -> Duration {
        self.shutdown_ctrl
            .remaining_sql_budget(DEFAULT_SHUTDOWN_SQL_SAFETY_MARGIN)
    }

    /// Signal SSE/MJPEG streams and pipeline workers to terminate promptly.
    pub fn request_shutdown(&self) {
        self.shutdown_ctrl
            .mark_shutting_down(crate::shutdown::DEFAULT_STOP_BUDGET);
        self.shutting_down.store(true, Ordering::Release);
        {
            let mut qs = self.quiesce_state.lock().unwrap_or_else(|e| e.into_inner());
            qs.requested = false;
            qs.paused_generation = None;
            self.quiesce_cv.notify_all();
        }
        {
            let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            for slot in rt.inflight_manual.values() {
                slot.wake_for_shutdown();
            }
        }
        self.wake_persistence_worker();
        self.shutdown_tx.send_replace(true);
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
        if !self.wake_queued.swap(true, Ordering::AcqRel)
            && self.worker_cmd_tx.try_send(WorkerCmd::Wake).is_err()
        {
            self.wake_queued.store(false, Ordering::Release);
        }
    }

    pub fn is_quiesce_requested(&self) -> bool {
        self.quiesce_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .requested
    }

    pub(crate) fn advance_session(&self, rt: &mut RuntimeState) -> u64 {
        rt.source_session_id = rt.source_session_id.wrapping_add(1).max(1);
        self.jpeg_hub.set_active_session(rt.source_session_id);
        rt.source_frame_id = None;
        rt.captured_at = None;
        rt.active_track_id = None;
        rt.active_track_logged = false;
        rt.source_session_id
    }

    pub fn notify_pipeline_exited(&self) {
        if let Ok(mut qs) = self.quiesce_state.try_lock() {
            qs.paused_generation = None;
        }
        self.quiesce_cv.notify_all();
    }

    /// Cumulative file and directory I/O time for successful automatic admissions.
    pub fn admission_write_time(&self) -> Duration {
        self.admissions.write_time()
    }

    /// Reconcile committed `(session_id, track_id)` marks onto the pipeline tracker
    /// even if `PipelineCmd::MarkTrackLogged` was dropped due to a full command queue.
    pub fn committed_marks_seq(&self) -> u64 {
        self.committed_marks_seq.load(Ordering::Acquire)
    }

    pub fn logged_tracks_for_session(&self, session_id: u64) -> Vec<i64> {
        let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.logged_tracks
            .iter()
            .filter_map(|&(sid, tid)| (sid == session_id).then_some(tid))
            .collect()
    }

    pub fn replay_unresolved_entry(
        &self,
        crate_id: &str,
        repaired_json: Option<&str>,
    ) -> Result<()> {
        let reserve_guard = {
            let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
            let _cap = self.capacity_lock.lock().unwrap_or_else(|e| e.into_inner());
            let used = self
                .outbox
                .depth()
                .saturating_add(self.staging_pending.load(Ordering::Acquire))
                .saturating_add(self.replay_reserved.load(Ordering::Acquire));
            anyhow::ensure!(used < OUTBOX_CAPACITY, "inspection journal full");
            self.replay_reserved.fetch_add(1, Ordering::AcqRel);
            ReplayReserveGuard(self, true)
        };
        let mut released = false;
        let res = self
            .outbox
            .replay_unresolved_exit_with(crate_id, repaired_json, |apply_depth| {
                let _cap = self.capacity_lock.lock().unwrap_or_else(|e| e.into_inner());
                apply_depth();
                let prev = self.replay_reserved.load(Ordering::Acquire);
                self.replay_reserved
                    .store(prev.saturating_sub(1), Ordering::Release);
                released = true;
            });
        if released {
            std::mem::forget(reserve_guard);
        }
        if res.is_ok() {
            self.wake_persistence_worker();
        }
        res
    }

    /// Coordinate replay capacity against in-memory staging and reservations under `self.admission`
    /// without holding `self.admission` across SQLite work.
    pub fn replay_quarantined_entry(&self, crate_id: &str, repaired_json: &str) -> Result<()> {
        let reserve_guard = {
            let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
            let _cap = self.capacity_lock.lock().unwrap_or_else(|e| e.into_inner());
            let used = self
                .outbox
                .depth()
                .saturating_add(self.staging_pending.load(Ordering::Acquire))
                .saturating_add(self.replay_reserved.load(Ordering::Acquire));
            anyhow::ensure!(used < OUTBOX_CAPACITY, "inspection journal full");
            self.replay_reserved.fetch_add(1, Ordering::AcqRel);
            ReplayReserveGuard(self, true)
        };
        let mut released = false;
        let res = self
            .outbox
            .replay_quarantined_with(crate_id, repaired_json, |apply_depth| {
                let _cap = self.capacity_lock.lock().unwrap_or_else(|e| e.into_inner());
                apply_depth();
                let prev = self.replay_reserved.load(Ordering::Acquire);
                self.replay_reserved
                    .store(prev.saturating_sub(1), Ordering::Release);
                released = true;
            });
        if released {
            std::mem::forget(reserve_guard);
        }
        if res.is_ok() {
            self.wake_persistence_worker();
        }
        res
    }

    /// Called by VisionPipeline at frame boundaries to pause cleanly during shift rotation.
    pub fn pipeline_quiesce_checkpoint(&self) {
        let mut qs = self.quiesce_state.lock().unwrap_or_else(|e| e.into_inner());
        if !qs.requested {
            return;
        }
        let req_gen = qs.generation;
        qs.paused_generation = Some(req_gen);
        self.quiesce_cv.notify_all();
        while qs.requested
            && qs.generation == req_gen
            && !self.shutting_down.load(Ordering::Acquire)
        {
            qs = self.quiesce_cv.wait(qs).unwrap_or_else(|e| e.into_inner());
        }
        if qs.paused_generation == Some(req_gen) {
            qs.paused_generation = None;
        }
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
        let safe_message = mask_rtsp_url(&message);
        let now_dt = Local::now();
        let created_at = now_dt.format("%Y-%m-%d %H:%M:%S").to_string();
        let alert = AlertRecord {
            timestamp: now_dt.format("%H:%M:%S").to_string(),
            message: safe_message,
            level: level.to_string(),
            crate_id: Some(crate_id.unwrap_or("N/A").to_string()),
        };
        let shift_id = {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if rt.alerts.len() >= RECENT_ALERTS_CAP {
                rt.alerts.pop_back();
            }
            rt.alerts.push_front(alert.clone());
            rt.shift_id
        };
        let enqueued = {
            let guard = self.alert_tx.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_ref() {
                Some(tx) => tx.try_send(AlertCmd::Write {
                    shift_id,
                    created_at,
                    alert: alert.clone(),
                }),
                None => Err(crossbeam_channel::TrySendError::Disconnected(
                    AlertCmd::Shutdown,
                )),
            }
        };
        if let Err(crossbeam_channel::TrySendError::Full(_)) = enqueued {
            let dropped = self.alert_dropped.fetch_add(1, Ordering::Relaxed) + 1;
            if dropped == 1 || dropped.is_multiple_of(50) {
                eprintln!(
                    "[DB Alert Note]: operational alert writer queue full (dropped={dropped})"
                );
            }
        }
        if let Ok(json) = serde_json::to_string(&alert) {
            let _ = self.sse_tx.send(SseEvent::alert(json));
        }
    }

    pub fn alert_dropped_count(&self) -> u64 {
        self.alert_dropped.load(Ordering::Relaxed)
    }

    pub fn flush_alerts(&self, timeout: Duration) -> bool {
        let tx_opt = self
            .alert_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(tx) = tx_opt else {
            return true;
        };
        let (ack_tx, ack_rx) = bounded(1);
        if tx.send_timeout(AlertCmd::Flush(ack_tx), timeout).is_err() {
            return false;
        }
        ack_rx.recv_timeout(timeout).is_ok()
    }

    pub fn shutdown_alert_writer(&self, timeout: Duration) {
        let tx_opt = self
            .alert_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(tx) = tx_opt {
            let _ = tx.send_timeout(AlertCmd::Shutdown, timeout.min(Duration::from_millis(100)));
        }
        let deadline = Instant::now() + timeout;
        let done = {
            let mut guard = self.alert_done.0.lock().unwrap_or_else(|e| e.into_inner());
            while !*guard {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                if rem.is_zero() {
                    break;
                }
                let (next_g, wait_res) = self
                    .alert_done
                    .1
                    .wait_timeout(guard, rem)
                    .unwrap_or_else(|e| e.into_inner());
                guard = next_g;
                if wait_res.timed_out() {
                    break;
                }
            }
            *guard
        };
        if done
            && let Some(handle) = self
                .alert_writer_handle
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
        {
            let _ = handle.join();
        }
    }

    fn is_pipeline_live(&self) -> bool {
        self.pipeline_started.load(Ordering::Acquire)
            && !self.pipeline_exited.load(Ordering::Acquire)
            && !self.shutting_down.load(Ordering::Acquire)
    }

    fn drain_all_for_reset(&self) -> std::result::Result<(), ResetShiftError> {
        if self.worker_active.load(Ordering::Acquire) {
            let (tx, rx) = bounded(1);
            if self
                .worker_cmd_tx
                .send(WorkerCmd::DrainAll { reply: tx })
                .is_ok()
            {
                match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(res) => return res,
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                        return Err(ResetShiftError::Busy(
                            "Timed out draining pending inspections for shift reset".to_string(),
                        ));
                    }
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {}
                }
            }
        }
        let _drain = self
            .drain_owner_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut encoder = SnapshotEncoder::new().ok();
        self.drain_all_direct(&mut encoder)
    }

    fn drain_all_direct(
        &self,
        encoder: &mut Option<SnapshotEncoder>,
    ) -> std::result::Result<(), ResetShiftError> {
        let db_unhealthy = self.journal_blocked.load(Ordering::Acquire)
            || self.worker_failed.load(Ordering::Acquire)
            || self
                .runtime
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .consecutive_db_failures
                > 0;
        if db_unhealthy {
            return Err(ResetShiftError::Busy(
                "Persistence storage is unhealthy; drain pending inspections before shift reset"
                    .to_string(),
            ));
        }
        while self.staging_depth() > 0 || self.outbox.depth() > 0 {
            if self.staging_depth() > 0 && self.outbox.depth() < OUTBOX_CAPACITY {
                self.flush_staging_impl(encoder, false).map_err(|e| {
                    ResetShiftError::Busy(format!("Waiting for staging flush: {e}"))
                })?;
            }
            if self.outbox.depth() > 0 {
                let (drained, quarantined) = self
                    .drain_batch_progress_direct(PERSISTENCE_DRAIN_BATCH_SIZE, Some(encoder))
                    .map_err(|e| {
                        ResetShiftError::Busy(format!("Waiting for pending inspections: {e}"))
                    })?;
                if drained == 0 && quarantined == 0 && self.outbox.depth() > 0 {
                    break;
                }
            } else if self.staging_depth() > 0 {
                self.flush_staging_impl(encoder, true).map_err(|e| {
                    ResetShiftError::Busy(format!("Waiting for staging flush: {e}"))
                })?;
            }
        }
        Ok(())
    }

    pub fn reset_shift(&self) -> std::result::Result<(), ResetShiftError> {
        let _reset_guard = self.reset_lock.lock().unwrap_or_else(|e| e.into_inner());
        let pipeline_live = self.is_pipeline_live();
        let _quiesce_guard = if pipeline_live {
            let mut qs = self.quiesce_state.lock().unwrap_or_else(|e| e.into_inner());
            qs.generation = qs.generation.saturating_add(1);
            let target_gen = qs.generation;
            qs.requested = true;
            qs.paused_generation = None;
            let deadline = Instant::now() + Duration::from_secs(2);
            while qs.paused_generation != Some(target_gen) && self.is_pipeline_live() {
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
            let acked = qs.paused_generation == Some(target_gen);
            drop(qs);
            let guard = QuiesceGuard(self);
            if !acked {
                return Err(ResetShiftError::Busy(
                    "Vision pipeline did not pause in time; retry shift reset".to_string(),
                ));
            }
            Some(guard)
        } else {
            None
        };

        let _transition_guard = {
            let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
            self.reset_in_progress.store(true, Ordering::Release);
            ResetTransitionGuard(self)
        };

        // Drain staging + outbox OUTSIDE self.admission while pipeline is paused.
        if pipeline_live && (self.staging_depth() > 0 || self.outbox.depth() > 0) {
            self.drain_all_for_reset()?;
        }

        // Hold persist_lock across start_new_shift, but acquire self.admission ONLY for
        // the brief in-memory shift_epoch + RuntimeState reset (never across SQLite or alert I/O).
        {
            let _persist_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
            let (def_cv, def_v) = ProductionDB::default_crate_and_variant_maps();
            if self.staging_depth() != 0
                || self.outbox.depth() != 0
                || self.outbox.quarantined_count() != 0
                || self.outbox.unresolved_count() != 0
                || self.journal_blocked.load(Ordering::Acquire)
                || self.worker_failed.load(Ordering::Acquire)
            {
                return Err(ResetShiftError::Busy(
                    "waiting for pending or unresolved inspections before shift reset".to_string(),
                ));
            }
            let next = self
                .db
                .start_new_shift(&def_cv, &def_v)
                .map_err(ResetShiftError::Internal)?;
            {
                let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
                let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
                let new_epoch = self.shift_epoch.fetch_add(1, Ordering::AcqRel) + 1;
                for ((epoch, _, _), slot) in rt.inflight_manual.drain() {
                    if epoch < new_epoch {
                        slot.resolve(ManualSlotOutcome::StaleEpoch);
                    }
                }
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
                self.advance_session(&mut rt);
                rt.active_track_id = None;
                rt.active_track_logged = false;
                rt.logged_tracks.clear();
                rt.logged_tracks_order.clear();
            }
        }
        self.timings.reset();
        let _ = self.cmd_tx.try_send(PipelineCmd::ResetShift);
        let _ = self.sse_tx.send(SseEvent::Reset);
        drop(_transition_guard);
        drop(_quiesce_guard);
        self.add_alert(
            "Shift statistics have been reset.".to_string(),
            "info",
            None,
        );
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

    pub fn trigger_manual_inspection(
        &self,
    ) -> std::result::Result<CrateRecord, ManualTriggerError> {
        // Phase 1: Brief admission lock for in-memory eligibility checks and in-flight reservation.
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
            reservation,
        ) = {
            let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
            if self.reset_in_progress.load(Ordering::Acquire) {
                return Err(ManualTriggerError::StaleFrame(
                    "Shift rotation in progress; retry inspection".to_string(),
                ));
            }
            let allow_replay = self.effective_allow_replay_persistence();
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if !rt.source_logging_eligible && !allow_replay {
                return Err(ManualTriggerError::NonProductionSource(
                    "Replay and simulation sources are not eligible for production logging"
                        .to_string(),
                ));
            }
            let epoch = self.shift_epoch.load(Ordering::Acquire);
            if let Some(tid) = rt.active_track_id
                && (rt.active_track_logged
                    || rt.logged_tracks.contains(&(rt.source_session_id, tid))
                    || rt
                        .inflight_manual
                        .contains_key(&(epoch, rt.source_session_id, tid)))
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
                || rt
                    .captured_at
                    .is_some_and(|t| t.elapsed().as_millis() > 2500)
            {
                return Err(ManualTriggerError::StaleFrame(
                    "Waiting for a stable crate in the inspection gate".into(),
                ));
            }
            let tid = rt.active_track_id.expect("checked active_track_id");
            let sid = rt.source_session_id;
            let key = (epoch, sid, tid);
            let slot = Arc::new(ManualInFlightSlot::new());
            let prev_inspection_ready = rt.current_frame.inspection_ready;
            rt.inflight_manual.insert(key, Arc::clone(&slot));
            rt.current_frame.inspection_ready = false;
            let guard = ManualReservationGuard {
                state: self,
                key,
                slot,
                prev_inspection_ready,
                resolved: false,
            };
            (
                epoch,
                // Move the frame out instead of cloning 2.76 MB while holding self.admission.
                rt.annotated_frame.take(),
                Some(tid),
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
                guard,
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
            Some(&reservation.slot),
        );
        let rec = match outcome {
            Ok(AdmissionOutcome::Admitted(rec)) => {
                reservation.commit();
                *rec
            }
            Ok(AdmissionOutcome::DuplicateTrack) => {
                reservation.commit();
                return Err(ManualTriggerError::AlreadyLogged);
            }
            Ok(AdmissionOutcome::PendingManual(_)) => {
                unreachable!("persist_direct_reserved never returns PendingManual")
            }
            Ok(AdmissionOutcome::StaleEpoch) => {
                reservation.stale();
                return Err(ManualTriggerError::StaleFrame(
                    "Shift rotated during manual inspection".to_string(),
                ));
            }
            Err(e) => {
                drop(reservation);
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
        let reservation = {
            let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
            if self.reset_in_progress.load(Ordering::Acquire) {
                anyhow::bail!("shift rotation in progress");
            }
            let cur_epoch = self.shift_epoch.load(Ordering::Acquire);
            if let Some(exp) = expected_shift_epoch
                && cur_epoch != exp
            {
                return Ok(None);
            }
            let allow_replay = self.effective_allow_replay_persistence();
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            if !rt.source_logging_eligible && !allow_replay {
                anyhow::bail!("Refusing persistence from non-production replay/simulation source");
            }
            if let Some(key) = track_session_key {
                let res_key = (cur_epoch, key.0, key.1);
                if rt.logged_tracks.contains(&key) || rt.inflight_manual.contains_key(&res_key) {
                    return Ok(None);
                }
                let slot = Arc::new(ManualInFlightSlot::new());
                let prev_inspection_ready = rt.current_frame.inspection_ready;
                rt.inflight_manual.insert(res_key, Arc::clone(&slot));
                Some(ManualReservationGuard {
                    state: self,
                    key: res_key,
                    slot,
                    prev_inspection_ready,
                    resolved: false,
                })
            } else {
                None
            }
        };
        // self.admission is released before snapshot/SQLite/CSV I/O.

        let slot_ref = reservation.as_ref().map(|g| &g.slot);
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
            slot_ref.map(|v| &**v),
        );
        match res {
            Ok(AdmissionOutcome::Admitted(rec)) => {
                if let Some(g) = reservation {
                    g.commit();
                }
                Ok(Some(*rec))
            }
            Ok(AdmissionOutcome::StaleEpoch) => {
                if let Some(g) = reservation {
                    g.stale();
                }
                Ok(None)
            }
            Ok(AdmissionOutcome::DuplicateTrack) => {
                if let Some(g) = reservation {
                    g.commit();
                }
                Ok(None)
            }
            Ok(AdmissionOutcome::PendingManual(_)) => {
                unreachable!("persist_direct_reserved never returns PendingManual")
            }
            Err(e) => {
                drop(reservation);
                Err(e)
            }
        }
    }

    fn build_crate_record_from_frozen(frozen: &FrozenExit, with_evidence: bool) -> CrateRecord {
        let ev = aavin_core::evaluate_crate_fields(
            &frozen.exit.variant_counts,
            Some(&frozen.exit.dominant_id),
            frozen.exit.verified_packets,
            frozen.exit.expected_packets,
            frozen.exit.is_compensated,
            &frozen.exit.regulation_note,
            false,
        );
        let snap_filename = format!("crate_{}.jpg", frozen.crate_id);
        let thumb_filename = format!("thumb_{}.jpg", frozen.crate_id);
        CrateRecord {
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
            snapshot_url: if with_evidence {
                format!("/snapshots/{snap_filename}")
            } else {
                String::new()
            },
            thumbnail_url: if with_evidence {
                format!("/snapshots/{thumb_filename}")
            } else {
                String::new()
            },
            db_row_id: None,
            id_ambiguous: None,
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
        let shift_id = self
            .runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .shift_id;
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

    /// Persist raw evidence before marking an exit logged. JPEG work stays off-thread.
    pub(crate) fn stage_frozen_exit(&self, frozen: &FrozenExit) -> Result<AdmissionOutcome> {
        let rec = Self::build_crate_record_from_frozen(frozen, frozen.fallback_frame.is_some());
        let _admit = self.admission.lock().unwrap_or_else(|e| e.into_inner());
        if self.reset_in_progress.load(Ordering::Acquire) {
            anyhow::bail!("shift rotation in progress");
        }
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
            if let Some(slot) = rt.inflight_manual.get(&(
                frozen.shift_epoch,
                frozen.session_id,
                frozen.exit.track_id,
            )) {
                return Ok(AdmissionOutcome::PendingManual(Arc::clone(slot)));
            }
        }

        let staged = StagedExit {
            shift_id: frozen.shift_id,
            observed: frozen.observed,
            record: rec.clone(),
            // O(1) Arc refcount clone; avoids copying 2.76 MB raw BGR pixels on the vision thread.
            frame: frozen.fallback_frame.clone(),
        };

        {
            let _cap = self.capacity_lock.lock().unwrap_or_else(|e| e.into_inner());
            let sq = self.staging.lock().unwrap_or_else(|e| e.into_inner());
            let staged_total = sq.items.len().saturating_add(sq.inflight_count);
            let reserved = self.replay_reserved.load(Ordering::Acquire);
            if self
                .outbox
                .depth()
                .saturating_add(staged_total)
                .saturating_add(reserved)
                >= OUTBOX_CAPACITY
            {
                self.journal_blocked.store(true, Ordering::Release);
                self.staging_backpressure_events
                    .fetch_add(1, Ordering::Relaxed);
                anyhow::bail!("inspection journal full");
            }
            if staged_total >= STAGING_CAPACITY {
                self.journal_blocked.store(true, Ordering::Release);
                self.staging_backpressure_events
                    .fetch_add(1, Ordering::Relaxed);
                anyhow::bail!("staging channel full");
            }
            // Admission is serialized. Never hold queue or capacity locks over fsync.
            drop(sq);
            drop(_cap);
            if self.admissions.depth() >= STAGING_CAPACITY {
                self.journal_blocked.store(true, Ordering::Release);
                anyhow::bail!("admission journal full");
            }
            if let Err(err) = self.admissions.persist(
                staged.shift_id,
                staged.observed,
                &staged.record,
                staged.frame.as_deref(),
            ) {
                self.journal_blocked.store(true, Ordering::Release);
                return Err(err);
            }
            let mut sq = self.staging.lock().unwrap_or_else(|e| e.into_inner());
            sq.items.push_back(StagingItem::Raw(staged));
            self.staging_pending.store(
                sq.items.len().saturating_add(sq.inflight_count),
                Ordering::Release,
            );
        }

        {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            Self::record_logged_track(&mut rt, track_session_key.0, track_session_key.1);
            self.committed_marks_seq.fetch_add(1, Ordering::AcqRel);
        }
        self.wake_persistence_worker();
        Ok(AdmissionOutcome::Admitted(Box::new(rec)))
    }

    fn write_unresolved_records_batch(&self, entries: &[UnresolvedFallbackEntry]) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        self.shutdown_admission_failed
            .store(true, Ordering::Release);
        self.journal_blocked.store(true, Ordering::Release);

        // Step 1: Write & fsync the independent emergency JSONL journal FIRST so
        // accepted exits reach durable storage immediately even when SQLite is locked.
        let jsonl = self.cfg.data_dir.join("unresolved_exits.jsonl");
        let jsonl_res: Result<()> = (|| {
            if let Ok(meta) = std::fs::symlink_metadata(&jsonl)
                && meta.file_type().is_symlink()
            {
                anyhow::bail!("refusing symlink fallback file {}", jsonl.display());
            }
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&jsonl)?;
            let mut writer = std::io::BufWriter::new(&file);
            for entry in entries {
                let line = serde_json::to_string(&serde_json::json!({
                    "crate_id": entry.crate_id,
                    "shift_id": entry.shift_id,
                    "observed": entry.observed.to_rfc3339(),
                    "reason": entry.reason,
                    "record": entry.record,
                }))?;
                writeln!(writer, "{line}")?;
            }
            writer.flush()?;
            file.sync_all()?;
            sync_dir_best_effort(&self.cfg.data_dir)?;
            Ok(())
        })();
        if let Err(ref e) = jsonl_res {
            eprintln!("[CRITICAL] Failed writing/syncing unresolved_exits.jsonl: {e:#}");
        }

        // Step 2: Best-effort batch insert into SQLite unresolved_exits only when SQL budget
        // allows (bounded by shutdown_ctrl's busy_handler to <= 250ms).
        let sql_budget = self.remaining_sql_shutdown_budget();
        let db_res =
            if !self.shutdown_ctrl.is_shutting_down() || sql_budget >= Duration::from_millis(25) {
                self.outbox
                    .record_unresolved_exits_batch(entries)
                    .map(|_| ())
            } else {
                Err(anyhow::anyhow!(
                    "skipped unresolved_exits SQLite write near stop deadline"
                ))
            };
        if let Err(ref e) = db_res {
            eprintln!("[CRITICAL] Failed writing unresolved_exits DB table: {e:#}");
        }

        let outcome = match (jsonl_res.is_ok(), db_res.is_ok()) {
            (true, true) => "stored for manual review in file and database",
            (true, false) => "stored for manual review in file only",
            (false, true) => "stored for manual review in database only",
            (false, false) => "NOT confirmed saved. Immediate manual accounting required",
        };
        for entry in entries {
            self.add_alert(
                format!("Unresolved exit {} {outcome}", entry.crate_id),
                "defect",
                Some(&entry.crate_id),
            );
        }

        jsonl_res.or(db_res)
    }

    fn write_unresolved_record(
        &self,
        crate_id: &str,
        shift_id: i64,
        observed: chrono::DateTime<Local>,
        rec: &CrateRecord,
        reason: &str,
    ) {
        let entry = UnresolvedFallbackEntry {
            crate_id: crate_id.to_string(),
            shift_id,
            observed,
            reason: reason.to_string(),
            record: rec.clone(),
        };
        if let Err(e) = self.write_unresolved_records_batch(&[entry]) {
            let mut err_slot = self
                .shutdown_flush_error
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if err_slot.is_none() {
                *err_slot = Some(format!("Emergency unresolved fallback write failed: {e:#}"));
            }
        }
    }

    pub fn record_unresolved_shutdown_exits_batch(
        &self,
        items: &[FrozenExit],
        reason: &str,
    ) -> Result<()> {
        let entries: Vec<UnresolvedFallbackEntry> = items
            .iter()
            .map(|frozen| UnresolvedFallbackEntry {
                crate_id: frozen.crate_id.clone(),
                shift_id: frozen.shift_id,
                observed: frozen.observed,
                reason: reason.to_string(),
                record: Self::build_crate_record_from_frozen(frozen, false),
            })
            .collect();
        self.write_unresolved_records_batch(&entries)
    }

    pub fn record_unresolved_shutdown_exit(&self, frozen: &FrozenExit, reason: &str) {
        let rec = Self::build_crate_record_from_frozen(frozen, false);
        self.write_unresolved_record(
            &frozen.crate_id,
            frozen.shift_id,
            frozen.observed,
            &rec,
            reason,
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
        manual_slot: Option<&ManualInFlightSlot>,
    ) -> Result<AdmissionOutcome> {
        let (result, should_reconcile) = {
            let _persist_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(exp) = expected_shift_epoch
                && self.shift_epoch.load(Ordering::Acquire) != exp
            {
                if let Some(slot) = manual_slot {
                    slot.resolve(ManualSlotOutcome::StaleEpoch);
                }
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

            if let Err(e) = self.write_evidence(&crate_id, snapshot_frame) {
                if let Some(slot) = manual_slot {
                    slot.resolve(ManualSlotOutcome::Failed);
                }
                return Err(e);
            }
            let result = self.commit_record(rec, now_dt, track_session_key);
            // A manual retry gets a new ID. Do not retain unreferenced photos if
            // the transaction failed. Automatic retries keep the same journal ID.
            if result.is_err() {
                for prefix in ["crate", "thumb"] {
                    let _ = std::fs::remove_file(
                        self.cfg
                            .snapshot_dir
                            .join(format!("{prefix}_{crate_id}.jpg")),
                    );
                }
            }
            match result {
                Ok(inspection) => {
                    let csv_ok = self.publish_committed(std::slice::from_ref(&inspection));
                    if let Some(slot) = manual_slot {
                        slot.resolve(ManualSlotOutcome::Committed);
                    }
                    (Ok(inspection.record), csv_ok)
                }
                Err(e) => {
                    if let Some(slot) = manual_slot {
                        slot.resolve(ManualSlotOutcome::Failed);
                    }
                    (Err(e), false)
                }
            }
        };
        if should_reconcile && let Err(e) = self.reconcile_shift_logs_if_needed() {
            eprintln!("[Shift CSV Reconcile Note]: {e}");
        }
        Ok(AdmissionOutcome::Admitted(Box::new(result?)))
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
        if self.worker_active.load(Ordering::Acquire) {
            let (tx, rx) = bounded(1);
            let wait_cap = if self.shutting_down.load(Ordering::Acquire) {
                self.remaining_sql_shutdown_budget()
                    .clamp(Duration::from_millis(25), Duration::from_millis(300))
            } else {
                Duration::from_secs(10)
            };
            if self
                .worker_cmd_tx
                .send_timeout(WorkerCmd::FlushStaging { reply: tx }, wait_cap)
                .is_ok()
                && let Ok(res) = rx.recv_timeout(wait_cap)
            {
                return res;
            }
            if self.shutting_down.load(Ordering::Acquire) {
                anyhow::bail!("persistence worker draining under shutdown");
            }
        }
        let _drain = self
            .drain_owner_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut encoder = SnapshotEncoder::new().ok();
        self.flush_staging_impl(&mut encoder, true)
    }

    fn compress_staged_exit_recoverable(
        staged: StagedExit,
        encoder: &mut Option<SnapshotEncoder>,
    ) -> std::result::Result<PendingOutboxEntry, Box<(StagedExit, anyhow::Error)>> {
        let Some(ref bgr) = staged.frame else {
            return Ok(PendingOutboxEntry {
                shift_id: staged.shift_id,
                observed: staged.observed,
                record: staged.record,
                frame: None,
            });
        };
        if encoder.is_none() {
            *encoder = SnapshotEncoder::new().ok();
        }
        let Some(enc) = encoder.as_mut() else {
            return Err(Box::new((
                staged,
                anyhow::anyhow!("JPEG compressor unavailable"),
            )));
        };
        match enc.encode(bgr) {
            Ok((snap_jpeg, thumb_jpeg)) => Ok(PendingOutboxEntry {
                shift_id: staged.shift_id,
                observed: staged.observed,
                record: staged.record,
                frame: Some(OutboxFrame::CompressedJpeg {
                    width: bgr.width,
                    height: bgr.height,
                    snap_jpeg,
                    thumb_jpeg,
                }),
            }),
            Err(e) => Err(Box::new((staged, e))),
        }
    }

    fn restore_staging_front(
        &self,
        front_compressed: Vec<PendingOutboxEntry>,
        tail_items: VecDeque<StagingItem>,
        inflight_release: usize,
    ) {
        let _cap = self.capacity_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut sq = self.staging.lock().unwrap_or_else(|e| e.into_inner());
        for item in tail_items.into_iter().rev() {
            sq.items.push_front(item);
        }
        for entry in front_compressed.into_iter().rev() {
            sq.items.push_front(StagingItem::Compressed(entry));
        }
        sq.inflight_count = sq.inflight_count.saturating_sub(inflight_release);
        self.staging_pending.store(
            sq.items.len().saturating_add(sq.inflight_count),
            Ordering::Release,
        );
    }

    fn flush_staging_impl(
        &self,
        encoder: &mut Option<SnapshotEncoder>,
        fail_if_outbox_full: bool,
    ) -> Result<usize> {
        self.flush_staging_impl_detailed(encoder, fail_if_outbox_full)
            .map_err(|e| e.into_anyhow())
    }

    fn flush_staging_impl_detailed(
        &self,
        encoder: &mut Option<SnapshotEncoder>,
        fail_if_outbox_full: bool,
    ) -> std::result::Result<usize, StagingFlushErr> {
        let mut taken: VecDeque<StagingItem> = {
            let _cap = self.capacity_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut sq = self.staging.lock().unwrap_or_else(|e| e.into_inner());
            if sq.items.is_empty() {
                return Ok(0);
            }
            let drained: VecDeque<StagingItem> = std::mem::take(&mut sq.items);
            sq.inflight_count = sq.inflight_count.saturating_add(drained.len());
            self.staging_pending.store(
                sq.items.len().saturating_add(sq.inflight_count),
                Ordering::Release,
            );
            drained
        };
        let total_taken = taken.len();
        let available = OUTBOX_CAPACITY.saturating_sub(self.outbox.depth());
        if available == 0 {
            self.restore_staging_front(Vec::new(), taken, total_taken);
            self.journal_blocked.store(true, Ordering::Release);
            self.staging_retries.fetch_add(1, Ordering::Relaxed);
            if fail_if_outbox_full {
                return Err(StagingFlushErr::Outbox(anyhow::anyhow!(
                    "inspection journal full"
                )));
            }
            return Ok(0);
        }

        let mut to_push: Vec<PendingOutboxEntry> = Vec::with_capacity(available.min(total_taken));
        let mut compress_err: Option<anyhow::Error> = None;

        while to_push.len() < available {
            let Some(item) = taken.pop_front() else {
                break;
            };
            match item {
                StagingItem::Compressed(entry) => to_push.push(entry),
                StagingItem::Raw(staged) => {
                    match Self::compress_staged_exit_recoverable(staged, encoder) {
                        Ok(entry) => to_push.push(entry),
                        Err(err_box) => {
                            let (raw_back, e) = *err_box;
                            taken.push_front(StagingItem::Raw(raw_back));
                            compress_err = Some(e);
                            break;
                        }
                    }
                }
            }
        }

        let mut pushed_total = 0usize;
        if !to_push.is_empty() {
            let push_len = to_push.len();
            let rem_len = taken.len();
            let mut remaining = taken;
            let mut accounting_done = false;
            let mut rem_holder = Some(&mut remaining);
            let push_res = self
                .outbox
                .push_entries_batch_with(&to_push, |apply_depth| {
                    let _cap = self.capacity_lock.lock().unwrap_or_else(|e| e.into_inner());
                    apply_depth();
                    let mut sq = self.staging.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(rem) = rem_holder.take() {
                        for item in rem.drain(..).rev() {
                            sq.items.push_front(item);
                        }
                    }
                    sq.inflight_count = sq.inflight_count.saturating_sub(push_len + rem_len);
                    self.staging_pending.store(
                        sq.items.len().saturating_add(sq.inflight_count),
                        Ordering::Release,
                    );
                    accounting_done = true;
                });
            match push_res {
                Ok(pushed) => {
                    let ids: Vec<_> = to_push.iter().map(|e| e.record.crate_id.as_str()).collect();
                    self.admissions
                        .acknowledge_batch(&ids)
                        .map_err(StagingFlushErr::Outbox)?;
                    pushed_total = pushed;
                    self.on_outbox_push_success();
                }
                Err(e) => {
                    if !accounting_done {
                        self.restore_staging_front(to_push, remaining, total_taken);
                    }
                    self.journal_blocked.store(true, Ordering::Release);
                    self.staging_retries.fetch_add(1, Ordering::Relaxed);
                    return Err(StagingFlushErr::Outbox(e));
                }
            }
        } else {
            self.restore_staging_front(Vec::new(), taken, total_taken);
        }

        if let Some(e) = compress_err {
            self.worker_failed.store(true, Ordering::Release);
            return Err(StagingFlushErr::Compress(e));
        }
        Ok(pushed_total)
    }

    fn flush_staging_for_shutdown(&self, encoder: &mut Option<SnapshotEncoder>) -> Result<()> {
        let mut last_err: Option<anyhow::Error> = None;
        while self.staging_depth() > 0 {
            if self.shutdown_ctrl.is_shutting_down()
                && self.remaining_sql_shutdown_budget().is_zero()
            {
                last_err = Some(anyhow::anyhow!(
                    "shutdown SQL budget exhausted before staging could reach pending_inspections.db"
                ));
                break;
            }
            match self.flush_staging_impl_detailed(encoder, true) {
                Ok(_) => {
                    last_err = None;
                }
                Err(StagingFlushErr::Outbox(e)) => {
                    if self.outbox.depth() >= OUTBOX_CAPACITY
                        && (!self.shutdown_ctrl.is_shutting_down()
                            || self.remaining_sql_shutdown_budget() >= Duration::from_millis(25))
                    {
                        match self.drain_batch_progress_direct(
                            PERSISTENCE_DRAIN_BATCH_SIZE,
                            Some(encoder),
                        ) {
                            Ok((c, q)) if c > 0 || q > 0 => continue,
                            Ok(_) => {}
                            Err(drain_err) => {
                                last_err = Some(drain_err);
                                break;
                            }
                        }
                    }
                    last_err = Some(e);
                    break;
                }
                Err(StagingFlushErr::Compress(e)) => {
                    // On compression error (not journal-full), preserve recoverable RawBgr fallback
                    // in pending_inspections.db if the outbox has capacity and SQL budget allows.
                    if self.outbox.depth() < OUTBOX_CAPACITY
                        && (!self.shutdown_ctrl.is_shutting_down()
                            || self.remaining_sql_shutdown_budget() >= Duration::from_millis(25))
                    {
                        let maybe_front = {
                            let _cap = self.capacity_lock.lock().unwrap_or_else(|e| e.into_inner());
                            let mut sq = self.staging.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(front) = sq.items.pop_front() {
                                sq.inflight_count = sq.inflight_count.saturating_add(1);
                                Some(front)
                            } else {
                                None
                            }
                        };
                        if let Some(front) = maybe_front {
                            let fallback_entry = match front {
                                StagingItem::Compressed(entry) => Ok(entry),
                                StagingItem::Raw(staged) => {
                                    let frame = match staged.frame {
                                        None => None,
                                        Some(arc_img) => {
                                            let img = (*arc_img).clone();
                                            let valid = img.width > 0
                                                && img.height > 0
                                                && img
                                                    .width
                                                    .checked_mul(img.height)
                                                    .and_then(|v| v.checked_mul(3))
                                                    == Some(img.data.len());
                                            if valid {
                                                Some(OutboxFrame::RawBgr(img))
                                            } else {
                                                None
                                            }
                                        }
                                    };
                                    Ok::<PendingOutboxEntry, anyhow::Error>(PendingOutboxEntry {
                                        shift_id: staged.shift_id,
                                        observed: staged.observed,
                                        record: staged.record,
                                        frame,
                                    })
                                }
                            };
                            if let Ok(entry) = fallback_entry {
                                let single = [entry];
                                let res =
                                    self.outbox.push_entries_batch_with(&single, |apply_depth| {
                                        let _cap = self
                                            .capacity_lock
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner());
                                        apply_depth();
                                        let mut sq =
                                            self.staging.lock().unwrap_or_else(|e| e.into_inner());
                                        sq.inflight_count = sq.inflight_count.saturating_sub(1);
                                        self.staging_pending.store(
                                            sq.items.len().saturating_add(sq.inflight_count),
                                            Ordering::Release,
                                        );
                                    });
                                match res {
                                    Ok(_) => {
                                        self.admissions.acknowledge_batch(&[single[0]
                                            .record
                                            .crate_id
                                            .as_str()])?;
                                        self.on_outbox_push_success();
                                        continue;
                                    }
                                    Err(push_err) => {
                                        self.restore_staging_front(
                                            single.into(),
                                            VecDeque::new(),
                                            1,
                                        );
                                        last_err = Some(push_err);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    last_err = Some(e);
                    break;
                }
            }
        }

        if let Some(err) = last_err {
            let remaining: Vec<StagingItem> = {
                let _cap = self.capacity_lock.lock().unwrap_or_else(|e| e.into_inner());
                let mut sq = self.staging.lock().unwrap_or_else(|e| e.into_inner());
                let rem: Vec<StagingItem> = sq.items.drain(..).collect();
                sq.inflight_count = 0;
                self.staging_pending.store(0, Ordering::Release);
                rem
            };
            let msg = format!("{err:#}");
            let fallback_entries: Vec<UnresolvedFallbackEntry> = remaining
                .into_iter()
                .map(|item| {
                    let (shift_id, observed, mut rec) = match item {
                        StagingItem::Raw(s) => (s.shift_id, s.observed, s.record),
                        StagingItem::Compressed(c) => (c.shift_id, c.observed, c.record),
                    };
                    rec.snapshot_url.clear();
                    rec.thumbnail_url.clear();
                    UnresolvedFallbackEntry {
                        crate_id: rec.crate_id.clone(),
                        shift_id,
                        observed,
                        reason: msg.clone(),
                        record: rec,
                    }
                })
                .collect();
            let final_msg =
                if let Err(fb_err) = self.write_unresolved_records_batch(&fallback_entries) {
                    format!("{msg}; emergency fallback write also failed: {fb_err:#}")
                } else {
                    msg
                };
            *self
                .shutdown_flush_error
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(final_msg);
            return Err(err);
        }
        Ok(())
    }

    pub fn final_shutdown_flush(&self) -> Result<()> {
        if let Some(err) = self
            .shutdown_flush_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            anyhow::bail!("Shutdown persistence drain failed: {err}");
        }
        if self.staging_depth() > 0 {
            let _drain = self
                .drain_owner_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut encoder = SnapshotEncoder::new().ok();
            self.flush_staging_for_shutdown(&mut encoder)?;
        }
        Ok(())
    }

    fn on_outbox_push_success(&self) {
        let depth = self.outbox.depth();
        if depth < OUTBOX_CAPACITY && self.staging_depth() < STAGING_CAPACITY {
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

    fn update_journal_flags_after_ack(&self) {
        let depth = self.outbox.depth();
        if depth < OUTBOX_WARN_THRESHOLD {
            self.journal_warn_sent.store(false, Ordering::Release);
        }
        if depth < OUTBOX_CAPACITY && self.staging_depth() < STAGING_CAPACITY {
            self.journal_blocked.store(false, Ordering::Release);
        }
    }

    pub fn drain_one(&self) -> Result<bool> {
        self.drain_batch(1).map(|n| n > 0)
    }

    pub fn drain_batch(&self, max_batch: usize) -> Result<usize> {
        if self.worker_active.load(Ordering::Acquire) {
            let (tx, rx) = bounded(1);
            let wait_cap = if self.shutting_down.load(Ordering::Acquire) {
                self.remaining_sql_shutdown_budget()
                    .clamp(Duration::from_millis(25), Duration::from_millis(300))
            } else {
                Duration::from_secs(10)
            };
            if self
                .worker_cmd_tx
                .send_timeout(
                    WorkerCmd::DrainBatch {
                        max_batch,
                        reply: tx,
                    },
                    wait_cap,
                )
                .is_ok()
                && let Ok(res) = rx.recv_timeout(wait_cap)
            {
                return res;
            }
            if self.shutting_down.load(Ordering::Acquire) {
                anyhow::bail!("persistence worker draining under shutdown");
            }
        }
        self.drain_batch_with_progress(max_batch).map(|(c, _)| c)
    }

    pub fn drain_batch_with_progress(&self, max_batch: usize) -> Result<(usize, usize)> {
        let _drain = self
            .drain_owner_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut encoder = SnapshotEncoder::new().ok();
        self.drain_batch_progress_direct(max_batch, Some(&mut encoder))
    }

    fn drain_batch_direct(
        &self,
        max_batch: usize,
        encoder: Option<&mut Option<SnapshotEncoder>>,
    ) -> Result<usize> {
        self.drain_batch_progress_direct(max_batch, encoder)
            .map(|(committed, _)| committed)
    }

    fn drain_batch_progress_direct(
        &self,
        max_batch: usize,
        encoder: Option<&mut Option<SnapshotEncoder>>,
    ) -> Result<(usize, usize)> {
        if max_batch == 0 {
            return Ok((0, 0));
        }
        let mut deferred_flush_err: Option<anyhow::Error> = None;
        if self.staging_depth() > 0 {
            let outbox_empty = self.outbox.depth() == 0;
            let flush_res = if let Some(enc) = encoder {
                self.flush_staging_impl(enc, outbox_empty)
            } else {
                let mut local_enc = SnapshotEncoder::new().ok();
                self.flush_staging_impl(&mut local_enc, outbox_empty)
            };
            if let Err(e) = flush_res {
                if outbox_empty {
                    return Err(e);
                }
                deferred_flush_err = Some(e);
            }
        }

        let (committed_count, quarantined_count, should_reconcile, batch_err) = {
            let _persist = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
            let fetch = self.outbox.next_valid_entries_budgeted(
                max_batch,
                aavin_store::DEFAULT_OUTBOX_BATCH_MAX_BYTES,
                aavin_store::MAX_CORRUPT_QUARANTINE_PER_BATCH,
            )?;
            let quarantined_count = fetch.quarantined_count;
            let items = fetch.entries;
            if items.is_empty() {
                if quarantined_count > 0 {
                    self.update_journal_flags_after_ack();
                } else if let Some(e) = deferred_flush_err {
                    return Err(e);
                }
                return Ok((0, quarantined_count));
            }

            let all_ids: Vec<String> = items
                .iter()
                .map(|item| item.record.crate_id.clone())
                .collect();
            let existing = self.db.get_crates_by_ids(&all_ids)?;
            let current_shift = self
                .runtime
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .shift_id;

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
                if !already_in_db {
                    let id = &item.record.crate_id;
                    let snap_path = self.cfg.snapshot_dir.join(format!("crate_{id}.jpg"));
                    let thumb_path = self.cfg.snapshot_dir.join(format!("thumb_{id}.jpg"));
                    if let Some(frame) = item.frame.take() {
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
                        snapshot_items.push(SnapshotBatchItem {
                            snap_path,
                            thumb_path,
                            payload,
                        });
                    } else if !item.record.snapshot_url.is_empty()
                        && (!snap_path.is_file() || !thumb_path.is_file())
                    {
                        shift_err = Some(anyhow::anyhow!(
                            "promised snapshot evidence missing for pending inspection {id}"
                        ));
                        break;
                    }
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
            let mut committed = Vec::with_capacity(to_process.len());
            let mut first_err: Option<anyhow::Error> = None;

            for item in to_process {
                let id = item.record.crate_id.clone();
                if existing.contains_key(&id) {
                    // A crash may leave a committed row whose journal acknowledgement was lost.
                    committed_ids.push(id);
                    continue;
                }
                match self.commit_record(item.record, item.observed, None) {
                    Ok(inspection) => {
                        committed.push(inspection);
                        committed_ids.push(id);
                    }
                    Err(e) => {
                        first_err = Some(e);
                        break;
                    }
                }
            }

            // Publish the committed prefix even when a later DB write failed.
            let csv_ok = !committed.is_empty() && self.publish_committed(&committed);
            if !committed_ids.is_empty() {
                self.outbox.acknowledge_batch(&committed_ids)?;
                self.update_journal_flags_after_ack();
            }

            (
                committed_ids.len(),
                quarantined_count,
                csv_ok,
                first_err.or(shift_err),
            )
        };

        if should_reconcile && let Err(e) = self.reconcile_shift_logs_if_needed() {
            eprintln!("[Shift CSV Reconcile Note]: {e}");
        }

        if let Some(e) = batch_err {
            return Err(e);
        }
        if committed_count == 0
            && quarantined_count == 0
            && let Some(e) = deferred_flush_err
        {
            return Err(e);
        }
        Ok((committed_count, quarantined_count))
    }

    fn handle_worker_cmd(&self, cmd: WorkerCmd, encoder: &mut Option<SnapshotEncoder>) {
        match cmd {
            WorkerCmd::Wake => {
                self.wake_queued.store(false, Ordering::Release);
            }
            WorkerCmd::FlushStaging { reply } => {
                let _ = reply.send(self.flush_staging_impl(encoder, true));
            }
            WorkerCmd::DrainBatch { max_batch, reply } => {
                let _ = reply.send(self.drain_batch_direct(max_batch, Some(encoder)));
            }
            WorkerCmd::DrainAll { reply } => {
                let _ = reply.send(self.drain_all_direct(encoder));
            }
        }
    }

    pub fn run_persistence_worker(&self) {
        let _drain_guard = self
            .drain_owner_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.worker_active.store(true, Ordering::Release);
        let _worker_active_guard = WorkerActiveGuard(self);

        let mut encoder = SnapshotEncoder::new().ok();
        let mut backoff_ms = 50u64;
        while !self.shutting_down.load(Ordering::Acquire) {
            while let Ok(cmd) = self.worker_cmd_rx.try_recv() {
                self.handle_worker_cmd(cmd, &mut encoder);
            }
            if self.shutting_down.load(Ordering::Acquire) {
                break;
            }

            let mut flush_err: Option<anyhow::Error> = None;
            if self.staging_depth() > 0
                && self.outbox.depth() < OUTBOX_CAPACITY
                && let Err(e) = self.flush_staging_impl(&mut encoder, false)
            {
                self.worker_failed.store(true, Ordering::Release);
                eprintln!("Staging flush to outbox failed, retrying in {backoff_ms}ms: {e:#}");
                flush_err = Some(e);
            }

            if self.outbox.depth() > 0 {
                match self.drain_batch_direct(PERSISTENCE_DRAIN_BATCH_SIZE, Some(&mut encoder)) {
                    Ok(_) => {
                        if flush_err.is_none() {
                            self.worker_failed.store(false, Ordering::Release);
                            backoff_ms = 50;
                        } else {
                            select! {
                                recv(self.worker_cmd_rx) -> msg => {
                                    if let Ok(cmd) = msg {
                                        self.handle_worker_cmd(cmd, &mut encoder);
                                    }
                                }
                                default(Duration::from_millis(backoff_ms)) => {}
                            }
                            backoff_ms = (backoff_ms * 2).min(1000);
                        }
                    }
                    Err(e) => {
                        self.worker_failed.store(true, Ordering::Release);
                        self.staging_retries.fetch_add(1, Ordering::Relaxed);
                        eprintln!("Pending inspection retained, retrying in {backoff_ms}ms: {e:#}");
                        select! {
                            recv(self.worker_cmd_rx) -> msg => {
                                if let Ok(cmd) = msg {
                                    self.handle_worker_cmd(cmd, &mut encoder);
                                }
                            }
                            default(Duration::from_millis(backoff_ms)) => {}
                        }
                        backoff_ms = (backoff_ms * 2).min(1000);
                    }
                }
                continue;
            }

            if flush_err.is_some() || self.staging_depth() > 0 {
                select! {
                    recv(self.worker_cmd_rx) -> msg => {
                        if let Ok(cmd) = msg {
                            self.handle_worker_cmd(cmd, &mut encoder);
                        }
                    }
                    default(Duration::from_millis(backoff_ms)) => {}
                }
                backoff_ms = (backoff_ms * 2).min(1000);
                continue;
            }

            if let Ok(cmd) = self.worker_cmd_rx.recv() {
                self.handle_worker_cmd(cmd, &mut encoder);
            }
        }

        while let Ok(cmd) = self.worker_cmd_rx.try_recv() {
            match cmd {
                WorkerCmd::Wake => {
                    self.wake_queued.store(false, Ordering::Release);
                }
                WorkerCmd::FlushStaging { reply } => {
                    let _ = reply.send(Err(anyhow::anyhow!("shutting down")));
                }
                WorkerCmd::DrainBatch { reply, .. } => {
                    let _ = reply.send(Err(anyhow::anyhow!("shutting down")));
                }
                WorkerCmd::DrainAll { reply } => {
                    let _ = reply.send(Err(ResetShiftError::Busy(
                        "Server shutting down".to_string(),
                    )));
                }
            }
        }
        // Graceful shutdown: drain all remaining in-memory staged exits into pending_inspections.db
        // or surface failure and write explicit sync'd unresolved_exits.jsonl + SQLite fallback records.
        if let Err(e) = self.flush_staging_for_shutdown(&mut encoder) {
            eprintln!("[InspectionWriter Shutdown Flush Error]: {e:#}");
        }
    }

    fn commit_record(
        &self,
        rec: CrateRecord,
        now_dt: chrono::DateTime<Local>,
        track_session_key: Option<(u64, i64)>,
    ) -> Result<CommittedInspection> {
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

        if let Err(e) = self.db.persist_inspection_at(
            shift_id,
            &rec,
            &totals,
            &booth_next,
            alert.as_ref(),
            now_dt,
        ) {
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

        Ok(CommittedInspection {
            observed: now_dt.naive_local(),
            record: rec,
            alert,
        })
    }

    fn publish_committed(&self, committed: &[CommittedInspection]) -> bool {
        let rows = committed.iter().map(|item| (item.observed, &item.record));
        let result = append_crates_to_shift_logs(&self.cfg.logs_dir, rows);
        if let Err(e) = &result {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.audit_errors += 1;
            let shift_id = rt.shift_id;
            drop(rt);
            self.mark_csv_reconcile_shift(shift_id);
            eprintln!("[Shift CSV Log Note]: {e}");
        }
        // Notify clients only after the corresponding audit append was attempted.
        for item in committed {
            if let Ok(json) = serde_json::to_string(&item.record) {
                let _ = self.sse_tx.send(SseEvent::crate_event(json));
            }
            if let Some(alert) = &item.alert
                && let Ok(json) = serde_json::to_string(alert)
            {
                let _ = self.sse_tx.send(SseEvent::alert(json));
            }
        }
        result.is_ok()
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
        let is_active_status = matches!(frame.pipeline_status.as_str(), "LIVE" | "SIM" | "REPLAY");
        if is_active_status && age_ms > 5000.0 {
            frame.is_stalled = true;
        }
        frame.logging_eligible = rt.source_logging_eligible || allow_replay;
        frame.stream_subscribers = subs;
        frame.encode_fps = py_round(enc_fps, 1);
        frame.stream_fps = if subs > 0 { py_round(enc_fps, 1) } else { 0.0 };
        let journal_paused = total_pending >= OUTBOX_CAPACITY || journal_blocked;
        let persistence_ok = rt.consecutive_db_failures < 3
            && !journal_blocked
            && !worker_failed
            && quarantined_cnt == 0
            && unresolved_cnt == 0;
        let infer_ok =
            self.cfg.no_infer || matches!(rt.inference_provider.as_str(), "TensorRtFp16" | "Cuda");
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
            py_round(
                (rt.passed_crates as f64 / rt.total_crates as f64) * 100.0,
                1,
            )
        } else {
            100.0
        };
        ProductionStats {
            shift_id: rt.shift_id,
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
            gpu_stale: gpu.stale(),
            gpu_age_ms: gpu.age_ms(),
            gpu_last_probe_ok: gpu.last_probe_ok,
            gpu_vram_mb: gpu.used_mb,
            gpu_total_mb: gpu.total_mb,
            gpu_name: gpu.name,
            camera_index: serde_json::Value::String(mask_rtsp_url(&rt.camera_index)),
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
            serde_json::to_value(self.outbox.list_quarantined_summary(25).unwrap_or_default())
                .unwrap_or_else(|_| serde_json::json!([]))
        })
    }

    fn build_health_payload_with_quarantine<F>(
        &self,
        list_quarantined: F,
    ) -> (bool, serde_json::Value)
    where
        F: FnOnce() -> serde_json::Value,
    {
        let gpu = self.gpu.cached_sample();
        let subs = self.jpeg_hub.subscriber_count();
        let enc_fps = py_round(self.jpeg_hub.encode_fps(), 1);
        let ((p50_ms, p95_ms), stages) = self.timings.snapshot_with_inference();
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
                || matches!(rt.inference_provider.as_str(), "TensorRtFp16" | "Cuda");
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
                "has_persist_error": rt.last_persist_error.is_some(),
                "has_pipeline_error": pipe_err.is_some(),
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
                "active_source": mask_rtsp_url(&rt.active_source_label),
                "app_version": APP_VERSION,
            });
            payload["gpu_age_ms"] = gpu.age_ms().into();
            payload["gpu_last_probe_ok"] = gpu.last_probe_ok.into();
            payload["gpu_stale"] = gpu.stale().into();
            payload["pending_inspections"] = total_pending.into();
            payload["staging_queue_depth"] = staging_depth.into();
            payload["staging_capacity"] = STAGING_CAPACITY.into();
            payload["staging_backpressure_events"] = self.staging_backpressure_events().into();
            payload["staging_retries"] = self.staging_retries().into();
            payload["journal_capacity"] = OUTBOX_CAPACITY.into();
            payload["journal_warning"] = (total_pending >= OUTBOX_WARN_THRESHOLD).into();
            payload["journal_paused"] =
                (total_pending >= OUTBOX_CAPACITY || journal_blocked).into();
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
            Self::sanitize_quarantine_summary_json(list_quarantined())
        } else {
            serde_json::json!([])
        };
        (healthy, payload)
    }

    fn sanitize_quarantine_summary_json(val: serde_json::Value) -> serde_json::Value {
        match val {
            serde_json::Value::Array(items) => serde_json::Value::Array(
                items
                    .into_iter()
                    .take(25)
                    .filter_map(|item| {
                        let obj = item.as_object()?;
                        let mut clean = serde_json::Map::new();
                        if let Some(id) = obj.get("id") {
                            clean.insert("id".to_string(), id.clone());
                        }
                        if let Some(cid) = obj.get("crate_id") {
                            clean.insert("crate_id".to_string(), cid.clone());
                        }
                        if let Some(qat) = obj.get("quarantined_at") {
                            clean.insert("quarantined_at".to_string(), qat.clone());
                        }
                        if let Some(age) = obj.get("age_seconds") {
                            clean.insert("age_seconds".to_string(), age.clone());
                        }
                        Some(serde_json::Value::Object(clean))
                    })
                    .collect(),
            ),
            _ => serde_json::json!([]),
        }
    }

    pub fn record_kiosk_heartbeat(
        &self,
        client_ip: String,
        user_agent: String,
        input: KioskHeartbeatInput,
    ) {
        let now = Instant::now();
        let now_iso = Local::now().to_rfc3339();
        let retain_for = Duration::from_secs(KIOSK_DISPLAY_RETAIN_SECS);
        let scope = classify_network_scope(&client_ip).to_string();

        let mut reg = self
            .kiosk_displays
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.entries
            .retain(|_, entry| now.duration_since(entry.last_seen_instant) <= retain_for);

        if !reg.entries.contains_key(&input.client_id)
            && reg.entries.len() >= KIOSK_DISPLAY_MAX_CLIENTS
            && let Some(oldest_key) = reg
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_seen_instant)
                .map(|(k, _)| k.clone())
        {
            reg.entries.remove(&oldest_key);
        }

        reg.entries.insert(
            input.client_id.clone(),
            KioskDisplayEntry {
                client_id: input.client_id,
                client_ip,
                network_scope: scope,
                page: input.page,
                visible: input.visible,
                focused: input.focused,
                fullscreen: input.fullscreen,
                live: input.live,
                camera_ok: input.camera_ok,
                kiosk_locked: input.kiosk_locked,
                user_agent,
                last_seen_instant: now,
                last_seen_iso: now_iso,
            },
        );
    }

    pub fn list_kiosk_displays(&self) -> Vec<KioskDisplayStatus> {
        let now = Instant::now();
        let retain_for = Duration::from_secs(KIOSK_DISPLAY_RETAIN_SECS);
        let mut reg = self
            .kiosk_displays
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.entries
            .retain(|_, entry| now.duration_since(entry.last_seen_instant) <= retain_for);

        let mut items: Vec<KioskDisplayStatus> = reg
            .entries
            .values()
            .map(|entry| {
                let age_ms = now
                    .duration_since(entry.last_seen_instant)
                    .as_millis()
                    .min(u64::MAX as u128) as u64;
                let online = age_ms <= KIOSK_DISPLAY_ONLINE_TTL_MS;
                let active =
                    online && entry.visible && entry.live && entry.camera_ok && !entry.kiosk_locked;
                KioskDisplayStatus {
                    client_id: entry.client_id.clone(),
                    client_ip: entry.client_ip.clone(),
                    network_scope: entry.network_scope.clone(),
                    page: entry.page.clone(),
                    visible: entry.visible,
                    focused: entry.focused,
                    fullscreen: entry.fullscreen,
                    live: entry.live,
                    camera_ok: entry.camera_ok,
                    kiosk_locked: entry.kiosk_locked,
                    user_agent: entry.user_agent.clone(),
                    last_seen: entry.last_seen_iso.clone(),
                    last_seen_age_ms: age_ms,
                    online,
                    active,
                }
            })
            .collect();

        fn scope_rank(scope: &str) -> u8 {
            match scope {
                "lan" => 0,
                "loopback" => 1,
                "tailscale" => 2,
                _ => 3,
            }
        }

        items.sort_by(|a, b| {
            scope_rank(&a.network_scope)
                .cmp(&scope_rank(&b.network_scope))
                .then_with(|| b.active.cmp(&a.active))
                .then_with(|| b.online.cmp(&a.online))
                .then_with(|| a.last_seen_age_ms.cmp(&b.last_seen_age_ms))
        });
        items
    }

    pub fn build_diagnostics_payload(&self) -> DiagnosticsData {
        let gpu = self.gpu.sample(true);
        let subs = self.jpeg_hub.subscriber_count();
        let stages = self.timings.snapshot();
        let pipe_err = self
            .pipeline_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_deref()
            .map(mask_rtsp_url);
        let kiosk_displays = self.list_kiosk_displays();
        let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        DiagnosticsData {
            gstreamer_caps: check_gstreamer_capabilities(),
            gstreamer_logs: get_gst_diagnostics(),
            gpu_stale: gpu.stale(),
            gpu_age_ms: gpu.age_ms(),
            gpu_last_probe_ok: gpu.last_probe_ok,
            gpu_vram_mb: gpu.used_mb,
            gpu_total_mb: gpu.total_mb,
            gpu_name: gpu.name,
            model_mode: rt.model_mode.clone(),
            camera_source: serde_json::Value::String(mask_rtsp_url(&rt.camera_index)),
            active_source_label: mask_rtsp_url(&rt.active_source_label),
            pipeline_status: rt.current_frame.pipeline_status.clone(),
            decode_mode: rt.current_frame.decode_mode.clone(),
            stream_subscribers: subs,
            app_version: APP_VERSION.to_string(),
            kiosk_displays,
            kiosk_control_configured: self.cfg.kiosk_control.is_some(),
            kiosk_target_host: self.cfg.kiosk_control.as_ref().map(|c| c.host.clone()),
            stage_timings_ms: Some(stages),
            db_last_write_ms: Some(self.db.last_write_ms()),
            last_persist_error: rt.last_persist_error.as_deref().map(mask_rtsp_url),
            pipeline_error: pipe_err,
        }
    }

    /// Render server telemetry in Prometheus text exposition format (`0.0.4`).
    pub fn render_prometheus_metrics(&self) -> String {
        use std::fmt::Write as _;

        fn escape_label_value(raw: &str) -> String {
            let mut out = String::with_capacity(raw.len());
            for ch in raw.chars() {
                match ch {
                    '\\' => out.push_str("\\\\"),
                    '"' => out.push_str("\\\""),
                    '\n' => out.push_str("\\n"),
                    _ => out.push(ch),
                }
            }
            out
        }

        let gpu = self.gpu.cached_sample();
        let gpu_label = escape_label_value(&gpu.name);
        let timings = self.timings.prometheus_snapshot();
        let mjpeg = self.jpeg_hub.metrics();
        let encode_fps = self.jpeg_hub.encode_fps();
        let mjpeg_subs = self.jpeg_hub.subscriber_count();
        let sse_subs = self.sse_tx.receiver_count();
        let processed_frames = self.processed_frames.load(Ordering::Relaxed);
        let outbox_pending = self.outbox.depth();
        let staging_pending = self.staging_depth();
        let outbox_quarantined = self.outbox.quarantined_count();
        let outbox_unresolved = self.outbox.unresolved_count();
        let snapshot_queue = self.snapshot_writer.queue_depth();
        let snapshot_failures = self.snapshot_writer.failure_count();
        let alert_dropped = self.alert_dropped_count();
        let db_last_write_secs = self.db.last_write_ms().max(0.0) / 1000.0;

        let (
            capture_fps,
            inference_fps,
            dropped_frames,
            capture_errors,
            audit_errors,
            total_crates,
            passed_crates,
            defect_crates,
        ) = {
            let rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            (
                rt.current_frame.capture_fps,
                rt.current_frame.inference_fps,
                rt.skipped_live_frames,
                rt.capture_errors,
                rt.audit_errors,
                rt.total_crates,
                rt.passed_crates,
                rt.defect_crates,
            )
        };

        let mut out = String::with_capacity(4096);

        let _ = writeln!(
            out,
            "# HELP aavin_admission_write_seconds_total Time spent on file and directory I/O for successful automatic admissions."
        );
        let _ = writeln!(out, "# TYPE aavin_admission_write_seconds_total counter");
        let _ = writeln!(
            out,
            "aavin_admission_write_seconds_total {:.9}",
            self.admission_write_time().as_secs_f64()
        );

        let _ = writeln!(
            out,
            "# HELP aavin_inference_duration_seconds Cumulative inference latency distribution in seconds."
        );
        let _ = writeln!(out, "# TYPE aavin_inference_duration_seconds histogram");
        for (le, count) in &timings.inference_buckets {
            let _ = writeln!(
                out,
                "aavin_inference_duration_seconds_bucket{{le=\"{le}\"}} {count}"
            );
        }
        let _ = writeln!(
            out,
            "aavin_inference_duration_seconds_bucket{{le=\"+Inf\"}} {}",
            timings.inference_count
        );
        let _ = writeln!(
            out,
            "aavin_inference_duration_seconds_sum {:.6}",
            timings.inference_sum_seconds
        );
        let _ = writeln!(
            out,
            "aavin_inference_duration_seconds_count {}",
            timings.inference_count
        );

        let _ = writeln!(
            out,
            "# HELP aavin_stage_latency_ms Rolling window stage latency percentiles in milliseconds."
        );
        let _ = writeln!(out, "# TYPE aavin_stage_latency_ms summary");
        for s in &timings.stages {
            let _ = writeln!(
                out,
                "aavin_stage_latency_ms{{stage=\"{}\",quantile=\"0.5\"}} {:.2}",
                s.stage, s.p50_ms
            );
            let _ = writeln!(
                out,
                "aavin_stage_latency_ms{{stage=\"{}\",quantile=\"0.95\"}} {:.2}",
                s.stage, s.p95_ms
            );
            let _ = writeln!(
                out,
                "aavin_stage_latency_ms{{stage=\"{}\",quantile=\"0.99\"}} {:.2}",
                s.stage, s.p99_ms
            );
            let _ = writeln!(
                out,
                "aavin_stage_latency_ms_count{{stage=\"{}\"}} {}",
                s.stage, s.count
            );
        }

        let _ = writeln!(
            out,
            "# HELP aavin_pipeline_capture_fps Current camera capture EMA frame rate."
        );
        let _ = writeln!(out, "# TYPE aavin_pipeline_capture_fps gauge");
        let _ = writeln!(out, "aavin_pipeline_capture_fps {capture_fps:.2}");

        let _ = writeln!(
            out,
            "# HELP aavin_pipeline_inference_fps Current inference pipeline EMA frame rate."
        );
        let _ = writeln!(out, "# TYPE aavin_pipeline_inference_fps gauge");
        let _ = writeln!(out, "aavin_pipeline_inference_fps {inference_fps:.2}");

        let _ = writeln!(
            out,
            "# HELP aavin_pipeline_processed_frames_total Total frames processed by the vision pipeline."
        );
        let _ = writeln!(out, "# TYPE aavin_pipeline_processed_frames_total counter");
        let _ = writeln!(
            out,
            "aavin_pipeline_processed_frames_total {processed_frames}"
        );

        let _ = writeln!(
            out,
            "# HELP aavin_pipeline_dropped_frames_total Total live frames skipped/dropped before processing."
        );
        let _ = writeln!(out, "# TYPE aavin_pipeline_dropped_frames_total counter");
        let _ = writeln!(out, "aavin_pipeline_dropped_frames_total {dropped_frames}");

        let _ = writeln!(
            out,
            "# HELP aavin_pipeline_capture_errors_total Total camera capture errors."
        );
        let _ = writeln!(out, "# TYPE aavin_pipeline_capture_errors_total counter");
        let _ = writeln!(out, "aavin_pipeline_capture_errors_total {capture_errors}");

        let _ = writeln!(
            out,
            "# HELP aavin_pipeline_audit_errors_total Total database/CSV audit persistence errors."
        );
        let _ = writeln!(out, "# TYPE aavin_pipeline_audit_errors_total counter");
        let _ = writeln!(out, "aavin_pipeline_audit_errors_total {audit_errors}");

        let _ = writeln!(
            out,
            "# HELP aavin_mjpeg_published_frames_total Total MJPEG frames published to subscribers."
        );
        let _ = writeln!(out, "# TYPE aavin_mjpeg_published_frames_total counter");
        let _ = writeln!(
            out,
            "aavin_mjpeg_published_frames_total {}",
            mjpeg.published_frames
        );

        let _ = writeln!(
            out,
            "# HELP aavin_mjpeg_encoded_frames_total Total frames compressed by TurboJPEG encoder."
        );
        let _ = writeln!(out, "# TYPE aavin_mjpeg_encoded_frames_total counter");
        let _ = writeln!(
            out,
            "aavin_mjpeg_encoded_frames_total {}",
            mjpeg.encoded_frames
        );

        let _ = writeln!(
            out,
            "# HELP aavin_mjpeg_dropped_mailbox_frames_total Total frames dropped in MJPEG drop-oldest mailbox."
        );
        let _ = writeln!(
            out,
            "# TYPE aavin_mjpeg_dropped_mailbox_frames_total counter"
        );
        let _ = writeln!(
            out,
            "aavin_mjpeg_dropped_mailbox_frames_total {}",
            mjpeg.dropped_mailbox_frames
        );

        let _ = writeln!(
            out,
            "# HELP aavin_mjpeg_superseded_drops_total Total MJPEG frames dropped due to superseded session or closed hub."
        );
        let _ = writeln!(out, "# TYPE aavin_mjpeg_superseded_drops_total counter");
        let _ = writeln!(
            out,
            "aavin_mjpeg_superseded_drops_total {}",
            mjpeg.superseded_drops
        );

        let _ = writeln!(
            out,
            "# HELP aavin_mjpeg_encode_errors_total Total TurboJPEG encode errors."
        );
        let _ = writeln!(out, "# TYPE aavin_mjpeg_encode_errors_total counter");
        let _ = writeln!(
            out,
            "aavin_mjpeg_encode_errors_total {}",
            mjpeg.encode_errors
        );

        let _ = writeln!(
            out,
            "# HELP aavin_mjpeg_encode_fps Current MJPEG encode EMA frame rate."
        );
        let _ = writeln!(out, "# TYPE aavin_mjpeg_encode_fps gauge");
        let _ = writeln!(out, "aavin_mjpeg_encode_fps {encode_fps:.2}");

        let _ = writeln!(
            out,
            "# HELP aavin_mjpeg_last_frame_bytes Size in bytes of the most recently published JPEG frame."
        );
        let _ = writeln!(out, "# TYPE aavin_mjpeg_last_frame_bytes gauge");
        let _ = writeln!(
            out,
            "aavin_mjpeg_last_frame_bytes {}",
            mjpeg.last_jpeg_bytes
        );

        let _ = writeln!(
            out,
            "# HELP aavin_mjpeg_encoded_bytes_total Cumulative published JPEG payload bytes."
        );
        let _ = writeln!(out, "# TYPE aavin_mjpeg_encoded_bytes_total counter");
        let _ = writeln!(
            out,
            "aavin_mjpeg_encoded_bytes_total {}",
            mjpeg.total_jpeg_bytes
        );

        let _ = writeln!(
            out,
            "# HELP aavin_mjpeg_last_encode_duration_seconds Duration in seconds of the latest JPEG encode."
        );
        let _ = writeln!(out, "# TYPE aavin_mjpeg_last_encode_duration_seconds gauge");
        let _ = writeln!(
            out,
            "aavin_mjpeg_last_encode_duration_seconds {:.6}",
            mjpeg.last_encode_us as f64 / 1_000_000.0
        );

        let _ = writeln!(
            out,
            "# HELP aavin_gpu_sample_stale One when the GPU sample is unavailable, older than 15 seconds or the probe failed.\n# TYPE aavin_gpu_sample_stale gauge\naavin_gpu_sample_stale {}",
            u8::from(gpu.stale())
        );
        let _ = writeln!(
            out,
            "# HELP aavin_gpu_last_probe_ok One when the latest NVML probe succeeded.\n# TYPE aavin_gpu_last_probe_ok gauge\naavin_gpu_last_probe_ok {}",
            u8::from(gpu.last_probe_ok)
        );
        if let Some(ms) = gpu.age_ms() {
            let _ = writeln!(
                out,
                "# HELP aavin_gpu_sample_age_seconds Seconds since the last successful GPU sample.\n# TYPE aavin_gpu_sample_age_seconds gauge\naavin_gpu_sample_age_seconds {}",
                ms as f64 / 1000.0
            );
        }
        if !gpu.stale() {
            let _ = writeln!(
                out,
                "# HELP aavin_gpu_memory_used_bytes NVML reported GPU memory currently in use in bytes."
            );
            let _ = writeln!(out, "# TYPE aavin_gpu_memory_used_bytes gauge");
            let _ = writeln!(
                out,
                "aavin_gpu_memory_used_bytes{{gpu=\"{gpu_label}\"}} {}",
                gpu.used_mb.max(0).saturating_mul(1024 * 1024)
            );

            let _ = writeln!(
                out,
                "# HELP aavin_gpu_memory_total_bytes NVML reported total GPU memory in bytes."
            );
            let _ = writeln!(out, "# TYPE aavin_gpu_memory_total_bytes gauge");
            let _ = writeln!(
                out,
                "aavin_gpu_memory_total_bytes{{gpu=\"{gpu_label}\"}} {}",
                gpu.total_mb.max(0).saturating_mul(1024 * 1024)
            );
        }

        let _ = writeln!(
            out,
            "# HELP aavin_outbox_pending_inspections Number of pending inspections in SQLite outbox."
        );
        let _ = writeln!(out, "# TYPE aavin_outbox_pending_inspections gauge");
        let _ = writeln!(out, "aavin_outbox_pending_inspections {outbox_pending}");

        let _ = writeln!(
            out,
            "# HELP aavin_staging_pending_inspections Number of exits staged in memory awaiting outbox flush."
        );
        let _ = writeln!(out, "# TYPE aavin_staging_pending_inspections gauge");
        let _ = writeln!(out, "aavin_staging_pending_inspections {staging_pending}");

        let _ = writeln!(
            out,
            "# HELP aavin_outbox_quarantined_total Number of unresolved quarantined rows in SQLite outbox."
        );
        let _ = writeln!(out, "# TYPE aavin_outbox_quarantined_total gauge");
        let _ = writeln!(out, "aavin_outbox_quarantined_total {outbox_quarantined}");

        let _ = writeln!(
            out,
            "# HELP aavin_outbox_unresolved_total Number of unresolved shutdown exits in SQLite outbox."
        );
        let _ = writeln!(out, "# TYPE aavin_outbox_unresolved_total gauge");
        let _ = writeln!(out, "aavin_outbox_unresolved_total {outbox_unresolved}");

        let _ = writeln!(
            out,
            "# HELP aavin_snapshot_queue_depth Current AsyncSnapshotWriter queue depth."
        );
        let _ = writeln!(out, "# TYPE aavin_snapshot_queue_depth gauge");
        let _ = writeln!(out, "aavin_snapshot_queue_depth {snapshot_queue}");

        let _ = writeln!(
            out,
            "# HELP aavin_snapshot_failures_total Total snapshot write failures."
        );
        let _ = writeln!(out, "# TYPE aavin_snapshot_failures_total counter");
        let _ = writeln!(out, "aavin_snapshot_failures_total {snapshot_failures}");

        let _ = writeln!(
            out,
            "# HELP aavin_alert_dropped_total Total operational alerts dropped due to full alert queue."
        );
        let _ = writeln!(out, "# TYPE aavin_alert_dropped_total counter");
        let _ = writeln!(out, "aavin_alert_dropped_total {alert_dropped}");

        let _ = writeln!(
            out,
            "# HELP aavin_db_last_write_seconds Latency in seconds of the latest SQLite commit."
        );
        let _ = writeln!(out, "# TYPE aavin_db_last_write_seconds gauge");
        let _ = writeln!(out, "aavin_db_last_write_seconds {db_last_write_secs:.6}");

        let _ = writeln!(
            out,
            "# HELP aavin_sse_subscribers Active SSE /api/v1/stream subscriber count."
        );
        let _ = writeln!(out, "# TYPE aavin_sse_subscribers gauge");
        let _ = writeln!(out, "aavin_sse_subscribers {sse_subs}");

        let _ = writeln!(
            out,
            "# HELP aavin_mjpeg_subscribers Active MJPEG /video_feed subscriber count."
        );
        let _ = writeln!(out, "# TYPE aavin_mjpeg_subscribers gauge");
        let _ = writeln!(out, "aavin_mjpeg_subscribers {mjpeg_subs}");

        let _ = writeln!(
            out,
            "# HELP aavin_shift_crates_total Total crates logged in the current active shift."
        );
        let _ = writeln!(out, "# TYPE aavin_shift_crates_total gauge");
        let _ = writeln!(out, "aavin_shift_crates_total {total_crates}");

        let _ = writeln!(
            out,
            "# HELP aavin_shift_passed_crates_total Passed crates logged in the current active shift."
        );
        let _ = writeln!(out, "# TYPE aavin_shift_passed_crates_total gauge");
        let _ = writeln!(out, "aavin_shift_passed_crates_total {passed_crates}");

        let _ = writeln!(
            out,
            "# HELP aavin_shift_defect_crates_total Defect crates logged in the current active shift."
        );
        let _ = writeln!(out, "# TYPE aavin_shift_defect_crates_total gauge");
        let _ = writeln!(out, "aavin_shift_defect_crates_total {defect_crates}");

        out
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
            let mut encoder = SnapshotEncoder::new().ok();
            let _ = self.flush_staging_impl(&mut encoder, false);
        }
        self.shutdown_alert_writer(Duration::from_millis(250));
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
    fn reconcile_helper_excludes_inspection_commit_and_csv_append() {
        let (state, dir) = test_state("persist_exclusion");
        state.mark_csv_reconcile_needed();

        state
            .reconcile_shift_logs_if_needed_with(|| {
                assert!(matches!(
                    state.persist_lock.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                ));
                Ok(0)
            })
            .unwrap();
        assert!(!state.is_csv_reconcile_needed());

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
