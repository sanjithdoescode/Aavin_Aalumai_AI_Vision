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
import csv
from dataclasses import dataclass
from datetime import date, datetime, timedelta
import json
from pathlib import Path
import re
import threading
from typing import Any, Dict, List, Optional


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


def append_crate_to_shift_log(
    logs_dir: Path,
    dt: datetime,
    crate_record: Dict[str, Any],
) -> Path:
    """Append a single crate inspection row to its hierarchical shift CSV file."""
    info = classify_shift(dt)
    csv_path = Path(logs_dir) / info.rel_dir / "audit_log.csv"
    with _log_write_lock:
        csv_path.parent.mkdir(parents=True, exist_ok=True)
        write_header = not csv_path.exists() or csv_path.stat().st_size == 0
        with open(csv_path, "a", newline="", encoding="utf-8") as f:
            writer = csv.writer(f)
            if write_header:
                writer.writerow(CSV_HEADER)
            writer.writerow([
                dt.strftime("%Y-%m-%d %H:%M:%S"),
                crate_record.get("crate_id", ""),
                info.label,
                crate_record.get("verdict", ""),
                crate_record.get("total_packets", crate_record.get("verified_packets", 0)),
                crate_record.get("total_liters", 0.0),
                crate_record.get("total_value_rs", 0.0),
                json.dumps(crate_record.get("breakdown", {}), ensure_ascii=False),
            ])
    return csv_path


def _parse_timestamp(ts_str: str) -> Optional[datetime]:
    for fmt in ("%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S.%f"):
        try:
            return datetime.strptime(ts_str.strip(), fmt)
        except ValueError:
            continue
    try:
        return datetime.fromisoformat(ts_str.strip())
    except ValueError:
        return None


def _parse_breakdown(raw: Any) -> Dict[str, int]:
    if isinstance(raw, dict):
        return {str(k): int(v) for k, v in raw.items()}
    if not raw:
        return {}
    text = str(raw).strip()
    if not text:
        return {}
    try:
        parsed = json.loads(text)
        if isinstance(parsed, dict):
            return {str(k): int(v) for k, v in parsed.items()}
    except Exception:
        pass
    try:
        parsed = ast.literal_eval(text)
        if isinstance(parsed, dict):
            return {str(k): int(v) for k, v in parsed.items()}
    except Exception:
        pass
    return {}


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
    rows = db.iter_shift_crates_for_csv(shift_id)
    if not rows:
        return 0

    grouped: Dict[Path, List[tuple[str, str, List[Any]]]] = {}
    for r in rows:
        dt = _parse_timestamp(str(r.get("created_at", "")))
        if dt is None:
            continue
        ts_str = dt.strftime("%Y-%m-%d %H:%M:%S")
        cid = str(r.get("crate_id", ""))
        info = classify_shift(dt)
        csv_path = logs_root / info.rel_dir / "audit_log.csv"
        grouped.setdefault(csv_path, []).append((ts_str, cid, [
            ts_str,
            cid,
            info.label,
            r.get("verdict", ""),
            r.get("verified_packets", 0),
            r.get("total_liters", 0.0),
            r.get("total_value_rs", 0.0),
            r.get("breakdown_json", "{}"),
        ]))

    written = 0
    with _log_write_lock:
        for csv_path, file_rows in grouped.items():
            existing_keys: set[tuple[str, str]] = set()
            file_exists_nonempty = csv_path.exists() and csv_path.stat().st_size > 0
            if file_exists_nonempty:
                try:
                    with open(csv_path, "r", encoding="utf-8", newline="") as rf:
                        reader = csv.DictReader(rf)
                        for row in reader:
                            ts = str(row.get("Timestamp", "")).strip()
                            cid = str(row.get("Crate_ID", "")).strip()
                            if ts and cid:
                                existing_keys.add((ts, cid))
                except Exception:
                    pass
            missing = []
            for ts_str, cid, csv_row in file_rows:
                if (ts_str, cid) not in existing_keys:
                    existing_keys.add((ts_str, cid))
                    missing.append(csv_row)
            if not missing:
                continue
            csv_path.parent.mkdir(parents=True, exist_ok=True)
            mode = "a" if file_exists_nonempty else "w"
            with open(csv_path, mode, newline="", encoding="utf-8") as f:
                writer = csv.writer(f)
                if not file_exists_nonempty:
                    writer.writerow(CSV_HEADER)
                writer.writerows(missing)
            written += len(missing)
    return written


def _summarize_csv(csv_path: Path) -> Dict[str, Any]:
    crates = 0
    passed = 0
    defects = 0
    packets = 0
    liters = 0.0
    value_rs = 0.0
    unrecognized = 0

    with open(csv_path, "r", encoding="utf-8", newline="") as f:
        reader = csv.DictReader(f)
        for row in reader:
            crates += 1
            verdict = str(row.get("Verdict", ""))
            level = _verdict_level_from_text(verdict)
            if level == "pass":
                passed += 1
            elif level in ("defect", "warn"):
                defects += 1
            elif not _is_recognized_verdict_text(verdict):
                unrecognized += 1
            try:
                packets += int(float(row.get("Total_Packets") or 0))
            except ValueError:
                pass
            try:
                liters += float(row.get("Liters") or 0.0)
            except ValueError:
                pass
            try:
                value_rs += float(row.get("Value_Rs") or 0.0)
            except ValueError:
                pass

    return {
        "crate_count": crates,
        "passed_count": passed,
        "defect_count": defects,
        "total_packets": packets,
        "total_liters": round(liters, 2),
        "total_value_rs": round(value_rs, 2),
        "unrecognized_count": unrecognized,
    }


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
    logs_root = Path(logs_dir)
    current_shift = classify_shift(now)
    months: List[Dict[str, Any]] = []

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
                        if not csv_path.exists():
                            continue
                        defn = SHIFT_BY_FOLDER.get(folder_name, OFF_SHIFT_DEFINITION)
                        metrics = _summarize_csv(csv_path)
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

    return {
        "current_shift": current_shift.to_dict(),
        "months": months,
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

    rows: List[Dict[str, str]] = []
    with open(csv_path, "r", encoding="utf-8", newline="") as f:
        reader = csv.DictReader(f)
        for row in reader:
            rows.append(row)

    rows.reverse()
    if limit > 0:
        rows = rows[:limit]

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
                    k: [{"db_id": idx + 1, "created_at": "", "record": v}]
                    for idx, (k, v) in enumerate(flat.items())
                }
            except Exception:
                db_grouped = {}

    used_db_ids: set[int] = set()
    records: List[Dict[str, Any]] = []
    for row in rows:
        cid = str(row.get("Crate_ID", ""))
        ts_raw = str(row.get("Timestamp", ""))
        dt = _parse_timestamp(ts_raw)
        verdict = str(row.get("Verdict", ""))
        packets = int(float(row.get("Total_Packets") or 0))
        if cid in db_grouped:
            matched = _match_db_candidate(db_grouped[cid], used_db_ids, dt, day, shift, packets, verdict)
            if matched is not None:
                records.append(matched)
                continue
        breakdown = _parse_breakdown(row.get("Breakdown"))
        dominant_id = max(breakdown, key=lambda k: breakdown[k]) if breakdown else "none"
        dominant_name = _VARIANT_DISPLAY_NAMES.get(
            dominant_id,
            dominant_id.replace("_", " ").title() if dominant_id != "none" else "Standard Crate",
        )
        records.append({
            "crate_id": cid,
            "timestamp": dt.strftime("%H:%M:%S") if dt else ts_raw,
            "dominant_name": dominant_name,
            "dominant_id": dominant_id,
            "raw_optical_packets": packets,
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
