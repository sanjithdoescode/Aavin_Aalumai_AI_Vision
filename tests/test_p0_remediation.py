from datetime import datetime
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "web_dashboard"))


def test_python_reset_shift_refuses_quarantine_unresolved_and_frozen(monkeypatch):
    import app as dash_app

    client = dash_app.app.test_client()
    hdrs = {"Authorization": f"Bearer {dash_app.API_TOKEN}"}

    # 1. Quarantine present -> 503
    monkeypatch.setattr(dash_app.outbox, "quarantined_count", lambda: 1)
    r1 = client.post("/api/reset_shift", headers=hdrs)
    assert r1.status_code == 503
    monkeypatch.setattr(dash_app.outbox, "quarantined_count", lambda: 0)

    # 2. Unresolved exit present -> 503
    monkeypatch.setattr(dash_app.outbox, "unresolved_count", lambda: 1)
    r2 = client.post("/api/reset_shift", headers=hdrs)
    assert r2.status_code == 503
    monkeypatch.setattr(dash_app.outbox, "unresolved_count", lambda: 0)

    # 3. Frozen pending exits present -> 503
    dash_app.camera_stream._frozen_pending_exits.append(
        (1, datetime.now().astimezone(), {"crate_id": "CR-PY-FROZEN"}, None, {}, 1, 1, None)
    )
    try:
        r3 = client.post("/api/reset_shift", headers=hdrs)
        assert r3.status_code == 503
    finally:
        dash_app.camera_stream._frozen_pending_exits.clear()

    # 4. Snapshot writer failed -> 503
    orig_failed = dash_app.snapshot_writer.failed
    dash_app.snapshot_writer.failed = True
    try:
        r4 = client.post("/api/reset_shift", headers=hdrs)
        assert r4.status_code == 503
    finally:
        dash_app.snapshot_writer.failed = orig_failed
