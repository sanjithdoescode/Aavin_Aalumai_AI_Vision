use std::path::PathBuf;

use aavin_server::state::classify_network_scope;
use aavin_server::{AppState, PipelineCmd, ServerConfig, build_router};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_kiosk_test_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn real_frontend_dist() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("web_dashboard/frontend/dist")
}

async fn http_raw(port: u16, req: &str) -> (String, Vec<u8>) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect test server");
    stream.write_all(req.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http header separator");
    let headers = String::from_utf8_lossy(&buf[..split]).to_string();
    let body = buf[split + 4..].to_vec();
    (headers, body)
}

#[test]
fn classify_network_scope_distinguishes_lan_tailscale_loopback_and_other() {
    assert_eq!(classify_network_scope("192.168.1.10"), "lan");
    assert_eq!(classify_network_scope("10.0.0.5"), "lan");
    assert_eq!(classify_network_scope("172.16.4.20"), "lan");
    assert_eq!(classify_network_scope("100.89.161.55"), "tailscale");
    assert_eq!(
        classify_network_scope("fd7a:115c:a1e0::1837:134d"),
        "tailscale"
    );
    assert_eq!(classify_network_scope("127.0.0.1"), "loopback");
    assert_eq!(classify_network_scope("::1"), "loopback");
    assert_eq!(classify_network_scope("unix"), "loopback");
    assert_eq!(classify_network_scope("8.8.8.8"), "other");
}

#[tokio::test]
async fn kiosk_heartbeat_tracks_lan_vs_tailscale_and_protects_read_endpoints() {
    let data_dir = temp_data_dir("public");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.kiosk_public_reads = true;
    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    let token = state.api_token().to_string();
    let app = build_router(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<aavin_server::routes::LoginPeer>(),
        )
        .await
        .unwrap();
    });

    // Unauthenticated read of displays list must be rejected (401)
    let (hdr, _) = http_raw(
        port,
        "GET /api/kiosk/displays HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        hdr.contains("401"),
        "expected 401 for unauthenticated display list, got: {hdr}"
    );

    // Invalid client_id must be rejected (400)
    let bad_body = r#"{"client_id":"bad id with spaces!","visible":true}"#;
    let (hdr, _) = http_raw(
        port,
        &format!(
            "POST /api/kiosk/heartbeat HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_body}",
            bad_body.len()
        ),
    )
    .await;
    assert!(
        hdr.contains("400"),
        "expected 400 for invalid client_id, got: {hdr}"
    );

    // Tailscale remote operator heartbeat (behind local proxy header)
    let ts_body = r#"{"client_id":"kiosk-tailscale01","page":"/monitor","visible":true,"focused":false,"fullscreen":false,"live":true,"camera_ok":true,"kiosk_locked":false}"#;
    let (hdr, _) = http_raw(
        port,
        &format!(
            "POST /api/kiosk/heartbeat HTTP/1.1\r\nHost: localhost\r\nX-Real-IP: 100.89.161.55\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ts_body}",
            ts_body.len()
        ),
    )
    .await;
    assert!(
        hdr.contains("200"),
        "expected 200 for tailscale heartbeat, got: {hdr}"
    );

    // LAN kiosk heartbeat (active)
    let lan_body = r#"{"client_id":"kiosk-lanfloor01","page":"/monitor","visible":true,"focused":true,"fullscreen":true,"live":true,"camera_ok":true,"kiosk_locked":false}"#;
    let (hdr, _) = http_raw(
        port,
        &format!(
            "POST /api/kiosk/heartbeat HTTP/1.1\r\nHost: localhost\r\nX-Real-IP: 192.168.1.10\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{lan_body}",
            lan_body.len()
        ),
    )
    .await;
    assert!(
        hdr.contains("200"),
        "expected 200 for lan heartbeat, got: {hdr}"
    );

    // LAN kiosk hidden tab heartbeat (online, NOT active)
    let hidden_body = r#"{"client_id":"kiosk-lanhidden1","page":"/monitor","visible":false,"focused":false,"fullscreen":false,"live":true,"camera_ok":true,"kiosk_locked":false}"#;
    let (hdr, _) = http_raw(
        port,
        &format!(
            "POST /api/kiosk/heartbeat HTTP/1.1\r\nHost: localhost\r\nX-Real-IP: 192.168.1.11\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{hidden_body}",
            hidden_body.len()
        ),
    )
    .await;
    assert!(
        hdr.contains("200"),
        "expected 200 for hidden lan heartbeat, got: {hdr}"
    );

    // Authenticated read returns sorted displays with LAN first
    let (hdr, body) = http_raw(
        port,
        &format!(
            "GET /api/kiosk/displays HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(
        hdr.contains("200"),
        "expected 200 for auth display list, got: {hdr}"
    );
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let displays = json["displays"].as_array().unwrap();
    assert_eq!(displays.len(), 3);
    assert_eq!(displays[0]["client_id"], "kiosk-lanfloor01");
    assert_eq!(displays[0]["network_scope"], "lan");
    assert_eq!(displays[0]["online"], true);
    assert_eq!(displays[0]["active"], true);

    assert_eq!(displays[1]["client_id"], "kiosk-lanhidden1");
    assert_eq!(displays[1]["network_scope"], "lan");
    assert_eq!(displays[1]["online"], true);
    assert_eq!(displays[1]["active"], false);

    assert_eq!(displays[2]["client_id"], "kiosk-tailscale01");
    assert_eq!(displays[2]["network_scope"], "tailscale");
    assert_eq!(displays[2]["online"], true);
    assert_eq!(displays[2]["active"], true);

    // Diagnostics payload also exposes kiosk_displays
    let (hdr, body) = http_raw(
        port,
        &format!(
            "GET /api/v1/diagnostics HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(
        hdr.contains("200"),
        "expected 200 for diagnostics, got: {hdr}"
    );
    let diag: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(diag["kiosk_displays"].as_array().unwrap().len(), 3);

    server.abort();
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn kiosk_heartbeat_requires_auth_when_public_reads_disabled() {
    let data_dir = temp_data_dir("private");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.kiosk_public_reads = false;
    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<aavin_server::routes::LoginPeer>(),
        )
        .await
        .unwrap();
    });

    let body = r#"{"client_id":"kiosk-lanfloor01","visible":true,"live":true,"camera_ok":true}"#;
    let (hdr, _) = http_raw(
        port,
        &format!(
            "POST /api/kiosk/heartbeat HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    )
    .await;
    assert!(
        hdr.contains("401"),
        "expected 401 when kiosk_public_reads=false, got: {hdr}"
    );

    server.abort();
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn kiosk_probe_and_restart_require_auth_and_report_unconfigured() {
    let data_dir = temp_data_dir("control");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.kiosk_public_reads = true;
    cfg.kiosk_control = None;
    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    let token = state.api_token().to_string();
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<aavin_server::routes::LoginPeer>(),
        )
        .await
        .unwrap();
    });

    // Unauthenticated probe and restart must both fail with 401 even when kiosk_public_reads=true.
    let (hdr, _) = http_raw(
        port,
        "POST /api/kiosk/probe HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        hdr.contains("401"),
        "expected 401 for unauthenticated probe, got: {hdr}"
    );
    let (hdr, _) = http_raw(
        port,
        "POST /api/kiosk/restart HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        hdr.contains("401"),
        "expected 401 for unauthenticated restart, got: {hdr}"
    );

    // Authenticated probe reports configured=false cleanly.
    let (hdr, body) = http_raw(
        port,
        &format!(
            "POST /api/kiosk/probe HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(
        hdr.contains("200"),
        "expected 200 for auth probe, got: {hdr}"
    );
    let probe: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(probe["configured"], false);

    // Authenticated restart returns 503 when unconfigured.
    let (hdr, _) = http_raw(
        port,
        &format!(
            "POST /api/kiosk/restart HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(
        hdr.contains("503"),
        "expected 503 for unconfigured restart, got: {hdr}"
    );

    server.abort();
    let _ = std::fs::remove_dir_all(&data_dir);
}
