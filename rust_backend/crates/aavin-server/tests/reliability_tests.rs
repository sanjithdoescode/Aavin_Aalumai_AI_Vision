use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use aavin_server::{
    AppState, PipelineCmd, ServerConfig, VisionPipeline, build_router, compute_gate_coords,
    flush_auto_log_exits, step_tracking_for_frame,
};
use aavin_track::{
    ConveyorMotionDetector, CrateAccuracyRegulator, Detections, SegmentedCrate,
    segment_crates_and_packets,
};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_rel_test_{tag}_{}_{}",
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

async fn http_get(port: u16, path: &str) -> (String, Vec<u8>) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect test server");
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    stream.flush().await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http header");
    (
        String::from_utf8_lossy(&buf[..split]).to_string(),
        buf[split + 4..].to_vec(),
    )
}

#[tokio::test]
async fn c3_healthz_returns_503_when_inference_fails_to_initialize() {
    let data_dir = temp_data_dir("c3_infer");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.no_infer = false;
    cfg.ort_lib_path = data_dir.join("missing_libonnxruntime.so");
    cfg.initial_camera_source = "-1".to_string();

    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, cmd_rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx.clone()).unwrap();
    let mut pipeline = VisionPipeline::start(state.clone(), cmd_rx, encoder).unwrap();

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sd_tx, sd_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = sd_rx.await;
            })
            .await
            .unwrap();
    });

    // Wait for inference initialization failure to register
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let prov = state.runtime.lock().unwrap().inference_provider.clone();
        if prov == "error" || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let (h, b) = http_get(port, "/healthz").await;
    let body: serde_json::Value = serde_json::from_slice(&b).unwrap();

    let _ = cmd_tx.send(PipelineCmd::Shutdown);
    let _ = sd_tx.send(());
    let _ = srv.await;
    jpeg_hub.close();
    tokio::task::spawn_blocking(move || pipeline.join())
        .await
        .ok();
    let _ = std::fs::remove_dir_all(&data_dir);

    assert!(
        h.starts_with("HTTP/1.1 503"),
        "Expected 503 when inference fails to init, got {h} with body {body}"
    );
    assert_eq!(body["status"], "degraded");
    assert_eq!(body["inference_provider"], "error");
    assert_eq!(body["ready"], false);
}

#[test]
fn c1_auto_log_preserves_and_retries_pending_exit_on_sqlite_lock() {
    let data_dir = temp_data_dir("c1_lock");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), jpeg_hub.clone(), cmd_tx).unwrap();
    state.db.set_busy_timeout_ms(20).unwrap();

    // Drive one crate through ROI and out the right side so pending_exits gets populated
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let img_w = 1280;
    let img_h = 720;
    let make_crate_det = |x1: i32, x2: i32, n_pkts: usize| {
        let mut boxes = vec![[x1 as f32, 160.0, x2 as f32, 520.0]];
        let mut scores = vec![0.92f32];
        let mut classes = vec![0i32];
        let cols = 6;
        let cw = (x2 - x1).max(60) as f32;
        for i in 0..n_pkts {
            let c = (i % cols) as f32;
            let r = (i / cols) as f32;
            let px1 = x1 as f32 + 12.0 + c * ((cw - 24.0) / cols as f32);
            let py1 = 172.0 + r * 80.0;
            boxes.push([px1, py1, px1 + 36.0, py1 + 48.0]);
            scores.push(0.85);
            classes.push(2);
        }
        (boxes, scores, classes)
    };
    for step in 0..22 {
        let x1 = 120 + step * 45;
        let x2 = (x1 + 430).min(img_w as i32);
        if x1 >= img_w as i32 - 30 {
            break;
        }
        let n_pkts = if x1 >= 150 && x2 <= 1200 { 24 } else { 10 };
        let (b, s, c) = make_crate_det(x1, x2, n_pkts);
        let (rw, rh) = reg.get_reference_crate_size();
        let pred = reg.get_predicted_crate_centers();
        let mut crates = segment_crates_and_packets(
            &b,
            &s,
            &c,
            img_w,
            img_h,
            56,
            "horizontal",
            rw,
            rh,
            None,
            Some(&pred),
        );
        reg.update_and_regulate(&mut crates, img_w, img_h, "horizontal", 0.20, true);
    }
    for _ in 0..5 {
        let mut empty: Vec<SegmentedCrate> = Vec::new();
        reg.update_and_regulate(&mut empty, img_w, img_h, "horizontal", 0.20, true);
    }
    assert!(
        !reg.collect_exited_crates(img_w, img_h, "auto", 6)
            .is_empty()
    );

    // Acquire exclusive SQLite write lock from external connection
    let locker = rusqlite::Connection::open(&cfg.db_path).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE;").unwrap();

    let epoch = state.shift_epoch.load(std::sync::atomic::Ordering::Acquire);
    let session_id = state.runtime.lock().unwrap().source_session_id;
    let snap = BgrImage::new(320, 180, 96);

    flush_auto_log_exits(
        &state,
        &mut reg,
        Some(&snap),
        img_w,
        img_h,
        epoch,
        session_id,
    )
    .unwrap();
    assert!(reg.pending_exits.is_empty());
    assert_eq!(state.staging_depth(), 1);
    assert_eq!(state.outbox.depth(), 0);
    state.flush_staging_to_outbox().unwrap();
    assert_eq!(state.staging_depth(), 0);
    assert_eq!(state.outbox.depth(), 1);
    assert!(state.drain_one().is_err());
    assert_eq!(state.db.count_all_crates().unwrap(), 0);
    assert_eq!(state.runtime.lock().unwrap().audit_errors, 1);
    assert_eq!(state.runtime.lock().unwrap().consecutive_db_failures, 1);
    assert_eq!(state.outbox.depth(), 1);
    assert!(state.reset_shift().is_err());

    // Simulate restart after losing all tracker and in-memory retry state.
    drop(reg);
    drop(state);
    locker.execute_batch("ROLLBACK;").unwrap();
    drop(locker);
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), jpeg_hub.clone(), tx).unwrap();
    assert_eq!(state.outbox.depth(), 1);
    let staged = state.outbox.front().unwrap().unwrap();
    assert!(state.drain_one().unwrap());
    assert_eq!(state.outbox.depth(), 0);
    assert!(
        cfg.snapshot_dir
            .join(format!("crate_{}.jpg", staged.record.crate_id))
            .exists()
    );
    // Crash after commit and before acknowledgement must not count twice.
    state.outbox.push(&staged).unwrap();
    assert!(state.drain_one().unwrap());
    assert!(!state.drain_one().unwrap());
    assert_eq!(state.db.count_all_crates().unwrap(), 1);
    assert_eq!(state.runtime.lock().unwrap().total_crates, 1);
    assert_eq!(state.runtime.lock().unwrap().total_packets, 24);
    assert_eq!(state.runtime.lock().unwrap().consecutive_db_failures, 0);

    jpeg_hub.close();
    encoder.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn c3_persistent_db_failures_degrade_readiness_while_livez_stays_ok() {
    let data_dir = temp_data_dir("c3_db_fail");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), jpeg_hub.clone(), cmd_tx).unwrap();
    state.db.set_busy_timeout_ms(10).unwrap();

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sd_tx, sd_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = sd_rx.await;
            })
            .await
            .unwrap();
    });

    let locker = rusqlite::Connection::open(&cfg.db_path).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE;").unwrap();

    for _ in 0..3 {
        let mut bd = BTreeMap::new();
        bd.insert("blue_500".to_string(), 24);
        assert!(
            state
                .persist_crate_and_emit(
                    None,
                    "blue_500".to_string(),
                    "Aavin Delite 500ml".to_string(),
                    24,
                    24,
                    24,
                    12.0,
                    528.0,
                    false,
                    String::new(),
                    "PASSED".to_string(),
                    "pass".to_string(),
                    bd,
                    None,
                )
                .is_err()
        );
    }

    let (lh, _) = http_get(port, "/livez").await;
    let (hh, hb) = http_get(port, "/healthz").await;
    let hbody: serde_json::Value = serde_json::from_slice(&hb).unwrap();

    locker.execute_batch("ROLLBACK;").unwrap();
    drop(locker);
    let _ = sd_tx.send(());
    let _ = srv.await;
    jpeg_hub.close();
    encoder.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);

    assert!(lh.starts_with("HTTP/1.1 200"), "{lh}");
    assert!(hh.starts_with("HTTP/1.1 503"), "{hh}");
    assert_eq!(hbody["status"], "degraded");
    assert_eq!(hbody["persistence_ok"], false);
    assert_eq!(hbody["consecutive_db_failures"], 3);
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
        .expect("http header");
    (
        String::from_utf8_lossy(&buf[..split]).to_string(),
        buf[split + 4..].to_vec(),
    )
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

#[tokio::test]
async fn h2_h3_h4_reset_atomicity_manual_dedup_and_reconnect_stale_guard() {
    use aavin_video::{CapturedVideoFrame, FramePayload, LatestFrameSlot};

    // H4 unit check: LatestFrameSlot stamps incrementing reconnect_epoch across reconnects
    let slot = LatestFrameSlot::new();
    slot.publish(CapturedVideoFrame {
        payload: FramePayload::HostBgr {
            frame: BgrImage::new(64, 64, 10),
            hq_frame: None,
        },
        captured_at: Instant::now(),
        frame_id: 1,
        loop_epoch: 0,
        reconnect_epoch: 0,
    });
    let f1 = slot.take_newer_than(0, Duration::from_millis(50)).unwrap();
    assert_eq!(f1.reconnect_epoch, 0);
    slot.notify_reconnect();
    slot.publish(CapturedVideoFrame {
        payload: FramePayload::HostBgr {
            frame: BgrImage::new(64, 64, 20),
            hq_frame: None,
        },
        captured_at: Instant::now(),
        frame_id: 2,
        loop_epoch: 0,
        reconnect_epoch: 0,
    });
    let f2 = slot.take_newer_than(1, Duration::from_millis(50)).unwrap();
    assert_eq!(f2.reconnect_epoch, 1);

    // Server tests for H2, H3, H4
    let data_dir = temp_data_dir("h234");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, cmd_rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx).unwrap();

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sd_tx, sd_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = sd_rx.await;
            })
            .await
            .unwrap();
    });

    let token = state.api_token().to_string();

    // H4: Stale frame must be rejected on manual trigger
    {
        let mut rt = state.runtime.lock().unwrap();
        rt.annotated_frame = Some(std::sync::Arc::new(BgrImage::new(320, 180, 96)));
        rt.current_frame.has_crate = true;
        rt.current_frame.is_stalled = true;
        rt.current_frame.pipeline_status = "STALE".to_string();
        rt.current_frame.frame_age_ms = 4000.0;
        rt.active_track_id = Some(42);
    }
    let (sh, _) = http_post_json_auth(port, "/api/trigger_crate", "{}", &token).await;
    assert!(
        sh.starts_with("HTTP/1.1 409"),
        "Stale frame trigger must fail with 409: {sh}"
    );

    {
        let mut rt = state.runtime.lock().unwrap();
        rt.current_frame.is_stalled = false;
        rt.current_frame.pipeline_status = "LIVE".into();
        rt.current_frame.frame_age_ms = 10.0;
    }
    let (scanning, _) = http_post_json_auth(port, "/api/trigger_crate", "{}", &token).await;
    assert!(scanning.starts_with("HTTP/1.1 409"), "{scanning}");
    // Fresh frame with track 42 -> manual trigger succeeds once, second trigger returns 409,
    // and auto-exit flush with same (session_id, 42) skips duplicate persistence
    let session_id = {
        let mut rt = state.runtime.lock().unwrap();
        rt.current_frame.is_stalled = false;
        rt.current_frame.pipeline_status = "LIVE".to_string();
        rt.current_frame.frame_age_ms = 10.0;
        rt.current_frame.inspection_ready = true;
        rt.current_frame.dominant_id = "blue_500".to_string();
        rt.current_frame.dominant_name = "Aavin Delite 500ml".to_string();
        rt.current_frame.verified_packets = 24;
        rt.current_frame.expected_packets = 24;
        rt.current_frame.total_liters = 12.0;
        rt.current_frame.total_value_rs = 528.0;
        rt.current_frame.verdict = "PASSED".to_string();
        rt.current_frame.verdict_level = "pass".to_string();
        rt.current_frame
            .breakdown
            .insert("blue_500".to_string(), 24);
        rt.source_session_id
    };

    let (h1, _) = http_post_json_auth(port, "/api/trigger_crate", "{}", &token).await;
    assert!(h1.starts_with("HTTP/1.1 200"), "{h1}");
    assert_eq!(state.db.count_all_crates().unwrap(), 1);

    let mut saw_mark_cmd = false;
    while let Ok(cmd) = cmd_rx.try_recv() {
        if let PipelineCmd::MarkTrackLogged {
            session_id: sid,
            track_id: tid,
        } = cmd
        {
            assert_eq!(sid, session_id);
            assert_eq!(tid, 42);
            saw_mark_cmd = true;
        }
    }
    assert!(saw_mark_cmd, "Expected MarkTrackLogged command");

    let (h2, _) = http_post_json_auth(port, "/api/trigger_crate", "{}", &token).await;
    assert!(
        h2.starts_with("HTTP/1.1 409"),
        "Repeat manual trigger must return 409: {h2}"
    );

    // Simulate auto-exit for same (session_id, 42) -> must NOT insert duplicate
    let epoch = state.shift_epoch.load(std::sync::atomic::Ordering::Acquire);
    let skipped = state
        .persist_crate_checked(
            Some(epoch),
            Some(42),
            Some((session_id, 42)),
            "blue_500".to_string(),
            "Aavin Delite 500ml".to_string(),
            24,
            24,
            24,
            12.0,
            528.0,
            false,
            String::new(),
            "PASSED".to_string(),
            "pass".to_string(),
            BTreeMap::from([("blue_500".to_string(), 24)]),
            None,
        )
        .unwrap();
    assert!(
        skipped.is_none(),
        "Auto-exit must skip already-logged track"
    );
    assert_eq!(state.db.count_all_crates().unwrap(), 1);

    // H2: Reset shift atomicity + stale epoch guard prevents pre-reset exit from polluting new shift
    let pre_reset_epoch = state.shift_epoch.load(std::sync::atomic::Ordering::Acquire);
    let (rh, _) = http_post_json_auth(port, "/api/reset_shift", "{}", &token).await;
    assert!(rh.starts_with("HTTP/1.1 200"), "{rh}");
    assert_eq!(state.runtime.lock().unwrap().total_crates, 0);

    assert!(state.runtime.lock().unwrap().annotated_frame.is_none());
    assert!(state.trigger_manual_inspection().is_err());
    let after_reset = state
        .persist_crate_checked(
            Some(pre_reset_epoch),
            Some(99),
            Some((session_id, 99)),
            "blue_500".to_string(),
            "Aavin Delite 500ml".to_string(),
            24,
            24,
            24,
            12.0,
            528.0,
            false,
            String::new(),
            "PASSED".to_string(),
            "pass".to_string(),
            BTreeMap::from([("blue_500".to_string(), 24)]),
            None,
        )
        .unwrap();
    assert!(
        after_reset.is_none(),
        "Pre-reset epoch exit must not write to new shift"
    );
    assert_eq!(state.runtime.lock().unwrap().total_crates, 0);

    let _ = sd_tx.send(());
    let _ = srv.await;
    jpeg_hub.close();
    encoder.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn h1_concurrent_inspections_never_overwrite_shift_totals() {
    let data_dir = temp_data_dir("h1_conc");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx).unwrap();

    let n_threads = 6usize;
    let per_thread = 8usize;
    let mut handles = Vec::new();
    for t in 0..n_threads {
        let st: Arc<AppState> = Arc::clone(&state);
        handles.push(std::thread::spawn(move || {
            for i in 0..per_thread {
                let mut bd = BTreeMap::new();
                bd.insert("blue_500".to_string(), 24);
                st.persist_crate_and_emit(
                    Some((t * 100 + i + 1) as i64),
                    "blue_500".to_string(),
                    "Aavin Delite 500ml".to_string(),
                    24,
                    24,
                    24,
                    12.0,
                    528.0,
                    false,
                    "Exact 24 Packets".to_string(),
                    "PASSED (12.0L / 24 Pkts)".to_string(),
                    "pass".to_string(),
                    bd,
                    Some(BgrImage::new(64, 64, 80)),
                )
                .unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let expected = (n_threads * per_thread) as i64;
    let db_count = state.db.count_all_crates().unwrap();
    let (dc, dv) = aavin_store::ProductionDB::default_crate_and_variant_maps();
    let active_shift = state.db.get_or_create_active_shift(&dc, &dv).unwrap();
    let rt_total = state.runtime.lock().unwrap().total_crates;
    let rt_pkts = state.runtime.lock().unwrap().total_packets;

    jpeg_hub.close();
    encoder.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);

    assert_eq!(db_count, expected);
    assert_eq!(
        active_shift.total_crates, expected,
        "DB shift total_crates ({}) != crate row count ({})",
        active_shift.total_crates, db_count
    );
    assert_eq!(active_shift.total_packets, expected * 24);
    assert_eq!(rt_total, expected);
    assert_eq!(rt_pkts, expected * 24);
}

#[tokio::test]
async fn h5_graceful_shutdown_closes_active_sse_and_mjpeg_clients_promptly() {
    let data_dir = temp_data_dir("h5_shutdown");
    let cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx).unwrap();
    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let (sd_tx, sd_rx) = tokio::sync::oneshot::channel::<()>();
    let sd_state = Arc::clone(&state);
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = sd_rx.await;
                sd_state.request_shutdown();
            })
            .await;
    });

    // Open active SSE and MJPEG connections without closing them from client side
    let mut sse_conn = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    sse_conn
        .write_all(b"GET /api/v1/stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut sse_buf = [0u8; 512];
    let n = tokio::time::timeout(Duration::from_secs(2), sse_conn.read(&mut sse_buf))
        .await
        .expect("initial SSE event")
        .unwrap();
    assert!(n > 0);

    let mut mjpeg_conn = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    mjpeg_conn
        .write_all(b"GET /video_feed HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut mjpeg_buf = [0u8; 256];
    let n2 = tokio::time::timeout(Duration::from_secs(2), mjpeg_conn.read(&mut mjpeg_buf))
        .await
        .expect("initial MJPEG headers")
        .unwrap();
    assert!(n2 > 0);

    let t0 = Instant::now();
    let _ = sd_tx.send(());
    tokio::time::timeout(Duration::from_secs(2), srv)
        .await
        .expect("server must shut down within 2s despite active SSE/MJPEG streams")
        .expect("server task panicked");
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "shutdown took {:?} with active streams",
        t0.elapsed()
    );

    encoder.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn h8_non_720p_software_frame_uses_actual_dimensions_for_gate_roi_and_exit() {
    let (gx, gy) = compute_gate_coords(640, 480);
    assert!((gx - 320.0).abs() < 1e-6);
    assert!((gy - 249.6).abs() < 1e-6);

    let data_dir = temp_data_dir("h8_640x480");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.allow_replay_persistence = true;
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx).unwrap();
    let frame_shift_epoch = state.shift_epoch.load(std::sync::atomic::Ordering::Acquire);

    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let frame = BgrImage::new(640, 480, 120);

    // Move a crate across the center ROI of a 640x480 frame (with 6 packets inside) and exit right.
    // Under the old hardcoded 1280x720 bug, x1=220..x2=380 fell outside center ROI/gate (gate was at x=640!).
    for step in 0..24 {
        let x1 = 120.0 + (step as f32) * 32.0;
        let dets = if x1 < 610.0 {
            let x2 = (x1 + 170.0).min(639.0);
            let mut boxes = vec![[x1, 160.0, x2, 340.0]];
            let mut scores = vec![0.92f32];
            let mut classes = vec![0i32];
            for pi in 0..6 {
                let px1 = x1 + 10.0 + (pi % 3) as f32 * 45.0;
                let py1 = 175.0 + (pi / 3) as f32 * 50.0;
                if px1 + 30.0 <= x2 {
                    boxes.push([px1, py1, px1 + 30.0, py1 + 35.0]);
                    scores.push(0.88);
                    classes.push(2);
                }
            }
            Detections {
                boxes,
                scores,
                classes,
            }
        } else {
            Detections::empty()
        };

        let (_crates, _active_idx, _axis, gx_step, _gy_step) = step_tracking_for_frame(
            &dets,
            640,
            480,
            Some(&frame),
            None,
            &mut reg,
            &mut motion,
            0.20,
            false,
            0.04,
        );
        assert!((gx_step - 320.0).abs() < 1e-6);
        flush_auto_log_exits(
            &state,
            &mut reg,
            Some(&frame),
            640,
            480,
            frame_shift_epoch,
            1,
        )
        .unwrap();
    }
    while state.drain_one().unwrap() {}

    assert_eq!(
        state.db.count_all_crates().unwrap(),
        1,
        "Crate traversing 640x480 frame must cross ROI/gate and auto-log once"
    );

    jpeg_hub.close();
    encoder.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn h6_h7_h11_auth_cors_rtsp_redaction_confinement_and_upload_quota() {
    use std::os::unix::fs::PermissionsExt;

    let data_dir = temp_data_dir("h6_security");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "rtsp://admin:SuperSecretPass99@10.0.0.5:554/live/ch0".to_string();
    cfg.max_upload_dir_bytes = 64;
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx).unwrap();
    let token = state.api_token().to_string();

    // Token file must be created with 0600 permissions
    let tok_meta = std::fs::metadata(data_dir.join(".aavin_api_token")).unwrap();
    assert_eq!(tok_meta.permissions().mode() & 0o777, 0o600);

    // Raw RTSP password must be redacted from stats and diagnostics
    let stats_json = serde_json::to_string(&state.build_stats_payload()).unwrap();
    assert!(!stats_json.contains("SuperSecretPass99"), "{stats_json}");
    let diag_json = serde_json::to_string(&state.build_diagnostics_payload()).unwrap();
    assert!(!diag_json.contains("SuperSecretPass99"), "{diag_json}");

    // Upload file helper rejects traversal and non-video files, accepts .mp4 inside upload_dir
    std::fs::create_dir_all(data_dir.join("uploads")).unwrap();
    std::fs::write(data_dir.join("uploads/valid.mp4"), b"abc").unwrap();
    std::fs::write(data_dir.join("outside.mp4"), b"abc").unwrap();
    std::fs::write(data_dir.join("uploads/bad.txt"), b"abc").unwrap();
    assert!(
        aavin_server::pipeline::resolve_upload_file(&data_dir.join("uploads"), "../outside.mp4")
            .is_none()
    );
    assert!(
        aavin_server::pipeline::resolve_upload_file(&data_dir.join("uploads"), "bad.txt").is_none()
    );
    assert!(
        aavin_server::pipeline::resolve_upload_file(&data_dir.join("uploads"), "valid.mp4")
            .is_some()
    );

    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sd_tx, sd_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = sd_rx.await;
            })
            .await;
    });

    // Unauthenticated operational requests must return 401
    for (method_path, body) in [
        ("POST /api/settings", r#"{"confidence_threshold":0.5}"#),
        ("POST /api/trigger_crate", "{}"),
        ("POST /api/reset_shift", "{}"),
    ] {
        let path = method_path.strip_prefix("POST ").unwrap();
        let (h, _) = http_raw(
            port,
            &format!(
                "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(
            h.starts_with("HTTP/1.1 401"),
            "{method_path} expected 401, got {h}"
        );
    }

    // Disallowed Origin must NOT receive Access-Control-Allow-Origin
    let (cors_h, _) = http_raw(
        port,
        "GET /api/stats HTTP/1.1\r\nHost: localhost\r\nOrigin: https://evil.example\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        !cors_h
            .to_ascii_lowercase()
            .contains("access-control-allow-origin"),
        "Unexpected CORS allow header: {cors_h}"
    );

    // Cookie login via POST /api/auth/login authorizes diagnostics and mutations
    let login_body = serde_json::json!({ "token": token }).to_string();
    let (lh, _) = http_raw(
        port,
        &format!(
            "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{login_body}",
            login_body.len()
        ),
    )
    .await;
    assert!(lh.starts_with("HTTP/1.1 200 OK"), "{lh}");
    let cookie_kv = lh
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.eq_ignore_ascii_case("set-cookie") {
                Some(v.trim().split(';').next()?.to_string())
            } else {
                None
            }
        })
        .expect("Set-Cookie header from /api/auth/login");

    let (dh, _) = http_raw(
        port,
        &format!("GET /api/v1/diagnostics HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie_kv}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(dh.starts_with("HTTP/1.1 200 OK"), "{dh}");

    // Client-supplied forwarding metadata cannot change the rate-limit bucket.
    for i in 0..11 {
        let (header, _) = http_raw(port, &format!(
            "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 192.0.2.{i}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        )).await;
        let expected = if i == 10 {
            "HTTP/1.1 429"
        } else {
            "HTTP/1.1 401"
        };
        assert!(header.starts_with(expected), "{header}");
    }

    // Upload exceeding max_upload_dir_bytes (64 bytes, valid.mp4 is 3 bytes + 80 byte upload) -> 507 Insufficient Storage
    let boundary = "----QuotaBoundary";
    let payload_bytes = "A".repeat(80);
    let q_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"video\"; filename=\"over_quota.mp4\"\r\nContent-Type: video/mp4\r\n\r\n{payload_bytes}\r\n--{boundary}--\r\n"
    );
    let (qh, _) = http_raw(
        port,
        &format!(
            "POST /api/upload_video HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{q_body}",
            q_body.len()
        ),
    )
    .await;
    assert!(
        qh.starts_with("HTTP/1.1 507"),
        "Quota exceeded must return 507, got: {qh}"
    );

    let _ = sd_tx.send(());
    let _ = srv.await;
    jpeg_hub.close();
    encoder.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn binary_lifetime_and_source_readiness() {
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
        process::Command,
    };
    for source in ["sim", "cctv"] {
        let dir = temp_data_dir(source);
        let socket = dir.join("test.sock");
        let mut child = Command::new(env!("CARGO_BIN_EXE_aavin-server"))
            .env_remove("AAVIN_CCTV_PASS")
            .env_remove("AAVIN_CCTV_RTSP")
            .env("AAVIN_DATA_DIR", &dir)
            .args(["--no-infer", "--source", source, "--socket"])
            .arg(&socket)
            .spawn()
            .unwrap();
        let result = std::panic::catch_unwind(|| {
            let start = Instant::now();
            while !socket.exists() && start.elapsed() < Duration::from_secs(4) {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(if source == "sim" {
                5500
            } else {
                300
            }));
            let mut conn = UnixStream::connect(&socket).unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            conn.write_all(b"GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .unwrap();
            let mut response = String::new();
            conn.read_to_string(&mut response).unwrap();
            if source == "sim" {
                assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            } else {
                assert!(response.starts_with("HTTP/1.1 503"), "{response}");
                assert!(!response.contains("\"pipeline_status\":\"SIM\""));
            }
        });
        if child.try_wait().unwrap().is_none() {
            Command::new("kill")
                .arg("-TERM")
                .arg(child.id().to_string())
                .status()
                .unwrap();
        }
        let status = child.wait().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        result.unwrap();
        assert!(status.success());
    }
}

async fn http_raw_unix(sock_path: &std::path::Path, raw: &str) -> (String, Vec<u8>) {
    let mut stream = tokio::net::UnixStream::connect(sock_path)
        .await
        .expect("connect unix test server");
    stream.write_all(raw.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http header");
    (
        String::from_utf8_lossy(&buf[..split]).to_string(),
        buf[split + 4..].to_vec(),
    )
}

#[tokio::test]
async fn unix_socket_login_rate_limit_isolated_by_x_real_ip() {
    let data_dir = temp_data_dir("unix_rate_limit");
    let sock_path = data_dir.join("auth.sock");
    let cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx).unwrap();
    let token = state.api_token().to_string();

    let app = build_router(Arc::clone(&state));
    let listener = tokio::net::UnixListener::bind(&sock_path).unwrap();
    let (sd_tx, sd_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<aavin_server::routes::LoginPeer>(),
        )
        .with_graceful_shutdown(async move {
            let _ = sd_rx.await;
        })
        .await;
    });

    // 10 failed attempts for 192.0.2.10 exhaust that client's bucket -> 11th returns 429
    for i in 0..11 {
        let (header, _) = http_raw_unix(
            &sock_path,
            "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nX-Real-IP: 192.0.2.10\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        )
        .await;
        let expected = if i == 10 {
            "HTTP/1.1 429"
        } else {
            "HTTP/1.1 401"
        };
        assert!(header.starts_with(expected), "attempt {i}: {header}");
    }

    // A different client IP behind the same Unix proxy socket must not be locked out
    let login_body = serde_json::json!({ "token": token }).to_string();
    let (ok_header, _) = http_raw_unix(
        &sock_path,
        &format!(
            "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nX-Real-IP: 192.0.2.20\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{login_body}",
            login_body.len()
        ),
    )
    .await;
    assert!(
        ok_header.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK for 192.0.2.20, got: {ok_header}"
    );

    // Missing or malformed X-Real-IP safely falls back to the shared "unix" bucket
    for i in 0..5 {
        let (header, _) = http_raw_unix(
            &sock_path,
            "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        )
        .await;
        assert!(
            header.starts_with("HTTP/1.1 401"),
            "missing header attempt {i}: {header}"
        );
    }
    for i in 0..5 {
        let (header, _) = http_raw_unix(
            &sock_path,
            "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nX-Real-IP: not-an-ip\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        )
        .await;
        assert!(
            header.starts_with("HTTP/1.1 401"),
            "invalid header attempt {i}: {header}"
        );
    }
    let (fallback_429, _) = http_raw_unix(
        &sock_path,
        "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    )
    .await;
    assert!(
        fallback_429.starts_with("HTTP/1.1 429"),
        "expected 429 for fallback unix bucket, got: {fallback_429}"
    );

    // Valid client IP remains unaffected even when the "unix" fallback bucket is exhausted
    let (ok_other, _) = http_raw_unix(
        &sock_path,
        &format!(
            "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nX-Real-IP: 192.0.2.30\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{login_body}",
            login_body.len()
        ),
    )
    .await;
    assert!(
        ok_other.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK for 192.0.2.30, got: {ok_other}"
    );

    let _ = sd_tx.send(());
    let _ = srv.await;
    jpeg_hub.close();
    encoder.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn tcp_login_rate_limit_ignores_x_real_ip_and_x_forwarded_for() {
    let data_dir = temp_data_dir("tcp_rate_limit_spoof");
    let cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx).unwrap();

    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sd_tx, sd_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<aavin_server::routes::LoginPeer>(),
        )
        .with_graceful_shutdown(async move {
            let _ = sd_rx.await;
        })
        .await;
    });

    // Varying X-Real-IP and X-Forwarded-For headers must be ignored on direct TCP sockets
    for i in 0..11 {
        let (header, _) = http_raw(
            port,
            &format!(
                "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nX-Real-IP: 192.0.2.{i}\r\nX-Forwarded-For: 198.51.100.{i}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
            ),
        )
        .await;
        let expected = if i == 10 {
            "HTTP/1.1 429"
        } else {
            "HTTP/1.1 401"
        };
        assert!(header.starts_with(expected), "attempt {i}: {header}");
    }

    let _ = sd_tx.send(());
    let _ = srv.await;
    jpeg_hub.close();
    encoder.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);
}
