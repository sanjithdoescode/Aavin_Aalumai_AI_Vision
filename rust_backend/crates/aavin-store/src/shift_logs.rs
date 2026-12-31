use std::collections::{BTreeMap, HashMap, HashSet};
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
    inode: u64,
    changed: (i64, i64),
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
    use std::os::unix::fs::MetadataExt;
    Some(CsvFileMeta {
        inode: meta.ino(),
        changed: (meta.ctime(), meta.ctime_nsec()),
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
    cache
        .keys()
        .filter(|path| path.starts_with(logs_dir))
        .count()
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
    let hour = dt
        .time()
        .format("%H")
        .to_string()
        .parse::<u32>()
        .unwrap_or(0);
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

fn parse_breakdown_value(val: serde_json::Value) -> Option<BTreeMap<String, i64>> {
    let obj = val.as_object()?;
    let mut out = BTreeMap::new();
    for (k, v) in obj {
        if k.trim().is_empty() {
            return None;
        }
        let n = if let Some(i) = v.as_i64() {
            i
        } else if let Some(f) = v.as_f64()
            && f.is_finite()
            && f.fract() == 0.0
            && f >= 0.0
            && f <= i64::MAX as f64
        {
            f as i64
        } else {
            return None;
        };
        if n < 0 {
            return None;
        }
        out.insert(k.clone(), n);
    }
    Some(out)
}

pub fn try_parse_breakdown(raw: &str) -> Option<BTreeMap<String, i64>> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(text) {
        return parse_breakdown_value(val);
    }
    // Legacy Python dict literal fallback: replace single quotes safely when valid dict shape
    if text.starts_with('{') && text.ends_with('}') {
        let converted = text.replace('\'', "\"");
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&converted) {
            return parse_breakdown_value(val);
        }
    }
    None
}

/// Tolerant breakdown parser supporting both JSON (`{"blue_500": 24}`)
/// and legacy Python repr dicts (`{'red_500': 23, 'gold_500': 1}`).
pub fn parse_breakdown(raw: &str) -> BTreeMap<String, i64> {
    try_parse_breakdown(raw).unwrap_or_default()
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
    } else if upper.starts_with("EMPTY") || upper.starts_with("MIXED") || upper.starts_with("WARN")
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
    let rel = PathBuf::from(month)
        .join(week)
        .join(day)
        .join(shift)
        .join("audit_log.csv");
    if rel
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir))
    {
        return None;
    }
    let candidate = root.join(rel);
    let resolved = fs::canonicalize(&candidate).ok()?;
    if !resolved.starts_with(&root) || resolved == root {
        return None;
    }
    Some(resolved)
}

// Single writer. Keep the last validated file identity, never a copy of a shift.
static LAST_APPEND: Mutex<Option<(PathBuf, CsvFileMeta)>> = Mutex::new(None);

fn checkpoint(path: &Path) {
    let meta = fs::metadata(path).ok().and_then(|m| csv_file_meta(&m));
    *LAST_APPEND.lock().unwrap_or_else(|e| e.into_inner()) = meta.map(|m| (path.to_owned(), m));
}

fn visit_csv(path: &Path, mut accept: impl FnMut(Vec<String>) -> Result<()>) -> Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    if !path.try_exists()? {
        return Ok(true);
    }
    let mut file = fs::File::open(path)?;
    anyhow::ensure!(file.metadata()?.is_file(), "expected a regular CSV");
    if file.metadata()?.len() == 0 {
        return Ok(true);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    file.rewind()?;
    let mut healthy = last[0] == b'\n';
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .has_headers(false)
        .from_reader(file);
    for (index, result) in reader.records().enumerate() {
        let record = match result {
            Ok(row) => row,
            Err(error) if error.is_io_error() => return Err(error.into()),
            Err(_) => {
                healthy = false;
                continue;
            }
        };
        if index == 0 {
            if record.iter().eq(CSV_HEADER) {
                continue;
            }
            healthy = false;
        }
        if record.len() != CSV_HEADER.len()
            || parse_timestamp(&record[0]).is_none()
            || record[1].trim().is_empty()
            || csv_numbers(&record[4], &record[5], &record[6]).is_none()
            || try_parse_breakdown(&record[7]).is_none()
        {
            healthy = false;
            continue;
        }
        accept(record.iter().map(String::from).collect())?;
    }
    Ok(healthy)
}

fn quarantine_corrupt_csv(csv_path: &Path) -> Result<()> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let backup = csv_path.with_file_name(format!(
        "audit_log.csv.corrupt-{}-{nanos}",
        std::process::id()
    ));
    let mut dest = fs::File::create_new(&backup)?;
    std::io::copy(&mut fs::File::open(csv_path)?, &mut dest)?;
    dest.sync_all()?;
    fs::File::open(csv_path.parent().unwrap())?.sync_all()?;
    Ok(())
}

fn atomic_write_csv(
    csv_path: &Path,
    rows: impl IntoIterator<Item = Result<Vec<String>>>,
) -> Result<()> {
    let parent = csv_path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = parent.join(format!(".tmp_audit_{}_{nanos}.csv", std::process::id()));
    let tmp_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;
    let write_res = (|| -> Result<()> {
        let mut wtr = csv::WriterBuilder::new().from_writer(tmp_file);
        wtr.write_record(CSV_HEADER)?;
        for row in rows {
            wtr.write_record(row?)?;
        }
        let mut inner = wtr.into_inner()?;
        std::io::Write::flush(&mut inner)?;
        inner.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp_path, csv_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e.into());
    }
    fs::File::open(parent)?.sync_all()?;
    checkpoint(csv_path);
    invalidate_csv_summary_cache(csv_path);
    Ok(())
}

// Keep the public eight-column CSV stable. This rebuildable, per-folder index
// is shared with web_dashboard/shift_logs.py and never contributes to totals.
const COUNT_INDEX: &str = "audit_counts_v1.db";
const SAVE_COUNTS: &str = "INSERT INTO counts_v1 VALUES(?,?,?,?,?,?,?)
    ON CONFLICT(ts,cid) DO UPDATE SET packets=excluded.packets, verdict=excluded.verdict,
    optical=excluded.optical, compensated=excluded.compensated,
    db_id=COALESCE(excluded.db_id,counts_v1.db_id)";

fn count_index(path: &Path) -> Result<rusqlite::Connection> {
    fs::create_dir_all(path.parent().unwrap())?;
    let conn = rusqlite::Connection::open(path.with_file_name(COUNT_INDEX))?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS counts_v1(
        ts TEXT,cid TEXT,packets INTEGER,verdict TEXT,optical INTEGER,compensated INTEGER,
        db_id INTEGER, PRIMARY KEY(ts,cid))",
    )?;
    Ok(conn)
}

pub fn append_crate_to_shift_log(
    logs_dir: &Path,
    dt: NaiveDateTime,
    rec: &CrateRecord,
) -> Result<PathBuf> {
    let path = shift_csv_path(logs_dir, dt);
    append_shift_rows(&path, &[(dt, rec)])?;
    Ok(path)
}

fn shift_csv_path(logs_dir: &Path, dt: NaiveDateTime) -> PathBuf {
    logs_dir
        .join(shift_rel_dir(&classify_shift(dt)))
        .join("audit_log.csv")
}

/// Preserve arrival order within each shift, including batches crossing midnight.
pub fn append_crates_to_shift_logs<'a>(
    logs_dir: &Path,
    records: impl IntoIterator<Item = (NaiveDateTime, &'a CrateRecord)>,
) -> Result<()> {
    let mut groups = BTreeMap::new();
    for (dt, rec) in records {
        groups
            .entry(shift_csv_path(logs_dir, dt))
            .or_insert_with(Vec::new)
            .push((dt, rec));
    }
    for (path, rows) in groups {
        append_shift_rows(&path, &rows)?;
    }
    Ok(())
}

fn append_shift_rows(csv_path: &Path, records: &[(NaiveDateTime, &CrateRecord)]) -> Result<()> {
    let mut new_rows = Vec::with_capacity(records.len());
    for (dt, rec) in records {
        new_rows.push(vec![
            dt.format("%Y-%m-%d %H:%M:%S").to_string(),
            rec.crate_id.clone(),
            classify_shift(*dt).label,
            rec.verdict.clone(),
            rec.total_packets.to_string(),
            rec.total_liters.to_string(),
            rec.total_value_rs.to_string(),
            serde_json::to_string(&rec.breakdown)?,
        ]);
    }
    let _guard = LOG_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Only CSV rows are enumerated. Commit their metadata together before
    // exposing any rows, so interrupted writes cannot create phantom counts.
    let mut index = count_index(csv_path)?;
    let tx = index.transaction()?;
    {
        let mut save = tx.prepare(SAVE_COUNTS)?;
        for ((_, rec), row) in records.iter().zip(&new_rows) {
            save.execute(rusqlite::params![
                row[0],
                rec.crate_id,
                rec.total_packets,
                rec.verdict,
                rec.raw_optical_packets,
                rec.is_compensated,
                rec.db_row_id
            ])?;
        }
    }
    tx.commit()?;
    if csv_path.try_exists()? && fs::metadata(csv_path)?.len() > 0 {
        let known = LAST_APPEND.lock().unwrap_or_else(|e| e.into_inner()).take();
        let meta = fs::metadata(csv_path)?;
        if !known.is_some_and(|(path, old)| path == csv_path && Some(old) == csv_file_meta(&meta))
            && !visit_csv(csv_path, |_| Ok(()))?
        {
            quarantine_corrupt_csv(csv_path)?;
            let mut rows = Vec::new();
            visit_csv(csv_path, |row| {
                rows.push(Ok(row));
                Ok(())
            })?;
            rows.extend(new_rows.into_iter().map(Ok));
            atomic_write_csv(csv_path, rows)?;
            return Ok(());
        }
        let file = OpenOptions::new().append(true).open(csv_path)?;
        let mut wtr = csv::Writer::from_writer(file);
        for row in new_rows {
            wtr.write_record(row)?;
        }
        let mut inner = wtr.into_inner()?;
        std::io::Write::flush(&mut inner)?;
        inner.sync_data()?;
        checkpoint(csv_path);
        invalidate_csv_summary_cache(csv_path);
        return Ok(());
    }
    atomic_write_csv(csv_path, new_rows.into_iter().map(Ok))?;
    Ok(())
}

fn csv_numbers(packets: &str, liters: &str, value: &str) -> Option<(i64, f64, f64)> {
    let p = packets.parse::<i64>().ok()?;
    let l = liters.parse::<f64>().ok()?;
    let v = value.parse::<f64>().ok()?;
    (p >= 0 && l.is_finite() && v.is_finite() && l >= 0. && v >= 0.).then_some((p, l, v))
}

fn summarize_csv_checked(csv_path: &Path) -> Result<(FolderMetrics, Option<String>)> {
    if csv_path.is_dir() {
        anyhow::bail!(
            "Expected shift CSV file, found directory: {}",
            csv_path.display()
        );
    }
    let mut m = FolderMetrics::default();
    let mut err_msg: Option<String> = None;
    let raw = fs::read(csv_path)?;
    let text = match std::str::from_utf8(&raw) {
        Ok(s) => std::borrow::Cow::Borrowed(s),
        Err(_) => {
            err_msg = Some(format!("Invalid UTF-8 in {}", csv_path.display()));
            String::from_utf8_lossy(&raw)
        }
    };
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .has_headers(false)
        .from_reader(text.as_bytes());
    let mut iter = rdr.records();
    let Some(hdr_res) = iter.next() else {
        return Ok((m, err_msg));
    };
    let Ok(hdr) = hdr_res else {
        return Ok((
            m,
            Some(format!("Malformed CSV header in {}", csv_path.display())),
        ));
    };
    if hdr.len() != CSV_HEADER.len() || !hdr.iter().zip(CSV_HEADER.iter()).all(|(a, &b)| a == b) {
        return Ok((
            m,
            Some(format!("Unrecognized CSV header in {}", csv_path.display())),
        ));
    }

    for (idx, rec_res) in iter.enumerate() {
        let Ok(rec) = rec_res else {
            err_msg.get_or_insert_with(|| {
                format!("Malformed CSV row {} in {}", idx + 2, csv_path.display())
            });
            continue;
        };
        if rec.len() != CSV_HEADER.len() {
            err_msg.get_or_insert_with(|| {
                format!("Truncated CSV row {} in {}", idx + 2, csv_path.display())
            });
            continue;
        }
        if parse_timestamp(&rec[0]).is_none() || rec[1].trim().is_empty() {
            err_msg.get_or_insert_with(|| {
                format!(
                    "Invalid timestamp or crate id at row {} in {}",
                    idx + 2,
                    csv_path.display()
                )
            });
            continue;
        }
        let Some((p, l, v)) = csv_numbers(&rec[4], &rec[5], &rec[6]) else {
            err_msg.get_or_insert_with(|| format!("Invalid quantities at row {}", idx + 2));
            continue;
        };
        if try_parse_breakdown(&rec[7]).is_none() {
            err_msg.get_or_insert_with(|| format!("Invalid breakdown at row {}", idx + 2));
            continue;
        }
        let Some(total) = m.total_packets.checked_add(p) else {
            err_msg.get_or_insert_with(|| "Packet total overflow".to_string());
            continue;
        };
        if !(m.total_liters + l).is_finite() || !(m.total_value_rs + v).is_finite() {
            err_msg.get_or_insert_with(|| "Shift totals overflow".to_string());
            continue;
        }
        m.total_packets = total;
        m.total_liters += l;
        m.total_value_rs += v;
        m.crate_count += 1;
        let vtext = rec.get(3).unwrap_or("");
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
    m.total_liters = py_round(m.total_liters, 2);
    m.total_value_rs = py_round(m.total_value_rs, 2);
    Ok((m, err_msg))
}

/// Idempotently backfill/repair hierarchical shift `audit_log.csv` files from
/// authoritative SQLite `crates` rows without duplicating existing entries.
pub fn reconcile_db_to_shift_logs(
    logs_dir: &Path,
    db: &ProductionDB,
    shift_id: Option<i64>,
) -> Result<usize> {
    reconcile_db_to_shift_logs_scoped(logs_dir, db, shift_id.as_ref().map(std::slice::from_ref))
}

fn reconcile_folder(index: &rusqlite::Connection, path: &Path) -> Result<usize> {
    use rusqlite::params;
    let _guard = LOG_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let folder = path.to_string_lossy();
    {
        let mut counts = count_index(path)?;
        let tx = counts.transaction()?;
        let mut select = index.prepare(
            "SELECT ts,cid,packets,verdict,optical,compensated,db_id FROM metadata WHERE folder=?",
        )?;
        let mut cursor = select.query([&folder])?;
        let mut save = tx.prepare(SAVE_COUNTS)?;
        while let Some(row) = cursor.next()? {
            save.execute(rusqlite::params![
                row.get_ref(0)?,
                row.get_ref(1)?,
                row.get_ref(2)?,
                row.get_ref(3)?,
                row.get_ref(4)?,
                row.get_ref(5)?,
                row.get_ref(6)?
            ])?;
        }
        drop(save);
        tx.commit()?;
    }
    let mut changed = false;
    let mut prev = String::new();
    let mut insert = index.prepare(
        "INSERT INTO rows VALUES(?1,?2,?3,?4,0,1)
        ON CONFLICT(folder,ts,cid) DO UPDATE SET seen=seen+1",
    )?;
    let healthy = visit_csv(path, |row| {
        if row[0] < prev {
            changed = true;
        }
        prev.clone_from(&row[0]);
        insert.execute(params![
            folder,
            row[0],
            row[1],
            serde_json::to_string(&row)?
        ])?;
        Ok(())
    })?;
    // Compare normalized business fields while streaming the existing file.
    let duplicate: bool = index.query_row(
        "SELECT EXISTS(SELECT 1 FROM rows WHERE folder=? AND seen>1)",
        [&folder],
        |r| r.get(0),
    )?;
    let added: usize = index.query_row(
        "SELECT count(*) FROM rows WHERE folder=? AND seen=0",
        [&folder],
        |r| r.get(0),
    )?;
    if healthy && !changed && !duplicate {
        let mut lookup =
            index.prepare("SELECT payload FROM rows WHERE folder=? AND ts=? AND cid=?")?;
        visit_csv(path, |row| {
            let encoded: String =
                lookup.query_row(params![folder, row[0], row[1]], |r| r.get(0))?;
            let expected: Vec<String> = serde_json::from_str(&encoded)?;
            changed |= row[..4] != expected[..4]
                || row[4] != expected[4]
                || row[5..7]
                    .iter()
                    .zip(&expected[5..7])
                    .any(|(a, b)| a.parse::<f64>().ok() != b.parse::<f64>().ok())
                || try_parse_breakdown(&row[7]).is_none_or(|m| m != parse_breakdown(&expected[7]));
            Ok(())
        })?;
    }
    if healthy && !changed && !duplicate && added == 0 {
        return Ok(0);
    }
    if (!healthy || changed || duplicate) && path.try_exists()? {
        quarantine_corrupt_csv(path)?;
    }
    let mut output = index.prepare("SELECT payload FROM rows WHERE folder=? ORDER BY ts,rowid")?;
    let rows = output.query_map([&folder], |r| r.get::<_, String>(0))?;
    atomic_write_csv(path, rows.map(|r| Ok(serde_json::from_str(&r?)?)))?;
    Ok(added)
}

pub fn reconcile_db_to_shift_logs_scoped(
    logs_dir: &Path,
    db: &ProductionDB,
    shift_ids: Option<&[i64]>,
) -> Result<usize> {
    // SQLite's empty filename creates a private temporary, disk-backed database.
    let index = rusqlite::Connection::open("")?;
    index.execute_batch(
        "PRAGMA cache_size=-2048; PRAGMA journal_mode=OFF;
        CREATE TABLE rows(folder TEXT,ts TEXT,cid TEXT,payload TEXT,authority INTEGER,seen INTEGER,
        UNIQUE(folder,ts,cid));
        CREATE TABLE metadata(folder,ts,cid,packets,verdict,optical,compensated,db_id);
        CREATE INDEX metadata_folder ON metadata(folder); BEGIN",
    )?;
    let shifts = match shift_ids {
        Some(ids) => ids.to_vec(),
        None => db.list_shift_ids_with_crates()?,
    };
    let mut folders = std::collections::BTreeSet::new();
    let mut insert = index.prepare("INSERT OR IGNORE INTO rows VALUES(?,?,?,?,1,0)")?;
    let mut metadata = index.prepare("INSERT INTO metadata VALUES(?,?,?,?,?,?,?,?)")?;
    for sid in shifts {
        let Some(max_id) = db.max_crate_rowid(Some(sid))? else {
            continue;
        };
        let mut after = 0;
        while after < max_id {
            let page = db.fetch_crates_export_page(Some(sid), after, max_id, 512)?;
            if page.is_empty() {
                break;
            }
            for (id, r) in page {
                after = id;
                let Some(dt) = parse_timestamp(&r.created_at) else {
                    anyhow::bail!("invalid crate timestamp at row {id}")
                };
                let info = classify_shift(dt);
                let path = logs_dir.join(shift_rel_dir(&info)).join("audit_log.csv");
                let row = [
                    dt.format("%Y-%m-%d %H:%M:%S").to_string(),
                    r.crate_id,
                    info.label,
                    r.verdict,
                    r.verified_packets.to_string(),
                    r.total_liters.to_string(),
                    r.total_value_rs.to_string(),
                    r.breakdown_json,
                ];
                let inserted = insert.execute(rusqlite::params![
                    path.to_string_lossy(),
                    row[0],
                    row[1],
                    serde_json::to_string(&row)?
                ])?;
                if inserted > 0 {
                    metadata.execute(rusqlite::params![
                        path.to_string_lossy(),
                        row[0],
                        row[1],
                        r.verified_packets,
                        row[3],
                        r.raw_optical_packets,
                        r.is_compensated,
                        id
                    ])?;
                }
                folders.insert(path);
            }
        }
    }
    let mut added = 0;
    let mut errors = Vec::new();
    for path in folders {
        match reconcile_folder(&index, &path) {
            Ok(n) => added += n,
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    anyhow::ensure!(
        errors.is_empty(),
        "Failed to repair shift CSV(s): {}",
        errors.join("; ")
    );
    Ok(added)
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

fn summarize_csv_checked_cached(
    csv_path: &Path,
    stats: &mut CsvSummaryLookupStats,
    errors: &mut Vec<String>,
) -> Option<FolderMetrics> {
    if !csv_path.exists() && !csv_path.is_dir() {
        return None;
    }
    if csv_path.is_dir() {
        errors.push(format!(
            "Expected CSV file, found directory: {}",
            csv_path.display()
        ));
        return None;
    }
    let fs_meta = match fs::metadata(csv_path) {
        Ok(m) => m,
        Err(e) => {
            errors.push(format!("Unable to inspect {}: {e}", csv_path.display()));
            return None;
        }
    };
    let Some(meta_key) = csv_file_meta(&fs_meta) else {
        stats.misses += 1;
        return match summarize_csv_checked(csv_path) {
            Ok((m, maybe_err)) => {
                if let Some(e) = maybe_err {
                    errors.push(e);
                }
                Some(m)
            }
            Err(e) => {
                errors.push(e.to_string());
                None
            }
        };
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
    let (metrics, maybe_err) = match summarize_csv_checked(csv_path) {
        Ok(v) => v,
        Err(e) => {
            errors.push(e.to_string());
            return None;
        }
    };
    if let Some(e) = maybe_err {
        // Do not cache degraded/malformed CSV metrics so external repair picks up cleanly.
        errors.push(e);
        return Some(metrics);
    }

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
    let mut errors = Vec::new();

    if logs_dir.exists() {
        for (month_name, month_dir) in sorted_subdirs_desc(logs_dir) {
            let mut weeks = Vec::new();
            for (week_name, week_dir) in sorted_subdirs_desc(&month_dir) {
                let mut days = Vec::new();
                for (day_name, day_dir) in sorted_subdirs_desc(&week_dir) {
                    let mut shifts = Vec::new();
                    for defn in ALL_SHIFTS {
                        let csv_path = day_dir.join(defn.folder).join("audit_log.csv");
                        let Some(metrics) =
                            summarize_csv_checked_cached(&csv_path, &mut stats, &mut errors)
                        else {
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

    let partial = !errors.is_empty();
    let error_count = errors.len();
    (
        LogsHierarchy {
            current_shift: current,
            months,
            partial,
            degraded: partial,
            error_count,
            errors,
            reconcile_error: None,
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
                (
                    cand_shift.day == day && cand_shift.folder == shift,
                    i64::MAX,
                )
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

    let mut newest = BTreeMap::new();
    for (index, row) in rdr.records().flatten().enumerate() {
        if csv_numbers(row.get(i_pkts?)?, row.get(i_liters?)?, row.get(i_val?)?).is_none() {
            continue;
        }
        newest.insert((parse_timestamp(row.get(i_ts?)?), index), row);
        if limit > 0 && newest.len() > limit {
            newest.pop_first();
        }
    }
    let rows: Vec<_> = newest.into_values().rev().collect();

    let crate_ids: Vec<String> = rows
        .iter()
        .filter_map(|r| {
            i_cid
                .and_then(|i| r.get(i))
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .collect();
    let db_by_id = db
        .and_then(|d| d.get_crates_by_ids_grouped(&crate_ids).ok())
        .unwrap_or_default();
    let mut used_db_ids = HashSet::new();

    let counts = rusqlite::Connection::open_with_flags(
        csv_path.with_file_name(COUNT_INDEX),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let cid = i_cid.and_then(|i| row.get(i)).unwrap_or("").to_string();
        let ts_raw = i_ts.and_then(|i| row.get(i)).unwrap_or("");
        let dt = parse_timestamp(ts_raw);
        let verdict = i_verdict.and_then(|i| row.get(i)).unwrap_or("").to_string();
        let packets = row.get(i_pkts?)?.parse::<i64>().ok()?;

        if let Some(candidates) = db_by_id.get(&cid)
            && let Some(rec) = match_db_candidate(
                candidates,
                &mut used_db_ids,
                dt,
                day,
                shift,
                packets,
                &verdict,
            )
        {
            out.push(rec.clone());
            continue;
        }
        let facts:Option<(i64,bool,Option<i64>)>=counts.as_ref().and_then(|conn|
            conn.query_row("SELECT optical,compensated,db_id FROM counts_v1 WHERE ts=? AND cid=? AND packets=? AND verdict=? AND optical>=0 AND compensated IN (0,1)",
            rusqlite::params![ts_raw,cid,packets,verdict],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).ok());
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
            timestamp: dt
                .map(|d| d.format("%H:%M:%S").to_string())
                .unwrap_or_else(|| ts_raw.to_string()),
            dominant_id,
            raw_optical_packets: facts.map_or(-1, |f| f.0),
            verified_packets: packets,
            total_packets: packets,
            is_compensated: facts.is_some_and(|f| f.1),
            overlap_note: if facts.is_some() {
                "Recovered from shift count index."
            } else {
                "Legacy CSV. Optical count and compensation unavailable."
            }
            .into(),
            expected_packets,
            total_liters: liters,
            total_value_rs: val,
            verdict_level: verdict_level_from_text(&verdict).to_string(),
            verdict,
            breakdown,
            db_row_id: facts.and_then(|f| f.2),
            id_ambiguous: None,
        });
    }
    Some(out)
}
