use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aavin_core::{BgrImage, CrateRecord, ShiftInfo, ShiftTotalsUpdate, default_booth_state};
use aavin_store::{
    AsyncSnapshotWriter, ProductionDB, append_crate_to_shift_log, build_logs_hierarchy,
    classify_shift, parse_breakdown, parse_timestamp, read_shift_folder_records,
    resolve_shift_csv_path, shift_rel_dir,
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
    assert!(resolve_shift_csv_path(&tmp, "2026-11", "../x", "2026-11-29", "Morning_Shift").is_none());
    assert!(
        resolve_shift_csv_path(&tmp, "2026-11", "Week-48", "2026-11-29", "Morning_Shift").is_some()
    );

    let hier = build_logs_hierarchy(&tmp, dt);
    assert_eq!(hier.months.len(), 1);
    assert_eq!(hier.months[0].metrics.crate_count, 1);
    assert_eq!(hier.months[0].metrics.passed_count, 1);
    let recs = read_shift_folder_records(&tmp, "2026-11", "Week-48", "2026-11-29", "Morning_Shift", None, 500)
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
        let writer = AsyncSnapshotWriter::start(&tmp, 7, 5 * 1024 * 1024 * 1024);
        writer.write(snap.clone(), thumb.clone(), BgrImage::new(320, 240, 120)).unwrap();
        assert!(writer.write(tmp.join("missing/fail.jpg"), thumb.clone(), BgrImage::new(32, 24, 0)).is_err());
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
    booth.loaded.entry("blue_500".to_string()).and_modify(|v| *v += 24).or_insert(24);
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
    let lookup = db.get_crates_by_ids(&["RS-PARITY-001".to_string()]).unwrap();
    assert!(lookup.contains_key("RS-PARITY-001"));

    db.set_setting("error_correction_enabled", "0").unwrap();
    assert_eq!(db.get_setting("error_correction_enabled").unwrap().as_deref(), Some("0"));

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
        &logs_dir, "2026-12", "Week-49", "2026-12-01", "Night_Shift", Some(&db), 50,
    )
    .unwrap();
    let got_dec7 = read_shift_folder_records(
        &logs_dir, "2026-12", "Week-49", "2026-12-06", "Night_Shift", Some(&db), 50,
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
    assert!(prod_db.exists(), "expected production DB at {}", prod_db.display());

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
    assert!(before_count >= 120_000, "unexpected crate count {before_count}");
    println!("Production DB isolated copy read: {before_count} crates");

    let (dc, dv) = ProductionDB::default_crate_and_variant_maps();
    let shift = db.get_or_create_active_shift(&dc, &dv).unwrap();
    let recent = db.get_recent_crates(shift.shift_id, 5).unwrap();
    assert!(!recent.is_empty() || shift.total_crates == 0);

    let mut booth = db.get_or_init_booth(&default_booth_state()).unwrap();
    booth.loaded.entry("blue_500".to_string()).and_modify(|v| *v += 24).or_insert(24);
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
    let lookup = db.get_crates_by_ids(&["RS-PARITY-001".to_string()]).unwrap();
    assert!(lookup.contains_key("RS-PARITY-001"));

    db.set_setting("error_correction_enabled", "0").unwrap();
    assert_eq!(db.get_setting("error_correction_enabled").unwrap().as_deref(), Some("0"));
    println!("Production DB isolated copy write latency: {:.2} ms", db.last_write_ms());

    let _ = std::fs::remove_dir_all(&tmp);
}
