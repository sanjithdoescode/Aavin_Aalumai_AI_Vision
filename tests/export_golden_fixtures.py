"""Export language-agnostic golden parity fixtures for the Rust migration.

Generates deterministic JSON/PNG fixtures in ``rust_backend/fixtures/`` covering:
1. Capacity rules, packet dedup, NMS, and TTA fusion.
2. Kalman + Hungarian tracking, merged-crate splitting, ROI/exit gates, and consensus.
3. Shift classification and hierarchical CSV breakdown parsing.
4. OpenCV numerical parity references for bilinear resize, LAB CLAHE + gamma LUT,
   and 160x120 sparse Lucas-Kanade conveyor optical flow.
5. Real video replay oracle (Pass-1, Pass-2, and tracker checksums) on 720p & 5MP clips.
"""

from __future__ import annotations

import base64
from datetime import datetime
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch

import cv2
import numpy as np

PROJECT_ROOT = Path(__file__).resolve().parent.parent
FIXTURES_DIR = PROJECT_ROOT / "rust_backend" / "fixtures"
FIXTURES_DIR.mkdir(parents=True, exist_ok=True)


def _b64(arr: np.ndarray) -> str:
    return base64.b64encode(np.ascontiguousarray(arr).tobytes()).decode("ascii")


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


def export_capacity_and_dedup(app) -> None:
    capacity_cases = []
    for dom in ("blue_200", "blue_500", "gold_500", "red_500", "red_1000"):
        for raw in (0, 1, 10, 11, 12, 13, 22, 23, 24, 25, 26, 60):
            for strict in (False, True):
                for ec in (False, True):
                    verif, exp, comp, note = app.resolve_crate_capacity(
                        dom, raw, strict_mode=strict, error_correction=ec
                    )
                    capacity_cases.append({
                        "dominant_id": dom,
                        "raw_count": raw,
                        "strict_mode": strict,
                        "error_correction": ec,
                        "verified": verif,
                        "expected": exp,
                        "is_compensated": comp,
                        "note": note,
                    })

    # Smart dedup fixture (from test_smart_dedup_preserves_shingled_and_suppresses_duplicates)
    p1 = [100.0, 100.0, 170.0, 160.0]
    p2 = [122.0, 100.0, 192.0, 160.0]
    p1_dup = [103.0, 102.0, 172.0, 162.0]
    p2_frag = [132.0, 110.0, 168.0, 148.0]
    p_huge = [240.0, 100.0, 355.0, 190.0]
    p3 = [200.0, 100.0, 270.0, 160.0]
    dedup_b = np.array([p1, p2, p1_dup, p2_frag, p_huge, p3], dtype=np.float32)
    dedup_s = np.array([0.85, 0.82, 0.52, 0.45, 0.55, 0.88], dtype=np.float32)
    dedup_c = np.array([2, 2, 2, 2, 2, 2], dtype=int)
    kb, ks, kc = app.dedup_packet_detections(dedup_b, dedup_s, dedup_c)

    # Postprocess + tied NMS fixture (from test_nms_and_async_snapshot_retention)
    pp_b = np.array([[10, 10, 60, 60], [12, 12, 62, 62], [100, 100, 150, 150], [0, 0, 1200, 700]], dtype=np.float32)
    pp_s = np.array([0.92, 0.78, 0.88, 0.80], dtype=np.float32)
    pp_c = np.array([2, 4, 2, 0], dtype=int)
    ppb, pps, ppc = app.ai_engine._postprocess_detections(pp_b, pp_s, pp_c, 1280, 720, 0.40, 0.28)
    tied_boxes = np.array([[0, 0, 3, 2], [0, 0, 3, 2], [1, 0, 4, 2]], dtype=np.float32)
    tied_idx = app.AIModelEngine._nms_indices(tied_boxes, np.ones(3, dtype=np.float32), 0.5)

    # TTA fusion fixture (from test_red_1000_pass2_guard_and_tta_fusion)
    ob = np.array([[100.0, 100.0, 170.0, 160.0], [200.0, 100.0, 270.0, 160.0]], dtype=np.float32)
    os_ = np.array([0.85, 0.25], dtype=np.float32)
    oc = np.array([2, 2], dtype=int)
    fb = np.array([[274.0, 100.0, 344.0, 160.0]], dtype=np.float32)
    fs = np.array([0.55], dtype=np.float32)
    fc = np.array([2], dtype=int)
    rb, rs, rc = app.fuse_tta_packet_views(ob, os_, oc, fb, fs, fc, img_w=544, high_conf=0.34, rescue_conf=0.22)

    payload = {
        "capacity_cases": capacity_cases,
        "smart_dedup": {
            "boxes": dedup_b.tolist(),
            "scores": dedup_s.tolist(),
            "classes": dedup_c.tolist(),
            "expected_boxes": kb.tolist(),
            "expected_scores": ks.tolist(),
            "expected_classes": kc.tolist(),
        },
        "postprocess": {
            "boxes": pp_b.tolist(),
            "scores": pp_s.tolist(),
            "classes": pp_c.tolist(),
            "img_w": 1280,
            "img_h": 720,
            "conf_thresh": 0.40,
            "crate_thresh": 0.28,
            "expected_boxes": ppb.tolist(),
            "expected_scores": pps.tolist(),
            "expected_classes": ppc.tolist(),
            "tied_nms_boxes": tied_boxes.tolist(),
            "tied_nms_expected_indices": tied_idx.tolist(),
        },
        "tta_fusion": {
            "orig_boxes": ob.tolist(),
            "orig_scores": os_.tolist(),
            "orig_classes": oc.tolist(),
            "flip_boxes": fb.tolist(),
            "flip_scores": fs.tolist(),
            "flip_classes": fc.tolist(),
            "img_w": 544,
            "high_conf": 0.34,
            "rescue_conf": 0.22,
            "expected_boxes": rb.tolist(),
            "expected_scores": rs.tolist(),
            "expected_classes": rc.tolist(),
        },
    }
    (FIXTURES_DIR / "capacity_and_dedup.json").write_text(json.dumps(payload, indent=2), encoding="utf-8")


def export_tracking_and_consensus(app) -> None:
    # 1. Kalman filter exact trace
    kf = app.KalmanBoxTracker([100, 150, 420, 510])
    kf_trace = []
    for step in range(10):
        pred = kf.predict()
        meas = [100 + (step + 1) * 28, 150 + (step + 1) * 2, 420 + (step + 1) * 28, 510 + (step + 1) * 2]
        kf.update(meas)
        kf_trace.append({
            "step": step,
            "pred_bbox": pred,
            "meas_bbox": meas,
            "post_bbox": kf.get_bbox(),
            "center": list(kf.center),
            "velocity": list(kf.velocity),
            "x": kf.x.tolist(),
        })

    # 2. Merged adjacent crates split (divider wall dark gap at x=640)
    img_w, img_h = 1280, 720
    frame_merged = np.full((img_h, img_w, 3), 180, dtype=np.uint8)
    frame_merged[140:560, 634:646] = 25
    merged_crate = np.array([[200, 140, 1080, 560]], dtype=np.float32)
    left_pkts = np.array(
        [[220 + c * 64, 170 + r * 85, 276 + c * 64, 245 + r * 85] for r in range(4) for c in range(6)],
        dtype=np.float32,
    )
    right_pkts = np.array(
        [[660 + c * 64, 170 + r * 85, 716 + c * 64, 245 + r * 85] for r in range(4) for c in range(6)],
        dtype=np.float32,
    )
    m_boxes = np.vstack([merged_crate, left_pkts, right_pkts])
    m_scores = np.full((len(m_boxes),), 0.92, dtype=np.float32)
    m_classes = np.array([1] + [2] * 48, dtype=int)
    worker = app.VideoCameraStream.__new__(app.VideoCameraStream)
    split_out = worker._segment_crates_and_packets(
        m_boxes, m_scores, m_classes, img_w, img_h,
        axis_hint="horizontal", ref_w=440.0, ref_h=420.0, raw_frame_bgr=frame_merged,
    )

    # 3. Exit-only ramp-up & two simultaneous trays scenarios
    def _run_sequence(steps_spec, error_correction=False):
        stream = app.VideoCameraStream(start_capture=False)
        stream.source_type = "cctv"
        logged = []
        orig_ec = app.state.error_correction_enabled
        orig_auto = app.state.auto_log_enabled
        app.state.error_correction_enabled = error_correction
        app.state.auto_log_enabled = True
        blank = np.full((720, 1280, 3), 120, dtype=np.uint8)
        frame_outputs = []
        with patch.object(stream, "log_crate", lambda s, f: logged.append(s)):
            for idx, (b, s, c, now_t) in enumerate(steps_spec):
                ann, res = stream._process_detections(
                    blank, b, s, c, 30.0, 5.0, raw_frame_bgr=blank, draw_overlay=False
                )
                stream._handle_crate_lifecycle(res, ann, now=now_t)
                frame_outputs.append({
                    "step": idx,
                    "has_crate": res["has_crate"],
                    "dominant_id": res["dominant_id"],
                    "verified_packets": res["verified_packets"],
                    "verdict": res["verdict"],
                    "verdict_level": res["verdict_level"],
                    "active_in_roi": res["active_in_roi"],
                    "active_in_gate": res["active_in_gate"],
                    "active_is_scanning": res["active_is_scanning"],
                    "active_is_passed_locked": res["active_is_passed_locked"],
                    "logged_so_far": len(logged),
                })
        app.state.error_correction_enabled = orig_ec
        app.state.auto_log_enabled = orig_auto
        return frame_outputs, logged

    # Scenario A: exit-only ramp up (test_exit_only_logging_waits_for_full_pass_and_ramp_up)
    seq_a = []
    for step in range(8):
        b, s, c = _make_teammate_frame_detections(0, 200 + step * 18, min(4, 1 + step // 2))
        seq_a.append((b, s, c, 10.0 + step * 0.03))
    for step, cnt in enumerate([6, 7, 8, 9, 10, 10, 11, 11, 11, 12, 12, 12, 12, 12, 12, 12, 11, 12]):
        x1 = 160 + step * 35
        b, s, c = _make_teammate_frame_detections(x1, x1 + 340, cnt)
        seq_a.append((b, s, c, 11.0 + step * 0.03))
    for step in range(4):
        x1 = 860 + step * 65
        b, s, c = _make_teammate_frame_detections(x1, min(1280, x1 + 340), max(2, 10 - step * 3))
        seq_a.append((b, s, c, 12.0 + step * 0.03))
    eb, es, ec = np.empty((0, 4), np.float32), np.empty((0,), np.float32), np.empty((0,), int)
    for step in range(4):
        seq_a.append((eb, es, ec, 13.0 + step * 0.03))
    out_a, logged_a = _run_sequence(seq_a, error_correction=False)

    # Scenario B: two simultaneous trays (12/12 pass, 10/12 underfilled)
    seq_b = []
    for step in range(34):
        ax1 = 120 + step * 35
        ax2 = ax1 + 320
        ab, as_, ac = [], [], []
        if ax1 < 1230:
            ba, sa, ca = _make_teammate_frame_detections(ax1, ax2, 12 if ax2 <= 1220 else 4)
            ab.append(ba); as_.append(sa); ac.append(ca)
        if step >= 10:
            bx1 = 120 + (step - 10) * 35
            bx2 = bx1 + 320
            if bx1 < 1230:
                bb, sb, cb = _make_teammate_frame_detections(bx1, bx2, 10 if bx2 <= 1220 else 4)
                ab.append(bb); as_.append(sb); ac.append(cb)
        if ab:
            seq_b.append((np.vstack(ab), np.concatenate(as_), np.concatenate(ac), 30.0 + step * 0.03))
        else:
            seq_b.append((eb, es, ec, 30.0 + step * 0.03))
    for step in range(5):
        seq_b.append((eb, es, ec, 32.0 + step * 0.03))
    out_b, logged_b = _run_sequence(seq_b, error_correction=False)

    # Scenario C: pass-once-and-move-on
    seq_c = []
    for step in range(7):
        x1 = 360 + step * 35
        seq_c.append((*_make_teammate_frame_detections(x1, x1 + 340, 12), 40.0 + step * 0.04))
    for step in range(6):
        b1, s1, c1 = _make_teammate_frame_detections(605 + step * 35, 605 + step * 35 + 340, 4)
        b2, s2, c2 = _make_teammate_frame_detections(220 + step * 35, 220 + step * 35 + 340, 10)
        seq_c.append((np.vstack([b1, b2]), np.concatenate([s1, s2]), np.concatenate([c1, c2]), 41.0 + step * 0.04))
    for step in range(6):
        x1 = 440 + step * 45
        seq_c.append((*_make_teammate_frame_detections(x1, x1 + 340, 10), 42.0 + step * 0.04))
    out_c, logged_c = _run_sequence(seq_c, error_correction=False)

    # 4. Consensus cases
    reg = app.CrateAccuracyRegulator()
    reg.motion_axis = "horizontal"
    consensus_cases = []

    def _add_consensus(name, obs_list, ec=False):
        tr = app.CrateTrackRecord(track_id=1, bbox=[420, 150, 820, 520], center=(620.0, 335.0))
        tr.roi_observations.extend(obs_list)
        res = reg._compute_pass_consensus(tr, error_correction=ec)
        consensus_cases.append({"name": name, "error_correction": ec, "observations": obs_list, "expected": res})

    _add_consensus("upper_cluster_vs_glare", [
        {
            "raw_count": cnt,
            "variant_counts_weighted": {"red_500" if cnt < 10 else "gold_500": float(cnt) * 0.4},
            "variant_counts": {"red_500" if cnt < 10 else "gold_500": cnt},
            "cx_norm": 0.30 + i * 0.04,
            "cy_norm": 0.42,
            "conf_sum": float(cnt) * 0.4,
        }
        for i, cnt in enumerate([7, 7, 7, 8, 8, 8, 22, 23, 24, 23, 22])
    ])
    _add_consensus("overfill_dominance_guard", [
        {
            "raw_count": 25 if i < 18 else 24,
            "variant_counts_weighted": {"blue_500": float(25 if i < 18 else 24) * 0.9},
            "variant_counts": {"blue_500": 25 if i < 18 else 24},
            "cx_norm": 0.5,
            "cy_norm": 0.5,
            "conf_sum": float(25 if i < 18 else 24) * 0.85,
        }
        for i in range(58)
    ])
    _add_consensus("blue_200_stray_no_hijack_red", [
        {
            "raw_count": 12,
            "variant_counts_weighted": {"red_1000": 10.5, "blue_200": 0.4} if i < 3 else {"red_1000": 11.4},
            "variant_counts": {"red_1000": 11, "blue_200": 1} if i < 3 else {"red_1000": 12},
            "cx_norm": 0.30 + i * 0.04,
            "cy_norm": 0.46,
            "conf_sum": 10.9 if i < 3 else 11.4,
        }
        for i in range(10)
    ])
    _add_consensus("blue_200_genuine_60", [
        {
            "raw_count": 22,
            "variant_counts_weighted": {"blue_200": 12.8, "blue_500": 3.6},
            "variant_counts": {"blue_200": 16, "blue_500": 6},
            "cx_norm": 0.30 + i * 0.04,
            "cy_norm": 0.46,
            "conf_sum": 16.4,
        }
        for i in range(10)
    ])

    payload = {
        "kalman_trace": kf_trace,
        "merged_crate_split": {
            "img_w": img_w,
            "img_h": img_h,
            "divider_x_range": [634, 646],
            "divider_y_range": [140, 560],
            "bg_val": 180,
            "divider_val": 25,
            "boxes": m_boxes.tolist(),
            "scores": m_scores.tolist(),
            "classes": m_classes.tolist(),
            "expected_crates": [
                {
                    "bbox": c["bbox"],
                    "raw_bbox": c["raw_bbox"],
                    "total_optical_packets": c["total_optical_packets"],
                    "variant_counts": c["variant_counts"],
                }
                for c in split_out
            ],
        },
        "sequences": {
            "exit_only_ramp_up": {
                "steps": [{"boxes": b.tolist(), "scores": s.tolist(), "classes": c.tolist(), "now": t} for b, s, c, t in seq_a],
                "expected_frames": out_a,
                "expected_logged": logged_a,
            },
            "two_simultaneous_trays": {
                "steps": [{"boxes": b.tolist(), "scores": s.tolist(), "classes": c.tolist(), "now": t} for b, s, c, t in seq_b],
                "expected_frames": out_b,
                "expected_logged": logged_b,
            },
            "pass_once_and_move_on": {
                "steps": [{"boxes": b.tolist(), "scores": s.tolist(), "classes": c.tolist(), "now": t} for b, s, c, t in seq_c],
                "expected_frames": out_c,
                "expected_logged": logged_c,
            },
        },
        "consensus_cases": consensus_cases,
    }
    (FIXTURES_DIR / "tracking_and_consensus.json").write_text(json.dumps(payload, indent=2), encoding="utf-8")


def export_shift_logs() -> None:
    sys.path.insert(0, str(PROJECT_ROOT / "web_dashboard"))
    from shift_logs import _parse_breakdown, classify_shift

    timestamps = [
        "2026-11-29T09:00:00",
        "2026-11-29T13:59:59",
        "2026-11-29T14:00:00",
        "2026-11-29T20:59:59",
        "2026-11-29T21:00:00",
        "2026-11-30T05:30:00",
        "2026-11-29T07:15:00",
    ]
    shift_cases = []
    for ts in timestamps:
        dt = datetime.fromisoformat(ts)
        info = classify_shift(dt)
        shift_cases.append({"iso": ts, "rel_dir": info.rel_dir.as_posix(), "info": info.to_dict()})

    breakdown_cases = [
        {"raw": '{"blue_500": 24}', "expected": _parse_breakdown('{"blue_500": 24}')},
        {"raw": "{'red_1000': 14}", "expected": _parse_breakdown("{'red_1000': 14}")},
        {"raw": "", "expected": _parse_breakdown("")},
        {"raw": "invalid", "expected": _parse_breakdown("invalid")},
    ]
    (FIXTURES_DIR / "shift_logs.json").write_text(
        json.dumps({"shift_cases": shift_cases, "breakdown_cases": breakdown_cases}, indent=2),
        encoding="utf-8",
    )


def export_cv_parity(app) -> None:
    from conveyor_crate_tracker import ConveyorMotionDetector

    # 1. Bilinear half-pixel resize parity
    rng = np.random.default_rng(42)
    src_u8 = rng.integers(0, 256, size=(24, 32, 3), dtype=np.uint8)
    src_f = (src_u8.astype(np.float32) / 255.0).transpose(2, 0, 1)
    resized_down = app.bilinear_resize_half_pixel(src_f, 16, 16)
    resized_up = app.bilinear_resize_half_pixel(src_f, 48, 64)

    # 2. CLAHE + Gamma LUT parity
    normal_crop = np.full((120, 120, 3), 120, dtype=np.uint8)
    glare_crop = np.full((120, 120, 3), 235, dtype=np.uint8)
    glare_crop[:10, :] = 60
    glare_crop[-10:, :] = 60
    glare_crop[30:90, 30:90] = 250
    sample_img = cv2.imread(str(PROJECT_ROOT / "aavin_deployment_package" / "test_samples" / "sample_purple_crate_40pkts.jpg"))
    real_crop = cv2.resize(sample_img, (160, 160), interpolation=cv2.INTER_AREA)

    clahe_cases = []
    for name, crop in [("normal_120", normal_crop), ("glare_120", glare_crop), ("sample_real_160", real_crop)]:
        out, did = app.enhance_crate_crop_for_inference(crop)
        clahe_cases.append({
            "name": name,
            "shape": list(crop.shape),
            "did_enhance": bool(did),
            "input_bgr_b64": _b64(crop),
            "expected_bgr_b64": _b64(out),
        })

    # 3. 160x120 sparse LK Optical Flow parity (synthetic translating texture + real demo frames)
    synth_frames = []
    base_tex = np.zeros((240, 320, 3), dtype=np.uint8)
    for y in range(20, 220, 24):
        for x in range(20, 300, 24):
            cv2.circle(base_tex, (x, y), 4, (200, 210, 220), -1)
            cv2.rectangle(base_tex, (x + 8, y + 8), (x + 15, y + 15), (90, 140, 190), -1)
    for i in range(12):
        M = np.float32([[1, 0, i * 6.0], [0, 1, 0]])
        synth_frames.append(cv2.warpAffine(base_tex, M, (320, 240), borderMode=cv2.BORDER_WRAP))

    cap = cv2.VideoCapture(str(PROJECT_ROOT / "web_dashboard" / "uploads" / "conveyor_inspection_demo.mp4"))
    real_flow_frames = []
    for _ in range(12):
        ok, im = cap.read()
        if not ok:
            break
        real_flow_frames.append(app.CameraThreadReader._normalize_frame(im))
    cap.release()

    flow_cases = []
    for name, frames_list, embed_frames in [
        ("synth_horiz_6px", synth_frames, True),
        ("demo_720p_12frames", real_flow_frames, False),
    ]:
        det = ConveyorMotionDetector()
        steps = []
        for idx, fr in enumerate(frames_list):
            h_f, w_f = fr.shape[:2]
            roi_bgr = fr[int(h_f * 0.2):int(h_f * 0.8), int(w_f * 0.2):int(w_f * 0.8)]
            roi_gray = cv2.cvtColor(cv2.resize(roi_bgr, (160, 120), interpolation=cv2.INTER_AREA), cv2.COLOR_BGR2GRAY)
            st = det.update(fr, [], dt=1.0 / 25.0)
            step_rec = {
                "idx": idx,
                "roi_gray_160x120_b64": _b64(roi_gray),
                "state": st.value,
                "current_speed_px": float(det.current_speed_px),
                "dominant_axis": det.dominant_axis,
                "last_history_speed": float(det.history[-1]),
            }
            if embed_frames:
                step_rec["frame_bgr_b64"] = _b64(fr)
            steps.append(step_rec)
        flow_cases.append({
            "name": name,
            "shape": list(frames_list[0].shape),
            "dt": 1.0 / 25.0,
            "video_rel": None if embed_frames else "web_dashboard/uploads/conveyor_inspection_demo.mp4",
            "steps": steps,
        })

    payload = {
        "bilinear": {
            "src_shape": list(src_u8.shape),
            "src_u8_b64": _b64(src_u8),
            "down_shape": list(resized_down.shape),
            "down_f32_b64": _b64(resized_down),
            "up_shape": list(resized_up.shape),
            "up_f32_b64": _b64(resized_up),
        },
        "clahe_cases": clahe_cases,
        "optical_flow_cases": flow_cases,
    }
    (FIXTURES_DIR / "cv_parity.json").write_text(json.dumps(payload), encoding="utf-8")


def export_video_replay_oracle(app) -> None:
    clips = [
        ("demo_720p", PROJECT_ROOT / "web_dashboard" / "uploads" / "conveyor_inspection_demo.mp4", 120, "video"),
        ("cctv_5mp_mkv", PROJECT_ROOT / "web_dashboard" / "uploads" / "part001_170914_00000.mkv", 90, "cctv"),
    ]
    oracle = {}
    for clip_name, video_path, max_frames, src_type in clips:
        cap = cv2.VideoCapture(str(video_path))
        fps = float(cap.get(cv2.CAP_PROP_FPS) or 25.0)
        frames = []
        for _ in range(max_frames):
            ok, im = cap.read()
            if not ok:
                break
            norm = app.CameraThreadReader._normalize_frame(im)
            hq = im if im.shape[1] > norm.shape[1] else None
            frames.append((norm, hq))
        cap.release()

        stream = app.VideoCameraStream(start_capture=False)
        stream.source_type = src_type
        app.state.last_logged_time = 0.0
        checksum = hashlib.sha256()
        logged = []
        per_frame = []

        with patch.object(
            stream,
            "log_crate",
            lambda s, f, out=logged: out.append({
                "dominant_id": s["dominant_id"],
                "verified_packets": s["verified_packets"],
                "verdict": s["verdict"],
                "verdict_level": s["verdict_level"],
            }),
        ):
            for idx, (im, hq) in enumerate(frames):
                b1, s1, c1 = app.ai_engine.predict_bgr(im, 0.4)
                locked, hints = stream.accuracy_regulator.get_locked_and_dom_hints()
                b2, s2, c2 = stream._refine_small_crates(
                    im, b1, s1, c1, 0.4,
                    max_crops=1, hq_frame_bgr=hq, locked_pass_boxes=locked,
                    track_dom_hints=hints, allow_tta=(idx % 2 == 0),
                )
                ann, res = stream._process_detections(
                    im.copy(), b2, s2, c2, fps, 5.0,
                    motion_dt=1.0 / fps, raw_frame_bgr=im, draw_overlay=False,
                )
                outcome = {
                    key: res[key]
                    for key in (
                        "crates_in_view", "dominant_id", "raw_optical_packets",
                        "verified_packets", "expected_packets", "verdict",
                        "active_in_roi", "active_in_gate", "active_is_scanning",
                    )
                }
                checksum.update(json.dumps(outcome).encode())
                stream._handle_crate_lifecycle(res, ann, now=1.0 + idx / fps)
                per_frame.append({
                    "frame_idx": idx,
                    "pass1": {"boxes": b1.tolist(), "scores": s1.tolist(), "classes": c1.tolist()},
                    "pass2": {"boxes": b2.tolist(), "scores": s2.tolist(), "classes": c2.tolist()},
                    "outcome": outcome,
                })

        oracle[clip_name] = {
            "video_rel": video_path.relative_to(PROJECT_ROOT).as_posix(),
            "fps": fps,
            "frames_count": len(frames),
            "result_checksum": checksum.hexdigest(),
            "logged_crates": logged,
            "log_checksum": hashlib.sha256(json.dumps(logged).encode()).hexdigest(),
            "frames": per_frame,
        }
    (FIXTURES_DIR / "video_replay_oracle.json").write_text(json.dumps(oracle), encoding="utf-8")


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="aavin-golden-") as scratch:
        os.environ["AAVIN_DATA_DIR"] = scratch
        os.environ["AAVIN_DISABLE_CAPTURE_START"] = "1"
        os.environ["AAVIN_CAMERA_SOURCE"] = "sim"
        sys.path.insert(0, str(PROJECT_ROOT / "web_dashboard"))
        sys.path.insert(0, str(PROJECT_ROOT / "scripts"))
        import app

        try:
            export_capacity_and_dedup(app)
            export_tracking_and_consensus(app)
            export_shift_logs()
            export_cv_parity(app)
            export_video_replay_oracle(app)
        finally:
            app.camera_stream.stop()
            app.snapshot_writer.stop()
            app.nvenc_hls.stop()

    for p in sorted(FIXTURES_DIR.iterdir()):
        print(f"Exported {p.name}: {p.stat().st_size / 1024:.1f} KiB")


if __name__ == "__main__":
    main()
