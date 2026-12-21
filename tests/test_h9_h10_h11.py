"""Tests for H9 (standalone inspector container counting), H10 (cutover health verification), and H11 (recorder lock/limits)."""

from __future__ import annotations

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import threading

import numpy as np

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "scripts"))


def test_h9_standalone_inspector_excludes_containers_and_handles_empty_and_multi_crate():
    import aavin_inspector as ins

    assert "Blue_Crater" not in ins.CRATE_RULES
    assert "Orange_Crater" not in ins.CRATE_RULES

    frame = np.zeros((720, 1280, 3), dtype=np.uint8)

    # 1. Empty Blue_Crater -> UNDERFILLED (0/24), never 1/1 PASSED
    _, counts, verdict = ins.annotate_frame(
        frame.copy(),
        np.array([[300.0, 150.0, 800.0, 560.0]], dtype=np.float32),
        np.array([0.95], dtype=np.float32),
        np.array([0], dtype=int),
    )
    assert counts == {}
    assert verdict == "UNDERFILLED (0/24)", verdict

    # 2. 1 Blue_Crater + 23 Purple_Packet -> UNDERFILLED (23/24), never 24/24
    boxes = [[300.0, 150.0, 850.0, 580.0]] + [
        [340.0 + (i % 6) * 75.0, 180.0 + (i // 6) * 85.0, 390.0 + (i % 6) * 75.0, 240.0 + (i // 6) * 85.0]
        for i in range(23)
    ]
    _, counts23, verdict23 = ins.annotate_frame(
        frame.copy(),
        np.array(boxes, dtype=np.float32),
        np.full((24,), 0.9, dtype=np.float32),
        np.array([0] + [2] * 23, dtype=int),
    )
    assert counts23 == {"Purple_Packet": 23}
    assert verdict23 == "UNDERFILLED (23/24)", verdict23

    # 3. 1 Blue_Crater + 24 Purple_Packet -> PASSED (24/24), never 25/24
    boxes24 = boxes + [[750.0, 500.0, 810.0, 550.0]]
    _, counts24, verdict24 = ins.annotate_frame(
        frame.copy(),
        np.array(boxes24, dtype=np.float32),
        np.full((25,), 0.9, dtype=np.float32),
        np.array([0] + [2] * 24, dtype=int),
    )
    assert counts24 == {"Purple_Packet": 24}
    assert verdict24 == "PASSED (24/24)", verdict24

    # 4. NaN bbox does not raise ValueError during annotation
    nan_frame, counts_nan, _ = ins.annotate_frame(
        frame.copy(),
        np.array([[float("nan"), 10.0, 50.0, 50.0]], dtype=np.float32),
        np.array([0.8], dtype=np.float32),
        np.array([2], dtype=int),
    )
    assert counts_nan == {}
    assert nan_frame.shape == (720, 1280, 3)


def test_h10_cutover_verify_detects_backend_mismatch_and_confirms_rust():
    state = {"app_version": "2.0.0-phase1", "frame": 10}

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            state["frame"] += 1
            body = json.dumps({
                "status": "ok",
                "app_version": state["app_version"],
                "inference_provider": "TensorRtFp16",
                "inference_ready": True,
                "pipeline_status": "LIVE",
                "source_frame_id": state["frame"],
                "processed_fps": 25.0,
            }).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_args):
            pass

    srv = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = srv.server_address[1]
    th = threading.Thread(target=srv.serve_forever, daemon=True)
    th.start()
    try:
        env = {
            **os.environ,
            "AAVIN_HEALTH_URL": f"http://127.0.0.1:{port}/healthz",
            "AAVIN_VERIFY_ATTEMPTS": "1",
            "AAVIN_VERIFY_INTERVAL_SEC": "0.1",
        }
        # Expecting rust when Python backend responds -> MUST fail non-zero
        bad = subprocess.run(
            ["bash", str(PROJECT_ROOT / "scripts/backup_and_cutover.sh"), "--verify", "rust"],
            capture_output=True,
            text=True,
            env=env,
        )
        assert bad.returncode != 0, bad.stdout + bad.stderr

        # Switch mock to Rust response -> MUST succeed
        state["app_version"] = "2.1.0-rs"
        good = subprocess.run(
            ["bash", str(PROJECT_ROOT / "scripts/backup_and_cutover.sh"), "--verify", "rust"],
            capture_output=True,
            text=True,
            env=env,
        )
        assert good.returncode == 0, good.stdout + good.stderr
        assert "Verified rust backend" in good.stdout
    finally:
        srv.shutdown()
        srv.server_close()


def test_h11_record_cctv_refuses_missing_credentials_without_hardcoded_default(tmp_path):
    env = {
        k: v
        for k, v in os.environ.items()
        if k not in ("AAVIN_CCTV_RTSP", "AAVIN_CCTV_PASS")
    }
    env["AAVIN_ENV_FILE"] = "/dev/null"
    env["AAVIN_RECORD_DIR"] = str(tmp_path / "rec")
    proc = subprocess.run(
        ["bash", str(PROJECT_ROOT / "scripts/record_cctv.sh")],
        capture_output=True,
        text=True,
        env=env,
    )
    assert proc.returncode != 0
    assert "credentials" in proc.stderr.lower()
