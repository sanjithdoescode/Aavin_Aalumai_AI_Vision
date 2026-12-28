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
