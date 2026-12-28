import gc
import os
from pathlib import Path
import sqlite3
import sys

import pytest

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "web_dashboard"))


def _open_fd_count() -> int:
    return len(os.listdir("/proc/self/fd"))


def test_perf03_python_db_closes_connections_deterministically_with_gc_disabled(tmp_path):
    from db import InspectionOutbox, ProductionDB

    db_path = tmp_path / "perf03_prod.db"
    outbox_path = tmp_path / "perf03_outbox.db"
    db = ProductionDB(db_path)
    outbox = InspectionOutbox(outbox_path)
    db.set_setting("confidence_threshold", "0.42")

    # Warm up once before measuring baseline FDs and flush prior test garbage before disabling GC.
    assert db.get_setting("confidence_threshold") == "0.42"
    assert db.get_crates_by_ids_grouped(["CR-MISSING"]) == {}
    assert outbox.list_quarantined_summary(limit=5) == []

    gc.collect()
    was_enabled = gc.isenabled()
    gc.disable()
    try:
        for _ in range(25):
            assert db.get_setting("confidence_threshold") == "0.42"
        base_fds = _open_fd_count()

        # 1. 1,000 sequential setting & grouped-crate reads must leave FD count flat
        for _ in range(1000):
            assert db.get_setting("confidence_threshold") == "0.42"
        for _ in range(100):
            assert db.get_crates_by_ids_grouped(["CR-A", "CR-B"]) == {}
        after_reads_fds = _open_fd_count()
        assert after_reads_fds <= base_fds + 1, (
            f"SQLite read loop leaked FDs with GC disabled: base={base_fds}, after={after_reads_fds}"
        )

        # 2. Failed write transaction must roll back cleanly AND close its FD immediately
        from contextlib import closing

        with pytest.raises(RuntimeError, match="abort tx"):
            with db._lock, closing(db._connect()) as conn, conn:
                conn.execute(
                    "UPDATE app_settings SET value = '0.99' WHERE key = 'confidence_threshold'"
                )
                raise RuntimeError("abort tx")
        assert db.get_setting("confidence_threshold") == "0.42"
        after_fail_fds = _open_fd_count()
        assert after_fail_fds <= base_fds + 1, (
            f"Failed SQLite tx leaked FD: base={base_fds}, after={after_fail_fds}"
        )

        # 3. 250 outbox reads must keep FD count flat AND never block external WAL checkpoint
        for _ in range(250):
            assert outbox.list_quarantined_summary(limit=10) == []
        after_outbox_fds = _open_fd_count()
        assert after_outbox_fds <= base_fds + 1, (
            f"Outbox query loop leaked FD: base={base_fds}, after={after_outbox_fds}"
        )

        with closing(sqlite3.connect(str(db_path), timeout=1.0)) as chk:
            res = chk.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone()
            assert res is not None and res[0] == 0
    finally:
        if was_enabled:
            gc.enable()
