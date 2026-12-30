use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::net::TcpListener as StdTcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use aavin_core::{BgrImage, CrateRecord};
use aavin_server::pipeline::step_tracking_for_frame_with_axis;
use aavin_server::shutdown::{DEFAULT_STOP_BUDGET, coordinate_shutdown, serve_with_shutdown};
use aavin_server::{
    AppState, PipelineCmd, ServerConfig, VisionPipeline, build_router, flush_auto_log_exits,
    spawn_gpu_poller,
};
use aavin_store::InspectionOutbox;
use aavin_track::{ConveyorMotionDetector, CrateAccuracyRegulator, Detections};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_r01_r02_{tag}_{}_{}",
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

fn ensure_dummy_dist(root: &Path) -> PathBuf {
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(
        dist.join("index.html"),
        "<html><head></head><body>ok</body></html>",
    )
    .unwrap();
    std::fs::write(
        dist.join("monitor.html"),
        "<html><head></head><body>ok</body></html>",
    )
    .unwrap();
    dist
}

async fn http_req_auth(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    token: &str,
) -> (String, Vec<u8>) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let payload = body.unwrap_or("");
    let req = if body.is_some() {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
    } else {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        )
    };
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

fn sample_record(id: &str) -> CrateRecord {
    CrateRecord {
        crate_id: id.to_string(),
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
        verdict: "PASSED (12.0L / 12 Pkts)".to_string(),
        verdict_level: "pass".to_string(),
        breakdown: BTreeMap::from([("red_1000".to_string(), 12)]),
        snapshot_url: String::new(),
        thumbnail_url: String::new(),
        db_row_id: None,
        id_ambiguous: None,
    }
}

/// Child helper invoked by `r01_r02_fresh_process_shutdown_under_lock_and_recovery`.
/// Stages `exit_count` valid exits, locks `pending_inspections.db`? (Parent locks it),
/// prints `"READY <ids>"` to stdout, waits for SIGTERM, and runs full `coordinate_shutdown`
/// + Tokio runtime drop.
#[test]
fn r01_child_process_entrypoint() {
    let Ok(data_dir_str) = std::env::var("AAVIN_R01_CHILD_DATA_DIR") else {
        return;
    };
    let exit_count: usize = std::env::var("AAVIN_R01_CHILD_EXIT_COUNT")
        .unwrap()
        .parse()
        .unwrap();
    let data_dir = PathBuf::from(&data_dir_str);
    let dist = ensure_dummy_dist(&data_dir);
    let mut cfg = ServerConfig::for_test(data_dir.clone(), dist);
    cfg.no_infer = true;
    cfg.initial_camera_source = "cctv".to_string();

    let rt = tokio::runtime::Runtime::new().unwrap();
    let exit_code = rt.block_on(async {
        let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
        let hub = enc.hub();
        let (tx, rx) = bounded::<PipelineCmd>(32);
        let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();
        let epoch = state.shift_epoch.load(Ordering::Acquire);

        let frame = BgrImage::new(320, 180, 65);
        let mut staged_ids = Vec::with_capacity(exit_count);
        for i in 0..exit_count {
            let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
            let mut motion = ConveyorMotionDetector::new(1.2, 10);
            drive_one_exit(&mut reg, &mut motion, &frame);
            let _ = reg.collect_exited_crates(1280, 720, "ltr", 6);
            for ex in reg.pending_exits.values_mut() {
                ex.snapshot_frame = Some(Arc::new(frame.clone()));
            }
            flush_auto_log_exits(
                &state,
                &mut reg,
                Some(&frame),
                1280,
                720,
                epoch,
                100 + i as u64,
            )
            .unwrap();
        }
        // Read staged crate_ids back from runtime logged_tracks? Better: inspect staged records via stats?
        // Actually we can get exact staged IDs right after signaling parent if needed, or read unresolved_exits.jsonl later.
        assert_eq!(state.staging_depth(), exit_count);
        staged_ids.push(format!("count={exit_count}"));

        let pipeline = VisionPipeline::start(state.clone(), rx, enc).unwrap();
        let tick_task = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        let gpu_task = spawn_gpu_poller(state.clone(), Duration::from_secs(5));
        let app = build_router(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

        // Signal parent BEFORE starting persistence worker so parent can acquire BEGIN IMMEDIATE
        // on pending_inspections.db deterministically before the worker drains staging.
        println!("CHILD_READY {}", staged_ids.join(","));
        std::io::stdout().flush().unwrap();

        let (tx_go, mut rx_go) = tokio::sync::oneshot::channel::<()>();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            let _ = tx_go.send(());
        });
        let _ = (&mut rx_go).await;

        let ws = state.clone();
        let persistence = std::thread::spawn(move || ws.run_persistence_worker());

        let sigterm = async {
            let mut sig =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
            sig.recv().await;
        };
        let (serve_res, stop_deadline) =
            serve_with_shutdown(listener, app, &state, sigterm, DEFAULT_STOP_BUDGET).await;

        let res = coordinate_shutdown(
            state,
            &cfg,
            tick_task,
            gpu_task,
            pipeline,
            persistence,
            stop_deadline,
            serve_res,
        )
        .await;
        i32::from(res.is_err())
    });
    drop(rt);
    if exit_code != 0 {
        std::process::exit(exit_code);
    }
}

#[tokio::test]
async fn r01_r02_fresh_process_shutdown_under_lock_and_recovery() {
    for exit_count in [1usize, 3usize] {
        let data_dir = temp_data_dir(&format!("proc_{exit_count}"));
        let dist = ensure_dummy_dist(&data_dir);

        // Spawn child process with real Tokio runtime and SIGTERM handling.
        let exe = std::env::current_exe().unwrap();
        let mut child = Command::new(&exe)
            .args(["--exact", "r01_child_process_entrypoint", "--nocapture"])
            .env("AAVIN_R01_CHILD_DATA_DIR", &data_dir)
            .env("AAVIN_R01_CHILD_EXIT_COUNT", exit_count.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        let mut stdout = child.stdout.take().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut ready_buf = [0u8; 256];
        let mut collected = String::new();
        let ready_deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < ready_deadline {
            use std::io::Read;
            let n = stdout.read(&mut ready_buf).unwrap();
            assert!(n > 0, "child exited before ready");
            collected.push_str(&String::from_utf8_lossy(&ready_buf[..n]));
            if collected.contains("CHILD_READY") {
                break;
            }
        }
        assert!(collected.contains("CHILD_READY"), "stdout={collected}");

        // Hold exclusive write lock on pending_inspections.db across shutdown (> 10s systemd limit).
        let locker = rusqlite::Connection::open(data_dir.join("pending_inspections.db")).unwrap();
        locker.execute_batch("BEGIN IMMEDIATE;").unwrap();

        // Unblock child so it starts persistence worker and awaits SIGTERM.
        stdin.write_all(b"GO\n").unwrap();
        stdin.flush().unwrap();
        std::thread::sleep(Duration::from_millis(80));

        let t_sig = Instant::now();
        let kill_status = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(kill_status.success());

        // Must exit strictly within DEFAULT_STOP_BUDGET (8s) — well before 10s systemd SIGKILL.
        let status = loop {
            if let Some(st) = child.try_wait().unwrap() {
                break st;
            }
            if t_sig.elapsed() > Duration::from_secs(8) {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "R01 failure: fresh process did not exit within 8s stop budget (elapsed={:?})",
                    t_sig.elapsed()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let elapsed = t_sig.elapsed();
        assert!(
            !status.success(),
            "undurable shutdown with fallback-only exits must exit non-zero (elapsed={elapsed:?})"
        );
        assert!(
            elapsed < Duration::from_secs(8),
            "process shutdown took {elapsed:?}, expected < 8s"
        );

        // Verify unresolved_exits.jsonl is ALREADY durably present while locker STILL holds the DB lock (>10s)!
        let jsonl_path = data_dir.join("unresolved_exits.jsonl");
        assert!(
            jsonl_path.is_file(),
            "unresolved_exits.jsonl missing after shutdown"
        );
        let lines: Vec<String> = std::fs::read_to_string(&jsonl_path)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect();
        assert_eq!(lines.len(), exit_count);
        let fallback_ids: HashSet<String> = lines
            .iter()
            .map(|l| {
                serde_json::from_str::<serde_json::Value>(l).unwrap()["crate_id"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(fallback_ids.len(), exit_count);

        // Release DB lock and verify 0 rows in production crates & 0 in pending before restart.
        let (pend_cnt, unres_cnt): (i64, i64) = locker
            .query_row(
                "SELECT (SELECT count(*) FROM pending), (SELECT count(*) FROM unresolved_exits)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(pend_cnt, 0);
        assert_eq!(unres_cnt, 0);
        locker.execute_batch("ROLLBACK;").unwrap();
        drop(locker);

        // R02 Check 1: First restart reconciles unresolved_exits.jsonl into unresolved_exits table,
        // keeps persistence_ok=false / status=degraded, and blocks shift reset with 503.
        let mut cfg_reopen = ServerConfig::for_test(data_dir.clone(), dist.clone());
        cfg_reopen.no_infer = true;
        cfg_reopen.initial_camera_source = "cctv".to_string();
        let mut enc1 = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
        let (tx1, _rx1) = bounded::<PipelineCmd>(16);
        let state1 = AppState::init(cfg_reopen.clone(), enc1.hub(), tx1).unwrap();
        assert_eq!(state1.db.count_all_crates().unwrap(), 0);
        assert_eq!(state1.outbox.depth(), 0);
        assert_eq!(state1.outbox.unresolved_count(), exit_count);

        let (healthy1, health1) = state1.build_health_payload();
        assert!(!healthy1);
        assert_eq!(health1["status"], "degraded");
        assert_eq!(health1["persistence_ok"], false);
        assert_eq!(health1["unresolved_exits"], exit_count);

        let app1 = build_router(state1.clone());
        let l1 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port1 = l1.local_addr().unwrap().port();
        let (sd_tx1, sd_rx1) = tokio::sync::oneshot::channel::<()>();
        let srv1 = tokio::spawn(async move {
            axum::serve(l1, app1)
                .with_graceful_shutdown(async move {
                    let _ = sd_rx1.await;
                })
                .await
                .unwrap();
        });
        let tok1 = state1.api_token().to_string();
        let (rst_h, _) = http_req_auth(port1, "POST", "/api/reset_shift", Some("{}"), &tok1).await;
        assert!(
            rst_h.starts_with("HTTP/1.1 503"),
            "shift reset must be blocked while reconciled unresolved_exits remain: {rst_h}"
        );
        let _ = sd_tx1.send(());
        let _ = srv1.await;
        enc1.stop();
        drop(state1);

        // R02 Check 2: Repeated restart (with duplicate JSONL entry reinjected) must remain idempotent:
        // count stays `exit_count`, zero duplicates, totals still 0.
        std::fs::write(&jsonl_path, format!("{}\n", lines.join("\n"))).unwrap();
        let mut enc2 = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
        let (tx2, _rx2) = bounded::<PipelineCmd>(16);
        let state2 = AppState::init(cfg_reopen.clone(), enc2.hub(), tx2).unwrap();
        assert_eq!(state2.outbox.unresolved_count(), exit_count);
        assert_eq!(state2.db.count_all_crates().unwrap(), 0);
        assert!(!jsonl_path.exists());

        // R02 Check 3: Replay every unresolved ID through HTTP API & drain into ProductionDB exactly once.
        let app2 = build_router(state2.clone());
        let l2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port2 = l2.local_addr().unwrap().port();
        let (sd_tx2, sd_rx2) = tokio::sync::oneshot::channel::<()>();
        let srv2 = tokio::spawn(async move {
            axum::serve(l2, app2)
                .with_graceful_shutdown(async move {
                    let _ = sd_rx2.await;
                })
                .await
                .unwrap();
        });
        let tok2 = state2.api_token().to_string();

        for cid in &fallback_ids {
            let (rh, rb) = http_req_auth(
                port2,
                "POST",
                &format!("/api/outbox/unresolved/{cid}/resolve"),
                Some(r#"{"action":"replay"}"#),
                &tok2,
            )
            .await;
            assert!(
                rh.starts_with("HTTP/1.1 200"),
                "replay unresolved {cid} failed: {rh} body={}",
                String::from_utf8_lossy(&rb)
            );
        }
        assert_eq!(state2.outbox.unresolved_count(), 0);
        assert_eq!(state2.outbox.depth(), exit_count);
        while state2.drain_one().unwrap() {}
        assert_eq!(state2.outbox.depth(), 0);
        assert_eq!(state2.db.count_all_crates().unwrap(), exit_count as i64);
        let committed_map = state2
            .db
            .get_crates_by_ids(&fallback_ids.iter().cloned().collect::<Vec<_>>())
            .unwrap();
        assert_eq!(committed_map.len(), exit_count);

        let (healthy2, health2) = state2.build_health_payload();
        assert!(healthy2, "health payload after replay drain: {health2}");
        assert_eq!(health2["persistence_ok"], true);
        assert_eq!(health2["unresolved_exits"], 0);
        state2.reset_shift().unwrap();

        let _ = sd_tx2.send(());
        let _ = srv2.await;
        enc2.stop();
        drop(state2);
        let _ = std::fs::remove_dir_all(&data_dir);
        let _ = StdTcpListener::bind("127.0.0.1:0");
    }
}

#[test]
fn r02_reconcile_deduplicates_across_committed_pending_and_corrupt_jsonl() {
    let data_dir = temp_data_dir("dedup_corrupt");
    let dist = ensure_dummy_dist(&data_dir);
    let mut cfg = ServerConfig::for_test(data_dir.clone(), dist);
    cfg.no_infer = true;
    cfg.initial_camera_source = "cctv".to_string();

    // Seed initial state: 1 committed crate, 1 pending crate, 1 already-acknowledged unresolved exit.
    {
        let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
        let (tx, _rx) = bounded::<PipelineCmd>(8);
        let st = AppState::init(cfg.clone(), enc.hub(), tx).unwrap();
        let shift_id = st.runtime.lock().unwrap().shift_id;
        let rec_comm = sample_record("CR-ALREADY-COMMITTED");
        let rec_pend = sample_record("CR-ALREADY-PENDING");
        let rec_ack = sample_record("CR-ALREADY-ACKED");
        st.persist_crate_and_emit(
            None,
            rec_comm.dominant_id.clone(),
            rec_comm.dominant_name.clone(),
            12,
            12,
            12,
            12.0,
            816.0,
            false,
            String::new(),
            rec_comm.verdict.clone(),
            rec_comm.verdict_level.clone(),
            rec_comm.breakdown.clone(),
            None,
        )
        .unwrap();
        let rec_comm_actual_id = st.db.get_recent_crates(shift_id, 5).unwrap()[0]
            .crate_id
            .clone();
        // Also insert an explicit deterministic ID into crates via outbox drain.
        st.outbox
            .push_entries_batch(&[aavin_store::PendingOutboxEntry {
                shift_id,
                observed: chrono::Local::now(),
                record: rec_comm.clone(),
                frame: None,
            }])
            .unwrap();
        assert!(st.drain_one().unwrap());
        assert_ne!(rec_comm_actual_id, rec_comm.crate_id);

        st.outbox
            .push_entries_batch(&[aavin_store::PendingOutboxEntry {
                shift_id,
                observed: chrono::Local::now(),
                record: rec_pend.clone(),
                frame: None,
            }])
            .unwrap();

        st.outbox
            .record_unresolved_exit(
                &rec_ack.crate_id,
                shift_id,
                chrono::Local::now(),
                &rec_ack,
                "earlier",
            )
            .unwrap();
        st.outbox
            .acknowledge_unresolved_exit(&rec_ack.crate_id, "reviewed")
            .unwrap();

        // Write unresolved_exits.jsonl containing:
        // - CR-ALREADY-COMMITTED (must not duplicate or mark unresolved)
        // - CR-ALREADY-PENDING (must not duplicate or mark unresolved)
        // - CR-ALREADY-ACKED (must not resurrect acknowledged unresolved row)
        // - CR-NEW-FALLBACK twice (must import exactly once)
        // - 1 corrupt partial line (must degrade readiness instead of silent loss)
        let rec_new = sample_record("CR-NEW-FALLBACK");
        let obs = chrono::Local::now().to_rfc3339();
        let lines = [
            serde_json::json!({"crate_id": rec_comm.crate_id, "shift_id": shift_id, "observed": obs, "reason": "dup_comm", "record": rec_comm}).to_string(),
            serde_json::json!({"crate_id": rec_pend.crate_id, "shift_id": shift_id, "observed": obs, "reason": "dup_pend", "record": rec_pend}).to_string(),
            serde_json::json!({"crate_id": rec_ack.crate_id, "shift_id": shift_id, "observed": obs, "reason": "dup_ack", "record": rec_ack}).to_string(),
            serde_json::json!({"crate_id": rec_new.crate_id, "shift_id": shift_id, "observed": obs, "reason": "new", "record": rec_new}).to_string(),
            serde_json::json!({"crate_id": rec_new.crate_id, "shift_id": shift_id, "observed": obs, "reason": "new_dup", "record": rec_new}).to_string(),
            "{truncated_corrupt_line".to_string(),
        ];
        std::fs::write(
            data_dir.join("unresolved_exits.jsonl"),
            lines.join("\n") + "\n",
        )
        .unwrap();
        enc.stop();
    }

    // Reopen and assert exact accounting: 2 unresolved (CR-NEW-FALLBACK + 1 corrupt line)
    let mut enc2 = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (tx2, _rx2) = bounded::<PipelineCmd>(8);
    let reopened = AppState::init(cfg.clone(), enc2.hub(), tx2).unwrap();
    assert_eq!(reopened.outbox.unresolved_count(), 2);
    assert_eq!(reopened.outbox.depth(), 1);
    assert_eq!(reopened.db.count_all_crates().unwrap(), 2);
    let (healthy, payload) = reopened.build_health_payload();
    assert!(!healthy);
    assert_eq!(payload["persistence_ok"], false);
    assert_eq!(payload["unresolved_exits"], 2);

    // Check symlink rejection on unresolved_exits.jsonl
    let target = data_dir.join("outside.txt");
    std::fs::write(&target, "x").unwrap();
    std::os::unix::fs::symlink(&target, data_dir.join("unresolved_exits.jsonl")).unwrap();
    assert!(
        InspectionOutbox::open(&data_dir)
            .unwrap()
            .reconcile_unresolved_jsonl(&data_dir.join("unresolved_exits.jsonl"), |_| Ok(
                HashSet::new()
            ))
            .is_err()
    );

    enc2.stop();
    drop(reopened);
    let _ = std::fs::remove_dir_all(&data_dir);
}
