use std::convert::Infallible;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use aavin_core::CameraOption;
use aavin_store::{
    CsvExportRow, ProductionDB, build_logs_hierarchy, free_disk_bytes, read_shift_folder_records,
    resolve_shift_csv_path,
};
use aavin_video::{check_cctv_online, default_cctv_rtsp, detect_hardware_cameras};
use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, State};
use axum::http::header::HeaderName;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use bytes::Bytes;
use chrono::Local;
use futures_util::stream;
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast::error::RecvError;
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::auth::OperatorAuth;
use crate::config::MAX_UPLOAD_BYTES;
use crate::state::{AppState, ManualTriggerError, PipelineCmd, SseEvent};

static UPLOAD_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn build_router(state: Arc<AppState>) -> Router {
    let allowed_origins: Vec<HeaderValue> = state
        .cfg
        .cors_allowed_origins
        .iter()
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(move |origin, _parts| {
            allowed_origins.iter().any(|allowed| allowed == origin)
        }))
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            HeaderName::from_static("x-aavin-token"),
        ])
        .allow_credentials(true);

    Router::new()
        .route("/", get(serve_index))
        .route("/monitor", get(serve_monitor))
        .route("/assets/{*filename}", get(serve_asset))
        .route("/snapshots/{filename}", get(serve_snapshot))
        .route("/video_feed", get(video_feed))
        .route("/livez", get(livez))
        .route("/readyz", get(healthz))
        .route("/healthz", get(healthz))
        .route("/api/auth/status", get(auth_status))
        .route("/api/auth/login", post(auth_login))
        .route("/api/auth/logout", post(auth_logout))
        .route("/api/v1/diagnostics", get(diagnostics))
        .route("/api/v1/stream", get(sse_stream))
        .route("/api/stats", get(get_stats))
        .route("/api/crates", get(get_crates))
        .route("/api/alerts", get(get_alerts))
        .route("/api/cameras", get(get_cameras))
        .route(
            "/api/upload_video",
            post(upload_video).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES)),
        )
        .route("/api/trigger_crate", post(trigger_crate))
        .route("/api/reset_shift", post(reset_shift))
        .route("/api/settings", post(update_settings))
        .route("/api/outbox/quarantine", get(list_quarantined_outbox))
        .route(
            "/api/outbox/quarantine/{crate_id}/resolve",
            post(resolve_quarantined_outbox),
        )
        .route("/api/logs/hierarchy", get(logs_hierarchy))
        .route("/api/logs/records", get(logs_records))
        .route("/api/logs/export", get(logs_export))
        .route("/api/export_csv", get(export_csv))
        .fallback(spa_fallback)
        .layer(cors)
        .with_state(state)
}

#[allow(clippy::result_large_err)]
fn require_operator_auth(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    if state.auth.is_authorized_headers(headers) {
        return Ok(());
    }
    Err((
        StatusCode::UNAUTHORIZED,
        axum::Json(serde_json::json!({
            "success": false,
            "auth_required": true,
            "message": "Operator authentication required",
        })),
    )
        .into_response())
}

/// Use the transport peer. An HTTP forwarding header is never an authenticated identity.
#[derive(Clone)]
pub struct LoginPeer(String);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, tokio::net::TcpListener>> for LoginPeer {
    fn connect_info(stream: axum::serve::IncomingStream<'_, tokio::net::TcpListener>) -> Self {
        Self(stream.remote_addr().ip().to_string())
    }
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, tokio::net::UnixListener>> for LoginPeer {
    fn connect_info(_: axum::serve::IncomingStream<'_, tokio::net::UnixListener>) -> Self {
        Self("unix".into())
    }
}

async fn auth_status(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let authed = state.auth.is_authorized_headers(&headers);
    axum::Json(serde_json::json!({
        "authenticated": authed,
        "auth_required": true,
    }))
    .into_response()
}

#[derive(Deserialize, Default)]
struct AuthLoginBody {
    token: Option<String>,
}

async fn auth_login(
    State(state): State<Arc<AppState>>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<LoginPeer>>>,
    body: Option<axum::Json<AuthLoginBody>>,
) -> Response {
    let key = peer.map_or_else(|| "direct".to_string(), |axum::Extension(axum::extract::ConnectInfo(LoginPeer(ip)))| ip);
    if let Err(retry_secs) = state.auth.check_rate_limit(&key) {
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            axum::Json(serde_json::json!({
                "success": false,
                "message": format!("Too many failed sign-in attempts; retry in {retry_secs}s"),
            })),
        )
            .into_response();
        if let Ok(v) = HeaderValue::from_str(&retry_secs.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        return resp;
    }

    let token = body.and_then(|b| b.0.token).unwrap_or_default();
    if !state.auth.verify_token(&token) {
        state.auth.record_failure(&key);
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(serde_json::json!({
                "success": false,
                "auth_required": true,
                "message": "Invalid operator token",
            })),
        )
            .into_response();
    }

    state.auth.clear_failures(&key);
    let cookie = state.auth.mint_session_cookie();
    let mut resp = (
        StatusCode::OK,
        axum::Json(serde_json::json!({
            "success": true,
            "authenticated": true,
            "message": "Operator session unlocked",
        })),
    )
        .into_response();
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, v);
    }
    resp
}

async fn auth_logout() -> Response {
    let mut resp = (
        StatusCode::OK,
        axum::Json(serde_json::json!({
            "success": true,
            "authenticated": false,
        })),
    )
        .into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_static(OperatorAuth::clear_session_cookie()),
    );
    resp
}

async fn is_file_async(path: &Path) -> bool {
    tokio::fs::metadata(path)
        .await
        .map(|m| m.is_file())
        .unwrap_or(false)
}

async fn safe_join(root: &Path, raw_rel: &str) -> Option<PathBuf> {
    if raw_rel.is_empty() || raw_rel.contains('\0') {
        return None;
    }
    let rel = Path::new(raw_rel);
    if rel
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return None;
    }
    let root_canon = tokio::fs::canonicalize(root).await.ok()?;
    let target = tokio::fs::canonicalize(root_canon.join(rel)).await.ok()?;
    if !target.starts_with(&root_canon) || !is_file_async(&target).await {
        return None;
    }
    Some(target)
}

async fn serve_file_with_cache(path: PathBuf, cache_control: &'static str) -> Response {
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let mime = mime_guess::from_path(&path).first_or_octet_stream();
            let mut headers = HeaderMap::new();
            if let Ok(v) = HeaderValue::from_str(mime.as_ref()) {
                headers.insert(header::CONTENT_TYPE, v);
            }
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_control));
            (StatusCode::OK, headers, bytes).into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn serve_index(State(state): State<Arc<AppState>>) -> Response {
    let p = state.cfg.frontend_dist.join("index.html");
    if is_file_async(&p).await {
        serve_file_with_cache(p, "no-cache, no-store, must-revalidate").await
    } else {
        (StatusCode::NOT_FOUND, "frontend dist index.html not found").into_response()
    }
}

async fn serve_monitor(State(state): State<Arc<AppState>>) -> Response {
    let p = state.cfg.frontend_dist.join("monitor.html");
    if is_file_async(&p).await {
        serve_file_with_cache(p, "no-cache, no-store, must-revalidate").await
    } else {
        (StatusCode::NOT_FOUND, "frontend dist monitor.html not found").into_response()
    }
}

async fn serve_asset(
    State(state): State<Arc<AppState>>,
    AxumPath(filename): AxumPath<String>,
) -> Response {
    let assets_dir = state.cfg.frontend_dist.join("assets");
    match safe_join(&assets_dir, &filename).await {
        Some(p) => serve_file_with_cache(p, "public, max-age=31536000, immutable").await,
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn serve_snapshot(
    State(state): State<Arc<AppState>>,
    AxumPath(filename): AxumPath<String>,
) -> Response {
    if filename.contains('/') || filename.contains('\\') {
        return StatusCode::NOT_FOUND.into_response();
    }
    match safe_join(&state.cfg.snapshot_dir, &filename).await {
        Some(p) => serve_file_with_cache(p, "public, max-age=86400").await,
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn spa_fallback(State(state): State<Arc<AppState>>, uri: Uri) -> Response {
    let rel = uri.path().trim_start_matches('/');
    if rel.starts_with("api/")
        || rel == "api"
        || rel.starts_with("snapshots/")
        || rel.starts_with("assets/")
        || rel.starts_with("stream/")
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !rel.is_empty()
        && let Some(p) = safe_join(&state.cfg.frontend_dist, rel).await
    {
        let cache = if p.extension().and_then(|e| e.to_str()) == Some("html") {
            "no-cache, no-store, must-revalidate"
        } else {
            "public, max-age=3600"
        };
        return serve_file_with_cache(p, cache).await;
    }
    let idx = state.cfg.frontend_dist.join("index.html");
    if is_file_async(&idx).await {
        serve_file_with_cache(idx, "no-cache, no-store, must-revalidate").await
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn video_feed(State(state): State<Arc<AppState>>) -> Response {
    let sub = state.jpeg_hub.subscribe();
    let shutdown_rx = state.shutdown_tx.subscribe();
    let stream = stream::unfold(
        (sub, shutdown_rx),
        |(mut sub, mut shutdown_rx)| async move {
            loop {
                if *shutdown_rx.borrow() {
                    return None;
                }
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            return None;
                        }
                    }
                    frame = sub.recv() => {
                        let frame = frame?;
                        return Some((
                            Ok::<Bytes, Infallible>(frame.multipart_chunk),
                            (sub, shutdown_rx),
                        ));
                    }
                }
            }
        },
    );

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("multipart/x-mixed-replace; boundary=frame"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store, must-revalidate"),
    );
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(header::EXPIRES, HeaderValue::from_static("0"));
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    (StatusCode::OK, headers, Body::from_stream(stream)).into_response()
}

async fn sse_stream(
    State(state): State<Arc<AppState>>,
) -> Response {
    let rx = state.sse_tx.subscribe();
    let shutdown_rx = state.shutdown_tx.subscribe();
    let initial_json = serde_json::to_string(&state.build_stats_payload()).unwrap_or_default();
    let init_evt = Event::default().event("tick").data(initial_json);

    let body_stream = stream::unfold(
        (rx, shutdown_rx, Some(init_evt)),
        |(mut rx, mut shutdown_rx, pending)| async move {
            if *shutdown_rx.borrow() {
                return None;
            }
            if let Some(evt) = pending {
                return Some((Ok::<Event, Infallible>(evt), (rx, shutdown_rx, None)));
            }
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            return None;
                        }
                    }
                    msg = rx.recv() => {
                        match msg {
                            Ok(SseEvent::Tick(data)) => {
                                return Some((Ok(Event::default().event("tick").data(data)), (rx, shutdown_rx, None)));
                            }
                            Ok(SseEvent::Crate(data)) => {
                                return Some((Ok(Event::default().event("crate").data(data)), (rx, shutdown_rx, None)));
                            }
                            Ok(SseEvent::Alert(data)) => {
                                return Some((Ok(Event::default().event("alert").data(data)), (rx, shutdown_rx, None)));
                            }
                            Ok(SseEvent::Reset) => {
                                return Some((Ok(Event::default().event("reset").data("{}")), (rx, shutdown_rx, None)));
                            }
                            // EventSource reconnects and rehydrates histories, including missed resets.
                            Err(RecvError::Lagged(_)) => return None,
                            Err(RecvError::Closed) => return None,
                        }
                    }
                }
            }
        },
    );

    let mut resp = Sse::new(body_stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("ping"))
        .into_response();
    let h = resp.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    h.insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
    resp
}

async fn livez(State(state): State<Arc<AppState>>) -> Response {
    let shutting_down = state
        .shutting_down
        .load(std::sync::atomic::Ordering::Acquire);
    let exited = state
        .pipeline_exited
        .load(std::sync::atomic::Ordering::Acquire);
    let live = !shutting_down && !exited;
    let code = if live {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    (
        code,
        headers,
        axum::Json(serde_json::json!({
            "status": if live { "alive" } else { "stopping" },
            "live": live,
            "boot_id": crate::state::server_boot_id(),
        })),
    )
        .into_response()
}

async fn healthz(State(state): State<Arc<AppState>>) -> Response {
    let Ok((healthy, payload)) =
        tokio::task::spawn_blocking(move || state.build_health_payload()).await
    else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let code = if healthy {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (code, axum::Json(payload)).into_response()
}

async fn diagnostics(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    let data = tokio::task::spawn_blocking(move || state.build_diagnostics_payload())
        .await
        .expect("diagnostics task");
    axum::Json(data).into_response()
}

async fn get_stats(State(state): State<Arc<AppState>>) -> Response {
    axum::Json(state.build_stats_payload()).into_response()
}

async fn get_crates(State(state): State<Arc<AppState>>) -> Response {
    let crates: Vec<_> = {
        let rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.recent_crates.iter().cloned().collect()
    };
    axum::Json(crates).into_response()
}

async fn get_alerts(State(state): State<Arc<AppState>>) -> Response {
    let alerts: Vec<_> = {
        let rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.alerts.iter().cloned().collect()
    };
    axum::Json(alerts).into_response()
}

async fn get_cameras(State(state): State<Arc<AppState>>) -> Response {
    let active_cam = {
        let rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.camera_index.clone()
    };
    let upload_dir = state.cfg.upload_dir.clone();
    let cameras = tokio::task::spawn_blocking(move || {
        let rtsp_url = default_cctv_rtsp();
        let is_cctv_live = check_cctv_online(&rtsp_url, Duration::from_millis(300));
        let lower = active_cam.to_ascii_lowercase();
        let is_cctv_active = matches!(lower.as_str(), "cctv" | "rtsp" | "network" | "hipc")
            || lower.starts_with("rtsp://");

        let mut list = vec![
            CameraOption {
                id: "cctv".to_string(),
                name: format!(
                    "Hi-Focus CCTV Camera (HIPC-T4515-ADLS-I2 @ 192.168.1.2) {}",
                    if is_cctv_live {
                        "[ONLINE - 25 FPS]"
                    } else {
                        "[OFFLINE]"
                    }
                ),
                active: is_cctv_active,
                source_type: "cctv".to_string(),
                online: Some(is_cctv_live),
            },
            CameraOption {
                id: "0".to_string(),
                name: "Camera 0 (Default USB / Integrated Webcam)".to_string(),
                active: active_cam == "0",
                source_type: "hardware".to_string(),
                online: None,
            },
            CameraOption {
                id: "1".to_string(),
                name: "Camera 1 (External HD Industrial Camera)".to_string(),
                active: active_cam == "1",
                source_type: "hardware".to_string(),
                online: None,
            },
            CameraOption {
                id: "2".to_string(),
                name: "Camera 2 (OBS Virtual Camera)".to_string(),
                active: active_cam == "2",
                source_type: "hardware".to_string(),
                online: None,
            },
            CameraOption {
                id: "-1".to_string(),
                name: "Simulation (Continuous Conveyor Dataset Stream)".to_string(),
                active: matches!(lower.as_str(), "-1" | "simulation" | "sim"),
                source_type: "sim".to_string(),
                online: None,
            },
        ];

        if let Ok(rd) = std::fs::read_dir(&upload_dir) {
            let mut vids: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && matches!(
                            p.extension()
                                .and_then(|e| e.to_str())
                                .map(|s| s.to_ascii_lowercase())
                                .as_deref(),
                            Some("mp4" | "avi" | "mov" | "mkv" | "webm" | "ts" | "m4v")
                        )
                })
                .collect();
            vids.sort();
            for vid in vids {
                let fname = vid
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let stem = vid
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .replace('_', " ");
                let val = format!("file:{fname}");
                list.push(CameraOption {
                    id: val.clone(),
                    name: format!("Video Loop: {stem} ({fname})"),
                    active: active_cam == val,
                    source_type: "video".to_string(),
                    online: None,
                });
            }
        }

        let existing: std::collections::BTreeSet<String> =
            list.iter().map(|c| c.id.clone()).collect();
        for (cam_id, cam_label) in detect_hardware_cameras() {
            if !existing.contains(&cam_id) {
                list.push(CameraOption {
                    id: cam_id.clone(),
                    name: cam_label,
                    active: active_cam == cam_id,
                    source_type: "hardware".to_string(),
                    online: None,
                });
            }
        }
        list
    })
    .await
    .expect("cameras task");
    axum::Json(cameras).into_response()
}

fn sanitize_upload_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    base.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect::<String>()
        .trim_matches('.')
        .to_string()
}

async fn free_disk_bytes_async(dir: PathBuf) -> Option<u64> {
    tokio::task::spawn_blocking(move || free_disk_bytes(&dir))
        .await
        .ok()
        .flatten()
}

fn upload_dir_bytes_excluding(dir: &Path, target: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut sum = 0u64;
    for entry in rd.flatten() {
        let p = entry.path();
        if p == target {
            continue;
        }
        if let Some(name) = p.file_name().and_then(|s| s.to_str())
            && name.starts_with('.')
        {
            continue;
        }
        if let Ok(m) = entry.metadata()
            && m.is_file()
        {
            sum = sum.saturating_add(m.len());
        }
    }
    sum
}

async fn upload_dir_bytes_excluding_async(dir: PathBuf, target: PathBuf) -> u64 {
    tokio::task::spawn_blocking(move || upload_dir_bytes_excluding(&dir, &target))
        .await
        .unwrap_or(0)
}

// Clean up a cancelled multipart stream off Tokio worker threads.
struct PartialUpload(Option<PathBuf>);

impl PartialUpload {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for PartialUpload {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    let _ = std::fs::remove_file(path);
                });
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

async fn upload_video(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    // Serialize quota accounting and rename, without queuing extra request bodies.
    let Ok(upload_guard) = state.upload_lock.try_lock() else {
        return (StatusCode::CONFLICT, axum::Json(serde_json::json!({
            "success": false, "message": "Another upload is in progress"
        }))).into_response();
    };
    let mut saved_name: Option<String> = None;

    while let Ok(Some(mut field)) = multipart.next_field().await {
        if field.name() != Some("video") {
            continue;
        }
        let raw_name = field.file_name().unwrap_or("").to_string();
        let clean = sanitize_upload_filename(&raw_name);
        if clean.is_empty() {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(serde_json::json!({
                    "success": false,
                    "message": "No file selected or invalid filename",
                })),
            )
                .into_response();
        }
        let ext = Path::new(&clean)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "mp4" | "avi" | "mov" | "mkv" | "webm" | "ts" | "m4v") {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(serde_json::json!({
                    "success": false,
                    "message": format!("Unsupported video extension '.{ext}'"),
                })),
            )
                .into_response();
        }

        if let Err(e) = tokio::fs::create_dir_all(&state.cfg.upload_dir).await {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(serde_json::json!({ "success": false, "message": format!("mkdir failed: {e}") })),
            )
                .into_response();
        }

        if let Some(free) = free_disk_bytes_async(state.cfg.upload_dir.clone()).await
            && free <= state.cfg.min_free_disk_bytes
        {
            return (
                StatusCode::INSUFFICIENT_STORAGE,
                axum::Json(serde_json::json!({
                    "success": false,
                    "message": "Insufficient free disk space to accept uploaded video",
                })),
            )
                .into_response();
        }

        let target = state.cfg.upload_dir.join(&clean);
        let base_dir_used =
            upload_dir_bytes_excluding_async(state.cfg.upload_dir.clone(), target.clone()).await;
        if base_dir_used >= state.cfg.max_upload_dir_bytes {
            return (
                StatusCode::INSUFFICIENT_STORAGE,
                axum::Json(serde_json::json!({
                    "success": false,
                    "message": "Upload directory storage quota reached",
                })),
            )
                .into_response();
        }

        let tmp_seq = UPLOAD_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = state.cfg.upload_dir.join(format!(
            ".upload.{}.{tmp_seq}.{clean}.part",
            std::process::id()
        ));
        let mut file = match tokio::fs::File::create_new(&tmp).await {
            Ok(f) => f,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    axum::Json(serde_json::json!({ "success": false, "message": format!("create failed: {e}") })),
                )
                    .into_response();
            }
        };

        let mut partial = PartialUpload::new(tmp.clone());
        let available = free_disk_bytes_async(state.cfg.upload_dir.clone())
            .await
            .unwrap_or(0)
            .saturating_sub(state.cfg.min_free_disk_bytes);
        let mut total = 0usize;
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => {
                    total += chunk.len();
                    if total > MAX_UPLOAD_BYTES {
                        let _ = tokio::fs::remove_file(&tmp).await;
                        partial.disarm();
                        return (
                            StatusCode::PAYLOAD_TOO_LARGE,
                            axum::Json(serde_json::json!({
                                "success": false,
                                "message": "Uploaded video exceeds 512 MiB limit",
                            })),
                        )
                            .into_response();
                    }
                    if total as u64 > available || base_dir_used.saturating_add(total as u64) > state.cfg.max_upload_dir_bytes {
                        let _ = tokio::fs::remove_file(&tmp).await;
                        partial.disarm();
                        return (
                            StatusCode::INSUFFICIENT_STORAGE,
                            axum::Json(serde_json::json!({
                                "success": false,
                                "message": "Upload directory storage quota exceeded",
                            })),
                        )
                            .into_response();
                    }
                    if let Err(e) = file.write_all(&chunk).await {
                        let _ = tokio::fs::remove_file(&tmp).await;
                        partial.disarm();
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            axum::Json(serde_json::json!({ "success": false, "message": format!("write failed: {e}") })),
                        )
                            .into_response();
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    partial.disarm();
                    return (
                        StatusCode::BAD_REQUEST,
                        axum::Json(serde_json::json!({ "success": false, "message": format!("upload stream error: {e}") })),
                    )
                        .into_response();
                }
            }
        }
        if let Some(free_after) = free_disk_bytes_async(state.cfg.upload_dir.clone()).await
            && free_after < state.cfg.min_free_disk_bytes
        {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp).await;
            partial.disarm();
            return (
                StatusCode::INSUFFICIENT_STORAGE,
                axum::Json(serde_json::json!({
                    "success": false,
                    "message": "Insufficient free disk space after upload write",
                })),
            )
                .into_response();
        }
        if let Err(e) = file.flush().await {
            let _ = tokio::fs::remove_file(&tmp).await;
            partial.disarm();
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(serde_json::json!({ "success": false, "message": format!("flush failed: {e}") })),
            )
                .into_response();
        }
        drop(file);

        if let Err(e) = tokio::fs::rename(&tmp, &target).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            partial.disarm();
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(serde_json::json!({ "success": false, "message": format!("rename failed: {e}") })),
            )
                .into_response();
        }
        partial.disarm();
        saved_name = Some(clean);
        break;
    }

    drop(upload_guard);
    let Some(clean_name) = saved_name else {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "success": false,
                "message": "No video file provided",
            })),
        )
            .into_response();
    };

    let val = format!("file:{clean_name}");
    let (ok, msg) = send_switch_source(&state, val.clone()).await;
    let code = if ok {
        StatusCode::OK
    } else if msg.contains("busy") || msg.contains("Timed out") || msg.contains("not running") {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::BAD_REQUEST
    };
    (
        code,
        axum::Json(serde_json::json!({
            "success": ok,
            "message": format!("Conveyor video '{clean_name}' uploaded: {msg}"),
            "id": val,
            "filename": clean_name,
        })),
    )
        .into_response()
}

pub async fn send_switch_source_now(state: &AppState, source: String) -> (bool, String) {
    let generation = state.next_source_generation.fetch_add(1, Ordering::AcqRel) + 1;
    let expires_at = std::time::Instant::now() + Duration::from_secs(5);
    let (rtx, rrx) = crossbeam_channel::bounded(1);
    match state.cmd_tx.try_send(PipelineCmd::SwitchSource {
        source,
        generation,
        expires_at,
        reply: rtx,
    }) {
        Ok(()) => {}
        Err(crossbeam_channel::TrySendError::Full(_)) => {
            return (
                false,
                "Pipeline control queue is busy; try switching source again shortly".to_string(),
            );
        }
        Err(crossbeam_channel::TrySendError::Disconnected(_)) => {
            return (false, "Vision pipeline is not running".to_string());
        }
    }
    match tokio::task::spawn_blocking(move || rrx.recv_timeout(Duration::from_secs(5))).await {
        Ok(Ok(Ok(msg))) => (true, msg),
        Ok(Ok(Err(msg))) => (false, msg),
        _ => (false, "Timed out switching camera source".to_string()),
    }
}

async fn send_switch_source(state: &AppState, source: String) -> (bool, String) {
    send_switch_source_now(state, source).await
}

async fn trigger_crate(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    let Ok(result) = tokio::task::spawn_blocking(move || state.trigger_manual_inspection()).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match result {
        Ok(rec) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({ "success": true, "crate": rec })),
        )
            .into_response(),
        Err(ManualTriggerError::NoCrate) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "success": false,
                "message": "No crate detected in camera view",
            })),
        )
            .into_response(),
        Err(ManualTriggerError::StaleFrame(msg)) => (
            StatusCode::CONFLICT,
            axum::Json(serde_json::json!({
                "success": false,
                "message": msg,
            })),
        )
            .into_response(),
        Err(ManualTriggerError::NonProductionSource(msg)) => (
            StatusCode::CONFLICT,
            axum::Json(serde_json::json!({
                "success": false,
                "message": msg,
            })),
        )
            .into_response(),
        Err(ManualTriggerError::AlreadyLogged) => (
            StatusCode::CONFLICT,
            axum::Json(serde_json::json!({
                "success": false,
                "already_logged": true,
                "message": "This crate has already been logged",
            })),
        )
            .into_response(),
        Err(ManualTriggerError::DbError(e)) => (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(serde_json::json!({
                "success": false,
                "message": format!("Could not save crate inspection: {e}"),
            })),
        )
            .into_response(),
    }
}

async fn reset_shift(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    let Ok(result) = tokio::task::spawn_blocking(move || state.reset_shift()).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match result {
        Ok(()) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "success": true,
                "message": "Shift statistics reset successfully",
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({
                "success": false,
                "message": format!("Shift reset failed: {e}"),
            })),
        )
            .into_response(),
    }
}

#[derive(Deserialize, Default)]
struct SettingsPatch {
    confidence_threshold: Option<f64>,
    auto_log_enabled: Option<bool>,
    strict_counting: Option<bool>,
    error_correction_enabled: Option<bool>,
    roi_margin: Option<f64>,
    camera_index: Option<serde_json::Value>,
}

async fn update_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Option<axum::Json<SettingsPatch>>,
) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    let data = body.map(|b| b.0).unwrap_or_default();
    if let Some(c) = data.confidence_threshold
        && !c.is_finite()
    {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "success": false,
                "message": "Invalid non-finite confidence_threshold",
            })),
        )
            .into_response();
    }
    if let Some(m) = data.roi_margin
        && !m.is_finite()
    {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "success": false,
                "message": "Invalid non-finite roi_margin",
            })),
        )
            .into_response();
    }

    let mut pairs_owned: Vec<(&'static str, String)> = Vec::new();
    if let Some(sc) = data.strict_counting {
        pairs_owned.push(("strict_counting", if sc { "1".into() } else { "0".into() }));
    }
    if let Some(ec) = data.error_correction_enabled {
        pairs_owned.push((
            "error_correction_enabled",
            if ec { "1".into() } else { "0".into() },
        ));
    }
    if let Some(m) = data.roi_margin {
        let clamped = m.clamp(0.08, 0.35);
        pairs_owned.push(("roi_margin", format!("{clamped:.4}")));
    }
    if !pairs_owned.is_empty() {
        let db = state.db.clone();
        let persist_res = tokio::task::spawn_blocking(move || {
            let refs: Vec<(&str, &str)> = pairs_owned
                .iter()
                .map(|(k, v)| (*k, v.as_str()))
                .collect();
            db.set_settings_batch(&refs)
        })
        .await;
        let err_msg = match persist_res {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(format!("Could not persist settings to database: {e}")),
            Err(e) => Some(format!("Could not persist settings to database: {e}")),
        };
        if let Some(message) = err_msg {
            eprintln!("[Settings] {message}");
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(serde_json::json!({
                    "success": false,
                    "durable_settings_saved": false,
                    "message": message,
                })),
            )
                .into_response();
        }
    }

    let unlock_needed;
    {
        let mut rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        let prev_effective = rt.error_correction_enabled && !rt.strict_counting;
        if let Some(c) = data.confidence_threshold {
            rt.confidence_threshold = c.clamp(0.05, 0.95);
        }
        if let Some(al) = data.auto_log_enabled {
            rt.auto_log_enabled = al;
        }
        if let Some(sc) = data.strict_counting {
            rt.strict_counting = sc;
        }
        if let Some(ec) = data.error_correction_enabled {
            rt.error_correction_enabled = ec;
        }
        if let Some(m) = data.roi_margin {
            rt.roi_margin = m.clamp(0.08, 0.35);
        }
        let new_effective = rt.error_correction_enabled && !rt.strict_counting;
        unlock_needed = prev_effective && !new_effective;
    }

    let rev = state.settings_revision.fetch_add(1, Ordering::AcqRel) + 1;
    if unlock_needed {
        state.unlock_tolerance_epoch.fetch_add(1, Ordering::AcqRel);
        let _ = state.cmd_tx.try_send(PipelineCmd::UnlockToleranceTracks);
    }

    let mut success = true;
    let mut msg = "Settings updated successfully".to_string();
    let mut source_switched: Option<bool> = None;
    if let Some(cam_val) = data.camera_index {
        let cam_str = match cam_val {
            serde_json::Value::String(s) => s,
            serde_json::Value::Number(n) => n.to_string(),
            other => other.to_string(),
        };
        let (ok, m) = send_switch_source(&state, cam_str).await;
        success = ok;
        source_switched = Some(ok);
        msg = m;
    }

    let settings_out = {
        let rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        serde_json::json!({
            "confidence_threshold": rt.confidence_threshold,
            "auto_log_enabled": rt.auto_log_enabled,
            "strict_counting": rt.strict_counting,
            "error_correction_enabled": rt.error_correction_enabled,
            "effective_error_correction": rt.error_correction_enabled && !rt.strict_counting,
            "roi_margin": rt.roi_margin,
            "conveyor_axis": state.cfg.conveyor_axis,
            "belt_direction": state.cfg.belt_direction,
            "camera_index": rt.camera_index,
        })
    };

    let code = if success {
        StatusCode::OK
    } else if msg.contains("busy") || msg.contains("Timed out") || msg.contains("not running") {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::BAD_REQUEST
    };
    (
        code,
        axum::Json(serde_json::json!({
            "success": success,
            "durable_settings_saved": true,
            "source_switched": source_switched,
            "settings_revision": rev,
            "message": msg,
            "settings": settings_out,
        })),
    )
        .into_response()
}

async fn list_quarantined_outbox(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    let Ok((q, u)) = tokio::task::spawn_blocking(move || {
        let q = state.outbox.list_quarantined().unwrap_or_default();
        let u = state.outbox.list_unresolved_exits().unwrap_or_default();
        (q, u)
    })
    .await
    else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    axum::Json(serde_json::json!({
        "quarantined": q,
        "unresolved_exits": u,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct ResolveQuarantineBody {
    action: String,
    record_json: Option<String>,
    note: Option<String>,
}

async fn resolve_quarantined_outbox(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(crate_id): AxumPath<String>,
    body: axum::Json<ResolveQuarantineBody>,
) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    let action = body.action.trim().to_ascii_lowercase();
    if action == "replay" {
        let Some(record_json) = body.0.record_json else {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(serde_json::json!({"success": false, "message": "record_json required"})),
            )
                .into_response();
        };
        let Ok((crate_id, res)) = tokio::task::spawn_blocking(move || {
            let res = state.outbox.replay_quarantined(&crate_id, &record_json);
            if res.is_ok() {
                state.wake_persistence_worker();
            }
            (crate_id, res)
        })
        .await
        else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        return match res {
            Ok(()) => {
                axum::Json(serde_json::json!({"success": true, "action": "replayed", "crate_id": crate_id})).into_response()
            }
            Err(e) => (
                StatusCode::BAD_REQUEST,
                axum::Json(serde_json::json!({"success": false, "message": e.to_string()})),
            )
                .into_response(),
        };
    }
    if action == "acknowledge_unresolved" {
        let note = body
            .0
            .note
            .unwrap_or_else(|| "operator acknowledged unresolved quarantine".to_string());
        let Ok((crate_id, res)) = tokio::task::spawn_blocking(move || {
            let res = state
                .outbox
                .acknowledge_unresolved_quarantined(&crate_id, &note);
            if res.is_ok() {
                state.add_alert(
                    format!("Operator acknowledged unresolved outbox entry {crate_id}: {note}"),
                    "warn",
                    Some(&crate_id),
                );
            }
            (crate_id, res)
        })
        .await
        else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        return match res {
            Ok(()) => {
                axum::Json(serde_json::json!({"success": true, "action": "acknowledged_unresolved", "crate_id": crate_id})).into_response()
            }
            Err(e) => (
                StatusCode::NOT_FOUND,
                axum::Json(serde_json::json!({"success": false, "message": e.to_string()})),
            )
                .into_response(),
        };
    }
    (
        StatusCode::BAD_REQUEST,
        axum::Json(serde_json::json!({"success": false, "message": "Invalid resolution action"})),
    )
        .into_response()
}

async fn logs_hierarchy(State(state): State<Arc<AppState>>) -> Response {
    let tree = tokio::task::spawn_blocking(move || {
        if let Err(e) = state.reconcile_shift_logs_if_needed() {
            eprintln!("[Logs Hierarchy CSV Reconcile Note]: {e}");
        }
        build_logs_hierarchy(&state.cfg.logs_dir, Local::now().naive_local())
    })
    .await
    .expect("logs hierarchy task");
    axum::Json(tree).into_response()
}

#[derive(Deserialize)]
struct LogFolderQuery {
    #[serde(default)]
    month: String,
    #[serde(default)]
    week: String,
    #[serde(default)]
    day: String,
    #[serde(default)]
    shift: String,
    limit: Option<usize>,
}

async fn logs_records(
    State(state): State<Arc<AppState>>,
    Query(q): Query<LogFolderQuery>,
) -> Response {
    let limit = q.limit.unwrap_or(500).clamp(1, 2000);
    let logs_dir = state.cfg.logs_dir.clone();
    let db = state.db.clone();
    let res = tokio::task::spawn_blocking(move || {
        read_shift_folder_records(&logs_dir, &q.month, &q.week, &q.day, &q.shift, Some(&db), limit)
    })
    .await
    .expect("logs records task");

    match res {
        Some(rows) => axum::Json(rows).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({
                "success": false,
                "message": "Shift log folder not found",
            })),
        )
            .into_response(),
    }
}

const CSV_EXPORT_PAGE_SIZE: usize = 1000;
const CSV_FILE_STREAM_CHUNK_BYTES: usize = 64 * 1024;

async fn logs_export(
    State(state): State<Arc<AppState>>,
    Query(q): Query<LogFolderQuery>,
) -> Response {
    let logs_dir = state.cfg.logs_dir.clone();
    let month = q.month.clone();
    let week = q.week.clone();
    let day = q.day.clone();
    let shift = q.shift.clone();
    let Some(csv_path) = tokio::task::spawn_blocking(move || {
        resolve_shift_csv_path(&logs_dir, &month, &week, &day, &shift)
    })
    .await
    .ok()
    .flatten() else {
        return (
            StatusCode::NOT_FOUND,
            "No audit logs available for this shift folder.",
        )
            .into_response();
    };
    let filename = format!("aavin_audit_{}_{}.csv", q.day, q.shift);
    match stream_csv_file(&csv_path, &filename).await {
        Ok(resp) => resp,
        Err(_) => (
            StatusCode::NOT_FOUND,
            "No audit logs available for this shift folder.",
        )
            .into_response(),
    }
}

struct CsvPageStreamState {
    db: ProductionDB,
    shift_id: i64,
    pending_first_page: Option<Vec<(i64, CsvExportRow)>>,
    after_id: Option<i64>,
    done: bool,
}

fn encode_csv_page(
    rows: &[(i64, CsvExportRow)],
    include_header: bool,
) -> std::io::Result<Bytes> {
    let mut wtr = csv::Writer::from_writer(Vec::new());
    if include_header {
        wtr.write_record([
            "Timestamp",
            "Crate_ID",
            "Verdict",
            "Total_Packets",
            "Liters",
            "Value_Rs",
            "Breakdown",
        ])
        .map_err(std::io::Error::other)?;
    }
    for (_, r) in rows {
        wtr.write_record([
            r.created_at.as_str(),
            r.crate_id.as_str(),
            r.verdict.as_str(),
            &r.verified_packets.to_string(),
            &r.total_liters.to_string(),
            &r.total_value_rs.to_string(),
            r.breakdown_json.as_str(),
        ])
        .map_err(std::io::Error::other)?;
    }
    let bytes = wtr.into_inner().map_err(std::io::Error::other)?;
    Ok(Bytes::from(bytes))
}

async fn export_csv(State(state): State<Arc<AppState>>) -> Response {
    let shift_id = state
        .runtime
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .shift_id;
    let first_page = tokio::task::spawn_blocking({
        let db = state.db.clone();
        move || db.fetch_shift_crates_for_csv_page(Some(shift_id), None, CSV_EXPORT_PAGE_SIZE)
    })
    .await
    .ok()
    .and_then(|r| r.ok());

    let filename = format!("aavin_audit_{}.csv", Local::now().format("%Y%m%d"));
    if let Some(first_rows) = first_page
        && !first_rows.is_empty()
    {
        let initial_state = CsvPageStreamState {
            db: state.db.clone(),
            shift_id,
            pending_first_page: Some(first_rows),
            after_id: None,
            done: false,
        };
        let body_stream = stream::unfold(initial_state, |mut st| async move {
            if let Some(first_rows) = st.pending_first_page.take() {
                let is_last = first_rows.len() < CSV_EXPORT_PAGE_SIZE;
                st.after_id = first_rows.last().map(|(id, _)| *id);
                st.done = is_last || st.after_id.is_none();
                return match encode_csv_page(&first_rows, true) {
                    Ok(chunk) => Some((Ok::<Bytes, std::io::Error>(chunk), st)),
                    Err(err) => {
                        st.done = true;
                        Some((Err(err), st))
                    }
                };
            }
            if st.done {
                return None;
            }
            let db = st.db.clone();
            let shift_id = st.shift_id;
            let after_id = st.after_id;
            let page_res = tokio::task::spawn_blocking(move || {
                db.fetch_shift_crates_for_csv_page(Some(shift_id), after_id, CSV_EXPORT_PAGE_SIZE)
            })
            .await;
            match page_res {
                Ok(Ok(rows)) if rows.is_empty() => None,
                Ok(Ok(rows)) => {
                    let is_last = rows.len() < CSV_EXPORT_PAGE_SIZE;
                    st.after_id = rows.last().map(|(id, _)| *id);
                    st.done = is_last || st.after_id.is_none();
                    match encode_csv_page(&rows, false) {
                        Ok(chunk) => Some((Ok(chunk), st)),
                        Err(err) => {
                            st.done = true;
                            Some((Err(err), st))
                        }
                    }
                }
                Ok(Err(err)) => {
                    st.done = true;
                    Some((Err(std::io::Error::other(err.to_string())), st))
                }
                Err(err) => {
                    st.done = true;
                    Some((Err(std::io::Error::other(err.to_string())), st))
                }
            }
        });
        return csv_download_response(Body::from_stream(body_stream), &filename);
    }

    let flat_csv = state.cfg.logs_dir.join("audit_log.csv");
    if let Ok(resp) = stream_csv_file(&flat_csv, &filename).await {
        return resp;
    }
    (StatusCode::NOT_FOUND, "No audit logs available yet.").into_response()
}

async fn stream_csv_file(path: &Path, filename: &str) -> std::io::Result<Response> {
    let file = tokio::fs::File::open(path).await?;
    let body_stream = stream::unfold(
        Some((file, vec![0u8; CSV_FILE_STREAM_CHUNK_BYTES])),
        |state| async move {
            let (mut file, mut buf) = state?;
            match file.read(&mut buf).await {
                Ok(0) => None,
                Ok(n) => Some((
                    Ok::<Bytes, std::io::Error>(Bytes::copy_from_slice(&buf[..n])),
                    Some((file, buf)),
                )),
                Err(err) => Some((Err(err), None)),
            }
        },
    );
    Ok(csv_download_response(Body::from_stream(body_stream), filename))
}

fn csv_download_response(body: Body, filename: &str) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, disp);
    }
    (StatusCode::OK, headers, body).into_response()
}
