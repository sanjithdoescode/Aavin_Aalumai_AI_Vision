from datetime import datetime
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "web_dashboard"))


def test_python_reset_shift_refuses_quarantine_unresolved_and_frozen(monkeypatch):
    import app as dash_app

    client = dash_app.app.test_client()
    hdrs = {"Authorization": f"Bearer {dash_app.API_TOKEN}"}

    # 1. Quarantine present -> 503
    monkeypatch.setattr(dash_app.outbox, "quarantined_count", lambda: 1)
    r1 = client.post("/api/reset_shift", headers=hdrs)
    assert r1.status_code == 503
    monkeypatch.setattr(dash_app.outbox, "quarantined_count", lambda: 0)

    # 2. Unresolved exit present -> 503
    monkeypatch.setattr(dash_app.outbox, "unresolved_count", lambda: 1)
    r2 = client.post("/api/reset_shift", headers=hdrs)
    assert r2.status_code == 503
    monkeypatch.setattr(dash_app.outbox, "unresolved_count", lambda: 0)

    # 3. Frozen pending exits present -> 503
    dash_app.camera_stream._frozen_pending_exits.append(
        (1, datetime.now().astimezone(), {"crate_id": "CR-PY-FROZEN"}, None, {}, 1, 1, None)
    )
    try:
        r3 = client.post("/api/reset_shift", headers=hdrs)
        assert r3.status_code == 503
    finally:
        dash_app.camera_stream._frozen_pending_exits.clear()

    # 4. Snapshot writer failed -> 503
    orig_failed = dash_app.snapshot_writer.failed
    dash_app.snapshot_writer.failed = True
    try:
        r4 = client.post("/api/reset_shift", headers=hdrs)
        assert r4.status_code == 503
    finally:
        dash_app.snapshot_writer.failed = orig_failed


def _make_crate_obs(bbox, n_pkts=1, variant="blue_500", weight=0.95):
    x1, y1, x2, y2 = bbox
    return {
        "bbox": list(bbox),
        "raw_bbox": list(bbox),
        "center": ((x1 + x2) / 2.0, (y1 + y2) / 2.0),
        "variant_counts": {variant: n_pkts} if n_pkts > 0 else {},
        "weighted_variants": {variant: float(n_pkts) * weight} if n_pkts > 0 else {},
        "total_optical_packets": int(n_pkts),
        "is_explicit_box": True,
    }


def test_bug24_gapped_non_pass_history_and_positive_control():
    import app as dash_app

    reg = dash_app.CrateAccuracyRegulator(max_disappeared=12, iou_thresh=0.25, exit_disappear_frames=3)
    emitted = []
    for x in (680, 680, 680, None, 680, 680, 680, 780, 880, 940, None, None, None):
        crates = [_make_crate_obs([x, 150, x + 340, 490], n_pkts=1)] if x is not None else []
        reg.update_and_regulate(crates, 1280, 720, axis_hint="horizontal", roi_margin=0.20, error_correction_enabled=False)
        if 1 in reg.tracks:
            assert reg.tracks[1].locked_result is None
            assert reg._is_track_qualified_for_exit(reg.tracks[1], min_clean_frames=6) is False
        emitted.extend(reg.collect_exited_crates(1280, 720, belt_direction="ltr", min_clean_frames=6))
    assert emitted == []

    # Positive control: 6 clean consecutive frames then departure -> 1 exit
    reg_pos = dash_app.CrateAccuracyRegulator(max_disappeared=12, iou_thresh=0.25, exit_disappear_frames=3)
    pos_exits = []
    for x in (680, 680, 680, 680, 680, 680, 780, 880, 940, None, None, None):
        crates = [_make_crate_obs([x, 150, x + 340, 490], n_pkts=1)] if x is not None else []
        reg_pos.update_and_regulate(crates, 1280, 720, axis_hint="horizontal", roi_margin=0.20, error_correction_enabled=False)
        pos_exits.extend(reg_pos.collect_exited_crates(1280, 720, belt_direction="ltr", min_clean_frames=6))
    assert len(pos_exits) == 1
    assert pos_exits[0]["verified_packets"] == 1

    # Pure-pass + occlusion during departure -> 1 exit
    reg_pass = dash_app.CrateAccuracyRegulator(max_disappeared=12, iou_thresh=0.25, exit_disappear_frames=3)
    pass_exits = []
    for x, n_pkts in ((460, 24), (480, 24), (500, 24), (520, 24), (540, 24), (660, 2), (760, 2), (860, 2), (940, 2), (None, 0), (None, 0), (None, 0)):
        crates = [_make_crate_obs([x, 150, min(1280, x + 340), 490], n_pkts=n_pkts)] if x is not None else []
        out, _, _ = reg_pass.update_and_regulate(crates, 1280, 720, axis_hint="horizontal", roi_margin=0.20, error_correction_enabled=False)
        if x == 540:
            assert out[0]["is_passed_locked"] is True
        pass_exits.extend(reg_pass.collect_exited_crates(1280, 720, belt_direction="ltr", min_clean_frames=6))
    assert len(pass_exits) == 1
    assert pass_exits[0]["verified_packets"] == 24


def test_bug25_unknown_axis_outside_center_bands_never_latches_prematurely():
    import app as dash_app

    for axis in ("horizontal", "vertical", "auto"):
        for margin in (0.20, 0.15):
            reg = dash_app.CrateAccuracyRegulator(max_disappeared=12, iou_thresh=0.25, exit_disappear_frames=3)
            for _ in range(6):
                out, _, _ = reg.update_and_regulate(
                    [_make_crate_obs([70, 55, 370, 235], n_pkts=1)],
                    1280,
                    720,
                    axis_hint=axis,
                    roi_margin=margin,
                    error_correction_enabled=False,
                )
                tr = reg.tracks[1]
                assert tr.entered_center_gate is False
                assert out[0]["in_center_gate"] is False
                assert tr.locked_result is None
                assert reg._is_track_qualified_for_exit(tr, min_clean_frames=6) is False

    # Move across true center under auto to acquire horizontal axis and emit one valid exit
    reg_move = dash_app.CrateAccuracyRegulator(max_disappeared=12, iou_thresh=0.25, exit_disappear_frames=3)
    move_exits = []
    for x in (70, 70, 70, 70, 70, 70, 150, 230, 310, 390, 460, 510, 560, 610, 720, 840, 950, None, None, None):
        crates = [_make_crate_obs([x, 55, min(1280, x + 300), 235], n_pkts=1)] if x is not None else []
        reg_move.update_and_regulate(crates, 1280, 720, axis_hint="auto", roi_margin=0.20, error_correction_enabled=False)
        move_exits.extend(reg_move.collect_exited_crates(1280, 720, belt_direction="auto", min_clean_frames=6))
    assert reg_move.motion_axis == "horizontal"
    assert len(move_exits) == 1


def _seed_rust_style_compressed_outbox_row(db_path, crate_id, shift_id, snap_bytes, thumb_bytes, record_json):
    import sqlite3
    from contextlib import closing
    from datetime import datetime

    with sqlite3.connect(db_path) as conn:
        conn.execute(
            """
            INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
            VALUES (?, ?, ?, ?, 160, 120, NULL, ?, ?)
            """,
            (crate_id, shift_id, datetime.now().astimezone().isoformat(), record_json, snap_bytes, thumb_bytes),
        )


def test_bug05_cross_backend_roundtrip_and_missing_binary_fail_closed(tmp_path, monkeypatch):
    import json
    import sqlite3
    import subprocess
    import cv2
    import numpy as np
    import app as dash_app
    from db import InspectionOutbox, ProductionDB

    dash_app.camera_stream.stop()
    dash_app.snapshot_writer.stop()

    # 1. Missing Rust binary under BACKEND=rust must fail closed (never auto-select Python)
    env = dict(os.environ) if "os" in globals() else dict(__import__("os").environ)
    env["BACKEND"] = "rust"
    env["AAVIN_RUST_BIN"] = str(tmp_path / "missing_aavin_server")
    env["AAVIN_DATA_DIR"] = str(tmp_path / "launch_data")
    res_missing = subprocess.run(
        ["bash", str(ROOT / "launch_dashboard.sh")],
        env=env,
        capture_output=True,
        text=True,
    )
    assert res_missing.returncode != 0
    assert "refusing automatic fallback" in (res_missing.stdout + res_missing.stderr).lower()

    # 2. Shared journal compatibility: Rust CompressedJpeg row -> Python drain preserves exact bytes
    data_dir = tmp_path / "shared"
    shots_dir = tmp_path / "shots"
    prod_db = ProductionDB(data_dir / "aavin_production.db")
    def_cv = {k: 0 for k in ("red_1000", "red_500", "gold_500", "blue_500", "blue_200")}
    shift = prod_db.get_or_create_active_shift(def_cv, dict(def_cv))
    ob = InspectionOutbox(data_dir)
    writer = dash_app.InspectionWriter(shots_dir)
    stream = dash_app.VideoCameraStream(start_capture=False)
    monkeypatch.setattr(dash_app, "db", prod_db)
    monkeypatch.setattr(dash_app, "outbox", ob)
    monkeypatch.setattr(dash_app, "snapshot_writer", writer)
    monkeypatch.setattr(dash_app, "camera_stream", stream)
    monkeypatch.setattr(dash_app, "LOGS_DIR", tmp_path / "logs")
    monkeypatch.setattr(dash_app, "AUDIT_LOG_CSV", tmp_path / "audit.csv")
    st = dash_app.ProductionState()
    st.hydrated = True
    st.shift_id = shift["shift_id"]
    monkeypatch.setattr(dash_app, "state", st)

    img = np.full((120, 160, 3), 77, dtype=np.uint8)
    ok_s, enc_snap = cv2.imencode(".jpg", img, [cv2.IMWRITE_JPEG_QUALITY, 91])
    ok_t, enc_thumb = cv2.imencode(".jpg", img[:60, :80], [cv2.IMWRITE_JPEG_QUALITY, 75])
    assert ok_s and ok_t
    snap_bytes = bytes(enc_snap)
    thumb_bytes = bytes(enc_thumb)

    cid_jpg = "CR-BUG05-JPG-1"
    rec_jpg = {
        "crate_id": cid_jpg,
        "timestamp": "10:00:00",
        "dominant_name": "Aavin Delite 500ml",
        "dominant_id": "blue_500",
        "raw_optical_packets": 24,
        "verified_packets": 24,
        "total_packets": 24,
        "is_compensated": False,
        "overlap_note": "Exact 24 Packets",
        "expected_packets": 24,
        "total_liters": 12.0,
        "total_value_rs": 528.0,
        "verdict": "PASSED",
        "verdict_level": "pass",
        "breakdown": {"blue_500": 24},
        "snapshot_url": f"/snapshots/crate_{cid_jpg}.jpg",
        "thumbnail_url": f"/snapshots/thumb_{cid_jpg}.jpg",
    }
    _seed_rust_style_compressed_outbox_row(
        ob.path, cid_jpg, shift["shift_id"], snap_bytes, thumb_bytes, json.dumps(rec_jpg)
    )
    ob = InspectionOutbox(data_dir)
    monkeypatch.setattr(dash_app, "outbox", ob)
    assert writer.drain_one(stream) is True
    assert ob.depth == 0
    assert (shots_dir / f"crate_{cid_jpg}.jpg").read_bytes() == snap_bytes
    assert (shots_dir / f"thumb_{cid_jpg}.jpg").read_bytes() == thumb_bytes
    assert len(prod_db.get_crates_by_ids([cid_jpg])) == 1

    # 3. Corrupt record JSON WITH snap_jpeg + thumb_jpeg survives quarantine + replay verbatim
    cid_corrupt = "CR-BUG05-CORRUPT-2"
    _seed_rust_style_compressed_outbox_row(
        ob.path, cid_corrupt, shift["shift_id"], snap_bytes, thumb_bytes, "{corrupt-json"
    )
    ob = InspectionOutbox(data_dir)
    monkeypatch.setattr(dash_app, "outbox", ob)
    assert writer.drain_one(stream) is False
    assert ob.quarantined_count() == 1
    repaired_rec = dict(
        rec_jpg,
        crate_id=cid_corrupt,
        snapshot_url=f"/snapshots/crate_{cid_corrupt}.jpg",
        thumbnail_url=f"/snapshots/thumb_{cid_corrupt}.jpg",
    )
    ob.replay_quarantined(cid_corrupt, json.dumps(repaired_rec))
    assert ob.quarantined_count() == 0
    assert writer.drain_one(stream) is True
    assert (shots_dir / f"crate_{cid_corrupt}.jpg").read_bytes() == snap_bytes
    assert (shots_dir / f"thumb_{cid_corrupt}.jpg").read_bytes() == thumb_bytes

    # 4. Absent frame (empty URLs, NULL blobs) commits without error; promised missing pixels refuses ack
    cid_absent = "CR-BUG05-ABSENT-3"
    rec_absent = dict(rec_jpg, crate_id=cid_absent, snapshot_url="", thumbnail_url="")
    ob.push(shift["shift_id"], datetime.now().astimezone(), rec_absent, None)
    assert writer.drain_one(stream) is True
    assert not (shots_dir / f"crate_{cid_absent}.jpg").exists()

    cid_promised = "CR-BUG05-PROMISED-4"
    rec_promised = dict(
        rec_jpg,
        crate_id=cid_promised,
        snapshot_url=f"/snapshots/crate_{cid_promised}.jpg",
        thumbnail_url=f"/snapshots/thumb_{cid_promised}.jpg",
    )
    ob.push(shift["shift_id"], datetime.now().astimezone(), rec_promised, None)
    import pytest
    with pytest.raises(OSError):
        writer.drain_one(stream)
    assert ob.depth == 1


def test_bug06_restore_safety_gates_and_crash_recoverable_swap(tmp_path):
    import json
    import sqlite3
    import subprocess
    from contextlib import closing
    from datetime import datetime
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

    env = dict(__import__("os").environ, AAVIN_DATA_DIR=str(data_dir), AAVIN_BACKUP_ROOT=str(backup_root), AAVIN_SKIP_SYSTEMD_CHECK="1")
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
