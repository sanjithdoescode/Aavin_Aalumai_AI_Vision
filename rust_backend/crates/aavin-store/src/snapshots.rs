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
use fast_image_resize::{PixelType, Resizer, images::{Image as FirImage, ImageRef as FirImageRef}};

pub enum SnapshotPayload {
    RawBgr(Arc<BgrImage>),
    Precompressed {
        snap_jpeg: Vec<u8>,
        thumb_jpeg: Vec<u8>,
    },
}

pub struct SnapshotJob {
    pub snap_path: PathBuf,
    pub thumb_path: PathBuf,
    pub payload: SnapshotPayload,
    reply: Sender<anyhow::Result<()>>,
}

/// Compress a BGR frame into full-resolution (quality 92) and 160 px thumbnail (quality 80)
/// JPEG byte buffers. Intended to run off the vision thread (e.g., on the staging or snapshot worker).
pub fn encode_snapshot_and_thumb(
    frame: &BgrImage,
    comp_snap: &mut turbojpeg::Compressor,
    comp_thumb: &mut turbojpeg::Compressor,
) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
    let full_img = turbojpeg::Image {
        pixels: frame.data.as_slice(),
        width: frame.width,
        pitch: frame.width * 3,
        height: frame.height,
        format: turbojpeg::PixelFormat::BGR,
    };
    let snap_jpeg = comp_snap.compress_to_vec(full_img)?;

    let th_w = 160u32;
    let th_h =
        ((frame.height as f64 * (th_w as f64 / frame.width.max(1) as f64)) as u32).max(1);
    let src_img = FirImageRef::new(
        frame.width as u32,
        frame.height as u32,
        frame.data.as_slice(),
        PixelType::U8x3,
    )?;
    let mut dst_img = FirImage::new(th_w, th_h, PixelType::U8x3);
    Resizer::new().resize(&src_img, &mut dst_img, None)?;
    let thumb = turbojpeg::Image {
        pixels: dst_img.buffer(),
        width: th_w as usize,
        pitch: th_w as usize * 3,
        height: th_h as usize,
        format: turbojpeg::PixelFormat::BGR,
    };
    let thumb_jpeg = comp_thumb.compress_to_vec(thumb)?;
    Ok((snap_jpeg, thumb_jpeg))
}

/// Reusable off-vision-thread JPEG encoder pair (quality 92 full snapshot, quality 80 160 px thumbnail).
pub struct SnapshotEncoder {
    comp_snap: turbojpeg::Compressor,
    comp_thumb: turbojpeg::Compressor,
}

impl SnapshotEncoder {
    pub fn new() -> anyhow::Result<Self> {
        let (comp_snap, comp_thumb) = new_snapshot_compressors()?;
        Ok(Self {
            comp_snap,
            comp_thumb,
        })
    }

    pub fn encode(&mut self, frame: &BgrImage) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
        encode_snapshot_and_thumb(frame, &mut self.comp_snap, &mut self.comp_thumb)
    }
}

/// Create reusable `(full_quality_92, thumb_quality_80)` TurboJPEG compressors.
pub fn new_snapshot_compressors() -> anyhow::Result<(turbojpeg::Compressor, turbojpeg::Compressor)> {
    let mut comp_snap = turbojpeg::Compressor::new()?;
    comp_snap.set_quality(92)?;
    let mut comp_thumb = turbojpeg::Compressor::new()?;
    comp_thumb.set_quality(80)?;
    Ok((comp_snap, comp_thumb))
}

/// Background disk writer & retention pruner (7 days / 5 GiB) matching `AsyncSnapshotWriter`.
pub struct AsyncSnapshotWriter {
    tx: Option<Sender<SnapshotJob>>,
    failures: Arc<AtomicUsize>,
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

fn publish(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("jpg.partial");
    let _ = fs::remove_file(&tmp);
    let mut file = fs::File::create_new(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(tmp, path)?;
    Ok(())
}

fn write_snapshot_and_thumb(
    job: &SnapshotJob,
    comp_snap: Option<&mut turbojpeg::Compressor>,
    comp_thumb: Option<&mut turbojpeg::Compressor>,
) -> anyhow::Result<()> {
    match &job.payload {
        SnapshotPayload::RawBgr(frame) => {
            let cs = comp_snap.ok_or_else(|| anyhow::anyhow!("JPEG compressor unavailable"))?;
            let ct = comp_thumb.ok_or_else(|| anyhow::anyhow!("JPEG compressor unavailable"))?;
            let (snap_jpeg, thumb_jpeg) = encode_snapshot_and_thumb(frame, cs, ct)?;
            publish(&job.snap_path, &snap_jpeg)?;
            publish(&job.thumb_path, &thumb_jpeg)?;
        }
        SnapshotPayload::Precompressed {
            snap_jpeg,
            thumb_jpeg,
        } => {
            publish(&job.snap_path, snap_jpeg)?;
            publish(&job.thumb_path, thumb_jpeg)?;
        }
    }
    if let Some(dir) = job.snap_path.parent() {
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

impl AsyncSnapshotWriter {
    pub fn start(snapshot_dir: impl AsRef<Path>, max_age_days: u64, max_bytes: u64) -> Self {
        let dir = snapshot_dir.as_ref().to_path_buf();
        let _ = fs::create_dir_all(&dir);
        let max_age = Duration::from_secs(max_age_days * 86_400);
        let (tx, rx) = bounded::<SnapshotJob>(32);
        let failures = Arc::new(AtomicUsize::new(0));
        let failures_worker = Arc::clone(&failures);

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
                    let has_space = free_disk_bytes(&dir)
                        .map(|b| b >= 500 * 1024 * 1024)
                        .unwrap_or(true);
                    let result = if has_space {
                        write_snapshot_and_thumb(&job, comp_snap.as_mut(), comp_thumb.as_mut())
                    } else {
                        Err(anyhow::anyhow!("snapshot disk reserve reached"))
                    };
                    if result.is_err() {
                        failures_worker.fetch_add(1, Ordering::Relaxed);
                    }
                    let _ = job.reply.send(result);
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
            failures,
            handle,
        }
    }

    pub fn queue_depth(&self) -> usize {
        self.tx.as_ref().map_or(0, Sender::len)
    }

    pub fn failure_count(&self) -> usize {
        self.failures.load(Ordering::Relaxed)
    }

    /// Called on the persistence worker, never on the inference thread.
    pub fn write(
        &self,
        snap_path: PathBuf,
        thumb_path: PathBuf,
        frame: impl Into<Arc<BgrImage>>,
    ) -> anyhow::Result<()> {
        self.write_payload(snap_path, thumb_path, SnapshotPayload::RawBgr(frame.into()))
    }

    /// Publish pre-compressed full and thumbnail JPEG buffers atomically without re-encoding.
    /// Called on the persistence worker, never on the inference thread.
    pub fn write_precompressed(
        &self,
        snap_path: PathBuf,
        thumb_path: PathBuf,
        snap_jpeg: Vec<u8>,
        thumb_jpeg: Vec<u8>,
    ) -> anyhow::Result<()> {
        self.write_payload(
            snap_path,
            thumb_path,
            SnapshotPayload::Precompressed {
                snap_jpeg,
                thumb_jpeg,
            },
        )
    }

    fn write_payload(
        &self,
        snap_path: PathBuf,
        thumb_path: PathBuf,
        payload: SnapshotPayload,
    ) -> anyhow::Result<()> {
        let (reply, done) = bounded(1);
        self.tx
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("snapshot writer stopped"))?
            .try_send(SnapshotJob {
                snap_path,
                thumb_path,
                payload,
                reply,
            })
            .map_err(|_| anyhow::anyhow!("snapshot writer unavailable or busy"))?;
        done.recv()?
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
