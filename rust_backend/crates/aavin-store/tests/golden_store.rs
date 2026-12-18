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
        writer.enqueue(snap.clone(), thumb.clone(), BgrImage::new(320, 240, 120));
    } // drop joins writer thread
    assert!(snap.exists() && std::fs::metadata(&snap).unwrap().len() > 100);
    assert!(thumb.exists() && std::fs::metadata(&thumb).unwrap().len() > 100);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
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
