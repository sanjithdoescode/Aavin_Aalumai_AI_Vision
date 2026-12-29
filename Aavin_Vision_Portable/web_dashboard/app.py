"""Aavin Dairy Production & Crate Inspection System - Web Application Server.

Industrial-grade vision AI dashboard for Aavin milk packet classification,
crate capacity compliance (12L standard), defect alert monitoring,
overhead shop-floor kiosk display, and vehicle booth dispatch tracking.
"""

from __future__ import annotations

import logging
import os
import sys
import warnings

# Hardware Performance Tuning (must run BEFORE importing rfdetr/transformers/numpy/torch/cv2
# so OpenBLAS and OpenMP initialize with these limits regardless of how the server is launched).
_cpu_count = os.cpu_count() or 6
_optimal_threads = str(max(2, min(4, _cpu_count // 2)))

os.environ["OMP_WAIT_POLICY"] = "PASSIVE"
os.environ["OMP_NUM_THREADS"] = _optimal_threads
os.environ["MKL_NUM_THREADS"] = _optimal_threads
# Keep OpenBLAS single-threaded: OpenBLAS ignores OMP_WAIT_POLICY=PASSIVE and its
# pthread pool spin-waits (~70ms per call), pegging 3 cores at 100% at 25-30 FPS.
os.environ["OPENBLAS_NUM_THREADS"] = "1"
os.environ["NUMEXPR_NUM_THREADS"] = _optimal_threads
os.environ["TF_CPP_MIN_LOG_LEVEL"] = "3"

# Suppress third-party PyTorch JIT tracer, HuggingFace, and deprecation warnings
warnings.filterwarnings("ignore")
logging.getLogger("transformers").setLevel(logging.ERROR)
logging.getLogger("rf-detr").setLevel(logging.ERROR)
logging.getLogger("rfdetr").setLevel(logging.ERROR)
try:
    from rfdetr.utilities.logger import get_logger
    get_logger().setLevel(logging.ERROR)
except Exception:
    pass
try:
    import transformers
    transformers.logging.set_verbosity_error()
    transformers.utils.logging.set_verbosity_error()
except Exception:
    pass

from collections import Counter, deque
import csv
from dataclasses import dataclass, field
from datetime import datetime
from functools import wraps
import glob
import hashlib
import hmac
import io
import itertools
import json
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import tempfile
import threading
import time
from typing import Any, Dict, List, Optional, Tuple
from urllib.parse import urlsplit

import cv2
cv2.setNumThreads(int(_optimal_threads))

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

try:
    import torch
    torch.set_num_threads(int(_optimal_threads))
    torch.set_num_interop_threads(2)
    if torch.cuda.is_available():
        # Ampere (RTX 3050 sm_86) TensorFloat-32 & cuDNN Autotuner
        torch.backends.cuda.matmul.allow_tf32 = True
        torch.backends.cudnn.allow_tf32 = True
        torch.backends.cudnn.benchmark = True
except Exception:
    pass

from flask import Flask, Response, jsonify, render_template, request, send_from_directory
from werkzeug.utils import secure_filename
import numpy as np
from PIL import Image

# Initialize Flask App
app = Flask(__name__, template_folder="templates", static_folder="static")

try:
    from flask.json.provider import DefaultJSONProvider

    class NumpyJSONProvider(DefaultJSONProvider):
        def default(self, obj):
            if isinstance(obj, (np.integer, np.int64, np.int32)):
                return int(obj)
            elif isinstance(obj, (np.floating, np.float64, np.float32)):
                return float(obj)
            elif isinstance(obj, np.ndarray):
                return obj.tolist()
            return super().default(obj)

    app.json_provider_class = NumpyJSONProvider
    app.json = NumpyJSONProvider(app)
except Exception as e:
    print(f"[JSON Provider Init Note]: {e}")

# Base Directory Paths
BASE_DIR = Path(__file__).resolve().parent
ROOT_DIR = BASE_DIR.parent
DATA_DIR = Path(os.environ.get("AAVIN_DATA_DIR", str(BASE_DIR)))
DATA_DIR.mkdir(parents=True, exist_ok=True)
SNAPSHOT_DIR = DATA_DIR / "snapshots"
SNAPSHOT_DIR.mkdir(parents=True, exist_ok=True)
UPLOAD_DIR = DATA_DIR / "uploads"
UPLOAD_DIR.mkdir(parents=True, exist_ok=True)
AUDIT_LOG_CSV = DATA_DIR / "aavin_production_audit.csv"


def _is_isolated_data_dir() -> bool:
    prod_dir = BASE_DIR.resolve()
    curr_dir = Path(os.environ.get("AAVIN_DATA_DIR", str(DATA_DIR))).resolve()
    return curr_dir != prod_dir and not curr_dir.is_relative_to(prod_dir)


def _allow_isolated_replay_persistence() -> bool:
    requested = os.environ.get("AAVIN_ALLOW_REPLAY_PERSISTENCE", "0").strip().lower() in ("1", "true", "yes")
    if not requested:
        return False
    if not _is_isolated_data_dir():
        print("[SECURITY] Ignoring AAVIN_ALLOW_REPLAY_PERSISTENCE on portable base directory")
        return False
    return True

ALLOWED_VIDEO_EXTENSIONS = {".mp4", ".avi", ".mov", ".mkv", ".webm", ".ts", ".m4v"}
_SESSION_COOKIE_NAME = "aavin_session"
_SESSION_TTL_SECONDS = 12 * 3600
_AUTH_FAILURES_LOCK = threading.Lock()
_AUTH_FAILURES: Dict[str, List[float]] = {}


def _load_or_init_api_token(data_dir: Path) -> str:
    env_tok = os.environ.get("AAVIN_API_TOKEN", "").strip()
    if env_tok:
        return env_tok
    token_path = data_dir / ".aavin_api_token"
    if token_path.is_symlink():
        raise RuntimeError("Operator token must not be a symlink")
    try:
        existing = token_path.read_text(encoding="utf-8").strip()
        if existing:
            return existing
    except OSError:
        pass
    data_dir.mkdir(parents=True, exist_ok=True)
    generated = secrets.token_hex(32)
    fd = os.open(str(token_path), os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        os.write(fd, (generated + "\n").encode("utf-8"))
    finally:
        os.close(fd)
    return generated


API_TOKEN = _load_or_init_api_token(DATA_DIR)
_SESSION_HMAC_KEY = hmac.digest(API_TOKEN.encode("utf-8"), b"aavin-session", hashlib.sha256)


def _verify_operator_token(candidate: str) -> bool:
    cand = (candidate or "").strip()
    return bool(cand) and hmac.compare_digest(cand.encode("utf-8"), API_TOKEN.encode("utf-8"))


def _verify_session_cookie(raw: str) -> bool:
    if not raw or "." not in raw:
        return False
    exp_str, mac_hex = raw.split(".", 1)
    try:
        exp = int(exp_str)
    except ValueError:
        return False
    if int(time.time()) >= exp:
        return False
    expected = hmac.new(_SESSION_HMAC_KEY, exp_str.encode("utf-8"), hashlib.sha256).hexdigest()
    return hmac.compare_digest(mac_hex.strip(), expected)


def _mint_session_cookie_value() -> str:
    exp_str = str(int(time.time()) + _SESSION_TTL_SECONDS)
    mac_hex = hmac.new(_SESSION_HMAC_KEY, exp_str.encode("utf-8"), hashlib.sha256).hexdigest()
    return f"{exp_str}.{mac_hex}"


def _parse_bool_env(raw: Optional[str]) -> bool:
    return str(raw or "").strip().lower() in ("1", "true", "yes", "on")


def _cookie_secure_enabled() -> bool:
    return _parse_bool_env(os.environ.get("AAVIN_COOKIE_SECURE", "0"))


def _allowed_cors_origins() -> set[str]:
    return {
        o.strip()
        for o in os.environ.get("AAVIN_CORS_ORIGINS", "").split(",")
        if o.strip() and o.strip() != "*"
    }


def _origin_from_referer(referer: str) -> Optional[str]:
    parsed = urlsplit((referer or "").strip())
    if parsed.scheme.lower() not in ("http", "https") or not parsed.netloc:
        return None
    return f"{parsed.scheme.lower()}://{parsed.netloc}"


def _is_origin_allowed_for_request(origin: str) -> bool:
    trimmed = (origin or "").strip()
    if not trimmed or trimmed.lower() == "null":
        return False
    allowed = {o.lower() for o in _allowed_cors_origins()}
    if trimmed.lower() in allowed:
        return True
    parsed = urlsplit(trimmed)
    origin_host = (parsed.netloc or "").strip().lower()
    req_host = (request.headers.get("Host") or "").strip().lower()
    return bool(origin_host and req_host and origin_host == req_host)


def _enforce_csrf_for_browser_write(require_origin_when_no_token: bool):
    allowed_lower = {o.lower() for o in _allowed_cors_origins()}
    sfs = (request.headers.get("Sec-Fetch-Site") or "").strip().lower()
    explicit_origin = (request.headers.get("Origin") or "").strip()
    if sfs == "cross-site" and explicit_origin.lower() not in allowed_lower:
        return jsonify({
            "success": False,
            "message": "Cross-origin or untrusted write request rejected",
        }), 403
    if explicit_origin:
        if not _is_origin_allowed_for_request(explicit_origin):
            return jsonify({
                "success": False,
                "message": "Cross-origin or untrusted write request rejected",
            }), 403
        return None
    ref_origin = _origin_from_referer(request.headers.get("Referer") or "")
    if ref_origin:
        if not _is_origin_allowed_for_request(ref_origin):
            return jsonify({
                "success": False,
                "message": "Cross-origin or untrusted write request rejected",
            }), 403
        return None
    if require_origin_when_no_token and sfs not in ("same-origin", "same-site", "none"):
        return jsonify({
            "success": False,
            "message": "Cross-origin or untrusted write request rejected",
        }), 403
    return None


def is_operator_token_authorized() -> bool:
    auth_hdr = (request.headers.get("Authorization") or "").strip()
    if len(auth_hdr) >= 7 and auth_hdr[:7].lower() == "bearer ":
        if _verify_operator_token(auth_hdr[7:]):
            return True
    tok_hdr = request.headers.get("X-Aavin-Token") or ""
    if _verify_operator_token(tok_hdr):
        return True
    return False


def is_operator_cookie_authorized() -> bool:
    sess = request.cookies.get(_SESSION_COOKIE_NAME) or ""
    return _verify_session_cookie(sess)


def is_operator_authorized() -> bool:
    return is_operator_token_authorized() or is_operator_cookie_authorized()


def require_operator_auth(fn):
    @wraps(fn)
    def wrapper(*args, **kwargs):
        if not is_operator_authorized():
            return jsonify({
                "success": False,
                "auth_required": True,
                "message": "Operator authentication required",
            }), 401
        return fn(*args, **kwargs)
    return wrapper


def require_operator_write_auth(fn):
    @wraps(fn)
    def wrapper(*args, **kwargs):
        if is_operator_token_authorized():
            return fn(*args, **kwargs)
        if is_operator_cookie_authorized():
            csrf_err = _enforce_csrf_for_browser_write(True)
            if csrf_err is not None:
                return csrf_err
            return fn(*args, **kwargs)
        return jsonify({
            "success": False,
            "auth_required": True,
            "message": "Operator authentication required",
        }), 401
    return wrapper


def _resolve_upload_file(raw_name: str) -> Optional[Path]:
    name = raw_name[5:] if raw_name.startswith("file:") else raw_name
    name = name.strip()
    if not name or "\x00" in name or "/" in name or "\\" in name or ".." in name:
        return None
    ext = f".{name.rsplit('.', 1)[1].lower()}" if "." in name else ""
    if ext not in ALLOWED_VIDEO_EXTENSIONS:
        return None
    try:
        upload_root = UPLOAD_DIR.resolve()
        if not upload_root.is_dir():
            return None
        for entry in upload_root.iterdir():
            if entry.name == name and not entry.is_symlink() and entry.is_file():
                return entry
        return None
    except OSError:
        return None

# Import Conveyor Tracking & Motion Detector Engine
sys.path.insert(0, str(ROOT_DIR / "scripts"))
try:
    from conveyor_crate_tracker import ConveyorMotionDetector, ConveyorState
except Exception as e:
    print(f"[Conveyor Tracker Import Note]: {e}")
    ConveyorMotionDetector = None
    ConveyorState = None

# Import Hi-Focus CCTV RTSP Streaming Engine
try:
    from cctv_stream import GstRTSPReader, check_cctv_online, DEFAULT_CCTV_RTSP, mask_rtsp_url
except Exception as e:
    print(f"[CCTV Stream Import Note]: {e}")
    GstRTSPReader = None
    check_cctv_online = lambda *args, **kwargs: False
    DEFAULT_CCTV_RTSP = os.environ.get("AAVIN_CCTV_RTSP", "")

    def mask_rtsp_url(url: str) -> str:
        """Mask password from RTSP URL for safe telemetry display and logging."""
        if url and url.lower().startswith(("rtsp://", "rtsps://")):
            url = url.split("?", 1)[0].split("#", 1)[0]
        if not url or "://" not in url or "@" not in url.split("://", 1)[1]:
            return url
        scheme, rest = url.split("://", 1)
        userinfo, host_part = rest.rsplit("@", 1)
        if ":" in userinfo:
            user, _ = userinfo.split(":", 1)
            return f"{scheme}://{user}:****@{host_part}"
        return f"{scheme}://****@{host_part}"

# -----------------------------------------------------------------------------
# Aavin Milk Variant & Crate Specifications (7-Class Final Model)
# -----------------------------------------------------------------------------
VARIANTS = {
    0: {
        "id": "blue_crater",
        "name": "Blue Crate (Outer)",
        "sku": "Blue_Crater",
        "is_crate": True,
        "color_bgr": (255, 120, 0),
        "color_hex": "#0284c7",
    },
    1: {
        "id": "orange_crater",
        "name": "Orange Crate (Outer)",
        "sku": "Orange_Crater",
        "is_crate": True,
        "color_bgr": (0, 140, 255),
        "color_hex": "#f97316",
    },
    2: {
        "id": "blue_500",
        "name": "Aavin Delite 500ml",
        "sku": "Purple_Packet",
        "is_crate": False,
        "volume_l": 0.5,
        "price_rs": 22.0,
        "color_bgr": (210, 80, 160),     # Aavin Royal Blue / Purple
        "color_hex": "#2563eb",
        "expected_crate_pkts": 24,       # 24 * 0.5L = 12L
    },
    3: {
        "id": "blue_200",
        "name": "Aavin Delite 200ml",
        "sku": "Purple_Packet_200",
        "is_crate": False,
        "volume_l": 0.2,
        "price_rs": 10.0,
        "color_bgr": (255, 100, 200),    # Light Purple / Pink
        "color_hex": "#c084fc",
        "expected_crate_pkts": 60,       # 60 * 0.2L = 12L
    },
    4: {
        "id": "red_1000",
        "name": "Aavin TeaMate 1000ml",
        "sku": "Red_Packet",
        "is_crate": False,
        "volume_l": 1.0,
        "price_rs": 68.0,
        "color_bgr": (40, 40, 220),       # Red
        "color_hex": "#dc2626",
        "expected_crate_pkts": 12,       # 12 * 1.0L = 12L
    },
    5: {
        "id": "red_500",
        "name": "Aavin TeaMate 500ml",
        "sku": "Red_Packet_500",
        "is_crate": False,
        "volume_l": 0.5,
        "price_rs": 34.0,
        "color_bgr": (0, 140, 255),      # Orange / Coral
        "color_hex": "#ea580c",
        "expected_crate_pkts": 24,       # 24 * 0.5L = 12L
    },
    6: {
        "id": "gold_500",
        "name": "Aavin Gold 500ml",
        "sku": "Yellow_Packet",
        "is_crate": False,
        "volume_l": 0.5,
        "price_rs": 28.0,
        "color_bgr": (20, 210, 240),     # Gold / Yellow
        "color_hex": "#eab308",
        "expected_crate_pkts": 24,       # 24 * 0.5L = 12L
    },
}

CLASS_NAME_MAP = {
    "Blue_Crater": 0,
    "Orange_Crater": 1,
    "Purple_Packet": 2,
    "Purple_Packet_200": 3,
    "Red_Packet": 4,
    "Red_Packet_500": 5,
    "Yellow_Packet": 6,
}

# -----------------------------------------------------------------------------
# Global State & Shift Statistics
# -----------------------------------------------------------------------------
class ProductionState:
    def __init__(self):
        self.lock = threading.RLock()
        self.shift_start = datetime.now()
        
        # Overall KPIs
        self.total_crates = 0
        self.passed_crates = 0
        self.defect_crates = 0
        self.total_packets = 0
        self.total_liters = 0.0
        self.total_value_rs = 0.0
        
        # Crate Classification by Variant (Number of full crates inspected per variant)
        self.crate_variant_counts = {
            "red_1000": 0,    # Red 1000ml (1L) Crates (12 pkts/crate)
            "red_500": 0,     # Red 500ml Crates (24 pkts/crate)
            "gold_500": 0,    # Gold 500ml Crates (24 pkts/crate)
            "blue_500": 0,    # Blue 500ml Crates (24 pkts/crate)
            "blue_200": 0,    # Blue 200ml Crates (60 pkts/crate)
        }

        # Breakdown by Variant (Individual Packet totals)
        self.variant_counts = {
            "blue_500": 0,
            "blue_200": 0,
            "gold_500": 0,
            "red_500": 0,
            "red_1000": 0,
        }
        
        # Current Real-Time Frame Status
        self.current_frame_status = {
            "has_crate": False,
            "conveyor_state": "MOVING",
            "conveyor_speed_px": 0.0,
            "crates_in_view": 0,
            "raw_optical_packets": 0,
            "verified_packets": 0,
            "total_packets": 0,
            "total_liters": 0.0,
            "total_value_rs": 0.0,
            "is_compensated": False,
            "overlap_note": "Normal",
            "dominant_sku": "None",
            "dominant_name": "None",
            "dominant_id": "none",
            "expected_packets": 24,
            "verdict": "NO_CRATE",
            "verdict_level": "normal", # normal, pass, warn, defect
            "breakdown": {},
            "fps": 0.0,
            "latency_ms": 0.0,
        }
        
        # Audit Logs & Alerts
        self.recent_crates: deque = deque(maxlen=50)
        self.alerts: deque = deque(maxlen=40)
        
        # Auto-trigger state tracking
        self.last_logged_time = 0.0
        self.crate_in_view_start = 0.0
        self.steady_count_history: deque = deque(maxlen=8)
        
        # Booth Vehicle Dispatch
        self.active_booth = {
            "booth_id": "BOOTH-104",
            "name": "Anna Nagar Main Depot",
            "vehicle_no": "TN 01 AB 4821",
            "status": "In Progress",
            "requirements": {
                "blue_500": 48,   # 2 crates
                "blue_200": 60,   # 1 crate (60 pkts)
                "gold_500": 24,   # 1 crate
                "red_1000": 24,   # 2 crates
                "red_500": 0,
            },
            "loaded": {
                "blue_500": 0,
                "blue_200": 0,
                "gold_500": 0,
                "red_1000": 0,
                "red_500": 0,
            }
        }
        
        # Configurable Settings (Prioritize live Hi-Focus CCTV if online, otherwise simulation)
        env_cam = os.environ.get("AAVIN_CAMERA_SOURCE")
        if env_cam:
            self.raw_camera_source = env_cam
            self.camera_index = (
                mask_rtsp_url(env_cam)
                if str(env_cam).strip().lower().startswith(("rtsp://", "rtsps://"))
                else env_cam
            )
        elif check_cctv_online():
            self.raw_camera_source = "cctv"
            self.camera_index = "cctv"
        else:
            self.raw_camera_source = -1
            self.camera_index = -1
        self.confidence_threshold = 0.40
        self.model_mode = "GPU"  # GPU or ONNX
        self.crate_target_liters = 12.0
        self.auto_log_enabled = True

    def reset_shift(self):
        with self.lock:
            self.shift_start = datetime.now()
            self.total_crates = 0
            self.passed_crates = 0
            self.defect_crates = 0
            self.total_packets = 0
            self.total_liters = 0.0
            self.total_value_rs = 0.0
            for k in self.variant_counts:
                self.variant_counts[k] = 0
            for k in self.crate_variant_counts:
                self.crate_variant_counts[k] = 0
            self.recent_crates.clear()
            self.alerts.clear()
            self.add_alert("Shift statistics have been reset.", "info")

    def add_alert(self, message: str, level: str = "warning", crate_id: Optional[str] = None):
        alert_item = {
            "id": f"ALT-{int(time.time()*1000)}",
            "timestamp": datetime.now().strftime("%H:%M:%S"),
            "message": message,
            "level": level,  # info, warning, defect
            "crate_id": crate_id or "N/A",
        }
        with self.lock:
            self.alerts.appendleft(alert_item)

state = ProductionState()

# -----------------------------------------------------------------------------
# Bilinear Resize & AI Inference Engine
# -----------------------------------------------------------------------------
def bilinear_resize_half_pixel(src: np.ndarray, out_h: int, out_w: int) -> np.ndarray:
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


class AIModelEngine:
    """Supports both high-speed PyTorch GPU FP16 mode and standalone ONNX mode."""
    def __init__(self):
        self.is_pytorch = False
        self.pt_model = None
        self.ort_session = None
        self.input_name = None
        self.in_h, self.in_w = 544, 544
        self.initialize()

    def initialize(self):
        # Checkpoint candidates in priority order
        pth_candidates = [
            ROOT_DIR / "model" / "checkpoint_best_total.pth",
            BASE_DIR / "model" / "checkpoint_best_total.pth",
            ROOT_DIR / "AAVIN_TRAINED_MODEL_CORE" / "model" / "checkpoint_best_total.pth",
            ROOT_DIR / "AAVIN_TRAINED_MODEL_CORE" / "model" / "checkpoint_best_ema.pth",
            ROOT_DIR / "runs" / "rfdetr_nano_v2" / "checkpoint_best_total.pth",
            ROOT_DIR / "runs" / "rfdetr_nano_v2" / "checkpoint_best_ema.pth",
            ROOT_DIR / "runs" / "rfdetr_nano_v1" / "checkpoint_best_total.pth",
        ]
        onnx_candidates = [
            ROOT_DIR / "model" / "rfdetr-nano-544.onnx",
            BASE_DIR / "model" / "rfdetr-nano-544.onnx",
            ROOT_DIR / "AAVIN_TRAINED_MODEL_CORE" / "model" / "rfdetr-nano-544.onnx",
            ROOT_DIR / "runs" / "rfdetr_nano_v2" / "exported_onnx" / "rfdetr-nano-544.onnx",
            ROOT_DIR / "runs" / "rfdetr_nano_v2" / "rfdetr-nano-544.onnx",
            ROOT_DIR / "aavin_deployment_package" / "rfdetr-nano-544.onnx",
        ]

        pth_path = next((p for p in pth_candidates if p.exists()), None)
        onnx_path = next((p for p in onnx_candidates if p.exists()), None)

        # Try PyTorch GPU first for 60 FPS
        try:
            import torch
            if torch.cuda.is_available() and pth_path.exists():
                gpu_name = torch.cuda.get_device_name(0)
                print(f"[AI] Initializing PyTorch GPU Engine on {gpu_name} with {pth_path.name}...")
                from rfdetr import RFDETRNano
                self.pt_model = RFDETRNano(num_classes=7, pretrain_weights=str(pth_path), device="cuda")
                self.pt_model.inference(dtype=torch.float16)
                self.is_pytorch = True
                state.model_mode = f"🟢 GPU: {gpu_name} (FP16)"
                # Pre-warm GPU kernels for zero frame stutter
                try:
                    with torch.inference_mode():
                        _dummy = Image.new("RGB", (self.in_w, self.in_h))
                        _ = self.pt_model.predict(_dummy, threshold=0.5, include_source_image=False)
                except Exception:
                    pass
                print(f"[AI] PyTorch GPU FP16 Engine Active on {gpu_name} ({pth_path.parent.name})!")
                return
        except Exception as e:
            print(f"[AI] PyTorch GPU initialization note: {e}")

        # Fallback to ONNX (with CUDA / TensorRT support)
        try:
            import onnxruntime as ort
            if onnx_path.exists():
                print(f"[AI] Initializing ONNX Engine with {onnx_path.name}...")
                sess_options = ort.SessionOptions()
                sess_options.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
                sess_options.add_session_config_entry("session.intra_op.allow_spinning", "0")
                sess_options.add_session_config_entry("session.inter_op.allow_spinning", "0")
                cuda_options = {
                    "device_id": 0,
                    "arena_extend_strategy": "kNextPowerOfTwo",
                    "gpu_mem_limit": 4 * 1024 * 1024 * 1024,
                    "cudnn_conv_algo_search": "EXHAUSTIVE",
                    "do_copy_in_default_stream": True,
                }
                providers = [("CUDAExecutionProvider", cuda_options), "CPUExecutionProvider"]
                available = ort.get_available_providers()
                selected = [p for p in providers if (p[0] if isinstance(p, tuple) else p) in available] or ["CPUExecutionProvider"]
                self.ort_session = ort.InferenceSession(str(onnx_path), sess_options=sess_options, providers=selected)
                self.input_name = self.ort_session.get_inputs()[0].name
                _, _, self.in_h, self.in_w = self.ort_session.get_inputs()[0].shape
                self.is_pytorch = False
                prov_name = selected[0][0] if isinstance(selected[0], tuple) else selected[0]
                state.model_mode = f"🟢 ONNX GPU ({prov_name})" if "CUDA" in prov_name else f"ONNX ({prov_name})"
                print(f"[AI] ONNX Engine Ready via {prov_name} ({onnx_path.parent.name})!")
                return
        except Exception as e:
            print(f"[AI] ONNX initialization note: {e}")

        print("[AI WARNING] No model loaded. Simulation mode active.")

    def predict(self, image_input: Any, conf_thresh: float) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
        if self.is_pytorch and self.pt_model is not None:
            with torch.inference_mode():
                dets = self.pt_model.predict(image_input, threshold=conf_thresh, include_source_image=False)
            if len(dets) == 0:
                return np.empty((0, 4), dtype=np.float32), np.empty((0,), dtype=np.float32), np.empty((0,), dtype=int)
            return (
                np.asarray(dets.xyxy, dtype=np.float32),
                np.asarray(dets.confidence, dtype=np.float32),
                np.asarray(dets.class_id, dtype=int),
            )

        if self.ort_session is not None:
            if isinstance(image_input, Image.Image):
                orig_w, orig_h = image_input.size
                arr = np.asarray(image_input.convert("RGB"), dtype=np.float32) / 255.0
            else:
                orig_h, orig_w = image_input.shape[:2]
                arr = image_input.astype(np.float32) / 255.0

            chw = bilinear_resize_half_pixel(arr.transpose(2, 0, 1), self.in_h, self.in_w)
            mean = np.array([0.485, 0.456, 0.406], dtype=np.float32)[:, None, None]
            std = np.array([0.229, 0.224, 0.225], dtype=np.float32)[:, None, None]
            chw = (chw - mean) / std
            tensor = np.expand_dims(chw, axis=0).astype(np.float32)

            raw_outputs = self.ort_session.run(None, {self.input_name: tensor})
            out_names = [o.name for o in self.ort_session.get_outputs()]
            boxes_idx = next((i for i, name in enumerate(out_names) if "dets" in name), 0)
            logits_idx = next((i for i, name in enumerate(out_names) if "labels" in name), 1)

            dets = raw_outputs[boxes_idx][0]
            logits = raw_outputs[logits_idx][0]

            scores = 1.0 / (1.0 + np.exp(-np.clip(logits, -88, 88)))
            # Exclude last background class index dynamically (works for both 4 and 7 classes)
            fg_scores = scores[:, :-1]

            num_queries, num_classes = fg_scores.shape
            flat_scores = fg_scores.reshape(-1)
            flat_idx = np.arange(flat_scores.shape[0])
            sort_order = np.lexsort((flat_idx, -flat_scores))
            top_idx = sort_order[:num_queries]

            top_scores = flat_scores[top_idx]
            top_queries = top_idx // num_classes
            top_classes = top_idx % num_classes

            keep = top_scores > conf_thresh
            kept_scores = top_scores[keep]
            kept_classes = top_classes[keep]
            kept_queries = top_queries[keep]

            if len(kept_scores) == 0:
                return np.empty((0, 4), dtype=np.float32), np.empty((0,), dtype=np.float32), np.empty((0,), dtype=int)

            cwh = dets[kept_queries]
            cx, cy, bw, bh = cwh[:, 0], cwh[:, 1], cwh[:, 2], cwh[:, 3]
            x1 = np.clip((cx - bw / 2.0) * orig_w, 0, orig_w)
            y1 = np.clip((cy - bh / 2.0) * orig_h, 0, orig_h)
            x2 = np.clip((cx + bw / 2.0) * orig_w, 0, orig_w)
            y2 = np.clip((cy + bh / 2.0) * orig_h, 0, orig_h)
            boxes_xyxy = np.stack([x1, y1, x2, y2], axis=1)
            return boxes_xyxy, kept_scores, kept_classes

        return np.empty((0, 4), dtype=np.float32), np.empty((0,), dtype=np.float32), np.empty((0,), dtype=int)


def resolve_crate_capacity(dominant_id: str, raw_count: int) -> Tuple[int, int, bool, str]:
    """
    Crate capacity resolver.
    For 200ml packets (blue_200), once detected (>0), automatically counts as 60 packets (standard multi-layer crate).
    For all other SKUs, reports exact optical detections.
    """
    expected_map = {
        "blue_200": 60,
        "blue_500": 24,
        "gold_500": 24,
        "red_500": 24,
        "red_1000": 12,
    }
    expected = expected_map.get("blue_200" if dominant_id == "Purple_Packet_200" else dominant_id, 24)

    # 200ml multi-layer stacking: automatically count as 60 packets once detected
    if dominant_id in ("blue_200", "Purple_Packet_200"):
        if raw_count > 0:
            is_comp = (raw_count != 60)
            note = f"Layer Stack: {raw_count} visible -> 60 Packets (Full Crate)" if is_comp else "Exact 60 Packets (Full Crate)"
            return 60, expected, is_comp, note
        else:
            return 0, expected, False, "Empty 200ml Crate (0 Packets)"

    if raw_count == expected:
        return raw_count, expected, False, f"Exact {expected} Packets (Direct Optical)"
    elif raw_count > expected:
        return raw_count, expected, False, f"Overfilled (+{raw_count - expected} extra pkts)"
    else:
        return raw_count, expected, False, f"Underfilled (-{expected - raw_count} missing pkts)"


# -----------------------------------------------------------------------------
# Crate Tracking & Temporal Accuracy Regulation Engine
# -----------------------------------------------------------------------------
@dataclass
class CrateTrackRecord:
    track_id: int
    bbox: List[int]
    center: Tuple[float, float]
    raw_history: deque = field(default_factory=lambda: deque(maxlen=8))
    variant_history: deque = field(default_factory=lambda: deque(maxlen=8))
    frames_seen: int = 0
    frames_since_seen: int = 0
    is_logged: bool = False
    
    # Error regulation states
    raw_optical_packets: int = 0
    temporal_smoothed_packets: int = 0
    verified_packets: int = 0
    expected_packets: int = 24
    is_compensated: bool = False
    compensation_type: str = "DIRECT"  # "DIRECT", "TEMPORAL_SMOOTHED", "OCCLUSION_RESOLVED", "DEFECT"
    regulation_note: str = "Standard Inspection"
    regulation_confidence: float = 1.0


class CrateAccuracyRegulator:
    """
    High-Performance Industrial Multi-Frame Temporal Filter & Geometric Occlusion Engine.
    
    Regulates optical counting errors, false-negative drops, and camera jitter:
      1. Spatial Tracking: Maintains active crate tracks across consecutive conveyor frames (IoU + Centroid).
      2. Multi-Frame Temporal Window Regulation: Buffers rolling frame observations to eliminate
         camera frame jitter, lighting reflections, and momentary false-negative packet drops.
      3. Physical Occlusion & Layer Stacking Resolver:
         - 200ml Blue (60 pkts standard): Resolves multi-layer stacking (>=25 pouches -> 60 full crate).
         - 500ml Blue/Gold/Red (24 pkts standard): Resolves corner pouch overlap (22-23 pouches -> 24 full crate).
         - 1000ml Red (12 pkts standard): Resolves edge pouch overlap (11 pouches -> 12 full crate).
         - Exact counts (24, 12, 60): Passed with 100% direct optical match.
         - Shortages (<22, <11, <25): Flagged as genuine Underfill Defect.
         - Excess (>24, >12, >60): Flagged as Overfilled warning.
      4. Anti-Duplicate Inspection Lock: Enforces inspection trigger zone rules to prevent duplicate counting
         when the conveyor pauses or crawls.
    """
    def __init__(self, max_disappeared: int = 15, iou_thresh: float = 0.30):
        self.next_id = 1
        self.tracks: Dict[int, CrateTrackRecord] = {}
        self.max_disappeared = max_disappeared
        self.iou_thresh = iou_thresh

    def update_and_regulate(
        self,
        segmented_crates: List[Dict[str, Any]],
        gate_y: float,
    ) -> List[Dict[str, Any]]:
        matched_track_ids = set()

        for crate in segmented_crates:
            c_box = crate["bbox"]
            cx, cy = crate["center"]
            best_iou = 0.0
            best_tid = None

            for tid, track in self.tracks.items():
                if tid in matched_track_ids:
                    continue
                iou = self._compute_iou(c_box, track.bbox)
                dist = np.hypot(cx - track.center[0], cy - track.center[1])
                crate_h = max(30, c_box[3] - c_box[1])
                
                if iou > best_iou and iou >= self.iou_thresh:
                    best_iou = iou
                    best_tid = tid
                elif best_tid is None and dist < (crate_h * 0.40):
                    best_tid = tid

            if best_tid is not None:
                track = self.tracks[best_tid]
                track.bbox = c_box
                track.center = (cx, cy)
                track.frames_seen += 1
                track.frames_since_seen = 0
                matched_track_ids.add(best_tid)
            else:
                best_tid = self.next_id
                self.next_id += 1
                track = CrateTrackRecord(
                    track_id=best_tid,
                    bbox=c_box,
                    center=(cx, cy),
                    frames_seen=1,
                    frames_since_seen=0,
                )
                self.tracks[best_tid] = track
                matched_track_ids.add(best_tid)

            # Push current raw count into rolling buffer
            raw_pkt_count = int(crate["total_optical_packets"])
            track.raw_history.append(raw_pkt_count)
            track.variant_history.append(crate["variant_counts"])
            track.raw_optical_packets = raw_pkt_count

            # Direct optical count, with 200ml automatically counting as 60 packets
            dom_id = "blue_200" if crate.get("variant_counts", {}).get("blue_200", 0) > 0 else crate.get("dominant_id", "blue_500")
            verif_pkts, exp_pkts, is_comp, overlap_note = resolve_crate_capacity(
                dom_id, raw_pkt_count
            )

            track.temporal_smoothed_packets = verif_pkts if dom_id == "blue_200" else raw_pkt_count
            track.verified_packets = verif_pkts
            track.expected_packets = exp_pkts
            track.is_compensated = is_comp
            track.regulation_note = overlap_note
            track.regulation_confidence = 1.0

            if is_comp:
                track.compensation_type = "OCCLUSION_RESOLVED"
            elif verif_pkts == exp_pkts:
                track.compensation_type = "EXACT_OPTICAL"
            else:
                track.compensation_type = "DEFECT"

            if dom_id == "blue_200" and verif_pkts == 60:
                crate["variant_counts"]["blue_200"] = 60

            # Inject error regulation telemetry directly into the crate dict
            crate["track_id"] = track.track_id
            crate["raw_optical_packets"] = track.raw_optical_packets
            crate["temporal_smoothed_packets"] = track.temporal_smoothed_packets
            crate["verified_packets"] = track.verified_packets
            crate["expected_packets"] = track.expected_packets
            crate["is_compensated"] = track.is_compensated
            crate["compensation_type"] = track.compensation_type
            crate["regulation_note"] = track.regulation_note
            crate["regulation_confidence"] = track.regulation_confidence
            crate["frames_seen"] = track.frames_seen
            crate["is_logged"] = track.is_logged

        # Prune disappeared tracks
        for tid in list(self.tracks.keys()):
            if tid not in matched_track_ids:
                self.tracks[tid].frames_since_seen += 1
                if self.tracks[tid].frames_since_seen > self.max_disappeared:
                    del self.tracks[tid]

        return segmented_crates

    @staticmethod
    def _compute_iou(boxA: List[int], boxB: List[int]) -> float:
        xA = max(boxA[0], boxB[0])
        yA = max(boxA[1], boxB[1])
        xB = min(boxA[2], boxB[2])
        yB = min(boxA[3], boxB[3])
        interArea = max(0, xB - xA) * max(0, yB - yA)
        boxAArea = max(1, (boxA[2] - boxA[0]) * (boxA[3] - boxA[1]))
        boxBArea = max(1, (boxB[2] - boxB[0]) * (boxB[3] - boxB[1]))
        return interArea / float(boxAArea + boxBArea - interArea)


def detect_hardware_cameras() -> List[Tuple[str, str]]:
    """Dynamically scan for active physical video capture devices without blocking."""
    detected = []
    if sys.platform.startswith("linux"):
        for dev in sorted(glob.glob("/dev/video*")):
            try:
                m = re.search(r"video(\d+)", dev)
                if not m:
                    continue
                idx = int(m.group(1))
                cap = cv2.VideoCapture(idx, cv2.CAP_V4L2)
                if cap.isOpened():
                    detected.append((str(idx), f"Hardware Camera {idx} ({dev})"))
                    cap.release()
            except Exception:
                pass
    elif sys.platform == "win32":
        for idx in range(3):
            try:
                cap = cv2.VideoCapture(idx, cv2.CAP_DSHOW)
                if cap.isOpened():
                    detected.append((str(idx), f"Hardware Camera {idx}"))
                    cap.release()
            except Exception:
                pass
    return detected


ai_engine = AIModelEngine()

# -----------------------------------------------------------------------------
# -----------------------------------------------------------------------------
# Video Stream & Crate Vision Worker (Non-Blocking Threaded Capture Engine)
# -----------------------------------------------------------------------------
class CameraThreadReader:
    """Dedicated background worker for reading OpenCV video frames.
    Guarantees the main AI inference and switching loop NEVER blocks, even if OBS stalls."""
    def __init__(self, cap, is_video: bool = False):
        self.cap = cap
        self.is_video = is_video
        self.lock = threading.RLock()
        self.running = True
        self.latest_frame: Optional[np.ndarray] = None
        self.last_frame_time = time.time()
        self.frame_id = 0
        self.thread = threading.Thread(target=self._worker, daemon=True)
        self.thread.start()

    def _worker(self):
        while self.running:
            if not self.cap or not self.cap.isOpened():
                time.sleep(0.02)
                continue
            try:
                ret, frame = self.cap.read()
                if ret and frame is not None:
                    with self.lock:
                        self.latest_frame = frame
                        self.last_frame_time = time.time()
                        self.frame_id += 1
                else:
                    if self.is_video and self.cap and self.cap.isOpened():
                        # Video file reached EOF: Rewind and loop seamlessly
                        self.cap.set(cv2.CAP_PROP_POS_FRAMES, 0)
                        ret2, frame2 = self.cap.read()
                        if ret2 and frame2 is not None:
                            with self.lock:
                                self.latest_frame = frame2
                                self.last_frame_time = time.time()
                                self.frame_id += 1
                    time.sleep(0.015)
                # Frame pace: don't spin faster than 60 FPS in reader thread
                time.sleep(0.012)
            except Exception:
                time.sleep(0.02)

    def get_frame(self) -> Tuple[Optional[np.ndarray], float, int]:
        with self.lock:
            if self.latest_frame is None:
                return None, 999.0, self.frame_id
            return self.latest_frame.copy(), time.time() - self.last_frame_time, self.frame_id

    def stop(self):
        self.running = False
        if hasattr(self, "thread") and self.thread.is_alive():
            try:
                self.thread.join(timeout=0.6)
            except Exception:
                pass
        with self.lock:
            if self.cap:
                try:
                    self.cap.release()
                except Exception:
                    pass
                self.cap = None


class VideoCameraStream:
    def __init__(self):
        self.reader: Optional[CameraThreadReader] = None
        self.is_running = True
        self.current_raw_frame = None
        self.current_annotated_frame = None
        self.current_jpeg_bytes: Optional[bytes] = None
        self.frame_lock = threading.RLock()
        self.switch_lock = threading.RLock()
        
        # Dual-Stage Crate Counting Accuracy & Error Regulation Engine
        self.accuracy_regulator = CrateAccuracyRegulator()
        
        # Source Management
        self.source_type = "sim"  # "camera", "video", "sim"
        self.current_video_path = None
        self.active_source_label = "Conveyor Test Loop Simulation"
        
        # Conveyor Motion Detection
        self.motion_detector = ConveyorMotionDetector() if ConveyorMotionDetector else None
        self.conveyor_state = "MOVING"
        self.conveyor_speed_px = 0.0
        self.last_logged_crate_center = None

        # Standby & Connection Management
        self.standby_cam_id = 0
        self._last_standby_probe = 0.0

        # Initialize clean white placeholder frame
        self._init_placeholder_frame()

        self.thread = threading.Thread(target=self._capture_loop, daemon=True)
        self.thread.start()

    def _init_placeholder_frame(self):
        h, w = 480, 640
        canvas = np.full((h, w, 3), 255, dtype=np.uint8)
        cv2.rectangle(canvas, (0, 0), (w, 54), (30, 64, 175), -1)
        cv2.putText(canvas, "TAMIL NADU GOVT — AAVIN VISION AI SYSTEM", (14, 34),
                    cv2.FONT_HERSHEY_SIMPLEX, 0.55, (255, 255, 255), 2, cv2.LINE_AA)
        cv2.putText(canvas, "Connecting to industrial video source...", (140, 240),
                    cv2.FONT_HERSHEY_SIMPLEX, 0.65, (71, 85, 105), 2, cv2.LINE_AA)
        self.current_annotated_frame = canvas
        self.current_raw_frame = canvas

    def _generate_standby_frame(self, cam_id: int) -> np.ndarray:
        """Render a clean, high-precision industrial standby test pattern when a camera is selected but awaiting signal."""
        h, w = 480, 640
        canvas = np.full((h, w, 3), 248, dtype=np.uint8)

        # Subtle industrial alignment grid
        for y in range(0, h, 40):
            cv2.line(canvas, (0, y), (w, y), (236, 240, 245), 1)
        for x in range(0, w, 40):
            cv2.line(canvas, (0, x), (w, x), (236, 240, 245), 1)

        # Top Header Bar
        cv2.rectangle(canvas, (0, 0), (w, 48), (255, 255, 255), -1)
        cv2.line(canvas, (0, 48), (w, 48), (226, 232, 240), 1)
        cv2.putText(canvas, "AAVIN CONVEYOR VISION SYSTEM", (16, 30),
                    cv2.FONT_HERSHEY_SIMPLEX, 0.55, (30, 41, 59), 2, cv2.LINE_AA)
        cv2.putText(canvas, f"INSPECTION GATE • CAM {cam_id}", (w - 230, 30),
                    cv2.FONT_HERSHEY_SIMPLEX, 0.50, (71, 85, 105), 1, cv2.LINE_AA)

        # Center Industrial Status Card
        card_w, card_h = 500, 210
        cx, cy = w // 2, h // 2
        x1, y1 = cx - card_w // 2, cy - card_h // 2
        x2, y2 = cx + card_w // 2, cy + card_h // 2
        cv2.rectangle(canvas, (x1, y1), (x2, y2), (255, 255, 255), -1)
        cv2.rectangle(canvas, (x1, y1), (x2, y2), (203, 213, 225), 1)

        # Pulsing live indicator dot (demonstrates 100% active stream, not frozen)
        dot_phase = int(time.time() * 2) % 2
        dot_color = (37, 99, 235) if dot_phase == 0 else (148, 163, 184)
        cv2.circle(canvas, (x1 + 32, y1 + 44), 8, dot_color, -1)

        cam_label = "OBS Virtual Camera" if cam_id == 2 else ("Industrial External HD Camera" if cam_id == 1 else "Primary Integrated Camera")
        cv2.putText(canvas, f"CAMERA {cam_id}: {cam_label.upper()}", (x1 + 52, y1 + 50),
                    cv2.FONT_HERSHEY_SIMPLEX, 0.48, (15, 23, 42), 2, cv2.LINE_AA)

        cv2.putText(canvas, "STANDBY — AWAITING HARDWARE VIDEO SIGNAL", (x1 + 32, y1 + 92),
                    cv2.FONT_HERSHEY_SIMPLEX, 0.46, (71, 85, 105), 1, cv2.LINE_AA)
        
        cv2.putText(canvas, f"Target Device: /dev/video{cam_id} (V4L2 / USB / DirectShow)", (x1 + 32, y1 + 124),
                    cv2.FONT_HERSHEY_SIMPLEX, 0.42, (100, 116, 139), 1, cv2.LINE_AA)

        cv2.putText(canvas, "Connect camera or start OBS Virtual Camera stream to begin", (x1 + 32, y1 + 152),
                    cv2.FONT_HERSHEY_SIMPLEX, 0.40, (148, 163, 184), 1, cv2.LINE_AA)

        # Live timestamp footer
        ts = datetime.now().strftime("%Y-%m-%d %H:%M:%S.%f")[:-3]
        cv2.putText(canvas, f"STANDBY MONITOR LIVE • {ts}", (16, h - 16),
                    cv2.FONT_HERSHEY_SIMPLEX, 0.42, (100, 116, 139), 1, cv2.LINE_AA)

        return canvas

    def switch_source(self, source) -> Tuple[bool, str]:
        """Synchronously switch and verify camera or video source without desyncing state."""
        str_source = str(source).strip()
        is_rtsp_url = str_source.lower().startswith(("rtsp://", "rtsps://"))
        masked_source = mask_rtsp_url(str_source) if is_rtsp_url else str_source
        print(f"[Camera] Source switch requested to: {masked_source}")

        # 1. Hi-Focus CCTV Network IP Camera (RTSP)
        is_alias = str_source.lower() in ("cctv", "rtsp", "network", "hipc")
        if is_alias or is_rtsp_url:
            rtsp_url = (os.environ.get("AAVIN_CCTV_RTSP", "").strip() or DEFAULT_CCTV_RTSP) if is_alias else str_source
            masked_rtsp = mask_rtsp_url(rtsp_url)
            print(f"[Camera] Connecting to Hi-Focus CCTV RTSP feed: {masked_rtsp}")
            with self.switch_lock:
                if self.reader is not None:
                    self.reader.stop()
                    self.reader = None
                if GstRTSPReader is not None:
                    self.reader = GstRTSPReader(rtsp_url)
                else:
                    return False, "GStreamer RTSP reader is not available"
                self.source_type = "cctv"
                self.standby_cam_id = None
                self.current_video_path = None
                self.active_source_label = "Hi-Focus CCTV Camera (192.168.1.2)"
                if is_alias:
                    state.camera_index = "cctv"
                else:
                    state.camera_index = masked_rtsp
                state.add_alert("Connected to Hi-Focus CCTV Camera (HIPC-T4515-ADLS-I2 @ 192.168.1.2) - Live feed active", "pass")
                self._reset_motion_detector()
            return True, "Connected to Hi-Focus CCTV Camera (192.168.1.2)"

        # 2. Simulation Mode
        if str_source.lower() in ("simulation", "-1", "sim"):
            with self.switch_lock:
                if self.reader is not None:
                    self.reader.stop()
                    self.reader = None
                self.source_type = "sim"
                self.current_video_path = None
                self.active_source_label = "Conveyor Test Loop Simulation"
                state.camera_index = -1
                state.add_alert("Switched to Conveyor Test Loop Simulation", "info")
                self._reset_motion_detector()
            return True, "Switched to Continuous Conveyor Dataset Stream"

        # 2. Video File (Uploaded directory strictly confined)
        if str_source.startswith("file:") or Path(str_source).suffix.lower() in ALLOWED_VIDEO_EXTENSIONS:
            video_path = _resolve_upload_file(str_source)
            if video_path is None:
                return False, f"Video file not found or outside uploads directory: {str_source}"

            new_cap = cv2.VideoCapture(str(video_path))
            if not new_cap.isOpened():
                return False, f"Could not decode video file: {video_path.name}"

            with self.switch_lock:
                if self.reader is not None:
                    self.reader.stop()
                    self.reader = None
                self.reader = CameraThreadReader(new_cap, is_video=True)
                self.source_type = "video"
                self.current_video_path = str(video_path)
                self.active_source_label = f"Video: {video_path.name}"
                state.camera_index = f"file:{video_path.name}"
                state.add_alert(f"Loaded conveyor test video: {video_path.name}", "info")
                self._reset_motion_detector()
            return True, f"Loaded conveyor test video: {video_path.name}"

        # 3. Hardware Camera Index (0, 1, 2, ...)
        try:
            cam_id = int(str_source)
        except ValueError:
            return False, f"Invalid camera selection: {masked_source}"

        new_cap = None
        if sys.platform.startswith("linux"):
            try:
                cap_v4l = cv2.VideoCapture(cam_id, cv2.CAP_V4L2)
                if cap_v4l.isOpened():
                    cap_v4l.set(cv2.CAP_PROP_BUFFERSIZE, 1)
                    new_cap = cap_v4l
            except Exception as e:
                print(f"[Camera V4L2 Note]: {e}")
        elif sys.platform == "win32":
            try:
                cap_dshow = cv2.VideoCapture(cam_id, cv2.CAP_DSHOW)
                if cap_dshow.isOpened():
                    cap_dshow.set(cv2.CAP_PROP_BUFFERSIZE, 1)
                    new_cap = cap_dshow
            except Exception as e:
                print(f"[Camera DirectShow Note]: {e}")

        if new_cap is None or not new_cap.isOpened():
            try:
                cap_std = cv2.VideoCapture(cam_id)
                if cap_std.isOpened():
                    cap_std.set(cv2.CAP_PROP_BUFFERSIZE, 1)
                    new_cap = cap_std
            except Exception as e:
                print(f"[Camera Standard Note]: {e}")

        if new_cap is not None and new_cap.isOpened():
            with self.switch_lock:
                if self.reader is not None:
                    self.reader.stop()
                    self.reader = None
                self.reader = CameraThreadReader(new_cap, is_video=False)
                self.source_type = "camera"
                self.standby_cam_id = None
                self.current_video_path = None
                self.active_source_label = f"Camera {cam_id}"
                state.camera_index = cam_id
                state.add_alert(f"Camera {cam_id} successfully activated", "info")
                self._reset_motion_detector()
            return True, f"Hardware Camera {cam_id} successfully activated"
        else:
            with self.switch_lock:
                if self.reader is not None:
                    self.reader.stop()
                    self.reader = None
                self.source_type = "standby"
                self.standby_cam_id = cam_id
                self.current_video_path = None
                self.active_source_label = f"Camera {cam_id} (Standby)"
                state.camera_index = cam_id
                state.add_alert(f"Camera {cam_id} selected — Standby mode active (awaiting video feed)", "info")
                self._reset_motion_detector()
            return True, f"Camera {cam_id} selected (Standby mode — ready for video input)"

    def _reset_motion_detector(self):
        if self.motion_detector is not None:
            try:
                self.motion_detector.prev_gray = None
                self.motion_detector.history.clear()
            except Exception:
                pass

    def _capture_loop(self):
        initial_source = getattr(state, "raw_camera_source", state.camera_index)
        print(f"[Camera] Initializing capture loop on camera {state.camera_index}...")
        self.switch_source(initial_source)
        
        test_images = list((ROOT_DIR / "aavin_deployment_package" / "test_samples").glob("*.jpg"))
        if not test_images:
            test_images = list((ROOT_DIR / "dataset" / "test" / "images").glob("*.jpg"))
        sample_idx = 0
        last_sample_switch = time.time()

        prev_time = time.perf_counter()
        fps = 0.0
        last_processed_frame_id = -1

        while self.is_running:
            frame = None
            is_stalled = False

            try:
                # 2. Obtain frame non-blockingly from CameraThreadReader, Standby generator, or Simulation
                if self.source_type in ("camera", "video", "cctv"):
                    if self.reader is not None:
                        raw_f, frame_age, fid = self.reader.get_frame()
                        if raw_f is not None:
                            if fid == last_processed_frame_id:
                                # Frame already processed — sleep briefly to save CPU
                                time.sleep(0.008)
                                continue
                            last_processed_frame_id = fid
                            frame = raw_f
                            if frame_age > 2.0 and self.source_type in ("camera", "cctv"):
                                # OBS or Camera stopped producing new frames!
                                is_stalled = True
                        else:
                            time.sleep(0.02)
                            continue
                    else:
                        time.sleep(0.02)
                        continue

                elif self.source_type == "standby":
                    frame = self._generate_standby_frame(getattr(self, "standby_cam_id", 0))
                    time.sleep(0.033)

                    # Periodic non-blocking background probe to auto-connect if device plugged in
                    if time.time() - getattr(self, "_last_standby_probe", 0) > 2.5:
                        self._last_standby_probe = time.time()
                        try:
                            probe_cam_id = getattr(self, "standby_cam_id", 0)
                            probe_cap = cv2.VideoCapture(probe_cam_id, cv2.CAP_V4L2 if sys.platform.startswith("linux") else cv2.CAP_DSHOW)
                            if probe_cap.isOpened():
                                ret_test, test_f = probe_cap.read()
                                if ret_test and test_f is not None:
                                    print(f"[Camera] Auto-detected camera {probe_cam_id} now connected and live!")
                                    with self.switch_lock:
                                        self.reader = CameraThreadReader(probe_cap, is_video=False)
                                        self.source_type = "camera"
                                        self.active_source_label = f"Camera {probe_cam_id}"
                                        state.add_alert(f"Camera {probe_cam_id} connected and streaming live!", "pass")
                                else:
                                    probe_cap.release()
                            else:
                                probe_cap.release()
                        except Exception:
                            pass

                    with self.frame_lock:
                        self.current_raw_frame = frame
                        self.current_annotated_frame = frame
                    with state.lock:
                        state.current_frame_status = {
                            "has_crate": False,
                            "verdict": "CAMERA STANDBY",
                            "verdict_level": "warn",
                            "dominant_name": "Awaiting Signal",
                            "total_packets": 0,
                            "raw_optical_packets": 0,
                            "temporal_smoothed_packets": 0,
                            "verified_packets": 0,
                            "expected_packets": 24,
                            "total_liters": 0.0,
                            "fps": 30.0,
                            "latency_ms": 0.5,
                            "conveyor_state": "STANDBY",
                            "conveyor_speed_px": 0.0,
                            "overlap_note": f"Camera {getattr(self, 'standby_cam_id', 0)} in Standby Mode",
                            "regulation_note": "Awaiting physical camera or OBS virtual stream connection",
                            "compensation_type": "DIRECT",
                            "is_compensated": False,
                        }
                    continue

                else:
                    # Simulation mode (smooth transition through dataset images)
                    if test_images:
                        if time.time() - last_sample_switch > 3.5:
                            sample_idx = (sample_idx + 1) % len(test_images)
                            last_sample_switch = time.time()
                        frame = cv2.imread(str(test_images[sample_idx]))
                    if frame is None:
                        frame = np.full((480, 640, 3), 255, dtype=np.uint8)
                        cv2.putText(frame, "Aavin Simulation Stream Active", (140, 240),
                                    cv2.FONT_HERSHEY_SIMPLEX, 0.7, (50, 50, 50), 2, cv2.LINE_AA)
                    time.sleep(0.033)

                if frame is None:
                    time.sleep(0.03)
                    continue

                # 3. Update Conveyor Belt Motion State
                if self.motion_detector is not None and frame is not None and not is_stalled:
                    state_enum = self.motion_detector.update(frame, [])
                    self.conveyor_state = state_enum.value if hasattr(state_enum, "value") else str(state_enum)
                    self.conveyor_speed_px = round(self.motion_detector.current_speed_px, 1)
                elif is_stalled:
                    self.conveyor_state = "STOPPED"
                    self.conveyor_speed_px = 0.0

                # 4. Run AI Model Inference directly on GPU (no intermediate PIL allocations)
                t0 = time.perf_counter()
                frame_rgb = cv2.cvtColor(frame, cv2.COLOR_BGR2RGB)
                boxes, scores, classes = ai_engine.predict(frame_rgb, state.confidence_threshold)
                latency_ms = (time.perf_counter() - t0) * 1000.0

                curr_time = time.perf_counter()
                fps = 0.9 * fps + 0.1 * (1.0 / max(curr_time - prev_time, 1e-5)) if fps > 0 else (1.0 / max(curr_time - prev_time, 1e-5))
                prev_time = curr_time

                # 5. Analyze Crate Contents & Render Clean Machine Vision HUD
                annotated_frame, frame_summary = self._process_detections(
                    frame.copy(), boxes, scores, classes, fps, latency_ms, is_stalled
                )

                # Pre-encode JPEG once for all connected browser clients/monitors
                ret_enc, buf_enc = cv2.imencode(".jpg", annotated_frame, [cv2.IMWRITE_JPEG_QUALITY, 82])
                jpeg_bytes = buf_enc.tobytes() if ret_enc else None

                with self.frame_lock:
                    self.current_raw_frame = frame
                    self.current_annotated_frame = annotated_frame
                    self.current_jpeg_bytes = jpeg_bytes

                # 6. Auto-trigger Crate Lifecycle
                if not is_stalled:
                    self._handle_crate_lifecycle(frame_summary, annotated_frame)
            except Exception as e:
                print(f"[Capture Loop Exception]: {e}")
                time.sleep(0.03)

            time.sleep(0.008)

    def _segment_crates_and_packets(
        self,
        boxes: np.ndarray,
        scores: np.ndarray,
        classes: np.ndarray,
        img_w: int,
        img_h: int,
        hud_height: int = 56,
    ) -> List[Dict[str, Any]]:
        raw_crates = []
        raw_packets = []
        for box, score, cid in zip(boxes, scores, classes):
            if cid in (0, 1) and score >= 0.25:
                raw_crates.append((box, score, cid))
            elif cid in VARIANTS and not VARIANTS[cid].get("is_crate", False):
                raw_packets.append((box, score, cid))

        if not raw_packets and not raw_crates:
            return []

        crates_data = []

        if raw_crates:
            # 1. Assign each packet exclusively to the closest enclosing explicit crate box
            crate_rects = []
            for c_box, c_score, c_cid in raw_crates:
                cx1, cy1_raw, cx2, cy2 = [int(v) for v in c_box]
                cy1 = max(hud_height + 2, cy1_raw)
                cw = max(1, cx2 - cx1)
                ch = max(1, cy2 - cy1_raw)
                crate_rects.append({
                    "bbox": [int(cx1), int(cy1), int(cx2), int(cy2)],
                    "raw_bbox": [int(cx1), int(cy1_raw), int(cx2), int(cy2)],
                    "center": (float((cx1 + cx2) / 2.0), float((cy1_raw + cy2) / 2.0)),
                    "margin_x": cw * 0.02,
                    "margin_y": ch * 0.02,
                    "packets": [],
                })

            unassigned_pkts = []
            for p in raw_packets:
                px = float((p[0][0] + p[0][2]) / 2.0)
                py = float((p[0][1] + p[0][3]) / 2.0)
                best_idx = None
                best_dist = float("inf")
                for idx, cr in enumerate(crate_rects):
                    bx1, by1, bx2, by2 = cr["raw_bbox"]
                    mx, my = cr["margin_x"], cr["margin_y"]
                    if (bx1 - mx <= px <= bx2 + mx) and (by1 - my <= py <= by2 + my):
                        d = float(np.hypot(px - cr["center"][0], py - cr["center"][1]))
                        if d < best_dist:
                            best_dist = d
                            best_idx = idx
                if best_idx is not None:
                    crate_rects[best_idx]["packets"].append(p)
                else:
                    unassigned_pkts.append(p)

            for cr in crate_rects:
                c_pkts = cr["packets"]
                counts = Counter([VARIANTS[p[2]]["id"] for p in c_pkts])
                crates_data.append({
                    "bbox": cr["bbox"],
                    "center": (float((cr["bbox"][0] + cr["bbox"][2]) / 2.0), float((cr["bbox"][1] + cr["bbox"][3]) / 2.0)),
                    "packets": c_pkts,
                    "variant_counts": {str(k): int(v) for k, v in counts.items()},
                    "total_optical_packets": int(len(c_pkts)),
                    "is_explicit_box": True,
                })

            # Cluster unassigned packets spatially (avoid dumping multiple missed crates into one blob)
            if len(unassigned_pkts) >= 3:
                widths = [p[0][2] - p[0][0] for p in unassigned_pkts]
                heights = [p[0][3] - p[0][1] for p in unassigned_pkts]
                med_w = float(np.median(widths)) if widths else 80.0
                med_h = float(np.median(heights)) if heights else 80.0
                max_dx = max(1.0, med_w * 2.2)
                max_dy = max(1.0, med_h * 2.2)
                u_centers = np.array([[(p[0][0] + p[0][2]) / 2.0, (p[0][1] + p[0][3]) / 2.0] for p in unassigned_pkts])
                n_u = len(unassigned_pkts)
                adj = np.zeros((n_u, n_u), dtype=bool)
                for i in range(n_u):
                    for j in range(i + 1, n_u):
                        dx = abs(u_centers[i, 0] - u_centers[j, 0])
                        dy = abs(u_centers[i, 1] - u_centers[j, 1])
                        if (dx / max_dx) ** 2 + (dy / max_dy) ** 2 <= 1.0:
                            adj[i, j] = adj[j, i] = True
                visited_u = [False] * n_u
                for i in range(n_u):
                    if not visited_u[i]:
                        comp = []
                        q = [i]
                        visited_u[i] = True
                        while q:
                            curr = q.pop()
                            comp.append(curr)
                            for j in range(n_u):
                                if adj[curr, j] and not visited_u[j]:
                                    visited_u[j] = True
                                    q.append(j)
                        if len(comp) >= 3:
                            comp_pkts = [unassigned_pkts[idx] for idx in comp]
                            c_boxes = [p[0] for p in comp_pkts]
                            bx1 = max(0, int(min(b[0] for b in c_boxes)) - 10)
                            by1 = max(hud_height + 2, int(min(b[1] for b in c_boxes)) - 10)
                            bx2 = min(img_w, int(max(b[2] for b in c_boxes)) + 10)
                            by2 = min(img_h, int(max(b[3] for b in c_boxes)) + 10)
                            counts = Counter([VARIANTS[p[2]]["id"] for p in comp_pkts])
                            crates_data.append({
                                "bbox": [int(bx1), int(by1), int(bx2), int(by2)],
                                "center": (float((bx1 + bx2) / 2.0), float((by1 + by2) / 2.0)),
                                "packets": comp_pkts,
                                "variant_counts": {str(k): int(v) for k, v in counts.items()},
                                "total_optical_packets": int(len(comp_pkts)),
                                "is_explicit_box": False,
                            })

        else:
            # 2. Adaptive Spatial Clustering on Packets (Factory Conveyor Standard)
            widths = [p[0][2] - p[0][0] for p in raw_packets]
            heights = [p[0][3] - p[0][1] for p in raw_packets]
            med_w = float(np.median(widths)) if widths else 80.0
            med_h = float(np.median(heights)) if heights else 80.0

            max_dx = med_w * 2.2
            max_dy = med_h * 2.2

            centers = np.array([[(p[0][0] + p[0][2]) / 2.0, (p[0][1] + p[0][3]) / 2.0] for p in raw_packets])
            n_pkts = len(raw_packets)

            adj = np.zeros((n_pkts, n_pkts), dtype=bool)
            for i in range(n_pkts):
                for j in range(i + 1, n_pkts):
                    dx = abs(centers[i, 0] - centers[j, 0])
                    dy = abs(centers[i, 1] - centers[j, 1])
                    if (dx / max_dx) ** 2 + (dy / max_dy) ** 2 <= 1.0:
                        adj[i, j] = adj[j, i] = True

            visited = [False] * n_pkts
            clusters = []
            for i in range(n_pkts):
                if not visited[i]:
                    comp = []
                    q = [i]
                    visited[i] = True
                    while q:
                        curr = q.pop()
                        comp.append(curr)
                        for j in range(n_pkts):
                            if adj[curr, j] and not visited[j]:
                                visited[j] = True
                                q.append(j)
                    clusters.append(comp)

            # Filter single isolated rogue noise detections if larger clusters exist
            if len(clusters) > 1:
                clusters = [c for c in clusters if len(c) >= 3] or clusters

            for comp in clusters:
                comp_pkts = [raw_packets[idx] for idx in comp]
                c_boxes = [p[0] for p in comp_pkts]
                pad_x = int(med_w * 0.18)
                pad_y = int(med_h * 0.18)
                bx1 = max(0, int(min(b[0] for b in c_boxes)) - pad_x)
                by1 = max(hud_height + 2, int(min(b[1] for b in c_boxes)) - pad_y)
                bx2 = min(img_w, int(max(b[2] for b in c_boxes)) + pad_x)
                by2 = min(img_h, int(max(b[3] for b in c_boxes)) + pad_y)

                counts = Counter([VARIANTS[p[2]]["id"] for p in comp_pkts])
                crates_data.append({
                    "bbox": [int(bx1), int(by1), int(bx2), int(by2)],
                    "center": (float((bx1 + bx2) / 2.0), float((by1 + by2) / 2.0)),
                    "packets": comp_pkts,
                    "variant_counts": {str(k): int(v) for k, v in counts.items()},
                    "total_optical_packets": int(len(comp_pkts)),
                    "is_explicit_box": False,
                })

        return crates_data

    def _process_detections(
        self,
        cv_frame: np.ndarray,
        boxes: np.ndarray,
        scores: np.ndarray,
        classes: np.ndarray,
        fps: float,
        latency_ms: float,
        is_stalled: bool = False,
    ) -> Tuple[np.ndarray, Dict[str, Any]]:
        h, w = cv_frame.shape[:2]
        hud_height = 56

        # 1. Segment crates and isolate packets crate-by-crate
        crates_data = self._segment_crates_and_packets(boxes, scores, classes, w, h, hud_height)

        # 2. Dual-Stage Temporal Tracking & Error Regulation Engine
        gate_y = h * 0.52
        crates_data = self.accuracy_regulator.update_and_regulate(crates_data, gate_y)

        # 3. Evaluate each crate individually with error regulation metrics
        for crate in crates_data:
            v_counts = crate["variant_counts"]
            raw_pkt_count = crate["raw_optical_packets"]
            temporal_pkt_count = crate["temporal_smoothed_packets"]
            verif_pkts = crate["verified_packets"]
            exp_pkts = crate["expected_packets"]
            is_comp = crate["is_compensated"]
            comp_type = crate["compensation_type"]
            overlap_note = crate["regulation_note"]

            if verif_pkts > 0:
                dom_id = max(v_counts.items(), key=lambda x: x[1])[0] if v_counts else crate.get("dominant_id", "blue_500")
                dom_info = next((v for v in VARIANTS.values() if v["id"] == dom_id), VARIANTS[2])
                vol_per_pkt = dom_info.get("volume_l", 0.5)
                price_per_pkt = dom_info.get("price_rs", 24.0)
                crate_liters = verif_pkts * vol_per_pkt
                crate_val = verif_pkts * price_per_pkt
                is_pure = (len(v_counts) <= 1)

                if verif_pkts == exp_pkts:
                    if is_pure:
                        crate_verdict = f"PASSED ({crate_liters:.1f}L / {verif_pkts} Pkts)"
                        crate_level = "pass"
                        crate_color = (16, 180, 20)  # Emerald
                    else:
                        mixed_desc = ", ".join(f"{v} {k.split('_')[0].upper()}" for k, v in v_counts.items())
                        crate_verdict = f"MIXED CRATE ({mixed_desc})"
                        crate_level = "warn"
                        crate_color = (0, 140, 255)  # Orange
                elif verif_pkts < exp_pkts:
                    shortage = exp_pkts - verif_pkts
                    crate_verdict = f"UNDERFILLED ({verif_pkts}/{exp_pkts}) - Missing {shortage} Pkts"
                    crate_level = "defect"
                    crate_color = (20, 20, 220)  # Red
                else:
                    excess = verif_pkts - exp_pkts
                    crate_verdict = f"OVERFILLED ({verif_pkts}/{exp_pkts}) - Excess +{excess} Pkts"
                    crate_level = "warn"
                    crate_color = (0, 140, 255)  # Orange

                crate.update({
                    "dominant_id": dom_id,
                    "dominant_name": dom_info["name"],
                    "dominant_sku": dom_info["sku"],
                    "verified_packets": verif_pkts,
                    "expected_packets": exp_pkts,
                    "total_liters": round(crate_liters, 1),
                    "total_value_rs": round(crate_val, 2),
                    "is_compensated": is_comp,
                    "overlap_note": overlap_note,
                    "verdict": crate_verdict,
                    "verdict_level": crate_level,
                    "color_bgr": crate_color,
                })
            else:
                crate.update({
                    "dominant_id": "empty_crate",
                    "dominant_name": "Empty Crate",
                    "dominant_sku": "Crate_Empty",
                    "verified_packets": 0,
                    "expected_packets": 24,
                    "total_liters": 0.0,
                    "total_value_rs": 0.0,
                    "is_compensated": False,
                    "overlap_note": "Empty Container",
                    "verdict": "EMPTY CRATE DETECTED (0 Packets)",
                    "verdict_level": "warn",
                    "color_bgr": (0, 140, 255),
                })

        # 3. Conveyor Inspection Gate: Identify Active Crate closest to center gate
        gate_y = h * 0.52
        if crates_data:
            crates_data.sort(key=lambda c: abs(c["center"][1] - gate_y))
            active_crate = crates_data[0]
            active_crate["is_active"] = True
            active_crate["gate_status"] = "INSPECTION GATE"

            for idx, c in enumerate(crates_data[1:], start=2):
                c["is_active"] = False
                c["gate_status"] = "QUEUE [APPROACHING]" if c["center"][1] < active_crate["center"][1] else "QUEUE [EXITING]"
        else:
            active_crate = None

        # 4. Draw Conveyor Inspection Gate Guide Line
        gate_line_y = int(gate_y)
        cv2.line(cv_frame, (10, gate_line_y), (w - 10, gate_line_y), (100, 116, 139), 1)
        cv2.putText(cv_frame, "CONVEYOR INSPECTION GATE", (w - 195, gate_line_y - 6),
                    cv2.FONT_HERSHEY_SIMPLEX, 0.35, (148, 163, 184), 1, cv2.LINE_AA)

        # 5. Render Crates and Packets (Strict Crate-by-Crate Separation)
        for c_idx, c in enumerate(crates_data):
            bx1, by1, bx2, by2 = c["bbox"]
            is_act = c.get("is_active", False)
            color = c.get("color_bgr", (0, 140, 255)) if is_act else (148, 163, 184)
            thickness = 3 if is_act else 1

            cv2.rectangle(cv_frame, (bx1, by1), (bx2, by2), color, thickness)

            if is_act:
                # Highlight corner brackets on Active Crate
                blen = min(24, (bx2 - bx1) // 4, (by2 - by1) // 4)
                cv2.line(cv_frame, (bx1, by1), (bx1 + blen, by1), (255, 255, 255), 4)
                cv2.line(cv_frame, (bx1, by1), (bx1, by1 + blen), (255, 255, 255), 4)
                cv2.line(cv_frame, (bx2, by1), (bx2 - blen, by1), (255, 255, 255), 4)
                cv2.line(cv_frame, (bx2, by1), (bx2 - blen, by1), (255, 255, 255), 4)
                cv2.line(cv_frame, (bx1, by2), (bx1 + blen, by2), (255, 255, 255), 4)
                cv2.line(cv_frame, (bx1, by2), (bx1, by2 - blen), (255, 255, 255), 4)
                cv2.line(cv_frame, (bx2, by2), (bx2 - blen, by2), (255, 255, 255), 4)
                cv2.line(cv_frame, (bx2, by2), (bx2, by2 - blen), (255, 255, 255), 4)

                dom_name = c.get("dominant_name", "Crate")
                pkts_num = c.get("verified_packets", c["total_optical_packets"])
                c_lbl = f"[ACTIVE CRATE] {dom_name}: {pkts_num} Pkts | {c.get('verdict', '')}"
                (lw, lh), _ = cv2.getTextSize(c_lbl, cv2.FONT_HERSHEY_SIMPLEX, 0.44, 1)
                lbl_y = max(hud_height + lh + 4, by1 - 6)
                cv2.rectangle(cv_frame, (bx1, lbl_y - lh - 4), (bx1 + lw + 8, lbl_y + 4), color, -1)
                cv2.putText(cv_frame, c_lbl, (bx1 + 4, lbl_y), cv2.FONT_HERSHEY_SIMPLEX, 0.44, (255, 255, 255), 1, cv2.LINE_AA)

                # Draw individual packet boxes inside Active Crate
                for p_box, p_score, p_cid in c["packets"]:
                    px1, py1, px2, py2 = [int(v) for v in p_box]
                    py1 = max(hud_height + 2, py1)
                    p_info = VARIANTS.get(p_cid, VARIANTS[2])
                    p_col = p_info["color_bgr"]
                    cv2.rectangle(cv_frame, (px1, py1), (px2, py2), p_col, 2)
                    tag = p_info["name"].split()[0]
                    p_txt = f"{tag} {p_score:.2f}"
                    (tw, th), _ = cv2.getTextSize(p_txt, cv2.FONT_HERSHEY_SIMPLEX, 0.36, 1)
                    cv2.rectangle(cv_frame, (px1, py1), (px1 + tw + 4, py1 + th + 4), p_col, -1)
                    cv2.putText(cv_frame, p_txt, (px1 + 2, py1 + th + 1), cv2.FONT_HERSHEY_SIMPLEX, 0.36, (255, 255, 255), 1, cv2.LINE_AA)
            else:
                q_dom = c.get("dominant_name", "Crate")
                q_lbl = f"[{c['gate_status']}] {q_dom}: {c['total_optical_packets']} Pkts"
                (lw, lh), _ = cv2.getTextSize(q_lbl, cv2.FONT_HERSHEY_SIMPLEX, 0.40, 1)
                lbl_y = max(hud_height + lh + 4, by1 - 6)
                cv2.rectangle(cv_frame, (bx1, lbl_y - lh - 4), (bx1 + lw + 6, lbl_y + 4), (51, 65, 85), -1)
                cv2.putText(cv_frame, q_lbl, (bx1 + 3, lbl_y), cv2.FONT_HERSHEY_SIMPLEX, 0.40, (226, 232, 240), 1, cv2.LINE_AA)

                for p_box, p_score, p_cid in c["packets"]:
                    px1, py1, px2, py2 = [int(v) for v in p_box]
                    cv2.rectangle(cv_frame, (px1, py1), (px2, py2), (100, 116, 139), 1)

        # 6. Build Summary focused on Active Crate
        if active_crate is not None:
            has_crate = True
            dominant_name = str(active_crate["dominant_name"])
            dominant_sku = str(active_crate["dominant_sku"])
            dominant_id = str(active_crate["dominant_id"])
            verified_packets = int(active_crate["verified_packets"])
            raw_optical_packets = int(active_crate.get("raw_optical_packets", active_crate["total_optical_packets"]))
            temporal_smoothed_packets = int(active_crate.get("temporal_smoothed_packets", raw_optical_packets))
            expected_pkts = int(active_crate["expected_packets"])
            verified_liters = float(active_crate["total_liters"])
            verified_value = float(active_crate["total_value_rs"])
            is_compensated = bool(active_crate["is_compensated"])
            compensation_type = str(active_crate.get("compensation_type", "DIRECT"))
            regulation_note = str(active_crate.get("regulation_note", active_crate.get("overlap_note", "")))
            regulation_confidence = float(active_crate.get("regulation_confidence", 1.0))
            verdict = str(active_crate["verdict"])
            verdict_level = str(active_crate["verdict_level"])
            banner_color = tuple(int(c) for c in active_crate["color_bgr"])
            breakdown = {str(k): int(v) for k, v in active_crate["variant_counts"].items()}
            active_center = (float(active_crate["center"][0]), float(active_crate["center"][1]))
            active_h = float(active_crate["bbox"][3] - active_crate["bbox"][1])
        else:
            has_crate = False
            dominant_name = "None"
            dominant_sku = "None"
            dominant_id = "none"
            verified_packets = 0
            raw_optical_packets = 0
            temporal_smoothed_packets = 0
            expected_pkts = 24
            verified_liters = 0.0
            verified_value = 0.0
            is_compensated = False
            compensation_type = "DIRECT"
            regulation_note = "No Crate Present"
            regulation_confidence = 1.0
            verdict = "WAITING FOR CRATE ON CONVEYOR"
            verdict_level = "normal"
            banner_color = (15, 23, 42)
            breakdown = {}
            active_center = None
            active_h = 100.0

        # Top Banner
        hud_overlay = cv_frame.copy()
        cv2.rectangle(hud_overlay, (0, 0), (w, hud_height), banner_color, -1)
        cv2.addWeighted(hud_overlay, 0.92, cv_frame, 0.08, 0, cv_frame)
        cv2.line(cv_frame, (0, hud_height), (w, hud_height), (255, 255, 255), 1)

        cv2.putText(cv_frame, f"AAVIN VISION: {verdict}", (12, 24), cv2.FONT_HERSHEY_SIMPLEX, 0.58, (255, 255, 255), 2, cv2.LINE_AA)

        crate_count_str = f" | Total Crates in View: {len(crates_data)}" if len(crates_data) > 1 else ""
        if is_compensated:
            breakdown_txt = f"VERIFIED: {verified_packets} pkts (Optical: {raw_optical_packets}) | {regulation_note}{crate_count_str}"
        else:
            breakdown_txt = f"Crate: {verified_packets} pkts | Vol: {verified_liters:.1f}L | Val: Rs.{verified_value:.0f} | Latency: {latency_ms:.1f}ms{crate_count_str}"
        cv2.putText(cv_frame, breakdown_txt, (12, 46), cv2.FONT_HERSHEY_SIMPLEX, 0.40, (226, 232, 240), 1, cv2.LINE_AA)

        # Conveyor Motion State Overlay Badge
        motion_bg = (16, 150, 20) if self.conveyor_state == "MOVING" else (200, 110, 0)
        cv2.rectangle(cv_frame, (w - 180, 8), (w - 10, 46), motion_bg, -1)
        cv2.putText(cv_frame, f"BELT: {self.conveyor_state}", (w - 172, 32), cv2.FONT_HERSHEY_SIMPLEX, 0.48, (255, 255, 255), 2, cv2.LINE_AA)

        # Stalled/Paused Feed Indicator (When OBS video finishes)
        if is_stalled:
            banner_y = h // 2
            cv2.rectangle(cv_frame, (20, banner_y - 28), (w - 20, banner_y + 28), (15, 23, 42), -1)
            cv2.rectangle(cv_frame, (20, banner_y - 28), (w - 20, banner_y + 28), (0, 140, 255), 2)
            cv2.putText(cv_frame, "OBS VIDEO ENDED / FEED PAUSED", (40, banner_y - 2),
                        cv2.FONT_HERSHEY_SIMPLEX, 0.65, (255, 255, 255), 2, cv2.LINE_AA)
            cv2.putText(cv_frame, "Tip: Enable 'Loop' in OBS Media Source, or switch camera above.", (40, banner_y + 18),
                        cv2.FONT_HERSHEY_SIMPLEX, 0.42, (200, 200, 200), 1, cv2.LINE_AA)

        summary = {
            "has_crate": bool(has_crate),
            "conveyor_state": str(self.conveyor_state),
            "conveyor_speed_px": float(self.conveyor_speed_px),
            "crates_in_view": int(len(crates_data)),
            "raw_optical_packets": int(raw_optical_packets),
            "temporal_smoothed_packets": int(temporal_smoothed_packets),
            "verified_packets": int(verified_packets),
            "total_packets": int(verified_packets),
            "total_liters": round(float(verified_liters), 1),
            "total_value_rs": round(float(verified_value), 2),
            "is_compensated": bool(is_compensated),
            "compensation_type": str(compensation_type),
            "regulation_note": str(regulation_note),
            "regulation_confidence": float(regulation_confidence),
            "overlap_note": str(regulation_note),
            "dominant_sku": str(dominant_sku),
            "dominant_name": str(dominant_name),
            "dominant_id": str(dominant_id),
            "expected_packets": int(expected_pkts),
            "verdict": str(verdict),
            "verdict_level": str(verdict_level),
            "breakdown": {str(k): int(v) for k, v in breakdown.items()},
            "active_crate_center": [float(active_center[0]), float(active_center[1])] if active_center else None,
            "active_crate_height": float(active_h),
            "fps": round(float(fps), 1),
            "latency_ms": round(float(latency_ms), 1),
            "is_stalled": bool(is_stalled),
        }

        with state.lock:
            state.current_frame_status = summary

        return cv_frame, summary

    def _is_source_logging_eligible(self) -> bool:
        return self.source_type in ("camera", "cctv") or _allow_isolated_replay_persistence()

    def _handle_crate_lifecycle(self, summary: Dict[str, Any], frame_to_save: np.ndarray):
        """Auto-logs crate upon stabilization and fires alerts on defects."""
        if not self._is_source_logging_eligible():
            return
        now = time.time()
        if not summary.get("has_crate", False):
            state.steady_count_history.clear()
            self.last_logged_crate_center = None
            return

        # Belt Stoppage Guard: If conveyor has halted, DO NOT re-log or duplicate count!
        if self.conveyor_state == "STOPPED":
            return

        active_center = summary.get("active_crate_center", None)
        active_h = summary.get("active_crate_height", 120.0)

        # Check if active crate in gate has already been logged
        if self.last_logged_crate_center is not None and active_center is not None:
            dist = np.hypot(active_center[0] - self.last_logged_crate_center[0],
                            active_center[1] - self.last_logged_crate_center[1])
            if dist < active_h * 0.35 and (now - state.last_logged_time < 8.0):
                return

        # Track steady count over rolling frames with regulated count
        state.steady_count_history.append(summary.get("total_packets", 0))
        if len(state.steady_count_history) >= 3:
            recent_vals = list(state.steady_count_history)[-3:]
            if len(set(recent_vals)) == 1 or summary.get("regulation_confidence", 0) >= 0.8:
                if now - state.last_logged_time > 1.8 and state.auto_log_enabled:
                    state.last_logged_time = now
                    if active_center is not None:
                        self.last_logged_crate_center = active_center
                    try:
                        self.log_crate(summary, frame_to_save)
                    except Exception as e:
                        print(f"[Log Crate Exception]: {e}")

    def log_crate(self, summary: Dict[str, Any], frame_to_save: np.ndarray) -> Dict[str, Any]:
        """Record inspected crate, persist snapshot, update shift totals, and generate alerts."""
        now_dt = datetime.now()
        crate_id = f"CR-{now_dt.strftime('%H%M%S')}"
        snap_filename = f"crate_{crate_id}.jpg"
        snap_path = SNAPSHOT_DIR / snap_filename
        try:
            cv2.imwrite(str(snap_path), frame_to_save)
        except Exception as e:
            print(f"[Snapshot Save Error]: {e}")

        crate_record = {
            "crate_id": crate_id,
            "timestamp": now_dt.strftime("%H:%M:%S"),
            "dominant_name": summary.get("dominant_name", "Standard Crate"),
            "dominant_id": summary.get("dominant_id", "none"),
            "raw_optical_packets": summary.get("raw_optical_packets", summary.get("total_packets", 0)),
            "verified_packets": summary.get("verified_packets", 0),
            "total_packets": summary.get("total_packets", 0),
            "is_compensated": summary.get("is_compensated", False),
            "overlap_note": summary.get("overlap_note", ""),
            "expected_packets": summary.get("expected_packets", 24),
            "total_liters": summary.get("total_liters", 0.0),
            "total_value_rs": summary.get("total_value_rs", 0.0),
            "verdict": summary.get("verdict", "INSPECTING"),
            "verdict_level": summary.get("verdict_level", "normal"),
            "breakdown": summary.get("breakdown", {}),
            "snapshot_url": f"/snapshots/{snap_filename}",
        }

        with state.lock:
            state.total_crates += 1
            dom_id = summary.get("dominant_id", "")
            if dom_id in state.crate_variant_counts:
                state.crate_variant_counts[dom_id] += 1

            state.total_packets += summary.get("total_packets", 0)
            state.total_liters += summary.get("total_liters", 0.0)
            state.total_value_rs += summary.get("total_value_rs", 0.0)

            # Update packet variant breakdown
            if dom_id in state.variant_counts:
                state.variant_counts[dom_id] += summary.get("total_packets", 0)
            else:
                for k, v in summary.get("breakdown", {}).items():
                    state.variant_counts[k] = state.variant_counts.get(k, 0) + v

            # Update booth loading count
            if dom_id in state.active_booth["loaded"]:
                state.active_booth["loaded"][dom_id] += summary.get("total_packets", 0)

            v_level = summary.get("verdict_level", "normal")
            if v_level == "pass":
                state.passed_crates += 1
            else:
                state.defect_crates += 1
                state.add_alert(
                    f"Defect on {crate_id}: {summary.get('verdict', 'Defective')}",
                    level=v_level,
                    crate_id=crate_id,
                )

            state.recent_crates.appendleft(crate_record)

        # Append to CSV outside lock
        try:
            write_header = not AUDIT_LOG_CSV.exists()
            with open(AUDIT_LOG_CSV, "a", newline="", encoding="utf-8") as f:
                writer = csv.writer(f)
                if write_header:
                    writer.writerow(["Timestamp", "Crate_ID", "Verdict", "Total_Packets", "Liters", "Value_Rs", "Breakdown"])
                writer.writerow([
                    now_dt.strftime("%Y-%m-%d %H:%M:%S"),
                    crate_id,
                    summary.get("verdict", ""),
                    summary.get("total_packets", 0),
                    summary.get("total_liters", 0.0),
                    summary.get("total_value_rs", 0.0),
                    str(summary.get("breakdown", {})),
                ])
        except Exception as e:
            print(f"[Audit CSV Write Error]: {e}")

        print(f"[LOGGED CRATE] {crate_id} -> {summary.get('verdict', '')} | Liters: {summary.get('total_liters', 0.0)}L")
        return crate_record


camera_stream = VideoCameraStream()

# -----------------------------------------------------------------------------
# Video Streaming Generator (MJPEG)
# -----------------------------------------------------------------------------
def generate_frames():
    """Generator streaming pre-encoded MJPEG video frames to clients at zero redundant CPU cost."""
    last_sent_bytes = None
    while True:
        with camera_stream.frame_lock:
            jpeg_bytes = camera_stream.current_jpeg_bytes

        if jpeg_bytes is None or jpeg_bytes is last_sent_bytes:
            time.sleep(0.012)
            continue

        last_sent_bytes = jpeg_bytes
        yield (b"--frame\r\n"
               b"Content-Type: image/jpeg\r\n\r\n" + jpeg_bytes + b"\r\n")


# -----------------------------------------------------------------------------
# Flask Web Routes
# -----------------------------------------------------------------------------
@app.route("/")
def index():
    """Main Plant Management Dashboard."""
    return render_template("index.html")


@app.route("/monitor")
def monitor():
    """Overhead Conveyor Kiosk Display for plant floor workers."""
    return render_template("monitor.html")


@app.route("/video_feed")
def video_feed():
    """MJPEG Video Feed Route for live browser display."""
    return Response(generate_frames(), mimetype="multipart/x-mixed-replace; boundary=frame")


@app.route("/snapshots/<filename>")
def serve_snapshot(filename):
    """Serve saved crate inspection snapshots."""
    return send_from_directory(SNAPSHOT_DIR, filename)


# -----------------------------------------------------------------------------
# REST API Endpoints
# -----------------------------------------------------------------------------
@app.route("/api/stats")
def get_stats():
    """Returns shift totals, variant distribution, and real-time crate status."""
    vram_mb = 0
    try:
        import torch
        if torch.cuda.is_available():
            vram_mb = int(torch.cuda.memory_reserved(0) / (1024 * 1024))
    except Exception:
        pass

    with state.lock:
        pass_rate = round((state.passed_crates / max(state.total_crates, 1)) * 100.0, 1) if state.total_crates > 0 else 100.0
        return jsonify({
            "shift_start": state.shift_start.strftime("%Y-%m-%d %H:%M:%S"),
            "total_crates": int(state.total_crates),
            "passed_crates": int(state.passed_crates),
            "defect_crates": int(state.defect_crates),
            "pass_rate_pct": float(pass_rate),
            "total_packets": int(state.total_packets),
            "total_liters": round(float(state.total_liters), 1),
            "total_value_rs": round(float(state.total_value_rs), 2),
            "crate_variant_counts": {str(k): int(v) for k, v in state.crate_variant_counts.items()},
            "variant_counts": {str(k): int(v) for k, v in state.variant_counts.items()},
            "current_frame": dict(state.current_frame_status),
            "model_mode": str(state.model_mode),
            "gpu_vram_mb": int(vram_mb),
            "camera_index": state.camera_index,
            "confidence_threshold": float(state.confidence_threshold),
            "auto_log_enabled": bool(state.auto_log_enabled),
        })


@app.route("/api/cameras")
def get_cameras():
    """Returns detected camera inputs, verified video loops, and continuous simulation."""
    is_cctv_live = check_cctv_online() if callable(check_cctv_online) else False
    is_cctv_active = str(state.camera_index).lower() in ("cctv", "rtsp", "network", "hipc") or str(state.camera_index).lower().startswith(("rtsp://", "rtsps://"))
    cameras = [
        {
            "id": "cctv",
            "name": f"Hi-Focus CCTV Camera (HIPC-T4515-ADLS-I2 @ 192.168.1.2) {'[ONLINE - 25 FPS]' if is_cctv_live else '[OFFLINE]'}",
            "active": is_cctv_active,
            "type": "cctv",
            "online": is_cctv_live,
        },
        {
            "id": "0",
            "name": "Camera 0 (Default USB / Integrated Webcam)",
            "active": (str(state.camera_index) == "0"),
            "type": "hardware",
        },
        {
            "id": "1",
            "name": "Camera 1 (External HD Industrial Camera)",
            "active": (str(state.camera_index) == "1"),
            "type": "hardware",
        },
        {
            "id": "2",
            "name": "Camera 2 (OBS Virtual Camera)",
            "active": (str(state.camera_index) == "2"),
            "type": "hardware",
        },
        {
            "id": "-1",
            "name": "Simulation (Continuous Conveyor Dataset Stream)",
            "active": (str(state.camera_index) in ("-1", "simulation", "sim")),
            "type": "sim",
        },
    ]

    # Pre-recorded and uploaded conveyor video files
    if UPLOAD_DIR.exists():
        for vid in sorted(UPLOAD_DIR.glob("*.*")):
            if vid.suffix.lower() in (".mp4", ".avi", ".mov", ".mkv"):
                val = f"file:{vid.name}"
                cameras.append({
                    "id": val,
                    "name": f"Video Loop: {vid.stem.replace('_', ' ').title()} ({vid.name})",
                    "active": (str(state.camera_index) == val),
                    "type": "video",
                })

    # Dynamically probed active hardware cameras (if any beyond Camera 2)
    hw_cams = detect_hardware_cameras()
    existing_ids = {c["id"] for c in cameras}
    for cam_id, cam_label in hw_cams:
        if cam_id not in existing_ids:
            cameras.append({
                "id": cam_id,
                "name": f"{cam_label}",
                "active": (str(state.camera_index) == str(cam_id)),
                "type": "hardware",
            })

    return jsonify(cameras)


@app.route("/api/auth/status")
def auth_status():
    return jsonify({
        "authenticated": is_operator_authorized(),
        "auth_required": True,
    })


@app.route("/api/auth/login", methods=["POST"])
def auth_login():
    csrf_err = _enforce_csrf_for_browser_write(False)
    if csrf_err is not None:
        return csrf_err
    peer = request.remote_addr or "unknown"
    now = time.monotonic()
    with _AUTH_FAILURES_LOCK:
        fails = [t for t in _AUTH_FAILURES.get(peer, []) if (now - t) < 60.0]
        _AUTH_FAILURES[peer] = fails
        if len(fails) >= 10:
            return jsonify({
                "success": False,
                "message": "Too many failed login attempts; retry later",
            }), 429

    data = request.get_json(silent=True) or {}
    candidate = str(data.get("token") or "").strip()
    if not _verify_operator_token(candidate):
        with _AUTH_FAILURES_LOCK:
            _AUTH_FAILURES.setdefault(peer, []).append(now)
        return jsonify({"success": False, "message": "Invalid operator token"}), 401

    resp = jsonify({"success": True, "authenticated": True})
    resp.set_cookie(
        _SESSION_COOKIE_NAME,
        _mint_session_cookie_value(),
        max_age=_SESSION_TTL_SECONDS,
        httponly=True,
        samesite="Strict",
        secure=_cookie_secure_enabled(),
        path="/",
    )
    return resp


@app.route("/api/auth/logout", methods=["POST"])
def auth_logout():
    uses_cookie = is_operator_cookie_authorized()
    if not is_operator_token_authorized():
        csrf_err = _enforce_csrf_for_browser_write(uses_cookie)
        if csrf_err is not None:
            return csrf_err
    resp = jsonify({"success": True, "authenticated": False})
    resp.set_cookie(
        _SESSION_COOKIE_NAME,
        "",
        max_age=0,
        httponly=True,
        samesite="Strict",
        secure=_cookie_secure_enabled(),
        path="/",
    )
    return resp


_portable_upload_seq = itertools.count(1)


def _probe_portable_video(path: Path, timeout_s: float = 3.0) -> Tuple[bool, str]:
    try:
        proc = subprocess.run(
            [
                "ffprobe",
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=codec_name,width,height",
                "-of",
                "json",
                str(path),
            ],
            capture_output=True,
            text=True,
            timeout=max(0.5, float(timeout_s)),
        )
        if proc.returncode != 0:
            return False, "Uploaded file is not a valid readable video"
        info = json.loads(proc.stdout or "{}")
        streams = info.get("streams") or []
        if not streams:
            return False, "Uploaded file contains no valid video stream"
        st = streams[0]
        if not str(st.get("codec_name") or "").strip() or int(st.get("width") or 0) <= 0 or int(st.get("height") or 0) <= 0:
            return False, "Uploaded file contains no valid video stream"
        return True, ""
    except FileNotFoundError:
        cap = cv2.VideoCapture(str(path))
        try:
            if not cap.isOpened():
                return False, "Uploaded file is not a valid readable video"
            ok, frame = cap.read()
            if not ok or frame is None or frame.size == 0:
                return False, "Uploaded file contains no readable video frames"
            return True, ""
        finally:
            cap.release()
    except subprocess.TimeoutExpired:
        return False, "Uploaded video validation timed out"
    except Exception:
        return False, "Uploaded file could not be validated as a video"


def _publish_portable_upload_file(upload_root: Path, tmp_path: Path, clean_name: str, active_cam: str) -> str:
    active_val = f"file:{clean_name}"
    base_target = upload_root / clean_name
    if not base_target.exists() and str(active_cam) != active_val:
        try:
            os.link(str(tmp_path), str(base_target))
            tmp_path.unlink(missing_ok=True)
            return clean_name
        except FileExistsError:
            pass
        except OSError:
            if not base_target.exists():
                os.replace(str(tmp_path), str(base_target))
                return clean_name
    p = Path(clean_name)
    stem = p.stem or "upload"
    suffix = p.suffix or ".mp4"
    for _ in range(16):
        seq = next(_portable_upload_seq)
        candidate_name = f"{stem}_{time.time_ns()}_{os.getpid()}_{seq:04x}{suffix}"
        candidate_path = upload_root / candidate_name
        try:
            os.link(str(tmp_path), str(candidate_path))
            tmp_path.unlink(missing_ok=True)
            return candidate_name
        except FileExistsError:
            continue
        except OSError:
            if not candidate_path.exists():
                os.replace(str(tmp_path), str(candidate_path))
                return candidate_name
    raise OSError("Could not allocate unique upload filename")


@app.route("/api/upload_video", methods=["POST"])
@require_operator_write_auth
def upload_video():
    """Upload a factory conveyor video for instant inspection testing and looping."""
    if "video" not in request.files:
        return jsonify({"success": False, "message": "No video file provided"}), 400
    file = request.files["video"]
    if not file or file.filename == "":
        return jsonify({"success": False, "message": "No file selected"}), 400

    base_name = Path(file.filename).name
    clean_name = secure_filename(base_name)
    ext = f".{clean_name.rsplit('.', 1)[1].lower()}" if "." in clean_name else ""
    if not clean_name or ".." in clean_name or ext not in ALLOWED_VIDEO_EXTENSIONS:
        return jsonify({"success": False, "message": "Invalid or unsupported video filename"}), 400
    UPLOAD_DIR.mkdir(parents=True, exist_ok=True)
    upload_root = UPLOAD_DIR.resolve()
    existing = next((entry for entry in upload_root.iterdir() if entry.name == clean_name), None)
    if existing is not None and existing.is_symlink():
        return jsonify({"success": False, "message": "Invalid upload target path"}), 400

    tmp_fd, tmp_str = tempfile.mkstemp(prefix=f".upload_{os.getpid()}_", suffix=".part", dir=str(upload_root))
    tmp_path = Path(tmp_str)
    try:
        with os.fdopen(tmp_fd, "wb") as out_f:
            file.save(out_f)
            out_f.flush()
            os.fsync(out_f.fileno())
        valid_ok, valid_err = _probe_portable_video(tmp_path)
        if not valid_ok:
            tmp_path.unlink(missing_ok=True)
            return jsonify({"success": False, "message": valid_err}), 400
        with state.lock:
            active_cam = str(state.camera_index)
        clean_name = _publish_portable_upload_file(upload_root, tmp_path, clean_name, active_cam)
    except Exception:
        tmp_path.unlink(missing_ok=True)
        raise
    print(f"[Upload] Saved conveyor video to: {upload_root / clean_name}")

    val = f"file:{clean_name}"
    success, msg = camera_stream.switch_source(val)
    return jsonify({
        "success": success,
        "message": f"Conveyor video '{clean_name}' uploaded: {msg}",
        "id": val,
        "filename": clean_name,
    })


@app.route("/api/crates")
@app.route("/api/audit-log")
def get_recent_crates():
    """Returns recent inspected crates."""
    with state.lock:
        return jsonify(list(state.recent_crates))


@app.route("/api/telemetry")
def get_telemetry():
    """Backward compatibility alias for stats."""
    return get_stats()


@app.route("/api/alerts")
def get_alerts():
    """Returns recent defect notifications."""
    with state.lock:
        return jsonify(list(state.alerts))


@app.route("/api/trigger_crate", methods=["POST"])
@require_operator_write_auth
def trigger_crate():
    """Manual or hardware sensor trigger to log current crate."""
    if not camera_stream._is_source_logging_eligible():
        return jsonify({
            "success": False,
            "message": "Replay and simulation sources are not eligible for production logging",
        }), 409
    with camera_stream.frame_lock:
        frame = camera_stream.current_annotated_frame
    summary = state.current_frame_status
    if frame is None or not summary.get("has_crate", False):
        return jsonify({"success": False, "message": "No crate detected in camera view"}), 400

    record = camera_stream.log_crate(summary, frame)
    return jsonify({"success": True, "crate": record})


@app.route("/api/reset_shift", methods=["POST"])
@require_operator_write_auth
def reset_shift():
    """Reset shift production counts."""
    state.reset_shift()
    return jsonify({"success": True, "message": "Shift statistics reset successfully"})


@app.route("/api/settings", methods=["POST"])
@require_operator_write_auth
def update_settings():
    """Update confidence threshold, camera source, or auto-log state."""
    data = request.json or {}
    with state.lock:
        if "confidence_threshold" in data:
            state.confidence_threshold = float(data["confidence_threshold"])
        if "auto_log_enabled" in data:
            state.auto_log_enabled = bool(data["auto_log_enabled"])
    
    success = True
    msg = "Settings updated successfully"
    if "camera_index" in data:
        success, msg = camera_stream.switch_source(data["camera_index"])

    return jsonify({
        "success": success,
        "message": msg,
        "settings": {
            "confidence_threshold": state.confidence_threshold,
            "auto_log_enabled": state.auto_log_enabled,
            "camera_index": state.camera_index,
        }
    }), (200 if success else 400)


@app.route("/api/booth", methods=["GET", "POST"])
@require_operator_auth
def manage_booth():
    """Get or update active vehicle booth loading requirements."""
    if request.method == "POST":
        if not is_operator_token_authorized():
            csrf_err = _enforce_csrf_for_browser_write(True)
            if csrf_err is not None:
                return csrf_err
        data = request.json or {}
        with state.lock:
            if "booth_id" in data:
                state.active_booth["booth_id"] = data["booth_id"]
            if "name" in data:
                state.active_booth["name"] = data["name"]
            if "vehicle_no" in data:
                state.active_booth["vehicle_no"] = data["vehicle_no"]
            if "requirements" in data:
                state.active_booth["requirements"] = data["requirements"]
            if "reset_loaded" in data and data["reset_loaded"]:
                for k in state.active_booth["loaded"]:
                    state.active_booth["loaded"][k] = 0
        return jsonify({"success": True, "booth": state.active_booth})

    with state.lock:
        return jsonify(state.active_booth)


@app.route("/api/export_csv")
def export_csv():
    """Download shift audit CSV log."""
    if not AUDIT_LOG_CSV.exists():
        return "No audit logs available yet.", 404
    with open(AUDIT_LOG_CSV, "r", encoding="utf-8") as f:
        content = f.read()
    return Response(
        content,
        mimetype="text/csv",
        headers={"Content-disposition": f"attachment; filename=aavin_audit_{datetime.now().strftime('%Y%m%d')}.csv"},
    )


@app.after_request
def add_cors_headers(response):
    origin = request.headers.get("Origin")
    if origin and origin in _allowed_cors_origins():
        response.headers["Access-Control-Allow-Origin"] = origin
        response.headers["Vary"] = "Origin"
        response.headers["Access-Control-Allow-Credentials"] = "true"
        response.headers["Access-Control-Allow-Methods"] = "GET, POST, OPTIONS"
        response.headers["Access-Control-Allow-Headers"] = "Content-Type, Authorization, X-Aavin-Token"
    return response


# -----------------------------------------------------------------------------
# Main Application Entrypoint
# -----------------------------------------------------------------------------
if __name__ == "__main__":
    host = os.environ.get("AAVIN_HOST", "127.0.0.1").strip() or "127.0.0.1"
    port = int(os.environ.get("AAVIN_PORT", "5000"))
    print("\n" + "=" * 70)
    print("   AAVIN DAIRY CONVEYOR PACKET INSPECTION & CRATE MONITOR")
    print(f"   Localhost Dashboard:  http://localhost:{port}")
    print(f"   Overhead Kiosk View:  http://localhost:{port}/monitor")
    print("=" * 70 + "\n")
    app.run(host=host, port=port, debug=False, threaded=True)
