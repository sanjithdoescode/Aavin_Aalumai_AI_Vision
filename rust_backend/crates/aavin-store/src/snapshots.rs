use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use aavin_core::BgrImage;
use crossbeam_channel::{Sender, bounded};
use fast_image_resize::{PixelType, Resizer, images::Image as FirImage};

pub struct SnapshotJob {
    pub snap_path: PathBuf,
    pub thumb_path: PathBuf,
    pub frame: BgrImage,
}

/// Background disk writer & retention pruner (7 days / 5 GiB) matching `AsyncSnapshotWriter`.
pub struct AsyncSnapshotWriter {
    tx: Option<Sender<SnapshotJob>>,
    pending: Arc<AtomicUsize>,
    handle: Option<JoinHandle<()>>,
}

pub fn free_disk_bytes(path: &Path) -> Option<u64> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc == 0 {
        Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
    } else {
        None
    }
}

fn prune_old_files(dir: &Path, max_age: Duration, max_bytes: u64) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut files = Vec::new();
    let mut total_size = 0u64;

    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("jpg") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let mtime = meta.modified().unwrap_or(now);
        if now.duration_since(mtime).unwrap_or_default() > max_age {
            let _ = fs::remove_file(&p);
            continue;
        }
        let sz = meta.len();
        total_size += sz;
        files.push((mtime, sz, p));
    }

    if total_size > max_bytes {
        files.sort_by_key(|(mtime, _, _)| *mtime);
        let target = (max_bytes as f64 * 0.85) as u64;
        for (_, sz, p) in files {
            if total_size <= target {
                break;
            }
            if fs::remove_file(&p).is_ok() {
                total_size = total_size.saturating_sub(sz);
            }
        }
    }
}

fn write_snapshot_and_thumb(job: &SnapshotJob, comp_snap: &mut turbojpeg::Compressor, comp_thumb: &mut turbojpeg::Compressor) {
    let full_img = turbojpeg::Image {
        pixels: job.frame.data.as_slice(),
        width: job.frame.width,
        pitch: job.frame.width * 3,
        height: job.frame.height,
        format: turbojpeg::PixelFormat::BGR,
    };
    if let Ok(bytes) = comp_snap.compress_to_vec(full_img) {
        let _ = fs::write(&job.snap_path, bytes);
    }

    let th_w = 160u32;
    let th_h = ((job.frame.height as f64 * (th_w as f64 / job.frame.width.max(1) as f64)) as u32).max(1);
    let mut src_copy = job.frame.data.clone();
    if let Ok(src_img) = FirImage::from_slice_u8(
        job.frame.width as u32,
        job.frame.height as u32,
        &mut src_copy,
        PixelType::U8x3,
    ) {
        let mut dst_img = FirImage::new(th_w, th_h, PixelType::U8x3);
        let mut resizer = Resizer::new();
        if resizer.resize(&src_img, &mut dst_img, None).is_ok() {
            let thumb = turbojpeg::Image {
                pixels: dst_img.buffer(),
                width: th_w as usize,
                pitch: th_w as usize * 3,
                height: th_h as usize,
                format: turbojpeg::PixelFormat::BGR,
            };
            if let Ok(bytes) = comp_thumb.compress_to_vec(thumb) {
                let _ = fs::write(&job.thumb_path, bytes);
            }
        }
    }
}

impl AsyncSnapshotWriter {
    pub fn start(snapshot_dir: impl AsRef<Path>, max_age_days: u64, max_bytes: u64) -> Self {
        let dir = snapshot_dir.as_ref().to_path_buf();
        let _ = fs::create_dir_all(&dir);
        let max_age = Duration::from_secs(max_age_days * 86_400);
        let (tx, rx) = bounded::<SnapshotJob>(32);
        let pending = Arc::new(AtomicUsize::new(0));
        let pending_worker = Arc::clone(&pending);

        let handle = thread::Builder::new()
            .name("SnapshotWriter".to_string())
            .spawn(move || {
                let mut comp_snap = turbojpeg::Compressor::new().ok();
                if let Some(c) = comp_snap.as_mut() {
                    let _ = c.set_quality(92);
                }
                let mut comp_thumb = turbojpeg::Compressor::new().ok();
                if let Some(c) = comp_thumb.as_mut() {
                    let _ = c.set_quality(80);
                }
                let mut writes_since_prune = 0u32;

                while let Ok(job) = rx.recv() {
                    pending_worker.fetch_sub(1, Ordering::AcqRel);
                    let has_space = free_disk_bytes(&dir)
                        .map(|b| b >= 500 * 1024 * 1024)
                        .unwrap_or(true);
                    if has_space
                        && let (Some(cs), Some(ct)) = (comp_snap.as_mut(), comp_thumb.as_mut())
                    {
                        write_snapshot_and_thumb(&job, cs, ct);
                    }
                    writes_since_prune += 1;
                    if writes_since_prune >= 25 {
                        writes_since_prune = 0;
                        prune_old_files(&dir, max_age, max_bytes);
                    }
                }
            })
            .ok();

        Self {
            tx: Some(tx),
            pending,
            handle,
        }
    }

    pub fn queue_depth(&self) -> usize {
        self.pending.load(Ordering::Acquire)
    }

    pub fn enqueue(&self, snap_path: PathBuf, thumb_path: PathBuf, frame: BgrImage) {
        if let Some(tx) = &self.tx
            && tx
                .try_send(SnapshotJob {
                    snap_path,
                    thumb_path,
                    frame,
                })
                .is_ok()
        {
            self.pending.fetch_add(1, Ordering::AcqRel);
        }
    }
}

impl Drop for AsyncSnapshotWriter {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
