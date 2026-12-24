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
    assert!(dist.join("monitor.html").is_file(), "dist/monitor.html missing");
    let asset_name = find_first_asset(&dist);

    let mut cfg = ServerConfig::for_test(data_dir.clone(), dist);
    cfg.initial_camera_source = "cctv".to_string();
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY);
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
    assert!(h.to_ascii_lowercase().contains("cache-control: no-cache"), "{h}");
    assert!(!b.is_empty());

    let (h, _) = http_get(port, "/monitor").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");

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

    // 2. /healthz, /api/v1/diagnostics (requires auth), /api/stats, /api/cameras
    let token = state.api_token().to_string();
    let (h, b) = http_get(port, "/healthz").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let health: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(health["status"], "ok");
    assert!(health["stage_timings_ms"].is_object());
    assert!(health["gpu_total_mb"].as_i64().unwrap() > 0);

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

    let (h, b) = http_get(port, "/api/cameras").await;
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
        state.db.get_setting("error_correction_enabled").unwrap().as_deref(),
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
        rt.annotated_frame = Some(BgrImage::new(320, 180, 96));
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
        rt.current_frame.breakdown.insert("gold_500".to_string(), 22);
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
        assert!(Instant::now() < deadline, "snapshot JPEG never written: {snap_url}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (h, _) = http_get(port, "/snapshots/..%2F..%2Fetc%2Fpasswd").await;
    assert!(h.starts_with("HTTP/1.1 404"), "{h}");

    // 5. Shift logs hierarchy, records, export, and full CSV export
    let (h, b) = http_get(port, "/api/logs/hierarchy").await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let tree: serde_json::Value = serde_json::from_slice(&b).unwrap();
    let m = tree["months"][0]["id"].as_str().unwrap();
    let w = tree["months"][0]["weeks"][0]["id"].as_str().unwrap();
    let d = tree["months"][0]["weeks"][0]["days"][0]["id"].as_str().unwrap();
    let s = tree["months"][0]["weeks"][0]["days"][0]["shifts"][0]["id"]
        .as_str()
        .unwrap();

    let (h, b) = http_get(
        port,
        &format!("/api/logs/records?month={m}&week={w}&day={d}&shift={s}&limit=500"),
    )
    .await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let recs: Vec<serde_json::Value> = serde_json::from_slice(&b).unwrap();
    assert_eq!(recs[0]["crate_id"], crate_id);

    let (h, b) = http_get(
        port,
        &format!("/api/logs/export?month={m}&week={w}&day={d}&shift={s}"),
    )
    .await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    assert!(h.contains("text/csv"), "{h}");
    assert!(String::from_utf8_lossy(&b).contains(&crate_id));

    let (h, b) = http_get(port, "/api/export_csv").await;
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
        if let Ok(Ok(nr)) = tokio::time::timeout(Duration::from_millis(200), mjpeg_sock.read(&mut mjpeg_buf[total_read..])).await {
            if nr == 0 {
                break;
            }
            total_read += nr;
            if mjpeg_buf[..total_read].windows(2).any(|w| w == [0xFF, 0xD9]) {
                break;
            }
        }
    }
    let m_slice = &mjpeg_buf[..total_read];
    let m_str = String::from_utf8_lossy(m_slice);
    assert!(m_str.contains("multipart/x-mixed-replace; boundary=frame"), "{m_str}");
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

    let ok_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"video\"; filename=\"../test_clip.mp4\"\r\nContent-Type: video/mp4\r\n\r\nFAKE_MP4_BYTES\r\n--{boundary}--\r\n"
    );
    let (h, b) = http_raw(
        port,
        &format!(
            "POST /api/upload_video HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ok_body}",
            ok_body.len()
        ),
    )
    .await;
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
                assert!(text.contains("--frame\r\nContent-Type: image/jpeg"), "{text}");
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
