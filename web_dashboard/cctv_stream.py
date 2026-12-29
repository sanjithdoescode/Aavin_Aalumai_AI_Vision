"""Aavin Vision AI - CCTV / Network Camera (RTSP) Streaming Engine.

Provides high-performance, low-latency video streaming for industrial IP cameras,
specifically the Hi-Focus HIPC-T4515-ADLS-I2 network camera connected via Ethernet,
which requires SHA-256 Digest Authentication and H.265 / HEVC decoding.
Hardware acceleration via NVIDIA NVDEC (nvh265dec).
"""

from __future__ import annotations

import collections
import logging
import os
from pathlib import Path
import re
import socket
import subprocess
import threading
import time
from typing import Any, Dict, List, Optional, Tuple
import urllib.parse

import numpy as np

if __package__:
    from .performance import CudaNv12ToBgrConverter, LatestFrame, read_bgr_frame
else:
    from performance import CudaNv12ToBgrConverter, LatestFrame, read_bgr_frame

logger = logging.getLogger("cctv_stream")

# Configurable credentials and endpoint for the Hi-Focus HIPC-T4515-ADLS-I2
# Priority: AAVIN_CCTV_RTSP -> Construct from AAVIN_CCTV_USER / PASS / HOST / PORT / PATH
DEFAULT_CCTV_USER = os.environ.get("AAVIN_CCTV_USER", "admin")
DEFAULT_CCTV_PASS = os.environ.get("AAVIN_CCTV_PASS", "")
DEFAULT_CCTV_HOST = os.environ.get("AAVIN_CCTV_HOST", "192.168.1.2")
DEFAULT_CCTV_PORT = int(os.environ.get("AAVIN_CCTV_PORT", "554"))
DEFAULT_CCTV_PATH = os.environ.get("AAVIN_CCTV_PATH", "live/ch0")


def build_default_cctv_rtsp() -> str:
    explicit = os.environ.get("AAVIN_CCTV_RTSP", "").strip()
    if explicit:
        return explicit
    user = os.environ.get("AAVIN_CCTV_USER", DEFAULT_CCTV_USER)
    passwd = os.environ.get("AAVIN_CCTV_PASS", DEFAULT_CCTV_PASS)
    host = os.environ.get("AAVIN_CCTV_HOST", DEFAULT_CCTV_HOST)
    port = int(os.environ.get("AAVIN_CCTV_PORT", str(DEFAULT_CCTV_PORT)))
    path = os.environ.get("AAVIN_CCTV_PATH", DEFAULT_CCTV_PATH)
    if passwd:
        return f"rtsp://{user}:{passwd}@{host}:{port}/{path}"
    return f"rtsp://{host}:{port}/{path}"


def has_cctv_credentials(url: str = "") -> bool:
    if os.environ.get("AAVIN_CCTV_RTSP", "").strip() or os.environ.get("AAVIN_CCTV_PASS", "").strip():
        return True
    if url:
        parsed = urllib.parse.urlparse(url)
        if parsed.username or parsed.password:
            return True
    return False


DEFAULT_CCTV_RTSP = build_default_cctv_rtsp()

# Global GStreamer capability cache and stderr ring buffer
_GST_CAPABILITIES: Optional[Dict[str, bool]] = None
_GST_DIAGNOSTICS_BUFFER: collections.deque = collections.deque(maxlen=100)
_GST_DIAGNOSTICS_LOCK = threading.Lock()


def record_gst_diagnostic(line: str) -> None:
    """Record a timestamped GStreamer stderr/diagnostic line."""
    clean_line = line.strip()
    if "rtsp://" in clean_line.lower() or "rtsps://" in clean_line.lower():
        clean_line = "[RTSP source details redacted]"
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
        "gst_available": False,
        "hevc_cuvid": False,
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

    if caps["gst_available"] and os.environ.get("AAVIN_DISABLE_CUVID_PIPE", "0") != "1":
        try:
            import av
            import torch
            if torch.cuda.is_available():
                av.codec.Codec("hevc_cuvid", "r")
                caps["hevc_cuvid"] = True
        except Exception:
            caps["hevc_cuvid"] = False

    _GST_CAPABILITIES = caps
    record_gst_diagnostic(f"Hardware capability probe: NVDEC={caps['nvh265dec']}, CUVID={caps['hevc_cuvid']}")
    return dict(_GST_CAPABILITIES)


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
    - NVIDIA NVDEC hardware decode (nvh265dec)
    - Bounded stderr capture into diagnostic ring buffer
    - Active frame-age watchdog
    - Clean process lifecycle management with no zombie subprocesses
    """

    def __init__(
        self,
        rtsp_url: Optional[str] = None,
        width: Optional[int] = None,
        height: Optional[int] = None,
        reconnect_delay: float = 1.5,
    ):
        self.rtsp_url = rtsp_url or DEFAULT_CCTV_RTSP
        self.width = max(320, int(width if width is not None else os.environ.get("AAVIN_CCTV_WIDTH", "1280")))
        self.height = max(240, int(height if height is not None else os.environ.get("AAVIN_CCTV_HEIGHT", "720")))
        self.frame_bytes = self.width * self.height * 3
        self.reconnect_delay = reconnect_delay

        self.lock = threading.RLock()
        self.frames = LatestFrame()
        self.running = True
        self.latest_frame: Optional[np.ndarray] = None
        self.last_frame_time = 0.0
        self.frame_id = 0
        self.proc: Optional[subprocess.Popen] = None
        self._connected = False
        self.decode_mode = "PROBING"
        self.reconnect_count = 0

        # Run capability check
        check_gstreamer_capabilities()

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

    def _publish_frame(self, frame: np.ndarray, captured_at: float) -> None:
        with self.lock:
            self.latest_frame = frame
            self.last_frame_time = time.monotonic()
            self.frame_id += 1
        self.frames.publish(frame, captured_at)

    def _run_cuvid_session(self, proc: subprocess.Popen) -> int:
        """Decode H.265 Annex-B byte stream via NVDEC hevc_cuvid + CUDA NV12->BGR."""
        import av
        import torch

        codec = av.CodecContext.create("hevc_cuvid", "r")
        codec.options = {"resize": f"{self.width}x{self.height}"}
        codec.open()
        converter = CudaNv12ToBgrConverter(torch, self.width, self.height)
        frame_count_session = 0
        decode_errors = 0

        try:
            while self.running and proc.poll() is None:
                chunk = proc.stdout.read1(65536) if hasattr(proc.stdout, "read1") else proc.stdout.read(65536)
                if not chunk:
                    break
                latest_decoded = None
                try:
                    packets = codec.parse(chunk)
                except Exception:
                    decode_errors += 1
                    if decode_errors > 30:
                        break
                    continue
                for pkt in packets:
                    try:
                        decoded = codec.decode(pkt)
                        decode_errors = 0
                    except Exception:
                        decode_errors += 1
                        if decode_errors > 30:
                            return frame_count_session
                        continue
                    for av_frame in decoded:
                        latest_decoded = av_frame
                if latest_decoded is None:
                    continue
                if latest_decoded.width != self.width or latest_decoded.height != self.height:
                    raise RuntimeError(
                        f"Unexpected CUVID frame size {latest_decoded.width}x{latest_decoded.height} "
                        f"(expected {self.width}x{self.height})"
                    )
                y_plane = np.frombuffer(latest_decoded.planes[0], dtype=np.uint8).reshape(
                    self.height, latest_decoded.planes[0].line_size
                )[:, :self.width]
                uv_plane = np.frombuffer(latest_decoded.planes[1], dtype=np.uint8).reshape(
                    self.height // 2, latest_decoded.planes[1].line_size // 2, 2
                )[:, :self.width // 2, :]
                bgr = converter.convert(
                    y_plane,
                    uv_plane,
                    full_range=(getattr(latest_decoded, "color_range", 1) == 2),
                )
                self._publish_frame(bgr, time.perf_counter())
                frame_count_session += 1
        finally:
            try:
                codec.close()
            except Exception:
                pass
        return frame_count_session

    def _worker(self):
        """Launch a GStreamer worker with a private pipe for the camera URI."""
        cuvid_failed_once = False
        while self.running:
            caps = check_gstreamer_capabilities()
            use_cuvid = bool(caps.get("hevc_cuvid", False)) and not cuvid_failed_once
            if not use_cuvid and not caps.get("nvh265dec", False):
                self.decode_mode = "UNAVAILABLE"
                record_gst_diagnostic("NVDEC (nvh265dec/hevc_cuvid) plugin is unavailable; cannot start RTSP pipeline")
                logger.warning("[GstRTSPReader] NVDEC plugin is unavailable")
                time.sleep(self.reconnect_delay)
                continue

            self.decode_mode = "NVDEC"

            if use_cuvid:
                decoder_desc = "gst-h265+hevc_cuvid"
                cmd = [
                    "rtspsrc", "name=camera", "protocols=tcp", "latency=50", "drop-on-latency=true",
                    "tcp-timeout=5000000", "retry=10",
                    "!", "rtph265depay",
                    "!", "h265parse", "config-interval=-1",
                    "!", "video/x-h265,stream-format=byte-stream,alignment=au",
                    "!", "fdsink", "fd=1", "sync=false",
                ]
                bufsize = 65536
            else:
                decoder_desc = "nvh265dec"
                cmd = [
                    "rtspsrc", "name=camera", "protocols=tcp", "latency=50", "drop-on-latency=true",
                    "tcp-timeout=5000000", "retry=10",
                    "!", "rtph265depay",
                    "!", "h265parse",
                    "!", "nvh265dec",
                    "!", "videoscale", "n-threads=4",
                    "!", "videoconvert", "n-threads=4",
                    "!", f"video/x-raw,format=BGR,width={self.width},height={self.height}",
                    "!", "queue", "max-size-buffers=2", "leaky=downstream",
                    "!", "fdsink", "fd=1", "sync=false",
                ]
                bufsize = self.frame_bytes * 2

            record_gst_diagnostic(f"Launching pipeline: decoder={decoder_desc}, target={mask_rtsp_url(self.rtsp_url)}")

            try:
                self.proc = subprocess.Popen(
                    ["/usr/bin/python3", "-I", str(Path(__file__).with_name("gst_worker.py")), " ".join(cmd)],
                    stdin=subprocess.PIPE,
                    env={**{k: v for k, v in os.environ.items()
                            if not k.startswith("AAVIN_")}, "GST_DEBUG": "0"},
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    bufsize=bufsize,
                )
                with self.proc.stdin as control:
                    control.write(self.rtsp_url.encode("utf-8"))
                self._connected = True

                # Start stderr reader
                err_th = threading.Thread(target=self._stderr_reader, args=(self.proc,), daemon=True)
                err_th.start()

                # Active Frame Watchdog: forces reconnect if frame stream stalls > 4 seconds
                connected_at = time.monotonic()

                def _watchdog(proc_target, initial_connected_at=connected_at):
                    while self.running and proc_target.poll() is None:
                        time.sleep(1.0)
                        with self.lock:
                            last_t = self.last_frame_time
                        if (time.monotonic() - max(last_t, initial_connected_at)) > 4.0:
                            record_gst_diagnostic("RTSP frame age stall (>4s) - watchdog initiating reconnect")
                            try:
                                proc_target.terminate()
                            except Exception:
                                pass
                            break

                wd_th = threading.Thread(target=_watchdog, args=(self.proc,), daemon=True)
                wd_th.start()

                frame_count_session = 0
                if use_cuvid:
                    frame_count_session = self._run_cuvid_session(self.proc)
                    if frame_count_session == 0 and self.running and caps.get("nvh265dec", False):
                        cuvid_failed_once = True
                        record_gst_diagnostic("CUVID decode produced 0 frames; falling back to nvh265dec pipeline")
                else:
                    while self.running and self.proc.poll() is None:
                        frame = read_bgr_frame(self.proc.stdout, self.width, self.height)
                        if frame is None:
                            break
                        self._publish_frame(frame, time.perf_counter())
                        frame_count_session += 1

                if frame_count_session == 0:
                    logger.warning(f"[GstRTSPReader] {decoder_desc} pipeline produced 0 frames")
                    record_gst_diagnostic(f"{decoder_desc} pipeline produced 0 frames")

            except Exception as e:
                logger.warning(f"[GstRTSPReader] Worker exception: {e}")
                record_gst_diagnostic(f"Worker exception: {e}")
                if use_cuvid and caps.get("nvh265dec", False):
                    cuvid_failed_once = True
            finally:
                self._cleanup_process()
                with self.lock:
                    self.latest_frame = None
                    self.last_frame_time = 0.0
                self.frames.reconnect()
                self.reconnect_count += 1

            if self.running:
                time.sleep(self.reconnect_delay)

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
            return self.latest_frame.copy(), time.monotonic() - self.last_frame_time, self.frame_id

    def wait_for_frame(self, after):
        return self.frames.wait(after)

    def get_telemetry(self) -> Dict[str, Any]:
        """Return structured reader diagnostics and telemetry."""
        with self.lock:
            age = (time.monotonic() - self.last_frame_time) if self.last_frame_time > 0 else 999.0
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
        self.frames.close()
        self._cleanup_process()
        if hasattr(self, "thread") and self.thread.is_alive():
            try:
                self.thread.join(timeout=0.8)
            except Exception:
                pass
