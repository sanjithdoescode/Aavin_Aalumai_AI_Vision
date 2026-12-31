use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use aavin_core::{BgrImage, CrateRecord};
use aavin_server::{
    AppState, PipelineCmd, STAGING_CAPACITY, ServerConfig, build_router, flush_auto_log_exits,
    pipeline::step_tracking_for_frame_with_axis,
};
use aavin_store::{InspectionOutbox, PendingInspection};
use aavin_track::{ConveyorMotionDetector, CrateAccuracyRegulator, Detections};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_staging_test_{tag}_{}_{}",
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

async fn http_raw(port: u16, req: &str) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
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

fn make_720p_frame(seed: u8) -> BgrImage {
    let mut img = BgrImage::new(1280, 720, seed);
    for y in 0..720usize {
        for x in 0..1280usize {
            let idx = (y * 1280 + x) * 3;
            img.data[idx] = ((x / 8) as u8).wrapping_add(seed);
            img.data[idx + 1] = ((y / 4) as u8).wrapping_add(seed);
            img.data[idx + 2] = (((x + y) / 10) as u8).wrapping_add(seed);
        }
    }
    img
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
        // Mirror VisionPipeline's best_snapshot_frame capture while the crate is in the ROI.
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

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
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

/// Repeatable 50-crate 1280x720 exit benchmark under concurrent `/api/trigger_crate` and
/// `/api/export_csv` load. Run with `--release -- --nocapture` to inspect p50/p95/p99 latencies.
#[tokio::test]
async fn bench_flush_auto_log_exits_50_crates_concurrent_load() {
    let dir = temp_data_dir("bench50");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(128);
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();

    // Start background InspectionWriter persistence worker
    let worker_state = Arc::clone(&state);
    let worker = std::thread::Builder::new()
        .name("InspectionWriterBench".into())
        .spawn(move || worker_state.run_persistence_worker())
        .unwrap();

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
    let running = Arc::new(AtomicBool::new(true));
    let manual_ok = Arc::new(AtomicUsize::new(0));
    let csv_ok = Arc::new(AtomicUsize::new(0));
    let frame_720p = make_720p_frame(42);

    // Concurrent manual trigger load (/api/trigger_crate)
    let r_trig = Arc::clone(&running);
    let st_trig = Arc::clone(&state);
    let tok_trig = token.clone();
    let m_ok = Arc::clone(&manual_ok);
    let trig_frame = frame_720p.clone();
    let trigger_task = tokio::spawn(async move {
        let mut tid = 10_000i64;
        while r_trig.load(Ordering::Acquire) {
            tid += 1;
            // Match the pipeline: prepare the frame before taking the runtime lock.
            let annotated = Arc::new(trig_frame.clone());
            {
                let mut rt = st_trig.runtime.lock().unwrap();
                rt.source_logging_eligible = true;
                rt.annotated_frame = Some(annotated);
                rt.active_track_id = Some(tid);
                rt.active_track_logged = false;
                rt.captured_at = Some(Instant::now());
                rt.current_frame.has_crate = true;
                rt.current_frame.inspection_ready = true;
                rt.current_frame.is_stalled = false;
                rt.current_frame.pipeline_status = "LIVE".to_string();
                rt.current_frame.frame_age_ms = 5.0;
                rt.current_frame.dominant_id = "blue_500".to_string();
                rt.current_frame.dominant_name = "Aavin Delite 500ml".to_string();
                rt.current_frame.raw_optical_packets = 24;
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
            let req = format!(
                "POST /api/trigger_crate HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {tok_trig}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
            );
            let (head, _) = http_raw(port, &req).await;
            if head.starts_with("HTTP/1.1 200") {
                m_ok.fetch_add(1, Ordering::Relaxed);
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    });

    // Concurrent CSV export load (/api/export_csv)
    let r_csv = Arc::clone(&running);
    let c_ok = Arc::clone(&csv_ok);
    let tok_csv = token.clone();
    let csv_task = tokio::spawn(async move {
        while r_csv.load(Ordering::Acquire) {
            let (head, _) = http_raw(
                port,
                &format!(
                    "GET /api/export_csv HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {tok_csv}\r\nConnection: close\r\n\r\n"
                ),
            )
            .await;
            if head.starts_with("HTTP/1.1 200") {
                c_ok.fetch_add(1, Ordering::Relaxed);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });

    // Run 50 consecutive 1280x720 crate exits on a dedicated vision-like thread
    let st_vis = Arc::clone(&state);
    let vis_frame = frame_720p.clone();
    let (latencies_ms, mut coordination_ms) = tokio::task::spawn_blocking(move || {
        let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
        let mut motion = ConveyorMotionDetector::new(1.2, 10);
        let mut samples = Vec::with_capacity(50);
        let mut coordination = Vec::with_capacity(50);

        for i in 0..50usize {
            reg.reset();
            drive_one_exit(&mut reg, &mut motion, &vis_frame);
            let epoch = st_vis.shift_epoch.load(Ordering::Acquire);
            let session_id = 100 + i as u64;

            // This thread is the sole automatic producer. Manual writes and
            // outbox acknowledgements do not contribute to this counter.
            let before = st_vis.admission_write_time();
            let t0 = Instant::now();
            loop {
                match flush_auto_log_exits(
                    &st_vis,
                    &mut reg,
                    Some(&vis_frame),
                    1280,
                    720,
                    epoch,
                    session_id,
                ) {
                    Ok(()) => break,
                    Err(e) => {
                        assert!(
                            t0.elapsed() < Duration::from_secs(10),
                            "admission stalled: {e:#}"
                        );
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
            let total = t0.elapsed();
            let storage = st_vis.admission_write_time() - before;
            assert!(!storage.is_zero() && storage <= total);
            samples.push(total.as_secs_f64() * 1000.0);
            coordination.push((total - storage).as_secs_f64() * 1000.0);
            // Pace at ~30 FPS (33.33 ms budget) between crate exits
            std::thread::sleep(Duration::from_millis(33));
        }
        (samples, coordination)
    })
    .await
    .unwrap();

    running.store(false, Ordering::Release);
    trigger_task.await.unwrap();
    csv_task.await.unwrap();
    let manual = manual_ok.load(Ordering::Relaxed);
    let exports = csv_ok.load(Ordering::Relaxed);
    let expected = 50 + manual as i64;

    // Wait for worker to drain remaining exits
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline
        && (state.staging_depth() > 0
            || state.outbox.depth() > 0
            || state.db.count_all_crates().unwrap() < expected)
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    coordination_ms.sort_by(f64::total_cmp);
    let coordination_p95 = percentile(&coordination_ms, 0.95);
    let coordination_p99 = percentile(&coordination_ms, 0.99);
    println!(
        "Admission excluding journal I/O: p95={coordination_p95:.3} ms | p99={coordination_p99:.3} ms"
    );
    let mut sorted = latencies_ms.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let p50 = percentile(&sorted, 0.50);
    let p95 = percentile(&sorted, 0.95);
    let p99 = percentile(&sorted, 0.99);
    let max_ms = *sorted.last().unwrap_or(&0.0);
    let frame_drops = latencies_ms.iter().filter(|&&ms| ms > 33.33).count();

    println!(
        "BENCH flush_auto_log_exits (50x 1280x720 crates, manual_ok={}, csv_ok={}): p50={:.3} ms | p95={:.3} ms | p99={:.3} ms | max={:.3} ms | frame_drops(>33.33ms)={}",
        manual, exports, p50, p95, p99, max_ms, frame_drops
    );

    state.request_shutdown();
    let _ = sd_tx.send(());
    srv.await.unwrap();
    tokio::task::spawn_blocking(move || worker.join())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state.staging_depth(), 0);
    assert_eq!(state.outbox.depth(), 0);
    hub.close();
    enc.stop();
    let total_persisted = state.db.count_all_crates().unwrap();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);

    assert!(
        manual > 0 && exports > 0,
        "both concurrent clients must succeed"
    );
    assert_eq!(latencies_ms.len(), 50);
    assert_eq!(
        total_persisted, expected,
        "expected 50 automatic exits plus every successful manual inspection"
    );

    // Each admission includes file and directory fsync. Qualify wall-clock
    // latency on the release workstation, including I/O in the frame budget.
    if !cfg!(debug_assertions) {
        assert_eq!(
            frame_drops, 0,
            "expected zero frame drops over 33.33 ms budget"
        );
        assert!(
            coordination_p95 < 1.0,
            "admission excluding journal I/O p95={coordination_p95:.3} ms"
        );
        assert!(
            coordination_p99 < 1.0,
            "admission excluding journal I/O p99={coordination_p99:.3} ms"
        );
    }
}

#[tokio::test]
async fn staging_backpressure_sets_journal_blocked_healthz_503_and_preserves_outbox() {
    let dir = temp_data_dir("backpressure");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, hub.clone(), tx).unwrap();

    // Seed one previously accepted outbox row that must NEVER be evicted under backpressure.
    let accepted = PendingInspection {
        shift_id: 1,
        observed: chrono::Local::now(),
        record: sample_record("CR-ACCEPTED-0001"),
        frame: Some(BgrImage::new(64, 48, 80)),
    };
    state.outbox.push(&accepted).unwrap();
    assert_eq!(state.outbox.depth(), 1);

    // Block pending_inspections.db so staging cannot flush if attempted.
    let locker = rusqlite::Connection::open(dir.join("pending_inspections.db")).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE;").unwrap();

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

    let frame = BgrImage::new(160, 90, 100);
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let epoch = state.shift_epoch.load(Ordering::Acquire);

    // Fill bounded staging channel completely (STAGING_CAPACITY = 32) without draining.
    for i in 0..STAGING_CAPACITY {
        reg.reset();
        drive_one_exit(&mut reg, &mut motion, &frame);
        flush_auto_log_exits(
            &state,
            &mut reg,
            Some(&frame),
            1280,
            720,
            epoch,
            200 + i as u64,
        )
        .unwrap();
    }
    assert_eq!(state.staging_depth(), STAGING_CAPACITY);
    assert!(!state.journal_blocked.load(Ordering::Acquire));

    // Next exit must hit backpressure: return Err, set journal_blocked=true, increment counter,
    // return HTTP 503 on /healthz, and leave the accepted outbox row untouched.
    reg.reset();
    drive_one_exit(&mut reg, &mut motion, &frame);
    let overflow = flush_auto_log_exits(
        &state,
        &mut reg,
        Some(&frame),
        1280,
        720,
        epoch,
        200 + STAGING_CAPACITY as u64,
    );
    assert!(
        overflow.is_err(),
        "overflow beyond STAGING_CAPACITY must fail with backpressure"
    );
    assert!(state.journal_blocked.load(Ordering::Acquire));
    assert!(state.staging_backpressure_events() >= 1);

    let (head, body) = http_raw(
        port,
        "GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    let hz: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!(
        head.starts_with("HTTP/1.1 503"),
        "expected 503 degraded, got {head} body={hz}"
    );
    assert_eq!(hz["status"], "degraded");
    assert_eq!(hz["journal_blocked"], true);
    assert_eq!(hz["staging_queue_depth"], STAGING_CAPACITY);
    assert_eq!(hz["staging_capacity"], STAGING_CAPACITY);
    assert!(hz["staging_backpressure_events"].as_u64().unwrap() >= 1);

    // Release SQLite lock and verify accepted row was never evicted and all 32 staged rows flush.
    locker.execute_batch("ROLLBACK;").unwrap();
    drop(locker);
    let head_before = state.outbox.front().unwrap().unwrap();
    assert_eq!(head_before.record.crate_id, "CR-ACCEPTED-0001");
    assert_eq!(state.flush_staging_to_outbox().unwrap(), STAGING_CAPACITY);
    assert_eq!(state.staging_depth(), 0);
    assert_eq!(state.outbox.depth(), STAGING_CAPACITY + 1);
    assert!(!state.journal_blocked.load(Ordering::Acquire));

    let _ = sd_tx.send(());
    let _ = srv.await;
    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn graceful_shutdown_flushes_in_memory_staged_exits_and_recovers_on_restart() {
    let dir = temp_data_dir("shutdown_flush");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();

    // Stage 5 exits purely in memory (no worker running yet).
    let frame = make_720p_frame(77);
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let epoch = state.shift_epoch.load(Ordering::Acquire);
    for i in 0..5usize {
        reg.reset();
        drive_one_exit(&mut reg, &mut motion, &frame);
        flush_auto_log_exits(
            &state,
            &mut reg,
            Some(&frame),
            1280,
            720,
            epoch,
            500 + i as u64,
        )
        .unwrap();
    }
    assert_eq!(state.staging_depth(), 5);
    assert_eq!(state.outbox.depth(), 0);

    // Start persistence worker and immediately request graceful shutdown (mirroring main.rs).
    state.request_shutdown();
    let ws = Arc::clone(&state);
    let worker = std::thread::spawn(move || ws.run_persistence_worker());
    worker.join().unwrap();
    assert_eq!(state.staging_depth(), 0);
    assert_eq!(state.outbox.depth(), 5);
    assert_eq!(state.db.count_all_crates().unwrap(), 0);

    // Simulate process restart by dropping AppState and re-initializing from the same data_dir.
    drop(state);
    let (tx2, _rx2) = bounded::<PipelineCmd>(16);
    let restarted = AppState::init(cfg.clone(), hub.clone(), tx2).unwrap();
    assert_eq!(restarted.outbox.depth(), 5);

    // Verify rows stored compact JPEGs (< 300 KB) instead of 2.76 MB raw BGR BLOBs.
    {
        let conn = rusqlite::Connection::open(dir.join("pending_inspections.db")).unwrap();
        let mut stmt = conn
            .prepare("SELECT length(bgr), length(snap_jpeg), length(thumb_jpeg) FROM pending")
            .unwrap();
        let rows: Vec<(Option<i64>, Option<i64>, Option<i64>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(rows.len(), 5);
        for (bgr_len, snap_len, thumb_len) in rows {
            assert!(
                bgr_len.is_none(),
                "new outbox rows must not store raw BGR BLOBs"
            );
            let s = snap_len.expect("snap_jpeg present");
            let t = thumb_len.expect("thumb_jpeg present");
            assert!(
                s > 1_000 && s < 400_000,
                "unexpected compact JPEG size: {s}"
            );
            assert!(t > 200 && t < 50_000, "unexpected thumbnail JPEG size: {t}");
        }
    }

    let mut drained = 0usize;
    while restarted.drain_one().unwrap() {
        drained += 1;
    }
    assert_eq!(drained, 5);
    assert_eq!(restarted.outbox.depth(), 0);
    assert_eq!(restarted.db.count_all_crates().unwrap(), 5);

    hub.close();
    enc.stop();
    drop(restarted);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn outbox_legacy_bgr_migration_and_compact_jpeg_roundtrip() {
    let dir = temp_data_dir("legacy_migration");
    let legacy_db = dir.join("pending_inspections.db");
    // Create a pre-migration database without snap_jpeg / thumb_jpeg columns.
    {
        let conn = rusqlite::Connection::open(&legacy_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE pending (
                id INTEGER PRIMARY KEY, crate_id TEXT NOT NULL UNIQUE,
                shift_id INTEGER NOT NULL, observed TEXT NOT NULL, record TEXT NOT NULL,
                width INTEGER NOT NULL, height INTEGER NOT NULL, bgr BLOB
             );
             CREATE TABLE quarantined_pending (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                crate_id TEXT NOT NULL, shift_id INTEGER NOT NULL, observed TEXT NOT NULL,
                raw_record TEXT NOT NULL, width INTEGER NOT NULL, height INTEGER NOT NULL,
                bgr BLOB, reason TEXT NOT NULL, quarantined_at TEXT NOT NULL,
                resolved_at TEXT, resolution TEXT
             );
             CREATE TABLE unresolved_exits (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                crate_id TEXT NOT NULL, shift_id INTEGER NOT NULL, observed TEXT NOT NULL,
                record TEXT NOT NULL, reason TEXT NOT NULL, created_at TEXT NOT NULL,
                resolved_at TEXT
             );",
        )
        .unwrap();
        let legacy_rec = sample_record("CR-LEGACY-0001");
        let legacy_img = BgrImage::new(64, 48, 128);
        conn.execute(
            "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr)
             VALUES (?, 1, ?, ?, ?, ?, ?)",
            rusqlite::params![
                legacy_rec.crate_id,
                chrono::Local::now().to_rfc3339(),
                serde_json::to_string(&legacy_rec).unwrap(),
                legacy_img.width,
                legacy_img.height,
                legacy_img.data.as_slice(),
            ],
        )
        .unwrap();
    }

    // Opening InspectionOutbox migrates schema cleanly while preserving the legacy row.
    let outbox = InspectionOutbox::open(&dir).unwrap();
    assert_eq!(outbox.depth(), 1);
    drop(outbox);

    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();

    // Stage one new exit (compressed JPEG) on top of the migrated legacy row.
    let frame = BgrImage::new(320, 180, 90);
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let epoch = state.shift_epoch.load(Ordering::Acquire);
    drive_one_exit(&mut reg, &mut motion, &frame);
    flush_auto_log_exits(&state, &mut reg, Some(&frame), 1280, 720, epoch, 1).unwrap();
    state.flush_staging_to_outbox().unwrap();
    assert_eq!(state.outbox.depth(), 2);

    // Drain both legacy BGR row and new compact JPEG row cleanly.
    assert!(state.drain_one().unwrap());
    assert!(state.drain_one().unwrap());
    assert!(!state.drain_one().unwrap());
    assert_eq!(state.db.count_all_crates().unwrap(), 2);
    assert!(cfg.snapshot_dir.join("crate_CR-LEGACY-0001.jpg").is_file());
    assert!(cfg.snapshot_dir.join("thumb_CR-LEGACY-0001.jpg").is_file());

    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn narrow_admission_lock_and_reset_shift_waits_for_staging_empty() {
    let dir = temp_data_dir("narrow_lock");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();
    let frame = make_720p_frame(11);
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    drive_one_exit(&mut reg, &mut motion, &frame);
    let epoch = state.shift_epoch.load(Ordering::Acquire);

    // Keep the writer locked until the automatic exit has been admitted.
    // A busy timeout bounds a regression that serializes both operations.
    let locker = rusqlite::Connection::open(&cfg.db_path).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE;").unwrap();

    {
        let mut rt = state.runtime.lock().unwrap();
        rt.source_logging_eligible = true;
        rt.annotated_frame = Some(Arc::new(BgrImage::new(320, 180, 96)));
        rt.active_track_id = Some(999);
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

    let st_manual = Arc::clone(&state);
    let manual_thread = std::thread::spawn(move || st_manual.trigger_manual_inspection());
    // Only the manual inspection writes a snapshot here. Its synced pair
    // proves it has passed admission before we attempt the unrelated exit.
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.snapshot_writer.dir_sync_count() == 0 {
        assert!(
            !manual_thread.is_finished() && Instant::now() < deadline,
            "manual inspection never reached snapshot persistence"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let t0 = Instant::now();
    flush_auto_log_exits(&state, &mut reg, Some(&frame), 1280, 720, epoch, 777).unwrap();
    let stall_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(state.staging_depth(), 1);
    assert_eq!(
        state.runtime.lock().unwrap().inflight_manual.len(),
        1,
        "automatic admission must finish before the manual write is released"
    );
    locker.execute_batch("ROLLBACK;").unwrap();
    manual_thread.join().unwrap().unwrap();
    if !cfg!(debug_assertions) {
        assert!(stall_ms < 5.0, "automatic admission took {stall_ms:.2} ms");
    }

    // A staged exit still prevents shift rotation even with an empty outbox.
    assert_eq!(state.outbox.depth(), 0);
    assert!(
        state.reset_shift().is_err(),
        "reset_shift must refuse to rotate shift while staging channel is non-empty"
    );

    // After draining staging -> outbox -> DB, reset_shift succeeds cleanly.
    while state.drain_one().unwrap() {}
    assert_eq!(state.staging_depth(), 0);
    assert_eq!(state.outbox.depth(), 0);
    state.reset_shift().unwrap();

    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn drain_batch_partial_failure_acknowledges_committed_and_retries_remaining_without_duplicates() {
    let dir = temp_data_dir("partial_batch_fail");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();
    let shift_id = state.runtime.lock().unwrap().shift_id;

    let mut snap_enc = aavin_store::SnapshotEncoder::new().unwrap();
    let frame = BgrImage::new(160, 90, 96);
    let (snap_jpeg, thumb_jpeg) = snap_enc.encode(&frame).unwrap();

    let entries: Vec<aavin_store::PendingOutboxEntry> = (1..=4)
        .map(|i| aavin_store::PendingOutboxEntry {
            shift_id,
            observed: chrono::Local::now(),
            record: sample_record(&format!("CR-PARTIAL-{i:04}")),
            frame: Some(aavin_store::OutboxFrame::CompressedJpeg {
                width: frame.width,
                height: frame.height,
                snap_jpeg: snap_jpeg.clone(),
                thumb_jpeg: thumb_jpeg.clone(),
            }),
        })
        .collect();
    assert_eq!(state.outbox.push_entries_batch(&entries).unwrap(), 4);
    assert_eq!(state.outbox.depth(), 4);

    // Inject a mid-batch SQLite failure on the 3rd crate inside ProductionDB.
    {
        let conn = rusqlite::Connection::open(&cfg.db_path).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER trg_inject_mid_batch_fail
             BEFORE INSERT ON crates
             WHEN NEW.crate_id = 'CR-PARTIAL-0003'
             BEGIN
                 SELECT RAISE(ABORT, 'injected mid-batch failure');
             END;",
        )
        .unwrap();
    }

    let err = state.drain_batch(16);
    assert!(err.is_err(), "mid-batch DB failure must return Err");

    // Items 1 & 2 must be committed and acknowledged; items 3 & 4 must remain in outbox for retry.
    assert_eq!(state.db.count_all_crates().unwrap(), 2);
    assert_eq!(state.outbox.depth(), 2);
    assert_eq!(
        state.snapshot_writer.dir_sync_count(),
        1,
        "4-item batch must execute only 1 directory sync_all"
    );
    let committed = state
        .db
        .get_crates_by_ids(&[
            "CR-PARTIAL-0001".to_string(),
            "CR-PARTIAL-0002".to_string(),
            "CR-PARTIAL-0003".to_string(),
            "CR-PARTIAL-0004".to_string(),
        ])
        .unwrap();
    assert!(committed.contains_key("CR-PARTIAL-0001"));
    assert!(committed.contains_key("CR-PARTIAL-0002"));
    assert!(!committed.contains_key("CR-PARTIAL-0003"));
    assert!(!committed.contains_key("CR-PARTIAL-0004"));

    // Remove injected failure and retry: remaining 2 items drain cleanly with zero duplicates.
    {
        let conn = rusqlite::Connection::open(&cfg.db_path).unwrap();
        conn.execute_batch("DROP TRIGGER trg_inject_mid_batch_fail;")
            .unwrap();
    }
    let retried = state.drain_batch(16).unwrap();
    assert_eq!(retried, 2);
    assert_eq!(state.outbox.depth(), 0);
    assert_eq!(state.db.count_all_crates().unwrap(), 4);
    assert_eq!(state.runtime.lock().unwrap().total_crates, 4);
    for i in 1..=4 {
        assert!(
            cfg.snapshot_dir
                .join(format!("crate_CR-PARTIAL-{i:04}.jpg"))
                .is_file()
        );
        assert!(
            cfg.snapshot_dir
                .join(format!("thumb_CR-PARTIAL-{i:04}.jpg"))
                .is_file()
        );
    }

    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn burst_128_crate_exits_drains_batched_without_journal_pause() {
    // Phase A: Live 128-crate conveyor burst through staging -> outbox -> snapshots -> ProductionDB
    let dir_live = temp_data_dir("burst128_live");
    let mut cfg_live = ServerConfig::for_test(dir_live.clone(), real_frontend_dist());
    cfg_live.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(128);
    let state = AppState::init(cfg_live.clone(), hub.clone(), tx).unwrap();

    let ws = Arc::clone(&state);
    let worker = std::thread::Builder::new()
        .name("InspectionWriterBurst128".into())
        .spawn(move || ws.run_persistence_worker())
        .unwrap();

    let frame = BgrImage::new(320, 180, 77);
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    let epoch = state.shift_epoch.load(Ordering::Acquire);

    let mut journal_paused_hits = 0usize;
    let t_live = Instant::now();
    for i in 0..128usize {
        reg.reset();
        drive_one_exit(&mut reg, &mut motion, &frame);
        flush_auto_log_exits(
            &state,
            &mut reg,
            Some(&frame),
            1280,
            720,
            epoch,
            1000 + i as u64,
        )
        .unwrap();
        if state.build_stats_payload().journal_paused {
            journal_paused_hits += 1;
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline
        && (state.staging_depth() > 0
            || state.outbox.depth() > 0
            || state.db.count_all_crates().unwrap() < 128)
    {
        if state.build_stats_payload().journal_paused {
            journal_paused_hits += 1;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let live_ms = t_live.elapsed().as_secs_f64() * 1000.0;

    state.request_shutdown();
    worker.join().unwrap();

    assert_eq!(state.db.count_all_crates().unwrap(), 128);
    assert_eq!(state.outbox.depth(), 0);
    assert_eq!(
        journal_paused_hits, 0,
        "128-crate burst must not trigger journal_paused"
    );
    assert_eq!(
        state.staging_backpressure_events(),
        0,
        "128-crate burst must not trigger staging backpressure"
    );
    let live_dir_syncs = state.snapshot_writer.dir_sync_count();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir_live);

    // Phase B: Pure 128-entry outbox burst drain proving batched 16-item draining (8 dir syncs vs 128)
    let dir_outbox = temp_data_dir("burst128_outbox");
    let mut cfg_outbox = ServerConfig::for_test(dir_outbox.clone(), real_frontend_dist());
    cfg_outbox.initial_camera_source = "cctv".to_string();
    let (tx2, _rx2) = bounded::<PipelineCmd>(16);
    let state2 = AppState::init(cfg_outbox.clone(), hub.clone(), tx2).unwrap();
    let shift_id = state2.runtime.lock().unwrap().shift_id;

    let mut snap_enc = aavin_store::SnapshotEncoder::new().unwrap();
    let (snap_jpeg, thumb_jpeg) = snap_enc.encode(&frame).unwrap();
    let all_128: Vec<aavin_store::PendingOutboxEntry> = (0..128)
        .map(|i| aavin_store::PendingOutboxEntry {
            shift_id,
            observed: chrono::Local::now(),
            record: sample_record(&format!("CR-BURST-{i:04}")),
            frame: Some(aavin_store::OutboxFrame::CompressedJpeg {
                width: frame.width,
                height: frame.height,
                snap_jpeg: snap_jpeg.clone(),
                thumb_jpeg: thumb_jpeg.clone(),
            }),
        })
        .collect();
    let t_push = Instant::now();
    for chunk in all_128.chunks(16) {
        state2.outbox.push_entries_batch(chunk).unwrap();
    }
    let push_ms = t_push.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(state2.outbox.depth(), 128);

    let t_drain = Instant::now();
    let ws2 = Arc::clone(&state2);
    let worker2 = std::thread::Builder::new()
        .name("InspectionWriterBurst128Outbox".into())
        .spawn(move || ws2.run_persistence_worker())
        .unwrap();

    let deadline2 = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline2
        && (state2.outbox.depth() > 0 || state2.db.count_all_crates().unwrap() < 128)
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    let drain_ms = t_drain.elapsed().as_secs_f64() * 1000.0;

    state2.request_shutdown();
    worker2.join().unwrap();

    let outbox_dir_syncs = state2.snapshot_writer.dir_sync_count();
    assert_eq!(state2.db.count_all_crates().unwrap(), 128);
    assert_eq!(state2.outbox.depth(), 0);
    assert_eq!(
        outbox_dir_syncs, 8,
        "128 outbox entries drained in batches of 16 must execute exactly 8 directory sync_all calls, got {outbox_dir_syncs}"
    );
    println!(
        "BENCH 128-crate burst: live_total={live_ms:.1}ms (dir_syncs={live_dir_syncs}, journal_paused=0) | outbox_push_8x16={push_ms:.1}ms | outbox_drain_128={drain_ms:.1}ms (dir_syncs={outbox_dir_syncs})"
    );

    hub.close();
    enc.stop();
    drop(state2);
    let _ = std::fs::remove_dir_all(&dir_outbox);
}

#[test]
fn staged_before_writer() {
    const CHILD: &str = "AAVIN_TEST_CHILD_DIRECTORY";
    if let Some(dir) = std::env::var_os(CHILD) {
        let dir = PathBuf::from(dir);
        assert!(dir.starts_with(std::env::temp_dir()));
        let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
        // Only the production-eligibility setting. No pipeline or camera is opened.
        cfg.initial_camera_source = "cctv".into();
        let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
        let (tx, _rx) = bounded::<PipelineCmd>(16);
        let state = AppState::init(cfg, enc.hub(), tx).unwrap();
        let frame = make_720p_frame(77);
        let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
        let mut motion = ConveyorMotionDetector::new(1.2, 10);
        let epoch = state.shift_epoch.load(Ordering::Acquire);
        drive_one_exit(&mut reg, &mut motion, &frame);
        flush_auto_log_exits(&state, &mut reg, Some(&frame), 1280, 720, epoch, 500).unwrap();
        assert_eq!(state.staging_depth(), 1);
        std::process::exit(42);
    }
    let dir = temp_data_dir("admission");
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .env(CHILD, &dir)
        .args(["--exact", "staged_before_writer", "--nocapture"])
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(42),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg, enc.hub(), tx).unwrap();
    assert_eq!(state.staging_depth(), 0);
    assert_eq!(
        state.outbox.depth() as i64 + state.db.count_all_crates().unwrap(),
        1
    );
    assert_eq!(std::fs::read_dir(dir.join("admission")).unwrap().count(), 0);
    state.request_shutdown();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recovery_preserves_malformed_bytes_and_reports_dual_failure() {
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    for case in ["partial", "utf8", "unwritable"] {
        let dir = temp_data_dir(case);
        let file = dir.join("unresolved_exits.jsonl");
        let cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
        let mut expected = Vec::new();
        if case != "unwritable" {
            let rec = sample_record("CR-VALID");
            let entry = serde_json::json!({"crate_id":rec.crate_id,"shift_id":1,"observed":"2026-01-02T12:00:00+00:00","reason":"shutdown_lock","record":rec});
            let mut bytes = format!(
                "{}\n{{\"crate_id\":\"CR-RECOVER-77\",\"shift_id\":7,\"reason\":\"",
                entry
            )
            .into_bytes();
            if case == "utf8" {
                bytes.push(0xc2);
            } // Incomplete first byte of ±.
            expected = bytes.split(|b| *b == 10).nth(1).unwrap().to_vec();
            std::fs::write(&file, bytes).unwrap();
        }
        let (tx, _rx) = bounded::<PipelineCmd>(16);
        match AppState::init(cfg, enc.hub(), tx) {
            Err(e) => panic!("{case} startup failed={e}"),
            Ok(state) if case == "unwritable" => {
                let frame = make_720p_frame(77);
                let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
                let mut motion = ConveyorMotionDetector::new(1.2, 10);
                drive_one_exit(&mut reg, &mut motion, &frame);
                let ex = reg
                    .collect_exited_crates(1280, 720, "auto", 6)
                    .pop()
                    .unwrap();
                let frozen = state.freeze_exit(
                    state.shift_epoch.load(Ordering::Acquire),
                    500,
                    ex,
                    None,
                    None,
                );
                std::fs::create_dir(&file).unwrap();
                state.set_shutdown_deadline(Instant::now());
                let result =
                    state.record_unresolved_shutdown_exits_batch(&[frozen], "synthetic shutdown");
                let alert = state
                    .runtime
                    .lock()
                    .unwrap()
                    .alerts
                    .front()
                    .unwrap()
                    .message
                    .clone();
                assert!(result.is_err());
                assert!(!alert.contains("stored for manual review"));
                drop(state);
                let _ = std::fs::remove_dir_all(&dir);
            }
            Ok(state) => {
                let rows = state.outbox.list_unresolved_exits().unwrap();
                let conn = rusqlite::Connection::open(dir.join("pending_inspections.db")).unwrap();
                let saved: Vec<u8> = conn
                    .query_row("SELECT raw_line FROM fallback_evidence_v1", [], |r| {
                        r.get(0)
                    })
                    .unwrap();
                assert_eq!(saved, expected);
                assert!(rows.iter().any(|r| r.crate_id == "CR-VALID"));
                assert!(!file.exists());
                state.request_shutdown();
                drop(state);
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }
    enc.stop();
}
