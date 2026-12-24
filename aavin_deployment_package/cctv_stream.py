"""Aavin Vision AI - CCTV / Network Camera (RTSP) Streaming Engine.

Provides high-performance, low-latency video streaming for industrial IP cameras,
specifically the Hi-Focus HIPC-T4515-ADLS-I2 network camera connected via Ethernet,
which requires SHA-256 Digest Authentication and H.265 / HEVC decoding.
"""

from __future__ import annotations

import logging
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import threading
import time
from typing import Optional, Tuple
import urllib.parse

import numpy as np

logger = logging.getLogger("cctv_stream")

# Configured credentials and endpoint for the Hi-Focus HIPC-T4515-ADLS-I2
DEFAULT_CCTV_HOST = os.environ.get("AAVIN_CCTV_HOST", "192.168.1.2")
DEFAULT_CCTV_PORT = int(os.environ.get("AAVIN_CCTV_PORT", "554"))
DEFAULT_CCTV_USER = os.environ.get("AAVIN_CCTV_USER", "admin")
DEFAULT_CCTV_PASS = os.environ.get("AAVIN_CCTV_PASS", "")
DEFAULT_CCTV_PATH = os.environ.get("AAVIN_CCTV_PATH", "live/ch0")
DEFAULT_CCTV_RTSP = os.environ.get(
    "AAVIN_CCTV_RTSP",
    (
        f"rtsp://{DEFAULT_CCTV_USER}:{DEFAULT_CCTV_PASS}@{DEFAULT_CCTV_HOST}:{DEFAULT_CCTV_PORT}/{DEFAULT_CCTV_PATH}"
        if DEFAULT_CCTV_PASS
        else f"rtsp://{DEFAULT_CCTV_HOST}:{DEFAULT_CCTV_PORT}/{DEFAULT_CCTV_PATH}"
    ),
)


def mask_rtsp_url(url: str) -> str:
    """Mask password from RTSP URL for safe telemetry display and logging."""
    if url and url.lower().startswith(("rtsp://", "rtsps://")):
        url = re.split(r"[?#]", url, maxsplit=1)[0]
    if not url or "://" not in url or "@" not in url.split("://", 1)[1]:
        return url
    scheme, rest = url.split("://", 1)
    userinfo, host_part = rest.rsplit("@", 1)
    if ":" in userinfo:
        user, _ = userinfo.split(":", 1)
        return f"{scheme}://{user}:****@{host_part}"
    return f"{scheme}://****@{host_part}"


def parse_rtsp_host_port(url: str) -> Tuple[str, int]:
    """Parse hostname/IP and port from an RTSP URL."""
    try:
        parsed = urllib.parse.urlparse(url)
        host = parsed.hostname or DEFAULT_CCTV_HOST
        port = parsed.port or DEFAULT_CCTV_PORT
        return host, port
    except Exception:
        # Fallback regex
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

        self.thread = threading.Thread(target=self._worker, daemon=True, name="GstRTSPReader")
        self.thread.start()

        # Wait briefly for initial connection
        t0 = time.time()
        while time.time() - t0 < 1.2:
            if self.latest_frame is not None:
                break
            time.sleep(0.04)

    @staticmethod
    def _has_nvdec() -> bool:
        """Check if NVIDIA NVDEC hardware decoder is available in GStreamer."""
        try:
            res = subprocess.run(["gst-inspect-1.0", "nvh265dec"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            return res.returncode == 0
        except Exception:
            return False

    def _worker(self):
        """Worker thread launching the isolated GStreamer worker with RTSP URI over stdin."""
        while self.running:
            if not self._has_nvdec():
                logger.warning("[GstRTSPReader] NVDEC (nvh265dec) plugin is unavailable")
                time.sleep(self.reconnect_delay)
                continue

            # Pure GPU hardware decoding via NVIDIA NVDEC (URI passed via private stdin pipe)
            cmd = [
                "rtspsrc", "name=camera", "protocols=tcp", "latency=50", "drop-on-latency=true",
                "!", "rtph265depay",
                "!", "h265parse",
                "!", "nvh265dec",
                "!", "videoscale",
                "!", "videoconvert",
                "!", f"video/x-raw,format=BGR,width={self.width},height={self.height}",
                "!", "fdsink", "fd=1", "sync=false"
            ]

            try:
                py_exe = "/usr/bin/python3" if Path("/usr/bin/python3").exists() else sys.executable
                self.proc = subprocess.Popen(
                    [py_exe, "-I", str(Path(__file__).with_name("gst_worker.py")), " ".join(cmd)],
                    stdin=subprocess.PIPE,
                    env={**{k: v for k, v in os.environ.items() if not k.startswith("AAVIN_")}, "GST_DEBUG": "0"},
                    stdout=subprocess.PIPE,
                    stderr=subprocess.DEVNULL,
                    bufsize=self.frame_bytes * 2
                )
                with self.proc.stdin as control:
                    control.write(self.rtsp_url.encode("utf-8"))
                self._connected = True

                frame_count_session = 0
                while self.running and self.proc.poll() is None:
                    # Read full raw frame bytes
                    raw_data = self._read_exact(self.proc.stdout, self.frame_bytes)
                    if not raw_data or len(raw_data) != self.frame_bytes:
                        break

                    frame = np.frombuffer(raw_data, dtype=np.uint8).reshape((self.height, self.width, 3))
                    with self.lock:
                        self.latest_frame = frame
                        self.last_frame_time = time.time()
                        self.frame_id += 1
                    frame_count_session += 1

                if frame_count_session == 0:
                    logger.warning("[GstRTSPReader] NVDEC pipeline produced 0 frames")

            except Exception as e:
                logger.warning(f"[GstRTSPReader] Worker exception: {e}")
            finally:
                self._cleanup_process()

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
        """Terminate and clean up child process."""
        self._connected = False
        if self.proc:
            try:
                self.proc.terminate()
                self.proc.wait(timeout=0.6)
            except Exception:
                try:
                    self.proc.kill()
                except Exception:
                    pass
            self.proc = None

    def isOpened(self) -> bool:
        """OpenCV-compatible isOpened check."""
        if not self.running:
            return False
        # If waiting on initial frames, wait up to 1.5s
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
