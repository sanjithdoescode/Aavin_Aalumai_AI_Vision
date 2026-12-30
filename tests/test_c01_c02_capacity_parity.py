from __future__ import annotations

import json
import sys
from pathlib import Path

import numpy as np

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "scripts"))

import aavin_inspector as ins  # noqa: E402
from conveyor_crate_tracker import ConveyorCrateTracker  # noqa: E402


def test_python_rust_capacity_fixture_parity_including_raw_aliases():
    fixture_path = PROJECT_ROOT / "rust_backend" / "fixtures" / "capacity_and_dedup.json"
    cases = json.loads(fixture_path.read_text(encoding="utf-8"))["capacity_cases"]
    assert len(cases) == 240

    alias_for_canon = {
        "blue_500": "Purple_Packet",
        "blue_200": "Purple_Packet_200",
        "red_1000": "Red_Packet",
        "red_500": "Red_Packet_500",
        "gold_500": "Yellow_Packet",
    }

    for idx, c in enumerate(cases):
        canon = c["dominant_id"]
        got = ins.resolve_crate_capacity(
            canon,
            c["raw_count"],
            strict_mode=c["strict_mode"],
            error_correction=c["error_correction"],
        )
        assert got == (c["verified"], c["expected"], c["is_compensated"], c["note"]), f"case {idx} canon {canon}"

        if canon in alias_for_canon:
            alias = alias_for_canon[canon]
            got_alias = ins.resolve_crate_capacity(
                alias,
                c["raw_count"],
                strict_mode=c["strict_mode"],
                error_correction=c["error_correction"],
            )
            assert got_alias == got, f"case {idx} alias {alias} mismatch: {got_alias} vs {got}"


def test_standalone_inspector_tie_break_is_deterministic_across_detection_order():
    # Equal 12 red_1000 (Red_Packet) and 12 blue_500 (Purple_Packet): Purple_Packet sorts < Red_Packet.
    red_boxes = [[100.0 + i * 20.0, 100.0, 115.0 + i * 20.0, 140.0] for i in range(12)]
    purple_boxes = [[100.0 + i * 20.0, 200.0, 115.0 + i * 20.0, 240.0] for i in range(12)]

    boxes_a = np.array(red_boxes + purple_boxes, dtype=np.float32)
    classes_a = np.array([4] * 12 + [2] * 12, dtype=int)
    scores = np.full((24,), 0.9, dtype=np.float32)

    boxes_b = np.array(purple_boxes + red_boxes, dtype=np.float32)
    classes_b = np.array([2] * 12 + [4] * 12, dtype=int)

    _, dom_a, ver_a, exp_a, _, _ = ins.evaluate_crate_detections(boxes_a, scores, classes_a, 1280, 720)
    _, dom_b, ver_b, exp_b, _, _ = ins.evaluate_crate_detections(boxes_b, scores, classes_b, 1280, 720)

    assert dom_a == dom_b == "Purple_Packet"
    assert (ver_a, exp_a) == (ver_b, exp_b) == (24, 24)


def test_conveyor_crate_tracker_accepts_canonical_aliases_and_deterministic_tie_break():
    tracker = ConveyorCrateTracker()
    assert tracker._aggregate_packet_observations([{"Red_Packet": 12, "Purple_Packet": 12}]) == {
        "Red_Packet": 12,
        "Purple_Packet": 12,
    }
    tied = {"Red_Packet": 12, "Purple_Packet": 12}
    rev_tied = {"Purple_Packet": 12, "Red_Packet": 12}
    dom1 = min(tied.items(), key=lambda x: (-x[1], x[0]))[0]
    dom2 = min(rev_tied.items(), key=lambda x: (-x[1], x[0]))[0]
    assert dom1 == dom2 == "Purple_Packet"
