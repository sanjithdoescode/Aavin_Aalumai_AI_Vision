pub mod data_lock;
pub mod db;
pub mod outbox;
pub mod shift_logs;
pub mod snapshots;

pub use data_lock::*;
pub use db::*;
pub use outbox::*;
pub use shift_logs::*;
pub use snapshots::*;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use rusqlite::Connection;

const DEFAULT_SQLITE_BUSY_MS: u64 = 5000;
const SHUTDOWN_SINGLE_SQLITE_WAIT_MS: u64 = 250;
pub const DEFAULT_SHUTDOWN_SQL_SAFETY_MARGIN: Duration = Duration::from_millis(1500);

/// Shared shutdown-deadline coordination for SQLite busy handlers across
/// `ProductionDB` and `InspectionOutbox`. During normal operation, busy contention
/// waits up to `default_busy_ms` (5000 ms) in short 2-25 ms sleeps; once shutdown
/// begins, waits wake promptly and cap below the remaining stop deadline.
pub struct ShutdownControl {
    shutting_down: AtomicBool,
    default_busy_ms: AtomicU64,
    deadline: Mutex<Option<Instant>>,
}

impl Default for ShutdownControl {
    fn default() -> Self {
        Self {
            shutting_down: AtomicBool::new(false),
            default_busy_ms: AtomicU64::new(DEFAULT_SQLITE_BUSY_MS),
            deadline: Mutex::new(None),
        }
    }
}

impl ShutdownControl {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn set_default_busy_timeout_ms(&self, ms: u64) {
        self.default_busy_ms.store(ms, Ordering::Release);
    }

    pub fn mark_shutting_down(&self, default_budget: Duration) {
        let mut guard = self.deadline.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(Instant::now() + default_budget);
        }
        self.shutting_down.store(true, Ordering::Release);
    }

    pub fn set_deadline(&self, deadline: Instant) {
        let mut guard = self.deadline.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(deadline);
        self.shutting_down.store(true, Ordering::Release);
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    pub fn remaining_sql_budget(&self, safety_margin: Duration) -> Duration {
        if !self.is_shutting_down() {
            return Duration::from_millis(self.default_busy_ms.load(Ordering::Acquire));
        }
        let deadline = *self.deadline.lock().unwrap_or_else(|e| e.into_inner());
        let Some(dl) = deadline else {
            return Duration::from_millis(SHUTDOWN_SINGLE_SQLITE_WAIT_MS);
        };
        let Some(cutoff) = dl.checked_sub(safety_margin) else {
            return Duration::ZERO;
        };
        cutoff
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(SHUTDOWN_SINGLE_SQLITE_WAIT_MS))
    }
}

pub fn install_shutdown_busy_handler(
    conn: &mut Connection,
    control: Arc<ShutdownControl>,
    safety_margin: Duration,
) -> Result<()> {
    let mut last_attempts: i32 = i32::MAX;
    let mut wait_start = Instant::now();
    conn.busy_handler(Some(move |attempts: i32| {
        if attempts <= last_attempts {
            wait_start = Instant::now();
        }
        last_attempts = attempts;

        let max_wait = if control.is_shutting_down() {
            control.remaining_sql_budget(safety_margin)
        } else {
            Duration::from_millis(control.default_busy_ms.load(Ordering::Acquire))
        };
        let elapsed = wait_start.elapsed();
        if elapsed >= max_wait {
            return false;
        }
        let step = Duration::from_millis(match attempts {
            0 => 2,
            1 => 5,
            2 => 10,
            3 => 15,
            _ => 25,
        });
        let sleep_dur = step.min(max_wait.saturating_sub(elapsed));
        if sleep_dur.is_zero() {
            return false;
        }
        std::thread::sleep(sleep_dur);
        true
    }))?;
    Ok(())
}
