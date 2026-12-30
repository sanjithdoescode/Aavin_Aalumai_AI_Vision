use aavin_core::*;
use aavin_store::*;
use std::{collections::BTreeMap, fs};
#[test]
fn repair_preserves_history_and_restores_canonical_counts() {
    let tmp = std::env::temp_dir().join(format!(
        "aavin_csv_repair_{}_{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    fs::create_dir(&tmp).unwrap();
    let db = ProductionDB::open(tmp.join("test.db")).unwrap();
    let (c, v) = ProductionDB::default_crate_and_variant_maps();
    let sid = db.get_or_create_active_shift(&c, &v).unwrap().shift_id;
    let mut rec = CrateRecord {
        crate_id: "c1".into(),
        timestamp: "10:15:00".into(),
        dominant_name: "Aavin Delite 200ml".into(),
        dominant_id: "blue_200".into(),
        raw_optical_packets: 3,
        verified_packets: 60,
        total_packets: 60,
        is_compensated: true,
        overlap_note: "Layer Stack".into(),
        expected_packets: 60,
        total_liters: 12.,
        total_value_rs: 600.,
        verdict: "PASSED".into(),
        verdict_level: "pass".into(),
        breakdown: BTreeMap::from([("blue_200".into(), 3)]),
        snapshot_url: String::new(),
        thumbnail_url: String::new(),
        db_row_id: None,
        id_ambiguous: None,
    };
    let totals = ShiftTotalsUpdate {
        total_crates: 1,
        passed_crates: 1,
        defect_crates: 0,
        total_packets: 60,
        total_liters: 12.,
        total_value_rs: 600.,
        crate_variant_counts: c,
        variant_counts: v,
    };
    let dt = parse_timestamp("2026-11-29 10:15:00").unwrap();
    let si = classify_shift(dt);
    db.persist_inspection_at(
        sid,
        &rec,
        &totals,
        &default_booth_state(),
        None,
        dt.and_local_timezone(chrono::Local).unwrap(),
    )
    .unwrap();
    let f = append_crate_to_shift_log(&tmp, dt, &rec).unwrap();
    let get = || fs::read_to_string(&f).unwrap();
    let original = get();
    let row = original.lines().nth(1).unwrap();
    let read = |db| {
        read_shift_folder_records(&tmp, &si.month, &si.week, &si.day, &si.folder, db, 500).unwrap()
    };
    assert_eq!(read(None)[0].raw_optical_packets, 3);
    assert!(read(None)[0].is_compensated);
    fs::remove_file(f.with_file_name("audit_counts_v1.db")).unwrap();
    let r = read(None);
    assert_eq!(r[0].raw_optical_packets, -1);
    assert_eq!(r[0].expected_packets, 60);
    fs::write(&f, format!("{original}{row}\n")).unwrap();
    let repair = || reconcile_db_to_shift_logs(&tmp, &db, None).unwrap();
    repair();
    assert_eq!(read(Some(&db)).len(), 1);
    assert_eq!(read(None)[0].raw_optical_packets, 3);
    assert!(read(None)[0].db_row_id.is_some());
    fs::write(&f, original.replace(",60,", ",6,")).unwrap();
    repair();
    assert_eq!(read(None)[0].verified_packets, 60);
    fs::write(&f, original.replace("Timestamp", "Damaged")).unwrap();
    rec.crate_id = "c2".into();
    append_crate_to_shift_log(&tmp, dt, &rec).unwrap();
    assert!(get().contains("c1") && get().contains("c2"));
    drop(db);
    fs::remove_dir_all(&tmp).unwrap();
}

#[test]
fn reconcile_ignores_legacy_same_second_duplicate_id() {
    let tmp = std::env::temp_dir().join(format!(
        "aavin_csv_dup_sec_{}_{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    fs::create_dir(&tmp).unwrap();
    let db_path = tmp.join("test.db");
    let db = ProductionDB::open(&db_path).unwrap();
    let (c, v) = ProductionDB::default_crate_and_variant_maps();
    let sid = db.get_or_create_active_shift(&c, &v).unwrap().shift_id;
    let rec = CrateRecord {
        crate_id: "CR-DUP-SEC".into(),
        timestamp: "10:15:00".into(),
        dominant_name: "Aavin Delite 200ml".into(),
        dominant_id: "blue_200".into(),
        raw_optical_packets: 3,
        verified_packets: 60,
        total_packets: 60,
        is_compensated: true,
        overlap_note: "Layer Stack".into(),
        expected_packets: 60,
        total_liters: 12.,
        total_value_rs: 600.,
        verdict: "PASSED".into(),
        verdict_level: "pass".into(),
        breakdown: BTreeMap::from([("blue_200".into(), 3)]),
        snapshot_url: String::new(),
        thumbnail_url: String::new(),
        db_row_id: None,
        id_ambiguous: None,
    };
    let totals = ShiftTotalsUpdate {
        total_crates: 1,
        passed_crates: 1,
        defect_crates: 0,
        total_packets: 60,
        total_liters: 12.,
        total_value_rs: 600.,
        crate_variant_counts: c,
        variant_counts: v,
    };
    let dt = parse_timestamp("2026-11-29 10:15:00").unwrap();
    let local_dt = dt.and_local_timezone(chrono::Local).unwrap();
    db.persist_inspection_at(sid, &rec, &totals, &default_booth_state(), None, local_dt)
        .unwrap();
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute("DROP TRIGGER IF EXISTS trg_crates_unique_new_id", [])
            .unwrap();
    }
    let mut rec2 = rec.clone();
    rec2.raw_optical_packets = 4;
    db.persist_inspection_at(sid, &rec2, &totals, &default_booth_state(), None, local_dt)
        .unwrap();

    let added = reconcile_db_to_shift_logs(&tmp, &db, None).unwrap();
    assert_eq!(added, 1);
    let si = classify_shift(dt);
    let rows = read_shift_folder_records(&tmp, &si.month, &si.week, &si.day, &si.folder, None, 500)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].raw_optical_packets, 3);
    drop(db);
    fs::remove_dir_all(&tmp).unwrap();
}
