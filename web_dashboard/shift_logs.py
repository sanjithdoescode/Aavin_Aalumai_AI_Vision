"""Shift classification and hierarchical folder-based audit log storage.

Hierarchy under ``logs_dir``:
    <YYYY-MM>/<Week-WW>/<YYYY-MM-DD>/<Shift_Folder>/audit_log.csv

Shifts:
    - Morning Shift: 09:00 to 14:00
    - Evening Shift: 14:00 to 21:00
    - Night Shift:   21:00 to 06:00 (00:00-05:59 belongs to the previous day's Night Shift)
"""

from __future__ import annotations

import ast
from collections import OrderedDict
import csv
from dataclasses import dataclass
from datetime import date, datetime, timedelta
import heapq
import json
import math
import sqlite3
from contextlib import closing
import os
from pathlib import Path
import re
import shutil
import stat
import tempfile
import threading
import time
from typing import Any, Dict, List, Optional, Tuple


SHIFT_DEFINITIONS: tuple[Dict[str, Any], ...] = (
    {
        "key": "morning",
        "folder": "Morning_Shift",
        "label": "Morning Shift",
        "window": "09:00 - 14:00",
    },
    {
        "key": "evening",
        "folder": "Evening_Shift",
        "label": "Evening Shift",
        "window": "14:00 - 21:00",
    },
    {
        "key": "night",
        "folder": "Night_Shift",
        "label": "Night Shift",
        "window": "21:00 - 06:00",
    },
)

OFF_SHIFT_DEFINITION: Dict[str, Any] = {
    "key": "off_shift",
    "folder": "Off_Shift",
    "label": "Off-Shift",
    "window": "06:00 - 09:00",
}

SHIFT_BY_FOLDER: Dict[str, Dict[str, Any]] = {
    item["folder"]: item for item in (*SHIFT_DEFINITIONS, OFF_SHIFT_DEFINITION)
}
SHIFT_BY_KEY: Dict[str, Dict[str, Any]] = {
    item["key"]: item for item in (*SHIFT_DEFINITIONS, OFF_SHIFT_DEFINITION)
}

CSV_HEADER = [
    "Timestamp",
    "Crate_ID",
    "Shift",
    "Verdict",
    "Total_Packets",
    "Liters",
    "Value_Rs",
    "Breakdown",
]

_SAFE_SEGMENT_RE = re.compile(r"^[A-Za-z0-9_-]+$")
_log_write_lock = threading.Lock()

_CSV_SUMMARY_CACHE_MAX_ENTRIES = 4096
_csv_summary_cache: OrderedDict[str, Tuple[int, int, Dict[str, Any]]] = OrderedDict()
_csv_summary_cache_lock = threading.Lock()


def _empty_metrics() -> Dict[str, Any]:
    return {
        "crate_count": 0,
        "passed_count": 0,
        "defect_count": 0,
        "total_packets": 0,
        "total_liters": 0.0,
        "total_value_rs": 0.0,
        "unrecognized_count": 0,
    }


def _csv_cache_key(csv_path: Path | str) -> str:
    try:
        return os.path.realpath(os.fspath(csv_path))
    except OSError:
        return os.path.abspath(os.fspath(csv_path))


def _dir_cache_prefix(logs_dir: Path | str) -> str:
    resolved = _csv_cache_key(logs_dir)
    return resolved if resolved.endswith(os.sep) else resolved + os.sep


def _invalidate_csv_summary_cache(csv_path: Path | str) -> None:
    cache_key = _csv_cache_key(csv_path)
    with _csv_summary_cache_lock:
        _csv_summary_cache.pop(cache_key, None)


def _prune_csv_summary_cache(logs_root: Path | str, live_paths: set[str]) -> int:
    prefix = _dir_cache_prefix(logs_root)
    with _csv_summary_cache_lock:
        stale = [
            path
            for path in _csv_summary_cache
            if path.startswith(prefix) and path not in live_paths
        ]
        for path in stale:
            del _csv_summary_cache[path]
        return len(stale)


def clear_csv_summary_cache_for_dir(logs_dir: Optional[Path] = None) -> int:
    """Clear cached CSV summaries under ``logs_dir`` (or all entries if ``None``)."""
    with _csv_summary_cache_lock:
        if logs_dir is None:
            count = len(_csv_summary_cache)
            _csv_summary_cache.clear()
            return count
        prefix = _dir_cache_prefix(logs_dir)
        stale = [path for path in _csv_summary_cache if path.startswith(prefix)]
        for path in stale:
            del _csv_summary_cache[path]
        return len(stale)


def csv_summary_cache_entry_count_for_dir(logs_dir: Path) -> int:
    """Return the number of cached CSV summaries under ``logs_dir``."""
    prefix = _dir_cache_prefix(logs_dir)
    with _csv_summary_cache_lock:
        return sum(1 for path in _csv_summary_cache if path.startswith(prefix))


@dataclass(frozen=True)
class ShiftInfo:
    key: str
    folder: str
    label: str
    window: str
    shift_date: date
    month_folder: str
    week_folder: str
    day_folder: str

    @property
    def rel_dir(self) -> Path:
        return Path(self.month_folder) / self.week_folder / self.day_folder / self.folder

    def to_dict(self) -> Dict[str, Any]:
        return {
            "key": self.key,
            "folder": self.folder,
            "label": self.label,
            "window": self.window,
            "shift_date": self.shift_date.isoformat(),
            "month": self.month_folder,
            "week": self.week_folder,
            "day": self.day_folder,
        }


def classify_shift(dt: Optional[datetime] = None) -> ShiftInfo:
    """Classify a timestamp into Morning (09-14), Evening (14-21), or Night (21-06) shift."""
    current = dt or datetime.now()
    hour = current.hour

    if 9 <= hour < 14:
        defn = SHIFT_BY_KEY["morning"]
        shift_date = current.date()
    elif 14 <= hour < 21:
        defn = SHIFT_BY_KEY["evening"]
        shift_date = current.date()
    elif hour >= 21:
        defn = SHIFT_BY_KEY["night"]
        shift_date = current.date()
    elif hour < 6:
        defn = SHIFT_BY_KEY["night"]
        shift_date = (current - timedelta(days=1)).date()
    else:
        defn = OFF_SHIFT_DEFINITION
        shift_date = current.date()

    _, iso_week, _ = shift_date.isocalendar()
    return ShiftInfo(
        key=defn["key"],
        folder=defn["folder"],
        label=defn["label"],
        window=defn["window"],
        shift_date=shift_date,
        month_folder=shift_date.strftime("%Y-%m"),
        week_folder=f"Week-{iso_week:02d}",
        day_folder=shift_date.strftime("%Y-%m-%d"),
    )


def get_shift_csv_path(logs_dir: Path, dt: Optional[datetime] = None) -> Path:
    """Return the hierarchical CSV path for the timestamp's month/week/day/shift."""
    info = classify_shift(dt)
    return Path(logs_dir) / info.rel_dir / "audit_log.csv"


def _atomic_write_csv(csv_path: Path, rows: List[List[Any]]) -> None:
    """Write canonical header + rows cleanly via temp file, fsync, and atomic replace."""
    csv_path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(
        prefix=".tmp_audit_",
        suffix=".csv",
        dir=str(csv_path.parent),
    )
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="") as tf:
            writer = csv.writer(tf, lineterminator="\n")
            writer.writerow(CSV_HEADER)
            writer.writerows(rows)
            tf.flush()
            os.fsync(tf.fileno())
        os.replace(tmp_name, csv_path)
        try:
            dir_fd = os.open(str(csv_path.parent), os.O_RDONLY)
            try:
                os.fsync(dir_fd)
            finally:
                os.close(dir_fd)
        except OSError:
            pass
        _invalidate_csv_summary_cache(csv_path)
    except BaseException:
        try:
            os.unlink(tmp_name)
        except OSError:
            pass
        raise


def _quarantine_corrupt_csv(csv_path: Path) -> Optional[Path]:
    """Preserve a suspect/corrupt CSV before atomic repair so no forensic bytes are lost."""
    if not csv_path.is_file():
        return None
    backup = csv_path.with_name(f"{csv_path.name}.corrupt-{os.getpid()}-{time.time_ns()}")
    shutil.copy2(csv_path, backup)
    with backup.open("rb") as stream:
        os.fsync(stream.fileno())
    if os.name == "posix":
        fd = os.open(backup.parent, os.O_RDONLY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
    return backup


def _identity(path):
    st = path.stat()
    return (path, st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns)


_last_append = None


def _is_valid_csv_row(row: List[str]) -> bool:
    return (
        len(row) == len(CSV_HEADER)
        and _parse_timestamp(row[0]) is not None
        and bool(row[1].strip())
        and _numbers(*row[4:7]) is not None
        and _try_parse_breakdown(row[7]) is not None
    )


def _inspect_existing_csv(csv_path: Path) -> Tuple[bool, List[List[str]]]:
    """Validate canonical header, fixed 8-column records, UTF-8, and trailing newline."""
    if not csv_path.exists():
        return True, []
    if csv_path.is_dir():
        raise IsADirectoryError(f"Expected CSV file, found directory: {csv_path}")
    raw = csv_path.read_bytes()
    if not raw:
        return True, []
    ends_with_nl = raw.endswith(b"\n")
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        text = raw.decode("utf-8", errors="replace")
        return False, _parse_salvageable_rows(text)
    rows = _parse_salvageable_rows(text)
    lines = list(csv.reader(text.splitlines()))
    if not lines or lines[0] != CSV_HEADER:
        return False, rows
    all_rows_valid = len(rows) == max(len(lines) - 1, 0)
    if not ends_with_nl or not all_rows_valid:
        return False, rows
    return True, rows


def _parse_salvageable_rows(text: str) -> List[List[str]]:
    lines = list(csv.reader(text.splitlines()))
    if not lines:
        return []
    return [row for row in lines if _is_valid_csv_row(row)]


# Shared with aavin-store. The CSV remains the source of the row list.
_COUNT_INDEX = "audit_counts_v1.db"
_SAVE_COUNTS = """INSERT INTO counts_v1 VALUES(?,?,?,?,?,?,?)
    ON CONFLICT(ts,cid) DO UPDATE SET packets=excluded.packets, verdict=excluded.verdict,
    optical=excluded.optical, compensated=excluded.compensated,
    db_id=COALESCE(excluded.db_id,counts_v1.db_id)"""


def _save_counts(csv_path, rows):
    with closing(sqlite3.connect(csv_path.with_name(_COUNT_INDEX))) as conn, conn:
        conn.execute("""CREATE TABLE IF NOT EXISTS counts_v1(
            ts TEXT,cid TEXT,packets INTEGER,verdict TEXT,optical INTEGER,compensated INTEGER,
            db_id INTEGER,PRIMARY KEY(ts,cid))""")
        conn.executemany(_SAVE_COUNTS, rows)


def _read_counts(csv_path, rows):
    saved = {}
    try:
        uri = csv_path.with_name(_COUNT_INDEX).absolute().as_uri() + "?mode=ro"
        with closing(sqlite3.connect(uri, uri=True)) as conn:
            for row in rows:
                key = (row.get("Timestamp"), row.get("Crate_ID"), int(row["Total_Packets"]), row.get("Verdict"))
                found = conn.execute("""
                    SELECT optical,compensated,db_id FROM counts_v1
                    WHERE ts=? AND cid=? AND packets=? AND verdict=? AND optical>=0 AND compensated IN (0,1)
                """, key).fetchone()
                if found and type(found[0]) is int:
                    saved[key] = found
    except sqlite3.Error:
        # Old folders and copied CSVs can lack the optional companion.
        return {}
    return saved


def append_crate_to_shift_log(
    logs_dir: Path,
    dt: datetime,
    crate_record: Dict[str, Any],
) -> Path:
    """Append a single crate inspection row to its hierarchical shift CSV file."""
    info = classify_shift(dt)
    csv_path = Path(logs_dir) / info.rel_dir / "audit_log.csv"
    new_row = [
        dt.strftime("%Y-%m-%d %H:%M:%S"),
        crate_record.get("crate_id", ""),
        info.label,
        crate_record.get("verdict", ""),
        crate_record.get("total_packets", crate_record.get("verified_packets", 0)),
        crate_record.get("total_liters", 0.0),
        crate_record.get("total_value_rs", 0.0),
        json.dumps(crate_record.get("breakdown", {}), ensure_ascii=False),
    ]
    global _last_append
    with _log_write_lock:
        csv_path.parent.mkdir(parents=True, exist_ok=True)
        raw = crate_record.get("raw_optical_packets")
        compensated = crate_record.get("is_compensated")
        if type(raw) is int and raw >= 0 and compensated in (True, False):
            _save_counts(csv_path, [(new_row[0], new_row[1], new_row[4], new_row[3], raw,
                                     int(compensated), crate_record.get("db_row_id"))])
        if csv_path.exists() and csv_path.stat().st_size > 0:
            known = _last_append == _identity(csv_path)
            _last_append = None
            is_healthy, valid_rows = (True, []) if known else _inspect_existing_csv(csv_path)
            if not is_healthy:
                _quarantine_corrupt_csv(csv_path)
                _atomic_write_csv(csv_path, [*valid_rows, new_row])
                _last_append = _identity(csv_path)
                return csv_path
            with open(csv_path, "a", newline="", encoding="utf-8") as f:
                writer = csv.writer(f, lineterminator="\n")
                writer.writerow(new_row)
                f.flush()
                os.fsync(f.fileno())
            _invalidate_csv_summary_cache(csv_path)
        else:
            _atomic_write_csv(csv_path, [new_row])
        _last_append = _identity(csv_path)
    return csv_path


def _parse_timestamp(ts_str: str) -> Optional[datetime]:
    for fmt in ("%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S.%f"):
        try:
            return datetime.strptime(ts_str.strip(), fmt)
        except ValueError:
            continue
    try:
        stamp = datetime.fromisoformat(ts_str.strip())
        # Folder names and canonical CSV timestamps are local, without offsets.
        return stamp.astimezone().replace(tzinfo=None) if stamp.tzinfo else stamp
    except ValueError:
        return None


def _normalize_breakdown_dict(parsed: Any) -> Optional[Dict[str, int]]:
    if not isinstance(parsed, dict):
        return None
    out: Dict[str, int] = {}
    for k, v in parsed.items():
        if not isinstance(k, str) or not k.strip():
            return None
        if type(v) is bool:
            return None
        if isinstance(v, int):
            if v < 0:
                return None
            out[k] = v
        elif isinstance(v, float) and math.isfinite(v) and v >= 0 and v.is_integer():
            out[k] = int(v)
        else:
            return None
    return out


def _try_parse_breakdown(raw: Any) -> Optional[Dict[str, int]]:
    if isinstance(raw, dict):
        return _normalize_breakdown_dict(raw)
    if not raw:
        return None
    text = str(raw).strip()
    if not text:
        return None
    try:
        parsed = json.loads(text)
        res = _normalize_breakdown_dict(parsed)
        if res is not None:
            return res
    except Exception:
        pass
    try:
        parsed = ast.literal_eval(text)
        return _normalize_breakdown_dict(parsed)
    except Exception:
        return None


def _parse_breakdown(raw: Any) -> Dict[str, int]:
    return _try_parse_breakdown(raw) or {}


def _verdict_level_from_text(verdict: str) -> str:
    upper = verdict.strip().upper()
    if upper.startswith("PASS"):
        return "pass"
    if upper.startswith(("UNDERFILLED", "OVERFILLED", "DEFECT")):
        return "defect"
    if upper.startswith(("EMPTY", "MIXED", "WARN")):
        return "warn"
    return "normal"


def _is_recognized_verdict_text(verdict: str) -> bool:
    upper = verdict.strip().upper()
    return upper.startswith((
        "PASS", "UNDERFILLED", "OVERFILLED", "DEFECT",
        "EMPTY", "MIXED", "WARN", "WAITING", "SCANNING", "INSPECTING",
    ))


def sync_db_crates_to_folders(logs_dir: Path, db: Any, shift_id: Optional[int] = None) -> int:
    """Idempotently backfill/repair hierarchical shift CSVs from authoritative SQLite rows."""
    logs_root = Path(logs_dir)
    stream = getattr(db, "stream_shift_crates_for_csv", None) or db.iter_shift_crates_for_csv
    written = 0
    with closing(sqlite3.connect("")) as index:
        index.execute("PRAGMA cache_size=-2048")
        index.execute("CREATE TABLE rows(path, ts, cid, payload, seen DEFAULT 0, UNIQUE(path, ts, cid))")
        index.execute("CREATE TABLE metadata(path,ts,cid,packets,verdict,optical,compensated,db_id)")
        index.execute("CREATE INDEX metadata_folder ON metadata(path)")
        for r in stream(shift_id):
            dt = _parse_timestamp(str(r.get("created_at", "")))
            if dt is None:
                raise ValueError("invalid committed timestamp")
            ts = dt.strftime("%Y-%m-%d %H:%M:%S")
            cid = str(r["crate_id"])
            info = classify_shift(dt)
            path = str(logs_root / info.rel_dir / "audit_log.csv")
            payload = [ts, cid, info.label, r.get("verdict", ""), r["verified_packets"],
                       r["total_liters"], r["total_value_rs"], r.get("breakdown_json", "{}")]
            if index.execute("INSERT OR IGNORE INTO rows VALUES(?,?,?,?,0)", (path, ts, cid, json.dumps(payload))).rowcount:
                if r.get("raw_optical_packets") is not None and r.get("is_compensated") is not None:
                    index.execute("INSERT INTO metadata VALUES(?,?,?,?,?,?,?,?)", (
                        path,ts,cid,payload[4],payload[3],r["raw_optical_packets"],r["is_compensated"],r.get("id")))
        for (path,) in index.execute("SELECT DISTINCT path FROM rows ORDER BY path").fetchall():
            with _log_write_lock:
                target = Path(path)
                target.parent.mkdir(parents=True, exist_ok=True)
                _save_counts(target, index.execute("""
                    SELECT ts,cid,packets,verdict,optical,compensated,db_id FROM metadata WHERE path=?
                """, (path,)))
                dirty = False
                previous = ""
                if target.exists() and target.stat().st_size:
                    with target.open("rb") as original:
                        original.seek(-1, 2)
                        dirty = original.read() != b"\n"
                    with target.open(encoding="utf-8", errors="replace", newline="") as source:
                        for number, row in enumerate(csv.reader(source)):
                            if not number and row == CSV_HEADER:
                                continue
                            if not number or "\ufffd" in "".join(row):
                                dirty = True
                            if not _is_valid_csv_row(row):
                                dirty = True
                                continue
                            dirty |= previous > row[0]
                            previous = row[0]
                            key = (path, row[0], row[1])
                            saved = index.execute("SELECT payload, seen FROM rows WHERE path=? AND ts=? AND cid=?", key).fetchone()
                            if saved is None:
                                index.execute("INSERT INTO rows VALUES(?,?,?,?,1)", (*key, json.dumps(row)))
                                continue
                            expected = json.loads(saved[0])
                            parsed_bd = _try_parse_breakdown(row[7])
                            dirty |= bool(saved[1]) or row[:4] != expected[:4] or str(row[4]) != str(expected[4])
                            dirty |= _numbers(*row[4:7]) != _numbers(*expected[4:7])
                            dirty |= parsed_bd is None or parsed_bd != _parse_breakdown(expected[7])
                            index.execute("UPDATE rows SET seen=1 WHERE path=? AND ts=? AND cid=?", key)
                added = index.execute("SELECT count(*) FROM rows WHERE path=? AND seen=0", (path,)).fetchone()[0]
                if dirty:
                    _quarantine_corrupt_csv(target)
                if added or dirty:
                    rows = index.execute("SELECT payload FROM rows WHERE path=? ORDER BY ts,rowid", (path,))
                    _atomic_write_csv(target, (json.loads(row[0]) for row in rows))
                    _invalidate_csv_summary_cache(target)
                written += added
    return written


def _numbers(packets, liters, value):
    try:
        count = int(str(packets))
        volume, amount = float(liters), float(value)
        if 0 <= count < 2**63 and all(math.isfinite(v) and v >= 0 for v in (volume, amount)):
            return count, volume, amount
    except (ValueError, TypeError, OverflowError):
        return None
    return None


def _summarize_csv_checked(csv_path: Path) -> Tuple[Dict[str, Any], Optional[str]]:
    crates = 0
    passed = 0
    defects = 0
    packets = 0
    liters = 0.0
    value_rs = 0.0
    unrecognized = 0
    csv_error: Optional[str] = None

    try:
        if csv_path.is_dir():
            raise IsADirectoryError(f"Expected CSV file, found directory: {csv_path}")
        with csv_path.open("r", encoding="utf-8", newline="") as source:
            lines = csv.reader(source)
            header = next(lines, None)
            if header is not None and header != CSV_HEADER:
                csv_error = f"Invalid CSV header in {csv_path}"
            else:
                for row_num, raw_row in enumerate(lines, start=2):
                    if len(raw_row) != len(CSV_HEADER):
                        csv_error = csv_error or f"Truncated CSV row {row_num} in {csv_path}"
                        continue
                    if _parse_timestamp(raw_row[0]) is None or not raw_row[1].strip():
                        csv_error = csv_error or f"Invalid timestamp or crate id in row {row_num}"
                        continue
                    numbers = _numbers(*raw_row[4:7])
                    if numbers is None:
                        csv_error = csv_error or f"Invalid quantities in row {row_num}"
                        continue
                    if _try_parse_breakdown(raw_row[7]) is None:
                        csv_error = csv_error or f"Invalid breakdown in row {row_num}"
                        continue
                    n, volume, amount = numbers
                    if packets+n >= 2**63 or not math.isfinite(liters+volume) or not math.isfinite(value_rs+amount):
                        csv_error = csv_error or "Shift totals overflow"
                        continue
                    packets += n
                    liters += volume
                    value_rs += amount
                    crates += 1
                    verdict = str(raw_row[3])
                    level = _verdict_level_from_text(verdict)
                    if level == "pass":
                        passed += 1
                    elif level in ("defect", "warn"):
                        defects += 1
                    elif not _is_recognized_verdict_text(verdict):
                        unrecognized += 1
    except Exception as exc:
        csv_error = str(exc)

    return {
        "crate_count": crates,
        "passed_count": passed,
        "defect_count": defects,
        "total_packets": packets,
        "total_liters": round(liters, 2),
        "total_value_rs": round(value_rs, 2),
        "unrecognized_count": unrecognized,
    }, csv_error


def _summarize_csv(csv_path: Path) -> Dict[str, Any]:
    return _summarize_csv_checked(csv_path)[0]


def _summarize_csv_checked_cached(
    csv_path: Path,
    cache_key: Optional[str] = None,
) -> Optional[Tuple[Dict[str, Any], Optional[str]]]:
    """Return cached ``(metrics, csv_error)`` keyed by resolved path, mtime_ns, and size.

    Returns ``None`` if the file disappears concurrently (``FileNotFoundError``).
    Degraded/malformed CSVs (``csv_error is not None``) are not cached so external
    repairs take effect immediately.
    """
    try:
        stat_res = csv_path.stat()
    except FileNotFoundError:
        key = cache_key if cache_key is not None else _csv_cache_key(csv_path)
        with _csv_summary_cache_lock:
            _csv_summary_cache.pop(key, None)
        return None
    except OSError as exc:
        return _empty_metrics(), str(exc)

    if stat.S_ISDIR(stat_res.st_mode):
        return _empty_metrics(), f"Expected CSV file, found directory: {csv_path}"

    key = cache_key if cache_key is not None else _csv_cache_key(csv_path)
    mtime_ns = stat_res.st_mtime_ns
    size = stat_res.st_size

    with _csv_summary_cache_lock:
        cached = _csv_summary_cache.get(key)
        if cached is not None and cached[0] == mtime_ns and cached[1] == size:
            _csv_summary_cache.move_to_end(key)
            return dict(cached[2]), None

    metrics, csv_err = _summarize_csv_checked(csv_path)
    if csv_err is not None:
        with _csv_summary_cache_lock:
            _csv_summary_cache.pop(key, None)
        if not csv_path.exists():
            return None
        return dict(metrics), csv_err

    with _csv_summary_cache_lock:
        _csv_summary_cache[key] = (mtime_ns, size, dict(metrics))
        _csv_summary_cache.move_to_end(key)
        while len(_csv_summary_cache) > _CSV_SUMMARY_CACHE_MAX_ENTRIES:
            _csv_summary_cache.popitem(last=False)

    return dict(metrics), None


def _summarize_csv_cached(csv_path: Path) -> Dict[str, Any]:
    """Return cached CSV summary metrics for ``csv_path``."""
    result = _summarize_csv_checked_cached(csv_path)
    if result is None:
        return _empty_metrics()
    return result[0]


def _format_month_label(month_folder: str) -> str:
    try:
        return datetime.strptime(month_folder, "%Y-%m").strftime("%B %Y")
    except ValueError:
        return month_folder


def _format_day_label(day_folder: str) -> str:
    try:
        return datetime.strptime(day_folder, "%Y-%m-%d").strftime("%d %b %Y (%a)")
    except ValueError:
        return day_folder


def _format_week_label(week_folder: str, days: List[Dict[str, Any]]) -> str:
    base = week_folder.replace("-", " ")
    if not days:
        return base
    sorted_days = sorted(d["id"] for d in days)
    try:
        start = datetime.strptime(sorted_days[0], "%Y-%m-%d").strftime("%b %d")
        end = datetime.strptime(sorted_days[-1], "%Y-%m-%d").strftime("%b %d")
        return f"{base} ({start})" if start == end else f"{base} ({start} - {end})"
    except ValueError:
        return base


def _sum_metrics(children: List[Dict[str, Any]]) -> Dict[str, Any]:
    return {
        "crate_count": sum(c["crate_count"] for c in children),
        "passed_count": sum(c["passed_count"] for c in children),
        "defect_count": sum(c["defect_count"] for c in children),
        "total_packets": sum(c["total_packets"] for c in children),
        "total_liters": round(sum(c["total_liters"] for c in children), 2),
        "total_value_rs": round(sum(c["total_value_rs"] for c in children), 2),
        "unrecognized_count": sum(c.get("unrecognized_count", 0) for c in children),
    }


def build_logs_hierarchy(logs_dir: Path, now: Optional[datetime] = None) -> Dict[str, Any]:
    """Build the Month -> Week -> Day -> Shift folder tree with aggregated metrics."""
    resolved_root_str = _csv_cache_key(logs_dir)
    logs_root = Path(resolved_root_str)
    current_shift = classify_shift(now)
    months: List[Dict[str, Any]] = []
    errors: List[str] = []
    live_paths: set[str] = set()

    if logs_root.exists():
        month_dirs = sorted([p for p in logs_root.iterdir() if p.is_dir()], reverse=True)
        for month_dir in month_dirs:
            weeks: List[Dict[str, Any]] = []
            week_dirs = sorted([p for p in month_dir.iterdir() if p.is_dir()], reverse=True)
            for week_dir in week_dirs:
                days: List[Dict[str, Any]] = []
                day_dirs = sorted([p for p in week_dir.iterdir() if p.is_dir()], reverse=True)
                for day_dir in day_dirs:
                    shifts: List[Dict[str, Any]] = []
                    shift_order = [s["folder"] for s in (*SHIFT_DEFINITIONS, OFF_SHIFT_DEFINITION)]
                    existing_shifts = {p.name: p for p in day_dir.iterdir() if p.is_dir()}
                    for folder_name in shift_order:
                        shift_dir = existing_shifts.get(folder_name)
                        if shift_dir is None:
                            continue
                        csv_path = shift_dir / "audit_log.csv"
                        cache_key = str(csv_path)
                        summary_res = _summarize_csv_checked_cached(csv_path, cache_key=cache_key)
                        if summary_res is None:
                            continue
                        metrics, csv_err = summary_res
                        live_paths.add(cache_key)
                        defn = SHIFT_BY_FOLDER.get(folder_name, OFF_SHIFT_DEFINITION)
                        if csv_err is not None:
                            errors.append(csv_err)
                        is_current = (
                            month_dir.name == current_shift.month_folder
                            and week_dir.name == current_shift.week_folder
                            and day_dir.name == current_shift.day_folder
                            and folder_name == current_shift.folder
                        )
                        shifts.append({
                            "id": folder_name,
                            "key": defn["key"],
                            "label": defn["label"],
                            "window": defn["window"],
                            "is_current": is_current,
                            "path": f"{month_dir.name}/{week_dir.name}/{day_dir.name}/{folder_name}",
                            **metrics,
                        })
                    if shifts:
                        days.append({
                            "id": day_dir.name,
                            "label": _format_day_label(day_dir.name),
                            "shifts": shifts,
                            **_sum_metrics(shifts),
                        })
                if days:
                    weeks.append({
                        "id": week_dir.name,
                        "label": _format_week_label(week_dir.name, days),
                        "days": days,
                        **_sum_metrics(days),
                    })
            if weeks:
                months.append({
                    "id": month_dir.name,
                    "label": _format_month_label(month_dir.name),
                    "weeks": weeks,
                    **_sum_metrics(weeks),
                })

    _prune_csv_summary_cache(resolved_root_str, live_paths)

    return {
        "current_shift": current_shift.to_dict(),
        "months": months,
        "partial": bool(errors),
        "degraded": bool(errors),
        "error_count": len(errors),
        "errors": errors,
        "reconcile_error": None,
    }


def resolve_shift_csv_path(
    logs_dir: Path,
    month: str,
    week: str,
    day: str,
    shift: str,
) -> Optional[Path]:
    """Safely resolve a shift folder's CSV path via allowlisted directory traversal."""
    segments = (month, week, day, shift)
    if not all(seg and _SAFE_SEGMENT_RE.fullmatch(seg) for seg in segments):
        return None
    curr = Path(logs_dir).resolve()
    if not curr.is_dir():
        return None
    for seg in segments:
        match = next(
            (
                entry for entry in curr.iterdir()
                if entry.name == seg and entry.is_dir() and not entry.is_symlink()
            ),
            None,
        )
        if match is None:
            return None
        curr = match
    return next(
        (
            entry for entry in curr.iterdir()
            if entry.name == "audit_log.csv" and entry.is_file() and not entry.is_symlink()
        ),
        None,
    )


_VARIANT_DISPLAY_NAMES = {
    "blue_500": "Aavin Delite 500ml",
    "blue_200": "Aavin Delite 200ml",
    "red_1000": "Aavin TeaMate 1000ml",
    "red_500": "Aavin TeaMate 500ml",
    "gold_500": "Aavin Gold 500ml",
}
_VARIANT_EXPECTED_PACKETS = {
    "blue_200": 60,
    "red_1000": 12,
    "blue_500": 24,
    "red_500": 24,
    "gold_500": 24,
}


def _match_db_candidate(
    candidates: List[Dict[str, Any]],
    used_db_ids: set[int],
    csv_dt: Optional[datetime],
    day: str,
    shift: str,
    csv_packets: int,
    csv_verdict: str,
) -> Optional[Dict[str, Any]]:
    best: Optional[tuple[int, float, Dict[str, Any]]] = None
    for cand in candidates:
        db_id = int(cand["db_id"])
        if db_id in used_db_ids:
            continue
        cand_dt = _parse_timestamp(str(cand.get("created_at", "")))
        if csv_dt is not None and cand_dt is not None:
            delta = abs((csv_dt - cand_dt).total_seconds())
            cand_shift = classify_shift(cand_dt)
            same_context = (
                cand_dt.date() == csv_dt.date()
                or (cand_shift.day_folder == day and cand_shift.folder == shift)
            )
            date_ok = same_context or delta <= 5.0
        elif cand_dt is not None:
            delta = float("inf")
            cand_shift = classify_shift(cand_dt)
            date_ok = cand_shift.day_folder == day and cand_shift.folder == shift
        else:
            delta = float("inf")
            date_ok = False
        if not date_ok:
            continue
        rec = cand["record"]
        if int(rec.get("verified_packets", -1)) != csv_packets:
            continue
        rank = 0
        if delta <= 2.0:
            rank += 4
        elif delta <= 60.0:
            rank += 2
        if rec.get("verdict") == csv_verdict:
            rank += 2
        if best is None or rank > best[0] or (rank == best[0] and delta < best[1]):
            best = (rank, delta, cand)
    if best is None:
        return None
    used_db_ids.add(int(best[2]["db_id"]))
    return best[2]["record"]


def read_shift_folder_records(
    logs_dir: Path,
    month: str,
    week: str,
    day: str,
    shift: str,
    db: Any = None,
    limit: int = 500,
) -> Optional[List[Dict[str, Any]]]:
    """Read crate records for a specific month/week/day/shift folder, newest first."""
    csv_path = resolve_shift_csv_path(logs_dir, month, week, day, shift)
    if csv_path is None or not csv_path.exists():
        return None

    with open(csv_path, "r", encoding="utf-8", newline="", errors="replace") as f:
        valid = (
            (_parse_timestamp(row.get("Timestamp") or "") or datetime.min, i, row)
            for i, row in enumerate(csv.DictReader(f))
            if _numbers(row.get("Total_Packets"), row.get("Liters"), row.get("Value_Rs"))
        )
        selected = heapq.nlargest(limit, valid) if limit > 0 else sorted(valid, reverse=True)
    rows = [row for _, _, row in selected]

    crate_ids = [r.get("Crate_ID", "") for r in rows if r.get("Crate_ID")]
    db_grouped: Dict[str, List[Dict[str, Any]]] = {}
    if db is not None and crate_ids:
        if hasattr(db, "get_crates_by_ids_grouped"):
            try:
                db_grouped = db.get_crates_by_ids_grouped(crate_ids)
            except Exception:
                db_grouped = {}
        elif hasattr(db, "get_crates_by_ids"):
            try:
                flat = db.get_crates_by_ids(crate_ids)
                db_grouped = {
                    k: [{"db_id": idx + 1, "created_at": v.get("created_at", ""), "record": v}]
                    for idx, (k, v) in enumerate(flat.items())
                }
            except Exception:
                db_grouped = {}

    saved = _read_counts(csv_path, rows)
    used_db_ids: set[int] = set()
    records: List[Dict[str, Any]] = []
    for row in rows:
        cid = str(row.get("Crate_ID", ""))
        ts_raw = str(row.get("Timestamp", ""))
        dt = _parse_timestamp(ts_raw)
        verdict = str(row.get("Verdict", ""))
        packets = int(row["Total_Packets"])
        if cid in db_grouped:
            matched = _match_db_candidate(db_grouped[cid], used_db_ids, dt, day, shift, packets, verdict)
            if matched is not None:
                records.append(matched)
                continue
        breakdown = _parse_breakdown(row.get("Breakdown"))
        dominant_id = max(breakdown, key=lambda k: breakdown[k]) if breakdown else "none"
        dominant_id = {"Purple_Packet_200": "blue_200", "Red_Packet": "red_1000",
                       "Red_Packet_500": "red_500", "Yellow_Packet": "gold_500",
                       "Purple_Packet": "blue_500"}.get(dominant_id, dominant_id)
        dominant_name = _VARIANT_DISPLAY_NAMES.get(
            dominant_id,
            dominant_id.replace("_", " ").title() if dominant_id != "none" else "Standard Crate",
        )
        facts = saved.get((ts_raw, cid, packets, verdict))
        records.append({
            "crate_id": cid,
            "timestamp": dt.strftime("%H:%M:%S") if dt else ts_raw,
            "dominant_name": dominant_name,
            "dominant_id": dominant_id,
            "raw_optical_packets": facts[0] if facts else None,
            "count_provenance": "shift_index" if facts else "legacy_csv",
            "is_compensated": bool(facts[1]) if facts else None,
            "db_row_id": facts[2] if facts else None,
            "overlap_note": "Recovered from shift count index." if facts else "Legacy CSV. Optical count and compensation unavailable.",
            "verified_packets": packets,
            "total_packets": packets,
            "expected_packets": _VARIANT_EXPECTED_PACKETS.get(dominant_id, 24),
            "total_liters": float(row.get("Liters") or 0.0),
            "total_value_rs": float(row.get("Value_Rs") or 0.0),
            "verdict": verdict,
            "verdict_level": _verdict_level_from_text(verdict),
            "breakdown": breakdown,
            "snapshot_url": f"/snapshots/crate_{cid}.jpg" if cid else "",
            "thumbnail_url": f"/snapshots/thumb_{cid}.jpg" if cid else "",
        })
    return records
