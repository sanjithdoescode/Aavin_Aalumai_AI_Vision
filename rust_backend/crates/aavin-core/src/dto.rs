use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameStatus {
    pub has_crate: bool,
    pub conveyor_state: String,
    pub conveyor_speed_px: f64,
    pub crates_in_view: usize,
    pub raw_optical_packets: i64,
    pub temporal_smoothed_packets: i64,
    pub verified_packets: i64,
    pub total_packets: i64,
    pub total_liters: f64,
    pub total_value_rs: f64,
    pub is_compensated: bool,
    pub compensation_type: String,
    pub regulation_note: String,
    pub regulation_confidence: f64,
    pub overlap_note: String,
    pub dominant_sku: String,
    pub dominant_name: String,
    pub dominant_id: String,
    pub expected_packets: i64,
    pub verdict: String,
    pub verdict_level: String,
    pub breakdown: BTreeMap<String, i64>,
    pub fps: f64,
    pub latency_ms: f64,
    pub is_stalled: bool,
    pub capture_fps: f64,
    pub inference_fps: f64,
    pub encode_fps: f64,
    pub stream_fps: f64,
    pub frame_age_ms: f64,
    pub pipeline_status: String,
    pub decode_mode: String,
    pub stream_subscribers: usize,
    pub active_is_passed_locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_track_id: Option<i64>,
    #[serde(default)]
    pub active_is_logged: bool,
    #[serde(default)]
    pub inspection_ready: bool,
    #[serde(default)]
    pub logging_eligible: bool,
}

impl Default for FrameStatus {
    fn default() -> Self {
        Self {
            has_crate: false,
            conveyor_state: "UNKNOWN".to_string(),
            conveyor_speed_px: 0.0,
            crates_in_view: 0,
            raw_optical_packets: 0,
            temporal_smoothed_packets: 0,
            verified_packets: 0,
            total_packets: 0,
            total_liters: 0.0,
            total_value_rs: 0.0,
            is_compensated: false,
            compensation_type: "DIRECT".to_string(),
            regulation_note: "Waiting for crate...".to_string(),
            regulation_confidence: 1.0,
            overlap_note: String::new(),
            dominant_sku: "None".to_string(),
            dominant_name: "No Crate".to_string(),
            dominant_id: "none".to_string(),
            expected_packets: 24,
            verdict: "WAITING".to_string(),
            verdict_level: "normal".to_string(),
            breakdown: BTreeMap::new(),
            fps: 0.0,
            latency_ms: 0.0,
            is_stalled: false,
            capture_fps: 0.0,
            inference_fps: 0.0,
            encode_fps: 0.0,
            stream_fps: 0.0,
            frame_age_ms: 0.0,
            pipeline_status: "starting".to_string(),
            decode_mode: "initializing".to_string(),
            stream_subscribers: 0,
            active_is_passed_locked: false,
            active_track_id: None,
            active_is_logged: false,
            inspection_ready: false,
            logging_eligible: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShiftInfo {
    pub key: String,
    pub folder: String,
    pub label: String,
    pub window: String,
    pub shift_date: String,
    pub month: String,
    pub week: String,
    pub day: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FolderMetrics {
    pub crate_count: usize,
    pub passed_count: usize,
    pub defect_count: usize,
    pub total_packets: i64,
    pub total_liters: f64,
    pub total_value_rs: f64,
    #[serde(default)]
    pub unrecognized_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShiftFolderNode {
    pub id: String,
    pub key: String,
    pub label: String,
    pub window: String,
    pub is_current: bool,
    pub path: String,
    #[serde(flatten)]
    pub metrics: FolderMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DayFolderNode {
    pub id: String,
    pub label: String,
    pub shifts: Vec<ShiftFolderNode>,
    #[serde(flatten)]
    pub metrics: FolderMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeekFolderNode {
    pub id: String,
    pub label: String,
    pub days: Vec<DayFolderNode>,
    #[serde(flatten)]
    pub metrics: FolderMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonthFolderNode {
    pub id: String,
    pub label: String,
    pub weeks: Vec<WeekFolderNode>,
    #[serde(flatten)]
    pub metrics: FolderMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogsHierarchy {
    pub current_shift: ShiftInfo,
    pub months: Vec<MonthFolderNode>,
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub degraded: bool,
    #[serde(default)]
    pub error_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconcile_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductionStats {
    #[serde(default)]
    pub shift_id: i64,
    pub shift_start: String,
    pub server_time: String,
    pub current_shift: ShiftInfo,
    pub total_crates: i64,
    pub passed_crates: i64,
    pub defect_crates: i64,
    pub pass_rate_pct: f64,
    pub total_packets: i64,
    pub total_liters: f64,
    pub total_value_rs: f64,
    pub crate_variant_counts: BTreeMap<String, i64>,
    pub variant_counts: BTreeMap<String, i64>,
    pub current_frame: FrameStatus,
    pub model_mode: String,
    #[serde(default)]
    pub gpu_stale: bool,
    #[serde(default)]
    pub gpu_age_ms: Option<u64>,
    #[serde(default)]
    pub gpu_last_probe_ok: bool,
    pub gpu_vram_mb: i64,
    pub gpu_total_mb: i64,
    pub gpu_name: String,
    pub camera_index: serde_json::Value,
    pub confidence_threshold: f64,
    pub auto_log_enabled: bool,
    #[serde(default)]
    pub strict_counting: bool,
    pub error_correction_enabled: bool,
    #[serde(default)]
    pub effective_error_correction: bool,
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub counting_active: bool,
    #[serde(default)]
    pub persistence_ok: bool,
    #[serde(default)]
    pub journal_blocked: bool,
    #[serde(default)]
    pub journal_paused: bool,
    #[serde(default)]
    pub pending_inspections: usize,
    #[serde(default)]
    pub quarantined_outbox_count: usize,
    #[serde(default)]
    pub unresolved_exits: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_frame_id: Option<u64>,
    #[serde(default)]
    pub source_generation: u64,
    #[serde(default)]
    pub source_state: String,
    #[serde(default)]
    pub inference_ready: bool,
    #[serde(default)]
    pub settings_revision: u64,
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrateRecord {
    pub crate_id: String,
    pub timestamp: String,
    pub dominant_name: String,
    pub dominant_id: String,
    pub raw_optical_packets: i64,
    pub verified_packets: i64,
    pub total_packets: i64,
    pub is_compensated: bool,
    pub overlap_note: String,
    pub expected_packets: i64,
    pub total_liters: f64,
    pub total_value_rs: f64,
    pub verdict: String,
    pub verdict_level: String,
    pub breakdown: BTreeMap<String, i64>,
    pub snapshot_url: String,
    pub thumbnail_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_row_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_ambiguous: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertRecord {
    pub timestamp: String,
    pub message: String,
    pub level: String,
    pub crate_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoothState {
    pub booth_id: String,
    pub name: String,
    pub vehicle_no: String,
    pub requirements: BTreeMap<String, i64>,
    pub loaded: BTreeMap<String, i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraOption {
    pub id: String,
    pub name: String,
    pub active: bool,
    #[serde(rename = "type")]
    pub source_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub online: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KioskDisplayStatus {
    pub client_id: String,
    pub client_ip: String,
    pub network_scope: String,
    pub page: String,
    pub visible: bool,
    pub focused: bool,
    pub fullscreen: bool,
    pub live: bool,
    pub camera_ok: bool,
    pub kiosk_locked: bool,
    pub user_agent: String,
    pub last_seen: String,
    pub last_seen_age_ms: u64,
    pub online: bool,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KioskProbeResult {
    pub configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_host: Option<String>,
    pub host_reachable: bool,
    pub ssh_ok: bool,
    pub chromium_running: bool,
    pub tab_count: usize,
    pub display_open: bool,
    pub server_reachable_from_kiosk: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KioskRestartResult {
    pub success: bool,
    pub configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_host: Option<String>,
    pub host_reachable: bool,
    pub chromium_running: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsData {
    pub gstreamer_caps: BTreeMap<String, bool>,
    pub gstreamer_logs: Vec<String>,
    #[serde(default)]
    pub gpu_stale: bool,
    #[serde(default)]
    pub gpu_age_ms: Option<u64>,
    #[serde(default)]
    pub gpu_last_probe_ok: bool,
    pub gpu_vram_mb: i64,
    pub gpu_total_mb: i64,
    pub gpu_name: String,
    pub model_mode: String,
    pub camera_source: serde_json::Value,
    pub active_source_label: String,
    pub pipeline_status: String,
    pub decode_mode: String,
    pub stream_subscribers: usize,
    pub app_version: String,
    #[serde(default)]
    pub kiosk_displays: Vec<KioskDisplayStatus>,
    #[serde(default)]
    pub kiosk_control_configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kiosk_target_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage_timings_ms: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub db_last_write_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_persist_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipeline_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveShiftState {
    pub shift_id: i64,
    pub started_at: String,
    pub total_crates: i64,
    pub passed_crates: i64,
    pub defect_crates: i64,
    pub total_packets: i64,
    pub total_liters: f64,
    pub total_value_rs: f64,
    pub crate_variant_counts: BTreeMap<String, i64>,
    pub variant_counts: BTreeMap<String, i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShiftTotalsUpdate {
    pub total_crates: i64,
    pub passed_crates: i64,
    pub defect_crates: i64,
    pub total_packets: i64,
    pub total_liters: f64,
    pub total_value_rs: f64,
    pub crate_variant_counts: BTreeMap<String, i64>,
    pub variant_counts: BTreeMap<String, i64>,
}
