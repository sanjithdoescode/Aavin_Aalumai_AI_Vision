//! Exclusive OS file lock guarding a canonical data directory across backends.

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

pub const DATA_DIR_LOCK_FILENAME: &str = ".aavin_data_dir.lock";

/// Process-lifetime exclusive `flock(2)` guard on `<canonical_data_dir>/.aavin_data_dir.lock`.
///
/// Using `flock` (associated with the open file description rather than inode/process PIDs)
/// enforces single-owner safety across separate processes, worker forks, symlink aliases, and
/// independent in-process handles during tests.
pub struct DataDirLock {
    file: File,
    lock_path: PathBuf,
}

impl DataDirLock {
    pub fn acquire(data_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(data_dir).with_context(|| {
            format!(
                "create data_dir before acquiring lock: {}",
                data_dir.display()
            )
        })?;
        let canonical = std::fs::canonicalize(data_dir)
            .with_context(|| format!("canonicalize data_dir for lock: {}", data_dir.display()))?;
        let lock_path = canonical.join(DATA_DIR_LOCK_FILENAME);
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .with_context(|| format!("open data_dir lock {}", lock_path.display()))?;

        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::WouldBlock
                || err.raw_os_error() == Some(libc::EWOULDBLOCK)
            {
                bail!(
                    "Another backend process already owns data directory {}",
                    canonical.display()
                );
            }
            return Err(err).with_context(|| format!("acquire flock on {}", lock_path.display()));
        }

        // Record owning PID for operator diagnostics without changing lock state.
        use std::io::Write;
        let _ = file.set_len(0);
        let mut f_ref = &file;
        let _ = writeln!(f_ref, "pid={}", std::process::id());
        let _ = f_ref.flush();

        Ok(Self { file, lock_path })
    }

    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }
}

impl Drop for DataDirLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}
