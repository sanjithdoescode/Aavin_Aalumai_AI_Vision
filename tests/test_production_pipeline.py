"""Automated production pipeline tests for Aavin Vision AI."""

from __future__ import annotations

import atexit
import io
import os
from pathlib import Path
import sqlite3
import sys
import tempfile
import threading
import time

if "AAVIN_DATA_DIR" not in os.environ:
    _fallback_test_dir = tempfile.TemporaryDirectory(prefix="aavin_test_data_")
    atexit.register(_fallback_test_dir.cleanup)
    os.environ["AAVIN_DATA_DIR"] = _fallback_test_dir.name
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
from performance import LatestFrame, read_bgr_frame


def test_live_frame_handoff_skips_old_frames_and_resets_on_reconnect():
    reader = LatestFrame()
    image = np.zeros((2, 3, 3), dtype=np.uint8)
    waiter_started = threading.Event()
    received = []

    def wait_for_frame():
        waiter_started.set()
        received.append(reader.wait(0, timeout=1))

    waiter = threading.Thread(target=wait_for_frame)
    waiter.start()
    assert waiter_started.wait(1)
    reader.publish(image, 2.0)
    waiter.join(1)
    assert received[0].image is image
    assert received[0].captured_at == 2.0
    reader.publish(image, 3.0)
    reader.publish(image, 4.0)
    assert reader.wait(1, timeout=0).sequence == 3
    assert reader.wait(3, timeout=0) is None
    reader.reconnect()
    assert reader.wait(0, timeout=0) is None
    reader.publish(image, 5.0)
    assert reader.wait(3, timeout=0).epoch == 1
    reader.close()
    assert reader.wait(0, timeout=0) is None


def test_raw_video_handoff_keeps_frame_boundaries():
    class PartialPipe(io.BytesIO):
        def readinto(self, view):
            return super().readinto(view[:4])

    pipe = PartialPipe(bytes(range(18)))
    assert read_bgr_frame(pipe, 2, 2).ravel().tolist() == list(range(12))
    assert read_bgr_frame(pipe, 2, 2) is None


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


def test_auto_inspection_retries_a_failed_commit(monkeypatch):
    import app

    stream = app.VideoCameraStream(start_capture=False)
    stream.source_type = "cctv"
    marked = []
    monkeypatch.setattr(stream.accuracy_regulator, "mark_logged", marked.append)
    monkeypatch.setattr(app.state, "last_logged_time", 0.0)
    attempts = []

    def save(summary, _frame):
        attempts.append(summary["active_track_id"])
        if len(attempts) == 1:
            raise sqlite3.OperationalError("temporarily unavailable")

    monkeypatch.setattr(stream, "log_crate", save)
    frame = np.zeros((2, 2, 3), dtype=np.uint8)
    exit_summary = {
        "has_crate": True,
        "active_track_id": 5,
        "active_is_logged": False,
        "active_crate_center": [1210.0, 360.0],
        "dominant_id": "red_1000",
        "verified_packets": 12,
        "total_packets": 12,
    }
    summary = {"has_crate": False, "exited_crates": [exit_summary]}
    stream._handle_crate_lifecycle(summary, frame, now=1.0)
    assert marked == []
    assert app.state.last_logged_time == 0.0
    stream._handle_crate_lifecycle(summary, frame, now=1.02)
    assert attempts == [5, 5]
    assert marked == [5]
    assert app.state.last_logged_time == 1.02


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
    tied_boxes = np.array([[0, 0, 3, 2], [0, 0, 3, 2], [1, 0, 4, 2]], dtype=np.float32)
    assert app.ai_engine._nms_indices(tied_boxes, np.ones(3), 0.5).tolist() == [0, 2]

    # The inspection worker acknowledges only a complete full/thumbnail pair.
    writer = app.InspectionWriter(tmp_path, max_age_days=7, max_bytes=1024 * 1024)
    dummy = np.zeros((240, 320, 3), dtype=np.uint8)
    snap = tmp_path / "crate_test.jpg"
    thumb = tmp_path / "thumb_test.jpg"
    writer.save("test", dummy)
    writer.stop()
    assert snap.exists() and thumb.exists()
    assert not list(tmp_path.glob("*.partial"))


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


def _make_teammate_frame_detections(x1: int, x2: int, n_pkts: int, y1: int = 160, y2: int = 540):
    crate_box = np.array([[max(0, x1), y1, min(1280, x2), y2]], dtype=np.float32)
    pkt_boxes = []
    for i in range(n_pkts):
        col = i % 2
        row = i // 2
        px1 = max(0, x1 + 18 + col * max(20, (x2 - x1 - 36) // 2))
        px2 = min(1280, px1 + 75)
        py1 = y1 + 15 + row * 56
        py2 = py1 + 48
        pkt_boxes.append([px1, py1, px2, py2])
    if pkt_boxes:
        boxes = np.vstack([crate_box, np.array(pkt_boxes, dtype=np.float32)])
        scores = np.full((len(boxes),), 0.90, dtype=np.float32)
        classes = np.array([1] + [4] * n_pkts, dtype=int)
    else:
        boxes = crate_box
        scores = np.array([0.90], dtype=np.float32)
        classes = np.array([1], dtype=int)
    return boxes, scores, classes


def test_exit_only_logging_waits_for_full_pass_and_ramp_up(monkeypatch):
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    stream = app.VideoCameraStream(start_capture=False)
    stream.source_type = "cctv"
    # Even if optical flow claims vertical on an empty belt, CCTV horizontal lock prevents edge clipping bypass
    if stream.motion_detector is not None:
        stream.motion_detector.dominant_axis = "vertical"

    logged = []
    monkeypatch.setattr(app.state, "auto_log_enabled", True)
    monkeypatch.setattr(app.state, "error_correction_enabled", False)
    monkeypatch.setattr(app.state, "last_logged_time", 0.0)
    monkeypatch.setattr(stream, "log_crate", lambda s, f: logged.append((s, f.copy())))

    img_h, img_w = 720, 1280
    blank = np.full((img_h, img_w, 3), 120, dtype=np.uint8)

    # 1. Partial left-edge entry with low packet count (must stay scanning and never log)
    for step in range(8):
        x1 = 0
        x2 = 200 + step * 18
        boxes, scores, classes = _make_teammate_frame_detections(x1, x2, n_pkts=min(4, 1 + step // 2))
        ann, res = stream._process_detections(blank.copy(), boxes, scores, classes, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=10.0 + step * 0.03)
        assert stream.accuracy_regulator.motion_axis == "horizontal"
        assert logged == []

    # 2. Enters ROI and ramps up 6 -> 8 -> 10 -> 11 -> 12 across central pass (must STILL NOT log mid-frame)
    ramp_counts = [6, 7, 8, 9, 10, 10, 11, 11, 11, 12, 12, 12, 12, 12, 12, 12, 11, 12]
    for step, cnt in enumerate(ramp_counts):
        x1 = 160 + step * 35
        x2 = x1 + 340
        boxes, scores, classes = _make_teammate_frame_detections(x1, x2, n_pkts=cnt)
        ann, res = stream._process_detections(blank.copy(), boxes, scores, classes, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=11.0 + step * 0.03)
        assert logged == [], f"Crate logged prematurely mid-frame at step {step} (x1={x1}, x2={x2})"

    # 3. Exits on right edge (clipped right side with fewer packets visible) -> still waits until cleared
    for step in range(4):
        x1 = 860 + step * 65
        x2 = min(1280, x1 + 340)
        boxes, scores, classes = _make_teammate_frame_detections(x1, x2, n_pkts=max(2, 10 - step * 3))
        ann, res = stream._process_detections(blank.copy(), boxes, scores, classes, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=12.0 + step * 0.03)
        assert logged == []

    # 4. Tray has exited the frame (empty belt for 3 frames) -> logs exactly once with full 12/12 PASSED
    empty_b = np.empty((0, 4), dtype=np.float32)
    empty_s = np.empty((0,), dtype=np.float32)
    empty_c = np.empty((0,), dtype=int)
    for step in range(4):
        ann, res = stream._process_detections(blank.copy(), empty_b, empty_s, empty_c, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=13.0 + step * 0.03)

    assert len(logged) == 1
    log_summary, _snap = logged[0]
    assert log_summary["dominant_id"] == "red_1000"
    assert log_summary["verified_packets"] == 12
    assert log_summary["verdict_level"] == "pass"
    assert log_summary["breakdown"] == {"red_1000": 12}


def test_sustained_peak_rejects_single_frame_spike_on_underfill(monkeypatch):
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    stream = app.VideoCameraStream(start_capture=False)
    stream.source_type = "cctv"
    logged = []
    monkeypatch.setattr(app.state, "auto_log_enabled", True)
    monkeypatch.setattr(app.state, "error_correction_enabled", False)
    monkeypatch.setattr(app.state, "last_logged_time", 0.0)
    monkeypatch.setattr(stream, "log_crate", lambda s, f: logged.append(s))

    blank = np.full((720, 1280, 3), 120, dtype=np.uint8)
    counts = [11, 11, 11, 11, 11, 12, 11, 11, 11, 11, 11, 11, 11, 11]
    for step, cnt in enumerate(counts):
        x1 = 150 + step * 50
        x2 = x1 + 340
        boxes, scores, classes = _make_teammate_frame_detections(x1, x2, n_pkts=cnt)
        ann, res = stream._process_detections(blank.copy(), boxes, scores, classes, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=20.0 + step * 0.03)

    empty_b = np.empty((0, 4), dtype=np.float32)
    empty_s = np.empty((0,), dtype=np.float32)
    empty_c = np.empty((0,), dtype=int)
    for step in range(4):
        ann, res = stream._process_detections(blank.copy(), empty_b, empty_s, empty_c, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=21.0 + step * 0.03)

    assert len(logged) == 1
    assert logged[0]["verified_packets"] == 11
    assert logged[0]["verdict_level"] == "defect"


def test_two_simultaneous_trays_both_log_on_exit_without_dropping(monkeypatch):
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    stream = app.VideoCameraStream(start_capture=False)
    stream.source_type = "cctv"
    logged = []
    monkeypatch.setattr(app.state, "auto_log_enabled", True)
    monkeypatch.setattr(app.state, "error_correction_enabled", False)
    monkeypatch.setattr(app.state, "last_logged_time", 0.0)
    monkeypatch.setattr(stream, "log_crate", lambda s, f: logged.append(s))

    blank = np.full((720, 1280, 3), 120, dtype=np.uint8)

    # Tray A (TeaMate 12/12) traverses while Tray B (10/12 underfilled) enters behind it and takes over center active_crate
    for step in range(34):
        ax1 = 120 + step * 35
        ax2 = ax1 + 320
        all_b, all_s, all_c = [], [], []
        if ax1 < 1230:
            ba, sa, ca = _make_teammate_frame_detections(ax1, ax2, n_pkts=12 if ax2 <= 1220 else 4)
            all_b.append(ba)
            all_s.append(sa)
            all_c.append(ca)
        if step >= 10:
            bx1 = 120 + (step - 10) * 35
            bx2 = bx1 + 320
            if bx1 < 1230:
                bb, sb, cb = _make_teammate_frame_detections(bx1, bx2, n_pkts=10 if bx2 <= 1220 else 4)
                all_b.append(bb)
                all_s.append(sb)
                all_c.append(cb)

        if all_b:
            boxes = np.vstack(all_b)
            scores = np.concatenate(all_s)
            classes = np.concatenate(all_c)
        else:
            boxes = np.empty((0, 4), dtype=np.float32)
            scores = np.empty((0,), dtype=np.float32)
            classes = np.empty((0,), dtype=int)

        ann, res = stream._process_detections(blank.copy(), boxes, scores, classes, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=30.0 + step * 0.03)

    empty_b = np.empty((0, 4), dtype=np.float32)
    empty_s = np.empty((0,), dtype=np.float32)
    empty_c = np.empty((0,), dtype=int)
    for step in range(5):
        ann, res = stream._process_detections(blank.copy(), empty_b, empty_s, empty_c, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=32.0 + step * 0.03)

    assert len(logged) == 2
    assert [r["verified_packets"] for r in logged] == [12, 10]
    assert logged[0]["verdict_level"] == "pass"
    assert logged[1]["verdict_level"] == "defect"


def test_crate_sized_packet_hallucination_rejected():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    worker = app.VideoCameraStream.__new__(app.VideoCameraStream)
    img_w, img_h = 1280, 720
    crate = np.array([[220, 140, 560, 460]], dtype=np.float32)
    # Single crate-spanning Red_Packet hallucination (~85% of crate) must be dropped
    giant_pkt = np.array([[235, 155, 545, 445]], dtype=np.float32)
    boxes = np.vstack([crate, giant_pkt])
    scores = np.array([0.85, 0.51], dtype=np.float32)
    classes = np.array([1, 4], dtype=int)

    crates = worker._segment_crates_and_packets(boxes, scores, classes, img_w, img_h, axis_hint="horizontal")
    assert len(crates) == 1
    assert crates[0]["total_optical_packets"] == 0

    # Real 1L TeaMate packets inside the same crate (~140x48 each) must be preserved
    t_boxes, t_scores, t_classes = _make_teammate_frame_detections(220, 560, n_pkts=12, y1=140, y2=460)
    crates_real = worker._segment_crates_and_packets(t_boxes, t_scores, t_classes, img_w, img_h, axis_hint="horizontal")
    assert len(crates_real) == 1
    assert crates_real[0]["total_optical_packets"] == 12


def test_enhance_crate_crop_adaptive_trigger():
    import app

    # Well-exposed crop should remain untouched
    normal_crop = np.full((120, 120, 3), 120, dtype=np.uint8)
    out_norm, did_norm = app.enhance_crate_crop_for_inference(normal_crop)
    assert did_norm is False
    assert out_norm is normal_crop

    # Overexposed crop (dark rim + bright glare interior) should trigger highlight compression + CLAHE
    glare_crop = np.full((120, 120, 3), 235, dtype=np.uint8)
    glare_crop[:10, :] = 60
    glare_crop[-10:, :] = 60
    glare_crop[30:90, 30:90] = 250
    out_glare, did_glare = app.enhance_crate_crop_for_inference(glare_crop)
    assert did_glare is True
    assert out_glare.shape == glare_crop.shape
    assert float(out_glare.std()) > float(glare_crop.std())


def test_two_stage_crate_crop_refinement_and_upper_cluster_consensus():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    class StubEngine:
        in_w = 544
        in_h = 544

        def __init__(self):
            self.calls = []

        def predict_bgr(self, img, conf_thresh):
            self.calls.append((img.shape, float(conf_thresh)))
            # Emit 24 Gold (Yellow_Packet=6) boxes in 544x544 crop coordinates
            pkt_boxes = [
                [40 + c * 78, 40 + r * 115, 108 + c * 78, 145 + r * 115]
                for r in range(4)
                for c in range(6)
            ]
            return (
                np.array(pkt_boxes, dtype=np.float32),
                np.full((24,), 0.48, dtype=np.float32),
                np.full((24,), 6, dtype=int),
            )

    stub = StubEngine()
    frame = np.full((720, 1280, 3), 230, dtype=np.uint8)
    # Pass 1 detected one small crate (340x320) with 1 crate-sized Red_Packet hallucination
    p1_boxes = np.array([[500, 140, 840, 460], [515, 155, 825, 445]], dtype=np.float32)
    p1_scores = np.array([0.82, 0.44], dtype=np.float32)
    p1_classes = np.array([1, 4], dtype=int)

    out_b, out_s, out_c = app.VideoCameraStream._refine_small_crates(
        frame, p1_boxes, p1_scores, p1_classes, 0.40, engine=stub
    )
    assert len(stub.calls) == 1
    assert stub.calls[0][0] == (544, 544, 3)
    assert stub.calls[0][1] == pytest.approx(0.36)
    assert int(np.sum(out_c == 1)) == 1
    assert int(np.sum(out_c == 6)) == 24
    assert int(np.sum(out_c == 4)) == 0
    # Mapped coordinates must fall strictly inside the full-frame crate region
    pkt_b = out_b[out_c == 6]
    assert float(pkt_b[:, 0].min()) >= 500.0 and float(pkt_b[:, 2].max()) <= 840.0

    # Edge-clipped crates and clean 1L (Red_Packet >= 10) crates must skip Pass 2
    stub_skip = StubEngine()
    edge_b = np.array([[5, 140, 345, 460]], dtype=np.float32)
    app.VideoCameraStream._refine_small_crates(
        frame, edge_b, np.array([0.85], dtype=np.float32), np.array([1], dtype=int), 0.40, engine=stub_skip
    )
    assert stub_skip.calls == []

    r1l_b, r1l_s, r1l_c = _make_teammate_frame_detections(450, 790, n_pkts=12, y1=140, y2=460)
    app.VideoCameraStream._refine_small_crates(frame, r1l_b, r1l_s, r1l_c, 0.40, engine=stub_skip)
    assert stub_skip.calls == []

    # Close-up full-frame crate (>= 65% width & height) must skip Pass 2
    stub_full = StubEngine()
    big_b = np.array([[40, 20, 1220, 700]], dtype=np.float32)
    big_s = np.array([0.90], dtype=np.float32)
    big_c = np.array([1], dtype=int)
    app.VideoCameraStream._refine_small_crates(frame, big_b, big_s, big_c, 0.40, engine=stub_full)
    assert stub_full.calls == []

    # Consensus should promote a split upper cluster [22, 23, 24, 23, 22] over glare-zone [7, 7, 7, 8, 8, 8]
    reg = app.CrateAccuracyRegulator()
    tr = app.CrateTrackRecord(track_id=1, bbox=[500, 140, 840, 460], center=(670.0, 300.0))
    for i, cnt in enumerate([7, 7, 7, 8, 8, 8, 22, 23, 24, 23, 22]):
        is_glare = cnt < 10
        tr.roi_observations.append({
            "raw_count": cnt,
            "variant_counts_weighted": {"red_500" if is_glare else "gold_500": float(cnt) * 0.4},
            "variant_counts": {"red_500" if is_glare else "gold_500": cnt},
            "cx_norm": 0.30 + i * 0.04,
            "cy_norm": 0.42,
            "conf_sum": float(cnt) * 0.4,
        })
    res = reg._compute_pass_consensus(tr)
    assert res["dominant_id"] == "gold_500"
    assert res["verified_packets"] in (22, 23)


def test_consensus_mode_rejects_v3_transient_overfill_spikes():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    reg = app.CrateAccuracyRegulator()
    reg.motion_axis = "horizontal"
    tr = app.CrateTrackRecord(track_id=2, bbox=[420, 150, 820, 520], center=(620.0, 335.0))
    # 10 clean frames of 24 vs 3 frames of 25 and 3 frames of 26 -> mode must select 24
    for i, cnt in enumerate([24] * 10 + [25] * 3 + [26] * 3):
        tr.roi_observations.append({
            "raw_count": cnt,
            "variant_counts_weighted": {"blue_500": float(cnt) * 0.72},
            "variant_counts": {"blue_500": cnt},
            "cx_norm": 0.30 + (i % 8) * 0.05,
            "cy_norm": 0.46,
            "conf_sum": float(cnt) * 0.72,
        })
    res = reg._compute_pass_consensus(tr)
    assert res["dominant_id"] == "blue_500"
    assert res["verified_packets"] == 24
    assert res["compensation_type"] == "EXACT_OPTICAL"

    # Genuine sustained overfill (>= 25% of frames) must still report OVERFILLED
    tr_real_over = app.CrateTrackRecord(track_id=20, bbox=[420, 150, 820, 520], center=(620.0, 335.0))
    for i, cnt in enumerate([25] * 12 + [24] * 4):
        tr_real_over.roi_observations.append({
            "raw_count": cnt,
            "variant_counts_weighted": {"blue_500": float(cnt) * 0.72},
            "variant_counts": {"blue_500": cnt},
            "cx_norm": 0.30 + (i % 8) * 0.05,
            "cy_norm": 0.46,
            "conf_sum": float(cnt) * 0.72,
        })
    res_over = reg._compute_pass_consensus(tr_real_over)
    assert res_over["dominant_id"] == "blue_500"
    assert res_over["verified_packets"] == 25
    assert res_over["compensation_type"] == "OVERFILLED"


def test_blue_200_stray_detections_do_not_hijack_other_crates():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    reg = app.CrateAccuracyRegulator()
    reg.motion_axis = "horizontal"

    # Case 1: 12-packet Red 1L crate with 1 stray blue_200 box in 3 frames must stay red_1000 (12 pkts)
    tr_red = app.CrateTrackRecord(track_id=3, bbox=[420, 150, 820, 520], center=(620.0, 335.0))
    for i in range(10):
        vc = {"red_1000": 11, "blue_200": 1} if i < 3 else {"red_1000": 12}
        vw = {"red_1000": 10.5, "blue_200": 0.4} if i < 3 else {"red_1000": 11.4}
        tr_red.roi_observations.append({
            "raw_count": 12,
            "variant_counts_weighted": vw,
            "variant_counts": vc,
            "cx_norm": 0.30 + i * 0.04,
            "cy_norm": 0.46,
            "conf_sum": float(sum(vw.values())),
        })
    res_red = reg._compute_pass_consensus(tr_red)
    assert res_red["dominant_id"] == "red_1000"
    assert res_red["verified_packets"] == 12

    # Case 2: 24-packet blue_500 crate with 2 stray blue_200 boxes in 2 frames must stay blue_500 (24 pkts)
    tr_b500 = app.CrateTrackRecord(track_id=4, bbox=[420, 150, 820, 520], center=(620.0, 335.0))
    for i in range(10):
        vc = {"blue_500": 22, "blue_200": 2} if i < 2 else {"blue_500": 24}
        vw = {"blue_500": 17.6, "blue_200": 0.85} if i < 2 else {"blue_500": 19.2}
        tr_b500.roi_observations.append({
            "raw_count": 24,
            "variant_counts_weighted": vw,
            "variant_counts": vc,
            "cx_norm": 0.30 + i * 0.04,
            "cy_norm": 0.46,
            "conf_sum": float(sum(vw.values())),
        })
    res_b500 = reg._compute_pass_consensus(tr_b500)
    assert res_b500["dominant_id"] == "blue_500"
    assert res_b500["verified_packets"] == 24

    # Case 3: Genuine blue_200 crate (even with partial blue_500 confusion) resolves to 60 packets
    tr_b200 = app.CrateTrackRecord(track_id=5, bbox=[420, 150, 820, 520], center=(620.0, 335.0))
    for i in range(10):
        vc = {"blue_200": 16, "blue_500": 6}
        vw = {"blue_200": 12.8, "blue_500": 3.6}
        tr_b200.roi_observations.append({
            "raw_count": 22,
            "variant_counts_weighted": vw,
            "variant_counts": vc,
            "cx_norm": 0.30 + i * 0.04,
            "cy_norm": 0.46,
            "conf_sum": float(sum(vw.values())),
        })
    res_b200 = reg._compute_pass_consensus(tr_b200)
    assert res_b200["dominant_id"] == "blue_200"
    assert res_b200["verified_packets"] == 60
    assert res_b200["variant_counts"] == {"blue_200": 60}


def test_cuda_nv12_to_bgr_and_headless_process_detections():
    import app
    import cv2
    import torch
    from performance import CudaNv12ToBgrConverter

    if torch.cuda.is_available():
        w, h = 64, 48
        conv = CudaNv12ToBgrConverter(torch, w, h)
        # Neutral mid-gray limited-range NV12 (Y=126, U=128, V=128) -> ~128 gray BGR
        y = np.full((h, w), 126, dtype=np.uint8)
        uv = np.full((h // 2, w // 2, 2), 128, dtype=np.uint8)
        bgr = conv.convert(y, uv, full_range=False)
        assert bgr.shape == (h, w, 3) and bgr.dtype == np.uint8
        ref = cv2.cvtColorTwoPlane(y, uv, cv2.COLOR_YUV2BGR_NV12)
        assert float(np.abs(bgr.astype(int) - ref.astype(int)).mean()) <= 2.0

        # Full-range white (Y=255, U=128, V=128) -> (255, 255, 255)
        y_w = np.full((h, w), 255, dtype=np.uint8)
        bgr_w = conv.convert(y_w, uv, full_range=True)
        assert int(bgr_w.min()) >= 254

    os.environ["AAVIN_DISABLE_CAPTURE_START"] = "1"
    stream = app.VideoCameraStream(start_capture=False)
    frame = np.full((120, 160, 3), 42, dtype=np.uint8)
    empty_b = np.empty((0, 4), dtype=np.float32)
    empty_s = np.empty((0,), dtype=np.float32)
    empty_c = np.empty((0,), dtype=int)
    out_frame, summary = stream._process_detections(
        frame, empty_b, empty_s, empty_c, 25.0, 6.0, raw_frame_bgr=frame, draw_overlay=False,
    )
    assert out_frame is frame
    assert np.all(frame == 42)
    assert summary["has_crate"] is False


def test_smart_dedup_preserves_shingled_and_suppresses_duplicates():
    import app

    # Two tightly shingled 500ml packets overlapping by IoU ~ 0.50 (both valid!)
    p1 = [100.0, 100.0, 170.0, 160.0]  # 70x60 = 4200
    p2 = [115.0, 100.0, 185.0, 160.0]  # inter = 55x60 = 3300; union = 5100 -> IoU = 0.647 too close!
    # Use shift=22 => inter = 48x60 = 2880; union = 4200+4200-2880 = 5520 -> IoU = 0.5217 (< 0.58)
    p2 = [122.0, 100.0, 192.0, 160.0]
    # True duplicate on p1 (IoU ~ 0.78 >= 0.58)
    p1_dup = [103.0, 102.0, 172.0, 162.0]
    # Nested fragment inside p2 (IoMin >= 0.80)
    p2_frag = [132.0, 110.0, 168.0, 148.0]
    # Oversized hallucination spanning ~2.5x normal area with low score < 0.72
    p_huge = [240.0, 100.0, 355.0, 190.0]  # 115x90 = 10350 (> 2.4x median 4200)
    # Normal separate packet
    p3 = [200.0, 100.0, 270.0, 160.0]

    boxes = np.array([p1, p2, p1_dup, p2_frag, p_huge, p3], dtype=np.float32)
    scores = np.array([0.85, 0.82, 0.52, 0.45, 0.55, 0.88], dtype=np.float32)
    classes = np.array([2, 2, 2, 2, 2, 2], dtype=int)

    kb, ks, kc = app.AIModelEngine._dedup_packets(boxes, scores, classes)
    assert len(kb) == 3
    kept_x1 = sorted(kb[:, 0].tolist())
    assert kept_x1 == [100.0, 122.0, 200.0]


def test_consensus_overfill_dominance_guard():
    import app

    reg = app.CrateAccuracyRegulator()
    tr_mode24 = app.CrateTrackRecord(
        track_id=1,
        kf=app.KalmanBoxTracker([400, 150, 840, 570]),
        bbox=[400, 150, 840, 570],
        center=(620.0, 360.0),
    )
    # Dominant exact 24 (40 frames) vs spurious 25 (18 frames ~ 31%): must stay 24
    for i in range(58):
        cnt = 25 if i < 18 else 24
        tr_mode24.roi_observations.append({
            "raw_count": cnt,
            "variant_counts_weighted": {"blue_500": float(cnt) * 0.9},
            "variant_counts": {"blue_500": cnt},
            "cx_norm": 0.5,
            "cy_norm": 0.5,
            "conf_sum": float(cnt) * 0.85,
        })
    res = reg._compute_pass_consensus(tr_mode24, error_correction=False)
    assert res["verified_packets"] == 24
    assert res["compensation_type"] == "EXACT_OPTICAL"


def test_horizontal_axis_hysteresis_and_clipped_crate_roi():
    import app

    reg = app.CrateAccuracyRegulator()
    img_w, img_h = 1280, 720

    # Establish horizontal conveyor motion and reference crate width (~440px)
    for step in range(25):
        cx = 220.0 + step * 35.0
        obs = [{
            "bbox": [cx - 220.0, 160.0, cx + 220.0, 560.0],
            "raw_bbox": [cx - 220.0, 160.0, cx + 220.0, 560.0],
            "center": (cx, 360.0),
            "variant_counts": {"blue_500": 24},
            "weighted_variants": {"blue_500": 22.0},
            "total_optical_packets": 24,
            "is_explicit_box": True,
        }]
        reg.update_and_regulate(obs, img_w, img_h, axis_hint="horizontal")

    assert reg.motion_axis == "horizontal"
    assert reg.ref_crate_w is not None and 420.0 <= reg.ref_crate_w <= 460.0

    # Brief vertical manual nudge (6 frames of larger dy than dx) must NOT flip to vertical
    for step in range(6):
        obs = [{
            "bbox": [400.0, 140.0 + step * 18.0, 840.0, 540.0 + step * 18.0],
            "raw_bbox": [400.0, 140.0 + step * 18.0, 840.0, 540.0 + step * 18.0],
            "center": (620.0, 340.0 + step * 18.0),
            "variant_counts": {"blue_500": 24},
            "weighted_variants": {"blue_500": 22.0},
            "total_optical_packets": 24,
            "is_explicit_box": True,
        }]
        reg.update_and_regulate(obs, img_w, img_h, axis_hint="auto")

    assert reg.motion_axis == "horizontal"

    # Let the earlier horizontal crate disappear before a NEW partial clipped crate enters at the left edge
    for _ in range(reg.max_disappeared + 2):
        reg.update_and_regulate([], img_w, img_h, axis_hint="auto")

    # Clipped entering crate near left border with small width must stay out of ROI & stay SCANNING
    clipped = [{
        "bbox": [10.0, 160.0, 200.0, 560.0],
        "raw_bbox": [10.0, 160.0, 200.0, 560.0],
        "center": (105.0, 360.0),
        "variant_counts": {"blue_500": 0},
        "weighted_variants": {},
        "total_optical_packets": 0,
        "is_explicit_box": True,
    }]
    out, _, _ = reg.update_and_regulate(clipped, img_w, img_h, axis_hint="auto")
    assert out[0]["in_roi"] is False
    assert out[0]["is_scanning"] is True


def test_red_1000_pass2_guard_and_tta_fusion():
    import app

    os.environ["AAVIN_DISABLE_CAPTURE_START"] = "1"
    stream = app.VideoCameraStream(start_capture=False)

    # Stub engine that tries to misclassify 1L red_1000 packets as 20 x red_500 in Pass-2 crop
    class FlipTo500Stub:
        in_w = 544
        in_h = 544
        def __init__(self):
            self.calls = 0
        def predict_bgr(self, crop, conf):
            self.calls += 1
            h, w = crop.shape[:2]
            boxes = []
            for i in range(20):
                px = 20 + (i % 5) * 80
                py = 20 + (i // 5) * 110
                boxes.append([px, py, px + 65, py + 85])
            return (
                np.array(boxes, dtype=np.float32),
                np.full((20,), 0.72, dtype=np.float32),
                np.full((20,), 5, dtype=int),  # 5 = red_500
            )

    crate_box = np.array([[420.0, 140.0, 860.0, 560.0]], dtype=np.float32)
    pkt_boxes = []
    for i in range(12):
        col = i % 2
        row = i // 2
        pkt_boxes.append([440 + col * 190, 155 + row * 62, 610 + col * 190, 210 + row * 62])
    boxes = np.vstack([crate_box, np.array(pkt_boxes, dtype=np.float32)])
    scores = np.array([0.92] + [0.88] * 12, dtype=np.float32)
    classes = np.array([1] + [4] * 12, dtype=int)  # 4 = red_1000

    blank = np.full((720, 1280, 3), 120, dtype=np.uint8)
    stub = FlipTo500Stub()
    out_b, out_s, out_c = stream._refine_small_crates(blank, boxes, scores, classes, stub)
    # 1L crate already has 12 red_1000 packets and must NOT be split into 20 red_500 packets
    assert int(np.sum(out_c == 4)) == 12
    assert int(np.sum(out_c == 5)) == 0

    # Test TTA fusion helper rescues a weak flipped packet matched with a weak orig packet
    ob = np.array([[100.0, 100.0, 170.0, 160.0], [200.0, 100.0, 270.0, 160.0]], dtype=np.float32)
    os_ = np.array([0.85, 0.25], dtype=np.float32)
    oc = np.array([2, 2], dtype=int)
    # In flipped image of width 544, [200..270] becomes [544-270..544-200] = [274..344]
    fb = np.array([[274.0, 100.0, 344.0, 160.0]], dtype=np.float32)
    fs = np.array([0.55], dtype=np.float32)
    fc = np.array([2], dtype=int)
    rb, rs, rc = app.fuse_tta_packet_views(ob, os_, oc, fb, fs, fc, img_w=544, high_conf=0.34, rescue_conf=0.22)
    assert len(rb) == 2


def test_error_correction_tolerance_pass_and_pure_vision_toggle(monkeypatch, tmp_path):
    import app

    # Direct capacity resolution in Pure Vision vs +-1 Precision
    p, exp, comp, desc = app.resolve_crate_capacity("blue_500", 23, error_correction=False)
    assert (p, exp, comp) == (23, 24, False)

    p, exp, comp, desc = app.resolve_crate_capacity("blue_500", 23, error_correction=True)
    assert (p, exp, comp) == (24, 24, True)

    p, exp, comp, _ = app.resolve_crate_capacity("blue_500", 25, error_correction=True)
    assert (p, exp, comp) == (24, 24, True)

    p, exp, comp, _ = app.resolve_crate_capacity("red_1000", 11, error_correction=True)
    assert (p, exp, comp) == (12, 12, True)

    p, exp, comp, _ = app.resolve_crate_capacity("red_1000", 13, error_correction=True)
    assert (p, exp, comp) == (12, 12, True)

    # +-2 and 0 must NEVER pass via error correction
    p, exp, comp, _ = app.resolve_crate_capacity("blue_500", 22, error_correction=True)
    assert (p, exp, comp) == (22, 24, False)
    p, exp, comp, _ = app.resolve_crate_capacity("blue_500", 26, error_correction=True)
    assert (p, exp, comp) == (26, 24, False)
    p, exp, comp, _ = app.resolve_crate_capacity("red_1000", 10, error_correction=True)
    assert (p, exp, comp) == (10, 12, False)
    p, exp, comp, _ = app.resolve_crate_capacity("blue_500", 0, error_correction=True)
    assert (p, exp, comp) == (0, 24, False)

    # End-to-end 11/12 crate with error_correction_enabled = True passes as 12 (raw=11)
    app.camera_stream.stop()
    app.snapshot_writer.stop()
    stream = app.VideoCameraStream(start_capture=False)
    stream.source_type = "cctv"
    logged = []
    monkeypatch.setattr(app.state, "auto_log_enabled", True)
    monkeypatch.setattr(app.state, "error_correction_enabled", True)
    monkeypatch.setattr(app.state, "last_logged_time", 0.0)
    monkeypatch.setattr(stream, "log_crate", lambda s, f: logged.append(s))

    blank = np.full((720, 1280, 3), 120, dtype=np.uint8)
    for step in range(12):
        x1 = 180 + step * 55
        boxes, scores, classes = _make_teammate_frame_detections(x1, x1 + 340, n_pkts=11)
        ann, res = stream._process_detections(blank.copy(), boxes, scores, classes, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=30.0 + step * 0.03)

    empty_b = np.empty((0, 4), dtype=np.float32)
    empty_s = np.empty((0,), dtype=np.float32)
    empty_c = np.empty((0,), dtype=int)
    for step in range(4):
        ann, res = stream._process_detections(blank.copy(), empty_b, empty_s, empty_c, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=31.0 + step * 0.03)

    assert len(logged) == 1
    assert logged[0]["verdict_level"] == "pass"
    assert logged[0]["verified_packets"] == 12
    assert logged[0]["raw_optical_packets"] == 11
    assert logged[0]["is_compensated"] is True
    assert logged[0]["compensation_type"] == "TOLERANCE_PASS"
    assert logged[0]["breakdown"] == {"red_1000": 12}

    # Verify /api/settings toggles error_correction_enabled and persists in DB
    client = app.app.test_client()
    hdrs = {"Authorization": f"Bearer {app.API_TOKEN}"}
    r1 = client.post("/api/settings", json={"error_correction_enabled": False}, headers=hdrs)
    assert r1.status_code == 200
    assert r1.get_json()["settings"]["error_correction_enabled"] is False
    assert app.state.error_correction_enabled is False
    assert app.db.get_setting("error_correction_enabled") == "0"
    assert client.get("/api/stats").get_json()["error_correction_enabled"] is False

    r2 = client.post("/api/settings", json={"error_correction_enabled": True}, headers=hdrs)
    assert r2.status_code == 200
    assert r2.get_json()["settings"]["error_correction_enabled"] is True
    assert app.state.error_correction_enabled is True
    assert app.db.get_setting("error_correction_enabled") == "1"


def test_pass_once_and_move_on_locks_passed_and_shifts_focus(monkeypatch):
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()
    stream = app.VideoCameraStream(start_capture=False)
    stream.source_type = "cctv"
    logged = []
    monkeypatch.setattr(app.state, "auto_log_enabled", True)
    monkeypatch.setattr(app.state, "error_correction_enabled", False)
    monkeypatch.setattr(app.state, "last_logged_time", 0.0)
    monkeypatch.setattr(stream, "log_crate", lambda s, f: logged.append(s))

    blank = np.full((720, 1280, 3), 120, dtype=np.uint8)

    # First crate passes cleanly with 12 red_1000 packets for 7 centered frames -> locks as PASSED
    for step in range(7):
        x1 = 360 + step * 35
        boxes, scores, classes = _make_teammate_frame_detections(x1, x1 + 340, n_pkts=12)
        ann, res = stream._process_detections(blank.copy(), boxes, scores, classes, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=40.0 + step * 0.04)

    locked_boxes = stream.accuracy_regulator.get_passed_locked_boxes()
    assert len(locked_boxes) == 1
    assert res["verdict_level"] == "pass"

    # Now worker hand blocks packets (only 4 detected) for 6 frames before exit:
    # crate MUST stay PASSED (verified=12) AND second crate entering ROI gets active focus!
    for step in range(6):
        x1_first = 605 + step * 35
        b1, s1, c1 = _make_teammate_frame_detections(x1_first, x1_first + 340, n_pkts=4)
        x1_second = 220 + step * 35
        b2, s2, c2 = _make_teammate_frame_detections(x1_second, x1_second + 340, n_pkts=10)
        boxes = np.vstack([b1, b2])
        scores = np.concatenate([s1, s2])
        classes = np.concatenate([c1, c2])
        ann, res = stream._process_detections(blank.copy(), boxes, scores, classes, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=41.0 + step * 0.04)

    # Active focus should have shifted to the second (un-passed) crate (10 pkts / defect)
    assert res["verified_packets"] == 10
    assert res["verdict_level"] == "defect"
    assert len(logged) == 0  # Neither crate exited yet

    # Let first crate exit while second keeps moving inside ROI, then let second exit
    for step in range(6):
        x1_second = 440 + step * 45
        b2, s2, c2 = _make_teammate_frame_detections(x1_second, x1_second + 340, n_pkts=10)
        ann, res = stream._process_detections(blank.copy(), b2, s2, c2, 30.0, 5.0, raw_frame_bgr=blank)
        stream._handle_crate_lifecycle(res, ann, now=42.0 + step * 0.04)

    assert len(logged) == 1
    assert logged[0]["verified_packets"] == 12
    assert logged[0]["verdict_level"] == "pass"


def test_ref_crate_w_poisoning_prevention_and_self_healing():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    reg = app.CrateAccuracyRegulator()
    img_w, img_h = 1280, 720

    # 1. Calibrate on normal 430x360 crates
    for step in range(8):
        x1 = 220 + step * 35
        crate = [{
            "bbox": [x1, 160, x1 + 430, 520],
            "raw_bbox": [x1, 160, x1 + 430, 520],
            "center": (x1 + 215.0, 340.0),
            "variant_counts": {"blue_500": 24},
            "weighted_variants": {"blue_500": 21.6},
            "total_optical_packets": 24,
            "is_explicit_box": True,
        }]
        reg.update_and_regulate(crate, img_w, img_h, axis_hint="horizontal")
    assert reg.ref_crate_w is not None and 420.0 <= reg.ref_crate_w <= 440.0

    # 2. Unsplit wide 700x440 box (<8 pkts) lingering for 35 frames must NOT poison ref_crate_w
    for _ in range(35):
        wide = [{
            "bbox": [250, 120, 950, 560],
            "raw_bbox": [250, 120, 950, 560],
            "center": (600.0, 340.0),
            "variant_counts": {"blue_500": 5},
            "weighted_variants": {"blue_500": 4.2},
            "total_optical_packets": 5,
            "is_explicit_box": True,
        }]
        reg.update_and_regulate(wide, img_w, img_h, axis_hint="horizontal")

    for _ in range(14):
        reg.update_and_regulate([], img_w, img_h, axis_hint="horizontal")

    # 3. Next normal 430x360 crate must still enter ROI and pass-lock
    saw_in_roi = False
    saw_locked = False
    for step in range(15):
        x1 = 220 + step * 35
        crate = [{
            "bbox": [x1, 160, x1 + 430, 520],
            "raw_bbox": [x1, 160, x1 + 430, 520],
            "center": (x1 + 215.0, 340.0),
            "variant_counts": {"blue_500": 24},
            "weighted_variants": {"blue_500": 21.6},
            "total_optical_packets": 24,
            "is_explicit_box": True,
        }]
        out, _, _ = reg.update_and_regulate(crate, img_w, img_h, axis_hint="horizontal")
        if out[0]["in_roi"]:
            saw_in_roi = True
        if out[0]["is_passed_locked"]:
            saw_locked = True
    assert saw_in_roi is True
    assert saw_locked is True

    # 4. Self-healing check if ref_crate_w was already artificially drifted to 720px
    reg2 = app.CrateAccuracyRegulator()
    reg2.motion_axis = "horizontal"
    reg2.ref_crate_w = 720.0
    reg2.ref_crate_h = 460.0
    healed_in_roi = False
    for _ in range(3):
        for step in range(12):
            x1 = 240 + step * 35
            crate = [{
                "bbox": [x1, 160, x1 + 430, 520],
                "raw_bbox": [x1, 160, x1 + 430, 520],
                "center": (x1 + 215.0, 340.0),
                "variant_counts": {"blue_500": 24},
                "weighted_variants": {"blue_500": 21.6},
                "total_optical_packets": 24,
                "is_explicit_box": True,
            }]
            out, _, _ = reg2.update_and_regulate(crate, img_w, img_h, axis_hint="horizontal")
            if out[0]["in_roi"]:
                healed_in_roi = True
        for _ in range(14):
            reg2.update_and_regulate([], img_w, img_h, axis_hint="horizontal")
    assert healed_in_roi is True


def test_nested_half_crate_suppression_and_single_crate_split_guard():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    img_w, img_h = 1280, 720
    # 1. Nested low-score half-crate inside full crate (IoU ~ 0.54 < 0.55, IoMin ~ 0.97)
    boxes = np.array([[464, 143, 916, 502], [459, 147, 714, 506]], dtype=np.float32)
    scores = np.array([0.779, 0.298], dtype=np.float32)
    classes = np.array([0, 0], dtype=int)
    pb, ps, pc = app.ai_engine._postprocess_detections(boxes, scores, classes, img_w, img_h, 0.40, 0.288)
    assert len(pb) == 1

    # 2. Narrow half-crates in ROI must not shrink ref_crate_w or split compact 24-pkt full crate
    worker = app.VideoCameraStream.__new__(app.VideoCameraStream)
    reg = app.CrateAccuracyRegulator()
    for _ in range(8):
        narrow = [{
            "bbox": [459, 147, 714, 506],
            "raw_bbox": [459, 147, 714, 506],
            "center": (586.5, 326.5),
            "variant_counts": {"blue_500": 10},
            "weighted_variants": {"blue_500": 8.0},
            "total_optical_packets": 10,
            "is_explicit_box": True,
        }]
        reg.update_and_regulate(narrow, img_w, img_h, axis_hint="horizontal")

    frame = np.full((img_h, img_w, 3), 190, dtype=np.uint8)
    frame[145:500, 635:645] = 20
    full_box = np.array([[430, 145, 850, 500]], dtype=np.float32)
    pkts = np.array(
        [[445 + c * 62, 165 + r * 78, 495 + c * 62, 235 + r * 78] for r in range(4) for c in range(6)],
        dtype=np.float32,
    )
    all_b = np.vstack([full_box, pkts])
    all_s = np.full((len(all_b),), 0.90, dtype=np.float32)
    all_c = np.array([0] + [2] * 24, dtype=int)
    ref_w, ref_h = reg.get_reference_crate_size()
    segs = worker._segment_crates_and_packets(
        all_b, all_s, all_c, img_w, img_h,
        axis_hint="horizontal", ref_w=ref_w, ref_h=ref_h, raw_frame_bgr=frame,
    )
    assert len(segs) == 1
    assert segs[0]["total_optical_packets"] == 24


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


def test_reset_shift_preserves_state_and_returns_error_on_db_failure(monkeypatch):
    import app

    client = app.app.test_client()
    with app.state.lock:
        orig_shift_id = app.state.shift_id
        app.state.total_crates = 7
        app.state.passed_crates = 6
        app.state.defect_crates = 1
        app.state.total_packets = 168

    def fail_start_new_shift(*_args, **_kwargs):
        raise sqlite3.OperationalError("simulated disk full during shift reset")

    monkeypatch.setattr(app.db, "start_new_shift", fail_start_new_shift)
    resp = client.post("/api/reset_shift", headers={"Authorization": f"Bearer {app.API_TOKEN}"})
    assert resp.status_code >= 500
    data = resp.get_json()
    assert data["success"] is False
    assert app.state.shift_id == orig_shift_id
    assert app.state.total_crates == 7


def test_manual_trigger_and_auto_exit_do_not_double_count_same_crate(monkeypatch):
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()
    client = app.app.test_client()
    hdrs = {"Authorization": f"Bearer {app.API_TOKEN}"}
    # Reset cleanly first
    r_reset = client.post("/api/reset_shift", headers=hdrs)
    assert r_reset.status_code == 200

    blank = np.full((720, 1280, 3), 120, dtype=np.uint8)
    with app.camera_stream.switch_lock:
        app.camera_stream.source_type = "cctv"
        app.camera_stream._reset_motion_detector()
    monkeypatch.setattr(app.state, "auto_log_enabled", True)
    monkeypatch.setattr(app.state, "error_correction_enabled", False)

    # Move crate into center ROI so it has a real track_id and is ready
    for step in range(8):
        x1 = 240 + step * 35
        boxes, scores, classes = _make_teammate_frame_detections(x1, x1 + 340, n_pkts=12)
        ann, res = app.camera_stream._process_detections(
            blank.copy(), boxes, scores, classes, 30.0, 5.0, raw_frame_bgr=blank
        )
        with app.camera_stream.frame_cond:
            app.camera_stream.current_annotated_frame = ann
        with app.state.lock:
            app.state.current_frame_status = res

    # A fresh image is insufficient before the center gate.
    with app.state.lock:
        app.state.current_frame_status = dict(res, active_in_gate=False, active_is_scanning=True)
    assert client.post("/api/trigger_crate", headers=hdrs).status_code == 409
    with app.state.lock:
        app.state.current_frame_status = res
    # 1. Manual trigger succeeds once
    r1 = client.post("/api/trigger_crate", headers=hdrs)
    assert r1.status_code == 200, r1.get_json()
    assert app.state.total_crates == 1

    # 2. Second manual trigger on same track MUST be rejected (409) and not double count
    r2 = client.post("/api/trigger_crate", headers=hdrs)
    assert r2.status_code == 409, r2.get_json()
    assert app.state.total_crates == 1

    # 3. Crate continues exiting ROI -> auto-log MUST NOT double count it
    for step in range(8, 22):
        x1 = 240 + step * 50
        if x1 < 1250:
            boxes, scores, classes = _make_teammate_frame_detections(x1, min(1279, x1 + 340), n_pkts=12)
        else:
            boxes = np.empty((0, 4), dtype=np.float32)
            scores = np.empty((0,), dtype=np.float32)
            classes = np.empty((0,), dtype=int)
        ann, res = app.camera_stream._process_detections(
            blank.copy(), boxes, scores, classes, 30.0, 5.0, raw_frame_bgr=blank
        )
        app.camera_stream._handle_crate_lifecycle(res, ann, now=100.0 + step * 0.04)

    assert app.state.total_crates == 1


def test_graceful_cleanup_closes_sse_and_chains_sigterm(monkeypatch):
    import signal as _sig
    import app

    called = []

    def fake_prev(signum, frame):
        called.append((signum, frame))

    monkeypatch.setattr(app, "_prev_sigterm", fake_prev)
    monkeypatch.setattr(app, "_cleanup_done", False)
    app.sse_broker.reopen()
    app._SHUTDOWN_EVENT.clear()

    q = app.sse_broker.subscribe()
    try:
        app._graceful_cleanup(_sig.SIGTERM, None)
        assert app._SHUTDOWN_EVENT.is_set()
        assert called == [(_sig.SIGTERM, None)]
        assert q.get(timeout=0.5) is None
    finally:
        app.sse_broker.unsubscribe(q)
        app._SHUTDOWN_EVENT.clear()
        app.sse_broker.reopen()
        app._cleanup_done = False


def test_h6_python_auth_cors_and_rtsp_redaction(monkeypatch):
    import app

    client = app.app.test_client()

    # Protected routes reject unauthenticated calls with 401
    for method, path in [
        ("GET", "/api/v1/diagnostics"),
        ("GET", "/api/booth"),
        ("POST", "/api/booth"),
        ("POST", "/api/settings"),
        ("POST", "/api/trigger_crate"),
        ("POST", "/api/reset_shift"),
        ("POST", "/api/upload_video"),
    ]:
        r = client.open(path, method=method, json={}) if method == "POST" and path != "/api/upload_video" else client.open(path, method=method)
        assert r.status_code == 401, f"{method} {path} returned {r.status_code}"

    # CORS never returns wildcard '*' for untrusted origins, and respects explicit AAVIN_CORS_ORIGINS
    monkeypatch.setenv("AAVIN_CORS_ORIGINS", "https://trusted.local")
    r_evil = client.get("/api/stats", headers={"Origin": "https://evil.example"})
    assert "Access-Control-Allow-Origin" not in r_evil.headers
    r_ok = client.get("/api/stats", headers={"Origin": "https://trusted.local"})
    assert r_ok.headers.get("Access-Control-Allow-Origin") == "https://trusted.local"

    # Rate-limit login failures cleanly (429 after 10 wrong tokens), then clear & succeed
    with app._AUTH_FAILURES_LOCK:
        app._AUTH_FAILURES.clear()
    for _ in range(10):
        bad = client.post("/api/auth/login", json={"token": "wrong-token"})
        assert bad.status_code == 401
    throttled = client.post("/api/auth/login", json={"token": "wrong-token"},
                            headers={"X-Forwarded-For": "192.0.2.8"})
    assert throttled.status_code == 429
    with app._AUTH_FAILURES_LOCK:
        app._AUTH_FAILURES.clear()

    login = client.post("/api/auth/login", json={"token": app.API_TOKEN})
    assert login.status_code == 200
    assert client.get("/api/v1/diagnostics").status_code == 200

    # RTSP redaction + missing credentials failure for alias
    monkeypatch.delenv("AAVIN_CCTV_RTSP", raising=False)
    monkeypatch.delenv("AAVIN_CCTV_PASS", raising=False)
    ok_alias, msg_alias = app.camera_stream.switch_source("cctv")
    assert ok_alias is False
    assert "credentials" in msg_alias.lower()

    class _DummyReader:
        def __init__(self, url=None):
            self.url = url
        def stop(self):
            pass

    monkeypatch.setattr(app, "GstRTSPReader", _DummyReader)
    ok_rtsp, msg_rtsp = app.camera_stream.switch_source("rtsp://admin:TopSecret42@10.9.8.7:554/live/ch0")
    assert ok_rtsp is True
    assert "TopSecret42" not in msg_rtsp
    assert "TopSecret42" not in str(app.state.camera_index)
    assert "TopSecret42" not in app.camera_stream.active_source_label
    diag_json = client.get("/api/v1/diagnostics").get_data(as_text=True)
    assert "TopSecret42" not in diag_json


def test_h7_h11_python_upload_confinement_and_disk_quota(monkeypatch, tmp_path):
    import app

    hdrs = {"Authorization": f"Bearer {app.API_TOKEN}"}
    client = app.app.test_client()

    outside_vid = tmp_path / "outside.mp4"
    outside_vid.write_bytes(b"FAKE")
    assert app._resolve_upload_file(f"file:{outside_vid}") is None
    assert app._resolve_upload_file("file:../outside.mp4") is None
    assert app._resolve_upload_file("file:bad.txt") is None

    # Disallow ROOT_DIR fallback even if a file exists at ROOT_DIR/part_outside.mp4
    ok_switch, _ = app.camera_stream.switch_source(f"file:{outside_vid.name}")
    assert ok_switch is False

    # Bad extension -> 400
    r_bad = client.post(
        "/api/upload_video",
        data={"video": (io.BytesIO(b"hello"), "script.sh")},
        content_type="multipart/form-data",
        headers=hdrs,
    )
    assert r_bad.status_code == 400

    # Quota exceeded -> 507 and clean temp cleanup
    monkeypatch.setenv("AAVIN_MAX_UPLOAD_DIR_BYTES", "32")
    r_quota = client.post(
        "/api/upload_video",
        data={"video": (io.BytesIO(b"X" * 64), "too_big.mp4")},
        content_type="multipart/form-data",
        headers=hdrs,
    )
    assert r_quota.status_code == 507
    monkeypatch.delenv("AAVIN_MAX_UPLOAD_DIR_BYTES", raising=False)

    # Corrupt/un-decodable mp4 -> returns 400 (not 200) when switch_source fails
    r_corrupt = client.post(
        "/api/upload_video",
        data={"video": (io.BytesIO(b"not-a-valid-mp4"), "broken.mp4")},
        content_type="multipart/form-data",
        headers=hdrs,
    )
    assert r_corrupt.status_code == 400
    assert r_corrupt.get_json()["success"] is False








def test_lagging_sse_consumer_reconnects_for_full_hydration():
    import app
    broker = app.SSEBroker()
    slow = broker.subscribe()
    fast = broker.subscribe()
    for i in range(slow.maxsize + 2):
        broker.publish("crate", {"n": i})
        assert fast.get_nowait().startswith("event: crate")
    assert slow.get_nowait() is None
    assert slow.empty()


def test_portable_layer_stack_alias():
    # Extract just the pure function. Importing this launcher opens cameras.
    import ast
    path = PROJECT_ROOT / "Aavin_Vision_Portable/web_dashboard/app.py"
    fn = next(n for n in ast.parse(path.read_text()).body
              if isinstance(n, ast.FunctionDef) and n.name == "resolve_crate_capacity")
    scope = {}
    exec(compile(ast.Module(body=[fn], type_ignores=[]), str(path), "exec"), scope)
    resolve = scope["resolve_crate_capacity"]
    for visible in (0, 1, 23, 60):
        assert resolve("Purple_Packet_200", visible) == resolve("blue_200", visible)


def test_inspection_journal_recovers_after_database_failure(tmp_path, monkeypatch):
    import app
    from db import InspectionOutbox

    stream = app.VideoCameraStream(start_capture=False)
    stream.source_type = "cctv"
    writer = app.InspectionWriter(tmp_path / "shots")
    monkeypatch.setattr(app, "snapshot_writer", writer)
    monkeypatch.setattr(app, "outbox", InspectionOutbox(tmp_path))
    monkeypatch.setattr(app, "db", ProductionDB(tmp_path / "inspection.db"))
    monkeypatch.setattr(app, "state", app.ProductionState())
    monkeypatch.setattr(app, "LOGS_DIR", tmp_path / "logs")
    monkeypatch.setattr(app, "AUDIT_LOG_CSV", tmp_path / "audit.csv")
    item = {"_auto_exit": True, "active_track_id": 7, "dominant_id": "blue_200",
            "raw_optical_packets": 19, "verified_packets": 60, "total_packets": 60,
            "expected_packets": 60, "verdict_level": "pass"}
    frame = np.zeros((96, 128, 3), dtype=np.uint8)
    record = stream.log_crate(item, frame)
    assert app.outbox.depth == 1
    with monkeypatch.context() as m:
        def fail(*args, **kwargs):
            raise sqlite3.OperationalError("busy")
        m.setattr(app.db, "persist_inspection", fail)
        with pytest.raises(sqlite3.Error):
            writer.drain_one(stream)
        assert app.state.total_crates == 0
    monkeypatch.setattr(app, "outbox", InspectionOutbox(tmp_path))
    assert writer.drain_one(stream)
    assert app.outbox.depth == 0
    assert app.state.total_crates == 1
    assert app.state.variant_counts["blue_200"] == 60
    assert (tmp_path / "shots" / f"crate_{record['crate_id']}.jpg").exists()
    app.outbox.push(app.state.shift_id, app.datetime.now().astimezone(), record, frame)
    assert writer.drain_one(stream)
    assert app.state.total_crates == 1
    assert not writer.drain_one(stream)
