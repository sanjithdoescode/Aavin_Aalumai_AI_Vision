use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use aavin_core::{
    ActiveShiftState, AlertRecord, BoothState, CrateRecord, ShiftTotalsUpdate,
    default_variant_counts,
};
use anyhow::{Context, Result};
use chrono::Local;
use crossbeam_channel::{Receiver, Sender, bounded};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params, params_from_iter};

use crate::{DEFAULT_SHUTDOWN_SQL_SAFETY_MARGIN, ShutdownControl, install_shutdown_busy_handler};

const READER_POOL_SIZE: usize = 4;

#[derive(Debug, Clone)]
pub struct CsvExportRow {
    pub raw_optical_packets: i64,
    pub is_compensated: bool,
    pub created_at: String,
    pub crate_id: String,
    pub verdict: String,
    pub verified_packets: i64,
    pub total_liters: f64,
    pub total_value_rs: f64,
    pub breakdown_json: String,
}

#[derive(Debug, Clone)]
pub struct CsvCrateRow {
    pub id: i64,
    pub shift_id: i64,
    pub crate_id: String,
    pub created_at: String,
    pub timestamp_str: String,
    pub dominant_id: String,
    pub dominant_name: String,
    pub raw_optical_packets: i64,
    pub verified_packets: i64,
    pub expected_packets: i64,
    pub total_liters: f64,
    pub total_value_rs: f64,
    pub is_compensated: i64,
    pub overlap_note: String,
    pub verdict: String,
    pub verdict_level: String,
    pub breakdown_json: String,
    pub snapshot_url: String,
    pub thumbnail_url: String,
}

struct PooledReader {
    conn: Connection,
}

struct ReaderPool {
    tx: Sender<PooledReader>,
    rx: Receiver<PooledReader>,
}

struct ReaderGuard<'a> {
    pool: &'a ReaderPool,
    reader: Option<PooledReader>,
}

impl Deref for ReaderGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.reader.as_ref().expect("reader present").conn
    }
}

impl DerefMut for ReaderGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.reader.as_mut().expect("reader present").conn
    }
}

impl Drop for ReaderGuard<'_> {
    fn drop(&mut self) {
        if let Some(reader) = self.reader.take() {
            let _ = self.pool.tx.send(reader);
        }
    }
}

impl ReaderPool {
    fn open(db_path: &Path, size: usize, shutdown_ctrl: &Arc<ShutdownControl>) -> Result<Self> {
        let size = size.max(1);
        let (tx, rx) = bounded(size);
        for _ in 0..size {
            let mut conn = Connection::open_with_flags(
                db_path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .with_context(|| format!("open read-only SQLite DB {}", db_path.display()))?;
            conn.pragma_update(None, "query_only", "ON")?;
            install_shutdown_busy_handler(
                &mut conn,
                Arc::clone(shutdown_ctrl),
                DEFAULT_SHUTDOWN_SQL_SAFETY_MARGIN,
            )?;
            tx.send(PooledReader { conn })
                .map_err(|_| anyhow::anyhow!("reader pool channel closed during initialization"))?;
        }
        Ok(Self { tx, rx })
    }

    fn acquire(&self) -> Result<ReaderGuard<'_>> {
        let reader = self
            .rx
            .recv()
            .map_err(|_| anyhow::anyhow!("reader pool closed"))?;
        Ok(ReaderGuard {
            pool: self,
            reader: Some(reader),
        })
    }
}

#[derive(Clone)]
pub struct ProductionDB {
    db_path: PathBuf,
    writer: Arc<Mutex<Connection>>,
    readers: Arc<ReaderPool>,
    last_write_ms: Arc<Mutex<f64>>,
    shutdown_ctrl: Arc<ShutdownControl>,
}

#[derive(Debug, Clone)]
pub struct DbCrateCandidate {
    pub db_id: i64,
    pub shift_id: i64,
    pub created_at: String,
    pub record: CrateRecord,
}

impl ProductionDB {
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_shutdown(db_path, ShutdownControl::new())
    }

    pub fn open_with_shutdown(
        db_path: impl AsRef<Path>,
        shutdown_ctrl: Arc<ShutdownControl>,
    ) -> Result<Self> {
        let db_path = db_path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create DB dir {}", parent.display()))?;
        }
        let mut writer = Connection::open(&db_path)
            .with_context(|| format!("open SQLite DB {}", db_path.display()))?;
        // The worker may delete its journal entry immediately after commit.
        // Flush the production WAL before acknowledging the separate outbox.
        writer.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;",
        )?;
        install_shutdown_busy_handler(
            &mut writer,
            Arc::clone(&shutdown_ctrl),
            DEFAULT_SHUTDOWN_SQL_SAFETY_MARGIN,
        )?;
        Self::init_schema_on(&writer)?;
        let readers = ReaderPool::open(&db_path, READER_POOL_SIZE, &shutdown_ctrl)?;
        let db = Self {
            db_path,
            writer: Arc::new(Mutex::new(writer)),
            readers: Arc::new(readers),
            last_write_ms: Arc::new(Mutex::new(0.0)),
            shutdown_ctrl,
        };
        Ok(db)
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn shutdown_control(&self) -> &Arc<ShutdownControl> {
        &self.shutdown_ctrl
    }

    pub fn set_busy_timeout_ms(&self, ms: u64) -> Result<()> {
        self.shutdown_ctrl.set_default_busy_timeout_ms(ms);
        Ok(())
    }

    pub fn last_write_ms(&self) -> f64 {
        *self.last_write_ms.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_last_write_ms(&self, started: Instant) {
        let ms = (started.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
        *self.last_write_ms.lock().unwrap_or_else(|e| e.into_inner()) = ms;
    }

    fn init_schema_on(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS shifts (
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
            );",
        )?;
        Ok(())
    }

    fn parse_map(raw: Option<String>) -> BTreeMap<String, i64> {
        let Some(s) = raw else {
            return BTreeMap::new();
        };
        if s.is_empty() {
            return BTreeMap::new();
        }
        serde_json::from_str(&s).unwrap_or_default()
    }

    pub fn get_or_create_active_shift(
        &self,
        default_crate_variants: &BTreeMap<String, i64>,
        default_variants: &BTreeMap<String, i64>,
    ) -> Result<ActiveShiftState> {
        let conn = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let row = conn
            .query_row(
                "SELECT id, started_at, total_crates, passed_crates, defect_crates,
                        total_packets, total_liters, total_value_rs,
                        crate_variant_counts, variant_counts
                 FROM shifts WHERE is_active = 1 ORDER BY id DESC LIMIT 1",
                [],
                |r| {
                    Ok(ActiveShiftState {
                        shift_id: r.get(0)?,
                        started_at: r.get(1)?,
                        total_crates: r.get(2)?,
                        passed_crates: r.get(3)?,
                        defect_crates: r.get(4)?,
                        total_packets: r.get(5)?,
                        total_liters: r.get(6)?,
                        total_value_rs: r.get(7)?,
                        crate_variant_counts: Self::parse_map(r.get(8)?),
                        variant_counts: Self::parse_map(r.get(9)?),
                    })
                },
            )
            .optional()?;
        if let Some(shift) = row {
            return Ok(shift);
        }

        let now_iso = Local::now().format("%Y-%m-%dT%H:%M:%S%.6f").to_string();
        conn.execute(
            "INSERT INTO shifts (started_at, is_active, crate_variant_counts, variant_counts)
             VALUES (?, 1, ?, ?)",
            params![
                now_iso,
                serde_json::to_string(default_crate_variants)?,
                serde_json::to_string(default_variants)?,
            ],
        )?;
        let shift_id = conn.last_insert_rowid();
        Ok(ActiveShiftState {
            shift_id,
            started_at: now_iso,
            total_crates: 0,
            passed_crates: 0,
            defect_crates: 0,
            total_packets: 0,
            total_liters: 0.0,
            total_value_rs: 0.0,
            crate_variant_counts: default_crate_variants.clone(),
            variant_counts: default_variants.clone(),
        })
    }

    pub fn start_new_shift(
        &self,
        default_crate_variants: &BTreeMap<String, i64>,
        default_variants: &BTreeMap<String, i64>,
    ) -> Result<ActiveShiftState> {
        let mut conn = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        tx.execute("UPDATE shifts SET is_active = 0 WHERE is_active = 1", [])?;
        let now_iso = Local::now().format("%Y-%m-%dT%H:%M:%S%.6f").to_string();
        tx.execute(
            "INSERT INTO shifts (started_at, is_active, crate_variant_counts, variant_counts)
             VALUES (?, 1, ?, ?)",
            params![
                now_iso,
                serde_json::to_string(default_crate_variants)?,
                serde_json::to_string(default_variants)?,
            ],
        )?;
        let shift_id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(ActiveShiftState {
            shift_id,
            started_at: now_iso,
            total_crates: 0,
            passed_crates: 0,
            defect_crates: 0,
            total_packets: 0,
            total_liters: 0.0,
            total_value_rs: 0.0,
            crate_variant_counts: default_crate_variants.clone(),
            variant_counts: default_variants.clone(),
        })
    }

    fn insert_crate_tx(
        tx: &rusqlite::Transaction<'_>,
        shift_id: i64,
        cr: &CrateRecord,
        observed: chrono::DateTime<Local>,
    ) -> Result<()> {
        let now_str = observed.format("%Y-%m-%d %H:%M:%S").to_string();
        tx.execute(
            "INSERT INTO crates (
                shift_id, crate_id, created_at, timestamp_str,
                dominant_id, dominant_name, raw_optical_packets,
                verified_packets, expected_packets, total_liters,
                total_value_rs, is_compensated, overlap_note,
                verdict, verdict_level, breakdown_json,
                snapshot_url, thumbnail_url
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                shift_id,
                cr.crate_id,
                now_str,
                cr.timestamp,
                cr.dominant_id,
                cr.dominant_name,
                cr.raw_optical_packets,
                cr.verified_packets,
                cr.expected_packets,
                cr.total_liters,
                cr.total_value_rs,
                if cr.is_compensated { 1i64 } else { 0i64 },
                cr.overlap_note,
                cr.verdict,
                cr.verdict_level,
                serde_json::to_string(&cr.breakdown)?,
                cr.snapshot_url,
                cr.thumbnail_url,
            ],
        )?;
        Ok(())
    }

    fn update_shift_totals_tx(
        tx: &rusqlite::Transaction<'_>,
        shift_id: i64,
        totals: &ShiftTotalsUpdate,
    ) -> Result<usize> {
        let changed = tx.execute(
            "UPDATE shifts
             SET total_crates = ?, passed_crates = ?, defect_crates = ?,
                 total_packets = ?, total_liters = ?, total_value_rs = ?,
                 crate_variant_counts = ?, variant_counts = ?
             WHERE id = ? AND is_active = 1",
            params![
                totals.total_crates,
                totals.passed_crates,
                totals.defect_crates,
                totals.total_packets,
                totals.total_liters,
                totals.total_value_rs,
                serde_json::to_string(&totals.crate_variant_counts)?,
                serde_json::to_string(&totals.variant_counts)?,
                shift_id,
            ],
        )?;
        Ok(changed)
    }

    fn save_booth_tx(tx: &rusqlite::Transaction<'_>, booth: &BoothState) -> Result<()> {
        let now_iso = Local::now().format("%Y-%m-%dT%H:%M:%S%.6f").to_string();
        tx.execute(
            "INSERT INTO booth_state (
                id, booth_id, name, vehicle_no, requirements_json, loaded_json, updated_at
            ) VALUES (1, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                booth_id = excluded.booth_id,
                name = excluded.name,
                vehicle_no = excluded.vehicle_no,
                requirements_json = excluded.requirements_json,
                loaded_json = excluded.loaded_json,
                updated_at = excluded.updated_at",
            params![
                booth.booth_id,
                booth.name,
                booth.vehicle_no,
                serde_json::to_string(&booth.requirements)?,
                serde_json::to_string(&booth.loaded)?,
                now_iso,
            ],
        )?;
        Ok(())
    }

    fn insert_alert_tx(
        tx: &rusqlite::Transaction<'_>,
        shift_id: i64,
        created_at: &str,
        alert: &AlertRecord,
    ) -> Result<()> {
        tx.execute(
            "INSERT INTO alerts (shift_id, created_at, timestamp_str, message, level, crate_id)
             VALUES (?, ?, ?, ?, ?, ?)",
            params![
                shift_id,
                created_at,
                alert.timestamp,
                alert.message,
                alert.level,
                alert.crate_id
            ],
        )?;
        Ok(())
    }

    pub fn persist_inspection(
        &self,
        shift_id: i64,
        crate_rec: &CrateRecord,
        totals: &ShiftTotalsUpdate,
        booth: &BoothState,
        alert: Option<&AlertRecord>,
    ) -> Result<()> {
        self.persist_inspection_at(shift_id, crate_rec, totals, booth, alert, Local::now())
    }

    pub fn persist_inspection_at(
        &self,
        shift_id: i64,
        crate_rec: &CrateRecord,
        totals: &ShiftTotalsUpdate,
        booth: &BoothState,
        alert: Option<&AlertRecord>,
        observed: chrono::DateTime<Local>,
    ) -> Result<()> {
        let started = Instant::now();
        let mut conn = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        Self::insert_crate_tx(&tx, shift_id, crate_rec, observed)?;
        if Self::update_shift_totals_tx(&tx, shift_id, totals)? != 1 {
            anyhow::bail!("Shift {shift_id} no longer exists");
        }
        Self::save_booth_tx(&tx, booth)?;
        if let Some(a) = alert {
            let created_at = observed.format("%Y-%m-%d %H:%M:%S").to_string();
            Self::insert_alert_tx(&tx, shift_id, &created_at, a)?;
        }
        tx.commit()?;
        self.set_last_write_ms(started);
        Ok(())
    }

    fn map_crate_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<CrateRecord> {
        let verified_packets: i64 = r.get("verified_packets")?;
        let is_comp: i64 = r.get("is_compensated")?;
        let breakdown_raw: Option<String> = r.get("breakdown_json")?;
        let db_row_id: Option<i64> = r.get("id").ok();
        Ok(CrateRecord {
            crate_id: r.get("crate_id")?,
            timestamp: r.get("timestamp_str")?,
            dominant_name: r.get("dominant_name")?,
            dominant_id: r.get("dominant_id")?,
            raw_optical_packets: r.get("raw_optical_packets")?,
            verified_packets,
            total_packets: verified_packets,
            is_compensated: is_comp != 0,
            overlap_note: r.get("overlap_note")?,
            expected_packets: r.get("expected_packets")?,
            total_liters: r.get("total_liters")?,
            total_value_rs: r.get("total_value_rs")?,
            verdict: r.get("verdict")?,
            verdict_level: r.get("verdict_level")?,
            breakdown: Self::parse_map(breakdown_raw),
            snapshot_url: r.get("snapshot_url")?,
            thumbnail_url: r.get("thumbnail_url")?,
            db_row_id,
            id_ambiguous: None,
        })
    }

    pub fn get_recent_crates(&self, shift_id: i64, limit: usize) -> Result<Vec<CrateRecord>> {
        let conn = self.readers.acquire()?;
        let mut stmt =
            conn.prepare("SELECT * FROM crates WHERE shift_id = ? ORDER BY id DESC LIMIT ?")?;
        let rows = stmt.query_map(params![shift_id, limit as i64], Self::map_crate_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        if !out.is_empty() {
            let mut ids: Vec<String> = out.iter().map(|c| c.crate_id.clone()).collect();
            ids.sort();
            ids.dedup();
            let mut dup_ids = std::collections::HashSet::new();
            for chunk in ids.chunks(400) {
                let placeholders = std::iter::repeat_n("?", chunk.len())
                    .collect::<Vec<_>>()
                    .join(",");
                let sql = format!(
                    "SELECT crate_id FROM crates WHERE crate_id IN ({placeholders}) GROUP BY crate_id HAVING COUNT(*) > 1"
                );
                let mut dstmt = conn.prepare(&sql)?;
                let drows =
                    dstmt.query_map(params_from_iter(chunk.iter()), |r| r.get::<_, String>(0))?;
                for d in drows {
                    dup_ids.insert(d?);
                }
            }
            for rec in &mut out {
                if dup_ids.contains(&rec.crate_id) {
                    rec.id_ambiguous = Some(true);
                }
            }
        }
        Ok(out)
    }

    pub fn get_recent_alerts(&self, shift_id: i64, limit: usize) -> Result<Vec<AlertRecord>> {
        let conn = self.readers.acquire()?;
        let mut stmt = conn.prepare(
            "SELECT timestamp_str, message, level, crate_id
             FROM alerts WHERE shift_id = ? ORDER BY id DESC LIMIT ?",
        )?;
        let rows = stmt.query_map(params![shift_id, limit as i64], |r| {
            Ok(AlertRecord {
                timestamp: r.get(0)?,
                message: r.get(1)?,
                level: r.get(2)?,
                crate_id: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_crates_by_ids(&self, crate_ids: &[String]) -> Result<BTreeMap<String, CrateRecord>> {
        let mut result = BTreeMap::new();
        for (cid, candidates) in self.get_crates_by_ids_grouped(crate_ids)? {
            if let Some(last) = candidates.into_iter().last() {
                result.insert(cid, last.record);
            }
        }
        Ok(result)
    }

    pub fn get_crates_by_ids_grouped(
        &self,
        crate_ids: &[String],
    ) -> Result<BTreeMap<String, Vec<DbCrateCandidate>>> {
        let mut result: BTreeMap<String, Vec<DbCrateCandidate>> = BTreeMap::new();
        if crate_ids.is_empty() {
            return Ok(result);
        }
        let mut unique_ids: Vec<String> = crate_ids
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect();
        unique_ids.sort();
        unique_ids.dedup();

        let conn = self.readers.acquire()?;
        for chunk in unique_ids.chunks(400) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql =
                format!("SELECT * FROM crates WHERE crate_id IN ({placeholders}) ORDER BY id ASC");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(chunk.iter()), |r| {
                let db_id: i64 = r.get("id")?;
                let shift_id: i64 = r.get("shift_id")?;
                let created_at: String = r.get("created_at")?;
                let record = Self::map_crate_row(r)?;
                Ok(DbCrateCandidate {
                    db_id,
                    shift_id,
                    created_at,
                    record,
                })
            })?;
            for r in rows {
                let cand = r?;
                result
                    .entry(cand.record.crate_id.clone())
                    .or_default()
                    .push(cand);
            }
        }
        for cands in result.values_mut() {
            if cands.len() > 1 {
                for cand in cands.iter_mut() {
                    cand.record.id_ambiguous = Some(true);
                }
            }
        }
        Ok(result)
    }

    pub fn iter_shift_crates_for_csv(&self, shift_id: Option<i64>) -> Result<Vec<CsvCrateRow>> {
        let conn = self.readers.acquire()?;
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<CsvCrateRow> {
            Ok(CsvCrateRow {
                id: r.get("id")?,
                shift_id: r.get("shift_id")?,
                crate_id: r.get("crate_id")?,
                created_at: r.get("created_at")?,
                timestamp_str: r.get("timestamp_str")?,
                dominant_id: r.get("dominant_id")?,
                dominant_name: r.get("dominant_name")?,
                raw_optical_packets: r.get("raw_optical_packets")?,
                verified_packets: r.get("verified_packets")?,
                expected_packets: r.get("expected_packets")?,
                total_liters: r.get("total_liters")?,
                total_value_rs: r.get("total_value_rs")?,
                is_compensated: r.get("is_compensated")?,
                overlap_note: r.get("overlap_note")?,
                verdict: r.get("verdict")?,
                verdict_level: r.get("verdict_level")?,
                breakdown_json: r.get("breakdown_json")?,
                snapshot_url: r.get("snapshot_url")?,
                thumbnail_url: r.get("thumbnail_url")?,
            })
        };
        let mut out = Vec::new();
        if let Some(sid) = shift_id {
            let mut stmt =
                conn.prepare("SELECT * FROM crates WHERE shift_id = ? ORDER BY id ASC")?;
            for r in stmt.query_map(params![sid], map_row)? {
                out.push(r?);
            }
        } else {
            let mut stmt = conn.prepare("SELECT * FROM crates ORDER BY id ASC")?;
            for r in stmt.query_map([], map_row)? {
                out.push(r?);
            }
        }
        Ok(out)
    }

    pub fn max_crate_rowid(&self, shift_id: Option<i64>) -> Result<Option<i64>> {
        let conn = self.readers.acquire()?;
        let max_id: Option<i64> = if let Some(sid) = shift_id {
            conn.query_row(
                "SELECT MAX(id) FROM crates WHERE shift_id = ?",
                params![sid],
                |r| r.get(0),
            )?
        } else {
            conn.query_row("SELECT MAX(id) FROM crates", [], |r| r.get(0))?
        };
        Ok(max_id)
    }

    pub fn list_shift_ids_with_crates(&self) -> Result<Vec<i64>> {
        let conn = self.readers.acquire()?;
        let mut stmt =
            conn.prepare("SELECT DISTINCT shift_id FROM crates ORDER BY shift_id ASC")?;
        let mut out = Vec::new();
        for r in stmt.query_map([], |row| row.get(0))? {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn fetch_crates_export_page(
        &self,
        shift_id: Option<i64>,
        after_id: i64,
        max_id: i64,
        limit: usize,
    ) -> Result<Vec<(i64, CsvExportRow)>> {
        if limit == 0 || after_id >= max_id {
            return Ok(Vec::new());
        }
        let conn = self.readers.acquire()?;
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<(i64, CsvExportRow)> {
            Ok((
                r.get(0)?,
                CsvExportRow {
                    raw_optical_packets: r.get(8)?,
                    is_compensated: r.get(9)?,
                    created_at: r.get(1)?,
                    crate_id: r.get(2)?,
                    verdict: r.get(3)?,
                    verified_packets: r.get(4)?,
                    total_liters: r.get(5)?,
                    total_value_rs: r.get(6)?,
                    breakdown_json: r.get(7)?,
                },
            ))
        };
        let lim = limit.min(i64::MAX as usize) as i64;
        let mut out = Vec::new();
        if let Some(sid) = shift_id {
            let mut stmt = conn.prepare(
                "SELECT id, created_at, crate_id, verdict, verified_packets, total_liters, total_value_rs, breakdown_json, raw_optical_packets, is_compensated
                 FROM crates WHERE shift_id = ? AND id > ? AND id <= ? ORDER BY id ASC LIMIT ?",
            )?;
            for r in stmt.query_map(params![sid, after_id, max_id, lim], map_row)? {
                out.push(r?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, created_at, crate_id, verdict, verified_packets, total_liters, total_value_rs, breakdown_json, raw_optical_packets, is_compensated
                 FROM crates WHERE id > ? AND id <= ? ORDER BY id ASC LIMIT ?",
            )?;
            for r in stmt.query_map(params![after_id, max_id, lim], map_row)? {
                out.push(r?);
            }
        }
        Ok(out)
    }

    /// Fetch a bounded keyset-paginated page of the CSV export columns plus `id`,
    /// ordered by `id ASC`. The pooled WAL reader is released immediately on return
    /// so slow HTTP download clients never hold a `ReaderPool` slot across chunks.
    pub fn fetch_shift_crates_for_csv_page(
        &self,
        shift_id: Option<i64>,
        after_id: Option<i64>,
        limit: usize,
    ) -> Result<Vec<(i64, CsvExportRow)>> {
        let page_limit = limit.max(1);
        let cursor = after_id.unwrap_or(i64::MIN);
        let conn = self.readers.acquire()?;
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<(i64, CsvExportRow)> {
            Ok((
                r.get(0)?,
                CsvExportRow {
                    raw_optical_packets: r.get(8)?,
                    is_compensated: r.get(9)?,
                    created_at: r.get(1)?,
                    crate_id: r.get(2)?,
                    verdict: r.get(3)?,
                    verified_packets: r.get(4)?,
                    total_liters: r.get(5)?,
                    total_value_rs: r.get(6)?,
                    breakdown_json: r.get(7)?,
                },
            ))
        };
        let mut out = Vec::with_capacity(page_limit.min(1024));
        if let Some(sid) = shift_id {
            let mut stmt = conn.prepare(
                "SELECT id, created_at, crate_id, verdict, verified_packets, total_liters, total_value_rs, breakdown_json, raw_optical_packets, is_compensated
                 FROM crates WHERE shift_id = ? AND id > ? ORDER BY id ASC LIMIT ?",
            )?;
            for r in stmt.query_map(params![sid, cursor, page_limit as i64], map_row)? {
                out.push(r?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, created_at, crate_id, verdict, verified_packets, total_liters, total_value_rs, breakdown_json, raw_optical_packets, is_compensated
                 FROM crates WHERE id > ? ORDER BY id ASC LIMIT ?",
            )?;
            for r in stmt.query_map(params![cursor, page_limit as i64], map_row)? {
                out.push(r?);
            }
        }
        Ok(out)
    }

    pub fn iter_shift_crates_for_csv_export(
        &self,
        shift_id: Option<i64>,
    ) -> Result<Vec<CsvExportRow>> {
        let Some(max_id) = self.max_crate_rowid(shift_id)? else {
            return Ok(Vec::new());
        };
        let mut after_id = 0i64;
        let mut out = Vec::new();
        loop {
            let page = self.fetch_crates_export_page(shift_id, after_id, max_id, 4096)?;
            if page.is_empty() {
                break;
            }
            after_id = page.last().map(|(id, _)| *id).unwrap_or(max_id);
            out.extend(page.into_iter().map(|(_, row)| row));
            if after_id >= max_id {
                break;
            }
        }
        Ok(out)
    }

    pub fn count_all_crates(&self) -> Result<i64> {
        let conn = self.readers.acquire()?;
        Ok(conn.query_row("SELECT COUNT(*) FROM crates", [], |r| r.get(0))?)
    }

    pub fn get_or_init_booth(&self, default_booth: &BoothState) -> Result<BoothState> {
        let mut conn = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let row = conn
            .query_row(
                "SELECT booth_id, name, vehicle_no, requirements_json, loaded_json
                 FROM booth_state WHERE id = 1",
                [],
                |r| {
                    Ok(BoothState {
                        booth_id: r.get(0)?,
                        name: r.get(1)?,
                        vehicle_no: r.get(2)?,
                        requirements: Self::parse_map(r.get(3)?),
                        loaded: Self::parse_map(r.get(4)?),
                    })
                },
            )
            .optional()?;
        if let Some(b) = row {
            return Ok(b);
        }
        let tx = conn.transaction()?;
        Self::save_booth_tx(&tx, default_booth)?;
        tx.commit()?;
        Ok(default_booth.clone())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.readers.acquire()?;
        Ok(conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?",
                params![key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.set_settings_batch(&[(key, value)])
    }

    pub fn set_settings_batch(&self, pairs: &[(&str, &str)]) -> Result<()> {
        if pairs.is_empty() {
            return Ok(());
        }
        let mut conn = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        let now_iso = Local::now().format("%Y-%m-%dT%H:%M:%S%.6f").to_string();
        for (key, value) in pairs {
            tx.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES (?, ?, ?)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![key, value, now_iso],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn insert_alert(&self, shift_id: i64, alert: &AlertRecord) -> Result<()> {
        let created_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        self.insert_alert_at(shift_id, &created_at, alert)
    }

    pub fn insert_alert_at(
        &self,
        shift_id: i64,
        created_at: &str,
        alert: &AlertRecord,
    ) -> Result<()> {
        let mut conn = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        Self::insert_alert_tx(&tx, shift_id, created_at, alert)?;
        tx.commit()?;
        Ok(())
    }

    pub fn default_crate_and_variant_maps() -> (BTreeMap<String, i64>, BTreeMap<String, i64>) {
        (default_variant_counts(), default_variant_counts())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn writer_and_reader_pool_pragmas_and_busy_timeout_propagation() {
        let dir = std::env::temp_dir().join(format!("aavin_db_pragmas_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = ProductionDB::open(dir.join("prod.db")).unwrap();

        {
            let writer = db.writer.lock().unwrap();
            let journal_mode: String = writer
                .pragma_query_value(None, "journal_mode", |r| r.get(0))
                .unwrap();
            let synchronous: i64 = writer
                .pragma_query_value(None, "synchronous", |r| r.get(0))
                .unwrap();
            assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
            assert_eq!(synchronous, 2, "PRAGMA synchronous must remain FULL (2)");
            assert_eq!(
                db.shutdown_control().remaining_sql_budget(Duration::ZERO),
                Duration::from_millis(5000)
            );
        }

        // Hold one reader checked out while updating busy timeout via ShutdownControl.
        let held_reader = db.readers.acquire().unwrap();
        let query_only: i64 = held_reader
            .pragma_query_value(None, "query_only", |r| r.get(0))
            .unwrap();
        assert_eq!(
            query_only, 1,
            "pooled readers must enforce PRAGMA query_only=ON"
        );
        assert!(
            held_reader
                .execute(
                    "INSERT INTO app_settings (key, value, updated_at) VALUES ('k', 'v', 'now')",
                    [],
                )
                .is_err(),
            "read-only pooled connection must reject writes"
        );

        db.set_busy_timeout_ms(42).unwrap();
        drop(held_reader);

        assert_eq!(
            db.shutdown_control().remaining_sql_budget(Duration::ZERO),
            Duration::from_millis(42)
        );

        // Verify live contention honors the propagated 42ms busy handler bound on the writer.
        let locker = Connection::open(dir.join("prod.db")).unwrap();
        locker.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let t0 = std::time::Instant::now();
        {
            let writer = db.writer.lock().unwrap();
            let err = writer.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES ('k', 'v', 'now')",
                [],
            );
            assert!(err.is_err(), "writer must fail promptly while locked");
        }
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_millis(500),
            "busy_handler waited too long after set_busy_timeout_ms(42): {:?}",
            elapsed
        );

        // Also verify shutdown deadline short-circuits even a restored 5000ms default wait.
        db.set_busy_timeout_ms(5000).unwrap();
        db.shutdown_control()
            .set_deadline(std::time::Instant::now() + Duration::from_millis(100));
        let t1 = std::time::Instant::now();
        {
            let writer = db.writer.lock().unwrap();
            let err = writer.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES ('k2', 'v2', 'now')",
                [],
            );
            assert!(
                err.is_err(),
                "writer must fail immediately past shutdown safety margin"
            );
        }
        assert!(
            t1.elapsed() < Duration::from_millis(150),
            "shutdown deadline did not bound SQLite busy wait: {:?}",
            t1.elapsed()
        );
        let _ = locker.execute_batch("ROLLBACK;");
        drop(locker);

        // Every pooled reader (including the one previously checked out) must preserve query_only=1.
        let mut guards = Vec::new();
        for _ in 0..READER_POOL_SIZE {
            let g = db.readers.acquire().unwrap();
            let qonly: i64 = g
                .pragma_query_value(None, "query_only", |r| r.get(0))
                .unwrap();
            assert_eq!(qonly, 1);
            guards.push(g);
        }
        drop(guards);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
