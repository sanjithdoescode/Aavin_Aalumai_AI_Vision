//! FIFO journal independent of the production DB's writer lock. Only the server
//! process owns this file. Acknowledge after both evidence and totals are durable.
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use aavin_core::{BgrImage, CrateRecord};
use anyhow::{Result, ensure};
use chrono::{DateTime, Local};
use rusqlite::{Connection, params};
use serde::Serialize;

pub const OUTBOX_CAPACITY: usize = 128;
pub const OUTBOX_WARN_THRESHOLD: usize = 96;

pub struct PendingInspection {
    pub shift_id: i64,
    pub observed: DateTime<Local>,
    pub record: CrateRecord,
    pub frame: Option<BgrImage>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuarantinedInspection {
    pub id: i64,
    pub crate_id: String,
    pub shift_id: i64,
    pub observed: String,
    pub raw_record: String,
    pub width: usize,
    pub height: usize,
    pub reason: String,
    pub quarantined_at: String,
    pub resolved_at: Option<String>,
    pub resolution: Option<String>,
    pub age_seconds: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnresolvedExitRecord {
    pub id: i64,
    pub crate_id: String,
    pub shift_id: i64,
    pub observed: String,
    pub reason: String,
    pub created_at: String,
    pub resolved_at: Option<String>,
}

pub struct InspectionOutbox {
    conn: Mutex<Connection>,
    depth: AtomicUsize,
    quarantined_count: AtomicUsize,
    unresolved_count: AtomicUsize,
}

impl InspectionOutbox {
    pub fn open(dir: &Path) -> Result<Self> {
        let conn = Connection::open(dir.join("pending_inspections.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             PRAGMA busy_timeout=5000;
             CREATE TABLE IF NOT EXISTS pending (
                id INTEGER PRIMARY KEY, crate_id TEXT NOT NULL UNIQUE,
                shift_id INTEGER NOT NULL, observed TEXT NOT NULL, record TEXT NOT NULL,
                width INTEGER NOT NULL, height INTEGER NOT NULL, bgr BLOB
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
             );",
        )?;
        let n: usize = conn.query_row("SELECT count(*) FROM pending", [], |r| r.get(0))?;
        let q: usize = conn.query_row(
            "SELECT count(*) FROM quarantined_pending WHERE resolved_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        let u: usize = conn.query_row(
            "SELECT count(*) FROM unresolved_exits WHERE resolved_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
            depth: AtomicUsize::new(n),
            quarantined_count: AtomicUsize::new(q),
            unresolved_count: AtomicUsize::new(u),
        })
    }

    pub fn depth(&self) -> usize {
        self.depth.load(Ordering::Acquire)
    }

    pub fn quarantined_count(&self) -> usize {
        self.quarantined_count.load(Ordering::Acquire)
    }

    pub fn unresolved_count(&self) -> usize {
        self.unresolved_count.load(Ordering::Acquire)
    }

    fn sync_counts_locked(&self, conn: &Connection) -> Result<(usize, usize, usize)> {
        let n: usize = conn.query_row("SELECT count(*) FROM pending", [], |r| r.get(0))?;
        let q: usize = conn.query_row(
            "SELECT count(*) FROM quarantined_pending WHERE resolved_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        let u: usize = conn.query_row(
            "SELECT count(*) FROM unresolved_exits WHERE resolved_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        self.depth.store(n, Ordering::Release);
        self.quarantined_count.store(q, Ordering::Release);
        self.unresolved_count.store(u, Ordering::Release);
        Ok((n, q, u))
    }

    pub fn push(&self, item: &PendingInspection) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let (n, _, _) = self.sync_counts_locked(&conn)?;
        // Limit disk exposure during an extended outage. The producer must
        // stop advancing at capacity, never evict a previously accepted exit.
        ensure!(n < OUTBOX_CAPACITY, "inspection journal full");
        let (w, h, bytes) = item.frame.as_ref().map_or((0, 0, None), |frame| {
            (frame.width, frame.height, Some(frame.data.as_slice()))
        });
        conn.execute(
            "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![
                item.record.crate_id,
                item.shift_id,
                item.observed.to_rfc3339(),
                serde_json::to_string(&item.record)?,
                w,
                h,
                bytes
            ],
        )?;
        let _ = self.sync_counts_locked(&conn)?;
        Ok(())
    }

    fn decode_pending_row(row: &rusqlite::Row<'_>) -> Result<PendingInspection> {
        let crate_id: String = row.get("crate_id")?;
        let shift_id: i64 = row.get("shift_id")?;
        let obs_raw: String = row.get("observed")?;
        let raw_record: String = row.get("record")?;
        let record: CrateRecord = serde_json::from_str(&raw_record)?;
        ensure!(
            record.crate_id == crate_id
                && record.crate_id.starts_with("CR-")
                && record
                    .crate_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "invalid pending inspection identifier"
        );
        let observed: DateTime<Local> = obs_raw.parse()?;
        let frame = if let Some(data) = row.get::<_, Option<Vec<u8>>>("bgr")? {
            let width: usize = row.get("width")?;
            let height: usize = row.get("height")?;
            ensure!(
                width > 0
                    && height > 0
                    && width.checked_mul(height).and_then(|v| v.checked_mul(3)) == Some(data.len()),
                "invalid pending snapshot"
            );
            Some(BgrImage {
                width,
                height,
                data,
            })
        } else {
            None
        };
        Ok(PendingInspection {
            shift_id,
            observed,
            record,
            frame,
        })
    }

    pub fn front(&self) -> Result<Option<PendingInspection>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare("SELECT * FROM pending ORDER BY id LIMIT 1")?;
        let mut rows = stmt.query([])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        Self::decode_pending_row(row).map(Some)
    }

    /// Fetch the head pending item, atomically quarantining malformed/corrupt rows
    /// (never silently deleting them) so valid tail records continue draining while
    /// keeping readiness degraded until operator reconciliation.
    pub fn next_valid_or_quarantine(&self) -> Result<Option<PendingInspection>> {
        type NextPendingRow = (
            i64,
            String,
            i64,
            String,
            String,
            i64,
            i64,
            Option<Vec<u8>>,
            Result<PendingInspection>,
        );
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let candidate: Option<NextPendingRow> = {
                let mut stmt = conn.prepare("SELECT * FROM pending ORDER BY id LIMIT 1")?;
                let mut rows = stmt.query([])?;
                if let Some(row) = rows.next()? {
                    let row_id: i64 = row.get("id")?;
                    let crate_id: String = row.get("crate_id")?;
                    let shift_id: i64 = row.get("shift_id")?;
                    let observed: String = row.get("observed")?;
                    let raw_record: String = row.get("record")?;
                    let width: i64 = row.get("width")?;
                    let height: i64 = row.get("height")?;
                    let bgr: Option<Vec<u8>> = row.get("bgr")?;
                    let decoded = Self::decode_pending_row(row);
                    Some((
                        row_id, crate_id, shift_id, observed, raw_record, width, height, bgr,
                        decoded,
                    ))
                } else {
                    None
                }
            };

            let Some((row_id, crate_id, shift_id, observed, raw_record, width, height, bgr, decoded)) =
                candidate
            else {
                return Ok(None);
            };

            match decoded {
                Ok(valid) => return Ok(Some(valid)),
                Err(reason) => {
                    let tx = conn.transaction()?;
                    tx.execute(
                        "INSERT INTO quarantined_pending
                         (crate_id, shift_id, observed, raw_record, width, height, bgr, reason, quarantined_at)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        params![
                            crate_id,
                            shift_id,
                            observed,
                            raw_record,
                            width,
                            height,
                            bgr,
                            reason.to_string(),
                            Local::now().to_rfc3339(),
                        ],
                    )?;
                    let deleted = tx.execute("DELETE FROM pending WHERE id = ?", params![row_id])?;
                    tx.commit()?;
                    if deleted == 1 {
                        let _ = self.sync_counts_locked(&conn)?;
                    }
                }
            }
        }
    }

    pub fn list_quarantined(&self) -> Result<Vec<QuarantinedInspection>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT id, crate_id, shift_id, observed, raw_record, width, height, reason, quarantined_at, resolved_at, resolution
             FROM quarantined_pending WHERE resolved_at IS NULL ORDER BY id ASC",
        )?;
        let now = Local::now();
        let rows = stmt.query_map([], |r| {
            let quarantined_at: String = r.get(8)?;
            let age_seconds = quarantined_at
                .parse::<DateTime<Local>>()
                .map(|dt| (now - dt).num_seconds().max(0))
                .unwrap_or(0);
            Ok(QuarantinedInspection {
                id: r.get(0)?,
                crate_id: r.get(1)?,
                shift_id: r.get(2)?,
                observed: r.get(3)?,
                raw_record: r.get(4)?,
                width: r.get::<_, i64>(5)?.max(0) as usize,
                height: r.get::<_, i64>(6)?.max(0) as usize,
                reason: r.get(7)?,
                quarantined_at,
                resolved_at: r.get(9)?,
                resolution: r.get(10)?,
                age_seconds,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn replay_quarantined(&self, crate_id: &str, repaired_json: &str) -> Result<()> {
        let parsed: CrateRecord = serde_json::from_str(repaired_json)?;
        ensure!(
            parsed.crate_id == crate_id
                && parsed.crate_id.starts_with("CR-")
                && parsed
                    .crate_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "repaired record crate_id must match quarantined identifier"
        );
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let (n, _, _) = self.sync_counts_locked(&conn)?;
        ensure!(n < OUTBOX_CAPACITY, "inspection journal full");
        let row: (i64, i64, String, i64, i64, Option<Vec<u8>>) = conn.query_row(
            "SELECT id, shift_id, observed, width, height, bgr FROM quarantined_pending
             WHERE crate_id = ? AND resolved_at IS NULL ORDER BY id ASC LIMIT 1",
            params![crate_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![
                crate_id,
                row.1,
                row.2,
                serde_json::to_string(&parsed)?,
                row.3,
                row.4,
                row.5,
            ],
        )?;
        tx.execute(
            "UPDATE quarantined_pending SET resolved_at = ?, resolution = 'replayed' WHERE id = ?",
            params![Local::now().to_rfc3339(), row.0],
        )?;
        tx.commit()?;
        let _ = self.sync_counts_locked(&conn)?;
        Ok(())
    }

    pub fn acknowledge_unresolved_quarantined(&self, crate_id: &str, note: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let updated = conn.execute(
            "UPDATE quarantined_pending SET resolved_at = ?, resolution = ?
             WHERE id = (
                SELECT id FROM quarantined_pending
                WHERE crate_id = ? AND resolved_at IS NULL ORDER BY id ASC LIMIT 1
             )",
            params![Local::now().to_rfc3339(), note, crate_id],
        )?;
        ensure!(updated == 1, "missing quarantined inspection {crate_id}");
        let _ = self.sync_counts_locked(&conn)?;
        Ok(())
    }

    pub fn record_unresolved_exit(
        &self,
        crate_id: &str,
        shift_id: i64,
        observed: DateTime<Local>,
        record: &CrateRecord,
        reason: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO unresolved_exits (crate_id, shift_id, observed, record, reason, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
            params![
                crate_id,
                shift_id,
                observed.to_rfc3339(),
                serde_json::to_string(record)?,
                reason,
                Local::now().to_rfc3339(),
            ],
        )?;
        let _ = self.sync_counts_locked(&conn)?;
        Ok(())
    }

    pub fn list_unresolved_exits(&self) -> Result<Vec<UnresolvedExitRecord>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT id, crate_id, shift_id, observed, reason, created_at, resolved_at
             FROM unresolved_exits WHERE resolved_at IS NULL ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(UnresolvedExitRecord {
                id: r.get(0)?,
                crate_id: r.get(1)?,
                shift_id: r.get(2)?,
                observed: r.get(3)?,
                reason: r.get(4)?,
                created_at: r.get(5)?,
                resolved_at: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn acknowledge(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            conn.execute("DELETE FROM pending WHERE crate_id = ?", [id])? == 1,
            "missing pending inspection"
        );
        let _ = self.sync_counts_locked(&conn)?;
        Ok(())
    }
}
