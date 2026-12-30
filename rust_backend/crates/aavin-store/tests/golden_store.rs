use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aavin_core::{BgrImage, CrateRecord, ShiftInfo, ShiftTotalsUpdate, default_booth_state};
use aavin_store::{
    AsyncSnapshotWriter, ProductionDB, append_crate_to_shift_log, build_logs_hierarchy,
    build_logs_hierarchy_with_stats, classify_shift, clear_csv_summary_cache_for_dir,
    csv_summary_cache_entry_count_for_dir, parse_breakdown, parse_timestamp,
    read_shift_folder_records, resolve_shift_csv_path, shift_rel_dir,
};
use serde::Deserialize;

fn project_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap()
        .to_path_buf()
}

fn scratch_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("aavin_store_test_{label}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[derive(Deserialize)]
struct ShiftLogsFixture {
    shift_cases: Vec<ShiftCase>,
    breakdown_cases: Vec<BreakdownCase>,
}

#[derive(Deserialize)]
struct ShiftCase {
    iso: String,
    rel_dir: String,
    info: ShiftInfo,
}

#[derive(Deserialize)]
struct BreakdownCase {
    raw: String,
    expected: BTreeMap<String, i64>,
}

#[test]
fn golden_shift_logs_hierarchy_and_traversal() {
    let root = project_root();
    let raw = std::fs::read_to_string(root.join("rust_backend/fixtures/shift_logs.json")).unwrap();
    let fx: ShiftLogsFixture = serde_json::from_str(&raw).unwrap();

    for c in &fx.shift_cases {
        let dt = parse_timestamp(&c.iso).expect("parse iso");
        let got = classify_shift(dt);
        assert_eq!(got, c.info, "shift mismatch for {}", c.iso);
        assert_eq!(shift_rel_dir(&got).to_string_lossy(), c.rel_dir);
    }

    for b in &fx.breakdown_cases {
        assert_eq!(parse_breakdown(&b.raw), b.expected, "breakdown {:?}", b.raw);
    }

    let tmp = scratch_dir("logs");
    let dt = parse_timestamp("2026-11-29T10:15:00").unwrap();
    let rec = CrateRecord {
        crate_id: "CR-TEST-001".to_string(),
        timestamp: "10:15:00".to_string(),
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
        snapshot_url: "/snapshots/crate_CR-TEST-001.jpg".to_string(),
        thumbnail_url: "/snapshots/thumb_CR-TEST-001.jpg".to_string(),
        db_row_id: None,
        id_ambiguous: None,
    };
    let csv_path = append_crate_to_shift_log(&tmp, dt, &rec).unwrap();
    assert!(csv_path.exists());

    // Traversal rejection
    assert!(resolve_shift_csv_path(&tmp, "..", "Week-48", "2026-11-29", "Morning_Shift").is_none());
    assert!(
        resolve_shift_csv_path(&tmp, "2026-11", "../x", "2026-11-29", "Morning_Shift").is_none()
    );
    assert!(
        resolve_shift_csv_path(&tmp, "2026-11", "Week-48", "2026-11-29", "Morning_Shift").is_some()
    );

    let hier = build_logs_hierarchy(&tmp, dt);
    assert_eq!(hier.months.len(), 1);
    assert_eq!(hier.months[0].metrics.crate_count, 1);
    assert_eq!(hier.months[0].metrics.passed_count, 1);
    let recs = read_shift_folder_records(
        &tmp,
        "2026-11",
        "Week-48",
        "2026-11-29",
        "Morning_Shift",
        None,
        500,
    )
    .expect("records exist");
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].crate_id, "CR-TEST-001");
    assert_eq!(recs[0].verdict_level, "pass");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn snapshot_writer_writes_full_and_thumb() {
    let tmp = scratch_dir("snaps");
    let snap = tmp.join("crate_TEST.jpg");
    let thumb = tmp.join("thumb_TEST.jpg");
    {
        let writer = AsyncSnapshotWriter::start(&tmp, 7, 5 * 1024 * 1024 * 1024).unwrap();
        writer
            .write(snap.clone(), thumb.clone(), BgrImage::new(320, 240, 120))
            .unwrap();
        assert!(
            writer
                .write(
                    tmp.join("missing/fail.jpg"),
                    thumb.clone(),
                    BgrImage::new(32, 24, 0)
                )
                .is_err()
        );
        assert_eq!(writer.failure_count(), 1);
        assert_eq!(writer.queue_depth(), 0);
    } // drop joins writer thread
    assert!(snap.exists() && std::fs::metadata(&snap).unwrap().len() > 100);
    assert!(thumb.exists() && std::fs::metadata(&thumb).unwrap().len() > 100);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn isolated_schema_and_legacy_db_compatibility() {
    let tmp = scratch_dir("compat");
    let copy_db = tmp.join("aavin_compat.db");

    // Seed a deterministic SQLite fixture matching the production 5-table schema,
    // including historical duplicate crate_id records from earlier deployments.
    {
        let conn = rusqlite::Connection::open(&copy_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE shifts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                started_at TEXT NOT NULL,
                is_active INTEGER NOT NULL DEFAULT 1,
                total_crates INTEGER NOT NULL DEFAULT 0,
                passed_crates INTEGER NOT NULL DEFAULT 0,
                defect_crates INTEGER NOT NULL DEFAULT 0,
                total_packets INTEGER NOT NULL DEFAULT 0,
                total_liters REAL NOT NULL DEFAULT 0.0,
                total_value_rs REAL NOT NULL DEFAULT 0.0,
                crate_variant_counts TEXT NOT NULL DEFAULT '{}',
                variant_counts TEXT NOT NULL DEFAULT '{}'
            );
            CREATE TABLE crates (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                shift_id INTEGER NOT NULL,
                crate_id TEXT NOT NULL,
                created_at TEXT NOT NULL,
                timestamp_str TEXT NOT NULL,
                dominant_id TEXT NOT NULL,
                dominant_name TEXT NOT NULL,
                raw_optical_packets INTEGER NOT NULL,
                verified_packets INTEGER NOT NULL,
                expected_packets INTEGER NOT NULL,
                total_liters REAL NOT NULL,
                total_value_rs REAL NOT NULL,
                is_compensated INTEGER NOT NULL DEFAULT 0,
                overlap_note TEXT NOT NULL DEFAULT '',
                verdict TEXT NOT NULL,
                verdict_level TEXT NOT NULL,
                breakdown_json TEXT NOT NULL DEFAULT '{}',
                snapshot_url TEXT NOT NULL DEFAULT '',
                thumbnail_url TEXT NOT NULL DEFAULT ''
            );
            CREATE TABLE alerts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                shift_id INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                timestamp_str TEXT NOT NULL,
                message TEXT NOT NULL,
                level TEXT NOT NULL,
                crate_id TEXT
            );
            CREATE TABLE booth_state (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                booth_id TEXT NOT NULL,
                name TEXT NOT NULL,
                vehicle_no TEXT NOT NULL,
                requirements_json TEXT NOT NULL,
                loaded_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            INSERT INTO shifts (id, started_at, is_active, total_crates, passed_crates, total_packets, total_liters, total_value_rs)
            VALUES (1, '2026-12-02T00:50:00', 0, 1, 1, 60, 12.0, 600.0),
                   (2, '2026-12-07T00:50:00', 1, 1, 0, 10, 5.0, 220.0);
            INSERT INTO crates (
                shift_id, crate_id, created_at, timestamp_str, dominant_id, dominant_name,
                raw_optical_packets, verified_packets, expected_packets, total_liters, total_value_rs,
                is_compensated, overlap_note, verdict, verdict_level, breakdown_json, snapshot_url, thumbnail_url
            ) VALUES
                (1, 'CR-005937-014', '2026-12-02 00:59:37', '00:59:37', 'blue_200', 'Aavin Delite 200ml', 24, 60, 60, 12.0, 600.0, 1, 'Layer Stack', 'PASSED (12.0L / 60 Pkts)', 'pass', '{\"blue_200\":60}', '/snapshots/crate_CR-005937-014.jpg', '/snapshots/thumb_CR-005937-014.jpg'),
                (2, 'CR-005937-014', '2026-12-07 00:59:37', '00:59:37', 'blue_500', 'Aavin Delite 500ml', 10, 10, 24, 5.0, 220.0, 0, '', 'UNDERFILLED (10/24)', 'defect', '{\"blue_500\":10}', '/snapshots/crate_CR-005937-014.jpg', '/snapshots/thumb_CR-005937-014.jpg');",
        )
        .unwrap();
    }

    let db = ProductionDB::open(&copy_db).expect("open deterministic compat db");
    let before_count = db.count_all_crates().unwrap();
    assert_eq!(before_count, 2);

    let (dc, dv) = ProductionDB::default_crate_and_variant_maps();
    let shift = db.get_or_create_active_shift(&dc, &dv).unwrap();
    assert_eq!(shift.shift_id, 2);
    assert_eq!(shift.total_crates, 1);

    let mut booth = db.get_or_init_booth(&default_booth_state()).unwrap();
    booth
        .loaded
        .entry("blue_500".to_string())
        .and_modify(|v| *v += 24)
        .or_insert(24);
    let crate_rec = CrateRecord {
        crate_id: "RS-PARITY-001".to_string(),
        timestamp: "23:59:59".to_string(),
        dominant_name: "Aavin Delite 500ml".to_string(),
        dominant_id: "blue_500".to_string(),
        raw_optical_packets: 24,
        verified_packets: 24,
        total_packets: 24,
        is_compensated: false,
        overlap_note: "Parity test".to_string(),
        expected_packets: 24,
        total_liters: 12.0,
        total_value_rs: 528.0,
        verdict: "PASSED (12.0L / 24 Pkts)".to_string(),
        verdict_level: "pass".to_string(),
        breakdown: BTreeMap::from([("blue_500".to_string(), 24)]),
        snapshot_url: "/snapshots/crate_RS-PARITY-001.jpg".to_string(),
        thumbnail_url: "/snapshots/thumb_RS-PARITY-001.jpg".to_string(),
        db_row_id: None,
        id_ambiguous: None,
    };
    let totals = ShiftTotalsUpdate {
        total_crates: shift.total_crates + 1,
        passed_crates: shift.passed_crates + 1,
        defect_crates: shift.defect_crates,
        total_packets: shift.total_packets + 24,
        total_liters: shift.total_liters + 12.0,
        total_value_rs: shift.total_value_rs + 528.0,
        crate_variant_counts: shift.crate_variant_counts.clone(),
        variant_counts: shift.variant_counts.clone(),
    };
    db.persist_inspection(shift.shift_id, &crate_rec, &totals, &booth, None)
        .expect("persist inspection on compat fixture");
    assert_eq!(db.count_all_crates().unwrap(), before_count + 1);
    let lookup = db
        .get_crates_by_ids(&["RS-PARITY-001".to_string()])
        .unwrap();
    assert!(lookup.contains_key("RS-PARITY-001"));

    db.set_setting("error_correction_enabled", "0").unwrap();
    assert_eq!(
        db.get_setting("error_correction_enabled")
            .unwrap()
            .as_deref(),
        Some("0")
    );

    // C2: Duplicate crate_id insert must be rejected for new inspections while preserving legacy duplicates
    assert!(
        db.persist_inspection(shift.shift_id, &crate_rec, &totals, &booth, None)
            .is_err(),
        "Duplicate crate_id insert should fail DB uniqueness check"
    );

    // C2: Historical shift CSV lookups must disambiguate colliding crate_ids by timestamp/shift
    let logs_dir = tmp.join("logs");
    let dt_dec2 = parse_timestamp("2026-12-02T00:59:37").unwrap();
    let rec_dec2 = CrateRecord {
        crate_id: "CR-005937-014".to_string(),
        timestamp: "00:59:37".to_string(),
        dominant_name: "Aavin Delite 200ml".to_string(),
        dominant_id: "blue_200".to_string(),
        raw_optical_packets: 24,
        verified_packets: 60,
        total_packets: 60,
        is_compensated: true,
        overlap_note: "Layer Stack".to_string(),
        expected_packets: 60,
        total_liters: 12.0,
        total_value_rs: 600.0,
        verdict: "PASSED (12.0L / 60 Pkts)".to_string(),
        verdict_level: "pass".to_string(),
        breakdown: BTreeMap::from([("blue_200".to_string(), 60)]),
        snapshot_url: "/snapshots/crate_CR-005937-014.jpg".to_string(),
        thumbnail_url: "/snapshots/thumb_CR-005937-014.jpg".to_string(),
        db_row_id: None,
        id_ambiguous: None,
    };
    let dt_dec7 = parse_timestamp("2026-12-07T00:59:37").unwrap();
    let rec_dec7 = CrateRecord {
        crate_id: "CR-005937-014".to_string(),
        timestamp: "00:59:37".to_string(),
        dominant_name: "Aavin Delite 500ml".to_string(),
        dominant_id: "blue_500".to_string(),
        raw_optical_packets: 10,
        verified_packets: 10,
        total_packets: 10,
        is_compensated: false,
        overlap_note: String::new(),
        expected_packets: 24,
        total_liters: 5.0,
        total_value_rs: 220.0,
        verdict: "UNDERFILLED (10/24)".to_string(),
        verdict_level: "defect".to_string(),
        breakdown: BTreeMap::from([("blue_500".to_string(), 10)]),
        snapshot_url: "/snapshots/crate_CR-005937-014.jpg".to_string(),
        thumbnail_url: "/snapshots/thumb_CR-005937-014.jpg".to_string(),
        db_row_id: None,
        id_ambiguous: None,
    };
    append_crate_to_shift_log(&logs_dir, dt_dec2, &rec_dec2).unwrap();
    append_crate_to_shift_log(&logs_dir, dt_dec7, &rec_dec7).unwrap();

    // Note: 00:59:37 belongs to previous operational day's Night_Shift
    let got_dec2 = read_shift_folder_records(
        &logs_dir,
        "2026-12",
        "Week-49",
        "2026-12-01",
        "Night_Shift",
        Some(&db),
        50,
    )
    .unwrap();
    let got_dec7 = read_shift_folder_records(
        &logs_dir,
        "2026-12",
        "Week-49",
        "2026-12-06",
        "Night_Shift",
        Some(&db),
        50,
    )
    .unwrap();
    assert_eq!(got_dec2[0].verified_packets, 60);
    assert_eq!(got_dec7[0].verified_packets, 10);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
#[ignore = "requires populated web_dashboard/aavin_production.db; run manually with --ignored"]
fn isolated_production_db_copy_compatibility() {
    let prod_db = project_root().join("web_dashboard/aavin_production.db");
    assert!(
        prod_db.exists(),
        "expected production DB at {}",
        prod_db.display()
    );

    let tmp = scratch_dir("proddb");
    let copy_db = tmp.join("aavin_production_copy.db");
    std::fs::copy(&prod_db, &copy_db).expect("copy prod db");
    // Also copy WAL/SHM if present so snapshot is consistent
    for ext in ["-wal", "-shm"] {
        let src = prod_db.with_file_name(format!("aavin_production.db{ext}"));
        if src.exists() {
            let _ = std::fs::copy(&src, tmp.join(format!("aavin_production_copy.db{ext}")));
        }
    }

    let db = ProductionDB::open(&copy_db).expect("open copied prod db");
    let before_count = db.count_all_crates().unwrap();
    assert!(
        before_count >= 120_000,
        "unexpected crate count {before_count}"
    );
    println!("Production DB isolated copy read: {before_count} crates");

    let (dc, dv) = ProductionDB::default_crate_and_variant_maps();
    let shift = db.get_or_create_active_shift(&dc, &dv).unwrap();
    let recent = db.get_recent_crates(shift.shift_id, 5).unwrap();
    assert!(!recent.is_empty() || shift.total_crates == 0);

    let mut booth = db.get_or_init_booth(&default_booth_state()).unwrap();
    booth
        .loaded
        .entry("blue_500".to_string())
        .and_modify(|v| *v += 24)
        .or_insert(24);
    let crate_rec = CrateRecord {
        crate_id: "RS-PARITY-001".to_string(),
        timestamp: "23:59:59".to_string(),
        dominant_name: "Aavin Delite 500ml".to_string(),
        dominant_id: "blue_500".to_string(),
        raw_optical_packets: 24,
        verified_packets: 24,
        total_packets: 24,
        is_compensated: false,
        overlap_note: "Parity test".to_string(),
        expected_packets: 24,
        total_liters: 12.0,
        total_value_rs: 528.0,
        verdict: "PASSED (12.0L / 24 Pkts)".to_string(),
        verdict_level: "pass".to_string(),
        breakdown: BTreeMap::from([("blue_500".to_string(), 24)]),
        snapshot_url: "/snapshots/crate_RS-PARITY-001.jpg".to_string(),
        thumbnail_url: "/snapshots/thumb_RS-PARITY-001.jpg".to_string(),
        db_row_id: None,
        id_ambiguous: None,
    };
    let totals = ShiftTotalsUpdate {
        total_crates: shift.total_crates + 1,
        passed_crates: shift.passed_crates + 1,
        defect_crates: shift.defect_crates,
        total_packets: shift.total_packets + 24,
        total_liters: shift.total_liters + 12.0,
        total_value_rs: shift.total_value_rs + 528.0,
        crate_variant_counts: shift.crate_variant_counts.clone(),
        variant_counts: shift.variant_counts.clone(),
    };
    db.persist_inspection(shift.shift_id, &crate_rec, &totals, &booth, None)
        .expect("persist inspection on isolated copy");
    let after_count = db.count_all_crates().unwrap();
    assert_eq!(after_count, before_count + 1);
    let lookup = db
        .get_crates_by_ids(&["RS-PARITY-001".to_string()])
        .unwrap();
    assert!(lookup.contains_key("RS-PARITY-001"));

    db.set_setting("error_correction_enabled", "0").unwrap();
    assert_eq!(
        db.get_setting("error_correction_enabled")
            .unwrap()
            .as_deref(),
        Some("0")
    );
    println!(
        "Production DB isolated copy write latency: {:.2} ms",
        db.last_write_ms()
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

fn make_crate_record(
    id: &str,
    verdict: &str,
    verdict_level: &str,
    packets: i64,
    liters: f64,
    value_rs: f64,
) -> CrateRecord {
    CrateRecord {
        crate_id: id.to_string(),
        timestamp: "10:15:00".to_string(),
        dominant_name: "Aavin Delite 500ml".to_string(),
        dominant_id: "blue_500".to_string(),
        raw_optical_packets: packets,
        verified_packets: packets,
        total_packets: packets,
        is_compensated: false,
        overlap_note: String::new(),
        expected_packets: 24,
        total_liters: liters,
        total_value_rs: value_rs,
        verdict: verdict.to_string(),
        verdict_level: verdict_level.to_string(),
        breakdown: BTreeMap::from([("blue_500".to_string(), packets)]),
        snapshot_url: format!("/snapshots/crate_{id}.jpg"),
        thumbnail_url: format!("/snapshots/thumb_{id}.jpg"),
        db_row_id: None,
        id_ambiguous: None,
    }
}

#[test]
fn logs_hierarchy_cache_matches_uncached_across_months_and_shifts() {
    let tmp = scratch_dir("cache_parity");

    let entries = [
        (
            "2026-09-14T10:15:00",
            make_crate_record(
                "CR-SEP-M1",
                "PASSED (12.0L / 24 Pkts)",
                "pass",
                24,
                12.004,
                528.004,
            ),
        ),
        (
            "2026-09-14T10:20:00",
            make_crate_record(
                "CR-SEP-M2",
                "UNDERFILLED (-2 pkts)",
                "defect",
                22,
                11.004,
                484.004,
            ),
        ),
        (
            "2026-09-14T16:30:00",
            make_crate_record("CR-SEP-E1", "MIXED SKU WARNING", "warn", 24, 12.0, 540.0),
        ),
        (
            "2026-10-05T22:10:00",
            make_crate_record(
                "CR-OCT-N1",
                "OVERFILLED (+2 pkts)",
                "defect",
                26,
                13.0,
                572.0,
            ),
        ),
        (
            "2026-10-05T22:25:00",
            make_crate_record(
                "CR-OCT-N2",
                "CUSTOM UNMAPPED TEXT",
                "normal",
                10,
                5.0,
                220.0,
            ),
        ),
        (
            "2026-11-29T10:05:00",
            make_crate_record(
                "CR-NOV-M1",
                "PASSED (12.0L / 24 Pkts)",
                "pass",
                24,
                12.0,
                528.0,
            ),
        ),
    ];

    for (ts, rec) in &entries {
        let dt = parse_timestamp(ts).unwrap();
        append_crate_to_shift_log(&tmp, dt, rec).unwrap();
    }

    let now_nov = parse_timestamp("2026-11-29T11:00:00").unwrap();
    let (cold, cold_stats) = build_logs_hierarchy_with_stats(&tmp, now_nov);
    assert_eq!(cold_stats.hits, 0);
    assert_eq!(cold_stats.misses, 4);
    assert_eq!(cold_stats.pruned, 0);
    assert_eq!(csv_summary_cache_entry_count_for_dir(&tmp), 4);

    let (warm, warm_stats) = build_logs_hierarchy_with_stats(&tmp, now_nov);
    assert_eq!(warm_stats.hits, 4);
    assert_eq!(warm_stats.misses, 0);
    assert_eq!(warm_stats.pruned, 0);

    // Exact JSON + FolderMetrics parity before and after cache warm-up
    assert_eq!(
        serde_json::to_value(&cold).unwrap(),
        serde_json::to_value(&warm).unwrap()
    );
    assert_eq!(warm.months.len(), 3);
    // Verify py_round two-decimal rounding on September Morning Shift (12.004 + 11.004 = 23.008 -> 23.01)
    let sep_month = warm.months.iter().find(|m| m.id == "2026-09").unwrap();
    let sep_morning = &sep_month.weeks[0].days[0].shifts[0];
    assert_eq!(sep_morning.metrics.total_liters, 23.01);
    assert_eq!(sep_morning.metrics.total_value_rs, 1012.01);

    // Verify is_current is recomputed from wall-clock `now` without reparsing cached CSVs
    let now_oct = parse_timestamp("2026-10-05T23:00:00").unwrap();
    let (shifted_now, shifted_stats) = build_logs_hierarchy_with_stats(&tmp, now_oct);
    assert_eq!(shifted_stats.hits, 4);
    assert_eq!(shifted_stats.misses, 0);
    let nov_shift_is_current = shifted_now
        .months
        .iter()
        .find(|m| m.id == "2026-11")
        .unwrap()
        .weeks[0]
        .days[0]
        .shifts[0]
        .is_current;
    let oct_shift_is_current = shifted_now
        .months
        .iter()
        .find(|m| m.id == "2026-10")
        .unwrap()
        .weeks[0]
        .days[0]
        .shifts[0]
        .is_current;
    assert!(!nov_shift_is_current);
    assert!(oct_shift_is_current);

    clear_csv_summary_cache_for_dir(&tmp);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn logs_hierarchy_cache_hits_historical_and_updates_on_append_and_prune() {
    let tmp = scratch_dir("cache_append_prune");

    let hist_ts = [
        "2026-10-01T10:00:00",
        "2026-10-02T15:00:00",
        "2026-10-03T22:00:00",
    ];
    let mut hist_paths = Vec::new();
    for (i, ts) in hist_ts.iter().enumerate() {
        let dt = parse_timestamp(ts).unwrap();
        let rec = make_crate_record(
            &format!("CR-HIST-{i}"),
            "PASSED (12.0L / 24 Pkts)",
            "pass",
            24,
            12.0,
            528.0,
        );
        hist_paths.push(append_crate_to_shift_log(&tmp, dt, &rec).unwrap());
    }

    let active_dt = parse_timestamp("2026-11-29T10:15:00").unwrap();
    let active_rec1 = make_crate_record(
        "CR-ACT-1",
        "PASSED (12.0L / 24 Pkts)",
        "pass",
        24,
        12.0,
        528.0,
    );
    append_crate_to_shift_log(&tmp, active_dt, &active_rec1).unwrap();

    // Cold read parses all 4 shifts
    let (h1, s1) = build_logs_hierarchy_with_stats(&tmp, active_dt);
    assert_eq!(s1.hits, 0);
    assert_eq!(s1.misses, 4);
    assert_eq!(h1.months[0].metrics.crate_count, 1);

    // Warm read hits all 4 shifts with zero CSV parses
    let (_, s2) = build_logs_hierarchy_with_stats(&tmp, active_dt);
    assert_eq!(s2.hits, 4);
    assert_eq!(s2.misses, 0);

    // Appending to the active shift invalidates only the active shift
    let active_rec2 = make_crate_record(
        "CR-ACT-2",
        "UNDERFILLED (-4 pkts)",
        "defect",
        20,
        10.0,
        440.0,
    );
    append_crate_to_shift_log(&tmp, active_dt, &active_rec2).unwrap();

    let (h3, s3) = build_logs_hierarchy_with_stats(&tmp, active_dt);
    assert_eq!(s3.hits, 3, "3 unchanged historical shifts must hit cache");
    assert_eq!(s3.misses, 1, "only the appended active shift should miss");
    let nov_metrics = &h3.months[0].metrics;
    assert_eq!(nov_metrics.crate_count, 2);
    assert_eq!(nov_metrics.passed_count, 1);
    assert_eq!(nov_metrics.defect_count, 1);
    assert_eq!(nov_metrics.total_packets, 44);
    assert_eq!(nov_metrics.total_liters, 22.0);
    assert_eq!(nov_metrics.total_value_rs, 968.0);

    // Deleting a historical CSV prunes its stale cache entry on next traversal
    std::fs::remove_file(&hist_paths[0]).unwrap();
    let (h4, s4) = build_logs_hierarchy_with_stats(&tmp, active_dt);
    assert_eq!(s4.hits, 3);
    assert_eq!(s4.misses, 0);
    assert_eq!(s4.pruned, 1);
    assert_eq!(csv_summary_cache_entry_count_for_dir(&tmp), 3);
    let oct_month = h4.months.iter().find(|m| m.id == "2026-10").unwrap();
    assert_eq!(oct_month.metrics.crate_count, 2);

    clear_csv_summary_cache_for_dir(&tmp);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn logs_hierarchy_cache_misses_on_external_csv_modification() {
    let tmp = scratch_dir("cache_external_mod");

    let dt1 = parse_timestamp("2026-10-10T10:00:00").unwrap();
    let dt2 = parse_timestamp("2026-10-11T10:00:00").unwrap();
    let csv1 = append_crate_to_shift_log(
        &tmp,
        dt1,
        &make_crate_record(
            "CR-EXT-1",
            "PASSED (12.0L / 24 Pkts)",
            "pass",
            24,
            12.0,
            528.0,
        ),
    )
    .unwrap();
    let _csv2 = append_crate_to_shift_log(
        &tmp,
        dt2,
        &make_crate_record(
            "CR-EXT-2",
            "PASSED (12.0L / 24 Pkts)",
            "pass",
            24,
            12.0,
            528.0,
        ),
    )
    .unwrap();

    // Warm cache
    let (_, s_cold) = build_logs_hierarchy_with_stats(&tmp, dt2);
    assert_eq!(s_cold.misses, 2);
    let (_, s_warm) = build_logs_hierarchy_with_stats(&tmp, dt2);
    assert_eq!(s_warm.hits, 2);
    assert_eq!(s_warm.misses, 0);

    // External modification 1: append a row directly (changes size and mtime)
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&csv1)
            .unwrap();
        writeln!(
            f,
            "2026-10-10 10:05:00,CR-EXT-1B,Morning Shift,UNDERFILLED (-2 pkts),22,11,484,\"{{\"\"blue_500\"\":22}}\""
        )
        .unwrap();
        f.flush().unwrap();
    }

    let (h_after_append, s_after_append) = build_logs_hierarchy_with_stats(&tmp, dt2);
    assert_eq!(s_after_append.hits, 1, "unmodified shift must hit cache");
    assert_eq!(
        s_after_append.misses, 1,
        "externally appended CSV must miss"
    );
    assert_eq!(h_after_append.months[0].metrics.crate_count, 3);
    assert_eq!(h_after_append.months[0].metrics.defect_count, 1);

    // External modification 2: same-size rewrite with bumped mtime
    {
        let content = std::fs::read_to_string(&csv1).unwrap();
        let replaced = content.replacen("22,11,484", "20,10,440", 1);
        assert_eq!(
            content.len(),
            replaced.len(),
            "test requires identical byte size"
        );
        std::fs::write(&csv1, replaced).unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(&csv1).unwrap();
        f.set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
    }

    let (h_after_mtime, s_after_mtime) = build_logs_hierarchy_with_stats(&tmp, dt2);
    assert_eq!(s_after_mtime.hits, 1);
    assert_eq!(s_after_mtime.misses, 1, "same-size mtime change must miss");
    assert_eq!(h_after_mtime.months[0].metrics.total_packets, 68);
    assert_eq!(h_after_mtime.months[0].metrics.total_liters, 34.0);
    assert_eq!(h_after_mtime.months[0].metrics.total_value_rs, 1496.0);

    clear_csv_summary_cache_for_dir(&tmp);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
#[ignore = "benchmark; run with cargo test -p aavin-store --release --test golden_store bench_logs_hierarchy_180_day_cache_speedup -- --ignored --nocapture"]
fn bench_logs_hierarchy_180_day_cache_speedup() {
    use chrono::NaiveDate;
    use std::io::{BufWriter, Write};

    let tmp = scratch_dir("bench_180d");
    let start_date = NaiveDate::from_ymd_opt(2026, 6, 1).unwrap();
    let days = 180i64;
    let shifts_per_day = [
        ("Morning_Shift", "Morning Shift", 10u32),
        ("Evening_Shift", "Evening Shift", 16u32),
        ("Night_Shift", "Night Shift", 22u32),
    ];
    let rows_per_shift = 500usize;

    for d in 0..days {
        let date = start_date + chrono::Duration::days(d);
        for &(_folder, label, hour) in &shifts_per_day {
            let dt = date.and_hms_opt(hour, 0, 0).unwrap();
            let info = classify_shift(dt);
            let csv_path = tmp.join(shift_rel_dir(&info)).join("audit_log.csv");
            std::fs::create_dir_all(csv_path.parent().unwrap()).unwrap();
            let file = std::fs::File::create(&csv_path).unwrap();
            let mut w = BufWriter::new(file);
            writeln!(
                w,
                "Timestamp,Crate_ID,Shift,Verdict,Total_Packets,Liters,Value_Rs,Breakdown"
            )
            .unwrap();
            let date_str = date.format("%Y-%m-%d");
            for r in 0..rows_per_shift {
                let is_defect = r % 20 == 0;
                let verdict = if is_defect {
                    "UNDERFILLED (-2 pkts)"
                } else {
                    "PASSED (12.0L / 24 Pkts)"
                };
                let pkts = if is_defect { 22 } else { 24 };
                let liters = if is_defect { 11.0 } else { 12.0 };
                let val = if is_defect { 484.0 } else { 528.0 };
                writeln!(
                    w,
                    "{date_str} {hour:02}:{:02}:{:02},CR-{d:03}-{hour:02}-{r:04},{label},{verdict},{pkts},{liters},{val},\"{{\\\"blue_500\\\":{pkts}}}\"",
                    (r / 60) % 60,
                    r % 60
                )
                .unwrap();
            }
            w.flush().unwrap();
        }
    }

    let now = (start_date + chrono::Duration::days(days - 1))
        .and_hms_opt(22, 30, 0)
        .unwrap();

    // Uncached (cold) benchmark across 5 runs
    let mut cold_ms = Vec::new();
    let mut cold_total_crates = 0usize;
    for _ in 0..5 {
        clear_csv_summary_cache_for_dir(&tmp);
        let t0 = Instant::now();
        let (h, stats) = build_logs_hierarchy_with_stats(&tmp, now);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(stats.hits, 0);
        assert_eq!(stats.misses, 540);
        cold_total_crates = h.months.iter().map(|m| m.metrics.crate_count).sum();
        assert_eq!(cold_total_crates, 270_000);
        cold_ms.push(elapsed_ms);
    }

    // Warm (cached) benchmark across 20 runs
    let mut warm_ms = Vec::new();
    for _ in 0..20 {
        let t0 = Instant::now();
        let (h, stats) = build_logs_hierarchy_with_stats(&tmp, now);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(stats.hits, 540);
        assert_eq!(stats.misses, 0);
        let warm_total_crates: usize = h.months.iter().map(|m| m.metrics.crate_count).sum();
        assert_eq!(warm_total_crates, cold_total_crates);
        warm_ms.push(elapsed_ms);
    }

    cold_ms.sort_by(|a, b| a.total_cmp(b));
    warm_ms.sort_by(|a, b| a.total_cmp(b));
    let cold_median = cold_ms[cold_ms.len() / 2];
    let warm_median = warm_ms[warm_ms.len() / 2];
    let speedup = cold_median / warm_median.max(0.0001);

    println!(
        "180-day synthetic archive (540 shifts, 270,000 rows): uncached median = {cold_median:.2} ms, warm cached median = {warm_median:.2} ms, speedup = {speedup:.1}x"
    );

    clear_csv_summary_cache_for_dir(&tmp);
    let _ = std::fs::remove_dir_all(&tmp);
}
