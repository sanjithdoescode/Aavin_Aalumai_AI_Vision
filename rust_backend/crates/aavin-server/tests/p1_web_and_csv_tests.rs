use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use aavin_server::{AppState, PipelineCmd, ServerConfig, build_router};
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

    let mut unauth_sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    unauth_sock
        .write_all(
            b"GET /api/logs/hierarchy HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
    let mut unauth_buf = Vec::new();
    unauth_sock.read_to_end(&mut unauth_buf).await.unwrap();
    assert!(
        String::from_utf8_lossy(&unauth_buf).starts_with("HTTP/1.1 401"),
        "expected 401 for unauthenticated /api/logs/hierarchy"
    );

    let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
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

    assert_eq!(
        json["degraded"], true,
        "hierarchy must flag degraded=true when CSV/reconcile fails"
    );
    assert_eq!(
        json["partial"], true,
        "hierarchy must flag partial=true when CSV/reconcile fails"
    );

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

    let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    sock.write_all(b"GET /video_feed HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();

    let mut buf = Vec::new();
    let read_res = tokio::time::timeout(Duration::from_secs(2), sock.read_to_end(&mut buf)).await;
    assert!(
        read_res.is_ok(),
        "video_feed must close cleanly after mjpeg_idle_timeout elapses"
    );
    let body = String::from_utf8_lossy(&buf);
    assert!(
        body.contains("Content-Type: image/jpeg"),
        "must have received at least the initial JPEG frame"
    );

    srv.abort();
    drop(encoder);
    let _ = fs::remove_dir_all(&data_dir);
}

mod r03_csv_export_tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use aavin_server::{AppState, PipelineCmd, ServerConfig, build_router};
    use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
    use crossbeam_channel::bounded;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aavin_r03_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dist = dir.join("dist");
        std::fs::create_dir_all(dist.join("assets")).unwrap();
        std::fs::write(dist.join("index.html"), b"<html>dashboard</html>").unwrap();
        std::fs::write(dist.join("monitor.html"), b"<html>monitor</html>").unwrap();
        dir
    }

    async fn http_get_auth(port: u16, path: &str, token: &str) -> (String, String) {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect test server");
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        let split = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("http header separator");
        let headers = String::from_utf8_lossy(&buf[..split]).to_string();
        let body = String::from_utf8_lossy(&buf[split + 4..]).to_string();
        (headers, body)
    }

    #[tokio::test]
    async fn r03_export_csv_returns_404_when_empty_with_stale_flat_csv_and_503_on_db_error() {
        let data_dir = make_temp_dir("export_csv");
        let dist = data_dir.join("dist");
        let mut cfg = ServerConfig::for_test(data_dir.clone(), dist);
        cfg.no_infer = true;
        let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
        let (tx, _rx) = bounded::<PipelineCmd>(16);
        let state = AppState::init(cfg, enc.hub(), tx).unwrap();
        let token = state.api_token().to_string();

        // Plant a stale unscoped flat audit_log.csv outside the shift DB to prove it is never leaked.
        std::fs::create_dir_all(&state.cfg.logs_dir).unwrap();
        std::fs::write(
            state.cfg.logs_dir.join("audit_log.csv"),
            b"Timestamp,Crate_ID\nold,STALE-CRATE-999\n",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            axum::serve(listener, build_router(Arc::clone(&state)))
                .await
                .unwrap();
        });

        let (hdr_empty, body_empty) = http_get_auth(port, "/api/export_csv", &token).await;
        assert!(
            hdr_empty.starts_with("HTTP/1.1 404"),
            "empty shift must return 404 even when logs/audit_log.csv exists: {hdr_empty}"
        );
        assert!(
            body_empty.contains("No audit logs available yet."),
            "unexpected 404 body: {body_empty}"
        );

        // Simulate DB unavailability for crates query.
        let conn = rusqlite::Connection::open(data_dir.join("aavin_production.db")).unwrap();
        conn.execute_batch("DROP TABLE crates;").unwrap();
        drop(conn);

        let (hdr_err, body_err) = http_get_auth(port, "/api/export_csv", &token).await;
        assert!(
            hdr_err.starts_with("HTTP/1.1 503"),
            "DB failure during CSV export must return 503: {hdr_err}"
        );
        assert!(
            body_err.contains("Audit database unavailable for CSV export."),
            "unexpected 503 body: {body_err}"
        );

        srv.abort();
        enc.stop();
        let _ = std::fs::remove_dir_all(&data_dir);
    }
}
