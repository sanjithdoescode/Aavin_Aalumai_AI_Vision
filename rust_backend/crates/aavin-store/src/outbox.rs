//! FIFO journal independent of the production DB's writer lock. Only the server
//! process owns this file. Acknowledge after both evidence and totals are durable.
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use aavin_core::{BgrImage, CrateRecord};
use anyhow::{Result, ensure};
use chrono::{DateTime, Local};
use rusqlite::{Connection, params};

pub struct PendingInspection {
    pub shift_id: i64,
    pub observed: DateTime<Local>,
    pub record: CrateRecord,
    pub frame: Option<BgrImage>,
}

pub struct InspectionOutbox {
    conn: Mutex<Connection>,
    depth: AtomicUsize,
}

impl InspectionOutbox {
    pub fn open(dir: &Path) -> Result<Self> {
        let conn = Connection::open(dir.join("pending_inspections.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS pending (
                id INTEGER PRIMARY KEY, crate_id TEXT NOT NULL UNIQUE,
                shift_id INTEGER NOT NULL, observed TEXT NOT NULL, record TEXT NOT NULL,
                width INTEGER NOT NULL, height INTEGER NOT NULL, bgr BLOB
             );",
        )?;
        let n = conn.query_row("SELECT count(*) FROM pending", [], |r| r.get(0))?;
        Ok(Self {
            conn: Mutex::new(conn),
            depth: AtomicUsize::new(n),
        })
    }

    pub fn depth(&self) -> usize {
        self.depth.load(Ordering::Acquire)
    }

    pub fn push(&self, item: &PendingInspection) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        // Limit disk exposure during an extended outage. The producer must
        // stop advancing at capacity, never evict a previously accepted exit.
        ensure!(self.depth() < 128, "inspection journal full");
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
        self.depth.fetch_add(1, Ordering::Release);
        Ok(())
    }

    pub fn front(&self) -> Result<Option<PendingInspection>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare("SELECT * FROM pending ORDER BY id LIMIT 1")?;
        let mut rows = stmt.query([])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let record: CrateRecord = serde_json::from_str(&row.get::<_, String>("record")?)?;
        ensure!(
            record.crate_id == row.get::<_, String>("crate_id")?
                && record.crate_id.starts_with("CR-")
                && record
                    .crate_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "invalid pending inspection identifier"
        );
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
        Ok(Some(PendingInspection {
            shift_id: row.get("shift_id")?,
            observed: row.get::<_, String>("observed")?.parse()?,
            record,
            frame,
        }))
    }

    pub fn acknowledge(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            conn.execute("DELETE FROM pending WHERE crate_id = ?", [id])? == 1,
            "missing pending inspection"
        );
        self.depth.fetch_sub(1, Ordering::Release);
        Ok(())
    }
}
