use std::env;
use std::path::{Path, PathBuf};

pub const MAX_UPLOAD_BYTES: usize = 512 * 1024 * 1024; // 512 MiB

/// Return true when `host` resolves syntactically to a loopback interface.
pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    let unwrapped = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    unwrapped.eq_ignore_ascii_case("localhost")
        || unwrapped
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Consistent case-insensitive truthy parser aligned across Rust and Python env flags.
pub fn parse_bool_env(raw: &str) -> bool {
    aavin_core::parse_env_bool(raw) == Some(true)
}

/// Return true when `source_id` names a real production line camera (RTSP CCTV or USB/V4L2 webcam).
pub fn source_is_production_eligible(source_id: &str) -> bool {
    let lower = source_id.trim().to_ascii_lowercase();
    if lower.is_empty()
        || matches!(lower.as_str(), "-1" | "sim" | "simulation")
        || lower.starts_with("file:")
    {
        return false;
    }
    matches!(lower.as_str(), "cctv" | "rtsp" | "network" | "hipc")
        || lower.starts_with("rtsp://")
        || lower.parse::<u32>().is_ok()
}

/// Return true only when `data_dir` is distinct from the default production `web_dashboard/` folder.
pub fn is_isolated_data_dir(project_root: &Path, data_dir: &Path) -> bool {
    let prod_dir = project_root.join("web_dashboard");
    let prod_canon = std::fs::canonicalize(&prod_dir).unwrap_or(prod_dir);
    let data_canon = std::fs::canonicalize(data_dir).unwrap_or_else(|_| {
        if data_dir.is_absolute() {
            data_dir.to_path_buf()
        } else {
            env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(data_dir)
        }
    });
    data_canon != prod_canon && !data_canon.starts_with(&prod_canon)
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub project_root: PathBuf,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub snapshot_dir: PathBuf,
    pub upload_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub frontend_dist: PathBuf,
    pub ort_lib_path: PathBuf,
    pub onnx_path: PathBuf,
    pub trt_cache_dir: PathBuf,
    pub dyn_pass2_onnx: Option<PathBuf>,
    pub dyn_pass2_cache_dir: Option<PathBuf>,
    pub host: String,
    pub port: u16,
    pub use_socket: bool,
    pub socket_path: PathBuf,
    pub initial_camera_source: String,
    pub no_infer: bool,
    pub batched_tta: bool,
    pub device_id: i32,
    pub max_fps: Option<f64>,
    pub jpeg_quality: i32,
    pub cors_allowed_origins: Vec<String>,
    pub kiosk_public_reads: bool,
    pub kiosk_control: Option<crate::kiosk_control::KioskControlConfig>,
    pub min_free_disk_bytes: u64,
    pub max_upload_dir_bytes: u64,
    pub allow_replay_persistence: bool,
    pub video_max_loops: Option<u64>,
    pub strict_counting_default: bool,
    pub error_correction_default: bool,
    pub roi_margin_default: f64,
    pub conveyor_axis: String,
    pub belt_direction: String,
    pub infer_init_max_retries: u32,
    pub infer_init_retry_delay: std::time::Duration,
    pub mjpeg_idle_timeout: std::time::Duration,
    pub upload_chunk_timeout: std::time::Duration,
    pub upload_total_timeout: std::time::Duration,
    #[doc(hidden)]
    pub test_switch_open_delay: std::time::Duration,
}

impl ServerConfig {
    pub fn from_env_and_args() -> Self {
        let project_root = env::var("AAVIN_PROJECT_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|_| detect_project_root());
        let data_dir = env::var("AAVIN_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| project_root.join("web_dashboard"));
        let frontend_dist = env::var("AAVIN_FRONTEND_DIST")
            .map(PathBuf::from)
            .unwrap_or_else(|_| project_root.join("web_dashboard/frontend/dist"));
        let mut resolved_engine = aavin_infer::EngineConfig::resolve_for_root(&project_root, None);
        let ort_lib_path = resolved_engine.ort_lib_path.clone();
        let onnx_path = resolved_engine.onnx_path.clone();
        let trt_cache_dir = resolved_engine.trt_cache_dir.clone();

        let mut host = env::var("AAVIN_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
        let mut port: u16 = env::var("AAVIN_PORT")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(5000);
        let mut use_socket = matches!(
            env::var("AAVIN_USE_SOCKET").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes")
        );
        let default_sock = if PathBuf::from("/run/aavin-vision").is_dir() {
            PathBuf::from("/run/aavin-vision/gunicorn.sock")
        } else {
            data_dir.join("aavin_vision.sock")
        };
        let mut socket_path = env::var("AAVIN_SOCKET_PATH")
            .map(PathBuf::from)
            .unwrap_or(default_sock);
        let mut initial_camera_source =
            env::var("AAVIN_CAMERA_SOURCE").unwrap_or_else(|_| "-1".to_string());
        let mut no_infer = matches!(
            env::var("AAVIN_NO_INFER").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE")
        );
        let mut batched_tta = resolved_engine.batched_tta_enabled();
        let mut max_fps: Option<f64> = env::var("AAVIN_MAX_FPS").ok().and_then(|s| s.parse().ok());
        let jpeg_quality: i32 = env::var("AAVIN_JPEG_QUALITY")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(82);
        let cors_allowed_origins: Vec<String> = env::var("AAVIN_CORS_ORIGINS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && s != "*")
            .collect();
        let min_free_disk_bytes: u64 = env::var("AAVIN_MIN_FREE_DISK_BYTES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(2 * 1024 * 1024 * 1024);
        let max_upload_dir_bytes: u64 = env::var("AAVIN_MAX_UPLOAD_DIR_BYTES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(4 * 1024 * 1024 * 1024);
        let requested_replay_persist = matches!(
            env::var("AAVIN_ALLOW_REPLAY_PERSISTENCE").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
        );
        let allow_replay_persistence = if requested_replay_persist {
            if is_isolated_data_dir(&project_root, &data_dir) {
                true
            } else {
                eprintln!(
                    "[SECURITY] Ignoring AAVIN_ALLOW_REPLAY_PERSISTENCE on production data_dir {}",
                    data_dir.display()
                );
                false
            }
        } else {
            false
        };
        let video_max_loops: Option<u64> = env::var("AAVIN_VIDEO_MAX_LOOPS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&n| n > 0);
        let strict_counting_default = matches!(
            env::var("AAVIN_STRICT_COUNTING")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "1" | "true" | "yes"
        );
        let error_correction_default = !matches!(
            env::var("AAVIN_ERROR_CORRECTION")
                .unwrap_or_else(|_| "1".to_string())
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "0" | "false" | "no"
        );
        let roi_margin_default = env::var("AAVIN_ROI_MARGIN")
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.08, 0.35))
            .unwrap_or(0.20);
        let cfg_axis = env::var("AAVIN_CONVEYOR_AXIS")
            .unwrap_or_else(|_| "auto".to_string())
            .trim()
            .to_ascii_lowercase();
        let conveyor_axis = if matches!(cfg_axis.as_str(), "horizontal" | "vertical" | "auto") {
            cfg_axis
        } else {
            "auto".to_string()
        };
        let cfg_dir = env::var("AAVIN_BELT_DIRECTION")
            .unwrap_or_else(|_| "auto".to_string())
            .trim()
            .to_ascii_lowercase();
        let belt_direction = if matches!(cfg_dir.as_str(), "auto" | "ltr" | "rtl" | "ttb" | "btt") {
            cfg_dir
        } else {
            "auto".to_string()
        };

        let args: Vec<String> = env::args().skip(1).collect();
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--host" => {
                    if let Some(v) = args.get(i + 1) {
                        host = v.clone();
                        i += 1;
                    }
                }
                "--port" => {
                    if let Some(v) = args.get(i + 1).and_then(|s| s.parse().ok()) {
                        port = v;
                        i += 1;
                    }
                }
                "--socket" => {
                    use_socket = true;
                    if let Some(v) = args.get(i + 1)
                        && !v.starts_with("--")
                    {
                        socket_path = PathBuf::from(v);
                        i += 1;
                    }
                }
                "--source" => {
                    if let Some(v) = args.get(i + 1) {
                        initial_camera_source = v.clone();
                        i += 1;
                    }
                }
                "--no-infer" => no_infer = true,
                "--batched-tta" => batched_tta = true,
                "--no-batched-tta" => batched_tta = false,
                "--max-fps" => {
                    if let Some(v) = args.get(i + 1).and_then(|s| s.parse().ok()) {
                        max_fps = Some(v);
                        i += 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }

        if batched_tta != resolved_engine.batched_tta_enabled() {
            resolved_engine =
                aavin_infer::EngineConfig::resolve_for_root(&project_root, Some(batched_tta));
        }
        let (dyn_pass2_onnx, dyn_pass2_cache_dir) = (
            resolved_engine.dyn_pass2_onnx,
            resolved_engine.dyn_pass2_cache_dir,
        );

        let kiosk_public_reads = env::var("AAVIN_KIOSK_PUBLIC_READS")
            .ok()
            .and_then(|raw| aavin_core::parse_env_bool(&raw))
            .unwrap_or_else(|| !use_socket && is_loopback_host(&host));
        let kiosk_control = crate::kiosk_control::KioskControlConfig::from_env();

        let mjpeg_idle_timeout = std::time::Duration::from_millis(
            env::var("AAVIN_MJPEG_IDLE_TIMEOUT_MS")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|&ms| ms > 0)
                .unwrap_or(15_000),
        );
        let upload_chunk_timeout = std::time::Duration::from_millis(
            env::var("AAVIN_UPLOAD_CHUNK_TIMEOUT_MS")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|&ms| ms > 0)
                .unwrap_or(15_000),
        );
        let upload_total_timeout = std::time::Duration::from_millis(
            env::var("AAVIN_UPLOAD_TOTAL_TIMEOUT_MS")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|&ms| ms > 0)
                .unwrap_or(120_000),
        );

        let db_path = data_dir.join("aavin_production.db");
        let snapshot_dir = data_dir.join("snapshots");
        let upload_dir = data_dir.join("uploads");
        let logs_dir = data_dir.join("logs");

        Self {
            project_root,
            data_dir,
            db_path,
            snapshot_dir,
            upload_dir,
            logs_dir,
            frontend_dist,
            ort_lib_path,
            onnx_path,
            trt_cache_dir,
            dyn_pass2_onnx,
            dyn_pass2_cache_dir,
            host,
            port,
            use_socket,
            socket_path,
            initial_camera_source,
            no_infer,
            batched_tta,
            device_id: resolved_engine.device_id,
            max_fps: max_fps.filter(|v| v.is_finite() && *v > 0.0),
            jpeg_quality,
            cors_allowed_origins,
            kiosk_public_reads,
            kiosk_control,
            min_free_disk_bytes,
            max_upload_dir_bytes,
            allow_replay_persistence,
            video_max_loops,
            strict_counting_default,
            error_correction_default,
            roi_margin_default,
            conveyor_axis,
            belt_direction,
            infer_init_max_retries: 3,
            infer_init_retry_delay: std::time::Duration::from_secs(5),
            mjpeg_idle_timeout,
            upload_chunk_timeout,
            upload_total_timeout,
            test_switch_open_delay: std::time::Duration::ZERO,
        }
    }

    pub fn for_test(data_dir: PathBuf, frontend_dist: PathBuf) -> Self {
        let project_root = detect_project_root();
        let db_path = data_dir.join("aavin_production.db");
        let snapshot_dir = data_dir.join("snapshots");
        let upload_dir = data_dir.join("uploads");
        let logs_dir = data_dir.join("logs");
        let socket_path = data_dir.join("aavin_vision.sock");
        Self {
            project_root: project_root.clone(),
            data_dir,
            db_path,
            snapshot_dir,
            upload_dir,
            logs_dir,
            frontend_dist,
            ort_lib_path: project_root.join(
                ".venv_linux/lib/python3.11/site-packages/onnxruntime/capi/libonnxruntime.so.1.31.0",
            ),
            onnx_path: project_root.join("model/rfdetr-nano-544.onnx"),
            trt_cache_dir: project_root.join("model/trt_cache"),
            dyn_pass2_onnx: None,
            dyn_pass2_cache_dir: None,
            host: "127.0.0.1".to_string(),
            port: 0,
            use_socket: false,
            socket_path,
            initial_camera_source: "-1".to_string(),
            no_infer: true,
            batched_tta: false,
            device_id: 0,
            max_fps: Some(15.0),
            jpeg_quality: 82,
            cors_allowed_origins: Vec::new(),
            kiosk_public_reads: true,
            kiosk_control: None,
            min_free_disk_bytes: 64 * 1024 * 1024,
            max_upload_dir_bytes: 512 * 1024 * 1024,
            allow_replay_persistence: false,
            video_max_loops: None,
            strict_counting_default: false,
            error_correction_default: true,
            roi_margin_default: 0.20,
            conveyor_axis: "auto".to_string(),
            belt_direction: "auto".to_string(),
            infer_init_max_retries: 3,
            infer_init_retry_delay: std::time::Duration::from_secs(5),
            mjpeg_idle_timeout: std::time::Duration::from_secs(15),
            upload_chunk_timeout: std::time::Duration::from_secs(15),
            upload_total_timeout: std::time::Duration::from_secs(120),
            test_switch_open_delay: std::time::Duration::ZERO,
        }
    }
}

fn detect_project_root() -> PathBuf {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if cwd.join("model/rfdetr-nano-544.onnx").exists() {
        return cwd;
    }
    if let Some(parent) = cwd.parent()
        && parent.join("model/rfdetr-nano-544.onnx").exists()
    {
        return parent.to_path_buf();
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .map(PathBuf::from)
        .unwrap_or(cwd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvGuard {
        saved: Vec<(&'static str, Option<String>)>,
    }

    impl EnvGuard {
        fn new(keys: &[&'static str]) -> Self {
            let saved = keys.iter().map(|&k| (k, env::var(k).ok())).collect();
            Self { saved }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, v) in &self.saved {
                // SAFETY: guarded by ENV_LOCK across tests in this module.
                unsafe {
                    match v {
                        Some(val) => env::set_var(k, val),
                        None => env::remove_var(k),
                    }
                }
            }
        }
    }

    fn unique_temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("aavin_cfg_test_{tag}_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn batched_tta_defaults_on_when_dyn_onnx_exists_and_respects_opt_out() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = EnvGuard::new(&["AAVIN_PROJECT_ROOT", "AAVIN_BATCHED_TTA"]);

        let root_with_model = unique_temp_root("with_dyn");
        let dyn_dir = root_with_model.join("model/dyn_test");
        std::fs::create_dir_all(&dyn_dir).unwrap();
        let dyn_onnx = dyn_dir.join("rfdetr-nano-544-dyn.onnx");
        std::fs::write(&dyn_onnx, b"dummy").unwrap();

        // 1. Unset AAVIN_BATCHED_TTA + dyn ONNX exists -> enabled by default.
        unsafe {
            env::set_var("AAVIN_PROJECT_ROOT", &root_with_model);
            env::remove_var("AAVIN_BATCHED_TTA");
        }
        let cfg = ServerConfig::from_env_and_args();
        assert!(
            cfg.batched_tta,
            "batched_tta should default to true when dynamic ONNX exists"
        );
        assert_eq!(cfg.dyn_pass2_onnx.as_deref(), Some(dyn_onnx.as_path()));

        // 2. Explicit opt-out via AAVIN_BATCHED_TTA=0 -> disabled.
        unsafe {
            env::set_var("AAVIN_BATCHED_TTA", "0");
        }
        let cfg = ServerConfig::from_env_and_args();
        assert!(
            !cfg.batched_tta,
            "AAVIN_BATCHED_TTA=0 must disable batched_tta"
        );
        assert!(cfg.dyn_pass2_onnx.is_none());

        // 3. Explicit opt-out via AAVIN_BATCHED_TTA=false -> disabled.
        unsafe {
            env::set_var("AAVIN_BATCHED_TTA", "false");
        }
        let cfg = ServerConfig::from_env_and_args();
        assert!(
            !cfg.batched_tta,
            "AAVIN_BATCHED_TTA=false must disable batched_tta"
        );
        assert!(cfg.dyn_pass2_onnx.is_none());

        // 4. Unset AAVIN_BATCHED_TTA + dyn ONNX absent -> disabled by default.
        let root_no_model = unique_temp_root("no_dyn");
        unsafe {
            env::set_var("AAVIN_PROJECT_ROOT", &root_no_model);
            env::remove_var("AAVIN_BATCHED_TTA");
        }
        let cfg = ServerConfig::from_env_and_args();
        assert!(
            !cfg.batched_tta,
            "batched_tta should default to false when dynamic ONNX is absent"
        );
        assert!(cfg.dyn_pass2_onnx.is_none());

        let _ = std::fs::remove_dir_all(&root_with_model);
        let _ = std::fs::remove_dir_all(&root_no_model);
    }

    #[test]
    fn kiosk_public_reads_defaults_securely_on_non_loopback_and_socket() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _guard = EnvGuard::new(&["AAVIN_HOST", "AAVIN_USE_SOCKET", "AAVIN_KIOSK_PUBLIC_READS"]);

        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("::1"));
        assert!(is_loopback_host("[::1]"));
        assert!(!is_loopback_host("0.0.0.0"));
        assert!(!is_loopback_host("192.168.1.10"));

        // Loopback TCP without socket defaults to public kiosk reads = true.
        unsafe {
            env::set_var("AAVIN_HOST", "127.0.0.1");
            env::set_var("AAVIN_USE_SOCKET", "0");
            env::remove_var("AAVIN_KIOSK_PUBLIC_READS");
        }
        assert!(ServerConfig::from_env_and_args().kiosk_public_reads);

        // Non-loopback host defaults to false.
        unsafe {
            env::set_var("AAVIN_HOST", "0.0.0.0");
            env::set_var("AAVIN_USE_SOCKET", "0");
            env::remove_var("AAVIN_KIOSK_PUBLIC_READS");
        }
        assert!(!ServerConfig::from_env_and_args().kiosk_public_reads);

        // Unix socket (reverse proxy exposure) defaults to false even when AAVIN_HOST=127.0.0.1.
        unsafe {
            env::set_var("AAVIN_HOST", "127.0.0.1");
            env::set_var("AAVIN_USE_SOCKET", "1");
            env::remove_var("AAVIN_KIOSK_PUBLIC_READS");
        }
        assert!(!ServerConfig::from_env_and_args().kiosk_public_reads);

        // Explicit AAVIN_KIOSK_PUBLIC_READS=1 opts in over socket or non-loopback.
        unsafe {
            env::set_var("AAVIN_HOST", "0.0.0.0");
            env::set_var("AAVIN_USE_SOCKET", "1");
            env::set_var("AAVIN_KIOSK_PUBLIC_READS", "1");
        }
        assert!(ServerConfig::from_env_and_args().kiosk_public_reads);

        // Explicit AAVIN_KIOSK_PUBLIC_READS=0 disables even on loopback TCP.
        unsafe {
            env::set_var("AAVIN_HOST", "127.0.0.1");
            env::set_var("AAVIN_USE_SOCKET", "0");
            env::set_var("AAVIN_KIOSK_PUBLIC_READS", "0");
        }
        assert!(!ServerConfig::from_env_and_args().kiosk_public_reads);
    }
}
