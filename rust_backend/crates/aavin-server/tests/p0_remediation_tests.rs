use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, atomic::Ordering};
use std::time::{Duration, Instant};

use aavin_core::{BgrImage, CrateRecord};
use aavin_server::{
    AppState, PipelineCmd, ServerConfig, build_router, flush_auto_log_exits,
    pipeline::{flush_exits_with_shutdown_policy, step_tracking_for_frame_with_axis},
};
use aavin_store::{OUTBOX_CAPACITY, OutboxFrame, PendingOutboxEntry, SnapshotEncoder};
use aavin_track::{ConveyorMotionDetector, CrateAccuracyRegulator, Detections};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_p0_test_{tag}_{}_{}",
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
        .join("../../..")
        .join("web_dashboard/frontend/dist")
}

async fn http_post_auth(port: u16, path: &str, body: &str, token: &str) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let sep = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP header separator");
    (
        String::from_utf8_lossy(&buf[..sep]).to_string(),
        buf[sep + 4..].to_vec(),
    )
}

fn sample_record(id: &str) -> CrateRecord {
    CrateRecord {
        crate_id: id.to_string(),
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
        verdict: "PASSED (12.0L / 24 Pkts)".to_string(),
        verdict_level: "pass".to_string(),
        breakdown: BTreeMap::from([("blue_500".to_string(), 24)]),
        snapshot_url: format!("/snapshots/crate_{id}.jpg"),
        thumbnail_url: format!("/snapshots/thumb_{id}.jpg"),
        db_row_id: None,
        id_ambiguous: None,
    }
}

fn drive_one_exit(
    reg: &mut CrateAccuracyRegulator,
    motion: &mut ConveyorMotionDetector,
    frame: &BgrImage,
) {
    let img_w = 1280usize;
    let img_h = 720usize;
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
        let (crates, ..) = step_tracking_for_frame_with_axis(
            &dets,
            img_w,
            img_h,
            Some(frame),
            None,
            reg,
            motion,
            "horizontal",
            0.20,
            false,
            0.04,
        );
        for c in &crates {
            if c.in_roi
                && let Some(tr) = reg.tracks.get_mut(&c.track_id)
                && tr.best_snapshot_frame.is_none()
            {
                tr.best_snapshot_frame = Some(Arc::new(frame.clone()));
            }
        }
    }
    for _ in 0..5 {
        let empty = Detections::empty();
        step_tracking_for_frame_with_axis(
            &empty,
            img_w,
            img_h,
            Some(frame),
            None,
            reg,
            motion,
            "horizontal",
            0.20,
            false,
            0.04,
        );
    }
}

#[tokio::test]
async fn bug01_quarantine_replay_coordinates_capacity_and_drain_makes_progress() {
    let dir = temp_data_dir("bug01");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();
    let shift_id = state.runtime.lock().unwrap().shift_id;

    // 1. Create a quarantined row with compressed JPEG evidence while retaining its valid JSON for replay.
    let frame_small = BgrImage::new(160, 90, 96);
    let mut snap_enc = SnapshotEncoder::new().unwrap();
    let (snap_jpeg, thumb_jpeg) = snap_enc.encode(&frame_small).unwrap();
    let q_id = "CR-BUG01-Q-0001";
    let valid_json = serde_json::to_string(&sample_record(q_id)).unwrap();
    {
        let conn = rusqlite::Connection::open(dir.join("pending_inspections.db")).unwrap();
        conn.execute(
            "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
             VALUES (?, ?, ?, '{bad-json', 160, 90, NULL, ?, ?)",
            rusqlite::params![q_id, shift_id, chrono::Local::now().to_rfc3339(), &snap_jpeg, &thumb_jpeg],
        )
        .unwrap();
    }
    drop(state);
    let (tx2, _rx2) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx2).unwrap();
    assert!(
        state
            .outbox
            .next_valid_entry_or_quarantine()
            .unwrap()
            .is_none()
    );
    assert_eq!(state.outbox.quarantined_count(), 1);
    assert_eq!(state.outbox.depth(), 0);

    // 2. Fill outbox to 127 pending entries and stage 1 valid 720p automatic exit (total = 128).
    let entries: Vec<PendingOutboxEntry> = (1..=127)
        .map(|i| PendingOutboxEntry {
            shift_id,
            observed: chrono::Local::now(),
            record: sample_record(&format!("CR-BUG01-{i:04}")),
            frame: Some(OutboxFrame::CompressedJpeg {
                width: frame_small.width,
                height: frame_small.height,
                snap_jpeg: snap_jpeg.clone(),
                thumb_jpeg: thumb_jpeg.clone(),
            }),
        })
        .collect();
    for chunk in entries.chunks(16) {
        state.outbox.push_entries_batch(chunk).unwrap();
    }
    assert_eq!(state.outbox.depth(), OUTBOX_CAPACITY - 1);

    let frame_720p = BgrImage::new(1280, 720, 64);
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let epoch = state.shift_epoch.load(Ordering::Acquire);
    drive_one_exit(&mut reg, &mut motion, &frame_720p);
    flush_auto_log_exits(&state, &mut reg, Some(&frame_720p), 1280, 720, epoch, 10).unwrap();
    assert_eq!(state.staging_depth(), 1);

    // 3. HTTP replay when 127 + 1 == 128 must refuse cleanly until capacity is available.
    let app = build_router(Arc::clone(&state));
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
    let replay_body = serde_json::json!({
        "action": "replay",
        "record_json": valid_json,
    })
    .to_string();
    let (head, body) = http_post_auth(
        port,
        &format!("/api/outbox/quarantine/{q_id}/resolve"),
        &replay_body,
        &token,
    )
    .await;
    assert!(
        !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.1 404"),
        "Replay at 127 durable + 1 staged must refuse cleanly (not 200 or 404): {head} body={}",
        String::from_utf8_lossy(&body)
    );
    assert_eq!(state.outbox.depth(), 127);
    assert_eq!(state.staging_depth(), 1);
    assert_eq!(state.outbox.quarantined_count(), 1);

    // 4. Even if outbox directly hits 128 (e.g. via outbox replay) while 1 is staged,
    //    drain_batch(16) MUST still make progress by draining durable FIFO heads first.
    state.outbox.replay_quarantined(q_id, &valid_json).unwrap();
    assert_eq!(state.outbox.depth(), 128);
    assert_eq!(state.staging_depth(), 1);
    let progressed = state.drain_batch(16).unwrap();
    assert!(
        progressed > 0,
        "drain_batch must drain durable FIFO heads when staging cannot fit"
    );

    // Finish draining everything via persistence worker + bounded shutdown.
    let ws = Arc::clone(&state);
    let worker = std::thread::spawn(move || ws.run_persistence_worker());
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && (state.outbox.depth() > 0 || state.staging_depth() > 0) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    state.request_shutdown();
    worker.join().unwrap();

    assert_eq!(state.outbox.depth(), 0);
    assert_eq!(state.staging_depth(), 0);
    assert_eq!(state.outbox.quarantined_count(), 0);
    assert_eq!(state.db.count_all_crates().unwrap(), 129);
    assert!(!state.journal_blocked.load(Ordering::Acquire));

    let _ = sd_tx.send(());
    let _ = srv.await;
    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bug02_compression_failure_preserves_raw_exit_and_retries() {
    let dir = temp_data_dir("bug02_compress");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();

    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let epoch = state.shift_epoch.load(Ordering::Acquire);

    // Trigger TurboJPEG max dimension failure (> 65,500 px) on the collected exit snapshot.
    let ok_frame = BgrImage::new(320, 180, 77);
    drive_one_exit(&mut reg, &mut motion, &ok_frame);
    let _ = reg.collect_exited_crates(1280, 720, "ltr", 6);
    assert_eq!(reg.pending_exits.len(), 1);
    let bad_frame = BgrImage::new(65_536, 1, 77);
    for ex in reg.pending_exits.values_mut() {
        ex.snapshot_frame = Some(Arc::new(bad_frame.clone()));
    }
    flush_auto_log_exits(&state, &mut reg, Some(&bad_frame), 1280, 720, epoch, 1).unwrap();
    assert_eq!(state.staging_depth(), 1);

    // First flush must error and MUST NOT drop the failed raw item.
    assert!(state.flush_staging_to_outbox().is_err());
    assert_eq!(state.staging_depth(), 1);
    assert_eq!(state.outbox.depth(), 0);

    // Second flush must STILL see the retained raw item and return Err (never Ok(0)).
    assert!(
        state.flush_staging_to_outbox().is_err(),
        "second flush must retry preserved raw item and fail rather than returning Ok(0)"
    );
    assert_eq!(state.staging_depth(), 1);
    assert_eq!(state.outbox.depth(), 0);

    // Graceful shutdown with uncompressible raw item must still preserve recoverable RawBgr fallback
    // in pending_inspections.db without losing the accepted exit.
    state.request_shutdown();
    let ws = Arc::clone(&state);
    let worker = std::thread::spawn(move || ws.run_persistence_worker());
    worker.join().unwrap();
    assert_eq!(state.staging_depth(), 0);
    assert_eq!(
        state.outbox.depth() + state.outbox.unresolved_count(),
        1,
        "accepted exit must not disappear on shutdown compression failure"
    );

    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bug03_reset_shift_refuses_without_pipeline_pause_ack_and_returns_503() {
    let dir = temp_data_dir("bug03_no_pause");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();

    // Mark pipeline live without calling pipeline_quiesce_checkpoint().
    state.pipeline_started.store(true, Ordering::Release);
    let initial_epoch = state.shift_epoch.load(Ordering::Acquire);
    let initial_shift = state.runtime.lock().unwrap().shift_id;

    let app = build_router(Arc::clone(&state));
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
    let (head, _) = http_post_auth(port, "/api/reset_shift", "{}", &token).await;
    assert!(
        head.starts_with("HTTP/1.1 503"),
        "reset_shift without pipeline pause ack must return 503 Service Unavailable, got: {head}"
    );
    assert_eq!(state.shift_epoch.load(Ordering::Acquire), initial_epoch);
    assert_eq!(state.runtime.lock().unwrap().shift_id, initial_shift);

    // Also verify unresolved exits block reset_shift with 503 even when pipeline is not live.
    state.pipeline_started.store(false, Ordering::Release);
    state
        .outbox
        .record_unresolved_exit(
            "CR-UNRESOLVED-0001",
            initial_shift,
            chrono::Local::now(),
            &sample_record("CR-UNRESOLVED-0001"),
            "test unresolved",
        )
        .unwrap();
    let (head2, _) = http_post_auth(port, "/api/reset_shift", "{}", &token).await;
    assert!(
        head2.starts_with("HTTP/1.1 503"),
        "reset_shift with unresolved_exits > 0 must return 503, got: {head2}"
    );
    assert_eq!(state.shift_epoch.load(Ordering::Acquire), initial_epoch);

    let _ = sd_tx.send(());
    let _ = srv.await;
    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bug04_manual_reservation_failure_does_not_drop_competing_automatic_exit() {
    for fail_mode in ["snapshot", "sql"] {
        let dir = temp_data_dir(&format!("bug04_{fail_mode}"));
        let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
        cfg.initial_camera_source = "cctv".to_string();
        let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
        let hub = enc.hub();
        let (tx, _rx) = bounded::<PipelineCmd>(16);
        let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();

        let frame = BgrImage::new(320, 180, 90);
        let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
        let mut motion = ConveyorMotionDetector::new(1.2, 10);
        drive_one_exit(&mut reg, &mut motion, &frame);
        let _ = reg.collect_exited_crates(1280, 720, "ltr", 6);
        assert_eq!(reg.pending_exits.len(), 1);
        let tid = *reg.pending_exits.keys().next().unwrap();

        let session_id = state.runtime.lock().unwrap().source_session_id;
        let epoch = state.shift_epoch.load(Ordering::Acquire);
        {
            let mut rt = state.runtime.lock().unwrap();
            rt.source_logging_eligible = true;
            rt.annotated_frame = Some(Arc::new(frame.clone()));
            rt.active_track_id = Some(tid);
            rt.captured_at = Some(Instant::now());
            rt.current_frame.has_crate = true;
            rt.current_frame.inspection_ready = true;
            rt.current_frame.pipeline_status = "LIVE".to_string();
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
        }

        // Hold persist_lock behind a barrier before launching manual trigger.
        let persist_guard = state.persist_lock.lock().unwrap();
        let st_manual = Arc::clone(&state);
        let manual_handle = std::thread::spawn(move || st_manual.trigger_manual_inspection());
        // Wait for manual trigger to finish Phase 1 reservation and block on persist_lock.
        std::thread::sleep(Duration::from_millis(40));

        // Double-click while manual is in flight must be rejected cleanly.
        assert!(state.trigger_manual_inspection().is_err());

        // Inject failure on manual persistence before releasing persist_lock.
        if fail_mode == "snapshot" {
            std::fs::set_permissions(&cfg.snapshot_dir, std::fs::Permissions::from_mode(0o555))
                .unwrap();
        } else {
            let conn = rusqlite::Connection::open(&cfg.db_path).unwrap();
            conn.execute_batch(
                "CREATE TRIGGER trg_fail_bug04
                 BEFORE INSERT ON crates
                 BEGIN
                     SELECT RAISE(ABORT, 'injected bug04 sql fail');
                 END;",
            )
            .unwrap();
        }

        // Deliver competing auto-exit on another thread while manual holds persist_lock.
        let st_auto = Arc::clone(&state);
        let frame_auto = frame.clone();
        let auto_handle = std::thread::spawn(move || {
            let res = flush_exits_with_shutdown_policy(
                &st_auto,
                &mut reg,
                Some(&frame_auto),
                1280,
                720,
                epoch,
                session_id,
                "ltr",
            );
            (res, reg)
        });
        std::thread::sleep(Duration::from_millis(40));

        // Release persist_lock so manual fails, then restore snapshot_dir / drop SQL trigger for auto drain.
        drop(persist_guard);
        let manual_res = manual_handle.join().unwrap();
        assert!(
            manual_res.is_err(),
            "manual trigger must fail in {fail_mode} mode"
        );

        let (auto_res, reg_after) = auto_handle.join().unwrap();
        auto_res.expect("competing automatic exit must not fail");
        assert!(
            reg_after.tracks.get(&tid).is_none_or(|t| t.is_logged),
            "track must be marked logged by auto exit after manual failure"
        );

        if fail_mode == "snapshot" {
            std::fs::set_permissions(&cfg.snapshot_dir, std::fs::Permissions::from_mode(0o755))
                .unwrap();
        } else {
            let conn = rusqlite::Connection::open(&cfg.db_path).unwrap();
            conn.execute_batch("DROP TRIGGER trg_fail_bug04;").unwrap();
        }

        state.flush_staging_to_outbox().unwrap();
        while state.drain_one().unwrap() {}
        assert_eq!(
            state.db.count_all_crates().unwrap(),
            1,
            "exactly one automatic crate record must be committed when manual failed ({fail_mode})"
        );

        hub.close();
        enc.stop();
        drop(state);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn bug02_mixed_batch_preserves_fifo_and_undurable_shutdown_fails_explicitly() {
    let dir = temp_data_dir("bug02_mixed_undurable");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();
    let shift_id = state.runtime.lock().unwrap().shift_id;
    let epoch = state.shift_epoch.load(Ordering::Acquire);

    // Stage 3 exits: valid1 -> broken 65536x1 -> valid2
    let ok_frame = BgrImage::new(320, 180, 65);
    let bad_frame = BgrImage::new(65_536, 1, 65);
    for (idx, frame) in [(1u64, &ok_frame), (2u64, &bad_frame), (3u64, &ok_frame)] {
        let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
        let mut motion = ConveyorMotionDetector::new(1.2, 10);
        drive_one_exit(&mut reg, &mut motion, &ok_frame);
        let _ = reg.collect_exited_crates(1280, 720, "ltr", 6);
        for ex in reg.pending_exits.values_mut() {
            ex.snapshot_frame = Some(Arc::new(frame.clone()));
        }
        flush_auto_log_exits(&state, &mut reg, Some(frame), 1280, 720, epoch, 10 + idx).unwrap();
    }
    assert_eq!(state.staging_depth(), 3);

    // Flush hits bad item #2 after committing valid1 (#1) to outbox, leaving #2 and #3 in staging.
    assert!(state.flush_staging_to_outbox().is_err());
    assert_eq!(state.outbox.depth(), 1);
    assert_eq!(state.staging_depth(), 2);

    // Drain #1 and check it committed cleanly.
    assert!(state.drain_one().unwrap());
    assert_eq!(state.outbox.depth(), 0);
    assert_eq!(state.db.count_all_crates().unwrap(), 1);

    // Fill outbox to 128 and lock ProductionDB so remaining 2 staged items cannot reach outbox at stop.
    let mut snap_enc = SnapshotEncoder::new().unwrap();
    let (sj, tj) = snap_enc.encode(&ok_frame).unwrap();
    let fill: Vec<PendingOutboxEntry> = (1..=128)
        .map(|i| PendingOutboxEntry {
            shift_id,
            observed: chrono::Local::now(),
            record: sample_record(&format!("CR-FILL-{i:04}")),
            frame: Some(OutboxFrame::CompressedJpeg {
                width: ok_frame.width,
                height: ok_frame.height,
                snap_jpeg: sj.clone(),
                thumb_jpeg: tj.clone(),
            }),
        })
        .collect();
    for chunk in fill.chunks(16) {
        state.outbox.push_entries_batch(chunk).unwrap();
    }
    let locker = rusqlite::Connection::open(&cfg.db_path).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE;").unwrap();

    state.request_shutdown();
    let ws = Arc::clone(&state);
    let worker = std::thread::spawn(move || ws.run_persistence_worker());
    worker.join().unwrap();

    // Shutdown must surface failure and record both undurable staged items into unresolved_exits.
    assert!(state.final_shutdown_flush().is_err());
    assert!(state.shutdown_admission_failed.load(Ordering::Acquire));
    assert_eq!(state.outbox.unresolved_count(), 2);
    assert!(dir.join("unresolved_exits.jsonl").is_file());

    let _ = locker.execute_batch("ROLLBACK;");
    drop(locker);
    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bug03_live_quiesce_drains_pre_boundary_and_serializes_concurrent_resets() {
    let dir = temp_data_dir("bug03_live_quiesce");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();

    let ws = Arc::clone(&state);
    let worker = std::thread::spawn(move || ws.run_persistence_worker());

    // Simulate a live pipeline loop honoring pipeline_quiesce_checkpoint().
    state.pipeline_started.store(true, Ordering::Release);
    let ps = Arc::clone(&state);
    let stop_pipe = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sp = Arc::clone(&stop_pipe);
    let pipe_thread = std::thread::spawn(move || {
        while !sp.load(Ordering::Acquire) {
            ps.pipeline_quiesce_checkpoint();
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    // Stage an exit right before overlapping resets.
    let frame = BgrImage::new(320, 180, 77);
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let epoch0 = state.shift_epoch.load(Ordering::Acquire);
    drive_one_exit(&mut reg, &mut motion, &frame);
    flush_auto_log_exits(&state, &mut reg, Some(&frame), 1280, 720, epoch0, 1).unwrap();

    let s1 = Arc::clone(&state);
    let s2 = Arc::clone(&state);
    let r1 = std::thread::spawn(move || s1.reset_shift());
    let r2 = std::thread::spawn(move || s2.reset_shift());
    r1.join().unwrap().unwrap();
    r2.join().unwrap().unwrap();

    // The pre-boundary exit must have committed once into shift 1 before rotation!
    assert_eq!(state.db.count_all_crates().unwrap(), 1);
    assert_eq!(state.shift_epoch.load(Ordering::Acquire), epoch0 + 2);
    assert_eq!(state.runtime.lock().unwrap().total_crates, 0);

    stop_pipe.store(true, Ordering::Release);
    pipe_thread.join().unwrap();
    state.request_shutdown();
    worker.join().unwrap();
    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bug04_manual_success_full_cmd_queue_and_session_track_reuse() {
    let dir = temp_data_dir("bug04_success_fullcmd");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    // Full command channel (capacity 1)
    let (tx, _rx) = bounded::<PipelineCmd>(1);
    tx.try_send(PipelineCmd::UnlockToleranceTracks).unwrap();
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();

    let frame = BgrImage::new(320, 180, 90);
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    drive_one_exit(&mut reg, &mut motion, &frame);
    let _ = reg.collect_exited_crates(1280, 720, "ltr", 6);
    let tid = *reg.pending_exits.keys().next().unwrap();

    let session1 = state.runtime.lock().unwrap().source_session_id;
    let epoch = state.shift_epoch.load(Ordering::Acquire);
    {
        let mut rt = state.runtime.lock().unwrap();
        rt.source_logging_eligible = true;
        rt.annotated_frame = Some(Arc::new(frame.clone()));
        rt.active_track_id = Some(tid);
        rt.captured_at = Some(Instant::now());
        rt.current_frame.has_crate = true;
        rt.current_frame.inspection_ready = true;
        rt.current_frame.pipeline_status = "LIVE".to_string();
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
    }

    let persist_guard = state.persist_lock.lock().unwrap();
    let st_m = Arc::clone(&state);
    let seq_before = state.committed_marks_seq();
    let mh = std::thread::spawn(move || st_m.trigger_manual_inspection());
    std::thread::sleep(Duration::from_millis(40));

    let st_a = Arc::clone(&state);
    let frame_a = frame.clone();
    let ah = std::thread::spawn(move || {
        let res = flush_exits_with_shutdown_policy(
            &st_a,
            &mut reg,
            Some(&frame_a),
            1280,
            720,
            epoch,
            session1,
            "ltr",
        );
        (res, reg)
    });
    std::thread::sleep(Duration::from_millis(40));
    drop(persist_guard);

    assert!(mh.join().unwrap().is_ok());
    let (auto_res, reg_after) = ah.join().unwrap();
    auto_res.unwrap();
    assert!(reg_after.tracks[&tid].is_logged);
    assert!(state.committed_marks_seq() > seq_before);
    assert!(state.logged_tracks_for_session(session1).contains(&tid));
    assert_eq!(state.db.count_all_crates().unwrap(), 1);

    // Reusing the same track_id in session2 after a source switch must be allowed.
    let session2 = session1 + 1;
    let rec2 = state
        .persist_crate_checked(
            Some(epoch),
            Some(tid),
            Some((session2, tid)),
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
    assert!(rec2.is_some());
    assert_eq!(state.db.count_all_crates().unwrap(), 2);

    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}
