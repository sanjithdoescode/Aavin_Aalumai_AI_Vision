"""Automated Python storage and tracker utility tests for Aavin Vision AI."""

from __future__ import annotations

import os
from pathlib import Path
import sqlite3
import sys

os.environ.setdefault("AAVIN_DISABLE_CAPTURE_START", "1")
os.environ.setdefault("AAVIN_CAMERA_SOURCE", "sim")
os.environ.setdefault("AAVIN_ENV_FILE", "/dev/null")

import numpy as np
import pytest

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "web_dashboard"))
sys.path.insert(0, str(PROJECT_ROOT / "scripts"))

from db import ProductionDB
from conveyor_crate_tracker import ConveyorCrateTracker, ConveyorMotionDetector, ConveyorState


def test_inspection_transaction_rolls_back_if_defect_alert_fails(tmp_path):
    db = ProductionDB(tmp_path / "atomic.db")
    shift_id = db.get_or_create_active_shift({}, {})["shift_id"]
    crate = {"crate_id": "test", "timestamp": "12:00:00", "dominant_name": "Blue",
             "dominant_id": "blue_500", "verdict": "UNDERFILLED", "verdict_level": "defect"}
    totals = {"total_crates": 1, "passed_crates": 0, "defect_crates": 1, "total_packets": 20,
              "total_liters": 10.0, "total_value_rs": 0.0, "crate_variant_counts": {"blue_500": 1},
              "variant_counts": {"blue_500": 20}}
    booth = {"booth_id": "1", "name": "Booth", "vehicle_no": "", "requirements": {},
             "loaded": {"blue_500": 0}}
    db.save_booth(booth)
    updated_booth = {**booth, "loaded": {"blue_500": 20}}
    alert = {"timestamp": "12:00:00", "message": "Underfill", "level": "defect", "crate_id": "test"}
    with sqlite3.connect(db.db_path) as conn:
        conn.execute("CREATE TRIGGER fail_alert BEFORE INSERT ON alerts BEGIN SELECT RAISE(ABORT, 'test'); END")

    with pytest.raises(sqlite3.IntegrityError):
        db.persist_inspection(shift_id, crate, totals, updated_booth, alert)
    assert db.get_recent_crates(shift_id) == []
    assert db.get_or_create_active_shift({}, {})["total_crates"] == 0
    assert db.get_or_init_booth(booth)["loaded"] == {"blue_500": 0}

    with sqlite3.connect(db.db_path) as conn:
        conn.execute("DROP TRIGGER fail_alert")
    db.persist_inspection(shift_id, crate, totals, updated_booth, alert)
    assert len(db.get_recent_crates(shift_id)) == len(db.get_recent_alerts(shift_id)) == 1
    assert db.get_or_create_active_shift({}, {})["total_crates"] == 1
    assert db.get_or_init_booth(booth)["loaded"] == {"blue_500": 20}


def test_sqlite_wal_persistence_across_restarts(tmp_path: Path):
    db_file = tmp_path / "test_aavin.db"
    default_crates = {"blue_500": 0, "red_1000": 0}
    default_pkts = {"blue_500": 0, "red_1000": 0}
    default_booth = {
        "booth_id": "BOOTH-1",
        "name": "Test Booth",
        "vehicle_no": "TN 01 AA 1111",
        "requirements": {"blue_500": 24},
        "loaded": {"blue_500": 0},
    }

    db1 = ProductionDB(db_file)
    shift = db1.get_or_create_active_shift(default_crates, default_pkts)
    sid = shift["shift_id"]

    rec = {
        "crate_id": "CR-120000-001",
        "timestamp": "12:00:00",
        "dominant_name": "Blue (Standard Toned 500ml)",
        "dominant_id": "blue_500",
        "raw_optical_packets": 24,
        "verified_packets": 24,
        "expected_packets": 24,
        "total_liters": 12.0,
        "total_value_rs": 528.0,
        "is_compensated": False,
        "overlap_note": "Exact 24 Packets",
        "verdict": "PASSED (12.0L / 24 Pkts)",
        "verdict_level": "pass",
        "breakdown": {"blue_500": 24},
        "snapshot_url": "/snapshots/crate_CR-120000-001.jpg",
        "thumbnail_url": "/snapshots/thumb_CR-120000-001.jpg",
    }
    db1.insert_crate(sid, rec)
    db1.update_shift_totals(sid, 1, 1, 0, 24, 12.0, 528.0, {"blue_500": 1}, {"blue_500": 24})
    db1.insert_alert(sid, {"timestamp": "12:00:01", "message": "Test alert", "level": "info", "crate_id": "CR-120000-001"})
    booth = db1.get_or_init_booth(default_booth)
    booth["loaded"]["blue_500"] = 24
    db1.save_booth(booth)

    # Simulate service restart with fresh ProductionDB instance
    db2 = ProductionDB(db_file)
    restored_shift = db2.get_or_create_active_shift(default_crates, default_pkts)
    assert restored_shift["shift_id"] == sid
    assert restored_shift["total_crates"] == 1
    assert restored_shift["total_liters"] == 12.0
    assert len(db2.get_recent_crates(sid)) == 1
    assert len(db2.get_recent_alerts(sid)) == 1
    assert db2.get_or_init_booth(default_booth)["loaded"]["blue_500"] == 24
    assert len(db2.iter_shift_crates_for_csv(sid)) == 1

    # Verify reset starts a clean shift while keeping old shift archived
    new_shift = db2.start_new_shift(default_crates, default_pkts)
    assert new_shift["shift_id"] > sid
    assert new_shift["total_crates"] == 0
    assert len(db2.get_recent_crates(new_shift["shift_id"])) == 0


def test_conveyor_crate_tracker_anti_duplicate():
    tracker = ConveyorCrateTracker()
    frame = np.full((480, 640, 3), 128, dtype=np.uint8)
    pkt_boxes = np.array(
        [[140 + c * 58, 170 + r * 35, 190 + c * 58, 200 + r * 35] for r in range(4) for c in range(6)],
        dtype=np.float32,
    )
    for idx in range(1, 15):
        cy = 180 + idx * 10
        crate = np.array([[120, cy - 80, 520, cy + 80]], dtype=np.float32)
        shifted_pkts = pkt_boxes.copy()
        shifted_pkts[:, [1, 3]] += (cy - 240)
        boxes = np.vstack([crate, shifted_pkts])
        scores = np.full((len(boxes),), 0.95, dtype=np.float32)
        classes = np.array([0] + [2] * 24, dtype=int)
        tracker.motion_detector.current_state = ConveyorState.MOVING
        tracker.update(frame, boxes, scores, classes)

    assert tracker.lifetime_crates_counted == 1
    assert tracker.lifetime_packets_counted == 24


def test_stationary_crate_falls_back_to_belt_optical_flow():
    import cv2

    det = ConveyorMotionDetector(speed_threshold=1.2, history_len=10)
    h, w = 720, 1280
    for step in range(10):
        frame = np.full((h, w, 3), 20, dtype=np.uint8)
        shift = step * 6
        for y in range(210, 500, 64):
            for x in range(0, w, 48):
                sx = (x + shift) % w
                cv2.rectangle(frame, (sx, y), (min(w - 1, sx + 20), min(h - 1, y + 24)), (225, 225, 225), -1)
        state = det.update(frame, [0.0], dt=1.0 / 25.0, crate_vectors=[(0.0, 0.0)])
        if step >= 4:
            assert state == ConveyorState.MOVING

    det_stopped = ConveyorMotionDetector(speed_threshold=1.2, history_len=10)
    static_frame = np.full((h, w, 3), 20, dtype=np.uint8)
    for y in range(210, 500, 64):
        for x in range(0, w, 48):
            cv2.rectangle(static_frame, (x, y), (min(w - 1, x + 20), min(h - 1, y + 24)), (225, 225, 225), -1)
    for step in range(10):
        state = det_stopped.update(static_frame, [0.0], dt=1.0 / 25.0, crate_vectors=[(0.0, 0.0)])
        if step >= 4:
            assert state == ConveyorState.STOPPED
