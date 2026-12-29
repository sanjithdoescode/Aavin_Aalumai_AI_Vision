"""Security regression checks for shift log path confinement."""

from __future__ import annotations

from pathlib import Path
import sys

PROJECT_ROOT = Path(__file__).resolve().parent.parent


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
