"""Aavin Vision AI - CCTV / Network Camera (RTSP) Streaming Engine.

Provides high-performance, low-latency video streaming for industrial IP cameras,
specifically the Hi-Focus HIPC-T4515-ADLS-I2 network camera connected via Ethernet,
which requires SHA-256 Digest Authentication and H.265 / HEVC decoding.
"""

from __future__ import annotations

import logging
import os
import re
import socket
import subprocess
import threading
import time
from typing import Optional, Tuple
import urllib.parse

import numpy as np

logger = logging.getLogger("cctv_stream")

# Default credentials and endpoint for the Hi-Focus HIPC-T4515-ADLS-I2
DEFAULT_CCTV_RTSP = os.environ.get(
    "AAVIN_CCTV_RTSP",
    "rtsp://admin:Aavinaalumai_12@192.168.1.2:554/live/ch0"
)

DEFAULT_CCTV_HOST = "192.168.1.2"
DEFAULT_CCTV_PORT = 554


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
        """Worker thread executing gst-launch-1.0 with hardware acceleration and reading raw BGR frames."""
        can_use_nvdec = self._has_nvdec()

        while self.running:
            if can_use_nvdec:
                # 1. Pure GPU hardware decoding via NVIDIA NVDEC (zero CPU decoding load)
                cmd = [
                    "gst-launch-1.0", "-q",
                    "rtspsrc", f"location={self.rtsp_url}", "protocols=tcp", "latency=50", "drop-on-latency=true",
                    "!", "rtph265depay",
                    "!", "h265parse",
                    "!", "nvh265dec",
                    "!", "videoscale",
                    "!", "videoconvert",
                    "!", f"video/x-raw,format=BGR,width={self.width},height={self.height}",
                    "!", "fdsink", "fd=1", "sync=false"
                ]
            else:
                # 2. CPU fallback via libav / FFmpeg
                cmd = [
                    "gst-launch-1.0", "-q",
                    "rtspsrc", f"location={self.rtsp_url}", "protocols=tcp", "latency=50", "drop-on-latency=true",
                    "!", "rtph265depay",
                    "!", "avdec_h265",
                    "!", "videoscale",
                    "!", "videoconvert",
                    "!", f"video/x-raw,format=BGR,width={self.width},height={self.height}",
                    "!", "fdsink", "fd=1", "sync=false"
                ]

            try:
                self.proc = subprocess.Popen(
                    cmd,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.DEVNULL,
                    bufsize=self.frame_bytes * 2
                )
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

                # If NVDEC failed to produce any frames, switch to CPU decoder for next retry
                if can_use_nvdec and frame_count_session == 0:
                    logger.warning("[GstRTSPReader] NVDEC pipeline produced 0 frames; falling back to CPU decoder")
                    can_use_nvdec = False

            except Exception as e:
                logger.warning(f"[GstRTSPReader] Worker exception: {e}")
                if can_use_nvdec:
                    can_use_nvdec = False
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
