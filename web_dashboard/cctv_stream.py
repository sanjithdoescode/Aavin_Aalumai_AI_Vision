"""Aavin Vision AI - CCTV / Network Camera (RTSP) Streaming Engine.

Provides high-performance, low-latency video streaming for industrial IP cameras,
specifically the Hi-Focus HIPC-T4515-ADLS-I2 network camera connected via Ethernet,
which requires SHA-256 Digest Authentication and H.265 / HEVC decoding.
Hardware acceleration via NVIDIA NVDEC (nvh265dec) with seamless CPU fallback (avdec_h265).
"""

from __future__ import annotations

import collections
import logging
import os
import re
import socket
import subprocess
import threading
import time
from typing import Any, Dict, List, Optional, Tuple
import urllib.parse

import numpy as np

logger = logging.getLogger("cctv_stream")

# Configurable credentials and endpoint for the Hi-Focus HIPC-T4515-ADLS-I2
# Priority: AAVIN_CCTV_RTSP -> Construct from AAVIN_CCTV_USER / PASS / HOST / PORT / PATH -> Default
DEFAULT_CCTV_USER = os.environ.get("AAVIN_CCTV_USER", "admin")
DEFAULT_CCTV_PASS = os.environ.get("AAVIN_CCTV_PASS", "Aavinaalumai_12")
DEFAULT_CCTV_HOST = os.environ.get("AAVIN_CCTV_HOST", "192.168.1.2")
DEFAULT_CCTV_PORT = int(os.environ.get("AAVIN_CCTV_PORT", "554"))
DEFAULT_CCTV_PATH = os.environ.get("AAVIN_CCTV_PATH", "live/ch0")

DEFAULT_CCTV_RTSP = os.environ.get(
    "AAVIN_CCTV_RTSP",
    f"rtsp://{DEFAULT_CCTV_USER}:{DEFAULT_CCTV_PASS}@{DEFAULT_CCTV_HOST}:{DEFAULT_CCTV_PORT}/{DEFAULT_CCTV_PATH}"
)

# Global GStreamer capability cache and stderr ring buffer
_GST_CAPABILITIES: Optional[Dict[str, bool]] = None
_GST_DIAGNOSTICS_BUFFER: collections.deque = collections.deque(maxlen=100)
_GST_DIAGNOSTICS_LOCK = threading.Lock()


def record_gst_diagnostic(line: str) -> None:
    """Record a timestamped GStreamer stderr/diagnostic line."""
    clean_line = line.strip()
    if clean_line:
        ts = time.strftime("%H:%M:%S")
        with _GST_DIAGNOSTICS_LOCK:
            _GST_DIAGNOSTICS_BUFFER.append(f"[{ts}] {clean_line}")


def get_gst_diagnostics() -> List[str]:
    """Retrieve the recent GStreamer diagnostics ring buffer."""
    with _GST_DIAGNOSTICS_LOCK:
        return list(_GST_DIAGNOSTICS_BUFFER)


def check_gstreamer_capabilities(force_refresh: bool = False) -> Dict[str, bool]:
    """Inspect system GStreamer plugins for hardware decoding capabilities."""
    global _GST_CAPABILITIES
    if _GST_CAPABILITIES is not None and not force_refresh:
        return dict(_GST_CAPABILITIES)

    caps = {
        "nvh265dec": False,
        "avdec_h265": False,
        "gst_available": False,
    }

    try:
        r = subprocess.run(["gst-inspect-1.0", "--version"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        caps["gst_available"] = (r.returncode == 0)
    except Exception:
        caps["gst_available"] = False

    if caps["gst_available"]:
        try:
            r = subprocess.run(["gst-inspect-1.0", "nvh265dec"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            caps["nvh265dec"] = (r.returncode == 0)
        except Exception:
            caps["nvh265dec"] = False

        try:
            r = subprocess.run(["gst-inspect-1.0", "avdec_h265"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            caps["avdec_h265"] = (r.returncode == 0)
        except Exception:
            caps["avdec_h265"] = False

    _GST_CAPABILITIES = caps
    record_gst_diagnostic(f"Hardware capability probe: NVDEC={caps['nvh265dec']}, CPU avdec={caps['avdec_h265']}")
    return dict(_GST_CAPABILITIES)


def mask_rtsp_url(url: str) -> str:
    """Mask password from RTSP URL for safe telemetry display and logging."""
    return re.sub(r":([^:@]+)@", r":****@", url)


def parse_rtsp_host_port(url: str) -> Tuple[str, int]:
    """Parse hostname/IP and port from an RTSP URL."""
    try:
        parsed = urllib.parse.urlparse(url)
        host = parsed.hostname or DEFAULT_CCTV_HOST
        port = parsed.port or DEFAULT_CCTV_PORT
        return host, port
    except Exception:
        m = re.search(r"@([^:/]+)(?::(\d+))?", url)
        if m:
            host = m.group(1)
            port = int(m.group(2)) if m.group(2) else 554
            return host, port
        return DEFAULT_CCTV_HOST, DEFAULT_CCTV_PORT


def check_cctv_online(url: Optional[str] = None, timeout: float = 0.4) -> bool:
    """Non-blocking TCP socket probe to verify if the CCTV camera is reachable on port 554."""
    target_url = url or DEFAULT_CCTV_RTSP
    host, port = parse_rtsp_host_port(target_url)
    try:
        sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        sock.settimeout(timeout)
        res = sock.connect_ex((host, port))
        sock.close()
        return res == 0
    except OSError:
        return False


class GstRTSPReader:
    """Ultra-low latency GStreamer-backed RTSP reader with SHA-256 Digest support.
    
    Compatible with both OpenCV VideoCapture interface (read, isOpened, release)
    and high-performance threaded capture (get_frame, stop).
    Features:
    - NVDEC hardware decode with auto-fallback to avdec_h265 on consecutive failures
    - Bounded stderr capture into diagnostic ring buffer
    - Active frame-age watchdog
    - Clean process lifecycle management with no zombie subprocesses
    """

    def __init__(
        self,
        rtsp_url: Optional[str] = None,
        width: int = 1280,
        height: int = 720,
        reconnect_delay: float = 1.5,
    ):
        self.rtsp_url = rtsp_url or DEFAULT_CCTV_RTSP
        self.width = width
        self.height = height
        self.frame_bytes = width * height * 3
        self.reconnect_delay = reconnect_delay

        self.lock = threading.RLock()
        self.running = True
        self.latest_frame: Optional[np.ndarray] = None
        self.last_frame_time = 0.0
        self.frame_id = 0
        self.proc: Optional[subprocess.Popen] = None
        self._connected = False
        self.decode_mode = "PROBING"
        self.reconnect_count = 0
        self.consecutive_nvdec_failures = 0
        self.last_nvdec_failure_time = 0.0

        # Run capability check
        caps = check_gstreamer_capabilities()
        self._can_use_nvdec = caps.get("nvh265dec", False)

        self.thread = threading.Thread(target=self._worker, daemon=True, name="GstRTSPReader")
        self.thread.start()

        # Wait briefly for initial connection
        t0 = time.time()
        while time.time() - t0 < 1.2:
            if self.latest_frame is not None:
                break
            time.sleep(0.04)

    def _stderr_reader(self, proc: subprocess.Popen):
        """Background thread to read and buffer stderr from GStreamer process."""
        try:
            if proc.stderr:
                for line in iter(proc.stderr.readline, b""):
                    if not self.running:
                        break
                    decoded = line.decode("utf-8", errors="replace").strip()
                    if decoded:
                        record_gst_diagnostic(f"[gst-launch] {decoded}")
        except Exception:
            pass

    def _worker(self):
        """Worker thread executing gst-launch-1.0 and reading raw BGR frames."""
        while self.running:
            # Check if NVDEC cooldown (60s) has elapsed to re-attempt NVDEC
            now = time.time()
            caps = check_gstreamer_capabilities()
            if caps.get("nvh265dec", False):
                if self.consecutive_nvdec_failures >= 3:
                    if (now - self.last_nvdec_failure_time) > 60.0:
                        logger.info("[GstRTSPReader] Attempting NVDEC recovery after 60s cooldown")
                        record_gst_diagnostic("Attempting NVDEC recovery after 60s cooldown")
                        self._can_use_nvdec = True
                        self.consecutive_nvdec_failures = 0
                    else:
                        self._can_use_nvdec = False
                else:
                    self._can_use_nvdec = True
            else:
                self._can_use_nvdec = False

            decoder_elem = "nvh265dec" if self._can_use_nvdec else "avdec_h265"
            self.decode_mode = "NVDEC" if self._can_use_nvdec else "CPU"

            cmd = [
                "gst-launch-1.0", "-q",
                "rtspsrc", f"location={self.rtsp_url}", "protocols=tcp", "latency=50", "drop-on-latency=true",
                "tcp-timeout=5000000", "retry=10",
                "!", "rtph265depay",
                "!", "h265parse",
                "!", decoder_elem,
                "!", "videoscale", "n-threads=4",
                "!", "videoconvert", "n-threads=4",
                "!", f"video/x-raw,format=BGR,width={self.width},height={self.height}",
                "!", "queue", "max-size-buffers=2", "leaky=downstream",
                "!", "fdsink", "fd=1", "sync=false"
            ]

            record_gst_diagnostic(f"Launching pipeline: decoder={decoder_elem}, target={mask_rtsp_url(self.rtsp_url)}")

            try:
                self.proc = subprocess.Popen(
                    cmd,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    bufsize=self.frame_bytes * 2
                )
                self._connected = True

                # Start stderr reader
                err_th = threading.Thread(target=self._stderr_reader, args=(self.proc,), daemon=True)
                err_th.start()

                # Active Frame Watchdog: forces reconnect if frame stream stalls > 4 seconds
                def _watchdog(proc_target):
                    while self.running and proc_target.poll() is None:
                        time.sleep(1.0)
                        with self.lock:
                            last_t = self.last_frame_time
                        if last_t > 0 and (time.time() - last_t) > 4.0:
                            record_gst_diagnostic("RTSP frame age stall (>4s) - watchdog initiating reconnect")
                            try:
                                proc_target.terminate()
                            except Exception:
                                pass
                            break

                wd_th = threading.Thread(target=_watchdog, args=(self.proc,), daemon=True)
                wd_th.start()

                frame_count_session = 0
                while self.running and self.proc.poll() is None:
                    raw_data = self._read_exact(self.proc.stdout, self.frame_bytes)
                    if not raw_data or len(raw_data) != self.frame_bytes:
                        break

                    frame = np.frombuffer(raw_data, dtype=np.uint8).reshape((self.height, self.width, 3))
                    with self.lock:
                        self.latest_frame = frame
                        self.last_frame_time = time.time()
                        self.frame_id += 1
                    frame_count_session += 1

                # If NVDEC failed or exited with 0 frames, mark failure and fallback
                if self._can_use_nvdec and frame_count_session == 0:
                    self.consecutive_nvdec_failures += 1
                    self.last_nvdec_failure_time = time.time()
                    logger.warning(
                        f"[GstRTSPReader] NVDEC pipeline produced 0 frames (failure #{self.consecutive_nvdec_failures}); fallback to CPU"
                    )
                    record_gst_diagnostic(f"NVDEC produced 0 frames; consecutive failures: {self.consecutive_nvdec_failures}")
                    self._can_use_nvdec = False

            except Exception as e:
                logger.warning(f"[GstRTSPReader] Worker exception: {e}")
                record_gst_diagnostic(f"Worker exception: {e}")
                if self._can_use_nvdec:
                    self.consecutive_nvdec_failures += 1
                    self.last_nvdec_failure_time = time.time()
                    self._can_use_nvdec = False
            finally:
                self._cleanup_process()
                self.reconnect_count += 1

            if self.running:
                time.sleep(self.reconnect_delay)

    def _read_exact(self, stream, n_bytes: int) -> Optional[bytes]:
        """Read exactly n_bytes from pipe stream."""
        chunks = []
        bytes_left = n_bytes
        try:
            while bytes_left > 0 and self.running:
                chunk = stream.read(min(bytes_left, 65536))
                if not chunk:
                    return None
                chunks.append(chunk)
                bytes_left -= len(chunk)
            return b"".join(chunks)
        except Exception:
            return None

    def _cleanup_process(self):
        """Terminate and clean up child process cleanly without zombies."""
        self._connected = False
        if self.proc:
            try:
                self.proc.terminate()
                self.proc.wait(timeout=0.6)
            except Exception:
                try:
                    self.proc.kill()
                    self.proc.wait(timeout=0.3)
                except Exception:
                    pass
            self.proc = None

    def isOpened(self) -> bool:
        """OpenCV-compatible isOpened check."""
        if not self.running:
            return False
        t0 = time.time()
        while self.running and self.latest_frame is None and time.time() - t0 < 1.5:
            time.sleep(0.04)
        return self.running and self.latest_frame is not None

    def read(self) -> Tuple[bool, Optional[np.ndarray]]:
        """OpenCV-compatible frame read."""
        t0 = time.time()
        while self.running and self.latest_frame is None and time.time() - t0 < 2.0:
            time.sleep(0.03)
        frame, age, _ = self.get_frame()
        if frame is not None and age < 2.5:
            return True, frame
        return False, None

    def get_frame(self) -> Tuple[Optional[np.ndarray], float, int]:
        """Thread-safe frame access returning (frame, age_in_seconds, frame_id)."""
        with self.lock:
            if self.latest_frame is None:
                return None, 999.0, self.frame_id
            return self.latest_frame.copy(), time.time() - self.last_frame_time, self.frame_id

    def get_telemetry(self) -> Dict[str, Any]:
        """Return structured reader diagnostics and telemetry."""
        with self.lock:
            age = (time.time() - self.last_frame_time) if self.last_frame_time > 0 else 999.0
            return {
                "connected": self._connected and age < 2.5,
                "decode_mode": self.decode_mode,
                "frame_id": self.frame_id,
                "frame_age_s": round(age, 2),
                "reconnect_count": self.reconnect_count,
                "nvdec_available": check_gstreamer_capabilities().get("nvh265dec", False),
                "target_url": mask_rtsp_url(self.rtsp_url),
            }

    def release(self):
        """OpenCV-compatible release."""
        self.stop()

    def stop(self):
        """Clean shutdown of capture thread and pipeline."""
        self.running = False
        self._cleanup_process()
        if hasattr(self, "thread") and self.thread.is_alive():
            try:
                self.thread.join(timeout=0.8)
            except Exception:
                pass
