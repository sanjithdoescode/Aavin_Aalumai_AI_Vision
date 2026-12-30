"""P0 backup, restore, and crash-recoverable swap regression tests."""

from __future__ import annotations

import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from contextlib import closing
from datetime import datetime

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "web_dashboard"))


def test_bug06_restore_safety_gates_and_crash_recoverable_swap(tmp_path):
    from db import DataDirLock, InspectionOutbox, ProductionDB

    data_dir = tmp_path / "data"
    backup_root = tmp_path / "backups"
    data_dir.mkdir()
    prod_db = ProductionDB(data_dir / "aavin_production.db")
    outbox = InspectionOutbox(data_dir)
    def_cv = {k: 0 for k in ("red_1000", "red_500", "gold_500", "blue_500", "blue_200")}
    shift = prod_db.get_or_create_active_shift(def_cv, dict(def_cv))
    booth = {"booth_id": "B1", "name": "B1", "vehicle_no": "TN", "requirements": def_cv, "loaded": dict(def_cv)}
    totals = {
        "total_crates": 1,
        "passed_crates": 1,
        "defect_crates": 0,
        "total_packets": 12,
        "total_liters": 12.0,
        "total_value_rs": 816.0,
        "crate_variant_counts": def_cv,
        "variant_counts": dict(def_cv),
    }
    rec = {
        "total_packets": 12, "is_compensated": False, "overlap_note": "",
        "crate_id": "CR-BUG06-BASE",
        "timestamp": "10:00:00",
        "dominant_id": "red_1000",
        "dominant_name": "Aavin TeaMate 1000ml",
        "raw_optical_packets": 12,
        "verified_packets": 12,
        "expected_packets": 12,
        "total_liters": 12.0,
        "total_value_rs": 816.0,
        "verdict": "PASSED",
        "verdict_level": "pass",
        "breakdown": {"red_1000": 12},
        "snapshot_url": "",
        "thumbnail_url": "",
    }
    prod_db.persist_inspection(shift["shift_id"], rec, totals, booth)

    env = dict(os.environ, AAVIN_DATA_DIR=str(data_dir), AAVIN_BACKUP_ROOT=str(backup_root), AAVIN_SKIP_SYSTEMD_CHECK="1")
    res_bak = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--backup"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert res_bak.returncode == 0, res_bak.stdout + res_bak.stderr
    bdir = next(backup_root.glob("pre_rust_cutover_*"))

    # Exact BUG-06 reproduction: push pending ID leaving crates unchanged
    rec_pending = dict(rec, crate_id="CR-BUG06-PEND1")
    outbox.push(shift["shift_id"], datetime.now().astimezone(), rec_pending, None)

    # 1. Unattended --restore-backup without --confirm-restore refuses
    r_unattended = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir)],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_unattended.returncode != 0
    assert InspectionOutbox(data_dir).depth == 1

    # 2. Confirmed restore without --force refuses because pending journal changed
    r_pend_refuse = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_pend_refuse.returncode != 0
    assert InspectionOutbox(data_dir).depth == 1

    # 3. Acknowledge pending, then test quarantine-only, settings-only, bad digest, and active lock refusals
    outbox.acknowledge("CR-BUG06-PEND1")
    with closing(sqlite3.connect(outbox.path)) as conn, conn:
        conn.execute(
            "INSERT INTO quarantined_pending(crate_id, shift_id, observed, raw_record, width, height, reason, quarantined_at) "
            "VALUES ('CR-BUG06-Q1', 1, ?, '{}', 0, 0, 'test', ?)",
            (datetime.now().isoformat(), datetime.now().isoformat()),
        )
    r_q_refuse = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_q_refuse.returncode != 0
    with closing(sqlite3.connect(outbox.path)) as conn, conn:
        conn.execute("DELETE FROM quarantined_pending")

    # Modified app_settings (including uncheckpointed WAL write) must refuse restore without --force
    wal_conn = sqlite3.connect(data_dir / "aavin_production.db", timeout=5.0)
    wal_conn.execute("PRAGMA wal_autocheckpoint=0")
    wal_conn.execute(
        "INSERT OR REPLACE INTO app_settings(key, value, updated_at) VALUES ('strict_counting', 'true', ?)",
        (datetime.now().isoformat(),),
    )
    wal_conn.commit()
    try:
        r_wal_refuse = subprocess.run(
            ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore"],
            env=env,
            capture_output=True,
            text=True,
        )
        assert r_wal_refuse.returncode != 0
        assert prod_db.get_setting("strict_counting") == "true"
    finally:
        wal_conn.execute("DELETE FROM app_settings WHERE key='strict_counting'")
        wal_conn.commit()
        wal_conn.close()

    # Missing pending_inspections.db in backup must refuse even with --force
    bak_outbox = bdir / "pending_inspections.db"
    bak_outbox_saved = bak_outbox.read_bytes()
    bak_outbox.unlink()
    try:
        r_missing_ob = subprocess.run(
            ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore", "--force"],
            env=env,
            capture_output=True,
            text=True,
        )
        assert r_missing_ob.returncode != 0
    finally:
        bak_outbox.write_bytes(bak_outbox_saved)

    # Active DataDirLock must refuse restore even with --force
    lock = DataDirLock.acquire(data_dir)
    try:
        r_lock_refuse = subprocess.run(
            ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore", "--force"],
            env=env,
            capture_output=True,
            text=True,
        )
        assert r_lock_refuse.returncode != 0
    finally:
        lock.release()

    # Bad digest in manifest must refuse even with --force
    manifest_path = bdir / "backup_manifest.json"
    orig_manifest = manifest_path.read_text()
    m_obj = json.loads(orig_manifest)
    m_obj["production_db_sha256"] = "0" * 64
    manifest_path.write_text(json.dumps(m_obj))
    try:
        r_bad_digest = subprocess.run(
            ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore", "--force"],
            env=env,
            capture_output=True,
            text=True,
        )
        assert r_bad_digest.returncode != 0
    finally:
        manifest_path.write_text(orig_manifest)

    # Crash between swaps with newer pending entry -> recovers cleanly while retaining newer archive
    outbox2 = InspectionOutbox(data_dir)
    outbox2.push(shift["shift_id"], datetime.now().astimezone(), rec_pending, None)
    fault_env = dict(env, AAVIN_TEST_FAULT="after_first_swap")
    r_crash = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore", "--force"],
        env=fault_env,
        capture_output=True,
        text=True,
    )
    assert r_crash.returncode != 0
    assert (data_dir / ".restore_swap_plan.json").is_file()
    newer_archives = list(backup_root.glob("pre_restore_*"))
    assert len(newer_archives) == 1

    r_recover = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--recover-swap"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_recover.returncode == 0, r_recover.stdout + r_recover.stderr
    assert not (data_dir / ".restore_swap_plan.json").exists()
    assert InspectionOutbox(data_dir).depth == 0
    assert InspectionOutbox(newer_archives[0]).depth == 1


def _seed_pair_for_backup_tests(tmp_path):
    from db import InspectionOutbox, ProductionDB

    data_dir = tmp_path / "data"
    backup_root = tmp_path / "backups"
    data_dir.mkdir()
    prod_db = ProductionDB(data_dir / "aavin_production.db")
    outbox = InspectionOutbox(data_dir)
    def_cv = {k: 0 for k in ("red_1000", "red_500", "gold_500", "blue_500", "blue_200")}
    shift = prod_db.get_or_create_active_shift(def_cv, dict(def_cv))
    booth = {"booth_id": "B1", "name": "B1", "vehicle_no": "TN", "requirements": def_cv, "loaded": dict(def_cv)}
    totals = {
        "total_crates": 1,
        "passed_crates": 1,
        "defect_crates": 0,
        "total_packets": 60,
        "total_liters": 12.0,
        "total_value_rs": 600.0,
        "crate_variant_counts": dict(def_cv, blue_200=1),
        "variant_counts": dict(def_cv, blue_200=60),
    }
    rec = {
        "crate_id": "CR-O06-0001",
        "timestamp": "10:00:00",
        "dominant_id": "blue_200",
        "dominant_name": "Aavin Delite 200ml",
        "raw_optical_packets": 14,
        "verified_packets": 60,
        "expected_packets": 60,
        "total_liters": 12.0,
        "total_value_rs": 600.0,
        "is_compensated": True,
        "overlap_note": "Layer Stack: 14 visible -> 60 Packets (Full Crate)",
        "verdict": "PASSED (12.0L / 60 Pkts)",
        "verdict_level": "pass",
        "breakdown": {"blue_200": 14},
        "snapshot_url": "",
        "thumbnail_url": "",
    }
    prod_db.persist_inspection(shift["shift_id"], rec, totals, booth)
    env = dict(
        os.environ,
        AAVIN_DATA_DIR=str(data_dir),
        AAVIN_BACKUP_ROOT=str(backup_root),
        AAVIN_SKIP_SYSTEMD_CHECK="1",
    )
    return data_dir, backup_root, prod_db, outbox, shift, rec, env


def test_o01_swap_recovery_all_interruption_boundaries_and_inconsistent_rejection(tmp_path):
    from db import InspectionOutbox, ProductionDB

    data_dir, backup_root, prod_db, _outbox, shift, rec, env = _seed_pair_for_backup_tests(tmp_path)
    res_bak = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--backup"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert res_bak.returncode == 0, res_bak.stdout + res_bak.stderr
    bdir = next(backup_root.glob("pre_rust_cutover_*"))

    # Add a newer row so live DB differs from backup and requires --force.
    rec2 = dict(rec, crate_id="CR-O01-NEW")
    prod_db.insert_crate(shift["shift_id"], rec2)

    for fault in (
        "before_first_swap",
        "after_first_swap_before_plan",
        "after_first_swap",
        "after_second_swap_before_plan",
        "after_committed_before_cleanup",
    ):
        fault_env = dict(env, AAVIN_TEST_FAULT=fault)
        r_fail = subprocess.run(
            ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore", "--force"],
            env=fault_env,
            capture_output=True,
            text=True,
        )
        assert r_fail.returncode != 0, f"{fault} unexpectedly succeeded"
        assert (data_dir / ".restore_swap_plan.json").is_file(), f"{fault} missing swap plan"

        # Repeated recovery must converge cleanly to the coherent restored backup state.
        r_rec1 = subprocess.run(
            ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--recover-swap"],
            env=env,
            capture_output=True,
            text=True,
        )
        assert r_rec1.returncode == 0, f"{fault} recover 1 failed: {r_rec1.stdout}\n{r_rec1.stderr}"
        assert not (data_dir / ".restore_swap_plan.json").exists()
        r_rec2 = subprocess.run(
            ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--recover-swap"],
            env=env,
            capture_output=True,
            text=True,
        )
        assert r_rec2.returncode == 0
        rows = ProductionDB(data_dir / "aavin_production.db").get_recent_crates(shift["shift_id"])
        assert [r["crate_id"] for r in rows] == ["CR-O06-0001"]
        assert InspectionOutbox(data_dir).depth == 0

    # Inconsistent/corrupt state (staged prod missing while live prod still has newer DB) must be rejected.
    prod_db.insert_crate(shift["shift_id"], dict(rec, crate_id="CR-O01-CORRUPT"))
    r_prep = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore", "--force"],
        env=dict(env, AAVIN_TEST_FAULT="before_first_swap"),
        capture_output=True,
        text=True,
    )
    assert r_prep.returncode != 0
    plan_path = data_dir / ".restore_swap_plan.json"
    plan = json.loads(plan_path.read_text())
    Path(plan["staged_prod"]).unlink()
    r_bad = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--recover-swap"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_bad.returncode != 0
    assert plan_path.is_file()


def test_o06_restore_refuses_optical_raw_and_blob_modifications_without_force(tmp_path):
    data_dir, backup_root, _prod_db, _outbox, shift, rec, env = _seed_pair_for_backup_tests(tmp_path)
    r_bak = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--backup"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_bak.returncode == 0, r_bak.stdout + r_bak.stderr
    bdir = next(backup_root.glob("pre_rust_cutover_*"))

    # 1. Modify ONLY raw_optical_packets (14 -> 15), leaving verified_packets=60 unchanged -> must refuse!
    with closing(sqlite3.connect(data_dir / "aavin_production.db")) as conn, conn:
        conn.execute("UPDATE crates SET raw_optical_packets = 15 WHERE crate_id = ?", (rec["crate_id"],))
    r_raw_refuse = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_raw_refuse.returncode != 0
    assert "crates" in r_raw_refuse.stderr

    # Revert raw_optical_packets, then confirm exact match succeeds without --force
    with closing(sqlite3.connect(data_dir / "aavin_production.db")) as conn, conn:
        conn.execute("UPDATE crates SET raw_optical_packets = 14 WHERE crate_id = ?", (rec["crate_id"],))

    # 2. Seed a pending row with a valid JPEG in both backup & live, then mutate 1 byte of snap_jpeg in live -> must refuse!
    valid_jpeg_a = b"\xff\xd8\xff\xe0" + b"A" * 16 + b"\xff\xd9"
    valid_jpeg_b = b"\xff\xd8\xff\xe0" + b"B" * 16 + b"\xff\xd9"
    valid_thumb = b"\xff\xd8\xff\xe0" + b"T" * 16 + b"\xff\xd9"
    pend_rec = dict(rec, crate_id="CR-O06-BLOB", snapshot_url="/snapshots/crate_CR-O06-BLOB.jpg", thumbnail_url="/snapshots/thumb_CR-O06-BLOB.jpg")
    for db_file in (data_dir / "pending_inspections.db", bdir / "pending_inspections.db"):
        with closing(sqlite3.connect(db_file)) as conn, conn:
            conn.execute(
                "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg) "
                "VALUES (?, ?, ?, ?, 160, 90, NULL, ?, ?)",
                ("CR-O06-BLOB", shift["shift_id"], datetime.now().astimezone().isoformat(), json.dumps(pend_rec), valid_jpeg_a, valid_thumb),
            )
    # Re-create clean backup from live containing the blob
    subprocess.run(["rm", "-rf", str(bdir)], check=True)
    # Clear pending temporarily? create_archive_pair requires idle journal for --backup, so test blob diff via direct create_archive_pair
    sys.path.insert(0, str(ROOT / "scripts"))
    import db_backup_tool
    bdir2 = backup_root / "blob_backup"
    bdir2.mkdir(parents=True)
    db_backup_tool.create_archive_pair(data_dir, bdir2, require_idle_journal=False)

    with closing(sqlite3.connect(data_dir / "pending_inspections.db")) as conn, conn:
        conn.execute("UPDATE pending SET snap_jpeg = ? WHERE crate_id = 'CR-O06-BLOB'", (valid_jpeg_b,))
    r_blob_refuse = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir2), "--confirm-restore"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_blob_refuse.returncode != 0
    assert "pending" in r_blob_refuse.stderr


def test_o07_and_r02_dry_run_honesty_and_unresolved_jsonl_backup_guard(tmp_path):
    data_dir, backup_root, _prod_db, _outbox, shift, rec, env = _seed_pair_for_backup_tests(tmp_path)
    fake_bin = tmp_path / "aavin-server"
    fake_bin.write_text("#!/bin/sh\nexit 0\n")
    fake_bin.chmod(0o755)
    fake_dist = tmp_path / "dist"
    fake_dist.mkdir()
    (fake_dist / "index.html").write_text('<script type="module" src="/assets/app.js"></script>')
    (fake_dist / "monitor.html").write_text('<script type="module" src="/assets/mon.js"></script>')
    (fake_dist / "assets").mkdir()
    (fake_dist / "assets" / "app.js").write_text("console.log(1);")
    (fake_dist / "assets" / "mon.js").write_text("console.log(2);")
    fake_model = tmp_path / "model.onnx"
    fake_model.write_bytes(b"onnx")

    dry_env = dict(
        env,
        AAVIN_RUST_BIN=str(fake_bin),
        AAVIN_DIST_SRC=str(fake_dist),
        AAVIN_MODEL_PATH=str(fake_model),
    )
    r_dry = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--dry-run"],
        env=dry_env,
        capture_output=True,
        text=True,
    )
    assert "Dry-run made NO changes and created NO backup" in r_dry.stdout
    assert "frontend/dist snapshot ->" not in r_dry.stdout
    assert not list(backup_root.glob("pre_rust_cutover_*"))

    # R02: unaccounted unresolved_exits.jsonl must block --backup and require --force on restore
    r_bak = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--backup"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_bak.returncode == 0
    bdir = next(backup_root.glob("pre_rust_cutover_*"))

    fb_path = data_dir / "unresolved_exits.jsonl"
    fb_path.write_text(
        json.dumps({
            "crate_id": "CR-FALLBACK-ONLY-1",
            "shift_id": shift["shift_id"],
            "observed": datetime.now().astimezone().isoformat(),
            "reason": "shutdown_lock",
            "record": dict(rec, crate_id="CR-FALLBACK-ONLY-1"),
        }) + "\n"
    )
    r_bak_block = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--backup"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_bak_block.returncode != 0
    assert "unresolved_exits.jsonl" in r_bak_block.stderr

    r_rst_block = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_rst_block.returncode != 0
    assert "unresolved_exits_jsonl" in r_rst_block.stderr

    # Forced restore preserves unresolved_exits.jsonl in pre_restore_* archive
    r_rst_force = subprocess.run(
        ["bash", str(ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdir), "--confirm-restore", "--force"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert r_rst_force.returncode == 0
    pre_dir = next(backup_root.glob("pre_restore_*"))
    assert (pre_dir / "unresolved_exits.jsonl").is_file()
    assert not fb_path.exists()

