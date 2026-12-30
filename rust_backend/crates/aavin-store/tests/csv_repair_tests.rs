use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use aavin_core::{CrateRecord, ShiftTotalsUpdate, default_booth_state};
use aavin_store::{
    ProductionDB, append_crate_to_shift_log, build_logs_hierarchy_with_stats, classify_shift,
    parse_timestamp, reconcile_db_to_shift_logs,
};
use chrono::TimeZone;

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_csv_repair_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_rec(cid: &str) -> CrateRecord {
    let mut breakdown = BTreeMap::new();
    breakdown.insert("blue_500".to_string(), 24);
    CrateRecord {
        crate_id: cid.to_string(),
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
        breakdown,
        snapshot_url: format!("/snapshots/crate_{cid}.jpg"),
        thumbnail_url: format!("/snapshots/thumb_{cid}.jpg"),
        db_row_id: None,
        id_ambiguous: None,
    }
}

fn dummy_totals(crates: i64) -> ShiftTotalsUpdate {
    let (cv, v) = ProductionDB::default_crate_and_variant_maps();
    ShiftTotalsUpdate {
        total_crates: crates,
        passed_crates: crates,
        defect_crates: 0,
        total_packets: crates * 24,
        total_liters: (crates as f64) * 12.0,
        total_value_rs: (crates as f64) * 528.0,
        crate_variant_counts: cv,
        variant_counts: v,
    }
}

#[test]
fn bug17_truncated_no_newline_csv_is_repaired_atomically_preserving_suspect_original() {
    let tmp = scratch_dir("truncated");
    let logs = tmp.join("logs");
    let db = ProductionDB::open(tmp.join("prod.db")).unwrap();
    let (cv, v) = ProductionDB::default_crate_and_variant_maps();
    let shift = db.get_or_create_active_shift(&cv, &v).unwrap();
    let booth = default_booth_state();

    let rec1 = make_rec("CR-001");
    let rec2 = make_rec("CR-002");
    let dt1 = parse_timestamp("2026-12-15 10:00:00").unwrap();
    let dt2 = parse_timestamp("2026-12-15 10:02:00").unwrap();
    db.persist_inspection_at(
        shift.shift_id,
        &rec1,
        &dummy_totals(1),
        &booth,
        None,
        chrono::Local.from_local_datetime(&dt1).unwrap(),
    )
    .unwrap();
    db.persist_inspection_at(
        shift.shift_id,
        &rec2,
        &dummy_totals(2),
        &booth,
        None,
        chrono::Local.from_local_datetime(&dt2).unwrap(),
    )
    .unwrap();

    let info = classify_shift(dt1);
    let csv_path = logs
        .join(&info.month)
        .join(&info.week)
        .join(&info.day)
        .join(&info.folder)
        .join("audit_log.csv");
    fs::create_dir_all(csv_path.parent().unwrap()).unwrap();

    // Truncated row without trailing newline
    fs::write(
        &csv_path,
        "Timestamp,Crate_ID,Shift,Verdict,Total_Packets,Liters,Value_Rs,Breakdown\n\
2026-12-15 10:00:00,CR-001,Morning Shift,\"PASSED (12.0L / 24 Pkts)\",24,12,528,\"{\"\"blue_500\"\":24}\"\n\
2026-12-15 10:01:00,CR-TRUNCATED,Morning",
    )
    .unwrap();

    let written = reconcile_db_to_shift_logs(&logs, &db, None).unwrap();
    assert!(written >= 1);

    let repaired_raw = fs::read_to_string(&csv_path).unwrap();
    assert!(
        repaired_raw.ends_with('\n'),
        "repaired CSV must end with newline"
    );
    let mut rdr = csv::Reader::from_reader(repaired_raw.as_bytes());
    let rows: Vec<_> = rdr.records().map(|r| r.unwrap()).collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(&rows[0][1], "CR-001");
    assert_eq!(&rows[1][1], "CR-002");

    let backups: Vec<_> = fs::read_dir(csv_path.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt"))
        .collect();
    assert_eq!(
        backups.len(),
        1,
        "suspect original must be preserved as .corrupt backup"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn bug17_unrecognized_header_does_not_duplicate_and_duplicate_crate_ids_keep_distinct_timestamps() {
    let tmp = scratch_dir("header_dups");
    let logs = tmp.join("logs");
    let db = ProductionDB::open(tmp.join("prod.db")).unwrap();
    let (cv, v) = ProductionDB::default_crate_and_variant_maps();
    let shift = db.get_or_create_active_shift(&cv, &v).unwrap();
    let booth = default_booth_state();

    let rec = make_rec("CR-SAME");
    let dt1 = parse_timestamp("2026-12-15 10:00:00").unwrap();
    let dt2 = parse_timestamp("2026-12-15 10:05:00").unwrap();
    db.persist_inspection_at(
        shift.shift_id,
        &rec,
        &dummy_totals(1),
        &booth,
        None,
        chrono::Local.from_local_datetime(&dt1).unwrap(),
    )
    .unwrap();
    // Simulate a legacy migrated DB holding two historical crates with identical human Crate_ID
    // at different timestamps by bypassing the new-insert trigger directly in SQLite.
    {
        let conn = rusqlite::Connection::open(tmp.join("prod.db")).unwrap();
        conn.execute("DROP TRIGGER IF EXISTS trg_crates_unique_new_id", [])
            .unwrap();
    }
    db.persist_inspection_at(
        shift.shift_id,
        &rec,
        &dummy_totals(2),
        &booth,
        None,
        chrono::Local.from_local_datetime(&dt2).unwrap(),
    )
    .unwrap();

    let info = classify_shift(dt1);
    let csv_path = logs
        .join(&info.month)
        .join(&info.week)
        .join(&info.day)
        .join(&info.folder)
        .join("audit_log.csv");
    fs::create_dir_all(csv_path.parent().unwrap()).unwrap();

    // Bogus header + garbage
    fs::write(&csv_path, "Foo,Bar,Baz\n1,2,3\n").unwrap();

    reconcile_db_to_shift_logs(&logs, &db, None).unwrap();
    let again = reconcile_db_to_shift_logs(&logs, &db, None).unwrap();
    assert_eq!(again, 0, "second reconcile must be idempotent");

    let mut rdr = csv::Reader::from_path(&csv_path).unwrap();
    assert_eq!(
        rdr.headers().unwrap().iter().collect::<Vec<_>>(),
        vec![
            "Timestamp",
            "Crate_ID",
            "Shift",
            "Verdict",
            "Total_Packets",
            "Liters",
            "Value_Rs",
            "Breakdown"
        ]
    );
    let rows: Vec<_> = rdr.records().map(|r| r.unwrap()).collect();
    assert_eq!(
        rows.len(),
        2,
        "distinct timestamps with same human Crate_ID must both remain"
    );

    // Append another row with same Crate_ID at 10:10:00
    let dt3 = parse_timestamp("2026-12-15 10:10:00").unwrap();
    append_crate_to_shift_log(&logs, dt3, &rec).unwrap();
    let rdr2 = csv::Reader::from_path(&csv_path).unwrap();
    assert_eq!(rdr2.into_records().count(), 3);

    // Hierarchy must report error flags if a CSV cannot be read/parsed
    let bad_dir = logs
        .join("2026-12")
        .join("Week-51")
        .join("2026-12-14")
        .join("Morning_Shift");
    fs::create_dir_all(bad_dir.join("audit_log.csv")).unwrap();
    let (tree, _) = build_logs_hierarchy_with_stats(&logs, dt1);
    let tree_val = serde_json::to_value(&tree).unwrap();
    assert!(
        tree_val["degraded"] == true || tree_val["partial"] == true,
        "unreadable directory-as-csv must surface partial/degraded hierarchy: {tree_val}"
    );

    let _ = fs::remove_dir_all(&tmp);
}
