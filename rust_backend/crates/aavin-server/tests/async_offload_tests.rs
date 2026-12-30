use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use aavin_server::telemetry::GpuSample;
use aavin_server::{AppState, PipelineCmd, ServerConfig, SseEvent, build_router, spawn_gpu_poller};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_offload_{tag}_{}_{}",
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

async fn http_get(port: u16, path: &str) -> (String, Vec<u8>) {
    http_raw(
        port,
        &format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
    )
    .await
}

async fn http_get_auth(port: u16, path: &str, token: &str) -> (String, Vec<u8>) {
    http_raw(
        port,
        &format!(
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await
}

async fn http_post_json_auth(port: u16, path: &str, json: &str, token: &str) -> (String, Vec<u8>) {
    http_raw(
        port,
        &format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
            json.len()
        ),
    )
    .await
}

fn setup_fake_dist(root: &Path) -> PathBuf {
    let dist = root.join("dist");
    let assets = dist.join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(dist.join("index.html"), b"<html>index</html>").unwrap();
    std::fs::write(dist.join("monitor.html"), b"<html>monitor</html>").unwrap();
    std::fs::write(dist.join("favicon.ico"), b"icon-bytes").unwrap();
    std::fs::write(assets.join("app.js"), b"console.log('ok');").unwrap();
    dist
}

fn quarantine_one_entry(data_dir: &Path, state: &AppState, crate_id: &str) {
    let conn = rusqlite::Connection::open(data_dir.join("pending_inspections.db")).unwrap();
    conn.execute(
        "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr)
         VALUES (0, ?, 1, ?, '{corrupt-json', 0, 0, NULL)",
        rusqlite::params![crate_id, chrono::Local::now().to_rfc3339()],
    )
    .unwrap();
    drop(conn);
    let _ = state.outbox.next_valid_or_quarantine().unwrap();
    assert!(state.outbox.quarantined_count() >= 1);
}

#[tokio::test]
async fn response_parity_path_traversal_and_cancelled_upload_cleanup() {
    let root = temp_dir("parity");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let dist = setup_fake_dist(&root);

    // Outside secret file used to verify symlink escape rejection
    let secret = root.join("outside_secret.txt");
    std::fs::write(&secret, b"TOP_SECRET").unwrap();
    symlink(&secret, dist.join("assets").join("escape.js")).unwrap();

    let mut cfg = ServerConfig::for_test(data_dir.clone(), dist.clone());
    cfg.initial_camera_source = "cctv".to_string();
    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, cmd_rx) = bounded::<PipelineCmd>(16);

    let cmd_thread = std::thread::spawn(move || {
        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                PipelineCmd::SwitchSource { source, reply, .. } => {
                    let _ = reply.send(Ok(format!("Switched to {source}")));
                }
                PipelineCmd::Shutdown => break,
                _ => {}
            }
        }
    });

    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx.clone()).unwrap();
    let token = state.api_token().to_string();

    // Create a valid snapshot and a symlink escape snapshot
    std::fs::write(
        state.cfg.snapshot_dir.join("crate1.jpg"),
        b"\xff\xd8\xff\xd9",
    )
    .unwrap();
    symlink(&secret, state.cfg.snapshot_dir.join("escape.jpg")).unwrap();

    // Create a valid shift CSV and a symlink escape shift CSV
    let shift_dir = state
        .cfg
        .logs_dir
        .join("2026-12")
        .join("Week_4")
        .join("2026-12-24")
        .join("Morning");
    std::fs::create_dir_all(&shift_dir).unwrap();
    std::fs::write(
        shift_dir.join("audit_log.csv"),
        b"Timestamp,Crate_ID\n10:00,CR-1\n",
    )
    .unwrap();

    let bad_shift_dir = state
        .cfg
        .logs_dir
        .join("2026-12")
        .join("Week_4")
        .join("2026-12-24")
        .join("Evil");
    std::fs::create_dir_all(&bad_shift_dir).unwrap();
    symlink(&secret, bad_shift_dir.join("audit_log.csv")).unwrap();

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });

    // 1. Static & snapshot parity + Cache-Control headers
    let (h, b) = http_get(port, "/").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(
        h.to_ascii_lowercase().contains("cache-control: no-cache"),
        "{h}"
    );
    assert_eq!(b, b"<html>index</html>");

    let (h, b) = http_get(port, "/monitor").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(
        h.to_ascii_lowercase().contains("cache-control: no-cache"),
        "{h}"
    );
    assert_eq!(b, b"<html>monitor</html>");

    let (h, b) = http_get(port, "/assets/app.js").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(
        h.to_ascii_lowercase()
            .contains("cache-control: public, max-age=31536000, immutable"),
        "{h}"
    );
    assert_eq!(b, b"console.log('ok');");

    let (h, b) = http_get(port, "/snapshots/crate1.jpg").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(
        h.to_ascii_lowercase()
            .contains("cache-control: public, max-age=86400"),
        "{h}"
    );
    assert_eq!(b, b"\xff\xd8\xff\xd9");

    let (h, b) = http_get(port, "/favicon.ico").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(
        h.to_ascii_lowercase()
            .contains("cache-control: public, max-age=3600"),
        "{h}"
    );
    assert_eq!(b, b"icon-bytes");

    let (h, b) = http_get(port, "/dashboard/live").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(
        h.to_ascii_lowercase().contains("cache-control: no-cache"),
        "{h}"
    );
    assert_eq!(b, b"<html>index</html>");

    // 2. Path traversal and symlink escape rejection (authenticated for gated export routes)
    for bad_public in [
        "/assets/escape.js",
        "/assets/..%2Findex.html",
        "/snapshots/escape.jpg",
        "/snapshots/..%2Foutside_secret.txt",
    ] {
        let (h, _) = http_get(port, bad_public).await;
        assert!(
            h.starts_with("HTTP/1.1 404"),
            "expected 404 for traversal/symlink path {bad_public}, got {h}"
        );
    }
    for bad_export in [
        "/api/logs/export?month=..&week=Week_4&day=2026-12-24&shift=Morning",
        "/api/logs/export?month=2026-12&week=Week_4&day=2026-12-24&shift=Evil",
    ] {
        let (unauth_h, _) = http_get(port, bad_export).await;
        assert!(
            unauth_h.starts_with("HTTP/1.1 401"),
            "expected 401 for unauthenticated {bad_export}, got {unauth_h}"
        );
        let (h, _) = http_get_auth(port, bad_export, &token).await;
        assert!(
            h.starts_with("HTTP/1.1 404"),
            "expected 404 for traversal/symlink path {bad_export}, got {h}"
        );
    }

    // Valid logs_export
    let (h, b) = http_get_auth(
        port,
        "/api/logs/export?month=2026-12&week=Week_4&day=2026-12-24&shift=Morning",
        &token,
    )
    .await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(
        h.to_ascii_lowercase()
            .contains("content-type: text/csv; charset=utf-8"),
        "{h}"
    );
    assert!(h.contains("aavin_audit_2026-12-24_Morning.csv"), "{h}");
    assert!(String::from_utf8_lossy(&b).contains("CR-1"));

    // 3. Outbox quarantine list + acknowledge_unresolved (including add_alert)
    quarantine_one_entry(&data_dir, &state, "CR-OFFLOAD-Q1");
    let (h, b) = http_get(port, "/readyz").await;
    assert!(h.starts_with("HTTP/1.1 503"), "{h}");
    let readyz: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(readyz["quarantined_outbox_count"], 1);
    assert_eq!(readyz["corrupt_pending"].as_array().unwrap().len(), 1);

    let (h, b) = http_get_auth(port, "/api/outbox/quarantine", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let qjson: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(qjson["quarantined"].as_array().unwrap().len(), 1);

    let (h, b) = http_post_json_auth(
        port,
        "/api/outbox/quarantine/CR-OFFLOAD-Q1/resolve",
        r#"{"action":"acknowledge_unresolved","note":"verified off worker"}"#,
        &token,
    )
    .await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let rjson: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(rjson["success"], true);
    assert_eq!(rjson["action"], "acknowledged_unresolved");

    // Verify alert was recorded by add_alert inside spawn_blocking
    let (_, alerts_body) = http_get(port, "/api/alerts").await;
    let alerts: serde_json::Value = serde_json::from_slice(&alerts_body).unwrap();
    assert!(
        alerts.as_array().unwrap().iter().any(|a| a["message"]
            .as_str()
            .unwrap_or("")
            .contains("CR-OFFLOAD-Q1")),
        "expected acknowledgement alert to be recorded"
    );

    // 4. Cancelled multipart upload cleans up partial file off Tokio workers
    {
        let boundary = "----AavinCancelBoundary";
        let partial_body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"video\"; filename=\"cancelled.mp4\"\r\nContent-Type: video/mp4\r\n\r\n{}",
            "A".repeat(4096)
        );
        // Advertise a much larger Content-Length and drop the TCP stream mid-upload
        let req = format!(
            "POST /api/upload_video HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: 1000000\r\nConnection: close\r\n\r\n{partial_body}"
        );
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream.write_all(req.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(stream);
    }

    // Poll briefly for async PartialUpload cleanup to remove any `.upload.*.part` file
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let has_part = std::fs::read_dir(&state.cfg.upload_dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".part"));
        if !has_part {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "cancelled upload left behind a .part file"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Valid upload succeeds and disarms PartialUpload cleanly
    {
        let boundary = "----AavinOkBoundary";
        let hex = "\
0000001c6674797069736f6d0000020069736f6d69736f326d7034310000000866726565\
0000001a6d646174000001b3001007000001b610c0a3047b6fdf000003416d6f6f760000\
006c6d766864000000000000000000000000000003e80000006400010000010000000000\
000000000000000100000000000000000000000000000001000000000000000000000000\
000040000000000000000000000000000000000000000000000000000000000000020000\
026b7472616b0000005c746b686400000003000000000000000000000001000000000000\
006400000000000000000000000000000000000100000000000000000000000000000001\
000000000000000000000000000040000000001000000010000000000024656474730000\
001c656c73740000000000000001000000640000000000010000000001e36d6469610000\
00206d646864000000000000000000000000000028000000040055c400000000002d6864\
6c72000000000000000076696465000000000000000000000000566964656f48616e646c\
6572000000018e6d696e6600000014766d68640000000100000000000000000000002464\
696e660000001c6472656600000000000000010000000c75726c20000000010000014e73\
74626c000000ea737473640000000000000001000000da6d703476000000000000000100\
000000000000000000000000000000001000100048000000480000000000000001134c61\
766336322e32382e313032206d706567340000000000000000000000000018ffff000000\
606573647300000000038080804f0001000480808041201100000000030d40000005a005\
8080802f000001b001000001b58913000001000000012000c48d88005500840214630000\
01b24c61766336322e32382e313032068080800102000000107061737000000001000000\
0100000014627472740000000000030d40000005a0000000187374747300000000000000\
0100000001000004000000001c7374736300000000000000010000000100000001000000\
01000000147374737a000000000000001200000001000000147374636f00000000000000\
010000002c00000062756474610000005a6d657461000000000000002168646c72000000\
00000000006d6469726170706c0000000000000000000000002d696c737400000025a974\
6f6f0000001d6461746100000001000000004c61766636322e31322e313032";
        let valid_mp4: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        assert_eq!(valid_mp4.len(), 895);
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"video\"; filename=\"good.mp4\"\r\nContent-Type: video/mp4\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(&valid_mp4);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let mut req = format!(
            "POST /api/upload_video HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        req.extend_from_slice(&body);
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream.write_all(&req).await.unwrap();
        stream.flush().await.unwrap();
        let mut raw_resp = Vec::new();
        stream.read_to_end(&mut raw_resp).await.unwrap();
        let split = raw_resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let h = String::from_utf8_lossy(&raw_resp[..split]).to_string();
        let resp_body = raw_resp[split + 4..].to_vec();
        assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
        let j: serde_json::Value = serde_json::from_slice(&resp_body).unwrap();
        assert_eq!(j["success"], true);
        assert_eq!(j["filename"], "good.mp4");
        assert!(state.cfg.upload_dir.join("good.mp4").is_file());
    }

    let _ = shutdown_tx.send(());
    state.request_shutdown();
    let _ = srv.await;
    let _ = cmd_tx.send(PipelineCmd::Shutdown);
    cmd_thread.join().unwrap();
    drop(encoder);
    drop(state);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "current_thread")]
async fn single_threaded_runtime_stays_responsive_under_blocking_sqlite_and_nvml() {
    let root = temp_dir("single_thread");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let dist = setup_fake_dist(&root);

    let mut cfg = ServerConfig::for_test(data_dir.clone(), dist);
    cfg.initial_camera_source = "cctv".to_string();
    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);

    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx).unwrap();
    let token = state.api_token().to_string();

    // Install a slow 200 ms simulated NVML probe
    let nvml_calls = Arc::new(AtomicUsize::new(0));
    let nvml_calls_bg = nvml_calls.clone();
    state.gpu.set_probe_for_test(move || {
        let n = nvml_calls_bg.fetch_add(1, Ordering::SeqCst) + 1;
        std::thread::sleep(Duration::from_millis(200));
        Some(GpuSample::new(1000 + n as i64, 8192, format!("SimGPU-{n}")))
    });

    // Start background GPU poller at 30 ms cadence so it actively runs the 200 ms probe
    let poller = spawn_gpu_poller(state.clone(), Duration::from_millis(30));

    // Seed a quarantined outbox entry so `/healthz` queries SQLite
    quarantine_one_entry(&data_dir, &state, "CR-ST-BLOCK");

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });

    // Start a 25 ms SSE tick loop on this single-threaded runtime
    let tick_state = state.clone();
    let sse_ticks = Arc::new(AtomicUsize::new(0));
    let sse_ticks_bg = sse_ticks.clone();
    let mut sse_rx = state.sse_tx.subscribe();
    let tick_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(25));
        loop {
            interval.tick().await;
            let payload = tick_state.build_stats_payload();
            if let Ok(json) = serde_json::to_string(&payload) {
                let _ = tick_state.sse_tx.send(SseEvent::tick(json));
                sse_ticks_bg.fetch_add(1, Ordering::Relaxed);
            }
        }
    });

    // Hold an IMMEDIATE SQLite write lock on pending_inspections.db for 250 ms from an OS thread.
    // Under WAL mode, BEGIN IMMEDIATE deterministically blocks SQLite writers such as
    // `POST /api/outbox/quarantine/{id}/resolve` until the transaction rolls back.
    let db_path = data_dir.join("pending_inspections.db");
    let lock_acquired = Arc::new(std::sync::Barrier::new(2));
    let lock_acquired_bg = lock_acquired.clone();
    let blocker_thread = std::thread::spawn(move || {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
        lock_acquired_bg.wait();
        std::thread::sleep(Duration::from_millis(250));
        conn.execute_batch("ROLLBACK;").unwrap();
    });
    lock_acquired.wait();

    // Fire blocking endpoints concurrently:
    // - /api/outbox/quarantine/CR-ST-BLOCK/resolve blocks on SQLite write lock (250 ms)
    // - /api/v1/diagnostics blocks on forced NVML probe (200 ms)
    // - /healthz & /api/outbox/quarantine run offloaded via spawn_blocking
    let h_health = tokio::spawn(http_get(port, "/healthz"));
    let tok1 = token.clone();
    let h_quar =
        tokio::spawn(async move { http_get_auth(port, "/api/outbox/quarantine", &tok1).await });
    let tok2 = token.clone();
    let h_resolve = tokio::spawn(async move {
        http_post_json_auth(
            port,
            "/api/outbox/quarantine/CR-ST-BLOCK/resolve",
            r#"{"action":"acknowledge_unresolved","note":"contended write"}"#,
            &tok2,
        )
        .await
    });
    let tok3 = token.clone();
    let h_diag =
        tokio::spawn(async move { http_get_auth(port, "/api/v1/diagnostics", &tok3).await });

    // Give the blocking requests a moment to enter spawn_blocking and block on SQLite / NVML
    tokio::time::sleep(Duration::from_millis(40)).await;

    // Meanwhile, /api/stats MUST remain fast on the single Tokio worker thread!
    let mut max_stats_ms = 0.0_f64;
    for _ in 0..8 {
        let t0 = Instant::now();
        let (h, b) = http_get(port, "/api/stats").await;
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1e3;
        max_stats_ms = max_stats_ms.max(elapsed_ms);
        assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
        let stats: serde_json::Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(
            stats["gpu_total_mb"].as_i64().unwrap() > 0,
            stats["gpu_age_ms"].is_number()
        );
    }

    // Receive an SSE tick without stalling
    let tick_res = tokio::time::timeout(Duration::from_millis(120), sse_rx.recv()).await;
    assert!(
        tick_res.is_ok(),
        "SSE tick stalled on single-threaded runtime during blocking SQLite/NVML work"
    );
    assert!(
        max_stats_ms < 120.0,
        "expected /api/stats max latency < 120 ms during 250 ms SQLite + 200 ms NVML block, got {max_stats_ms:.1} ms"
    );

    // Wait for the blocker thread and verify all offloaded endpoints succeed
    blocker_thread.join().unwrap();
    let (hh, _) = h_health.await.unwrap();
    assert!(
        hh.starts_with("HTTP/1.1 503") || hh.starts_with("HTTP/1.1 200"),
        "{hh}"
    );
    let (hq, _) = h_quar.await.unwrap();
    assert!(hq.starts_with("HTTP/1.1 200 OK"), "{hq}");
    let (hr, _) = h_resolve.await.unwrap();
    assert!(hr.starts_with("HTTP/1.1 200 OK"), "{hr}");
    let (hd, bd) = h_diag.await.unwrap();
    assert!(hd.starts_with("HTTP/1.1 200 OK"), "{hd}");
    let diag: serde_json::Value = serde_json::from_slice(&bd).unwrap();
    assert!(
        diag["gpu_name"]
            .as_str()
            .unwrap_or("")
            .starts_with("SimGPU-"),
        "expected diagnostics to receive refreshed GPU sample: {diag}"
    );
    assert!(
        nvml_calls.load(Ordering::SeqCst) >= 1,
        "background poller or diagnostics should have invoked probe"
    );

    // Verify shutdown cancels the background GPU poller promptly
    tick_task.abort();
    let t_shut = Instant::now();
    state.request_shutdown();
    tokio::time::timeout(Duration::from_millis(150), poller)
        .await
        .expect("gpu poller should exit promptly on shutdown_tx")
        .expect("gpu poller task should not panic");
    assert!(t_shut.elapsed() < Duration::from_millis(150));

    let _ = shutdown_tx.send(());
    let _ = srv.await;
    drop(encoder);
    drop(state);
    let _ = std::fs::remove_dir_all(&root);
}

fn percentile_ms(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

/// Before-and-after concurrency benchmark comparing synchronous blocking I/O on a 1-worker
/// Tokio runtime vs. the offloaded implementation (background NVML poller + spawn_blocking).
#[test]
#[ignore = "benchmark; run with cargo test -p aavin-server --release --test async_offload_tests bench_concurrent_stats_and_sse_under_blocking_io -- --ignored --nocapture"]
fn bench_concurrent_stats_and_sse_under_blocking_io() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        let root = temp_dir("bench");
        let data_dir = root.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let dist = setup_fake_dist(&root);

        let mut cfg = ServerConfig::for_test(data_dir.clone(), dist);
        cfg.initial_camera_source = "cctv".to_string();
        let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
        let jpeg_hub = encoder.hub();
        let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
        let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx).unwrap();
        let token = state.api_token().to_string();

        // Feed frames into MJPEG hub so video_feed subscribers receive live frames
        let frame = BgrImage {
            width: 64,
            height: 64,
            data: vec![128u8; 64 * 64 * 3],
        };
        let enc_running = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let enc_running_bg = enc_running.clone();
        let hub_for_frames = jpeg_hub.clone();
        encoder.submit(frame.clone(), Instant::now());

        // Simulated 120 ms blocking NVML probe
        state.gpu.set_probe_for_test(|| {
            std::thread::sleep(Duration::from_millis(120));
            Some(GpuSample::new(2048, 8192, "BenchGPU".to_string()))
        });
        quarantine_one_entry(&data_dir, &state, "CR-BENCH-Q1");

        let app = build_router(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let srv = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await
                .unwrap();
        });

        // --- BEFORE simulation: synchronous NVML + SQLite on the single Tokio worker ---
        let mut before_stats_ms = Vec::new();
        let mut before_sse_gap_ms = Vec::new();
        {
            let st_block = state.clone();
            let blocker = tokio::spawn(async move {
                for _ in 0..3 {
                    // Simulates old synchronous GpuTelemetry::sample(true) + outbox query on Tokio worker
                    let _ = st_block.gpu.sample(true);
                    let _ = st_block.outbox.list_quarantined();
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            });

            let mut last_tick = Instant::now();
            for _ in 0..15 {
                let t0 = Instant::now();
                let (h, _) = http_get(port, "/api/stats").await;
                assert!(h.starts_with("HTTP/1.1 200 OK"));
                before_stats_ms.push(t0.elapsed().as_secs_f64() * 1e3);
                before_sse_gap_ms.push(last_tick.elapsed().as_secs_f64() * 1e3);
                last_tick = Instant::now();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let _ = blocker.await;
        }
        before_stats_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        before_sse_gap_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());

        // --- AFTER: background GPU poller + offloaded /healthz & /api/outbox/quarantine ---
        let poller = spawn_gpu_poller(state.clone(), Duration::from_millis(40));
        let mut after_stats_ms = Vec::new();
        let mut after_sse_gap_ms = Vec::new();
        {
            let db_path = data_dir.join("pending_inspections.db");
            let lock_ready = Arc::new(std::sync::Barrier::new(2));
            let lock_ready_bg = lock_ready.clone();
            let sql_blocker = std::thread::spawn(move || {
                let conn = rusqlite::Connection::open(&db_path).unwrap();
                conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
                lock_ready_bg.wait();
                std::thread::sleep(Duration::from_millis(180));
                conn.execute_batch("ROLLBACK;").unwrap();
            });
            lock_ready.wait();

            let h1 = tokio::spawn(http_get(port, "/healthz"));
            let tok1 = token.clone();
            let h2 = tokio::spawn(async move {
                http_post_json_auth(
                    port,
                    "/api/outbox/quarantine/CR-BENCH-Q1/resolve",
                    r#"{"action":"acknowledge_unresolved","note":"bench"}"#,
                    &tok1,
                )
                .await
            });
            let tok2 = token.clone();
            let h3 = tokio::spawn(async move { http_get_auth(port, "/api/v1/diagnostics", &tok2).await });

            let mut last_tick = Instant::now();
            for _ in 0..15 {
                let t0 = Instant::now();
                let (h, _) = http_get(port, "/api/stats").await;
                assert!(h.starts_with("HTTP/1.1 200 OK"));
                after_stats_ms.push(t0.elapsed().as_secs_f64() * 1e3);
                after_sse_gap_ms.push(last_tick.elapsed().as_secs_f64() * 1e3);
                last_tick = Instant::now();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let _ = h1.await;
            let _ = h2.await;
            let _ = h3.await;
            sql_blocker.join().unwrap();
        }
        after_stats_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        after_sse_gap_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());

        println!(
            "BEFORE (sync on 1-worker Tokio): /api/stats p50={:.2}ms p95={:.2}ms max={:.2}ms | loop_gap max={:.2}ms",
            percentile_ms(&before_stats_ms, 0.50),
            percentile_ms(&before_stats_ms, 0.95),
            before_stats_ms.last().copied().unwrap_or(0.0),
            before_sse_gap_ms.last().copied().unwrap_or(0.0),
        );
        println!(
            "AFTER  (offloaded on 1-worker):  /api/stats p50={:.2}ms p95={:.2}ms max={:.2}ms | loop_gap max={:.2}ms",
            percentile_ms(&after_stats_ms, 0.50),
            percentile_ms(&after_stats_ms, 0.95),
            after_stats_ms.last().copied().unwrap_or(0.0),
            after_sse_gap_ms.last().copied().unwrap_or(0.0),
        );

        assert!(
            after_stats_ms.last().copied().unwrap_or(999.0)
                < before_stats_ms.last().copied().unwrap_or(0.0) / 3.0,
            "expected offloaded /api/stats max latency to be >3x lower than synchronous baseline"
        );

        enc_running_bg.store(false, Ordering::Relaxed);
        drop(hub_for_frames);
        state.request_shutdown();
        let _ = tokio::time::timeout(Duration::from_millis(200), poller).await;
        let _ = shutdown_tx.send(());
        let _ = srv.await;
        drop(encoder);
        drop(state);
        let _ = std::fs::remove_dir_all(&root);
    });
}
