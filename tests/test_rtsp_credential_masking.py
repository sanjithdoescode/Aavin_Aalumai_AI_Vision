"""Regression tests for RTSP URL masking and stdin GStreamer worker isolation."""

from __future__ import annotations

import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest import mock

PROJECT_ROOT = Path(__file__).resolve().parent.parent

HELPER_MODULES = (
    "scripts/cctv_stream.py",
)


def _load_module(rel_path: str, name: str):
    mod_path = PROJECT_ROOT / rel_path
    spec = importlib.util.spec_from_file_location(name, mod_path)
    mod = importlib.util.module_from_spec(spec)
    assert spec and spec.loader
    spec.loader.exec_module(mod)
    return mod


class TestRTSPCredentialMaskingAndStdinWorker(unittest.TestCase):
    def test_mask_rtsp_url_across_all_helper_modules(self):
        marker = "aavin_inert_rtsp_marker_9f3c"
        for idx, rel_mod in enumerate(HELPER_MODULES):
            mod = _load_module(rel_mod, f"cctv_mask_{idx}")
            self.assertTrue(hasattr(mod, "mask_rtsp_url"), f"{rel_mod} missing mask_rtsp_url")

            masked = mod.mask_rtsp_url(f"rtsp://testuser:{marker}@127.0.0.1:554/live/ch0?token=secret#frag")
            self.assertNotIn(marker, masked)
            self.assertNotIn("token=secret", masked)
            self.assertEqual(masked, "rtsp://testuser:****@127.0.0.1:554/live/ch0")

            masked_rtsps = mod.mask_rtsp_url(f"rtsps://testuser:{marker}@127.0.0.1:322/live")
            self.assertNotIn(marker, masked_rtsps)
            self.assertEqual(masked_rtsps, "rtsps://testuser:****@127.0.0.1:322/live")

            masked_bare = mod.mask_rtsp_url("rtsp://secretuser@127.0.0.1:554/live")
            self.assertEqual(masked_bare, "rtsp://****@127.0.0.1:554/live")

            unmodified = mod.mask_rtsp_url("rtsp://127.0.0.1:554/live/ch0")
            self.assertEqual(unmodified, "rtsp://127.0.0.1:554/live/ch0")

    def test_gst_worker_stdin_and_env_isolation_across_all_helper_modules(self):
        marker = "aavin_inert_rtsp_marker_9f3c"
        env_marker = "aavin_env_inert_marker_7a2b"

        for idx, rel_mod in enumerate(HELPER_MODULES):
            mod_path = PROJECT_ROOT / rel_mod
            worker_path = mod_path.with_name("gst_worker.py")
            self.assertTrue(worker_path.exists(), f"Missing self-contained {worker_path}")

            mod = _load_module(rel_mod, f"cctv_worker_{idx}")
            captured_cmds = []
            captured_stdin = []
            captured_envs = []

            class _FakePipe:
                def __init__(self, store=None):
                    self._store = store

                def write(self, data):
                    if self._store is not None:
                        self._store.append(data)

                def read(self, _n=-1):
                    return b""

                def close(self):
                    pass

                def __enter__(self):
                    return self

                def __exit__(self, *args):
                    pass

            class _FakeProc:
                def __init__(
                    self,
                    cmd,
                    cmds_out=captured_cmds,
                    envs_out=captured_envs,
                    stdin_out=captured_stdin,
                    **kwargs,
                ):
                    cmds_out.append([str(a) for a in cmd])
                    envs_out.append(kwargs.get("env"))
                    self.stdin = _FakePipe(stdin_out)
                    self.stdout = _FakePipe()
                    self.stderr = _FakePipe()

                def poll(self):
                    return 0

                def terminate(self):
                    pass

                def wait(self, timeout=None):
                    return 0

                def kill(self):
                    pass

            reader = object.__new__(mod.GstRTSPReader)
            reader.rtsp_url = f"rtsp://testuser:{marker}@127.0.0.1:554/live/ch0"
            reader.width = 640
            reader.height = 480
            reader.frame_bytes = 640 * 480 * 3
            reader.reconnect_delay = 0.01
            reader.running = True
            reader._connected = False
            reader.proc = None
            reader.lock = mod.threading.Lock()
            reader.latest_frame = None
            reader.last_frame_time = 0.0
            reader.frame_id = 0
            reader.reconnect_count = 0
            reader.decode_mode = "NVDEC"

            if hasattr(mod, "check_gstreamer_capabilities"):
                mod.check_gstreamer_capabilities = lambda *a, **kw: {"nvh265dec": True}
            reader._has_nvdec = lambda: True

            def _fake_popen(cmd, target_reader=reader, **kwargs):
                target_reader.running = False
                return _FakeProc(cmd, **kwargs)

            with mock.patch.dict(
                os.environ,
                {"AAVIN_CCTV_RTSP": f"rtsp://envuser:{env_marker}@127.0.0.1:554/live"},
            ):
                with mock.patch.object(mod.subprocess, "Popen", side_effect=_fake_popen):
                    reader._worker()

            self.assertTrue(captured_cmds, f"{rel_mod} did not spawn worker")
            joined = " ".join(captured_cmds[0])
            self.assertNotIn("gst-launch-1.0", joined)
            self.assertNotIn("location=", joined)
            self.assertNotIn(marker, joined)
            self.assertNotIn("rtsp://", joined)
            self.assertIn(str(worker_path), captured_cmds[0])
            self.assertTrue(
                any(marker.encode("utf-8") in chunk for chunk in captured_stdin),
                f"{rel_mod} did not pass RTSP URL over stdin",
            )
            child_env = captured_envs[0]
            self.assertIsNotNone(child_env)
            self.assertFalse(
                any(k.startswith("AAVIN_") for k in child_env),
                f"{rel_mod} leaked AAVIN_* env vars to child process",
            )

    def test_scripts_aavin_inspector_open_camera_masks_stdout(self):
        marker = "aavin_inert_rtsp_marker_9f3c"
        env_marker = "aavin_env_inert_marker_7a2b"
        scripts_dir = PROJECT_ROOT / "scripts"

        script = f"""
import io, os, sys, types
from contextlib import redirect_stdout
os.environ["AAVIN_CCTV_RTSP"] = "rtsp://envuser:{env_marker}@127.0.0.1:1/live"
# Stub cv2/onnxruntime/PIL so standalone check works without heavy optional deps
for mod_name in ("cv2", "onnxruntime"):
    sys.modules.setdefault(mod_name, types.ModuleType(mod_name))
pil_mod = types.ModuleType("PIL")
pil_mod.Image = object
sys.modules.setdefault("PIL", pil_mod)
sys.modules.setdefault("numpy", types.ModuleType("numpy"))

sys.path.insert(0, {str(scripts_dir)!r})
import cctv_stream
received_urls = []
class _StubReader:
    def __init__(self, url):
        received_urls.append(url)
cctv_stream.GstRTSPReader = _StubReader

import aavin_inspector
buf = io.StringIO()
with redirect_stdout(buf):
    aavin_inspector.open_camera("rtsp://testuser:{marker}@127.0.0.1:1/live")
    aavin_inspector.open_camera("cctv")
out = buf.getvalue()
assert {marker!r} not in out, f"Leaked custom marker: {{out}}"
assert {env_marker!r} not in out, f"Leaked env marker: {{out}}"
assert "rtsp://" not in out, f"Unexpected raw RTSP URL on stdout: {{out}}"
assert "[CCTV] Connecting to Hi-Focus RTSP stream" in out, f"Missing sanitized CCTV banner: {{out}}"
assert received_urls == [
    "rtsp://testuser:{marker}@127.0.0.1:1/live",
    "rtsp://envuser:{env_marker}@127.0.0.1:1/live",
], f"Unmasked URLs not passed to GstRTSPReader: {{received_urls}}"
print("OK")
"""
        res = subprocess.run(
            [sys.executable, "-I", "-c", script],
            cwd=str(scripts_dir),
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(res.returncode, 0, f"STDOUT:\n{res.stdout}\nSTDERR:\n{res.stderr}")

    def test_scripts_aavin_inspector_run_inspection_masks_open_failure_and_releases(self):
        marker = "aavin_fail_open_secret_44c2"
        scripts_dir = PROJECT_ROOT / "scripts"
        script = f"""
import argparse, io, sys, tempfile, types
from contextlib import redirect_stdout
from pathlib import Path

for mod_name in ("cv2", "onnxruntime"):
    m = types.ModuleType(mod_name)
    if mod_name == "cv2":
        m.VideoCapture = lambda *a, **k: _ClosedCap()
        m.destroyAllWindows = lambda: None
    sys.modules[mod_name] = m
pil_mod = types.ModuleType("PIL")
pil_mod.Image = object
sys.modules["PIL"] = pil_mod
sys.modules["numpy"] = types.ModuleType("numpy")

released = []
class _ClosedCap:
    def isOpened(self):
        return False
    def release(self):
        released.append("released")

sys.path.insert(0, {str(scripts_dir)!r})
import cctv_stream
cctv_stream.GstRTSPReader = lambda url: _ClosedCap()

import aavin_inspector
aavin_inspector.AavinPacketDetector = lambda *a, **k: object()

with tempfile.TemporaryDirectory() as tmp:
    for scheme in ("rtsp", "rtsps", "http", "https"):
        released.clear()
        buf = io.StringIO()
        args = argparse.Namespace(
            model=Path(tmp) / "m.onnx",
            source=f"{{scheme}}://op:{marker}@10.20.30.40:554/ch0?tok={marker}#frag",
            output_dir=Path(tmp) / scheme,
            conf=0.4,
        )
        with redirect_stdout(buf):
            aavin_inspector.run_inspection(args)
        out = buf.getvalue()
        assert {marker!r} not in out, f"Leaked marker in {{scheme}} error: {{out}}"
        assert "op:****@10.20.30.40:554/ch0" in out, f"Missing masked URL in {{scheme}}: {{out}}"
        assert released == ["released"], f"Expected cap.release() on failed {{scheme}} open"

    assert "****@" in aavin_inspector.format_camera_source_for_display(f"HTTPS://user:{marker}@cam/live?a=1")
    cctv_stream.record_gst_diagnostic(f"http://user:{marker}@cam/live?k=v")
    diag = cctv_stream.get_gst_diagnostics()[-1]
    assert {marker!r} not in diag and "user:****@cam/live" in diag, diag
print("OK")
"""
        res = subprocess.run(
            [sys.executable, "-I", "-c", script],
            cwd=str(scripts_dir),
            capture_output=True,
            text=True,
            timeout=20,
        )
        self.assertEqual(res.returncode, 0, f"STDOUT:\n{res.stdout}\nSTDERR:\n{res.stderr}")


if __name__ == "__main__":
    unittest.main()
