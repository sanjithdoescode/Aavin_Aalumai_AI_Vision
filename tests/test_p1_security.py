import io
import json
from pathlib import Path
import sqlite3
import sys

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "web_dashboard"))

TINY_VALID_MP4 = bytes.fromhex(
    "0000001c6674797069736f6d0000020069736f6d69736f326d7034310000000866726565"
    "0000001a6d646174000001b3001007000001b610c0a3047b6fdf000003416d6f6f760000"
    "006c6d766864000000000000000000000000000003e80000006400010000010000000000"
    "000000000000000100000000000000000000000000000001000000000000000000000000"
    "000040000000000000000000000000000000000000000000000000000000000000020000"
    "026b7472616b0000005c746b686400000003000000000000000000000001000000000000"
    "006400000000000000000000000000000000000100000000000000000000000000000001"
    "000000000000000000000000000040000000001000000010000000000024656474730000"
    "001c656c73740000000000000001000000640000000000010000000001e36d6469610000"
    "00206d646864000000000000000000000000000028000000040055c400000000002d6864"
    "6c72000000000000000076696465000000000000000000000000566964656f48616e646c"
    "6572000000018e6d696e6600000014766d68640000000100000000000000000000002464"
    "696e660000001c6472656600000000000000010000000c75726c20000000010000014e73"
    "74626c000000ea737473640000000000000001000000da6d703476000000000000000100"
    "000000000000000000000000000000001000100048000000480000000000000001134c61"
    "766336322e32382e313032206d706567340000000000000000000000000018ffff000000"
    "606573647300000000038080804f0001000480808041201100000000030d40000005a005"
    "8080802f000001b001000001b58913000001000000012000c48d88005500840214630000"
    "01b24c61766336322e32382e313032068080800102000000107061737000000001000000"
    "0100000014627472740000000000030d40000005a0000000187374747300000000000000"
    "0100000001000004000000001c7374736300000000000000010000000100000001000000"
    "01000000147374737a000000000000001200000001000000147374636f00000000000000"
    "010000002c00000062756474610000005a6d657461000000000000002168646c72000000"
    "00000000006d6469726170706c0000000000000000000000002d696c737400000025a974"
    "6f6f0000001d6461746100000001000000004c61766636322e31322e313032"
)
assert len(TINY_VALID_MP4) == 895


def test_sec01_python_public_health_stats_and_sse_redact_pii_and_credentials(tmp_path, monkeypatch):
    import app as dash_app

    ob_path = dash_app.outbox.path
    with sqlite3.connect(str(ob_path)) as conn:
        conn.execute(
            "INSERT OR REPLACE INTO pending(id, crate_id, shift_id, observed, record, width, height) "
            "VALUES (777, 'CR-PY-SEC01', 1, '2026-12-28T10:00:00+05:30', ?, 0, 0)",
            ('{"SENTINEL_PY_RAW_PII":true',),
        )
        conn.commit()
    try:
        # Pop corrupt row into quarantine via real outbox API so cached counters match
        assert dash_app.outbox.next_valid_or_quarantine() is None
        orig_cam = dash_app.state.camera_index
        dash_app.state.camera_index = "rtsp://admin:SecretPyRtsp@10.0.0.9:554/live"
        client = dash_app.app.test_client()
        hdrs = {"Authorization": f"Bearer {dash_app.API_TOKEN}"}

        r_ack = client.post(
            "/api/outbox/quarantine/CR-PY-SEC01/resolve",
            json={"action": "acknowledge_unresolved", "note": "SENTINEL_PY_ACK_NOTE"},
            headers=hdrs,
        )
        assert r_ack.status_code == 200

        # Re-insert one unresolved corrupt pending row so public health exercises corrupt_pending redaction
        with sqlite3.connect(str(ob_path)) as conn:
            conn.execute(
                "INSERT OR REPLACE INTO pending(id, crate_id, shift_id, observed, record, width, height) "
                "VALUES (778, 'CR-PY-SEC01-OPEN', 1, '2026-12-28T10:02:00+05:30', ?, 0, 0)",
                ('{"SENTINEL_OPEN_RAW":true',),
            )
            conn.commit()
        assert dash_app.outbox.next_valid_or_quarantine() is None

        for ep in ("/healthz", "/readyz", "/api/stats", "/api/alerts"):
            body = client.get(ep).get_data(as_text=True)
            for s in (
                "SENTINEL_PY_RAW_PII",
                "SENTINEL_PY_REASON",
                "SENTINEL_PY_ACK_NOTE",
                "SENTINEL_OPEN_RAW",
                "SENTINEL_OPEN_REASON",
                "SecretPyRtsp",
                "raw_record",
            ):
                assert s not in body, f"Public {ep} leaked {s}: {body}"

        sse = client.get("/api/v1/stream", buffered=False)
        first = next(sse.response).decode("utf-8", errors="replace")
        sse.close()
        assert "SecretPyRtsp" not in first
    finally:
        dash_app.state.camera_index = orig_cam
        with sqlite3.connect(str(ob_path)) as conn:
            conn.execute("DELETE FROM quarantined_pending WHERE crate_id LIKE 'CR-PY-SEC01%'")
            dash_app.outbox._sync_counts_locked(conn)
            conn.commit()


def test_sec02_python_cookie_secure_cors_and_csrf_protections(monkeypatch):
    import app as dash_app

    client = dash_app.app.test_client()
    with dash_app.state.lock:
        orig_roi = float(dash_app.state.roi_margin)
        orig_ec = bool(dash_app.state.error_correction_enabled)
        orig_sc = bool(dash_app.state.strict_counting)

    try:
        # AAVIN_COOKIE_SECURE=true/yes sets Secure on both login and logout cookies
        monkeypatch.setenv("AAVIN_COOKIE_SECURE", "true")
        monkeypatch.setenv("AAVIN_CORS_ORIGINS", "*,https://allowed.aavin.local")

        r_login = client.post(
            "/api/auth/login",
            json={"token": dash_app.API_TOKEN},
            headers={"Host": "127.0.0.1:5000", "Origin": "http://127.0.0.1:5000"},
        )
        assert r_login.status_code == 200
        set_cookie = r_login.headers.get("Set-Cookie", "")
        assert "Secure" in set_cookie

        # Wildcard "*" must not produce ACAO: *
        r_evil_get = client.get("/api/stats", headers={"Origin": "https://evil.example"})
        assert "Access-Control-Allow-Origin" not in r_evil_get.headers

        # Cross-origin cookie write must fail 403 and not mutate state
        r_evil_post = client.post(
            "/api/settings",
            json={"roi_margin": 0.31},
            headers={"Host": "127.0.0.1:5000", "Origin": "https://evil.example"},
        )
        assert r_evil_post.status_code == 403
        assert abs(float(dash_app.state.roi_margin) - orig_roi) < 1e-6

        # Null origin cookie write must fail 403
        r_null = client.post(
            "/api/settings",
            json={"roi_margin": 0.31},
            headers={"Host": "127.0.0.1:5000", "Origin": "null"},
        )
        assert r_null.status_code == 403

        # Sec-Fetch-Site: cross-site must fail 403
        r_sfs = client.post(
            "/api/settings",
            json={"roi_margin": 0.31},
            headers={"Host": "127.0.0.1:5000", "Sec-Fetch-Site": "cross-site"},
        )
        assert r_sfs.status_code == 403

        # Missing Origin & Referer on cookie write must fail 403
        r_no_orig = client.post(
            "/api/settings",
            json={"roi_margin": 0.31},
            headers={"Host": "127.0.0.1:5000"},
        )
        assert r_no_orig.status_code == 403

        # Same-origin cookie write succeeds
        r_same = client.post(
            "/api/settings",
            json={"roi_margin": 0.23},
            headers={"Host": "127.0.0.1:5000", "Origin": "http://127.0.0.1:5000"},
        )
        assert r_same.status_code == 200

        # Bearer token write succeeds even without Origin
        r_bearer = client.post(
            "/api/settings",
            json={"roi_margin": orig_roi, "error_correction_enabled": orig_ec, "strict_counting": orig_sc},
            headers={"Authorization": f"Bearer {dash_app.API_TOKEN}"},
        )
        assert r_bearer.status_code == 200

        # Logout cookie preserves Secure
        r_out = client.post(
            "/api/auth/logout",
            headers={"Host": "127.0.0.1:5000", "Origin": "http://127.0.0.1:5000"},
        )
        assert r_out.status_code == 200
        assert "Secure" in r_out.headers.get("Set-Cookie", "")
    finally:
        client.post(
            "/api/settings",
            json={"roi_margin": orig_roi, "error_correction_enabled": orig_ec, "strict_counting": orig_sc},
            headers={"Authorization": f"Bearer {dash_app.API_TOKEN}"},
        )


def test_sec03_python_upload_validates_codec_before_publish_and_unique_names(tmp_path, monkeypatch):
    import app as dash_app

    up_dir = tmp_path / "uploads"
    up_dir.mkdir()
    monkeypatch.setattr(dash_app, "UPLOAD_DIR", up_dir)
    monkeypatch.setattr(dash_app.camera_stream, "switch_source", lambda s: (True, f"ok {s}"))

    client = dash_app.app.test_client()
    hdrs = {"Authorization": f"Bearer {dash_app.API_TOKEN}"}

    # 1. Corrupt MP4 rejected BEFORE publish (file must never exist in uploads/)
    r_bad = client.post(
        "/api/upload_video",
        data={"video": (io.BytesIO(b"corrupt-non-video-data"), "bad_probe.mp4")},
        content_type="multipart/form-data",
        headers=hdrs,
    )
    assert r_bad.status_code == 400
    assert not (up_dir / "bad_probe.mp4").exists()

    # 2. Valid MP4 succeeds, and replaying same filename generates unique filename instead of overwriting
    r_ok1 = client.post(
        "/api/upload_video",
        data={"video": (io.BytesIO(TINY_VALID_MP4), "line_clip.mp4")},
        content_type="multipart/form-data",
        headers=hdrs,
    )
    assert r_ok1.status_code == 200
    f1 = r_ok1.get_json()["filename"]
    (up_dir / f1).write_bytes(b"ORIGINAL_CLIP_BYTES")

    r_ok2 = client.post(
        "/api/upload_video",
        data={"video": (io.BytesIO(TINY_VALID_MP4), "line_clip.mp4")},
        content_type="multipart/form-data",
        headers=hdrs,
    )
    assert r_ok2.status_code == 200
    f2 = r_ok2.get_json()["filename"]
    assert f2 != f1
    assert (up_dir / f1).read_bytes() == b"ORIGINAL_CLIP_BYTES"
