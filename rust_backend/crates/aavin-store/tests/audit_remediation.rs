use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use aavin_core::{CrateRecord, ShiftTotalsUpdate, default_booth_state};
use aavin_store::{
    DataDirLock, InspectionOutbox, PendingInspection, ProductionDB, append_crate_to_shift_log,
    build_logs_hierarchy, parse_timestamp, read_shift_folder_records, reconcile_db_to_shift_logs,
};
use chrono::Local;

fn scratch_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("aavin_store_audit_{label}_{nanos}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_record(id: &str, verdict: &str, level: &str, pkts: i64) -> CrateRecord {
    CrateRecord {
        crate_id: id.to_string(),
        timestamp: "10:15:00".to_string(),
        dominant_name: if pkts == 0 {
            "Empty Crate".to_string()
        } else {
            "Aavin Delite 500ml".to_string()
        },
        dominant_id: if pkts == 0 {
            "empty_crate".to_string()
        } else {
            "blue_500".to_string()
        },
        raw_optical_packets: pkts,
        verified_packets: pkts,
        total_packets: pkts,
        is_compensated: false,
        overlap_note: String::new(),
        expected_packets: 24,
        total_liters: (pkts as f64) * 0.5,
        total_value_rs: (pkts as f64) * 22.0,
        verdict: verdict.to_string(),
        verdict_level: level.to_string(),
        breakdown: if pkts == 0 {
            BTreeMap::new()
        } else {
            BTreeMap::from([("blue_500".to_string(), pkts)])
        },
        snapshot_url: format!("/snapshots/crate_{id}.jpg"),
        thumbnail_url: format!("/snapshots/thumb_{id}.jpg"),
        db_row_id: None,
        id_ambiguous: None,
    }
}

#[test]
fn h10_empty_crate_warnings_count_as_defects_in_csv_summary_and_preserve_zero_packets() {
    let dir = scratch_dir("h10");
    let dt = parse_timestamp("2026-11-29T10:15:00").unwrap();
    let empty_rec = sample_record(
        "CR-H10-EMPTY",
        "EMPTY CRATE DETECTED (0 Packets)",
        "warn",
        0,
    );
    let pass_rec = sample_record("CR-H10-PASS", "PASSED (12.0L / 24 Pkts)", "pass", 24);
    let under_rec = sample_record(
        "CR-H10-UNDER",
        "UNDERFILLED (-4 missing pkts)",
        "defect",
        20,
    );
    let over_rec = sample_record("CR-H10-OVER", "OVERFILLED (+2 extra pkts)", "defect", 26);
    let mixed_rec = sample_record("CR-H10-MIX", "MIXED SKU WARNING", "warn", 24);
    let unknown_rec = sample_record("CR-H10-UNK", "CUSTOM UNMAPPED TEXT", "normal", 10);

    for rec in [
        &empty_rec,
        &pass_rec,
        &under_rec,
        &over_rec,
        &mixed_rec,
        &unknown_rec,
    ] {
        append_crate_to_shift_log(&dir, dt, rec).unwrap();
    }

    let hier = build_logs_hierarchy(&dir, dt);
    assert_eq!(hier.months.len(), 1);
    let m = &hier.months[0].metrics;
    assert_eq!(m.crate_count, 6);
    assert_eq!(m.passed_count, 1);
    // empty + under + over + mixed = 4 defects
    assert_eq!(m.defect_count, 4);
    assert_eq!(m.unrecognized_count, 1);
    assert_eq!(m.total_packets, 104);

    let shift_node = &hier.months[0].weeks[0].days[0].shifts[0];
    let recs = read_shift_folder_records(
        &dir,
        &hier.months[0].id,
        &hier.months[0].weeks[0].id,
        &hier.months[0].weeks[0].days[0].id,
        &shift_node.id,
        None,
        50,
    )
    .unwrap();
    let empty_row = recs.iter().find(|r| r.crate_id == "CR-H10-EMPTY").unwrap();
    assert_eq!(empty_row.verdict_level, "warn");
    assert_eq!(empty_row.total_packets, 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn h11_malformed_json_quarantines_unblocking_tail_without_deleting_bytes() {
    let dir = scratch_dir("h11");
    let outbox = InspectionOutbox::open(&dir).unwrap();
    let ok_rec = sample_record("CR-H11-OK-2", "PASSED (12.0L / 24 Pkts)", "pass", 24);
    outbox
        .push(&PendingInspection {
            shift_id: 1,
            observed: Local::now(),
            record: ok_rec.clone(),
            frame: None,
        })
        .unwrap();

    // Inject malformed head BEFORE CR-H11-OK-2 directly in SQLite pending table
    {
        let conn = rusqlite::Connection::open(dir.join("pending_inspections.db")).unwrap();
        conn.execute(
            "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr)
             VALUES (0, 'CR-H11-BAD-1', 1, ?, '{not valid json', 0, 0, NULL)",
            [Local::now().to_rfc3339()],
        )
        .unwrap();
    }

    let reopened = InspectionOutbox::open(&dir).unwrap();
    let next = reopened
        .next_valid_or_quarantine()
        .unwrap()
        .expect("should yield valid tail");
    assert_eq!(next.record.crate_id, "CR-H11-OK-2");
    let quarantined = reopened.list_quarantined().unwrap();
    assert_eq!(quarantined.len(), 1);
    assert_eq!(quarantined[0].crate_id, "CR-H11-BAD-1");
    assert_eq!(quarantined[0].raw_record, "{not valid json");
    assert!(quarantined[0].resolved_at.is_none());

    // Acknowledge CR-H11-OK-2 and verify quarantined record remains preserved until reconciled
    reopened.acknowledge("CR-H11-OK-2").unwrap();
    assert_eq!(reopened.depth(), 0);
    assert_eq!(reopened.quarantined_count(), 1);

    // Repair and replay CR-H11-BAD-1
    let repaired_json = serde_json::to_string(&sample_record(
        "CR-H11-BAD-1",
        "PASSED (12.0L / 24 Pkts)",
        "pass",
        24,
    ))
    .unwrap();
    reopened
        .replay_quarantined("CR-H11-BAD-1", &repaired_json)
        .unwrap();
    assert_eq!(reopened.depth(), 1);
    assert_eq!(reopened.quarantined_count(), 0);
    let replayed = reopened.next_valid_or_quarantine().unwrap().unwrap();
    assert_eq!(replayed.record.crate_id, "CR-H11-BAD-1");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn m7_db_to_shift_csv_reconciles_missing_rows_idempotently() {
    let dir = scratch_dir("m7");
    let db = ProductionDB::open(dir.join("prod.db")).unwrap();
    let logs = dir.join("logs");
    let (def_cv, def_v) = ProductionDB::default_crate_and_variant_maps();
    let shift = db.get_or_create_active_shift(&def_cv, &def_v).unwrap();

    let r1 = sample_record("CR-M7-1", "PASSED (12.0L / 24 Pkts)", "pass", 24);
    let r2 = sample_record("CR-M7-2", "UNDERFILLED (-2 missing pkts)", "defect", 22);
    let booth = default_booth_state();
    let mut totals = ShiftTotalsUpdate {
        total_crates: 1,
        passed_crates: 1,
        defect_crates: 0,
        total_packets: 24,
        total_liters: 12.0,
        total_value_rs: 528.0,
        crate_variant_counts: def_cv.clone(),
        variant_counts: def_v.clone(),
    };
    let dt1 = Local::now();
    db.persist_inspection_at(shift.shift_id, &r1, &totals, &booth, None, dt1)
        .unwrap();
    append_crate_to_shift_log(&logs, dt1.naive_local(), &r1).unwrap();

    totals.total_crates = 2;
    totals.defect_crates = 1;
    totals.total_packets = 46;
    // DB commits r2, but CSV append fails/skipped
    db.persist_inspection_at(shift.shift_id, &r2, &totals, &booth, None, dt1)
        .unwrap();

    let repaired = reconcile_db_to_shift_logs(&logs, &db, Some(shift.shift_id)).unwrap();
    assert_eq!(repaired, 1);
    let hier = build_logs_hierarchy(&logs, dt1.naive_local());
    assert_eq!(hier.months[0].metrics.crate_count, 2);

    // Calling again is a strict no-op (no duplicate rows)
    let repaired_again = reconcile_db_to_shift_logs(&logs, &db, Some(shift.shift_id)).unwrap();
    assert_eq!(repaired_again, 0);
    let hier2 = build_logs_hierarchy(&logs, dt1.naive_local());
    assert_eq!(hier2.months[0].metrics.crate_count, 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn l1_historical_duplicate_ids_disambiguated_by_row_id_and_flagged() {
    let dir = scratch_dir("l1");
    let db_path = dir.join("l1.db");
    let db = ProductionDB::open(&db_path).unwrap();
    let (def_cv, def_v) = ProductionDB::default_crate_and_variant_maps();
    let shift = db.get_or_create_active_shift(&def_cv, &def_v).unwrap();

    // Simulate legacy pre-trigger duplicate rows sharing one crate_id
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute("DROP TRIGGER IF EXISTS trg_crates_unique_new_id", [])
            .unwrap();
        for (idx, pkts) in [(1, 12i64), (2, 24i64)] {
            conn.execute(
                "INSERT INTO crates (shift_id, crate_id, created_at, timestamp_str, dominant_id, dominant_name,
                 raw_optical_packets, verified_packets, expected_packets, total_liters, total_value_rs,
                 is_compensated, overlap_note, verdict, verdict_level, breakdown_json, snapshot_url, thumbnail_url)
                 VALUES (?, 'CR-LEGACY-DUP', ?, '10:00:00', 'blue_500', 'Aavin Delite 500ml',
                         ?, ?, 24, 12.0, 528.0, 0, '', 'PASSED', 'pass', '{}', '/snapshots/shared.jpg', '/snapshots/shared_t.jpg')",
                rusqlite::params![shift.shift_id, format!("2026-10-0{idx}T10:00:00"), pkts, pkts],
            )
            .unwrap();
        }
    }
    // Re-opening restores trigger without deleting legacy rows
    let db2 = ProductionDB::open(&db_path).unwrap();
    assert_eq!(db2.count_all_crates().unwrap(), 2);
    let grouped = db2
        .get_crates_by_ids_grouped(&["CR-LEGACY-DUP".to_string()])
        .unwrap();
    let cands = &grouped["CR-LEGACY-DUP"];
    assert_eq!(cands.len(), 2);
    assert_ne!(cands[0].db_id, cands[1].db_id);
    assert!(cands.iter().all(|c| c.record.id_ambiguous == Some(true)));

    // New duplicate insert MUST still be rejected by trigger
    let dup = sample_record("CR-LEGACY-DUP", "PASSED", "pass", 24);
    let totals = ShiftTotalsUpdate {
        total_crates: 1,
        passed_crates: 1,
        defect_crates: 0,
        total_packets: 24,
        total_liters: 12.0,
        total_value_rs: 528.0,
        crate_variant_counts: def_cv,
        variant_counts: def_v,
    };
    assert!(
        db2.persist_inspection(shift.shift_id, &dup, &totals, &default_booth_state(), None)
            .is_err()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn h9_data_dir_lock_prevents_dual_owners_across_alias_and_releases_on_drop() {
    let dir = scratch_dir("h9_main");
    let dir2 = scratch_dir("h9_other");
    let alias = dir.parent().unwrap().join("h9_alias_link");
    let _ = std::fs::remove_file(&alias);
    std::os::unix::fs::symlink(&dir, &alias).unwrap();

    let lock1 = DataDirLock::acquire(&dir).expect("first owner acquires lock");
    assert!(
        DataDirLock::acquire(&alias).is_err(),
        "second owner on symlink alias must fail before writes"
    );
    let _lock2 = DataDirLock::acquire(&dir2).expect("independent dir succeeds");
    drop(lock1);
    let _lock3 = DataDirLock::acquire(&dir).expect("ownership transfers cleanly after drop");

    let _ = std::fs::remove_file(&alias);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn l2_bounded_tail_csv_read_on_large_log_file() {
    let dir = scratch_dir("l2_tail");
    let dt = parse_timestamp("2026-11-29T10:15:00").unwrap();
    for i in 1..=2500 {
        let rec = sample_record(
            &format!("CR-L2-{i:04}"),
            "PASSED (12.0L / 24 Pkts)",
            "pass",
            24,
        );
        append_crate_to_shift_log(&dir, dt, &rec).unwrap();
    }
    let recs = read_shift_folder_records(
        &dir,
        "2026-11",
        "Week-48",
        "2026-11-29",
        "Morning_Shift",
        None,
        20,
    )
    .unwrap();
    assert_eq!(recs.len(), 20);
    assert_eq!(recs[0].crate_id, "CR-L2-2500");
    assert_eq!(recs[19].crate_id, "CR-L2-2481");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bug18_wrong_types_orphan_thumb_truncated_jpeg_zero_size_quarantine_and_good_tail_drains() {
    let dir = scratch_dir("bug18_outbox");
    {
        let outbox = InspectionOutbox::open(&dir).unwrap();
        let good_tail = sample_record("CR-BUG18-TAIL", "PASSED (12.0L / 24 Pkts)", "pass", 24);
        outbox
            .push(&PendingInspection {
                shift_id: 1,
                observed: Local::now(),
                record: good_tail,
                frame: None,
            })
            .unwrap();
    }

    let now = Local::now().to_rfc3339();
    let valid_rec_json = |cid: &str| {
        serde_json::to_string(&sample_record(cid, "PASSED (12.0L / 24 Pkts)", "pass", 24)).unwrap()
    };
    {
        let conn = rusqlite::Connection::open(dir.join("pending_inspections.db")).unwrap();
        // 1. Wrong SQLite storage type in width ('bad' TEXT) WITH JPEG present (exercises raw fallback capture!)
        conn.execute(
            "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
             VALUES (0, 'CR-BUG18-TYPE', 1, ?, ?, 'not_an_int', 90, NULL, ?, ?)",
            rusqlite::params![
                &now,
                valid_rec_json("CR-BUG18-TYPE"),
                vec![0xFFu8, 0xD8, 0xFF, 0xD9],
                vec![0xFFu8, 0xD8, 0xFF, 0xD9]
            ],
        )
        .unwrap();
        // 2. Orphan thumbnail without snap_jpeg
        conn.execute(
            "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
             VALUES (-1, 'CR-BUG18-ORPHAN', 1, ?, ?, 160, 90, NULL, NULL, ?)",
            rusqlite::params![
                &now,
                valid_rec_json("CR-BUG18-ORPHAN"),
                vec![0xFFu8, 0xD8, 0xFF, 0xD9]
            ],
        )
        .unwrap();
        // 3. Truncated JPEG (missing EOI FF D9)
        conn.execute(
            "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
             VALUES (-2, 'CR-BUG18-TRUNC', 1, ?, ?, 160, 90, NULL, ?, ?)",
            rusqlite::params![
                &now,
                valid_rec_json("CR-BUG18-TRUNC"),
                vec![0xFFu8, 0xD8, 0xFF, 0xE0, 0x00, 0x10],
                vec![0xFFu8, 0xD8, 0xFF, 0xD9]
            ],
        )
        .unwrap();
        // 4. Zero dimensions with JPEG bytes present
        conn.execute(
            "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
             VALUES (-3, 'CR-BUG18-ZERO', 1, ?, ?, 0, 0, NULL, ?, ?)",
            rusqlite::params![
                &now,
                valid_rec_json("CR-BUG18-ZERO"),
                vec![0xFFu8, 0xD8, 0xFF, 0xD9],
                vec![0xFFu8, 0xD8, 0xFF, 0xD9]
            ],
        )
        .unwrap();
        // 5. Mutually exclusive bgr AND snap_jpeg both populated
        conn.execute(
            "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
             VALUES (-4, 'CR-BUG18-BOTH', 1, ?, ?, 2, 2, ?, ?, ?)",
            rusqlite::params![
                &now,
                valid_rec_json("CR-BUG18-BOTH"),
                vec![1u8; 12],
                vec![0xFFu8, 0xD8, 0xFF, 0xD9],
                vec![0xFFu8, 0xD8, 0xFF, 0xD9]
            ],
        )
        .unwrap();
    }

    let reopened = InspectionOutbox::open(&dir).unwrap();
    let valid = reopened.next_valid_entries_or_quarantine(4).unwrap();
    assert_eq!(
        valid.len(),
        1,
        "valid tail row must drain despite 5 corrupt rows ahead"
    );
    assert_eq!(valid[0].record.crate_id, "CR-BUG18-TAIL");
    assert_eq!(reopened.quarantined_count(), 5);
    reopened.acknowledge("CR-BUG18-TAIL").unwrap();
    assert_eq!(reopened.depth(), 0);
    // Second read does not re-quarantine or resurrect
    assert!(
        reopened
            .next_valid_entries_or_quarantine(4)
            .unwrap()
            .is_empty()
    );
    assert_eq!(reopened.quarantined_count(), 5);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bug18_snapshot_batch_fault_injection_and_pair_eviction() {
    use aavin_store::{
        AsyncSnapshotWriter, SnapshotBatchItem, SnapshotPayload, SnapshotPublishFault,
        write_snapshot_batch_for_test,
    };
    use std::sync::atomic::AtomicUsize;

    let dir = scratch_dir("bug18_snaps");

    // Pre-existing committed pair must NEVER be deleted if a subsequent write retry fails
    let prior_snap = dir.join("crate_CR-PRIOR-01.jpg");
    let prior_thumb = dir.join("thumb_CR-PRIOR-01.jpg");
    std::fs::write(&prior_snap, vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    std::fs::write(&prior_thumb, vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();

    // Abandoned .partial left behind by an earlier crash is cleaned up on writer start
    let stale_partial = dir.join("crate_CR-CRASH-99.jpg.partial");
    std::fs::write(&stale_partial, b"leftover").unwrap();

    let new_item = |id: &str| SnapshotBatchItem {
        snap_path: dir.join(format!("crate_{id}.jpg")),
        thumb_path: dir.join(format!("thumb_{id}.jpg")),
        payload: SnapshotPayload::Precompressed {
            snap_jpeg: vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 0xFF, 0xD9],
            thumb_jpeg: vec![0xFF, 0xD8, 0xFF, 0xE0, 2, 0xFF, 0xD9],
        },
    };

    let syncs = AtomicUsize::new(0);
    for fault in [
        SnapshotPublishFault::FailBeforeSecondWrite,
        SnapshotPublishFault::FailBeforeFirstRename,
        SnapshotPublishFault::FailBeforeSecondRename,
    ] {
        // Prior pair must survive even when re-written under fault
        assert!(
            write_snapshot_batch_for_test(&[new_item("CR-PRIOR-01")], &syncs, Some(fault)).is_err()
        );
        assert!(prior_snap.is_file());
        assert!(prior_thumb.is_file());

        // Brand-new pair must not leave orphan crate_ or .partial behind on failure
        assert!(
            write_snapshot_batch_for_test(&[new_item("CR-FAIL-02")], &syncs, Some(fault)).is_err()
        );
        assert!(!dir.join("crate_CR-FAIL-02.jpg").exists());
        assert!(!dir.join("thumb_CR-FAIL-02.jpg").exists());
        assert!(!dir.join("crate_CR-FAIL-02.jpg.partial").exists());
        assert!(!dir.join("thumb_CR-FAIL-02.jpg.partial").exists());
    }

    // Fail before dir sync: complete pair is already atomically published for retry
    assert!(
        write_snapshot_batch_for_test(
            &[new_item("CR-SYNC-03")],
            &syncs,
            Some(SnapshotPublishFault::FailBeforeDirSync)
        )
        .is_err()
    );
    assert!(dir.join("crate_CR-SYNC-03.jpg").is_file());
    assert!(dir.join("thumb_CR-SYNC-03.jpg").is_file());

    // Starting writer cleans up stale .partial and evicts by pair under tight quota
    let writer = AsyncSnapshotWriter::start(&dir, 7, 15 * 1024).unwrap();
    assert!(
        !stale_partial.exists(),
        "startup must clean abandoned .partial files"
    );

    for i in 0..4 {
        writer
            .write_precompressed(
                dir.join(format!("crate_CR-CAP-{i:02}.jpg")),
                dir.join(format!("thumb_CR-CAP-{i:02}.jpg")),
                vec![0x33u8; 4 * 1024],
                vec![0x44u8; 2 * 1024],
            )
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        let total_bytes: u64 = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("jpg"))
            .filter_map(|e| e.metadata().ok().map(|m| m.len()))
            .sum();
        if total_bytes <= (15 * 1024 * 85) / 100 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Verify zero half-pairs exist in dir (crate_X exists iff thumb_X exists)
    for entry in std::fs::read_dir(&dir).unwrap().flatten() {
        let p = entry.path();
        let name = p.file_name().unwrap().to_string_lossy();
        if let Some(stem) = name.strip_prefix("crate_") {
            assert!(
                dir.join(format!("thumb_{stem}")).exists(),
                "orphan crate without thumb: {name}"
            );
        } else if let Some(stem) = name.strip_prefix("thumb_") {
            assert!(
                dir.join(format!("crate_{stem}")).exists(),
                "orphan thumb without crate: {name}"
            );
        }
    }

    drop(writer);
    let _ = std::fs::remove_dir_all(&dir);
}
