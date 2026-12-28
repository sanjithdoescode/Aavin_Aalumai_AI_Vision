//! FIFO journal independent of the production DB's writer lock. Only the server
//! process owns this file. Acknowledge after both evidence and totals are durable.
//!
//! Durability note: When callers stage exits through an in-memory bounded channel
//! before the background worker calls `push_entry`, an abrupt process kill (`SIGKILL`)
//! or power loss before the staging worker flushes the channel can lose exits staged
//! in the last few milliseconds. Graceful shutdown drains the staging channel into
//! `pending_inspections.db` before exiting.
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

/// Frame payload stored in `InspectionOutbox`. New rows store compact TurboJPEG
/// payloads (`CompressedJpeg`) encoded off the vision thread; legacy rows created
/// before schema migration decode as `RawBgr`.
#[derive(Debug, Clone)]
pub enum OutboxFrame {
    RawBgr(BgrImage),
    CompressedJpeg {
        width: usize,
        height: usize,
        snap_jpeg: Vec<u8>,
        thumb_jpeg: Vec<u8>,
    },
}

#[derive(Debug, Clone)]
pub struct PendingOutboxEntry {
    pub shift_id: i64,
    pub observed: DateTime<Local>,
    pub record: CrateRecord,
    pub frame: Option<OutboxFrame>,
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

type FrameColumns<'a> = (usize, usize, Option<&'a [u8]>, Option<&'a [u8]>, Option<&'a [u8]>);

pub struct InspectionOutbox {
    conn: Mutex<Connection>,
    depth: AtomicUsize,
    quarantined_count: AtomicUsize,
    unresolved_count: AtomicUsize,
}

impl InspectionOutbox {
    fn ensure_column(conn: &Connection, table: &str, column: &str, col_type: &str) -> Result<()> {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let exists = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .filter_map(Result::ok)
            .any(|name| name == column);
        if !exists {
            conn.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN {column} {col_type};"
            ))?;
        }
        Ok(())
    }

    pub fn open(dir: &Path) -> Result<Self> {
        let conn = Connection::open(dir.join("pending_inspections.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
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
                ON unresolved_exits(id) WHERE resolved_at IS NULL;",
        )?;
        // Idempotent schema migration for pre-existing databases created before compact JPEG outbox rows.
        Self::ensure_column(&conn, "pending", "snap_jpeg", "BLOB")?;
        Self::ensure_column(&conn, "pending", "thumb_jpeg", "BLOB")?;
        Self::ensure_column(&conn, "quarantined_pending", "snap_jpeg", "BLOB")?;
        Self::ensure_column(&conn, "quarantined_pending", "thumb_jpeg", "BLOB")?;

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

    fn saturating_sub_locked(counter: &AtomicUsize, delta: usize) {
        let cur = counter.load(Ordering::Acquire);
        counter.store(cur.saturating_sub(delta), Ordering::Release);
    }

    fn extract_frame_columns(frame: Option<&OutboxFrame>) -> FrameColumns<'_> {
        match frame {
            None => (0, 0, None, None, None),
            Some(OutboxFrame::RawBgr(img)) => {
                (img.width, img.height, Some(img.data.as_slice()), None, None)
            }
            Some(OutboxFrame::CompressedJpeg {
                width,
                height,
                snap_jpeg,
                thumb_jpeg,
            }) => (
                *width,
                *height,
                None,
                Some(snap_jpeg.as_slice()),
                Some(thumb_jpeg.as_slice()),
            ),
        }
    }

    pub fn push(&self, item: &PendingInspection) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = self.depth.load(Ordering::Acquire);
        // Limit disk exposure during an extended outage. The producer must
        // stop advancing at capacity, never evict a previously accepted exit.
        ensure!(n < OUTBOX_CAPACITY, "inspection journal full");
        let (w, h, bytes) = item.frame.as_ref().map_or((0, 0, None), |frame| {
            (frame.width, frame.height, Some(frame.data.as_slice()))
        });
        let inserted = conn.execute(
            "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
             VALUES (?, ?, ?, ?, ?, ?, ?, NULL, NULL)",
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
        self.depth.fetch_add(inserted, Ordering::AcqRel);
        Ok(())
    }

    /// Persist a pending inspection entry, storing compact TurboJPEG payloads in `snap_jpeg`/`thumb_jpeg`
    /// when `OutboxFrame::CompressedJpeg` is supplied (avoiding 2.76 MB raw BGR BLOBs in SQLite).
    pub fn push_entry(&self, item: &PendingOutboxEntry) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = self.depth.load(Ordering::Acquire);
        ensure!(n < OUTBOX_CAPACITY, "inspection journal full");
        let (w, h, bgr, snap_jpeg, thumb_jpeg) = Self::extract_frame_columns(item.frame.as_ref());
        let inserted = conn.execute(
            "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                item.record.crate_id,
                item.shift_id,
                item.observed.to_rfc3339(),
                serde_json::to_string(&item.record)?,
                w,
                h,
                bgr,
                snap_jpeg,
                thumb_jpeg
            ],
        )?;
        self.depth.fetch_add(inserted, Ordering::AcqRel);
        Ok(())
    }

    /// Persist a batch of pending inspection entries inside a single SQLite transaction,
    /// enforcing `OUTBOX_CAPACITY` (128) and updating `depth` in O(1) after commit.
    pub fn push_entries_batch(&self, items: &[PendingOutboxEntry]) -> Result<usize> {
        self.push_entries_batch_with(items, |apply_depth| apply_depth())
    }

    /// Persist a batch of pending inspection entries and execute `apply_accounting`
    /// with the commit callback so callers can atomically transfer staging reservations
    /// alongside `outbox.depth` under an external accounting lock.
    pub fn push_entries_batch_with<F>(
        &self,
        items: &[PendingOutboxEntry],
        apply_accounting: F,
    ) -> Result<usize>
    where
        F: FnOnce(&mut dyn FnMut()),
    {
        if items.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = self.depth.load(Ordering::Acquire);
        ensure!(
            n.saturating_add(items.len()) <= OUTBOX_CAPACITY,
            "inspection journal full"
        );
        let tx = conn.transaction()?;
        let mut inserted = 0usize;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?;
            for item in items {
                let (w, h, bgr, snap_jpeg, thumb_jpeg) =
                    Self::extract_frame_columns(item.frame.as_ref());
                inserted += stmt.execute(params![
                    item.record.crate_id,
                    item.shift_id,
                    item.observed.to_rfc3339(),
                    serde_json::to_string(&item.record)?,
                    w,
                    h,
                    bgr,
                    snap_jpeg,
                    thumb_jpeg
                ])?;
            }
        }
        tx.commit()?;
        let mut apply_depth = || {
            self.depth.fetch_add(inserted, Ordering::AcqRel);
        };
        apply_accounting(&mut apply_depth);
        Ok(inserted)
    }

    fn decode_pending_entry_row(row: &rusqlite::Row<'_>) -> Result<PendingOutboxEntry> {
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
        let snap_jpeg: Option<Vec<u8>> = row.get("snap_jpeg")?;
        let thumb_jpeg: Option<Vec<u8>> = row.get("thumb_jpeg")?;
        let frame = if let Some(snap) = snap_jpeg {
            let thumb = thumb_jpeg.ok_or_else(|| anyhow::anyhow!("missing pending thumbnail jpeg"))?;
            let width: usize = row.get("width")?;
            let height: usize = row.get("height")?;
            ensure!(
                snap.len() >= 2 && snap[0] == 0xFF && snap[1] == 0xD8
                    && thumb.len() >= 2 && thumb[0] == 0xFF && thumb[1] == 0xD8,
                "invalid pending jpeg payload"
            );
            Some(OutboxFrame::CompressedJpeg {
                width,
                height,
                snap_jpeg: snap,
                thumb_jpeg: thumb,
            })
        } else if let Some(data) = row.get::<_, Option<Vec<u8>>>("bgr")? {
            let width: usize = row.get("width")?;
            let height: usize = row.get("height")?;
            ensure!(
                width > 0
                    && height > 0
                    && width.checked_mul(height).and_then(|v| v.checked_mul(3)) == Some(data.len()),
                "invalid pending snapshot"
            );
            Some(OutboxFrame::RawBgr(BgrImage {
                width,
                height,
                data,
            }))
        } else {
            None
        };
        Ok(PendingOutboxEntry {
            shift_id,
            observed,
            record,
            frame,
        })
    }

    fn entry_to_legacy(entry: PendingOutboxEntry) -> PendingInspection {
        let frame = match entry.frame {
            Some(OutboxFrame::RawBgr(img)) => Some(img),
            Some(OutboxFrame::CompressedJpeg { .. }) | None => None,
        };
        PendingInspection {
            shift_id: entry.shift_id,
            observed: entry.observed,
            record: entry.record,
            frame,
        }
    }

    pub fn front(&self) -> Result<Option<PendingInspection>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare("SELECT * FROM pending ORDER BY id LIMIT 1")?;
        let mut rows = stmt.query([])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        Self::decode_pending_entry_row(row).map(|e| Some(Self::entry_to_legacy(e)))
    }

    pub fn front_entry(&self) -> Result<Option<PendingOutboxEntry>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare("SELECT * FROM pending ORDER BY id LIMIT 1")?;
        let mut rows = stmt.query([])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        Self::decode_pending_entry_row(row).map(Some)
    }

    /// Fetch the head pending item, atomically quarantining malformed/corrupt rows
    /// (never silently deleting them) so valid tail records continue draining while
    /// keeping readiness degraded until operator reconciliation.
    pub fn next_valid_or_quarantine(&self) -> Result<Option<PendingInspection>> {
        self.next_valid_entry_or_quarantine()
            .map(|opt| opt.map(Self::entry_to_legacy))
    }

    /// Fetch the head pending entry (preserving compact JPEG or legacy raw BGR payloads),
    /// atomically quarantining malformed/corrupt rows without deleting data.
    pub fn next_valid_entry_or_quarantine(&self) -> Result<Option<PendingOutboxEntry>> {
        Ok(self.next_valid_entries_or_quarantine(1)?.into_iter().next())
    }

    /// Fetch up to `limit` valid pending entries in FIFO order, atomically quarantining
    /// any malformed/corrupt rows encountered along the way inside a single SQLite transaction.
    pub fn next_valid_entries_or_quarantine(
        &self,
        limit: usize,
    ) -> Result<Vec<PendingOutboxEntry>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        type MalformedPendingRow = (
            i64,
            String,
            i64,
            String,
            String,
            i64,
            i64,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
            String,
        );
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut valid = Vec::with_capacity(limit);
        let mut to_quarantine: Vec<MalformedPendingRow> = Vec::new();
        let mut last_id: Option<i64> = None;

        while valid.len() < limit {
            let remaining = (limit - valid.len()) as i64;
            let mut fetched = 0usize;
            {
                let mut stmt = if last_id.is_some() {
                    conn.prepare("SELECT * FROM pending WHERE id > ?1 ORDER BY id ASC LIMIT ?2")?
                } else {
                    conn.prepare("SELECT * FROM pending ORDER BY id ASC LIMIT ?1")?
                };
                let mut rows = if let Some(prev_id) = last_id {
                    stmt.query(params![prev_id, remaining])?
                } else {
                    stmt.query(params![remaining])?
                };
                while let Some(row) = rows.next()? {
                    fetched += 1;
                    let row_id: i64 = row.get("id")?;
                    last_id = Some(row_id);
                    match Self::decode_pending_entry_row(row) {
                        Ok(entry) => valid.push(entry),
                        Err(reason) => {
                            let crate_id: String = row.get("crate_id")?;
                            let shift_id: i64 = row.get("shift_id")?;
                            let observed: String = row.get("observed")?;
                            let raw_record: String = row.get("record")?;
                            let width: i64 = row.get("width")?;
                            let height: i64 = row.get("height")?;
                            let bgr: Option<Vec<u8>> = row.get("bgr")?;
                            let snap_jpeg: Option<Vec<u8>> = row.get("snap_jpeg")?;
                            let thumb_jpeg: Option<Vec<u8>> = row.get("thumb_jpeg")?;
                            to_quarantine.push((
                                row_id,
                                crate_id,
                                shift_id,
                                observed,
                                raw_record,
                                width,
                                height,
                                bgr,
                                snap_jpeg,
                                thumb_jpeg,
                                reason.to_string(),
                            ));
                        }
                    }
                }
            }
            if fetched == 0 {
                break;
            }
        }

        if !to_quarantine.is_empty() {
            let tx = conn.transaction()?;
            let mut inserted = 0usize;
            let mut deleted = 0usize;
            {
                let mut ins = tx.prepare(
                    "INSERT INTO quarantined_pending
                     (crate_id, shift_id, observed, raw_record, width, height, bgr, snap_jpeg, thumb_jpeg, reason, quarantined_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )?;
                let mut del = tx.prepare("DELETE FROM pending WHERE id = ?")?;
                let now_str = Local::now().to_rfc3339();
                for (
                    row_id,
                    crate_id,
                    shift_id,
                    observed,
                    raw_record,
                    width,
                    height,
                    bgr,
                    snap_jpeg,
                    thumb_jpeg,
                    reason,
                ) in to_quarantine
                {
                    inserted += ins.execute(params![
                        crate_id,
                        shift_id,
                        observed,
                        raw_record,
                        width,
                        height,
                        bgr,
                        snap_jpeg,
                        thumb_jpeg,
                        reason,
                        now_str,
                    ])?;
                    deleted += del.execute(params![row_id])?;
                }
            }
            tx.commit()?;
            if deleted > 0 {
                Self::saturating_sub_locked(&self.depth, deleted);
            }
            if inserted > 0 {
                self.quarantined_count.fetch_add(inserted, Ordering::AcqRel);
            }
        }

        Ok(valid)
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
        self.replay_quarantined_with(crate_id, repaired_json, |apply_depth| apply_depth())
    }

    /// Replay a quarantined inspection entry back into `pending`, invoking
    /// `apply_accounting` after SQLite commit so callers can update capacity
    /// reservations atomically with `outbox.depth`.
    pub fn replay_quarantined_with<F>(
        &self,
        crate_id: &str,
        repaired_json: &str,
        apply_accounting: F,
    ) -> Result<()>
    where
        F: FnOnce(&mut dyn FnMut()),
    {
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
        let n = self.depth.load(Ordering::Acquire);
        ensure!(n < OUTBOX_CAPACITY, "inspection journal full");
        type QuarantinedMediaRow = (
            i64,
            i64,
            String,
            i64,
            i64,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
        );
        let row: QuarantinedMediaRow = conn.query_row(
            "SELECT id, shift_id, observed, width, height, bgr, snap_jpeg, thumb_jpeg FROM quarantined_pending
             WHERE crate_id = ? AND resolved_at IS NULL ORDER BY id ASC LIMIT 1",
            params![crate_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )?;
        let tx = conn.transaction()?;
        let inserted = tx.execute(
            "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                crate_id,
                row.1,
                row.2,
                serde_json::to_string(&parsed)?,
                row.3,
                row.4,
                row.5,
                row.6,
                row.7,
            ],
        )?;
        let updated = tx.execute(
            "UPDATE quarantined_pending SET resolved_at = ?, resolution = 'replayed' WHERE id = ?",
            params![Local::now().to_rfc3339(), row.0],
        )?;
        tx.commit()?;
        let mut apply_depth = || {
            self.depth.fetch_add(inserted, Ordering::AcqRel);
        };
        apply_accounting(&mut apply_depth);
        if updated > 0 {
            Self::saturating_sub_locked(&self.quarantined_count, updated);
        }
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
        Self::saturating_sub_locked(&self.quarantined_count, 1);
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
        let inserted = conn.execute(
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
        self.unresolved_count.fetch_add(inserted, Ordering::AcqRel);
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
        Self::saturating_sub_locked(&self.depth, 1);
        Ok(())
    }

    /// Acknowledge a batch of committed crate IDs in a single SQLite transaction,
    /// updating `depth` in O(1) after commit.
    pub fn acknowledge_batch<S: AsRef<str>>(&self, ids: &[S]) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        let mut deleted = 0usize;
        {
            let mut stmt = tx.prepare("DELETE FROM pending WHERE crate_id = ?")?;
            for id in ids {
                let n = stmt.execute([id.as_ref()])?;
                ensure!(n == 1, "missing pending inspection {}", id.as_ref());
                deleted += n;
            }
        }
        tx.commit()?;
        Self::saturating_sub_locked(&self.depth, deleted);
        Ok(deleted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::ffi::CStr;
    use std::os::raw::{c_char, c_int, c_uint, c_void};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "aavin_outbox_unit_{tag}_{}_{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    fn sample_record(id: &str) -> CrateRecord {
        CrateRecord {
            crate_id: id.to_string(),
            timestamp: "10:00:00".to_string(),
            dominant_name: "Aavin Delite 500ml".to_string(),
            dominant_id: "blue_500".to_string(),
            raw_optical_packets: 24,
            verified_packets: 24,
            total_packets: 24,
            is_compensated: false,
            overlap_note: String::new(),
            expected_packets: 24,
            total_liters: 12.0,
            total_value_rs: 528.0,
            verdict: "PASSED (12.0L / 24 Pkts)".to_string(),
            verdict_level: "pass".to_string(),
            breakdown: BTreeMap::from([("blue_500".to_string(), 24)]),
            snapshot_url: format!("/snapshots/crate_{id}.jpg"),
            thumbnail_url: format!("/snapshots/thumb_{id}.jpg"),
            db_row_id: None,
            id_ambiguous: None,
        }
    }

    fn sample_entry(id: &str) -> PendingOutboxEntry {
        PendingOutboxEntry {
            shift_id: 1,
            observed: Local::now(),
            record: sample_record(id),
            frame: Some(OutboxFrame::CompressedJpeg {
                width: 160,
                height: 90,
                snap_jpeg: vec![0xFF, 0xD8, 0xFF, 0xD9],
                thumb_jpeg: vec![0xFF, 0xD8, 0xFF, 0xD9],
            }),
        }
    }

    unsafe extern "C" fn sql_trace_cb(
        _mask: c_uint,
        ctx: *mut c_void,
        _p: *mut c_void,
        x: *mut c_void,
    ) -> c_int {
        if !ctx.is_null() && !x.is_null() {
            let log = unsafe { &mut *(ctx as *mut Vec<String>) };
            let sql = unsafe { CStr::from_ptr(x as *const c_char) }
                .to_string_lossy()
                .into_owned();
            log.push(sql);
        }
        0
    }

    fn with_sql_trace<T>(outbox: &InspectionOutbox, f: impl FnOnce() -> T) -> (T, Vec<String>) {
        let mut traced = Box::new(Vec::<String>::new());
        let ptr = (&mut *traced) as *mut Vec<String> as *mut c_void;
        {
            let conn = outbox.conn.lock().unwrap();
            unsafe {
                rusqlite::ffi::sqlite3_trace_v2(
                    conn.handle(),
                    rusqlite::ffi::SQLITE_TRACE_STMT as c_uint,
                    Some(sql_trace_cb),
                    ptr,
                );
            }
        }
        let result = f();
        {
            let conn = outbox.conn.lock().unwrap();
            unsafe {
                rusqlite::ffi::sqlite3_trace_v2(conn.handle(), 0, None, std::ptr::null_mut());
            }
        }
        (result, *traced)
    }

    #[test]
    fn incremental_counters_run_zero_count_scans_and_stay_exact() {
        let dir = test_dir("zero_scans");
        let outbox = InspectionOutbox::open(&dir).unwrap();
        assert_eq!(outbox.depth(), 0);
        assert_eq!(outbox.quarantined_count(), 0);
        assert_eq!(outbox.unresolved_count(), 0);

        // Single push_entry + acknowledge: zero SELECT count(*)
        let (_, push_sqls) = with_sql_trace(&outbox, || {
            outbox.push_entry(&sample_entry("CR-UNIT-0001")).unwrap();
        });
        assert!(
            push_sqls
                .iter()
                .all(|s| !s.to_ascii_lowercase().contains("count(*)")),
            "push_entry must not run count(*) scans, saw: {push_sqls:?}"
        );
        assert_eq!(outbox.depth(), 1);

        let (_, ack_sqls) = with_sql_trace(&outbox, || {
            outbox.acknowledge("CR-UNIT-0001").unwrap();
        });
        assert!(
            ack_sqls
                .iter()
                .all(|s| !s.to_ascii_lowercase().contains("count(*)")),
            "acknowledge must not run count(*) scans, saw: {ack_sqls:?}"
        );
        assert_eq!(outbox.depth(), 0);

        // Batch push of 16 entries: 1 transaction, zero count(*)
        let batch: Vec<PendingOutboxEntry> = (0..16)
            .map(|i| sample_entry(&format!("CR-BATCH-{i:04}")))
            .collect();
        let (pushed, batch_push_sqls) = with_sql_trace(&outbox, || {
            outbox.push_entries_batch(&batch).unwrap()
        });
        assert_eq!(pushed, 16);
        assert_eq!(outbox.depth(), 16);
        assert!(
            batch_push_sqls
                .iter()
                .all(|s| !s.to_ascii_lowercase().contains("count(*)")),
            "push_entries_batch must not run count(*) scans, saw: {batch_push_sqls:?}"
        );
        assert_eq!(
            batch_push_sqls
                .iter()
                .filter(|s| s.eq_ignore_ascii_case("COMMIT"))
                .count(),
            1,
            "push_entries_batch must execute in a single transaction"
        );

        // Fetch batch of 16 and acknowledge_batch: 1 transaction, zero count(*)
        let (fetched, fetch_sqls) = with_sql_trace(&outbox, || {
            outbox.next_valid_entries_or_quarantine(16).unwrap()
        });
        assert_eq!(fetched.len(), 16);
        assert!(
            fetch_sqls
                .iter()
                .all(|s| !s.to_ascii_lowercase().contains("count(*)")),
            "next_valid_entries_or_quarantine must not run count(*) scans"
        );

        let ids: Vec<String> = fetched.iter().map(|e| e.record.crate_id.clone()).collect();
        let (acked, batch_ack_sqls) = with_sql_trace(&outbox, || {
            outbox.acknowledge_batch(&ids).unwrap()
        });
        assert_eq!(acked, 16);
        assert_eq!(outbox.depth(), 0);
        assert!(
            batch_ack_sqls
                .iter()
                .all(|s| !s.to_ascii_lowercase().contains("count(*)")),
            "acknowledge_batch must not run count(*) scans, saw: {batch_ack_sqls:?}"
        );
        assert_eq!(
            batch_ack_sqls
                .iter()
                .filter(|s| s.eq_ignore_ascii_case("COMMIT"))
                .count(),
            1,
            "acknowledge_batch must execute in a single transaction"
        );

        // Unresolved exit + quarantine + replay + acknowledge_unresolved_quarantined
        let (_, misc_sqls) = with_sql_trace(&outbox, || {
            outbox
                .record_unresolved_exit(
                    "CR-UNRES-0001",
                    1,
                    Local::now(),
                    &sample_record("CR-UNRES-0001"),
                    "shutdown",
                )
                .unwrap();
        });
        assert!(misc_sqls
            .iter()
            .all(|s| !s.to_ascii_lowercase().contains("count(*)")));
        assert_eq!(outbox.unresolved_count(), 1);

        // Inject 2 malformed rows interleaved with 2 valid rows and verify batch quarantine.
        {
            let conn = outbox.conn.lock().unwrap();
            let now = Local::now().to_rfc3339();
            conn.execute(
                "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr)
                 VALUES (1, 'CR-BAD-01', 1, ?, '{bad1', 0, 0, NULL)",
                [&now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr)
                 VALUES (2, 'CR-GOOD-01', 1, ?, ?, 0, 0, NULL)",
                params![&now, serde_json::to_string(&sample_record("CR-GOOD-01")).unwrap()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr)
                 VALUES (3, 'CR-BAD-02', 1, ?, '{bad2', 0, 0, NULL)",
                [&now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr)
                 VALUES (4, 'CR-GOOD-02', 1, ?, ?, 0, 0, NULL)",
                params![&now, serde_json::to_string(&sample_record("CR-GOOD-02")).unwrap()],
            )
            .unwrap();
        }
        // Reopen so depth reflects direct SQL injection
        drop(outbox);
        let reopened = InspectionOutbox::open(&dir).unwrap();
        assert_eq!(reopened.depth(), 4);
        assert_eq!(reopened.quarantined_count(), 0);
        assert_eq!(reopened.unresolved_count(), 1);

        let (valid, q_sqls) = with_sql_trace(&reopened, || {
            reopened.next_valid_entries_or_quarantine(2).unwrap()
        });
        assert!(q_sqls
            .iter()
            .all(|s| !s.to_ascii_lowercase().contains("count(*)")));
        assert_eq!(valid.len(), 2);
        assert_eq!(valid[0].record.crate_id, "CR-GOOD-01");
        assert_eq!(valid[1].record.crate_id, "CR-GOOD-02");
        assert_eq!(reopened.depth(), 2);
        assert_eq!(reopened.quarantined_count(), 2);

        // Replay CR-BAD-01 and resolve CR-BAD-02
        let repaired = serde_json::to_string(&sample_record("CR-BAD-01")).unwrap();
        let (_, replay_sqls) = with_sql_trace(&reopened, || {
            reopened.replay_quarantined("CR-BAD-01", &repaired).unwrap();
            reopened
                .acknowledge_unresolved_quarantined("CR-BAD-02", "operator reviewed")
                .unwrap();
        });
        assert!(replay_sqls
            .iter()
            .all(|s| !s.to_ascii_lowercase().contains("count(*)")));
        assert_eq!(reopened.depth(), 3);
        assert_eq!(reopened.quarantined_count(), 0);

        // Verify counts match a fresh open from disk
        drop(reopened);
        let check = InspectionOutbox::open(&dir).unwrap();
        assert_eq!(check.depth(), 3);
        assert_eq!(check.quarantined_count(), 0);
        assert_eq!(check.unresolved_count(), 1);

        drop(check);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_indexes_used_by_unresolved_queries() {
        let dir = test_dir("partial_idx");
        let outbox = InspectionOutbox::open(&dir).unwrap();
        let conn = outbox.conn.lock().unwrap();

        let explain = |sql: &str| -> String {
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let details: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            details.join(" | ")
        };

        let q_count_plan =
            explain("SELECT count(*) FROM quarantined_pending WHERE resolved_at IS NULL");
        assert!(
            q_count_plan.contains("idx_quarantined_pending_unresolved"),
            "expected partial index on quarantined_pending count, got: {q_count_plan}"
        );

        let q_list_plan = explain(
            "SELECT id, crate_id FROM quarantined_pending WHERE resolved_at IS NULL ORDER BY id ASC",
        );
        assert!(
            q_list_plan.contains("idx_quarantined_pending_unresolved"),
            "expected partial index on quarantined_pending list, got: {q_list_plan}"
        );

        let u_count_plan =
            explain("SELECT count(*) FROM unresolved_exits WHERE resolved_at IS NULL");
        assert!(
            u_count_plan.contains("idx_unresolved_exits_unresolved"),
            "expected partial index on unresolved_exits count, got: {u_count_plan}"
        );

        let u_list_plan = explain(
            "SELECT id, crate_id FROM unresolved_exits WHERE resolved_at IS NULL ORDER BY id ASC",
        );
        assert!(
            u_list_plan.contains("idx_unresolved_exits_unresolved"),
            "expected partial index on unresolved_exits list, got: {u_list_plan}"
        );

        drop(conn);
        drop(outbox);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn push_entries_batch_enforces_outbox_capacity() {
        let dir = test_dir("batch_cap");
        let outbox = InspectionOutbox::open(&dir).unwrap();
        let batch_120: Vec<PendingOutboxEntry> = (0..120)
            .map(|i| sample_entry(&format!("CR-CAP-{i:04}")))
            .collect();
        assert_eq!(outbox.push_entries_batch(&batch_120).unwrap(), 120);
        assert_eq!(outbox.depth(), 120);

        // 9 more would exceed OUTBOX_CAPACITY (128) -> atomic reject, depth unchanged
        let overflow: Vec<PendingOutboxEntry> = (120..129)
            .map(|i| sample_entry(&format!("CR-CAP-{i:04}")))
            .collect();
        assert!(outbox.push_entries_batch(&overflow).is_err());
        assert_eq!(outbox.depth(), 120);

        // Exactly 8 more fits cleanly
        let exact: Vec<PendingOutboxEntry> = (120..128)
            .map(|i| sample_entry(&format!("CR-CAP-{i:04}")))
            .collect();
        assert_eq!(outbox.push_entries_batch(&exact).unwrap(), 8);
        assert_eq!(outbox.depth(), OUTBOX_CAPACITY);

        drop(outbox);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
