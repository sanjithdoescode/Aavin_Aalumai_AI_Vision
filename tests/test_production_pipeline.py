"""Automated production pipeline tests for Aavin Vision AI."""

from __future__ import annotations

import os
from pathlib import Path
import sys
import tempfile
import time

import numpy as np

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "web_dashboard"))
sys.path.insert(0, str(PROJECT_ROOT / "scripts"))

from db import ProductionDB
from conveyor_crate_tracker import ConveyorCrateTracker, ConveyorState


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


def test_kalman_hungarian_tracking_no_id_swaps(monkeypatch):
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    reg = app.CrateAccuracyRegulator()
    img_w, img_h = 1280, 720

    # Simulate 2 crates moving horizontally across the belt without ID swaps
    track_ids_c1 = []
    track_ids_c2 = []
    for step in range(15):
        x1 = 900 - step * 35
        x2 = x1 + 320
        c1 = {
            "bbox": [x1, 150, min(1280, x2), 550],
            "raw_bbox": [x1, 150, x2, 550],
            "center": ((x1 + min(1280, x2)) / 2.0, 350.0),
            "variant_counts": {"blue_500": 24},
            "weighted_variants": {"blue_500": 21.5},
            "total_optical_packets": 24,
            "is_explicit_box": True,
        }
        crates = [c1]
        if step >= 5:
            bx1 = 1050 - (step - 5) * 35
            bx2 = bx1 + 220
            c2 = {
                "bbox": [bx1, 160, min(1280, bx2), 540],
                "raw_bbox": [bx1, 160, bx2, 540],
                "center": ((bx1 + min(1280, bx2)) / 2.0, 350.0),
                "variant_counts": {"red_1000": 12},
                "weighted_variants": {"red_1000": 11.0},
                "total_optical_packets": 12,
                "is_explicit_box": True,
            }
            crates.append(c2)

        out, _disps, _vecs = reg.update_and_regulate(crates, img_w, img_h, axis_hint="horizontal")
        track_ids_c1.append(out[0]["track_id"])
        if len(out) > 1:
            track_ids_c2.append(out[1]["track_id"])

    assert len(set(track_ids_c1)) == 1
    assert len(set(track_ids_c2)) == 1
    assert track_ids_c1[0] != track_ids_c2[0]


def test_direct_optical_capacity_mode():
    import app

    verif, exp, comp, _ = app.resolve_crate_capacity("blue_500", 22, strict_mode=False)
    assert (verif, exp, comp) == (22, 24, False)

    verif_s, exp_s, comp_s, _ = app.resolve_crate_capacity("blue_500", 22, strict_mode=True)
    assert (verif_s, exp_s, comp_s) == (22, 24, False)

    verif_full, exp_full, comp_full, _ = app.resolve_crate_capacity("blue_500", 24)
    assert (verif_full, exp_full, comp_full) == (24, 24, False)

    # 200ml automatically resolves to 60 packets once detected
    verif_200, exp_200, comp_200, _ = app.resolve_crate_capacity("blue_200", 25)
    assert (verif_200, exp_200, comp_200) == (60, 60, True)

    verif_200_low, exp_200_low, comp_200_low, _ = app.resolve_crate_capacity("blue_200", 12)
    assert (verif_200_low, exp_200_low, comp_200_low) == (60, 60, True)

    verif_200_exact, exp_200_exact, comp_200_exact, _ = app.resolve_crate_capacity("blue_200", 60)
    assert (verif_200_exact, exp_200_exact, comp_200_exact) == (60, 60, False)

    verif_200_empty, exp_200_empty, comp_200_empty, _ = app.resolve_crate_capacity("blue_200", 0)
    assert (verif_200_empty, exp_200_empty, comp_200_empty) == (0, 60, False)


def test_nms_and_async_snapshot_retention(tmp_path: Path):
    import app

    # NMS check
    b = np.array([[10, 10, 60, 60], [12, 12, 62, 62], [100, 100, 150, 150], [0, 0, 1200, 700]], dtype=np.float32)
    s = np.array([0.92, 0.78, 0.88, 0.80], dtype=np.float32)
    c = np.array([2, 4, 2, 0], dtype=int)
    pb, ps, pc = app.ai_engine._postprocess_detections(b, s, c, 1280, 720, 0.40, 0.28)
    assert pc.tolist() == [2, 2, 0]

    # Async snapshot writer + retention pruner
    writer = app.AsyncSnapshotWriter(tmp_path, max_age_days=7, max_bytes=1024 * 1024)
    dummy = np.zeros((240, 320, 3), dtype=np.uint8)
    snap = tmp_path / "crate_test.jpg"
    thumb = tmp_path / "thumb_test.jpg"
    writer.enqueue(snap, thumb, dummy)
    time.sleep(0.3)
    writer.stop()
    assert snap.exists() and thumb.exists()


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


def test_adjacent_merged_crates_separation():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    worker = app.VideoCameraStream.__new__(app.VideoCameraStream)
    img_w, img_h = 1280, 720
    # Synthetic frame with two crates and a dark divider wall around x=640
    frame = np.full((img_h, img_w, 3), 180, dtype=np.uint8)
    frame[140:560, 634:646] = 25

    # One merged giant Orange_Crater box spanning both crates (x=200..1080)
    merged_crate = np.array([[200, 140, 1080, 560]], dtype=np.float32)
    left_pkts = np.array(
        [[220 + c * 64, 170 + r * 85, 276 + c * 64, 245 + r * 85] for r in range(4) for c in range(6)],
        dtype=np.float32,
    )
    right_pkts = np.array(
        [[660 + c * 64, 170 + r * 85, 716 + c * 64, 245 + r * 85] for r in range(4) for c in range(6)],
        dtype=np.float32,
    )
    boxes = np.vstack([merged_crate, left_pkts, right_pkts])
    scores = np.full((len(boxes),), 0.92, dtype=np.float32)
    classes = np.array([1] + [2] * 48, dtype=int)

    crates = worker._segment_crates_and_packets(
        boxes,
        scores,
        classes,
        img_w,
        img_h,
        axis_hint="horizontal",
        ref_w=440.0,
        ref_h=420.0,
        raw_frame_bgr=frame,
    )
    assert len(crates) == 2
    assert sorted(c["total_optical_packets"] for c in crates) == [24, 24]


def test_partial_entry_crate_stays_scanning_no_premature_underfill():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    reg = app.CrateAccuracyRegulator()
    img_w, img_h = 1280, 720

    # 1. Calibrate reference crate width (~440px) with a clean full crate in ROI
    for _ in range(4):
        full_crate = [{
            "bbox": [420, 150, 860, 570],
            "raw_bbox": [420, 150, 860, 570],
            "center": (640.0, 360.0),
            "variant_counts": {"blue_500": 24},
            "weighted_variants": {"blue_500": 22.0},
            "total_optical_packets": 24,
            "is_explicit_box": True,
        }]
        reg.update_and_regulate(full_crate, img_w, img_h, axis_hint="horizontal")

    assert reg.ref_crate_w is not None and 430.0 <= reg.ref_crate_w <= 450.0

    # 2. New crate partially enters from the right edge (only 12 packets visible, clipped/undersized)
    for step in range(4):
        x1 = 1000 - step * 15
        partial = [{
            "bbox": [x1, 150, 1272, 570],
            "raw_bbox": [x1, 150, 1272, 570],
            "center": ((x1 + 1272) / 2.0, 360.0),
            "variant_counts": {"blue_500": 12},
            "weighted_variants": {"blue_500": 11.0},
            "total_optical_packets": 12,
            "is_explicit_box": True,
        }]
        out, _, _ = reg.update_and_regulate(partial, img_w, img_h, axis_hint="horizontal")
        assert out[0]["is_scanning"] is True
        assert out[0]["in_roi"] is False
        assert out[0]["in_center_gate"] is False
        assert out[0]["compensation_type"] == "SCANNING"

    # 3. Once fully inside safe margins with all 24 packets, it inspects and locks cleanly
    for _ in range(6):
        entered = [{
            "bbox": [430, 150, 870, 570],
            "raw_bbox": [430, 150, 870, 570],
            "center": (650.0, 360.0),
            "variant_counts": {"blue_500": 24},
            "weighted_variants": {"blue_500": 22.0},
            "total_optical_packets": 24,
            "is_explicit_box": True,
        }]
        out, _, _ = reg.update_and_regulate(entered, img_w, img_h, axis_hint="horizontal")

    assert out[0]["is_scanning"] is False
    assert out[0]["in_roi"] is True
    assert out[0]["in_center_gate"] is True
    assert out[0]["verified_packets"] == 24
    assert out[0]["compensation_type"] == "EXACT_OPTICAL"
