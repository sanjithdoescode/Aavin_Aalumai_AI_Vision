"""Thread-safe SQLite (WAL mode) persistence layer for Aavin Vision AI."""

from __future__ import annotations

from contextlib import closing
from dataclasses import dataclass
from datetime import datetime
import fcntl
import json
import math
import os
from pathlib import Path
import re
import sqlite3
import threading
import time
from typing import Any, Dict, Iterator, List, Optional

DATA_DIR_LOCK_FILENAME = ".aavin_data_dir.lock"
MAX_JPEG_BYTES = 16 * 1024 * 1024


@dataclass(frozen=True)
class CompressedJpegPayload:
    snap_jpeg: bytes
    thumb_jpeg: bytes


class DataDirLock:
    """Exclusive OS flock guard on `<canonical_data_dir>/.aavin_data_dir.lock`."""

    def __init__(self, fd: int, lock_path: Path):
        self.fd: Optional[int] = fd
        self.lock_path = lock_path

    @classmethod
    def acquire(cls, directory: Path) -> "DataDirLock":
        target = Path(directory)
        target.mkdir(parents=True, exist_ok=True)
        canonical = target.resolve()
        lock_path = canonical / DATA_DIR_LOCK_FILENAME
        fd = os.open(str(lock_path), os.O_RDWR | os.O_CREAT, 0o644)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            os.ftruncate(fd, 0)
            os.write(fd, f"pid={os.getpid()}\n".encode("utf-8"))
        except OSError as exc:
            os.close(fd)
            raise RuntimeError(
                f"Another backend process already owns data directory {canonical}"
            ) from exc
        return cls(fd, lock_path)

    def release(self) -> None:
        fd = self.fd
        if fd is not None:
            self.fd = None
            try:
                fcntl.flock(fd, fcntl.LOCK_UN)
            except OSError:
                pass
            try:
                os.close(fd)
            except OSError:
                pass

    def __del__(self):
        self.release()


class ProductionDB:
    """SQLite WAL-mode store for shift KPIs, crate audit records, alerts, and booth state."""

    def __init__(self, db_path: Path):
        self.db_path = Path(db_path)
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self._lock = threading.RLock()
        self.last_write_ms: float = 0.0
        self._init_schema()

    def _connect(self) -> sqlite3.Connection:
        conn = sqlite3.connect(str(self.db_path), timeout=10.0, check_same_thread=False)
        conn.row_factory = sqlite3.Row
        conn.execute("PRAGMA journal_mode=WAL;")
        # Commit the production WAL before acknowledging the separate outbox.
        conn.execute("PRAGMA synchronous=FULL;")
        conn.execute("PRAGMA busy_timeout=5000;")
        return conn

    def _init_schema(self) -> None:
        with self._lock, closing(self._connect()) as conn, conn:
            conn.executescript(
                    """
                    CREATE TABLE IF NOT EXISTS shifts (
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

                    CREATE TABLE IF NOT EXISTS crates (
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
                    CREATE INDEX IF NOT EXISTS idx_crates_shift_id ON crates(shift_id, id DESC);
                    CREATE INDEX IF NOT EXISTS idx_crates_crate_id_created ON crates(crate_id, created_at);
                    CREATE TRIGGER IF NOT EXISTS trg_crates_unique_new_id
                    BEFORE INSERT ON crates
                    WHEN EXISTS (SELECT 1 FROM crates WHERE crate_id = NEW.crate_id)
                    BEGIN
                        SELECT RAISE(ABORT, 'UNIQUE constraint failed: crates.crate_id');
                    END;

                    CREATE TABLE IF NOT EXISTS alerts (
                        id INTEGER PRIMARY KEY AUTOINCREMENT,
                        shift_id INTEGER NOT NULL,
                        created_at TEXT NOT NULL,
                        timestamp_str TEXT NOT NULL,
                        message TEXT NOT NULL,
                        level TEXT NOT NULL,
                        crate_id TEXT
                    );
                    CREATE INDEX IF NOT EXISTS idx_alerts_shift_id ON alerts(shift_id, id DESC);

                    CREATE TABLE IF NOT EXISTS booth_state (
                        id INTEGER PRIMARY KEY CHECK (id = 1),
                        booth_id TEXT NOT NULL,
                        name TEXT NOT NULL,
                        vehicle_no TEXT NOT NULL,
                        requirements_json TEXT NOT NULL,
                        loaded_json TEXT NOT NULL,
                        updated_at TEXT NOT NULL
                    );

                    CREATE TABLE IF NOT EXISTS app_settings (
                        key TEXT PRIMARY KEY,
                        value TEXT NOT NULL,
                        updated_at TEXT NOT NULL
                    );
                    """
            )

    def get_or_create_active_shift(
        self,
        default_crate_variants: Dict[str, int],
        default_variants: Dict[str, int],
    ) -> Dict[str, Any]:
        with self._lock, closing(self._connect()) as conn, conn:
            row = conn.execute(
                "SELECT * FROM shifts WHERE is_active = 1 ORDER BY id DESC LIMIT 1"
            ).fetchone()
            if row is not None:
                return {
                    "shift_id": int(row["id"]),
                    "started_at": row["started_at"],
                    "total_crates": int(row["total_crates"]),
                    "passed_crates": int(row["passed_crates"]),
                    "defect_crates": int(row["defect_crates"]),
                    "total_packets": int(row["total_packets"]),
                    "total_liters": float(row["total_liters"]),
                    "total_value_rs": float(row["total_value_rs"]),
                    "crate_variant_counts": json.loads(row["crate_variant_counts"] or "{}"),
                    "variant_counts": json.loads(row["variant_counts"] or "{}"),
                }

            now_iso = datetime.now().isoformat()
            cur = conn.execute(
                """
                INSERT INTO shifts (
                    started_at, is_active, crate_variant_counts, variant_counts
                ) VALUES (?, 1, ?, ?)
                """,
                (now_iso, json.dumps(default_crate_variants), json.dumps(default_variants)),
            )
            return {
                "shift_id": int(cur.lastrowid),
                "started_at": now_iso,
                "total_crates": 0,
                "passed_crates": 0,
                "defect_crates": 0,
                "total_packets": 0,
                "total_liters": 0.0,
                "total_value_rs": 0.0,
                "crate_variant_counts": dict(default_crate_variants),
                "variant_counts": dict(default_variants),
            }

    def start_new_shift(
        self,
        default_crate_variants: Dict[str, int],
        default_variants: Dict[str, int],
    ) -> Dict[str, Any]:
        with self._lock, closing(self._connect()) as conn:
            conn.execute("BEGIN IMMEDIATE")
            try:
                conn.execute("UPDATE shifts SET is_active = 0 WHERE is_active = 1")
                now_iso = datetime.now().isoformat()
                cur = conn.execute(
                    """
                    INSERT INTO shifts (
                        started_at, is_active, crate_variant_counts, variant_counts
                    ) VALUES (?, 1, ?, ?)
                    """,
                    (now_iso, json.dumps(default_crate_variants), json.dumps(default_variants)),
                )
                conn.commit()
            except Exception:
                conn.rollback()
                raise
            return {
                "shift_id": int(cur.lastrowid),
                "started_at": now_iso,
                "total_crates": 0,
                "passed_crates": 0,
                "defect_crates": 0,
                "total_packets": 0,
                "total_liters": 0.0,
                "total_value_rs": 0.0,
                "crate_variant_counts": dict(default_crate_variants),
                "variant_counts": dict(default_variants),
            }

    def update_shift_totals(
        self,
        shift_id: int,
        total_crates: int,
        passed_crates: int,
        defect_crates: int,
        total_packets: int,
        total_liters: float,
        total_value_rs: float,
        crate_variant_counts: Dict[str, int],
        variant_counts: Dict[str, int],
    ) -> None:
        started_at = time.perf_counter()
        with self._lock, closing(self._connect()) as conn, conn:
            changed = self._update_shift_totals(
                conn, shift_id, total_crates, passed_crates, defect_crates, total_packets,
                total_liters, total_value_rs, crate_variant_counts, variant_counts,
            )
            if changed != 1:
                raise sqlite3.IntegrityError(f"Shift {shift_id} is inactive or no longer exists")
        self.last_write_ms = round((time.perf_counter() - started_at) * 1000, 2)

    @staticmethod
    def _update_shift_totals(
        conn, shift_id, total_crates, passed_crates, defect_crates, total_packets,
        total_liters, total_value_rs, crate_variant_counts, variant_counts,
    ):
        return conn.execute(
            """
            UPDATE shifts
            SET total_crates = ?, passed_crates = ?, defect_crates = ?,
                total_packets = ?, total_liters = ?, total_value_rs = ?,
                crate_variant_counts = ?, variant_counts = ?
            WHERE id = ? AND is_active = 1
            """,
            (
                int(total_crates),
                int(passed_crates),
                int(defect_crates),
                int(total_packets),
                float(total_liters),
                float(total_value_rs),
                json.dumps(crate_variant_counts),
                json.dumps(variant_counts),
                int(shift_id),
            ),
        ).rowcount

    def insert_crate(self, shift_id: int, crate_record: Dict[str, Any]) -> None:
        started_at = time.perf_counter()
        with self._lock, closing(self._connect()) as conn, conn:
            self._insert_crate(conn, shift_id, crate_record)
        self.last_write_ms = round((time.perf_counter() - started_at) * 1000, 2)

    @staticmethod
    def _insert_crate(conn, shift_id, crate_record, observed=None):
        now_iso = (observed or datetime.now()).strftime("%Y-%m-%d %H:%M:%S")
        conn.execute(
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
            (
                int(shift_id),
                str(crate_record["crate_id"]),
                now_iso,
                str(crate_record["timestamp"]),
                str(crate_record["dominant_id"]),
                str(crate_record["dominant_name"]),
                int(crate_record.get("raw_optical_packets", 0)),
                int(crate_record.get("verified_packets", 0)),
                int(crate_record.get("expected_packets", 24)),
                float(crate_record.get("total_liters", 0.0)),
                float(crate_record.get("total_value_rs", 0.0)),
                1 if crate_record.get("is_compensated") else 0,
                str(crate_record.get("overlap_note", "")),
                str(crate_record.get("verdict", "")),
                str(crate_record.get("verdict_level", "normal")),
                json.dumps(crate_record.get("breakdown", {})),
                str(crate_record.get("snapshot_url", "")),
                str(crate_record.get("thumbnail_url", "")),
            ),
        )

    def get_recent_crates(self, shift_id: int, limit: int = 50) -> List[Dict[str, Any]]:
        with self._lock, closing(self._connect()) as conn:
            rows = conn.execute(
                "SELECT * FROM crates WHERE shift_id = ? ORDER BY id DESC LIMIT ?",
                (int(shift_id), int(limit)),
            ).fetchall()
            dup_ids: set[str] = set()
            cids = sorted({str(r["crate_id"]) for r in rows if r["crate_id"]})
            for idx in range(0, len(cids), 400):
                chunk = cids[idx : idx + 400]
                dups = conn.execute(
                    "SELECT crate_id FROM crates WHERE crate_id IN (SELECT value FROM json_each(?)) GROUP BY crate_id HAVING COUNT(*) > 1",
                    (json.dumps(chunk),),
                ).fetchall()
                dup_ids.update(str(d["crate_id"]) for d in dups)
            out = []
            for r in rows:
                item = {
                    "crate_id": r["crate_id"],
                    "timestamp": r["timestamp_str"],
                    "dominant_name": r["dominant_name"],
                    "dominant_id": r["dominant_id"],
                    "raw_optical_packets": int(r["raw_optical_packets"]),
                    "verified_packets": int(r["verified_packets"]),
                    "total_packets": int(r["verified_packets"]),
                    "is_compensated": bool(r["is_compensated"]),
                    "overlap_note": r["overlap_note"],
                    "expected_packets": int(r["expected_packets"]),
                    "total_liters": float(r["total_liters"]),
                    "total_value_rs": float(r["total_value_rs"]),
                    "verdict": r["verdict"],
                    "verdict_level": r["verdict_level"],
                    "breakdown": json.loads(r["breakdown_json"] or "{}"),
                    "snapshot_url": r["snapshot_url"],
                    "thumbnail_url": r["thumbnail_url"],
                    "db_row_id": int(r["id"]),
                }
                if r["crate_id"] in dup_ids:
                    item["id_ambiguous"] = True
                out.append(item)
            return out

    def insert_alert(self, shift_id: int, alert: Dict[str, Any]) -> None:
        with self._lock, closing(self._connect()) as conn, conn:
            self._insert_alert(conn, shift_id, alert)

    @staticmethod
    def _insert_alert(conn, shift_id, alert):
        conn.execute(
            """
            INSERT INTO alerts (shift_id, created_at, timestamp_str, message, level, crate_id)
            VALUES (?, ?, ?, ?, ?, ?)
            """,
            (
                int(shift_id),
                datetime.now().strftime("%Y-%m-%d %H:%M:%S"),
                str(alert["timestamp"]),
                str(alert["message"]),
                str(alert["level"]),
                alert.get("crate_id"),
            ),
        )

    def get_recent_alerts(self, shift_id: int, limit: int = 30) -> List[Dict[str, Any]]:
        with self._lock, closing(self._connect()) as conn:
            rows = conn.execute(
                "SELECT * FROM alerts WHERE shift_id = ? ORDER BY id DESC LIMIT ?",
                (int(shift_id), int(limit)),
            ).fetchall()
            return [
                {
                    "timestamp": r["timestamp_str"],
                    "message": r["message"],
                    "level": r["level"],
                    "crate_id": r["crate_id"],
                }
                for r in rows
            ]

    def get_or_init_booth(self, default_booth: Dict[str, Any]) -> Dict[str, Any]:
        with self._lock, closing(self._connect()) as conn, conn:
            row = conn.execute("SELECT * FROM booth_state WHERE id = 1").fetchone()
            if row is not None:
                return {
                    "booth_id": row["booth_id"],
                    "name": row["name"],
                    "vehicle_no": row["vehicle_no"],
                    "requirements": json.loads(row["requirements_json"]),
                    "loaded": json.loads(row["loaded_json"]),
                }
            self._save_booth(conn, default_booth)
            return dict(default_booth)

    def save_booth(self, booth: Dict[str, Any]) -> None:
        with self._lock, closing(self._connect()) as conn, conn:
            self._save_booth(conn, booth)

    @staticmethod
    def _save_booth(conn, booth):
        conn.execute(
            """
            INSERT INTO booth_state (
                id, booth_id, name, vehicle_no, requirements_json, loaded_json, updated_at
            ) VALUES (1, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                booth_id = excluded.booth_id,
                name = excluded.name,
                vehicle_no = excluded.vehicle_no,
                requirements_json = excluded.requirements_json,
                loaded_json = excluded.loaded_json,
                updated_at = excluded.updated_at
            """,
            (
                str(booth["booth_id"]),
                str(booth["name"]),
                str(booth["vehicle_no"]),
                json.dumps(booth["requirements"]),
                json.dumps(booth["loaded"]),
                datetime.now().isoformat(),
            ),
        )

    def persist_inspection(self, shift_id, crate, totals, booth, alert=None, *, observed=None):
        """Commit all database records for an accepted crate as one unit."""
        started_at = time.perf_counter()
        with self._lock, closing(self._connect()) as conn, conn:
            self._insert_crate(conn, shift_id, crate, observed)
            if self._update_shift_totals(conn, shift_id, **totals) != 1:
                raise sqlite3.IntegrityError(f"Shift {shift_id} no longer exists")
            self._save_booth(conn, booth)
            if alert is not None:
                self._insert_alert(conn, shift_id, alert)
        self.last_write_ms = round((time.perf_counter() - started_at) * 1000, 2)

    def get_crates_by_ids(self, crate_ids: List[str]) -> Dict[str, Dict[str, Any]]:
        """Look up full crate records by crate_id in chunks to stay below SQLite param limits."""
        grouped = self.get_crates_by_ids_grouped(crate_ids)
        return {cid: {**items[-1]["record"], "created_at": items[-1]["created_at"]} for cid, items in grouped.items() if items}

    def get_crates_by_ids_grouped(self, crate_ids: List[str]) -> Dict[str, List[Dict[str, Any]]]:
        """Look up all candidate crate records per crate_id (ordered oldest-first) for disambiguation."""
        unique_ids = sorted({cid for cid in crate_ids if cid})
        if not unique_ids:
            return {}
        result: Dict[str, List[Dict[str, Any]]] = {}
        with self._lock, closing(self._connect()) as conn:
            for idx in range(0, len(unique_ids), 400):
                chunk = unique_ids[idx : idx + 400]
                rows = conn.execute(
                    "SELECT * FROM crates WHERE crate_id IN (SELECT value FROM json_each(?)) ORDER BY id ASC",
                    (json.dumps(chunk),),
                ).fetchall()
                for r in rows:
                    rec = {
                        "crate_id": r["crate_id"],
                        "timestamp": r["timestamp_str"],
                        "dominant_name": r["dominant_name"],
                        "dominant_id": r["dominant_id"],
                        "raw_optical_packets": int(r["raw_optical_packets"]),
                        "verified_packets": int(r["verified_packets"]),
                        "total_packets": int(r["verified_packets"]),
                        "is_compensated": bool(r["is_compensated"]),
                        "overlap_note": r["overlap_note"],
                        "expected_packets": int(r["expected_packets"]),
                        "total_liters": float(r["total_liters"]),
                        "total_value_rs": float(r["total_value_rs"]),
                        "verdict": r["verdict"],
                        "verdict_level": r["verdict_level"],
                        "breakdown": json.loads(r["breakdown_json"] or "{}"),
                        "snapshot_url": r["snapshot_url"],
                        "thumbnail_url": r["thumbnail_url"],
                        "db_row_id": int(r["id"]),
                    }
                    result.setdefault(r["crate_id"], []).append({
                        "id": int(r["id"]),
                        "db_id": int(r["id"]),
                        "shift_id": int(r["shift_id"]),
                        "created_at": str(r["created_at"]),
                        "record": rec,
                    })
        for items in result.values():
            ambiguous = len(items) > 1
            for item in items:
                item["id_ambiguous"] = ambiguous
                if ambiguous:
                    item["record"]["id_ambiguous"] = True
        return result

    def _connect_readonly(self) -> sqlite3.Connection:
        conn = sqlite3.connect(str(self.db_path), timeout=10.0, check_same_thread=False)
        conn.execute("PRAGMA query_only=ON;")
        conn.execute("PRAGMA busy_timeout=5000;")
        return conn

    def stream_shift_crates_for_csv(self, shift_id=None):
        """Bound the export at the last committed row without holding a long read transaction."""
        with closing(self._connect()) as conn:
            high = conn.execute("SELECT MAX(id) FROM crates").fetchone()[0] or 0
            last = 0
            while last < high:
                query = "SELECT * FROM crates WHERE id > ? AND id <= ?"
                args = [last, high]
                if shift_id is not None:
                    query += " AND shift_id = ?"
                    args.append(int(shift_id))
                rows = conn.execute(query + " ORDER BY id LIMIT 512", args).fetchall()
                if not rows:
                    break
                for row in rows:
                    last = row["id"]
                    yield dict(row)

    def iter_shift_crates_for_csv(self, shift_id: Optional[int] = None) -> List[Dict[str, Any]]:
        return list(self.stream_shift_crates_for_csv(shift_id))

    def iter_shift_crates_for_csv_batches(
        self,
        shift_id: Optional[int] = None,
        batch_size: int = 1000,
    ) -> Iterator[List[tuple[Any, ...]]]:
        """Yield bounded batches of the 7 CSV export columns without acquiring self._lock."""
        size = max(1, int(batch_size))
        conn = self._connect_readonly()
        try:
            if shift_id is not None:
                cursor = conn.execute(
                    """
                    SELECT created_at, crate_id, verdict, verified_packets,
                           total_liters, total_value_rs, breakdown_json
                    FROM crates
                    WHERE shift_id = ?
                    ORDER BY id ASC
                    """,
                    (int(shift_id),),
                )
            else:
                cursor = conn.execute(
                    """
                    SELECT created_at, crate_id, verdict, verified_packets,
                           total_liters, total_value_rs, breakdown_json
                    FROM crates
                    ORDER BY id ASC
                    """
                )
            while True:
                batch = cursor.fetchmany(size)
                if not batch:
                    break
                yield batch
        finally:
            conn.close()

    def get_setting(self, key: str, default: Optional[str] = None) -> Optional[str]:
        with self._lock, closing(self._connect()) as conn:
            row = conn.execute("SELECT value FROM app_settings WHERE key = ?", (str(key),)).fetchone()
            return str(row["value"]) if row is not None else default

    def set_setting(self, key: str, value: str) -> None:
        self.set_settings_batch([(key, value)])

    def set_settings_batch(self, pairs: List[tuple[str, str]]) -> None:
        if not pairs:
            return
        now_iso = datetime.now().isoformat()
        with self._lock, closing(self._connect()) as conn, conn:
            for key, value in pairs:
                conn.execute(
                    """
                    INSERT INTO app_settings (key, value, updated_at) VALUES (?, ?, ?)
                    ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at
                    """,
                    (str(key), str(value), now_iso),
                )


class InspectionOutbox:
    """Single-backend FIFO shared with aavin-store for restart and rollback."""

    CAPACITY = 128
    WARN_THRESHOLD = 96

    def __init__(self, directory):
        Path(directory).mkdir(parents=True, exist_ok=True)
        self.path = Path(directory) / "pending_inspections.db"
        self._lock = threading.Lock()
        with closing(sqlite3.connect(self.path, timeout=10.0)) as conn:
            conn.executescript("""
                PRAGMA journal_mode=WAL;
                PRAGMA busy_timeout=5000;
                CREATE TABLE IF NOT EXISTS pending (
                    id INTEGER PRIMARY KEY, crate_id TEXT NOT NULL UNIQUE,
                    shift_id INTEGER NOT NULL, observed TEXT NOT NULL, record TEXT NOT NULL,
                    width INTEGER NOT NULL, height INTEGER NOT NULL, bgr BLOB,
                    snap_jpeg BLOB, thumb_jpeg BLOB
                );
                CREATE TABLE IF NOT EXISTS quarantined_pending (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    crate_id TEXT NOT NULL,
                    shift_id INTEGER NOT NULL,
                    observed TEXT NOT NULL,
                    raw_record TEXT NOT NULL,
                    width INTEGER NOT NULL,
                    height INTEGER NOT NULL,
                    bgr BLOB,
                    snap_jpeg BLOB,
                    thumb_jpeg BLOB,
                    reason TEXT NOT NULL,
                    quarantined_at TEXT NOT NULL,
                    resolved_at TEXT,
                    resolution TEXT
                );
                CREATE TABLE IF NOT EXISTS unresolved_exits (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    crate_id TEXT NOT NULL,
                    shift_id INTEGER NOT NULL,
                    observed TEXT NOT NULL,
                    record TEXT NOT NULL,
                    reason TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    resolved_at TEXT
                );
                CREATE INDEX IF NOT EXISTS idx_quarantined_pending_unresolved
                    ON quarantined_pending(id) WHERE resolved_at IS NULL;
                CREATE INDEX IF NOT EXISTS idx_unresolved_exits_unresolved
                    ON unresolved_exits(id) WHERE resolved_at IS NULL;
            """)
            self._ensure_column(conn, "pending", "snap_jpeg", "BLOB")
            self._ensure_column(conn, "pending", "thumb_jpeg", "BLOB")
            self._ensure_column(conn, "quarantined_pending", "snap_jpeg", "BLOB")
            self._ensure_column(conn, "quarantined_pending", "thumb_jpeg", "BLOB")
            self.depth = conn.execute("SELECT COUNT(*) FROM pending").fetchone()[0]
            self._quarantined = conn.execute(
                "SELECT COUNT(*) FROM quarantined_pending WHERE resolved_at IS NULL"
            ).fetchone()[0]
            self._unresolved = conn.execute(
                "SELECT COUNT(*) FROM unresolved_exits WHERE resolved_at IS NULL"
            ).fetchone()[0]

    @staticmethod
    def _ensure_column(conn, table: str, column: str, definition: str) -> None:
        cols = {str(r[1]) for r in conn.execute(f"PRAGMA table_info({table})").fetchall()}
        if column not in cols:
            conn.execute(f"ALTER TABLE {table} ADD COLUMN {column} {definition}")

    @staticmethod
    def is_valid_jpeg_bytes(data: bytes) -> bool:
        if not isinstance(data, (bytes, bytearray)) or len(data) < 4 or len(data) > MAX_JPEG_BYTES:
            return False
        raw = bytes(data)
        if not raw.startswith(b"\xff\xd8\xff") or not raw.endswith(b"\xff\xd9"):
            return False
        if len(raw) <= 32:
            return True
        has_sof = any(marker in raw for marker in (b"\xff\xc0", b"\xff\xc1", b"\xff\xc2", b"\xff\xc3"))
        has_sos = b"\xff\xda" in raw
        return has_sof and has_sos

    @staticmethod
    def _validate_record_urls(crate_id: str, record: Dict[str, Any]) -> None:
        snap_url = record.get("snapshot_url", "")
        thumb_url = record.get("thumbnail_url", "")
        if not isinstance(snap_url, str) or not isinstance(thumb_url, str):
            raise ValueError("snapshot/thumbnail URL must be strings")
        if bool(snap_url) != bool(thumb_url):
            raise ValueError("inconsistent snapshot and thumbnail URLs")
        if snap_url:
            exp_snap = f"/snapshots/crate_{crate_id}.jpg"
            exp_thumb = f"/snapshots/thumb_{crate_id}.jpg"
            if snap_url != exp_snap or thumb_url != exp_thumb:
                raise ValueError(f"snapshot/thumbnail URL mismatch for {crate_id}")

    def _sync_counts_locked(self, conn) -> None:
        self.depth = conn.execute("SELECT COUNT(*) FROM pending").fetchone()[0]
        self._quarantined = conn.execute(
            "SELECT COUNT(*) FROM quarantined_pending WHERE resolved_at IS NULL"
        ).fetchone()[0]
        self._unresolved = conn.execute(
            "SELECT COUNT(*) FROM unresolved_exits WHERE resolved_at IS NULL"
        ).fetchone()[0]

    def quarantined_count(self) -> int:
        with self._lock:
            return int(self._quarantined)

    def unresolved_count(self) -> int:
        with self._lock:
            return int(self._unresolved)

    def push(self, shift_id, observed, record, frame):
        if not isinstance(record, dict):
            raise ValueError("invalid record")
        self._validate_dto(record)
        w = 0
        h = 0
        bgr_blob = None
        snap_blob = None
        thumb_blob = None
        if isinstance(frame, CompressedJpegPayload):
            if isinstance(record, dict):
                w = int(record.get("_frame_width") or 1280)
                h = int(record.get("_frame_height") or 720)
            if not (self.is_valid_jpeg_bytes(frame.snap_jpeg) and self.is_valid_jpeg_bytes(frame.thumb_jpeg)):
                raise ValueError("Invalid compressed JPEG evidence")
            snap_blob = bytes(frame.snap_jpeg)
            thumb_blob = bytes(frame.thumb_jpeg)
        elif isinstance(frame, dict) and "snap_jpeg" in frame and "thumb_jpeg" in frame:
            w = int(frame["width"])
            h = int(frame["height"])
            snap_blob = bytes(frame["snap_jpeg"])
            thumb_blob = bytes(frame["thumb_jpeg"])
            if not (1 <= w <= 16384 and 1 <= h <= 16384):
                raise ValueError("Invalid JPEG frame dimensions")
            if not (self.is_valid_jpeg_bytes(snap_blob) and self.is_valid_jpeg_bytes(thumb_blob)):
                raise ValueError("Invalid compressed JPEG evidence")
        elif frame is not None:
            h, w = frame.shape[:2]
            if frame.shape != (h, w, 3) or frame.dtype != "uint8" or w <= 0 or h <= 0:
                raise ValueError("Expected BGR24 evidence")
            bgr_blob = frame.tobytes()
        self._decode_pending(record["crate_id"], shift_id, observed.isoformat(), json.dumps(record),
                             int(w), int(h), bgr_blob, snap_blob, thumb_blob)
        with self._lock, closing(sqlite3.connect(self.path, timeout=10.0)) as conn:
            conn.execute("PRAGMA busy_timeout=5000;")
            self._sync_counts_locked(conn)
            if self.depth >= self.CAPACITY:
                raise sqlite3.OperationalError("inspection journal full")
            conn.execute("PRAGMA synchronous=FULL")
            with conn:
                conn.execute(
                    """INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)""",
                    (record["crate_id"], int(shift_id), observed.isoformat(), json.dumps(record),
                     int(w), int(h), bgr_blob, snap_blob, thumb_blob),
                )
            self._sync_counts_locked(conn)

    def front(self):
        with self._lock, closing(sqlite3.connect(self.path, timeout=10.0)) as conn:
            return conn.execute(
                "SELECT crate_id, shift_id, observed, record, width, height, bgr FROM pending ORDER BY id LIMIT 1"
            ).fetchone()

    @staticmethod
    def _coerce_raw_quarantine(row_id, crate_id, shift_id, observed, raw_record, width, height, bgr, snap_jpeg, thumb_jpeg, base_reason: str):
        notes = [base_reason]
        if isinstance(crate_id, str) and crate_id:
            q_cid = crate_id
        else:
            q_cid = f"CORRUPT-ROW-{row_id}"
            notes.append(f"crate_id={type(crate_id).__name__}({crate_id!r})")
        if isinstance(shift_id, int) and not isinstance(shift_id, bool):
            q_sid = shift_id
        else:
            q_sid = -1
            notes.append(f"shift_id={type(shift_id).__name__}({shift_id!r})")
        q_obs = observed if isinstance(observed, str) else repr(observed)
        if not isinstance(observed, str):
            notes.append(f"observed={type(observed).__name__}")
        q_rec = raw_record if isinstance(raw_record, str) else repr(raw_record)
        if not isinstance(raw_record, str):
            notes.append(f"record={type(raw_record).__name__}")
        q_w = width if isinstance(width, int) and not isinstance(width, bool) else -1
        if q_w != width:
            notes.append(f"width={type(width).__name__}({width!r})")
        q_h = height if isinstance(height, int) and not isinstance(height, bool) else -1
        if q_h != height:
            notes.append(f"height={type(height).__name__}({height!r})")

        def _blob_or_note(col: str, val: Any):
            if val is None or isinstance(val, bytes):
                return val
            if isinstance(val, str):
                notes.append(f"{col}=str({len(val)})")
                return val.encode("utf-8", errors="replace")
            notes.append(f"{col}={type(val).__name__}")
            return None

        q_bgr = _blob_or_note("bgr", bgr)
        q_snap = _blob_or_note("snap_jpeg", snap_jpeg)
        q_thumb = _blob_or_note("thumb_jpeg", thumb_jpeg)
        return (
            q_cid,
            q_sid,
            q_obs,
            q_rec,
            q_w,
            q_h,
            q_bgr,
            q_snap,
            q_thumb,
            "; ".join(notes),
            datetime.now().astimezone().isoformat(),
        )

    @staticmethod
    def _validate_dto(record):
        def integer(value):
            return type(value) is int and -(1 << 63) <= value < 1 << 63

        for key in ("crate_id", "timestamp", "dominant_name", "dominant_id", "overlap_note",
                    "verdict", "verdict_level", "snapshot_url", "thumbnail_url"):
            if not isinstance(record.get(key), str):
                raise ValueError(f"missing or invalid {key}")
        for key in ("raw_optical_packets", "verified_packets", "total_packets", "expected_packets"):
            if not integer(record.get(key)):
                raise ValueError(f"missing or invalid {key}")
        if type(record.get("is_compensated")) is not bool:
            raise ValueError("invalid is_compensated")
        for key in ("total_liters", "total_value_rs"):
            value = record.get(key)
            if type(value) not in (int, float) or not math.isfinite(value):
                raise ValueError(f"invalid {key}")
        counts = record.get("breakdown")
        if not isinstance(counts, dict) or not all(integer(v) for v in counts.values()):
            raise ValueError("invalid breakdown")
        if record.get("db_row_id") is not None and not integer(record["db_row_id"]):
            raise ValueError("invalid db_row_id")
        if record.get("id_ambiguous") is not None and type(record["id_ambiguous"]) is not bool:
            raise ValueError("invalid id_ambiguous")

    def _decode_pending(self, crate_id, shift_id, observed, raw_record, width, height, bgr, snap_jpeg, thumb_jpeg):
        if not isinstance(crate_id, str):
            raise ValueError("pending crate_id must be TEXT")
        if not isinstance(shift_id, int) or isinstance(shift_id, bool) or shift_id <= 0:
            raise ValueError("pending shift_id must be positive INTEGER")
        if not isinstance(observed, str) or not isinstance(raw_record, str):
            raise ValueError("pending observed and record must be TEXT")
        if (
            not isinstance(width, int)
            or not isinstance(height, int)
            or isinstance(width, bool)
            or isinstance(height, bool)
        ):
            raise ValueError("pending width and height must be INTEGER")
        for col_name, blob in (("bgr", bgr), ("snap_jpeg", snap_jpeg), ("thumb_jpeg", thumb_jpeg)):
            if blob is not None and not isinstance(blob, bytes):
                raise ValueError(f"pending {col_name} must be BLOB or NULL")

        parsed_record = json.loads(raw_record)
        if not isinstance(parsed_record, dict):
            raise ValueError("pending record JSON must be an object")
        if parsed_record.get("crate_id") != crate_id or not re.fullmatch(
            r"CR-[a-zA-Z0-9-]+", crate_id
        ):
            raise ValueError("invalid pending inspection identifier")
        self._validate_record_urls(crate_id, parsed_record)
        self._validate_dto(parsed_record)
        if not re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d)", observed):
            raise ValueError("pending observations require RFC 3339 with an explicit offset")
        datetime.fromisoformat(observed)

        if bgr is not None and (snap_jpeg is not None or thumb_jpeg is not None):
            raise ValueError("mutually exclusive bgr and jpeg payloads")
        if (snap_jpeg is None) != (thumb_jpeg is None):
            raise ValueError("incomplete jpeg pair: orphan snapshot or thumbnail")

        if snap_jpeg is not None and thumb_jpeg is not None:
            if not (1 <= width <= 16384 and 1 <= height <= 16384):
                raise ValueError("invalid pending jpeg dimensions")
            if not (self.is_valid_jpeg_bytes(snap_jpeg) and self.is_valid_jpeg_bytes(thumb_jpeg)):
                raise ValueError("invalid pending jpeg payload")
            evidence = CompressedJpegPayload(snap_jpeg=snap_jpeg, thumb_jpeg=thumb_jpeg)
        elif bgr is not None:
            if not (1 <= width <= 16384 and 1 <= height <= 16384) or width * height * 3 != len(bgr):
                raise ValueError("invalid pending snapshot dimensions")
            evidence = bgr
        else:
            if width != 0 or height != 0:
                raise ValueError("unexpected dimensions without frame payload")
            evidence = None
        return parsed_record, evidence

    def next_valid_or_quarantine(self):
        """Return head pending row + typed evidence payload, atomically quarantining corrupt rows."""
        with self._lock, closing(sqlite3.connect(self.path, timeout=10.0)) as conn:
            conn.execute("PRAGMA busy_timeout=5000;")
            while True:
                row = conn.execute(
                    "SELECT id, crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg "
                    "FROM pending ORDER BY id LIMIT 1"
                ).fetchone()
                if row is None:
                    return None
                row_id, crate_id, shift_id, observed, raw_record, width, height, bgr, snap_jpeg, thumb_jpeg = row
                reason = None
                parsed_record = None
                evidence = None
                try:
                    parsed_record, evidence = self._decode_pending(*row[1:])
                except (ValueError, TypeError, KeyError, OverflowError, RecursionError) as exc:
                    reason = str(exc)

                if reason is None:
                    return crate_id, int(shift_id), str(observed), parsed_record, int(width), int(height), evidence

                q_params = self._coerce_raw_quarantine(
                    row_id, crate_id, shift_id, observed, raw_record, width, height, bgr, snap_jpeg, thumb_jpeg, reason
                )
                with conn:
                    conn.execute(
                        """INSERT INTO quarantined_pending
                           (crate_id, shift_id, observed, raw_record, width, height, bgr, snap_jpeg, thumb_jpeg, reason, quarantined_at)
                           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)""",
                        q_params,
                    )
                    cur = conn.execute("DELETE FROM pending WHERE id = ?", (row_id,))
                if cur.rowcount == 1:
                    self._sync_counts_locked(conn)

    def list_quarantined(self) -> List[Dict[str, Any]]:
        now = datetime.now().astimezone()
        with self._lock, closing(sqlite3.connect(self.path, timeout=10.0)) as conn:
            conn.row_factory = sqlite3.Row
            rows = conn.execute(
                "SELECT id, crate_id, shift_id, observed, raw_record, width, height, reason, quarantined_at "
                "FROM quarantined_pending WHERE resolved_at IS NULL ORDER BY id ASC"
            ).fetchall()
            out = []
            for r in rows:
                age_s = 0
                try:
                    dt = datetime.fromisoformat(str(r["quarantined_at"]))
                    if dt.tzinfo is None:
                        dt = dt.astimezone()
                    age_s = max(0, int((now - dt).total_seconds()))
                except Exception:
                    pass
                out.append({
                    "id": int(r["id"]),
                    "crate_id": str(r["crate_id"]),
                    "shift_id": int(r["shift_id"]),
                    "observed": str(r["observed"]),
                    "raw_record": str(r["raw_record"]),
                    "width": int(r["width"]),
                    "height": int(r["height"]),
                    "reason": str(r["reason"]),
                    "quarantined_at": str(r["quarantined_at"]),
                    "age_seconds": age_s,
                    "unresolved": True,
                })
            return out

    def list_quarantined_summary(self, limit: int = 25, timeout_s: float = 0.3) -> List[Dict[str, Any]]:
        """Return bounded public-safe quarantine metadata without raw_record or reason."""
        now = datetime.now().astimezone()
        with self._lock, closing(sqlite3.connect(self.path, timeout=max(0.05, float(timeout_s)))) as conn:
            conn.row_factory = sqlite3.Row
            rows = conn.execute(
                "SELECT id, crate_id, quarantined_at "
                "FROM quarantined_pending WHERE resolved_at IS NULL ORDER BY id ASC LIMIT ?",
                (max(1, int(limit)),),
            ).fetchall()
            out = []
            for r in rows:
                age_s = 0
                try:
                    dt = datetime.fromisoformat(str(r["quarantined_at"]))
                    if dt.tzinfo is None:
                        dt = dt.astimezone()
                    age_s = max(0, int((now - dt).total_seconds()))
                except Exception:
                    pass
                out.append({
                    "id": int(r["id"]),
                    "crate_id": str(r["crate_id"]),
                    "quarantined_at": str(r["quarantined_at"]),
                    "age_seconds": age_s,
                })
            return out

    def replay_quarantined(self, crate_id: str, repaired_json: str) -> None:
        parsed = json.loads(repaired_json)
        if not isinstance(parsed, dict) or parsed.get("crate_id") != crate_id or not re.fullmatch(
            r"CR-[a-zA-Z0-9-]+", str(crate_id)
        ):
            raise ValueError("repaired record crate_id must match quarantined identifier")
        self._validate_record_urls(crate_id, parsed)
        with self._lock, closing(sqlite3.connect(self.path, timeout=10.0)) as conn:
            self._sync_counts_locked(conn)
            if self.depth >= self.CAPACITY:
                raise sqlite3.OperationalError("inspection journal full")
            row = conn.execute(
                "SELECT id, shift_id, observed, width, height, bgr, snap_jpeg, thumb_jpeg FROM quarantined_pending "
                "WHERE crate_id = ? AND resolved_at IS NULL ORDER BY id ASC LIMIT 1",
                (crate_id,),
            ).fetchone()
            if row is None:
                raise ValueError(f"missing quarantined inspection {crate_id}")
            q_id, shift_id, observed, width, height, pixels, snap_jpeg, thumb_jpeg = row
            self._decode_pending(crate_id, shift_id, observed, repaired_json, width, height,
                                 pixels, snap_jpeg, thumb_jpeg)
            with conn:
                conn.execute(
                    """INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)""",
                    (crate_id, shift_id, observed, json.dumps(parsed), width, height, pixels, snap_jpeg, thumb_jpeg),
                )
                conn.execute(
                    "UPDATE quarantined_pending SET resolved_at = ?, resolution = 'replayed' WHERE id = ?",
                    (datetime.now().astimezone().isoformat(), q_id),
                )
            self._sync_counts_locked(conn)

    def acknowledge_unresolved_quarantined(self, crate_id: str, note: str) -> None:
        with self._lock, closing(sqlite3.connect(self.path, timeout=10.0)) as conn:
            with conn:
                cur = conn.execute(
                    "UPDATE quarantined_pending SET resolved_at = ?, resolution = ? "
                    "WHERE id = (SELECT id FROM quarantined_pending WHERE crate_id = ? AND resolved_at IS NULL ORDER BY id ASC LIMIT 1)",
                    (datetime.now().astimezone().isoformat(), str(note), crate_id),
                )
            if cur.rowcount != 1:
                raise ValueError(f"missing quarantined inspection {crate_id}")
            self._sync_counts_locked(conn)

    def record_unresolved_exit(self, crate_id: str, shift_id: int, observed, record: Dict[str, Any], reason: str) -> None:
        self._decode_pending(crate_id, shift_id, observed.isoformat(), json.dumps(record),
                             0, 0, None, None, None)
        with self._lock, closing(sqlite3.connect(self.path, timeout=10.0)) as conn:
            with conn:
                conn.execute(
                    """INSERT INTO unresolved_exits (crate_id, shift_id, observed, record, reason, created_at)
                       VALUES (?, ?, ?, ?, ?, ?)""",
                    (crate_id, int(shift_id), observed.isoformat(), json.dumps(record), str(reason),
                     datetime.now().astimezone().isoformat()),
                )
            self._sync_counts_locked(conn)

    def list_unresolved_exits(self) -> List[Dict[str, Any]]:
        with self._lock, closing(sqlite3.connect(self.path, timeout=10.0)) as conn:
            conn.row_factory = sqlite3.Row
            rows = conn.execute(
                "SELECT id, crate_id, shift_id, observed, reason, created_at "
                "FROM unresolved_exits WHERE resolved_at IS NULL ORDER BY id ASC"
            ).fetchall()
            return [dict(r) for r in rows]

    def acknowledge(self, crate_id):
        with self._lock, closing(sqlite3.connect(self.path, timeout=10.0)) as conn:
            with conn:
                if conn.execute("DELETE FROM pending WHERE crate_id=?", (crate_id,)).rowcount != 1:
                    raise sqlite3.IntegrityError("missing pending inspection")
            self._sync_counts_locked(conn)
