use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use aavin_core::{BoothState, CrateRecord, ShiftTotalsUpdate};
use aavin_store::{CsvCrateRow, CsvExportRow, ProductionDB};
use chrono::Local;

fn sample_booth() -> BoothState {
    BoothState {
        booth_id: "B-01".to_string(),
        name: "Booth 1".to_string(),
        vehicle_no: "TN-01-AA-1234".to_string(),
        requirements: BTreeMap::from([("blue_500".to_string(), 1000)]),
        loaded: BTreeMap::from([("blue_500".to_string(), 0)]),
    }
}

fn sample_crate(id: String, packets: i64, liters: f64, value: f64, verdict: &str) -> CrateRecord {
    CrateRecord {
        crate_id: id.clone(),
        timestamp: "12:00:00".to_string(),
        dominant_name: "Aavin Delite 500ml".to_string(),
        dominant_id: "blue_500".to_string(),
        raw_optical_packets: packets,
        verified_packets: packets,
        total_packets: packets,
        is_compensated: false,
        overlap_note: String::new(),
        expected_packets: 24,
        total_liters: liters,
        total_value_rs: value,
        verdict: verdict.to_string(),
        verdict_level: if packets == 24 { "pass" } else { "defect" }.to_string(),
        breakdown: BTreeMap::from([
            ("blue_500".to_string(), packets.max(0)),
            ("green_500".to_string(), 0),
        ]),
        snapshot_url: format!("/snapshots/crate_{id}.jpg"),
        thumbnail_url: format!("/snapshots/thumb_{id}.jpg"),
        db_row_id: None,
        id_ambiguous: None,
    }
}

fn format_csv_from_full(rows: Vec<CsvCrateRow>) -> Vec<u8> {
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
    for r in rows {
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
    wtr.into_inner().unwrap()
}

fn format_csv_from_narrow(rows: Vec<CsvExportRow>) -> Vec<u8> {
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
    for r in rows {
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
    wtr.into_inner().unwrap()
}

fn populate_rows(db_path: &std::path::Path, shift_id: i64, n: usize) {
    let conn = rusqlite::Connection::open(db_path).unwrap();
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
        for i in 0..n {
            let cid = format!("SEED-CR-{i:07}");
            let snap = format!("/snapshots/crate_{cid}.jpg");
            let thumb = format!("/snapshots/thumb_{cid}.jpg");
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
                snap,
                thumb,
            ])
            .unwrap();
        }
    }
    conn.execute_batch("COMMIT; PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
}

#[test]
fn csv_narrow_projection_is_byte_identical_to_full_scan() {
    let dir = std::env::temp_dir().join(format!("aavin_csv_regression_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = ProductionDB::open(dir.join("prod.db")).unwrap();
    let (dc, dv) = ProductionDB::default_crate_and_variant_maps();
    let shift1 = db.get_or_create_active_shift(&dc, &dv).unwrap();
    let booth = db.get_or_init_booth(&sample_booth()).unwrap();

    let records = [
        sample_crate("CR-001".into(), 24, 12.0, 528.0, "PASSED (12.0L / 24 Pkts)"),
        sample_crate("CR-002".into(), 18, 9.0, 396.0, "UNDERFILLED (18/24)"),
        sample_crate("CR-003".into(), 0, 0.0, 0.0, "EMPTY CRATE, \"CHECK\""),
    ];
    for (idx, rec) in records.iter().enumerate() {
        let totals = ShiftTotalsUpdate {
            total_crates: (idx + 1) as i64,
            passed_crates: 1,
            defect_crates: idx as i64,
            total_packets: 24,
            total_liters: 12.0,
            total_value_rs: 528.0,
            crate_variant_counts: dc.clone(),
            variant_counts: dv.clone(),
        };
        db.persist_inspection_at(shift1.shift_id, rec, &totals, &booth, None, Local::now())
            .unwrap();
    }

    // Add a second shift to verify shift_id filtering and all-shifts ordering.
    let shift2 = db.start_new_shift(&dc, &dv).unwrap();
    let s2_rec = sample_crate(
        "CR-004".into(),
        24,
        12.5,
        550.25,
        "PASSED (12.5L / 24 Pkts)",
    );
    let totals2 = ShiftTotalsUpdate {
        total_crates: 1,
        passed_crates: 1,
        defect_crates: 0,
        total_packets: 24,
        total_liters: 12.5,
        total_value_rs: 550.25,
        crate_variant_counts: dc.clone(),
        variant_counts: dv.clone(),
    };
    db.persist_inspection_at(
        shift2.shift_id,
        &s2_rec,
        &totals2,
        &booth,
        None,
        Local::now(),
    )
    .unwrap();

    for filter in [Some(shift1.shift_id), Some(shift2.shift_id), None] {
        let full_bytes = format_csv_from_full(db.iter_shift_crates_for_csv(filter).unwrap());
        let narrow_bytes =
            format_csv_from_narrow(db.iter_shift_crates_for_csv_export(filter).unwrap());
        assert_eq!(
            full_bytes, narrow_bytes,
            "narrow 7-column CSV export must be byte-identical to 19-column scan for filter={filter:?}"
        );

        // Verify keyset pagination across multiple small pages produces byte-identical CSV.
        for page_size in [1usize, 2, 3, 10] {
            let mut paged_rows = Vec::new();
            let mut after_id = None;
            loop {
                let page = db
                    .fetch_shift_crates_for_csv_page(filter, after_id, page_size)
                    .unwrap();
                assert!(page.len() <= page_size);
                if page.is_empty() {
                    break;
                }
                for w in page.windows(2) {
                    assert!(w[0].0 < w[1].0, "page IDs must be strictly ascending");
                }
                if let Some(prev) = after_id {
                    assert!(
                        page[0].0 > prev,
                        "next page must advance past previous cursor"
                    );
                }
                after_id = page.last().map(|(id, _)| *id);
                paged_rows.extend(page.into_iter().map(|(_, r)| r));
            }
            let paged_bytes = format_csv_from_narrow(paged_rows);
            assert_eq!(
                narrow_bytes, paged_bytes,
                "keyset-paginated CSV (page_size={page_size}) must be byte-identical for filter={filter:?}"
            );
        }
    }

    // Empty shift returns empty page cleanly.
    let shift3 = db.start_new_shift(&dc, &dv).unwrap();
    assert!(
        db.fetch_shift_crates_for_csv_page(Some(shift3.shift_id), None, 100)
            .unwrap()
            .is_empty()
    );

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn concurrent_csv_scan_does_not_block_persist_inspection_at() {
    let dir = std::env::temp_dir().join(format!("aavin_wal_concurrency_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("prod.db");

    let db = ProductionDB::open(&db_path).unwrap();
    let (dc, dv) = ProductionDB::default_crate_and_variant_maps();
    let shift = db.get_or_create_active_shift(&dc, &dv).unwrap();
    let booth = db.get_or_init_booth(&sample_booth()).unwrap();
    let seed_rows = 20_000usize;
    populate_rows(&db_path, shift.shift_id, seed_rows);

    let running = Arc::new(AtomicBool::new(true));
    let writer_db = db.clone();
    let writer_running = running.clone();
    let shift_id = shift.shift_id;
    let writer_booth = booth.clone();
    let writer = std::thread::spawn(move || {
        let mut latencies_ms = Vec::new();
        let mut idx = 0usize;
        while writer_running.load(Ordering::Acquire) {
            let rec = sample_crate(
                format!("LIVE-CR-{idx:05}"),
                24,
                12.0,
                528.0,
                "PASSED (12.0L / 24 Pkts)",
            );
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

    // Run two consecutive full-shift CSV scans concurrently with writes.
    let mut scan_durations_ms = Vec::new();
    for _ in 0..2 {
        let t_scan = Instant::now();
        let rows = db.iter_shift_crates_for_csv_export(Some(shift_id)).unwrap();
        scan_durations_ms.push(t_scan.elapsed().as_secs_f64() * 1000.0);
        assert!(rows.len() >= seed_rows);
    }

    running.store(false, Ordering::Release);
    let latencies = writer.join().unwrap();
    let max_write_ms = latencies.iter().copied().fold(0.0f64, f64::max);
    let total_scan_ms: f64 = scan_durations_ms.iter().sum();

    assert!(
        latencies.len() >= 3,
        "expected multiple concurrent writes during CSV scans, got {} (total_scan_ms={total_scan_ms:.2})",
        latencies.len()
    );
    assert!(
        max_write_ms < 50.0,
        "concurrent write latency spiked to {max_write_ms:.2} ms during CSV scans ({scan_durations_ms:?} ms)"
    );

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn bench_wal_pool_and_narrow_csv() {
    for &rows in &[10_000usize, 50_000, 100_000] {
        let dir =
            std::env::temp_dir().join(format!("aavin_bench_post_{rows}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("prod.db");

        let db = ProductionDB::open(&db_path).unwrap();
        let (dc, dv) = ProductionDB::default_crate_and_variant_maps();
        let shift = db.get_or_create_active_shift(&dc, &dv).unwrap();
        let booth = db.get_or_init_booth(&sample_booth()).unwrap();
        populate_rows(&db_path, shift.shift_id, rows);

        let running = Arc::new(AtomicBool::new(true));
        let writer_db = db.clone();
        let writer_running = running.clone();
        let writer_shift_id = shift.shift_id;
        let writer_booth = booth.clone();
        let writer_handle = std::thread::spawn(move || {
            let mut latencies_ms = Vec::new();
            let mut idx = 0usize;
            while writer_running.load(Ordering::Acquire) {
                let cr = sample_crate(
                    format!("BENCH-CR-{idx:07}"),
                    24,
                    12.0,
                    528.0,
                    "PASSED (12.0L / 24 Pkts)",
                );
                let totals = ShiftTotalsUpdate {
                    total_crates: (rows + idx + 1) as i64,
                    passed_crates: (rows + idx + 1) as i64,
                    defect_crates: 0,
                    total_packets: ((rows + idx + 1) * 24) as i64,
                    total_liters: ((rows + idx + 1) * 12) as f64,
                    total_value_rs: ((rows + idx + 1) * 528) as f64,
                    crate_variant_counts: BTreeMap::new(),
                    variant_counts: BTreeMap::new(),
                };
                let t0 = Instant::now();
                writer_db
                    .persist_inspection_at(
                        writer_shift_id,
                        &cr,
                        &totals,
                        &writer_booth,
                        None,
                        Local::now(),
                    )
                    .unwrap();
                latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                idx += 1;
                std::thread::sleep(Duration::from_millis(2));
            }
            latencies_ms
        });

        std::thread::sleep(Duration::from_millis(10));

        let t_scan = Instant::now();
        let exported = db
            .iter_shift_crates_for_csv_export(Some(shift.shift_id))
            .unwrap();
        let scan_ms = t_scan.elapsed().as_secs_f64() * 1000.0;

        running.store(false, Ordering::Release);
        let latencies = writer_handle.join().unwrap();
        let max_write_ms = latencies.iter().copied().fold(0.0f64, f64::max);
        let avg_write_ms = if latencies.is_empty() {
            0.0
        } else {
            latencies.iter().sum::<f64>() / latencies.len() as f64
        };

        println!(
            "POSTFIX rows={rows} exported={} scan_ms={scan_ms:.2} writes={} avg_write_ms={avg_write_ms:.2} max_write_ms={max_write_ms:.2}",
            exported.len(),
            latencies.len()
        );

        if rows == 100_000 {
            assert!(
                scan_ms < 350.0,
                "100k-row CSV scan took {scan_ms:.2} ms (target < 350 ms)"
            );
            assert!(
                max_write_ms < 15.0,
                "100k-row max concurrent write took {max_write_ms:.2} ms (target < 15 ms)"
            );
        }

        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
