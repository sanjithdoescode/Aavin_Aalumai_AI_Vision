use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use aavin_core::{
    CrateRecord, DayFolderNode, FolderMetrics, LogsHierarchy, MonthFolderNode, ShiftFolderNode,
    ShiftInfo, WeekFolderNode, expected_crate_pkts, py_round, variant_by_id,
};
use anyhow::Result;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime};

use crate::db::{DbCrateCandidate, ProductionDB};

pub const CSV_HEADER: [&str; 8] = [
    "Timestamp",
    "Crate_ID",
    "Shift",
    "Verdict",
    "Total_Packets",
    "Liters",
    "Value_Rs",
    "Breakdown",
];

static LOG_WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CsvFileMeta {
    modified: SystemTime,
    size: u64,
}

#[derive(Debug, Clone)]
struct CachedCsvSummary {
    meta: CsvFileMeta,
    metrics: FolderMetrics,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CsvSummaryLookupStats {
    pub hits: usize,
    pub misses: usize,
    pub pruned: usize,
}

static CSV_SUMMARY_CACHE: LazyLock<Mutex<HashMap<PathBuf, CachedCsvSummary>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn csv_file_meta(meta: &fs::Metadata) -> Option<CsvFileMeta> {
    Some(CsvFileMeta {
        modified: meta.modified().ok()?,
        size: meta.len(),
    })
}

fn invalidate_csv_summary_cache(csv_path: &Path) {
    let mut cache = CSV_SUMMARY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.remove(csv_path);
}

pub fn clear_csv_summary_cache_for_dir(logs_dir: &Path) {
    if logs_dir.as_os_str().is_empty() {
        return;
    }
    let mut cache = CSV_SUMMARY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|path, _| !path.starts_with(logs_dir));
}

pub fn csv_summary_cache_entry_count_for_dir(logs_dir: &Path) -> usize {
    if logs_dir.as_os_str().is_empty() {
        return 0;
    }
    let cache = CSV_SUMMARY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.keys().filter(|path| path.starts_with(logs_dir)).count()
}

#[derive(Debug, Clone, Copy)]
struct ShiftDef {
    key: &'static str,
    folder: &'static str,
    label: &'static str,
    window: &'static str,
}

const MORNING_SHIFT: ShiftDef = ShiftDef {
    key: "morning",
    folder: "Morning_Shift",
    label: "Morning Shift",
    window: "09:00 - 14:00",
};
const EVENING_SHIFT: ShiftDef = ShiftDef {
    key: "evening",
    folder: "Evening_Shift",
    label: "Evening Shift",
    window: "14:00 - 21:00",
};
const NIGHT_SHIFT: ShiftDef = ShiftDef {
    key: "night",
    folder: "Night_Shift",
    label: "Night Shift",
    window: "21:00 - 06:00",
};
const OFF_SHIFT: ShiftDef = ShiftDef {
    key: "off_shift",
    folder: "Off_Shift",
    label: "Off-Shift",
    window: "06:00 - 09:00",
};

const ALL_SHIFTS: [ShiftDef; 4] = [MORNING_SHIFT, EVENING_SHIFT, NIGHT_SHIFT, OFF_SHIFT];

fn shift_by_folder(folder: &str) -> ShiftDef {
    ALL_SHIFTS
        .into_iter()
        .find(|s| s.folder == folder)
        .unwrap_or(OFF_SHIFT)
}

pub fn shift_rel_dir(info: &ShiftInfo) -> PathBuf {
    PathBuf::from(&info.month)
        .join(&info.week)
        .join(&info.day)
        .join(&info.folder)
}

/// Exact port of `web_dashboard/shift_logs.py:classify_shift`.
pub fn classify_shift(dt: NaiveDateTime) -> ShiftInfo {
    let hour = dt.time().format("%H").to_string().parse::<u32>().unwrap_or(0);
    let (defn, shift_date) = if (9..14).contains(&hour) {
        (MORNING_SHIFT, dt.date())
    } else if (14..21).contains(&hour) {
        (EVENING_SHIFT, dt.date())
    } else if hour >= 21 {
        (NIGHT_SHIFT, dt.date())
    } else if hour < 6 {
        (NIGHT_SHIFT, dt.date() - Duration::days(1))
    } else {
        (OFF_SHIFT, dt.date())
    };

    let iso_week = shift_date.iso_week().week();
    ShiftInfo {
        key: defn.key.to_string(),
        folder: defn.folder.to_string(),
        label: defn.label.to_string(),
        window: defn.window.to_string(),
        shift_date: shift_date.format("%Y-%m-%d").to_string(),
        month: shift_date.format("%Y-%m").to_string(),
        week: format!("Week-{iso_week:02}"),
        day: shift_date.format("%Y-%m-%d").to_string(),
    }
}

pub fn classify_shift_now() -> ShiftInfo {
    classify_shift(Local::now().naive_local())
}

pub fn parse_timestamp(raw: &str) -> Option<NaiveDateTime> {
    let s = raw.trim();
    for fmt in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(dt);
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(d.and_time(NaiveTime::MIN));
    }
    None
}

/// Tolerant breakdown parser supporting both JSON (`{"blue_500": 24}`)
/// and legacy Python repr dicts (`{'red_500': 23, 'gold_500': 1}`).
pub fn parse_breakdown(raw: &str) -> BTreeMap<String, i64> {
    let text = raw.trim();
    if text.is_empty() {
        return BTreeMap::new();
    }
    if let Ok(map) = serde_json::from_str::<BTreeMap<String, i64>>(text) {
        return map;
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(text)
        && let Some(obj) = val.as_object()
    {
        return obj
            .iter()
            .filter_map(|(k, v)| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).map(|n| (k.clone(), n)))
            .collect();
    }
    // Legacy Python dict literal fallback: replace single quotes safely when valid dict shape
    if text.starts_with('{') && text.ends_with('}') {
        let converted = text.replace('\'', "\"");
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&converted)
            && let Some(obj) = val.as_object()
        {
            return obj
                .iter()
                .filter_map(|(k, v)| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).map(|n| (k.clone(), n)))
                .collect();
        }
    }
    BTreeMap::new()
}

pub fn verdict_level_from_text(verdict: &str) -> &'static str {
    let upper = verdict.trim().to_ascii_uppercase();
    if upper.starts_with("PASS") {
        "pass"
    } else if upper.starts_with("UNDERFILLED")
        || upper.starts_with("OVERFILLED")
        || upper.starts_with("DEFECT")
    {
        "defect"
    } else if upper.starts_with("EMPTY")
        || upper.starts_with("MIXED")
        || upper.starts_with("WARN")
    {
        "warn"
    } else {
        "normal"
    }
}

pub fn is_recognized_verdict_text(verdict: &str) -> bool {
    let upper = verdict.trim().to_ascii_uppercase();
    upper.starts_with("PASS")
        || upper.starts_with("UNDERFILLED")
        || upper.starts_with("OVERFILLED")
        || upper.starts_with("DEFECT")
        || upper.starts_with("EMPTY")
        || upper.starts_with("MIXED")
        || upper.starts_with("WARN")
        || upper.starts_with("WAITING")
        || upper.starts_with("SCANNING")
        || upper.starts_with("INSPECTING")
}

fn is_safe_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Exact port of `web_dashboard/shift_logs.py:resolve_shift_csv_path`.
pub fn resolve_shift_csv_path(
    logs_dir: &Path,
    month: &str,
    week: &str,
    day: &str,
    shift: &str,
) -> Option<PathBuf> {
    if ![month, week, day, shift].into_iter().all(is_safe_segment) {
        return None;
    }
    let root = fs::canonicalize(logs_dir).ok()?;
    let rel = PathBuf::from(month).join(week).join(day).join(shift).join("audit_log.csv");
    if rel.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir)) {
        return None;
    }
    let candidate = root.join(rel);
    let resolved = fs::canonicalize(&candidate).ok()?;
    if !resolved.starts_with(&root) || resolved == root {
        return None;
    }
    Some(resolved)
}

pub fn append_crate_to_shift_log(
    logs_dir: &Path,
    dt: NaiveDateTime,
    rec: &CrateRecord,
) -> Result<PathBuf> {
    let info = classify_shift(dt);
    let csv_path = logs_dir.join(shift_rel_dir(&info)).join("audit_log.csv");
    let _guard = LOG_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = csv_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let write_header = !csv_path.exists() || fs::metadata(&csv_path).map(|m| m.len() == 0).unwrap_or(true);
    let file = OpenOptions::new().create(true).append(true).open(&csv_path)?;
    let mut wtr = csv::Writer::from_writer(file);
    if write_header {
        wtr.write_record(CSV_HEADER)?;
    }
    wtr.write_record([
        dt.format("%Y-%m-%d %H:%M:%S").to_string(),
        rec.crate_id.clone(),
        info.label,
        rec.verdict.clone(),
        rec.total_packets.to_string(),
        rec.total_liters.to_string(),
        rec.total_value_rs.to_string(),
        serde_json::to_string(&rec.breakdown)?,
    ])?;
    wtr.flush()?;
    invalidate_csv_summary_cache(&csv_path);
    Ok(csv_path)
}

fn summarize_csv(csv_path: &Path) -> FolderMetrics {
    let mut m = FolderMetrics::default();
    let Ok(mut rdr) = csv::Reader::from_path(csv_path) else {
        return m;
    };
    let headers = match rdr.headers() {
        Ok(h) => h.clone(),
        Err(_) => return m,
    };
    let idx_of = |name: &str| headers.iter().position(|h| h == name);
    let i_verdict = idx_of("Verdict");
    let i_pkts = idx_of("Total_Packets");
    let i_liters = idx_of("Liters");
    let i_val = idx_of("Value_Rs");

    for rec in rdr.records().flatten() {
        m.crate_count += 1;
        if let Some(i) = i_verdict {
            let vtext = rec.get(i).unwrap_or("");
            match verdict_level_from_text(vtext) {
                "pass" => m.passed_count += 1,
                "defect" | "warn" => m.defect_count += 1,
                _ => {
                    if !is_recognized_verdict_text(vtext) {
                        m.unrecognized_count += 1;
                    }
                }
            }
        }
        if let Some(i) = i_pkts
            && let Ok(v) = rec.get(i).unwrap_or("0").parse::<f64>()
        {
            m.total_packets += v as i64;
        }
        if let Some(i) = i_liters
            && let Ok(v) = rec.get(i).unwrap_or("0").parse::<f64>()
        {
            m.total_liters += v;
        }
        if let Some(i) = i_val
            && let Ok(v) = rec.get(i).unwrap_or("0").parse::<f64>()
        {
            m.total_value_rs += v;
        }
    }
    m.total_liters = py_round(m.total_liters, 2);
    m.total_value_rs = py_round(m.total_value_rs, 2);
    m
}

/// Idempotently backfill/repair hierarchical shift `audit_log.csv` files from
/// authoritative SQLite `crates` rows without duplicating existing entries.
pub fn reconcile_db_to_shift_logs(
    logs_dir: &Path,
    db: &ProductionDB,
    shift_id: Option<i64>,
) -> Result<usize> {
    let rows = db.iter_shift_crates_for_csv_export(shift_id)?;
    if rows.is_empty() {
        return Ok(0);
    }

    let mut grouped: BTreeMap<PathBuf, Vec<(String, String, crate::db::CsvExportRow, ShiftInfo)>> =
        BTreeMap::new();
    for r in rows {
        let Some(dt) = parse_timestamp(&r.created_at) else {
            continue;
        };
        let ts_str = dt.format("%Y-%m-%d %H:%M:%S").to_string();
        let info = classify_shift(dt);
        let csv_path = logs_dir.join(shift_rel_dir(&info)).join("audit_log.csv");
        grouped
            .entry(csv_path)
            .or_default()
            .push((ts_str, r.crate_id.clone(), r, info));
    }

    let _guard = LOG_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut appended = 0usize;
    for (csv_path, entries) in grouped {
        if let Some(parent) = csv_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut existing_keys: HashSet<(String, String)> = HashSet::new();
        let file_exists_nonempty =
            csv_path.exists() && fs::metadata(&csv_path).map(|m| m.len() > 0).unwrap_or(false);
        if file_exists_nonempty && let Ok(mut rdr) = csv::Reader::from_path(&csv_path) {
            let hdrs = rdr.headers().ok().cloned();
            let i_ts = hdrs.as_ref().and_then(|h| h.iter().position(|c| c == "Timestamp"));
            let i_cid = hdrs.as_ref().and_then(|h| h.iter().position(|c| c == "Crate_ID"));
            for rec in rdr.records().flatten() {
                if let (Some(ti), Some(ci)) = (i_ts, i_cid) {
                    let ts = rec.get(ti).unwrap_or("").trim().to_string();
                    let cid = rec.get(ci).unwrap_or("").trim().to_string();
                    if !ts.is_empty() && !cid.is_empty() {
                        existing_keys.insert((ts, cid));
                    }
                }
            }
        }
        let missing: Vec<_> = entries
            .into_iter()
            .filter(|(ts, cid, _, _)| existing_keys.insert((ts.clone(), cid.clone())))
            .collect();
        if missing.is_empty() {
            continue;
        }
        let write_header = !file_exists_nonempty;
        let file = OpenOptions::new().create(true).append(true).open(&csv_path)?;
        let mut wtr = csv::Writer::from_writer(file);
        if write_header {
            wtr.write_record(CSV_HEADER)?;
        }
        for (ts_str, cid, r, info) in missing {
            wtr.write_record([
                ts_str,
                cid,
                info.label,
                r.verdict,
                r.verified_packets.to_string(),
                r.total_liters.to_string(),
                r.total_value_rs.to_string(),
                r.breakdown_json,
            ])?;
            appended += 1;
        }
        wtr.flush()?;
        invalidate_csv_summary_cache(&csv_path);
    }
    Ok(appended)
}

fn sum_metrics<'a>(iter: impl Iterator<Item = &'a FolderMetrics>) -> FolderMetrics {
    let mut out = FolderMetrics::default();
    for m in iter {
        out.crate_count += m.crate_count;
        out.passed_count += m.passed_count;
        out.defect_count += m.defect_count;
        out.total_packets += m.total_packets;
        out.total_liters += m.total_liters;
        out.total_value_rs += m.total_value_rs;
        out.unrecognized_count += m.unrecognized_count;
    }
    out.total_liters = py_round(out.total_liters, 2);
    out.total_value_rs = py_round(out.total_value_rs, 2);
    out
}

fn format_month_label(folder: &str) -> String {
    NaiveDate::parse_from_str(&format!("{folder}-01"), "%Y-%m-%d")
        .map(|d| d.format("%B %Y").to_string())
        .unwrap_or_else(|_| folder.to_string())
}

fn format_day_label(folder: &str) -> String {
    NaiveDate::parse_from_str(folder, "%Y-%m-%d")
        .map(|d| d.format("%d %b %Y (%a)").to_string())
        .unwrap_or_else(|_| folder.to_string())
}

fn format_week_label(week_folder: &str, days: &[DayFolderNode]) -> String {
    let base = week_folder.replace('-', " ");
    if days.is_empty() {
        return base;
    }
    let mut ids: Vec<&str> = days.iter().map(|d| d.id.as_str()).collect();
    ids.sort_unstable();
    let fmt = |s: &str| {
        NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .ok()
            .map(|d| d.format("%b %d").to_string())
    };
    match (fmt(ids[0]), fmt(ids[ids.len() - 1])) {
        (Some(start), Some(end)) if start == end => format!("{base} ({start})"),
        (Some(start), Some(end)) => format!("{base} ({start} - {end})"),
        _ => base,
    }
}

fn sorted_subdirs_desc(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.is_dir() {
                Some((e.file_name().to_string_lossy().to_string(), p))
            } else {
                None
            }
        })
        .collect();
    dirs.sort_by(|a, b| b.0.cmp(&a.0));
    dirs
}

fn summarize_csv_cached(
    csv_path: &Path,
    stats: &mut CsvSummaryLookupStats,
) -> Option<FolderMetrics> {
    let fs_meta = fs::metadata(csv_path).ok()?;
    let Some(meta_key) = csv_file_meta(&fs_meta) else {
        stats.misses += 1;
        return Some(summarize_csv(csv_path));
    };

    {
        let cache = CSV_SUMMARY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get(csv_path)
            && entry.meta == meta_key
        {
            stats.hits += 1;
            return Some(entry.metrics.clone());
        }
    }

    stats.misses += 1;
    let metrics = summarize_csv(csv_path);

    {
        let mut cache = CSV_SUMMARY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.insert(
            csv_path.to_path_buf(),
            CachedCsvSummary {
                meta: meta_key,
                metrics: metrics.clone(),
            },
        );
    }

    Some(metrics)
}

pub fn build_logs_hierarchy_with_stats(
    logs_dir: &Path,
    now: NaiveDateTime,
) -> (LogsHierarchy, CsvSummaryLookupStats) {
    let current = classify_shift(now);
    let mut months = Vec::new();
    let mut stats = CsvSummaryLookupStats::default();
    let mut live_paths = HashSet::new();

    if logs_dir.exists() {
        for (month_name, month_dir) in sorted_subdirs_desc(logs_dir) {
            let mut weeks = Vec::new();
            for (week_name, week_dir) in sorted_subdirs_desc(&month_dir) {
                let mut days = Vec::new();
                for (day_name, day_dir) in sorted_subdirs_desc(&week_dir) {
                    let mut shifts = Vec::new();
                    for defn in ALL_SHIFTS {
                        let csv_path = day_dir.join(defn.folder).join("audit_log.csv");
                        let Some(metrics) = summarize_csv_cached(&csv_path, &mut stats) else {
                            continue;
                        };
                        live_paths.insert(csv_path);
                        let def_info = shift_by_folder(defn.folder);
                        let is_current = month_name == current.month
                            && week_name == current.week
                            && day_name == current.day
                            && defn.folder == current.folder;
                        shifts.push(ShiftFolderNode {
                            id: defn.folder.to_string(),
                            key: def_info.key.to_string(),
                            label: def_info.label.to_string(),
                            window: def_info.window.to_string(),
                            is_current,
                            path: format!("{month_name}/{week_name}/{day_name}/{}", defn.folder),
                            metrics,
                        });
                    }
                    if !shifts.is_empty() {
                        let metrics = sum_metrics(shifts.iter().map(|s| &s.metrics));
                        days.push(DayFolderNode {
                            id: day_name.clone(),
                            label: format_day_label(&day_name),
                            shifts,
                            metrics,
                        });
                    }
                }
                if !days.is_empty() {
                    let metrics = sum_metrics(days.iter().map(|d| &d.metrics));
                    weeks.push(WeekFolderNode {
                        id: week_name.clone(),
                        label: format_week_label(&week_name, &days),
                        days,
                        metrics,
                    });
                }
            }
            if !weeks.is_empty() {
                let metrics = sum_metrics(weeks.iter().map(|w| &w.metrics));
                months.push(MonthFolderNode {
                    id: month_name.clone(),
                    label: format_month_label(&month_name),
                    weeks,
                    metrics,
                });
            }
        }
    }

    if !logs_dir.as_os_str().is_empty() {
        let mut cache = CSV_SUMMARY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let before = cache.len();
        cache.retain(|path, _| !path.starts_with(logs_dir) || live_paths.contains(path));
        stats.pruned = before - cache.len();
    }

    (
        LogsHierarchy {
            current_shift: current,
            months,
        },
        stats,
    )
}

pub fn build_logs_hierarchy(logs_dir: &Path, now: NaiveDateTime) -> LogsHierarchy {
    build_logs_hierarchy_with_stats(logs_dir, now).0
}

fn title_case_id(id: &str) -> String {
    id.split('_')
        .map(|w| {
            let mut chs = w.chars();
            match chs.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chs.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn match_db_candidate<'a>(
    candidates: &'a [DbCrateCandidate],
    used_db_ids: &mut HashSet<i64>,
    csv_dt: Option<NaiveDateTime>,
    day: &str,
    shift: &str,
    csv_packets: i64,
    csv_verdict: &str,
) -> Option<&'a CrateRecord> {
    let mut best: Option<(i32, i64, &'a DbCrateCandidate)> = None;
    for cand in candidates {
        if used_db_ids.contains(&cand.db_id) {
            continue;
        }
        let cand_dt = parse_timestamp(&cand.created_at);
        let (date_ok, delta_secs) = match (csv_dt, cand_dt) {
            (Some(cdt), Some(kdt)) => {
                let delta = (cdt - kdt).num_seconds().abs();
                let cand_shift = classify_shift(kdt);
                let same_context = kdt.date() == cdt.date()
                    || (cand_shift.day == day && cand_shift.folder == shift);
                (same_context || delta <= 5, delta)
            }
            (None, Some(kdt)) => {
                let cand_shift = classify_shift(kdt);
                (cand_shift.day == day && cand_shift.folder == shift, i64::MAX)
            }
            _ => (false, i64::MAX),
        };
        if !date_ok {
            continue;
        }
        if cand.record.verified_packets != csv_packets {
            continue;
        }
        let mut rank = 0i32;
        if delta_secs <= 2 {
            rank += 4;
        } else if delta_secs <= 60 {
            rank += 2;
        }
        if cand.record.verdict == csv_verdict {
            rank += 2;
        }
        let better = match best {
            None => true,
            Some((b_rank, b_delta, _)) => rank > b_rank || (rank == b_rank && delta_secs < b_delta),
        };
        if better {
            best = Some((rank, delta_secs, cand));
        }
    }
    best.map(|(_, _, c)| {
        used_db_ids.insert(c.db_id);
        &c.record
    })
}

pub fn read_shift_folder_records(
    logs_dir: &Path,
    month: &str,
    week: &str,
    day: &str,
    shift: &str,
    db: Option<&ProductionDB>,
    limit: usize,
) -> Option<Vec<CrateRecord>> {
    let csv_path = resolve_shift_csv_path(logs_dir, month, week, day, shift)?;
    let mut rdr = csv::Reader::from_path(&csv_path).ok()?;
    let headers = rdr.headers().ok()?.clone();
    let idx_of = |name: &str| headers.iter().position(|h| h == name);
    let i_ts = idx_of("Timestamp");
    let i_cid = idx_of("Crate_ID");
    let i_verdict = idx_of("Verdict");
    let i_pkts = idx_of("Total_Packets");
    let i_liters = idx_of("Liters");
    let i_val = idx_of("Value_Rs");
    let i_bd = idx_of("Breakdown");

    let mut rows: Vec<csv::StringRecord> = if limit > 0 {
        let mut ring = VecDeque::with_capacity(limit);
        for rec in rdr.records().flatten() {
            if ring.len() == limit {
                ring.pop_front();
            }
            ring.push_back(rec);
        }
        ring.into_iter().collect()
    } else {
        rdr.records().flatten().collect()
    };
    rows.reverse();

    let crate_ids: Vec<String> = rows
        .iter()
        .filter_map(|r| i_cid.and_then(|i| r.get(i)).filter(|s| !s.is_empty()).map(str::to_string))
        .collect();
    let db_by_id = db
        .and_then(|d| d.get_crates_by_ids_grouped(&crate_ids).ok())
        .unwrap_or_default();
    let mut used_db_ids = HashSet::new();

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let cid = i_cid.and_then(|i| row.get(i)).unwrap_or("").to_string();
        let ts_raw = i_ts.and_then(|i| row.get(i)).unwrap_or("");
        let dt = parse_timestamp(ts_raw);
        let verdict = i_verdict.and_then(|i| row.get(i)).unwrap_or("").to_string();
        let packets = i_pkts
            .and_then(|i| row.get(i))
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0) as i64;

        if let Some(candidates) = db_by_id.get(&cid)
            && let Some(rec) =
                match_db_candidate(candidates, &mut used_db_ids, dt, day, shift, packets, &verdict)
        {
            out.push(rec.clone());
            continue;
        }
        let bd_raw = i_bd.and_then(|i| row.get(i)).unwrap_or("");
        let breakdown = parse_breakdown(bd_raw);
        let dominant_id = breakdown
            .iter()
            .max_by_key(|(_, v)| **v)
            .map(|(k, _)| k.clone())
            .unwrap_or_else(|| "none".to_string());
        let liters = i_liters
            .and_then(|i| row.get(i))
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        let val = i_val
            .and_then(|i| row.get(i))
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        let dominant_name = variant_by_id(&dominant_id)
            .map(|v| v.name.to_string())
            .unwrap_or_else(|| {
                if dominant_id != "none" {
                    title_case_id(&dominant_id)
                } else {
                    "Standard Crate".to_string()
                }
            });
        let expected_packets = if dominant_id != "none" {
            expected_crate_pkts(&dominant_id)
        } else {
            24
        };

        out.push(CrateRecord {
            dominant_name,
            snapshot_url: if !cid.is_empty() {
                format!("/snapshots/crate_{cid}.jpg")
            } else {
                String::new()
            },
            thumbnail_url: if !cid.is_empty() {
                format!("/snapshots/thumb_{cid}.jpg")
            } else {
                String::new()
            },
            crate_id: cid,
            timestamp: dt.map(|d| d.format("%H:%M:%S").to_string()).unwrap_or_else(|| ts_raw.to_string()),
            dominant_id,
            raw_optical_packets: packets,
            verified_packets: packets,
            total_packets: packets,
            is_compensated: false,
            overlap_note: String::new(),
            expected_packets,
            total_liters: liters,
            total_value_rs: val,
            verdict_level: verdict_level_from_text(&verdict).to_string(),
            verdict,
            breakdown,
            db_row_id: None,
            id_ambiguous: None,
        });
    }
    Some(out)
}
