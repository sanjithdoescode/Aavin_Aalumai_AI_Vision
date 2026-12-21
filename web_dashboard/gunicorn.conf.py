"""Aavin Vision AI - Production Gunicorn WSGI Configuration.

Optimized for:
- Long-lived persistent HTTP streams: MJPEG (/video_feed) and SSE (/api/v1/stream)
- Hardware acceleration: NVIDIA RTX 3050 8GB GPU (single CUDA context)
- Camera hardware single-owner: Hi-Focus CCTV RTSP (192.168.1.2) / V4L2 USB
- Multithreaded concurrent requests: AMD Ryzen 5 5500 (6 Cores / 12 Threads)
"""

from __future__ import annotations

import multiprocessing
import os
import sys

# Server Socket Binding
# Defaults to Unix domain socket under /run/aavin-vision/gunicorn.sock when running behind Nginx,
# or fallback to localhost TCP binding (127.0.0.1:5000) when launched standalone.
socket_dir = "/run/aavin-vision"
if os.environ.get("AAVIN_SOCKET_PATH"):
    sock = os.environ["AAVIN_SOCKET_PATH"]
    bind = sock if sock.startswith("unix:") else f"unix:{sock}"
    umask = 0o007
elif os.environ.get("AAVIN_USE_SOCKET") == "1" or (os.path.isdir(socket_dir) and "AAVIN_PORT" not in os.environ and "AAVIN_BIND" not in os.environ):
    bind = f"unix:{socket_dir}/gunicorn.sock"
    umask = 0o007
else:
    bind = os.environ.get("AAVIN_BIND", f"{os.environ.get('AAVIN_HOST', '127.0.0.1')}:{os.environ.get('AAVIN_PORT', '5000')}")
backlog = 2048

# Worker Model & Concurrency
# CRITICAL: workers must remain 1.
# 1. Single CUDA Context: Prevents duplicate GPU memory allocation and CUDA fork crashes.
# 2. Camera Ownership: Prevents conflicting RTSP / USB /dev/video* hardware access.
# 3. State Consistency: Keeps AppState and in-memory SSE broker synchronized.
worker_class = "gthread"
workers = 1

# Native OS Thread Pool
# Accommodates concurrent MJPEG viewers, SSE subscribers, and fast REST API calls
cpu_cores = os.cpu_count() or 6
threads = int(os.environ.get("AAVIN_THREADS", max(12, cpu_cores * 2)))

# Timeouts & Keepalive
# CRITICAL: timeout = 0 disables Gunicorn's silent worker termination.
# Required because MJPEG (/video_feed) and SSE (/api/v1/stream) connections stay open indefinitely.
timeout = 0
keepalive = 5
graceful_timeout = 10

# Traffic Management
# Disable max_requests recycling to ensure uninterrupted continuous conveyor inspection
max_requests = 0
max_requests_jitter = 0

# Process Management
proc_name = "aavin_vision_ai"
daemon = False
preload_app = False  # Keep False so child worker initializes CUDA cleanly

# Logging
accesslog = "-"
errorlog = "-"
loglevel = os.environ.get("AAVIN_LOG_LEVEL", "info").lower()
access_log_format = '%(h)s %(l)s %(u)s %(t)s "%(r)s" %(s)s %(b)s "%(f)s" %(L)ss'


def on_starting(server):
    """Server lifecycle hook: master process started."""
    server.log.info("=" * 70)
    server.log.info("  AAVIN DAIRY VISION AI - INDUSTRIAL PRODUCTION WSGI SERVER")
    server.log.info(f"  Listening on: http://{bind}")
    server.log.info(f"  Engine: Gunicorn (gthread: {threads} worker threads)")
    server.log.info("=" * 70)


def worker_exit(server, worker):
    """Gracefully terminate background vision readers and CUDA threads when worker exits."""
    try:
        from app import camera_stream
        if hasattr(camera_stream, "stop"):
            server.log.info("Terminating VideoCameraStream capture loops and hardware handles...")
            camera_stream.stop()
    except Exception as e:
        server.log.warning(f"Error during worker shutdown cleanup: {e}")
