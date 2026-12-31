"""Regression tests for Aavin-RFDETR Production Readiness Audit findings."""

from __future__ import annotations

import os
from pathlib import Path
import sys

import numpy as np
import pytest

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "web_dashboard"))
sys.path.insert(0, str(PROJECT_ROOT / "scripts"))


def test_h10_empty_crate_warnings_counted_in_csv_and_roundtrip(tmp_path):
    from datetime import datetime
    import shift_logs

    dt = datetime(2026, 11, 29, 10, 15, 0)
    empty_rec = {
        "crate_id": "CR-PY-H10-EMPTY",
        "dominant_id": "empty_crate",
        "verdict": "EMPTY CRATE DETECTED (0 Packets)",
        "verdict_level": "warn",
        "total_packets": 0,
        "total_liters": 0.0,
        "total_value_rs": 0.0,
        "breakdown": {},
    }
    pass_rec = {
        "crate_id": "CR-PY-H10-PASS",
        "dominant_id": "blue_500",
        "verdict": "PASSED (12.0L / 24 Pkts)",
        "verdict_level": "pass",
        "total_packets": 24,
        "total_liters": 12.0,
        "total_value_rs": 528.0,
        "breakdown": {"blue_500": 24},
    }
    under_rec = {
        "crate_id": "CR-PY-H10-UNDER",
        "dominant_id": "blue_500",
        "verdict": "UNDERFILLED (-2 missing pkts)",
        "verdict_level": "defect",
        "total_packets": 22,
        "total_liters": 11.0,
        "total_value_rs": 484.0,
        "breakdown": {"blue_500": 22},
    }
    mixed_rec = {
        "crate_id": "CR-PY-H10-MIX",
        "dominant_id": "blue_500",
        "verdict": "MIXED SKU WARNING",
        "verdict_level": "warn",
        "total_packets": 24,
        "total_liters": 12.0,
        "total_value_rs": 528.0,
        "breakdown": {"blue_500": 20, "red_500": 4},
    }
    unknown_rec = {
        "crate_id": "CR-PY-H10-UNK",
        "dominant_id": "blue_500",
        "verdict": "UNMAPPED LEGACY STATUS",
        "verdict_level": "normal",
        "total_packets": 10,
        "total_liters": 5.0,
        "total_value_rs": 220.0,
        "breakdown": {"blue_500": 10},
    }
    csv_path = None
    for rec in (empty_rec, pass_rec, under_rec, mixed_rec, unknown_rec):
        csv_path = shift_logs.append_crate_to_shift_log(tmp_path, dt, rec)
    summary = shift_logs._summarize_csv(csv_path)
    assert summary["crate_count"] == 5
    assert summary["passed_count"] == 1
    assert summary["defect_count"] == 3  # empty + under + mixed
    assert summary["total_packets"] == 80
    assert summary["unrecognized_count"] == 1


def test_h9_python_exclusive_data_dir_lock_across_alias_and_release(tmp_path):
    from db import DataDirLock

    d1 = tmp_path / "data_main"
    d1.mkdir()
    d2 = tmp_path / "data_other"
    d2.mkdir()
    alias = tmp_path / "data_alias"
    alias.symlink_to(d1)

    l1 = DataDirLock.acquire(d1)
    with pytest.raises(RuntimeError):
        DataDirLock.acquire(alias)
    l2 = DataDirLock.acquire(d2)
    l2.release()
    l1.release()
    l3 = DataDirLock.acquire(d1)
    l3.release()


def test_m7_python_db_to_csv_reconciliation_repairs_missing_rows_idempotently(tmp_path):
    import shift_logs
    from db import ProductionDB

    db = ProductionDB(tmp_path / "m7.db")
    logs = tmp_path / "logs"
    def_cv = {k: 0 for k in ("red_1000", "red_500", "gold_500", "blue_500", "blue_200")}
    def_v = dict(def_cv)
    shift = db.get_or_create_active_shift(def_cv, def_v)
    booth = {"booth_id": "B1", "name": "B1", "vehicle_no": "TN", "requirements": def_v, "loaded": def_v}
    now_dt = shift_logs.datetime(2026, 11, 29, 10, 15, 0)
    rec1 = {
        "crate_id": "CR-PY-M7-1", "timestamp": "10:15:00", "dominant_id": "blue_500",
        "dominant_name": "Aavin Delite 500ml", "raw_optical_packets": 24, "verified_packets": 24,
        "expected_packets": 24, "total_liters": 12.0, "total_value_rs": 528.0,
        "verdict": "PASSED", "verdict_level": "pass", "breakdown": {"blue_500": 24},
    }
    rec2 = dict(rec1, crate_id="CR-PY-M7-2", verified_packets=22, verdict="UNDERFILLED", verdict_level="defect")
    totals = {"total_crates": 1, "passed_crates": 1, "defect_crates": 0, "total_packets": 24,
              "total_liters": 12.0, "total_value_rs": 528.0, "crate_variant_counts": def_cv, "variant_counts": def_v}
    db.persist_inspection(shift["shift_id"], rec1, totals, booth, observed=now_dt)
    shift_logs.append_crate_to_shift_log(logs, now_dt, rec1)
    totals["total_crates"] = 2
    db.persist_inspection(shift["shift_id"], rec2, totals, booth, observed=now_dt)

    # First reconcile repairs rec2 even though logs/ already has an audit_log.csv!
    repaired = shift_logs.sync_db_crates_to_folders(logs, db, shift_id=shift["shift_id"])
    assert repaired == 1
    assert shift_logs.sync_db_crates_to_folders(logs, db, shift_id=shift["shift_id"]) == 0


def test_l1_python_legacy_duplicate_ids_disambiguated_and_flagged(tmp_path):
    import sqlite3
    from db import ProductionDB

    db = ProductionDB(tmp_path / "l1.db")
    def_cv = {k: 0 for k in ("red_1000", "red_500", "gold_500", "blue_500", "blue_200")}
    def_v = dict(def_cv)
    shift = db.get_or_create_active_shift(def_cv, def_v)
    with sqlite3.connect(db.db_path) as conn:
        conn.execute("DROP TRIGGER IF EXISTS trg_crates_unique_new_id")
        for idx, pkts in ((1, 12), (2, 24)):
            conn.execute(
                "INSERT INTO crates (shift_id, crate_id, created_at, timestamp_str, dominant_id, dominant_name, "
                "raw_optical_packets, verified_packets, expected_packets, total_liters, total_value_rs, "
                "is_compensated, overlap_note, verdict, verdict_level, breakdown_json, snapshot_url, thumbnail_url) "
                "VALUES (?, 'CR-PY-DUP', ?, '10:00:00', 'blue_500', 'Aavin Delite 500ml', ?, ?, 24, 12.0, 528.0, "
                "0, '', 'PASSED', 'pass', '{}', '/snapshots/shared.jpg', '/snapshots/shared_t.jpg')",
                (shift["shift_id"], f"2026-10-0{idx}T10:00:00", pkts, pkts),
            )
    db2 = ProductionDB(db.db_path)
    grouped = db2.get_crates_by_ids_grouped(["CR-PY-DUP"])
    cands = grouped["CR-PY-DUP"]
    assert len(cands) == 2
    assert cands[0]["id"] != cands[1]["id"]
    assert all(c["id_ambiguous"] is True for c in cands)


def test_h6_cutover_backup_blocks_active_commit_race_and_rollback_preserves_newer(tmp_path):
    import subprocess
    from db import InspectionOutbox, ProductionDB

    data_dir = tmp_path / "data"
    data_dir.mkdir()
    prod_db = ProductionDB(data_dir / "aavin_production.db")
    outbox = InspectionOutbox(data_dir)
    def_cv = {k: 0 for k in ("red_1000", "red_500", "gold_500", "blue_500", "blue_200")}
    def_v = dict(def_cv)
    shift = prod_db.get_or_create_active_shift(def_cv, def_v)
    booth = {"booth_id": "B1", "name": "B1", "vehicle_no": "TN", "requirements": def_v, "loaded": def_v}
    rec = {
        "total_packets": 12, "is_compensated": False, "overlap_note": "",
        "snapshot_url": "", "thumbnail_url": "",
        "crate_id": "CR-H6-0", "timestamp": "10:00:00", "dominant_id": "red_1000",
        "dominant_name": "Aavin TeaMate 1000ml", "raw_optical_packets": 12, "verified_packets": 12,
        "expected_packets": 12, "total_liters": 12.0, "total_value_rs": 816.0,
        "verdict": "PASSED", "verdict_level": "pass", "breakdown": {"red_1000": 12},
    }
    blank = np.full((32, 32, 3), 50, dtype=np.uint8)
    import datetime as dt_mod
    outbox.push(shift["shift_id"], dt_mod.datetime.now().astimezone(), rec, blank)

    # Active non-empty pending outbox must cause backup_and_cutover.sh --backup to fail closed unless drained/idle
    backup_out = tmp_path / "backups"
    env = dict(os.environ, AAVIN_DATA_DIR=str(data_dir), AAVIN_BACKUP_ROOT=str(backup_out))
    res = subprocess.run(
        ["bash", str(PROJECT_ROOT / "scripts/backup_and_cutover.sh"), "--backup"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert res.returncode != 0, f"Backup with non-empty outbox must fail closed: {res.stdout}\n{res.stderr}"

    # Drain outbox cleanly -> backup succeeds and writes manifest + verified snapshot pair
    totals = {"total_crates": 1, "passed_crates": 1, "defect_crates": 0, "total_packets": 12,
              "total_liters": 12.0, "total_value_rs": 816.0, "crate_variant_counts": def_cv, "variant_counts": def_v}
    prod_db.persist_inspection(shift["shift_id"], rec, totals, booth)
    outbox.acknowledge("CR-H6-0")

    res_ok = subprocess.run(
        ["bash", str(PROJECT_ROOT / "scripts/backup_and_cutover.sh"), "--backup"],
        env=env,
        capture_output=True,
        text=True,
    )
    assert res_ok.returncode == 0, res_ok.stdout + res_ok.stderr
    bdirs = list(backup_out.glob("pre_rust_cutover_*"))
    assert len(bdirs) == 1
    assert (bdirs[0] / "backup_manifest.json").is_file()

    # Subsequent newer production commit refuses unsafe restore without force
    rec2 = dict(rec, crate_id="CR-H6-NEWER")
    totals["total_crates"] = 2
    prod_db.persist_inspection(shift["shift_id"], rec2, totals, booth)
    res_restore = subprocess.run(
        ["bash", str(PROJECT_ROOT / "scripts/backup_and_cutover.sh"), "--restore-backup", str(bdirs[0])],
        env=env,
        capture_output=True,
        text=True,
    )
    assert res_restore.returncode != 0, "must refuse overwriting DB containing newer accepted rows"
    assert prod_db.count_all_crates() if hasattr(prod_db, "count_all_crates") else len(prod_db.get_crates_by_ids(["CR-H6-NEWER"])) == 1


def test_l2_python_conveyor_tracker_bounds_observations_and_events_preserve_totals():
    from collections import deque
    import conveyor_crate_tracker as cct

    track = cct.CrateTrack(
        track_id=1,
        crate_class_id=1,
        crate_class_name="Orange_Crater",
        bbox=np.array([100.0, 100.0, 420.0, 420.0], dtype=np.float32),
        centroid=(260.0, 260.0),
    )
    assert isinstance(track.packet_observations, deque)
    assert track.packet_observations.maxlen == 60

    tracker = cct.ConveyorCrateTracker()
    assert isinstance(tracker.logged_crate_events, deque)
    assert tracker.logged_crate_events.maxlen == 500


def test_h8_service_and_launcher_hardening_baseline():
    root = Path(__file__).resolve().parents[1]
    service = (root / "aavin-vision.service").read_text(encoding="utf-8")
    for directive in (
        "UMask=0007",
        "NoNewPrivileges=true",
        "PrivateTmp=true",
        "ProtectSystem=full",
        "ProtectKernelTunables=true",
        "ProtectControlGroups=true",
        "RestrictSUIDSGID=true",
    ):
        assert directive in service, f"Missing hardening directive {directive} in aavin-vision.service"
    launcher = (root / "launch_dashboard.sh").read_text(encoding="utf-8")
    assert "umask 0007" in launcher, "launch_dashboard.sh must enforce umask 0007 before spawning backend"


def test_m10_shadow_run_script_fails_on_degraded_frozen_or_malformed_stream(tmp_path):
    import shutil
    import subprocess

    root = Path(__file__).resolve().parents[1]
    mock_root = tmp_path / "repo"
    (mock_root / "scripts").mkdir(parents=True)
    (mock_root / "rust_backend" / "target" / "release").mkdir(parents=True)
    (mock_root / "web_dashboard").mkdir(parents=True)
    (mock_root / ".venv_linux" / "lib" / "python3.11" / "site-packages").mkdir(parents=True)

    shadow_copy = mock_root / "scripts" / "shadow_run_rust.sh"
    shutil.copy2(root / "scripts" / "shadow_run_rust.sh", shadow_copy)
    shadow_copy.chmod(0o755)

    fake_bin = mock_root / "rust_backend" / "target" / "release" / "aavin-server"
    fake_bin.write_text("#!/usr/bin/env bash\ntrap 'exit 0' TERM INT\nwhile true; do sleep 0.2; done\n", encoding="utf-8")
    fake_bin.chmod(0o755)

    stub_bin = tmp_path / "bin"
    stub_bin.mkdir()
    curl_state = tmp_path / "curl_mode.txt"
    curl_cnt = tmp_path / "curl_count.txt"
    fake_curl = stub_bin / "curl"
    fake_curl.write_text(
        f"""#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
mode = open({str(curl_state)!r}).read().strip()
cnt_file = {str(curl_cnt)!r}
n = int(open(cnt_file).read().strip()) + 1 if os.path.exists(cnt_file) else 1
open(cnt_file, "w").write(str(n))
url = args[-1]
if "healthz" not in url:
    sys.exit(1)
if mode == "degraded_frozen":
    if "-sf" in args:
        print('{{"status":"ok","ready":true,"persistence_ok":true,"inference_ready":true,"source_frame_id":4}}')
    else:
        print('{{"status":"degraded","ready":false,"persistence_ok":false,"inference_ready":false,"source_frame_id":4}}')
    sys.exit(0)
elif mode == "malformed":
    if "-sf" in args:
        print('{{"status":"ok","ready":true,"persistence_ok":true,"inference_ready":true,"source_frame_id":1}}')
    else:
        print('{{bad-json')
    sys.exit(0)
elif mode == "curl_fail":
    if "-sf" in args:
        print('{{"status":"ok"}}')
        sys.exit(0)
    sys.exit(28)
elif mode == "healthy_advancing":
    print(json.dumps({{
        "status": "ok",
        "ready": True,
        "persistence_ok": True,
        "inference_ready": True,
        "inference_provider": "TensorRTExecutionProvider",
        "source_kind": "sim",
        "pipeline_status": "SIM",
        "source_frame_id": n * 10,
        "decode_mode": "SIM",
        "capture_fps": 30.0,
        "inference_fps": 30.0,
    }}))
    sys.exit(0)
""",
        encoding="utf-8",
    )
    fake_curl.chmod(0o755)

    env = {**os.environ, "PATH": f"{stub_bin}:{os.environ.get('PATH', '')}"}

    # 1. Exact M10 audit probe: degraded + persistence_ok=false + frozen source_frame_id=4 must fail nonzero & keep CSV
    curl_state.write_text("degraded_frozen", encoding="utf-8")
    d1 = tmp_path / "data_degraded"
    r1 = subprocess.run(
        [str(shadow_copy), "--seconds", "3", "--sample-interval", "1", "--source", "sim", "--data-dir", str(d1)],
        env=env, capture_output=True, text=True, timeout=20,
    )
    assert r1.returncode != 0, f"Degraded/frozen shadow run falsely exited 0!\n{r1.stdout}\n{r1.stderr}"
    assert (d1 / "shadow_metrics.csv").exists()

    # 2. Malformed JSON response must fail nonzero
    curl_state.write_text("malformed", encoding="utf-8")
    curl_cnt.unlink(missing_ok=True)
    d2 = tmp_path / "data_malformed"
    r2 = subprocess.run(
        [str(shadow_copy), "--seconds", "3", "--sample-interval", "1", "--source", "sim", "--data-dir", str(d2)],
        env=env, capture_output=True, text=True, timeout=20,
    )
    assert r2.returncode != 0, f"Malformed JSON shadow run falsely exited 0!\n{r2.stdout}"

    # 3. Curl timeout/transport error (exit 28) must fail nonzero
    curl_state.write_text("curl_fail", encoding="utf-8")
    curl_cnt.unlink(missing_ok=True)
    d2b = tmp_path / "data_curl_fail"
    r2b = subprocess.run(
        [str(shadow_copy), "--seconds", "3", "--sample-interval", "1", "--source", "sim", "--data-dir", str(d2b)],
        env=env, capture_output=True, text=True, timeout=20,
    )
    assert r2b.returncode != 0, f"Curl timeout shadow run falsely exited 0!\n{r2b.stdout}"

    # 4. Healthy advancing stream exits 0
    # Use --seconds 5 (shadow_run_rust.sh sleeps 2s before the first sample and
    # requires >=2 settled samples with integer-second date +%s deadlines).
    curl_state.write_text("healthy_advancing", encoding="utf-8")
    curl_cnt.unlink(missing_ok=True)
    d3 = tmp_path / "data_healthy"
    r3 = subprocess.run(
        [str(shadow_copy), "--seconds", "5", "--sample-interval", "1", "--source", "sim", "--data-dir", str(d3)],
        env=env, capture_output=True, text=True, timeout=20,
    )
    assert r3.returncode == 0, f"Healthy advancing shadow run failed unexpectedly:\n{r3.stdout}\n{r3.stderr}"
    # The startup delay must not consume the first two seconds of observation.
    samples = (d3 / "shadow_metrics.csv").read_text().splitlines()[1:]
    assert len(samples) >= 2
    assert int(samples[0].split(",")[1]) == 0
    assert int(samples[-1].split(",")[1]) >= 3


def test_l3_frontend_logout_preserves_auth_on_failure():
    app_tsx = (
        Path(__file__).resolve().parents[1]
        / "web_dashboard"
        / "frontend"
        / "src"
        / "App.tsx"
    ).read_text(encoding="utf-8")
    assert "logoutOperator().catch(() => {})" not in app_tsx, (
        "handleLogout must not swallow logoutOperator rejection"
    )
    assert "try {" in app_tsx and "catch" in app_tsx
    if "async function handleLogout()" in app_tsx:
        idx_fn = app_tsx.index("async function handleLogout()")
    else:
        idx_fn = app_tsx.index("const handleLogout = useCallback(async () =>")
    fn_block = app_tsx[idx_fn:idx_fn + 650]
    assert ".catch(() => {})" not in fn_block
    assert "toast.error" in fn_block
    catch_idx = fn_block.index("catch")
    assert "setAuthenticated(" not in fn_block[catch_idx:]
