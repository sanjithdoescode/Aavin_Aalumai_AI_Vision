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
    assert (PROJECT_ROOT / "Aavin_Vision_Portable/scripts/aavin_inspector.py").read_text() == Path(ins.__file__).read_text()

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
            state["frame"] += state.get("advance", 1)
            body = json.dumps({
                "status": "ok",
                "app_version": state["app_version"],
                "inference_provider": "TensorRtFp16",
                "inference_ready": True,
                "pipeline_status": state.get("source", "LIVE"),
                "source_kind": "cctv",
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
        for patch in [{"source": "SIM"}, {"source": "LIVE", "advance": 0}]:
            state.update(patch)
            assert subprocess.run(good.args, capture_output=True, env=env).returncode != 0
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


def test_live_recorder_prunes_only_closed_segments_and_preserves_reserve(tmp_path):
    from recorder import enforce_limits

    old = tmp_path / "part001_00001.mkv"
    live = tmp_path / "part001_00002.mkv"
    old.write_bytes(b"a" * 500)
    live.write_bytes(b"b" * 500)
    unrelated = tmp_path / "notes.txt"
    unrelated.write_text("keep")
    assert enforce_limits(tmp_path, 750, 0, live)
    assert live.exists() and unrelated.exists() and not old.exists()
    assert not enforce_limits(tmp_path, 100, 0, live)
    assert not enforce_limits(tmp_path, 1000, 10**20, live)
    assert live.exists()


def test_deployment_inspector_counts_200ml_without_container(tmp_path):
    from types import SimpleNamespace
    from PIL import Image
    from deploy_aavin_inspector import PacketInspector

    image = tmp_path / "test.png"
    Image.new("RGB", (200, 100)).save(image)
    dets = SimpleNamespace(xyxy=np.array([[0, 0, 200, 100], [25, 25, 60, 60]]),
                           class_id=np.array([0, 3]), confidence=np.array([.98, .95]), data={})
    inspector = PacketInspector.__new__(PacketInspector)
    inspector.is_onnx = False
    inspector.confidence = .4
    inspector.model = SimpleNamespace(predict=lambda *args, **kwargs: dets)
    inspector.box_annotator = inspector.label_annotator = SimpleNamespace(annotate=lambda img, **kw: img)
    result = inspector.inspect_image(image)
    assert result["sku_counts"] == {"Purple_Packet_200": 1}
    assert result["raw_optical_packets"] == 1
    assert result["total_count"] == result["expected_packets"] == 60
