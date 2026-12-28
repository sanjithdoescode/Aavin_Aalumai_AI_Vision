import os
from datetime import datetime
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "web_dashboard"))


def test_bug19_python_livez_readyz_healthz_contracts():
    import app as dash_app

    client = dash_app.app.test_client()
    r1 = client.get("/livez")
    assert r1.status_code in (200, 503)
    assert "no-store" in r1.headers.get("Cache-Control", "").lower()
    d1 = r1.get_json()
    assert isinstance(d1.get("boot_id"), str) and len(d1["boot_id"]) > 0
    assert d1.get("live") is True
    assert d1.get("status") == "alive"

    r2 = client.get("/livez")
    assert r2.get_json()["boot_id"] == d1["boot_id"]

    rz = client.get("/readyz")
    rz_json = rz.get_json()
    assert "ready" in rz_json
    assert rz_json.get("boot_id") == d1["boot_id"]

    hz = client.get("/healthz")
    hz_json = hz.get_json()
    assert "ready" in hz_json
    assert hz_json.get("boot_id") == d1["boot_id"]

    try:
        dash_app._SHUTDOWN_EVENT.set()
        r_down = client.get("/livez")
        assert r_down.status_code == 503
        assert r_down.get_json()["live"] is False
    finally:
        dash_app._SHUTDOWN_EVENT.clear()


def test_bug23_sse_disconnect_shutdown_build_error_and_budget_do_not_leak_queues(monkeypatch):
    import app as dash_app

    broker = dash_app.sse_broker
    with broker.lock:
        broker.clients.clear()
        baseline = len(broker.clients)

    client = dash_app.app.test_client()

    # 1. Never-started response closed immediately -> 0 retained queues
    resp_unstarted = client.get("/api/v1/stream", buffered=False)
    resp_unstarted.close()
    with broker.lock:
        assert len(broker.clients) == baseline

    # 2. First-yield close (like closing generator after first tick) -> 0 retained queues
    for _ in range(10):
        resp = client.get("/api/v1/stream", buffered=False)
        first_chunk = next(resp.response)
        assert b"event: tick" in first_chunk
        resp.close()
    with broker.lock:
        assert len(broker.clients) == baseline

    # 3. Build error while generating initial tick -> 0 retained queues
    with monkeypatch.context() as mp:
        mp.setattr(dash_app, "build_stats_payload", lambda: (_ for _ in ()).throw(RuntimeError("boom")))
        resp_err = client.get("/api/v1/stream", buffered=False)
        list(resp_err.response)
        resp_err.close()
    with broker.lock:
        assert len(broker.clients) == baseline

    # 4. Shutdown event exits cleanly with 0 retained queues
    try:
        dash_app._SHUTDOWN_EVENT.set()
        resp_shut = client.get("/api/v1/stream", buffered=False)
        list(resp_shut.response)
        resp_shut.close()
        with broker.lock:
            assert len(broker.clients) == baseline
    finally:
        dash_app._SHUTDOWN_EVENT.clear()

    # 5. Concurrent stream budget leaves capacity for /livez and rejects excess SSE with 503
    with monkeypatch.context() as mp:
        mp.setattr(dash_app, "MAX_SSE_CLIENTS", 2, raising=False)
        held = []
        try:
            for _ in range(2):
                r = client.get("/api/v1/stream", buffered=False)
                next(r.response)
                held.append(r)
            over = client.get("/api/v1/stream", buffered=False)
            assert over.status_code == 503
            over.close()
            assert client.get("/livez").status_code in (200, 503)
        finally:
            for r in held:
                r.close()
        with broker.lock:
            assert len(broker.clients) == baseline


def test_bug17_python_csv_repair_and_partial_hierarchy(tmp_path):
    import shift_logs

    class DummyDb:
        def iter_shift_crates_for_csv(self, shift_id=None):
            return [
                {
                    "created_at": "2026-12-15 10:00:00",
                    "crate_id": "CR-SAME",
                    "verdict": "PASSED (12.0L / 24 Pkts)",
                    "verified_packets": 24,
                    "total_liters": 12.0,
                    "total_value_rs": 528.0,
                    "breakdown_json": '{"blue_500": 24}',
                },
                {
                    "created_at": "2026-12-15 10:05:00",
                    "crate_id": "CR-SAME",
                    "verdict": "PASSED (12.0L / 24 Pkts)",
                    "verified_packets": 24,
                    "total_liters": 12.0,
                    "total_value_rs": 528.0,
                    "breakdown_json": '{"blue_500": 24}',
                },
            ]

    logs_dir = tmp_path / "logs"
    csv_path = logs_dir / "2026-12/Week-51/2026-12-15/Morning_Shift/audit_log.csv"
    csv_path.parent.mkdir(parents=True)
    # Truncated line without trailing newline & wrong header
    csv_path.write_text("Bad1,Bad2\n2026-12-15 10:00:00,broken", encoding="utf-8")

    written = shift_logs.sync_db_crates_to_folders(logs_dir, DummyDb())
    assert written == 2

    repaired = csv_path.read_text(encoding="utf-8")
    assert repaired.endswith("\n")
    lines = repaired.strip().splitlines()
    assert lines[0] == ",".join(shift_logs.CSV_HEADER)
    assert len(lines) == 3

    backups = [p for p in csv_path.parent.iterdir() if ".corrupt" in p.name]
    assert len(backups) == 1

    # Unreadable shift CSV triggers partial/degraded hierarchy flag instead of silent skip
    bad_dir = logs_dir / "2026-12/Week-51/2026-12-14/Morning_Shift/audit_log.csv"
    bad_dir.mkdir(parents=True)
    tree = shift_logs.build_logs_hierarchy(logs_dir, now=datetime(2026, 12, 15, 10, 0, 0))
    assert tree.get("partial") is True
    assert tree.get("degraded") is True
