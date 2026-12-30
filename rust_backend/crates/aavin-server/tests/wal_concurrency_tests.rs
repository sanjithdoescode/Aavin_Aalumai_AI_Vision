use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use aavin_core::{BoothState, CrateRecord, ShiftTotalsUpdate};
use aavin_server::config::ServerConfig;
use aavin_server::routes::build_router;
use aavin_server::state::{AppState, PipelineCmd};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use chrono::Local;
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_wal_srv_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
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
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let sep = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP header separator");
    let head = String::from_utf8_lossy(&buf[..sep]).to_string();
    let raw_body = &buf[sep + 4..];
    let body = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        let mut decoded = Vec::new();
        let mut pos = 0usize;
        while pos < raw_body.len() {
            let crlf = raw_body[pos..]
                .windows(2)
                .position(|w| w == b"\r\n")
                .expect("chunk size CRLF");
            let size_hex = std::str::from_utf8(&raw_body[pos..pos + crlf])
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .trim();
            let len = usize::from_str_radix(size_hex, 16).expect("valid chunk hex length");
            pos += crlf + 2;
            if len == 0 {
                break;
            }
            decoded.extend_from_slice(&raw_body[pos..pos + len]);
            pos += len + 2;
        }
        decoded
    } else {
        raw_body.to_vec()
    };
    (head, body)
}

fn sample_crate(id: String) -> CrateRecord {
    CrateRecord {
        crate_id: id.clone(),
        timestamp: "12:00:00".to_string(),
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

#[tokio::test]
async fn export_csv_http_runs_concurrently_with_persist_inspection_at() {
    let dir = temp_data_dir("export_csv");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();
    let shift_id = state.runtime.lock().unwrap().shift_id;
    let booth = BoothState {
        booth_id: "B-01".to_string(),
        name: "Booth 1".to_string(),
        vehicle_no: "TN-01-AA-1234".to_string(),
        requirements: BTreeMap::from([("blue_500".to_string(), 1000)]),
        loaded: BTreeMap::from([("blue_500".to_string(), 0)]),
    };

    let seed_rows = 10_000usize;
    {
        let conn = rusqlite::Connection::open(&cfg.db_path).unwrap();
        conn.execute_batch("PRAGMA synchronous=OFF; BEGIN TRANSACTION;")
            .unwrap();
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
        for i in 0..seed_rows {
            let cid = format!("HTTP-SEED-{i:06}");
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
                "PASSED (12.0L / 24 Pkts)",
                "pass",
                r#"{"blue_500":24}"#,
                "",
                "",
            ])
            .unwrap();
        }
        drop(stmt);
        conn.execute_batch("COMMIT;").unwrap();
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

    let running = Arc::new(AtomicBool::new(true));
    let writer_db = state.db.clone();
    let writer_running = running.clone();
    let writer_booth = booth.clone();
    let writer = std::thread::spawn(move || {
        let mut latencies_ms = Vec::new();
        let mut idx = 0usize;
        while writer_running.load(Ordering::Acquire) {
            let rec = sample_crate(format!("HTTP-LIVE-{idx:05}"));
            let totals = ShiftTotalsUpdate {
                total_crates: (seed_rows + idx + 1) as i64,
                passed_crates: (seed_rows + idx + 1) as i64,
                defect_crates: 0,
                total_packets: ((seed_rows + idx + 1) * 24) as i64,
                total_liters: ((seed_rows + idx + 1) * 12) as f64,
                total_value_rs: ((seed_rows + idx + 1) * 528) as f64,
                crate_variant_counts: BTreeMap::new(),
                variant_counts: BTreeMap::new(),
            };
            let t0 = Instant::now();
            writer_db
                .persist_inspection_at(shift_id, &rec, &totals, &writer_booth, None, Local::now())
                .unwrap();
            latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            idx += 1;
            std::thread::sleep(Duration::from_millis(2));
        }
        latencies_ms
    });

    let token = state.api_token().to_string();
    let (head, body) = http_raw(
        port,
        &format!(
            "GET /api/export_csv HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    running.store(false, Ordering::Release);
    let latencies = writer.join().unwrap();

    assert!(head.starts_with("HTTP/1.1 200"), "unexpected head: {head}");
    let text = String::from_utf8(body).unwrap();
    let mut lines = text.lines();
    assert_eq!(
        lines.next().unwrap(),
        "Timestamp,Crate_ID,Verdict,Total_Packets,Liters,Value_Rs,Breakdown"
    );
    let first_data = lines.next().unwrap();
    assert!(first_data.contains("HTTP-SEED-000000"));
    let total_data_rows = 1 + lines.count();
    assert!(total_data_rows >= seed_rows);
    let max_write_ms = latencies.iter().copied().fold(0.0f64, f64::max);
    assert!(
        max_write_ms < 50.0,
        "concurrent write latency spiked to {max_write_ms:.2} ms during HTTP /api/export_csv"
    );

    let _ = sd_tx.send(());
    let _ = srv.await;
    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "current_thread")]
async fn update_settings_offloads_sqlite_write_without_blocking_tokio_worker() {
    let dir = temp_data_dir("settings_offload");
    let mut cfg = ServerConfig::for_test(dir.clone(), real_frontend_dist());
    cfg.initial_camera_source = "cctv".to_string();
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let hub = enc.hub();
    let (tx, _rx) = bounded::<PipelineCmd>(16);
    let state = AppState::init(cfg.clone(), hub.clone(), tx).unwrap();
    state.db.set_busy_timeout_ms(2000).unwrap();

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

    // Hold a SQLite write lock on a separate thread for 250ms while POST /api/settings runs.
    let db_path = cfg.db_path.clone();
    let lock_acquired = Arc::new(AtomicBool::new(false));
    let lock_acquired_bg = lock_acquired.clone();
    let locker = std::thread::spawn(move || {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
        lock_acquired_bg.store(true, Ordering::Release);
        std::thread::sleep(Duration::from_millis(250));
        conn.execute_batch("ROLLBACK;").unwrap();
    });
    while !lock_acquired.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }

    let token = state.api_token().to_string();
    let payload = r#"{"error_correction_enabled":false}"#;
    let settings_req = format!(
        "POST /api/settings HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );

    let settings_task = tokio::spawn(async move { http_raw(port, &settings_req).await });
    // Let POST /api/settings enter the handler and block on SQLite inside spawn_blocking.
    tokio::time::sleep(Duration::from_millis(20)).await;

    // On this single-threaded Tokio runtime, GET /livez can only respond promptly if
    // update_settings did NOT block the Tokio worker thread on SQLite busy_timeout/fsync.
    let t_livez = Instant::now();
    let (livez_head, _) = http_raw(
        port,
        "GET /livez HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    let livez_ms = t_livez.elapsed().as_secs_f64() * 1000.0;
    assert!(livez_head.starts_with("HTTP/1.1 200"), "{livez_head}");
    assert!(
        livez_ms < 100.0,
        "GET /livez was stalled for {livez_ms:.2} ms while POST /api/settings waited on SQLite"
    );

    let (settings_head, _) = settings_task.await.unwrap();
    locker.join().unwrap();
    assert!(
        settings_head.starts_with("HTTP/1.1 200"),
        "expected POST /api/settings to succeed once lock released, got {settings_head}"
    );
    assert_eq!(
        state
            .db
            .get_setting("error_correction_enabled")
            .unwrap()
            .as_deref(),
        Some("0")
    );

    let _ = sd_tx.send(());
    let _ = srv.await;
    hub.close();
    enc.stop();
    drop(state);
    let _ = std::fs::remove_dir_all(&dir);
}
