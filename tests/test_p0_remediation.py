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
