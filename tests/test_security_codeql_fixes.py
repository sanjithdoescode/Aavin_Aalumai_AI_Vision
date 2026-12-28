"""Regression tests for CodeQL security findings and upload/path hardening."""

from __future__ import annotations

import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time

import cv2
import numpy as np
import pytest

PROJECT_ROOT = Path(__file__).resolve().parent.parent


def _write_tiny_mp4(path: Path) -> None:
    fourcc = cv2.VideoWriter_fourcc(*"mp4v")
    writer = cv2.VideoWriter(str(path), fourcc, 5.0, (64, 64))
    assert writer.isOpened()
    frame = np.zeros((64, 64, 3), dtype=np.uint8)
    for _ in range(3):
        writer.write(frame)
    writer.release()


def test_portable_switch_source_and_upload_reject_traversal_and_symlinks(tmp_path):
    portable_web = PROJECT_ROOT / "Aavin_Vision_Portable" / "web_dashboard"
    data_dir = tmp_path / "portable_data"
    data_dir.mkdir()
    uploads_dir = data_dir / "uploads"
    uploads_dir.mkdir()

    outside_mp4 = tmp_path / "outside.mp4"
    _write_tiny_mp4(outside_mp4)

    outside_target = tmp_path / "victim.mp4"
    outside_target.write_bytes(b"ORIGINAL")
    symlink_in_uploads = uploads_dir / "symlinked.mp4"
    symlink_in_uploads.symlink_to(outside_target)

    script = f"""
import io, os, sys
os.environ["AAVIN_DATA_DIR"] = {str(data_dir)!r}
os.environ["AAVIN_API_TOKEN"] = "portable-sec-token"
os.environ["AAVIN_CAMERA_SOURCE"] = "sim"
sys.path.insert(0, {str(portable_web)!r})

import app as papp
papp.camera_stream.is_running = False
client = papp.app.test_client()
hdrs = {{"Authorization": "Bearer portable-sec-token"}}
try:
    # 1. Absolute path via file: must be rejected
    ok_abs, msg_abs = papp.camera_stream.switch_source("file:" + {str(outside_mp4)!r})
    assert ok_abs is False, f"Accepted absolute path outside uploads: {{msg_abs}}"

    # 2. Relative traversal via file:../ must be rejected
    ok_rel, msg_rel = papp.camera_stream.switch_source("file:../outside.mp4")
    assert ok_rel is False, f"Accepted traversal path: {{msg_rel}}"

    # 3. Symlink inside uploads pointing outside must be rejected on switch_source
    ok_sym, msg_sym = papp.camera_stream.switch_source("file:symlinked.mp4")
    assert ok_sym is False, f"Accepted symlink inside uploads: {{msg_sym}}"

    # 4. Upload must not follow/overwrite a symlink inside uploads
    resp_sym = client.post(
        "/api/upload_video",
        data={{"video": (io.BytesIO(b"NEWDATA"), "symlinked.mp4")}},
        content_type="multipart/form-data",
        headers=hdrs,
    )
    assert resp_sym.status_code == 400, f"Expected 400 for symlink upload target, got {{resp_sym.status_code}}"

    # 5. Upload with '..' in filename must be rejected
    resp_dots = client.post(
        "/api/upload_video",
        data={{"video": (io.BytesIO(b"NEWDATA"), "a..b.mp4")}},
        content_type="multipart/form-data",
        headers=hdrs,
    )
    assert resp_dots.status_code == 400, f"Expected 400 for '..' filename, got {{resp_dots.status_code}}"

    # 6. Valid upload saves inside uploads dir safely and triggers switch_source
    with open({str(outside_mp4)!r}, "rb") as f_mp4:
        valid_bytes = f_mp4.read()
    resp_ok = client.post(
        "/api/upload_video",
        data={{"video": (io.BytesIO(valid_bytes), "valid clip.mp4")}},
        content_type="multipart/form-data",
        headers=hdrs,
    )
    assert resp_ok.status_code == 200, f"Expected 200 for valid upload, got {{resp_ok.status_code}} {{resp_ok.get_data(as_text=True)}}"
    payload_ok = resp_ok.get_json()
    assert payload_ok["success"] is True
    assert payload_ok["filename"] == "valid_clip.mp4"
    assert ({str(uploads_dir)!r} + "/valid_clip.mp4") and os.path.isfile({str(uploads_dir)!r} + "/valid_clip.mp4")
finally:
    papp.camera_stream.is_running = False
    with papp.camera_stream.switch_lock:
        if papp.camera_stream.reader is not None:
            papp.camera_stream.reader.stop()
            papp.camera_stream.reader = None
    if getattr(papp.camera_stream, "thread", None) is not None and papp.camera_stream.thread.is_alive():
        papp.camera_stream.thread.join(timeout=2.0)
print("OK")
"""
    res = subprocess.run(
        [sys.executable, "-c", script],
        cwd=str(portable_web),
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert res.returncode == 0, f"STDOUT:\n{res.stdout}\nSTDERR:\n{res.stderr}"
    assert outside_target.read_bytes() == b"ORIGINAL"


def test_spa_catch_all_rejects_traversal_and_symlinks(tmp_path, monkeypatch):
    sys.path.insert(0, str(PROJECT_ROOT / "web_dashboard"))
    import app

    dist_dir = tmp_path / "dist"
    dist_dir.mkdir()
    (dist_dir / "index.html").write_text("<html>SPA_INDEX</html>", encoding="utf-8")

    outside_secret = tmp_path / "secret.txt"
    outside_secret.write_text("TOP_SECRET_DATA", encoding="utf-8")
    (dist_dir / "leak.txt").symlink_to(outside_secret)

    monkeypatch.setattr(app, "FRONTEND_DIST", dist_dir)
    client = app.app.test_client()

    # Symlink inside dist pointing outside must not leak outside file contents
    r_sym = client.get("/leak.txt")
    assert "TOP_SECRET_DATA" not in r_sym.get_data(as_text=True)

    # Direct unnormalized traversal argument to catch_all_spa must not expose secret.txt
    with app.app.test_request_context("/../secret.txt"):
        resp = app.catch_all_spa("../secret.txt")
        if hasattr(resp, "direct_passthrough"):
            resp.direct_passthrough = False
        body = resp.get_data(as_text=True) if hasattr(resp, "get_data") else str(resp)
        assert "TOP_SECRET_DATA" not in body
        assert "SPA_INDEX" in body


def test_fallback_mask_rtsp_url_is_linear_time_and_masks_edge_cases():
    script = f"""
import builtins, os, sys, time
os.environ["AAVIN_DISABLE_CAPTURE_START"] = "1"
os.environ["AAVIN_CAMERA_SOURCE"] = "sim"
os.environ["AAVIN_ENV_FILE"] = "/dev/null"
orig_import = builtins.__import__
def _block_cctv(name, *args, **kwargs):
    if name == "cctv_stream":
        raise ImportError("simulated missing cctv_stream")
    return orig_import(name, *args, **kwargs)
builtins.__import__ = _block_cctv
sys.path.insert(0, {str(PROJECT_ROOT / "web_dashboard")!r})
try:
    import app
finally:
    builtins.__import__ = orig_import

payload = "rtsp://" + "://.:" * 3500 + "10.0.0.1/live"
t0 = time.perf_counter()
_ = app.mask_rtsp_url(payload)
elapsed = time.perf_counter() - t0
assert elapsed < 0.25, f"Fallback mask_rtsp_url took too long ({{elapsed:.3f}}s), possible ReDoS"

assert app.mask_rtsp_url("rtsp://user:secret@10.0.0.1:554/live?token=abc#frag") == "rtsp://user:****@10.0.0.1:554/live"
assert app.mask_rtsp_url("rtsp://:secret@10.0.0.1:554/live") == "rtsp://:****@10.0.0.1:554/live"
assert app.mask_rtsp_url("rtsp://useronly@10.0.0.1:554/live") == "rtsp://****@10.0.0.1:554/live"
print("OK")
"""
    with tempfile.TemporaryDirectory() as tmpdir:
        env = {**os.environ, "AAVIN_DATA_DIR": tmpdir}
        res = subprocess.run(
            [sys.executable, "-c", script],
            capture_output=True,
            text=True,
            env=env,
            timeout=20,
        )
        assert res.returncode == 0, f"STDOUT:\n{res.stdout}\nSTDERR:\n{res.stderr}"


def test_quarantine_resolve_sanitizes_internal_errors(monkeypatch):
    sys.path.insert(0, str(PROJECT_ROOT / "web_dashboard"))
    import app

    client = app.app.test_client()
    hdrs = {"Authorization": f"Bearer {app.API_TOKEN}"}

    def _boom_db(*_args, **_kwargs):
        raise sqlite3.OperationalError("no such table: /internal/path/secret.db")

    monkeypatch.setattr(app.outbox, "replay_quarantined", _boom_db)
    monkeypatch.setattr(app.outbox, "acknowledge_unresolved_quarantined", _boom_db)

    r_replay = client.post(
        "/api/outbox/quarantine/CR-1/resolve",
        json={"action": "replay", "record_json": "{}"},
        headers=hdrs,
    )
    assert r_replay.status_code == 503
    assert "/internal/path/secret.db" not in r_replay.get_data(as_text=True)
    assert "no such table" not in r_replay.get_data(as_text=True)

    r_ack = client.post(
        "/api/outbox/quarantine/CR-1/resolve",
        json={"action": "acknowledge_unresolved", "note": "ack"},
        headers=hdrs,
    )
    assert r_ack.status_code == 503
    assert "/internal/path/secret.db" not in r_ack.get_data(as_text=True)
    assert "no such table" not in r_ack.get_data(as_text=True)

    def _missing_val(*_args, **_kwargs):
        raise ValueError("missing quarantined inspection /internal/secret")

    monkeypatch.setattr(app.outbox, "acknowledge_unresolved_quarantined", _missing_val)
    r_not_found = client.post(
        "/api/outbox/quarantine/CR-1/resolve",
        json={"action": "acknowledge_unresolved", "note": "ack"},
        headers=hdrs,
    )
    assert r_not_found.status_code == 404
    assert "/internal/secret" not in r_not_found.get_data(as_text=True)


def test_shift_logs_rejects_trailing_newline_and_symlinks(tmp_path):
    sys.path.insert(0, str(PROJECT_ROOT / "web_dashboard"))
    from shift_logs import resolve_shift_csv_path

    logs_dir = tmp_path / "logs"
    shift_dir = logs_dir / "2026-11" / "Week-48" / "2026-11-29" / "Evening_Shift"
    shift_dir.mkdir(parents=True)
    (shift_dir / "audit_log.csv").write_text("Timestamp,Crate_ID\n", encoding="utf-8")

    # Trailing newline must not pass segment validation
    assert resolve_shift_csv_path(logs_dir, "2026-11\n", "Week-48", "2026-11-29", "Evening_Shift") is None

    # Symlinked audit_log.csv pointing outside logs_dir must be rejected
    outside = tmp_path / "outside.csv"
    outside.write_text("secret\n", encoding="utf-8")
    sym_dir = logs_dir / "2026-11" / "Week-48" / "2026-11-29" / "Morning_Shift"
    sym_dir.mkdir(parents=True)
    (sym_dir / "audit_log.csv").symlink_to(outside)
    assert resolve_shift_csv_path(logs_dir, "2026-11", "Week-48", "2026-11-29", "Morning_Shift") is None
