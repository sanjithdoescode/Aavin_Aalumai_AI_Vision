use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use aavin_server::pipeline::InferenceRecoveryTracker;
use aavin_server::shutdown::{coordinate_shutdown, serve_with_shutdown};
use aavin_server::{
    AppState, PipelineCmd, ServerConfig, VisionPipeline, build_router, spawn_gpu_poller,
};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_p1_test_{tag}_{}_{}",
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

#[test]
fn bug07_reinit_success_without_valid_frame_does_not_reset_attempts_loop() {
    let mut tracker = InferenceRecoveryTracker::new(5, 3);

    // Three consecutive cycles where InferenceEngine::new succeeds on reinit,
    // yet EVERY subsequent frame immediately fails inference without any on_success().
    for cycle in 0..3 {
        let mut last = Default::default();
        for _ in 0..5 {
            last = tracker.on_failure();
        }
        assert!(
            last.prolonged_loss,
            "cycle {cycle}: expected prolonged_loss"
        );
        assert!(
            last.should_reinit,
            "cycle {cycle}: expected should_reinit before budget exhaustion (attempts={})",
            tracker.reinit_attempts()
        );
        assert!(
            !last.exhausted,
            "cycle {cycle}: must not exhaust prematurely"
        );
        tracker.record_reinit_success();
    }

    // Fourth streak without any proven valid frame MUST report exhausted == true
    // instead of looping infinitely.
    let mut final_decision = Default::default();
    for _ in 0..5 {
        final_decision = tracker.on_failure();
    }
    assert!(
        final_decision.exhausted,
        "Expected exhaustion after 3 fruitless reinits without any valid frame; attempts={}",
        tracker.reinit_attempts()
    );
    assert!(!final_decision.should_reinit);

    // And a proven frame via on_success() clears both failures and reinit_attempts.
    tracker.on_success();
    assert_eq!(tracker.consecutive_failures(), 0);
    assert_eq!(tracker.reinit_attempts(), 0);
}

#[tokio::test]
async fn bug07_startup_retry_exhaustion_triggers_fatal_exit_and_wakes_server() {
    let dir = temp_data_dir("bug07_startup_fatal");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.no_infer = false;
    cfg.ort_lib_path = dir.join("missing_libonnxruntime.so");
    cfg.infer_init_max_retries = 2;
    cfg.infer_init_retry_delay = Duration::from_millis(25);
    cfg.initial_camera_source = "-1".to_string();

    let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx.clone()).unwrap();
    let ps_state = state.clone();
    let persistence = std::thread::Builder::new()
        .name("InspectionWriter".into())
        .spawn(move || ps_state.run_persistence_worker())
        .unwrap();
    let pipeline = VisionPipeline::start(state.clone(), rx, enc).unwrap();
    let tick_task = tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(60)).await;
    });
    let gpu_task = spawn_gpu_poller(state.clone(), Duration::from_secs(5));
    let app = build_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();

    let t0 = Instant::now();
    // External shutdown signal NEVER fires: serve_with_shutdown MUST wake from state.shutdown_tx!
    let (serve_res, stop_deadline) = tokio::time::timeout(
        Duration::from_secs(3),
        serve_with_shutdown(
            listener,
            app,
            &state,
            std::future::pending::<()>(),
            Duration::from_secs(2),
        ),
    )
    .await
    .expect("serve_with_shutdown did not wake after fatal startup inference exhaustion");

    assert!(
        state.fatal_inference_exit.load(Ordering::Acquire),
        "fatal_inference_exit must be true after startup retry exhaustion"
    );
    assert!(
        state.shutting_down.load(Ordering::Acquire),
        "shutting_down must be set on fatal startup failure"
    );

    let coord_res = coordinate_shutdown(
        state.clone(),
        &cfg,
        tick_task,
        gpu_task,
        pipeline,
        persistence,
        stop_deadline,
        serve_res,
    )
    .await;
    assert!(
        coord_res.is_err(),
        "fatal inference exhaustion must yield non-zero coordinator exit error"
    );
    assert!(
        t0.elapsed() < Duration::from_secs(3),
        "startup exhaustion shutdown took too long: {:?}",
        t0.elapsed()
    );

    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bug08_monotonic_stop_budget_enforces_deadline_and_unlinks_socket() {
    // Part 1: Graceful stop completes and unlinks Unix domain socket cleanly
    let dir1 = temp_data_dir("bug08_unix_ok");
    let sock1 = dir1.join("aavin.sock");
    let mut cfg1 = ServerConfig::for_test(dir1.clone(), real_frontend_dist());
    cfg1.no_infer = true;
    cfg1.use_socket = true;
    cfg1.socket_path = sock1.clone();
    cfg1.initial_camera_source = "-1".to_string();

    let enc1 = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (tx1, rx1) = bounded::<PipelineCmd>(16);
    let state1 = AppState::init(cfg1.clone(), enc1.hub(), tx1).unwrap();
    let ps_state1 = state1.clone();
    let persistence1 = std::thread::Builder::new()
        .name("InspectionWriter".into())
        .spawn(move || ps_state1.run_persistence_worker())
        .unwrap();
    let pipeline1 = VisionPipeline::start(state1.clone(), rx1, enc1).unwrap();
    let tick1 = tokio::spawn(async { tokio::time::sleep(Duration::from_secs(60)).await });
    let gpu1 = spawn_gpu_poller(state1.clone(), Duration::from_secs(5));
    let app1 = build_router(state1.clone());
    let listener1 = tokio::net::UnixListener::bind(&sock1).unwrap();
    assert!(sock1.exists());

    let (sd_tx1, sd_rx1) = tokio::sync::oneshot::channel::<()>();
    let state1_bg = state1.clone();
    let srv1 = tokio::spawn(async move {
        serve_with_shutdown(
            listener1,
            app1,
            &state1_bg,
            async move {
                let _ = sd_rx1.await;
            },
            Duration::from_secs(3),
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    let _ = sd_tx1.send(());
    let (serve_res1, deadline1) = srv1.await.unwrap();
    coordinate_shutdown(
        state1.clone(),
        &cfg1,
        tick1,
        gpu1,
        pipeline1,
        persistence1,
        deadline1,
        serve_res1,
    )
    .await
    .expect("graceful Unix socket shutdown should succeed");
    assert!(
        !sock1.exists(),
        "Unix socket must be unlinked after clean stop"
    );
    drop(state1);
    let _ = std::fs::remove_dir_all(&dir1);

    // Part 2: Blocked worker hits SINGLE monotonic stop budget (no summed phase timeouts) + unlinks socket
    let dir2 = temp_data_dir("bug08_budget");
    let sock2 = dir2.join("aavin_stuck.sock");
    let mut cfg2 = ServerConfig::for_test(dir2.clone(), real_frontend_dist());
    cfg2.no_infer = true;
    cfg2.use_socket = true;
    cfg2.socket_path = sock2.clone();
    cfg2.initial_camera_source = "-1".to_string();

    let enc2 = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (tx2, rx2) = bounded::<PipelineCmd>(16);
    let state2 = AppState::init(cfg2.clone(), enc2.hub(), tx2).unwrap();
    let pipeline2 = VisionPipeline::start(state2.clone(), rx2, enc2).unwrap();
    let release_stuck = Arc::new(AtomicBool::new(false));
    let rel_bg = Arc::clone(&release_stuck);
    let stuck_persistence = std::thread::spawn(move || {
        let start = Instant::now();
        while !rel_bg.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let tick2 = tokio::spawn(async { tokio::time::sleep(Duration::from_secs(60)).await });
    let gpu2 = spawn_gpu_poller(state2.clone(), Duration::from_secs(5));
    let app2 = build_router(state2.clone());
    let listener2 = tokio::net::UnixListener::bind(&sock2).unwrap();
    assert!(sock2.exists());

    let t0 = Instant::now();
    let (sd_tx2, sd_rx2) = tokio::sync::oneshot::channel::<()>();
    let state2_bg = state2.clone();
    let budget = Duration::from_millis(250);
    let srv2 = tokio::spawn(async move {
        serve_with_shutdown(
            listener2,
            app2,
            &state2_bg,
            async move {
                let _ = sd_rx2.await;
            },
            budget,
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let _ = sd_tx2.send(());
    let (serve_res2, deadline2) = srv2.await.unwrap();
    let res2 = coordinate_shutdown(
        state2.clone(),
        &cfg2,
        tick2,
        gpu2,
        pipeline2,
        stuck_persistence,
        deadline2,
        serve_res2,
    )
    .await;
    let elapsed = t0.elapsed();
    release_stuck.store(true, Ordering::Release);

    assert!(
        res2.is_err(),
        "blocked worker past monotonic stop deadline must return Err"
    );
    assert!(
        elapsed < Duration::from_millis(900),
        "monotonic 250ms stop budget overrun: {elapsed:?}"
    );
    assert!(
        !sock2.exists(),
        "Unix socket must still be unlinked when stop deadline expires"
    );
    drop(state2);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[tokio::test]
async fn bug09_rejected_switch_on_full_queue_does_not_bump_generation() {
    let dir = temp_data_dir("bug09_full_queue");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "-1".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(1);
    tx.try_send(PipelineCmd::ResetShift).unwrap();
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();

    assert_eq!(state.next_source_generation.load(Ordering::Acquire), 0);
    let (ok, msg) = aavin_server::routes::send_switch_source_now(&state, "-1".to_string()).await;
    assert!(!ok, "expected busy rejection, got ok={ok} msg={msg}");
    assert_eq!(
        state.next_source_generation.load(Ordering::Acquire),
        0,
        "rejected switch must NOT bump next_source_generation"
    );

    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bug09_non_standby_source_stays_opening_until_first_frame() {
    let dir = temp_data_dir("bug09_opening");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.no_infer = true;
    cfg.initial_camera_source = "0".to_string();
    let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, hub.clone(), tx.clone()).unwrap();
    let mut pipeline = VisionPipeline::start(state.clone(), rx, enc).unwrap();

    // Closed localhost RTSP URL produces zero frames so source must remain "opening"
    // rather than prematurely reporting "ready" with source_frame_id == None.
    let closed_port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let rtsp_src = format!("rtsp://127.0.0.1:{closed_port}/live/ch0");
    let (ok, msg) = aavin_server::routes::send_switch_source_now(&state, rtsp_src).await;
    assert!(ok, "switch to RTSP source failed: {msg}");

    let stats = state.build_stats_payload();
    assert_eq!(stats.source_generation, 1);
    assert!(
        stats.source_frame_id.is_none(),
        "closed RTSP port must not emit frames"
    );
    assert_eq!(
        stats.source_state, "opening",
        "non-standby source with zero frames must stay in 'opening' state until first valid frame arrives"
    );

    // Switching to SimulationSource ("-1") stays "opening" until first frame lands, then becomes "ready"
    let (ok_sim, msg_sim) =
        aavin_server::routes::send_switch_source_now(&state, "-1".to_string()).await;
    assert!(ok_sim, "switch to simulation failed: {msg_sim}");
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if state.build_stats_payload().source_state == "ready" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let sim_stats = state.build_stats_payload();
    assert_eq!(sim_stats.source_generation, 2);
    assert_eq!(sim_stats.source_state, "ready");
    assert!(sim_stats.source_frame_id.is_some());

    let _ = tx.send(PipelineCmd::Shutdown);
    hub.close();
    tokio::task::spawn_blocking(move || pipeline.join())
        .await
        .ok();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bug09_expired_and_cancelled_switch_during_open_delay_do_not_commit() {
    let dir = temp_data_dir("bug09_cancel_delay");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.no_infer = true;
    cfg.initial_camera_source = "0".to_string();
    cfg.test_switch_open_delay = Duration::from_millis(180);

    let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, hub.clone(), tx.clone()).unwrap();
    let mut pipeline = VisionPipeline::start(state.clone(), rx, enc).unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    let initial_state = {
        let rt = state.runtime.lock().unwrap();
        assert_eq!(rt.camera_index, "0");
        assert_eq!(rt.source_session_id, 1);
        rt.source_state.clone()
    };

    // 1. Caller cancels / times out while open_source is still sleeping 180ms:
    let cancelled_res = tokio::time::timeout(
        Duration::from_millis(40),
        aavin_server::routes::send_switch_source_now(&state, "-1".to_string()),
    )
    .await;
    assert!(cancelled_res.is_err(), "expected caller timeout after 40ms");
    tokio::time::sleep(Duration::from_millis(240)).await;
    {
        let rt = state.runtime.lock().unwrap();
        assert_eq!(rt.camera_index, "0", "cancelled switch must not commit");
        assert_eq!(
            rt.source_session_id, 1,
            "cancelled switch must not advance session"
        );
        assert_eq!(rt.source_state, initial_state);
    }

    // 2. Direct SwitchSource whose expires_at elapses DURING open_source must not commit:
    let next_gen = state.next_source_generation.load(Ordering::Acquire) + 1;
    let (rtx, rrx) = bounded(1);
    tx.send(PipelineCmd::SwitchSource {
        source: "-1".to_string(),
        generation: next_gen,
        expires_at: Instant::now() + Duration::from_millis(50),
        reply: rtx,
    })
    .unwrap();
    let exp_reply = tokio::task::spawn_blocking(move || rrx.recv_timeout(Duration::from_secs(2)))
        .await
        .unwrap()
        .unwrap();
    assert!(
        exp_reply.is_err(),
        "expired-during-open switch must return Err: {exp_reply:?}"
    );
    {
        let rt = state.runtime.lock().unwrap();
        assert_eq!(rt.camera_index, "0", "expired switch must not commit");
        assert_eq!(rt.source_session_id, 1);
        assert_eq!(rt.source_state, initial_state);
    }

    // 3. Subsequent healthy switch completes cleanly
    let (ok, msg) = aavin_server::routes::send_switch_source_now(&state, "-1".to_string()).await;
    assert!(ok, "valid subsequent switch should succeed: {msg}");
    {
        let rt = state.runtime.lock().unwrap();
        assert_eq!(rt.camera_index, "-1");
        assert_eq!(rt.source_session_id, 2);
    }

    let _ = tx.send(PipelineCmd::Shutdown);
    hub.close();
    tokio::task::spawn_blocking(move || pipeline.join())
        .await
        .ok();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bug13_concurrent_settings_serialize_sql_and_runtime_with_4_decimal_roi() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir = temp_data_dir("bug13_settings");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "-1".to_string();

    let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();
    let router = build_router(state.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sd_tx, sd_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                let _ = sd_rx.await;
            })
            .await;
    });

    async fn post_settings(port: u16, token: &str, body: &str) -> (u16, serde_json::Value) {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let req = format!(
            "POST /api/settings HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        s.flush().await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&buf[..split]);
        let code: u16 = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&buf[split + 4..]).unwrap();
        (code, json)
    }

    let token = state.api_token().to_string();
    let roi_val = 0.123456_f64;
    let body_one = serde_json::json!({
        "roi_margin": roi_val,
        "strict_counting": true,
        "error_correction_enabled": false,
    })
    .to_string();
    let (code, payload) = post_settings(port, &token, &body_one).await;
    assert_eq!(code, 200);
    let rt_roi = state.runtime.lock().unwrap().roi_margin;
    let db_roi_str = state.db.get_setting("roi_margin").unwrap().unwrap();
    let db_roi: f64 = db_roi_str.parse().unwrap();
    assert_eq!(
        rt_roi, db_roi,
        "runtime roi_margin={rt_roi} must exactly equal 4-decimal SQLite value={db_roi}"
    );
    assert_eq!(payload["settings"]["roi_margin"].as_f64(), Some(db_roi));

    // Fire 16 concurrent updates and verify final SQLite and runtime states NEVER diverge
    let mut handles = Vec::new();
    for i in 0..16usize {
        let tok = token.clone();
        let rm = 0.10 + (i as f64) * 0.01111;
        let strict = i % 2 == 0;
        let ec = i % 3 == 0;
        handles.push(tokio::spawn(async move {
            let body = serde_json::json!({
                "roi_margin": rm,
                "strict_counting": strict,
                "error_correction_enabled": ec,
            })
            .to_string();
            let (c, _) = post_settings(port, &tok, &body).await;
            assert_eq!(c, 200);
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
    {
        let final_rt = state.runtime.lock().unwrap();
        let db_roi_final: f64 = state
            .db
            .get_setting("roi_margin")
            .unwrap()
            .unwrap()
            .parse()
            .unwrap();
        let db_strict = state.db.get_setting("strict_counting").unwrap().unwrap() == "1";
        let db_ec = state
            .db
            .get_setting("error_correction_enabled")
            .unwrap()
            .unwrap()
            == "1";
        assert_eq!(final_rt.roi_margin, db_roi_final);
        assert_eq!(final_rt.strict_counting, db_strict);
        assert_eq!(final_rt.error_correction_enabled, db_ec);
    }

    let _ = sd_tx.send(());
    let _ = srv.await;
    hub.close();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}
