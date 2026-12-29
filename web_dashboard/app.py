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
os.environ["PYTORCH_CUDA_ALLOC_CONF"] = "expandable_segments:True"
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
import queue
import re
import secrets
import shutil
import sqlite3
import subprocess
import tempfile
import threading
import time
from typing import Any, Dict, List, Optional, Tuple
from urllib.parse import urlsplit

SERVER_BOOT_ID = secrets.token_hex(16)
MAX_SSE_CLIENTS = max(4, int(os.environ.get("AAVIN_MAX_SSE_CLIENTS", str(max(6, (os.cpu_count() or 6))))))

import cv2
cv2.setNumThreads(int(_optimal_threads))

def _preload_nvidia_libs():
    """Ensure bundled CUDA 13 / cuDNN / cuBLAS / TensorRT libraries in the venv are discoverable."""
    try:
        import ctypes
        venv_site = Path(sys.prefix) / "lib" / f"python{sys.version_info.major}.{sys.version_info.minor}" / "site-packages"
        for pattern in ("nvidia/*/lib", "tensorrt*", "tensorrt*/*"):
            for nd in venv_site.glob(pattern):
                if nd.is_dir():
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

from flask import Flask, Response, abort, jsonify, render_template, request, send_from_directory, stream_with_context
from werkzeug.utils import secure_filename
import numpy as np
from PIL import Image
from scipy.optimize import linear_sum_assignment

# Initialize Flask App
app = Flask(__name__, template_folder="templates", static_folder="static")
app.config["SEND_FILE_MAX_AGE_DEFAULT"] = 3600
app.config["MAX_CONTENT_LENGTH"] = 512 * 1024 * 1024

APP_VERSION = os.environ.get("AAVIN_VERSION", "2.0.0-phase1")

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
_RUNNING_UNDER_PYTEST = (
    "pytest" in sys.modules
    or "PYTEST_CURRENT_TEST" in os.environ
    or "PYTEST_VERSION" in os.environ
)
if _RUNNING_UNDER_PYTEST and "AAVIN_DATA_DIR" not in os.environ and os.environ.get("AAVIN_ALLOW_PROD_DB_IN_TESTS") != "1":
    import atexit as _atexit
    import tempfile as _tempfile

    _pytest_data_dir = _tempfile.TemporaryDirectory(prefix="aavin_app_pytest_")
    _atexit.register(_pytest_data_dir.cleanup)
    os.environ["AAVIN_DATA_DIR"] = _pytest_data_dir.name
    os.environ.setdefault("AAVIN_DISABLE_CAPTURE_START", "1")

DATA_DIR = Path(os.environ.get("AAVIN_DATA_DIR", BASE_DIR))
SNAPSHOT_DIR = DATA_DIR / "snapshots"
SNAPSHOT_DIR.mkdir(parents=True, exist_ok=True)
UPLOAD_DIR = DATA_DIR / "uploads"
UPLOAD_DIR.mkdir(parents=True, exist_ok=True)
FRONTEND_DIST = Path(os.environ.get("AAVIN_FRONTEND_DIST", BASE_DIR / "frontend" / "dist"))
AUDIT_LOG_CSV = DATA_DIR / "aavin_production_audit.csv"
LOGS_DIR = DATA_DIR / "logs"
LOGS_DIR.mkdir(parents=True, exist_ok=True)
DB_PATH = DATA_DIR / "aavin_production.db"


def _is_isolated_data_dir() -> bool:
    prod_dir = (ROOT_DIR / "web_dashboard").resolve()
    curr_dir = Path(os.environ.get("AAVIN_DATA_DIR", str(DATA_DIR))).resolve()
    return curr_dir != prod_dir and not curr_dir.is_relative_to(prod_dir)


def _allow_isolated_replay_persistence() -> bool:
    requested = os.environ.get("AAVIN_ALLOW_REPLAY_PERSISTENCE", "0").strip().lower() in ("1", "true", "yes")
    if not requested:
        return False
    if not _is_isolated_data_dir():
        print("[SECURITY] Ignoring AAVIN_ALLOW_REPLAY_PERSISTENCE on production data directory")
        return False
    return True

ALLOWED_VIDEO_EXTENSIONS = {".mp4", ".avi", ".mov", ".mkv", ".webm", ".ts", ".m4v"}
MIN_FREE_DISK_BYTES = int(os.environ.get("AAVIN_MIN_FREE_DISK_BYTES", str(2 * 1024 * 1024 * 1024)))
MAX_UPLOAD_DIR_BYTES = int(os.environ.get("AAVIN_MAX_UPLOAD_DIR_BYTES", str(4 * 1024 * 1024 * 1024)))
MAX_UPLOAD_BYTES = 512 * 1024 * 1024
_SESSION_COOKIE_NAME = "aavin_session"
_SESSION_TTL_SECONDS = 12 * 3600
_AUTH_FAILURES_LOCK = threading.Lock()
_AUTH_FAILURES: Dict[str, List[float]] = {}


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


def should_allow_tta(processed_frame_idx: int) -> bool:
    """Zero-based processed-frame TTA schedule aligned with Rust pipeline parity."""
    return (int(processed_frame_idx) % 2) == 0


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

sys.path.insert(0, str(BASE_DIR))
from db import DataDirLock, InspectionOutbox, ProductionDB
from performance import BoundGpuInference, CapturedFrame, LatestFrame, PipelineTimings, read_bgr_frame
from shift_logs import (
    append_crate_to_shift_log,
    build_logs_hierarchy,
    classify_shift,
    read_shift_folder_records,
    resolve_shift_csv_path,
    sync_db_crates_to_folders,
)
_DATA_DIR_LOCK = DataDirLock.acquire(DATA_DIR)
db = ProductionDB(DB_PATH)
outbox = InspectionOutbox(DATA_DIR)
try:
    sync_db_crates_to_folders(LOGS_DIR, db)
except Exception as e:
    print(f"[Shift Logs Sync Note]: {e}")
pipeline_timings = PipelineTimings()
audit_csv_lock = threading.Lock()


class InspectionWriter:
    """Drain durable auto exits independently of capture. Manual saves wait for evidence."""

    def __init__(
        self,
        snapshot_dir: Path,
        max_age_days: int = 7,
        max_bytes: int = 5 * 1024 * 1024 * 1024,
    ):
        self.snapshot_dir = Path(snapshot_dir)
        self.snapshot_dir.mkdir(parents=True, exist_ok=True)
        self.max_age_s = max_age_days * 86400
        self.max_bytes = max_bytes
        self.stopped = threading.Event()
        self.failed = False
        self.failures = 0
        self._writes_since_prune = 0
        self.thread = None
        self._lock = threading.Lock()
        self._cleanup_abandoned_partials()

    def _cleanup_abandoned_partials(self) -> None:
        try:
            for p in self.snapshot_dir.glob("*.partial"):
                try:
                    p.unlink(missing_ok=True)
                except OSError:
                    pass
        except OSError:
            pass

    def start(self, stream):
        self.thread = threading.Thread(target=self._worker, args=(stream,), daemon=True, name="InspectionWriter")
        self.thread.start()

    def _publish_jpeg_pair(self, crate_id: str, snap_jpeg: bytes, thumb_jpeg: bytes) -> None:
        if shutil.disk_usage(self.snapshot_dir).free < 500 * 1024 * 1024:
            raise OSError("snapshot disk reserve reached")
        snap_path = self.snapshot_dir / f"crate_{crate_id}.jpg"
        thumb_path = self.snapshot_dir / f"thumb_{crate_id}.jpg"
        snap_partial = snap_path.with_suffix(".jpg.partial")
        thumb_partial = thumb_path.with_suffix(".jpg.partial")
        snap_existed = snap_path.exists()
        thumb_existed = thumb_path.exists()
        snap_renamed = False
        thumb_renamed = False
        try:
            for partial_path, payload in ((snap_partial, snap_jpeg), (thumb_partial, thumb_jpeg)):
                partial_path.unlink(missing_ok=True)
                with partial_path.open("xb") as f:
                    f.write(payload)
                    f.flush()
                    os.fsync(f.fileno())
            snap_partial.replace(snap_path)
            snap_renamed = True
            thumb_partial.replace(thumb_path)
            thumb_renamed = True
            if os.name == "posix":
                fd = os.open(self.snapshot_dir, os.O_RDONLY)
                try:
                    os.fsync(fd)
                finally:
                    os.close(fd)
        except Exception:
            if snap_renamed and not thumb_renamed and not snap_existed:
                snap_path.unlink(missing_ok=True)
            if thumb_renamed and not snap_renamed and not thumb_existed:
                thumb_path.unlink(missing_ok=True)
            raise
        finally:
            snap_partial.unlink(missing_ok=True)
            thumb_partial.unlink(missing_ok=True)

        self._writes_since_prune += 1
        if self._writes_since_prune >= 25:
            self._writes_since_prune = 0
            self._prune_old_files()

    def save(self, crate_id, frame):
        with self._lock:
            th_h = max(1, int(frame.shape[0] * (160 / frame.shape[1])))
            thumb = cv2.resize(frame, (160, th_h), interpolation=cv2.INTER_AREA)
            ok_s, enc_s = cv2.imencode(".jpg", frame, [cv2.IMWRITE_JPEG_QUALITY, 95])
            ok_t, enc_t = cv2.imencode(".jpg", thumb, [cv2.IMWRITE_JPEG_QUALITY, 80])
            if not ok_s or not ok_t:
                raise OSError("JPEG encoding failed")
            self._publish_jpeg_pair(crate_id, bytes(enc_s), bytes(enc_t))

    def save_precompressed(self, crate_id: str, snap_jpeg: bytes, thumb_jpeg: bytes) -> None:
        from db import InspectionOutbox
        if not InspectionOutbox.is_valid_jpeg_bytes(snap_jpeg) or not InspectionOutbox.is_valid_jpeg_bytes(thumb_jpeg):
            raise OSError(f"invalid precompressed JPEG evidence for {crate_id}")
        with self._lock:
            self._publish_jpeg_pair(crate_id, snap_jpeg, thumb_jpeg)

    @staticmethod
    def _pair_key(path: Path) -> str:
        name = path.name
        if name.startswith("crate_") and name.endswith(".jpg"):
            return f"pair:{name[len('crate_'):-4]}"
        if name.startswith("thumb_") and name.endswith(".jpg"):
            return f"pair:{name[len('thumb_'):-4]}"
        return f"file:{name}"

    def _prune_old_files(self) -> None:
        try:
            now = time.time()
            groups: Dict[str, List[tuple]] = {}
            total_size = 0
            for p in self.snapshot_dir.glob("*.jpg"):
                try:
                    st = p.stat()
                except OSError:
                    continue
                if (now - st.st_mtime) > self.max_age_s:
                    key = self._pair_key(p)
                    for member in self._pair_paths(key, p):
                        member.unlink(missing_ok=True)
                    continue
                key = self._pair_key(p)
                groups.setdefault(key, []).append((st.st_mtime, st.st_size, p))
                total_size += st.st_size
            if total_size > self.max_bytes:
                ordered = sorted(
                    groups.values(),
                    key=lambda entries: min(item[0] for item in entries),
                )
                for entries in ordered:
                    if total_size <= self.max_bytes * 0.85:
                        break
                    for _mtime, sz, p in entries:
                        p.unlink(missing_ok=True)
                        total_size -= sz
        except Exception as e:
            print(f"[Snapshot Prune Note]: {e}")

    def _pair_paths(self, pair_key: str, fallback: Path) -> List[Path]:
        if pair_key.startswith("pair:"):
            stem = pair_key[5:]
            return [self.snapshot_dir / f"crate_{stem}.jpg", self.snapshot_dir / f"thumb_{stem}.jpg"]
        return [fallback]

    def drain_one(self, stream):
        from db import CompressedJpegPayload
        item = outbox.next_valid_or_quarantine()
        if item is None:
            return False
        crate_id, shift_id, observed, record, w, h, evidence = item
        if not db.get_crates_by_ids([crate_id]):
            if shift_id != state.shift_id:
                raise ValueError("pending inspection belongs to a different shift")
            if isinstance(evidence, CompressedJpegPayload):
                self.save_precompressed(crate_id, evidence.snap_jpeg, evidence.thumb_jpeg)
            elif isinstance(evidence, (bytes, bytearray, memoryview)):
                self.save(crate_id, np.frombuffer(evidence, dtype=np.uint8).reshape(h, w, 3))
            elif record.get("snapshot_url") or record.get("thumbnail_url"):
                snap_p = self.snapshot_dir / f"crate_{crate_id}.jpg"
                thumb_p = self.snapshot_dir / f"thumb_{crate_id}.jpg"
                if not snap_p.is_file() or not thumb_p.is_file():
                    raise OSError(f"promised snapshot evidence missing for {crate_id}")
            stream._commit_crate(record, datetime.fromisoformat(observed).astimezone())
        outbox.acknowledge(crate_id)
        return True

    def _worker(self, stream):
        while not self.stopped.is_set():
            if not outbox.depth:
                self.stopped.wait(0.05)
                continue
            try:
                self.drain_one(stream)
                self.failed = False
            except Exception as exc:
                self.failed = True
                self.failures += 1
                print(f"[Inspection retained for retry] {exc}")
                self.stopped.wait(1.0)

    def stop(self):
        self.stopped.set()
        if self.thread is not None:
            self.thread.join(timeout=2.0)


snapshot_writer = InspectionWriter(SNAPSHOT_DIR)

try:
    from flask_compress import Compress
    Compress(app)
except Exception as e:
    print(f"[Compress Init Note]: {e}")

# Import Conveyor Tracking & Motion Detector Engine
sys.path.insert(0, str(ROOT_DIR / "scripts"))
try:
    from conveyor_crate_tracker import ConveyorMotionDetector, ConveyorState
except Exception as e:
    print(f"[Conveyor Tracker Import Note]: {e}")
    ConveyorMotionDetector = None
    ConveyorState = None

# Import Hi-Focus CCTV RTSP Streaming Engine
sys.path.insert(0, str(Path(__file__).resolve().parent))
try:
    from cctv_stream import GstRTSPReader, check_cctv_online, DEFAULT_CCTV_RTSP, has_cctv_credentials, mask_rtsp_url
except Exception as e:
    print(f"[CCTV Stream Import Note]: {e}")
    GstRTSPReader = None
    check_cctv_online = lambda *args, **kwargs: False
    DEFAULT_CCTV_RTSP = ""
    def has_cctv_credentials(url: str = "") -> bool:
        return False
    def mask_rtsp_url(url: str) -> str:
        if url and url.lower().startswith(("rtsp://", "rtsps://")):
            for sep in ("?", "#"):
                if sep in url:
                    url = url.split(sep, 1)[0]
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
        self.settings_update_lock = threading.Lock()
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
            "capture_fps": 0.0,
            "inference_fps": 0.0,
            "encode_fps": 0.0,
            "stream_fps": 0.0,
            "frame_age_ms": 0.0,
            "pipeline_status": "INIT",
            "decode_mode": "UNKNOWN",
            "stream_subscribers": 0,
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
            self.camera_index = mask_rtsp_url(env_cam)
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
        self.strict_counting = os.environ.get("AAVIN_STRICT_COUNTING", "0").strip().lower() in ("1", "true", "yes")
        self.error_correction_enabled = os.environ.get("AAVIN_ERROR_CORRECTION", "1").strip().lower() not in ("0", "false", "no")
        try:
            roi_env = float(os.environ.get("AAVIN_ROI_MARGIN", "0.20"))
        except ValueError:
            roi_env = 0.20
        self.roi_margin = max(0.08, min(0.35, roi_env if np.isfinite(roi_env) else 0.20))
        cfg_axis = os.environ.get("AAVIN_CONVEYOR_AXIS", "auto").strip().lower()
        self.conveyor_axis = cfg_axis if cfg_axis in ("horizontal", "vertical", "auto") else "auto"
        cfg_dir = os.environ.get("AAVIN_BELT_DIRECTION", "auto").strip().lower()
        self.belt_direction = cfg_dir if cfg_dir in ("auto", "ltr", "rtl", "ttb", "btt") else "auto"
        self.shift_id: Optional[int] = None
        self.shift_epoch: int = 0
        self.settings_revision: int = 0
        self.hydrated: bool = False

        # Hydrate persisted shift, recent crates, alerts, booth state, and toggles atomically from SQLite WAL.
        # Never invent a fallback shift ID or leave partial state if hydration fails.
        saved_ec = db.get_setting("error_correction_enabled")
        saved_strict = db.get_setting("strict_counting")
        saved_roi = db.get_setting("roi_margin")
        saved_shift = db.get_or_create_active_shift(self.crate_variant_counts, self.variant_counts)
        shift_id = int(saved_shift["shift_id"])
        recent_crates = list(db.get_recent_crates(shift_id, limit=50))
        recent_alerts = list(db.get_recent_alerts(shift_id, limit=40))
        saved_booth = db.get_or_init_booth(self.active_booth)

        if saved_ec is not None:
            self.error_correction_enabled = saved_ec.strip().lower() not in ("0", "false", "no")
        if saved_strict is not None:
            self.strict_counting = saved_strict.strip().lower() in ("1", "true", "yes")
        if saved_roi is not None:
            try:
                rv = float(saved_roi)
                if np.isfinite(rv):
                    self.roi_margin = max(0.08, min(0.35, rv))
            except ValueError:
                pass
        self.shift_id = shift_id
        self.shift_start = datetime.fromisoformat(saved_shift["started_at"])
        self.total_crates = saved_shift["total_crates"]
        self.passed_crates = saved_shift["passed_crates"]
        self.defect_crates = saved_shift["defect_crates"]
        self.total_packets = saved_shift["total_packets"]
        self.total_liters = saved_shift["total_liters"]
        self.total_value_rs = saved_shift["total_value_rs"]
        self.crate_variant_counts.update(saved_shift.get("crate_variant_counts", {}))
        self.variant_counts.update(saved_shift.get("variant_counts", {}))
        self.recent_crates.extend(recent_crates)
        self.alerts.extend(recent_alerts)
        self.active_booth.update(saved_booth)
        self.hydrated = True

    def reset_shift(self):
        with self.lock:
            if not getattr(self, "hydrated", False) or self.shift_id is None:
                raise sqlite3.OperationalError("Database state is not hydrated; refusing shift reset")
            zero_cv = {k: 0 for k in self.crate_variant_counts}
            zero_v = {k: 0 for k in self.variant_counts}
            new_shift = db.start_new_shift(zero_cv, zero_v)
            self.shift_epoch += 1
            self.shift_id = int(new_shift["shift_id"])
            self.shift_start = datetime.fromisoformat(new_shift["started_at"])
            self.total_crates = 0
            self.passed_crates = 0
            self.defect_crates = 0
            self.total_packets = 0
            self.total_liters = 0.0
            self.total_value_rs = 0.0
            self.crate_variant_counts = zero_cv
            self.variant_counts = zero_v
            self.recent_crates.clear()
            self.alerts.clear()
        self.add_alert("Shift statistics have been reset.", "info")
        try:
            sse_broker.publish("reset", {"timestamp": datetime.now().strftime("%H:%M:%S")})
        except Exception:
            pass

    def add_alert(self, message: str, level: str = "warning", crate_id: Optional[str] = None):
        safe_message = mask_rtsp_url(str(message))
        alert_item = self.make_alert(safe_message, level, crate_id)
        with self.lock:
            self.alerts.appendleft(alert_item)
            sid = self.shift_id if getattr(self, "hydrated", False) else None
        if sid is not None:
            try:
                db.insert_alert(sid, alert_item)
            except Exception:
                pass
        try:
            sse_broker.publish("alert", alert_item)
        except Exception:
            pass


    @staticmethod
    def make_alert(message, level, crate_id):
        return {
            "id": f"ALT-{time.time_ns()}",
            "timestamp": datetime.now().strftime("%H:%M:%S"),
            "message": message,
            "level": level,
            "crate_id": crate_id or "N/A",
        }


class SSEBroker:
    """Thread-safe Server-Sent Events broker for real-time fan-out without polling."""
    def __init__(self):
        self.clients: List[queue.Queue] = []
        self.lock = threading.Lock()
        self._closed = False

    def subscribe(self) -> queue.Queue:
        q = queue.Queue(maxsize=32)
        with self.lock:
            if self._closed:
                q.put_nowait(None)
                return q
            self.clients.append(q)
        return q

    def unsubscribe(self, q: queue.Queue) -> None:
        with self.lock:
            if q in self.clients:
                self.clients.remove(q)

    def close(self) -> None:
        with self.lock:
            self._closed = True
            for q in list(self.clients):
                while True:
                    try:
                        q.put_nowait(None)
                        break
                    except queue.Full:
                        try:
                            q.get_nowait()
                        except queue.Empty:
                            break

    def reopen(self) -> None:
        with self.lock:
            self._closed = False

    def publish(self, event_type: str, data: Any) -> None:
        payload = f"event: {event_type}\ndata: {json.dumps(data)}\n\n"
        with self.lock:
            if self._closed:
                return
            for q in list(self.clients):
                try:
                    q.put_nowait(payload)
                except queue.Full:
                    # Drop the stale backlog and trigger EventSource rehydration.
                    self.clients.remove(q)
                    while True:
                        try:
                            q.get_nowait()
                        except queue.Empty:
                            break
                    q.put_nowait(None)


sse_broker = SSEBroker()
state = ProductionState()

# -----------------------------------------------------------------------------
# Cached GPU telemetry (never call CUDA on the 4 Hz UI path)
# -----------------------------------------------------------------------------
_vram_cache = {"ts": 0.0, "mb": 0}
_vram_lock = threading.Lock()


def get_gpu_vram_mb(force: bool = False) -> int:
    now = time.time()
    with _vram_lock:
        if not force and (now - _vram_cache["ts"]) < 2.0:
            return int(_vram_cache["mb"])
        mb = 0
        try:
            import torch

            if torch.cuda.is_available():
                mb = int(torch.cuda.memory_reserved(0) / (1024 * 1024))
        except Exception:
            mb = 0
        _vram_cache["ts"] = now
        _vram_cache["mb"] = mb
        return mb


def build_stats_payload() -> Dict[str, Any]:
    """Build the single compact snapshot shared by REST, SSE, and the kiosk."""
    vram_mb = get_gpu_vram_mb()
    quarantined_cnt = outbox.quarantined_count()
    unresolved_cnt = outbox.unresolved_count()
    with state.lock:
        pass_rate = (
            round((state.passed_crates / max(state.total_crates, 1)) * 100.0, 1)
            if state.total_crates > 0
            else 100.0
        )
        frame = dict(state.current_frame_status)
        frame.pop("exited_crates", None)
        if camera_stream.last_capture_at is not None:
            age_ms = round(max(0.0, (time.perf_counter() - camera_stream.last_capture_at) * 1000.0), 1)
            frame["frame_age_ms"] = age_ms
        else:
            age_ms = float(frame.get("frame_age_ms", 0.0))
        pipe_status = str(frame.get("pipeline_status", "STANDBY"))
        persistence_ok = (
            getattr(state, "hydrated", False)
            and state.shift_id is not None
            and not snapshot_writer.failed
            and camera_stream.pending_retry is None
            and quarantined_cnt == 0
            and unresolved_cnt == 0
        )
        cap = getattr(outbox, "CAPACITY", 128)
        journal_paused = bool(outbox.depth >= cap or camera_stream.pending_retry is not None)
        counting_active = bool(
            persistence_ok
            and pipe_status in ("LIVE", "SIM", "REPLAY")
            and not frame.get("is_stalled")
            and age_ms <= 5000.0
        )
        payload = {
            "shift_start": state.shift_start.strftime("%Y-%m-%d %H:%M:%S"),
            "server_time": datetime.now().strftime("%Y-%m-%d %H:%M:%S"),
            "current_shift": classify_shift().to_dict(),
            "total_crates": int(state.total_crates),
            "passed_crates": int(state.passed_crates),
            "defect_crates": int(state.defect_crates),
            "pass_rate_pct": float(pass_rate),
            "total_packets": int(state.total_packets),
            "total_liters": round(float(state.total_liters), 1),
            "total_value_rs": round(float(state.total_value_rs), 2),
            "crate_variant_counts": {str(k): int(v) for k, v in state.crate_variant_counts.items()},
            "variant_counts": {str(k): int(v) for k, v in state.variant_counts.items()},
            "current_frame": frame,
            "model_mode": str(state.model_mode),
            "gpu_vram_mb": int(vram_mb),
            "gpu_total_mb": 8192,
            "gpu_name": "NVIDIA GeForce RTX 3050",
            "camera_index": mask_rtsp_url(str(state.camera_index)),
            "confidence_threshold": float(state.confidence_threshold),
            "auto_log_enabled": bool(state.auto_log_enabled),
            "strict_counting": bool(state.strict_counting),
            "error_correction_enabled": bool(state.error_correction_enabled),
            "effective_error_correction": bool(state.error_correction_enabled and not state.strict_counting),
            "settings_revision": int(getattr(state, "settings_revision", 0)),
            "persistence_ok": persistence_ok,
            "pending_inspections": outbox.depth,
            "journal_blocked": journal_paused,
            "journal_paused": journal_paused,
            "quarantined_outbox_count": quarantined_cnt,
            "unresolved_exits": unresolved_cnt,
            "counting_active": counting_active,
            "ready": bool(counting_active),
            "source_frame_id": frame.get("source_frame_id"),
            "app_version": APP_VERSION,
        }
    return payload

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
        self.latency_history: deque = deque(maxlen=120)
        self.provider = "unavailable"
        self.gpu_pipeline = "legacy"
        self.bound_inference = None
        self.initialize()

    def record_latency(self, latency_ms: float) -> None:
        self.latency_history.append(float(latency_ms))

    def get_latency_percentiles(self) -> Tuple[float, float]:
        if not self.latency_history:
            return 0.0, 0.0
        arr = np.asarray(self.latency_history.copy(), dtype=np.float32)
        return round(float(np.percentile(arr, 50)), 2), round(float(np.percentile(arr, 95)), 2)

    def _set_ort_session(self, session):
        self.ort_session = session
        self.provider = session.get_providers()[0]
        input_spec = session.get_inputs()[0]
        self.input_name = input_spec.name
        _, _, self.in_h, self.in_w = input_spec.shape
        self.output_names = [output.name for output in session.get_outputs()]
        self.boxes_index = next((i for i, name in enumerate(self.output_names) if "dets" in name), 0)
        self.logits_index = next((i for i, name in enumerate(self.output_names) if "labels" in name), 1)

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
        import torch

        # 1. Try TensorRT FP16 Engine (cached in model/trt_cache) when libnvinfer is available
        if onnx_path is not None and os.environ.get("AAVIN_DISABLE_TRT", "0") != "1":
            try:
                import ctypes
                ctypes.CDLL("libnvinfer.so.10")
                import onnxruntime as ort
                if "TensorrtExecutionProvider" in ort.get_available_providers() and torch.cuda.is_available():
                    requested = os.environ.get("AAVIN_GPU_PIPELINE", "bound").lower()
                    modes = (requested, "legacy") if requested in ("bound", "graph") else ("legacy",)
                    for mode in modes:
                        try:
                            self._initialize_tensorrt(ort, torch, onnx_path, mode)
                            return
                        except Exception as e:
                            print(f"[AI] TensorRT {mode} initialization note: {e}")
                            self.bound_inference = None
                            self.ort_session = None
                            self.provider = "unavailable"
            except Exception as e:
                print(f"[AI] TensorRT FP16 initialization note: {e}")

        # 2. Try PyTorch GPU FP16
        try:
            import torch
            if torch.cuda.is_available() and pth_path is not None and pth_path.exists():
                gpu_name = torch.cuda.get_device_name(0)
                print(f"[AI] Initializing PyTorch GPU Engine on {gpu_name} with {pth_path.name}...")
                from rfdetr import RFDETRNano
                self.pt_model = RFDETRNano(num_classes=7, pretrain_weights=str(pth_path), device="cuda")
                self.pt_model.inference(dtype=torch.float16)
                self.is_pytorch = True
                self.provider = "PyTorch CUDA"
                state.model_mode = f"🟢 GPU: {gpu_name} (FP16)"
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

        # 3. Fallback to ONNX (CUDA / CPU)
        try:
            import onnxruntime as ort
            if onnx_path is not None and onnx_path.exists():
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
                self._set_ort_session(ort.InferenceSession(str(onnx_path), sess_options=sess_options, providers=selected))
                self.is_pytorch = False
                state.model_mode = f"🟢 ONNX GPU ({self.provider})" if "CUDA" in self.provider else f"ONNX ({self.provider})"
                print(f"[AI] ONNX Engine Ready via {self.provider} ({onnx_path.parent.name})!")
                return
        except Exception as e:
            print(f"[AI] ONNX initialization note: {e}")

        print("[AI WARNING] No model loaded. Simulation mode active.")

    def _initialize_tensorrt(self, ort, torch, onnx_path, mode):
        cache_dir = Path(os.environ.get("AAVIN_TRT_CACHE_DIR", ROOT_DIR / "model" / "trt_cache"))
        cache_dir.mkdir(parents=True, exist_ok=True)
        options = ort.SessionOptions()
        options.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
        options.intra_op_num_threads = 1
        options.inter_op_num_threads = 1
        options.add_session_config_entry("session.intra_op.allow_spinning", "0")
        options.add_session_config_entry("session.inter_op.allow_spinning", "0")
        trt_options = {
            "device_id": 0,
            "trt_fp16_enable": True,
            "trt_engine_cache_enable": True,
            "trt_engine_cache_path": str(cache_dir),
            "trt_timing_cache_enable": True,
            "trt_timing_cache_path": str(cache_dir),
        }
        cuda_options = {
            "device_id": 0,
            "arena_extend_strategy": "kNextPowerOfTwo",
            "gpu_mem_limit": 4 * 1024 * 1024 * 1024,
        }
        stream = None
        if mode != "legacy":
            stream = torch.cuda.Stream(device=0)
            trt_options["user_compute_stream"] = str(stream.cuda_stream)
            cuda_options["user_compute_stream"] = str(stream.cuda_stream)
            trt_options["trt_cuda_graph_enable"] = mode == "graph"
        sess = ort.InferenceSession(
            str(onnx_path), sess_options=options,
            providers=[("TensorrtExecutionProvider", trt_options), ("CUDAExecutionProvider", cuda_options)],
        )
        if sess.get_providers()[0] != "TensorrtExecutionProvider":
            raise RuntimeError(f"TensorRT unavailable, initialized {sess.get_providers()}")
        self._set_ort_session(sess)
        if stream is not None:
            run_options = ort.RunOptions()
            run_options.add_run_config_entry("disable_synchronize_execution_providers", "1")
            self.bound_inference = BoundGpuInference(
                torch, sess, stream, self.input_name, self.in_h, self.in_w, run_options,
            )
            self.bound_inference.run(np.zeros((720, 1280, 3), dtype=np.uint8))
        else:
            dummy = np.zeros((1, 3, self.in_h, self.in_w), dtype=np.float32)
            sess.run(None, {self.input_name: dummy})
        self.gpu_pipeline = mode
        gpu_name = torch.cuda.get_device_name(0)
        state.model_mode = f"🟢 TensorRT FP16 ({gpu_name})"
        print(f"[AI] TensorRT FP16 active on {gpu_name}, pipeline={mode}")

    @staticmethod
    def _nms_indices(
        boxes: np.ndarray,
        scores: np.ndarray,
        iou_thresh: float,
        iomin_thresh: Optional[float] = None,
    ) -> np.ndarray:
        """Fast class-agnostic NMS returning kept indices sorted by score descending."""
        if len(boxes) <= 1:
            return np.arange(len(boxes), dtype=np.int64)
        order = np.argsort(-scores, kind="mergesort")
        x1, y1, x2, y2 = boxes[order].T
        areas = np.maximum(0.0, x2 - x1) * np.maximum(0.0, y2 - y1)
        overlap_w = np.maximum(0.0, np.minimum(x2[:, None], x2) - np.maximum(x1[:, None], x1))
        overlap_h = np.maximum(0.0, np.minimum(y2[:, None], y2) - np.maximum(y1[:, None], y1))
        intersection = overlap_w * overlap_h
        union = areas[:, None] + areas - intersection
        iou = np.divide(intersection, union, out=np.zeros_like(intersection), where=union > 0)
        suppress = iou > iou_thresh
        if iomin_thresh is not None:
            min_a = np.minimum(areas[:, None], areas)
            iomin = np.divide(intersection, min_a, out=np.zeros_like(intersection), where=min_a > 0)
            suppress = suppress | (iomin >= iomin_thresh)
        keep = np.ones(len(order), dtype=bool)
        for i in range(len(order)):
            if keep[i]:
                keep[i + 1:] &= ~suppress[i, i + 1:]
        return order[keep]

    @staticmethod
    def _dedup_packets(
        boxes: np.ndarray,
        scores: np.ndarray,
        classes: np.ndarray,
        iou_thr: float = 0.58,
        iomin_thr: float = 0.80,
    ) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
        """Deduplicate packet detections without merging tightly shingled neighboring pouches.

        - Suppresses oversized multi-packet hallucinations relative to median pouch area.
        - Allows natural shingle overlaps (IoU < 0.58) while suppressing true duplicates
          (IoU >= 0.58) and nested partial-crop fragments (IoMin >= 0.80).
        """
        return dedup_packet_detections(boxes, scores, classes, iou_thr=iou_thr, iomin_thr=iomin_thr)

    def _postprocess_detections(
        self,
        boxes: np.ndarray,
        scores: np.ndarray,
        classes: np.ndarray,
        img_w: int,
        img_h: int,
        conf_thresh: float,
        crate_thresh: float,
    ) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
        """Filter degenerate boxes, apply per-role thresholds, and run smart deduplication."""
        if len(boxes) == 0:
            return np.empty((0, 4), dtype=np.float32), np.empty((0,), dtype=np.float32), np.empty((0,), dtype=int)

        bw = boxes[:, 2] - boxes[:, 0]
        bh = boxes[:, 3] - boxes[:, 1]
        area = bw * bh
        img_area = float(max(1, img_w * img_h))

        is_crate = (classes == 0) | (classes == 1)
        finite_ok = np.all(np.isfinite(boxes), axis=1) & np.isfinite(scores)
        valid_geom = finite_ok & (bw >= 8.0) & (bh >= 8.0)
        # Packets cannot span > 35% of the full frame; crates can span up to 99%
        valid_area = is_crate | (area <= 0.35 * img_area)
        valid_score = np.where(is_crate, scores >= crate_thresh, scores >= conf_thresh)
        mask = valid_geom & valid_area & valid_score

        if not np.any(mask):
            return np.empty((0, 4), dtype=np.float32), np.empty((0,), dtype=np.float32), np.empty((0,), dtype=int)

        boxes = boxes[mask]
        scores = scores[mask]
        classes = classes[mask]
        is_crate = is_crate[mask]

        kept_boxes, kept_scores, kept_classes = [], [], []
        if np.any(is_crate):
            cb, cs, cc = boxes[is_crate], scores[is_crate], classes[is_crate]
            idx = self._nms_indices(cb, cs, 0.55, iomin_thresh=0.75)
            kept_boxes.append(cb[idx])
            kept_scores.append(cs[idx])
            kept_classes.append(cc[idx])
        if np.any(~is_crate):
            pb, ps, pc = self._dedup_packets(boxes[~is_crate], scores[~is_crate], classes[~is_crate])
            if len(pb) > 0:
                kept_boxes.append(pb)
                kept_scores.append(ps)
                kept_classes.append(pc)

        if not kept_boxes:
            return np.empty((0, 4), dtype=np.float32), np.empty((0,), dtype=np.float32), np.empty((0,), dtype=int)

        out_boxes = np.concatenate(kept_boxes, axis=0).astype(np.float32)
        out_scores = np.concatenate(kept_scores, axis=0).astype(np.float32)
        out_classes = np.concatenate(kept_classes, axis=0).astype(int)
        order = np.argsort(-out_scores, kind="mergesort")
        return out_boxes[order], out_scores[order], out_classes[order]

    def _infer_raw(
        self,
        image_input: Any,
        query_thresh: float,
        *,
        bgr: bool = False,
    ) -> Tuple[np.ndarray, np.ndarray, np.ndarray, int, int]:
        """Run model forward pass and return raw pre-NMS (boxes, scores, classes, orig_w, orig_h)."""
        if self.is_pytorch and self.pt_model is not None:
            if isinstance(image_input, Image.Image):
                orig_w, orig_h = image_input.size
            else:
                orig_h, orig_w = image_input.shape[:2]
            with torch.inference_mode():
                dets = self.pt_model.predict(image_input, threshold=query_thresh, include_source_image=False)
            if len(dets) == 0:
                return (
                    np.empty((0, 4), dtype=np.float32),
                    np.empty((0,), dtype=np.float32),
                    np.empty((0,), dtype=int),
                    orig_w,
                    orig_h,
                )
            return (
                np.asarray(dets.xyxy, dtype=np.float32),
                np.asarray(dets.confidence, dtype=np.float32),
                np.asarray(dets.class_id, dtype=int),
                orig_w,
                orig_h,
            )

        if self.ort_session is not None:
            if isinstance(image_input, Image.Image):
                orig_w, orig_h = image_input.size
                rgb_u8 = np.asarray(image_input.convert("RGB"), dtype=np.uint8)
            else:
                orig_h, orig_w = image_input.shape[:2]
                rgb_u8 = image_input

            if self.bound_inference is not None:
                raw_outputs = self.bound_inference.run(rgb_u8, bgr=bgr)
            elif self.provider in ("CUDAExecutionProvider", "TensorrtExecutionProvider") and torch.cuda.is_available():
                if not hasattr(self, "_gpu_mean"):
                    self._gpu_mean = torch.tensor([0.485, 0.456, 0.406], device="cuda", dtype=torch.float32).view(1, 3, 1, 1)
                    self._gpu_std = torch.tensor([0.229, 0.224, 0.225], device="cuda", dtype=torch.float32).view(1, 3, 1, 1)
                t = torch.from_numpy(np.ascontiguousarray(rgb_u8)).to("cuda", non_blocking=True)
                t = t.permute(2, 0, 1).unsqueeze(0).to(torch.float32) * (1.0 / 255.0)
                t = torch.nn.functional.interpolate(t, size=(self.in_h, self.in_w), mode="bilinear", align_corners=False)
                t = ((t - self._gpu_mean) / self._gpu_std).contiguous()

                io_binding = self.ort_session.io_binding()
                io_binding.bind_input(
                    name=self.input_name,
                    device_type="cuda",
                    device_id=0,
                    element_type=np.float32,
                    shape=tuple(t.shape),
                    buffer_ptr=t.data_ptr(),
                )
                for oname in self.output_names:
                    io_binding.bind_output(oname, "cpu")
                torch.cuda.synchronize()
                self.ort_session.run_with_iobinding(io_binding)
                raw_outputs = io_binding.copy_outputs_to_cpu()
            else:
                resized = cv2.resize(rgb_u8, (self.in_w, self.in_h), interpolation=cv2.INTER_LINEAR).astype(np.float32) * (1.0 / 255.0)
                chw = resized.transpose(2, 0, 1)
                mean = np.array([0.485, 0.456, 0.406], dtype=np.float32)[:, None, None]
                std = np.array([0.229, 0.224, 0.225], dtype=np.float32)[:, None, None]
                tensor = np.expand_dims((chw - mean) / std, axis=0).astype(np.float32)
                raw_outputs = self.ort_session.run(None, {self.input_name: tensor})

            dets = raw_outputs[self.boxes_index][0]
            logits = raw_outputs[self.logits_index][0]
            scores = 1.0 / (1.0 + np.exp(-np.clip(logits, -88, 88)))
            fg_scores = scores[:, :-1]
            best_classes = np.argmax(fg_scores, axis=1)
            best_scores = fg_scores[np.arange(fg_scores.shape[0]), best_classes]
            keep = best_scores > query_thresh
            kept_scores = best_scores[keep]
            kept_classes = best_classes[keep]
            cwh = dets[keep]
            if len(kept_scores) == 0:
                return (
                    np.empty((0, 4), dtype=np.float32),
                    np.empty((0,), dtype=np.float32),
                    np.empty((0,), dtype=int),
                    orig_w,
                    orig_h,
                )
            cx, cy, bw, bh = cwh[:, 0], cwh[:, 1], cwh[:, 2], cwh[:, 3]
            x1 = np.clip((cx - bw / 2.0) * orig_w, 0, orig_w)
            y1 = np.clip((cy - bh / 2.0) * orig_h, 0, orig_h)
            x2 = np.clip((cx + bw / 2.0) * orig_w, 0, orig_w)
            y2 = np.clip((cy + bh / 2.0) * orig_h, 0, orig_h)
            boxes_xyxy = np.stack([x1, y1, x2, y2], axis=1).astype(np.float32)
            return boxes_xyxy, kept_scores.astype(np.float32), kept_classes.astype(int), orig_w, orig_h

        return np.empty((0, 4), dtype=np.float32), np.empty((0,), dtype=np.float32), np.empty((0,), dtype=int), 0, 0

    def predict_bgr(self, frame: np.ndarray, conf_thresh: float):
        if self.bound_inference is not None:
            return self.predict(frame, conf_thresh, bgr=True)
        return self.predict(cv2.cvtColor(frame, cv2.COLOR_BGR2RGB), conf_thresh)

    def predict_bgr_raw(self, frame: np.ndarray, conf_thresh: float) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
        """Return pre-NMS packet predictions for multi-view Pass-2 crop fusion."""
        if self.bound_inference is not None:
            b, s, c, w, h = self._infer_raw(frame, float(conf_thresh), bgr=True)
        else:
            b, s, c, w, h = self._infer_raw(cv2.cvtColor(frame, cv2.COLOR_BGR2RGB), float(conf_thresh))
        if len(b) == 0:
            return b, s, c
        bw = b[:, 2] - b[:, 0]
        bh = b[:, 3] - b[:, 1]
        area = bw * bh
        is_crate = (c == 0) | (c == 1)
        mask = (~is_crate) & (bw >= 8.0) & (bh >= 8.0) & (area <= 0.35 * float(max(1, w * h))) & (s >= float(conf_thresh))
        return b[mask], s[mask], c[mask]

    def predict(self, image_input: Any, conf_thresh: float, *, bgr=False) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
        crate_thresh = min(float(conf_thresh), max(0.28, float(conf_thresh) * 0.72))
        query_thresh = min(float(conf_thresh), crate_thresh)
        boxes_xyxy, kept_scores, kept_classes, orig_w, orig_h = self._infer_raw(
            image_input, query_thresh, bgr=bgr,
        )
        if len(boxes_xyxy) == 0:
            return np.empty((0, 4), dtype=np.float32), np.empty((0,), dtype=np.float32), np.empty((0,), dtype=int)
        return self._postprocess_detections(
            boxes_xyxy, kept_scores, kept_classes, orig_w, orig_h, float(conf_thresh), crate_thresh,
        )


def dedup_packet_detections(
    boxes: np.ndarray,
    scores: np.ndarray,
    classes: np.ndarray,
    iou_thr: float = 0.58,
    iomin_thr: float = 0.80,
) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Deduplicate packet detections while preserving tightly shingled pouch overlaps."""
    if len(boxes) == 0:
        return (
            np.empty((0, 4), dtype=np.float32),
            np.empty((0,), dtype=np.float32),
            np.empty((0,), dtype=int),
        )

    b = np.asarray(boxes, dtype=np.float32)
    s = np.asarray(scores, dtype=np.float32)
    c = np.asarray(classes, dtype=int)
    areas = np.maximum(0.0, b[:, 2] - b[:, 0]) * np.maximum(0.0, b[:, 3] - b[:, 1])

    if len(b) >= 6:
        med_area = float(np.median(areas))
        if med_area > 0.0:
            # Suppress giant multi-packet false positives unless strong 1L classification
            score_gate = np.where(c == 4, 0.55, 0.72)
            valid = (areas <= 2.6 * med_area) & ((areas <= 2.0 * med_area) | (s >= score_gate))
            if np.any(valid):
                b, s, c, areas = b[valid], s[valid], c[valid], areas[valid]

    if len(b) <= 1:
        return b, s, c

    order = np.argsort(-s, kind="mergesort")
    b, s, c, areas = b[order], s[order], c[order], areas[order]
    x1, y1, x2, y2 = b.T
    overlap_w = np.maximum(0.0, np.minimum(x2[:, None], x2) - np.maximum(x1[:, None], x1))
    overlap_h = np.maximum(0.0, np.minimum(y2[:, None], y2) - np.maximum(y1[:, None], y1))
    inter = overlap_w * overlap_h
    union = areas[:, None] + areas - inter
    min_a = np.minimum(areas[:, None], areas)
    iou = np.divide(inter, union, out=np.zeros_like(inter), where=union > 0)
    iomin = np.divide(inter, min_a, out=np.zeros_like(inter), where=min_a > 0)
    suppress = (iou >= iou_thr) | (iomin >= iomin_thr)

    keep = np.ones(len(b), dtype=bool)
    for i in range(len(b)):
        if keep[i]:
            keep[i + 1:] &= ~suppress[i, i + 1:]
    return b[keep], s[keep], c[keep]


def fuse_tta_packet_views(
    orig_b: np.ndarray,
    orig_s: np.ndarray,
    orig_c: np.ndarray,
    flip_b: np.ndarray,
    flip_s: np.ndarray,
    flip_c: np.ndarray,
    img_w: int,
    high_conf: float = 0.34,
    rescue_conf: float = 0.22,
    match_iou: float = 0.35,
) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Fuse original and H-flipped Pass-2 packet predictions via IoU bipartite matching."""
    ob = np.asarray(orig_b, dtype=np.float32) if len(orig_b) else np.empty((0, 4), dtype=np.float32)
    os_ = np.asarray(orig_s, dtype=np.float32) if len(orig_s) else np.empty((0,), dtype=np.float32)
    oc = np.asarray(orig_c, dtype=int) if len(orig_c) else np.empty((0,), dtype=int)
    if len(ob):
        om = os_ >= rescue_conf
        ob, os_, oc = ob[om], os_[om], oc[om]

    fb = np.asarray(flip_b, dtype=np.float32) if len(flip_b) else np.empty((0, 4), dtype=np.float32)
    fs = np.asarray(flip_s, dtype=np.float32) if len(flip_s) else np.empty((0,), dtype=np.float32)
    fc = np.asarray(flip_c, dtype=int) if len(flip_c) else np.empty((0,), dtype=int)
    if len(fb):
        fm = fs >= rescue_conf
        fb, fs, fc = fb[fm], fs[fm], fc[fm]
        if len(fb):
            uf = fb.copy()
            uf[:, 0] = float(img_w) - fb[:, 2]
            uf[:, 2] = float(img_w) - fb[:, 0]
            fb = uf

    fused_b, fused_s, fused_c = [], [], []
    matched_o, matched_f = set(), set()
    if len(ob) and len(fb):
        ix1 = np.maximum(ob[:, 0:1], fb[:, 0:1].T)
        iy1 = np.maximum(ob[:, 1:2], fb[:, 1:2].T)
        ix2 = np.minimum(ob[:, 2:3], fb[:, 2:3].T)
        iy2 = np.minimum(ob[:, 3:4], fb[:, 3:4].T)
        inter = np.maximum(0.0, ix2 - ix1) * np.maximum(0.0, iy2 - iy1)
        oa = np.maximum(0.0, ob[:, 2] - ob[:, 0]) * np.maximum(0.0, ob[:, 3] - ob[:, 1])
        fa = np.maximum(0.0, fb[:, 2] - fb[:, 0]) * np.maximum(0.0, fb[:, 3] - fb[:, 1])
        union = oa[:, None] + fa[None, :] - inter
        iou_mat = np.divide(inter, union, out=np.zeros_like(inter), where=union > 0)
        rows, cols = linear_sum_assignment(-iou_mat)
        for r, col in zip(rows, cols):
            if iou_mat[r, col] >= match_iou:
                matched_o.add(int(r))
                matched_f.add(int(col))
                s1, s2 = float(os_[r]), float(fs[col])
                w_sum = max(1e-6, s1 + s2)
                b_fused = (s1 * ob[r] + s2 * fb[col]) / w_sum
                c_fused = int(oc[r]) if s1 >= s2 else int(fc[col])
                s_fused = max(s1, s2) if max(s1, s2) >= high_conf else min(0.95, 0.5 * (s1 + s2) + 0.12)
                fused_b.append(b_fused)
                fused_s.append(s_fused)
                fused_c.append(c_fused)

    for i in range(len(ob)):
        if i not in matched_o and float(os_[i]) >= high_conf:
            fused_b.append(ob[i])
            fused_s.append(float(os_[i]))
            fused_c.append(int(oc[i]))

    flip_solo_min = max(0.46, float(high_conf) + 0.10)
    for j in range(len(fb)):
        if j not in matched_f and float(fs[j]) >= flip_solo_min:
            fused_b.append(fb[j])
            fused_s.append(float(fs[j]))
            fused_c.append(int(fc[j]))

    if not fused_b:
        return (
            np.empty((0, 4), dtype=np.float32),
            np.empty((0,), dtype=np.float32),
            np.empty((0,), dtype=int),
        )
    return dedup_packet_detections(
        np.asarray(fused_b, dtype=np.float32),
        np.asarray(fused_s, dtype=np.float32),
        np.asarray(fused_c, dtype=int),
    )


def resolve_crate_capacity(
    dominant_id: str,
    raw_count: int,
    strict_mode: bool = False,
    error_correction: bool = False,
) -> Tuple[int, int, bool, str]:
    """
    Crate capacity resolver.
    For 200ml packets (blue_200), once detected (>0), automatically counts as 60 packets (standard multi-layer crate).
    In +-1 Precision mode (error_correction=True), counts off by +-1 from target (raw > 0) pass as expected target.
    In Pure Vision mode (error_correction=False), reports exact optical detections without tolerance adjustment.
    """
    expected_map = {
        "blue_200": 60,
        "blue_500": 24,
        "gold_500": 24,
        "red_500": 24,
        "red_1000": 12,
    }
    expected = expected_map.get(dominant_id, 24)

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
    if error_correction and not strict_mode and raw_count > 0 and abs(raw_count - expected) == 1:
        return expected, expected, True, f"±1 Precision Pass: {raw_count} optical -> {expected} Packets"
    elif raw_count > expected:
        return raw_count, expected, False, f"Overfilled (+{raw_count - expected} extra pkts)"
    else:
        return raw_count, expected, False, f"Underfilled (-{expected - raw_count} missing pkts)"


_GAMMA_LUTS: Dict[float, np.ndarray] = {}
_CLAHE_CROP = cv2.createCLAHE(clipLimit=3.0, tileGridSize=(8, 8))


def _get_gamma_lut(gamma: float) -> np.ndarray:
    lut = _GAMMA_LUTS.get(gamma)
    if lut is None:
        lut = np.array(
            [min(255, int(((i / 255.0) ** gamma) * 255.0 + 0.5)) for i in range(256)],
            dtype=np.uint8,
        )
        _GAMMA_LUTS[gamma] = lut
    return lut


def is_crate_sized_packet_box(pkt_box: Any, crate_box: Any) -> bool:
    """Return True if a packet box spans an implausible fraction of its enclosing crate."""
    pw = max(0.0, float(pkt_box[2]) - float(pkt_box[0]))
    ph = max(0.0, float(pkt_box[3]) - float(pkt_box[1]))
    cw = max(1.0, float(crate_box[2]) - float(crate_box[0]))
    ch = max(1.0, float(crate_box[3]) - float(crate_box[1]))
    if (pw * ph) > 0.32 * (cw * ch):
        return True
    if pw > 0.62 * cw and ph > 0.50 * ch:
        return True
    return False


def enhance_crate_crop_for_inference(crop_bgr: np.ndarray) -> Tuple[np.ndarray, bool]:
    """Apply adaptive highlight compression + LAB CLAHE only when a crate crop is overexposed."""
    if crop_bgr is None or crop_bgr.size == 0 or crop_bgr.shape[0] < 16 or crop_bgr.shape[1] < 16:
        return crop_bgr, False
    sample = crop_bgr[::2, ::2]
    gray = cv2.cvtColor(sample, cv2.COLOR_BGR2GRAY)
    mean_gray = float(gray.mean())
    pct_bright = float(np.mean(gray >= 230))
    if mean_gray < 165.0 and pct_bright < 0.15:
        return crop_bgr, False

    gamma = 1.6 if (mean_gray >= 185.0 or pct_bright >= 0.25) else 1.35
    lut = _get_gamma_lut(gamma)
    lab = cv2.cvtColor(crop_bgr, cv2.COLOR_BGR2LAB)
    l_ch, a_ch, b_ch = cv2.split(lab)
    l_enhanced = lut[_CLAHE_CROP.apply(l_ch)]
    enhanced_bgr = cv2.cvtColor(cv2.merge([l_enhanced, a_ch, b_ch]), cv2.COLOR_LAB2BGR)
    return enhanced_bgr, True


# -----------------------------------------------------------------------------
# Crate Tracking & Temporal Accuracy Regulation Engine
# -----------------------------------------------------------------------------
class KalmanBoxTracker:
    """Lightweight 6-state constant-velocity Kalman filter [cx, cy, w, h, vx, vy]."""

    def __init__(self, bbox: List[int]):
        cx = (bbox[0] + bbox[2]) / 2.0
        cy = (bbox[1] + bbox[3]) / 2.0
        w = max(10.0, float(bbox[2] - bbox[0]))
        h = max(10.0, float(bbox[3] - bbox[1]))
        self.x = np.array([cx, cy, w, h, 0.0, 0.0], dtype=np.float32)
        self.F = np.eye(6, dtype=np.float32)
        self.F[0, 4] = 1.0
        self.F[1, 5] = 1.0
        self.H = np.zeros((4, 6), dtype=np.float32)
        self.H[:4, :4] = np.eye(4, dtype=np.float32)
        self.P = np.diag([10.0, 10.0, 25.0, 25.0, 50.0, 50.0]).astype(np.float32)
        self.Q = np.diag([1.0, 1.0, 2.0, 2.0, 0.5, 0.5]).astype(np.float32)
        self.R = np.diag([4.0, 4.0, 9.0, 9.0]).astype(np.float32)

    def predict(self) -> List[int]:
        self.x = self.F @ self.x
        self.x[2] = max(10.0, self.x[2])
        self.x[3] = max(10.0, self.x[3])
        self.P = self.F @ self.P @ self.F.T + self.Q
        return self.get_bbox()

    def update(self, bbox: List[int]) -> None:
        z = np.array(
            [
                (bbox[0] + bbox[2]) / 2.0,
                (bbox[1] + bbox[3]) / 2.0,
                max(10.0, float(bbox[2] - bbox[0])),
                max(10.0, float(bbox[3] - bbox[1])),
            ],
            dtype=np.float32,
        )
        y = z - (self.H @ self.x)
        S = self.H @ self.P @ self.H.T + self.R
        K = self.P @ self.H.T @ np.linalg.inv(S)
        self.x = self.x + (K @ y)
        self.P = (np.eye(6, dtype=np.float32) - K @ self.H) @ self.P

    def get_bbox(self) -> List[int]:
        cx, cy, w, h = float(self.x[0]), float(self.x[1]), float(self.x[2]), float(self.x[3])
        return [int(cx - w / 2.0), int(cy - h / 2.0), int(cx + w / 2.0), int(cy + h / 2.0)]

    @property
    def center(self) -> Tuple[float, float]:
        return (float(self.x[0]), float(self.x[1]))

    @property
    def velocity(self) -> Tuple[float, float]:
        return (float(self.x[4]), float(self.x[5]))


@dataclass
class CrateTrackRecord:
    track_id: int
    bbox: List[int]
    center: Tuple[float, float]
    kf: Optional[KalmanBoxTracker] = None
    velocity: Tuple[float, float] = (0.0, 0.0)  # smoothed px/frame velocity
    raw_history: deque = field(default_factory=lambda: deque(maxlen=15))
    variant_history: deque = field(default_factory=lambda: deque(maxlen=15))
    roi_history: deque = field(default_factory=lambda: deque(maxlen=300))
    roi_variant_history: deque = field(default_factory=lambda: deque(maxlen=300))
    roi_observations: deque = field(default_factory=lambda: deque(maxlen=300))
    entry_center: Optional[Tuple[float, float]] = None
    frames_seen: int = 0
    frames_in_roi: int = 0
    consecutive_roi_frames: int = 0
    max_consecutive_roi_frames: int = 0
    frames_since_seen: int = 0
    in_roi: bool = False
    entered_center_gate: bool = False
    is_stable_locked: bool = False
    is_edge_clipped: bool = False
    is_logged: bool = False
    is_passed_locked: bool = False
    pass_confirm_frames: int = 0
    ref_samples_pushed: int = 0

    # Error regulation states
    raw_optical_packets: int = 0
    temporal_smoothed_packets: int = 0
    verified_packets: int = 0
    expected_packets: int = 24
    is_compensated: bool = False
    compensation_type: str = "DIRECT"  # "DIRECT", "TEMPORAL_SMOOTHED", "OCCLUSION_RESOLVED", "DEFECT", "SCANNING", "LOCKED"
    regulation_note: str = "Standard Inspection"
    regulation_confidence: float = 1.0
    locked_result: Optional[Dict[str, Any]] = None
    best_snapshot_frame: Optional[np.ndarray] = None
    best_snapshot_score: Tuple[int, int, int, int, float] = (-1, -1, -1, -1, -1e9)


class CrateAccuracyRegulator:
    """
    High-Performance Industrial Multi-Frame Temporal Filter, Kalman+Hungarian Tracker & ROI Gate Engine.
    """
    def __init__(self, max_disappeared: int = 12, iou_thresh: float = 0.25, exit_disappear_frames: int = 3):
        self.next_id = 1
        self.tracks: Dict[int, CrateTrackRecord] = {}
        self.pending_exits: Dict[int, Dict[str, Any]] = {}
        self.logged_occupancy: deque = deque(maxlen=32)
        self.frame_step: int = 0
        self.max_disappeared = max_disappeared
        self.exit_disappear_frames = max(1, int(exit_disappear_frames))
        self.iou_thresh = iou_thresh
        self.motion_axis = "auto"  # "horizontal", "vertical", or "auto"
        self._axis_votes = deque(maxlen=40)
        self._ref_w_samples = deque(maxlen=30)
        self._ref_h_samples = deque(maxlen=30)
        self.ref_crate_w: Optional[float] = None
        self.ref_crate_h: Optional[float] = None
        self._roi_span_reject_streak: int = 0

    def reset(self) -> None:
        self.next_id = 1
        self.tracks.clear()
        self.pending_exits.clear()
        self.logged_occupancy.clear()
        self.frame_step = 0
        self.motion_axis = "auto"
        self._axis_votes.clear()
        self._ref_w_samples.clear()
        self._ref_h_samples.clear()
        self.ref_crate_w = None
        self.ref_crate_h = None
        self._roi_span_reject_streak = 0

    def on_camera_reconnect_or_stall(self, img_w: int, img_h: int, belt_direction: str = "auto") -> None:
        """Preserve bounded logged occupancy across live camera stalls/reconnects."""
        now_t = time.monotonic()
        for tr in self.tracks.values():
            if tr.is_logged and not self._has_track_exited_frame(tr, img_w, img_h, belt_direction=belt_direction):
                self.logged_occupancy.append(self._build_logged_occupancy(tr, self.frame_step, now_t, was_stall=True))
        self.tracks.clear()
        self.pending_exits.clear()
        self._roi_span_reject_streak = 0

    @staticmethod
    def _build_logged_occupancy(
        tr: CrateTrackRecord, last_seen_step: int, last_seen_at: float, was_stall: bool
    ) -> Dict[str, Any]:
        lr = tr.locked_result or {}
        return {
            "track_id": tr.track_id,
            "bbox": list(tr.bbox),
            "center": tuple(tr.center),
            "entry_center": tuple(tr.entry_center if tr.entry_center is not None else tr.center),
            "velocity": tuple(tr.velocity),
            "dominant_id": str(lr.get("dominant_id", "none")),
            "packet_count": int(lr.get("verified_packets", tr.raw_optical_packets)),
            "last_seen_step": int(last_seen_step),
            "last_seen_at": float(last_seen_at),
            "entered_center_gate": bool(tr.entered_center_gate),
            "is_stable_locked": bool(tr.is_stable_locked),
            "is_passed_locked": bool(tr.is_passed_locked),
            "max_consecutive_roi_frames": int(tr.max_consecutive_roi_frames),
            "locked_result": dict(lr) if lr else None,
            "was_stall": bool(was_stall),
        }

    def get_reference_crate_size(self) -> Tuple[Optional[float], Optional[float]]:
        return self.ref_crate_w, self.ref_crate_h

    def get_predicted_crate_centers(self) -> List[Tuple[int, Tuple[float, float]]]:
        centers: List[Tuple[int, Tuple[float, float]]] = []
        for tid, tr in self.tracks.items():
            if tr.kf is not None:
                pred = tr.kf.get_bbox()
                centers.append((tid, ((pred[0] + pred[2]) / 2.0, (pred[1] + pred[3]) / 2.0)))
            else:
                centers.append((tid, tr.center))
        return centers

    def mark_logged(self, track_id: Optional[int]) -> None:
        if track_id is not None:
            self.pending_exits.pop(track_id, None)
            if track_id in self.tracks:
                self.tracks[track_id].is_logged = True
                self.tracks[track_id].best_snapshot_frame = None

    def get_locked_and_dom_hints(self) -> Tuple[List[List[int]], Dict[Tuple[int, int], str]]:
        """Return predicted bboxes for passed-locked tracks and active SKU hints for Pass-2 crops."""
        locked_boxes: List[List[int]] = []
        dom_hints: Dict[Tuple[int, int], str] = {}
        for tr in self.tracks.values():
            if tr.frames_since_seen > 2:
                continue
            box = [int(v) for v in (tr.kf.get_bbox() if tr.kf is not None else tr.bbox)]
            cx = int((box[0] + box[2]) * 0.5)
            cy = int((box[1] + box[3]) * 0.5)
            if tr.is_passed_locked or tr.is_logged:
                locked_boxes.append(box)
            if tr.locked_result and tr.locked_result.get("dominant_id") not in (None, "none", "empty_crate"):
                dom_hints[(cx, cy)] = str(tr.locked_result["dominant_id"])
            elif tr.roi_variant_history:
                agg: Counter = Counter()
                for vh in list(tr.roi_variant_history)[-5:]:
                    for k, v in vh.items():
                        agg[k] += float(v)
                if agg:
                    dom_hints[(cx, cy)] = max(agg.items(), key=lambda x: x[1])[0]
        return locked_boxes, dom_hints

    def get_passed_locked_boxes(self) -> List[List[int]]:
        locked_boxes, _ = self.get_locked_and_dom_hints()
        return locked_boxes

    def unlock_tolerance_tracks(self) -> None:
        """Clear unlogged TOLERANCE_PASS locks when switching back to Pure Vision."""
        for tr in self.tracks.values():
            if tr.is_logged:
                continue
            if tr.is_passed_locked and tr.compensation_type == "TOLERANCE_PASS":
                tr.is_passed_locked = False
                tr.is_stable_locked = False
                tr.pass_confirm_frames = 0
                tr.locked_result = None

    def _compute_pass_consensus(
        self,
        track: CrateTrackRecord,
        fallback_dom_id: str = "blue_500",
        error_correction: bool = False,
    ) -> Dict[str, Any]:
        """Compute full-transit mode consensus across clean unclipped ROI observations."""
        all_obs = list(track.roi_observations)
        if not all_obs:
            return {
                "dominant_id": fallback_dom_id,
                "stabilized_pkts": 0,
                "verified_packets": 0,
                "expected_packets": 24,
                "is_compensated": False,
                "compensation_type": "DEFECT",
                "regulation_note": "No Clean ROI Observations",
                "regulation_confidence": 0.0,
                "temporal_smoothed_packets": 0,
                "variant_counts": {},
                "raw_optical_packets": track.raw_optical_packets,
            }

        axis = self.motion_axis
        if axis == "horizontal":
            core_obs = [o for o in all_obs if 0.22 <= o["cx_norm"] <= 0.78]
        elif axis == "vertical":
            core_obs = [o for o in all_obs if 0.22 <= o["cy_norm"] <= 0.78]
        else:
            core_obs = all_obs

        target_obs = core_obs if len(core_obs) >= 4 else all_obs
        n_obs = len(target_obs)
        min_sustain = 3 if n_obs >= 5 else (2 if n_obs >= 2 else 1)

        # Reject catastrophic glare/occlusion drop frames when a coherent upper cluster exists
        raw_counts = [int(o["raw_count"]) for o in target_obs]
        max_raw = max(raw_counts)
        clean_obs = target_obs
        if max_raw >= 16:
            upper_counts = [c for c in raw_counts if c >= max_raw * 0.65]
            if len(upper_counts) >= min_sustain:
                upper_med = float(np.median(upper_counts))
                if min(raw_counts) < 0.55 * upper_med:
                    filtered = [o for o in target_obs if int(o["raw_count"]) >= 0.55 * upper_med]
                    if filtered:
                        clean_obs = filtered

        counts = [int(o["raw_count"]) for o in clean_obs]
        hist_counts = Counter(counts)
        conf_by_count: Dict[int, float] = {}
        for o in clean_obs:
            rc = int(o["raw_count"])
            conf_by_count[rc] = conf_by_count.get(rc, 0.0) + float(o.get("conf_sum", 0.0))

        # Proportional sustained-peak consensus: require >= 12% of clean ROI frames (min 3)
        # so ramp-up/angle drops don't undercount while brief false-positive spikes are rejected.
        n_clean = len(clean_obs)
        sustain_req = max(3, int(round(0.12 * n_clean))) if n_clean >= 5 else (2 if n_clean >= 2 else 1)
        mode_pkts = max(
            hist_counts.keys(),
            key=lambda cnt: (hist_counts[cnt], conf_by_count.get(cnt, 0.0), cnt),
        )
        sustained = [cnt for cnt, freq in hist_counts.items() if freq >= sustain_req]
        stabilized_pkts = max(sustained) if sustained else mode_pkts

        # Determine dominant variant across matching observations (or full clean pool)
        matching_obs = [o for o in clean_obs if int(o["raw_count"]) == stabilized_pkts]
        score_pool = matching_obs if matching_obs else clean_obs
        combined_variants = Counter()
        for o in score_pool:
            for k, v in o["variant_counts_weighted"].items():
                combined_variants[k] += float(v)

        weighted_dom = (
            max(combined_variants.items(), key=lambda x: x[1])[0]
            if combined_variants
            else (fallback_dom_id if fallback_dom_id != "none" else "blue_500")
        )

        # Guard against transient >expected overfill spikes:
        # for n_clean >= 6, overfilling above expected_cap requires >= 42% frame support
        # AND strictly more frames than expected_cap itself so mode-24 crates aren't flipped by glare duplicates.
        expected_cap = next((v.get("expected_crate_pkts", 24) for v in VARIANTS.values() if v["id"] == weighted_dom), 24)
        if weighted_dom != "blue_200" and stabilized_pkts > expected_cap:
            overfill_req = (
                max(sustain_req + 1, int(np.ceil(0.42 * n_clean)))
                if n_clean >= 6
                else (max(sustain_req + 1, int(round(0.25 * n_clean))) if n_clean >= 5 else sustain_req)
            )
            exp_freq = hist_counts.get(expected_cap, 0)
            overfill_sustained = [
                cnt for cnt, freq in hist_counts.items()
                if freq >= overfill_req and (cnt <= expected_cap or freq > exp_freq or n_clean < 6)
            ]
            if hist_counts.get(stabilized_pkts, 0) < overfill_req or (n_clean >= 6 and hist_counts.get(stabilized_pkts, 0) <= exp_freq):
                stabilized_pkts = max(overfill_sustained) if overfill_sustained else mode_pkts
                matching_obs = [o for o in clean_obs if int(o["raw_count"]) == stabilized_pkts]
                score_pool = matching_obs if matching_obs else clean_obs
                combined_variants = Counter()
                for o in score_pool:
                    for k, v in o["variant_counts_weighted"].items():
                        combined_variants[k] += float(v)
                weighted_dom = (
                    max(combined_variants.items(), key=lambda x: x[1])[0]
                    if combined_variants
                    else (fallback_dom_id if fallback_dom_id != "none" else "blue_500")
                )

        # Require blue_200 to be dominant or have strong multi-packet share across multiple frames
        # so 1-2 stray misclassified blue_500/red/gold packets never hijack a full crate to 60.
        total_weight = float(sum(combined_variants.values()))
        b200_weight = float(combined_variants.get("blue_200", 0.0))
        b200_share = (b200_weight / total_weight) if total_weight > 0.0 else 0.0
        b200_strong_frames = sum(1 for o in clean_obs if o["variant_counts"].get("blue_200", 0) >= 3)
        b200_min_frames = 2 if len(clean_obs) >= 3 else 1

        if stabilized_pkts > 0 and (
            weighted_dom == "blue_200"
            or (b200_share >= 0.40 and b200_strong_frames >= b200_min_frames)
        ):
            dom_id = "blue_200"
        elif stabilized_pkts == 0:
            dom_id = "empty_crate"
        else:
            dom_id = weighted_dom

        if dom_id == "empty_crate":
            verif_pkts, exp_pkts, is_comp, overlap_note = 0, 24, False, "Empty Container"
            v_counts_locked: Dict[str, int] = {}
        else:
            best_obs = max(
                score_pool,
                key=lambda o: (o["variant_counts"].get(dom_id, 0), o["conf_sum"]),
            )
            v_counts_locked = dict(best_obs["variant_counts"])
            sig_vars = {k: v for k, v in v_counts_locked.items() if v >= 2 or k == dom_id}
            is_pure_obs = len(sig_vars) <= 1
            verif_pkts, exp_pkts, is_comp, overlap_note = resolve_crate_capacity(
                dom_id,
                stabilized_pkts,
                error_correction=(error_correction and is_pure_obs),
            )
            if dom_id == "blue_200" and verif_pkts == 60:
                # Keep only genuine non-blue_500 co-occurring SKUs (>= 4 pkts); ignore stray overlaps on 200ml crates
                v_counts_locked = {
                    k: v for k, v in v_counts_locked.items() if k != "blue_500" and v >= 4
                }
                v_counts_locked["blue_200"] = 60
            elif is_comp and dom_id != "blue_200":
                v_counts_locked = {dom_id: verif_pkts}

        if is_comp:
            comp_type = "TOLERANCE_PASS" if (dom_id != "blue_200" and verif_pkts != stabilized_pkts) else "OCCLUSION_RESOLVED"
        elif verif_pkts == exp_pkts:
            comp_type = "EXACT_OPTICAL"
        elif verif_pkts < exp_pkts:
            comp_type = "DEFECT"
        else:
            comp_type = "OVERFILLED"

        support_count = hist_counts.get(stabilized_pkts, 1)
        reg_conf = min(1.0, max(len(all_obs) / 6.0, support_count / float(max(1, min_sustain))))

        return {
            "dominant_id": dom_id,
            "stabilized_pkts": stabilized_pkts,
            "temporal_smoothed_packets": verif_pkts if dom_id == "blue_200" else stabilized_pkts,
            "verified_packets": verif_pkts,
            "expected_packets": exp_pkts,
            "is_compensated": is_comp,
            "compensation_type": comp_type,
            "regulation_note": overlap_note,
            "regulation_confidence": reg_conf,
            "variant_counts": v_counts_locked,
            "raw_optical_packets": stabilized_pkts if dom_id != "blue_200" else track.raw_optical_packets,
        }

    def _is_track_qualified_for_exit(self, track: CrateTrackRecord, min_clean_frames: int = 6) -> bool:
        return (
            not track.is_logged
            and (track.entered_center_gate or track.is_passed_locked)
            and (
                track.is_passed_locked
                or (track.is_stable_locked and track.max_consecutive_roi_frames >= min_clean_frames)
            )
            and track.locked_result is not None
        )

    def _has_track_exited_frame(
        self,
        track: CrateTrackRecord,
        img_w: int,
        img_h: int,
        belt_direction: str = "auto",
    ) -> bool:
        """Return True once a qualified track exits the downstream edge or clears the frame."""
        mx = max(24, int(img_w * 0.045))
        my = max(20, int(img_h * 0.045))
        bx1, by1, bx2, by2 = track.bbox
        cx, cy = track.center
        vx, vy = track.velocity
        entry_cx, entry_cy = track.entry_center if track.entry_center is not None else track.center
        net_dx = cx - entry_cx
        net_dy = cy - entry_cy

        if self.motion_axis == "horizontal":
            if belt_direction in ("ltr", "rtl"):
                direction = belt_direction
            elif net_dx >= 0.08 * img_w and entry_cx <= 0.62 * img_w:
                direction = "ltr"
            elif net_dx <= -0.08 * img_w and entry_cx >= 0.38 * img_w:
                direction = "rtl"
            else:
                return False

            if direction == "ltr":
                if entry_cx > 0.68 * img_w:
                    return False
                at_exit_side = (bx2 >= img_w - mx) or (cx >= 0.74 * img_w)
                cleared_off_edge = (track.frames_since_seen >= self.exit_disappear_frames) and at_exit_side
                far_past_edge = (bx1 >= 0.88 * img_w) or (cx >= 0.92 * img_w)
                return bool((cleared_off_edge or far_past_edge) and net_dx >= 0.0)
            else:
                if entry_cx < 0.32 * img_w:
                    return False
                at_exit_side = (bx1 <= mx) or (cx <= 0.26 * img_w)
                cleared_off_edge = (track.frames_since_seen >= self.exit_disappear_frames) and at_exit_side
                far_past_edge = (bx2 <= 0.12 * img_w) or (cx <= 0.08 * img_w)
                return bool((cleared_off_edge or far_past_edge) and net_dx <= 0.0)

        if self.motion_axis == "vertical":
            if belt_direction in ("ttb", "btt"):
                direction = belt_direction
            elif net_dy >= 0.08 * img_h and entry_cy <= 0.62 * img_h:
                direction = "ttb"
            elif net_dy <= -0.08 * img_h and entry_cy >= 0.38 * img_h:
                direction = "btt"
            else:
                return False

            if direction == "ttb":
                if entry_cy > 0.68 * img_h:
                    return False
                at_exit_side = (by2 >= img_h - my) or (cy >= 0.74 * img_h)
                cleared_off_edge = (track.frames_since_seen >= self.exit_disappear_frames) and at_exit_side
                far_past_edge = (by1 >= 0.88 * img_h) or (cy >= 0.92 * img_h)
                return bool((cleared_off_edge or far_past_edge) and net_dy >= 0.0)
            else:
                if entry_cy < 0.32 * img_h:
                    return False
                at_exit_side = (by1 <= my) or (cy <= 0.26 * img_h)
                cleared_off_edge = (track.frames_since_seen >= self.exit_disappear_frames) and at_exit_side
                far_past_edge = (by2 <= 0.12 * img_h) or (cy <= 0.08 * img_h)
                return bool((cleared_off_edge or far_past_edge) and net_dy <= 0.0)

        # Static photo / unknown axis: allow commit only for full-frame static photos after full stabilization
        bw = max(1, bx2 - bx1)
        bh = max(1, by2 - by1)
        is_full_frame = (bw >= 0.72 * img_w) and (bh >= 0.72 * img_h)
        return bool(is_full_frame and track.frames_in_roi >= 12)

    def _build_exit_record(self, track: CrateTrackRecord) -> Dict[str, Any]:
        lr = dict(track.locked_result or {})
        return {
            "track_id": track.track_id,
            "center": [float(track.center[0]), float(track.center[1])],
            "crate_height": float(max(1, track.bbox[3] - track.bbox[1])),
            "frames_in_roi": int(track.frames_in_roi),
            "dominant_id": lr.get("dominant_id", "blue_500"),
            "raw_optical_packets": int(lr.get("raw_optical_packets", track.raw_optical_packets)),
            "temporal_smoothed_packets": int(lr.get("temporal_smoothed_packets", track.temporal_smoothed_packets)),
            "verified_packets": int(lr.get("verified_packets", track.verified_packets)),
            "expected_packets": int(lr.get("expected_packets", track.expected_packets)),
            "is_compensated": bool(lr.get("is_compensated", track.is_compensated)),
            "compensation_type": str(lr.get("compensation_type", track.compensation_type)),
            "regulation_note": str(lr.get("regulation_note", track.regulation_note)),
            "regulation_confidence": float(lr.get("regulation_confidence", track.regulation_confidence)),
            "variant_counts": dict(lr.get("variant_counts", {})),
            "snapshot_frame": track.best_snapshot_frame,
        }

    def collect_exited_crates(
        self,
        img_w: int,
        img_h: int,
        belt_direction: str = "auto",
        min_clean_frames: int = 6,
    ) -> List[Dict[str, Any]]:
        """Collect all qualified crates that have exited the frame (plus un-committed retries)."""
        exited: List[Dict[str, Any]] = []
        for tid in sorted(self.tracks.keys()):
            track = self.tracks[tid]
            if not self._is_track_qualified_for_exit(track, min_clean_frames=min_clean_frames):
                continue
            if self._has_track_exited_frame(track, img_w, img_h, belt_direction=belt_direction):
                if tid not in self.pending_exits:
                    self.pending_exits[tid] = self._build_exit_record(track)
        for tid in sorted(self.pending_exits.keys()):
            exited.append(self.pending_exits[tid])
        return exited

    def _is_crate_in_roi(
        self,
        bbox: List[int],
        img_w: int,
        img_h: int,
        is_explicit_box: bool = True,
        roi_margin: float = 0.20,
    ) -> Tuple[bool, bool]:
        """Return (in_roi, is_edge_clipped) requiring full crate containment inside safe margins."""
        bx1, by1, bx2, by2 = bbox
        cx = (bx1 + bx2) / 2.0
        cy = (by1 + by2) / 2.0
        bw = max(1, bx2 - bx1)
        bh = max(1, by2 - by1)

        roi_margin = max(0.08, min(0.35, float(roi_margin)))
        # Safe frame-border clearance (~4.5% of frame) so partially entered crates are never counted
        mx = max(24, int(img_w * 0.045))
        my = max(20, int(img_h * 0.045))

        clipped_x = (bx1 <= mx) or (bx2 >= img_w - mx)
        clipped_y = (by1 <= my) or (by2 >= img_h - my)

        if self.motion_axis == "horizontal":
            in_band = (roi_margin * img_w <= cx <= (1.0 - roi_margin) * img_w)
            is_clipped = clipped_x
            min_span_ok = is_explicit_box or (bw >= 0.25 * img_w)
            if self.ref_crate_w is not None and bw < 0.78 * self.ref_crate_w:
                min_span_ok = False
            return (in_band and not is_clipped and min_span_ok), is_clipped

        if self.motion_axis == "vertical":
            in_band = (roi_margin * img_h <= cy <= (1.0 - roi_margin) * img_h)
            is_clipped = clipped_y
            min_span_ok = is_explicit_box or (bh >= 0.25 * img_h)
            if self.ref_crate_h is not None and bh < 0.78 * self.ref_crate_h:
                min_span_ok = False
            if self.ref_crate_w is not None and bw < 0.78 * self.ref_crate_w:
                min_span_ok = False
                if clipped_x:
                    is_clipped = True
            return (in_band and not is_clipped and min_span_ok), is_clipped

        # Axis unknown / static photo: allow full-frame centered photos only when explicit box
        is_full_frame = self._is_full_frame_bbox(bbox, img_w, img_h, is_explicit_box=is_explicit_box)
        if is_full_frame:
            in_band = (0.15 * img_w <= cx <= 0.85 * img_w) and (0.15 * img_h <= cy <= 0.85 * img_h)
            return in_band, False

        is_clipped = clipped_x or clipped_y
        in_band = (
            roi_margin * img_w <= cx <= (1.0 - roi_margin) * img_w
            and roi_margin * img_h <= cy <= (1.0 - roi_margin) * img_h
        )
        min_span_ok = is_explicit_box or (bw >= 0.25 * img_w and bh >= 0.25 * img_h)
        return (in_band and not is_clipped and min_span_ok), is_clipped

    @staticmethod
    def _is_full_frame_bbox(bbox: List[int], img_w: int, img_h: int, is_explicit_box: bool = True) -> bool:
        if not is_explicit_box or img_w <= 0 or img_h <= 0:
            return False
        bw = max(1, bbox[2] - bbox[0])
        bh = max(1, bbox[3] - bbox[1])
        return bw >= 0.72 * img_w and bh >= 0.72 * img_h

    def _is_in_physical_center_band(
        self,
        cx: float,
        cy: float,
        bbox: List[int],
        is_explicit_box: bool,
        img_w: int,
        img_h: int,
    ) -> bool:
        if self.motion_axis == "horizontal":
            return 0.26 * img_w <= cx <= 0.68 * img_w
        if self.motion_axis == "vertical":
            return 0.26 * img_h <= cy <= 0.68 * img_h
        return self._is_full_frame_bbox(bbox, img_w, img_h, is_explicit_box=is_explicit_box) or (
            0.26 * img_w <= cx <= 0.68 * img_w and 0.26 * img_h <= cy <= 0.68 * img_h
        )

    def _is_center_crate_rejected_only_by_ref(
        self,
        bbox: List[int],
        img_w: int,
        img_h: int,
        is_explicit_box: bool,
        roi_margin: float,
        raw_pkt_count: int,
    ) -> bool:
        """Detect unclipped populated crates centered in the ROI blocked solely by a stale ref size."""
        if (
            not is_explicit_box
            or raw_pkt_count < 8
            or (self.ref_crate_w is None and self.ref_crate_h is None)
        ):
            return False
        bx1, by1, bx2, by2 = bbox
        cx = (bx1 + bx2) / 2.0
        cy = (by1 + by2) / 2.0
        bw = float(max(1, bx2 - bx1))
        bh = float(max(1, by2 - by1))
        fw = float(max(1, img_w))
        fh = float(max(1, img_h))
        aspect = bw / bh
        if not (0.50 <= aspect <= 1.75) or bw < 0.22 * fw or bw > 0.58 * fw or bh > 0.68 * fh:
            return False

        roi_margin = max(0.08, min(0.35, float(roi_margin)))
        mx = max(24, int(img_w * 0.045))
        my = max(20, int(img_h * 0.045))
        if (bx1 <= mx) or (bx2 >= img_w - mx) or (by1 <= my) or (by2 >= img_h - my):
            return False

        if self.motion_axis == "horizontal":
            in_band = roi_margin * fw <= cx <= (1.0 - roi_margin) * fw
            return in_band and (self.ref_crate_w is not None and bw < 0.78 * self.ref_crate_w)
        if self.motion_axis == "vertical":
            in_band = roi_margin * fh <= cy <= (1.0 - roi_margin) * fh
            return in_band and (
                (self.ref_crate_h is not None and bh < 0.78 * self.ref_crate_h)
                or (self.ref_crate_w is not None and bw < 0.78 * self.ref_crate_w)
            )
        return False

    def get_exit_snapshot(self, track_id: Optional[int]) -> Optional[np.ndarray]:
        if track_id is None:
            return None
        pending = self.pending_exits.get(track_id)
        if pending is not None and pending.get("snapshot_frame") is not None:
            return pending["snapshot_frame"]
        track = self.tracks.get(track_id)
        if track is not None:
            return track.best_snapshot_frame
        return None

    def update_and_regulate(
        self,
        segmented_crates: List[Dict[str, Any]],
        img_w: int,
        img_h: int,
        hud_height: int = 56,
        axis_hint: str = "auto",
        strict_mode: bool = False,
        roi_margin: float = 0.20,
        error_correction_enabled: bool = False,
    ) -> Tuple[List[Dict[str, Any]], List[float], List[Tuple[float, float]]]:
        if axis_hint in ("horizontal", "vertical"):
            self.motion_axis = axis_hint
        effective_correction = bool(error_correction_enabled) and not bool(strict_mode)
        self.frame_step += 1
        now_t = time.monotonic()
        self.logged_occupancy = deque(
            (
                occ for occ in self.logged_occupancy
                if (self.frame_step - occ["last_seen_step"]) <= (180 if occ["was_stall"] else 150)
                and (now_t - occ["last_seen_at"]) <= 15.0
            ),
            maxlen=32,
        )

        # Step 1: Kalman predict all active tracks
        track_ids = list(self.tracks.keys())
        predicted_boxes: Dict[int, List[int]] = {}
        for tid in track_ids:
            tr = self.tracks[tid]
            if tr.kf is not None:
                predicted_boxes[tid] = tr.kf.predict()
            else:
                predicted_boxes[tid] = tr.bbox

        # Step 2: Optimal Hungarian (linear_sum_assignment) matching
        matched_crate_indices = set()
        matched_track_ids = set()
        crate_to_tid: Dict[int, int] = {}

        if segmented_crates and track_ids:
            n_crates = len(segmented_crates)
            n_tracks = len(track_ids)
            cost_mat = np.full((n_crates, n_tracks), 1e6, dtype=np.float32)

            for c_idx, crate in enumerate(segmented_crates):
                c_box = crate["bbox"]
                cx, cy = crate["center"]
                c_diag = max(40.0, float(np.hypot(c_box[2] - c_box[0], c_box[3] - c_box[1])))

                for t_col, tid in enumerate(track_ids):
                    track = self.tracks[tid]
                    pred_box = predicted_boxes[tid]
                    pred_cx = (pred_box[0] + pred_box[2]) / 2.0
                    pred_cy = (pred_box[1] + pred_box[3]) / 2.0

                    iou = max(self._compute_iou(c_box, pred_box), self._compute_iou(c_box, track.bbox))
                    dist = float(np.hypot(cx - pred_cx, cy - pred_cy))
                    norm_dist = dist / c_diag

                    if iou >= self.iou_thresh or norm_dist <= 0.45:
                        cost_mat[c_idx, t_col] = (1.0 - iou) + 0.5 * min(1.0, norm_dist)

            row_ind, col_ind = linear_sum_assignment(cost_mat)
            for r, c in zip(row_ind, col_ind):
                if cost_mat[r, c] < 1e5:
                    tid = track_ids[c]
                    matched_crate_indices.add(int(r))
                    matched_track_ids.add(tid)
                    crate_to_tid[int(r)] = tid

        displacements: List[float] = []
        vectors: List[Tuple[float, float]] = []

        for c_idx, crate in enumerate(segmented_crates):
            c_box = crate["bbox"]
            cx, cy = crate["center"]

            if c_idx in crate_to_tid:
                tid = crate_to_tid[c_idx]
                track = self.tracks[tid]
                gap = max(1, track.frames_since_seen + 1)
                raw_dx = (cx - track.center[0]) / gap
                raw_dy = (cy - track.center[1]) / gap
                disp = float(np.hypot(raw_dx, raw_dy))
                displacements.append(disp)
                vectors.append((raw_dx, raw_dy))

                if track.kf is not None:
                    track.kf.update(c_box)
                    track.velocity = track.kf.velocity
                elif track.frames_seen >= 1:
                    alpha = 0.45
                    track.velocity = (
                        alpha * raw_dx + (1.0 - alpha) * track.velocity[0],
                        alpha * raw_dy + (1.0 - alpha) * track.velocity[1],
                    )

                if axis_hint == "auto" and disp >= 1.5:
                    self._axis_votes.append((abs(raw_dx), abs(raw_dy)))
                    if len(self._axis_votes) >= 5:
                        mean_vx = float(np.mean([v[0] for v in self._axis_votes]))
                        mean_vy = float(np.mean([v[1] for v in self._axis_votes]))
                        if max(mean_vx, mean_vy) >= 1.5:
                            if self.motion_axis == "auto":
                                self.motion_axis = "horizontal" if mean_vx >= mean_vy * 1.2 else "vertical"
                            elif self.motion_axis == "horizontal":
                                # Hysteresis: require strong sustained >= 2.2x vertical motion across >= 25 votes before flipping
                                if len(self._axis_votes) >= 25 and mean_vy >= mean_vx * 2.2 and mean_vy >= 2.5:
                                    self.motion_axis = "vertical"
                            elif self.motion_axis == "vertical":
                                if len(self._axis_votes) >= 25 and mean_vx >= mean_vy * 2.2 and mean_vx >= 2.5:
                                    self.motion_axis = "horizontal"

                track.bbox = c_box
                track.center = (cx, cy)
                track.frames_seen += 1
                track.frames_since_seen = 0
                if not track.is_logged and track.frames_seen >= 3 and self.logged_occupancy:
                    entry_c = track.entry_center if track.entry_center is not None else track.center
                    diag_c = max(40.0, float(np.hypot(c_box[2] - c_box[0], c_box[3] - c_box[1])))
                    self.logged_occupancy = deque(
                        (
                            occ for occ in self.logged_occupancy
                            if not (
                                (self._compute_iou(c_box, occ["bbox"]) >= 0.30
                                 or float(np.hypot(cx - occ["center"][0], cy - occ["center"][1])) <= 0.35 * diag_c)
                                and float(np.hypot(entry_c[0] - occ["center"][0], entry_c[1] - occ["center"][1])) >= 0.45 * diag_c
                            )
                        ),
                        maxlen=32,
                    )
            else:
                occ_idx = self._find_matching_logged_occupancy(crate, now_t)
                tid = self.next_id
                self.next_id += 1
                track = CrateTrackRecord(
                    track_id=tid,
                    bbox=c_box,
                    center=(cx, cy),
                    kf=KalmanBoxTracker(c_box),
                    entry_center=(cx, cy),
                    frames_seen=1,
                    frames_since_seen=0,
                )
                if occ_idx is not None:
                    occ_list = list(self.logged_occupancy)
                    occ = occ_list.pop(occ_idx)
                    self.logged_occupancy = deque(occ_list, maxlen=32)
                    track.is_logged = True
                    track.entered_center_gate = bool(occ["entered_center_gate"])
                    track.is_stable_locked = bool(occ.get("is_stable_locked", False))
                    track.is_passed_locked = bool(occ["is_passed_locked"])
                    track.max_consecutive_roi_frames = int(occ.get("max_consecutive_roi_frames", 0))
                    track.locked_result = occ["locked_result"]
                    track.entry_center = tuple(occ["entry_center"])
                    track.velocity = tuple(occ["velocity"])
                self.tracks[tid] = track
                matched_track_ids.add(tid)

            roi_box = crate.get("raw_bbox", c_box)
            is_explicit = bool(crate.get("is_explicit_box", True))
            in_roi, is_clipped = self._is_crate_in_roi(
                roi_box,
                img_w,
                img_h,
                is_explicit_box=is_explicit,
                roi_margin=roi_margin,
            )
            in_center_band_for_crate = self._is_in_physical_center_band(
                cx, cy, roi_box, is_explicit, img_w, img_h
            )
            track.in_roi = in_roi
            track.is_edge_clipped = is_clipped

            raw_pkt_count = int(crate["total_optical_packets"])
            weighted_variants = crate.get("weighted_variants") or {
                k: float(v) for k, v in crate["variant_counts"].items()
            }

            track.raw_history.append(raw_pkt_count)
            track.variant_history.append(weighted_variants)
            track.raw_optical_packets = raw_pkt_count

            if in_roi:
                track.frames_in_roi += 1
                track.consecutive_roi_frames += 1
                track.max_consecutive_roi_frames = max(
                    track.max_consecutive_roi_frames, track.consecutive_roi_frames
                )
                if not (track.is_passed_locked and track.locked_result is not None):
                    track.roi_history.append(raw_pkt_count)
                    track.roi_variant_history.append(weighted_variants)
                    track.roi_observations.append({
                        "raw_count": raw_pkt_count,
                        "variant_counts_weighted": dict(weighted_variants),
                        "variant_counts": dict(crate["variant_counts"]),
                        "cx_norm": float(cx) / max(1.0, float(img_w)),
                        "cy_norm": float(cy) / max(1.0, float(img_h)),
                        "conf_sum": float(sum(weighted_variants.values())),
                    })

                # Learn single-crate reference dimensions from clean, bounded, unclipped detections
                bw_c = float(max(1, roi_box[2] - roi_box[0]))
                bh_c = float(max(1, roi_box[3] - roi_box[1]))
                fw_c = float(max(1, img_w))
                fh_c = float(max(1, img_h))
                aspect_c = bw_c / bh_c
                plausible_single_crate = (
                    0.24 * fw_c <= bw_c <= 0.58 * fw_c
                    and 0.25 * fh_c <= bh_c <= 0.68 * fh_c
                )
                within_w = (self.ref_crate_w is None) or (0.74 * self.ref_crate_w <= bw_c <= 1.35 * self.ref_crate_w)
                within_h = (self.ref_crate_h is None) or (0.74 * self.ref_crate_h <= bh_c <= 1.35 * self.ref_crate_h)
                if (
                    bool(crate.get("is_explicit_box", True))
                    and not is_clipped
                    and 0.72 <= aspect_c <= 1.75
                    and 6 <= raw_pkt_count <= 32
                    and plausible_single_crate
                    and within_w
                    and within_h
                    and track.ref_samples_pushed < 3
                ):
                    track.ref_samples_pushed += 1
                    self._ref_w_samples.append(bw_c)
                    self._ref_h_samples.append(bh_c)
                    if len(self._ref_w_samples) >= 3:
                        self.ref_crate_w = float(np.median(self._ref_w_samples))
                        self.ref_crate_h = float(np.median(self._ref_h_samples))
                self._roi_span_reject_streak = 0
                # Only geometry may establish center-gate entry.
                if in_center_band_for_crate and track.consecutive_roi_frames >= 3:
                    track.entered_center_gate = True
            else:
                track.consecutive_roi_frames = 0
                # If crate flickered at entry edge before ever reaching center gate, clear partial ROI history
                if not track.entered_center_gate and not track.is_passed_locked:
                    track.frames_in_roi = 0
                    track.max_consecutive_roi_frames = 0
                    track.is_stable_locked = False
                    track.roi_history.clear()
                    track.roi_variant_history.clear()
                    track.roi_observations.clear()
                    track.locked_result = None
                    track.pass_confirm_frames = 0
                    track.best_snapshot_frame = None
                    track.best_snapshot_score = (-1, -1, -1, -1, -1e9)
                if self._is_center_crate_rejected_only_by_ref(
                    roi_box,
                    img_w,
                    img_h,
                    is_explicit_box=bool(crate.get("is_explicit_box", True)),
                    roi_margin=roi_margin,
                    raw_pkt_count=raw_pkt_count,
                ):
                    self._roi_span_reject_streak += 1
                    if self._roi_span_reject_streak >= 18:
                        self._ref_w_samples.clear()
                        self._ref_h_samples.clear()
                        self.ref_crate_w = None
                        self.ref_crate_h = None
                        self._roi_span_reject_streak = 0

            # Pass-Once-and-Move-On: once a crate passes cleanly (or was already logged), freeze its verdict and stop re-counting
            if (track.is_passed_locked or track.is_logged) and track.locked_result is not None:
                lr = track.locked_result
                if track.is_passed_locked:
                    track.raw_optical_packets = int(lr.get("raw_optical_packets", track.raw_optical_packets))
                track.temporal_smoothed_packets = lr["temporal_smoothed_packets"]
                track.verified_packets = lr["verified_packets"]
                track.expected_packets = lr["expected_packets"]
                track.is_compensated = lr.get("is_compensated", False)
                track.compensation_type = lr["compensation_type"]
                track.regulation_note = lr["regulation_note"]
                track.regulation_confidence = lr["regulation_confidence"]
                crate["is_scanning"] = False
                crate["dominant_id"] = lr["dominant_id"]
                crate["variant_counts"] = dict(lr["variant_counts"])
            elif len(track.roi_observations) > 0 and (in_roi or track.locked_result is None):
                fallback_dom = crate.get("dominant_id") or "blue_500"
                consensus = self._compute_pass_consensus(
                    track,
                    fallback_dom_id=fallback_dom,
                    error_correction=effective_correction,
                )
                dom_id = consensus["dominant_id"]
                verif_pkts = consensus["verified_packets"]
                exp_pkts = consensus["expected_packets"]
                is_comp = consensus["is_compensated"]

                track.temporal_smoothed_packets = consensus["temporal_smoothed_packets"]
                track.verified_packets = verif_pkts
                track.expected_packets = exp_pkts
                track.is_compensated = is_comp
                track.regulation_note = consensus["regulation_note"]
                track.regulation_confidence = consensus["regulation_confidence"]
                track.compensation_type = consensus["compensation_type"]

                sig_cons = {k: v for k, v in consensus["variant_counts"].items() if v >= 2 or k == dom_id}
                is_pure_cons = len(sig_cons) <= 1
                frame_agrees_pass = (
                    in_roi
                    and dom_id != "empty_crate"
                    and is_pure_cons
                    and verif_pkts == exp_pkts
                    and (
                        (dom_id == "blue_200" and raw_pkt_count > 0)
                        or raw_pkt_count == exp_pkts
                        or (effective_correction and raw_pkt_count > 0 and abs(raw_pkt_count - exp_pkts) == 1)
                    )
                )
                if frame_agrees_pass:
                    track.pass_confirm_frames += 1
                elif in_roi:
                    track.pass_confirm_frames = max(0, track.pass_confirm_frames - 1)

                lock_ready = track.entered_center_gate and (
                    track.consecutive_roi_frames >= 6 or track.is_stable_locked
                )
                pass_lock_ready = (
                    in_roi
                    and track.entered_center_gate
                    and dom_id != "empty_crate"
                    and is_pure_cons
                    and verif_pkts == exp_pkts
                    and track.pass_confirm_frames >= 5
                    and track.frames_in_roi >= 5
                )

                if lock_ready or pass_lock_ready:
                    track.locked_result = {
                        "dominant_id": dom_id,
                        "raw_optical_packets": consensus["raw_optical_packets"],
                        "temporal_smoothed_packets": track.temporal_smoothed_packets,
                        "verified_packets": verif_pkts,
                        "expected_packets": exp_pkts,
                        "is_compensated": is_comp,
                        "compensation_type": track.compensation_type,
                        "regulation_note": track.regulation_note,
                        "regulation_confidence": track.regulation_confidence,
                        "variant_counts": dict(consensus["variant_counts"]),
                    }
                    if lock_ready:
                        track.is_stable_locked = True
                    if pass_lock_ready:
                        track.is_passed_locked = True

                crate["is_scanning"] = False
                crate["dominant_id"] = dom_id
                crate["variant_counts"] = dict(consensus["variant_counts"])

            elif track.locked_result is not None and track.entered_center_gate:
                # Crate is exiting frame after full ROI & center-gate inspection: preserve its locked verdict
                lr = track.locked_result
                track.temporal_smoothed_packets = lr["temporal_smoothed_packets"]
                track.verified_packets = lr["verified_packets"]
                track.expected_packets = lr["expected_packets"]
                track.is_compensated = lr.get("is_compensated", False)
                track.compensation_type = lr["compensation_type"]
                track.regulation_note = lr["regulation_note"]
                track.regulation_confidence = lr["regulation_confidence"]
                crate["is_scanning"] = False
                crate["dominant_id"] = lr["dominant_id"]
                crate["variant_counts"] = lr["variant_counts"]

            else:
                # Crate is partially entering edge of frame: scan without defect alarm
                combined_variants = Counter()
                for v_dict in track.variant_history:
                    for k, v in v_dict.items():
                        combined_variants[k] += float(v)
                cur_vc = crate.get("variant_counts", {})
                cur_total = sum(cur_vc.values())
                cur_b200 = cur_vc.get("blue_200", 0)
                weighted_lead = (
                    max(combined_variants.items(), key=lambda x: x[1])[0]
                    if combined_variants
                    else crate.get("dominant_id", "blue_500")
                )
                dom_id = (
                    "blue_200"
                    if (weighted_lead == "blue_200" or (cur_b200 >= 3 and cur_total > 0 and (cur_b200 / cur_total) >= 0.40))
                    else weighted_lead
                )
                verif_pkts, exp_pkts, is_comp, overlap_note = resolve_crate_capacity(
                    dom_id, raw_pkt_count, error_correction=False
                )
                track.temporal_smoothed_packets = verif_pkts if dom_id == "blue_200" else raw_pkt_count
                track.verified_packets = verif_pkts
                track.expected_packets = exp_pkts
                track.is_compensated = is_comp
                track.compensation_type = "SCANNING"
                track.regulation_note = "Entering Inspection Zone"
                track.regulation_confidence = 1.0
                crate["is_scanning"] = True
                crate["dominant_id"] = dom_id
                if dom_id == "blue_200" and verif_pkts == 60:
                    crate["variant_counts"]["blue_200"] = 60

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
            crate["frames_in_roi"] = track.frames_in_roi
            crate["in_roi"] = track.in_roi
            crate["is_edge_clipped"] = track.is_edge_clipped
            crate["is_logged"] = track.is_logged
            crate["is_passed_locked"] = track.is_passed_locked
            crate["velocity"] = track.velocity

            # Center-gate readiness: on moving belts wait until well centered with consecutive clean ROI frames
            exiting_with_lock = (not track.in_roi) and track.entered_center_gate and (track.locked_result is not None)
            crate["in_center_gate"] = bool(
                (in_center_band_for_crate and track.in_roi and track.consecutive_roi_frames >= 3)
                or exiting_with_lock
            )

        # Age unmatched tracks and prune disappeared tracks (promoting qualified exits before deletion)
        for tid in list(self.tracks.keys()):
            if tid not in matched_track_ids:
                tr = self.tracks[tid]
                tr.frames_since_seen += 1
                tr.in_roi = False
                tr.consecutive_roi_frames = 0
                if not tr.entered_center_gate and not tr.is_passed_locked:
                    tr.frames_in_roi = 0
                    tr.max_consecutive_roi_frames = 0
                    tr.is_stable_locked = False
                    tr.roi_history.clear()
                    tr.roi_variant_history.clear()
                    tr.roi_observations.clear()
                    tr.locked_result = None
                    tr.pass_confirm_frames = 0
                    tr.best_snapshot_frame = None
                    tr.best_snapshot_score = (-1, -1, -1, -1, -1e9)
                if tr.frames_since_seen > self.max_disappeared:
                    if tr.is_logged and not self._has_track_exited_frame(tr, img_w, img_h):
                        last_seen_step = max(0, self.frame_step - tr.frames_since_seen)
                        self.logged_occupancy.append(
                            self._build_logged_occupancy(tr, last_seen_step, now_t, was_stall=False)
                        )
                    elif (
                        self._is_track_qualified_for_exit(tr)
                        and self._has_track_exited_frame(tr, img_w, img_h)
                        and tid not in self.pending_exits
                    ):
                        self.pending_exits[tid] = self._build_exit_record(tr)
                    del self.tracks[tid]

        # The capture loop journals qualified exits before advancing another frame.
        return segmented_crates, displacements, vectors

    def _find_matching_logged_occupancy(self, crate: Dict[str, Any], now_t: float) -> Optional[int]:
        bx1, by1, bx2, by2 = crate["bbox"]
        cx, cy = crate["center"]
        cr_w = float(max(1, bx2 - bx1))
        cr_h = float(max(1, by2 - by1))
        diag = max(40.0, float(np.hypot(cr_w, cr_h)))
        vc = crate.get("variant_counts", {})
        cr_dom = crate.get("dominant_id") or (max(vc.items(), key=lambda x: x[1])[0] if vc else "none")
        raw_pkts = int(crate.get("total_optical_packets", 0))

        best_idx = None
        best_score = float("inf")
        for idx, occ in enumerate(self.logged_occupancy):
            ob = occ["bbox"]
            occ_w = float(max(1, ob[2] - ob[0]))
            occ_h = float(max(1, ob[3] - ob[1]))
            if not (0.55 <= (cr_w / occ_w) <= 1.80 and 0.55 <= (cr_h / occ_h) <= 1.80):
                continue
            occ_dom = occ["dominant_id"]
            if not (
                occ_dom in ("none", "empty_crate")
                or cr_dom == "none"
                or raw_pkts < 3
                or occ_dom == cr_dom
            ):
                continue
            dt_frames = float(max(0, self.frame_step - occ["last_seen_step"]))
            dt_secs = max(0.0, now_t - occ["last_seen_at"])
            vx, vy = occ["velocity"]
            v_mag = float(np.hypot(vx, vy))
            iou_static = self._compute_iou(crate["bbox"], ob)
            dist_static = float(np.hypot(cx - occ["center"][0], cy - occ["center"][1]))

            matched = False
            if occ["was_stall"]:
                if iou_static >= 0.45 or dist_static <= 0.30 * diag:
                    matched = dt_secs <= 15.0
                elif v_mag >= 1.5 and dt_secs <= 2.5:
                    dx = cx - occ["center"][0]
                    dy = cy - occ["center"][1]
                    forward_dot = dx * vx + dy * vy
                    perp = abs(dx * vy - dy * vx) / v_mag
                    matched = (forward_dot > 0.0) and (dist_static <= 0.85 * diag) and (perp <= 0.30 * diag)
            elif v_mag < 2.5:
                matched = (dt_frames <= 150.0) and (iou_static >= 0.35 or dist_static <= 0.40 * diag)
            elif dt_frames <= 45.0:
                pred_cx = occ["center"][0] + vx * dt_frames
                pred_cy = occ["center"][1] + vy * dt_frames
                sx = int(round(pred_cx - occ["center"][0]))
                sy = int(round(pred_cy - occ["center"][1]))
                pred_box = [ob[0] + sx, ob[1] + sy, ob[2] + sx, ob[3] + sy]
                iou_pred = self._compute_iou(crate["bbox"], pred_box)
                dist_pred = float(np.hypot(cx - pred_cx, cy - pred_cy))
                forward_dot = (cx - occ["center"][0]) * vx + (cy - occ["center"][1]) * vy
                matched = (iou_pred >= 0.25 or dist_pred <= 0.45 * diag) and (forward_dot >= -0.15 * diag * v_mag)

            if matched:
                score = dist_static - iou_static * diag
                if score < best_score:
                    best_score = score
                    best_idx = idx
        return best_idx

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
# Video Stream & Crate Vision Worker (Non-Blocking Threaded Capture Engine)
# -----------------------------------------------------------------------------
class CameraThreadReader:
    """Dedicated background worker for reading video/camera frames.
    - Video files use GPU NVDEC+scale_cuda via ffmpeg when available (with OpenCV fallback)
      and bounded queue backpressure + native FPS pacing (zero dropped frames).
    - Live cameras keep latest-frame semantics so latency never accumulates.
    - Oversized inputs (e.g. 4K) are downscaled to <=1280px wide once on decode."""
    MAX_WORK_WIDTH = 1280

    def __init__(
        self,
        cap,
        is_video: bool = False,
        video_path: Optional[str] = None,
        read_failure_timeout_s: float = 2.5,
    ):
        self.cap = cap
        self.is_video = is_video
        self.video_path = video_path
        self.read_failure_timeout_s = max(0.05, float(read_failure_timeout_s))
        self.disconnected = False
        self.lock = threading.RLock()
        self.running = True
        self.frames = LatestFrame()
        self.frame_id = 0
        self.loop_epoch = 0
        self.decode_mode = "VIDEO" if is_video else "CPU"
        raw_fps = float(cap.get(cv2.CAP_PROP_FPS) or 0.0) if (is_video and cap) else 30.0
        self.video_fps = max(10.0, min(60.0, raw_fps)) if raw_fps > 1.0 else 25.0
        self._total_frames = int(cap.get(cv2.CAP_PROP_FRAME_COUNT) or 0) if (is_video and cap) else 0
        self._orig_w = int(cap.get(cv2.CAP_PROP_FRAME_WIDTH) or 0) if (is_video and cap) else 0
        self._orig_h = int(cap.get(cv2.CAP_PROP_FRAME_HEIGHT) or 0) if (is_video and cap) else 0
        self._ffmpeg_proc = None
        self._video_queue: queue.Queue = queue.Queue(maxsize=4)
        self.thread = threading.Thread(target=self._worker, daemon=True)
        self.thread.start()

    @classmethod
    def _normalize_frame(cls, frame: np.ndarray) -> np.ndarray:
        h, w = frame.shape[:2]
        if w > cls.MAX_WORK_WIDTH:
            new_h = max(1, int(round(h * (cls.MAX_WORK_WIDTH / float(w)))))
            return cv2.resize(frame, (cls.MAX_WORK_WIDTH, new_h), interpolation=cv2.INTER_AREA)
        return frame

    def _worker(self):
        if self.is_video:
            if self.video_path and self._orig_w > 0 and self._orig_h > 0 and shutil.which("ffmpeg"):
                if self._ffmpeg_cuda_video_worker():
                    return
            self._video_worker()
            return
        last_ok = time.perf_counter()
        backoff_s = 0.02
        while self.running:
            if not self.cap or not self.cap.isOpened():
                if (time.perf_counter() - last_ok) >= self.read_failure_timeout_s:
                    self.disconnected = True
                    break
                time.sleep(backoff_s)
                backoff_s = min(0.25, backoff_s * 1.5)
                continue
            try:
                ret, frame = self.cap.read()
                if (
                    ret
                    and frame is not None
                    and getattr(frame, "size", 0) > 0
                    and len(frame.shape) >= 2
                    and frame.shape[0] >= 2
                    and frame.shape[1] >= 2
                ):
                    captured_at = time.perf_counter()
                    last_ok = captured_at
                    backoff_s = 0.02
                    norm_f = self._normalize_frame(frame)
                    hq = frame if frame.shape[1] > norm_f.shape[1] else None
                    self.frames.publish(norm_f, captured_at, hq_image=hq)
                else:
                    if (time.perf_counter() - last_ok) >= self.read_failure_timeout_s:
                        self.disconnected = True
                        break
                    time.sleep(backoff_s)
                    backoff_s = min(0.25, backoff_s * 1.5)
            except Exception:
                if (time.perf_counter() - last_ok) >= self.read_failure_timeout_s:
                    self.disconnected = True
                    break
                time.sleep(backoff_s)
                backoff_s = min(0.25, backoff_s * 1.5)

    def _ffmpeg_cuda_video_worker(self) -> bool:
        """Decode video files on GPU via NVDEC (preserving full-res hq_image when oversized). Returns True if it ran frames."""
        import subprocess
        want_fullres = os.environ.get("AAVIN_VIDEO_FULLRES_PASS2", "1") == "1"
        fullres_nv12 = (
            want_fullres
            and self._orig_w > self.MAX_WORK_WIDTH
            and (self._orig_w % 2 == 0)
            and (self._orig_h % 2 == 0)
        )
        if fullres_nv12:
            dec_w, dec_h = self._orig_w, self._orig_h
            vf = "hwdownload,format=nv12"
            pix_fmt = "nv12"
            frame_bytes = dec_w * dec_h * 3 // 2
        else:
            dec_w = min(self.MAX_WORK_WIDTH, self._orig_w)
            dec_h = max(2, int(round(self._orig_h * (dec_w / float(max(1, self._orig_w))))))
            if dec_h % 2 != 0:
                dec_h -= 1
            vf = f"scale_cuda={dec_w}:{dec_h},hwdownload,format=nv12"
            pix_fmt = "bgr24"
            frame_bytes = dec_w * dec_h * 3
        cmd = [
            "ffmpeg", "-hide_banner", "-loglevel", "error",
            "-stream_loop", "-1",
            "-hwaccel", "cuda", "-hwaccel_output_format", "cuda",
            "-i", str(self.video_path),
            "-vf", vf,
            "-f", "rawvideo", "-pix_fmt", pix_fmt, "pipe:1",
        ]
        try:
            proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=frame_bytes * 2)
            self._ffmpeg_proc = proc
        except Exception:
            return False

        frame_interval = 1.0 / max(1.0, self.video_fps)
        next_emit = time.perf_counter()
        produced = 0
        try:
            while self.running and proc.poll() is None:
                if fullres_nv12:
                    raw_buf = proc.stdout.read(frame_bytes)
                    if not raw_buf or len(raw_buf) < frame_bytes:
                        break
                    nv12 = np.frombuffer(raw_buf, dtype=np.uint8).reshape((dec_h * 3 // 2, dec_w))
                    hq_frame = cv2.cvtColor(nv12, cv2.COLOR_YUV2BGR_NV12)
                    frame = self._normalize_frame(hq_frame)
                else:
                    frame = read_bgr_frame(proc.stdout, dec_w, dec_h)
                    hq_frame = None
                    if frame is None:
                        break
                self.decode_mode = "NVDEC"
                produced += 1
                looped = (self._total_frames > 0 and produced > 1 and (produced % self._total_frames) == 1)

                now = time.perf_counter()
                wait_s = next_emit - now
                if wait_s > 0.001:
                    time.sleep(min(wait_s, 0.05))
                next_emit = max(time.perf_counter(), next_emit + frame_interval)

                self._queue_video_frame(frame, looped, hq_image=hq_frame)
        except Exception:
            pass
        finally:
            try:
                proc.terminate()
                proc.wait(timeout=0.5)
            except Exception:
                try:
                    proc.kill()
                except Exception:
                    pass
            self._ffmpeg_proc = None
        if self.running and produced:
            self.loop_epoch += 1
        return not self.running

    def _video_worker(self):
        self.decode_mode = "VIDEO"
        frame_interval = 1.0 / max(1.0, self.video_fps)
        next_emit = time.perf_counter()
        while self.running:
            if not self.cap or not self.cap.isOpened():
                time.sleep(0.02)
                continue
            try:
                ret, frame = self.cap.read()
                looped = False
                if not ret or frame is None:
                    # Video file reached EOF: Rewind and signal loop_epoch increment
                    self.cap.set(cv2.CAP_PROP_POS_FRAMES, 0)
                    ret, frame = self.cap.read()
                    looped = True
                if not ret or frame is None:
                    time.sleep(0.02)
                    continue

                norm_f = self._normalize_frame(frame)
                hq = frame if frame.shape[1] > norm_f.shape[1] else None
                now = time.perf_counter()
                wait_s = next_emit - now
                if wait_s > 0.001:
                    time.sleep(min(wait_s, 0.05))
                next_emit = max(time.perf_counter(), next_emit + frame_interval)

                self._queue_video_frame(norm_f, looped, hq_image=hq)
            except Exception:
                time.sleep(0.02)

    def _queue_video_frame(self, image, looped, hq_image: Optional[np.ndarray] = None):
        if looped:
            self.loop_epoch += 1
        self.frame_id += 1
        frame = CapturedFrame(image, time.perf_counter(), self.frame_id, self.loop_epoch, hq_image=hq_image)
        while self.running:
            try:
                self._video_queue.put(frame, timeout=0.1)
                return
            except queue.Full:
                continue

    def wait_for_frame(self, after):
        if not self.is_video:
            return self.frames.wait(after)
        try:
            return self._video_queue.get(timeout=0.25)
        except queue.Empty:
            return None

    def stop(self):
        self.running = False
        self.frames.close()
        if getattr(self, "_ffmpeg_proc", None) is not None:
            try:
                self._ffmpeg_proc.terminate()
                self._ffmpeg_proc.wait(timeout=0.5)
            except Exception:
                try:
                    self._ffmpeg_proc.kill()
                except Exception:
                    pass
            self._ffmpeg_proc = None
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


class NVENCHLSStreamer:
    """Hardware-accelerated H.264 NVENC HLS stream encoder (active when AAVIN_NVENC_HLS=1 or requested)."""

    def __init__(self, hls_dir: Path, fps: int = 30):
        self.hls_dir = Path(hls_dir)
        self.hls_dir.mkdir(parents=True, exist_ok=True)
        self.fps = fps
        self.proc = None
        self.size: Optional[Tuple[int, int]] = None
        self.enabled = os.environ.get("AAVIN_NVENC_HLS", "0") == "1"
        self.lock = threading.Lock()
        self.queue: queue.Queue = queue.Queue(maxsize=4)
        self.running = True
        self.stopped = threading.Event()
        self.thread = threading.Thread(target=self._worker, daemon=True, name="NVENCHLS")
        self.thread.start()

    def activate(self) -> None:
        self.enabled = True

    def push(self, frame: np.ndarray) -> None:
        if not self.enabled or not self.running:
            return
        try:
            self.queue.put_nowait((frame, time.perf_counter()))
        except queue.Full:
            try:
                self.queue.get_nowait()
                self.queue.put_nowait((frame, time.perf_counter()))
            except (queue.Empty, queue.Full):
                pass

    def _start_ffmpeg(self, w: int, h: int) -> None:
        import subprocess
        self._stop_ffmpeg()
        if w % 2 != 0:
            w -= 1
        if h % 2 != 0:
            h -= 1
        playlist = self.hls_dir / "stream.m3u8"
        cmd = [
            "ffmpeg", "-hide_banner", "-loglevel", "error", "-y",
            "-f", "rawvideo", "-pix_fmt", "bgr24", "-s", f"{w}x{h}", "-r", str(self.fps),
            "-i", "pipe:0",
            "-c:v", "h264_nvenc", "-preset", "p1", "-tune", "ull", "-zerolatency", "1",
            "-pix_fmt", "yuv420p", "-g", str(self.fps), "-rc", "cbr",
            "-b:v", "2500k", "-maxrate", "2500k", "-bufsize", "2500k",
            "-f", "hls", "-hls_time", "1", "-hls_list_size", "4",
            "-hls_flags", "delete_segments+program_date_time+independent_segments",
            str(playlist),
        ]
        try:
            self.proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            self.size = (w, h)
        except Exception:
            self.proc = None

    def _stop_ffmpeg(self) -> None:
        if self.proc is not None:
            try:
                self.proc.terminate()
                self.proc.wait(timeout=0.5)
            except Exception:
                try:
                    self.proc.kill()
                    self.proc.wait(timeout=0.3)
                except Exception:
                    pass
            self.proc = None
            self.size = None

    def _worker(self) -> None:
        latest = None
        next_frame = next_retry = 0.0
        while self.running:
            if latest is None:
                try:
                    latest = self.queue.get(timeout=0.3)
                except queue.Empty:
                    continue
                next_frame = time.perf_counter()
            if self.stopped.wait(max(0, next_frame - time.perf_counter())):
                return
            for _ in range(self.queue.maxsize):
                try:
                    latest = self.queue.get_nowait()
                except queue.Empty:
                    break
            frame, ingested = latest
            now = time.perf_counter()
            if now - ingested > 0.5:
                latest = None
                continue
            next_frame = max(next_frame + 1 / self.fps, now)
            h, w = frame.shape[:2]
            tw = w - (w % 2)
            th = h - (h % 2)
            with self.lock:
                if self.proc is None or self.proc.poll() is not None or self.size != (tw, th):
                    if now < next_retry:
                        continue
                    next_retry = now + 1
                    self._start_ffmpeg(tw, th)
                proc = self.proc
            if proc is None or proc.stdin is None:
                continue
            try:
                sub = frame[:th, :tw]
                proc.stdin.write(memoryview(np.ascontiguousarray(sub)).cast("B"))
            except Exception:
                with self.lock:
                    self._stop_ffmpeg()

    def stop(self) -> None:
        self.running = False
        self.stopped.set()
        with self.lock:
            self._stop_ffmpeg()
        if self.thread.is_alive():
            try:
                self.thread.join(timeout=0.6)
            except Exception:
                pass


nvenc_hls = NVENCHLSStreamer(DATA_DIR / "static" / "hls")

_CRATE_ID_INSTANCE_TAG = os.urandom(2).hex()
_CRATE_ID_COUNTER = itertools.count(1)
_CRATE_ID_LOCK = threading.Lock()


def _generate_unique_crate_id(now_dt: datetime, tid: Optional[int]) -> str:
    with _CRATE_ID_LOCK:
        seq = next(_CRATE_ID_COUNTER)
    tid_suffix = f"-T{int(tid)}" if tid is not None else ""
    return (
        f"CR-{now_dt.strftime('%Y%m%d-%H%M%S')}{now_dt.microsecond // 1000:03d}"
        f"-{_CRATE_ID_INSTANCE_TAG}{seq:04x}{tid_suffix}"
    )


class VideoCameraStream:
    def __init__(self, start_capture=True):
        self.reader: Optional[CameraThreadReader] = None
        self.is_running = True
        self.current_raw_frame = None
        self.current_annotated_frame = None
        self.current_mjpeg_part: Optional[bytes] = None
        self.current_jpeg_seq = 0
        self.capture_errors = 0
        self.audit_errors = 0
        self.pending_retry = None
        self._frozen_pending_exits: List[Tuple[int, datetime, Dict[str, Any], np.ndarray, Optional[int], int, Any]] = []
        self._journal_warn_sent = False
        self.last_capture_at = None
        self.frame_lock = threading.RLock()
        self.frame_cond = threading.Condition(self.frame_lock)
        self.switch_lock = threading.RLock()
        self.stream_subscribers = 0
        self.target_stream_fps = max(1, min(60, int(os.environ.get("AAVIN_STREAM_FPS", "30"))))
        self.stream_quality = max(50, min(95, int(os.environ.get("AAVIN_STREAM_QUALITY", "82"))))
        self.stream_width = max(0, int(os.environ.get("AAVIN_STREAM_WIDTH", "0")))
        self._encode_lock = threading.Lock()
        self._encode_event = threading.Event()
        self._pending_encode_frame: Optional[Tuple[np.ndarray, float]] = None
        self._async_encode_fps = 0.0
        self._encode_cuda_stream = None
        self._encode_host_frame = None
        self._encode_device_frame = None
        self._encode_torch = None
        self._encode_tv = None
        try:
            import torch as _torch
            import torchvision as _tv
            if _torch.cuda.is_available() and hasattr(_tv.io, "encode_jpeg"):
                self._encode_torch = _torch
                self._encode_tv = _tv
                self._encode_cuda_stream = _torch.cuda.Stream(device=0)
        except Exception:
            pass
        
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
        self.source_session_id = 1
        self._logged_track_keys: set[Tuple[int, int]] = set()
        self._logged_track_order: deque[Tuple[int, int]] = deque(maxlen=2048)

        # Initialize clean white placeholder frame
        self._init_placeholder_frame()

        if start_capture:
            snapshot_writer.start(self)
            self._encode_thread = threading.Thread(target=self._encode_worker, daemon=True)
            self._encode_thread.start()
            self.thread = threading.Thread(target=self._capture_loop, daemon=True)
            self.thread.start()

    def add_stream_subscriber(self) -> None:
        with self.frame_lock:
            self.stream_subscribers += 1

    def remove_stream_subscriber(self) -> None:
        with self.frame_lock:
            self.stream_subscribers = max(0, self.stream_subscribers - 1)

    def _encode_jpeg_bytes(self, frame: np.ndarray) -> Optional[np.ndarray]:
        """Encode a BGR frame to JPEG bytes, using CUDA nvJPEG when available."""
        h, w = frame.shape[:2]
        target_w = self.stream_width if (0 < self.stream_width < w) else 0
        target_h = max(1, round(h * target_w / w)) if target_w else 0

        if self._encode_cuda_stream is not None:
            torch = self._encode_torch
            tv = self._encode_tv
            with torch.cuda.stream(self._encode_cuda_stream):
                if self._encode_host_frame is None or tuple(self._encode_host_frame.shape) != frame.shape:
                    self._encode_host_frame = torch.empty(frame.shape, dtype=torch.uint8, pin_memory=True)
                    self._encode_device_frame = torch.empty_like(self._encode_host_frame, device="cuda")
                np.copyto(self._encode_host_frame.numpy(), frame)
                self._encode_device_frame.copy_(self._encode_host_frame, non_blocking=True)
                chw = self._encode_device_frame.flip(2).permute(2, 0, 1)
                if target_w:
                    chw = torch.nn.functional.interpolate(
                        chw.unsqueeze(0).float(),
                        size=(target_h, target_w),
                        mode="bilinear",
                        align_corners=False,
                    ).squeeze(0).clamp(0, 255).to(torch.uint8)
                else:
                    chw = chw.contiguous()
                jpg_tensor = tv.io.encode_jpeg(chw, quality=self.stream_quality)
                buf = jpg_tensor.cpu().numpy()
            self._encode_cuda_stream.synchronize()
            return buf

        if target_w:
            frame = cv2.resize(frame, (target_w, target_h), interpolation=cv2.INTER_AREA)
        ok, buf = cv2.imencode(".jpg", frame, [cv2.IMWRITE_JPEG_QUALITY, self.stream_quality])
        return buf if ok else None

    def _encode_worker(self):
        """Dedicated background JPEG encoder so inference never stalls on MJPEG compression."""
        next_encode = last_ready = 0.0
        while self.is_running:
            self._encode_event.wait(timeout=0.2)
            delay = next_encode - time.perf_counter()
            if delay > 0 and self.is_running:
                time.sleep(delay)
            with self._encode_lock:
                self._encode_event.clear()
                pending = self._pending_encode_frame
                self._pending_encode_frame = None
            if pending is None or not self.is_running or self.stream_subscribers <= 0:
                continue
            frame, captured_at = pending
            next_encode = time.perf_counter() + 1.0 / self.target_stream_fps
            try:
                buf = self._encode_jpeg_bytes(frame)
            except Exception:
                continue
            if buf is None:
                continue
            header = f"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {buf.nbytes}\r\n\r\n".encode("ascii")
            part = b"".join((header, memoryview(buf), b"\r\n"))
            done = time.perf_counter()
            pipeline_timings.record("capture_to_preview_ready", captured_at, done)
            if last_ready > 0:
                inst = 1.0 / max(done - last_ready, 1e-5)
                self._async_encode_fps = 0.85 * self._async_encode_fps + 0.15 * inst if self._async_encode_fps > 0 else inst
            last_ready = done
            with self.frame_cond:
                self.current_mjpeg_part = part
                self.current_jpeg_seq += 1
                self.frame_cond.notify_all()

    def _encode_for_stream(self, frame: np.ndarray, captured_at: float):
        """Hand off latest frame to async JPEG encoder thread without blocking inference."""
        if self.stream_subscribers <= 0:
            return
        with self._encode_lock:
            self._pending_encode_frame = (frame, captured_at)
            self._encode_event.set()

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
        with self.switch_lock:
            if self.pending_retry is not None:
                return False, "Waiting for inspection storage"
            return self._switch_source_locked(source)

    def _switch_source_locked(self, source):
        str_source = str(source).strip()
        masked_source = mask_rtsp_url(str_source) if str_source.lower().startswith("rtsp://") else str_source
        print(f"[Camera] Source switch requested to: {masked_source}")

        # 1. Hi-Focus CCTV Network IP Camera (RTSP)
        if str_source.lower() in ("cctv", "rtsp", "network", "hipc") or str_source.lower().startswith("rtsp://"):
            is_alias = str_source.lower() in ("cctv", "rtsp", "network", "hipc")
            rtsp_url = (os.environ.get("AAVIN_CCTV_RTSP", "").strip() or DEFAULT_CCTV_RTSP) if is_alias else str_source
            if is_alias and not has_cctv_credentials(rtsp_url):
                return False, "CCTV credentials not configured: set AAVIN_CCTV_RTSP or AAVIN_CCTV_PASS"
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
                self.active_source_label = f"CCTV RTSP ({masked_rtsp})"
                state.raw_camera_source = "cctv" if is_alias else str_source
                if is_alias:
                    state.camera_index = "cctv"
                else:
                    state.camera_index = masked_rtsp
                state.add_alert(f"Connected to CCTV RTSP ({masked_rtsp}) - Live feed active", "pass")
                self._reset_source_frame()
            return True, f"Connected to CCTV RTSP ({masked_rtsp})"

        # 2. Simulation Mode
        if str_source.lower() in ("simulation", "-1", "sim"):
            with self.switch_lock:
                if self.reader is not None:
                    self.reader.stop()
                    self.reader = None
                self.source_type = "sim"
                self.current_video_path = None
                self.active_source_label = "Conveyor Test Loop Simulation"
                state.raw_camera_source = -1
                state.camera_index = -1
                state.add_alert("Switched to Conveyor Test Loop Simulation", "info")
                self._reset_source_frame()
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
                self.reader = CameraThreadReader(new_cap, is_video=True, video_path=str(video_path))
                self.source_type = "video"
                self.current_video_path = str(video_path)
                self.active_source_label = f"Video: {video_path.name}"
                state.raw_camera_source = f"file:{video_path.name}"
                state.camera_index = f"file:{video_path.name}"
                state.add_alert(f"Loaded conveyor test video: {video_path.name}", "info")
                self._reset_source_frame()
            return True, f"Loaded conveyor test video: {video_path.name}"

        # 3. Hardware Camera Index (0, 1, 2, ...)
        try:
            cam_id = int(str_source)
        except ValueError:
            return False, f"Invalid camera selection: {str_source}"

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
                self._reset_source_frame()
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
                self._reset_source_frame()
            return True, f"Camera {cam_id} selected (Standby mode — ready for video input)"

    def _reset_source_frame(self):
        self._reset_motion_detector()
        self.last_capture_at = None
        with state.lock:
            state.current_frame_status = {
                **state.current_frame_status, "has_crate": False, "inspection_ready": False, "pipeline_status": "STANDBY",
                "capture_fps": 0.0, "inference_fps": 0.0, "skipped_live_frames": 0,
                "source_frame_id": None,
            }

    def stop(self):
        """Cleanly stop background reader and capture threads, drain bounded exits, and release hardware."""
        self.is_running = False
        if hasattr(self, "_encode_event"):
            self._encode_event.set()
        with self.frame_cond:
            self.frame_cond.notify_all()
        with self.switch_lock:
            self._flush_frozen_exits_at_shutdown()
            if self.reader is not None:
                try:
                    self.reader.stop()
                except Exception:
                    pass
                self.reader = None
        if hasattr(self, "_encode_thread") and self._encode_thread.is_alive():
            try:
                self._encode_thread.join(timeout=0.6)
            except Exception:
                pass
        if hasattr(self, "thread") and self.thread.is_alive():
            try:
                self.thread.join(timeout=1.0)
            except Exception:
                pass

    def _is_track_session_logged(self, session_id: int, track_id: Optional[int]) -> bool:
        if track_id is None:
            return False
        return (int(session_id), int(track_id)) in self._logged_track_keys

    def _mark_track_session_logged(self, session_id: int, track_id: Optional[int]) -> None:
        if track_id is None:
            return
        key = (int(session_id), int(track_id))
        if key not in self._logged_track_keys:
            if len(self._logged_track_order) >= self._logged_track_order.maxlen:
                oldest = self._logged_track_order.popleft()
                self._logged_track_keys.discard(oldest)
            self._logged_track_order.append(key)
            self._logged_track_keys.add(key)

    def _reset_motion_detector(self):
        self._prev_scene_thumb = None
        self.source_session_id += 1
        if self.motion_detector is not None:
            try:
                self.motion_detector.prev_gray = None
                self.motion_detector.history.clear()
                if hasattr(self.motion_detector, "vx_history"):
                    self.motion_detector.vx_history.clear()
                if hasattr(self.motion_detector, "vy_history"):
                    self.motion_detector.vy_history.clear()
                if hasattr(self.motion_detector, "dominant_axis"):
                    self.motion_detector.dominant_axis = "auto"
            except Exception:
                pass
        if hasattr(self, "accuracy_regulator") and self.accuracy_regulator is not None:
            self.accuracy_regulator.reset()
        self.last_logged_crate_center = None

    def _capture_loop(self):
        initial_src = getattr(state, "raw_camera_source", state.camera_index)
        print(f"[Camera] Initializing capture loop on camera {state.camera_index}...")
        ok, _ = self.switch_source(initial_src)
        if not ok:
            with self.switch_lock:
                self.source_type = "unavailable"
                self._reset_source_frame()

        test_images = list((ROOT_DIR / "aavin_deployment_package" / "test_samples").glob("*.jpg"))
        if not test_images:
            test_images = list((ROOT_DIR / "dataset" / "test" / "images").glob("*.jpg"))
        sample_idx = 0
        last_sample_switch = time.time()

        prev_time = time.perf_counter()
        fps = 0.0
        capture_fps = 0.0
        encode_fps = 0.0
        last_capture_time = 0.0
        last_source_timestamp = None
        last_processed_frame_id = -1
        processed_frame_idx = 0
        last_loop_epoch = 0
        last_sse_tick = 0.0
        last_reader = None
        last_source_type = None
        skipped_frames = 0
        last_frame_received = time.perf_counter()

        while self.is_running:
            frame = None
            is_stalled = False
            decode_mode = "SIM"
            captured_at = time.perf_counter()
            reader = None
            motion_dt = 1.0 / 30.0

            try:
                hq_frame = None
                with self.switch_lock:
                    if self.pending_retry is not None:
                        self._handle_crate_lifecycle(*self.pending_retry)
                    reader, source_type = self.reader, self.source_type
                    frame_session = self.source_session_id
                if self.pending_retry is not None or source_type == "unavailable":
                    time.sleep(0.25)
                    continue
                if reader is not last_reader or source_type != last_source_type:
                    last_reader = reader
                    last_source_type = source_type
                    last_processed_frame_id = -1
                    processed_frame_idx = 0
                    last_source_timestamp = None
                    last_capture_time = 0.0
                    last_loop_epoch = 0
                    last_frame_received = time.perf_counter()
                    capture_fps = fps = 0.0
                    prev_time = last_frame_received
                    skipped_frames = 0
                if source_type in ("camera", "video", "cctv"):
                    if reader is None:
                        time.sleep(0.02)
                        continue
                    t_wait = time.perf_counter()
                    sample = reader.wait_for_frame(last_processed_frame_id)
                    if sample is None:
                        now = time.perf_counter()
                        if source_type == "camera" and (
                            getattr(reader, "disconnected", False) or (now - last_frame_received) >= 2.5
                        ):
                            with self.switch_lock:
                                if reader is self.reader and self.is_running:
                                    fh_cur, fw_cur = (640, 480)
                                    if self.current_raw_frame is not None:
                                        fh_cur, fw_cur = self.current_raw_frame.shape[:2]
                                    self.accuracy_regulator.on_camera_reconnect_or_stall(
                                        fw_cur, fh_cur, belt_direction=getattr(state, "belt_direction", "auto")
                                    )
                                    try:
                                        reader.stop()
                                    except Exception:
                                        pass
                                    self.reader = None
                                    self.source_type = "standby"
                                    self.standby_cam_id = int(state.camera_index) if isinstance(state.camera_index, int) else 0
                                    self.active_source_label = f"Camera {self.standby_cam_id} (Recovering)"
                                    self._publish_stalled(reader, now - last_frame_received)
                            continue
                        if now - last_frame_received >= 2.0 and now - last_sse_tick >= 0.25:
                            with self.switch_lock:
                                if reader is self.reader and self.is_running:
                                    self._publish_stalled(reader, now - last_frame_received)
                                    last_sse_tick = now
                        continue
                    pipeline_timings.record("frame_wait", t_wait)
                    if not self.is_running or reader is not self.reader:
                        continue
                    last_frame_received = time.perf_counter()
                    new_epoch = sample.epoch != last_loop_epoch
                    captured_at = sample.captured_at
                    if not new_epoch and last_source_timestamp is not None:
                        step = max(1, sample.sequence - last_processed_frame_id)
                        interval = captured_at - last_source_timestamp
                        if interval > 0:
                            instant_rate = step / interval
                            capture_fps = 0.9 * capture_fps + 0.1 * instant_rate if capture_fps else instant_rate
                            motion_dt = interval
                        if source_type != "video":
                            skipped_frames += max(0, step - 1)
                    last_processed_frame_id = sample.sequence
                    last_source_timestamp = captured_at
                    frame = sample.image
                    hq_frame = getattr(sample, "hq_image", None)
                    decode_mode = reader.decode_mode
                    if source_type == "video":
                        motion_dt = 1.0 / reader.video_fps

                elif source_type == "standby":
                    frame = self._generate_standby_frame(getattr(self, "standby_cam_id", 0))
                    time.sleep(0.033)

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
                                        if self.source_type == "standby" and self.standby_cam_id == probe_cam_id:
                                            self.reader = CameraThreadReader(probe_cap, is_video=False)
                                            self.source_type = "camera"
                                            self.active_source_label = f"Camera {probe_cam_id}"
                                            self._reset_source_frame()
                                            state.add_alert(f"Camera {probe_cam_id} connected and streaming live!", "pass")
                                        else:
                                            probe_cap.release()
                                else:
                                    probe_cap.release()
                            else:
                                probe_cap.release()
                        except Exception:
                            pass

                    with self.switch_lock:
                        if self.source_type != "standby" or not self.is_running:
                            continue
                        now_cap = time.perf_counter()
                        if last_capture_time > 0:
                            inst = 1.0 / max(now_cap - last_capture_time, 1e-5)
                            capture_fps = 0.9 * capture_fps + 0.1 * inst if capture_fps > 0 else inst
                        last_capture_time = now_cap

                        self._encode_for_stream(frame, now_cap)
                        encode_fps = self._async_encode_fps

                        with self.frame_cond:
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
                                "fps": round(fps, 1),
                                "latency_ms": 0.5,
                                "capture_fps": round(capture_fps, 1),
                                "inference_fps": 0.0,
                                "encode_fps": round(encode_fps, 1),
                                "stream_fps": round(encode_fps, 1) if self.stream_subscribers > 0 else 0.0,
                                "frame_age_ms": 0.0,
                                "pipeline_status": "STANDBY",
                                "decode_mode": "STANDBY",
                                "stream_subscribers": self.stream_subscribers,
                                "conveyor_state": "STANDBY",
                                "conveyor_speed_px": 0.0,
                                "overlap_note": f"Camera {getattr(self, 'standby_cam_id', 0)} in Standby Mode",
                                "regulation_note": "Awaiting physical camera or OBS virtual stream connection",
                                "compensation_type": "DIRECT",
                                "is_compensated": False,
                                "active_is_passed_locked": False,
                            }
                        now_tick = time.perf_counter()
                        if (now_tick - last_sse_tick) >= 0.25:
                            last_sse_tick = now_tick
                            try:
                                sse_broker.publish("tick", build_stats_payload())
                            except Exception:
                                pass
                    continue

                else:
                    # Simulation mode (pre-cached normalized frames in RAM for true 30 FPS benchmark)
                    if not hasattr(self, "_sim_cache"):
                        self._sim_cache = []
                        for img_p in test_images:
                            im = cv2.imread(str(img_p))
                            if im is not None:
                                self._sim_cache.append(CameraThreadReader._normalize_frame(im))
                    if self._sim_cache:
                        if time.time() - last_sample_switch > 3.5:
                            sample_idx = (sample_idx + 1) % len(self._sim_cache)
                            last_sample_switch = time.time()
                        frame = self._sim_cache[sample_idx]
                    if frame is None:
                        frame = np.full((480, 640, 3), 255, dtype=np.uint8)
                        cv2.putText(frame, "Aavin Simulation Stream Active", (140, 240),
                                    cv2.FONT_HERSHEY_SIMPLEX, 0.7, (50, 50, 50), 2, cv2.LINE_AA)
                    time.sleep(0.018)

                if frame is None:
                    time.sleep(0.03)
                    continue

                now_cap = time.perf_counter()
                if source_type == "sim":
                    captured_at = now_cap
                    if last_capture_time > 0:
                        motion_dt = now_cap - last_capture_time
                        capture_fps = 0.9 * capture_fps + 0.1 / max(motion_dt, 1e-5)
                    last_capture_time = now_cap
                frame_age_s = now_cap - captured_at
                is_stalled = source_type in ("camera", "cctv") and frame_age_s > 2.0

                # 3. Run AI Model Inference directly on GPU (working resolution <= 1280px wide)
                t0 = time.perf_counter()
                locked_pass_boxes, track_dom_hints = self.accuracy_regulator.get_locked_and_dom_hints()
                cfg_axis = str(getattr(state, "conveyor_axis", "auto")).lower()
                refine_axis = (
                    cfg_axis
                    if cfg_axis in ("horizontal", "vertical")
                    else ("horizontal" if source_type == "cctv" else str(self.accuracy_regulator.motion_axis))
                )
                boxes, scores, classes = ai_engine.predict_bgr(frame, state.confidence_threshold)
                boxes, scores, classes = self._refine_small_crates(
                    frame,
                    boxes,
                    scores,
                    classes,
                    state.confidence_threshold,
                    max_crops=1,
                    hq_frame_bgr=hq_frame,
                    locked_pass_boxes=locked_pass_boxes,
                    track_dom_hints=track_dom_hints,
                    allow_tta=should_allow_tta(processed_frame_idx),
                    roi_margin=float(state.roi_margin),
                    motion_axis=refine_axis,
                )
                latency_ms = (time.perf_counter() - t0) * 1000.0
                ai_engine.record_latency(latency_ms)
                processed_frame_idx += 1

                curr_time = time.perf_counter()
                fps = 0.9 * fps + 0.1 * (1.0 / max(curr_time - prev_time, 1e-5)) if fps > 0 else (1.0 / max(curr_time - prev_time, 1e-5))
                prev_time = curr_time

                with self.switch_lock:
                    if not self.is_running or reader is not self.reader or source_type != self.source_type or frame_session != self.source_session_id:
                        continue
                    if reader is not None and new_epoch:
                        if source_type == "video":
                            self._reset_motion_detector()
                        else:
                            fh_cur, fw_cur = frame.shape[:2]
                            self.accuracy_regulator.on_camera_reconnect_or_stall(
                                fw_cur, fh_cur, belt_direction=getattr(state, "belt_direction", "auto")
                            )
                            if self.motion_detector is not None:
                                self.motion_detector.prev_gray = None
                                self.motion_detector.history.clear()
                        last_loop_epoch = sample.epoch
                    # 4. Segment Crates, Update Motion-Predicted Tracker & Motion State
                    track_start = time.perf_counter()
                    draw_overlay = (
                        self.stream_subscribers > 0
                        or nvenc_hls.enabled
                        or len(boxes) > 0
                        or bool(self.accuracy_regulator.tracks)
                    )
                    annotated_frame, frame_summary = self._process_detections(
                        frame.copy() if draw_overlay else frame,
                        boxes,
                        scores,
                        classes,
                        fps,
                        latency_ms,
                        is_stalled=is_stalled,
                        motion_dt=motion_dt,
                        raw_frame_bgr=frame,
                        draw_overlay=draw_overlay,
                    )

                    pipeline_timings.record("tracking_and_overlay", track_start)
                    pipeline_timings.record("capture_to_result", captured_at)

                    # Hand off to dedicated async JPEG encoder thread & optional NVENC HLS encoder
                    self._encode_for_stream(annotated_frame, captured_at)
                    nvenc_hls.push(annotated_frame)
                    encode_fps = self._async_encode_fps

                    telemetry = {
                        "fps": round(fps, 1),
                        "latency_ms": round(latency_ms, 1),
                        "capture_fps": round(capture_fps, 1),
                        "skipped_live_frames": skipped_frames,
                        "source_frame_id": last_processed_frame_id if reader is not None else None,
                        "inference_fps": round(fps, 1),
                        "encode_fps": round(encode_fps, 1),
                        "stream_fps": round(encode_fps, 1) if self.stream_subscribers > 0 else 0.0,
                        "frame_age_ms": round(frame_age_s * 1000.0, 1),
                        "pipeline_status": "STALE" if is_stalled else ("SIM" if source_type == "sim" else ("REPLAY" if source_type == "video" else "LIVE")),
                        "decode_mode": decode_mode,
                        "stream_subscribers": self.stream_subscribers,
                    }
                    frame_summary.update(telemetry)

                    with self.frame_cond:
                        self.current_raw_frame = frame
                        self.current_annotated_frame = annotated_frame
                    with state.lock:
                        self.last_capture_at = captured_at
                        state.current_frame_status = frame_summary

                    now_tick = time.perf_counter()
                    if (now_tick - last_sse_tick) >= 0.25:
                        last_sse_tick = now_tick
                        try:
                            sse_broker.publish("tick", build_stats_payload())
                        except Exception:
                            pass

                    # 5. Auto-trigger Crate Lifecycle
                    if not is_stalled:
                        self._handle_crate_lifecycle(frame_summary, annotated_frame)
            except Exception as e:
                self.capture_errors += 1
                print(f"[Capture Loop Exception]: {e}")
                time.sleep(0.03)

            if self.source_type == "sim":
                time.sleep(0.004)

    def _publish_stalled(self, reader, age):
        with state.lock:
            previous = state.current_frame_status
            state.current_frame_status = {
                **previous, "inspection_ready": False, "pipeline_status": "STALE", "decode_mode": reader.decode_mode,
                "has_crate": False, "is_stalled": True, "capture_fps": 0.0,
                "fps": 0.0, "inference_fps": 0.0, "encode_fps": 0.0, "stream_fps": 0.0,
                "frame_age_ms": round(age * 1000, 1),
            }
        sse_broker.publish("tick", build_stats_payload())

    @staticmethod
    def _is_candidate_in_roi(
        cb: np.ndarray,
        img_w: int,
        img_h: int,
        roi_margin: float = 0.20,
        motion_axis: str = "auto",
    ) -> bool:
        fw = float(max(1, int(img_w)))
        fh = float(max(1, int(img_h)))
        cx = (float(cb[0]) + float(cb[2])) * 0.5
        cy = (float(cb[1]) + float(cb[3])) * 0.5
        rm = float(roi_margin)
        if not np.isfinite(rm):
            rm = 0.20
        rm = max(0.08, min(0.35, rm))
        mx = float(max(24, int(fw * 0.045)))
        my = float(max(20, int(fh * 0.045)))
        clipped_x = float(cb[0]) <= mx or float(cb[2]) >= fw - mx
        clipped_y = float(cb[1]) <= my or float(cb[3]) >= fh - my
        axis = str(motion_axis).lower()
        if axis == "horizontal":
            return (rm * fw <= cx <= (1.0 - rm) * fw) and not clipped_x
        if axis == "vertical":
            return (rm * fh <= cy <= (1.0 - rm) * fh) and not clipped_y
        bw = max(1.0, float(cb[2] - cb[0]))
        bh = max(1.0, float(cb[3] - cb[1]))
        if bw >= 0.72 * fw and bh >= 0.72 * fh:
            return (0.15 * fw <= cx <= 0.85 * fw) and (0.15 * fh <= cy <= 0.85 * fh)
        return (
            rm * fw <= cx <= (1.0 - rm) * fw
            and rm * fh <= cy <= (1.0 - rm) * fh
            and not (clipped_x or clipped_y)
        )

    @staticmethod
    def _refine_small_crates(
        frame_bgr: np.ndarray,
        boxes: np.ndarray,
        scores: np.ndarray,
        classes: np.ndarray,
        conf_thresh: float,
        engine: Optional[AIModelEngine] = None,
        max_crops: int = 1,
        hq_frame_bgr: Optional[np.ndarray] = None,
        locked_pass_boxes: Optional[List[List[int]]] = None,
        track_dom_hints: Optional[Dict[Tuple[int, int], str]] = None,
        allow_tta: bool = True,
        roi_margin: float = 0.20,
        motion_axis: str = "auto",
    ) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
        """Run high-res crate-crop Pass 2 on active un-passed ROI crates with glare/TTA recovery."""
        if (
            os.environ.get("AAVIN_DISABLE_CRATE_REFINE", "0") == "1"
            or frame_bgr is None
            or frame_bgr.size == 0
            or len(boxes) == 0
        ):
            return boxes, scores, classes

        eng = engine if engine is not None else ai_engine
        img_h, img_w = frame_bgr.shape[:2]
        use_hq = (
            hq_frame_bgr is not None
            and hq_frame_bgr.size > 0
            and hq_frame_bgr.shape[1] > img_w
            and hq_frame_bgr.shape[0] > img_h
        )
        hq_h, hq_w = hq_frame_bgr.shape[:2] if use_hq else (img_h, img_w)
        scale_x = hq_w / float(max(1, img_w)) if use_hq else 1.0
        scale_y = hq_h / float(max(1, img_h)) if use_hq else 1.0

        crate_indices = [i for i, cid in enumerate(classes) if int(cid) in (0, 1)]
        if not crate_indices:
            return boxes, scores, classes

        # Map Pass-1 packets to their closest enclosing Pass-1 crate and drop crate-sized hallucinations
        pkt_indices = [
            i for i, cid in enumerate(classes)
            if int(cid) in VARIANTS and not VARIANTS[int(cid)].get("is_crate", False)
        ]
        pkt_assigned_crate: Dict[int, int] = {}
        crate_p1_pkts: Dict[int, List[int]] = {ci: [] for ci in crate_indices}
        dropped_p1_pkts = set()

        for pi in pkt_indices:
            pb = boxes[pi]
            px = float((pb[0] + pb[2]) * 0.5)
            py = float((pb[1] + pb[3]) * 0.5)
            best_ci = None
            best_dist = float("inf")
            for ci in crate_indices:
                cb = boxes[ci]
                cw = max(1.0, float(cb[2] - cb[0]))
                ch = max(1.0, float(cb[3] - cb[1]))
                if (cb[0] - 0.02 * cw <= px <= cb[2] + 0.02 * cw) and (cb[1] - 0.02 * ch <= py <= cb[3] + 0.02 * ch):
                    d = float(np.hypot(px - (cb[0] + cb[2]) * 0.5, py - (cb[1] + cb[3]) * 0.5))
                    if d < best_dist:
                        best_dist = d
                        best_ci = ci
            if best_ci is not None:
                if is_crate_sized_packet_box(pb, boxes[best_ci]):
                    dropped_p1_pkts.add(pi)
                else:
                    pkt_assigned_crate[pi] = best_ci
                    crate_p1_pkts[best_ci].append(pi)

        # Match crate boxes to locked/already-passed tracks to skip unnecessary GPU crop passes
        def _is_crate_passed_locked(cb: np.ndarray) -> bool:
            if not locked_pass_boxes:
                return False
            cx1, cy1, cx2, cy2 = float(cb[0]), float(cb[1]), float(cb[2]), float(cb[3])
            ca = max(1.0, (cx2 - cx1) * (cy2 - cy1))
            for lb in locked_pass_boxes:
                ix1 = max(cx1, float(lb[0]))
                iy1 = max(cy1, float(lb[1]))
                ix2 = min(cx2, float(lb[2]))
                iy2 = min(cy2, float(lb[3]))
                inter = max(0.0, ix2 - ix1) * max(0.0, iy2 - iy1)
                if inter <= 0.0:
                    continue
                la = max(1.0, float(lb[2] - lb[0]) * float(lb[3] - lb[1]))
                if (inter / max(1e-6, ca + la - inter)) >= 0.35:
                    return True
            return False

        def _get_dom_hint(cb: np.ndarray) -> Optional[str]:
            if not track_dom_hints:
                return None
            cpx = (float(cb[0]) + float(cb[2])) * 0.5
            cpy = (float(cb[1]) + float(cb[3])) * 0.5
            cw = max(1.0, float(cb[2] - cb[0]))
            best_d = cw * 0.45
            best_dom = None
            for (hx, hy), h_dom in track_dom_hints.items():
                d = float(np.hypot(cpx - hx, cpy - hy))
                if d < best_d:
                    best_d = d
                    best_dom = h_dom
            return best_dom

        # Select unclipped active ROI crates for high-resolution Pass-2 crop inference
        candidates: List[Tuple[int, float, int]] = []
        crate_dom_hints: Dict[int, Optional[str]] = {}
        for ci in crate_indices:
            cb = boxes[ci]
            cw = float(cb[2] - cb[0])
            ch = float(cb[3] - cb[1])
            if cw < 64.0 or ch < 64.0:
                continue
            if cw >= 0.65 * img_w or ch >= 0.65 * img_h:
                continue
            if cw < 0.10 * img_w or ch < 0.10 * img_h:
                continue
            if not VideoCameraStream._is_candidate_in_roi(
                cb, img_w, img_h, roi_margin=roi_margin, motion_axis=motion_axis
            ):
                continue
            if _is_crate_passed_locked(cb):
                continue
            p1_cls = [int(classes[pi]) for pi in crate_p1_pkts.get(ci, [])]
            n_r1l = sum(1 for c in p1_cls if c == 4)
            dom_hint = _get_dom_hint(cb)
            crate_dom_hints[ci] = dom_hint
            if (n_r1l >= 8 and n_r1l >= 0.65 * max(1, len(p1_cls))) or (dom_hint == "red_1000" and n_r1l >= 4):
                continue
            dist_center = abs((cb[0] + cb[2]) * 0.5 - img_w * 0.5)
            candidates.append((0, dist_center, ci))

        if not candidates and not dropped_p1_pkts:
            return boxes, scores, classes

        candidates.sort(key=lambda item: (item[0], item[1]))
        selected = [item[2] for item in candidates[:max(0, int(max_crops))]]

        replaced_crates = set()
        p2_boxes_list: List[np.ndarray] = []
        p2_scores_list: List[float] = []
        p2_classes_list: List[int] = []

        in_w = max(64, int(getattr(eng, "in_w", 544)))
        in_h = max(64, int(getattr(eng, "in_h", 544)))
        enable_crop_enh = os.environ.get("AAVIN_ENABLE_CROP_ENHANCE", "0") == "1"
        enable_tta = os.environ.get("AAVIN_ENABLE_TTA", "1") == "1"
        has_raw_api = hasattr(eng, "predict_bgr_raw")

        for rank_idx, ci in enumerate(selected):
            cb = boxes[ci]
            bx1, by1, bx2, by2 = float(cb[0]), float(cb[1]), float(cb[2]), float(cb[3])
            cw = max(1.0, bx2 - bx1)
            ch = max(1.0, by2 - by1)
            pad_x = cw * 0.05
            pad_y = ch * 0.05
            cx1 = max(0.0, bx1 - pad_x)
            cy1 = max(0.0, by1 - pad_y)
            cx2 = min(float(img_w), bx2 + pad_x)
            cy2 = min(float(img_h), by2 + pad_y)

            src_img = hq_frame_bgr if use_hq else frame_bgr
            sx1 = max(0, int(np.floor(cx1 * scale_x)))
            sy1 = max(0, int(np.floor(cy1 * scale_y)))
            sx2 = min(hq_w if use_hq else img_w, int(np.ceil(cx2 * scale_x)))
            sy2 = min(hq_h if use_hq else img_h, int(np.ceil(cy2 * scale_y)))
            src_cw = sx2 - sx1
            src_ch = sy2 - sy1
            if src_cw < 32 or src_ch < 32:
                continue

            crop = src_img[sy1:sy2, sx1:sx2]
            if enable_crop_enh:
                crop_enh, did_enh = enhance_crate_crop_for_inference(crop)
            else:
                crop_enh, did_enh = crop, False
            if crop_enh.shape[1] != in_w or crop_enh.shape[0] != in_h:
                interp = cv2.INTER_AREA if (crop_enh.shape[1] > in_w and crop_enh.shape[0] > in_h) else cv2.INTER_LINEAR
                infer_img = cv2.resize(crop_enh, (in_w, in_h), interpolation=interp)
            else:
                infer_img = crop_enh

            crop_conf = (
                max(0.32, float(conf_thresh) * 0.85)
                if did_enh
                else max(0.36, float(conf_thresh) * 0.90)
            )
            rescue_conf = max(0.22, crop_conf - 0.14)

            if has_raw_api:
                raw_b, raw_s, raw_c = eng.predict_bgr_raw(infer_img, rescue_conf)
                hi_mask = raw_s >= crop_conf
                r_boxes, r_scores, r_classes = dedup_packet_detections(raw_b[hi_mask], raw_s[hi_mask], raw_c[hi_mask])
            else:
                r_boxes, r_scores, r_classes = eng.predict_bgr(infer_img, crop_conf)
                raw_b, raw_s, raw_c = r_boxes, r_scores, r_classes

            def _map_and_filter(
                rb_arr: np.ndarray,
                rs_arr: np.ndarray,
                rc_arr: np.ndarray,
                src_cw: int = src_cw,
                src_ch: int = src_ch,
                sx1: int = sx1,
                sy1: int = sy1,
                scale_x: float = scale_x,
                scale_y: float = scale_y,
                bx1: int = bx1,
                bx2: int = bx2,
                by1: int = by1,
                by2: int = by2,
                cb: list[int] | list[float] | tuple[int, ...] = cb,
            ) -> List[Tuple[np.ndarray, float, int]]:
                mapped_out: List[Tuple[np.ndarray, float, int]] = []
                map_sx = (src_cw / float(in_w)) / scale_x
                map_sy = (src_ch / float(in_h)) / scale_y
                off_x = sx1 / scale_x
                off_y = sy1 / scale_y
                for rb, rs, rc in zip(rb_arr, rs_arr, rc_arr, strict=True):
                    rc_int = int(rc)
                    if rc_int not in VARIANTS or VARIANTS[rc_int].get("is_crate", False):
                        continue
                    mx1 = float(rb[0]) * map_sx + off_x
                    my1 = float(rb[1]) * map_sy + off_y
                    mx2 = float(rb[2]) * map_sx + off_x
                    my2 = float(rb[3]) * map_sy + off_y
                    mapped = np.array([mx1, my1, mx2, my2], dtype=np.float32)
                    mpx = (mx1 + mx2) * 0.5
                    mpy = (my1 + my2) * 0.5
                    if not ((bx1 <= mpx <= bx2) and (by1 <= mpy <= by2)):
                        continue
                    if is_crate_sized_packet_box(mapped, cb):
                        continue
                    mapped_out.append((mapped, float(rs), rc_int))
                return mapped_out

            valid_p2 = _map_and_filter(r_boxes, r_scores, r_classes)

            # Conditional H-Flip TTA on priority un-passed 500ml crate when single view misses target (15..23)
            p2_r1l_pre = sum(1 for _, _, c_ in valid_p2 if c_ == 4)
            p2_b200_pre = sum(1 for _, _, c_ in valid_p2 if c_ == 3)
            p1_count = len(crate_p1_pkts.get(ci, []))
            if (
                enable_tta
                and allow_tta
                and rank_idx == 0
                and crate_dom_hints.get(ci) not in ("red_1000", "blue_200")
                and p2_r1l_pre < 6
                and p2_b200_pre < 6
                and 15 <= len(valid_p2) < 24
            ):
                flip_img = np.ascontiguousarray(cv2.flip(infer_img, 1))
                if has_raw_api:
                    fb, fs, fc = eng.predict_bgr_raw(flip_img, rescue_conf)
                else:
                    fb, fs, fc = eng.predict_bgr(flip_img, crop_conf)
                fused_b, fused_s, fused_c = fuse_tta_packet_views(
                    raw_b, raw_s, raw_c, fb, fs, fc,
                    img_w=in_w, high_conf=crop_conf, rescue_conf=rescue_conf,
                )
                valid_tta = _map_and_filter(fused_b, fused_s, fused_c)
                if len(valid_tta) >= len(valid_p2):
                    valid_p2 = valid_tta

            # 1L Red_Packet protection: never replace coherent 1L detections with 500ml splits
            p1_r1l = sum(1 for pi in crate_p1_pkts.get(ci, []) if int(classes[pi]) == 4)
            p2_r1l = sum(1 for _, _, c_ in valid_p2 if c_ == 4)
            p2_r500 = sum(1 for _, _, c_ in valid_p2 if c_ == 5)
            if (p1_r1l >= 3 or crate_dom_hints.get(ci) == "red_1000") and p2_r500 > p2_r1l:
                continue

            if valid_p2 and (len(valid_p2) >= p1_count or (did_enh and len(valid_p2) >= max(2, p1_count - 1))):
                replaced_crates.add(ci)
                for mb, ms, mc in valid_p2:
                    p2_boxes_list.append(mb)
                    p2_scores_list.append(ms)
                    p2_classes_list.append(mc)

        if not replaced_crates and not dropped_p1_pkts:
            return boxes, scores, classes

        kept_crate_boxes = [boxes[i] for i in crate_indices]
        kept_crate_scores = [float(scores[i]) for i in crate_indices]
        kept_crate_classes = [int(classes[i]) for i in crate_indices]

        kept_pkt_boxes: List[np.ndarray] = []
        kept_pkt_scores: List[float] = []
        kept_pkt_classes: List[int] = []
        for pi in pkt_indices:
            if pi in dropped_p1_pkts:
                continue
            assigned = pkt_assigned_crate.get(pi)
            if assigned in replaced_crates:
                continue
            kept_pkt_boxes.append(boxes[pi])
            kept_pkt_scores.append(float(scores[pi]))
            kept_pkt_classes.append(int(classes[pi]))

        kept_pkt_boxes.extend(p2_boxes_list)
        kept_pkt_scores.extend(p2_scores_list)
        kept_pkt_classes.extend(p2_classes_list)

        if kept_pkt_boxes:
            pb_arr = np.asarray(kept_pkt_boxes, dtype=np.float32)
            ps_arr = np.asarray(kept_pkt_scores, dtype=np.float32)
            pc_arr = np.asarray(kept_pkt_classes, dtype=int)
            pb_arr, ps_arr, pc_arr = AIModelEngine._dedup_packets(pb_arr, ps_arr, pc_arr)
        else:
            pb_arr = np.empty((0, 4), dtype=np.float32)
            ps_arr = np.empty((0,), dtype=np.float32)
            pc_arr = np.empty((0,), dtype=int)

        out_boxes = np.concatenate([np.asarray(kept_crate_boxes, dtype=np.float32), pb_arr], axis=0)
        out_scores = np.concatenate([np.asarray(kept_crate_scores, dtype=np.float32), ps_arr], axis=0)
        out_classes = np.concatenate([np.asarray(kept_crate_classes, dtype=int), pc_arr], axis=0)
        order = np.argsort(-out_scores, kind="mergesort")
        return out_boxes[order], out_scores[order], out_classes[order]

    @staticmethod
    def _cluster_packets(
        packets: List[Tuple[np.ndarray, float, int]],
        img_w: int,
        img_h: int,
        hud_height: int,
        require_min_cluster: bool = True,
    ) -> List[Dict[str, Any]]:
        """Cluster unassigned packet detections into crate groups using tight spatial connectivity."""
        if not packets:
            return []
        widths = [float(p[0][2] - p[0][0]) for p in packets]
        heights = [float(p[0][3] - p[0][1]) for p in packets]
        med_w = max(16.0, float(np.median(widths))) if widths else 60.0
        med_h = max(16.0, float(np.median(heights))) if heights else 60.0

        # Tight linkage prevents bridging across the gap between adjacent crates on a belt
        max_dx = med_w * 1.65
        max_dy = med_h * 1.65

        centers = np.array([[(p[0][0] + p[0][2]) / 2.0, (p[0][1] + p[0][3]) / 2.0] for p in packets], dtype=np.float32)
        n_pkts = len(packets)

        dx_mat = np.abs(centers[:, 0:1] - centers[None, :, 0])
        dy_mat = np.abs(centers[:, 1:2] - centers[None, :, 1])
        adj = ((dx_mat / max_dx) ** 2 + (dy_mat / max_dy) ** 2) <= 1.0

        visited = [False] * n_pkts
        clusters: List[List[int]] = []
        for i in range(n_pkts):
            if not visited[i]:
                comp = []
                q = [i]
                visited[i] = True
                while q:
                    curr = q.pop()
                    comp.append(curr)
                    neighbors = np.flatnonzero(adj[curr])
                    for j in neighbors:
                        if not visited[j]:
                            visited[j] = True
                            q.append(int(j))
                clusters.append(comp)

        if require_min_cluster and len(clusters) > 1:
            filtered = [c for c in clusters if len(c) >= 3]
            if filtered:
                clusters = filtered

        out_crates: List[Dict[str, Any]] = []
        for comp in clusters:
            comp_pkts = [packets[idx] for idx in comp]
            c_boxes = [p[0] for p in comp_pkts]
            pad_x = int(med_w * 0.16)
            pad_y = int(med_h * 0.16)
            bx1_raw = max(0, int(min(b[0] for b in c_boxes)) - pad_x)
            by1_raw = max(0, int(min(b[1] for b in c_boxes)) - pad_y)
            bx2_raw = min(img_w, int(max(b[2] for b in c_boxes)) + pad_x)
            by2_raw = min(img_h, int(max(b[3] for b in c_boxes)) + pad_y)
            by1_disp = max(hud_height + 2, by1_raw)

            counts = Counter([VARIANTS[p[2]]["id"] for p in comp_pkts])
            weighted: Dict[str, float] = {}
            for _b, sc, cid in comp_pkts:
                vid = VARIANTS[cid]["id"]
                weighted[vid] = weighted.get(vid, 0.0) + float(sc)

            out_crates.append({
                "bbox": [int(bx1_raw), int(by1_disp), int(bx2_raw), int(by2_raw)],
                "raw_bbox": [int(bx1_raw), int(by1_raw), int(bx2_raw), int(by2_raw)],
                "center": (float((bx1_raw + bx2_raw) / 2.0), float((by1_raw + by2_raw) / 2.0)),
                "packets": comp_pkts,
                "variant_counts": {str(k): int(v) for k, v in counts.items()},
                "weighted_variants": weighted,
                "total_optical_packets": int(len(comp_pkts)),
                "is_explicit_box": False,
            })
        return out_crates

    @staticmethod
    def _build_crate_dict(
        raw_bbox: List[int],
        packets: List[Tuple[np.ndarray, float, int]],
        img_w: int,
        img_h: int,
        hud_height: int,
        is_explicit_box: bool,
    ) -> Dict[str, Any]:
        bx1, by1_raw, bx2, by2 = [int(v) for v in raw_bbox]
        bx1 = max(0, min(img_w - 1, bx1))
        bx2 = max(bx1 + 1, min(img_w, bx2))
        by1_raw = max(0, min(img_h - 1, by1_raw))
        by2 = max(by1_raw + 1, min(img_h, by2))
        by1_disp = max(hud_height + 2, by1_raw)

        counts = Counter([VARIANTS[p[2]]["id"] for p in packets])
        weighted: Dict[str, float] = {}
        for _b, sc, cid in packets:
            vid = VARIANTS[cid]["id"]
            weighted[vid] = weighted.get(vid, 0.0) + float(sc)

        return {
            "bbox": [int(bx1), int(by1_disp), int(bx2), int(by2)],
            "raw_bbox": [int(bx1), int(by1_raw), int(bx2), int(by2)],
            "center": (float((bx1 + bx2) / 2.0), float((by1_raw + by2) / 2.0)),
            "packets": packets,
            "variant_counts": {str(k): int(v) for k, v in counts.items()},
            "weighted_variants": weighted,
            "total_optical_packets": int(len(packets)),
            "is_explicit_box": is_explicit_box,
        }

    @classmethod
    def _find_split_coord(
        cls,
        raw_bbox: List[int],
        packets: List[Tuple[np.ndarray, float, int]],
        split_axis: str,
        raw_frame_bgr: Optional[np.ndarray],
        predicted_centers: Optional[List[Tuple[int, Tuple[float, float]]]],
        ref_span: Optional[float],
    ) -> Optional[float]:
        """Find the best coordinate along split_axis to separate two touching/merged crates."""
        bx1, by1, bx2, by2 = raw_bbox
        lo, hi = (bx1, bx2) if split_axis == "horizontal" else (by1, by2)
        span = float(hi - lo)
        if span < 80.0:
            return None

        # 1. Track-guided prior: 2+ tracked crate centers inside this oversized box
        if predicted_centers:
            min_sep = (0.52 * ref_span) if ref_span else (0.32 * span)
            inside_coords = sorted(
                c[0] if split_axis == "horizontal" else c[1]
                for _tid, c in predicted_centers
                if (bx1 <= c[0] <= bx2) and (by1 <= c[1] <= by2)
            )
            if len(inside_coords) >= 2 and (inside_coords[-1] - inside_coords[0]) >= min_sep:
                # Pick midpoint between the two most separated adjacent centers inside [0.22, 0.78]
                best_pair = None
                best_gap = -1.0
                for a, b in zip(inside_coords, inside_coords[1:]):
                    mid = 0.5 * (a + b)
                    if (lo + 0.22 * span <= mid <= lo + 0.78 * span) and (b - a) > best_gap:
                        best_gap = b - a
                        best_pair = mid
                if best_pair is not None:
                    return float(best_pair)

        # 2. Visual crate-divider valley (dark gap + long edge along crate wall) in middle [0.28, 0.72]
        if raw_frame_bgr is not None and raw_frame_bgr.size > 0:
            fh, fw = raw_frame_bgr.shape[:2]
            rx1, ry1 = max(0, int(bx1)), max(0, int(by1))
            rx2, ry2 = min(fw, int(bx2)), min(fh, int(by2))
            if (rx2 - rx1) >= 40 and (ry2 - ry1) >= 40:
                crop = raw_frame_bgr[ry1:ry2, rx1:rx2]
                gray = cv2.cvtColor(crop, cv2.COLOR_BGR2GRAY).astype(np.float32)
                if split_axis == "horizontal":
                    profile_int = np.mean(gray, axis=0)
                    grad = np.mean(np.abs(np.diff(gray, axis=1, prepend=gray[:, :1])), axis=0)
                    s0, s1 = int(0.28 * len(profile_int)), int(0.72 * len(profile_int))
                    offset = rx1
                else:
                    profile_int = np.mean(gray, axis=1)
                    grad = np.mean(np.abs(np.diff(gray, axis=0, prepend=gray[:1, :])), axis=1)
                    s0, s1 = int(0.28 * len(profile_int)), int(0.72 * len(profile_int))
                    offset = ry1

                if s1 > s0 + 4:
                    # Smooth profiles slightly to ignore packet-level wrinkles
                    k = max(3, min(11, (s1 - s0) // 12 | 1))
                    kernel = np.ones(k, dtype=np.float32) / k
                    sm_int = np.convolve(profile_int, kernel, mode="same")[s0:s1]
                    sm_grad = np.convolve(grad, kernel, mode="same")[s0:s1]
                    int_std = float(np.std(sm_int))
                    if int_std > 2.0:
                        # Valley score: darker than local mean + strong wall edge
                        norm_dark = (np.max(sm_int) - sm_int) / max(1e-3, np.max(sm_int) - np.min(sm_int))
                        norm_grad = sm_grad / max(1e-3, float(np.max(sm_grad)))
                        score = norm_dark + 0.5 * norm_grad
                        best_idx = int(np.argmax(score))
                        if float(score[best_idx]) >= 0.75:
                            return float(offset + s0 + best_idx)

        # 3. Packet-gap fallback: largest gap between sorted packet centers in [0.25, 0.75]
        if len(packets) >= 6:
            coords = sorted(
                float((p[0][0] + p[0][2]) / 2.0) if split_axis == "horizontal" else float((p[0][1] + p[0][3]) / 2.0)
                for p in packets
            )
            best_mid = None
            best_gap = -1.0
            for a, b in zip(coords, coords[1:]):
                mid = 0.5 * (a + b)
                if (lo + 0.25 * span <= mid <= lo + 0.75 * span) and (b - a) > best_gap:
                    best_gap = b - a
                    best_mid = mid
            if best_mid is not None:
                return float(best_mid)

        return float(lo + 0.5 * span)

    @classmethod
    def _split_oversized_crate(
        cls,
        crate: Dict[str, Any],
        img_w: int,
        img_h: int,
        hud_height: int,
        axis_hint: str,
        ref_w: Optional[float],
        ref_h: Optional[float],
        raw_frame_bgr: Optional[np.ndarray],
        predicted_centers: Optional[List[Tuple[int, Tuple[float, float]]]],
        depth: int = 0,
    ) -> List[Dict[str, Any]]:
        """Split a merged crate box or packet cluster into individual crates when oversized."""
        if depth >= 2:
            return [crate]

        bx1, by1, bx2, by2 = crate["raw_bbox"]
        bw = max(1.0, float(bx2 - bx1))
        bh = max(1.0, float(by2 - by1))
        packets = crate["packets"]
        n_pkts = len(packets)

        if axis_hint in ("horizontal", "vertical"):
            split_axis = axis_hint
        else:
            split_axis = "horizontal" if bw >= bh * 1.15 else "vertical"

        ref_span = ref_w if split_axis == "horizontal" else ref_h
        curr_span = bw if split_axis == "horizontal" else bh
        aspect = (bw / bh) if split_axis == "horizontal" else (bh / bw)

        # Dominant expected capacity for packet-count sanity check
        v_counts = crate.get("variant_counts", {})
        dom_id = max(v_counts.items(), key=lambda x: x[1])[0] if v_counts else "blue_500"
        exp_cap = next((v.get("expected_crate_pkts", 24) for v in VARIANTS.values() if v["id"] == dom_id), 24)

        plausible_merged = (aspect >= 1.35) or (n_pkts > max(26, int(exp_cap * 1.10)))
        oversized_by_ref = (ref_span is not None) and (curr_span > 1.42 * ref_span) and (n_pkts >= 8) and plausible_merged
        oversized_by_geom = (aspect > 1.65) and (n_pkts > max(26, int(exp_cap * 1.12)))
        oversized_by_pkts = (n_pkts > int(exp_cap * 1.32)) and (aspect > 1.20)

        if not (oversized_by_ref or oversized_by_geom or oversized_by_pkts):
            return [crate]

        split_coord = cls._find_split_coord(
            crate["raw_bbox"], packets, split_axis, raw_frame_bgr, predicted_centers, ref_span
        )
        if split_coord is None:
            return [crate]

        left_pkts: List[Tuple[np.ndarray, float, int]] = []
        right_pkts: List[Tuple[np.ndarray, float, int]] = []
        for p in packets:
            pc = float((p[0][0] + p[0][2]) / 2.0) if split_axis == "horizontal" else float((p[0][1] + p[0][3]) / 2.0)
            if pc <= split_coord:
                left_pkts.append(p)
            else:
                right_pkts.append(p)

        if len(left_pkts) < 2 or len(right_pkts) < 2:
            return [crate]

        sc = int(round(split_coord))
        if split_axis == "horizontal":
            box_a = [bx1, by1, sc, by2]
            box_b = [sc, by1, bx2, by2]
        else:
            box_a = [bx1, by1, bx2, sc]
            box_b = [bx1, sc, bx2, by2]

        is_exp = bool(crate.get("is_explicit_box", True))
        c_a = cls._build_crate_dict(box_a, left_pkts, img_w, img_h, hud_height, is_exp)
        c_b = cls._build_crate_dict(box_b, right_pkts, img_w, img_h, hud_height, is_exp)

        out: List[Dict[str, Any]] = []
        for sub in (c_a, c_b):
            out.extend(
                cls._split_oversized_crate(
                    sub, img_w, img_h, hud_height, axis_hint, ref_w, ref_h, raw_frame_bgr, predicted_centers, depth + 1
                )
            )
        return out

    def _segment_crates_and_packets(
        self,
        boxes: np.ndarray,
        scores: np.ndarray,
        classes: np.ndarray,
        img_w: int,
        img_h: int,
        hud_height: int = 56,
        axis_hint: str = "auto",
        ref_w: Optional[float] = None,
        ref_h: Optional[float] = None,
        raw_frame_bgr: Optional[np.ndarray] = None,
        predicted_centers: Optional[List[Tuple[int, Tuple[float, float]]]] = None,
    ) -> List[Dict[str, Any]]:
        raw_crates = []
        raw_packets = []
        for box, score, cid in zip(boxes, scores, classes):
            if cid in (0, 1):
                raw_crates.append((box, float(score), int(cid)))
            elif cid in VARIANTS and not VARIANTS[cid].get("is_crate", False):
                raw_packets.append((box, float(score), int(cid)))

        if not raw_packets and not raw_crates:
            return []

        crates_data: List[Dict[str, Any]] = []

        if raw_crates:
            # Assign each packet to the closest enclosing explicit crate box (never duplicate-assign across crates)
            crate_rects = []
            for c_box, _c_score, _c_cid in raw_crates:
                cx1, cy1_raw, cx2, cy2 = [int(v) for v in c_box]
                cy1_disp = max(hud_height + 2, cy1_raw)
                cw = max(1, cx2 - cx1)
                ch = max(1, cy2 - cy1_raw)
                crate_rects.append({
                    "bbox": [cx1, cy1_disp, cx2, cy2],
                    "raw_bbox": [cx1, cy1_raw, cx2, cy2],
                    "center": ((cx1 + cx2) / 2.0, (cy1_raw + cy2) / 2.0),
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
                    if is_crate_sized_packet_box(p[0], crate_rects[best_idx]["raw_bbox"]):
                        continue
                    crate_rects[best_idx]["packets"].append(p)
                else:
                    unassigned_pkts.append(p)

            for cr in crate_rects:
                crates_data.append(
                    self._build_crate_dict(cr["raw_bbox"], cr["packets"], img_w, img_h, hud_height, is_explicit_box=True)
                )

            # Cluster any remaining unassigned packets properly (don't dump multiple missed crates into one blob)
            if len(unassigned_pkts) >= 3:
                crates_data.extend(
                    self._cluster_packets(unassigned_pkts, img_w, img_h, hud_height, require_min_cluster=True)
                )
        else:
            crates_data.extend(
                self._cluster_packets(raw_packets, img_w, img_h, hud_height, require_min_cluster=True)
            )

        # Split any merged multi-crate boxes or bridged clusters before tracking
        separated_crates: List[Dict[str, Any]] = []
        for crate in crates_data:
            separated_crates.extend(
                self._split_oversized_crate(
                    crate,
                    img_w,
                    img_h,
                    hud_height,
                    axis_hint=axis_hint,
                    ref_w=ref_w,
                    ref_h=ref_h,
                    raw_frame_bgr=raw_frame_bgr,
                    predicted_centers=predicted_centers,
                )
            )

        return separated_crates

    @staticmethod
    def _evaluate_crate_dict(crate: Dict[str, Any]) -> None:
        """Populate display/audit metrics (variant name, liters, value, verdict) in-place."""
        v_counts = crate.get("variant_counts", {})
        verif_pkts = int(crate.get("verified_packets", 0))
        exp_pkts = int(crate.get("expected_packets", 24))
        is_comp = bool(crate.get("is_compensated", False))
        overlap_note = str(crate.get("regulation_note", ""))
        is_scanning = bool(crate.get("is_scanning", False))

        if is_scanning:
            dom_id = crate.get("dominant_id", "blue_500")
            dom_info = next((v for v in VARIANTS.values() if v["id"] == dom_id), VARIANTS[2])
            vol_per_pkt = dom_info.get("volume_l", 0.5)
            price_per_pkt = dom_info.get("price_rs", 24.0)
            crate.update({
                "dominant_id": dom_id,
                "dominant_name": dom_info["name"],
                "dominant_sku": dom_info["sku"],
                "verified_packets": verif_pkts,
                "expected_packets": exp_pkts,
                "total_liters": round(verif_pkts * vol_per_pkt, 1),
                "total_value_rs": round(verif_pkts * price_per_pkt, 2),
                "is_compensated": False,
                "overlap_note": overlap_note,
                "verdict": f"SCANNING ENTRY ({verif_pkts} pkts visible)",
                "verdict_level": "normal",
                "color_bgr": (200, 130, 30),
            })
        elif verif_pkts > 0:
            dom_id = crate.get("dominant_id") or (max(v_counts.items(), key=lambda x: x[1])[0] if v_counts else "blue_500")
            dom_info = next((v for v in VARIANTS.values() if v["id"] == dom_id), VARIANTS[2])
            vol_per_pkt = dom_info.get("volume_l", 0.5)
            price_per_pkt = dom_info.get("price_rs", 24.0)
            crate_liters = verif_pkts * vol_per_pkt
            crate_val = verif_pkts * price_per_pkt

            # Filter out single-packet stray noise from mixed-crate determination
            significant_variants = {
                k: v for k, v in v_counts.items() if v >= 2 or k == dom_id
            }
            is_pure = (len(significant_variants) <= 1)

            if verif_pkts == exp_pkts:
                if is_pure:
                    crate_verdict = f"PASSED ({crate_liters:.1f}L / {verif_pkts} Pkts)"
                    crate_level = "pass"
                    crate_color = (16, 180, 20)
                else:
                    mixed_desc = ", ".join(f"{v} {k.split('_')[0].upper()}" for k, v in significant_variants.items())
                    crate_verdict = f"MIXED CRATE ({mixed_desc})"
                    crate_level = "warn"
                    crate_color = (0, 140, 255)
            elif verif_pkts < exp_pkts:
                shortage = exp_pkts - verif_pkts
                crate_verdict = f"UNDERFILLED ({verif_pkts}/{exp_pkts}) - Missing {shortage} Pkts"
                crate_level = "defect"
                crate_color = (20, 20, 220)
            else:
                excess = verif_pkts - exp_pkts
                crate_verdict = f"OVERFILLED ({verif_pkts}/{exp_pkts}) - Excess +{excess} Pkts"
                crate_level = "warn"
                crate_color = (0, 140, 255)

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

    def _process_detections(
        self,
        cv_frame: np.ndarray,
        boxes: np.ndarray,
        scores: np.ndarray,
        classes: np.ndarray,
        fps: float,
        latency_ms: float,
        is_stalled: bool = False,
        motion_dt: Optional[float] = None,
        raw_frame_bgr: Optional[np.ndarray] = None,
        draw_overlay: bool = True,
    ) -> Tuple[np.ndarray, Dict[str, Any]]:
        h, w = cv_frame.shape[:2]
        hud_height = 56

        # 0. Hard Scene-Cut Detection (prevents slideshow/demo/camera-switch cuts from bleeding history)
        thumb_src = raw_frame_bgr if raw_frame_bgr is not None else cv_frame
        thumb = cv2.resize(thumb_src, (64, 36), interpolation=cv2.INTER_AREA)
        prev_thumb = getattr(self, "_prev_scene_thumb", None)
        if prev_thumb is not None and prev_thumb.shape == thumb.shape:
            mad = float(np.mean(np.abs(thumb.astype(np.int16) - prev_thumb.astype(np.int16))))
            if (self.source_type == "sim" and mad >= 24.0) or (self.source_type == "video" and mad >= 42.0) or (mad >= 55.0):
                self._reset_motion_detector()
        self._prev_scene_thumb = thumb

        # 1. Segment crates and isolate packets crate-by-crate (with merged-crate splitting)
        cfg_axis = getattr(state, "conveyor_axis", "auto")
        if cfg_axis in ("horizontal", "vertical"):
            axis_hint = cfg_axis
        elif self.source_type == "cctv":
            axis_hint = "horizontal"
        else:
            axis_hint = "auto"

        split_axis_hint = (
            axis_hint
            if axis_hint in ("horizontal", "vertical")
            else (
                self.accuracy_regulator.motion_axis
                if self.accuracy_regulator.motion_axis in ("horizontal", "vertical")
                else "auto"
            )
        )
        ref_w, ref_h = self.accuracy_regulator.get_reference_crate_size()
        pred_centers = self.accuracy_regulator.get_predicted_crate_centers()
        crates_data = self._segment_crates_and_packets(
            boxes,
            scores,
            classes,
            w,
            h,
            hud_height,
            axis_hint=split_axis_hint,
            ref_w=ref_w,
            ref_h=ref_h,
            raw_frame_bgr=raw_frame_bgr if raw_frame_bgr is not None else cv_frame,
            predicted_centers=pred_centers,
        )

        # 2. Motion-Predicted Tracking, Axis Detection & 2D ROI Regulation Engine
        crates_data, displacements, vectors = self.accuracy_regulator.update_and_regulate(
            crates_data,
            w,
            h,
            hud_height=hud_height,
            axis_hint=axis_hint,
            strict_mode=bool(getattr(state, "strict_counting", False)),
            roi_margin=float(getattr(state, "roi_margin", 0.20)),
            error_correction_enabled=bool(getattr(state, "error_correction_enabled", True)),
        )

        # 3. Update Conveyor Belt Motion State using real tracked displacements + dt normalization
        if self.motion_detector is not None and not is_stalled:
            motion_frame = raw_frame_bgr if raw_frame_bgr is not None else cv_frame
            state_enum = self.motion_detector.update(
                motion_frame,
                displacements,
                dt=motion_dt,
                crate_vectors=vectors,
            )
            self.conveyor_state = state_enum.value if hasattr(state_enum, "value") else str(state_enum)
            self.conveyor_speed_px = round(self.motion_detector.current_speed_px, 1)
        elif is_stalled:
            self.conveyor_state = "STOPPED"
            self.conveyor_speed_px = 0.0

        # 4. Evaluate each crate individually with ROI & error regulation metrics
        for crate in crates_data:
            self._evaluate_crate_dict(crate)

        # 5. Axis-Aware Conveyor Inspection Gate: Prioritize ROI crates closest to frame center
        axis = self.accuracy_regulator.motion_axis
        gate_x = w * 0.50
        gate_y = h * 0.52
        if crates_data:
            def _gate_rank(c: Dict[str, Any]) -> Tuple[int, float]:
                if c.get("in_roi", False) and not c.get("is_passed_locked", False):
                    in_roi_rank = 0
                elif c.get("in_roi", False):
                    in_roi_rank = 1
                elif not c.get("is_scanning", False):
                    in_roi_rank = 2
                else:
                    in_roi_rank = 3
                if axis == "horizontal":
                    dist = abs(c["center"][0] - gate_x)
                elif axis == "vertical":
                    dist = abs(c["center"][1] - gate_y)
                else:
                    dist = float(np.hypot(c["center"][0] - gate_x, c["center"][1] - gate_y))
                return (in_roi_rank, dist)

            crates_data.sort(key=_gate_rank)
            active_crate = crates_data[0]
            active_crate["is_active"] = True
            active_crate["gate_status"] = "PASS LOCKED" if active_crate.get("is_passed_locked", False) else "INSPECTION GATE"

            for c in crates_data[1:]:
                c["is_active"] = False
                if c.get("is_passed_locked", False):
                    c["gate_status"] = "PASS LOCKED"
                elif c.get("is_scanning", False):
                    c["gate_status"] = "QUEUE [APPROACHING]"
                elif c.get("frames_in_roi", 0) > 0 and not c.get("in_roi", False):
                    c["gate_status"] = "QUEUE [EXITING]"
                else:
                    c["gate_status"] = "QUEUE [STANDBY]"
        else:
            active_crate = None

        # 6. Draw Axis-Aware Conveyor Inspection Gate & ROI Zone Guide
        if draw_overlay:
            if axis == "horizontal":
                rx1, rx2 = int(w * 0.16), int(w * 0.84)
                cv2.line(cv_frame, (int(gate_x), hud_height + 2), (int(gate_x), h - 4), (100, 116, 139), 1)
                cv2.rectangle(cv_frame, (rx1, hud_height + 6), (rx2, h - 6), (71, 85, 105), 1)
                cv2.putText(cv_frame, "INSPECTION ROI", (rx1 + 8, hud_height + 20),
                            cv2.FONT_HERSHEY_SIMPLEX, 0.38, (148, 163, 184), 1, cv2.LINE_AA)
            else:
                gate_line_y = int(gate_y)
                cv2.line(cv_frame, (10, gate_line_y), (w - 10, gate_line_y), (100, 116, 139), 1)
                cv2.putText(cv_frame, "CONVEYOR INSPECTION GATE", (w - 195, gate_line_y - 6),
                            cv2.FONT_HERSHEY_SIMPLEX, 0.35, (148, 163, 184), 1, cv2.LINE_AA)

        # 7. Render Crates and Packets (Strict Crate-by-Crate Separation)
        if draw_overlay:
            for c in crates_data:
                bx1, by1, bx2, by2 = c["bbox"]
                is_act = c.get("is_active", False)
                color = c.get("color_bgr", (0, 140, 255)) if is_act else (148, 163, 184)
                thickness = 3 if is_act else 1

                cv2.rectangle(cv_frame, (bx1, by1), (bx2, by2), color, thickness)

                if is_act:
                    blen = min(24, (bx2 - bx1) // 4, (by2 - by1) // 4)
                    cv2.line(cv_frame, (bx1, by1), (bx1 + blen, by1), (255, 255, 255), 4)
                    cv2.line(cv_frame, (bx1, by1), (bx1, by1 + blen), (255, 255, 255), 4)
                    cv2.line(cv_frame, (bx2, by1), (bx2 - blen, by1), (255, 255, 255), 4)
                    cv2.line(cv_frame, (bx2, by1), (bx2, by1 + blen), (255, 255, 255), 4)
                    cv2.line(cv_frame, (bx1, by2), (bx1 + blen, by2), (255, 255, 255), 4)
                    cv2.line(cv_frame, (bx1, by2), (bx1, by2 - blen), (255, 255, 255), 4)
                    cv2.line(cv_frame, (bx2, by2), (bx2 - blen, by2), (255, 255, 255), 4)
                    cv2.line(cv_frame, (bx2, by2), (bx2, by2 - blen), (255, 255, 255), 4)

                    dom_name = c.get("dominant_name", "Crate")
                    pkts_num = c.get("verified_packets", c["total_optical_packets"])
                    tid_str = f"#{c['track_id']} " if c.get("track_id") else ""
                    act_prefix = f"PASS LOCKED {tid_str}" if c.get("is_passed_locked", False) else f"ACTIVE {tid_str}"
                    c_lbl = f"[{act_prefix}] {dom_name}: {pkts_num} Pkts | {c.get('verdict', '')}"
                    (lw, lh), _ = cv2.getTextSize(c_lbl, cv2.FONT_HERSHEY_SIMPLEX, 0.44, 1)
                    lbl_y = max(hud_height + lh + 4, by1 - 6)
                    cv2.rectangle(cv_frame, (bx1, lbl_y - lh - 4), (bx1 + lw + 8, lbl_y + 4), color, -1)
                    cv2.putText(cv_frame, c_lbl, (bx1 + 4, lbl_y), cv2.FONT_HERSHEY_SIMPLEX, 0.44, (255, 255, 255), 1, cv2.LINE_AA)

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
                    q_lbl = f"[{c['gate_status']}] {q_dom}: {c.get('verified_packets', c['total_optical_packets'])} Pkts"
                    (lw, lh), _ = cv2.getTextSize(q_lbl, cv2.FONT_HERSHEY_SIMPLEX, 0.40, 1)
                    lbl_y = max(hud_height + lh + 4, by1 - 6)
                    q_bg = (16, 160, 24) if c.get("is_passed_locked", False) else (51, 65, 85)
                    q_fg = (255, 255, 255) if c.get("is_passed_locked", False) else (226, 232, 240)
                    cv2.rectangle(cv_frame, (bx1, lbl_y - lh - 4), (bx1 + lw + 6, lbl_y + 4), q_bg, -1)
                    cv2.putText(cv_frame, q_lbl, (bx1 + 3, lbl_y), cv2.FONT_HERSHEY_SIMPLEX, 0.40, q_fg, 1, cv2.LINE_AA)

                    for p_box, _p_score, _p_cid in c["packets"]:
                        px1, py1, px2, py2 = [int(v) for v in p_box]
                        cv2.rectangle(cv_frame, (px1, py1), (px2, py2), (100, 116, 139), 1)

        # 8. Build Summary focused on Active Crate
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
            active_track_id = active_crate.get("track_id")
            active_in_roi = bool(active_crate.get("in_roi", False))
            active_frames_in_roi = int(active_crate.get("frames_in_roi", 0))
            active_is_logged = bool(active_crate.get("is_logged", False))
            active_is_scanning = bool(active_crate.get("is_scanning", False))
            active_is_passed_locked = bool(active_crate.get("is_passed_locked", False))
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
            active_track_id = None
            active_in_roi = False
            active_frames_in_roi = 0
            active_is_logged = False
            active_is_scanning = False
            active_is_passed_locked = False

        # Top Banner (blend only the top hud_height strip instead of copying the whole frame)
        if draw_overlay:
            banner_roi = cv_frame[:hud_height]
            hud_overlay = np.empty_like(banner_roi)
            hud_overlay[:] = banner_color
            cv2.addWeighted(hud_overlay, 0.92, banner_roi, 0.08, 0, banner_roi)
            cv2.line(cv_frame, (0, hud_height), (w, hud_height), (255, 255, 255), 1)

            cv2.putText(cv_frame, f"AAVIN VISION: {verdict}", (12, 24), cv2.FONT_HERSHEY_SIMPLEX, 0.58, (255, 255, 255), 2, cv2.LINE_AA)

            crate_count_str = f" | Total Crates in View: {len(crates_data)}" if len(crates_data) > 1 else ""
            breakdown_txt = f"Crate: {verified_packets} pkts | Vol: {verified_liters:.1f}L | Val: Rs.{verified_value:.0f} | Latency: {latency_ms:.1f}ms{crate_count_str}"
            cv2.putText(cv_frame, breakdown_txt, (12, 46), cv2.FONT_HERSHEY_SIMPLEX, 0.40, (226, 232, 240), 1, cv2.LINE_AA)

            # Conveyor Motion State Overlay Badge
            motion_bg = (16, 150, 20) if self.conveyor_state == "MOVING" else (200, 110, 0)
            cv2.rectangle(cv_frame, (w - 180, 8), (w - 10, 46), motion_bg, -1)
            cv2.putText(cv_frame, f"BELT: {self.conveyor_state}", (w - 172, 32), cv2.FONT_HERSHEY_SIMPLEX, 0.48, (255, 255, 255), 2, cv2.LINE_AA)

            if is_stalled:
                banner_y = h // 2
                cv2.rectangle(cv_frame, (20, banner_y - 28), (w - 20, banner_y + 28), (15, 23, 42), -1)
                cv2.rectangle(cv_frame, (20, banner_y - 28), (w - 20, banner_y + 28), (0, 140, 255), 2)
                cv2.putText(cv_frame, "OBS VIDEO ENDED / FEED PAUSED", (40, banner_y - 2),
                            cv2.FONT_HERSHEY_SIMPLEX, 0.65, (255, 255, 255), 2, cv2.LINE_AA)
                cv2.putText(cv_frame, "Tip: Enable 'Loop' in OBS Media Source, or switch camera above.", (40, banner_y + 18),
                            cv2.FONT_HERSHEY_SIMPLEX, 0.42, (200, 200, 200), 1, cv2.LINE_AA)

        active_in_gate = bool(active_crate.get("in_center_gate", False)) if (active_crate is not None and not active_is_scanning) else False

        # 8.5 Capture best clean center snapshot for active unlogged ROI tracks
        for c in crates_data:
            if not c.get("in_roi", False) or c.get("is_logged", False):
                continue
            tid = c.get("track_id")
            tr = self.accuracy_regulator.tracks.get(tid)
            if tr is None or tr.is_logged:
                continue
            raw_pkts = int(c.get("raw_optical_packets", 0))
            verif_pkts_c = int(c.get("verified_packets", 0))
            is_act = int(bool(c.get("is_active", False)))
            matches_consensus = int(raw_pkts == verif_pkts_c or c.get("dominant_id") == "blue_200")
            axis_coord = (c["center"][1] / max(1.0, float(h))) if axis == "vertical" else (c["center"][0] / max(1.0, float(w)))
            in_core = int(0.20 <= axis_coord <= 0.80)
            center_score = -abs(axis_coord - 0.50)
            snap_score = (is_act, matches_consensus, in_core, verif_pkts_c, center_score)
            if snap_score > tr.best_snapshot_score:
                tr.best_snapshot_score = snap_score
                tr.best_snapshot_frame = cv_frame.copy()

        # 8.6 Collect qualified crates that have exited the frame (JSON-serializable summaries only)
        belt_dir = getattr(state, "belt_direction", "auto")
        exited_raw = self.accuracy_regulator.collect_exited_crates(w, h, belt_direction=belt_dir)
        exited_crates: List[Dict[str, Any]] = []
        for ex in exited_raw:
            self._evaluate_crate_dict(ex)
            ex_verif = int(ex.get("verified_packets", 0))
            ex_raw = int(ex.get("raw_optical_packets", ex_verif))
            ex_smooth = int(ex.get("temporal_smoothed_packets", ex_verif))
            ex_note = str(ex.get("regulation_note", ex.get("overlap_note", "")))
            exited_crates.append({
                "has_crate": True,
                "conveyor_state": str(self.conveyor_state),
                "conveyor_speed_px": float(self.conveyor_speed_px),
                "crates_in_view": int(len(crates_data)),
                "raw_optical_packets": ex_raw,
                "temporal_smoothed_packets": ex_smooth,
                "verified_packets": ex_verif,
                "total_packets": ex_verif,
                "total_liters": round(float(ex.get("total_liters", 0.0)), 1),
                "total_value_rs": round(float(ex.get("total_value_rs", 0.0)), 2),
                "is_compensated": bool(ex.get("is_compensated", False)),
                "compensation_type": str(ex.get("compensation_type", "DIRECT")),
                "regulation_note": ex_note,
                "regulation_confidence": float(ex.get("regulation_confidence", 1.0)),
                "overlap_note": ex_note,
                "dominant_sku": str(ex.get("dominant_sku", "None")),
                "dominant_name": str(ex.get("dominant_name", "Standard Crate")),
                "dominant_id": str(ex.get("dominant_id", "none")),
                "expected_packets": int(ex.get("expected_packets", 24)),
                "verdict": str(ex.get("verdict", "INSPECTING")),
                "verdict_level": str(ex.get("verdict_level", "normal")),
                "breakdown": {str(k): int(v) for k, v in ex.get("variant_counts", {}).items()},
                "active_crate_center": list(ex["center"]) if ex.get("center") else None,
                "active_crate_height": float(ex.get("crate_height", 100.0)),
                "active_track_id": ex.get("track_id"),
                "active_source_session_id": self.source_session_id,
                "active_shift_epoch": int(getattr(state, "shift_epoch", 0)),
                "active_in_roi": False,
                "active_in_gate": False,
                "active_frames_in_roi": int(ex.get("frames_in_roi", 0)),
                "active_is_logged": self._is_track_session_logged(self.source_session_id, ex.get("track_id")),
                "active_is_scanning": False,
                "fps": round(float(fps), 1),
                "latency_ms": round(float(latency_ms), 1),
                "is_stalled": bool(is_stalled),
            })

        active_logged_flag = bool(active_is_logged) or self._is_track_session_logged(
            self.source_session_id, active_track_id
        )
        logging_eligible = self._is_source_logging_eligible()
        pipe_status = "STALE" if is_stalled else ("SIM" if self.source_type == "sim" else ("REPLAY" if self.source_type == "video" else "LIVE"))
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
            "active_track_id": active_track_id,
            "active_source_session_id": self.source_session_id,
            "active_in_roi": active_in_roi,
            "active_in_gate": active_in_gate,
            "inspection_ready": bool(logging_eligible and active_in_gate and not active_is_scanning and not active_logged_flag
                                     and (tr := self.accuracy_regulator.tracks.get(active_track_id))
                                     and tr.locked_result),
            "logging_eligible": logging_eligible,
            "pipeline_status": pipe_status,
            "active_frames_in_roi": active_frames_in_roi,
            "active_is_logged": active_logged_flag,
            "active_is_scanning": active_is_scanning,
            "active_is_passed_locked": active_is_passed_locked,
            "exited_crates": exited_crates,
            "fps": round(float(fps), 1),
            "latency_ms": round(float(latency_ms), 1),
            "is_stalled": bool(is_stalled),
        }

        return cv_frame, summary

    def _is_source_logging_eligible(self, source_type: Optional[str] = None) -> bool:
        st = self.source_type if source_type is None else source_type
        if st in ("cctv", "camera"):
            return True
        if st in ("video", "sim"):
            return _allow_isolated_replay_persistence()
        return False

    def _freeze_crate_record(self, summary: Dict[str, Any], now_dt: datetime) -> Dict[str, Any]:
        tid = summary.get("active_track_id")
        crate_id = _generate_unique_crate_id(now_dt, tid)
        snap_filename = f"crate_{crate_id}.jpg"
        thumb_filename = f"thumb_{crate_id}.jpg"
        return {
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
            "thumbnail_url": f"/snapshots/{thumb_filename}",
        }

    def _record_unresolved_exit(self, shift_id: int, obs_dt: datetime, crate_record: Dict[str, Any], reason: str) -> None:
        cid = crate_record.get("crate_id", "CR-UNKNOWN")
        try:
            outbox.record_unresolved_exit(cid, shift_id, obs_dt, crate_record, reason)
        except Exception as exc:
            print(f"[CRITICAL] Failed DB unresolved_exits record for {cid}: {exc}")
        try:
            jsonl_path = DATA_DIR / "unresolved_exits.jsonl"
            with open(jsonl_path, "a", encoding="utf-8") as f:
                f.write(json.dumps({
                    "crate_id": cid,
                    "shift_id": shift_id,
                    "observed": obs_dt.isoformat(),
                    "reason": str(reason),
                    "record": crate_record,
                }) + "\n")
        except Exception:
            pass
        try:
            state.add_alert(f"Unresolved exit {cid} stored for manual review", "defect", cid)
        except Exception:
            pass

    def _flush_frozen_exits_at_shutdown(self) -> None:
        if not self._frozen_pending_exits:
            return
        remaining = list(self._frozen_pending_exits)
        for _ in range(5):
            if not remaining:
                break
            try:
                snapshot_writer.drain_one(self)
            except Exception:
                pass
            still = []
            for idx, item in enumerate(remaining):
                shift_id, obs_dt, rec, snap, exit_summary, tid, sess_id, center = item
                try:
                    self.log_crate(
                        {
                            **exit_summary,
                            "_auto_exit": True,
                            "_frozen_shift_id": shift_id,
                            "_frozen_observed": obs_dt,
                            "_frozen_record": rec,
                        },
                        snap,
                    )
                    self._mark_track_session_logged(sess_id, tid)
                    if sess_id == self.source_session_id:
                        self.accuracy_regulator.mark_logged(tid)
                except sqlite3.Error:
                    still.extend(remaining[idx:])
                    break
            remaining = still
            if remaining:
                time.sleep(0.1)
        for shift_id, obs_dt, rec, _snap, _es, _tid, _sess_id, _center in remaining:
            self._record_unresolved_exit(shift_id, obs_dt, rec, "shutdown admission retry exhausted")
        self._frozen_pending_exits.clear()
        self.pending_retry = None

    def _handle_crate_lifecycle(self, summary: Dict[str, Any], frame_to_save: np.ndarray, now=None):
        """Auto-logs each tracked crate exactly once after it exits the camera frame."""
        now = time.monotonic() if now is None else now
        newly_logged_this_call = set()
        # First retry any previously frozen pending exits preserving original identity/shift/timestamp
        if self._frozen_pending_exits:
            remaining = []
            for idx, item in enumerate(self._frozen_pending_exits):
                shift_id, obs_dt, rec, snap, exit_summary, tid, sess_id, center = item
                try:
                    self.log_crate(
                        {
                            **exit_summary,
                            "_auto_exit": True,
                            "_frozen_shift_id": shift_id,
                            "_frozen_observed": obs_dt,
                            "_frozen_record": rec,
                        },
                        snap,
                    )
                    state.last_logged_time = now
                    if center is not None:
                        self.last_logged_crate_center = center
                    self._mark_track_session_logged(sess_id, tid)
                    newly_logged_this_call.add((sess_id, tid))
                    if sess_id == self.source_session_id:
                        self.accuracy_regulator.mark_logged(tid)
                except sqlite3.Error as e:
                    remaining.extend(self._frozen_pending_exits[idx:])
                    print(f"[Log Crate Exception]: {e}")
                    break
            self._frozen_pending_exits = remaining
            self.pending_retry = (summary, frame_to_save) if self._frozen_pending_exits else None

        exited_crates = summary.get("exited_crates")
        if not exited_crates:
            if not summary.get("has_crate", False) or summary.get("active_is_scanning", False):
                state.steady_count_history.clear()
            return

        if (not state.auto_log_enabled or not self._is_source_logging_eligible()) and not self._frozen_pending_exits:
            for exit_summary in exited_crates:
                self.accuracy_regulator.mark_logged(exit_summary.get("active_track_id"))
            return

        cur_epoch = int(getattr(state, "shift_epoch", 0))
        for exit_summary in exited_crates:
            track_id = exit_summary.get("active_track_id")
            session_id = int(exit_summary.get("active_source_session_id", self.source_session_id))
            exit_epoch = exit_summary.get("active_shift_epoch")
            if exit_epoch is not None and int(exit_epoch) != cur_epoch:
                # Stale-epoch rejection: never write into new shift AND never mark track logged
                continue
            if (session_id, track_id) in newly_logged_this_call:
                continue
            if exit_summary.get("active_is_logged", False) or self._is_track_session_logged(session_id, track_id):
                if session_id == self.source_session_id:
                    self.accuracy_regulator.mark_logged(track_id)
                continue

            snap_frame = self.accuracy_regulator.get_exit_snapshot(track_id)
            if snap_frame is None:
                snap_frame = frame_to_save

            # Freeze identity, observation timestamp, and shift ONCE before staging attempt
            obs_dt = datetime.now().astimezone()
            frozen_rec = self._freeze_crate_record(exit_summary, obs_dt)
            frozen_shift_id = int(state.shift_id) if state.shift_id is not None else -1
            center = exit_summary.get("active_crate_center")

            if self._frozen_pending_exits:
                self._frozen_pending_exits.append(
                    (frozen_shift_id, obs_dt, frozen_rec, snap_frame, exit_summary, track_id, session_id, center)
                )
                self.pending_retry = (summary, frame_to_save)
                continue

            try:
                self.log_crate(
                    {
                        **exit_summary,
                        "_auto_exit": True,
                        "_frozen_shift_id": frozen_shift_id,
                        "_frozen_observed": obs_dt,
                        "_frozen_record": frozen_rec,
                    },
                    snap_frame,
                )
            except sqlite3.Error as e:
                self._frozen_pending_exits.append(
                    (frozen_shift_id, obs_dt, frozen_rec, snap_frame, exit_summary, track_id, session_id, center)
                )
                self.pending_retry = (summary, frame_to_save)
                print(f"[Log Crate Exception]: {e}")
                continue

            warn_thresh = getattr(outbox, "WARN_THRESHOLD", 96)
            cap = getattr(outbox, "CAPACITY", 128)
            if outbox.depth >= warn_thresh:
                if not self._journal_warn_sent:
                    self._journal_warn_sent = True
                    state.add_alert(
                        f"Inspection journal nearing capacity ({outbox.depth}/{cap}) — pause conveyor soon",
                        "warn",
                    )
            else:
                self._journal_warn_sent = False

            state.last_logged_time = now
            if center is not None:
                self.last_logged_crate_center = center
            self._mark_track_session_logged(session_id, track_id)
            if session_id == self.source_session_id:
                self.accuracy_regulator.mark_logged(track_id)
        if not self._frozen_pending_exits:
            self.pending_retry = None

    def log_crate(self, summary: Dict[str, Any], frame_to_save: np.ndarray) -> Dict[str, Any]:
        """Record inspected crate, persist snapshot, update shift totals, and generate alerts."""
        if not self._is_source_logging_eligible():
            raise PermissionError("Replay and simulation sources are not eligible for production logging")
        if not getattr(state, "hydrated", False) or state.shift_id is None:
            raise sqlite3.OperationalError("Database state is not hydrated; refusing persistence")
        if summary.get("_auto_exit") and isinstance(summary.get("_frozen_record"), dict):
            obs_dt = summary.get("_frozen_observed") or datetime.now().astimezone()
            frozen_shift_id = int(summary.get("_frozen_shift_id") or state.shift_id)
            crate_record = dict(summary["_frozen_record"])
            outbox.push(frozen_shift_id, obs_dt, crate_record, frame_to_save)
            return crate_record
        now_dt = datetime.now()
        tid = summary.get("active_track_id")
        crate_id = _generate_unique_crate_id(now_dt, tid)
        snap_filename = f"crate_{crate_id}.jpg"
        thumb_filename = f"thumb_{crate_id}.jpg"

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
            "thumbnail_url": f"/snapshots/{thumb_filename}",
        }

        if summary.get("_auto_exit"):
            outbox.push(state.shift_id, now_dt.astimezone(), crate_record, frame_to_save)
            return crate_record
        snapshot_writer.save(crate_id, frame_to_save)
        return self._commit_crate(crate_record, now_dt)

    def _commit_crate(self, crate_record, now_dt):
        crate_id = crate_record["crate_id"]
        dom_id = crate_record["dominant_id"]
        packets = crate_record["total_packets"]
        passed = crate_record["verdict_level"] == "pass"
        alert = None if passed else state.make_alert(
            f"Defect on {crate_id}: {crate_record['verdict']}", crate_record["verdict_level"], crate_id,
        )
        with state.lock:
            if not getattr(state, "hydrated", False) or state.shift_id is None:
                raise sqlite3.OperationalError("Database state is not hydrated; refusing commit")
            crate_counts = dict(state.crate_variant_counts)
            if dom_id in crate_counts:
                crate_counts[dom_id] += 1
            packet_counts = dict(state.variant_counts)
            if dom_id in packet_counts:
                packet_counts[dom_id] += packets
            else:
                for key, count in crate_record["breakdown"].items():
                    packet_counts[key] = packet_counts.get(key, 0) + count
            booth = {**state.active_booth, "loaded": dict(state.active_booth["loaded"])}
            if dom_id in booth["loaded"]:
                booth["loaded"][dom_id] += packets
            totals = {
                "total_crates": state.total_crates + 1,
                "passed_crates": state.passed_crates + int(passed),
                "defect_crates": state.defect_crates + int(not passed),
                "total_packets": state.total_packets + packets,
                "total_liters": state.total_liters + crate_record["total_liters"],
                "total_value_rs": state.total_value_rs + crate_record["total_value_rs"],
                "crate_variant_counts": crate_counts,
                "variant_counts": packet_counts,
            }
            db_started = time.perf_counter()
            try:
                db.persist_inspection(state.shift_id, crate_record, totals, booth, alert, observed=now_dt)
            except sqlite3.Error:
                self.audit_errors += 1
                raise
            finally:
                pipeline_timings.record("audit_sqlite", db_started)
            for key, value in totals.items():
                setattr(state, key, value)
            state.active_booth = booth
            state.recent_crates.appendleft(crate_record)
            if alert is not None:
                state.alerts.appendleft(alert)
                sse_broker.publish("alert", alert)
            sse_broker.publish("crate", crate_record)
            if dom_id in booth["loaded"]:
                sse_broker.publish("booth", booth)

        csv_started = time.perf_counter()
        try:
            with audit_csv_lock:
                write_header = not AUDIT_LOG_CSV.exists()
                with open(AUDIT_LOG_CSV, "a", newline="", encoding="utf-8") as f:
                    writer = csv.writer(f)
                    if write_header:
                        writer.writerow(["Timestamp", "Crate_ID", "Verdict", "Total_Packets", "Liters", "Value_Rs", "Breakdown"])
                    writer.writerow([
                        now_dt.strftime("%Y-%m-%d %H:%M:%S"),
                        crate_id,
                        crate_record.get("verdict", ""),
                        crate_record.get("total_packets", 0),
                        crate_record.get("total_liters", 0.0),
                        crate_record.get("total_value_rs", 0.0),
                        str(crate_record.get("breakdown", {})),
                    ])
            append_crate_to_shift_log(LOGS_DIR, now_dt, crate_record)
        except Exception as e:
            if hasattr(self, "audit_errors"):
                self.audit_errors += 1
            print(f"[Audit CSV Write Error]: {e}")
        finally:
            pipeline_timings.record("audit_csv", csv_started)

        print(f"[LOGGED CRATE] {crate_id} -> {crate_record.get('verdict', '')} | Liters: {crate_record.get('total_liters', 0.0)}L")
        return crate_record


camera_stream = VideoCameraStream(start_capture=os.environ.get("AAVIN_DISABLE_CAPTURE_START") != "1")

import atexit
import signal

_SHUTDOWN_EVENT = threading.Event()
_cleanup_lock = threading.Lock()
_cleanup_done = False
_prev_sigterm = None


def _graceful_cleanup(signum=None, frame=None):
    global _cleanup_done
    with _cleanup_lock:
        if _cleanup_done:
            pass
        else:
            _cleanup_done = True
            _SHUTDOWN_EVENT.set()
            try:
                sse_broker.close()
            except Exception:
                pass
            try:
                if hasattr(camera_stream, "stop"):
                    camera_stream.stop()
                if hasattr(nvenc_hls, "stop"):
                    nvenc_hls.stop()
                if hasattr(snapshot_writer, "stop"):
                    snapshot_writer.stop()
                if _DATA_DIR_LOCK is not None:
                    _DATA_DIR_LOCK.release()
            except Exception:
                pass
    if signum is not None:
        prev = _prev_sigterm
        if callable(prev) and prev is not _graceful_cleanup:
            prev(signum, frame)
        elif prev == signal.SIG_DFL:
            raise SystemExit(0)

atexit.register(_graceful_cleanup)
try:
    if threading.current_thread() is threading.main_thread():
        _prev_sigterm = signal.getsignal(signal.SIGTERM)
        signal.signal(signal.SIGTERM, _graceful_cleanup)
except (ValueError, AttributeError):
    pass

# -----------------------------------------------------------------------------
# Video Streaming Generator (MJPEG)
# -----------------------------------------------------------------------------
def generate_frames():
    """MJPEG fan-out over pre-encoded frames with backpressure and frame dropping."""
    camera_stream.add_stream_subscriber()
    last_seq = -1
    try:
        while camera_stream.is_running and not _SHUTDOWN_EVENT.is_set():
            with camera_stream.frame_cond:
                camera_stream.frame_cond.wait_for(
                    lambda expected_seq=last_seq: _SHUTDOWN_EVENT.is_set()
                    or not camera_stream.is_running
                    or (camera_stream.current_mjpeg_part is not None and camera_stream.current_jpeg_seq != expected_seq),
                    timeout=1.0,
                )
                if _SHUTDOWN_EVENT.is_set() or not camera_stream.is_running:
                    break
                seq = camera_stream.current_jpeg_seq
                part = camera_stream.current_mjpeg_part
            if part is None or seq == last_seq:
                continue
            last_seq = seq
            yield part
    except GeneratorExit:
        raise
    finally:
        camera_stream.remove_stream_subscriber()


# -----------------------------------------------------------------------------
# Flask Web Routes
# -----------------------------------------------------------------------------
@app.route("/")
def index():
    """Main Plant Management Dashboard (React SPA or fallback template)."""
    dist_index = FRONTEND_DIST / "index.html"
    if dist_index.exists():
        return send_from_directory(FRONTEND_DIST, "index.html", max_age=0)
    return render_template("index.html")


@app.route("/monitor")
def monitor():
    """Overhead Conveyor Kiosk Display for plant floor workers."""
    dist_monitor = FRONTEND_DIST / "monitor.html"
    if dist_monitor.exists():
        return send_from_directory(FRONTEND_DIST, "monitor.html", max_age=0)
    return render_template("monitor.html")


@app.route("/assets/<path:filename>")
def serve_frontend_assets(filename):
    """Serve built frontend static assets (JS, CSS, icons, fonts)."""
    assets_dir = FRONTEND_DIST / "assets"
    if assets_dir.exists():
        resp = send_from_directory(assets_dir, filename)
        resp.headers["Cache-Control"] = "public, max-age=31536000, immutable"
        return resp
    abort(404)


@app.route("/video_feed")
def video_feed():
    """MJPEG Video Feed Route for live browser display."""
    resp = Response(generate_frames(), mimetype="multipart/x-mixed-replace; boundary=frame")
    resp.headers["Cache-Control"] = "no-cache, no-store, must-revalidate"
    resp.headers["Pragma"] = "no-cache"
    resp.headers["Expires"] = "0"
    return resp


@app.route("/stream/hls/<path:filename>")
def serve_hls_stream(filename):
    """Serve hardware-encoded H.264 NVENC HLS playlist and segments."""
    nvenc_hls.activate()
    hls_file = nvenc_hls.hls_dir / filename
    if not hls_file.exists():
        abort(404)
    resp = send_from_directory(nvenc_hls.hls_dir, filename)
    resp.headers["Cache-Control"] = "no-cache, no-store, must-revalidate"
    return resp


@app.route("/snapshots/<filename>")
def serve_snapshot(filename):
    """Serve saved crate inspection snapshots with cache header."""
    resp = send_from_directory(SNAPSHOT_DIR, filename)
    resp.headers["Cache-Control"] = "public, max-age=86400"
    return resp


@app.route("/livez")
def livez():
    """Process liveness probe with immutable per-boot identifier and no-store caching."""
    live = not _SHUTDOWN_EVENT.is_set()
    resp = jsonify({
        "status": "alive" if live else "stopping",
        "live": live,
        "boot_id": SERVER_BOOT_ID,
    })
    resp.status_code = 200 if live else 503
    resp.headers["Cache-Control"] = "no-store"
    return resp


@app.route("/readyz")
@app.route("/healthz")
@app.route("/api/v1/health")
def healthz():
    """Production health check endpoint exposing decode mode, FPS, latency percentiles, and persistence."""
    live = not _SHUTDOWN_EVENT.is_set()
    vram_mb = get_gpu_vram_mb()
    status_summary = dict(state.current_frame_status)
    pipeline_status = status_summary.get("pipeline_status", "STANDBY")
    age_ms = (time.perf_counter() - camera_stream.last_capture_at) * 1000 if camera_stream.last_capture_at is not None else None
    inference_ready = bool(ai_engine.provider and ai_engine.provider.lower() not in
                           ("none", "disabled", "error", "initializing", "unavailable"))
    quarantined_cnt = outbox.quarantined_count()
    corrupt_pending: List[Dict[str, Any]] = []
    if quarantined_cnt:
        try:
            corrupt_pending = outbox.list_quarantined_summary(limit=25, timeout_s=0.3)
        except Exception:
            corrupt_pending = []
    unresolved_cnt = outbox.unresolved_count()
    persistence_ok = (
        getattr(state, "hydrated", False)
        and state.shift_id is not None
        and not snapshot_writer.failed
        and camera_stream.pending_retry is None
        and quarantined_cnt == 0
        and unresolved_cnt == 0
    )
    healthy = (live and pipeline_status in ("LIVE", "SIM", "REPLAY") and inference_ready and persistence_ok
               and age_ms is not None and age_ms <= 5000 and not status_summary.get("is_stalled"))
    p50_ms, p95_ms = ai_engine.get_latency_percentiles()
    rtsp_reconnects = 0
    reader = camera_stream.reader
    if reader is not None and hasattr(reader, "reconnect_count"):
        rtsp_reconnects = int(reader.reconnect_count)

    resp = jsonify({
        "status": "ok" if healthy else "degraded",
        "ready": healthy,
        "live": live,
        "boot_id": SERVER_BOOT_ID,
        "pipeline_status": pipeline_status,
        "decode_mode": status_summary.get("decode_mode", "UNKNOWN"),
        "capture_fps": status_summary.get("capture_fps", 0.0),
        "source_fps": 0.0 if pipeline_status == "STANDBY" else status_summary.get("capture_fps", 0.0),
        "processed_fps": status_summary.get("inference_fps", 0.0),
        "skipped_live_frames": status_summary.get("skipped_live_frames", 0),
        "source_frame_id": status_summary.get("source_frame_id"),
        "inference_provider": ai_engine.provider,
        "gpu_pipeline": ai_engine.gpu_pipeline,
        "stage_timings_ms": pipeline_timings.snapshot(),
        "capture_errors": camera_stream.capture_errors,
        "audit_errors": camera_stream.audit_errors,
        "inference_fps": status_summary.get("inference_fps", 0.0),
        "inference_p50_ms": p50_ms,
        "inference_p95_ms": p95_ms,
        "encode_fps": status_summary.get("encode_fps", 0.0),
        "stream_fps": status_summary.get("stream_fps", 0.0),
        "frame_age_ms": age_ms if age_ms is not None else 0.0,
        "rtsp_reconnect_count": rtsp_reconnects,
        "snapshot_queue_depth": outbox.depth,
        "pending_inspections": outbox.depth,
        "journal_capacity": getattr(outbox, "CAPACITY", 128),
        "journal_warning": bool(outbox.depth >= getattr(outbox, "WARN_THRESHOLD", 96)),
        "journal_paused": bool(outbox.depth >= getattr(outbox, "CAPACITY", 128) or camera_stream.pending_retry is not None),
        "quarantined_outbox_count": quarantined_cnt,
        "corrupt_pending": corrupt_pending,
        "unresolved_exits": unresolved_cnt,
        "settings_revision": int(getattr(state, "settings_revision", 0)),
        "persistence_ok": persistence_ok,
        "inspection_write_failures": snapshot_writer.failures,
        "db_write_ms": db.last_write_ms,
        "strict_counting": bool(state.strict_counting),
        "error_correction_enabled": bool(state.error_correction_enabled),
        "effective_error_correction": bool(state.error_correction_enabled and not state.strict_counting),
        "roi_margin": float(state.roi_margin),
        "conveyor_axis": str(state.conveyor_axis),
        "belt_direction": str(state.belt_direction),
        "gpu_vram_mb": vram_mb,
        "gpu_total_mb": 8192,
        "gpu_name": "NVIDIA GeForce RTX 3050",
        "model_mode": state.model_mode,
        "subscribers": getattr(camera_stream, "stream_subscribers", 0),
        "source_kind": camera_stream.source_type,
        "logging_eligible": camera_stream._is_source_logging_eligible(),
        "inference_ready": inference_ready,
        "active_source": mask_rtsp_url(str(camera_stream.active_source_label)),
        "app_version": APP_VERSION,
    })
    resp.status_code = 200 if healthy else 503
    resp.headers["Cache-Control"] = "no-store"
    return resp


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
    client_key = request.remote_addr or "unix"
    now = time.monotonic()
    with _AUTH_FAILURES_LOCK:
        hist = [ts for ts in _AUTH_FAILURES.get(client_key, []) if (now - ts) < 60.0]
        _AUTH_FAILURES[client_key] = hist
        if len(hist) >= 10:
            retry_s = max(1, int(60.0 - (now - hist[0])))
            resp = jsonify({
                "success": False,
                "message": f"Too many failed sign-in attempts; retry in {retry_s}s",
            })
            resp.status_code = 429
            resp.headers["Retry-After"] = str(retry_s)
            return resp

    payload = request.get_json(silent=True) or {}
    candidate = payload.get("token") if isinstance(payload.get("token"), str) else ""
    if not _verify_operator_token(candidate):
        with _AUTH_FAILURES_LOCK:
            hist = [ts for ts in _AUTH_FAILURES.get(client_key, []) if (now - ts) < 60.0]
            hist.append(now)
            _AUTH_FAILURES[client_key] = hist
        return jsonify({
            "success": False,
            "auth_required": True,
            "message": "Invalid operator token",
        }), 401

    with _AUTH_FAILURES_LOCK:
        _AUTH_FAILURES.pop(client_key, None)
    resp = jsonify({
        "success": True,
        "authenticated": True,
        "message": "Operator session unlocked",
    })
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


@app.route("/api/v1/diagnostics")
@require_operator_auth
def get_diagnostics():
    """Detailed pipeline diagnostics including GStreamer ring buffer and GPU info."""
    from cctv_stream import get_gst_diagnostics, check_gstreamer_capabilities
    return jsonify({
        "gstreamer_caps": check_gstreamer_capabilities(),
        "gstreamer_logs": get_gst_diagnostics(),
        "gpu_vram_mb": get_gpu_vram_mb(force=True),
        "gpu_total_mb": 8192,
        "gpu_name": "NVIDIA GeForce RTX 3050",
        "model_mode": state.model_mode,
        "camera_source": mask_rtsp_url(str(state.camera_index)),
        "active_source_label": camera_stream.active_source_label,
        "pipeline_status": state.current_frame_status.get("pipeline_status", "UNKNOWN"),
        "decode_mode": state.current_frame_status.get("decode_mode", "UNKNOWN"),
        "stream_subscribers": getattr(camera_stream, "stream_subscribers", 0),
        "app_version": APP_VERSION,
    })


@app.route("/api/v1/stream")
def sse_stream():
    """Server-Sent Events real-time telemetry stream (4 Hz tick + change events)."""
    with sse_broker.lock:
        active_clients = len(sse_broker.clients)
    if active_clients >= MAX_SSE_CLIENTS:
        resp = jsonify({
            "success": False,
            "message": "Too many concurrent SSE streams open",
        })
        resp.status_code = 503
        resp.headers["Retry-After"] = "5"
        return resp

    q_ref: List[Optional[queue.Queue]] = [None]

    def _cleanup_client() -> None:
        q = q_ref[0]
        if q is not None:
            q_ref[0] = None
            sse_broker.unsubscribe(q)

    def stream_gen():
        q = None
        try:
            if _SHUTDOWN_EVENT.is_set():
                return
            q = sse_broker.subscribe()
            q_ref[0] = q
            try:
                initial_data = build_stats_payload()
                yield f"event: tick\ndata: {json.dumps(initial_data)}\n\n"
            except GeneratorExit:
                raise
            except Exception as exc:
                print(f"[SSE] Initial stream payload error: {exc}")
                return
            last_heartbeat = time.time()
            while not _SHUTDOWN_EVENT.is_set():
                try:
                    msg = q.get(timeout=1.0)
                    if msg is None or _SHUTDOWN_EVENT.is_set():
                        break
                    yield msg
                except queue.Empty:
                    pass
                now = time.time()
                if (now - last_heartbeat) > 15.0:
                    last_heartbeat = now
                    yield ": ping\n\n"
        except GeneratorExit:
            pass
        finally:
            _cleanup_client()

    resp = Response(
        stream_gen(),
        mimetype="text/event-stream",
        headers={
            "Cache-Control": "no-cache",
            "X-Accel-Buffering": "no",
            "Connection": "keep-alive",
        },
    )
    resp.call_on_close(_cleanup_client)
    return resp


# -----------------------------------------------------------------------------
# REST API Endpoints
# -----------------------------------------------------------------------------
@app.route("/api/stats")
def get_stats():
    """Returns shift totals, variant distribution, and real-time crate status."""
    return jsonify(build_stats_payload())


@app.route("/api/cameras")
def get_cameras():
    """Returns detected camera inputs, verified video loops, and continuous simulation."""
    is_cctv_live = check_cctv_online() if callable(check_cctv_online) else False
    is_cctv_active = str(state.camera_index).lower() in ("cctv", "rtsp", "network", "hipc") or str(state.camera_index).startswith("rtsp://")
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
            if vid.suffix.lower() in ALLOWED_VIDEO_EXTENSIONS:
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


def _upload_dir_used_total() -> int:
    total = 0
    if not UPLOAD_DIR.exists():
        return 0
    for p in UPLOAD_DIR.iterdir():
        if p.name.startswith(".") or not p.is_file():
            continue
        try:
            total += p.stat().st_size
        except OSError:
            pass
    return total


def _probe_uploaded_video_before_publish(path: Path, timeout_s: float = 3.0) -> Tuple[bool, str]:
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


_upload_publish_seq = itertools.count(1)


def _publish_unique_upload_file(upload_root: Path, tmp_path: Path, clean_name: str, active_cam: str) -> str:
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
        seq = next(_upload_publish_seq)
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


_upload_lock = threading.Lock()


@app.route("/api/upload_video", methods=["POST"])
@require_operator_write_auth
def upload_video():
    """Upload a factory conveyor video for instant inspection testing and looping."""
    if not _upload_lock.acquire(blocking=False):
        return jsonify({"success": False, "message": "Another upload is in progress"}), 409
    try:
        return _save_upload()
    finally:
        _upload_lock.release()


def _save_upload():
    if "video" not in request.files:
        return jsonify({"success": False, "message": "No video file provided"}), 400
    file = request.files["video"]
    if not file or not file.filename:
        return jsonify({"success": False, "message": "No file selected"}), 400

    base_name = Path(file.filename).name
    clean_name = secure_filename(base_name)
    ext = f".{clean_name.rsplit('.', 1)[1].lower()}" if "." in clean_name else ""
    if not clean_name or ".." in clean_name:
        return jsonify({"success": False, "message": "Invalid video filename"}), 400
    if ext not in ALLOWED_VIDEO_EXTENSIONS:
        return jsonify({"success": False, "message": f"Unsupported video extension '{Path(base_name).suffix}'"}), 400

    UPLOAD_DIR.mkdir(parents=True, exist_ok=True)
    upload_root = UPLOAD_DIR.resolve()
    min_free = int(os.environ.get("AAVIN_MIN_FREE_DISK_BYTES", str(MIN_FREE_DISK_BYTES)))
    max_dir = int(os.environ.get("AAVIN_MAX_UPLOAD_DIR_BYTES", str(MAX_UPLOAD_DIR_BYTES)))
    if shutil.disk_usage(upload_root).free <= min_free:
        return jsonify({"success": False, "message": "Insufficient free disk space to accept uploaded video"}), 507

    existing = next((entry for entry in upload_root.iterdir() if entry.name == clean_name), None)
    if existing is not None and existing.is_symlink():
        return jsonify({"success": False, "message": "Invalid upload target path"}), 400

    available = shutil.disk_usage(upload_root).free - min_free
    base_used = _upload_dir_used_total()
    if base_used >= max_dir:
        return jsonify({"success": False, "message": "Upload directory storage quota reached"}), 507
    req_len = request.content_length
    if req_len is not None and req_len > MAX_UPLOAD_BYTES + 65536:
        return jsonify({"success": False, "message": "Uploaded video exceeds 512 MiB limit"}), 413

    chunk_timeout_s = max(0.05, float(os.environ.get("AAVIN_UPLOAD_CHUNK_TIMEOUT_MS", "15000")) / 1000.0)
    total_timeout_s = max(0.05, float(os.environ.get("AAVIN_UPLOAD_TOTAL_TIMEOUT_MS", "120000")) / 1000.0)
    deadline = time.monotonic() + total_timeout_s

    tmp_fd, tmp_str = tempfile.mkstemp(prefix=f".upload_{os.getpid()}_", suffix=".part", dir=str(upload_root))
    tmp_path = Path(tmp_str)
    written = 0
    try:
        with os.fdopen(tmp_fd, "wb") as out_f:
            while True:
                t0 = time.monotonic()
                if t0 > deadline:
                    tmp_path.unlink(missing_ok=True)
                    return jsonify({"success": False, "message": "Upload exceeded total timeout"}), 408
                chunk = file.stream.read(1024 * 1024)
                if (time.monotonic() - t0) > chunk_timeout_s or time.monotonic() > deadline:
                    tmp_path.unlink(missing_ok=True)
                    return jsonify({"success": False, "message": "Upload timed out"}), 408
                if not chunk:
                    break
                written += len(chunk)
                if written > MAX_UPLOAD_BYTES:
                    tmp_path.unlink(missing_ok=True)
                    return jsonify({"success": False, "message": "Uploaded video exceeds 512 MiB limit"}), 413
                if written > available or (base_used + written) > max_dir:
                    tmp_path.unlink(missing_ok=True)
                    return jsonify({"success": False, "message": "Upload directory storage quota exceeded"}), 507
                out_f.write(chunk)
            out_f.flush()
            os.fsync(out_f.fileno())
        if shutil.disk_usage(upload_root).free < min_free:
            tmp_path.unlink(missing_ok=True)
            return jsonify({"success": False, "message": "Insufficient free disk space after upload write"}), 507

        valid_ok, valid_err = _probe_uploaded_video_before_publish(tmp_path)
        if not valid_ok:
            tmp_path.unlink(missing_ok=True)
            return jsonify({"success": False, "message": valid_err}), 400

        with state.lock:
            active_cam = str(state.camera_index)
        clean_name = _publish_unique_upload_file(upload_root, tmp_path, clean_name, active_cam)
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
    }), (200 if success else 400)


@app.route("/api/crates")
@app.route("/api/audit-log")
def get_recent_crates():
    """Returns recent inspected crates."""
    with state.lock:
        return jsonify(list(state.recent_crates))


@app.route("/api/logs/hierarchy")
def get_logs_hierarchy():
    """Return Month -> Week -> Day -> Shift folder hierarchy and summary counts."""
    reconcile_err: Optional[str] = None
    try:
        active_crates = 0
        with state.lock:
            active_crates = int(state.total_crates or 0)
        if active_crates > 0:
            active_csv = Path(LOGS_DIR) / classify_shift().rel_dir / "audit_log.csv"
            if not active_csv.is_file():
                sync_db_crates_to_folders(LOGS_DIR, db)
    except Exception as e:
        reconcile_err = str(e)
    tree = build_logs_hierarchy(LOGS_DIR)
    if reconcile_err:
        tree["degraded"] = True
        tree["partial"] = True
        tree["error_count"] = int(tree.get("error_count", 0)) + 1
        tree["reconcile_error"] = reconcile_err
        errors = list(tree.get("errors", []))
        errors.append(f"Shift CSV reconcile failed: {reconcile_err}")
        tree["errors"] = errors
    return jsonify(tree)


@app.route("/api/logs/records")
def get_shift_folder_records():
    """Return crate inspection records for a specific month/week/day/shift folder."""
    month = request.args.get("month", "")
    week = request.args.get("week", "")
    day = request.args.get("day", "")
    shift = request.args.get("shift", "")
    try:
        limit = max(1, min(2000, int(request.args.get("limit", 500))))
    except ValueError:
        limit = 500
    records = read_shift_folder_records(LOGS_DIR, month, week, day, shift, db=db, limit=limit)
    if records is None:
        return jsonify({"success": False, "message": "Shift log folder not found"}), 404
    return jsonify(records)


CSV_EXPORT_BATCH_SIZE = 1000
CSV_FILE_STREAM_CHUNK_BYTES = 64 * 1024


def _stream_csv_file_response(file_path: Path, filename: str) -> Response:
    """Stream an existing CSV file from disk in fixed 64 KiB chunks."""
    file_obj = open(file_path, "rb")

    def _generate():
        try:
            while True:
                chunk = file_obj.read(CSV_FILE_STREAM_CHUNK_BYTES)
                if not chunk:
                    break
                yield chunk
        finally:
            file_obj.close()

    return Response(
        stream_with_context(_generate()),
        mimetype="text/csv",
        headers={"Content-disposition": f"attachment; filename={filename}"},
    )


@app.route("/api/logs/export")
def export_shift_folder_csv():
    """Download the audit_log.csv for a specific month/week/day/shift folder."""
    month = request.args.get("month", "")
    week = request.args.get("week", "")
    day = request.args.get("day", "")
    shift = request.args.get("shift", "")
    csv_path = resolve_shift_csv_path(LOGS_DIR, month, week, day, shift)
    if csv_path is None or not csv_path.exists():
        return "No audit logs available for this shift folder.", 404
    filename = f"aavin_audit_{day}_{shift}.csv"
    try:
        return _stream_csv_file_response(csv_path, filename)
    except OSError:
        return "No audit logs available for this shift folder.", 404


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
    with camera_stream.switch_lock:
        with camera_stream.frame_lock:
            frame = camera_stream.current_annotated_frame
        with state.lock:
            summary = dict(state.current_frame_status)
        if not camera_stream._is_source_logging_eligible():
            return jsonify({
                "success": False,
                "message": "Replay and simulation sources are not eligible for production logging",
            }), 409
        if frame is None or not summary.get("has_crate", False):
            return jsonify({"success": False, "message": "No crate detected in camera view"}), 400
        if camera_stream.last_capture_at is not None and time.perf_counter() - camera_stream.last_capture_at > 2.5:
            return jsonify({"success": False, "message": "Camera frame is stale"}), 409
        if summary.get("is_stalled") or summary.get("pipeline_status") in ("STALE", "STANDBY", "ERROR") or float(summary.get("frame_age_ms") or 0.0) > 2500.0:
            return jsonify({"success": False, "message": "Camera feed is stale or paused; cannot log outdated frame"}), 409
        tid = summary.get("active_track_id")
        session_id = int(summary.get("active_source_session_id", camera_stream.source_session_id))
        tr = camera_stream.accuracy_regulator.tracks.get(tid) if tid is not None else None
        if summary.get("active_is_logged") or camera_stream._is_track_session_logged(session_id, tid) or (tr is not None and tr.is_logged):
            return jsonify({"success": False, "already_logged": True, "message": "This crate has already been logged"}), 409
        if (session_id != camera_stream.source_session_id or not summary.get("active_in_gate")
                or summary.get("active_is_scanning") or tr is None or not tr.locked_result):
            return jsonify({"success": False, "message": "Waiting for a stable crate in the inspection gate"}), 409
        try:
            record = camera_stream.log_crate(summary, frame)
        except (sqlite3.Error, OSError, cv2.error) as e:
            print(f"[Manual crate persistence error]: {e}")
            return jsonify({"success": False, "message": "Could not save crate inspection"}), 503
        camera_stream._mark_track_session_logged(session_id, tid)
        camera_stream.accuracy_regulator.mark_logged(tid)
        with state.lock:
            state.current_frame_status["active_is_logged"] = True
            state.current_frame_status["inspection_ready"] = False
    return jsonify({"success": True, "crate": record})


@app.route("/api/reset_shift", methods=["POST"])
@require_operator_write_auth
def reset_shift():
    """Reset shift production counts."""
    with camera_stream.switch_lock:
        if (
            outbox.depth
            or outbox.quarantined_count() > 0
            or outbox.unresolved_count() > 0
            or camera_stream.pending_retry is not None
            or bool(getattr(camera_stream, "_frozen_pending_exits", None))
            or bool(getattr(snapshot_writer, "failed", False))
        ):
            return jsonify({"success": False, "message": "Waiting for pending or unresolved inspections"}), 503
        try:
            state.reset_shift()
        except sqlite3.OperationalError as e:
            print(f"[DB Reset Shift Busy]: {e}")
            return jsonify({"success": False, "message": "Database busy; retry shift reset"}), 503
        except sqlite3.Error as e:
            print(f"[DB Reset Shift Error]: {e}")
            return jsonify({"success": False, "message": "Could not reset shift in database"}), 503
        except Exception as e:
            print(f"[Reset Shift Error]: {e}")
            return jsonify({"success": False, "message": "Shift reset failed"}), 500
        camera_stream._reset_source_frame()
        with camera_stream.frame_cond:
            camera_stream.current_annotated_frame = None
    return jsonify({"success": True, "message": "Shift statistics reset successfully"})


@app.route("/api/settings", methods=["POST"])
@require_operator_write_auth
def update_settings():
    """Update confidence threshold, camera source, ROI margin, strict/error-correction mode, or auto-log state."""
    data = request.get_json(silent=True)
    if data is None:
        data = {}
    if not isinstance(data, dict):
        return jsonify({"success": False, "message": "Request body must be a JSON object"}), 400

    parsed_conf: Optional[float] = None
    parsed_roi: Optional[float] = None
    parsed_autolog: Optional[bool] = None
    parsed_strict: Optional[bool] = None
    parsed_ec: Optional[bool] = None

    if "confidence_threshold" in data:
        raw_c = data["confidence_threshold"]
        if isinstance(raw_c, bool) or not isinstance(raw_c, (int, float)) or not bool(np.isfinite(float(raw_c))):
            return jsonify({"success": False, "message": "Invalid non-finite confidence_threshold"}), 400
        parsed_conf = max(0.05, min(0.95, float(raw_c)))
    if "roi_margin" in data:
        raw_m = data["roi_margin"]
        if isinstance(raw_m, bool) or not isinstance(raw_m, (int, float)) or not bool(np.isfinite(float(raw_m))):
            return jsonify({"success": False, "message": "Invalid non-finite roi_margin"}), 400
        parsed_roi = round(max(0.08, min(0.35, float(raw_m))), 4)
    if "auto_log_enabled" in data:
        if not isinstance(data["auto_log_enabled"], bool):
            return jsonify({"success": False, "message": "auto_log_enabled must be a boolean"}), 400
        parsed_autolog = data["auto_log_enabled"]
    if "strict_counting" in data:
        if not isinstance(data["strict_counting"], bool):
            return jsonify({"success": False, "message": "strict_counting must be a boolean"}), 400
        parsed_strict = data["strict_counting"]
    if "error_correction_enabled" in data:
        if not isinstance(data["error_correction_enabled"], bool):
            return jsonify({"success": False, "message": "error_correction_enabled must be a boolean"}), 400
        parsed_ec = data["error_correction_enabled"]

    db_pairs: List[tuple[str, str]] = []
    if parsed_strict is not None:
        db_pairs.append(("strict_counting", "1" if parsed_strict else "0"))
    if parsed_ec is not None:
        db_pairs.append(("error_correction_enabled", "1" if parsed_ec else "0"))
    if parsed_roi is not None:
        db_pairs.append(("roi_margin", f"{parsed_roi:.4f}"))

    unlock_needed = False
    settings_lock = getattr(state, "settings_update_lock", None)
    if settings_lock is None:
        settings_lock = state.lock
    with settings_lock:
        with state.lock:
            if db_pairs:
                try:
                    db.set_settings_batch(db_pairs)
                except sqlite3.Error as e:
                    print(f"[Settings DB Persist Error]: {e}")
                    return jsonify({
                        "success": False,
                        "durable_settings_saved": False,
                        "message": "Could not persist settings to database",
                    }), 503

            prev_effective = bool(state.error_correction_enabled) and not bool(state.strict_counting)
            if parsed_conf is not None:
                state.confidence_threshold = parsed_conf
            if parsed_autolog is not None:
                state.auto_log_enabled = parsed_autolog
            if parsed_strict is not None:
                state.strict_counting = parsed_strict
            if parsed_ec is not None:
                state.error_correction_enabled = parsed_ec
            if parsed_roi is not None:
                state.roi_margin = parsed_roi
            state.settings_revision = int(getattr(state, "settings_revision", 0)) + 1
            rev = state.settings_revision
            new_effective = bool(state.error_correction_enabled) and not bool(state.strict_counting)
            unlock_needed = prev_effective and not new_effective

        if unlock_needed:
            with camera_stream.switch_lock:
                camera_stream.accuracy_regulator.unlock_tolerance_tracks()

        success = True
        msg = "Settings updated successfully"
        source_switched = None
        if "camera_index" in data:
            success, msg = camera_stream.switch_source(data["camera_index"])
            source_switched = bool(success)

        return jsonify({
            "success": success,
            "durable_settings_saved": True,
            "source_switched": source_switched,
            "settings_revision": rev,
            "message": msg,
            "settings": {
                "confidence_threshold": state.confidence_threshold,
                "auto_log_enabled": state.auto_log_enabled,
                "strict_counting": state.strict_counting,
                "error_correction_enabled": state.error_correction_enabled,
                "effective_error_correction": bool(state.error_correction_enabled and not state.strict_counting),
                "roi_margin": state.roi_margin,
                "conveyor_axis": state.conveyor_axis,
                "belt_direction": state.belt_direction,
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
            booth = {**state.active_booth, "loaded": dict(state.active_booth["loaded"])}
            for key in ("booth_id", "name", "vehicle_no", "requirements"):
                if key in data:
                    booth[key] = data[key]
            if data.get("reset_loaded"):
                booth["loaded"] = dict.fromkeys(booth["loaded"], 0)
            try:
                db.save_booth(booth)
            except sqlite3.Error as e:
                print(f"[DB Booth Save Note]: {e}")
                return jsonify({"success": False, "message": "Could not save booth"}), 503
            state.active_booth = booth
            sse_broker.publish("booth", booth)
        return jsonify({"success": True, "booth": booth})

    with state.lock:
        return jsonify(state.active_booth)


@app.route("/api/outbox/quarantine", methods=["GET"])
@require_operator_auth
def get_quarantined_outbox():
    return jsonify({
        "quarantined": outbox.list_quarantined(),
        "unresolved_exits": outbox.list_unresolved_exits(),
    })


@app.route("/api/outbox/quarantine/<crate_id>/resolve", methods=["POST"])
@require_operator_write_auth
def resolve_quarantined_outbox(crate_id: str):
    data = request.get_json(silent=True) or {}
    action = str(data.get("action", "")).strip().lower()
    if action == "replay":
        record_json = data.get("record_json")
        if not isinstance(record_json, str) or not record_json.strip():
            return jsonify({"success": False, "message": "record_json string is required for replay"}), 400
        try:
            outbox.replay_quarantined(crate_id, record_json)
            return jsonify({"success": True, "action": "replayed", "crate_id": crate_id})
        except (ValueError, json.JSONDecodeError) as exc:
            print(f"[Quarantine Replay Validation Error]: {exc}")
            return jsonify({"success": False, "message": "Invalid quarantined record payload or crate identifier"}), 400
        except sqlite3.Error as exc:
            print(f"[Quarantine Replay DB Error]: {exc}")
            return jsonify({"success": False, "message": "Database error while replaying quarantined inspection"}), 503
        except Exception as exc:
            print(f"[Quarantine Replay Error]: {exc}")
            return jsonify({"success": False, "message": "Failed to replay quarantined inspection"}), 500
    if action == "acknowledge_unresolved":
        note = str(data.get("note", "operator acknowledged unresolved quarantine")).strip()
        try:
            outbox.acknowledge_unresolved_quarantined(crate_id, note)
            state.add_alert(f"Operator acknowledged unresolved outbox entry {crate_id}", "warn", crate_id)
            return jsonify({"success": True, "action": "acknowledged_unresolved", "crate_id": crate_id})
        except ValueError:
            return jsonify({"success": False, "message": "Quarantined inspection entry not found"}), 404
        except sqlite3.Error as exc:
            print(f"[Quarantine Acknowledge DB Error]: {exc}")
            return jsonify({"success": False, "message": "Database error while acknowledging quarantined inspection"}), 503
        except Exception as exc:
            print(f"[Quarantine Acknowledge Error]: {exc}")
            return jsonify({"success": False, "message": "Failed to acknowledge quarantined inspection"}), 500
    return jsonify({"success": False, "message": "Invalid resolution action"}), 400


@app.route("/api/export_csv")
def export_csv():
    """Download shift audit CSV log (backed by SQLite WAL with flat CSV fallback)."""
    filename = f"aavin_audit_{datetime.now().strftime('%Y%m%d')}.csv"
    batch_iter = None
    try:
        batch_iter = db.iter_shift_crates_for_csv_batches(
            getattr(state, "shift_id", None),
            batch_size=CSV_EXPORT_BATCH_SIZE,
        )
        first_batch = next(batch_iter, None)
        if first_batch:
            def _generate_csv():
                buf = io.StringIO()
                writer = csv.writer(buf)
                try:
                    writer.writerow(["Timestamp", "Crate_ID", "Verdict", "Total_Packets", "Liters", "Value_Rs", "Breakdown"])
                    writer.writerows(first_batch)
                    yield buf.getvalue()
                    buf.seek(0)
                    buf.truncate(0)
                    for batch in batch_iter:
                        writer.writerows(batch)
                        yield buf.getvalue()
                        buf.seek(0)
                        buf.truncate(0)
                finally:
                    batch_iter.close()

            return Response(
                stream_with_context(_generate_csv()),
                mimetype="text/csv",
                headers={"Content-disposition": f"attachment; filename={filename}"},
            )
        batch_iter.close()
    except Exception as e:
        if batch_iter is not None:
            try:
                batch_iter.close()
            except Exception:
                pass
        print(f"[CSV DB Export Note]: {e}")
    if not AUDIT_LOG_CSV.exists():
        return "No audit logs available yet.", 404
    try:
        return _stream_csv_file_response(AUDIT_LOG_CSV, filename)
    except OSError:
        return "No audit logs available yet.", 404


@app.after_request
def add_cors_headers(response):
    """Apply explicit CORS allowlist headers when configured (never wildcard *)."""
    origin = request.headers.get("Origin")
    if origin:
        allowed = _allowed_cors_origins()
        if origin in allowed:
            response.headers["Access-Control-Allow-Origin"] = origin
            response.headers["Vary"] = "Origin"
            response.headers["Access-Control-Allow-Credentials"] = "true"
            response.headers["Access-Control-Allow-Methods"] = "GET, POST, OPTIONS"
            response.headers["Access-Control-Allow-Headers"] = "Content-Type, Authorization, X-Aavin-Token"
    return response


@app.route("/<path:path>")
def catch_all_spa(path):
    """HTML5 pushState router fallback for client-side routing."""
    if path.startswith("api/") or path.startswith("snapshots/") or path.startswith("assets/"):
        abort(404)
    dist_root = FRONTEND_DIST.resolve()
    if dist_root.is_dir() and not path.endswith(("/", "\\")):
        rel_parts = tuple(p for p in path.replace("\\", "/").split("/") if p)
        if rel_parts and all(p not in (".", "..") for p in rel_parts):
            curr = dist_root
            for idx, part in enumerate(rel_parts):
                is_last = idx == len(rel_parts) - 1
                match = next(
                    (
                        entry for entry in curr.iterdir()
                        if entry.name == part
                        and not entry.is_symlink()
                        and (entry.is_file() if is_last else entry.is_dir())
                    ),
                    None,
                )
                if match is None:
                    curr = None
                    break
                curr = match
            if curr is not None:
                rel_safe = curr.relative_to(dist_root).as_posix()
                return send_from_directory(dist_root, rel_safe, max_age=0 if curr.suffix == ".html" else None)
    dist_index = FRONTEND_DIST / "index.html"
    if dist_index.exists():
        return send_from_directory(FRONTEND_DIST, "index.html", max_age=0)
    abort(404)


# -----------------------------------------------------------------------------
# Main Application Entrypoint
# -----------------------------------------------------------------------------
if __name__ == "__main__":
    host = os.environ.get("AAVIN_HOST", "127.0.0.1")
    port = int(os.environ.get("AAVIN_PORT", "5000"))
    print("\n" + "=" * 70)
    print("   AAVIN DAIRY CONVEYOR PACKET INSPECTION & CRATE MONITOR")
    print(f"   Localhost Dashboard:  http://{host}:{port}")
    print(f"   Overhead Kiosk View:  http://{host}:{port}/monitor")
    print(f"   Operator Token File:  {DATA_DIR / '.aavin_api_token'}")
    print("=" * 70 + "\n")
    app.run(host=host, port=port, debug=False, threaded=True)
