"""Aavin Milk Packet Crate Inspector & Counter (Standalone Edge Deployment).

Runs on any standard PC (Windows / Linux) using CPU or GPU via ONNX Runtime.
Requires ZERO PyTorch and ZERO CUDA dependencies on the target PC.

Dependencies:
    pip install onnxruntime opencv-python numpy pillow
"""

from __future__ import annotations

import argparse
import csv
from datetime import datetime
import math
import os
import tempfile
from pathlib import Path
import sys
import time
from typing import Any, Tuple

import cv2
import numpy as np
from PIL import Image

def _preload_nvidia_libs():
    """Ensure bundled CUDA 13 / cuDNN / cuBLAS libraries in the venv are discoverable."""
    try:
        import ctypes
        venv_site = Path(sys.prefix) / "lib" / f"python{sys.version_info.major}.{sys.version_info.minor}" / "site-packages"
        for nd in venv_site.glob("nvidia/*/lib"):
            for so in sorted(nd.glob("*.so*")):
                try:
                    ctypes.CDLL(str(so), mode=ctypes.RTLD_GLOBAL)
                except Exception:
                    pass
    except Exception:
        pass

_preload_nvidia_libs()

# 7 Aavin SKUs (Roboflow index order)
CLASS_NAMES = [
    "Blue_Crater",
    "Orange_Crater",
    "Purple_Packet",
    "Purple_Packet_200",
    "Red_Packet",
    "Red_Packet_500",
    "Yellow_Packet",
]

CRATE_CONTAINER_CLASSES = {"Blue_Crater", "Orange_Crater"}

# Standard Crate Capacity Rules (12L standard; containers excluded)
CRATE_RULES = {
    "Purple_Packet": 24,       # 24 * 0.5L = 12L
    "Purple_Packet_200": 60,   # 60 * 0.2L = 12L
    "Yellow_Packet": 24,       # 24 * 0.5L = 12L
    "Red_Packet_500": 24,      # 24 * 0.5L = 12L
    "Red_Packet": 12,          # 12 * 1.0L = 12L
}

SKU_ALIASES = {
    "Purple_Packet": "blue_500",
    "Purple_Packet_200": "blue_200",
    "Red_Packet": "red_1000",
    "Red_Packet_500": "red_500",
    "Yellow_Packet": "gold_500",
}

CANONICAL_CRATE_RULES = {
    "blue_500": 24,
    "blue_200": 60,
    "red_1000": 12,
    "red_500": 24,
    "gold_500": 24,
}


def canonical_sku_id(sku: str) -> str:
    """Normalize raw detector label or alias to canonical SKU id."""
    return SKU_ALIASES.get(sku, sku)


def expected_crate_pkts(dominant_sku: str) -> int:
    """Return expected crate packet count matching aavin_core::expected_crate_pkts."""
    canon = canonical_sku_id(dominant_sku)
    return CANONICAL_CRATE_RULES.get(canon, CRATE_RULES.get(dominant_sku, 24))

# Color palette for visualization (BGR for OpenCV)
CLASS_COLORS = {
    "Blue_Crater": (255, 120, 0),       # Blue Container
    "Orange_Crater": (0, 140, 255),     # Orange Container
    "Purple_Packet": (180, 50, 150),    # Blue 500ml
    "Purple_Packet_200": (220, 100, 200),# Blue 200ml
    "Red_Packet": (40, 40, 220),        # Red 1L
    "Red_Packet_500": (0, 140, 255),    # Red 500ml
    "Yellow_Packet": (20, 210, 240),    # Gold 500ml
}


def resolve_crate_capacity(
    dominant_sku: str,
    raw_count: int,
    strict_mode: bool = False,
    error_correction: bool = False,
) -> Tuple[int, int, bool, str]:
    """
    Crate capacity resolver synchronized with aavin_core::resolve_crate_capacity.
    For 200ml packets (blue_200 / Purple_Packet_200), once detected (>0), counts as 60 packets.
    For all other SKUs, returns exact optical counts unless non-strict ±1 correction is enabled.
    """
    canon = canonical_sku_id(dominant_sku)
    expected = expected_crate_pkts(canon)

    # 200ml multi-layer stacking: automatically count as 60 packets once detected
    if canon == "blue_200":
        if raw_count > 0:
            is_comp = (raw_count != 60)
            note = (
                f"Layer Stack: {raw_count} visible -> 60 Packets (Full Crate)"
                if is_comp
                else "Exact 60 Packets (Full Crate)"
            )
            return 60, expected, is_comp, note
        return 0, expected, False, "Empty 200ml Crate (0 Packets)"

    if raw_count == expected:
        return raw_count, expected, False, f"Exact {expected} Packets (Direct Optical)"
    if error_correction and (not strict_mode) and raw_count > 0 and abs(raw_count - expected) == 1:
        return expected, expected, True, f"±1 Precision Pass: {raw_count} optical -> {expected} Packets"
    if raw_count > expected:
        return raw_count, expected, False, f"Overfilled (+{raw_count - expected} extra pkts)"
    return raw_count, expected, False, f"Underfilled (-{expected - raw_count} missing pkts)"


def bilinear_resize_half_pixel(src: np.ndarray, out_h: int, out_w: int) -> np.ndarray:
    """Torch-exact half-pixel center bilinear resize using NumPy."""
    src_h, src_w = src.shape[-2], src.shape[-1]
    src_y = (np.arange(out_h, dtype=np.float32) + 0.5) * (src_h / out_h) - 0.5
    src_x = (np.arange(out_w, dtype=np.float32) + 0.5) * (src_w / out_w) - 0.5
    src_y = np.clip(src_y, 0.0, src_h - 1)
    src_x = np.clip(src_x, 0.0, src_w - 1)
    y0 = np.floor(src_y).astype(np.int64)
    x0 = np.floor(src_x).astype(np.int64)
    y1 = np.minimum(y0 + 1, src_h - 1)
    x1 = np.minimum(x0 + 1, src_w - 1)
    dy = (src_y - y0)[:, None]
    dx = (src_x - x0)[None, :]
    if 3 * src_h < 4 * out_h:
        left = np.take(src, x0, axis=-1)
        right = np.take(src, x1, axis=-1)
        horizontal = (1 - dx) * left + dx * right
        out = (1 - dy) * horizontal[..., y0, :] + dy * horizontal[..., y1, :]
    else:
        a = src[..., y0[:, None], x0[None, :]]
        b = src[..., y0[:, None], x1[None, :]]
        c = src[..., y1[:, None], x0[None, :]]
        d = src[..., y1[:, None], x1[None, :]]
        out = (1 - dy) * ((1 - dx) * a + dx * b) + dy * ((1 - dx) * c + dx * d)
    return np.asarray(out, dtype=np.float32)


class AavinPacketDetector:
    def __init__(self, model_path: str | Path, confidence_thresh: float = 0.40):
        self.model_path = Path(model_path).resolve()
        if not self.model_path.exists():
            raise FileNotFoundError(f"Model file not found: {self.model_path}")

        self.conf_thresh = confidence_thresh
        self.in_h = 544
        self.in_w = 544
        self.is_pytorch = self.model_path.suffix.lower() in {".pth", ".ckpt", ".pt"}

        if self.is_pytorch:
            import torch
            from rfdetr import RFDETRNano

            self.device = "cuda" if torch.cuda.is_available() else "cpu"
            print(f"Loading PyTorch Checkpoint: {self.model_path.name} on {self.device}...")
            self.model = RFDETRNano(num_classes=7, pretrain_weights=str(self.model_path), device=self.device)
            if self.device == "cuda":
                torch.backends.cuda.matmul.allow_tf32 = True
                torch.backends.cudnn.allow_tf32 = True
                torch.backends.cudnn.benchmark = True
                self.model.inference(dtype=torch.float16)
                # Kernel pre-warmup
                try:
                    with torch.inference_mode():
                        _ = self.model.predict(Image.new("RGB", (self.in_w, self.in_h)), threshold=0.5)
                except Exception:
                    pass
            print("PyTorch GPU FP16 Mode Active (~60 FPS real-time)!")
        else:
            import onnxruntime as ort

            sess_options = ort.SessionOptions()
            sess_options.add_session_config_entry("session.intra_op.allow_spinning", "0")
            sess_options.add_session_config_entry("session.inter_op.allow_spinning", "0")

            # Choose best available provider
            providers = ["CUDAExecutionProvider", "CPUExecutionProvider"]
            available = ort.get_available_providers()
            selected = [p for p in providers if p in available] or ["CPUExecutionProvider"]

            print(f"Loading ONNX Model: {self.model_path.name}")
            print(f"Execution Provider: {selected[0]}")
            self.session = ort.InferenceSession(str(self.model_path), sess_options=sess_options, providers=selected)

            inp = self.session.get_inputs()[0]
            self.input_name = inp.name
            _, self.in_c, self.in_h, self.in_w = inp.shape

    def preprocess(self, img_input: Any) -> Tuple[np.ndarray, int, int]:
        if isinstance(img_input, Image.Image):
            orig_w, orig_h = img_input.size
            arr = np.asarray(img_input.convert("RGB"), dtype=np.float32) / 255.0
        else:
            orig_h, orig_w = img_input.shape[:2]
            arr = img_input.astype(np.float32) / 255.0

        chw = bilinear_resize_half_pixel(arr.transpose(2, 0, 1), self.in_h, self.in_w)
        mean = np.array([0.485, 0.456, 0.406], dtype=np.float32)[:, None, None]
        std = np.array([0.229, 0.224, 0.225], dtype=np.float32)[:, None, None]
        chw = (chw - mean) / std
        tensor = np.expand_dims(chw, axis=0).astype(np.float32)
        return tensor, orig_w, orig_h

    def infer(self, img_input: Any) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
        if self.is_pytorch:
            import torch
            with torch.inference_mode():
                dets = self.model.predict(img_input, threshold=self.conf_thresh, include_source_image=False)
            if len(dets) == 0:
                return np.empty((0, 4), dtype=np.float32), np.empty((0,), dtype=np.float32), np.empty((0,), dtype=int)
            return (
                np.asarray(dets.xyxy, dtype=np.float32),
                np.asarray(dets.confidence, dtype=np.float32),
                np.asarray(dets.class_id, dtype=int),
            )

        tensor, orig_w, orig_h = self.preprocess(img_input)
        raw_outputs = self.session.run(None, {self.input_name: tensor})

        # Find dets (cxcywh) and labels (logits)
        out_names = [o.name for o in self.session.get_outputs()]
        boxes_idx = next((i for i, name in enumerate(out_names) if "dets" in name), 0)
        logits_idx = next((i for i, name in enumerate(out_names) if "labels" in name), 1)

        dets = raw_outputs[boxes_idx][0]    # (300, 4)
        logits = raw_outputs[logits_idx][0]  # (300, 5)

        # Sigmoid activation on logits
        scores = 1.0 / (1.0 + np.exp(-np.clip(logits, -88, 88)))
        fg_scores = scores[:, : len(CLASS_NAMES)]  # Exclude background slot

        # Multi-class top-k selection
        num_queries, num_classes = fg_scores.shape
        flat_scores = fg_scores.reshape(-1)
        flat_idx = np.arange(flat_scores.shape[0])
        sort_order = np.lexsort((flat_idx, -flat_scores))
        top_idx = sort_order[:num_queries]

        top_scores = flat_scores[top_idx]
        top_queries = top_idx // num_classes
        top_classes = top_idx % num_classes

        # Thresholding
        keep = top_scores > self.conf_thresh
        kept_scores = top_scores[keep]
        kept_classes = top_classes[keep]
        kept_queries = top_queries[keep]

        if len(kept_scores) == 0:
            return np.empty((0, 4), dtype=np.float32), np.empty((0,), dtype=np.float32), np.empty((0,), dtype=int)

        # Convert cx, cy, w, h to xyxy
        cwh = dets[kept_queries]
        cx, cy, bw, bh = cwh[:, 0], cwh[:, 1], cwh[:, 2], cwh[:, 3]
        x1 = np.clip((cx - bw / 2.0) * orig_w, 0, orig_w)
        y1 = np.clip((cy - bh / 2.0) * orig_h, 0, orig_h)
        x2 = np.clip((cx + bw / 2.0) * orig_w, 0, orig_w)
        y2 = np.clip((cy + bh / 2.0) * orig_h, 0, orig_h)
        boxes_xyxy = np.stack([x1, y1, x2, y2], axis=1)

        return boxes_xyxy, kept_scores, kept_classes


def _point_in_box(cx: float, cy: float, box: tuple[float, float, float, float], pad: float = 18.0) -> bool:
    x1, y1, x2, y2 = box
    return (x1 - pad) <= cx <= (x2 + pad) and (y1 - pad) <= cy <= (y2 + pad)


def evaluate_crate_detections(
    boxes: np.ndarray,
    scores: np.ndarray,
    classes: np.ndarray,
    img_w: int,
    img_h: int,
) -> Tuple[dict[str, int], str, int, int, bool, str]:
    """Evaluate packet counts excluding crate container classes and isolating the active crate."""
    crate_boxes: list[tuple[float, float, float, float]] = []
    packet_items: list[tuple[str, float, float]] = []

    for box, _score, cls_id in zip(boxes, scores, classes):
        vals = [float(v) for v in box]
        if not all(math.isfinite(v) for v in vals):
            continue
        x1, y1, x2, y2 = vals
        if x2 <= x1 or y2 <= y1:
            continue
        idx = int(cls_id)
        cls_name = CLASS_NAMES[idx] if 0 <= idx < len(CLASS_NAMES) else f"ID_{idx}"
        if cls_name in CRATE_CONTAINER_CLASSES:
            crate_boxes.append((x1, y1, x2, y2))
        else:
            packet_items.append((cls_name, (x1 + x2) * 0.5, (y1 + y2) * 0.5))

    counts: dict[str, int] = {}
    if crate_boxes:
        cx_mid, cy_mid = img_w * 0.5, img_h * 0.5
        primary_crate = min(
            crate_boxes,
            key=lambda b: math.hypot(((b[0] + b[2]) * 0.5) - cx_mid, ((b[1] + b[3]) * 0.5) - cy_mid),
        )
        for cls_name, px, py in packet_items:
            if _point_in_box(px, py, primary_crate):
                counts[cls_name] = counts.get(cls_name, 0) + 1
    else:
        for cls_name, _px, _py in packet_items:
            counts[cls_name] = counts.get(cls_name, 0) + 1

    total_count = sum(counts.values())
    if counts:
        dominant_sku = min(counts.items(), key=lambda x: (-x[1], x[0]))[0]
        verified_count, expected, is_comp, note = resolve_crate_capacity(dominant_sku, total_count)
    elif crate_boxes:
        dominant_sku = "Empty_Crate"
        verified_count, expected, is_comp, note = 0, 24, False, "Empty Crate (0 Packets)"
    else:
        dominant_sku = "Unknown"
        verified_count, expected, is_comp, note = resolve_crate_capacity(dominant_sku, 0)
    return counts, dominant_sku, verified_count, expected, is_comp, note


def annotate_frame(
    cv_frame: np.ndarray,
    boxes: np.ndarray,
    scores: np.ndarray,
    classes: np.ndarray,
    image_name: str = "",
    fps: float = 0.0,
    latency_ms: float = 0.0,
    current_conf: float = 0.40,
) -> Tuple[np.ndarray, dict[str, int], str]:
    """Draw bounding boxes, counts, and crate verification banner."""
    h, w = cv_frame.shape[:2]

    for box, score, cls_id in zip(boxes, scores, classes):
        vals = [float(v) for v in box]
        if not all(math.isfinite(v) for v in vals):
            continue
        x1, y1, x2, y2 = [int(round(v)) for v in vals]
        if x2 <= x1 or y2 <= y1:
            continue
        sc = float(score)
        if not math.isfinite(sc):
            sc = 0.0
        idx = int(cls_id)
        cls_name = CLASS_NAMES[idx] if 0 <= idx < len(CLASS_NAMES) else f"ID_{idx}"
        color = CLASS_COLORS.get(cls_name, (0, 255, 0))

        # Box
        cv2.rectangle(cv_frame, (x1, y1), (x2, y2), color, 2)

        # Mini label
        label = f"{cls_name.replace('_Packet', '')} {sc:.2f}"
        (tw, th), _ = cv2.getTextSize(label, cv2.FONT_HERSHEY_SIMPLEX, 0.45, 1)
        cv2.rectangle(cv_frame, (x1, max(0, y1 - th - 6)), (x1 + tw + 4, y1), color, -1)
        cv2.putText(cv_frame, label, (x1 + 2, max(th + 2, y1 - 4)), cv2.FONT_HERSHEY_SIMPLEX, 0.45, (255, 255, 255), 1, cv2.LINE_AA)

    counts, dominant_sku, verified_count, expected, _is_comp, note = evaluate_crate_detections(
        boxes, scores, classes, w, h
    )

    if verified_count == expected:
        verdict = f"PASSED ({verified_count}/{expected})"
        banner_bg = (20, 160, 20)  # Green
    elif verified_count < expected:
        verdict = f"UNDERFILLED ({verified_count}/{expected})"
        banner_bg = (20, 20, 200)  # Red
    else:
        verdict = f"OVERFILLED ({verified_count}/{expected})"
        banner_bg = (0, 140, 255)  # Orange

    # Header Banner
    cv2.rectangle(cv_frame, (0, 0), (w, 55), banner_bg, -1)
    status_text = f"CRATE VERDICT: {verdict} | SKU: {dominant_sku} | {note}"
    cv2.putText(cv_frame, status_text, (15, 26), cv2.FONT_HERSHEY_SIMPLEX, 0.65, (255, 255, 255), 2, cv2.LINE_AA)

    # Sub-text with breakdown and FPS/latency
    breakdown_text = "  |  ".join(f"{k}: {v}" for k, v in counts.items()) or "No packets detected"
    cv2.putText(cv_frame, f"Breakdown: {breakdown_text}", (15, 47), cv2.FONT_HERSHEY_SIMPLEX, 0.50, (240, 240, 240), 1, cv2.LINE_AA)

    # Top-right FPS / latency badge
    if fps > 0:
        perf_badge = f"{fps:.1f} FPS | {latency_ms:.0f}ms"
        (bw, _bh), _ = cv2.getTextSize(perf_badge, cv2.FONT_HERSHEY_SIMPLEX, 0.55, 1)
        cv2.putText(cv_frame, perf_badge, (w - bw - 15, 26), cv2.FONT_HERSHEY_SIMPLEX, 0.55, (255, 255, 255), 1, cv2.LINE_AA)

    # Bottom helper bar
    cv2.rectangle(cv_frame, (0, h - 25), (w, h), (30, 30, 30), -1)
    help_text = f"[q] Quit  [s] Snapshot  [c] Switch Cam  [+/-] Conf: {current_conf:.2f}"
    cv2.putText(cv_frame, help_text, (10, h - 7), cv2.FONT_HERSHEY_SIMPLEX, 0.45, (200, 200, 200), 1, cv2.LINE_AA)

    return cv_frame, counts, verdict


def format_camera_source_for_display(source: str | int) -> str:
    """Mask embedded credentials, queries, and fragments before printing stream sources."""
    src_str = str(source).strip()
    if "://" not in src_str:
        return src_str
    try:
        from cctv_stream import mask_rtsp_url
    except ImportError:
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        from cctv_stream import mask_rtsp_url
    return mask_rtsp_url(src_str)


def _is_stream_source(source: str) -> bool:
    s = source.strip().lower()
    return (
        s.isdigit()
        or s in ("cctv", "rtsp", "network", "hipc")
        or s.startswith(("rtsp://", "rtsps://", "http://", "https://"))
    )


def open_camera(source: str | int):
    """Open camera source with GStreamer RTSP optimization for CCTV or standard VideoCapture."""
    str_src = str(source).strip()
    if str_src.lower() in ("cctv", "rtsp", "network", "hipc") or str_src.lower().startswith(("rtsp://", "rtsps://")):
        try:
            from cctv_stream import GstRTSPReader, DEFAULT_CCTV_RTSP
        except ImportError:
            sys.path.insert(0, str(Path(__file__).resolve().parent))
            from cctv_stream import GstRTSPReader, DEFAULT_CCTV_RTSP
        rtsp_url = DEFAULT_CCTV_RTSP if str_src.lower() in ("cctv", "rtsp", "network", "hipc") else str_src
        print("[CCTV] Connecting to Hi-Focus RTSP stream")
        return GstRTSPReader(rtsp_url)

    if isinstance(source, int) or (isinstance(source, str) and source.isdigit()):
        cam_id = int(source)
        if sys.platform == "win32":
            cap = cv2.VideoCapture(cam_id, cv2.CAP_DSHOW)
            if cap.isOpened():
                return cap
        return cv2.VideoCapture(cam_id)
    return cv2.VideoCapture(str(source))


def _save_evidence(folder, stem, suffix, image):
    fd, name = tempfile.mkstemp(dir=folder, prefix=stem + "_", suffix=suffix)
    os.close(fd)
    path = Path(name)
    try:
        if not cv2.imwrite(str(path), image):
            raise OSError("Image encoder failed")
    except Exception:
        path.unlink(missing_ok=True)
        raise
    return path


def _verified_total(counts):
    sku = min(counts, key=lambda k: (-counts[k], k), default="Unknown")
    return resolve_crate_capacity(sku, sum(counts.values()))[0]


def preview_available() -> bool:
    if sys.platform.startswith("linux") and not (os.getenv("DISPLAY") or os.getenv("WAYLAND_DISPLAY")):
        return False
    for line in cv2.getBuildInformation().splitlines():
        if line.strip().startswith("GUI:"):
            return line.partition(":")[2].strip().upper() not in {"", "NONE", "NO"}
    return False


def run_inspection(args: argparse.Namespace) -> int:
    detector = AavinPacketDetector(args.model, confidence_thresh=args.conf)
    out_dir = Path(args.output_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    # Initialize CSV log with guaranteed resource cleanup on every exit path
    csv_log_path = out_dir / "crate_audit_log.csv"
    write_header = not csv_log_path.exists() or not csv_log_path.stat().st_size
    source = str(args.source)
    safe_source = format_camera_source_for_display(source)

    with open(csv_log_path, mode="a", newline="", encoding="utf-8") as csv_file:
        csv_writer = csv.writer(csv_file)
        if write_header:
            csv_writer.writerow(["Timestamp", "Source", "Verdict", "Total_Packets", "Breakdown"])

        # Camera / RTSP mode
        if _is_stream_source(source):
            cam_id = int(source) if source.isdigit() else source
            cap = open_camera(cam_id)
            gui_opened = False
            try:
                if not cap.isOpened():
                    print(f"Error: Could not open video/camera source: {safe_source}")
                    return 1

                if not preview_available():
                    print("Live preview requires desktop OpenCV and a display. Use file inputs for headless inspection.")
                    return 1
                print("\n[LIVE WEBCAM MODE ACTIVE]")
                print("  Controls:")
                print("    'q' : Quit")
                print("    's' : Save snapshot to inspection_results/")
                print("    'c' : Switch camera (toggles between Camera 0 and 1)")
                print("    '+' or ']' : Increase confidence (+0.05)")
                print("    '-' or '[' : Decrease confidence (-0.05)")
                print("=" * 60)

                prev_time = time.perf_counter()
                fps = 0.0

                misses = 0
                while True:
                    ret, frame = cap.read()
                    if not ret:
                        misses += 1
                        if gui_opened and cv2.waitKey(1) & 0xFF in (ord("q"), 27):
                            break
                        if misses >= 30:
                            print("Camera unavailable after 30 consecutive failed reads.")
                            return 1
                        time.sleep(0.1)
                        continue
                    misses = 0
                    t0 = time.perf_counter()
                    frame_rgb = cv2.cvtColor(frame, cv2.COLOR_BGR2RGB)
                    boxes, scores, classes = detector.infer(frame_rgb)
                    latency_ms = (time.perf_counter() - t0) * 1000.0

                    curr_time = time.perf_counter()
                    fps = 0.9 * fps + 0.1 * (1.0 / max(curr_time - prev_time, 1e-5)) if fps > 0 else (1.0 / max(curr_time - prev_time, 1e-5))
                    prev_time = curr_time

                    annotated, counts, verdict = annotate_frame(
                        frame,
                        boxes,
                        scores,
                        classes,
                        fps=fps,
                        latency_ms=latency_ms,
                        current_conf=detector.conf_thresh,
                    )

                    cv2.imshow("Aavin Packet Conveyor Inspector (Live)", annotated)
                    gui_opened = True
                    key = cv2.waitKey(1) & 0xFF

                    if key == ord("q") or key == 27:  # 'q' or Esc
                        break
                    elif key == ord("s"):
                        ts = datetime.now().strftime("%Y%m%d_%H%M%S")
                        save_path = _save_evidence(out_dir, f"live_crate_snap_{ts}", ".jpg", annotated)
                        total = _verified_total(counts)
                        csv_writer.writerow([ts, save_path.name, verdict, total, str(counts)])
                        csv_file.flush()
                        print(f"[SNAPSHOT] Saved -> {save_path.name} | Verdict: {verdict} | Total: {total}")
                    elif key == ord("c") and isinstance(cam_id, int):
                        # Switch camera between 0 and 1
                        new_id = 1 if cam_id == 0 else 0
                        print(f"Switching from Camera {cam_id} to Camera {new_id}...")
                        cap.release()
                        new_cap = open_camera(new_id)
                        if new_cap.isOpened():
                            cam_id = new_id
                            cap = new_cap
                            print(f"Switched successfully to Camera {cam_id}.")
                        else:
                            new_cap.release()
                            print(f"Camera {new_id} not available, keeping Camera {cam_id}.")
                            cap = open_camera(cam_id)
                    elif key in (ord("+"), ord("="), ord("]")):
                        detector.conf_thresh = min(0.95, round(detector.conf_thresh + 0.05, 2))
                        print(f"Confidence threshold increased to: {detector.conf_thresh:.2f}")
                    elif key in (ord("-"), ord("_"), ord("[")):
                        detector.conf_thresh = max(0.10, round(detector.conf_thresh - 0.05, 2))
                        print(f"Confidence threshold decreased to: {detector.conf_thresh:.2f}")
            finally:
                try:
                    cap.release()
                finally:
                    if gui_opened:
                        cv2.destroyAllWindows()

        # Image file or Folder mode
        else:
            src_path = Path(source)
            if src_path.is_file():
                img_list = [src_path]
            elif src_path.is_dir():
                img_list = sorted([p for p in src_path.iterdir() if p.suffix.lower() in {".jpg", ".jpeg", ".png", ".bmp"}])
            else:
                print(f"Error: Source not found: {safe_source}")
                return 1

            if not img_list:
                return 1
            print(f"\nProcessing {len(img_list)} images from {src_path}...")
            for idx, img_p in enumerate(img_list, start=1):
                t0 = time.perf_counter()
                with Image.open(img_p) as pil_img:
                    boxes, scores, classes = detector.infer(pil_img)

                cv_frame = cv2.imread(str(img_p))
                if cv_frame is None:
                    return 1

                annotated, counts, verdict = annotate_frame(cv_frame, boxes, scores, classes, image_name=img_p.name)
                t_ms = (time.perf_counter() - t0) * 1000.0

                out_file = _save_evidence(out_dir, f"inspected_{img_p.stem}", img_p.suffix, annotated)
                ts = datetime.now().strftime("%Y-%m-%d %H:%M:%S")
                total = _verified_total(counts)
                breakdown_str = ", ".join(f"{k}: {v}" for k, v in counts.items()) or "None"
                csv_writer.writerow([ts, out_file.name, verdict, total, breakdown_str])
                csv_file.flush()

                status_symbol = "[OK]" if "PASSED" in verdict else "[WARN]"
                print(f"[{idx}/{len(img_list)}] {status_symbol} {img_p.name}: {total} packets ({breakdown_str}) -> {verdict} ({t_ms:.1f}ms)")

    print(f"\nInspection results and audit log saved to: {out_dir}")
    return 0


def main() -> None:
    root_dir = Path(__file__).resolve().parent.parent
    default_model = Path(__file__).parent / "rfdetr-nano-544.onnx"
    for cand in [
        root_dir / "AAVIN_TRAINED_MODEL_CORE" / "model" / "checkpoint_best_total.pth",
        root_dir / "AAVIN_TRAINED_MODEL_CORE" / "model" / "rfdetr-nano-544.onnx",
        Path(__file__).parent / "rfdetr-nano-544.onnx",
    ]:
        if cand.exists():
            default_model = cand
            break

    parser = argparse.ArgumentParser(description="Aavin Milk Packet Crate Inspector (Standalone).")
    parser.add_argument("--model", type=Path, default=default_model, help="Path to rfdetr checkpoint (.pth) or onnx model.")
    parser.add_argument("--source", type=str, default="cctv", help="Path to image, directory, webcam index (0), 'cctv', or RTSP url.")
    parser.add_argument("--output-dir", type=Path, default=Path("inspection_results"), help="Directory for output images and CSV log.")
    parser.add_argument("--conf", type=float, default=0.40, help="Confidence threshold (default: 0.40).")
    args = parser.parse_args()
    raise SystemExit(run_inspection(args))


if __name__ == "__main__":
    main()
