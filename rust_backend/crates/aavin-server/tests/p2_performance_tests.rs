use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use aavin_core::{BgrImage, BoothState, CrateRecord, ShiftTotalsUpdate};
use aavin_server::{AppState, PipelineCmd, ServerConfig, SseEvent, build_router};
use aavin_store::{
    DEFAULT_OUTBOX_BATCH_MAX_BYTES, InspectionOutbox, MAX_CORRUPT_QUARANTINE_PER_BATCH,
    OutboxFrame, PendingOutboxEntry, ProductionDB, SnapshotEncoder,
};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use chrono::{DateTime, Local, NaiveDate, TimeZone};
use crossbeam_channel::bounded;
use rusqlite::{Connection, params};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_p2_perf_{tag}_{}_{}",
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

fn setup_fake_dist(root: &Path) -> PathBuf {
    let dist = root.join("dist");
    let assets = dist.join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(dist.join("index.html"), b"<html>index</html>").unwrap();
    std::fs::write(dist.join("monitor.html"), b"<html>monitor</html>").unwrap();
    std::fs::write(assets.join("app.js"), b"console.log('ok');").unwrap();
    dist
}

fn local_dt(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> DateTime<Local> {
    let naive = NaiveDate::from_ymd_opt(year, month, day)
        .unwrap()
        .and_hms_opt(hour, min, sec)
        .unwrap();
    Local
        .from_local_datetime(&naive)
        .earliest()
        .expect("local test timestamp")
}

fn sample_booth() -> BoothState {
    BoothState {
        booth_id: "B-01".to_string(),
        name: "Booth 1".to_string(),
        vehicle_no: "TN-01-AA-1234".to_string(),
        requirements: BTreeMap::from([("blue_500".to_string(), 1000)]),
        loaded: BTreeMap::from([("blue_500".to_string(), 0)]),
    }
}

fn sample_crate(id: String, packets: i64) -> CrateRecord {
    CrateRecord {
        crate_id: id.clone(),
        timestamp: "10:00:00".to_string(),
        dominant_name: "Aavin Delite 500ml".to_string(),
        dominant_id: "blue_500".to_string(),
        raw_optical_packets: packets,
        verified_packets: packets,
        total_packets: packets,
        is_compensated: false,
        overlap_note: String::new(),
        expected_packets: 24,
        total_liters: packets as f64 * 0.5,
        total_value_rs: packets as f64 * 22.0,
        verdict: "PASSED (12.0L / 24 Pkts)".to_string(),
        verdict_level: "pass".to_string(),
        breakdown: BTreeMap::from([("blue_500".to_string(), packets)]),
        snapshot_url: format!("/snapshots/crate_{id}.jpg"),
        thumbnail_url: format!("/snapshots/thumb_{id}.jpg"),
        db_row_id: None,
        id_ambiguous: None,
    }
}

fn bulk_insert_crates(
    db_path: &Path,
    shift_id: i64,
    count: usize,
    prefix: &str,
    base_dt: DateTime<Local>,
) {
    let mut conn = Connection::open(db_path).unwrap();
    conn.busy_timeout(Duration::from_secs(5)).unwrap();
    let tx = conn.transaction().unwrap();
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO crates (
                    shift_id, crate_id, created_at, timestamp_str,
                    dominant_id, dominant_name, raw_optical_packets,
                    verified_packets, expected_packets, total_liters,
                    total_value_rs, is_compensated, overlap_note,
                    verdict, verdict_level, breakdown_json, snapshot_url, thumbnail_url
                ) VALUES (?, ?, ?, ?, 'blue_500', 'Aavin Delite 500ml', 24, 24, 24, 12.0, 528.0, 0, '',
                          'PASSED (12.0L / 24 Pkts)', 'pass', '{\"blue_500\":24}', '', '')",
            )
            .unwrap();
        for i in 0..count {
            let dt = base_dt + chrono::Duration::seconds((i % 3600) as i64);
            let ts = dt.format("%Y-%m-%d %H:%M:%S").to_string();
            let hms = dt.format("%H:%M:%S").to_string();
            let cid = format!("{prefix}-{i:06}");
            stmt.execute(params![shift_id, cid, ts, hms]).unwrap();
        }
    }
    tx.commit().unwrap();
}

fn decode_http_body(headers: &str, raw_body: &[u8]) -> Vec<u8> {
    if !headers
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        return raw_body.to_vec();
    }
    let mut out = Vec::new();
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
        out.extend_from_slice(&raw_body[pos..pos + len]);
        pos += len + 2;
    }
    out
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
    let body = decode_http_body(&headers, &buf[split + 4..]);
    (headers, body)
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

fn find_shift_csvs(logs_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fn walk(dir: &Path, acc: &mut Vec<PathBuf>) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, acc);
                } else if p.file_name().and_then(|n| n.to_str()) == Some("audit_log.csv") {
                    acc.push(p);
                }
            }
        }
    }
    walk(logs_dir, &mut out);
    out.sort();
    out
}

#[tokio::test]
async fn perf01_scoped_shift_reconcile_skips_healthy_shifts_and_streaming_export_matches_bytes_under_stall()
 {
    let root = temp_dir("perf01");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let dist = setup_fake_dist(&root);

    let mut cfg = ServerConfig::for_test(data_dir.clone(), dist);
    cfg.no_infer = true;
    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    let token = state.api_token().to_string();

    let (dc, dv) = ProductionDB::default_crate_and_variant_maps();
    let booth = state.db.get_or_init_booth(&sample_booth()).unwrap();

    // Shift 1 (2026-12-10 Morning): healthy archive shift that must stay untouched during Shift 2 dirty reconcile.
    let shift_1 = state.db.start_new_shift(&dc, &dv).unwrap();
    bulk_insert_crates(
        state.db.db_path(),
        shift_1.shift_id,
        120,
        "S1",
        local_dt(2026, 12, 10, 9, 0, 0),
    );

    // Shift 2 (2026-12-11 Morning): 100,000 rows (~8.4 MB CSV) exceeds Linux 4 MiB loopback tcp_wmem
    // so /api/export_csv exercises many keyset pages and stalls mid-transfer on slow clients.
    let shift_2 = state.db.start_new_shift(&dc, &dv).unwrap();
    state.runtime.lock().unwrap().shift_id = shift_2.shift_id;
    bulk_insert_crates(
        state.db.db_path(),
        shift_2.shift_id,
        100_000,
        "S2",
        local_dt(2026, 12, 11, 9, 0, 0),
    );

    // Initial full reconcile writes both shift CSV files cleanly.
    aavin_store::reconcile_db_to_shift_logs(&state.cfg.logs_dir, &state.db, None).unwrap();
    let csv_paths = find_shift_csvs(&state.cfg.logs_dir);
    assert_eq!(
        csv_paths.len(),
        2,
        "expected 2 shift CSVs, found {csv_paths:?}"
    );
    let csv_s1 = csv_paths
        .iter()
        .find(|p| p.to_string_lossy().contains("2026-12-10"))
        .unwrap()
        .clone();
    let csv_s2 = csv_paths
        .iter()
        .find(|p| p.to_string_lossy().contains("2026-12-11"))
        .unwrap()
        .clone();

    let s1_mtime_before = std::fs::metadata(&csv_s1).unwrap().modified().unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;

    // Persist 1 new crate directly into Shift 2 and mark ONLY Shift 2 dirty.
    let new_crate = sample_crate("S2-DIRTY-NEW".to_string(), 24);
    let totals = ShiftTotalsUpdate {
        total_crates: 100121,
        passed_crates: 100121,
        defect_crates: 0,
        total_packets: 100121 * 24,
        total_liters: 100121.0 * 12.0,
        total_value_rs: 100121.0 * 528.0,
        crate_variant_counts: BTreeMap::new(),
        variant_counts: BTreeMap::new(),
    };
    state
        .db
        .persist_inspection_at(
            shift_2.shift_id,
            &new_crate,
            &totals,
            &booth,
            None,
            local_dt(2026, 12, 11, 10, 30, 0),
        )
        .unwrap();
    state.mark_csv_reconcile_shift(shift_2.shift_id);

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    // Hitting /api/logs/hierarchy triggers scoped reconcile ONLY for Shift 2.
    let (h, b) = http_get_auth(port, "/api/logs/hierarchy", &token).await;
    assert!(h.starts_with("HTTP/1.1 200 OK"), "{h}");
    let tree: serde_json::Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(tree["degraded"], false);

    let s1_mtime_after = std::fs::metadata(&csv_s1).unwrap().modified().unwrap();
    assert_eq!(
        s1_mtime_before, s1_mtime_after,
        "healthy shift CSV must not be touched during scoped shift reconcile"
    );
    let s2_text = std::fs::read_to_string(&csv_s2).unwrap();
    assert!(
        s2_text.contains("S2-DIRTY-NEW"),
        "dirty shift CSV must include newly persisted crate"
    );

    // /api/logs/export streams exact CSV file bytes from disk via chunked 64 KiB reader.
    let month_12 = tree["months"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "2026-12")
        .expect("2026-12 month in hierarchy");
    let (week_id, shift_id_str) = month_12["weeks"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|w| {
            let wid = w["id"].as_str()?;
            w["days"].as_array()?.iter().find_map(|d| {
                if d["id"] == "2026-12-11" {
                    let sid = d["shifts"].as_array()?.first()?["id"].as_str()?;
                    Some((wid.to_string(), sid.to_string()))
                } else {
                    None
                }
            })
        })
        .expect("2026-12-11 shift entry in hierarchy");
    let export_q = format!(
        "/api/logs/export?month=2026-12&week={}&day=2026-12-11&shift={}",
        week_id.replace(' ', "%20"),
        shift_id_str.replace(' ', "%20")
    );
    let (eh, eb) = http_get_auth(port, &export_q, &token).await;
    assert!(eh.starts_with("HTTP/1.1 200 OK"), "{eh} ({export_q})");
    assert_eq!(eb, std::fs::read(&csv_s2).unwrap());

    // Streaming /api/export_csv matches DB rows accurately across keyset pagination.
    let (xh, xb) = http_get_auth(port, "/api/export_csv", &token).await;
    assert!(xh.starts_with("HTTP/1.1 200 OK"), "{xh}");
    let expected_rows = state
        .db
        .iter_shift_crates_for_csv_export(Some(shift_2.shift_id))
        .unwrap();
    assert_eq!(expected_rows.len(), 100001);
    let mut rdr = csv::Reader::from_reader(xb.as_slice());
    let headers = rdr.headers().unwrap().clone();
    assert_eq!(
        headers.iter().collect::<Vec<_>>(),
        vec![
            "Timestamp",
            "Crate_ID",
            "Verdict",
            "Total_Packets",
            "Liters",
            "Value_Rs",
            "Breakdown",
        ]
    );
    let mut parsed_count = 0usize;
    for (idx, rec_res) in rdr.records().enumerate() {
        let rec = rec_res.unwrap();
        let exp = &expected_rows[idx];
        assert_eq!(rec.get(0).unwrap(), exp.created_at);
        assert_eq!(rec.get(1).unwrap(), exp.crate_id);
        assert_eq!(rec.get(2).unwrap(), exp.verdict);
        assert_eq!(rec.get(3).unwrap(), exp.verified_packets.to_string());
        parsed_count += 1;
    }
    assert_eq!(parsed_count, expected_rows.len());

    // Saturate the 4-permit export semaphore with stalled slow readers using tiny TCP receive windows.
    let mut stalled_clients = Vec::new();
    for _ in 0..4 {
        let sock = TcpSocket::new_v4().unwrap();
        sock.set_recv_buffer_size(4096).unwrap();
        let mut stream = sock
            .connect(std::net::SocketAddr::from(([127, 0, 0, 1], port)))
            .await
            .unwrap();
        stream
            .write_all(
                format!(
                    "GET /api/export_csv HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut head = vec![0u8; 512];
        let n = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut head))
            .await
            .unwrap()
            .unwrap();
        let head_txt = String::from_utf8_lossy(&head[..n]);
        assert!(head_txt.starts_with("HTTP/1.1 200 OK"), "{head_txt}");
        stalled_clients.push(stream);
    }

    // 5th concurrent export must be rejected cleanly with 503 + Retry-After.
    let (h5, _) = http_get_auth(port, "/api/export_csv", &token).await;
    assert!(
        h5.starts_with("HTTP/1.1 503"),
        "expected 503 under saturation, got: {h5}"
    );
    assert!(
        h5.to_ascii_lowercase().contains("retry-after:"),
        "expected Retry-After header on 503, got: {h5}"
    );

    // While all 4 export streams stay stalled mid-transfer, concurrent DB writes and wal_checkpoint proceed unblocked.
    let write_t0 = Instant::now();
    let extra_crate = sample_crate("S2-CONCURRENT-WRITE".to_string(), 24);
    state
        .db
        .persist_inspection_at(
            shift_2.shift_id,
            &extra_crate,
            &totals,
            &booth,
            None,
            local_dt(2026, 12, 11, 10, 35, 0),
        )
        .unwrap();
    let write_ms = write_t0.elapsed().as_secs_f64() * 1000.0;
    assert!(
        write_ms < 50.0,
        "DB write stalled ({write_ms:.2} ms) while slow CSV exports were active"
    );

    let chk_conn = Connection::open(state.db.db_path()).unwrap();
    let (busy, _log_frames, _checkpointed): (i64, i64, i64) = chk_conn
        .query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!(
        busy, 0,
        "stalled CSV export must not hold SQLite lock blocking WAL checkpoint"
    );
    drop(chk_conn);

    // Drop the 4 stalled clients -> permits release promptly and a fresh export succeeds with 200 OK.
    drop(stalled_clients);
    let mut recovered = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let (hr, br) = http_get_auth(port, "/api/export_csv", &token).await;
        if hr.starts_with("HTTP/1.1 200 OK") {
            let mut rdr2 = csv::Reader::from_reader(br.as_slice());
            assert_eq!(rdr2.records().count(), 100002);
            recovered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        recovered,
        "export semaphore did not recover after clients closed"
    );

    let _ = shutdown_tx.send(());
    let _ = srv.await;
    drop(encoder);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn perf02_operational_alerts_do_not_stall_on_held_sqlite_lock_and_drain_cleanly() {
    let root = temp_dir("perf02");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let dist = setup_fake_dist(&root);

    let mut cfg = ServerConfig::for_test(data_dir.clone(), dist);
    cfg.no_infer = true;
    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    let token = state.api_token().to_string();

    let (dc, dv) = ProductionDB::default_crate_and_variant_maps();
    let shift = state.db.get_or_create_active_shift(&dc, &dv).unwrap();

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    // Acquire an exclusive SQLite lock so any synchronous alert writer thread would stall.
    let lock_conn = Connection::open(state.db.db_path()).unwrap();
    lock_conn.execute_batch("BEGIN EXCLUSIVE;").unwrap();

    // Enqueue 300 alerts (exceeding bounded queue capacity 256) and ensure caller returns immediately.
    let t0 = Instant::now();
    for i in 0..300usize {
        state.add_alert(
            format!("perf02 synthetic alert {i}"),
            "warn",
            Some("CR-PERF02"),
        );
    }
    let enqueue_elapsed = t0.elapsed();
    assert!(
        enqueue_elapsed < Duration::from_millis(50),
        "add_alert blocked caller for {enqueue_elapsed:?} under SQLite exclusive lock"
    );
    assert!(
        state.alert_dropped_count() > 0,
        "bounded alert queue must drop excess items rather than blocking or growing unbounded"
    );

    // /api/alerts must also remain fast while SQLite write lock is held.
    let api_t0 = Instant::now();
    let (ah, ab) = http_get_auth(port, "/api/alerts", &token).await;
    assert!(ah.starts_with("HTTP/1.1 200 OK"), "{ah}");
    assert!(api_t0.elapsed() < Duration::from_millis(50));
    let alerts_json: serde_json::Value = serde_json::from_slice(&ab).unwrap();
    assert!(!alerts_json.as_array().unwrap().is_empty());

    // Release SQLite lock and drain the background writer queue.
    lock_conn.execute_batch("COMMIT;").unwrap();
    drop(lock_conn);

    assert!(
        state.flush_alerts(Duration::from_secs(5)),
        "alert writer failed to drain queued alerts after SQLite lock released"
    );

    let check_conn = Connection::open(state.db.db_path()).unwrap();
    let (persisted, min_sid, max_sid, min_ts_len, crate_id_count): (
        i64,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        i64,
    ) = check_conn
        .query_row(
            "SELECT COUNT(*), MIN(shift_id), MAX(shift_id), MIN(length(created_at)),
                    SUM(CASE WHEN crate_id = 'CR-PERF02' THEN 1 ELSE 0 END)
             FROM alerts WHERE message LIKE 'perf02 synthetic alert %'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert!(
        persisted >= 250,
        "expected queued alerts (~256) to flush cleanly after lock release, got {persisted}"
    );
    assert_eq!(min_sid, Some(shift.shift_id));
    assert_eq!(max_sid, Some(shift.shift_id));
    assert_eq!(crate_id_count, persisted);
    assert!(min_ts_len.unwrap_or(0) > 10);

    state.shutdown_alert_writer(Duration::from_secs(2));
    let _ = shutdown_tx.send(());
    let _ = srv.await;
    drop(encoder);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn perf07_outbox_byte_budget_corrupt_prefix_cap_and_item15_idempotent_snapshot_reuse() {
    // 1. Outbox aggregate byte budget + single oversized legacy entry progress
    let budget_dir = temp_dir("perf07_budget");
    let outbox = InspectionOutbox::open(&budget_dir).unwrap();
    let hd_bgr = BgrImage::new(1280, 720, 42);
    let entries_720: Vec<PendingOutboxEntry> = (1..=6)
        .map(|i| PendingOutboxEntry {
            shift_id: 1,
            observed: Local::now(),
            record: sample_crate(format!("CR-BUDGET-{i:04}"), 24),
            frame: Some(OutboxFrame::RawBgr(hd_bgr.clone())),
        })
        .collect();
    assert_eq!(outbox.push_entries_batch(&entries_720).unwrap(), 6);

    // 3 * 2,764,800 = 8,294,400 (+ overhead) <= 8,388,608 (8 MiB); 4th would reach 11.06 MB > 8 MiB.
    let f1 = outbox
        .next_valid_entries_budgeted(
            16,
            DEFAULT_OUTBOX_BATCH_MAX_BYTES,
            MAX_CORRUPT_QUARANTINE_PER_BATCH,
        )
        .unwrap();
    assert_eq!(f1.entries.len(), 3);
    let ids1: Vec<String> = f1
        .entries
        .iter()
        .map(|e| e.record.crate_id.clone())
        .collect();
    assert_eq!(outbox.acknowledge_batch(&ids1).unwrap(), 3);

    let f2 = outbox
        .next_valid_entries_budgeted(
            16,
            DEFAULT_OUTBOX_BATCH_MAX_BYTES,
            MAX_CORRUPT_QUARANTINE_PER_BATCH,
        )
        .unwrap();
    assert_eq!(f2.entries.len(), 3);
    let ids2: Vec<String> = f2
        .entries
        .iter()
        .map(|e| e.record.crate_id.clone())
        .collect();
    assert_eq!(outbox.acknowledge_batch(&ids2).unwrap(), 3);
    assert_eq!(outbox.depth(), 0);

    // Single 5MP (13.35 MiB > 8 MiB) entry must still drain without stalling on budget.
    let big_5mp = BgrImage::new(2880, 1620, 77);
    let big_entry = PendingOutboxEntry {
        shift_id: 1,
        observed: Local::now(),
        record: sample_crate("CR-BIG-5MP".to_string(), 24),
        frame: Some(OutboxFrame::RawBgr(big_5mp)),
    };
    outbox.push_entries_batch(&[big_entry]).unwrap();
    let f_big = outbox
        .next_valid_entries_budgeted(
            16,
            DEFAULT_OUTBOX_BATCH_MAX_BYTES,
            MAX_CORRUPT_QUARANTINE_PER_BATCH,
        )
        .unwrap();
    assert_eq!(f_big.entries.len(), 1);
    assert_eq!(f_big.entries[0].record.crate_id, "CR-BIG-5MP");
    drop(outbox);
    let _ = std::fs::remove_dir_all(&budget_dir);

    // 2. 100-corrupt-prefix bounded quarantine cap (<= MAX_CORRUPT_QUARANTINE_PER_BATCH = 32 per batch)
    let corrupt_root = temp_dir("perf07_corrupt100");
    let corrupt_data = corrupt_root.join("data");
    std::fs::create_dir_all(&corrupt_data).unwrap();
    let corrupt_dist = setup_fake_dist(&corrupt_root);
    let mut cfg_c = ServerConfig::for_test(corrupt_data.clone(), corrupt_dist);
    cfg_c.no_infer = true;
    let enc_c = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx_c, _cmd_rx_c) = bounded::<PipelineCmd>(8);
    let state_c = AppState::init(cfg_c, enc_c.hub(), cmd_tx_c).unwrap();
    let shift_c = state_c.runtime.lock().unwrap().shift_id;

    {
        let mut conn = Connection::open(corrupt_data.join("pending_inspections.db")).unwrap();
        let tx = conn.transaction().unwrap();
        for i in 1..=100 {
            tx.execute(
                "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr)
                 VALUES (?, ?, ?, '{bad-corrupt-json', 0, 0, NULL)",
                params![
                    format!("CR-CORRUPT-{i:04}"),
                    shift_c,
                    Local::now().to_rfc3339(),
                ],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let mut tail_snap_enc = SnapshotEncoder::new().unwrap();
    let tail_img = BgrImage::new(160, 90, 96);
    let (tail_snap_jpeg, tail_thumb_jpeg) = tail_snap_enc.encode(&tail_img).unwrap();
    let tail_valid: Vec<PendingOutboxEntry> = (1..=4)
        .map(|i| PendingOutboxEntry {
            shift_id: shift_c,
            observed: Local::now(),
            record: sample_crate(format!("CR-TAIL-{i:04}"), 24),
            frame: Some(OutboxFrame::CompressedJpeg {
                width: tail_img.width,
                height: tail_img.height,
                snap_jpeg: tail_snap_jpeg.clone(),
                thumb_jpeg: tail_thumb_jpeg.clone(),
            }),
        })
        .collect();
    assert_eq!(state_c.outbox.push_entries_batch(&tail_valid).unwrap(), 4);

    let (c1, q1) = state_c.drain_batch_with_progress(16).unwrap();
    assert_eq!((c1, q1), (0, MAX_CORRUPT_QUARANTINE_PER_BATCH));
    let (c2, q2) = state_c.drain_batch_with_progress(16).unwrap();
    assert_eq!((c2, q2), (0, MAX_CORRUPT_QUARANTINE_PER_BATCH));
    let (c3, q3) = state_c.drain_batch_with_progress(16).unwrap();
    assert_eq!((c3, q3), (0, MAX_CORRUPT_QUARANTINE_PER_BATCH));
    let (c4, q4) = state_c.drain_batch_with_progress(16).unwrap();
    assert_eq!((c4, q4), (4, 4));
    assert_eq!(state_c.outbox.depth(), 0);
    assert_eq!(state_c.outbox.quarantined_count(), 100);
    assert_eq!(state_c.db.count_all_crates().unwrap(), 4);

    drop(enc_c);
    drop(state_c);
    let _ = std::fs::remove_dir_all(&corrupt_root);

    // 3. Item-15 error in a 16-item batch + idempotent verified snapshot reuse without extra dir_sync
    let item15_root = temp_dir("perf07_item15");
    let item15_data = item15_root.join("data");
    std::fs::create_dir_all(&item15_data).unwrap();
    let item15_dist = setup_fake_dist(&item15_root);
    let mut cfg_i = ServerConfig::for_test(item15_data.clone(), item15_dist);
    cfg_i.no_infer = true;
    let enc_i = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx_i, _cmd_rx_i) = bounded::<PipelineCmd>(8);
    let state_i = AppState::init(cfg_i.clone(), enc_i.hub(), cmd_tx_i).unwrap();
    let shift_i = state_i.runtime.lock().unwrap().shift_id;

    let mut snap_enc = SnapshotEncoder::new().unwrap();
    let img_small = BgrImage::new(160, 90, 96);
    let (snap_jpeg, thumb_jpeg) = snap_enc.encode(&img_small).unwrap();
    let batch16: Vec<PendingOutboxEntry> = (1..=16)
        .map(|i| PendingOutboxEntry {
            shift_id: shift_i,
            observed: Local::now(),
            record: sample_crate(format!("CR-ITEM15-{i:04}"), 24),
            frame: Some(OutboxFrame::CompressedJpeg {
                width: img_small.width,
                height: img_small.height,
                snap_jpeg: snap_jpeg.clone(),
                thumb_jpeg: thumb_jpeg.clone(),
            }),
        })
        .collect();
    assert_eq!(state_i.outbox.push_entries_batch(&batch16).unwrap(), 16);

    {
        let conn = Connection::open(&cfg_i.db_path).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER trg_fail_item15
             BEFORE INSERT ON crates
             WHEN NEW.crate_id = 'CR-ITEM15-0016'
             BEGIN
                 SELECT RAISE(ABORT, 'injected item-15 error');
             END;",
        )
        .unwrap();
    }

    assert!(state_i.drain_batch(16).is_err());
    assert_eq!(state_i.db.count_all_crates().unwrap(), 15);
    assert_eq!(state_i.outbox.depth(), 1);
    assert_eq!(state_i.snapshot_writer.dir_sync_count(), 1);
    assert_eq!(state_i.snapshot_writer.reused_pairs_count(), 0);
    assert!(
        cfg_i
            .snapshot_dir
            .join("crate_CR-ITEM15-0016.jpg")
            .is_file()
    );
    assert!(
        cfg_i
            .snapshot_dir
            .join("thumb_CR-ITEM15-0016.jpg")
            .is_file()
    );

    {
        let conn = Connection::open(&cfg_i.db_path).unwrap();
        conn.execute_batch("DROP TRIGGER trg_fail_item15;").unwrap();
    }
    assert_eq!(state_i.drain_batch(16).unwrap(), 1);
    assert_eq!(state_i.db.count_all_crates().unwrap(), 16);
    assert_eq!(state_i.outbox.depth(), 0);
    assert_eq!(
        state_i.snapshot_writer.reused_pairs_count(),
        1,
        "retry of item 15 must idempotently reuse already-verified JPEGs on disk"
    );
    assert_eq!(
        state_i.snapshot_writer.dir_sync_count(),
        1,
        "idempotent retry of already-synced snapshots must issue 0 extra directory sync_all calls"
    );

    drop(enc_i);
    drop(state_i);
    let _ = std::fs::remove_dir_all(&item15_root);
}

#[tokio::test]
async fn perf08_sse_fanout_scales_across_0_1_8_32_clients_and_slow_reader_does_not_stall_stats() {
    let root = temp_dir("perf08");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let dist = setup_fake_dist(&root);

    let mut cfg = ServerConfig::for_test(data_dir.clone(), dist);
    cfg.no_infer = true;
    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    let token = state.api_token().to_string();

    for i in 0..50 {
        state.timings.record_with_queue(
            0.2,
            1.0,
            5.0 + (i % 5) as f64,
            Some(2.0),
            0.6,
            Some(0.2),
            9.0,
        );
    }

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    // 0-client check: healthz returns coherent single-snapshot timings and /api/stats responds rapidly.
    let (hh, hb) = http_get_auth(port, "/healthz", &token).await;
    assert!(hh.starts_with("HTTP/1.1 200 OK"), "{hh}");
    let health: serde_json::Value = serde_json::from_slice(&hb).unwrap();
    assert_eq!(
        health["inference_p50_ms"].as_f64(),
        health["stage_timings_ms"]["inference"]["p50"].as_f64(),
        "/healthz inference_p50_ms and stage_timings_ms.inference.p50 must match coherently"
    );

    // Connect 32 healthy SSE clients and 1 stalled slow SSE client.
    let sock_slow = TcpSocket::new_v4().unwrap();
    sock_slow.set_recv_buffer_size(4096).unwrap();
    let mut slow_client = sock_slow
        .connect(std::net::SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .unwrap();
    slow_client
        .write_all(b"GET /api/v1/stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut init_buf = [0u8; 512];
    let n_init = tokio::time::timeout(Duration::from_secs(2), slow_client.read(&mut init_buf))
        .await
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&init_buf[..n_init]).contains("text/event-stream"));

    let mut healthy_clients = Vec::new();
    for _ in 0..32 {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s.write_all(b"GET /api/v1/stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut tmp = [0u8; 1024];
        let _ = tokio::time::timeout(Duration::from_secs(2), s.read(&mut tmp))
            .await
            .unwrap()
            .unwrap();
        healthy_clients.push(s);
    }

    // Spawn readers on all 32 healthy clients while intentionally leaving slow_client unread.
    let reader_tasks: Vec<_> = healthy_clients
        .into_iter()
        .map(|mut s| {
            tokio::spawn(async move {
                let mut total_bytes = 0usize;
                let mut buf = [0u8; 2048];
                while total_bytes < 512 {
                    match tokio::time::timeout(Duration::from_secs(3), s.read(&mut buf)).await {
                        Ok(Ok(0)) | Err(_) => break,
                        Ok(Ok(n)) => total_bytes += n,
                        Ok(Err(_)) => break,
                    }
                }
                total_bytes
            })
        })
        .collect();

    // Broadcast 12 ticks (sharing one Arc<str> per tick across all 33 subscribers).
    let t_fanout = Instant::now();
    for _ in 0..12 {
        let json = serde_json::to_string(&state.build_stats_payload()).unwrap();
        let _ = state.sse_tx.send(SseEvent::tick(json));
    }
    let send_ms = t_fanout.elapsed().as_secs_f64() * 1000.0;
    assert!(
        send_ms < 50.0,
        "broadcasting 12 ticks across 33 subscribers stalled for {send_ms:.2} ms"
    );

    // /api/stats must remain crisp even while slow_client sits stalled on SSE.
    let t_stats = Instant::now();
    let (sh, _) = http_get_auth(port, "/api/stats", &token).await;
    assert!(sh.starts_with("HTTP/1.1 200 OK"), "{sh}");
    assert!(t_stats.elapsed() < Duration::from_millis(50));

    for task in reader_tasks {
        let bytes = task.await.unwrap();
        assert!(
            bytes >= 512,
            "expected healthy SSE client to receive broadcasted ticks, got {bytes}"
        );
    }

    drop(slow_client);
    let _ = shutdown_tx.send(());
    let _ = srv.await;
    drop(encoder);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
#[ignore]
async fn bench_perf08_sse_fanout_and_telemetry() {
    let root = temp_dir("perf08_bench");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let dist = setup_fake_dist(&root);

    let mut cfg = ServerConfig::for_test(data_dir.clone(), dist);
    cfg.no_infer = true;
    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    for i in 0..240 {
        state.timings.record_with_queue(
            0.2,
            1.0,
            5.0 + (i % 10) as f64,
            Some(2.0),
            0.6,
            Some(0.2),
            9.0,
        );
    }

    let t_snap = Instant::now();
    for _ in 0..200 {
        let _ = state.timings.snapshot_with_inference();
    }
    println!(
        "PERF08 coherent snapshot_with_inference (240x8 samples): {:.2} us/call",
        t_snap.elapsed().as_secs_f64() * 1e6 / 200.0
    );

    for &subs in &[0usize, 1, 8, 32] {
        let rxs: Vec<_> = (0..subs).map(|_| state.sse_tx.subscribe()).collect();
        let json = serde_json::to_string(&state.build_stats_payload()).unwrap();
        let evt = SseEvent::tick(json);
        let t0 = Instant::now();
        for _ in 0..1000 {
            if state.sse_tx.receiver_count() > 0 {
                let _ = state.sse_tx.send(evt.clone());
            }
            for rx in &rxs {
                let _ = rx.len();
            }
        }
        println!(
            "PERF08 sse_fanout subs={subs}: {:.2} us/tick",
            t0.elapsed().as_secs_f64() * 1e6 / 1000.0
        );
        drop(rxs);
    }

    drop(encoder);
    drop(state);
    let _ = std::fs::remove_dir_all(&root);
}
