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


def _make_crate_detections(x1: int, x2: int, n_pkts: int, cls_id: int = 4, crate_cls: int = 1):
    crate_box = np.array([[max(0, x1), 150, min(1280, x2), 510]], dtype=np.float32)
    pkt_boxes = []
    cols = 4 if n_pkts > 12 else 2
    for i in range(n_pkts):
        col = i % cols
        row = i // cols
        px1 = max(0, x1 + 16 + col * max(18, (x2 - x1 - 32) // cols))
        px2 = min(1280, px1 + 50)
        py1 = 165 + row * 52
        py2 = min(500, py1 + 42)
        pkt_boxes.append([px1, py1, px2, py2])
    if pkt_boxes:
        boxes = np.vstack([crate_box, np.array(pkt_boxes, dtype=np.float32)])
        scores = np.full((len(boxes),), 0.90, dtype=np.float32)
        classes = np.array([crate_cls] + [cls_id] * n_pkts, dtype=int)
    else:
        boxes = crate_box
        scores = np.array([0.90], dtype=np.float32)
        classes = np.array([crate_cls], dtype=int)
    return boxes, scores, classes


def _run_crate_pass(stream, blank: np.ndarray, *, n_pkts: int = 12, cls_id: int = 4, t_base: float = 10.0):
    last_res = None
    for step in range(22):
        x1 = 120 + step * 50
        x2 = min(1280, x1 + 320)
        if x1 >= 1240:
            break
        cnt = n_pkts if (x1 >= 150 and x2 <= 1220) else 4
        b, s, c = _make_crate_detections(x1, x2, cnt, cls_id=cls_id)
        ann, res = stream._process_detections(
            blank.copy(), b, s, c, 25.0, 5.0, raw_frame_bgr=blank
        )
        stream._handle_crate_lifecycle(res, ann, now=t_base + step * 0.04)
        last_res = res
    empty_b = np.empty((0, 4), dtype=np.float32)
    empty_s = np.empty((0,), dtype=np.float32)
    empty_c = np.empty((0,), dtype=int)
    for step in range(5):
        ann, res = stream._process_detections(
            blank.copy(), empty_b, empty_s, empty_c, 25.0, 5.0, raw_frame_bgr=blank
        )
        stream._handle_crate_lifecycle(res, ann, now=t_base + 1.0 + step * 0.04)
    return last_res


def test_c1_replay_and_sim_never_write_production_records_across_10_loops(monkeypatch, tmp_path):
    """C1: File replay reports REPLAY and writes 0 production records across 10 loops unless isolated replay mode is explicitly enabled."""
    import app
    from db import InspectionOutbox, ProductionDB

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    prod_db = ProductionDB(tmp_path / "prod.db")
    prod_outbox = InspectionOutbox(tmp_path)
    monkeypatch.setattr(app, "db", prod_db)
    monkeypatch.setattr(app, "outbox", prod_outbox)
    monkeypatch.setattr(app, "LOGS_DIR", tmp_path / "logs")
    monkeypatch.setattr(app, "AUDIT_LOG_CSV", tmp_path / "audit.csv")
    monkeypatch.setattr(app, "state", app.ProductionState())
    monkeypatch.setattr(app.state, "auto_log_enabled", True)
    monkeypatch.setattr(app.state, "error_correction_enabled", False)
    monkeypatch.delenv("AAVIN_ALLOW_REPLAY_PERSISTENCE", raising=False)

    stream = app.VideoCameraStream(start_capture=False)
    stream.source_type = "video"
    blank = np.full((720, 1280, 3), 120, dtype=np.uint8)

    # 10 loops in replay mode (default production policy) -> 0 records staged or committed
    for loop_idx in range(10):
        stream._reset_motion_detector()
        res = _run_crate_pass(stream, blank, t_base=100.0 + loop_idx * 10.0)
        assert res is not None
        assert res["pipeline_status"] == "REPLAY"
    assert prod_outbox.depth == 0
    assert prod_db.iter_shift_crates_for_csv(app.state.shift_id) == []

    # Manual trigger also blocked on replay/sim sources
    b, s, c = _make_crate_detections(420, 740, 12)
    for _ in range(7):
        ann, res = stream._process_detections(blank.copy(), b, s, c, 25.0, 5.0, raw_frame_bgr=blank)
    with stream.frame_cond:
        stream.current_annotated_frame = ann
    with app.state.lock:
        app.state.current_frame_status = res
    monkeypatch.setattr(app, "camera_stream", stream)
    client = app.app.test_client()
    hdrs = {"Authorization": f"Bearer {app.API_TOKEN}"}
    trig = client.post("/api/trigger_crate", headers=hdrs)
    assert trig.status_code == 409, trig.get_json()
    assert prod_outbox.depth == 0

    # Explicit isolated test mode -> 10 loops emit 10 isolated outbox events
    monkeypatch.setenv("AAVIN_ALLOW_REPLAY_PERSISTENCE", "1")
    for loop_idx in range(10):
        stream._reset_motion_detector()
        _run_crate_pass(stream, blank, t_base=300.0 + loop_idx * 10.0)
    assert prod_outbox.depth == 10

    # Switching back to production CCTV restores normal logging even without env flag
    monkeypatch.delenv("AAVIN_ALLOW_REPLAY_PERSISTENCE", raising=False)
    stream.source_type = "cctv"
    stream._reset_motion_detector()
    _run_crate_pass(stream, blank, t_base=500.0)
    assert prod_outbox.depth == 11


def test_c2_pass_lock_cannot_invent_center_gate_entry_and_blocks_reverse_exit():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    reg = app.CrateAccuracyRegulator()
    img_w, img_h = 1280, 720
    # 5 frames at x1=120 (center=280 < 332.8 gate start) with 12 red_1000 packets
    for _ in range(5):
        crate = [{
            "bbox": [120, 150, 440, 510],
            "raw_bbox": [120, 150, 440, 510],
            "center": (280.0, 330.0),
            "variant_counts": {"red_1000": 12},
            "weighted_variants": {"red_1000": 10.8},
            "total_optical_packets": 12,
            "is_explicit_box": True,
        }]
        out, _, _ = reg.update_and_regulate(crate, img_w, img_h, axis_hint="horizontal", error_correction_enabled=False)
        assert out[0]["is_passed_locked"] is False
        assert out[0]["in_center_gate"] is False
    assert reg.tracks[1].entered_center_gate is False

    # Reverse out to left edge and disappear
    for x1 in (80, 40, 10, 0):
        crate = [{
            "bbox": [x1, 150, x1 + 320, 510],
            "raw_bbox": [x1, 150, x1 + 320, 510],
            "center": (x1 + 160.0, 330.0),
            "variant_counts": {"red_1000": 12},
            "weighted_variants": {"red_1000": 10.8},
            "total_optical_packets": 12,
            "is_explicit_box": True,
        }]
        reg.update_and_regulate(crate, img_w, img_h, axis_hint="horizontal", error_correction_enabled=False)
    for _ in range(3):
        reg.update_and_regulate([], img_w, img_h, axis_hint="horizontal", error_correction_enabled=False)
    assert reg.collect_exited_crates(img_w, img_h, belt_direction="auto") == []


def test_m1_interrupted_observations_break_consecutive_streak():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    reg = app.CrateAccuracyRegulator()
    img_w, img_h = 1280, 720
    crate_obs = [{
        "bbox": [480, 150, 800, 510],
        "raw_bbox": [480, 150, 800, 510],
        "center": (640.0, 330.0),
        "variant_counts": {"red_1000": 12},
        "weighted_variants": {"red_1000": 10.8},
        "total_optical_packets": 12,
        "is_explicit_box": True,
    }]
    reg.update_and_regulate([dict(crate_obs[0])], img_w, img_h, axis_hint="horizontal")
    reg.update_and_regulate([], img_w, img_h, axis_hint="horizontal")
    reg.update_and_regulate([dict(crate_obs[0])], img_w, img_h, axis_hint="horizontal")
    reg.update_and_regulate([], img_w, img_h, axis_hint="horizontal")
    out, _, _ = reg.update_and_regulate([dict(crate_obs[0])], img_w, img_h, axis_hint="horizontal")

    assert reg.tracks[1].consecutive_roi_frames == 1
    assert reg.tracks[1].entered_center_gate is False
    assert out[0]["in_center_gate"] is False


def test_c3_lost_logged_track_never_counts_again_after_13_or_30_frame_loss():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    for loss_frames in (3, 12, 13, 30):
        reg = app.CrateAccuracyRegulator(max_disappeared=12, iou_thresh=0.25, exit_disappear_frames=3)
        img_w, img_h = 1280, 720
        parked = {
            "bbox": [490, 150, 810, 510],
            "raw_bbox": [490, 150, 810, 510],
            "center": (650.0, 330.0),
            "variant_counts": {"red_1000": 12},
            "weighted_variants": {"red_1000": 10.8},
            "total_optical_packets": 12,
            "is_explicit_box": True,
        }
        for _ in range(8):
            reg.update_and_regulate([dict(parked)], img_w, img_h, axis_hint="horizontal")
        reg.mark_logged(1)

        for _ in range(loss_frames):
            reg.update_and_regulate([], img_w, img_h, axis_hint="horizontal")

        for _ in range(8):
            reg.update_and_regulate([dict(parked)], img_w, img_h, axis_hint="horizontal")
        exited = []
        for step in range(1, 16):
            x1 = 490 + step * 40
            if x1 < 1260:
                moving = {
                    "bbox": [x1, 150, min(1280, x1 + 320), 510],
                    "raw_bbox": [x1, 150, min(1280, x1 + 320), 510],
                    "center": (x1 + 160.0, 330.0),
                    "variant_counts": {"red_1000": 12},
                    "weighted_variants": {"red_1000": 10.8},
                    "total_optical_packets": 12,
                    "is_explicit_box": True,
                }
                reg.update_and_regulate([moving], img_w, img_h, axis_hint="horizontal")
            for ex in reg.collect_exited_crates(img_w, img_h):
                reg.mark_logged(ex["track_id"])
                exited.append(ex)
        for _ in range(4):
            reg.update_and_regulate([], img_w, img_h, axis_hint="horizontal")
            for ex in reg.collect_exited_crates(img_w, img_h):
                reg.mark_logged(ex["track_id"])
                exited.append(ex)
        assert exited == [], f"loss_frames={loss_frames} emitted duplicate exit: {exited}"


def test_c4_failed_hydration_never_writes_into_closed_shift(monkeypatch, tmp_path):
    import sqlite3
    import app
    from db import ProductionDB

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    db_inst = ProductionDB(tmp_path / "c4.db")
    def_cv = {k: 0 for k in ("red_1000", "red_500", "gold_500", "blue_500", "blue_200")}
    def_v = dict(def_cv)
    s1 = db_inst.get_or_create_active_shift(def_cv, def_v)
    assert s1["shift_id"] == 1
    s2 = db_inst.start_new_shift(def_cv, def_v)
    assert s2["shift_id"] == 2

    monkeypatch.setattr(app, "db", db_inst)

    # Failure in every hydration step must fail closed (never invent shift_id=1)
    for method in (
        "get_setting",
        "get_or_create_active_shift",
        "get_recent_crates",
        "get_recent_alerts",
        "get_or_init_booth",
    ):
        with monkeypatch.context() as m:
            def boom(*_args, failure_method=method, **_kwargs):
                raise sqlite3.OperationalError(f"injected failure in {failure_method}")
            m.setattr(db_inst, method, boom)
            with pytest.raises(sqlite3.OperationalError):
                app.ProductionState()

    # Closed shift 1 must reject direct DB shift-total update & persist_inspection
    crate = {
        "crate_id": "CR-C4-TEST-1",
        "timestamp": "12:00:00",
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
    }
    totals = {
        "total_crates": 1,
        "passed_crates": 1,
        "defect_crates": 0,
        "total_packets": 12,
        "total_liters": 12.0,
        "total_value_rs": 816.0,
        "crate_variant_counts": {**def_cv, "red_1000": 1},
        "variant_counts": {**def_v, "red_1000": 12},
    }
    booth = {
        "booth_id": "B1",
        "name": "B1",
        "vehicle_no": "TN",
        "requirements": def_v,
        "loaded": def_v,
    }
    with pytest.raises(sqlite3.IntegrityError):
        db_inst.persist_inspection(1, crate, totals, booth)

    with sqlite3.connect(db_inst.db_path) as conn:
        rows = conn.execute("SELECT id, total_crates, total_packets FROM shifts ORDER BY id").fetchall()
    assert rows == [(1, 0, 0), (2, 0, 0)]


def test_c5_python_strict_mode_masks_error_correction_in_consensus_and_lock():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    reg = app.CrateAccuracyRegulator()
    for _ in range(7):
        crate = [{
            "bbox": [480, 150, 800, 510],
            "raw_bbox": [480, 150, 800, 510],
            "center": (640.0, 330.0),
            "variant_counts": {"red_1000": 11},
            "weighted_variants": {"red_1000": 9.9},
            "total_optical_packets": 11,
            "is_explicit_box": True,
        }]
        out, _, _ = reg.update_and_regulate(
            crate, 1280, 720, axis_hint="horizontal", strict_mode=True, error_correction_enabled=True
        )
        assert out[0]["verified_packets"] == 11
        assert out[0]["is_passed_locked"] is False


def test_c5_four_mode_matrix_blue_200_env_db_precedence_and_mid_track_unlock(monkeypatch, tmp_path):
    import app
    from db import ProductionDB

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    # 1. All 4 (strict, ec) combinations across regular SKUs, empty crates, and mandatory 200ml exception
    for strict in (False, True):
        for ec in (True, False):
            eff = ec and not strict
            v11, exp, _, _ = app.resolve_crate_capacity("red_1000", 11, strict_mode=strict, error_correction=ec)
            assert exp == 12
            assert v11 == (12 if eff else 11)
            v23, exp2, _, _ = app.resolve_crate_capacity("gold_500", 23, strict_mode=strict, error_correction=ec)
            assert exp2 == 24
            assert v23 == (24 if eff else 23)
            v0, _, _, _ = app.resolve_crate_capacity("red_1000", 0, strict_mode=strict, error_correction=ec)
            assert v0 == 0
            # Mandatory 200ml invariant: always 60 packets even under strict=True
            v200, exp200, comp, _ = app.resolve_crate_capacity("blue_200", 14, strict_mode=strict, error_correction=ec)
            assert v200 == 60
            assert exp200 == 60
            assert comp is True

    # 2. Env defaults and DB persistence override precedence across restart
    db_inst = ProductionDB(tmp_path / "c5.db")
    monkeypatch.setattr(app, "db", db_inst)
    monkeypatch.setenv("AAVIN_STRICT_COUNTING", "1")
    monkeypatch.setenv("AAVIN_ERROR_CORRECTION", "1")
    monkeypatch.setenv("AAVIN_ROI_MARGIN", "0.26")
    monkeypatch.setenv("AAVIN_CONVEYOR_AXIS", "horizontal")
    monkeypatch.setenv("AAVIN_BELT_DIRECTION", "ltr")

    st1 = app.ProductionState()
    assert st1.strict_counting is True
    assert st1.error_correction_enabled is True
    assert abs(st1.roi_margin - 0.26) < 1e-6
    assert st1.conveyor_axis == "horizontal"
    assert st1.belt_direction == "ltr"

    monkeypatch.setattr(app, "state", st1)
    stream = app.VideoCameraStream(start_capture=False)
    monkeypatch.setattr(app, "camera_stream", stream)

    # Tolerance-locked crate while EC effectively enabled (first turn strict off via update_settings)
    client = app.app.test_client()
    hdrs = {"Authorization": f"Bearer {app.API_TOKEN}"}
    r1 = client.post(
        "/api/settings",
        json={"strict_counting": False, "error_correction_enabled": True},
        headers=hdrs,
    )
    assert r1.status_code == 200
    assert r1.get_json()["settings"]["effective_error_correction"] is True

    crate_11 = {
        "bbox": [480, 150, 800, 510],
        "raw_bbox": [480, 150, 800, 510],
        "center": (640.0, 330.0),
        "variant_counts": {"red_1000": 11},
        "weighted_variants": {"red_1000": 9.9},
        "total_optical_packets": 11,
        "is_explicit_box": True,
    }
    for _ in range(5):
        out, _, _ = stream.accuracy_regulator.update_and_regulate(
            [dict(crate_11)], 1280, 720, axis_hint="horizontal", strict_mode=False, error_correction_enabled=True
        )
    assert out[0]["verified_packets"] == 12
    assert stream.accuracy_regulator.tracks[1].is_passed_locked is True

    # Toggle strict_counting ON -> must immediately unlock tolerance tracks and update effective policy
    r2 = client.post(
        "/api/settings",
        json={"strict_counting": True, "roi_margin": 0.18},
        headers=hdrs,
    )
    assert r2.status_code == 200
    s2 = r2.get_json()["settings"]
    assert s2["strict_counting"] is True
    assert s2["effective_error_correction"] is False
    assert abs(s2["roi_margin"] - 0.18) < 1e-6

    out_after, _, _ = stream.accuracy_regulator.update_and_regulate(
        [dict(crate_11)], 1280, 720, axis_hint="horizontal", strict_mode=True, error_correction_enabled=True
    )
    assert out_after[0]["verified_packets"] == 11
    assert out_after[0]["is_passed_locked"] is False

    stats_payload = client.get("/api/stats", headers=hdrs).get_json()
    assert stats_payload["strict_counting"] is True
    assert stats_payload["effective_error_correction"] is False

    # Restart simulation: DB values override env defaults on new ProductionState
    st_restarted = app.ProductionState()
    assert st_restarted.strict_counting is True
    assert st_restarted.error_correction_enabled is True
    assert abs(st_restarted.roi_margin - 0.18) < 1e-4


def test_c3_python_stall_reconnect_and_two_sequential_crates():
    import app

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    reg = app.CrateAccuracyRegulator(max_disappeared=12, iou_thresh=0.25, exit_disappear_frames=3)
    img_w, img_h = 1280, 720
    parked = {
        "bbox": [490, 150, 810, 510],
        "raw_bbox": [490, 150, 810, 510],
        "center": (650.0, 330.0),
        "variant_counts": {"red_1000": 12},
        "weighted_variants": {"red_1000": 10.8},
        "total_optical_packets": 12,
        "is_explicit_box": True,
    }
    for _ in range(6):
        reg.update_and_regulate([dict(parked)], img_w, img_h, axis_hint="horizontal")
    reg.mark_logged(1)
    reg.on_camera_reconnect_or_stall(img_w, img_h, "ltr")

    # Reappearing logged crate exits after reconnect -> 0 exits
    for step in range(14):
        x1 = 490 + step * 50
        if x1 >= 1240:
            break
        moving = {
            "bbox": [x1, 150, min(1280, x1 + 320), 510],
            "raw_bbox": [x1, 150, min(1280, x1 + 320), 510],
            "center": (x1 + 160.0, 330.0),
            "variant_counts": {"red_1000": 12},
            "weighted_variants": {"red_1000": 10.8},
            "total_optical_packets": 12,
            "is_explicit_box": True,
        }
        reg.update_and_regulate([moving], img_w, img_h, axis_hint="horizontal")
    for _ in range(4):
        reg.update_and_regulate([], img_w, img_h, axis_hint="horizontal")
    assert reg.collect_exited_crates(img_w, img_h, belt_direction="ltr") == []

    # Distinct new crate enters upstream and exits -> counts once
    exits = []
    for step in range(22):
        x1 = 120 + step * 50
        if x1 >= 1240:
            break
        moving = {
            "bbox": [x1, 150, min(1280, x1 + 320), 510],
            "raw_bbox": [x1, 150, min(1280, x1 + 320), 510],
            "center": (x1 + 160.0, 330.0),
            "variant_counts": {"red_1000": 12},
            "weighted_variants": {"red_1000": 10.8},
            "total_optical_packets": 12,
            "is_explicit_box": True,
        }
        reg.update_and_regulate([moving], img_w, img_h, axis_hint="horizontal")
        for ex in reg.collect_exited_crates(img_w, img_h, belt_direction="ltr"):
            reg.mark_logged(ex["track_id"])
            exits.append(ex)
    for _ in range(4):
        reg.update_and_regulate([], img_w, img_h, axis_hint="horizontal")
        for ex in reg.collect_exited_crates(img_w, img_h, belt_direction="ltr"):
            reg.mark_logged(ex["track_id"])
            exits.append(ex)
    assert len(exits) == 1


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


def test_h11_malformed_outbox_quarantines_unblocks_tail_and_degrades_health(monkeypatch, tmp_path):
    import json
    import sqlite3
    import app
    from db import InspectionOutbox, ProductionDB

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    prod_db = ProductionDB(tmp_path / "h11.db")
    ob = InspectionOutbox(tmp_path)
    blank = np.full((64, 64, 3), 80, dtype=np.uint8)
    ok_rec = {
        "crate_id": "CR-PY-H11-OK-2",
        "timestamp": "12:00:01",
        "dominant_id": "red_1000",
        "dominant_name": "Aavin TeaMate 1000ml",
        "raw_optical_packets": 12,
        "verified_packets": 12,
        "total_packets": 12,
        "expected_packets": 12,
        "total_liters": 12.0,
        "total_value_rs": 816.0,
        "verdict": "PASSED",
        "verdict_level": "pass",
        "breakdown": {"red_1000": 12},
        "snapshot_url": "",
        "thumbnail_url": "",
    }
    ob.push(1, app.datetime.now().astimezone(), ok_rec, blank)
    with sqlite3.connect(ob.path) as conn:
        conn.execute(
            "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr) "
            "VALUES (0, 'CR-PY-H11-BAD-1', 1, ?, '{bad-json', 0, 0, NULL)",
            (app.datetime.now().isoformat(),),
        )

    ob2 = InspectionOutbox(tmp_path)
    monkeypatch.setattr(app, "db", prod_db)
    monkeypatch.setattr(app, "outbox", ob2)
    monkeypatch.setattr(app, "LOGS_DIR", tmp_path / "logs")
    monkeypatch.setattr(app, "AUDIT_LOG_CSV", tmp_path / "audit.csv")
    monkeypatch.setattr(app, "state", app.ProductionState())
    writer = app.InspectionWriter(tmp_path / "snaps")
    stream = app.VideoCameraStream(start_capture=False)
    monkeypatch.setattr(app, "snapshot_writer", writer)
    monkeypatch.setattr(app, "camera_stream", stream)

    # drain_one must quarantine CR-PY-H11-BAD-1 and drain valid tail CR-PY-H11-OK-2
    assert writer.drain_one(stream) is True
    assert prod_db.count_all_crates() == 1 if hasattr(prod_db, "count_all_crates") else len(prod_db.get_crates_by_ids(["CR-PY-H11-OK-2"])) == 1
    assert ob2.quarantined_count() == 1

    # /healthz must fail readiness (503) and expose quarantined offending ID while unresolved
    client = app.app.test_client()
    hz = client.get("/healthz")
    assert hz.status_code == 503
    hz_data = hz.get_json()
    assert hz_data["quarantined_outbox_count"] == 1
    assert hz_data["corrupt_pending"][0]["crate_id"] == "CR-PY-H11-BAD-1"

    # Reconcile/replay repaired record emits CR-PY-H11-BAD-1 cleanly once
    repaired = dict(ok_rec, crate_id="CR-PY-H11-BAD-1")
    hdrs = {"Authorization": f"Bearer {app.API_TOKEN}"}
    resp = client.post(
        "/api/outbox/quarantine/CR-PY-H11-BAD-1/resolve",
        json={"action": "replay", "record_json": json.dumps(repaired)},
        headers=hdrs,
    )
    assert resp.status_code == 200
    assert writer.drain_one(stream) is True
    assert len(prod_db.get_crates_by_ids(["CR-PY-H11-BAD-1", "CR-PY-H11-OK-2"])) == 2
    assert ob2.quarantined_count() == 0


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


def test_h2_h3_m9_python_journal_reset_and_settings_safety(monkeypatch, tmp_path):
    import sqlite3
    import app
    from db import InspectionOutbox, ProductionDB

    app.camera_stream.stop()
    app.snapshot_writer.stop()

    prod_db = ProductionDB(tmp_path / "h2_h3_m9.db")
    ob = InspectionOutbox(tmp_path)
    monkeypatch.setattr(app, "db", prod_db)
    monkeypatch.setattr(app, "outbox", ob)
    monkeypatch.setattr(app, "LOGS_DIR", tmp_path / "logs")
    monkeypatch.setattr(app, "AUDIT_LOG_CSV", tmp_path / "audit.csv")
    monkeypatch.setattr(app, "state", app.ProductionState())
    monkeypatch.setattr(app.state, "auto_log_enabled", True)

    # M9: Invalid settings type/NaN must return 400 and blocked DB must return 503 without mutating runtime
    client = app.app.test_client()
    hdrs = {"Authorization": f"Bearer {app.API_TOKEN}"}
    bad = client.post("/api/settings", json={"roi_margin": float("nan")}, headers=hdrs)
    assert bad.status_code in (400, 422)
    bad_type = client.post("/api/settings", json={"confidence_threshold": "not-a-number"}, headers=hdrs)
    assert bad_type.status_code == 400

    with sqlite3.connect(prod_db.db_path) as conn:
        conn.execute(
            "CREATE TRIGGER block_py_settings BEFORE INSERT ON app_settings BEGIN SELECT RAISE(ABORT, 'disk err'); END;"
        )
    prev_strict = app.state.strict_counting
    blocked = client.post("/api/settings", json={"strict_counting": not prev_strict}, headers=hdrs)
    assert blocked.status_code == 503
    assert app.state.strict_counting is prev_strict
    with sqlite3.connect(prod_db.db_path) as conn:
        conn.execute("DROP TRIGGER block_py_settings")

    # H3: Stale shift_epoch on _handle_crate_lifecycle refuses admission without marking track logged
    stream = app.VideoCameraStream(start_capture=False)
    stream.source_type = "cctv"
    blank = np.full((720, 1280, 3), 120, dtype=np.uint8)
    _run_crate_pass(stream, blank, t_base=10.0)
    assert ob.depth == 1
    ob.acknowledge(ob.front()[0])

    stream.accuracy_regulator.reset()
    _run_crate_pass(stream, blank, t_base=30.0)
    # Force an un-logged exit summary with stale shift_epoch directly into _handle_crate_lifecycle
    stale_epoch = app.state.shift_epoch - 1 if hasattr(app.state, "shift_epoch") else 0
    app.state.reset_shift()
    fake_exit = {
        "has_crate": True,
        "exited_crates": [{
            "active_track_id": 99,
            "active_source_session_id": stream.source_session_id,
            "active_shift_epoch": stale_epoch,
            "active_is_logged": False,
            "dominant_id": "red_1000",
            "dominant_name": "Aavin TeaMate 1000ml",
            "raw_optical_packets": 12,
            "verified_packets": 12,
            "total_packets": 12,
            "expected_packets": 12,
            "total_liters": 12.0,
            "total_value_rs": 816.0,
            "verdict": "PASSED",
            "verdict_level": "pass",
            "breakdown": {"red_1000": 12},
        }],
    }
    ob.acknowledge(ob.front()[0]) if ob.depth else None
    stream._handle_crate_lifecycle(fake_exit, blank)
    assert ob.depth == 0
    assert (stream.source_session_id, 99) not in stream._logged_track_keys

    # H2: Pre-capacity alert at 96, rejection at 128, frozen shutdown unresolved exit audit
    ob2 = InspectionOutbox(tmp_path / "h2_ob")
    monkeypatch.setattr(app, "outbox", ob2)
    for i in range(96):
        r = dict(fake_exit["exited_crates"][0], crate_id=f"CR-H2-PY-{i:04d}", timestamp="10:00:00")
        ob2.push(app.state.shift_id, app.datetime.now().astimezone(), r, blank[:32, :32])
    for i in range(96, 128):
        r = dict(fake_exit["exited_crates"][0], crate_id=f"CR-H2-PY-{i:04d}", timestamp="10:00:00")
        ob2.push(app.state.shift_id, app.datetime.now().astimezone(), r, blank[:32, :32])
    with pytest.raises(sqlite3.OperationalError):
        ob2.push(
            app.state.shift_id,
            app.datetime.now().astimezone(),
            dict(fake_exit["exited_crates"][0], crate_id="CR-H2-PY-0129", timestamp="10:00:00"),
            blank[:32, :32],
        )
    # Force full outbox + locked DB on shutdown -> frozen exit lands in unresolved_exits & jsonl
    stream._frozen_pending_exits.append(
        (app.state.shift_id, app.datetime.now().astimezone(), dict(fake_exit["exited_crates"][0], crate_id="CR-H2-PY-UNRES", timestamp="10:00:00"), blank[:32, :32], dict(fake_exit["exited_crates"][0]), 1, stream.source_session_id, None)
    )
    with sqlite3.connect(prod_db.db_path) as lock_conn:
        lock_conn.execute("PRAGMA busy_timeout=10;")
        # Also block snapshot writer from draining during lock
        orig_drain = app.snapshot_writer.drain_one
        monkeypatch.setattr(app.snapshot_writer, "drain_one", lambda _s: (_ for _ in ()).throw(sqlite3.OperationalError("locked")))
        stream._flush_frozen_exits_at_shutdown()
        monkeypatch.setattr(app.snapshot_writer, "drain_one", orig_drain)
    assert ob2.unresolved_count() == 1
    assert ob2.list_unresolved_exits()[0]["crate_id"] == "CR-H2-PY-UNRES"


def test_m3_python_postprocess_drops_non_finite_detections():
    import app

    boxes = np.array([
        [float("nan"), 100.0, 400.0, 400.0],
        [100.0, 100.0, 400.0, float("inf")],
        [100.0, 100.0, 420.0, 460.0],
        [120.0, 120.0, 160.0, 160.0],
    ], dtype=np.float32)
    scores = np.array([float("nan"), 0.95, 0.91, float("nan")], dtype=np.float32)
    classes = np.array([0, 1, 1, 4], dtype=int)
    eng = object.__new__(app.AIModelEngine)
    ob, os_, oc = app.AIModelEngine._postprocess_detections(eng, boxes, scores, classes, 1280, 720, 0.40, 0.25)
    assert len(ob) == 1
    assert np.all(np.isfinite(ob))
    assert np.all(np.isfinite(os_))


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


def test_m13_python_webcam_disconnect_and_truncated_frames_trigger_standby(monkeypatch):
    import app

    class BrokenCap:
        def __init__(self):
            self.calls = 0

        def isOpened(self):
            return True

        def read(self):
            self.calls += 1
            if self.calls == 1:
                return True, np.full((64, 64, 3), 120, dtype=np.uint8)
            return False, None

        def release(self):
            pass

    cap = BrokenCap()
    reader = app.CameraThreadReader(cap, is_video=False, read_failure_timeout_s=0.15)
    deadline = app.time.monotonic() + 2.0
    while not reader.disconnected and app.time.monotonic() < deadline:
        app.time.sleep(0.02)
    reader.stop()
    assert reader.disconnected is True


def test_h1_python_build_stats_payload_dynamic_age_and_persistence_health(monkeypatch, tmp_path):
    import app
    from db import InspectionOutbox, ProductionDB

    app.camera_stream.stop()
    app.snapshot_writer.stop()
    prod_db = ProductionDB(tmp_path / "h1.db")
    ob = InspectionOutbox(tmp_path)
    monkeypatch.setattr(app, "db", prod_db)
    monkeypatch.setattr(app, "outbox", ob)
    monkeypatch.setattr(app, "state", app.ProductionState())
    stream = app.VideoCameraStream(start_capture=False)
    monkeypatch.setattr(app, "camera_stream", stream)

    # Simulate fresh frame captured 6s ago with failed writer -> stats payload must expose degradation dynamically
    stream.last_capture_at = app.time.perf_counter() - 6.0
    app.state.current_frame_status = {
        **app.state.current_frame_status,
        "pipeline_status": "LIVE",
        "frame_age_ms": 5.0,
        "is_stalled": False,
    }
    monkeypatch.setattr(app.snapshot_writer, "failed", True)
    p = app.build_stats_payload()
    assert p["current_frame"]["frame_age_ms"] >= 5900.0
    assert p["persistence_ok"] is False
    assert p["counting_active"] is False

    # Recover automatically on next fresh tick without reload
    monkeypatch.setattr(app.snapshot_writer, "failed", False)
    stream.last_capture_at = app.time.perf_counter() - 0.02
    p2 = app.build_stats_payload()
    assert p2["current_frame"]["frame_age_ms"] < 1000.0
    assert p2["persistence_ok"] is True


def test_h7_portable_segmentation_exclusive_packet_ownership():
    import ast
    from collections import Counter
    import numpy as np

    portable_src = (
        Path(__file__).resolve().parents[1]
        / "Aavin_Vision_Portable"
        / "web_dashboard"
        / "app.py"
    ).read_text(encoding="utf-8")
    tree = ast.parse(portable_src)
    fn_node = None
    variants_node = None
    for node in ast.walk(tree):
        if isinstance(node, ast.FunctionDef) and node.name == "_segment_crates_and_packets":
            fn_node = node
        if isinstance(node, ast.Assign):
            for tgt in node.targets:
                if isinstance(tgt, ast.Name) and tgt.id == "VARIANTS":
                    variants_node = node
    assert fn_node is not None and variants_node is not None

    mod = ast.Module(body=[variants_node, ast.FunctionDef(
        name=fn_node.name,
        args=fn_node.args,
        body=fn_node.body,
        decorator_list=[],
        returns=fn_node.returns,
        lineno=1,
        col_offset=0,
    )], type_ignores=[])
    ast.fix_missing_locations(mod)
    ns = {"np": np, "Counter": Counter, "List": list, "Dict": dict, "Any": object}
    exec(compile(mod, "<portable_ast>", "exec"), ns)

    class _Dummy:
        pass

    dummy = _Dummy()
    # Two touching explicit crates [200,150,500,500] and [500,150,800,500] + single border packet
    boxes = np.array([[200, 150, 500, 500], [500, 150, 800, 500], [490, 180, 510, 240]], dtype=float)
    scores = np.array([1.0, 1.0, 1.0], dtype=float)
    classes = np.array([0, 1, 2], dtype=int)
    crates = ns["_segment_crates_and_packets"](dummy, boxes, scores, classes, 1280, 720)
    assert len(crates) == 2
    total_assigned = sum(c["total_optical_packets"] for c in crates)
    assert total_assigned == 1, f"Border packet duplicated across touching crates: {[c['total_optical_packets'] for c in crates]}"


def test_m8_portable_auth_loopback_and_legacy_rtsp_no_cli_creds(tmp_path):
    import importlib.util
    import subprocess
    import sys

    root = Path(__file__).resolve().parents[1]
    portable_app = root / "Aavin_Vision_Portable" / "web_dashboard" / "app.py"
    src = portable_app.read_text(encoding="utf-8")

    # Default bind must be loopback (never 0.0.0.0)
    assert 'host="0.0.0.0"' not in src and "host='0.0.0.0'" not in src, "Portable server must bind loopback by default"
    assert "127.0.0.1" in src

    # Write routes in portable app must require operator authentication in an isolated test client
    probe_script = f"""
import os, sys
from pathlib import Path
os.environ["AAVIN_DATA_DIR"] = {str(tmp_path)!r}
os.environ["AAVIN_API_TOKEN"] = "test-portable-secret-token"
sys.path.insert(0, {str(portable_app.parent)!r})
import app as papp
client = papp.app.test_client()
for method, path, payload in [
    ("POST", "/api/trigger_crate", {{}}),
    ("POST", "/api/reset_shift", {{}}),
    ("POST", "/api/settings", {{"auto_log_enabled": True}}),
    ("POST", "/api/booth", {{"name": "test"}}),
    ("POST", "/api/upload_video", None),
]:
    resp = client.open(path, method=method, json=payload if payload is not None else None)
    assert resp.status_code == 401, f"Expected 401 on {{method}} {{path}}, got {{resp.status_code}} {{resp.get_data(as_text=True)}}"
# GET /api/auth/status works; login unlocks write route
st = client.get("/api/auth/status").get_json()
assert st["authenticated"] is False and st["auth_required"] is True
lr = client.post("/api/auth/login", json={{"token": "test-portable-secret-token"}})
assert lr.status_code == 200 and lr.get_json()["authenticated"] is True
no_orig = client.post("/api/reset_shift", json={{}})
assert no_orig.status_code == 403
rst = client.post("/api/reset_shift", json={{}}, headers={{"Origin": "http://localhost"}})
assert rst.status_code == 200
"""
    res = subprocess.run([sys.executable, "-c", probe_script], capture_output=True, text=True, timeout=30)
    assert res.returncode == 0, f"Portable auth check failed:\nSTDOUT:{res.stdout}\nSTDERR:{res.stderr}"

    # Legacy scripts/cctv_stream.py, portable scripts/cctv_stream.py, and deployment cctv_stream.py must not put RTSP URI in Popen cmd args
    for rel_mod in (
        "scripts/cctv_stream.py",
        "Aavin_Vision_Portable/scripts/cctv_stream.py",
        "aavin_deployment_package/cctv_stream.py",
    ):
        mod_path = root / rel_mod
        spec = importlib.util.spec_from_file_location(f"legacy_{mod_path.stem}_{hash(rel_mod)}", mod_path)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)

        captured_cmds = []
        captured_stdin = []
        captured_envs = []

        class _FakePipe:
            def __init__(self, store=None):
                self._store = store

            def write(self, data):
                if self._store is not None:
                    self._store.append(data)

            def read(self, _n=-1):
                return b""

            def close(self):
                pass

            def __enter__(self):
                return self

            def __exit__(self, *args):
                pass

        class _FakeProc:
            def __init__(
                self,
                cmd,
                cmds_out=captured_cmds,
                envs_out=captured_envs,
                stdin_out=captured_stdin,
                **kwargs,
            ):
                cmds_out.append([str(a) for a in cmd])
                envs_out.append(kwargs.get("env"))
                self.stdin = _FakePipe(stdin_out)
                self.stdout = _FakePipe()
                self.stderr = _FakePipe()
                self._polled = False

            def poll(self):
                if self._polled:
                    return 0
                self._polled = True
                return 0

            def terminate(self):
                pass

            def wait(self, timeout=None):
                return 0

            def kill(self):
                pass

        reader = object.__new__(mod.GstRTSPReader)
        reader.rtsp_url = "rtsp://admin:supersecret99@192.168.1.2:554/live/ch0"
        reader.width = 640
        reader.height = 480
        reader.frame_bytes = 640 * 480 * 3
        reader.reconnect_delay = 0.01
        reader.running = True
        reader._connected = False
        reader.proc = None
        reader.lock = mod.threading.Lock()
        reader.latest_frame = None
        reader.last_frame_time = 0.0
        reader.frame_id = 0
        reader.reconnect_count = 0
        reader.decode_mode = "NVDEC"

        if hasattr(mod, "check_gstreamer_capabilities"):
            mod.check_gstreamer_capabilities = lambda *a, **kw: {"nvh265dec": True}
        reader._has_nvdec = lambda: True

        orig_popen = mod.subprocess.Popen
        orig_env_val = os.environ.get("AAVIN_CCTV_RTSP")
        os.environ["AAVIN_CCTV_RTSP"] = "rtsp://admin:envsecret88@192.168.1.2:554/live/ch0"

        def _fake_popen(cmd, target_reader=reader, **kwargs):
            target_reader.running = False
            return _FakeProc(cmd, **kwargs)

        mod.subprocess.Popen = _fake_popen
        try:
            reader._worker()
        finally:
            mod.subprocess.Popen = orig_popen
            if orig_env_val is None:
                os.environ.pop("AAVIN_CCTV_RTSP", None)
            else:
                os.environ["AAVIN_CCTV_RTSP"] = orig_env_val

        assert captured_cmds, f"{rel_mod} did not invoke Popen"
        joined = " ".join(captured_cmds[0])
        assert "supersecret99" not in joined and "rtsp://" not in joined and "location=" not in joined, (
            f"{rel_mod} leaked RTSP URL in Popen argv: {joined}"
        )
        assert any(b"supersecret99" in chunk for chunk in captured_stdin), (
            f"{rel_mod} did not pass RTSP URL via stdin pipe"
        )
        assert captured_envs[0] is not None and not any(k.startswith("AAVIN_") for k in captured_envs[0]), (
            f"{rel_mod} did not strip AAVIN_* env vars from worker child process"
        )


def test_m11_python_rust_tta_refinement_schedule_parity():
    import app

    # Zero-based parity helper shared across sequential, odd-only, failed-frame, and loop scenarios
    assert hasattr(app, "should_allow_tta"), "app.should_allow_tta must exist"
    assert [app.should_allow_tta(i) for i in range(6)] == [True, False, True, False, True, False]

    src = Path(app.__file__).read_text(encoding="utf-8")
    assert "allow_tta=(last_processed_frame_id % 2 == 0)" not in src
    assert "allow_tta=should_allow_tta(processed_frame_idx)" in src
    assert "processed_frame_idx = 0" in src
    assert "processed_frame_idx += 1" in src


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
    import os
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
# Startup check has -sf and expects initial availability after child launch; wait for counter file reset by mode
if mode == "degraded_frozen":
    # Wait probe before sampling uses -sf; once test sets mode="degraded_frozen" allow startup probe OR return degraded on samples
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
    curl_state.write_text("healthy_advancing", encoding="utf-8")
    curl_cnt.unlink(missing_ok=True)
    d3 = tmp_path / "data_healthy"
    r3 = subprocess.run(
        [str(shadow_copy), "--seconds", "3", "--sample-interval", "1", "--source", "sim", "--data-dir", str(d3)],
        env=env, capture_output=True, text=True, timeout=20,
    )
    assert r3.returncode == 0, f"Healthy advancing shadow run failed unexpectedly:\n{r3.stdout}\n{r3.stderr}"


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




