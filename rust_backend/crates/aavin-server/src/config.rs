use std::env;
use std::path::PathBuf;

pub const MAX_UPLOAD_BYTES: usize = 512 * 1024 * 1024; // 512 MiB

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
    pub max_fps: Option<f64>,
    pub jpeg_quality: i32,
    pub cors_allowed_origins: Vec<String>,
    pub min_free_disk_bytes: u64,
    pub max_upload_dir_bytes: u64,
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
        let ort_lib_path = env::var("AAVIN_ORT_LIB")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                project_root.join(
                    ".venv_linux/lib/python3.11/site-packages/onnxruntime/capi/libonnxruntime.so.1.31.0",
                )
            });
        let onnx_path = env::var("AAVIN_MODEL_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| project_root.join("model/rfdetr-nano-544.onnx"));
        let trt_cache_dir = env::var("AAVIN_TRT_CACHE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| project_root.join("model/trt_cache"));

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
        let mut batched_tta = matches!(
            env::var("AAVIN_BATCHED_TTA").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE")
        );
        let mut max_fps: Option<f64> = env::var("AAVIN_MAX_FPS").ok().and_then(|s| s.parse().ok());
        let jpeg_quality: i32 = env::var("AAVIN_JPEG_QUALITY")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(82);
        let cors_allowed_origins: Vec<String> = env::var("AAVIN_CORS_ORIGINS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let min_free_disk_bytes: u64 = env::var("AAVIN_MIN_FREE_DISK_BYTES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(2 * 1024 * 1024 * 1024);
        let max_upload_dir_bytes: u64 = env::var("AAVIN_MAX_UPLOAD_DIR_BYTES")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(4 * 1024 * 1024 * 1024);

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

        let (dyn_pass2_onnx, dyn_pass2_cache_dir) = if batched_tta {
            (
                Some(project_root.join("model/dyn_test/rfdetr-nano-544-dyn.onnx")),
                Some(project_root.join("model/dyn_test/trt_cache")),
            )
        } else {
            (None, None)
        };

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
            max_fps,
            jpeg_quality,
            cors_allowed_origins,
            min_free_disk_bytes,
            max_upload_dir_bytes,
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
            max_fps: Some(15.0),
            jpeg_quality: 82,
            cors_allowed_origins: Vec::new(),
            min_free_disk_bytes: 64 * 1024 * 1024,
            max_upload_dir_bytes: 512 * 1024 * 1024,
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
