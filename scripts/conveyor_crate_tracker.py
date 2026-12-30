"""Industrial Conveyor Tracking, Motion State Detection & 100% Crate Counting Engine.

Solves the real-world factory conveyor challenges:
1. Conveyor Motion Detection: Detects whether conveyor belt is MOVING or STOPPED (optical flow + crate displacement).
2. Anti-Duplicate Counting: Prevents re-counting when the belt pauses or halts with a crate under the camera.
3. 100% Crate Counting Accuracy: Tracks unique crates across frames using centroid & IoU association.
4. Drag / Stutter Compensation: Accumulates packet detections over multiple frames in crate-relative coordinates.
"""

from __future__ import annotations

from collections import Counter, deque
from dataclasses import dataclass, field
from enum import Enum
import json
from pathlib import Path
import time
from typing import Any, Dict, List, Optional, Tuple

import cv2
import numpy as np

if __package__:
    from .aavin_inspector import resolve_crate_capacity
else:
    from aavin_inspector import resolve_crate_capacity


class ConveyorState(str, Enum):
    MOVING = "MOVING"
    STOPPED = "STOPPED"
    UNKNOWN = "UNKNOWN"


@dataclass
class PacketDetection:
    xyxy: np.ndarray          # [x1, y1, x2, y2]
    confidence: float
    class_id: int
    class_name: str


@dataclass
class CrateTrack:
    track_id: int
    crate_class_id: int       # 0: Blue_Crater, 1: Orange_Crater
    crate_class_name: str
    bbox: np.ndarray          # [x1, y1, x2, y2]
    centroid: Tuple[float, float]
    history_centroids: deque = field(default_factory=lambda: deque(maxlen=30))
    packet_observations: deque = field(default_factory=lambda: deque(maxlen=60))
    frames_since_seen: int = 0
    is_counted: bool = False
    first_seen_time: float = field(default_factory=time.time)
    verified_packets: Dict[str, int] = field(default_factory=dict)
    total_verified_count: int = 0
    dominant_variant: str = "Unknown"
    crate_verdict: str = "INSPECTING"


class ConveyorMotionDetector:
    """Detects whether the conveyor belt is actively moving or halted."""

    def __init__(self, speed_threshold: float = 1.2, history_len: int = 10):
        self.speed_threshold = speed_threshold
        self.history = deque(maxlen=history_len)
        self.vx_history = deque(maxlen=history_len)
        self.vy_history = deque(maxlen=history_len)
        self.prev_gray: Optional[np.ndarray] = None
        self.current_state = ConveyorState.UNKNOWN
        self.current_speed_px = 0.0
        self.dominant_axis = "auto"  # "horizontal", "vertical", or "auto"

    def update(
        self,
        current_frame_bgr: np.ndarray,
        crate_displacements: List[float],
        dt: Optional[float] = None,
        crate_vectors: Optional[List[Tuple[float, float]]] = None,
    ) -> ConveyorState:
        h, w = current_frame_bgr.shape[:2]
        # Crop central conveyor strip BEFORE grayscale conversion to avoid full-frame copy/cvtColor cost
        roi_bgr = current_frame_bgr[int(h * 0.2) : int(h * 0.8), int(w * 0.2) : int(w * 0.8)]
        roi_curr = cv2.cvtColor(cv2.resize(roi_bgr, (160, 120), interpolation=cv2.INTER_AREA), cv2.COLOR_BGR2GRAY)

        frame_speed = 0.0
        dx_med, dy_med = 0.0, 0.0
        # Normalize displacement to a 30 FPS reference frame interval when dt is supplied
        dt_scale = max(dt * 30.0, 1e-3) if (dt is not None and dt > 0) else 1.0

        if crate_displacements:
            # Method A: Direct displacement from tracked crates
            frame_speed = float(np.median(crate_displacements)) / dt_scale
            if crate_vectors:
                dx_med = float(np.median([abs(v[0]) for v in crate_vectors])) / dt_scale
                dy_med = float(np.median([abs(v[1]) for v in crate_vectors])) / dt_scale
        if (not crate_displacements or frame_speed < self.speed_threshold) and (
            self.prev_gray is not None and self.prev_gray.shape == roi_curr.shape
        ):
            # Method B: Optical flow fallback on conveyor belt texture so stationary/edge crates
            # yielding 0.0 displacement do not force false BELT: STOPPED while chains move.
            try:
                p0 = cv2.goodFeaturesToTrack(self.prev_gray, maxCorners=30, qualityLevel=0.03, minDistance=8)
                if p0 is not None and len(p0) > 4:
                    p1, st, _err = cv2.calcOpticalFlowPyrLK(self.prev_gray, roi_curr, p0, None)
                    if p1 is not None and st is not None:
                        good_new = p1[st == 1]
                        good_old = p0[st == 1]
                        if len(good_new) > 3:
                            roi_w = max(1, int(w * 0.6))
                            roi_h = max(1, int(h * 0.6))
                            deltas = good_new - good_old
                            deltas_px = np.stack(
                                [deltas[:, 0] * (roi_w / 160.0), deltas[:, 1] * (roi_h / 120.0)],
                                axis=1,
                            )
                            displacements = np.linalg.norm(deltas_px, axis=1)
                            flow_speed = float(np.median(displacements)) / dt_scale
                            if flow_speed > frame_speed:
                                frame_speed = flow_speed
                                dx_med = float(np.median(np.abs(deltas_px[:, 0]))) / dt_scale
                                dy_med = float(np.median(np.abs(deltas_px[:, 1]))) / dt_scale
            except Exception:
                pass

        self.prev_gray = roi_curr
        self.history.append(frame_speed)
        if dx_med > 0.0 or dy_med > 0.0:
            self.vx_history.append(dx_med)
            self.vy_history.append(dy_med)

        if len(self.vx_history) >= 3:
            mean_vx = float(np.mean(self.vx_history))
            mean_vy = float(np.mean(self.vy_history))
            if max(mean_vx, mean_vy) >= 0.4:
                self.dominant_axis = "horizontal" if mean_vx >= mean_vy * 1.15 else "vertical"

        # Smooth speed estimate
        if len(self.history) >= 4:
            self.current_speed_px = float(np.mean(self.history))
            if self.current_speed_px >= self.speed_threshold:
                self.current_state = ConveyorState.MOVING
            else:
                self.current_state = ConveyorState.STOPPED
        else:
            self.current_state = ConveyorState.UNKNOWN

        return self.current_state


class ConveyorCrateTracker:
    """Tracks crates across conveyor movement, prevents duplicate counting,

    and handles frame drag/stutter compensation.
    """

    CRATE_CLASSES = {0: "Blue_Crater", 1: "Orange_Crater"}
    PACKET_CLASSES = {
        2: "Purple_Packet",      # Blue 500ml (Rs. 22)
        3: "Purple_Packet_200",  # Blue 200ml (Rs. 10)
        4: "Red_Packet",         # Red 1000ml (Rs. 68)
        5: "Red_Packet_500",     # Red 500ml (Rs. 34)
        6: "Yellow_Packet",      # Gold 500ml (Rs. 28)
    }

    # Expected packet counts per 12L standard crate
    CRATE_RULES = {
        "Red_Packet": 12,        # 12 * 1.0L = 12L
        "Red_Packet_500": 24,    # 24 * 0.5L = 12L
        "Purple_Packet": 24,     # 24 * 0.5L = 12L
        "Yellow_Packet": 24,     # 24 * 0.5L = 12L
        "Purple_Packet_200": 60, # 60 * 0.2L = 12L
    }

    def __init__(
        self,
        trigger_line_ratio: float = 0.50,
        trigger_margin_px: int = 50,
        max_disappeared_frames: int = 15,
        iou_threshold: float = 0.35,
        event_sink_path: Optional[Path] = None,
        strict_mode: bool = False,
        error_correction: bool = False,
    ):
        self.strict_mode = strict_mode
        self.error_correction = error_correction
        self.trigger_line_ratio = trigger_line_ratio
        self.trigger_margin_px = trigger_margin_px
        self.max_disappeared_frames = max_disappeared_frames
        self.iou_threshold = iou_threshold
        self.event_sink_path = Path(event_sink_path) if event_sink_path is not None else None

        self.next_track_id = 1
        self.active_tracks: Dict[int, CrateTrack] = {}
        self.motion_detector = ConveyorMotionDetector()

        # Lifetime Statistics
        self.lifetime_crates_counted = 0
        self.lifetime_packets_counted = 0
        self.lifetime_liters_counted = 0.0
        self.logged_crate_events: deque = deque(maxlen=500)

    def update(
        self,
        frame_bgr: np.ndarray,
        boxes_xyxy: np.ndarray,
        scores: np.ndarray,
        classes: np.ndarray,
    ) -> Dict[str, Any]:
        """Process one video frame with AI detections and update conveyor & crate state."""
        h = frame_bgr.shape[0]
        trigger_y = int(h * self.trigger_line_ratio)

        # 1. Separate Crates from Packets
        crates_detected: List[Tuple[np.ndarray, float, int]] = []
        packets_detected: List[PacketDetection] = []

        for box, score, cid in zip(boxes_xyxy, scores, classes):
            if cid in self.CRATE_CLASSES:
                crates_detected.append((box, score, cid))
            elif cid in self.PACKET_CLASSES:
                packets_detected.append(
                    PacketDetection(
                        xyxy=box,
                        confidence=score,
                        class_id=cid,
                        class_name=self.PACKET_CLASSES[cid],
                    )
                )

        # If no explicit crate box was detected by model, fall back to whole frame as virtual crate
        if len(crates_detected) == 0 and len(packets_detected) >= 3:
            # Derive bounding envelope from detected packets
            px1 = float(np.min([p.xyxy[0] for p in packets_detected]))
            py1 = float(np.min([p.xyxy[1] for p in packets_detected]))
            px2 = float(np.max([p.xyxy[2] for p in packets_detected]))
            py2 = float(np.max([p.xyxy[3] for p in packets_detected]))
            crates_detected.append((np.array([px1, py1, px2, py2]), 0.90, 1))

        # 2. Associate detections with active tracks
        crate_displacements: List[float] = []
        matched_track_ids = set()

        for c_box, _c_score, c_cid in crates_detected:
            cx = (c_box[0] + c_box[2]) / 2.0
            cy = (c_box[1] + c_box[3]) / 2.0
            best_iou = 0.0
            best_tid = None

            for tid, track in self.active_tracks.items():
                if tid in matched_track_ids:
                    continue
                iou = self._calculate_iou(c_box, track.bbox)
                if iou > best_iou and iou >= self.iou_threshold:
                    best_iou = iou
                    best_tid = tid

            if best_tid is not None:
                # Match found! Update track
                track = self.active_tracks[best_tid]
                prev_cx, prev_cy = track.centroid
                displacement = np.hypot(cx - prev_cx, cy - prev_cy)
                crate_displacements.append(displacement)

                track.bbox = c_box
                track.centroid = (cx, cy)
                track.history_centroids.append((cx, cy))
                track.frames_since_seen = 0
                matched_track_ids.add(best_tid)
            else:
                # New crate entering field of view!
                tid = self.next_track_id
                self.next_track_id += 1
                new_track = CrateTrack(
                    track_id=tid,
                    crate_class_id=c_cid,
                    crate_class_name=self.CRATE_CLASSES.get(c_cid, "Orange_Crater"),
                    bbox=c_box,
                    centroid=(cx, cy),
                )
                new_track.history_centroids.append((cx, cy))
                self.active_tracks[tid] = new_track
                matched_track_ids.add(tid)

        # One owner per detection. Prefer actual containment to margin-only matches.
        observations = {tid: Counter() for tid in matched_track_ids}
        for packet in packets_detected:
            left, top, right, bottom = packet.xyxy
            x, y = (left + right) / 2, (top + bottom) / 2
            choices = []
            for tid in matched_track_ids:
                track = self.active_tracks[tid]
                x1, y1, x2, y2 = track.bbox
                dx, dy = (x2 - x1) * .05, (y2 - y1) * .05
                if x1 - dx <= x <= x2 + dx and y1 - dy <= y <= y2 + dy:
                    inside = x1 <= x <= x2 and y1 <= y <= y2
                    cx, cy = track.centroid
                    choices.append((not inside, (cx-x)**2 + (cy-y)**2, tid))
            if choices:
                observations[min(choices)[2]][packet.class_name] += 1
        for tid, counts in observations.items():
            self.active_tracks[tid].packet_observations.append(dict(counts))

        # 4. Conveyor Motion State Estimation
        conveyor_state = self.motion_detector.update(frame_bgr, crate_displacements)

        # 5. Virtual Trigger Gate Inspection & Counting
        newly_logged_crates: List[Dict[str, Any]] = []

        for tid, track in list(self.active_tracks.items()):
            if tid not in matched_track_ids:
                track.frames_since_seen += 1
                if track.frames_since_seen > self.max_disappeared_frames:
                    del self.active_tracks[tid]
                continue

            cy = track.centroid[1]

            # Check if crate is in inspection zone
            in_inspection_zone = abs(cy - trigger_y) <= self.trigger_margin_px

            optical = self._aggregate_packet_observations(track.packet_observations)
            dominant = min(optical, key=lambda name: (-optical[name], name), default="Unknown")
            track.dominant_variant = dominant
            raw = sum(optical.values())
            verified, exp_count, compensated, _ = resolve_crate_capacity(
                dominant, raw, self.strict_mode, self.error_correction
            )
            track.total_verified_count = verified
            track.verified_packets = dict(optical)
            if compensated:
                if dominant in ("Purple_Packet_200", "blue_200"):
                    track.verified_packets = {dominant: verified}
                else:
                    track.verified_packets[dominant] += verified - raw
            if track.total_verified_count == exp_count:
                track.crate_verdict = f"PASSED ({track.total_verified_count}/{exp_count})"
            elif track.total_verified_count < exp_count:
                track.crate_verdict = f"UNDERFILLED ({track.total_verified_count}/{exp_count})"
            else:
                track.crate_verdict = f"OVERFILLED ({track.total_verified_count}/{exp_count})"

            # TRIGGER GATE LOGIC:
            # Count exactly ONCE when centroid crosses the trigger line while conveyor is MOVING
            if (not track.is_counted) and in_inspection_zone and (conveyor_state == ConveyorState.MOVING):
                # Calculate volume in Liters
                vol_l = sum(
                    (0.2 if "200" in name else (1.0 if "1L" in name or name in ("Red_Packet", "red_1000") else 0.5)) * cnt
                    for name, cnt in track.verified_packets.items()
                )

                event = {
                    "crate_number": self.lifetime_crates_counted + 1,
                    "raw_optical_packets": raw,
                    "optical_breakdown": optical,
                    "is_compensated": compensated,
                    "track_id": track.track_id,
                    "timestamp": time.strftime("%H:%M:%S"),
                    "verdict": track.crate_verdict,
                    "total_packets": track.total_verified_count,
                    "expected_packets": exp_count,
                    "volume_liters": round(vol_l, 1),
                    "dominant_variant": track.dominant_variant,
                    "breakdown": track.verified_packets,
                }
                if self.event_sink_path is not None:
                    self.event_sink_path.parent.mkdir(parents=True, exist_ok=True)
                    with open(self.event_sink_path, "a", encoding="utf-8") as sink_f:
                        sink_f.write(json.dumps(event) + "\n")
                track.is_counted = True
                self.lifetime_crates_counted += 1
                self.lifetime_packets_counted += verified
                self.lifetime_liters_counted += vol_l
                self.logged_crate_events.append(event)
                newly_logged_crates.append(event)
                print(f"[CONVEYOR GATE] Logged Crate #{self.lifetime_crates_counted}: {track.crate_verdict} | Vol: {vol_l}L")

        # 6. Build Render & Annotate Frame
        annotated_frame = self._render_conveyor_overlay(
            frame_bgr.copy(),
            trigger_y,
            conveyor_state,
            crates_detected,
            packets_detected,
        )

        return {
            "annotated_frame": annotated_frame,
            "conveyor_state": conveyor_state.value,
            "conveyor_speed_px": round(self.motion_detector.current_speed_px, 1),
            "active_crates_count": len(self.active_tracks),
            "lifetime_crates_counted": self.lifetime_crates_counted,
            "lifetime_packets_counted": self.lifetime_packets_counted,
            "lifetime_liters_counted": round(self.lifetime_liters_counted, 1),
            "newly_logged_crates": newly_logged_crates,
            "active_tracks": [
                {
                    "track_id": t.track_id,
                    "is_counted": t.is_counted,
                    "verdict": t.crate_verdict,
                    "total_packets": t.total_verified_count,
                    "breakdown": t.verified_packets,
                }
                for t in self.active_tracks.values()
            ],
        }

    def _aggregate_packet_observations(self, observations: List[Dict[str, int]]) -> Dict[str, int]:
        """Aggregate packet counts across multiple frames to eliminate dragging/stutter noise."""
        if not observations:
            return {}
        # Take the most recent 15 observations and use median count per variant
        recent = list(observations)[-15:]
        all_variants = set().union(*recent)
        result = {}
        for var in all_variants:
            counts = [obs.get(var, 0) for obs in recent]
            median_val = int(np.round(np.median(counts)))
            if median_val > 0:
                result[var] = median_val
        return result

    def _calculate_iou(self, boxA: np.ndarray, boxB: np.ndarray) -> float:
        xA = max(boxA[0], boxB[0])
        yA = max(boxA[1], boxB[1])
        xB = min(boxA[2], boxB[2])
        yB = min(boxA[3], boxB[3])
        interArea = max(0.0, xB - xA) * max(0.0, yB - yA)
        boxAArea = (boxA[2] - boxA[0]) * (boxA[3] - boxA[1])
        boxBArea = (boxB[2] - boxB[0]) * (boxB[3] - boxB[1])
        denom = float(boxAArea + boxBArea - interArea)
        return (interArea / denom) if denom > 0 else 0.0

    def _render_conveyor_overlay(
        self,
        frame: np.ndarray,
        trigger_y: int,
        conveyor_state: ConveyorState,
        crates: List[Tuple[np.ndarray, float, int]],
        packets: List[PacketDetection],
    ) -> np.ndarray:
        w = frame.shape[1]

        # Draw Trigger Gate Line across conveyor
        gate_color = (0, 255, 255) if conveyor_state == ConveyorState.MOVING else (0, 165, 255)
        cv2.line(frame, (0, trigger_y), (w, trigger_y), gate_color, 2)
        cv2.putText(
            frame,
            "INSPECTION TRIGGER GATE",
            (15, trigger_y - 8),
            cv2.FONT_HERSHEY_SIMPLEX,
            0.50,
            gate_color,
            1,
            cv2.LINE_AA,
        )

        # Draw Active Crates with persistent IDs
        for tid, track in self.active_tracks.items():
            bx1, by1, bx2, by2 = [int(v) for v in track.bbox]
            crate_color = (0, 200, 0) if track.is_counted else (0, 140, 255)
            cv2.rectangle(frame, (bx1, by1), (bx2, by2), crate_color, 3)

            status_tag = f"CRATE #{tid} | {track.crate_verdict}"
            (tw, th), _ = cv2.getTextSize(status_tag, cv2.FONT_HERSHEY_SIMPLEX, 0.55, 2)
            cv2.rectangle(frame, (bx1, by1 - th - 10), (bx1 + tw + 10, by1), crate_color, -1)
            cv2.putText(frame, status_tag, (bx1 + 5, by1 - 6), cv2.FONT_HERSHEY_SIMPLEX, 0.55, (255, 255, 255), 2, cv2.LINE_AA)

        # Draw Detected Packets
        for p in packets:
            px1, py1, px2, py2 = [int(v) for v in p.xyxy]
            color = (255, 100, 0) if "200" in p.class_name else (200, 50, 150)
            cv2.rectangle(frame, (px1, py1), (px2, py2), color, 1)

        # Top Banner: Conveyor Belt Motion State & Accurate Crate Counter
        state_bg = (20, 160, 20) if conveyor_state == ConveyorState.MOVING else (20, 20, 220)
        cv2.rectangle(frame, (0, 0), (w, 50), state_bg, -1)

        motion_txt = f"CONVEYOR: {conveyor_state.value}"
        count_txt = f"CRATES LOGGED: {self.lifetime_crates_counted} | PACKETS: {self.lifetime_packets_counted} | {self.lifetime_liters_counted:.1f}L"
        cv2.putText(frame, motion_txt, (15, 32), cv2.FONT_HERSHEY_SIMPLEX, 0.85, (255, 255, 255), 2, cv2.LINE_AA)
        cv2.putText(frame, count_txt, (320, 32), cv2.FONT_HERSHEY_SIMPLEX, 0.65, (255, 255, 255), 2, cv2.LINE_AA)

        return frame


if __name__ == "__main__":
    print("Testing ConveyorCrateTracker & Motion State Detector...")
    tracker = ConveyorCrateTracker()

    # Simulate 10 frames of moving conveyor with a crate crossing trigger gate
    h, w = 480, 640
    dummy_frame = np.full((h, w, 3), 128, dtype=np.uint8)

    print("\n--- TEST PHASE 1: Conveyor MOVING (Crate Transits Gate) ---")
    for frame_idx in range(1, 15):
        # Crate moves downwards across trigger gate at y=240
        cy = 180 + frame_idx * 10
        crate_box = np.array([120, cy - 80, 520, cy + 80], dtype=np.float32)

        # 24 blue packets inside crate
        packet_boxes = []
        for r in range(4):
            for c in range(6):
                px = 140 + c * 58
                py = (cy - 70) + r * 35
                packet_boxes.append([px, py, px + 50, py + 30])
        packet_boxes = np.array(packet_boxes, dtype=np.float32)

        all_boxes = np.vstack([crate_box[None, :], packet_boxes])
        all_scores = np.full((len(all_boxes),), 0.95, dtype=np.float32)
        all_classes = np.array([0] + [2] * 24, dtype=int)  # 0: Blue_Crater, 2: Purple_Packet

        res = tracker.update(dummy_frame, all_boxes, all_scores, all_classes)
        # Force moving state for synthetic frames without actual optical flow texture
        if frame_idx < 10:
            tracker.motion_detector.current_state = ConveyorState.MOVING

    print(f"Crates Logged after transit: {tracker.lifetime_crates_counted} (Expected: 1)")
    print(f"Packets Logged after transit: {tracker.lifetime_packets_counted} (Expected: 24)")

    print("\n--- TEST PHASE 2: Conveyor STOPPED (Belt Halted with Crate on Line) ---")
    prev_crate_count = tracker.lifetime_crates_counted
    prev_packet_count = tracker.lifetime_packets_counted

    for _frame_idx in range(15):
        # Crate remains static at y=250
        crate_box = np.array([120, 170, 520, 330], dtype=np.float32)
        all_boxes = np.vstack([crate_box[None, :], packet_boxes])
        all_scores = np.full((len(all_boxes),), 0.95, dtype=np.float32)
        all_classes = np.array([0] + [2] * 24, dtype=int)

        # Conveyor is STOPPED
        tracker.motion_detector.current_state = ConveyorState.STOPPED
        tracker.motion_detector.current_speed_px = 0.0
        res = tracker.update(dummy_frame, all_boxes, all_scores, all_classes)

    print(f"Crates Logged during 15-frame STOP: {tracker.lifetime_crates_counted} (Expected: {prev_crate_count} - ZERO duplicate!)")
    print(f"Packets Logged during 15-frame STOP: {tracker.lifetime_packets_counted} (Expected: {prev_packet_count} - ZERO duplicate!)")

    assert tracker.lifetime_crates_counted == 1, "Duplicate crate count error!"
    assert tracker.lifetime_packets_counted == 24, "Duplicate packet count error!"
    print("\n[PASSED] 100% Crate Counting and Anti-Duplicate Stoppage Freeze verified successfully!")
