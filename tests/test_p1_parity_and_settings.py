import importlib.util
from pathlib import Path
import sys
import numpy as np

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "web_dashboard"))


def _load_module(name: str, file_path: Path):
    spec = importlib.util.spec_from_file_location(name, str(file_path))
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def test_bug13_python_settings_round_roi_to_4_decimals_matching_db():
    from concurrent.futures import ThreadPoolExecutor
    import app as dash_app

    client = dash_app.app.test_client()
    hdrs = {"Authorization": f"Bearer {dash_app.API_TOKEN}"}
    with dash_app.state.lock:
        orig_payload = {
            "roi_margin": float(dash_app.state.roi_margin),
            "strict_counting": bool(dash_app.state.strict_counting),
            "error_correction_enabled": bool(dash_app.state.error_correction_enabled),
            "confidence_threshold": float(dash_app.state.confidence_threshold),
            "auto_log_enabled": bool(dash_app.state.auto_log_enabled),
        }

    try:
        res = client.post(
            "/api/settings",
            json={"roi_margin": 0.123456, "strict_counting": True, "error_correction_enabled": False},
            headers=hdrs,
        )
        assert res.status_code == 200
        body = res.get_json()
        db_roi = float(dash_app.db.get_setting("roi_margin"))
        assert dash_app.state.roi_margin == db_roi
        assert body["settings"]["roi_margin"] == db_roi

        def _worker(i: int):
            c = dash_app.app.test_client()
            return c.post(
                "/api/settings",
                json={
                    "roi_margin": round(0.10 + i * 0.01111, 6),
                    "strict_counting": (i % 2 == 0),
                    "error_correction_enabled": (i % 3 == 0),
                },
                headers=hdrs,
            ).status_code

        with ThreadPoolExecutor(max_workers=6) as pool:
            statuses = list(pool.map(_worker, range(12)))
        assert all(st == 200 for st in statuses)

        with dash_app.state.lock:
            assert dash_app.state.roi_margin == float(dash_app.db.get_setting("roi_margin"))
            assert bool(dash_app.state.strict_counting) == (dash_app.db.get_setting("strict_counting") == "1")
            assert bool(dash_app.state.error_correction_enabled) == (dash_app.db.get_setting("error_correction_enabled") == "1")
    finally:
        client.post("/api/settings", json=orig_payload, headers=hdrs)


def test_bug14_cross_deliverable_sku_and_deployment_inspector_parity(tmp_path):
    import app as prod_app

    deploy_insp = _load_module(
        "deploy_aavin_inspector_test",
        ROOT / "aavin_deployment_package" / "aavin_inspector.py",
    )
    scripts_insp = _load_module(
        "scripts_aavin_inspector_test",
        ROOT / "scripts" / "aavin_inspector.py",
    )

    # 1. Container boxes (Blue_Crater=0) must NOT be counted as packets; 200ml multi-layer = 60
    boxes = np.array(
        [
            [200.0, 120.0, 700.0, 560.0],  # Blue_Crater (class 0)
            [260.0, 180.0, 320.0, 240.0],  # Purple_Packet_200 (class 3)
            [340.0, 180.0, 400.0, 240.0],  # Purple_Packet_200 (class 3)
            [float("nan"), 10.0, 50.0, 50.0],  # NaN box must be skipped safely
        ],
        dtype=np.float32,
    )
    scores = np.array([0.95, 0.90, 0.88, 0.92], dtype=np.float32)
    classes = np.array([0, 3, 3, 2], dtype=np.int32)

    assert hasattr(deploy_insp, "evaluate_crate_detections"), (
        "deployment aavin_inspector.py missing evaluate_crate_detections parity with scripts/aavin_inspector.py"
    )
    d_res = deploy_insp.evaluate_crate_detections(boxes, scores, classes, 1280, 720)
    s_res = scripts_insp.evaluate_crate_detections(boxes, scores, classes, 1280, 720)
    assert d_res == s_res, f"deploy vs scripts inspector mismatch: {d_res} vs {s_res}"
    counts, dom_sku, verified, expected, _is_comp, _note = d_res
    assert "Blue_Crater" not in counts
    assert dom_sku == "Purple_Packet_200"
    assert verified == 60 and expected == 60

    # 2. Aavin_Vision_Portable canonical SKU names must match production VARIANTS
    portable_src = (ROOT / "Aavin_Vision_Portable" / "web_dashboard" / "app.py").read_text(encoding="utf-8")
    for canonical_name in (
        prod_app.VARIANTS[2]["name"],
        prod_app.VARIANTS[3]["name"],
        prod_app.VARIANTS[4]["name"],
        prod_app.VARIANTS[5]["name"],
        prod_app.VARIANTS[6]["name"],
    ):
        assert canonical_name in portable_src, (
            f"Portable app missing canonical SKU display name: {canonical_name}"
        )
    assert "_is_source_logging_eligible" in portable_src, (
        "Portable app missing replay/simulation production persistence gate"
    )


def test_bug15_python_pass2_edge_clearance_and_locked_hint_parity():
    import app as dash_app

    # At 1280x720 with horizontal axis, box [50, 150, 350, 430] is within 4.5% edge margin (57.6)
    # and outside 20% horizontal center band (cx=200 < 256): MUST match Rust refine.rs rejection!
    assert hasattr(dash_app.VideoCameraStream, "_is_candidate_in_roi")
    assert not dash_app.VideoCameraStream._is_candidate_in_roi(
        np.array([50.0, 150.0, 350.0, 430.0]), 1280, 720, roi_margin=0.20, motion_axis="horizontal"
    )
    assert dash_app.VideoCameraStream._is_candidate_in_roi(
        np.array([450.0, 150.0, 750.0, 450.0]), 1280, 720, roi_margin=0.20, motion_axis="horizontal"
    )

    # Un-passed stabilized defect track keeps dominant SKU hints while staying eligible for
    # Pass-2 occlusion recovery; only pass-locked or logged tracks skip Pass-2.
    reg = dash_app.CrateAccuracyRegulator()
    tr = dash_app.CrateTrackRecord(
        track_id=9,
        bbox=[440, 200, 740, 500],
        center=(590.0, 350.0),
        entered_center_gate=True,
        frames_in_roi=6,
        locked_result={"dominant_id": "blue_500", "verified_packets": 19, "expected_packets": 24},
    )
    reg.tracks[9] = tr
    locked, hints = reg.get_locked_and_dom_hints()
    assert [440, 200, 740, 500] not in locked, "un-passed defect track must stay eligible for Pass-2 recovery"
    assert hints.get((590, 350)) == "blue_500"
    tr.is_passed_locked = True
    locked2, _ = reg.get_locked_and_dom_hints()
    assert [440, 200, 740, 500] in locked2, "pass-locked track must be exported to skip Pass-2"
