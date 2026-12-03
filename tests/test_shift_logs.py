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


if __name__ == "__main__":
    unittest.main()
