export interface FrameStatus {
  has_crate: boolean;
  conveyor_state: string;
  conveyor_speed_px: number;
  crates_in_view: number;
  raw_optical_packets: number;
  temporal_smoothed_packets: number;
  verified_packets: number;
  total_packets: number;
  total_liters: number;
  total_value_rs: number;
  is_compensated: boolean;
  compensation_type: string;
  regulation_note: string;
  regulation_confidence: number;
  overlap_note: string;
  dominant_sku: string;
  dominant_name: string;
  dominant_id: string;
  expected_packets: number;
  verdict: string;
  verdict_level: 'pass' | 'warn' | 'defect' | 'normal';
  breakdown: Record<string, number>;
  fps: number;
  latency_ms: number;
  is_stalled: boolean;
  capture_fps: number;
  inference_fps: number;
  encode_fps: number;
  stream_fps: number;
  frame_age_ms: number;
  pipeline_status: string;
  decode_mode: string;
  stream_subscribers: number;
  active_is_passed_locked?: boolean;
  active_is_logged?: boolean;
  inspection_ready?: boolean;
  logging_eligible?: boolean;
}

export interface ShiftInfo {
  key: string;
  folder: string;
  label: string;
  window: string;
  shift_date: string;
  month: string;
  week: string;
  day: string;
}

export interface FolderMetrics {
  crate_count: number;
  passed_count: number;
  defect_count: number;
  total_packets: number;
  total_liters: number;
  total_value_rs: number;
}

export interface ShiftFolderNode extends FolderMetrics {
  id: string;
  key: string;
  label: string;
  window: string;
  is_current: boolean;
  path: string;
}

export interface DayFolderNode extends FolderMetrics {
  id: string;
  label: string;
  shifts: ShiftFolderNode[];
}

export interface WeekFolderNode extends FolderMetrics {
  id: string;
  label: string;
  days: DayFolderNode[];
}

export interface MonthFolderNode extends FolderMetrics {
  id: string;
  label: string;
  weeks: WeekFolderNode[];
}

export interface LogsHierarchy {
  current_shift: ShiftInfo;
  months: MonthFolderNode[];
  partial?: boolean;
  degraded?: boolean;
  error_count?: number;
  errors?: string[];
  reconcile_error?: string | null;
}

export interface ProductionStats {
  shift_id?: number;
  shift_start: string;
  server_time: string;
  current_shift?: ShiftInfo;
  total_crates: number;
  passed_crates: number;
  defect_crates: number;
  pass_rate_pct: number;
  total_packets: number;
  total_liters: number;
  total_value_rs: number;
  crate_variant_counts: Record<string, number>;
  variant_counts: Record<string, number>;
  current_frame: FrameStatus;
  model_mode: string;
  gpu_stale?: boolean;
  gpu_age_ms?: number | null;
  gpu_last_probe_ok?: boolean;
  gpu_vram_mb: number;
  gpu_total_mb: number;
  gpu_name: string;
  camera_index: string | number;
  confidence_threshold: number;
  auto_log_enabled: boolean;
  strict_counting?: boolean;
  error_correction_enabled?: boolean;
  effective_error_correction?: boolean;
  ready?: boolean;
  counting_active?: boolean;
  persistence_ok?: boolean;
  journal_blocked?: boolean;
  journal_paused?: boolean;
  pending_inspections?: number;
  quarantined_outbox_count?: number;
  unresolved_exits?: number;
  source_frame_id?: number | null;
  source_generation?: number;
  source_state?: string;
  inference_ready?: boolean;
  settings_revision?: number;
  app_version: string;
}

export interface CrateRecord {
  id_ambiguous?: boolean;
  db_row_id?: number;
  count_provenance?: 'legacy_csv' | 'shift_index';
  crate_id: string;
  timestamp: string;
  dominant_name: string;
  dominant_id: string;
  total_packets: number;
  raw_optical_packets: number | null;
  verified_packets: number;
  expected_packets: number;
  total_liters: number;
  total_value_rs: number;
  verdict: string;
  verdict_level: string;
  breakdown: Record<string, number>;
  snapshot_url: string;
  thumbnail_url?: string;
  is_compensated?: boolean | null;
  overlap_note?: string;
}

export interface AlertItem {
  id?: string;
  timestamp: string;
  message: string;
  level: string;
  crate_id: string | null;
}

export interface CameraOption {
  id: string;
  name: string;
  active: boolean;
  type: string;
  online?: boolean;
}

export interface KioskDisplayStatus {
  client_id: string;
  client_ip: string;
  network_scope: 'lan' | 'tailscale' | 'loopback' | 'other' | string;
  page: string;
  visible: boolean;
  focused: boolean;
  fullscreen: boolean;
  live: boolean;
  camera_ok: boolean;
  kiosk_locked: boolean;
  user_agent: string;
  last_seen: string;
  last_seen_age_ms: number;
  online: boolean;
  active: boolean;
}

export interface KioskProbeResult {
  configured: boolean;
  target_host?: string;
  host_reachable: boolean;
  ssh_ok: boolean;
  chromium_running: boolean;
  tab_count: number;
  display_open: boolean;
  server_reachable_from_kiosk: boolean;
  message: string;
}

export interface KioskRestartResult {
  success: boolean;
  configured: boolean;
  target_host?: string;
  host_reachable: boolean;
  chromium_running: boolean;
  message: string;
}

export interface DiagnosticsData {
  gstreamer_caps: Record<string, boolean>;
  gstreamer_logs: string[];
  gpu_stale?: boolean;
  gpu_age_ms?: number | null;
  gpu_last_probe_ok?: boolean;
  gpu_vram_mb: number;
  gpu_total_mb: number;
  gpu_name: string;
  model_mode: string;
  camera_source: string | number;
  active_source_label: string;
  pipeline_status: string;
  decode_mode: string;
  stream_subscribers: number;
  app_version: string;
  kiosk_displays?: KioskDisplayStatus[];
  kiosk_control_configured?: boolean;
  kiosk_target_host?: string;
}
