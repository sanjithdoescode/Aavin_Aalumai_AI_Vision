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

#[test]
fn semantic_contradictions_invalid_numbers_corrupt_breakdown_and_duplicates_are_repaired() {
    let tmp = scratch_dir("semantic_repair");
    let logs = tmp.join("logs");
    let db = ProductionDB::open(tmp.join("prod.db")).unwrap();
    let (cv, v) = ProductionDB::default_crate_and_variant_maps();
    let shift = db.get_or_create_active_shift(&cv, &v).unwrap();
    let booth = default_booth_state();

    let dt1 = parse_timestamp("2026-12-15 10:00:00").unwrap();
    let dt2 = parse_timestamp("2026-12-15 10:02:00").unwrap();
    let rec1 = make_rec("CR-SEM-1");
    let mut rec2 = make_rec("CR-SEM-2");
    rec2.breakdown.clear(); // DB breakdown_json = "{}"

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

    let csv_path = append_crate_to_shift_log(&logs, dt1, &rec1).unwrap();
    append_crate_to_shift_log(&logs, dt2, &rec2).unwrap();

    // Tamper semantic fields (Shift, Verdict, Packets, Liters, Value, Breakdown),
    // add a corrupt non-JSON breakdown on an empty-breakdown DB row,
    // add a duplicate row for CR-SEM-1, and add a structurally 8-col invalid-numeric CSV-only row.
    fs::write(
        &csv_path,
        "Timestamp,Crate_ID,Shift,Verdict,Total_Packets,Liters,Value_Rs,Breakdown\n\
2026-12-15 10:00:00,CR-SEM-1,Night Shift,DEFECT,999,999,999,\"{\"\"red_500\"\":99}\"\n\
2026-12-15 10:00:00,CR-SEM-1,Morning Shift,\"PASSED (12.0L / 24 Pkts)\",24,12,528,\"{\"\"blue_500\"\":24}\"\n\
2026-12-15 10:02:00,CR-SEM-2,Morning Shift,\"PASSED (12.0L / 24 Pkts)\",24,12,528,CORRUPT_BREAKDOWN\n\
2026-12-15 10:03:00,CR-BAD-NUM,Morning Shift,PASSED,not_a_num,-1.0,NaN,{}\n",
    )
    .unwrap();

    reconcile_db_to_shift_logs(&logs, &db, None).unwrap();
    let (hierarchy, _) = build_logs_hierarchy_with_stats(&logs, dt1);
    assert!(
        !hierarchy.degraded && !hierarchy.partial,
        "repaired CSV must not remain degraded: {:?}",
        hierarchy.errors
    );
    assert_eq!(hierarchy.months[0].metrics.crate_count, 2);
    assert_eq!(hierarchy.months[0].metrics.total_packets, 48);
    assert_eq!(hierarchy.months[0].metrics.total_liters, 24.0);
    assert_eq!(hierarchy.months[0].metrics.total_value_rs, 1056.0);

    let info = classify_shift(dt1);
    let recs = aavin_store::read_shift_folder_records(
        &logs,
        &info.month,
        &info.week,
        &info.day,
        &info.folder,
        Some(&db),
        50,
    )
    .unwrap();
    assert_eq!(recs.len(), 2);

    // Ensure raw CSV on disk actually repaired CR-SEM-2's CORRUPT_BREAKDOWN to "{}"
    let mut rdr = csv::Reader::from_path(&csv_path).unwrap();
    let raw_rows: Vec<_> = rdr.records().map(|r| r.unwrap()).collect();
    assert_eq!(raw_rows.len(), 2);
    assert_eq!(&raw_rows[0][2], "Morning Shift");
    assert_eq!(&raw_rows[0][3], "PASSED (12.0L / 24 Pkts)");
    assert_eq!(&raw_rows[0][4], "24");
    assert_eq!(&raw_rows[1][7], "{}");

    // Original tampered CSV must be quarantined as forensic evidence
    let backups: Vec<_> = fs::read_dir(csv_path.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt"))
        .collect();
    assert_eq!(backups.len(), 1);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn append_handles_external_edits_truncation_and_warm_scaling() {
    let tmp = scratch_dir("append_resilience");
    let dt = parse_timestamp("2026-12-15 10:00:00").unwrap();
    let logs = tmp.join("logs");
    let rec = make_rec("CR-INIT");
    let path = append_crate_to_shift_log(&logs, dt, &rec).unwrap();

    // 1. External valid append (changes size/mtime) triggers validation once and survives
    {
        use std::io::Write;
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(
            f,
            "2026-12-15 10:01:00,CR-EXT-OK,Morning Shift,\"PASSED (12.0L / 24 Pkts)\",24,12,528,\"{{\"\"blue_500\"\":24}}\""
        )
        .unwrap();
        f.flush().unwrap();
    }
    let rec2 = make_rec("CR-WARM-2");
    append_crate_to_shift_log(&logs, dt, &rec2).unwrap();
    let rdr = csv::Reader::from_path(&path).unwrap();
    assert_eq!(rdr.into_records().count(), 3);

    // 2. External truncation without trailing newline triggers quarantine & atomic repair
    let raw = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{raw}2026-12-15 10:02:00,CR-TRUNC")).unwrap();
    let rec3 = make_rec("CR-AFTER-TRUNC");
    append_crate_to_shift_log(&logs, dt, &rec3).unwrap();
    let repaired = fs::read_to_string(&path).unwrap();
    assert!(repaired.ends_with('\n'));
    assert!(!repaired.contains("CR-TRUNC"));
    assert!(repaired.contains("CR-AFTER-TRUNC"));
    let backups: Vec<_> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt"))
        .collect();
    assert_eq!(backups.len(), 1);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn batched_shift_append_keeps_night_rows_ordered_and_metadata_aligned() {
    let logs = scratch_dir("batch_boundary");
    let night = parse_timestamp("2026-12-15 23:59:00").unwrap();
    let midnight = parse_timestamp("2026-12-16 00:01:00").unwrap();
    let morning = parse_timestamp("2026-12-16 10:00:00").unwrap();
    let night_path = append_crate_to_shift_log(&logs, night, &make_rec("prior")).unwrap();
    let mut corrected = make_rec("corrected");
    corrected.raw_optical_packets = 23;
    corrected.is_compensated = true;
    aavin_store::append_crates_to_shift_logs(
        &logs,
        [
            (night, &make_rec("first")),
            (midnight, &corrected),
            (morning, &make_rec("next")),
        ],
    )
    .unwrap();

    let ids = |path: &std::path::Path| {
        csv::Reader::from_path(path)
            .unwrap()
            .into_records()
            .map(|row| row.unwrap()[1].to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&night_path), ["prior", "first", "corrected"]);
    let morning_path = logs
        .join(aavin_store::shift_rel_dir(&classify_shift(morning)))
        .join("audit_log.csv");
    assert_eq!(ids(&morning_path), ["next"]);
    let index =
        rusqlite::Connection::open(night_path.with_file_name("audit_counts_v1.db")).unwrap();
    let values: (i64, bool) = index
        .query_row(
            "SELECT optical, compensated FROM counts_v1 WHERE cid = 'corrected'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(values, (23, true));
    drop(index);
    fs::remove_dir_all(logs).unwrap();
}
