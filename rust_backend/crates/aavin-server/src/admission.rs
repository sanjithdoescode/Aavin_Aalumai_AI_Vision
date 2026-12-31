//! Small write-ahead spool. The server holds DataDirLock for its lifetime.
//! No DB, compression or queue locks are needed to write the raw frame.
use aavin_core::{BgrImage, CrateRecord};
use aavin_store::{InspectionOutbox, ProductionDB};
use anyhow::{Result, ensure};
use chrono::{DateTime, Local};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub(crate) struct Journal {
    dir: PathBuf,
    files: Mutex<HashMap<String, PathBuf>>,
    sequence: AtomicU64,
    write_ns: AtomicU64,
}

// Preserve even unencodable frames for retry or quarantine. Enforce the
// outbox's maximum raw byte budget independently of decoder axis limits.
fn payload_len(width: usize, height: usize) -> Result<usize> {
    ensure!(
        (width == 0) == (height == 0),
        "incomplete admission dimensions"
    );
    let pixels = width
        .checked_mul(height)
        .filter(|&n| n <= 16384 * 16384)
        .ok_or_else(|| anyhow::anyhow!("admission frame exceeds raw byte budget"))?;
    Ok(pixels * 3)
}

impl Journal {
    pub fn recover(root: &Path, outbox: &InspectionOutbox, db: &ProductionDB) -> Result<Self> {
        let dir = root.join("admission");
        fs::create_dir_all(&dir)?;
        ensure!(!dir.is_symlink(), "invalid admission directory");
        File::open(root)?.sync_all()?;
        let mut paths = fs::read_dir(&dir)?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<std::io::Result<Vec<_>>>()?;
        paths.sort();
        for path in paths {
            if path.extension().is_none_or(|e| e != "exit") {
                continue;
            }
            ensure!(
                path.symlink_metadata()?.is_file(),
                "expected regular admission file"
            );
            let mut reader = BufReader::new(File::open(&path)?);
            let mut line = String::new();
            reader.by_ref().take(1 << 20).read_line(&mut line)?;
            ensure!(line.ends_with('\n'), "truncated admission");
            let (shift, observed, record, width, height): (
                i64,
                DateTime<Local>,
                CrateRecord,
                usize,
                usize,
            ) = serde_json::from_str(&line)?;
            let id = &record.crate_id;
            if !outbox.contains_history(id)?
                && db.get_crates_by_ids(std::slice::from_ref(id))?.is_empty()
            {
                let expected = payload_len(width, height)?;
                ensure!(
                    reader.get_ref().metadata()?.len() == (line.len() + expected) as u64,
                    "incomplete admission image"
                );
                let mut data = Vec::new();
                reader.take(expected as u64 + 1).read_to_end(&mut data)?;
                ensure!(expected == data.len(), "incomplete admission image");
                let frame = (!data.is_empty()).then_some(BgrImage {
                    width,
                    height,
                    data,
                });
                outbox.push_raw(shift, observed, &record, frame.as_ref())?;
            }
            fs::remove_file(path)?;
        }
        File::open(&dir)?.sync_all()?;
        Ok(Self {
            dir,
            files: Mutex::default(),
            sequence: 0.into(),
            write_ns: 0.into(),
        })
    }

    pub fn depth(&self) -> usize {
        self.files.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn write_time(&self) -> Duration {
        Duration::from_nanos(self.write_ns.load(Ordering::Relaxed))
    }

    // Called under the admission mutex. Reuse the same file on a directory-sync retry.
    pub fn persist(
        &self,
        shift: i64,
        observed: DateTime<Local>,
        record: &CrateRecord,
        frame: Option<&BgrImage>,
    ) -> Result<()> {
        // The admission mutex serializes producers. A writer can only retire
        // entries already published to staging, after this method returns.
        let retry = self
            .files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&record.crate_id);
        let mut elapsed = Duration::ZERO;
        if !retry {
            let seq = self.sequence.fetch_add(1, Ordering::Relaxed);
            let path = self.dir.join(format!("{seq:020}.exit"));
            let temp = self.dir.join("incomplete");
            let (w, h) = frame.map_or((0, 0), |im| (im.width, im.height));
            if let Some(image) = frame {
                ensure!(
                    payload_len(w, h)? == image.data.len(),
                    "invalid admission frame"
                );
            }
            let mut header = serde_json::to_vec(&(shift, observed, record, w, h))?;
            ensure!(header.len() < 1 << 20, "oversized admission record");
            header.push(b'\n');
            // Keep mutex contention and serialization outside the storage timer.
            let start = Instant::now();
            if temp.try_exists()? {
                fs::remove_file(&temp)?;
            }
            let mut f = File::create_new(&temp)?;
            f.write_all(&header)?;
            if let Some(im) = frame {
                f.write_all(&im.data)?;
            }
            // fdatasync includes the length and all bytes needed for recovery.
            // The directory sync below commits the rename before publication.
            f.sync_data()?;
            fs::rename(temp, &path)?;
            elapsed = start.elapsed();
            self.files
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(record.crate_id.clone(), path);
        }
        let start = Instant::now();
        File::open(&self.dir)?.sync_all()?;
        elapsed += start.elapsed();
        self.write_ns
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
        Ok(())
    }

    pub fn acknowledge_batch(&self, ids: &[&str]) -> Result<()> {
        for &id in ids {
            // Unlinking a multi-megabyte frame and syncing the directory
            // can stall. Keep the entry counted until unlink succeeds.
            let path = self
                .files
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(id)
                .cloned();
            if let Some(path) = path {
                fs::remove_file(path)?;
                self.files
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(id);
            }
        }
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_unlink_keeps_journal_entry_counted_until_retry() {
        let dir = std::env::temp_dir().join(format!("journal-retry-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("0001.exit");
        let journal = Journal {
            dir: dir.clone(),
            files: Mutex::new(HashMap::from([("crate".to_owned(), path.clone())])),
            sequence: 2.into(),
            write_ns: 0.into(),
        };
        assert!(journal.acknowledge_batch(&["crate"]).is_err());
        assert_eq!(journal.depth(), 1);
        File::create(&path).unwrap();
        journal.acknowledge_batch(&["crate", "crate"]).unwrap();
        assert_eq!(journal.depth(), 0);
        assert!(!path.exists());
        fs::remove_dir(dir).unwrap();
    }
}
