use std::convert::Infallible;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use aavin_core::CameraOption;
use aavin_store::{
    build_logs_hierarchy, free_disk_bytes, read_shift_folder_records, resolve_shift_csv_path,
};
use aavin_video::{check_cctv_online, default_cctv_rtsp, detect_hardware_cameras};
use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, Request, State};
use axum::http::header::HeaderName;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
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
use crate::state::{
    AppState, KIOSK_DISPLAY_ONLINE_TTL_MS, KioskHeartbeatInput, ManualTriggerError, PipelineCmd,
    ResetShiftError, SseEvent,
};

static UPLOAD_TMP_SEQ: AtomicU64 = AtomicU64::new(1);
const STATIC_STREAM_CHUNK_BYTES: usize = 64 * 1024;
const CSP_HEADER_VALUE: &str = "default-src 'self'; img-src 'self' data: blob:; connect-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'self'";

async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("SAMEORIGIN"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    headers.insert(
        HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP_HEADER_VALUE),
    );
    resp
}

pub fn build_router(state: Arc<AppState>) -> Router {
    let allowed_origins: Vec<HeaderValue> = state
        .cfg
        .cors_allowed_origins
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != "*")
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
        .route("/metrics", get(prometheus_metrics))
        .route("/api/auth/status", get(auth_status))
        .route("/api/auth/login", post(auth_login))
        .route("/api/auth/logout", post(auth_logout))
        .route("/api/v1/diagnostics", get(diagnostics))
        .route("/api/v1/stream", get(sse_stream))
        .route("/api/kiosk/heartbeat", post(kiosk_heartbeat))
        .route("/api/kiosk/displays", get(get_kiosk_displays))
        .route("/api/kiosk/probe", post(probe_kiosk))
        .route("/api/kiosk/restart", post(restart_kiosk))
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
        .route(
            "/api/outbox/unresolved/{crate_id}/resolve",
            post(resolve_unresolved_outbox),
        )
        .route("/api/logs/hierarchy", get(logs_hierarchy))
        .route("/api/logs/records", get(logs_records))
        .route("/api/logs/export", get(logs_export))
        .route("/api/export_csv", get(export_csv))
        .fallback(spa_fallback)
        .layer(cors)
        .layer(middleware::from_fn(security_headers_middleware))
        .with_state(state)
}

#[allow(clippy::result_large_err)]
fn require_operator_auth(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    if state.auth.is_authorized_headers(headers) {
        return Ok(());
    }
    Err(no_store_json(
        StatusCode::UNAUTHORIZED,
        serde_json::json!({
            "success": false,
            "auth_required": true,
            "message": "Operator authentication required",
        }),
    ))
}

#[allow(clippy::result_large_err)]
fn require_kiosk_read_auth(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    if state.cfg.kiosk_public_reads {
        return Ok(());
    }
    require_operator_auth(state, headers)
}

fn origin_from_referer(referer: &str) -> Option<String> {
    let trimmed = referer.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?.trim();
    if authority.is_empty() {
        return None;
    }
    Some(format!("{}://{}", scheme.to_ascii_lowercase(), authority))
}

fn is_origin_allowed_for_request(
    origin: &str,
    headers: &HeaderMap,
    cors_allowed: &[String],
) -> bool {
    let trimmed = origin.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return false;
    }
    if cors_allowed
        .iter()
        .any(|a| !a.is_empty() && a != "*" && a.eq_ignore_ascii_case(trimmed))
    {
        return true;
    }
    let Some((_, auth_part)) = trimmed.split_once("://") else {
        return false;
    };
    let origin_host = auth_part.split('/').next().unwrap_or("").trim();
    let req_host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    !origin_host.is_empty() && !req_host.is_empty() && origin_host.eq_ignore_ascii_case(req_host)
}

#[allow(clippy::result_large_err)]
fn enforce_csrf_for_browser_write(
    state: &AppState,
    headers: &HeaderMap,
    require_origin_when_no_token: bool,
) -> Result<(), Response> {
    let forbidden = || {
        (
            StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({
                "success": false,
                "message": "Cross-origin or untrusted write request rejected",
            })),
        )
            .into_response()
    };
    if let Some(sfs) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok())
        && sfs.trim().eq_ignore_ascii_case("cross-site")
    {
        let origin_ok = headers
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|o| {
                state
                    .cfg
                    .cors_allowed_origins
                    .iter()
                    .any(|a| !a.is_empty() && a != "*" && a.eq_ignore_ascii_case(o.trim()))
            });
        if !origin_ok {
            return Err(forbidden());
        }
    }
    let explicit_origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let referer_origin = headers
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok())
        .and_then(origin_from_referer);

    if let Some(ref origin) = explicit_origin {
        if !is_origin_allowed_for_request(origin, headers, &state.cfg.cors_allowed_origins) {
            return Err(forbidden());
        }
        return Ok(());
    }
    if let Some(ref ref_orig) = referer_origin {
        if !is_origin_allowed_for_request(ref_orig, headers, &state.cfg.cors_allowed_origins) {
            return Err(forbidden());
        }
        return Ok(());
    }
    if require_origin_when_no_token {
        let same_site_fetch = headers
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "same-origin" | "same-site" | "none"
                )
            });
        if !same_site_fetch {
            return Err(forbidden());
        }
    }
    Ok(())
}

#[allow(clippy::result_large_err)]
fn require_operator_write_auth(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    if state.auth.is_token_header_authorized(headers) {
        return Ok(());
    }
    if state.auth.is_cookie_authorized(headers) {
        enforce_csrf_for_browser_write(state, headers, true)?;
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

/// Transport peer identity for login rate-limiting.
/// Direct TCP sockets always key by transport IP (ignoring forwarding headers).
/// Unix domain sockets (restricted to `0660` for the local reverse proxy) may key
/// by the proxy-overwritten `X-Real-IP` header when it parses as a valid `IpAddr`.
#[derive(Clone, Debug)]
pub enum LoginPeer {
    Tcp(std::net::IpAddr),
    Unix,
}

impl
    axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, tokio::net::TcpListener>>
    for LoginPeer
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, tokio::net::TcpListener>) -> Self {
        Self::Tcp(stream.remote_addr().ip())
    }
}

impl
    axum::extract::connect_info::Connected<
        axum::serve::IncomingStream<'_, tokio::net::UnixListener>,
    > for LoginPeer
{
    fn connect_info(_: axum::serve::IncomingStream<'_, tokio::net::UnixListener>) -> Self {
        Self::Unix
    }
}

fn resolve_login_rate_limit_key(peer: Option<&LoginPeer>, headers: &HeaderMap) -> String {
    match peer {
        Some(LoginPeer::Tcp(ip)) => ip.to_string(),
        Some(LoginPeer::Unix) => {
            let mut values = headers.get_all("x-real-ip").iter();
            match (values.next(), values.next()) {
                (Some(val), None) => val
                    .to_str()
                    .ok()
                    .and_then(|raw| raw.trim().parse::<std::net::IpAddr>().ok())
                    .map_or_else(|| "unix".to_string(), |ip| ip.to_string()),
                _ => "unix".to_string(),
            }
        }
        None => "direct".to_string(),
    }
}

fn no_store_json<T: serde::Serialize>(status: StatusCode, body: T) -> Response {
    let mut resp = (status, axum::Json(body)).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store, must-revalidate"),
    );
    resp
}

async fn auth_status(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let authed = state.auth.is_authorized_headers(&headers);
    no_store_json(
        StatusCode::OK,
        serde_json::json!({
            "authenticated": authed,
            "auth_required": true,
            "kiosk_public_reads": state.cfg.kiosk_public_reads,
        }),
    )
}

#[derive(Deserialize, Default)]
struct AuthLoginBody {
    token: Option<String>,
}

async fn auth_login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<LoginPeer>>>,
    body: Option<axum::Json<AuthLoginBody>>,
) -> Response {
    if let Err(resp) = enforce_csrf_for_browser_write(&state, &headers, false) {
        return resp;
    }
    let login_peer = peer.as_ref().map(|p| &p.0.0);
    let key = resolve_login_rate_limit_key(login_peer, &headers);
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

async fn auth_logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let uses_cookie = state.auth.is_cookie_authorized(&headers);
    if !state.auth.is_token_header_authorized(&headers)
        && let Err(resp) = enforce_csrf_for_browser_write(&state, &headers, uses_cookie)
    {
        return resp;
    }
    let mut resp = (
        StatusCode::OK,
        axum::Json(serde_json::json!({
            "success": true,
            "authenticated": false,
        })),
    )
        .into_response();
    let cleared = OperatorAuth::clear_session_cookie();
    if let Ok(v) = HeaderValue::from_str(&cleared) {
        resp.headers_mut().insert(header::SET_COOKIE, v);
    }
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
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let root_canon = tokio::fs::canonicalize(root).await.ok()?;
    let target = tokio::fs::canonicalize(root_canon.join(rel)).await.ok()?;
    if !target.starts_with(&root_canon) || !is_file_async(&target).await {
        return None;
    }
    Some(target)
}

fn stream_open_file_body<G>(file: tokio::fs::File, guard: G) -> Body
where
    G: Send + 'static,
{
    let body_stream = stream::unfold(
        Some((file, vec![0u8; STATIC_STREAM_CHUNK_BYTES], guard)),
        |state| async move {
            let (mut file, mut buf, guard) = state?;
            match file.read(&mut buf).await {
                Ok(0) => None,
                Ok(n) => {
                    let chunk = Bytes::copy_from_slice(&buf[..n]);
                    Some((Ok::<Bytes, std::io::Error>(chunk), Some((file, buf, guard))))
                }
                Err(e) => Some((Err(e), None)),
            }
        },
    );
    Body::from_stream(body_stream)
}

async fn serve_file_with_cache(path: PathBuf, cache_control: &'static str) -> Response {
    let Ok(file) = tokio::fs::File::open(&path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(meta) = file.metadata().await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !meta.is_file() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    let mut headers = HeaderMap::new();
    if let Ok(v) = HeaderValue::from_str(mime.as_ref()) {
        headers.insert(header::CONTENT_TYPE, v);
    }
    if let Ok(len) = HeaderValue::from_str(&meta.len().to_string()) {
        headers.insert(header::CONTENT_LENGTH, len);
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    (StatusCode::OK, headers, stream_open_file_body(file, ())).into_response()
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
        (
            StatusCode::NOT_FOUND,
            "frontend dist monitor.html not found",
        )
            .into_response()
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

async fn video_feed(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_kiosk_read_auth(&state, &headers) {
        return resp;
    }
    let sub = state.jpeg_hub.subscribe();
    let shutdown_rx = state.shutdown_tx.subscribe();
    let idle_timeout = state.cfg.mjpeg_idle_timeout;
    let stream = stream::unfold(
        (sub, shutdown_rx, idle_timeout),
        |(mut sub, mut shutdown_rx, idle_timeout)| async move {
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
                    _ = tokio::time::sleep(idle_timeout) => {
                        return None;
                    }
                    frame = sub.recv() => {
                        let frame = frame?;
                        return Some((
                            Ok::<Bytes, Infallible>(frame.multipart_chunk),
                            (sub, shutdown_rx, idle_timeout),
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

async fn sse_stream(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_kiosk_read_auth(&state, &headers) {
        return resp;
    }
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
                                return Some((Ok(Event::default().event("tick").data(&*data)), (rx, shutdown_rx, None)));
                            }
                            Ok(SseEvent::Crate(data)) => {
                                return Some((Ok(Event::default().event("crate").data(&*data)), (rx, shutdown_rx, None)));
                            }
                            Ok(SseEvent::Alert(data)) => {
                                return Some((Ok(Event::default().event("alert").data(&*data)), (rx, shutdown_rx, None)));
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
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        )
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
    let state_bg = state.clone();
    let res = tokio::time::timeout(
        Duration::from_millis(500),
        tokio::task::spawn_blocking(move || state_bg.build_health_payload()),
    )
    .await;
    match res {
        Ok(Ok((healthy, payload))) => {
            let code = if healthy {
                StatusCode::OK
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            };
            (code, axum::Json(payload)).into_response()
        }
        Ok(Err(_)) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        Err(_) => {
            let shutting_down = state
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire);
            (
                StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(serde_json::json!({
                    "status": "degraded",
                    "ready": false,
                    "live": !shutting_down,
                    "health_timed_out": true,
                })),
            )
                .into_response()
        }
    }
}

async fn diagnostics(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    match tokio::task::spawn_blocking(move || state.build_diagnostics_payload()).await {
        Ok(data) => no_store_json(StatusCode::OK, data),
        Err(_) => no_store_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            serde_json::json!({
                "success": false,
                "error": "Diagnostics collection failed.",
            }),
        ),
    }
}

#[derive(Deserialize)]
struct KioskHeartbeatBody {
    client_id: String,
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    visible: bool,
    #[serde(default)]
    focused: bool,
    #[serde(default)]
    fullscreen: bool,
    #[serde(default)]
    live: bool,
    #[serde(default)]
    camera_ok: bool,
    #[serde(default)]
    kiosk_locked: bool,
}

fn resolve_display_client_ip(
    peer: Option<&axum::Extension<axum::extract::ConnectInfo<LoginPeer>>>,
    headers: &HeaderMap,
) -> String {
    let raw_peer = peer
        .map(|axum::Extension(axum::extract::ConnectInfo(LoginPeer(ip)))| ip.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let is_local_proxy = raw_peer == "unix"
        || raw_peer
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    // Forwarding headers are ONLY inspected as an informational label behind a local reverse proxy.
    // They are never used for authentication or authorization.
    if is_local_proxy {
        if let Some(real_ip) = headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| s.parse::<std::net::IpAddr>().is_ok())
        {
            return real_ip.to_string();
        }
        if let Some(fwd) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(',').next())
            .map(str::trim)
            .filter(|s| s.parse::<std::net::IpAddr>().is_ok())
        {
            return fwd.to_string();
        }
    }
    raw_peer
}

fn sanitize_kiosk_client_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(trimmed.to_string())
}

async fn kiosk_heartbeat(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<LoginPeer>>>,
    body: Option<axum::Json<KioskHeartbeatBody>>,
) -> Response {
    if let Err(resp) = require_kiosk_read_auth(&state, &headers) {
        return resp;
    }
    let uses_cookie = state.auth.is_cookie_authorized(&headers);
    if !state.auth.is_token_header_authorized(&headers)
        && let Err(resp) = enforce_csrf_for_browser_write(&state, &headers, uses_cookie)
    {
        return resp;
    }
    let Some(axum::Json(payload)) = body else {
        return no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({
                "success": false,
                "message": "Invalid kiosk heartbeat payload",
            }),
        );
    };
    let Some(client_id) = sanitize_kiosk_client_id(&payload.client_id) else {
        return no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({
                "success": false,
                "message": "Invalid client_id (expected 1-64 alphanumeric, '-' or '_' characters)",
            }),
        );
    };
    let page = payload
        .page
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(64).collect::<String>())
        .unwrap_or_else(|| "/monitor".to_string());
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().chars().take(200).collect::<String>())
        .unwrap_or_default();
    let client_ip = resolve_display_client_ip(peer.as_ref(), &headers);

    state.record_kiosk_heartbeat(
        client_ip,
        user_agent,
        KioskHeartbeatInput {
            client_id,
            page,
            visible: payload.visible,
            focused: payload.focused,
            fullscreen: payload.fullscreen,
            live: payload.live,
            camera_ok: payload.camera_ok,
            kiosk_locked: payload.kiosk_locked,
        },
    );
    no_store_json(StatusCode::OK, serde_json::json!({ "success": true }))
}

async fn get_kiosk_displays(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    no_store_json(
        StatusCode::OK,
        serde_json::json!({
            "online_ttl_ms": KIOSK_DISPLAY_ONLINE_TTL_MS,
            "kiosk_control_configured": state.cfg.kiosk_control.is_some(),
            "kiosk_target_host": state.cfg.kiosk_control.as_ref().map(|c| c.host.clone()),
            "displays": state.list_kiosk_displays(),
        }),
    )
}

async fn probe_kiosk(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_write_auth(&state, &headers) {
        return resp;
    }
    let Some(ref cfg) = state.cfg.kiosk_control else {
        return no_store_json(
            StatusCode::OK,
            aavin_core::KioskProbeResult {
                configured: false,
                target_host: None,
                host_reachable: false,
                ssh_ok: false,
                chromium_running: false,
                tab_count: 0,
                display_open: false,
                server_reachable_from_kiosk: false,
                message: "Remote kiosk control is not configured on the server.".to_string(),
            },
        );
    };
    let _guard = state.kiosk_control_lock.lock().await;
    let res = crate::kiosk_control::probe_kiosk_remote(cfg).await;
    no_store_json(StatusCode::OK, res)
}

async fn restart_kiosk(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_write_auth(&state, &headers) {
        return resp;
    }
    let Some(ref cfg) = state.cfg.kiosk_control else {
        return no_store_json(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({
                "success": false,
                "configured": false,
                "message": "Remote kiosk control is not configured on the server.",
            }),
        );
    };
    let Ok(_guard) = state.kiosk_control_lock.try_lock() else {
        return no_store_json(
            StatusCode::TOO_MANY_REQUESTS,
            serde_json::json!({
                "success": false,
                "configured": true,
                "message": "Another kiosk check or restart is already in progress.",
            }),
        );
    };
    {
        let last = state
            .kiosk_last_restart
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = *last {
            let elapsed = prev.elapsed();
            if elapsed < crate::kiosk_control::KIOSK_RESTART_COOLDOWN {
                let wait_s = crate::kiosk_control::KIOSK_RESTART_COOLDOWN
                    .saturating_sub(elapsed)
                    .as_secs()
                    .max(1);
                return no_store_json(
                    StatusCode::TOO_MANY_REQUESTS,
                    serde_json::json!({
                        "success": false,
                        "configured": true,
                        "message": format!("Please wait {wait_s}s before restarting the kiosk again."),
                    }),
                );
            }
        }
    }
    {
        let mut last = state
            .kiosk_last_restart
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *last = Some(std::time::Instant::now());
    }
    let res = crate::kiosk_control::restart_kiosk_remote(cfg).await;
    let status = if res.success {
        StatusCode::OK
    } else {
        StatusCode::BAD_GATEWAY
    };
    no_store_json(status, res)
}

async fn prometheus_metrics(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    let body = state.render_prometheus_metrics();
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    resp_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store, must-revalidate"),
    );
    (StatusCode::OK, resp_headers, body).into_response()
}

async fn get_stats(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_kiosk_read_auth(&state, &headers) {
        return resp;
    }
    no_store_json(StatusCode::OK, state.build_stats_payload())
}

async fn get_crates(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_kiosk_read_auth(&state, &headers) {
        return resp;
    }
    let crates: Vec<_> = {
        let rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.recent_crates.iter().cloned().collect()
    };
    no_store_json(StatusCode::OK, crates)
}

async fn get_alerts(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_kiosk_read_auth(&state, &headers) {
        return resp;
    }
    let alerts: Vec<_> = {
        let rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.alerts.iter().cloned().collect()
    };
    no_store_json(StatusCode::OK, alerts)
}

async fn get_cameras(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    let active_cam = {
        let rt = state.runtime.lock().unwrap_or_else(|e| e.into_inner());
        rt.camera_index.clone()
    };
    let upload_dir = state.cfg.upload_dir.clone();
    let cameras_res = tokio::task::spawn_blocking(move || {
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
    .await;
    match cameras_res {
        Ok(cameras) => no_store_json(StatusCode::OK, cameras),
        Err(_) => no_store_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            serde_json::json!({
                "success": false,
                "error": "Camera enumeration failed.",
            }),
        ),
    }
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

fn upload_dir_bytes_total(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut sum = 0u64;
    for entry in rd.flatten() {
        let p = entry.path();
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

async fn upload_dir_bytes_total_async(dir: PathBuf) -> u64 {
    tokio::task::spawn_blocking(move || upload_dir_bytes_total(&dir))
        .await
        .unwrap_or(0)
}

fn probe_uploaded_video_before_publish(path: &Path, timeout: Duration) -> Result<(), String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height",
            "-of",
            "json",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("ffprobe failed to start: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "missing ffprobe stdout".to_string())?;
    let reader_handle = std::thread::spawn(move || {
        let mut s = String::new();
        let mut r = stdout;
        let _ = r.read_to_string(&mut s);
        s
    });
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader_handle.join();
                    return Err("Uploaded video probe timed out".to_string());
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader_handle.join();
                return Err(format!("ffprobe wait failed: {e}"));
            }
        }
    };
    let out = reader_handle.join().unwrap_or_default();
    if !status.success() {
        return Err("Uploaded file is not a valid readable video".to_string());
    }
    let json: serde_json::Value = serde_json::from_str(&out)
        .map_err(|_| "Uploaded file is not a valid readable video".to_string())?;
    let valid_stream = json
        .get("streams")
        .and_then(|s| s.as_array())
        .and_then(|arr| arr.first())
        .is_some_and(|st| {
            let codec_ok = st
                .get("codec_name")
                .and_then(|v| v.as_str())
                .is_some_and(|c| !c.trim().is_empty());
            let w_ok = st.get("width").and_then(|v| v.as_i64()).unwrap_or(0) > 0;
            let h_ok = st.get("height").and_then(|v| v.as_i64()).unwrap_or(0) > 0;
            codec_ok && w_ok && h_ok
        });
    if !valid_stream {
        return Err("Uploaded file contains no valid video stream".to_string());
    }
    Ok(())
}

fn publish_unique_upload_file(
    upload_dir: &Path,
    tmp_path: &Path,
    clean_name: &str,
    active_cam: &str,
) -> Result<String, String> {
    let active_file_val = format!("file:{clean_name}");
    let base_target = upload_dir.join(clean_name);
    if !base_target.exists() && active_cam != active_file_val {
        match std::fs::hard_link(tmp_path, &base_target) {
            Ok(()) => {
                let _ = std::fs::remove_file(tmp_path);
                return Ok(clean_name.to_string());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
                std::fs::rename(tmp_path, &base_target)
                    .map_err(|re| format!("rename failed: {re}"))?;
                return Ok(clean_name.to_string());
            }
            Err(e) => return Err(format!("publish failed: {e}")),
        }
    }

    let p = Path::new(clean_name);
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("upload");
    let ext = p
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("mp4");

    for _ in 0..16 {
        let seq = UPLOAD_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let candidate_name = format!("{stem}_{nanos}_{seq:04x}.{ext}");
        let candidate_path = upload_dir.join(&candidate_name);
        match std::fs::hard_link(tmp_path, &candidate_path) {
            Ok(()) => {
                let _ = std::fs::remove_file(tmp_path);
                return Ok(candidate_name);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
                std::fs::rename(tmp_path, &candidate_path)
                    .map_err(|re| format!("rename failed: {re}"))?;
                return Ok(candidate_name);
            }
            Err(e) => return Err(format!("publish failed: {e}")),
        }
    }
    Err("Could not allocate unique upload filename".to_string())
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
    if let Err(resp) = require_operator_write_auth(&state, &headers) {
        return resp;
    }
    let advertised_len = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    if let Some(len) = advertised_len
        && len > MAX_UPLOAD_BYTES as u64 + 65_536
    {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            axum::Json(serde_json::json!({
                "success": false,
                "message": "Uploaded video exceeds 512 MiB limit",
            })),
        )
            .into_response();
    }
    // Serialize quota accounting and publish, without queuing extra request bodies.
    let Ok(upload_guard) = state.upload_lock.try_lock() else {
        return (
            StatusCode::CONFLICT,
            axum::Json(serde_json::json!({
                "success": false, "message": "Another upload is in progress"
            })),
        )
            .into_response();
    };
    let mut saved_name: Option<String> = None;
    let total_deadline = tokio::time::Instant::now() + state.cfg.upload_total_timeout;

    while let Some(next_field_res) = {
        let now = tokio::time::Instant::now();
        let wait = state
            .cfg
            .upload_chunk_timeout
            .min(total_deadline.saturating_duration_since(now));
        if wait.is_zero() {
            return (
                StatusCode::REQUEST_TIMEOUT,
                axum::Json(serde_json::json!({
                    "success": false,
                    "message": "Upload timed out before receiving video header",
                })),
            )
                .into_response();
        }
        match tokio::time::timeout(wait, multipart.next_field()).await {
            Ok(Ok(opt)) => opt,
            Ok(Err(_)) => None,
            Err(_) => {
                return (
                    StatusCode::REQUEST_TIMEOUT,
                    axum::Json(serde_json::json!({
                        "success": false,
                        "message": "Upload timed out waiting for multipart field",
                    })),
                )
                    .into_response();
            }
        }
    } {
        let mut field = next_field_res;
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
        if !matches!(
            ext.as_str(),
            "mp4" | "avi" | "mov" | "mkv" | "webm" | "ts" | "m4v"
        ) {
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

        let base_dir_used = upload_dir_bytes_total_async(state.cfg.upload_dir.clone()).await;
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
            let now = tokio::time::Instant::now();
            let step_timeout = state
                .cfg
                .upload_chunk_timeout
                .min(total_deadline.saturating_duration_since(now));
            if step_timeout.is_zero() {
                drop(file);
                let _ = tokio::fs::remove_file(&tmp).await;
                partial.disarm();
                return (
                    StatusCode::REQUEST_TIMEOUT,
                    axum::Json(serde_json::json!({
                        "success": false,
                        "message": "Upload exceeded total timeout",
                    })),
                )
                    .into_response();
            }
            match tokio::time::timeout(step_timeout, field.chunk()).await {
                Ok(Ok(Some(chunk))) => {
                    total += chunk.len();
                    if total > MAX_UPLOAD_BYTES {
                        drop(file);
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
                    if total as u64 > available
                        || base_dir_used.saturating_add(total as u64)
                            > state.cfg.max_upload_dir_bytes
                    {
                        drop(file);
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
                        drop(file);
                        let _ = tokio::fs::remove_file(&tmp).await;
                        partial.disarm();
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            axum::Json(serde_json::json!({ "success": false, "message": format!("write failed: {e}") })),
                        )
                            .into_response();
                    }
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    drop(file);
                    let _ = tokio::fs::remove_file(&tmp).await;
                    partial.disarm();
                    return (
                        StatusCode::BAD_REQUEST,
                        axum::Json(serde_json::json!({ "success": false, "message": format!("upload stream error: {e}") })),
                    )
                        .into_response();
                }
                Err(_) => {
                    drop(file);
                    let _ = tokio::fs::remove_file(&tmp).await;
                    partial.disarm();
                    return (
                        StatusCode::REQUEST_TIMEOUT,
                        axum::Json(serde_json::json!({
                            "success": false,
                            "message": "Upload timed out waiting for data",
                        })),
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
            drop(file);
            let _ = tokio::fs::remove_file(&tmp).await;
            partial.disarm();
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(serde_json::json!({ "success": false, "message": format!("flush failed: {e}") })),
            )
                .into_response();
        }
        drop(file);

        let tmp_for_probe = tmp.clone();
        let probe_res = tokio::task::spawn_blocking(move || {
            probe_uploaded_video_before_publish(&tmp_for_probe, Duration::from_secs(3))
        })
        .await;
        match probe_res {
            Ok(Ok(())) => {}
            Ok(Err(msg)) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                partial.disarm();
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(serde_json::json!({
                        "success": false,
                        "message": msg,
                    })),
                )
                    .into_response();
            }
            Err(_) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                partial.disarm();
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    axum::Json(serde_json::json!({
                        "success": false,
                        "message": "Media validation worker failed",
                    })),
                )
                    .into_response();
            }
        }

        let active_cam = state
            .runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .camera_index
            .clone();
        let up_dir = state.cfg.upload_dir.clone();
        let tmp_for_pub = tmp.clone();
        let clean_for_pub = clean.clone();
        let pub_res = tokio::task::spawn_blocking(move || {
            publish_unique_upload_file(&up_dir, &tmp_for_pub, &clean_for_pub, &active_cam)
        })
        .await;
        match pub_res {
            Ok(Ok(final_name)) => {
                partial.disarm();
                saved_name = Some(final_name);
                break;
            }
            Ok(Err(msg)) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                partial.disarm();
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    axum::Json(serde_json::json!({ "success": false, "message": msg })),
                )
                    .into_response();
            }
            Err(_) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                partial.disarm();
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    axum::Json(serde_json::json!({ "success": false, "message": "Upload publish worker failed" })),
                )
                    .into_response();
            }
        }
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

struct SwitchCancelGuard {
    state_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    defused: bool,
}

impl Drop for SwitchCancelGuard {
    fn drop(&mut self) {
        if !self.defused {
            self.state_flag.store(true, Ordering::Release);
        }
    }
}

pub async fn send_switch_source_now(state: &AppState, source: String) -> (bool, String) {
    let (generation, rrx, cancel_flag) =
        match state.reserve_and_send_switch_source(source, Duration::from_secs(5)) {
            Ok(ok) => ok,
            Err(err_resp) => return err_resp,
        };
    let mut cancel_guard = SwitchCancelGuard {
        state_flag: cancel_flag,
        defused: false,
    };
    match tokio::task::spawn_blocking(move || rrx.recv_timeout(Duration::from_secs(5))).await {
        Ok(Ok(Ok(msg))) => {
            cancel_guard.defused = true;
            state.clear_switch_token(generation);
            (true, msg)
        }
        Ok(Ok(Err(msg))) => {
            cancel_guard.defused = true;
            state.clear_switch_token(generation);
            (false, msg)
        }
        _ => (false, "Timed out switching camera source".to_string()),
    }
}

async fn send_switch_source(state: &AppState, source: String) -> (bool, String) {
    send_switch_source_now(state, source).await
}

async fn trigger_crate(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_write_auth(&state, &headers) {
        return resp;
    }
    let Ok(result) = tokio::task::spawn_blocking(move || state.trigger_manual_inspection()).await
    else {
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
    if let Err(resp) = require_operator_write_auth(&state, &headers) {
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
        Err(ResetShiftError::Busy(msg)) => (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(serde_json::json!({
                "success": false,
                "message": format!("Shift reset deferred: {msg}"),
            })),
        )
            .into_response(),
        Err(ResetShiftError::Internal(e)) => (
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
    if let Err(resp) = require_operator_write_auth(&state, &headers) {
        return resp;
    }
    let _settings_guard = state.settings_lock.lock().await;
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
    let rounded_roi = data
        .roi_margin
        .map(|m| aavin_core::py_round(m.clamp(0.08, 0.35), 4));
    if let Some(rm) = rounded_roi {
        pairs_owned.push(("roi_margin", format!("{rm:.4}")));
    }
    if !pairs_owned.is_empty() {
        let db = state.db.clone();
        let persist_res = tokio::task::spawn_blocking(move || {
            let refs: Vec<(&str, &str)> =
                pairs_owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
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
        if let Some(rm) = rounded_roi {
            rt.roi_margin = rm;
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
    let Ok(Ok((q, u))) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        Ok((
            state.outbox.list_quarantined()?,
            state.outbox.list_unresolved_exits()?,
        ))
    })
    .await
    else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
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
    if let Err(resp) = require_operator_write_auth(&state, &headers) {
        return resp;
    }
    let action = body.action.trim().to_ascii_lowercase();
    if action == "replay" {
        let Some(record_json) = body.0.record_json else {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(
                    serde_json::json!({"success": false, "message": "record_json required"}),
                ),
            )
                .into_response();
        };
        let Ok((crate_id, res)) = tokio::task::spawn_blocking(move || {
            let res = state.replay_quarantined_entry(&crate_id, &record_json);
            (crate_id, res)
        })
        .await
        else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        return match res {
            Ok(()) => axum::Json(
                serde_json::json!({"success": true, "action": "replayed", "crate_id": crate_id}),
            )
            .into_response(),
            Err(e) => {
                let msg = e.to_string();
                let status = if msg.contains("inspection journal full") {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::BAD_REQUEST
                };
                (
                    status,
                    axum::Json(serde_json::json!({"success": false, "message": msg})),
                )
                    .into_response()
            }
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
                    format!("Operator acknowledged unresolved outbox entry {crate_id}"),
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

async fn resolve_unresolved_outbox(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(crate_id): AxumPath<String>,
    body: axum::Json<ResolveQuarantineBody>,
) -> Response {
    if let Err(resp) = require_operator_write_auth(&state, &headers) {
        return resp;
    }
    let action = body.action.trim().to_ascii_lowercase();
    if action == "replay" {
        let repaired_json = body.0.record_json;
        let Ok((crate_id, res)) = tokio::task::spawn_blocking(move || {
            let res = state.replay_unresolved_entry(&crate_id, repaired_json.as_deref());
            (crate_id, res)
        })
        .await
        else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        return match res {
            Ok(()) => axum::Json(
                serde_json::json!({"success": true, "action": "replayed", "crate_id": crate_id}),
            )
            .into_response(),
            Err(e) => {
                let msg = e.to_string();
                let status = if msg.contains("inspection journal full") {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::BAD_REQUEST
                };
                (
                    status,
                    axum::Json(serde_json::json!({"success": false, "message": msg})),
                )
                    .into_response()
            }
        };
    }
    if action == "acknowledge_unresolved" {
        let note = body
            .0
            .note
            .unwrap_or_else(|| "operator acknowledged unresolved exit".to_string());
        let Ok((crate_id, res)) = tokio::task::spawn_blocking(move || {
            let res = state.outbox.acknowledge_unresolved_exit(&crate_id, &note);
            if res.is_ok() {
                state.add_alert(
                    format!("Operator acknowledged unresolved exit {crate_id}"),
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
            Ok(()) => axum::Json(serde_json::json!({
                "success": true,
                "action": "acknowledged_unresolved",
                "crate_id": crate_id
            }))
            .into_response(),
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

async fn logs_hierarchy(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    match tokio::task::spawn_blocking(move || {
        let reconcile_err = state
            .reconcile_shift_logs_if_needed()
            .err()
            .map(|e| e.to_string());
        let mut tree = build_logs_hierarchy(&state.cfg.logs_dir, Local::now().naive_local());
        if let Some(err) = reconcile_err {
            eprintln!("[Logs Hierarchy CSV Reconcile Note]: {err}");
            tree.degraded = true;
            tree.partial = true;
            tree.error_count += 1;
            tree.reconcile_error = Some(err.clone());
            tree.errors
                .push(format!("Shift CSV reconcile failed: {err}"));
        }
        if tree.degraded || tree.partial {
            state.mark_csv_reconcile_needed();
        }
        tree
    })
    .await
    {
        Ok(tree) => no_store_json(StatusCode::OK, tree),
        Err(_) => no_store_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            serde_json::json!({
                "success": false,
                "error": "Failed to load shift log hierarchy.",
            }),
        ),
    }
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
    headers: HeaderMap,
    Query(q): Query<LogFolderQuery>,
) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    let limit = q.limit.unwrap_or(500).clamp(1, 2000);
    let logs_dir = state.cfg.logs_dir.clone();
    let db = state.db.clone();
    let res = match tokio::task::spawn_blocking(move || {
        read_shift_folder_records(
            &logs_dir,
            &q.month,
            &q.week,
            &q.day,
            &q.shift,
            Some(&db),
            limit,
        )
    })
    .await
    {
        Ok(res) => res,
        Err(_) => {
            return no_store_json(
                StatusCode::INTERNAL_SERVER_ERROR,
                serde_json::json!({
                    "success": false,
                    "error": "Failed to read shift log records.",
                }),
            );
        }
    };

    match res {
        Some(rows) => {
            let data: Vec<_> = rows
                .into_iter()
                .map(|row| {
                    let unknown = row.raw_optical_packets == -1 && row.db_row_id.is_none();
                    let from_index = row.overlap_note == "Recovered from shift count index.";
                    let mut item = serde_json::json!(row);
                    if from_index {
                        item["count_provenance"] = "shift_index".into();
                    }
                    if unknown {
                        item["raw_optical_packets"] = serde_json::Value::Null;
                        item["is_compensated"] = serde_json::Value::Null;
                        item["count_provenance"] = "legacy_csv".into();
                    }
                    item
                })
                .collect();
            no_store_json(StatusCode::OK, data)
        }
        None => no_store_json(
            StatusCode::NOT_FOUND,
            serde_json::json!({
                "success": false,
                "message": "Shift log folder not found",
            }),
        ),
    }
}

async fn logs_export(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<LogFolderQuery>,
) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    let permit = match tokio::time::timeout(
        Duration::from_millis(250),
        Arc::clone(&state.export_semaphore).acquire_owned(),
    )
    .await
    {
        Ok(Ok(p)) => p,
        _ => return export_busy_response(),
    };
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
    match stream_csv_file_response(&csv_path, &filename, permit).await {
        Ok(resp) => resp,
        Err(()) => (
            StatusCode::NOT_FOUND,
            "No audit logs available for this shift folder.",
        )
            .into_response(),
    }
}

async fn export_csv(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_operator_auth(&state, &headers) {
        return resp;
    }
    let permit = match tokio::time::timeout(
        Duration::from_millis(250),
        Arc::clone(&state.export_semaphore).acquire_owned(),
    )
    .await
    {
        Ok(Ok(p)) => p,
        _ => return export_busy_response(),
    };
    let shift_id = state
        .runtime
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .shift_id;
    let db = state.db.clone();
    let max_id = match tokio::task::spawn_blocking(move || db.max_crate_rowid(Some(shift_id))).await
    {
        Ok(Ok(max_id)) => max_id,
        Ok(Err(_)) | Err(_) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "Audit database unavailable for CSV export.",
            )
                .into_response();
        }
    };

    let filename = format!("aavin_audit_{}.csv", Local::now().format("%Y%m%d"));
    let Some(max_id) = max_id else {
        drop(permit);
        return (StatusCode::NOT_FOUND, "No audit logs available yet.").into_response();
    };

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let stream_db = state.db.clone();
    tokio::spawn(async move {
        let _permit = permit;
        let mut header_wtr = csv::Writer::from_writer(Vec::with_capacity(128));
        if header_wtr
            .write_record([
                "Timestamp",
                "Crate_ID",
                "Verdict",
                "Total_Packets",
                "Liters",
                "Value_Rs",
                "Breakdown",
            ])
            .is_err()
        {
            return;
        }
        let Ok(hdr_bytes) = header_wtr.into_inner() else {
            return;
        };
        if tx.send(Ok(Bytes::from(hdr_bytes))).await.is_err() {
            return;
        }

        let mut after_id = 0i64;
        while after_id < max_id && !tx.is_closed() {
            let db_page = stream_db.clone();
            let page_res = tokio::task::spawn_blocking(move || {
                let page =
                    db_page.fetch_crates_export_page(Some(shift_id), after_id, max_id, 256)?;
                if page.is_empty() {
                    return Ok::<(i64, Option<Vec<u8>>), anyhow::Error>((max_id, None));
                }
                let next_after = page.last().map(|(id, _)| *id).unwrap_or(max_id);
                let mut wtr = csv::Writer::from_writer(Vec::with_capacity(page.len() * 192));
                for (_, r) in page {
                    wtr.write_record([
                        r.created_at,
                        r.crate_id,
                        r.verdict,
                        r.verified_packets.to_string(),
                        r.total_liters.to_string(),
                        r.total_value_rs.to_string(),
                        r.breakdown_json,
                    ])?;
                }
                Ok((next_after, Some(wtr.into_inner()?)))
            })
            .await;

            match page_res {
                Ok(Ok((next_after, Some(chunk)))) => {
                    after_id = next_after;
                    if tx.send(Ok(Bytes::from(chunk))).await.is_err() {
                        break;
                    }
                }
                Ok(Ok((_, None))) => break,
                Ok(Err(e)) => {
                    let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                    break;
                }
                Err(e) => {
                    let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                    break;
                }
            }
        }
    });

    let body_stream = stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    csv_stream_response(Body::from_stream(body_stream), &filename)
}

fn export_busy_response() -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    (
        StatusCode::SERVICE_UNAVAILABLE,
        headers,
        "Concurrent CSV export capacity reached; retry shortly.",
    )
        .into_response()
}

async fn stream_csv_file_response(
    path: &Path,
    filename: &str,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Result<Response, ()> {
    let file = tokio::fs::File::open(path).await.map_err(|_| ())?;
    Ok(csv_stream_response(
        stream_open_file_body(file, permit),
        filename,
    ))
}

fn csv_stream_response(body: Body, filename: &str) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store, must-revalidate"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, disp);
    }
    (StatusCode::OK, headers, body).into_response()
}
