"""Unit tests for shift classification and hierarchical folder-based log storage."""

from __future__ import annotations

from datetime import datetime
from pathlib import Path
import sys
import tempfile
import unittest

PROJECT_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(PROJECT_ROOT / "web_dashboard"))

from shift_logs import (
    append_crate_to_shift_log,
    build_logs_hierarchy,
    classify_shift,
    read_shift_folder_records,
    resolve_shift_csv_path,
)


class ShiftLogsTests(unittest.TestCase):
    def test_shift_time_boundaries(self):
        # Morning: 09:00 to 14:00
        self.assertEqual(classify_shift(datetime(2026, 11, 29, 9, 0, 0)).key, "morning")
        self.assertEqual(classify_shift(datetime(2026, 11, 29, 13, 59, 59)).key, "morning")

        # Evening: 14:00 to 21:00
        self.assertEqual(classify_shift(datetime(2026, 11, 29, 14, 0, 0)).key, "evening")
        self.assertEqual(classify_shift(datetime(2026, 11, 29, 20, 59, 59)).key, "evening")

        # Night: 21:00 to 06:00 (00:00-05:59 stays on previous operational day)
        night_eve = classify_shift(datetime(2026, 11, 29, 21, 0, 0))
        self.assertEqual(night_eve.key, "night")
        self.assertEqual(night_eve.day_folder, "2026-11-29")

        night_am = classify_shift(datetime(2026, 11, 30, 5, 30, 0))
        self.assertEqual(night_am.key, "night")
        self.assertEqual(night_am.day_folder, "2026-11-29")

        # Off-shift window 06:00 to 09:00
        self.assertEqual(classify_shift(datetime(2026, 11, 29, 7, 15, 0)).key, "off_shift")

    def test_hierarchical_folder_storage_and_query(self):
        with tempfile.TemporaryDirectory() as tmp:
            logs_dir = Path(tmp) / "logs"
            morning_dt = datetime(2026, 11, 29, 10, 15, 0)
            evening_dt = datetime(2026, 11, 29, 15, 30, 0)
            night_dt = datetime(2026, 11, 30, 1, 45, 0)

            p1 = append_crate_to_shift_log(
                logs_dir,
                morning_dt,
                {
                    "crate_id": "CR-101500-001",
                    "verdict": "PASS",
                    "total_packets": 24,
                    "total_liters": 12.0,
                    "total_value_rs": 600.0,
                    "breakdown": {"blue_500": 24},
                },
            )
            p2 = append_crate_to_shift_log(
                logs_dir,
                evening_dt,
                {
                    "crate_id": "CR-153000-002",
                    "verdict": "UNDERFILLED (20/24)",
                    "total_packets": 20,
                    "total_liters": 10.0,
                    "total_value_rs": 500.0,
                    "breakdown": {"blue_500": 20},
                },
            )
            p3 = append_crate_to_shift_log(
                logs_dir,
                night_dt,
                {
                    "crate_id": "CR-014500-003",
                    "verdict": "PASS",
                    "total_packets": 24,
                    "total_liters": 12.0,
                    "total_value_rs": 600.0,
                    "breakdown": {"green_500": 24},
                },
            )

            self.assertEqual(
                p1.relative_to(logs_dir).as_posix(),
                "2026-11/Week-48/2026-11-29/Morning_Shift/audit_log.csv",
            )
            self.assertEqual(
                p2.relative_to(logs_dir).as_posix(),
                "2026-11/Week-48/2026-11-29/Evening_Shift/audit_log.csv",
            )
            self.assertEqual(
                p3.relative_to(logs_dir).as_posix(),
                "2026-11/Week-48/2026-11-29/Night_Shift/audit_log.csv",
            )

            tree = build_logs_hierarchy(logs_dir, now=evening_dt)
            self.assertEqual(len(tree["months"]), 1)
            month = tree["months"][0]
            self.assertEqual(month["id"], "2026-11")
            self.assertEqual(month["crate_count"], 3)
            self.assertEqual(month["passed_count"], 2)
            self.assertEqual(month["defect_count"], 1)

            shifts = month["weeks"][0]["days"][0]["shifts"]
            self.assertEqual([s["id"] for s in shifts], ["Morning_Shift", "Evening_Shift", "Night_Shift"])
            self.assertTrue(shifts[1]["is_current"])

            records = read_shift_folder_records(logs_dir, "2026-11", "Week-48", "2026-11-29", "Evening_Shift")
            self.assertIsNotNone(records)
            self.assertEqual(len(records), 1)
            self.assertEqual(records[0]["crate_id"], "CR-153000-002")
            self.assertEqual(records[0]["verdict_level"], "defect")

            # Path traversal must be rejected
            self.assertIsNone(resolve_shift_csv_path(logs_dir, "..", "Week-48", "2026-11-29", "Evening_Shift"))

    def test_colliding_legacy_crate_ids_disambiguated_by_timestamp(self):
        import sqlite3
        from db import ProductionDB

        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            db_path = tmp_path / "legacy.db"
            # Seed pre-existing legacy DB tables + duplicate crate_ids BEFORE opening ProductionDB
            with sqlite3.connect(db_path) as conn:
                conn.executescript(
                    """
                    CREATE TABLE shifts (
                        id INTEGER PRIMARY KEY AUTOINCREMENT,
                        started_at TEXT NOT NULL,
                        is_active INTEGER NOT NULL DEFAULT 1,
                        total_crates INTEGER NOT NULL DEFAULT 0,
                        passed_crates INTEGER NOT NULL DEFAULT 0,
                        defect_crates INTEGER NOT NULL DEFAULT 0,
                        total_packets INTEGER NOT NULL DEFAULT 0,
                        total_liters REAL NOT NULL DEFAULT 0.0,
                        total_value_rs REAL NOT NULL DEFAULT 0.0,
                        crate_variant_counts TEXT NOT NULL DEFAULT '{}',
                        variant_counts TEXT NOT NULL DEFAULT '{}'
                    );
                    CREATE TABLE crates (
                        id INTEGER PRIMARY KEY AUTOINCREMENT,
                        shift_id INTEGER NOT NULL,
                        crate_id TEXT NOT NULL,
                        created_at TEXT NOT NULL,
                        timestamp_str TEXT NOT NULL,
                        dominant_id TEXT NOT NULL,
                        dominant_name TEXT NOT NULL,
                        raw_optical_packets INTEGER NOT NULL,
                        verified_packets INTEGER NOT NULL,
                        expected_packets INTEGER NOT NULL,
                        total_liters REAL NOT NULL,
                        total_value_rs REAL NOT NULL,
                        is_compensated INTEGER NOT NULL DEFAULT 0,
                        overlap_note TEXT NOT NULL DEFAULT '',
                        verdict TEXT NOT NULL,
                        verdict_level TEXT NOT NULL,
                        breakdown_json TEXT NOT NULL DEFAULT '{}',
                        snapshot_url TEXT NOT NULL DEFAULT '',
                        thumbnail_url TEXT NOT NULL DEFAULT ''
                    );
                    """
                )
                conn.execute("INSERT INTO shifts (id, started_at, is_active) VALUES (1, '2026-12-02T00:00:00', 0)")
                conn.execute("INSERT INTO shifts (id, started_at, is_active) VALUES (2, '2026-12-07T00:00:00', 1)")
                conn.execute(
                    """INSERT INTO crates (
                        shift_id, crate_id, created_at, timestamp_str, dominant_id, dominant_name,
                        raw_optical_packets, verified_packets, expected_packets, total_liters, total_value_rs,
                        is_compensated, overlap_note, verdict, verdict_level, breakdown_json, snapshot_url, thumbnail_url
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)""",
                    (
                        1, "CR-005937-014", "2026-12-02 00:59:37", "00:59:37", "blue_200", "Aavin Delite 200ml",
                        24, 60, 60, 12.0, 600.0, 1, "Layer Stack", "PASSED (12.0L / 60 Pkts)", "pass",
                        '{"blue_200": 60}', "/snapshots/crate_CR-005937-014.jpg", "/snapshots/thumb_CR-005937-014.jpg",
                    ),
                )
                conn.execute(
                    """INSERT INTO crates (
                        shift_id, crate_id, created_at, timestamp_str, dominant_id, dominant_name,
                        raw_optical_packets, verified_packets, expected_packets, total_liters, total_value_rs,
                        is_compensated, overlap_note, verdict, verdict_level, breakdown_json, snapshot_url, thumbnail_url
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)""",
                    (
                        2, "CR-005937-014", "2026-12-07 00:59:37", "00:59:37", "blue_500", "Aavin Delite 500ml",
                        10, 10, 24, 5.0, 220.0, 0, "", "UNDERFILLED (10/24)", "defect",
                        '{"blue_500": 10}', "/snapshots/crate_CR-005937-014.jpg", "/snapshots/thumb_CR-005937-014.jpg",
                    ),
                )

            db = ProductionDB(db_path)
            with self.assertRaises(sqlite3.IntegrityError):
                db.insert_crate(2, {
                    "crate_id": "CR-005937-014",
                    "timestamp": "00:59:37",
                    "dominant_id": "blue_500",
                    "dominant_name": "Aavin Delite 500ml",
                    "verdict": "PASSED",
                })

            logs_dir = tmp_path / "logs"
            append_crate_to_shift_log(
                logs_dir,
                datetime(2026, 12, 2, 0, 59, 37),
                {"crate_id": "CR-005937-014", "verdict": "PASSED (12.0L / 60 Pkts)", "total_packets": 60,
                 "total_liters": 12.0, "total_value_rs": 600.0, "breakdown": {"blue_200": 60}},
            )
            append_crate_to_shift_log(
                logs_dir,
                datetime(2026, 12, 7, 0, 59, 37),
                {"crate_id": "CR-005937-014", "verdict": "UNDERFILLED (10/24)", "total_packets": 10,
                 "total_liters": 5.0, "total_value_rs": 220.0, "breakdown": {"blue_500": 10}},
            )

            dec2 = read_shift_folder_records(logs_dir, "2026-12", "Week-49", "2026-12-01", "Night_Shift", db=db)
            dec7 = read_shift_folder_records(logs_dir, "2026-12", "Week-49", "2026-12-06", "Night_Shift", db=db)
            self.assertEqual(dec2[0]["verified_packets"], 60)
            self.assertEqual(dec7[0]["verified_packets"], 10)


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


def test_csv_summary_cache_hits_and_is_current_without_reparse(tmp_path, monkeypatch):
    from unittest.mock import patch
    import shift_logs

    logs_dir = tmp_path / "logs"
    morning_dt = datetime(2026, 11, 29, 10, 15, 0)
    evening_dt = datetime(2026, 11, 29, 15, 30, 0)

    append_crate_to_shift_log(
        logs_dir,
        morning_dt,
        {
            "crate_id": "CR-CACHE-001",
            "verdict": "PASS",
            "total_packets": 24,
            "total_liters": 12.0,
            "total_value_rs": 600.0,
            "breakdown": {"blue_500": 24},
        },
    )
    append_crate_to_shift_log(
        logs_dir,
        evening_dt,
        {
            "crate_id": "CR-CACHE-002",
            "verdict": "UNDERFILLED (20/24)",
            "total_packets": 20,
            "total_liters": 10.0,
            "total_value_rs": 500.0,
            "breakdown": {"blue_500": 20},
        },
    )

    shift_logs.clear_csv_summary_cache_for_dir(logs_dir)
    try:
        with patch.object(
            shift_logs,
            "_summarize_csv_checked",
            wraps=shift_logs._summarize_csv_checked,
        ) as spy:
            cold = build_logs_hierarchy(logs_dir, now=morning_dt)
            assert spy.call_count == 2
            assert shift_logs.csv_summary_cache_entry_count_for_dir(logs_dir) == 2

            # Warm call with same `now` must not re-parse any CSV
            warm = build_logs_hierarchy(logs_dir, now=morning_dt)
            assert spy.call_count == 2
            assert warm == cold

            # Mutating returned hierarchy metrics must not corrupt cached entries
            warm["months"][0]["weeks"][0]["days"][0]["shifts"][0]["crate_count"] = 999
            warm_again = build_logs_hierarchy(logs_dir, now=morning_dt)
            assert spy.call_count == 2
            assert warm_again["months"][0]["weeks"][0]["days"][0]["shifts"][0]["crate_count"] == 1

            # Changing `now` updates `is_current` without re-parsing CSVs
            shifted = build_logs_hierarchy(logs_dir, now=evening_dt)
            assert spy.call_count == 2
            shifts = shifted["months"][0]["weeks"][0]["days"][0]["shifts"]
            assert [s["is_current"] for s in shifts] == [False, True]
    finally:
        shift_logs.clear_csv_summary_cache_for_dir(logs_dir)


def test_csv_summary_cache_invalidation_on_writes_and_external_edits(tmp_path):
    import os
    from unittest.mock import patch
    import shift_logs

    logs_dir = tmp_path / "logs"
    morning_dt = datetime(2026, 11, 29, 10, 15, 0)
    evening_dt = datetime(2026, 11, 29, 15, 30, 0)

    csv_morning = append_crate_to_shift_log(
        logs_dir,
        morning_dt,
        {
            "crate_id": "CR-INV-001",
            "verdict": "PASS",
            "total_packets": 24,
            "total_liters": 12.0,
            "total_value_rs": 600.0,
            "breakdown": {"blue_500": 24},
        },
    )
    append_crate_to_shift_log(
        logs_dir,
        evening_dt,
        {
            "crate_id": "CR-INV-002",
            "verdict": "PASS",
            "total_packets": 24,
            "total_liters": 12.0,
            "total_value_rs": 600.0,
            "breakdown": {"blue_500": 24},
        },
    )

    shift_logs.clear_csv_summary_cache_for_dir(logs_dir)
    try:
        with patch.object(
            shift_logs,
            "_summarize_csv_checked",
            wraps=shift_logs._summarize_csv_checked,
        ) as spy:
            tree1 = build_logs_hierarchy(logs_dir, now=morning_dt)
            assert tree1["months"][0]["crate_count"] == 2
            assert spy.call_count == 2

            # Append to morning shift: only morning CSV should be re-parsed
            append_crate_to_shift_log(
                logs_dir,
                morning_dt,
                {
                    "crate_id": "CR-INV-003",
                    "verdict": "DEFECT",
                    "total_packets": 18,
                    "total_liters": 9.0,
                    "total_value_rs": 450.0,
                    "breakdown": {"blue_500": 18},
                },
            )
            tree2 = build_logs_hierarchy(logs_dir, now=morning_dt)
            assert spy.call_count == 3
            assert tree2["months"][0]["crate_count"] == 3
            assert tree2["months"][0]["defect_count"] == 1

            # External edit with same byte length but bumped mtime_ns invalidates cache
            orig_stat = csv_morning.stat()
            content = csv_morning.read_text(encoding="utf-8")
            updated = content.replace(",DEFECT,", ",PASSED,", 1)
            assert len(updated.encode("utf-8")) == orig_stat.st_size
            csv_morning.write_text(updated, encoding="utf-8")
            os.utime(csv_morning, ns=(orig_stat.st_atime_ns, orig_stat.st_mtime_ns + 1_000_000))

            tree3 = build_logs_hierarchy(logs_dir, now=morning_dt)
            assert spy.call_count == 4
            assert tree3["months"][0]["defect_count"] == 0
            assert tree3["months"][0]["passed_count"] == 3

            # sync_db_crates_to_folders invalidates the updated shift CSV
            class DummyDb:
                def iter_shift_crates_for_csv(self, shift_id=None):
                    return [
                        {
                            "created_at": "2026-11-29 10:25:00",
                            "crate_id": "CR-INV-004",
                            "verdict": "PASS",
                            "verified_packets": 24,
                            "total_liters": 12.0,
                            "total_value_rs": 600.0,
                            "breakdown_json": '{"blue_500": 24}',
                        },
                    ]

            written = shift_logs.sync_db_crates_to_folders(logs_dir, DummyDb())
            assert written == 1
            tree4 = build_logs_hierarchy(logs_dir, now=morning_dt)
            assert spy.call_count == 5
            assert tree4["months"][0]["crate_count"] == 4
    finally:
        shift_logs.clear_csv_summary_cache_for_dir(logs_dir)


def test_csv_summary_cache_pruning_on_deletion_and_concurrent_missing(tmp_path):
    from unittest.mock import patch
    import shift_logs

    logs_dir = tmp_path / "logs"
    morning_dt = datetime(2026, 11, 29, 10, 15, 0)
    evening_dt = datetime(2026, 11, 29, 15, 30, 0)

    csv_morning = append_crate_to_shift_log(
        logs_dir,
        morning_dt,
        {
            "crate_id": "CR-PRUNE-001",
            "verdict": "PASS",
            "total_packets": 24,
            "total_liters": 12.0,
            "total_value_rs": 600.0,
            "breakdown": {"blue_500": 24},
        },
    )
    append_crate_to_shift_log(
        logs_dir,
        evening_dt,
        {
            "crate_id": "CR-PRUNE-002",
            "verdict": "PASS",
            "total_packets": 24,
            "total_liters": 12.0,
            "total_value_rs": 600.0,
            "breakdown": {"blue_500": 24},
        },
    )

    shift_logs.clear_csv_summary_cache_for_dir(logs_dir)
    try:
        build_logs_hierarchy(logs_dir, now=morning_dt)
        assert shift_logs.csv_summary_cache_entry_count_for_dir(logs_dir) == 2

        # Delete morning CSV -> next hierarchy build prunes stale cache entry
        csv_morning.unlink()
        tree = build_logs_hierarchy(logs_dir, now=morning_dt)
        assert tree["months"][0]["crate_count"] == 1
        assert shift_logs.csv_summary_cache_entry_count_for_dir(logs_dir) == 1

        # Concurrent FileNotFoundError during stat() does not fail the request
        orig_stat = Path.stat

        def flaky_stat(self, *args, **kwargs):
            if self.name == "audit_log.csv":
                raise FileNotFoundError(str(self))
            return orig_stat(self, *args, **kwargs)

        with patch.object(Path, "stat", flaky_stat):
            empty_tree = build_logs_hierarchy(logs_dir, now=morning_dt)
            assert empty_tree["months"] == []
            assert empty_tree["partial"] is False
            assert shift_logs.csv_summary_cache_entry_count_for_dir(logs_dir) == 0
    finally:
        shift_logs.clear_csv_summary_cache_for_dir(logs_dir)


def test_csv_summary_cache_lru_eviction(tmp_path, monkeypatch):
    from unittest.mock import patch
    import shift_logs

    logs_dir = tmp_path / "logs"
    dts = [
        datetime(2026, 11, 27, 10, 0, 0),
        datetime(2026, 11, 28, 10, 0, 0),
        datetime(2026, 11, 29, 10, 0, 0),
    ]
    paths = []
    for idx, dt in enumerate(dts, start=1):
        paths.append(
            append_crate_to_shift_log(
                logs_dir,
                dt,
                {
                    "crate_id": f"CR-LRU-{idx:03d}",
                    "verdict": "PASS",
                    "total_packets": 24,
                    "total_liters": 12.0,
                    "total_value_rs": 600.0,
                    "breakdown": {"blue_500": 24},
                },
            )
        )

    shift_logs.clear_csv_summary_cache_for_dir(None)
    monkeypatch.setattr(shift_logs, "_CSV_SUMMARY_CACHE_MAX_ENTRIES", 2)
    try:
        with patch.object(
            shift_logs,
            "_summarize_csv_checked",
            wraps=shift_logs._summarize_csv_checked,
        ) as spy:
            # Load p0 and p1 into cache (order: p0 oldest, p1 newest)
            shift_logs._summarize_csv_cached(paths[0])
            shift_logs._summarize_csv_cached(paths[1])
            assert spy.call_count == 2
            assert shift_logs.csv_summary_cache_entry_count_for_dir(logs_dir) == 2

            # Touch p0 so p1 becomes least-recently-used
            shift_logs._summarize_csv_cached(paths[0])
            assert spy.call_count == 2

            # Insert p2 -> should evict p1, keeping p0 and p2
            shift_logs._summarize_csv_cached(paths[2])
            assert spy.call_count == 3
            assert shift_logs.csv_summary_cache_entry_count_for_dir(logs_dir) == 2

            # p0 is still cached (no new parse)
            shift_logs._summarize_csv_cached(paths[0])
            assert spy.call_count == 3

            # p1 was evicted (requires re-parse)
            shift_logs._summarize_csv_cached(paths[1])
            assert spy.call_count == 4
            assert shift_logs.csv_summary_cache_entry_count_for_dir(logs_dir) == 2
    finally:
        shift_logs.clear_csv_summary_cache_for_dir(None)


if __name__ == "__main__":
    unittest.main()
