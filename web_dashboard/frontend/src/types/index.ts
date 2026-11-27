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
}

export interface ProductionStats {
  shift_start: string;
  server_time: string;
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
  gpu_vram_mb: number;
  gpu_total_mb: number;
  gpu_name: string;
  camera_index: string | number;
  confidence_threshold: number;
  auto_log_enabled: boolean;
  app_version: string;
}

export interface CrateRecord {
  crate_id: string;
  timestamp: string;
  dominant_name: string;
  dominant_id: string;
  total_packets: number;
  raw_optical_packets: number;
  verified_packets: number;
  expected_packets: number;
  total_liters: number;
  total_value_rs: number;
  verdict: string;
  verdict_level: string;
  breakdown: Record<string, number>;
  snapshot_url: string;
  thumbnail_url?: string;
  is_compensated?: boolean;
  overlap_note?: string;
}

export interface AlertItem {
  id: string;
  timestamp: string;
  message: string;
  level: string;
  crate_id: string;
}

export interface BoothData {
  booth_id: string;
  name: string;
  vehicle_no: string;
  requirements: Record<string, number>;
  loaded: Record<string, number>;
}

export interface CameraOption {
  id: string;
  name: string;
  active: boolean;
  type: string;
  online?: boolean;
}

export interface DiagnosticsData {
  gstreamer_caps: Record<string, boolean>;
  gstreamer_logs: string[];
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
}
