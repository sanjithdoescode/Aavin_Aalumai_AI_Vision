#!/usr/bin/env python3
"""Crash-recoverable SQLite backup, watermark verification, and restore manager."""

from __future__ import annotations

import argparse
from contextlib import closing
from datetime import datetime
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
from typing import Any, Dict, Optional


REPO_ROOT = Path(__file__).resolve().parent.parent


class ActiveOwnerError(RuntimeError):
    """Raised when the live service or canonical DataDirLock owns DATA_DIR."""


class DataDirLockGuard:
    """Exclusive non-blocking flock matching Rust/Python .aavin_data_dir.lock."""

    def __init__(self, data_dir: Path) -> None:
        canonical = Path(os.path.realpath(data_dir))
        canonical.mkdir(parents=True, exist_ok=True)
        lock_path = canonical / ".aavin_data_dir.lock"
        if lock_path.is_symlink():
            raise ActiveOwnerError(f"Refusing symlink lock file {lock_path}")
        self._fd = os.open(str(lock_path), os.O_CREAT | os.O_RDWR, 0o600)
        try:
            fcntl.flock(self._fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as exc:
            os.close(self._fd)
            self._fd = -1
            raise ActiveOwnerError(
                f"Active backend or tool holds {lock_path}: {exc}"
            ) from exc

    def release(self) -> None:
        if self._fd >= 0:
            try:
                fcntl.flock(self._fd, fcntl.LOCK_UN)
            finally:
                os.close(self._fd)
                self._fd = -1

    def __enter__(self) -> "DataDirLockGuard":
        return self

    def __exit__(self, *_args: object) -> None:
        self.release()


def ensure_service_stopped_if_live_dir(data_dir: Path) -> None:
    """Block operations targeting the live service directory while systemd unit runs."""
    if os.environ.get("AAVIN_SKIP_SYSTEMD_CHECK") == "1":
        return
    live_default = Path(os.path.realpath(REPO_ROOT / "web_dashboard"))
    target_canon = Path(os.path.realpath(data_dir))
    if target_canon != live_default and os.environ.get("AAVIN_FORCE_SYSTEMD_CHECK") != "1":
        return
    res = subprocess.run(
        ["systemctl", "is-active", "--quiet", "aavin-vision.service"],
        capture_output=True,
    )
    if res.returncode == 0:
        raise ActiveOwnerError(
            "aavin-vision.service is still active; stop service before database backup or restore"
        )


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while True:
            chunk = f.read(1024 * 1024)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def _fsync_dir(directory: Path) -> None:
    if os.name != "posix":
        return
    fd = os.open(str(directory), os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def _atomic_write_json(path: Path, payload: Dict[str, Any]) -> None:
    tmp = path.with_name(f"{path.name}.tmp")
    data = json.dumps(payload, indent=2, sort_keys=True).encode("utf-8")
    with tmp.open("wb") as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, path)
    _fsync_dir(path.parent)


def _table_columns(conn: sqlite3.Connection, table: str) -> set[str]:
    rows = conn.execute(f"PRAGMA table_info({table})").fetchall()
    return {str(r[1]) for r in rows}


def check_integrity_and_schema(prod_db: Path, outbox_db: Path, target_backend: str = "any") -> None:
    if not prod_db.is_file():
        raise FileNotFoundError(f"Missing production DB: {prod_db}")
    if not outbox_db.is_file():
        raise FileNotFoundError(f"Missing inspection journal DB: {outbox_db}")

    with closing(sqlite3.connect(str(prod_db), timeout=5.0, isolation_level=None)) as conn:
        ic = conn.execute("PRAGMA integrity_check").fetchone()
        if not ic or str(ic[0]).lower() != "ok":
            raise RuntimeError(f"Production DB failed integrity_check: {ic}")
        tables = {str(r[0]) for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()}
        required_prod = {"shifts", "crates", "alerts", "booth_state", "app_settings"}
        missing = required_prod - tables
        if missing:
            raise RuntimeError(f"Production DB missing required tables: {sorted(missing)}")

    with closing(sqlite3.connect(str(outbox_db), timeout=5.0, isolation_level=None)) as conn:
        ic = conn.execute("PRAGMA integrity_check").fetchone()
        if not ic or str(ic[0]).lower() != "ok":
            raise RuntimeError(f"Journal DB failed integrity_check: {ic}")
        tables = {str(r[0]) for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()}
        required_ob = {"pending", "quarantined_pending", "unresolved_exits"}
        missing = required_ob - tables
        if missing:
            raise RuntimeError(f"Journal DB missing required tables: {sorted(missing)}")
        pending_cols = _table_columns(conn, "pending")
        quar_cols = _table_columns(conn, "quarantined_pending")
        for col in ("id", "crate_id", "shift_id", "observed", "record", "width", "height", "bgr"):
            if col not in pending_cols:
                raise RuntimeError(f"Journal pending table missing column {col}")
        if target_backend in ("rust", "python"):
            for tbl_name, cols in (("pending", pending_cols), ("quarantined_pending", quar_cols)):
                if "snap_jpeg" not in cols or "thumb_jpeg" not in cols:
                    raise RuntimeError(
                        f"Journal {tbl_name} missing compact JPEG columns required by target backend '{target_backend}'"
                    )


def _rows_digest(rows: list[tuple[Any, ...]]) -> str:
    h = hashlib.sha256()
    for row in rows:
        h.update(json.dumps(list(row), separators=(",", ":"), sort_keys=True).encode("utf-8"))
        h.update(b"\n")
    return h.hexdigest()


def inspect_pair_state(prod_db: Path, outbox_db: Path) -> Dict[str, Any]:
    """Compute a consistent state summary across all production and journal mutation classes."""
    check_integrity_and_schema(prod_db, outbox_db)

    with closing(sqlite3.connect(str(prod_db), timeout=5.0, isolation_level=None)) as pconn:
        crate_rows = pconn.execute(
            "SELECT id, crate_id, shift_id, created_at, verified_packets, verdict_level FROM crates ORDER BY id ASC"
        ).fetchall()
        shift_rows = pconn.execute(
            "SELECT id, started_at, is_active, total_crates, passed_crates, defect_crates, total_packets, total_liters, total_value_rs, crate_variant_counts, variant_counts FROM shifts ORDER BY id ASC"
        ).fetchall()
        alert_rows = pconn.execute(
            "SELECT id, shift_id, created_at, level, crate_id FROM alerts ORDER BY id ASC"
        ).fetchall()
        booth_rows = pconn.execute(
            "SELECT id, booth_id, name, vehicle_no, requirements_json, loaded_json, updated_at FROM booth_state ORDER BY id ASC"
        ).fetchall()
        setting_rows = pconn.execute(
            "SELECT key, value, updated_at FROM app_settings ORDER BY key ASC"
        ).fetchall()

    with closing(sqlite3.connect(str(outbox_db), timeout=5.0, isolation_level=None)) as oconn:
        pcols = _table_columns(oconn, "pending")
        qcols = _table_columns(oconn, "quarantined_pending")
        p_extra = "length(snap_jpeg), length(thumb_jpeg)" if "snap_jpeg" in pcols else "NULL, NULL"
        q_extra = "length(snap_jpeg), length(thumb_jpeg)" if "snap_jpeg" in qcols else "NULL, NULL"
        pend_rows = oconn.execute(
            f"SELECT id, crate_id, shift_id, observed, width, height, length(bgr), {p_extra} FROM pending ORDER BY id ASC"
        ).fetchall()
        quar_rows = oconn.execute(
            f"SELECT id, crate_id, shift_id, reason, resolved_at, resolution, {q_extra} FROM quarantined_pending ORDER BY id ASC"
        ).fetchall()
        unres_rows = oconn.execute(
            "SELECT id, crate_id, shift_id, reason, created_at, resolved_at FROM unresolved_exits ORDER BY id ASC"
        ).fetchall()

    summary: Dict[str, Any] = {
        "crates": {
            "count": len(crate_rows),
            "max_id": int(crate_rows[-1][0]) if crate_rows else 0,
            "digest": _rows_digest(crate_rows),
        },
        "shifts": {
            "count": len(shift_rows),
            "max_id": int(shift_rows[-1][0]) if shift_rows else 0,
            "digest": _rows_digest(shift_rows),
        },
        "alerts": {
            "count": len(alert_rows),
            "max_id": int(alert_rows[-1][0]) if alert_rows else 0,
            "digest": _rows_digest(alert_rows),
        },
        "booth_state": {
            "count": len(booth_rows),
            "digest": _rows_digest(booth_rows),
        },
        "app_settings": {
            "count": len(setting_rows),
            "digest": _rows_digest(setting_rows),
        },
        "pending": {
            "count": len(pend_rows),
            "max_id": int(pend_rows[-1][0]) if pend_rows else 0,
            "digest": _rows_digest(pend_rows),
        },
        "quarantined_pending": {
            "count": len(quar_rows),
            "unresolved_count": sum(1 for r in quar_rows if r[4] is None),
            "max_id": int(quar_rows[-1][0]) if quar_rows else 0,
            "digest": _rows_digest(quar_rows),
        },
        "unresolved_exits": {
            "count": len(unres_rows),
            "unresolved_count": sum(1 for r in unres_rows if r[5] is None),
            "max_id": int(unres_rows[-1][0]) if unres_rows else 0,
            "digest": _rows_digest(unres_rows),
        },
    }
    summary["pair_digest"] = hashlib.sha256(
        json.dumps(summary, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()
    return summary


def sqlite_consistent_backup(src_db: Path, dst_db: Path) -> None:
    """Create a self-contained SQLite backup via the SQLite Online Backup API."""
    dst_db.parent.mkdir(parents=True, exist_ok=True)
    tmp_dst = dst_db.with_name(f".{dst_db.name}.bak.tmp")
    tmp_dst.unlink(missing_ok=True)
    try:
        with closing(sqlite3.connect(str(src_db), timeout=10.0, isolation_level=None)) as src_conn:
            with closing(sqlite3.connect(str(tmp_dst), timeout=10.0, isolation_level=None)) as dst_conn:
                src_conn.backup(dst_conn)
                dst_conn.execute("PRAGMA journal_mode=DELETE").fetchall()
                ic = dst_conn.execute("PRAGMA integrity_check").fetchone()
                if not ic or str(ic[0]).lower() != "ok":
                    raise RuntimeError(f"Backed-up DB failed integrity check: {ic}")
        with tmp_dst.open("rb") as f:
            os.fsync(f.fileno())
        os.replace(tmp_dst, dst_db)
        _fsync_dir(dst_db.parent)
    finally:
        tmp_dst.unlink(missing_ok=True)


def _checkpoint_live_db_cleanly(db_path: Path) -> None:
    """Checkpoint WAL frames before swapping an offline DB so no stale WAL replays later."""
    with closing(sqlite3.connect(str(db_path), timeout=5.0, isolation_level=None)) as conn:
        conn.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchall()
        conn.execute("PRAGMA journal_mode=DELETE").fetchall()


def create_archive_pair(data_dir: Path, dest_dir: Path, *, require_idle_journal: bool) -> Dict[str, Any]:
    prod_db = data_dir / "aavin_production.db"
    outbox_db = data_dir / "pending_inspections.db"

    pre_state = inspect_pair_state(prod_db, outbox_db)
    if require_idle_journal:
        if pre_state["pending"]["count"] > 0:
            raise RuntimeError(
                f"pending_inspections.db has {pre_state['pending']['count']} pending rows; drain before backup"
            )
        if pre_state["quarantined_pending"]["unresolved_count"] > 0:
            raise RuntimeError("quarantined_pending has unresolved rows; resolve before backup")
        if pre_state["unresolved_exits"]["unresolved_count"] > 0:
            raise RuntimeError("unresolved_exits has unresolved rows; resolve before backup")

    dest_prod = dest_dir / "aavin_production.db"
    dest_outbox = dest_dir / "pending_inspections.db"
    sqlite_consistent_backup(prod_db, dest_prod)
    sqlite_consistent_backup(outbox_db, dest_outbox)

    post_state = inspect_pair_state(prod_db, outbox_db)
    if post_state["pair_digest"] != pre_state["pair_digest"]:
        shutil.rmtree(dest_dir, ignore_errors=True)
        raise RuntimeError(
            "Database state mutated (main or WAL/settings/journal) while creating backup; aborted"
        )

    backup_state = inspect_pair_state(dest_prod, dest_outbox)
    if backup_state["pair_digest"] != pre_state["pair_digest"]:
        shutil.rmtree(dest_dir, ignore_errors=True)
        raise RuntimeError("Backed-up database pair digest mismatch")

    manifest = {
        "schema_version": 2,
        "created_at": datetime.now().astimezone().isoformat(),
        "production_db_sha256": sha256_file(dest_prod),
        "outbox_db_sha256": sha256_file(dest_outbox),
        "max_crate_id": backup_state["crates"]["max_id"],
        "crate_count": backup_state["crates"]["count"],
        "max_shift_id": backup_state["shifts"]["max_id"],
        "pending_count": backup_state["pending"]["count"],
        "state_summary": backup_state,
        "pair_digest": backup_state["pair_digest"],
    }
    _atomic_write_json(dest_dir / "backup_manifest.json", manifest)
    return manifest


def cmd_backup(args: argparse.Namespace) -> int:
    data_dir = Path(args.data_dir)
    backup_root = Path(args.backup_root)
    ensure_service_stopped_if_live_dir(data_dir)
    if (data_dir / ".restore_swap_plan.json").exists():
        raise RuntimeError("Incomplete .restore_swap_plan.json exists; recover first")

    with DataDirLockGuard(data_dir):
        prod_db = data_dir / "aavin_production.db"
        outbox_db = data_dir / "pending_inspections.db"
        pre_state = inspect_pair_state(prod_db, outbox_db)
        if pre_state["pending"]["count"] > 0:
            raise RuntimeError(
                f"pending_inspections.db has {pre_state['pending']['count']} pending rows; drain before backup"
            )
        if pre_state["quarantined_pending"]["unresolved_count"] > 0:
            raise RuntimeError("quarantined_pending has unresolved rows; resolve before backup")
        if pre_state["unresolved_exits"]["unresolved_count"] > 0:
            raise RuntimeError("unresolved_exits has unresolved rows; resolve before backup")

        backup_root.mkdir(parents=True, exist_ok=True)
        dest_dir = backup_root / f"pre_rust_cutover_{datetime.now().strftime('%Y%m%d_%H%M%S')}"
        suffix = 0
        while dest_dir.exists():
            suffix += 1
            dest_dir = backup_root / f"pre_rust_cutover_{datetime.now().strftime('%Y%m%d_%H%M%S')}_{suffix}"
        dest_dir.mkdir(parents=True, exist_ok=True)
        try:
            manifest = create_archive_pair(data_dir, dest_dir, require_idle_journal=True)
        except Exception:
            shutil.rmtree(dest_dir, ignore_errors=True)
            raise
        print(f"Backup written to: {dest_dir} (pair_digest={manifest['pair_digest'][:12]})")
    return 0


def _verify_backup_manifest(backup_dir: Path, target_backend: str) -> Dict[str, Any]:
    manifest_path = backup_dir / "backup_manifest.json"
    bak_prod = backup_dir / "aavin_production.db"
    bak_outbox = backup_dir / "pending_inspections.db"
    if not manifest_path.is_file():
        raise RuntimeError(f"Backup manifest missing in {backup_dir}")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    check_integrity_and_schema(bak_prod, bak_outbox, target_backend=target_backend)

    got_prod_sha = sha256_file(bak_prod)
    got_outbox_sha = sha256_file(bak_outbox)
    if got_prod_sha != manifest.get("production_db_sha256"):
        raise RuntimeError("Backup production DB SHA256 mismatch")
    if got_outbox_sha != manifest.get("outbox_db_sha256"):
        raise RuntimeError("Backup journal DB SHA256 mismatch")

    actual_state = inspect_pair_state(bak_prod, bak_outbox)
    if "pair_digest" in manifest and manifest["pair_digest"] != actual_state["pair_digest"]:
        raise RuntimeError("Backup pair_digest does not match backup DB contents")
    return {"manifest": manifest, "state": actual_state}


def _live_differs_from_backup(live_state: Dict[str, Any], manifest: Dict[str, Any], bak_state: Dict[str, Any]) -> Optional[str]:
    expected_summary = manifest.get("state_summary")
    if isinstance(expected_summary, dict):
        if live_state.get("pair_digest") == expected_summary.get("pair_digest"):
            return None
        diffs = []
        for cls_name in (
            "crates",
            "shifts",
            "alerts",
            "booth_state",
            "app_settings",
            "pending",
            "quarantined_pending",
            "unresolved_exits",
        ):
            if live_state.get(cls_name) != expected_summary.get(cls_name):
                diffs.append(cls_name)
        return ", ".join(diffs) or "pair_digest"
    if live_state != bak_state:
        return "state_summary"
    return None


def _execute_swap_plan(data_dir: Path, plan_path: Path) -> None:
    plan = json.loads(plan_path.read_text(encoding="utf-8"))
    phase = plan.get("phase")
    live_prod = data_dir / "aavin_production.db"
    live_outbox = data_dir / "pending_inspections.db"
    staged_prod = Path(plan["staged_prod"])
    staged_outbox = Path(plan["staged_outbox"])
    stage_dir = Path(plan["stage_dir"])

    if phase == "prepared":
        if not staged_prod.is_file() or sha256_file(staged_prod) != plan["expected_prod_sha256"]:
            raise RuntimeError("Staged production DB missing or corrupt before swap")
        if not staged_outbox.is_file() or sha256_file(staged_outbox) != plan["expected_outbox_sha256"]:
            raise RuntimeError("Staged journal DB missing or corrupt before swap")
        _checkpoint_live_db_cleanly(live_prod)
        _checkpoint_live_db_cleanly(live_outbox)
        os.replace(staged_prod, live_prod)
        plan["phase"] = "prod_swapped"
        _atomic_write_json(plan_path, plan)
        phase = "prod_swapped"
        if os.environ.get("AAVIN_TEST_FAULT") == "after_first_swap":
            raise RuntimeError("Simulated crash after first DB swap (AAVIN_TEST_FAULT=after_first_swap)")

    if phase == "prod_swapped":
        if not staged_outbox.is_file() or sha256_file(staged_outbox) != plan["expected_outbox_sha256"]:
            raise RuntimeError("Staged journal DB missing or corrupt during swap recovery")
        if not live_prod.is_file() or sha256_file(live_prod) != plan["expected_prod_sha256"]:
            raise RuntimeError("Swapped production DB verification failed during swap recovery")
        _checkpoint_live_db_cleanly(live_outbox)
        os.replace(staged_outbox, live_outbox)
        plan["phase"] = "committed"
        _atomic_write_json(plan_path, plan)
        phase = "committed"

    if phase == "committed":
        plan_path.unlink(missing_ok=True)
        shutil.rmtree(stage_dir, ignore_errors=True)
        _fsync_dir(data_dir)
    else:
        raise RuntimeError(f"Unknown swap plan phase: {phase}")


def cmd_restore_backup(args: argparse.Namespace) -> int:
    data_dir = Path(args.data_dir)
    backup_root = Path(args.backup_root)
    backup_dir = Path(args.backup_dir)
    plan_path = data_dir / ".restore_swap_plan.json"

    if not args.confirm_restore:
        raise RuntimeError(
            "Refusing unattended database restore: stop service and pass --confirm-restore"
        )

    ensure_service_stopped_if_live_dir(data_dir)
    with DataDirLockGuard(data_dir):
        if plan_path.exists():
            raise RuntimeError(
                f"Incomplete restore swap plan present at {plan_path}; run --recover-swap first"
            )

        verified = _verify_backup_manifest(backup_dir, target_backend=args.target_backend)
        live_prod = data_dir / "aavin_production.db"
        live_outbox = data_dir / "pending_inspections.db"
        live_state = inspect_pair_state(live_prod, live_outbox)

        diff_classes = _live_differs_from_backup(
            live_state, verified["manifest"], verified["state"]
        )
        if diff_classes and not args.force:
            raise RuntimeError(
                f"Refusing restore without --force: live databases contain changes not in backup ({diff_classes})"
            )

        # Preserve both current databases via SQLite Online Backup BEFORE mutating DATA_DIR
        backup_root.mkdir(parents=True, exist_ok=True)
        pre_archive_dir = backup_root / f"pre_restore_{datetime.now().strftime('%Y%m%d_%H%M%S')}"
        suffix = 0
        while pre_archive_dir.exists():
            suffix += 1
            pre_archive_dir = backup_root / f"pre_restore_{datetime.now().strftime('%Y%m%d_%H%M%S')}_{suffix}"
        pre_archive_dir.mkdir(parents=True, exist_ok=True)
        try:
            create_archive_pair(data_dir, pre_archive_dir, require_idle_journal=False)
        except Exception:
            shutil.rmtree(pre_archive_dir, ignore_errors=True)
            raise

        stage_dir = data_dir / f".restore_stage_{os.getpid()}"
        shutil.rmtree(stage_dir, ignore_errors=True)
        stage_dir.mkdir(parents=True, exist_ok=True)
        staged_prod = stage_dir / "aavin_production.db"
        staged_outbox = stage_dir / "pending_inspections.db"
        sqlite_consistent_backup(backup_dir / "aavin_production.db", staged_prod)
        sqlite_consistent_backup(backup_dir / "pending_inspections.db", staged_outbox)
        check_integrity_and_schema(staged_prod, staged_outbox, target_backend=args.target_backend)

        plan = {
            "schema_version": 1,
            "phase": "prepared",
            "stage_dir": str(stage_dir),
            "staged_prod": str(staged_prod),
            "staged_outbox": str(staged_outbox),
            "expected_prod_sha256": sha256_file(staged_prod),
            "expected_outbox_sha256": sha256_file(staged_outbox),
            "pre_restore_archive": str(pre_archive_dir),
        }
        _atomic_write_json(plan_path, plan)
        _execute_swap_plan(data_dir, plan_path)
        print(f"Restored backup pair from {backup_dir} (archived previous pair to {pre_archive_dir})")
    return 0


def cmd_recover_swap(args: argparse.Namespace) -> int:
    data_dir = Path(args.data_dir)
    plan_path = data_dir / ".restore_swap_plan.json"
    ensure_service_stopped_if_live_dir(data_dir)
    with DataDirLockGuard(data_dir):
        if not plan_path.exists():
            print("No pending restore swap plan to recover.")
            return 0
        _execute_swap_plan(data_dir, plan_path)
        check_integrity_and_schema(
            data_dir / "aavin_production.db",
            data_dir / "pending_inspections.db",
        )
        print("Recovered interrupted restore swap to one coherent database pair.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Aavin offline SQLite backup & swap manager")
    parser.add_argument("--data-dir", required=True)
    parser.add_argument("--backup-root", required=True)
    sub = parser.add_subparsers(dest="cmd", required=True)

    sub.add_parser("backup")

    rst = sub.add_parser("restore-backup")
    rst.add_argument("backup_dir")
    rst.add_argument("--confirm-restore", action="store_true")
    rst.add_argument("--force", action="store_true")
    rst.add_argument("--target-backend", default="any", choices=["any", "rust", "python"])

    sub.add_parser("recover-swap")

    args = parser.parse_args()
    try:
        if args.cmd == "backup":
            return cmd_backup(args)
        if args.cmd == "restore-backup":
            return cmd_restore_backup(args)
        if args.cmd == "recover-swap":
            return cmd_recover_swap(args)
        return 2
    except Exception as exc:
        print(f"[DB BACKUP TOOL ERROR] {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
