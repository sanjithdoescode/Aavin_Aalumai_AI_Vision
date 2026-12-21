"""Thread-safe SQLite (WAL mode) persistence layer for Aavin Vision AI."""

from __future__ import annotations

from contextlib import closing
from datetime import datetime
import json
from pathlib import Path
import sqlite3
import threading
import time
from typing import Any, Dict, List, Optional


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
        with self._lock:
            with self._connect() as conn:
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
        with self._lock:
            with self._connect() as conn:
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
            self._update_shift_totals(
                conn, shift_id, total_crates, passed_crates, defect_crates, total_packets,
                total_liters, total_value_rs, crate_variant_counts, variant_counts,
            )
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
            WHERE id = ?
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
        with self._lock:
            with self._connect() as conn:
                rows = conn.execute(
                    "SELECT * FROM crates WHERE shift_id = ? ORDER BY id DESC LIMIT ?",
                    (int(shift_id), int(limit)),
                ).fetchall()
                return [
                    {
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
                    }
                    for r in rows
                ]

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
        with self._lock:
            with self._connect() as conn:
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
        with self._lock:
            with self._connect() as conn:
                row = conn.execute("SELECT * FROM booth_state WHERE id = 1").fetchone()
                if row is not None:
                    return {
                        "booth_id": row["booth_id"],
                        "name": row["name"],
                        "vehicle_no": row["vehicle_no"],
                        "requirements": json.loads(row["requirements_json"]),
                        "loaded": json.loads(row["loaded_json"]),
                    }
                self.save_booth(default_booth)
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
        return {cid: items[-1]["record"] for cid, items in grouped.items() if items}

    def get_crates_by_ids_grouped(self, crate_ids: List[str]) -> Dict[str, List[Dict[str, Any]]]:
        """Look up all candidate crate records per crate_id (ordered oldest-first) for disambiguation."""
        unique_ids = sorted({cid for cid in crate_ids if cid})
        if not unique_ids:
            return {}
        result: Dict[str, List[Dict[str, Any]]] = {}
        with self._lock:
            with self._connect() as conn:
                for idx in range(0, len(unique_ids), 400):
                    chunk = unique_ids[idx : idx + 400]
                    placeholders = ",".join("?" for _ in chunk)
                    rows = conn.execute(
                        f"SELECT * FROM crates WHERE crate_id IN ({placeholders}) ORDER BY id ASC",
                        chunk,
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
                        }
                        result.setdefault(r["crate_id"], []).append({
                            "db_id": int(r["id"]),
                            "shift_id": int(r["shift_id"]),
                            "created_at": str(r["created_at"]),
                            "record": rec,
                        })
        return result

    def iter_shift_crates_for_csv(self, shift_id: Optional[int] = None) -> List[Dict[str, Any]]:
        with self._lock:
            with self._connect() as conn:
                if shift_id is not None:
                    rows = conn.execute(
                        "SELECT * FROM crates WHERE shift_id = ? ORDER BY id ASC",
                        (int(shift_id),),
                    ).fetchall()
                else:
                    rows = conn.execute("SELECT * FROM crates ORDER BY id ASC").fetchall()
                return [dict(r) for r in rows]

    def get_setting(self, key: str, default: Optional[str] = None) -> Optional[str]:
        with self._lock:
            with self._connect() as conn:
                row = conn.execute("SELECT value FROM app_settings WHERE key = ?", (str(key),)).fetchone()
                return str(row["value"]) if row is not None else default

    def set_setting(self, key: str, value: str) -> None:
        with self._lock, closing(self._connect()) as conn, conn:
            conn.execute(
                """
                INSERT INTO app_settings (key, value, updated_at) VALUES (?, ?, ?)
                ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at
                """,
                (str(key), str(value), datetime.now().isoformat()),
            )


class InspectionOutbox:
    """Single-backend FIFO shared with aavin-store for restart and rollback."""

    def __init__(self, directory):
        self.path = Path(directory) / "pending_inspections.db"
        self._lock = threading.Lock()
        with closing(sqlite3.connect(self.path)) as conn:
            conn.executescript("""
                PRAGMA journal_mode=WAL;
                CREATE TABLE IF NOT EXISTS pending (
                    id INTEGER PRIMARY KEY, crate_id TEXT NOT NULL UNIQUE,
                    shift_id INTEGER NOT NULL, observed TEXT NOT NULL, record TEXT NOT NULL,
                    width INTEGER NOT NULL, height INTEGER NOT NULL, bgr BLOB
                );
            """)
            self.depth = conn.execute("SELECT COUNT(*) FROM pending").fetchone()[0]

    def push(self, shift_id, observed, record, frame):
        h, w = frame.shape[:2]
        if frame.shape != (h, w, 3) or frame.dtype != "uint8":
            raise ValueError("Expected BGR24 evidence")
        with self._lock, closing(sqlite3.connect(self.path)) as conn:
            if self.depth >= 128:
                raise sqlite3.OperationalError("inspection journal full")
            conn.execute("PRAGMA synchronous=FULL")
            with conn:
                conn.execute(
                    """INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr)
                       VALUES (?, ?, ?, ?, ?, ?, ?)""",
                    (record["crate_id"], shift_id, observed.isoformat(), json.dumps(record),
                     w, h, frame.tobytes()),
                )
            self.depth += 1

    def front(self):
        with self._lock, closing(sqlite3.connect(self.path)) as conn:
            return conn.execute(
                "SELECT crate_id, shift_id, observed, record, width, height, bgr FROM pending ORDER BY id LIMIT 1"
            ).fetchone()

    def acknowledge(self, crate_id):
        with self._lock, closing(sqlite3.connect(self.path)) as conn:
            with conn:
                if conn.execute("DELETE FROM pending WHERE crate_id=?", (crate_id,)).rowcount != 1:
                    raise sqlite3.IntegrityError("missing pending inspection")
            self.depth -= 1
