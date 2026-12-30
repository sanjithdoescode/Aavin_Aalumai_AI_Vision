use std::path::PathBuf;
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use aavin_server::{
    AppState, PipelineCmd, ServerConfig, VisionPipeline, build_router, flush_auto_log_exits,
    pipeline::step_tracking_for_frame_with_axis,
};
use aavin_track::{ConveyorMotionDetector, CrateAccuracyRegulator, Detections};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_audit_test_{tag}_{}_{}",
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
        .expect("http header");
    (
        String::from_utf8_lossy(&buf[..split]).to_string(),
        buf[split + 4..].to_vec(),
    )
}

#[tokio::test]
async fn c1_replay_and_sim_sources_block_manual_trigger_and_report_distinct_status() {
    let data_dir = temp_data_dir("c1_replay_block");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.no_infer = true;
    cfg.initial_camera_source = "-1".to_string();

    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, cmd_rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx.clone()).unwrap();
    let mut pipeline = VisionPipeline::start(state.clone(), cmd_rx, encoder).unwrap();

    // Wait for SIM pipeline frame to arrive
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let ready = {
            let rt = state.runtime.lock().unwrap();
            rt.source_frame_id.is_some()
        };
        if ready || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Inject a ready crate on SIM source -> manual trigger MUST be rejected (409)
    {
        let mut rt = state.runtime.lock().unwrap();
        rt.annotated_frame = Some(std::sync::Arc::new(BgrImage::new(320, 180, 96)));
        rt.current_frame.has_crate = true;
        rt.active_track_id = Some(1);
        rt.current_frame.inspection_ready = true;
        rt.current_frame.dominant_id = "red_1000".to_string();
        rt.current_frame.verified_packets = 12;
        rt.current_frame.expected_packets = 12;
        rt.current_frame.verdict = "PASSED".to_string();
        rt.current_frame.verdict_level = "pass".to_string();
    }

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
    let (h, b) = http_raw(
        port,
        &format!(
            "POST /api/trigger_crate HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        ),
    )
    .await;

    let _ = cmd_tx.send(PipelineCmd::Shutdown);
    let _ = sd_tx.send(());
    let _ = srv.await;
    jpeg_hub.close();
    tokio::task::spawn_blocking(move || pipeline.join())
        .await
        .ok();
    let db_cnt = state.db.count_all_crates().unwrap();
    let outbox_cnt = state.outbox.depth();
    drop(state);
    let _ = std::fs::remove_dir_all(&data_dir);

    assert!(
        h.starts_with("HTTP/1.1 409"),
        "SIM/REPLAY must reject manual trigger with 409, got: {h} body={}",
        String::from_utf8_lossy(&b)
    );
    assert_eq!(db_cnt, 0);
    assert_eq!(outbox_cnt, 0);
}

fn drive_one_pass_and_flush(
    state: &AppState,
    reg: &mut CrateAccuracyRegulator,
    motion: &mut ConveyorMotionDetector,
) -> anyhow::Result<bool> {
    let img_w = 1280usize;
    let img_h = 720usize;
    let blank = BgrImage::new(img_w, img_h, 120);
    let make_crate_det = |x1: f32, x2: f32, n_pkts: usize| {
        let mut boxes = vec![[x1, 150.0, x2, 510.0]];
        let mut scores = vec![0.92f32];
        let mut classes = vec![1i32];
        let cols = 2usize;
        let cw = (x2 - x1).max(60.0);
        for i in 0..n_pkts {
            let c = (i % cols) as f32;
            let r = (i / cols) as f32;
            let px1 = x1 + 16.0 + c * ((cw - 32.0) / cols as f32);
            let py1 = 165.0 + r * 52.0;
            boxes.push([px1, py1, px1 + 50.0, py1 + 42.0]);
            scores.push(0.88);
            classes.push(4);
        }
        Detections {
            boxes,
            scores,
            classes,
        }
    };

    for step in 0..22 {
        let x1 = 120.0 + step as f32 * 50.0;
        if x1 >= 1240.0 {
            break;
        }
        let x2 = (x1 + 320.0).min(1280.0);
        let cnt = if x1 >= 150.0 && x2 <= 1220.0 { 12 } else { 4 };
        let dets = make_crate_det(x1, x2, cnt);
        step_tracking_for_frame_with_axis(
            &dets,
            img_w,
            img_h,
            Some(&blank),
            None,
            reg,
            motion,
            "horizontal",
            0.20,
            false,
            0.04,
        );
    }
    for _ in 0..5 {
        let empty = Detections::empty();
        step_tracking_for_frame_with_axis(
            &empty,
            img_w,
            img_h,
            Some(&blank),
            None,
            reg,
            motion,
            "horizontal",
            0.20,
            false,
            0.04,
        );
    }
    let epoch = state.shift_epoch.load(std::sync::atomic::Ordering::Acquire);
    let session = state.runtime.lock().unwrap().source_session_id;
    let exited = !reg
        .collect_exited_crates(img_w, img_h, "auto", 6)
        .is_empty();
    if state.is_logging_allowed() {
        flush_auto_log_exits(state, reg, Some(&blank), img_w, img_h, epoch, session)?;
    } else {
        for ex in reg.collect_exited_crates(img_w, img_h, "auto", 6) {
            reg.mark_logged(Some(ex.track_id));
        }
    }
    Ok(exited)
}

#[test]
fn c1_ten_replay_loops_zero_prod_writes_and_ten_isolated_writes_and_restore_on_cctv() {
    // 1. Default replay mode (file:demo.mp4) -> 10 loops write 0 records, even with stage_exit blocked
    let prod_dir = temp_data_dir("c1_10loops_prod");
    let mut cfg = ServerConfig::for_test(prod_dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "file:conveyor_inspection_demo.mp4".to_string();
    cfg.allow_replay_persistence = false;
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = encoder.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);

    for _ in 0..10 {
        reg.reset();
        assert!(drive_one_pass_and_flush(&state, &mut reg, &mut motion).unwrap());
    }
    assert_eq!(state.outbox.depth(), 0);
    assert_eq!(state.db.count_all_crates().unwrap(), 0);

    // Switching back to production CCTV restores normal logging
    {
        let mut rt = state.runtime.lock().unwrap();
        rt.source_logging_eligible = true;
        rt.camera_index = "cctv".to_string();
        rt.source_session_id += 1;
    }
    reg.reset();
    assert!(drive_one_pass_and_flush(&state, &mut reg, &mut motion).unwrap());
    assert_eq!(state.staging_depth(), 1);
    state.flush_staging_to_outbox().unwrap();
    assert_eq!(state.outbox.depth(), 1);
    while state.drain_one().unwrap() {}
    assert_eq!(state.db.count_all_crates().unwrap(), 1);

    hub.close();
    encoder.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&prod_dir);

    // 2. Explicit isolated test mode -> 10 replay loops write 10 isolated events
    let iso_dir = temp_data_dir("c1_10loops_iso");
    let mut iso_cfg = ServerConfig::for_test(iso_dir.clone(), real_frontend_dist());
    iso_cfg.initial_camera_source = "file:conveyor_inspection_demo.mp4".to_string();
    iso_cfg.allow_replay_persistence = true;
    let mut encoder2 = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub2 = encoder2.hub();
    let (tx2, _rx2) = bounded::<PipelineCmd>(16);
    let iso_state = AppState::init(iso_cfg, hub2.clone(), tx2).unwrap();
    let mut reg2 = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion2 = ConveyorMotionDetector::new(1.2, 10);

    for _ in 0..10 {
        reg2.reset();
        iso_state.runtime.lock().unwrap().source_session_id += 1;
        assert!(drive_one_pass_and_flush(&iso_state, &mut reg2, &mut motion2).unwrap());
    }
    assert_eq!(iso_state.staging_depth(), 10);
    iso_state.flush_staging_to_outbox().unwrap();
    assert_eq!(iso_state.outbox.depth(), 10);
    while iso_state.drain_one().unwrap() {}
    assert_eq!(iso_state.db.count_all_crates().unwrap(), 10);

    hub2.close();
    encoder2.stop();
    drop(iso_state);
    let _ = std::fs::remove_dir_all(&iso_dir);
}

#[tokio::test]
async fn c1_live_file_replay_reports_replay_status_and_blocks_writes() {
    let dir = temp_data_dir("c1_live_file");
    write_test_clip(&dir);
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.no_infer = true;
    cfg.initial_camera_source = "file:demo.mp4".to_string();
    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = encoder.hub();
    let (tx, rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, hub.clone(), tx.clone()).unwrap();
    let mut pipeline = VisionPipeline::start(state.clone(), rx, encoder).unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_replay = false;
    while Instant::now() < deadline {
        let matched = {
            let rt = state.runtime.lock().unwrap();
            if rt.source_frame_id.is_some() && rt.current_frame.pipeline_status == "REPLAY" {
                assert!(!rt.source_logging_eligible);
                assert!(!rt.current_frame.logging_eligible);
                true
            } else {
                false
            }
        };
        if matched {
            saw_replay = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(saw_replay, "file replay must report pipeline_status=REPLAY");

    let (_, health) = state.build_health_payload();
    assert_eq!(health["pipeline_status"], "REPLAY");
    assert_eq!(health["logging_eligible"], false);

    let _ = tx.send(PipelineCmd::Shutdown);
    hub.close();
    tokio::task::spawn_blocking(move || pipeline.join())
        .await
        .ok();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn c5_server_env_db_precedence_restart_and_mid_track_strict_unlock() {
    let dir = temp_data_dir("c5_server_policy");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    cfg.strict_counting_default = true;
    cfg.error_correction_default = true;
    cfg.roi_margin_default = 0.26;
    cfg.conveyor_axis = "horizontal".to_string();
    cfg.belt_direction = "ltr".to_string();

    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();

    {
        let rt = state.runtime.lock().unwrap();
        assert!(rt.strict_counting);
        assert!(rt.error_correction_enabled);
        assert!((rt.roi_margin - 0.26).abs() < 1e-6);
    }
    let stats0 = state.build_stats_payload();
    assert!(stats0.strict_counting);
    assert!(stats0.error_correction_enabled);
    assert!(!stats0.effective_error_correction);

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
    let p1 = r#"{"strict_counting":false,"error_correction_enabled":true}"#;
    let (h1, b1) = http_raw(
        port,
        &format!(
            "POST /api/settings HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{p1}",
            p1.len()
        ),
    )
    .await;
    assert!(h1.starts_with("HTTP/1.1 200"), "{h1}");
    let j1: serde_json::Value = serde_json::from_slice(&b1).unwrap();
    assert_eq!(j1["settings"]["strict_counting"], false);
    assert_eq!(j1["settings"]["effective_error_correction"], true);

    // Tolerance-locked 11-pkt crate becomes locked at 12 when effective correction is true
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let blank = BgrImage::new(1280, 720, 120);
    let mut boxes = vec![[480.0f32, 150.0, 800.0, 510.0]];
    let mut scores = vec![0.92f32];
    let mut classes = vec![1i32];
    for i in 0..11 {
        let c = (i % 3) as f32;
        let r = (i / 3) as f32;
        let px1 = 490.0 + c * 95.0;
        let py1 = 165.0 + r * 75.0;
        boxes.push([px1, py1, px1 + 50.0, py1 + 42.0]);
        scores.push(0.88);
        classes.push(4);
    }
    let dets11 = Detections {
        boxes,
        scores,
        classes,
    };
    for _ in 0..5 {
        let (crates, ..) = step_tracking_for_frame_with_axis(
            &dets11,
            1280,
            720,
            Some(&blank),
            None,
            &mut reg,
            &mut motion,
            "horizontal",
            0.20,
            true,
            0.04,
        );
        assert_eq!(crates[0].verified_packets, 12);
    }
    assert!(reg.tracks[&1].is_passed_locked);

    // Toggle strict_counting ON -> must queue UnlockToleranceTracks and publish strict effective policy
    let p2 = r#"{"strict_counting":true,"roi_margin":0.18}"#;
    let (h2, b2) = http_raw(
        port,
        &format!(
            "POST /api/settings HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{p2}",
            p2.len()
        ),
    )
    .await;
    assert!(h2.starts_with("HTTP/1.1 200"), "{h2}");
    let j2: serde_json::Value = serde_json::from_slice(&b2).unwrap();
    assert_eq!(j2["settings"]["strict_counting"], true);
    assert_eq!(j2["settings"]["effective_error_correction"], false);
    assert!(matches!(
        rx.try_recv(),
        Ok(PipelineCmd::UnlockToleranceTracks)
    ));

    reg.unlock_tolerance_tracks();
    let (crates_after, ..) = step_tracking_for_frame_with_axis(
        &dets11,
        1280,
        720,
        Some(&blank),
        None,
        &mut reg,
        &mut motion,
        "horizontal",
        0.18,
        false,
        0.04,
    );
    assert_eq!(crates_after[0].verified_packets, 11);
    assert!(!crates_after[0].is_passed_locked);

    let (_, health) = state.build_health_payload();
    assert_eq!(health["strict_counting"], true);
    assert_eq!(health["effective_error_correction"], false);
    assert_eq!(health["conveyor_axis"], "horizontal");
    assert_eq!(health["belt_direction"], "ltr");

    let _ = sd_tx.send(());
    let _ = srv.await;
    hub.close();
    enc.stop();
    drop(state);

    // Simulate restart with same cfg & DB: DB settings must override env defaults
    let mut enc2 = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub2 = enc2.hub();
    let (tx2, _rx2) = bounded::<PipelineCmd>(16);
    let state2 = AppState::init(cfg, hub2.clone(), tx2).unwrap();
    {
        let rt2 = state2.runtime.lock().unwrap();
        assert!(rt2.strict_counting);
        assert!(rt2.error_correction_enabled);
        assert!((rt2.roi_margin - 0.18).abs() < 1e-4);
    }
    hub2.close();
    enc2.stop();
    drop(state2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c3_server_stall_recovery_prevents_recount_of_logged_parked_crate() {
    let dir = temp_data_dir("c3_server_stall");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();

    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let blank = BgrImage::new(1280, 720, 120);
    let make_det = |x1: f32, x2: f32| {
        let mut boxes = vec![[x1, 150.0, x2, 510.0]];
        let mut scores = vec![0.92f32];
        let mut classes = vec![1i32];
        let cw = (x2 - x1).max(60.0);
        for i in 0..12 {
            let c = (i % 3) as f32;
            let r = (i / 3) as f32;
            let px1 = x1 + 12.0 + c * ((cw - 24.0) / 3.0);
            let py1 = 165.0 + r * 75.0;
            boxes.push([px1, py1, px1 + 36.0, py1 + 42.0]);
            scores.push(0.88);
            classes.push(4);
        }
        Detections {
            boxes,
            scores,
            classes,
        }
    };

    // Crate enters, gets logged manually while parked near center
    let parked = make_det(490.0, 810.0);
    for _ in 0..7 {
        step_tracking_for_frame_with_axis(
            &parked,
            1280,
            720,
            Some(&blank),
            None,
            &mut reg,
            &mut motion,
            "horizontal",
            0.20,
            false,
            0.04,
        );
    }
    let locked = reg.tracks[&1].locked_result.clone().expect("locked");
    let epoch = state.shift_epoch.load(std::sync::atomic::Ordering::Acquire);
    let session = state.runtime.lock().unwrap().source_session_id;
    {
        let mut rt = state.runtime.lock().unwrap();
        rt.source_logging_eligible = true;
        rt.annotated_frame = Some(std::sync::Arc::new(blank.clone()));
        rt.active_track_id = Some(1);
        rt.captured_at = Some(Instant::now());
        rt.current_frame.has_crate = true;
        rt.current_frame.inspection_ready = true;
        rt.current_frame.pipeline_status = "LIVE".to_string();
        rt.current_frame.dominant_id = locked.dominant_id.clone();
        rt.current_frame.dominant_name = "Aavin TeaMate 1000ml".to_string();
        rt.current_frame.raw_optical_packets = locked.raw_optical_packets;
        rt.current_frame.verified_packets = locked.verified_packets;
        rt.current_frame.expected_packets = locked.expected_packets;
        rt.current_frame.total_liters = 12.0;
        rt.current_frame.total_value_rs = 816.0;
        rt.current_frame.is_compensated = locked.is_compensated;
        rt.current_frame.overlap_note = locked.regulation_note.clone();
        rt.current_frame.verdict = "PASSED".to_string();
        rt.current_frame.verdict_level = "pass".to_string();
        rt.current_frame.breakdown = locked.variant_counts.clone();
    }
    state.trigger_manual_inspection().unwrap();
    reg.mark_logged(Some(1));
    while state.drain_one().unwrap() {}
    assert_eq!(state.db.count_all_crates().unwrap(), 1);

    // Camera stalls & reconnects: parked crate reappears and exits right edge -> 0 new exits
    reg.on_camera_reconnect_or_stall(1280, 720, "ltr");
    for step in 0..14 {
        let x1 = 490.0 + step as f32 * 50.0;
        if x1 >= 1240.0 {
            break;
        }
        let d = make_det(x1, (x1 + 320.0).min(1280.0));
        step_tracking_for_frame_with_axis(
            &d,
            1280,
            720,
            Some(&blank),
            None,
            &mut reg,
            &mut motion,
            "horizontal",
            0.20,
            false,
            0.04,
        );
    }
    for _ in 0..4 {
        step_tracking_for_frame_with_axis(
            &Detections::empty(),
            1280,
            720,
            Some(&blank),
            None,
            &mut reg,
            &mut motion,
            "horizontal",
            0.20,
            false,
            0.04,
        );
    }
    aavin_server::flush_auto_log_exits_with_dir(
        &state,
        &mut reg,
        Some(&blank),
        1280,
        720,
        epoch,
        session,
        "ltr",
    )
    .unwrap();
    while state.drain_one().unwrap() {}
    assert_eq!(
        state.db.count_all_crates().unwrap(),
        1,
        "reappearing logged crate after stall recovery must not double-count"
    );

    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h2_journal_capacity_warning_frozen_identity_and_shutdown_unresolved_audit() {
    let dir = temp_data_dir("h2_journal");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();

    // Push 96 items -> pre-capacity warning triggers and healthz reports journal_warning=true
    let snap = BgrImage::new(32, 24, 50);
    for i in 1..=96 {
        let rec = aavin_core::CrateRecord {
            crate_id: format!("CR-H2-{i:04}"),
            timestamp: "10:00:00".to_string(),
            dominant_name: "Aavin Delite 500ml".to_string(),
            dominant_id: "blue_500".to_string(),
            raw_optical_packets: 24,
            verified_packets: 24,
            total_packets: 24,
            is_compensated: false,
            overlap_note: String::new(),
            expected_packets: 24,
            total_liters: 12.0,
            total_value_rs: 528.0,
            verdict: "PASSED".to_string(),
            verdict_level: "pass".to_string(),
            breakdown: Default::default(),
            snapshot_url: String::new(),
            thumbnail_url: String::new(),
            db_row_id: None,
            id_ambiguous: None,
        };
        state
            .outbox
            .push(&aavin_store::PendingInspection {
                shift_id: 1,
                observed: chrono::Local::now(),
                record: rec,
                frame: Some(snap.clone()),
            })
            .unwrap();
    }
    let (_, hz96) = state.build_health_payload();
    assert_eq!(hz96["journal_capacity"], 128);
    assert_eq!(hz96["journal_warning"], true);
    assert_eq!(hz96["journal_paused"], false);

    // Fill to 128 -> 129th rejected, journal_paused=true
    for i in 97..=128 {
        let rec = aavin_core::CrateRecord {
            crate_id: format!("CR-H2-{i:04}"),
            timestamp: "10:00:00".to_string(),
            dominant_name: "Aavin Delite 500ml".to_string(),
            dominant_id: "blue_500".to_string(),
            raw_optical_packets: 24,
            verified_packets: 24,
            total_packets: 24,
            is_compensated: false,
            overlap_note: String::new(),
            expected_packets: 24,
            total_liters: 12.0,
            total_value_rs: 528.0,
            verdict: "PASSED".to_string(),
            verdict_level: "pass".to_string(),
            breakdown: Default::default(),
            snapshot_url: String::new(),
            thumbnail_url: String::new(),
            db_row_id: None,
            id_ambiguous: None,
        };
        state
            .outbox
            .push(&aavin_store::PendingInspection {
                shift_id: 1,
                observed: chrono::Local::now(),
                record: rec,
                frame: Some(snap.clone()),
            })
            .unwrap();
    }
    assert_eq!(state.outbox.depth(), 128);

    // Now test frozen exit identity & bounded shutdown admission recording into unresolved_exits
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let blank = BgrImage::new(1280, 720, 120);
    let make_det = |x1: f32, x2: f32| {
        let mut boxes = vec![[x1, 150.0, x2, 510.0]];
        let mut scores = vec![0.92f32];
        let mut classes = vec![1i32];
        let cw = (x2 - x1).max(60.0);
        for i in 0..12 {
            let c = (i % 3) as f32;
            let r = (i / 3) as f32;
            let px1 = x1 + 12.0 + c * ((cw - 24.0) / 3.0);
            let py1 = 165.0 + r * 75.0;
            boxes.push([px1, py1, px1 + 36.0, py1 + 42.0]);
            scores.push(0.88);
            classes.push(4);
        }
        Detections {
            boxes,
            scores,
            classes,
        }
    };
    for step in 0..22 {
        let x1 = 120.0 + step as f32 * 50.0;
        if x1 >= 1240.0 {
            break;
        }
        step_tracking_for_frame_with_axis(
            &make_det(x1, (x1 + 320.0).min(1280.0)),
            1280,
            720,
            Some(&blank),
            None,
            &mut reg,
            &mut motion,
            "horizontal",
            0.20,
            false,
            0.04,
        );
    }
    for _ in 0..5 {
        step_tracking_for_frame_with_axis(
            &Detections::empty(),
            1280,
            720,
            Some(&blank),
            None,
            &mut reg,
            &mut motion,
            "horizontal",
            0.20,
            false,
            0.04,
        );
    }

    let epoch = state.shift_epoch.load(std::sync::atomic::Ordering::Acquire);
    let session = state.runtime.lock().unwrap().source_session_id;
    // Lock DB so shutdown drain cannot free outbox space during forced full-FIFO test
    let locker = rusqlite::Connection::open(dir.join("aavin_production.db")).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE;").unwrap();
    state.request_shutdown();
    let res = aavin_server::pipeline::flush_exits_with_shutdown_policy(
        &state,
        &mut reg,
        Some(&blank),
        1280,
        720,
        epoch,
        session,
        "ltr",
    );
    let _ = locker.execute_batch("ROLLBACK;");
    drop(locker);
    assert!(
        res.is_err(),
        "129th item cannot push into full FIFO during DB lock"
    );
    assert_eq!(state.outbox.depth(), 128);
    assert_eq!(state.outbox.unresolved_count(), 1);
    assert!(dir.join("unresolved_exits.jsonl").is_file());
    let (_, hz129) = state.build_health_payload();
    assert_eq!(hz129["journal_paused"], true);
    assert_eq!(hz129["unresolved_exits"], 1);

    hub.close();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn h3_stale_epoch_not_marked_logged_and_full_cmd_queue_shift_reset_barrier() {
    let dir = temp_data_dir("h3_epoch");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    // Fill cmd_tx completely (capacity 2) before reset_shift
    let (tx, rx) = bounded::<PipelineCmd>(2);
    tx.try_send(PipelineCmd::UnlockToleranceTracks).unwrap();
    tx.try_send(PipelineCmd::UnlockToleranceTracks).unwrap();
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();

    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let blank = BgrImage::new(1280, 720, 120);
    let make_det = |x1: f32, x2: f32| {
        let mut boxes = vec![[x1, 150.0, x2, 510.0]];
        let mut scores = vec![0.92f32];
        let mut classes = vec![1i32];
        let cw = (x2 - x1).max(60.0);
        for i in 0..12 {
            let c = (i % 3) as f32;
            let r = (i / 3) as f32;
            let px1 = x1 + 12.0 + c * ((cw - 24.0) / 3.0);
            let py1 = 165.0 + r * 75.0;
            boxes.push([px1, py1, px1 + 36.0, py1 + 42.0]);
            scores.push(0.88);
            classes.push(4);
        }
        Detections {
            boxes,
            scores,
            classes,
        }
    };
    for step in 0..22 {
        let x1 = 120.0 + step as f32 * 50.0;
        if x1 >= 1240.0 {
            break;
        }
        step_tracking_for_frame_with_axis(
            &make_det(x1, (x1 + 320.0).min(1280.0)),
            1280,
            720,
            Some(&blank),
            None,
            &mut reg,
            &mut motion,
            "horizontal",
            0.20,
            false,
            0.04,
        );
    }
    for _ in 0..5 {
        step_tracking_for_frame_with_axis(
            &Detections::empty(),
            1280,
            720,
            Some(&blank),
            None,
            &mut reg,
            &mut motion,
            "horizontal",
            0.20,
            false,
            0.04,
        );
    }

    let stale_epoch = state.shift_epoch.load(std::sync::atomic::Ordering::Acquire);
    let old_session = state.runtime.lock().unwrap().source_session_id;
    // Rotate shift while cmd_tx is completely full!
    state.reset_shift().unwrap();

    // Flushing with stale_epoch must NOT stage into new shift AND must NOT mark track logged!
    flush_auto_log_exits(
        &state,
        &mut reg,
        Some(&blank),
        1280,
        720,
        stale_epoch,
        old_session,
    )
    .unwrap();
    assert_eq!(state.outbox.depth(), 0);
    assert!(
        !reg.tracks[&1].is_logged,
        "stale-epoch rejection must NOT mark track logged"
    );
    drop(rx);
    hub.close();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn m9_settings_blocked_db_full_queue_unlock_and_revision() {
    let dir = temp_data_dir("m9_settings");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    // Pre-fill cmd_tx so try_send would fail; out-of-band unlock_tolerance_epoch must still advance!
    let (tx, _rx) = bounded::<PipelineCmd>(1);
    tx.try_send(PipelineCmd::ResetShift).unwrap();
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();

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

    // 1. Toggle strict_counting with full cmd_tx -> increments settings_revision & unlock_tolerance_epoch
    let body_ok = r#"{"strict_counting":true,"roi_margin":0.22}"#;
    let (h_ok, b_ok) = http_raw(
        port,
        &format!(
            "POST /api/settings HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_ok}",
            body_ok.len()
        ),
    )
    .await;
    assert!(h_ok.starts_with("HTTP/1.1 200"), "{h_ok}");
    let j_ok: serde_json::Value = serde_json::from_slice(&b_ok).unwrap();
    assert!(j_ok["settings_revision"].as_u64().unwrap() >= 1);
    assert!(
        state
            .unlock_tolerance_epoch
            .load(std::sync::atomic::Ordering::Acquire)
            >= 1
    );

    // 2. Block DB writes on app_settings -> POST /api/settings MUST return 503 and NOT mutate runtime!
    {
        let conn = rusqlite::Connection::open(dir.join("aavin_production.db")).unwrap();
        conn.execute(
            "CREATE TRIGGER block_settings_upd BEFORE INSERT ON app_settings BEGIN SELECT RAISE(ABORT, 'disk readonly'); END;",
            [],
        )
        .unwrap();
    }
    let body_fail = r#"{"strict_counting":false,"roi_margin":0.15}"#;
    let (h_fail, _) = http_raw(
        port,
        &format!(
            "POST /api/settings HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_fail}",
            body_fail.len()
        ),
    )
    .await;
    assert!(
        h_fail.starts_with("HTTP/1.1 503"),
        "blocked DB must fail settings save with 503, got {h_fail}"
    );
    assert!(
        state.runtime.lock().unwrap().strict_counting,
        "runtime must remain strict=true on DB save failure"
    );
    assert!((state.runtime.lock().unwrap().roi_margin - 0.22).abs() < 1e-4);

    let _ = sd_tx.send(());
    let _ = srv.await;
    hub.close();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn h1_stats_payload_computes_dynamic_age_and_exposes_persistence_health() {
    let dir = temp_data_dir("h1_stats");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();

    {
        let mut rt = state.runtime.lock().unwrap();
        rt.captured_at = Some(Instant::now() - Duration::from_millis(6000));
        rt.current_frame.frame_age_ms = 5.0; // stale cached field
        rt.current_frame.pipeline_status = "LIVE".to_string();
        rt.source_frame_id = Some(42);
    }
    state
        .journal_blocked
        .store(true, std::sync::atomic::Ordering::Release);
    let p_bad = state.build_stats_payload();
    assert!(p_bad.current_frame.frame_age_ms >= 5900.0);
    assert!(!p_bad.persistence_ok);
    assert!(p_bad.journal_blocked);
    assert!(!p_bad.counting_active);
    assert_eq!(p_bad.source_frame_id, Some(42));

    // Recover dynamically
    state
        .journal_blocked
        .store(false, std::sync::atomic::Ordering::Release);
    {
        let mut rt = state.runtime.lock().unwrap();
        rt.captured_at = Some(Instant::now() - Duration::from_millis(20));
    }
    let p_ok = state.build_stats_payload();
    assert!(p_ok.current_frame.frame_age_ms < 500.0);
    assert!(p_ok.persistence_ok);
    assert!(p_ok.counting_active);

    hub.close();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h4_nonblocking_cmd_submission_busy_on_full_queue_and_skips_expired_switch() {
    let dir = temp_data_dir("h4_cmd");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    // Bounded channel size 1, pre-filled so full!
    let (tx, _rx) = bounded::<PipelineCmd>(1);
    tx.try_send(PipelineCmd::ResetShift).unwrap();
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();

    let t0 = Instant::now();
    let (ok, msg) = aavin_server::routes::send_switch_source_now(&state, "-1".to_string()).await;
    assert!(!ok);
    assert!(
        t0.elapsed() < Duration::from_millis(250),
        "full command channel must return busy immediately without blocking: {:?}",
        t0.elapsed()
    );
    assert!(msg.to_ascii_lowercase().contains("busy"), "got: {msg}");

    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);

    // Part 2: Expired switch command is rejected by pipeline without switching source
    let dir2 = temp_data_dir("h4_exp");
    let mut cfg2 = ServerConfig::for_test(dir2.clone(), real_frontend_dist());
    cfg2.no_infer = true;
    cfg2.initial_camera_source = "-1".to_string();
    let enc2 = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub2 = enc2.hub();
    let (tx2, rx2) = bounded::<PipelineCmd>(8);
    let state2 = AppState::init(cfg2, hub2.clone(), tx2.clone()).unwrap();
    let mut pipeline2 = VisionPipeline::start(state2.clone(), rx2, enc2).unwrap();

    let (rtx, rrx) = bounded(1);
    tx2.send(PipelineCmd::SwitchSource {
        source: "0".to_string(),
        generation: 1,
        expires_at: Instant::now() - Duration::from_secs(1),
        reply: rtx,
    })
    .unwrap();
    let reply = tokio::task::spawn_blocking(move || rrx.recv_timeout(Duration::from_secs(2)))
        .await
        .unwrap()
        .unwrap();
    assert!(reply.is_err(), "expired switch must fail: {reply:?}");
    assert!(
        reply.unwrap_err().to_ascii_lowercase().contains("expired"),
        "expected expired error"
    );
    assert_eq!(state2.runtime.lock().unwrap().camera_index, "-1");

    let _ = tx2.send(PipelineCmd::Shutdown);
    hub2.close();
    tokio::task::spawn_blocking(move || pipeline2.join())
        .await
        .ok();
    drop(state2);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn h5_inference_recovery_preserves_occupancy_across_prolonged_loss() {
    use aavin_server::pipeline::InferenceRecoveryTracker;

    let mut tracker = InferenceRecoveryTracker::new(5, 3);
    // Transient single failure does not trip reinit or prolonged loss
    let d1 = tracker.on_failure();
    assert!(!d1.prolonged_loss);
    assert!(!d1.should_reinit);
    assert!(!d1.exhausted);

    // Recovered frame resets streak cleanly
    tracker.on_success();
    assert_eq!(tracker.consecutive_failures(), 0);

    // Sustained failures hit prolonged threshold -> triggers C3 occupancy safeguard + reinit attempt
    for _ in 0..4 {
        let d = tracker.on_failure();
        assert!(!d.prolonged_loss);
    }
    let d5 = tracker.on_failure();
    assert!(d5.prolonged_loss);
    assert!(d5.should_reinit);
    assert!(!d5.exhausted);

    // Exhausting bounded reinit budget surfaces fatal exhaustion cleanly
    tracker.record_reinit_failure(); // 1
    tracker.record_reinit_failure(); // 2
    let d_fin = tracker.record_reinit_failure(); // 3 == max
    assert!(d_fin.exhausted);
}

#[test]
fn m15_rolling_stage_timings_reflect_recent_window_and_drop_stale_baseline() {
    use aavin_server::telemetry::StageTimings;

    let timings = StageTimings::new();
    for _ in 0..240 {
        timings.record(1.0, 1.0, None, 1.0, None, 3.0);
    }
    for _ in 0..240 {
        timings.record(20.0, 30.0, None, 10.0, None, 60.0);
    }
    let (p50, p95) = timings.inference_p50_p95();
    assert!(
        p50 >= 25.0 && p95 >= 25.0,
        "rolling 240-sample window must reflect recent 30ms regime, got p50={p50}, p95={p95}"
    );
}

#[test]
fn h9_server_app_state_rejects_second_owner_across_alias() {
    let dir = temp_data_dir("h9_srv_main");
    let alias = dir
        .parent()
        .unwrap()
        .join(format!("h9_srv_alias_{}", std::process::id()));
    let _ = std::fs::remove_file(&alias);
    std::os::unix::fs::symlink(&dir, &alias).unwrap();

    let mut cfg1 = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg1.initial_camera_source = "cctv".to_string();
    let enc1 = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (tx1, _rx1) = bounded::<PipelineCmd>(8);
    let s1 = AppState::init(cfg1, enc1.hub(), tx1).unwrap();

    let mut cfg2 = ServerConfig::for_test(alias.clone(), real_frontend_dist());
    cfg2.initial_camera_source = "cctv".to_string();
    let enc2 = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (tx2, _rx2) = bounded::<PipelineCmd>(8);
    assert!(
        AppState::init(cfg2, enc2.hub(), tx2).is_err(),
        "second AppState on symlink alias must fail before hydration/writes"
    );

    enc2.hub().close();
    enc1.hub().close();
    drop(s1);
    let _ = std::fs::remove_file(&alias);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h11_server_healthz_degrades_on_quarantined_outbox_and_resolves_via_api() {
    let dir = temp_data_dir("h11_srv");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();

    let ok_rec = aavin_core::CrateRecord {
        crate_id: "CR-H11-SRV-OK".to_string(),
        timestamp: "10:00:00".to_string(),
        dominant_name: "Aavin TeaMate 1000ml".to_string(),
        dominant_id: "red_1000".to_string(),
        raw_optical_packets: 12,
        verified_packets: 12,
        total_packets: 12,
        is_compensated: false,
        overlap_note: String::new(),
        expected_packets: 12,
        total_liters: 12.0,
        total_value_rs: 816.0,
        verdict: "PASSED".to_string(),
        verdict_level: "pass".to_string(),
        breakdown: Default::default(),
        snapshot_url: String::new(),
        thumbnail_url: String::new(),
        db_row_id: None,
        id_ambiguous: None,
    };
    state
        .outbox
        .push(&aavin_store::PendingInspection {
            shift_id: 1,
            observed: chrono::Local::now(),
            record: ok_rec.clone(),
            frame: None,
        })
        .unwrap();
    {
        let conn = rusqlite::Connection::open(dir.join("pending_inspections.db")).unwrap();
        conn.execute(
            "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr)
             VALUES (0, 'CR-H11-SRV-BAD', 1, ?, '{bad-json', 0, 0, NULL)",
            [chrono::Local::now().to_rfc3339()],
        )
        .unwrap();
    }

    assert!(state.drain_one().unwrap());
    assert_eq!(state.db.count_all_crates().unwrap(), 1);
    let (healthy, hz) = state.build_health_payload();
    assert!(!healthy);
    assert_eq!(hz["quarantined_outbox_count"], 1);
    assert_eq!(hz["corrupt_pending"][0]["crate_id"], "CR-H11-SRV-BAD");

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
    let repaired = serde_json::json!({
        "action": "replay",
        "record_json": serde_json::to_string(&aavin_core::CrateRecord { crate_id: "CR-H11-SRV-BAD".to_string(), ..ok_rec }).unwrap()
    });
    let body = serde_json::to_string(&repaired).unwrap();
    let (h, b) = http_raw(
        port,
        &format!(
            "POST /api/outbox/quarantine/CR-H11-SRV-BAD/resolve HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    )
    .await;
    assert!(
        h.starts_with("HTTP/1.1 200"),
        "{h} {}",
        String::from_utf8_lossy(&b)
    );
    assert!(state.drain_one().unwrap());
    assert_eq!(state.db.count_all_crates().unwrap(), 2);
    assert_eq!(state.outbox.quarantined_count(), 0);

    let _ = sd_tx.send(());
    let _ = srv.await;
    hub.close();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn m11_rust_tta_schedule_zero_based_and_resets_on_source_switch() {
    use aavin_server::pipeline::should_allow_tta;

    assert_eq!(
        (0..6).map(should_allow_tta).collect::<Vec<_>>(),
        vec![true, false, true, false, true, false]
    );
    let src = include_str!("../src/pipeline.rs");
    assert!(
        src.contains("frame_counter = 0;"),
        "SwitchSource must reset processed frame_counter"
    );
    assert!(src.contains("should_allow_tta(frame_counter)"));
}

fn write_test_clip(dir: &std::path::Path) {
    std::fs::create_dir_all(dir.join("uploads")).unwrap();
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=duration=2:size=320x180:rate=15",
            "-pix_fmt",
            "yuv420p",
            "-y",
        ])
        .arg(dir.join("uploads/demo.mp4"))
        .status()
        .expect("ffmpeg is required to generate the isolated replay test clip");
    assert!(status.success(), "fixture encoding failed: {status}");
}

mod preview_continuity {
    use aavin_server::{AppState, PipelineCmd, ServerConfig, VisionPipeline};
    use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
    use std::{
        path::PathBuf,
        thread::sleep,
        time::{Duration, Instant},
    };
    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn until(f: impl Fn() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(8));
            sleep(Duration::from_millis(20))
        }
    }
    fn exercise(file: bool) {
        let dir = std::env::temp_dir().join(format!("test_stream_{}_{}", file, std::process::id()));
        let _cleanup = TempDirGuard(dir.clone());
        std::fs::create_dir_all(&dir).unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap()
            .to_owned();
        let mut cfg = ServerConfig::for_test(dir.clone(), root.join("web_dashboard/frontend/dist"));
        cfg.no_infer = true;
        cfg.initial_camera_source = if file { "file:demo.mp4" } else { "sim" }.into();
        cfg.max_fps = Some(if file { 10.0 } else { 15.0 });
        if file {
            super::write_test_clip(&dir);
            cfg.upload_dir = dir.join("uploads");
            cfg.video_max_loops = Some(6);
        }
        let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
        let hub = enc.hub();
        let _sub = hub.subscribe();
        let (tx, rx) = crossbeam_channel::bounded::<PipelineCmd>(16);
        let s = AppState::init(cfg, hub.clone(), tx.clone()).unwrap();
        let mut p = VisionPipeline::start(s.clone(), rx, enc).unwrap();
        until(|| hub.latest().is_some());
        if file {
            let start = Instant::now();
            let frames = s
                .processed_frames
                .load(std::sync::atomic::Ordering::Acquire);
            sleep(Duration::from_millis(550));
            let delta = s
                .processed_frames
                .load(std::sync::atomic::Ordering::Acquire)
                - frames;
            assert!(delta as f64 <= start.elapsed().as_secs_f64() * 10.0 + 1.0);
        }
        if !file {
            s.reset_shift().unwrap();
        }
        until(|| s.runtime.lock().unwrap().source_session_id > 1);
        let n = hub.metrics().published_frames;
        until(|| {
            hub.metrics().published_frames > n
                && hub
                    .latest()
                    .is_some_and(|f| f.session_id > 1 && f.session_id == hub.active_session())
        });
        if !file {
            // Switching to a file source under no_infer must also produce host preview frames.
            super::write_test_clip(&dir);
            let (rtx, rrx) = crossbeam_channel::bounded(1);
            tx.send(PipelineCmd::SwitchSource {
                source: "file:demo.mp4".into(),
                generation: 2,
                expires_at: Instant::now() + Duration::from_secs(5),
                reply: rtx,
            })
            .unwrap();
            rrx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
            let prev = hub.metrics().published_frames;
            until(|| {
                hub.metrics().published_frames > prev
                    && hub
                        .latest()
                        .is_some_and(|f| f.session_id > 2 && f.session_id == hub.active_session())
            });
        }
        assert_eq!(s.db.count_all_crates().unwrap(), 0);
        s.request_shutdown();
        p.join().unwrap();
    }
    #[test]
    fn reset_resumes_preview() {
        exercise(false)
    }
    #[test]
    fn replay_loop_resumes_preview() {
        exercise(true)
    }
}
