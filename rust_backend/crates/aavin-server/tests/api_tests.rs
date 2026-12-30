use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use aavin_server::{AppState, PipelineCmd, ServerConfig, SseEvent, build_router};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UnixListener, UnixStream};

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_srv_test_{tag}_{}_{}",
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

async fn http_post_json(port: u16, path: &str, json: &str) -> (String, Vec<u8>) {
    http_raw(
        port,
        &format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
            json.len()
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

fn find_first_asset(dist: &Path) -> String {
    let rd = std::fs::read_dir(dist.join("assets")).expect("frontend dist/assets");
    for e in rd.flatten() {
        if e.path().is_file() {
            return e.file_name().to_string_lossy().to_string();
        }
    }
    panic!("no asset file found in dist/assets");
}

#[tokio::test]
async fn full_react_api_contract_sse_mjpeg_and_unix_socket() {
    let data_dir = temp_data_dir("api");
    let dist = real_frontend_dist();
    assert!(dist.join("index.html").is_file(), "dist/index.html missing");
    assert!(
        dist.join("monitor.html").is_file(),
        "dist/monitor.html missing"
    );
    let asset_name = find_first_asset(&dist);

    let mut cfg = ServerConfig::for_test(data_dir.clone(), dist);
    cfg.initial_camera_source = "cctv".to_string();
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, cmd_rx) = bounded::<PipelineCmd>(16);

    // Lightweight command responder mirroring VisionPipeline control handling
    let cmd_thread = std::thread::spawn(move || {
        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                PipelineCmd::SwitchSource { source, reply, .. } => {
                    if source.contains("..") {
                        let _ = reply.send(Err("Invalid path".to_string()));
                    } else {
                        let _ = reply.send(Ok(format!("Switched to {source}")));
                    }
                }
                PipelineCmd::ResetShift
                | PipelineCmd::UnlockToleranceTracks
                | PipelineCmd::MarkTrackLogged { .. } => {}
                PipelineCmd::Shutdown => break,
            }
        }
    });

    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx.clone()).expect("AppState::init");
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

    // 1. Static SPA, monitor, immutable assets, and removed legacy endpoints -> 404
    let (h, b) = http_get(port, "/").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(
        h.to_ascii_lowercase().contains("cache-control: no-cache"),
        "{h}"
    );
    assert!(!b.is_empty());

    let (h, _) = http_get(port, "/monitor").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(
        h.to_ascii_lowercase()
            .contains("cache-control: no-cache, no-store, must-revalidate"),
        "{h}"
    );

    let (h, _) = http_get(port, "/quality").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");

    let (h, _) = http_get(port, &format!("/assets/{asset_name}")).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(h.contains("immutable"), "{h}");

    for removed in [
        "/api/booth",
        "/api/telemetry",
        "/api/audit-log",
        "/stream/hls/index.m3u8",
        "/api/does-not-exist",
    ] {
        let (h, _) = http_get(port, removed).await;
        assert!(
            h.starts_with("HTTP/1.1 404"),
            "removed route {removed} should return 404, got: {h}"
        );
    }

    // 2. /livez, /healthz, /api/v1/diagnostics (requires auth), /api/stats, /api/cameras
    let (lh1, lb1) = http_get(port, "/livez").await;
    assert!(lh1.starts_with("HTTP/1.1 200 OK"), "{lh1}");
    assert!(
        lh1.to_ascii_lowercase().contains("cache-control: no-store"),
        "{lh1}"
    );
    let live1: serde_json::Value = serde_json::from_slice(&lb1).unwrap();
    assert_eq!(live1["live"], true);
    let boot_id_1 = live1["boot_id"].as_str().expect("livez boot_id string");
    assert!(
        boot_id_1.len() >= 16,
        "expected >=16-char boot_id, got {boot_id_1}"
    );

    let (lh2, lb2) = http_get(port, "/livez").await;
    assert!(lh2.starts_with("HTTP/1.1 200 OK"), "{lh2}");
    let live2: serde_json::Value = serde_json::from_slice(&lb2).unwrap();
    assert_eq!(live2["boot_id"].as_str(), Some(boot_id_1));

    let token = state.api_token().to_string();
    let (h, b) = http_get(port, "/healthz").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let health: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(health["status"], "ok");
    assert!(health["stage_timings_ms"].is_object());
    assert_eq!(
        health["gpu_total_mb"].as_i64().unwrap() > 0,
        health["gpu_age_ms"].is_number()
    );

    let (unauth_diag_h, _) = http_get(port, "/api/v1/diagnostics").await;
    assert!(unauth_diag_h.starts_with("HTTP/1.1 401"), "{unauth_diag_h}");

    let (h, b) = http_get_auth(port, "/api/v1/diagnostics", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let diag: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert!(diag["gstreamer_caps"]["gst_available"].as_bool().unwrap());
    assert!(diag["gstreamer_logs"].is_array());

    let (h, b) = http_get(port, "/api/stats").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let stats: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(stats["total_crates"], 0);
    assert!(stats["current_shift"]["key"].is_string());

    let (unauth_cams_h, _) = http_get(port, "/api/cameras").await;
    assert!(unauth_cams_h.starts_with("HTTP/1.1 401"), "{unauth_cams_h}");

    let (h, b) = http_get_auth(port, "/api/cameras", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let cams: Vec<serde_json::Value> = serde_json::from_slice(&b).unwrap();
    assert!(cams.iter().any(|c| c["id"] == "cctv"));
    assert!(cams.iter().any(|c| c["id"] == "-1"));

    // 3. POST /api/settings + SQLite persistence + path traversal rejection
    let (h, _) = http_post_json(port, "/api/settings", r#"{"confidence_threshold":0.52}"#).await;
    assert!(h.starts_with("HTTP/1.1 401"), "{h}");

    let (h, b) = http_post_json_auth(
        port,
        "/api/settings",
        r#"{"confidence_threshold":0.52,"error_correction_enabled":false,"roi_margin":0.99}"#,
        &token,
    )
    .await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let set_resp: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(set_resp["success"], true);
    assert_eq!(set_resp["settings"]["error_correction_enabled"], false);
    assert_eq!(set_resp["settings"]["roi_margin"], 0.35);
    assert_eq!(
        state
            .db
            .get_setting("error_correction_enabled")
            .unwrap()
            .as_deref(),
        Some("0")
    );

    let (h, _) = http_post_json_auth(
        port,
        "/api/settings",
        r#"{"camera_index":"file:../../etc/passwd"}"#,
        &token,
    )
    .await;
    assert!(h.starts_with("HTTP/1.1 400"), "{h}");

    // 4. POST /api/trigger_crate (400 when empty, 200 with defect crate -> SQLite + CSV + snapshot + SSE)
    let (h, _) = http_post_json_auth(port, "/api/trigger_crate", "{}", &token).await;
    assert!(h.starts_with("HTTP/1.1 400"), "{h}");

    let mut sse_rx = state.sse_tx.subscribe();
    {
        let mut rt = state.runtime.lock().unwrap();
        rt.annotated_frame = Some(std::sync::Arc::new(BgrImage::new(320, 180, 96)));
        rt.current_frame.has_crate = true;
        rt.active_track_id = Some(1);
        rt.current_frame.inspection_ready = true;
        rt.current_frame.dominant_id = "gold_500".to_string();
        rt.current_frame.dominant_name = "Aavin Gold 500ml".to_string();
        rt.current_frame.raw_optical_packets = 22;
        rt.current_frame.verified_packets = 22;
        rt.current_frame.expected_packets = 24;
        rt.current_frame.total_liters = 11.0;
        rt.current_frame.total_value_rs = 616.0;
        rt.current_frame.verdict = "UNDERFILLED (22/24) - Missing 2 Pkts".to_string();
        rt.current_frame.verdict_level = "defect".to_string();
        rt.current_frame
            .breakdown
            .insert("gold_500".to_string(), 22);
    }

    let (h, b) = http_post_json_auth(port, "/api/trigger_crate", "{}", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let trig: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(trig["success"], true);
    let snap_url = trig["crate"]["snapshot_url"].as_str().unwrap().to_string();
    let crate_id = trig["crate"]["crate_id"].as_str().unwrap().to_string();

    // Verify SSE emitted crate + alert
    let e1 = sse_rx.try_recv().expect("crate SSE event");
    assert!(matches!(e1, SseEvent::Crate(ref s) if s.contains(&crate_id)));
    let e2 = sse_rx.try_recv().expect("alert SSE event");
    assert!(matches!(e2, SseEvent::Alert(_)));

    // Wait briefly for AsyncSnapshotWriter to flush JPEG to disk
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (sh, sb) = http_get(port, &snap_url).await;
        if sh.starts_with("HTTP/1.1 200 OK") {
            assert_eq!(&sb[..2], &[0xFF, 0xD8]);
            assert!(sh.contains("max-age=86400"), "{sh}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "snapshot JPEG never written: {snap_url}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (h, _) = http_get(port, "/snapshots/..%2F..%2Fetc%2Fpasswd").await;
    assert!(h.starts_with("HTTP/1.1 404"), "{h}");

    // 5. Shift logs hierarchy, records, export, and full CSV export (operator auth required)
    for gated in [
        "/api/logs/hierarchy",
        "/api/logs/records?month=2026-12&week=Week-53&day=2026-12-28&shift=Morning_Shift",
        "/api/logs/export?month=2026-12&week=Week-53&day=2026-12-28&shift=Morning_Shift",
        "/api/export_csv",
    ] {
        let (unauth_h, _) = http_get(port, gated).await;
        assert!(
            unauth_h.starts_with("HTTP/1.1 401"),
            "expected 401 for unauthenticated {gated}, got {unauth_h}"
        );
    }

    let (h, b) = http_get_auth(port, "/api/logs/hierarchy", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let tree: serde_json::Value = serde_json::from_slice(&b).unwrap();
    let m = tree["months"][0]["id"].as_str().unwrap();
    let w = tree["months"][0]["weeks"][0]["id"].as_str().unwrap();
    let d = tree["months"][0]["weeks"][0]["days"][0]["id"]
        .as_str()
        .unwrap();
    let s = tree["months"][0]["weeks"][0]["days"][0]["shifts"][0]["id"]
        .as_str()
        .unwrap();

    let (h, b) = http_get_auth(
        port,
        &format!("/api/logs/records?month={m}&week={w}&day={d}&shift={s}&limit=500"),
        &token,
    )
    .await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let recs: Vec<serde_json::Value> = serde_json::from_slice(&b).unwrap();
    assert_eq!(recs[0]["crate_id"], crate_id);

    let (h, b) = http_get_auth(
        port,
        &format!("/api/logs/export?month={m}&week={w}&day={d}&shift={s}"),
        &token,
    )
    .await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(h.contains("text/csv"), "{h}");
    assert!(String::from_utf8_lossy(&b).contains(&crate_id));

    let (h, b) = http_get_auth(port, "/api/export_csv", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(String::from_utf8_lossy(&b).contains(&crate_id));

    // 6. SSE endpoint initial tick + live MJPEG subscriber gating
    let mut sse_sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    sse_sock
        .write_all(b"GET /api/v1/stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut sse_buf = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_secs(2), sse_sock.read(&mut sse_buf))
        .await
        .unwrap()
        .unwrap();
    let sse_txt = String::from_utf8_lossy(&sse_buf[..n]);
    assert!(sse_txt.contains("text/event-stream"), "{sse_txt}");
    assert!(sse_txt.contains("event: tick"), "{sse_txt}");
    drop(sse_sock);

    let mut mjpeg_sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    mjpeg_sock
        .write_all(b"GET /video_feed HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let wait_sub = Instant::now() + Duration::from_secs(2);
    while jpeg_hub.subscriber_count() < 1 && Instant::now() < wait_sub {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(jpeg_hub.subscriber_count(), 1);
    encoder.submit(BgrImage::new(320, 180, 128), Instant::now());
    let mut mjpeg_buf = vec![0u8; 16384];
    let mut total_read = 0usize;
    let m_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < m_deadline && total_read < mjpeg_buf.len() {
        if let Ok(Ok(nr)) = tokio::time::timeout(
            Duration::from_millis(200),
            mjpeg_sock.read(&mut mjpeg_buf[total_read..]),
        )
        .await
        {
            if nr == 0 {
                break;
            }
            total_read += nr;
            if mjpeg_buf[..total_read]
                .windows(2)
                .any(|w| w == [0xFF, 0xD9])
            {
                break;
            }
        }
    }
    let m_slice = &mjpeg_buf[..total_read];
    let m_str = String::from_utf8_lossy(m_slice);
    assert!(
        m_str.contains("multipart/x-mixed-replace; boundary=frame"),
        "{m_str}"
    );
    assert!(m_str.contains("--frame"), "{m_str}");
    assert!(m_slice.windows(2).any(|w| w == [0xFF, 0xD8]));
    assert!(m_slice.windows(2).any(|w| w == [0xFF, 0xD9]));
    drop(mjpeg_sock);
    let wait_unsub = Instant::now() + Duration::from_secs(2);
    while jpeg_hub.subscriber_count() > 0 && Instant::now() < wait_unsub {
        encoder.submit(BgrImage::new(64, 64, 0), Instant::now());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(jpeg_hub.subscriber_count(), 0);

    // 7. POST /api/upload_video validation & valid upload
    let boundary = "----AavinTestBoundary";
    let bad_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"video\"; filename=\"evil.txt\"\r\nContent-Type: text/plain\r\n\r\nhello\r\n--{boundary}--\r\n"
    );
    let (h, _) = http_raw(
        port,
        &format!(
            "POST /api/upload_video HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_body}",
            bad_body.len()
        ),
    )
    .await;
    assert!(h.starts_with("HTTP/1.1 400"), "{h}");

    const VALID_MP4_HEX: &str = "\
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
    let valid_mp4 = (0..VALID_MP4_HEX.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&VALID_MP4_HEX[i..i + 2], 16).unwrap())
        .collect::<Vec<u8>>();
    assert_eq!(valid_mp4.len(), 895);
    let mut ok_req_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"video\"; filename=\"../test_clip.mp4\"\r\nContent-Type: video/mp4\r\n\r\n"
    )
    .into_bytes();
    ok_req_body.extend_from_slice(&valid_mp4);
    ok_req_body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let mut ok_req = format!(
        "POST /api/upload_video HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        ok_req_body.len()
    )
    .into_bytes();
    ok_req.extend_from_slice(&ok_req_body);
    let (h, b) = {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s.write_all(&ok_req).await.unwrap();
        s.flush().await.unwrap();
        let mut resp_buf = Vec::new();
        s.read_to_end(&mut resp_buf).await.unwrap();
        let split = resp_buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (
            String::from_utf8_lossy(&resp_buf[..split]).to_string(),
            resp_buf[split + 4..].to_vec(),
        )
    };
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let up: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(up["filename"], "test_clip.mp4");
    assert!(data_dir.join("uploads/test_clip.mp4").is_file());

    // 8. POST /api/reset_shift
    let (h, _) = http_post_json_auth(port, "/api/reset_shift", "{}", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let (_, b) = http_get(port, "/api/stats").await;
    let stats_after: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(stats_after["total_crates"], 0);

    // 9. Unix domain socket binding check (mirrors AAVIN_USE_SOCKET=1)
    let sock_path = data_dir.join("test.sock");
    let unix_listener = UnixListener::bind(&sock_path).unwrap();
    let unix_app = build_router(state.clone());
    let (u_tx, u_rx) = tokio::sync::oneshot::channel::<()>();
    let unix_srv = tokio::spawn(async move {
        axum::serve(unix_listener, unix_app)
            .with_graceful_shutdown(async move {
                let _ = u_rx.await;
            })
            .await
            .unwrap();
    });
    let mut us = UnixStream::connect(&sock_path).await.unwrap();
    us.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut ubuf = String::new();
    us.read_to_string(&mut ubuf).await.unwrap();
    assert!(ubuf.starts_with("HTTP/1.1 200 OK"), "{ubuf}");
    assert!(ubuf.contains("\"status\":\"ok\""), "{ubuf}");

    let _ = u_tx.send(());
    let _ = shutdown_tx.send(());
    let _ = unix_srv.await;
    let _ = srv.await;
    let _ = cmd_tx.send(PipelineCmd::Shutdown);
    jpeg_hub.close();
    encoder.stop();
    let _ = cmd_thread.join();
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn video_feed_16_concurrent_subscribers_zero_blocking_pool_tasks() {
    use aavin_video::{JpegStreamHub, encode_bgr_jpeg};
    use std::sync::Arc;

    // Build a runtime with ONLY 1 blocking thread and intentionally occupy it for the
    // entire duration of the /video_feed fan-out test. Any `spawn_blocking` inside
    // `/video_feed` would starve and time out.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .expect("build test tokio runtime");

    let (block_ready_tx, block_ready_rx) = std::sync::mpsc::channel::<()>();
    let (block_release_tx, block_release_rx) = std::sync::mpsc::channel::<()>();
    let blocking_hog = rt.spawn_blocking(move || {
        let _ = block_ready_tx.send(());
        let _ = block_release_rx.recv();
    });
    block_ready_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("blocking thread should be occupied");

    rt.block_on(async {
        let data_dir = temp_data_dir("mjpeg_16");
        let dist = real_frontend_dist();
        let cfg = ServerConfig::for_test(data_dir.clone(), dist);
        let jpeg_hub = Arc::new(JpegStreamHub::new());
        let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
        let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx).expect("AppState::init");
        let app = build_router(state.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (srv_stop_tx, srv_stop_rx) = tokio::sync::oneshot::channel::<()>();
        let srv = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = srv_stop_rx.await;
                })
                .await
                .unwrap();
        });

        let sample_jpeg =
            encode_bgr_jpeg(&BgrImage::new(320, 180, 96), DEFAULT_JPEG_QUALITY).expect("jpeg");
        assert_eq!(&sample_jpeg[..2], &[0xFF, 0xD8]);
        assert_eq!(&sample_jpeg[sample_jpeg.len() - 2..], &[0xFF, 0xD9]);

        const NUM_CLIENTS: usize = 16;
        let mut clients = Vec::with_capacity(NUM_CLIENTS);
        for _ in 0..NUM_CLIENTS {
            let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            sock.write_all(b"GET /video_feed HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .unwrap();
            clients.push(sock);
        }

        let wait_sub = Instant::now() + Duration::from_secs(3);
        while jpeg_hub.subscriber_count() < NUM_CLIENTS && Instant::now() < wait_sub {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(jpeg_hub.subscriber_count(), NUM_CLIENTS);

        // Publish a frame while the single blocking thread is completely occupied.
        jpeg_hub.publish(sample_jpeg.clone(), 320, 180, Instant::now());

        let mut read_tasks = Vec::with_capacity(NUM_CLIENTS);
        for mut sock in clients {
            read_tasks.push(tokio::spawn(async move {
                let mut buf = vec![0u8; 32768];
                let mut total = 0usize;
                let deadline = Instant::now() + Duration::from_secs(3);
                while Instant::now() < deadline && total < buf.len() {
                    match tokio::time::timeout(
                        Duration::from_millis(300),
                        sock.read(&mut buf[total..]),
                    )
                    .await
                    {
                        Ok(Ok(0)) => break,
                        Ok(Ok(n)) => {
                            total += n;
                            if buf[..total].windows(2).any(|w| w == [0xFF, 0xD9]) {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                let slice = &buf[..total];
                let text = String::from_utf8_lossy(slice);
                assert!(text.starts_with("HTTP/1.1 200 OK"), "{text}");
                assert!(
                    text.contains("multipart/x-mixed-replace; boundary=frame"),
                    "{text}"
                );
                assert!(
                    text.contains("--frame\r\nContent-Type: image/jpeg"),
                    "{text}"
                );
                assert!(slice.windows(2).any(|w| w == [0xFF, 0xD8]));
                assert!(slice.windows(2).any(|w| w == [0xFF, 0xD9]));
                drop(sock);
            }));
        }

        for t in read_tasks {
            t.await.expect("client task panicked");
        }

        // After all 16 clients disconnect, subscriber_count must return to 0.
        let wait_unsub = Instant::now() + Duration::from_secs(3);
        while jpeg_hub.subscriber_count() > 0 && Instant::now() < wait_unsub {
            jpeg_hub.publish(sample_jpeg.clone(), 320, 180, Instant::now());
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert_eq!(jpeg_hub.subscriber_count(), 0);

        // Verify hub.close() terminates active /video_feed streams cleanly without polling.
        let mut close_clients = Vec::new();
        for _ in 0..4 {
            let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            sock.write_all(
                b"GET /video_feed HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
            close_clients.push(sock);
        }
        let wait_c = Instant::now() + Duration::from_secs(2);
        while jpeg_hub.subscriber_count() < 4 && Instant::now() < wait_c {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(jpeg_hub.subscriber_count(), 4);

        jpeg_hub.close();
        for mut sock in close_clients {
            let mut drain = vec![0u8; 4096];
            let res = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let n = sock.read(&mut drain).await.unwrap();
                    if n == 0 {
                        break;
                    }
                }
            })
            .await;
            assert!(res.is_ok(), "stream did not close promptly on hub.close()");
        }
        let wait_zero = Instant::now() + Duration::from_secs(2);
        while jpeg_hub.subscriber_count() > 0 && Instant::now() < wait_zero {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(jpeg_hub.subscriber_count(), 0);

        let _ = srv_stop_tx.send(());
        let _ = srv.await;
        let _ = std::fs::remove_dir_all(&data_dir);
    });

    let _ = block_release_tx.send(());
    rt.block_on(async {
        let _ = blocking_hog.await;
    });
}

fn sample_crate_record(crate_id: &str, ts_hms: &str) -> aavin_core::CrateRecord {
    let mut breakdown = std::collections::BTreeMap::new();
    breakdown.insert("blue_500".to_string(), 24);
    aavin_core::CrateRecord {
        crate_id: crate_id.to_string(),
        timestamp: ts_hms.to_string(),
        dominant_name: "Blue (500ml)".to_string(),
        dominant_id: "blue_500".to_string(),
        raw_optical_packets: 24,
        verified_packets: 24,
        total_packets: 24,
        is_compensated: false,
        overlap_note: String::new(),
        expected_packets: 24,
        total_liters: 12.0,
        total_value_rs: 528.0,
        verdict: "PASSED (12.0L / 24 Pkts)".to_string(),
        verdict_level: "pass".to_string(),
        breakdown,
        snapshot_url: String::new(),
        thumbnail_url: String::new(),
        db_row_id: None,
        id_ambiguous: None,
    }
}

fn total_hierarchy_crates(tree: &serde_json::Value) -> u64 {
    tree["months"]
        .as_array()
        .map(|months| {
            months
                .iter()
                .filter_map(|m| m["crate_count"].as_u64())
                .sum()
        })
        .unwrap_or(0)
}

#[tokio::test]
async fn logs_hierarchy_skips_reconcile_when_healthy_and_recovers_when_dirty() {
    let data_dir = temp_data_dir("hierarchy_dirty_gate");
    let cfg = ServerConfig::for_test(data_dir.clone(), data_dir.clone());
    let hub = std::sync::Arc::new(aavin_video::JpegStreamHub::new());
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, hub, cmd_tx).expect("AppState::init");
    assert!(!state.is_csv_reconcile_needed());

    let token = state.api_token().to_string();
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

    // 1. Insert a crate directly into SQLite without touching shift CSVs or dirty state.
    let now_dt = chrono::Local::now();
    let shift_id = state.runtime.lock().unwrap().shift_id;
    let (def_cv, def_v) = aavin_store::ProductionDB::default_crate_and_variant_maps();
    let totals = aavin_core::ShiftTotalsUpdate {
        total_crates: 1,
        passed_crates: 1,
        defect_crates: 0,
        total_packets: 24,
        total_liters: 12.0,
        total_value_rs: 528.0,
        crate_variant_counts: def_cv,
        variant_counts: def_v,
    };
    let booth = aavin_core::default_booth_state();
    let rec1 = sample_crate_record("CR-HEALTHY-SKIP-1", &now_dt.format("%H:%M:%S").to_string());
    state
        .db
        .persist_inspection_at(shift_id, &rec1, &totals, &booth, None, now_dt)
        .expect("persist direct sqlite row");

    // Healthy GET /api/logs/hierarchy must NOT run reconcile_db_to_shift_logs.
    let (h, b) = http_get_auth(port, "/api/logs/hierarchy", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let tree: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(
        total_hierarchy_crates(&tree),
        0,
        "healthy GET /api/logs/hierarchy should not run full-history reconciliation"
    );

    // 2. Marking dirty triggers repair on the next GET /api/logs/hierarchy.
    state.mark_csv_reconcile_needed();
    let (h, b) = http_get_auth(port, "/api/logs/hierarchy", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let tree: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(total_hierarchy_crates(&tree), 1);
    assert!(!state.is_csv_reconcile_needed());

    // 3. Real CSV append failure inside commit_record sets dirty state, and next
    // GET /api/logs/hierarchy repairs the missed row once the filesystem recovers.
    let shift_info = aavin_store::classify_shift(chrono::Local::now().naive_local());
    let csv_path = state
        .cfg
        .logs_dir
        .join(aavin_store::shift_rel_dir(&shift_info))
        .join("audit_log.csv");
    std::fs::remove_file(&csv_path).expect("remove shift csv before blocking");
    std::fs::create_dir(&csv_path).expect("create blocking dir at audit_log.csv");

    let rec2 = sample_crate_record(
        "CR-APPEND-FAIL-2",
        &chrono::Local::now().format("%H:%M:%S").to_string(),
    );
    state
        .outbox
        .push_entry(&aavin_store::PendingOutboxEntry {
            shift_id,
            observed: chrono::Local::now(),
            record: rec2,
            frame: None,
        })
        .expect("push outbox entry");
    assert!(
        state
            .drain_one()
            .expect("drain_one should commit to sqlite even when csv append fails")
    );
    assert!(
        state.is_csv_reconcile_needed(),
        "failed CSV append in commit_record must mark dirty state"
    );

    // Clear filesystem obstruction and verify GET /api/logs/hierarchy repairs both rows.
    std::fs::remove_dir(&csv_path).expect("remove blocking dir");
    let (h, b) = http_get_auth(port, "/api/logs/hierarchy", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let tree: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(total_hierarchy_crates(&tree), 2);
    assert!(!state.is_csv_reconcile_needed());

    let _ = shutdown_tx.send(());
    let _ = srv.await;
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn startup_reconcile_failure_marks_dirty_and_recovers_on_next_hierarchy_request() {
    let data_dir = temp_data_dir("startup_reconcile_fail");
    let cfg = ServerConfig::for_test(data_dir.clone(), data_dir.clone());
    std::fs::create_dir_all(&cfg.logs_dir).unwrap();

    // Seed a SQLite crate before AppState::init runs.
    let now_dt = chrono::Local::now();
    {
        let db = aavin_store::ProductionDB::open(&cfg.db_path).expect("open seed db");
        let (def_cv, def_v) = aavin_store::ProductionDB::default_crate_and_variant_maps();
        let shift = db.get_or_create_active_shift(&def_cv, &def_v).unwrap();
        let totals = aavin_core::ShiftTotalsUpdate {
            total_crates: 1,
            passed_crates: 1,
            defect_crates: 0,
            total_packets: 24,
            total_liters: 12.0,
            total_value_rs: 528.0,
            crate_variant_counts: def_cv,
            variant_counts: def_v,
        };
        let booth = aavin_core::default_booth_state();
        let rec = sample_crate_record("CR-STARTUP-FAIL-1", &now_dt.format("%H:%M:%S").to_string());
        db.persist_inspection_at(shift.shift_id, &rec, &totals, &booth, None, now_dt)
            .expect("seed crate row");
    }

    // Place a regular file at the month directory path so startup reconcile fails.
    let shift_info = aavin_store::classify_shift(now_dt.naive_local());
    let month_blocker = cfg.logs_dir.join(&shift_info.month);
    std::fs::write(&month_blocker, b"blocker").expect("write month blocker file");

    let hub = std::sync::Arc::new(aavin_video::JpegStreamHub::new());
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, hub, cmd_tx).expect("AppState::init");
    assert!(
        state.is_csv_reconcile_needed(),
        "AppState::init must mark dirty state when startup reconciliation fails"
    );

    // Resolve the filesystem issue and verify GET /api/logs/hierarchy repairs the CSV.
    std::fs::remove_file(&month_blocker).expect("remove month blocker file");

    let token = state.api_token().to_string();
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

    let (h, b) = http_get_auth(port, "/api/logs/hierarchy", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let tree: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(total_hierarchy_crates(&tree), 1);
    assert!(!state.is_csv_reconcile_needed());

    let _ = shutdown_tx.send(());
    let _ = srv.await;
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[tokio::test]
#[ignore = "benchmark; run with cargo test -p aavin-server --release --test api_tests bench_logs_hierarchy_dirty_gated_vs_unconditional_reconcile -- --ignored --nocapture"]
async fn bench_logs_hierarchy_dirty_gated_vs_unconditional_reconcile() {
    use chrono::NaiveDate;
    use std::io::{BufWriter, Write};

    for &(total_rows, rows_per_shift) in &[(2_000usize, 20usize), (20_000usize, 200usize)] {
        let data_dir = temp_data_dir(&format!("bench_hier_{total_rows}"));
        let cfg = ServerConfig::for_test(data_dir.clone(), data_dir.clone());
        std::fs::create_dir_all(&cfg.logs_dir).unwrap();

        // Seed 100 shifts across 34 days in both SQLite and shift CSVs.
        {
            let db = aavin_store::ProductionDB::open(&cfg.db_path).expect("open bench db");
            let (def_cv, def_v) = aavin_store::ProductionDB::default_crate_and_variant_maps();
            let shift = db.get_or_create_active_shift(&def_cv, &def_v).unwrap();
            drop(db);

            let mut conn = rusqlite::Connection::open(&cfg.db_path).unwrap();
            let tx = conn.transaction().unwrap();
            let start_date = NaiveDate::from_ymd_opt(2026, 6, 1).unwrap();
            let shift_hours = [10u32, 16u32, 22u32];

            for s_idx in 0..100usize {
                let date = start_date + chrono::Duration::days((s_idx / 3) as i64);
                let hour = shift_hours[s_idx % 3];
                let base_dt = date.and_hms_opt(hour, 0, 0).unwrap();
                let info = aavin_store::classify_shift(base_dt);
                let csv_path = cfg
                    .logs_dir
                    .join(aavin_store::shift_rel_dir(&info))
                    .join("audit_log.csv");
                std::fs::create_dir_all(csv_path.parent().unwrap()).unwrap();
                let mut w = BufWriter::new(std::fs::File::create(&csv_path).unwrap());
                writeln!(
                    w,
                    "Timestamp,Crate_ID,Shift,Verdict,Total_Packets,Liters,Value_Rs,Breakdown"
                )
                .unwrap();

                for r in 0..rows_per_shift {
                    let dt = base_dt + chrono::Duration::seconds(r as i64);
                    let ts_str = dt.format("%Y-%m-%d %H:%M:%S").to_string();
                    let cid = format!("CR-B{total_rows}-S{s_idx:03}-R{r:04}");
                    let verdict = "PASSED (12.0L / 24 Pkts)";
                    let breakdown = r#"{"blue_500":24}"#;
                    let ts_hms = dt.format("%H:%M:%S").to_string();
                    tx.execute(
                        "INSERT INTO crates (
                            shift_id, crate_id, created_at, timestamp_str, dominant_name, dominant_id,
                            raw_optical_packets, verified_packets, expected_packets,
                            total_liters, total_value_rs, is_compensated, overlap_note,
                            verdict, verdict_level, breakdown_json, snapshot_url, thumbnail_url
                        ) VALUES (?1, ?2, ?3, ?4, 'Blue (500ml)', 'blue_500', 24, 24, 24, 12.0, 528.0, 0, '', ?5, 'pass', ?6, '', '')",
                        rusqlite::params![shift.shift_id, cid, ts_str, ts_hms, verdict, breakdown],
                    )
                    .unwrap();
                    writeln!(
                        w,
                        "{ts_str},{cid},{},{verdict},24,12,528,\"{{\\\"blue_500\\\":24}}\"",
                        info.label
                    )
                    .unwrap();
                }
                w.flush().unwrap();
            }
            tx.commit().unwrap();
        }

        let hub = std::sync::Arc::new(aavin_video::JpegStreamHub::new());
        let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
        let state = AppState::init(cfg, hub, cmd_tx).expect("AppState::init");
        assert!(!state.is_csv_reconcile_needed());

        let token = state.api_token().to_string();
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

        // Warm cache
        let (h, b) = http_get_auth(port, "/api/logs/hierarchy", &token).await;
        assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
        let warm_tree: serde_json::Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(total_hierarchy_crates(&warm_tree), total_rows as u64);

        // Measure healthy gated GET /api/logs/hierarchy (after change)
        let mut gated_ms = Vec::new();
        for _ in 0..20 {
            let t0 = Instant::now();
            let (h, b) = http_get_auth(port, "/api/logs/hierarchy", &token).await;
            let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
            assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
            let tree: serde_json::Value = serde_json::from_slice(&b).unwrap();
            assert_eq!(total_hierarchy_crates(&tree), total_rows as u64);
            gated_ms.push(dt_ms);
        }

        // Measure unconditional reconcile + build_logs_hierarchy (before change)
        let mut unconditional_ms = Vec::new();
        for _ in 0..10 {
            let t0 = Instant::now();
            let _ = aavin_store::reconcile_db_to_shift_logs(&state.cfg.logs_dir, &state.db, None)
                .unwrap();
            let tree = aavin_store::build_logs_hierarchy(
                &state.cfg.logs_dir,
                chrono::Local::now().naive_local(),
            );
            let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let count: usize = tree.months.iter().map(|m| m.metrics.crate_count).sum();
            assert_eq!(count, total_rows);
            unconditional_ms.push(dt_ms);
        }

        // Measure warm-cache build_logs_hierarchy directly
        let mut warm_direct_ms = Vec::new();
        for _ in 0..20 {
            let t0 = Instant::now();
            let tree = aavin_store::build_logs_hierarchy(
                &state.cfg.logs_dir,
                chrono::Local::now().naive_local(),
            );
            let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let count: usize = tree.months.iter().map(|m| m.metrics.crate_count).sum();
            assert_eq!(count, total_rows);
            warm_direct_ms.push(dt_ms);
        }

        gated_ms.sort_by(|a, b| a.total_cmp(b));
        unconditional_ms.sort_by(|a, b| a.total_cmp(b));
        warm_direct_ms.sort_by(|a, b| a.total_cmp(b));
        let p50_gated = gated_ms[gated_ms.len() / 2];
        let p50_uncond = unconditional_ms[unconditional_ms.len() / 2];
        let p50_direct = warm_direct_ms[warm_direct_ms.len() / 2];
        let speedup = p50_uncond / p50_gated.max(0.0001);

        println!(
            "100 shifts, {total_rows} crates: unconditional_reconcile+hierarchy p50 = {p50_uncond:.2} ms | healthy GET /api/logs/hierarchy p50 = {p50_gated:.2} ms | direct warm build_logs_hierarchy p50 = {p50_direct:.2} ms | speedup = {speedup:.1}x"
        );

        let _ = shutdown_tx.send(());
        let _ = srv.await;
        aavin_store::clear_csv_summary_cache_for_dir(&state.cfg.logs_dir);
        drop(state);
        let _ = std::fs::remove_dir_all(&data_dir);
    }
}

fn decode_http_chunked_body(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < raw.len() {
        let line_end = raw[i..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .expect("chunk size CRLF");
        let size_str = std::str::from_utf8(&raw[i..i + line_end])
            .expect("utf8 chunk size")
            .split(';')
            .next()
            .unwrap()
            .trim();
        let chunk_len = usize::from_str_radix(size_str, 16).expect("hex chunk size");
        i += line_end + 2;
        if chunk_len == 0 {
            break;
        }
        out.extend_from_slice(&raw[i..i + chunk_len]);
        i += chunk_len + 2; // trailing CRLF
    }
    out
}

#[tokio::test]
async fn csv_export_and_logs_export_stream_chunked_and_match_full_output() {
    let data_dir = temp_data_dir("csv_stream");
    let dist = real_frontend_dist();
    let cfg = ServerConfig::for_test(data_dir.clone(), dist);
    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);

    let state = AppState::init(cfg, jpeg_hub, cmd_tx).expect("AppState::init");
    let shift_id = state.runtime.lock().unwrap().shift_id;
    let token = state.api_token().to_string();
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

    // 1. Empty shift with no flat audit_log.csv -> 404.
    let (h, _) = http_get_auth(port, "/api/export_csv", &token).await;
    assert!(
        h.starts_with("HTTP/1.1 404"),
        "expected 404 on empty shift, got: {h}"
    );

    // 2. Empty shift with flat audit_log.csv -> still 404 (R03: never leak stale unscoped flat CSV).
    let flat_csv_path = state.cfg.logs_dir.join("audit_log.csv");
    let mut flat_expected =
        String::from("Timestamp,Crate_ID,Verdict,Total_Packets,Liters,Value_Rs,Breakdown\n");
    for i in 0..1200 {
        flat_expected.push_str(&format!(
            "2026-12-24 12:00:00,FLAT-CR-{i:05},PASSED (12.0L / 24 Pkts),24,12.0,528.0,\"{{\"\"blue_500\"\":24}}\"\n"
        ));
    }
    assert!(flat_expected.len() > 64 * 1024);
    std::fs::write(&flat_csv_path, &flat_expected).unwrap();

    let (h, _) = http_get_auth(port, "/api/export_csv", &token).await;
    assert!(
        h.starts_with("HTTP/1.1 404"),
        "expected 404 on empty shift even with flat audit_log.csv, got: {h}"
    );

    // 3. /api/logs/export streams large shift CSV (> 64 KiB) in chunks.
    let shift_folder = state
        .cfg
        .logs_dir
        .join("2026-12")
        .join("Week_52")
        .join("2026-12-24")
        .join("Shift_1_Morning");
    std::fs::create_dir_all(&shift_folder).unwrap();
    std::fs::write(shift_folder.join("audit_log.csv"), &flat_expected).unwrap();
    let (h, raw_b) = http_get_auth(
        port,
        "/api/logs/export?month=2026-12&week=Week_52&day=2026-12-24&shift=Shift_1_Morning",
        &token,
    )
    .await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(h.to_ascii_lowercase().contains("text/csv"), "{h}");
    assert!(
        h.to_ascii_lowercase()
            .contains("content-disposition: attachment; filename=\"aavin_audit_2026-12-24_shift_1_morning.csv\"")
            || h.contains("filename=\"aavin_audit_2026-12-24_Shift_1_Morning.csv\""),
        "{h}"
    );
    assert!(
        h.to_ascii_lowercase()
            .contains("transfer-encoding: chunked"),
        "{h}"
    );
    assert_eq!(decode_http_chunked_body(&raw_b), flat_expected.as_bytes());

    // 4. Multi-page SQLite shift (> 1000 rows) streams byte-identical CSV via /api/export_csv.
    let db_path = data_dir.join("aavin_production.db");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("PRAGMA synchronous=OFF; BEGIN TRANSACTION;")
            .unwrap();
        {
            let mut stmt = conn
                .prepare(
                    "INSERT INTO crates (
                        shift_id, crate_id, created_at, timestamp_str,
                        dominant_id, dominant_name, raw_optical_packets,
                        verified_packets, expected_packets, total_liters,
                        total_value_rs, is_compensated, overlap_note,
                        verdict, verdict_level, breakdown_json,
                        snapshot_url, thumbnail_url
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .unwrap();
            for i in 0..2350 {
                let cid = format!("STRM-CR-{i:05}");
                let verdict = if i % 7 == 0 {
                    "EMPTY CRATE, \"CHECK\""
                } else {
                    "PASSED (12.0L / 24 Pkts)"
                };
                stmt.execute(rusqlite::params![
                    shift_id,
                    cid,
                    "2026-12-24 12:00:00",
                    "12:00:00",
                    "blue_500",
                    "Aavin Delite 500ml",
                    24i64,
                    24i64,
                    24i64,
                    12.0f64,
                    528.0f64,
                    0i64,
                    "",
                    verdict,
                    "pass",
                    r#"{"blue_500":24}"#,
                    "",
                    "",
                ])
                .unwrap();
            }
        }
        conn.execute_batch("COMMIT;").unwrap();
    }

    let expected_rows = state
        .db
        .iter_shift_crates_for_csv_export(Some(shift_id))
        .unwrap();
    assert_eq!(expected_rows.len(), 2350);
    let mut wtr = csv::Writer::from_writer(Vec::new());
    wtr.write_record([
        "Timestamp",
        "Crate_ID",
        "Verdict",
        "Total_Packets",
        "Liters",
        "Value_Rs",
        "Breakdown",
    ])
    .unwrap();
    for r in expected_rows {
        wtr.write_record([
            r.created_at,
            r.crate_id,
            r.verdict,
            r.verified_packets.to_string(),
            r.total_liters.to_string(),
            r.total_value_rs.to_string(),
            r.breakdown_json,
        ])
        .unwrap();
    }
    let expected_csv = wtr.into_inner().unwrap();

    let (h, raw_b) = http_get_auth(port, "/api/export_csv", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(h.to_ascii_lowercase().contains("text/csv"), "{h}");
    assert!(
        h.to_ascii_lowercase()
            .contains("transfer-encoding: chunked"),
        "{h}"
    );
    assert_eq!(decode_http_chunked_body(&raw_b), expected_csv);

    let _ = shutdown_tx.send(());
    let _ = srv.await;
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);
}
