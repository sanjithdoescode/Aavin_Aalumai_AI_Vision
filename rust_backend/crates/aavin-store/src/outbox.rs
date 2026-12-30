//! FIFO journal independent of the production DB's writer lock. Only the server
//! process owns this file. Acknowledge after both evidence and totals are durable.
//!
//! The server journals raw automatic exits separately before marking them logged.
//! The worker removes the raw copy only after a durable handoff to this FIFO.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use aavin_core::{BgrImage, CrateRecord, default_variant_counts};
use anyhow::{Result, ensure};
use chrono::{DateTime, Local};
use rusqlite::{Connection, params, params_from_iter, types::ValueRef};
use serde::Serialize;

use crate::{DEFAULT_SHUTDOWN_SQL_SAFETY_MARGIN, ShutdownControl, install_shutdown_busy_handler};

pub const OUTBOX_CAPACITY: usize = 128;
pub const OUTBOX_WARN_THRESHOLD: usize = 96;
const MAX_JPEG_BYTES: usize = 16 * 1024 * 1024;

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

fn is_valid_jpeg_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || bytes.len() > MAX_JPEG_BYTES {
        return false;
    }
    if !bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || !bytes.ends_with(&[0xFF, 0xD9]) {
        return false;
    }
    if bytes.len() <= 32 {
        return true;
    }
    let has_sof = bytes
        .windows(2)
        .any(|w| w[0] == 0xFF && matches!(w[1], 0xC0..=0xC3));
    let has_sos = bytes.windows(2).any(|w| w[0] == 0xFF && w[1] == 0xDA);
    has_sof && has_sos
}

fn validate_record_urls(crate_id: &str, record: &CrateRecord) -> Result<()> {
    let snap_empty = record.snapshot_url.is_empty();
    let thumb_empty = record.thumbnail_url.is_empty();
    ensure!(
        snap_empty == thumb_empty,
        "inconsistent snapshot and thumbnail URLs for {crate_id}"
    );
    if !snap_empty {
        ensure!(
            record.snapshot_url == format!("/snapshots/crate_{crate_id}.jpg")
                && record.thumbnail_url == format!("/snapshots/thumb_{crate_id}.jpg"),
            "snapshot/thumbnail URL mismatch for {crate_id}"
        );
    }
    Ok(())
}

fn row_req_text(row: &rusqlite::Row<'_>, col: &str) -> Result<String> {
    match row.get_ref(col)? {
        ValueRef::Text(bytes) => Ok(std::str::from_utf8(bytes)?.to_string()),
        other => anyhow::bail!("expected TEXT column {col}, got {:?}", other.data_type()),
    }
}

fn row_req_i64(row: &rusqlite::Row<'_>, col: &str) -> Result<i64> {
    match row.get_ref(col)? {
        ValueRef::Integer(v) => Ok(v),
        other => anyhow::bail!("expected INTEGER column {col}, got {:?}", other.data_type()),
    }
}

fn row_opt_blob(row: &rusqlite::Row<'_>, col: &str) -> Result<Option<Vec<u8>>> {
    match row.get_ref(col)? {
        ValueRef::Null => Ok(None),
        ValueRef::Blob(bytes) => Ok(Some(bytes.to_vec())),
        other => anyhow::bail!(
            "expected BLOB/NULL column {col}, got {:?}",
            other.data_type()
        ),
    }
}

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

/// Maximum aggregate payload byte budget loaded in one `InspectionOutbox` drain batch.
pub const DEFAULT_OUTBOX_BATCH_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Maximum malformed pending rows scanned/quarantined in a single bounded drain batch call.
pub const MAX_CORRUPT_QUARANTINE_PER_BATCH: usize = 32;

/// Bounded FIFO batch fetch result returning both valid entries and quarantined corrupt count.
#[derive(Debug)]
pub struct OutboxBatchFetch {
    pub entries: Vec<PendingOutboxEntry>,
    pub quarantined_count: usize,
}

#[derive(Debug, Clone)]
pub struct PendingOutboxEntry {
    pub shift_id: i64,
    pub observed: DateTime<Local>,
    pub record: CrateRecord,
    pub frame: Option<OutboxFrame>,
}

impl PendingOutboxEntry {
    /// Approximate memory/I/O payload byte weight used for bounded batch budgeting.
    pub fn payload_bytes(&self) -> usize {
        let frame_bytes = match &self.frame {
            Some(OutboxFrame::RawBgr(img)) => img.data.len(),
            Some(OutboxFrame::CompressedJpeg {
                snap_jpeg,
                thumb_jpeg,
                ..
            }) => snap_jpeg.len().saturating_add(thumb_jpeg.len()),
            None => 0,
        };
        frame_bytes
            .saturating_add(self.record.crate_id.len())
            .saturating_add(self.record.verdict.len())
            .saturating_add(256)
    }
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
pub struct QuarantinedSummary {
    pub id: i64,
    pub crate_id: String,
    pub quarantined_at: String,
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

#[derive(Debug, Clone)]
pub struct UnresolvedFallbackEntry {
    pub crate_id: String,
    pub shift_id: i64,
    pub observed: DateTime<Local>,
    pub reason: String,
    pub record: CrateRecord,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FallbackReconcileSummary {
    pub imported: usize,
    pub already_present: usize,
    pub corrupt: usize,
}

type FrameColumns<'a> = (
    usize,
    usize,
    Option<&'a [u8]>,
    Option<&'a [u8]>,
    Option<&'a [u8]>,
);

pub struct InspectionOutbox {
    conn: Mutex<Connection>,
    depth: AtomicUsize,
    quarantined_count: AtomicUsize,
    unresolved_count: AtomicUsize,
    shutdown_ctrl: Arc<ShutdownControl>,
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub fn sync_dir_best_effort(dir: &Path) -> Result<()> {
    let d = std::fs::File::open(dir)?;
    d.sync_all()?;
    Ok(())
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
        Self::open_with_shutdown(dir, ShutdownControl::new())
    }

    pub fn open_with_shutdown(dir: &Path, shutdown_ctrl: Arc<ShutdownControl>) -> Result<Self> {
        let mut conn = Connection::open(dir.join("pending_inspections.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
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
             CREATE TABLE IF NOT EXISTS fallback_evidence_v1 (
                 crate_id TEXT PRIMARY KEY, line_number INTEGER NOT NULL,
                 byte_offset INTEGER NOT NULL, raw_line BLOB NOT NULL, error TEXT NOT NULL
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
        install_shutdown_busy_handler(
            &mut conn,
            Arc::clone(&shutdown_ctrl),
            DEFAULT_SHUTDOWN_SQL_SAFETY_MARGIN,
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
            shutdown_ctrl,
        })
    }

    pub fn shutdown_control(&self) -> &Arc<ShutdownControl> {
        &self.shutdown_ctrl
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
        self.push_raw(
            item.shift_id,
            item.observed,
            &item.record,
            item.frame.as_ref(),
        )
    }

    pub fn push_raw(
        &self,
        shift_id: i64,
        observed: DateTime<Local>,
        record: &CrateRecord,
        frame: Option<&BgrImage>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = self.depth.load(Ordering::Acquire);
        // Limit disk exposure during an extended outage. The producer must
        // stop advancing at capacity, never evict a previously accepted exit.
        ensure!(n < OUTBOX_CAPACITY, "inspection journal full");
        let (w, h, bytes) = frame.map_or((0, 0, None), |frame| {
            (frame.width, frame.height, Some(frame.data.as_slice()))
        });
        let inserted = conn.execute(
            "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
             VALUES (?, ?, ?, ?, ?, ?, ?, NULL, NULL)",
            params![
                record.crate_id,
                shift_id,
                observed.to_rfc3339(),
                serde_json::to_string(record)?,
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
        let crate_id = row_req_text(row, "crate_id")?;
        let shift_id = row_req_i64(row, "shift_id")?;
        ensure!(shift_id > 0, "invalid pending shift_id {shift_id}");
        let obs_raw = row_req_text(row, "observed")?;
        let raw_record = row_req_text(row, "record")?;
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
        validate_record_urls(&crate_id, &record)?;
        let observed: DateTime<Local> = obs_raw.parse()?;

        let width_raw = row_req_i64(row, "width")?;
        let height_raw = row_req_i64(row, "height")?;
        let bgr = row_opt_blob(row, "bgr")?;
        let snap_jpeg = row_opt_blob(row, "snap_jpeg")?;
        let thumb_jpeg = row_opt_blob(row, "thumb_jpeg")?;

        ensure!(
            !(bgr.is_some() && (snap_jpeg.is_some() || thumb_jpeg.is_some())),
            "mutually exclusive bgr and jpeg payloads"
        );
        ensure!(
            snap_jpeg.is_some() == thumb_jpeg.is_some(),
            "incomplete jpeg pair: orphan snapshot or thumbnail"
        );

        let frame = if let (Some(snap), Some(thumb)) = (snap_jpeg, thumb_jpeg) {
            ensure!(
                (1..=16384).contains(&width_raw) && (1..=16384).contains(&height_raw),
                "invalid pending jpeg dimensions"
            );
            ensure!(
                is_valid_jpeg_bytes(&snap) && is_valid_jpeg_bytes(&thumb),
                "invalid pending jpeg payload"
            );
            Some(OutboxFrame::CompressedJpeg {
                width: width_raw as usize,
                height: height_raw as usize,
                snap_jpeg: snap,
                thumb_jpeg: thumb,
            })
        } else if let Some(data) = bgr {
            ensure!(
                (1..=16384).contains(&width_raw) && (1..=16384).contains(&height_raw),
                "invalid pending bgr dimensions"
            );
            let width = width_raw as usize;
            let height = height_raw as usize;
            ensure!(
                width.checked_mul(height).and_then(|v| v.checked_mul(3)) == Some(data.len()),
                "invalid pending snapshot"
            );
            Some(OutboxFrame::RawBgr(BgrImage {
                width,
                height,
                data,
            }))
        } else {
            ensure!(
                width_raw == 0 && height_raw == 0,
                "unexpected dimensions without frame payload"
            );
            None
        };
        Ok(PendingOutboxEntry {
            shift_id,
            observed,
            record,
            frame,
        })
    }

    fn lossy_text_col(row: &rusqlite::Row<'_>, col: &str) -> (String, Option<String>) {
        match row.get_ref(col) {
            Ok(ValueRef::Text(b)) => (String::from_utf8_lossy(b).into_owned(), None),
            Ok(ValueRef::Integer(i)) => (i.to_string(), Some(format!("{col}=Integer({i})"))),
            Ok(ValueRef::Real(f)) => (f.to_string(), Some(format!("{col}=Real({f})"))),
            Ok(ValueRef::Blob(b)) => (
                format!("<blob:{}B>", b.len()),
                Some(format!("{col}=Blob({}B)", b.len())),
            ),
            Ok(ValueRef::Null) => (String::new(), Some(format!("{col}=Null"))),
            Err(e) => (String::new(), Some(format!("{col}=Err({e})"))),
        }
    }

    fn lossy_i64_col(row: &rusqlite::Row<'_>, col: &str) -> (i64, Option<String>) {
        match row.get_ref(col) {
            Ok(ValueRef::Integer(i)) => (i, None),
            Ok(ValueRef::Real(f)) => (-1, Some(format!("{col}=Real({f})"))),
            Ok(ValueRef::Text(b)) => (
                -1,
                Some(format!("{col}=Text({})", String::from_utf8_lossy(b))),
            ),
            Ok(ValueRef::Blob(b)) => (-1, Some(format!("{col}=Blob({}B)", b.len()))),
            Ok(ValueRef::Null) => (-1, Some(format!("{col}=Null"))),
            Err(e) => (-1, Some(format!("{col}=Err({e})"))),
        }
    }

    fn lossy_blob_col(row: &rusqlite::Row<'_>, col: &str) -> (Option<Vec<u8>>, Option<String>) {
        match row.get_ref(col) {
            Ok(ValueRef::Null) => (None, None),
            Ok(ValueRef::Blob(b)) => (Some(b.to_vec()), None),
            Ok(ValueRef::Text(t)) => (Some(t.to_vec()), Some(format!("{col}=Text({}B)", t.len()))),
            Ok(ValueRef::Integer(i)) => (None, Some(format!("{col}=Integer({i})"))),
            Ok(ValueRef::Real(f)) => (None, Some(format!("{col}=Real({f})"))),
            Err(e) => (None, Some(format!("{col}=Err({e})"))),
        }
    }

    fn capture_raw_pending_row(
        row: &rusqlite::Row<'_>,
        row_id: i64,
        base_reason: &str,
    ) -> MalformedPendingRow {
        let mut notes = vec![base_reason.to_string()];
        let (mut crate_id, n1) = Self::lossy_text_col(row, "crate_id");
        if crate_id.is_empty() {
            crate_id = format!("CORRUPT-ROW-{row_id}");
        }
        if let Some(n) = n1 {
            notes.push(n);
        }
        let (shift_id, n2) = Self::lossy_i64_col(row, "shift_id");
        if let Some(n) = n2 {
            notes.push(n);
        }
        let (observed, n3) = Self::lossy_text_col(row, "observed");
        if let Some(n) = n3 {
            notes.push(n);
        }
        let (raw_record, n4) = Self::lossy_text_col(row, "record");
        if let Some(n) = n4 {
            notes.push(n);
        }
        let (width, n5) = Self::lossy_i64_col(row, "width");
        if let Some(n) = n5 {
            notes.push(n);
        }
        let (height, n6) = Self::lossy_i64_col(row, "height");
        if let Some(n) = n6 {
            notes.push(n);
        }
        let (bgr, n7) = Self::lossy_blob_col(row, "bgr");
        if let Some(n) = n7 {
            notes.push(n);
        }
        let (snap_jpeg, n8) = Self::lossy_blob_col(row, "snap_jpeg");
        if let Some(n) = n8 {
            notes.push(n);
        }
        let (thumb_jpeg, n9) = Self::lossy_blob_col(row, "thumb_jpeg");
        if let Some(n) = n9 {
            notes.push(n);
        }
        (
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
            notes.join("; "),
        )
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

    pub fn contains_history(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pending WHERE crate_id=?1
                  UNION ALL SELECT 1 FROM quarantined_pending WHERE crate_id=?1
                  UNION ALL SELECT 1 FROM unresolved_exits WHERE crate_id=?1)",
            [id],
            |r| r.get(0),
        )?)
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
        Ok(self
            .next_valid_entries_budgeted(
                limit,
                DEFAULT_OUTBOX_BATCH_MAX_BYTES,
                MAX_CORRUPT_QUARANTINE_PER_BATCH,
            )?
            .entries)
    }

    /// Fetch up to `limit` valid pending entries subject to an aggregate payload `max_bytes`
    /// budget (always allowing at least 1 valid entry so large legacy rows still drain) and
    /// capping quarantined malformed rows at `max_corrupt` per call so long corrupt prefixes
    /// cannot cause unbounded memory/lock spikes.
    pub fn next_valid_entries_budgeted(
        &self,
        limit: usize,
        max_bytes: usize,
        max_corrupt: usize,
    ) -> Result<OutboxBatchFetch> {
        if limit == 0 {
            return Ok(OutboxBatchFetch {
                entries: Vec::new(),
                quarantined_count: 0,
            });
        }
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut valid = Vec::with_capacity(limit);
        let mut used_bytes = 0usize;
        let mut to_quarantine: Vec<MalformedPendingRow> = Vec::new();
        let mut last_id: Option<i64> = None;
        let byte_budget = max_bytes.max(1);
        let corrupt_cap = max_corrupt.max(1);

        'scan: while valid.len() < limit && to_quarantine.len() < corrupt_cap {
            let remaining = (limit - valid.len()).max(1) as i64;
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
                        Ok(entry) => {
                            let entry_bytes = entry.payload_bytes();
                            if !valid.is_empty()
                                && used_bytes.saturating_add(entry_bytes) > byte_budget
                            {
                                break 'scan;
                            }
                            used_bytes = used_bytes.saturating_add(entry_bytes);
                            valid.push(entry);
                            if valid.len() >= limit {
                                break 'scan;
                            }
                        }
                        Err(reason) => {
                            to_quarantine.push(Self::capture_raw_pending_row(
                                row,
                                row_id,
                                &reason.to_string(),
                            ));
                            if to_quarantine.len() >= corrupt_cap {
                                break 'scan;
                            }
                        }
                    }
                }
            }
            if fetched == 0 {
                break;
            }
        }

        let quarantined_count = to_quarantine.len();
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
                        crate_id, shift_id, observed, raw_record, width, height, bgr, snap_jpeg,
                        thumb_jpeg, reason, now_str,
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

        Ok(OutboxBatchFetch {
            entries: valid,
            quarantined_count,
        })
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

    /// Bounded public-safe quarantine summary without `raw_record`, `reason`, or DB internals.
    pub fn list_quarantined_summary(&self, limit: usize) -> Result<Vec<QuarantinedSummary>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let cap = i64::try_from(limit.max(1)).unwrap_or(25);
        let mut stmt = conn.prepare(
            "SELECT id, crate_id, quarantined_at
             FROM quarantined_pending WHERE resolved_at IS NULL ORDER BY id ASC LIMIT ?",
        )?;
        let now = Local::now();
        let rows = stmt.query_map([cap], |r| {
            let quarantined_at: String = r.get(2)?;
            let age_seconds = quarantined_at
                .parse::<DateTime<Local>>()
                .map(|dt| (now - dt).num_seconds().max(0))
                .unwrap_or(0);
            Ok(QuarantinedSummary {
                id: r.get(0)?,
                crate_id: r.get(1)?,
                quarantined_at,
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
        validate_record_urls(crate_id, &parsed)?;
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
        // Commit the resolution only if the ordinary pending reader accepts it.
        {
            let mut stmt = tx.prepare("SELECT * FROM pending WHERE crate_id = ?")?;
            let mut rows = stmt.query([crate_id])?;
            Self::decode_pending_entry_row(
                rows.next()?
                    .ok_or_else(|| anyhow::anyhow!("missing replay row"))?,
            )?;
        }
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
        let entry = UnresolvedFallbackEntry {
            crate_id: crate_id.to_string(),
            shift_id,
            observed,
            reason: reason.to_string(),
            record: record.clone(),
        };
        let _ = self.record_unresolved_exits_batch(&[entry])?;
        Ok(())
    }

    /// Record a batch of unresolved exits in one idempotent transaction, skipping any
    /// `crate_id` already present in `unresolved_exits` so fallback dual-writes never duplicate.
    pub fn record_unresolved_exits_batch(
        &self,
        items: &[UnresolvedFallbackEntry],
    ) -> Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        let mut inserted = 0usize;
        let now_str = Local::now().to_rfc3339();
        {
            let mut exists_stmt =
                tx.prepare("SELECT 1 FROM unresolved_exits WHERE crate_id = ? LIMIT 1")?;
            let mut ins_stmt = tx.prepare(
                "INSERT INTO unresolved_exits (crate_id, shift_id, observed, record, reason, created_at)
                 VALUES (?, ?, ?, ?, ?, ?)",
            )?;
            let mut seen_in_batch = HashSet::with_capacity(items.len());
            for item in items {
                if !seen_in_batch.insert(item.crate_id.clone()) {
                    continue;
                }
                let already = exists_stmt
                    .query_row(params![item.crate_id], |_| Ok(()))
                    .is_ok();
                if already {
                    continue;
                }
                inserted += ins_stmt.execute(params![
                    item.crate_id,
                    item.shift_id,
                    item.observed.to_rfc3339(),
                    serde_json::to_string(&item.record)?,
                    item.reason,
                    now_str,
                ])?;
            }
        }
        tx.commit()?;
        if inserted > 0 {
            self.unresolved_count.fetch_add(inserted, Ordering::AcqRel);
        }
        Ok(inserted)
    }

    fn collect_existing_ids(
        tx: &rusqlite::Transaction<'_>,
        table: &str,
        candidate_ids: &[String],
    ) -> Result<HashSet<String>> {
        let mut found = HashSet::new();
        for chunk in candidate_ids.chunks(400) {
            if chunk.is_empty() {
                continue;
            }
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!("SELECT crate_id FROM {table} WHERE crate_id IN ({placeholders})");
            let mut stmt = tx.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(chunk.iter()), |r| r.get::<_, String>(0))?;
            for r in rows {
                found.insert(r?);
            }
        }
        Ok(found)
    }

    /// Idempotently reconcile `unresolved_exits.jsonl` into `pending_inspections.db`
    /// against committed production rows (`lookup_committed`), `pending`,
    /// `quarantined_pending`, and `unresolved_exits` (resolved or unresolved).
    /// After durable SQLite commit + WAL checkpoint, removes the reconciled JSONL file.
    pub fn reconcile_unresolved_jsonl<F>(
        &self,
        jsonl_path: &Path,
        lookup_committed: F,
    ) -> Result<FallbackReconcileSummary>
    where
        F: FnOnce(&[String]) -> Result<HashSet<String>>,
    {
        let meta = match std::fs::symlink_metadata(jsonl_path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(FallbackReconcileSummary::default());
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(
            !meta.file_type().is_symlink() && meta.file_type().is_file(),
            "refusing non-regular unresolved fallback file {}",
            jsonl_path.display()
        );

        use std::io::{BufRead, BufReader, Read};
        let mut input = BufReader::new(std::fs::File::open(jsonl_path)?);
        let mut offset = 0u64;
        let mut line = Vec::new();
        let mut rejected = Vec::new();
        let mut deduped: HashMap<String, UnresolvedFallbackEntry> = HashMap::new();
        let mut ordered_ids: Vec<String> = Vec::new();
        let mut corrupt_count = 0usize;

        for idx in 0usize.. {
            line.clear();
            let start = offset;
            let count = input
                .by_ref()
                .take(4 * 1024 * 1024 + 1)
                .read_until(b'\n', &mut line)?;
            if count == 0 {
                break;
            }
            ensure!(
                count <= 4 * 1024 * 1024,
                "oversized fallback line, original retained for manual recovery"
            );
            offset += count as u64;
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let parsed = (|| -> Result<UnresolvedFallbackEntry> {
                let val: serde_json::Value = serde_json::from_slice(&line)?;
                let crate_id = val
                    .get("crate_id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing crate_id"))?
                    .to_string();
                let shift_id = val
                    .get("shift_id")
                    .and_then(|v| v.as_i64())
                    .filter(|&s| s > 0)
                    .ok_or_else(|| anyhow::anyhow!("invalid shift_id"))?;
                let obs_str = val
                    .get("observed")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing observed"))?;
                let observed: DateTime<Local> = obs_str.parse()?;
                let reason = val
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unresolved shutdown fallback")
                    .to_string();
                let rec_val = val
                    .get("record")
                    .ok_or_else(|| anyhow::anyhow!("missing record"))?;
                let record: CrateRecord = serde_json::from_value(rec_val.clone())?;
                ensure!(
                    record.crate_id == crate_id
                        && crate_id.starts_with("CR-")
                        && crate_id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                    "invalid fallback crate_id {crate_id}"
                );
                validate_record_urls(&crate_id, &record)?;
                Ok(UnresolvedFallbackEntry {
                    crate_id,
                    shift_id,
                    observed,
                    reason,
                    record,
                })
            })();

            match parsed {
                Ok(entry) => {
                    if !deduped.contains_key(&entry.crate_id) {
                        ordered_ids.push(entry.crate_id.clone());
                        deduped.insert(entry.crate_id.clone(), entry);
                    }
                }
                Err(err) => {
                    corrupt_count += 1;
                    let cid = format!("CORRUPT-FALLBACK-L{}-{:08x}", idx + 1, fnv1a64(&line));
                    rejected.push((cid.clone(), idx + 1, start, line.clone(), err.to_string()));
                    if !deduped.contains_key(&cid) {
                        let now = Local::now();
                        let placeholder = CrateRecord {
                            crate_id: cid.clone(),
                            timestamp: now.format("%H:%M:%S").to_string(),
                            dominant_name: "Corrupt Fallback Record (quantities unknown)"
                                .to_string(),
                            dominant_id: "unknown".to_string(),
                            raw_optical_packets: 0,
                            verified_packets: 0,
                            total_packets: 0,
                            is_compensated: false,
                            overlap_note: String::new(),
                            expected_packets: 0,
                            total_liters: 0.0,
                            total_value_rs: 0.0,
                            verdict: "UNRESOLVED CORRUPT FALLBACK".to_string(),
                            verdict_level: "defect".to_string(),
                            breakdown: default_variant_counts(),
                            snapshot_url: String::new(),
                            thumbnail_url: String::new(),
                            db_row_id: None,
                            id_ambiguous: None,
                        };
                        ordered_ids.push(cid.clone());
                        deduped.insert(
                            cid.clone(),
                            UnresolvedFallbackEntry {
                                crate_id: cid,
                                shift_id: 0,
                                observed: now,
                                reason: format!(
                                    "Malformed unresolved_exits.jsonl line {}: {err}",
                                    idx + 1
                                ),
                                record: placeholder,
                            },
                        );
                    }
                }
            }
        }

        if ordered_ids.is_empty() {
            std::fs::remove_file(jsonl_path)?;
            if let Some(parent) = jsonl_path.parent() {
                let _ = sync_dir_best_effort(parent);
            }
            return Ok(FallbackReconcileSummary::default());
        }

        let committed_ids = lookup_committed(&ordered_ids)?;
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        for (id, number, offset, raw, error) in rejected {
            tx.execute(
                "INSERT OR IGNORE INTO fallback_evidence_v1 VALUES(?,?,?,?,?)",
                params![id, number, offset, raw, error],
            )?;
        }
        let pending_ids = Self::collect_existing_ids(&tx, "pending", &ordered_ids)?;
        let quar_ids = Self::collect_existing_ids(&tx, "quarantined_pending", &ordered_ids)?;
        let unres_ids = Self::collect_existing_ids(&tx, "unresolved_exits", &ordered_ids)?;

        let mut imported = 0usize;
        let mut already_present = 0usize;
        let now_str = Local::now().to_rfc3339();
        {
            let mut ins_stmt = tx.prepare(
                "INSERT INTO unresolved_exits (crate_id, shift_id, observed, record, reason, created_at)
                 VALUES (?, ?, ?, ?, ?, ?)",
            )?;
            for cid in &ordered_ids {
                if committed_ids.contains(cid)
                    || pending_ids.contains(cid)
                    || quar_ids.contains(cid)
                    || unres_ids.contains(cid)
                {
                    already_present += 1;
                    continue;
                }
                let entry = &deduped[cid];
                imported += ins_stmt.execute(params![
                    entry.crate_id,
                    entry.shift_id,
                    entry.observed.to_rfc3339(),
                    serde_json::to_string(&entry.record)?,
                    entry.reason,
                    now_str,
                ])?;
            }
        }
        tx.commit()?;
        if imported > 0 {
            self.unresolved_count.fetch_add(imported, Ordering::AcqRel);
        }
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        drop(conn);

        std::fs::remove_file(jsonl_path)?;
        if let Some(parent) = jsonl_path.parent() {
            sync_dir_best_effort(parent)?;
        }

        Ok(FallbackReconcileSummary {
            imported,
            already_present,
            corrupt: corrupt_count,
        })
    }

    pub fn acknowledge_unresolved_exit(&self, crate_id: &str, note: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let updated = conn.execute(
            "UPDATE unresolved_exits
             SET resolved_at = ?, reason = reason || ' [acknowledged: ' || ? || ']'
             WHERE id = (
                SELECT id FROM unresolved_exits
                WHERE crate_id = ? AND resolved_at IS NULL ORDER BY id ASC LIMIT 1
             )",
            params![Local::now().to_rfc3339(), note, crate_id],
        )?;
        ensure!(updated == 1, "missing unresolved exit {crate_id}");
        Self::saturating_sub_locked(&self.unresolved_count, 1);
        Ok(())
    }

    pub fn replay_unresolved_exit_with<F>(
        &self,
        crate_id: &str,
        repaired_json: Option<&str>,
        apply_accounting: F,
    ) -> Result<()>
    where
        F: FnOnce(&mut dyn FnMut()),
    {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let n = self.depth.load(Ordering::Acquire);
        ensure!(n < OUTBOX_CAPACITY, "inspection journal full");
        let (row_id, shift_id, observed, stored_record): (i64, i64, String, String) = conn
            .query_row(
                "SELECT id, shift_id, observed, record FROM unresolved_exits
                 WHERE crate_id = ? AND resolved_at IS NULL ORDER BY id ASC LIMIT 1",
                params![crate_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
        let raw_json = repaired_json.unwrap_or(&stored_record);
        let parsed: CrateRecord = serde_json::from_str(raw_json)?;
        ensure!(
            parsed.crate_id == crate_id
                && parsed.crate_id.starts_with("CR-")
                && parsed
                    .crate_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "replayed record crate_id must match unresolved identifier"
        );
        validate_record_urls(crate_id, &parsed)?;

        let tx = conn.transaction()?;
        let inserted = tx.execute(
            "INSERT INTO pending(crate_id, shift_id, observed, record, width, height, bgr, snap_jpeg, thumb_jpeg)
             VALUES (?, ?, ?, ?, 0, 0, NULL, NULL, NULL)",
            params![
                crate_id,
                shift_id,
                observed,
                serde_json::to_string(&parsed)?,
            ],
        )?;
        let updated = tx.execute(
            "UPDATE unresolved_exits SET resolved_at = ? WHERE id = ?",
            params![Local::now().to_rfc3339(), row_id],
        )?;
        tx.commit()?;
        let mut apply_depth = || {
            self.depth.fetch_add(inserted, Ordering::AcqRel);
        };
        apply_accounting(&mut apply_depth);
        if updated > 0 {
            Self::saturating_sub_locked(&self.unresolved_count, updated);
        }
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
        let (pushed, batch_push_sqls) =
            with_sql_trace(&outbox, || outbox.push_entries_batch(&batch).unwrap());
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
        let (acked, batch_ack_sqls) =
            with_sql_trace(&outbox, || outbox.acknowledge_batch(&ids).unwrap());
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
        assert!(
            misc_sqls
                .iter()
                .all(|s| !s.to_ascii_lowercase().contains("count(*)"))
        );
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
                params![
                    &now,
                    serde_json::to_string(&sample_record("CR-GOOD-01")).unwrap()
                ],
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
                params![
                    &now,
                    serde_json::to_string(&sample_record("CR-GOOD-02")).unwrap()
                ],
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
        assert!(
            q_sqls
                .iter()
                .all(|s| !s.to_ascii_lowercase().contains("count(*)"))
        );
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
        assert!(
            replay_sqls
                .iter()
                .all(|s| !s.to_ascii_lowercase().contains("count(*)"))
        );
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
