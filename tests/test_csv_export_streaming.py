"""Regression tests for bounded chunked CSV streaming in Python ProductionDB."""

from __future__ import annotations

import csv
import io
from pathlib import Path
import sqlite3
import sys

WEB_DASHBOARD_DIR = Path(__file__).resolve().parent.parent / "web_dashboard"
if str(WEB_DASHBOARD_DIR) not in sys.path:
    sys.path.insert(0, str(WEB_DASHBOARD_DIR))

from db import ProductionDB  # noqa: E402


def _seed_crates(db_path: Path, shift_id: int, count: int, prefix: str = "CR") -> None:
    conn = sqlite3.connect(str(db_path))
    conn.execute("PRAGMA synchronous=OFF;")
    rows = []
    for i in range(count):
        cid = f"{prefix}-{i:05d}"
        verdict = 'EMPTY CRATE, "CHECK"' if i % 11 == 0 else "PASSED (12.0L / 24 Pkts)"
        rows.append(
            (
                shift_id,
                cid,
                "2026-12-24 12:00:00",
                "12:00:00",
                "blue_500",
                "Aavin Delite 500ml",
                24,
                24,
                24,
                12.0,
                528.0,
                0,
                "",
                verdict,
                "pass",
                '{"blue_500": 24}',
                f"/snapshots/crate_{cid}.jpg",
                f"/snapshots/thumb_{cid}.jpg",
            )
        )
    with conn:
        conn.executemany(
            """
            INSERT INTO crates (
                shift_id, crate_id, created_at, timestamp_str,
                dominant_id, dominant_name, raw_optical_packets,
                verified_packets, expected_packets, total_liters,
                total_value_rs, is_compensated, overlap_note,
                verdict, verdict_level, breakdown_json,
                snapshot_url, thumbnail_url
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            rows,
        )
    conn.close()


def _format_legacy_csv(rows: list[dict]) -> bytes:
    buf = io.StringIO()
    writer = csv.writer(buf)
    writer.writerow(["Timestamp", "Crate_ID", "Verdict", "Total_Packets", "Liters", "Value_Rs", "Breakdown"])
    for r in rows:
        writer.writerow([
            r["created_at"],
            r["crate_id"],
            r["verdict"],
            r["verified_packets"],
            r["total_liters"],
            r["total_value_rs"],
            r["breakdown_json"],
        ])
    return buf.getvalue().encode("utf-8")


def test_iter_shift_crates_for_csv_batches_byte_identical_and_lock_free(tmp_path: Path):
    db_path = tmp_path / "prod.db"
    db = ProductionDB(db_path)
    shift1 = db.get_or_create_active_shift({}, {})
    shift1_id = int(shift1["shift_id"])
    _seed_crates(db_path, shift1_id, 250, prefix="S1")

    shift2 = db.start_new_shift({}, {})
    shift2_id = int(shift2["shift_id"])
    _seed_crates(db_path, shift2_id, 75, prefix="S2")

    # Replace _lock with a sentinel that raises if acquired during batched CSV reads.
    class _ForbiddenLock:
        def __enter__(self):
            raise AssertionError("ProductionDB._lock must not be acquired during CSV batch streaming")

        def __exit__(self, exc_type, exc, tb):
            return False

    orig_lock = db._lock
    for filter_sid in (shift1_id, shift2_id, None):
        expected = _format_legacy_csv(db.iter_shift_crates_for_csv(filter_sid))

        db._lock = _ForbiddenLock()
        try:
            batches = list(db.iter_shift_crates_for_csv_batches(filter_sid, batch_size=64))
        finally:
            db._lock = orig_lock

        assert len(batches) >= 2
        assert all(len(b) <= 64 for b in batches)
        assert all(len(row) == 7 for b in batches for row in b)

        buf = io.StringIO()
        writer = csv.writer(buf)
        writer.writerow(["Timestamp", "Crate_ID", "Verdict", "Total_Packets", "Liters", "Value_Rs", "Breakdown"])
        for batch in batches:
            writer.writerows(batch)
        assert buf.getvalue().encode("utf-8") == expected

