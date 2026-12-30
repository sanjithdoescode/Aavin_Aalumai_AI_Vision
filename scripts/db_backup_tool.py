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


def _fsync_tree(root: Path) -> None:
    """Fsync all regular files and directories inside a staged or archived tree."""
    if not root.exists():
        return
    for dirpath, _dirnames, filenames in os.walk(root):
        d = Path(dirpath)
        for name in filenames:
            p = d / name
            if p.is_file() and not p.is_symlink():
                with p.open("rb") as f:
                    os.fsync(f.fileno())
        _fsync_dir(d)


class _ReadOnlyCratesReader:
    """Read-only SQLite crates iterator for staging derived shift logs without mutating the DB."""

    def __init__(self, db_path: Path) -> None:
        self._db_path = db_path

    def stream_shift_crates_for_csv(self, shift_id: Optional[int] = None):
        uri = f"{self._db_path.resolve().as_uri()}?mode=ro"
        with closing(sqlite3.connect(uri, uri=True, timeout=5.0)) as conn:
            conn.row_factory = sqlite3.Row
            high = conn.execute("SELECT MAX(id) FROM crates").fetchone()[0] or 0
            last = 0
            while last < high:
                query = "SELECT * FROM crates WHERE id > ? AND id <= ?"
                args: list[Any] = [last, high]
                if shift_id is not None:
                    query += " AND shift_id = ?"
                    args.append(int(shift_id))
                rows = conn.execute(query + " ORDER BY id LIMIT 512", args).fetchall()
                if not rows:
                    break
                for row in rows:
                    last = row["id"]
                    yield dict(row)


def _stage_derived_logs(staged_prod: Path, staged_logs: Path) -> None:
    web_dir = str(REPO_ROOT / "web_dashboard")
    if web_dir not in sys.path:
        sys.path.insert(0, web_dir)
    import shift_logs

    staged_logs.mkdir(parents=True, exist_ok=True)
    shift_logs.sync_db_crates_to_folders(staged_logs, _ReadOnlyCratesReader(staged_prod))
    _fsync_tree(staged_logs)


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


def _summarize(rows, *, legacy=False, has_id=True, resolved=None):
    """Digest the ordered cursor in one pass, retaining only one evidence row."""
    result = {"count": 0}
    if has_id:
        result["max_id"] = 0
    if resolved is not None:
        result["unresolved_count"] = 0
    h = hashlib.sha256()
    for row in rows:
        result["count"] += 1
        if has_id:
            result["max_id"] = int(row[0])
        if resolved is not None and row[resolved] is None:
            result["unresolved_count"] += 1
        if legacy:
            h.update(json.dumps(list(row), separators=(",", ":"), sort_keys=True).encode("utf-8"))
            h.update(b"\n")
            continue
        encoded = []
        for cell in row:
            if isinstance(cell, (bytes, bytearray, memoryview)):
                raw = bytes(cell)
                encoded.append(["bytes", len(raw), hashlib.sha256(raw).hexdigest()])
            elif cell is None:
                encoded.append(["null", None])
            elif isinstance(cell, bool):
                encoded.append(["bool", cell])
            elif isinstance(cell, int):
                encoded.append(["int", cell])
            elif isinstance(cell, float):
                encoded.append(["float", repr(cell)])
            else:
                encoded.append(["str", str(cell)])
        h.update(json.dumps(encoded, separators=(",", ":")).encode("utf-8"))
        h.update(b"\n")
    result["digest"] = h.hexdigest()
    return result


def inspect_pair_state(prod_db: Path, outbox_db: Path) -> Dict[str, Any]:
    """Compute a complete state summary across all business columns and evidence blobs."""
    check_integrity_and_schema(prod_db, outbox_db)

    summary = {}
    with closing(sqlite3.connect(str(prod_db), timeout=5.0, isolation_level=None)) as pconn:
        summary["crates"] = _summarize(pconn.execute(
            "SELECT id, crate_id, shift_id, created_at, timestamp_str, "
            "dominant_id, dominant_name, raw_optical_packets, verified_packets, "
            "expected_packets, total_liters, total_value_rs, is_compensated, "
            "overlap_note, verdict, verdict_level, breakdown_json, "
            "snapshot_url, thumbnail_url "
            "FROM crates ORDER BY id ASC"
        ))
        summary["shifts"] = _summarize(pconn.execute(
            "SELECT id, started_at, is_active, total_crates, passed_crates, defect_crates, total_packets, total_liters, total_value_rs, crate_variant_counts, variant_counts FROM shifts ORDER BY id ASC"
        ))
        summary["alerts"] = _summarize(pconn.execute(
            "SELECT id, shift_id, created_at, timestamp_str, message, level, crate_id FROM alerts ORDER BY id ASC"
        ))
        summary["booth_state"] = _summarize(pconn.execute(
            "SELECT id, booth_id, name, vehicle_no, requirements_json, loaded_json, updated_at FROM booth_state ORDER BY id ASC"
        ), has_id=False)
        summary["app_settings"] = _summarize(pconn.execute(
            "SELECT key, value, updated_at FROM app_settings ORDER BY key ASC"
        ), has_id=False)

    with closing(sqlite3.connect(str(outbox_db), timeout=5.0, isolation_level=None)) as oconn:
        pcols = _table_columns(oconn, "pending")
        qcols = _table_columns(oconn, "quarantined_pending")
        p_extra = "snap_jpeg, thumb_jpeg" if "snap_jpeg" in pcols and "thumb_jpeg" in pcols else "NULL, NULL"
        q_extra = "snap_jpeg, thumb_jpeg" if "snap_jpeg" in qcols and "thumb_jpeg" in qcols else "NULL, NULL"
        summary["pending"] = _summarize(oconn.execute(
            f"SELECT id, crate_id, shift_id, observed, record, width, height, bgr, {p_extra} FROM pending ORDER BY id ASC"
        ))
        summary["quarantined_pending"] = _summarize(oconn.execute(
            f"SELECT id, crate_id, shift_id, observed, raw_record, width, height, bgr, {q_extra}, reason, quarantined_at, resolved_at, resolution FROM quarantined_pending ORDER BY id ASC"
        ), resolved=12)
        summary["unresolved_exits"] = _summarize(oconn.execute(
            "SELECT id, crate_id, shift_id, observed, record, reason, created_at, resolved_at FROM unresolved_exits ORDER BY id ASC"
        ), resolved=7)

        if _table_columns(oconn, "fallback_evidence_v1"):
            evidence = _summarize(oconn.execute(
                "SELECT * FROM fallback_evidence_v1 ORDER BY crate_id"), has_id=False)
            if evidence["count"]:
                summary["fallback_evidence"] = evidence
    summary["pair_digest"] = hashlib.sha256(
        json.dumps(summary, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()
    return summary


def _inspect_pair_state_v2(prod_db: Path, outbox_db: Path) -> Dict[str, Any]:
    """Legacy schema_version=2 summary check for validating pre-upgrade backups."""
    summary = {}
    with closing(sqlite3.connect(str(prod_db), timeout=5.0, isolation_level=None)) as pconn:
        summary["crates"] = _summarize(pconn.execute(
            "SELECT id, crate_id, shift_id, created_at, verified_packets, verdict_level FROM crates ORDER BY id ASC"
        ), legacy=True)
        summary["shifts"] = _summarize(pconn.execute(
            "SELECT id, started_at, is_active, total_crates, passed_crates, defect_crates, total_packets, total_liters, total_value_rs, crate_variant_counts, variant_counts FROM shifts ORDER BY id ASC"
        ), legacy=True)
        summary["alerts"] = _summarize(pconn.execute(
            "SELECT id, shift_id, created_at, level, crate_id FROM alerts ORDER BY id ASC"
        ), legacy=True)
        summary["booth_state"] = _summarize(pconn.execute(
            "SELECT id, booth_id, name, vehicle_no, requirements_json, loaded_json, updated_at FROM booth_state ORDER BY id ASC"
        ), legacy=True, has_id=False)
        summary["app_settings"] = _summarize(pconn.execute(
            "SELECT key, value, updated_at FROM app_settings ORDER BY key ASC"
        ), legacy=True, has_id=False)

    with closing(sqlite3.connect(str(outbox_db), timeout=5.0, isolation_level=None)) as oconn:
        pcols = _table_columns(oconn, "pending")
        qcols = _table_columns(oconn, "quarantined_pending")
        p_extra = "length(snap_jpeg), length(thumb_jpeg)" if "snap_jpeg" in pcols else "NULL, NULL"
        q_extra = "length(snap_jpeg), length(thumb_jpeg)" if "snap_jpeg" in qcols else "NULL, NULL"
        summary["pending"] = _summarize(oconn.execute(
            f"SELECT id, crate_id, shift_id, observed, width, height, length(bgr), {p_extra} FROM pending ORDER BY id ASC"
        ), legacy=True)
        summary["quarantined_pending"] = _summarize(oconn.execute(
            f"SELECT id, crate_id, shift_id, reason, resolved_at, resolution, {q_extra} FROM quarantined_pending ORDER BY id ASC"
        ), legacy=True, resolved=4)
        summary["unresolved_exits"] = _summarize(oconn.execute(
            "SELECT id, crate_id, shift_id, reason, created_at, resolved_at FROM unresolved_exits ORDER BY id ASC"
        ), legacy=True, resolved=5)

    summary["pair_digest"] = hashlib.sha256(
        json.dumps(summary, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()
    return summary


def inspect_unresolved_jsonl(data_dir: Path, prod_db: Path, outbox_db: Path) -> Dict[str, Any]:
    """Inspect emergency unresolved_exits.jsonl for unaccounted or corrupt records."""
    jsonl_path = data_dir / "unresolved_exits.jsonl"
    if not os.path.lexists(jsonl_path):
        return {"exists": False, "unaccounted_count": 0, "corrupt_count": 0, "total_lines": 0}
    if jsonl_path.is_symlink() or not jsonl_path.is_file():
        raise RuntimeError(f"Refusing non-regular unresolved fallback file: {jsonl_path}")

    counts = {"exists": True, "total_lines": 0, "corrupt_count": 0, "unaccounted_count": 0}
    with closing(sqlite3.connect(prod_db)) as prod, closing(sqlite3.connect(outbox_db)) as outbox, jsonl_path.open("rb") as lines:
        prod.execute("CREATE TEMP TABLE ids (id TEXT PRIMARY KEY)")
        for raw in lines:
            if not raw.strip():
                continue
            counts["total_lines"] += 1
            try:
                record = json.loads(raw)
                cid = record.get("crate_id") if isinstance(record, dict) else None
                if not isinstance(cid, str) or not cid:
                    raise ValueError("missing crate_id")
                prod.execute("INSERT OR IGNORE INTO ids VALUES (?)", (cid,))
            except (ValueError, UnicodeError, RecursionError):
                counts["corrupt_count"] += 1
        rows = prod.execute("SELECT id FROM ids WHERE NOT EXISTS(SELECT 1 FROM crates WHERE crate_id=ids.id)")
        while batch := rows.fetchmany(400):
            missing = {row[0] for row in batch}
            for table in ("pending", "quarantined_pending", "unresolved_exits"):
                if not missing:
                    break
                marks = ",".join("?" for _ in missing)
                missing.difference_update(r[0] for r in outbox.execute(
                    f"SELECT crate_id FROM {table} WHERE crate_id IN ({marks})", tuple(missing)))
            counts["unaccounted_count"] += len(missing)
    return counts


def _sidecar(path: Path):
    if not os.path.lexists(path):
        return None
    if path.is_symlink() or not path.is_file():
        raise RuntimeError("Expected a regular fallback journal")
    return {"bytes": path.stat().st_size, "sha256": sha256_file(path)}


def _require_drained_admissions(data_dir):
    if any((data_dir / "admission").glob("*.exit")):
        raise RuntimeError("Unfinished admissions. Restart and drain before backup or restore.")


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
    _require_drained_admissions(data_dir)
    prod_db = data_dir / "aavin_production.db"
    outbox_db = data_dir / "pending_inspections.db"

    pre_state = inspect_pair_state(prod_db, outbox_db)
    jsonl_state = inspect_unresolved_jsonl(data_dir, prod_db, outbox_db)
    if require_idle_journal:
        if pre_state["pending"]["count"] > 0:
            raise RuntimeError(
                f"pending_inspections.db has {pre_state['pending']['count']} pending rows; drain before backup"
            )
        if pre_state["quarantined_pending"]["unresolved_count"] > 0:
            raise RuntimeError("quarantined_pending has unresolved rows; resolve before backup")
        if pre_state["unresolved_exits"]["unresolved_count"] > 0:
            raise RuntimeError("unresolved_exits has unresolved rows; resolve before backup")
        if jsonl_state["unaccounted_count"] > 0 or jsonl_state["corrupt_count"] > 0:
            raise RuntimeError(
                "unresolved_exits.jsonl has unaccounted fallback exits; restart/reconcile before backup"
            )

    dest_prod = dest_dir / "aavin_production.db"
    dest_outbox = dest_dir / "pending_inspections.db"
    sqlite_consistent_backup(prod_db, dest_prod)
    sqlite_consistent_backup(outbox_db, dest_outbox)
    if jsonl_state["exists"]:
        dst_jsonl = dest_dir / "unresolved_exits.jsonl"
        shutil.copyfile(data_dir / "unresolved_exits.jsonl", dst_jsonl)
        with dst_jsonl.open("rb") as f:
            os.fsync(f.fileno())
        _fsync_dir(dest_dir)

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
        "schema_version": 4,
        "fallback": _sidecar(dest_dir / "unresolved_exits.jsonl"),
        "fallback_counts": jsonl_state,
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
    if manifest["fallback"] != _sidecar(data_dir / "unresolved_exits.jsonl"):
        raise RuntimeError("Fallback journal changed during backup")
    _atomic_write_json(dest_dir / "backup_manifest.json", manifest)
    return manifest


def cmd_backup(args: argparse.Namespace) -> int:
    data_dir = Path(args.data_dir).resolve()
    backup_root = Path(args.backup_root)
    ensure_service_stopped_if_live_dir(data_dir)
    if (data_dir / ".restore_swap_plan.json").exists():
        raise RuntimeError("Incomplete .restore_swap_plan.json exists; recover first")

    with DataDirLockGuard(data_dir):
        _require_drained_admissions(data_dir)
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
        jsonl_state = inspect_unresolved_jsonl(data_dir, prod_db, outbox_db)
        if jsonl_state["unaccounted_count"] > 0 or jsonl_state["corrupt_count"] > 0:
            raise RuntimeError(
                "unresolved_exits.jsonl has unaccounted fallback exits; restart/reconcile before backup"
            )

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
    schema_ver = int(manifest.get("schema_version") or 2)
    sidecar = _sidecar(backup_dir / "unresolved_exits.jsonl")
    if schema_ver < 4 and sidecar is not None:
        raise RuntimeError("Legacy backup has an unmanifested fallback file. Preserve and reconcile separately.")
    if schema_ver >= 4 and ("fallback" not in manifest or sidecar != manifest["fallback"]):
        raise RuntimeError("Backup fallback file mismatch")
    expected_digest_state = actual_state if schema_ver >= 3 else _inspect_pair_state_v2(bak_prod, bak_outbox)
    if "pair_digest" in manifest and manifest["pair_digest"] != expected_digest_state["pair_digest"]:
        raise RuntimeError("Backup pair_digest does not match backup DB contents")
    return {"manifest": manifest, "state": actual_state}


def _live_differs_from_backup(
    live_state: Dict[str, Any],
    manifest: Dict[str, Any],
    bak_state: Dict[str, Any],
    jsonl_state: Optional[Dict[str, Any]] = None,
) -> Optional[str]:
    schema_ver = int(manifest.get("schema_version") or 2)
    expected_summary = manifest.get("state_summary") if schema_ver >= 3 else bak_state
    diffs = []
    if isinstance(expected_summary, dict):
        if live_state.get("pair_digest") != expected_summary.get("pair_digest"):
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
            if not diffs:
                diffs.append("pair_digest")
    elif live_state != bak_state:
        diffs.append("state_summary")
    if jsonl_state and (jsonl_state.get("unaccounted_count", 0) > 0 or jsonl_state.get("corrupt_count", 0) > 0):
        diffs.append("unresolved_exits_jsonl")
    return ", ".join(diffs) if diffs else None


def _execute_swap_plan(data_dir: Path, plan_path: Path) -> None:
    plan = json.loads(plan_path.read_text(encoding="utf-8"))
    phase = plan.get("phase")
    if phase not in ("prepared", "prod_swapped", "committed"):
        raise RuntimeError(f"Unknown swap plan phase: {phase}")

    live_prod = data_dir / "aavin_production.db"
    live_outbox = data_dir / "pending_inspections.db"
    stage_name = Path(plan["stage_dir"]).name
    if not stage_name.startswith(".restore_stage_") or not stage_name.removeprefix(".restore_stage_").isdigit():
        raise RuntimeError("Inconsistent restore swap state, invalid stage name")
    stage_dir = data_dir.resolve() / stage_name
    if stage_dir.is_symlink():
        raise RuntimeError("Invalid restore stage directory")
    staged_prod = stage_dir / live_prod.name
    staged_outbox = stage_dir / live_outbox.name
    expected = plan.get("fallback")
    staged_journal = stage_dir / "unresolved_exits.jsonl"
    live_journal = data_dir / staged_journal.name
    if expected is not None and _sidecar(staged_journal) != expected and not (
        phase in ("prod_swapped", "committed") and _sidecar(live_journal) == expected
    ):
        raise RuntimeError("Fallback journal missing or damaged, retaining swap plan")
    exp_prod = plan.get("expected_prod_sha256")
    exp_outbox = plan.get("expected_outbox_sha256")
    target_backend = str(plan.get("target_backend") or "any")
    fault = os.environ.get("AAVIN_TEST_FAULT", "")

    staged_prod_ok = staged_prod.is_file() and sha256_file(staged_prod) == exp_prod
    staged_outbox_ok = staged_outbox.is_file() and sha256_file(staged_outbox) == exp_outbox
    live_prod_ok = live_prod.is_file() and sha256_file(live_prod) == exp_prod
    live_outbox_ok = live_outbox.is_file() and sha256_file(live_outbox) == exp_outbox

    if phase == "prepared" and staged_prod_ok and staged_outbox_ok:
        if fault == "before_first_swap":
            raise RuntimeError("Simulated crash before first DB swap (AAVIN_TEST_FAULT=before_first_swap)")
        if live_prod.exists():
            _checkpoint_live_db_cleanly(live_prod)
        if live_outbox.exists():
            _checkpoint_live_db_cleanly(live_outbox)
        os.replace(staged_prod, live_prod)
        _fsync_dir(data_dir)
        if fault == "after_first_swap_before_plan":
            raise RuntimeError("Simulated crash after first DB swap before plan update")
        plan["phase"] = "prod_swapped"
        _atomic_write_json(plan_path, plan)
        phase = "prod_swapped"
        staged_prod_ok = False
        live_prod_ok = True
        if fault == "after_first_swap":
            raise RuntimeError("Simulated crash after first DB swap (AAVIN_TEST_FAULT=after_first_swap)")

    if phase in ("prepared", "prod_swapped") and not staged_prod.exists() and live_prod_ok and staged_outbox_ok:
        if phase != "prod_swapped":
            plan["phase"] = "prod_swapped"
            _atomic_write_json(plan_path, plan)
            phase = "prod_swapped"
        if live_outbox.exists():
            _checkpoint_live_db_cleanly(live_outbox)
        os.replace(staged_outbox, live_outbox)
        _fsync_dir(data_dir)
        if fault == "after_second_swap_before_plan":
            raise RuntimeError("Simulated crash after second DB swap before plan update")
        plan["phase"] = "committed"
        _atomic_write_json(plan_path, plan)
        phase = "committed"
        staged_outbox_ok = False
        live_outbox_ok = True
        if fault == "after_committed_before_cleanup":
            raise RuntimeError("Simulated crash after committed plan before cleanup")

    if (
        phase in ("prod_swapped", "committed")
        and not staged_prod.exists()
        and not staged_outbox.exists()
        and live_prod_ok
        and live_outbox_ok
    ):
        if phase != "committed":
            plan["phase"] = "committed"
            _atomic_write_json(plan_path, plan)
        check_integrity_and_schema(live_prod, live_outbox, target_backend=target_backend)
        if expected is not None:
            if staged_journal.exists():
                os.replace(staged_journal, live_journal)
            _fsync_dir(data_dir)
            if _sidecar(live_journal) != expected:
                raise RuntimeError("Fallback installation incomplete")
        elif plan.get("clear_unresolved_jsonl"):
            live_journal.unlink(missing_ok=True)
        _fsync_dir(data_dir)
        if fault == "after_fallback_install":
            raise RuntimeError("Simulated interruption after journal installation")
        if plan.get("replace_logs"):
            live_logs = data_dir / "logs"
            staged_logs = stage_dir / "logs"
            old_logs = stage_dir / "old_logs"
            if live_logs.is_symlink():
                raise RuntimeError(f"Refusing symlink logs directory: {live_logs}")
            if staged_logs.exists():
                if live_logs.exists():
                    if old_logs.exists():
                        shutil.rmtree(old_logs)
                    os.replace(live_logs, old_logs)
                    _fsync_dir(data_dir)
                    if fault == "after_logs_old_moved":
                        raise RuntimeError("Simulated interruption after moving previous logs aside")
                os.replace(staged_logs, live_logs)
                _fsync_dir(data_dir)
        plan_path.unlink(missing_ok=True)
        shutil.rmtree(stage_dir, ignore_errors=True)
        _fsync_dir(data_dir)
        return

    raise RuntimeError(
        f"Inconsistent restore swap state (phase={phase}, "
        f"staged_prod_exists={staged_prod.exists()}, staged_prod_ok={staged_prod_ok}, "
        f"live_prod_ok={live_prod_ok}, staged_outbox_exists={staged_outbox.exists()}, "
        f"staged_outbox_ok={staged_outbox_ok}, live_outbox_ok={live_outbox_ok})"
    )


def cmd_restore_backup(args: argparse.Namespace) -> int:
    data_dir = Path(args.data_dir).resolve()
    backup_root = Path(args.backup_root)
    backup_dir = Path(args.backup_dir)
    plan_path = data_dir / ".restore_swap_plan.json"

    if not args.confirm_restore:
        raise RuntimeError(
            "Refusing unattended database restore: stop service and pass --confirm-restore"
        )

    ensure_service_stopped_if_live_dir(data_dir)
    with DataDirLockGuard(data_dir):
        _require_drained_admissions(data_dir)
        if plan_path.exists():
            raise RuntimeError(
                f"Incomplete restore swap plan present at {plan_path}; run --recover-swap first"
            )

        verified = _verify_backup_manifest(backup_dir, target_backend=args.target_backend)
        live_prod = data_dir / "aavin_production.db"
        live_outbox = data_dir / "pending_inspections.db"
        live_state = inspect_pair_state(live_prod, live_outbox)
        jsonl_state = inspect_unresolved_jsonl(data_dir, live_prod, live_outbox)

        diff_classes = _live_differs_from_backup(
            live_state, verified["manifest"], verified["state"], jsonl_state=jsonl_state
        )
        if diff_classes and not args.force:
            raise RuntimeError(
                f"Refusing restore without --force: live databases contain changes not in backup ({diff_classes})"
            )

        # Preserve both current databases via SQLite Online Backup BEFORE mutating DATA_DIR
        live_logs = data_dir / "logs"
        if live_logs.is_symlink():
            raise RuntimeError(f"Refusing symlink logs directory: {live_logs}")
        backup_root.mkdir(parents=True, exist_ok=True)
        pre_archive_dir = backup_root / f"pre_restore_{datetime.now().strftime('%Y%m%d_%H%M%S')}"
        suffix = 0
        while pre_archive_dir.exists():
            suffix += 1
            pre_archive_dir = backup_root / f"pre_restore_{datetime.now().strftime('%Y%m%d_%H%M%S')}_{suffix}"
        pre_archive_dir.mkdir(parents=True, exist_ok=True)
        try:
            create_archive_pair(data_dir, pre_archive_dir, require_idle_journal=False)
            if live_logs.is_dir():
                archived_logs = pre_archive_dir / "logs"
                shutil.copytree(live_logs, archived_logs, symlinks=True)
                _fsync_tree(archived_logs)
                _fsync_dir(pre_archive_dir)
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

        staged_logs = stage_dir / "logs"
        _stage_derived_logs(staged_prod, staged_logs)

        fallback = verified["manifest"].get("fallback")
        if fallback is not None:
            journal = stage_dir / "unresolved_exits.jsonl"
            shutil.copyfile(backup_dir / journal.name, journal)
            with journal.open("rb") as stream:
                os.fsync(stream.fileno())
            if _sidecar(journal) != fallback:
                raise RuntimeError("Staged fallback mismatch")
        _fsync_dir(stage_dir)
        plan = {
            "schema_version": 3,
            "fallback": fallback,
            "replace_logs": True,
            "phase": "prepared",
            "target_backend": args.target_backend,
            "clear_unresolved_jsonl": bool(jsonl_state.get("exists")),
            "stage_dir": stage_dir.name,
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
    data_dir = Path(args.data_dir).resolve()
    plan_path = data_dir / ".restore_swap_plan.json"
    ensure_service_stopped_if_live_dir(data_dir)
    with DataDirLockGuard(data_dir):
        _require_drained_admissions(data_dir)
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


def cmd_verify_backup(args: argparse.Namespace) -> int:
    backup_dir = Path(args.backup_dir)
    verified = _verify_backup_manifest(backup_dir, target_backend=args.target_backend)
    manifest = verified["manifest"]
    print(f"Verified backup: {backup_dir} (pair_digest={manifest.get('pair_digest', '')[:12]})")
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

    vfy = sub.add_parser("verify-backup")
    vfy.add_argument("backup_dir")
    vfy.add_argument("--target-backend", default="any", choices=["any", "rust", "python"])

    sub.add_parser("recover-swap")

    args = parser.parse_args()
    try:
        if args.cmd == "backup":
            return cmd_backup(args)
        if args.cmd == "restore-backup":
            return cmd_restore_backup(args)
        if args.cmd == "verify-backup":
            return cmd_verify_backup(args)
        if args.cmd == "recover-swap":
            return cmd_recover_swap(args)
        return 2
    except Exception as exc:
        print(f"[DB BACKUP TOOL ERROR] {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
