use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use aavin_server::{build_router, AppState, PipelineCmd, ServerConfig};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_srv_p1web_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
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

#[tokio::test]
async fn bug17_logs_hierarchy_surfaces_degraded_status_when_reconcile_or_csv_fails() {
    let data_dir = temp_data_dir("hierarchy_degraded");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.no_infer = true;

    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    // Create an unreadable path in place of audit_log.csv so both reconcile and summary hit failure
    let bad_shift = state
        .cfg
        .logs_dir
        .join("2026-12/Week-51/2026-12-15/Morning_Shift");
    fs::create_dir_all(bad_shift.join("audit_log.csv")).unwrap();
    state.mark_csv_reconcile_needed();

    let token = state.api_token().to_string();
    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mut unauth_sock = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    unauth_sock
        .write_all(b"GET /api/logs/hierarchy HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut unauth_buf = Vec::new();
    unauth_sock.read_to_end(&mut unauth_buf).await.unwrap();
    assert!(
        String::from_utf8_lossy(&unauth_buf).starts_with("HTTP/1.1 401"),
        "expected 401 for unauthenticated /api/logs/hierarchy"
    );

    let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    sock.write_all(
        format!(
            "GET /api/logs/hierarchy HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut buf = Vec::new();
    sock.read_to_end(&mut buf).await.unwrap();
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let json: serde_json::Value = serde_json::from_slice(&buf[split + 4..]).unwrap();

    assert_eq!(json["degraded"], true, "hierarchy must flag degraded=true when CSV/reconcile fails");
    assert_eq!(json["partial"], true, "hierarchy must flag partial=true when CSV/reconcile fails");

    srv.abort();
    drop(encoder);
    let _ = fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn bug20_video_feed_closes_after_idle_timeout_without_new_frames() {
    let data_dir = temp_data_dir("mjpeg_idle_close");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.no_infer = true;
    cfg.mjpeg_idle_timeout = Duration::from_millis(200);

    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    encoder.submit(BgrImage::new(64, 64, 100), Instant::now());

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    sock.write_all(b"GET /video_feed HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();

    let mut buf = Vec::new();
    let read_res = tokio::time::timeout(Duration::from_secs(2), sock.read_to_end(&mut buf)).await;
    assert!(read_res.is_ok(), "video_feed must close cleanly after mjpeg_idle_timeout elapses");
    let body = String::from_utf8_lossy(&buf);
    assert!(body.contains("Content-Type: image/jpeg"), "must have received at least the initial JPEG frame");

    srv.abort();
    drop(encoder);
    let _ = fs::remove_dir_all(&data_dir);
}
