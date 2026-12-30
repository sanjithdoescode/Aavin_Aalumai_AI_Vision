use std::collections::{BTreeSet, HashMap};
use std::ffi::CString;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use aavin_core::BgrImage;
use crossbeam_channel::{RecvTimeoutError, Sender, bounded};
use fast_image_resize::{
    PixelType, Resizer,
    images::{Image as FirImage, ImageRef as FirImageRef},
};

const PRUNER_CHANNEL_CAPACITY: usize = 256;
const DEFAULT_RECONCILE_INTERVAL: Duration = Duration::from_secs(300);
const PRUNE_TARGET_RATIO: f64 = 0.85;

pub enum SnapshotPayload {
    RawBgr(Arc<BgrImage>),
    Precompressed {
        snap_jpeg: Vec<u8>,
        thumb_jpeg: Vec<u8>,
    },
}

pub struct SnapshotBatchItem {
    pub snap_path: PathBuf,
    pub thumb_path: PathBuf,
    pub payload: SnapshotPayload,
}

struct SnapshotBatchJob {
    items: Vec<SnapshotBatchItem>,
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
    let th_h = ((frame.height as f64 * (th_w as f64 / frame.width.max(1) as f64)) as u32).max(1);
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
pub fn new_snapshot_compressors() -> anyhow::Result<(turbojpeg::Compressor, turbojpeg::Compressor)>
{
    let mut comp_snap = turbojpeg::Compressor::new()?;
    comp_snap.set_quality(92)?;
    let mut comp_thumb = turbojpeg::Compressor::new()?;
    comp_thumb.set_quality(80)?;
    Ok((comp_snap, comp_thumb))
}

/// Background disk writer & incremental retention pruner (7 days / 5 GiB) matching `AsyncSnapshotWriter`.
pub struct AsyncSnapshotWriter {
    tx: Mutex<Option<Sender<SnapshotBatchJob>>>,
    failures: Arc<AtomicUsize>,
    dir_syncs: Arc<AtomicUsize>,
    reused_pairs: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
    writer_done: Arc<(Mutex<bool>, std::sync::Condvar)>,
    pruner_done: Arc<(Mutex<bool>, std::sync::Condvar)>,
    handle: Mutex<Option<JoinHandle<()>>>,
    pruner_handle: Mutex<Option<JoinHandle<()>>>,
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

struct WrittenFile {
    path: PathBuf,
    mtime: SystemTime,
    size: u64,
}

struct PruneEvent {
    files: [WrittenFile; 2],
}

fn pair_key_for_path(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if let Some(rest) = name.strip_prefix("crate_")
        && let Some(stem) = rest.strip_suffix(".jpg")
    {
        return format!("pair:{stem}");
    }
    if let Some(rest) = name.strip_prefix("thumb_")
        && let Some(stem) = rest.strip_suffix(".jpg")
    {
        return format!("pair:{stem}");
    }
    format!("file:{name}")
}

#[derive(Default)]
struct SnapshotIndex {
    by_time: BTreeSet<(SystemTime, Arc<Path>)>,
    by_path: HashMap<Arc<Path>, (SystemTime, u64)>,
    by_pair: HashMap<String, Vec<Arc<Path>>>,
    total_bytes: u64,
}

impl SnapshotIndex {
    fn insert(&mut self, path: PathBuf, mtime: SystemTime, size: u64) {
        let pair_key = pair_key_for_path(&path);
        let key: Arc<Path> = Arc::from(path.into_boxed_path());
        if let Some((old_mtime, old_size)) = self.by_path.insert(Arc::clone(&key), (mtime, size)) {
            self.by_time.remove(&(old_mtime, Arc::clone(&key)));
            self.total_bytes = self.total_bytes.saturating_sub(old_size);
        } else {
            self.by_pair
                .entry(pair_key)
                .or_default()
                .push(Arc::clone(&key));
        }
        self.by_time.insert((mtime, key));
        self.total_bytes = self.total_bytes.saturating_add(size);
    }

    fn record_written(&mut self, event: PruneEvent, dir: &Path) {
        for file in event.files {
            if file.path.parent() == Some(dir)
                && file.path.extension().and_then(|e| e.to_str()) == Some("jpg")
            {
                self.insert(file.path, file.mtime, file.size);
            }
        }
    }

    /// Rebuilds the in-memory chronological index from `dir`.
    /// Returns `false` if `shutdown` was signaled mid-scan.
    fn reconcile(&mut self, dir: &Path, shutdown: &AtomicBool) -> bool {
        self.by_time.clear();
        self.by_path.clear();
        self.by_pair.clear();
        self.total_bytes = 0;

        let Ok(rd) = fs::read_dir(dir) else {
            return !shutdown.load(Ordering::Acquire);
        };
        let now = SystemTime::now();

        for entry in rd.flatten() {
            if shutdown.load(Ordering::Relaxed) {
                return false;
            }
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("jpg") {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let mtime = meta.modified().unwrap_or(now);
            let sz = meta.len();
            self.insert(p, mtime, sz);
        }

        !shutdown.load(Ordering::Acquire)
    }

    fn remove_pair_for_path(&mut self, path: &Path, dirty: &AtomicBool) {
        let pair_key = pair_key_for_path(path);
        let members = self
            .by_pair
            .remove(&pair_key)
            .unwrap_or_else(|| vec![Arc::from(path.to_path_buf().into_boxed_path())]);
        let mut failed_members = Vec::new();
        for member in members {
            let Some((mtime, sz)) = self.by_path.remove(&member) else {
                continue;
            };
            self.by_time.remove(&(mtime, Arc::clone(&member)));
            match fs::remove_file(member.as_ref()) {
                Ok(()) => {
                    self.total_bytes = self.total_bytes.saturating_sub(sz);
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    self.total_bytes = self.total_bytes.saturating_sub(sz);
                }
                Err(_) => {
                    self.by_path.insert(Arc::clone(&member), (mtime, sz));
                    self.by_time.insert((mtime, Arc::clone(&member)));
                    failed_members.push(member);
                    dirty.store(true, Ordering::Release);
                }
            }
        }
        if !failed_members.is_empty() {
            self.by_pair.insert(pair_key, failed_members);
        }
    }

    fn evict(
        &mut self,
        now: SystemTime,
        max_age: Duration,
        max_bytes: u64,
        dirty: &AtomicBool,
        shutdown: &AtomicBool,
    ) {
        // 1. Evict expired files older than `max_age` by full evidence pair.
        while !shutdown.load(Ordering::Relaxed) {
            let Some((mtime, _)) = self.by_time.first() else {
                break;
            };
            if now.duration_since(*mtime).unwrap_or_default() <= max_age {
                break;
            }
            let Some((_, path)) = self.by_time.pop_first() else {
                break;
            };
            if !self.by_path.contains_key(&path) {
                continue;
            }
            self.remove_pair_for_path(path.as_ref(), dirty);
        }

        // 2. Evict oldest pairs when tracked bytes exceed `max_bytes`, trimming down to 85%.
        if self.total_bytes > max_bytes {
            let target = (max_bytes as f64 * PRUNE_TARGET_RATIO) as u64;
            while !shutdown.load(Ordering::Relaxed) && self.total_bytes > target {
                let Some((_, path)) = self.by_time.pop_first() else {
                    break;
                };
                if !self.by_path.contains_key(&path) {
                    continue;
                }
                self.remove_pair_for_path(path.as_ref(), dirty);
            }
        }
    }
}

fn run_pruner_loop(
    dir: PathBuf,
    pruner_rx: crossbeam_channel::Receiver<PruneEvent>,
    dirty: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    max_age: Duration,
    max_bytes: u64,
    reconcile_interval: Duration,
) {
    let mut index = SnapshotIndex::default();
    if !index.reconcile(&dir, &shutdown) {
        return;
    }
    let mut last_reconcile = Instant::now();
    index.evict(SystemTime::now(), max_age, max_bytes, &dirty, &shutdown);

    loop {
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        let timeout = reconcile_interval.saturating_sub(last_reconcile.elapsed());
        match pruner_rx.recv_timeout(timeout) {
            Ok(event) => {
                index.record_written(event, &dir);
                while let Ok(more) = pruner_rx.try_recv() {
                    index.record_written(more, &dir);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        if shutdown.load(Ordering::Acquire) {
            break;
        }

        if dirty.swap(false, Ordering::AcqRel) || last_reconcile.elapsed() >= reconcile_interval {
            if !index.reconcile(&dir, &shutdown) {
                break;
            }
            last_reconcile = Instant::now();
        }

        index.evict(SystemTime::now(), max_age, max_bytes, &dirty, &shutdown);
    }
}

struct StagedPartialsGuard {
    paths: Vec<PathBuf>,
}

impl StagedPartialsGuard {
    fn new() -> Self {
        Self { paths: Vec::new() }
    }

    fn stage_file(&mut self, final_path: &Path, bytes: &[u8]) -> anyhow::Result<PathBuf> {
        use std::io::Write;
        let tmp = final_path.with_extension("jpg.partial");
        let _ = fs::remove_file(&tmp);
        self.paths.push(tmp.clone());
        let mut file = fs::File::create_new(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(tmp)
    }
}

impl Drop for StagedPartialsGuard {
    fn drop(&mut self) {
        for p in &self.paths {
            let _ = fs::remove_file(p);
        }
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotPublishFault {
    FailBeforeSecondWrite,
    FailBeforeFirstRename,
    FailBeforeSecondRename,
    FailBeforeDirSync,
}

#[doc(hidden)]
pub fn write_snapshot_batch_for_test(
    items: &[SnapshotBatchItem],
    dir_syncs: &AtomicUsize,
    fault: Option<SnapshotPublishFault>,
) -> anyhow::Result<Vec<(u64, u64)>> {
    let mut comp_snap = turbojpeg::Compressor::new().ok();
    if let Some(c) = comp_snap.as_mut() {
        let _ = c.set_quality(92);
    }
    let mut comp_thumb = turbojpeg::Compressor::new().ok();
    if let Some(c) = comp_thumb.as_mut() {
        let _ = c.set_quality(80);
    }
    write_snapshot_batch_with_fault(
        items,
        comp_snap.as_mut(),
        comp_thumb.as_mut(),
        dir_syncs,
        None,
        fault,
    )
}

fn is_verified_jpeg_file(path: &Path) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let len = meta.len();
    if len < 4 {
        return None;
    }
    let mut f = fs::File::open(path).ok()?;
    let mut head = [0u8; 2];
    f.read_exact(&mut head).ok()?;
    let mut tail = [0u8; 2];
    f.seek(SeekFrom::End(-2)).ok()?;
    f.read_exact(&mut tail).ok()?;
    if head == [0xFF, 0xD8] && tail == [0xFF, 0xD9] {
        Some(len)
    } else {
        None
    }
}

fn verified_existing_snapshot_pair(snap_path: &Path, thumb_path: &Path) -> Option<(u64, u64)> {
    let s = is_verified_jpeg_file(snap_path)?;
    let t = is_verified_jpeg_file(thumb_path)?;
    Some((s, t))
}

fn write_snapshot_batch_with_fault(
    items: &[SnapshotBatchItem],
    comp_snap: Option<&mut turbojpeg::Compressor>,
    comp_thumb: Option<&mut turbojpeg::Compressor>,
    dir_syncs: &AtomicUsize,
    reused_pairs: Option<&AtomicUsize>,
    fault: Option<SnapshotPublishFault>,
) -> anyhow::Result<Vec<(u64, u64)>> {
    let mut comp_snap = comp_snap;
    let mut comp_thumb = comp_thumb;
    enum PreparedOrReused<'a> {
        Reused {
            snap_size: u64,
            thumb_size: u64,
        },
        Staged {
            snap_path: &'a Path,
            thumb_path: &'a Path,
            snap_partial: PathBuf,
            thumb_partial: PathBuf,
            snap_existed: bool,
            thumb_existed: bool,
            snap_size: u64,
            thumb_size: u64,
        },
    }

    let mut partials = StagedPartialsGuard::new();
    let mut prepared = Vec::with_capacity(items.len());
    let mut dirs_to_sync: BTreeSet<&Path> = BTreeSet::new();

    for item in items {
        if fault.is_none()
            && let Some((snap_size, thumb_size)) =
                verified_existing_snapshot_pair(&item.snap_path, &item.thumb_path)
        {
            if let Some(counter) = reused_pairs {
                counter.fetch_add(1, Ordering::Relaxed);
            }
            prepared.push(PreparedOrReused::Reused {
                snap_size,
                thumb_size,
            });
            continue;
        }
        let snap_existed = item.snap_path.exists();
        let thumb_existed = item.thumb_path.exists();
        let (snap_partial, thumb_partial, snap_size, thumb_size) = match &item.payload {
            SnapshotPayload::RawBgr(frame) => {
                let cs = comp_snap
                    .as_deref_mut()
                    .ok_or_else(|| anyhow::anyhow!("JPEG compressor unavailable"))?;
                let ct = comp_thumb
                    .as_deref_mut()
                    .ok_or_else(|| anyhow::anyhow!("JPEG compressor unavailable"))?;
                let (snap_jpeg, thumb_jpeg) = encode_snapshot_and_thumb(frame, cs, ct)?;
                let sp = partials.stage_file(&item.snap_path, &snap_jpeg)?;
                if fault == Some(SnapshotPublishFault::FailBeforeSecondWrite) {
                    anyhow::bail!("injected fault before second partial write");
                }
                let tp = partials.stage_file(&item.thumb_path, &thumb_jpeg)?;
                (sp, tp, snap_jpeg.len() as u64, thumb_jpeg.len() as u64)
            }
            SnapshotPayload::Precompressed {
                snap_jpeg,
                thumb_jpeg,
            } => {
                let sp = partials.stage_file(&item.snap_path, snap_jpeg)?;
                if fault == Some(SnapshotPublishFault::FailBeforeSecondWrite) {
                    anyhow::bail!("injected fault before second partial write");
                }
                let tp = partials.stage_file(&item.thumb_path, thumb_jpeg)?;
                (sp, tp, snap_jpeg.len() as u64, thumb_jpeg.len() as u64)
            }
        };
        if let Some(dir) = item.snap_path.parent() {
            dirs_to_sync.insert(dir);
        }
        if let Some(dir) = item.thumb_path.parent() {
            dirs_to_sync.insert(dir);
        }
        prepared.push(PreparedOrReused::Staged {
            snap_path: &item.snap_path,
            thumb_path: &item.thumb_path,
            snap_partial,
            thumb_partial,
            snap_existed,
            thumb_existed,
            snap_size,
            thumb_size,
        });
    }

    let mut sizes = Vec::with_capacity(prepared.len());
    for entry in &prepared {
        match entry {
            PreparedOrReused::Reused {
                snap_size,
                thumb_size,
            } => {
                sizes.push((*snap_size, *thumb_size));
            }
            PreparedOrReused::Staged {
                snap_path,
                thumb_path,
                snap_partial,
                thumb_partial,
                snap_existed,
                thumb_existed,
                snap_size,
                thumb_size,
            } => {
                if fault == Some(SnapshotPublishFault::FailBeforeFirstRename) {
                    anyhow::bail!("injected fault before first rename");
                }
                fs::rename(snap_partial, snap_path)?;
                if fault == Some(SnapshotPublishFault::FailBeforeSecondRename) {
                    if !*snap_existed {
                        let _ = fs::remove_file(snap_path);
                    }
                    anyhow::bail!("injected fault before second rename");
                }
                if let Err(e) = fs::rename(thumb_partial, thumb_path) {
                    if !*snap_existed {
                        let _ = fs::remove_file(snap_path);
                    }
                    if !*thumb_existed {
                        let _ = fs::remove_file(thumb_path);
                    }
                    return Err(e.into());
                }
                sizes.push((*snap_size, *thumb_size));
            }
        }
    }

    if fault == Some(SnapshotPublishFault::FailBeforeDirSync) {
        anyhow::bail!("injected fault before dir sync");
    }
    for dir in dirs_to_sync {
        fs::File::open(dir)?.sync_all()?;
        dir_syncs.fetch_add(1, Ordering::Relaxed);
    }
    Ok(sizes)
}

fn cleanup_abandoned_partials(dir: &Path) {
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("partial") {
                let _ = fs::remove_file(p);
            }
        }
    }
}

impl AsyncSnapshotWriter {
    pub fn start(
        snapshot_dir: impl AsRef<Path>,
        max_age_days: u64,
        max_bytes: u64,
    ) -> anyhow::Result<Self> {
        Self::start_with_config(
            snapshot_dir,
            Duration::from_secs(max_age_days.saturating_mul(86_400)),
            max_bytes,
            DEFAULT_RECONCILE_INTERVAL,
        )
    }

    fn start_with_config(
        snapshot_dir: impl AsRef<Path>,
        max_age: Duration,
        max_bytes: u64,
        reconcile_interval: Duration,
    ) -> anyhow::Result<Self> {
        Self::start_with_spawn_control(
            snapshot_dir,
            max_age,
            max_bytes,
            reconcile_interval,
            false,
            false,
        )
    }

    #[doc(hidden)]
    pub fn start_with_spawn_failure_for_test(
        snapshot_dir: impl AsRef<Path>,
        fail_pruner: bool,
        fail_writer: bool,
    ) -> anyhow::Result<Self> {
        Self::start_with_spawn_control(
            snapshot_dir,
            Duration::from_secs(7 * 86_400),
            5 * 1024 * 1024 * 1024,
            DEFAULT_RECONCILE_INTERVAL,
            fail_pruner,
            fail_writer,
        )
    }

    fn start_with_spawn_control(
        snapshot_dir: impl AsRef<Path>,
        max_age: Duration,
        max_bytes: u64,
        reconcile_interval: Duration,
        fail_pruner: bool,
        fail_writer: bool,
    ) -> anyhow::Result<Self> {
        use anyhow::Context as _;
        let dir = snapshot_dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create snapshot directory {}", dir.display()))?;
        cleanup_abandoned_partials(&dir);
        let _ = new_snapshot_compressors()
            .context("failed to initialize TurboJPEG snapshot compressors")?;

        let (tx, rx) = bounded::<SnapshotBatchJob>(32);
        let (pruner_tx, pruner_rx) = bounded::<PruneEvent>(PRUNER_CHANNEL_CAPACITY);
        let failures = Arc::new(AtomicUsize::new(0));
        let failures_worker = Arc::clone(&failures);
        let dir_syncs = Arc::new(AtomicUsize::new(0));
        let dir_syncs_worker = Arc::clone(&dir_syncs);
        let reused_pairs = Arc::new(AtomicUsize::new(0));
        let reused_pairs_worker = Arc::clone(&reused_pairs);
        let dirty = Arc::new(AtomicBool::new(false));
        let writer_dirty = Arc::clone(&dirty);
        let shutdown = Arc::new(AtomicBool::new(false));
        let pruner_shutdown = Arc::clone(&shutdown);
        let pruner_dir = dir.clone();
        let writer_done = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let writer_done_worker = Arc::clone(&writer_done);
        let pruner_done = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let pruner_done_worker = Arc::clone(&pruner_done);

        let pruner_handle = if fail_pruner {
            return Err(anyhow::anyhow!("injected SnapshotPruner spawn failure"));
        } else {
            thread::Builder::new()
                .name("SnapshotPruner".to_string())
                .spawn(move || {
                    struct SignalOnDrop(Arc<(Mutex<bool>, std::sync::Condvar)>);
                    impl Drop for SignalOnDrop {
                        fn drop(&mut self) {
                            let mut g = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
                            *g = true;
                            self.0.1.notify_all();
                        }
                    }
                    let _signal = SignalOnDrop(pruner_done_worker);
                    run_pruner_loop(
                        pruner_dir,
                        pruner_rx,
                        dirty,
                        pruner_shutdown,
                        max_age,
                        max_bytes,
                        reconcile_interval,
                    );
                })
                .context("failed to spawn SnapshotPruner thread")?
        };

        let (init_tx, init_rx) = bounded::<anyhow::Result<()>>(1);
        let handle = if fail_writer {
            shutdown.store(true, Ordering::Release);
            drop(pruner_tx);
            let _ = pruner_handle.join();
            return Err(anyhow::anyhow!("injected SnapshotWriter spawn failure"));
        } else {
            match thread::Builder::new()
                .name("SnapshotWriter".to_string())
                .spawn(move || {
                    struct SignalOnDrop(Arc<(Mutex<bool>, std::sync::Condvar)>);
                    impl Drop for SignalOnDrop {
                        fn drop(&mut self) {
                            let mut g = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
                            *g = true;
                            self.0.1.notify_all();
                        }
                    }
                    let _signal = SignalOnDrop(writer_done_worker);
                    let (mut comp_snap, mut comp_thumb) = match new_snapshot_compressors() {
                        Ok(pair) => {
                            let _ = init_tx.send(Ok(()));
                            pair
                        }
                        Err(e) => {
                            let _ = init_tx.send(Err(anyhow::anyhow!(
                                "failed to initialize snapshot JPEG compressors: {e}"
                            )));
                            return;
                        }
                    };

                    while let Ok(job) = rx.recv() {
                        let has_space = free_disk_bytes(&dir)
                            .map(|b| b >= 500 * 1024 * 1024)
                            .unwrap_or(true);
                        let write_outcome = if has_space {
                            write_snapshot_batch_with_fault(
                                &job.items,
                                Some(&mut comp_snap),
                                Some(&mut comp_thumb),
                                &dir_syncs_worker,
                                Some(&reused_pairs_worker),
                                None,
                            )
                        } else {
                            Err(anyhow::anyhow!("snapshot disk reserve reached"))
                        };
                        let sizes = match &write_outcome {
                            Ok(sizes) => Some(sizes.clone()),
                            Err(_) => {
                                failures_worker.fetch_add(1, Ordering::Relaxed);
                                None
                            }
                        };
                        let _ = job.reply.send(write_outcome.map(|_| ()));

                        if let Some(batch_sizes) = sizes {
                            let mtime = SystemTime::now();
                            for (item, (snap_size, thumb_size)) in
                                job.items.into_iter().zip(batch_sizes)
                            {
                                let event = PruneEvent {
                                    files: [
                                        WrittenFile {
                                            path: item.snap_path,
                                            mtime,
                                            size: snap_size,
                                        },
                                        WrittenFile {
                                            path: item.thumb_path,
                                            mtime,
                                            size: thumb_size,
                                        },
                                    ],
                                };
                                if pruner_tx.try_send(event).is_err() {
                                    writer_dirty.store(true, Ordering::Release);
                                }
                            }
                        }
                    }
                }) {
                Ok(h) => h,
                Err(e) => {
                    shutdown.store(true, Ordering::Release);
                    let _ = pruner_handle.join();
                    return Err(e).context("failed to spawn SnapshotWriter thread");
                }
            }
        };

        match init_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                shutdown.store(true, Ordering::Release);
                drop(tx);
                let _ = handle.join();
                let _ = pruner_handle.join();
                return Err(e);
            }
            Err(e) => {
                shutdown.store(true, Ordering::Release);
                drop(tx);
                let _ = handle.join();
                let _ = pruner_handle.join();
                return Err(anyhow::anyhow!(
                    "SnapshotWriter failed before completing initialization: {e}"
                ));
            }
        }

        Ok(Self {
            tx: Mutex::new(Some(tx)),
            failures,
            dir_syncs,
            reused_pairs,
            shutdown,
            writer_done,
            pruner_done,
            handle: Mutex::new(Some(handle)),
            pruner_handle: Mutex::new(Some(pruner_handle)),
        })
    }

    pub fn queue_depth(&self) -> usize {
        self.tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, Sender::len)
    }

    pub fn failure_count(&self) -> usize {
        self.failures.load(Ordering::Relaxed)
    }

    pub fn dir_sync_count(&self) -> usize {
        self.dir_syncs.load(Ordering::Relaxed)
    }

    pub fn reused_pairs_count(&self) -> usize {
        self.reused_pairs.load(Ordering::Relaxed)
    }

    /// Stop accepting new snapshot jobs, flush already queued items, and join both
    /// background threads within `timeout`.
    pub fn shutdown_and_join(&self, timeout: Duration) -> anyhow::Result<()> {
        let deadline = Instant::now() + timeout;
        self.shutdown.store(true, Ordering::Release);
        {
            self.tx.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
        Self::wait_and_join(&self.writer_done, &self.handle, deadline, "SnapshotWriter")?;
        Self::wait_and_join(
            &self.pruner_done,
            &self.pruner_handle,
            deadline,
            "SnapshotPruner",
        )?;
        Ok(())
    }

    fn wait_and_join(
        done_flag: &(Mutex<bool>, std::sync::Condvar),
        handle_slot: &Mutex<Option<JoinHandle<()>>>,
        deadline: Instant,
        name: &str,
    ) -> anyhow::Result<()> {
        let mut guard = done_flag.0.lock().unwrap_or_else(|e| e.into_inner());
        while !*guard {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                anyhow::bail!("{name} shutdown exceeded deadline");
            };
            if rem.is_zero() {
                anyhow::bail!("{name} shutdown exceeded deadline");
            }
            let (next_g, wait_res) = done_flag
                .1
                .wait_timeout(guard, rem)
                .unwrap_or_else(|e| e.into_inner());
            guard = next_g;
            if wait_res.timed_out() && !*guard {
                anyhow::bail!("{name} shutdown exceeded deadline");
            }
        }
        drop(guard);
        if let Some(h) = handle_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = h.join();
        }
        Ok(())
    }

    /// Called on the persistence worker, never on the inference thread.
    pub fn write(
        &self,
        snap_path: PathBuf,
        thumb_path: PathBuf,
        frame: impl Into<Arc<BgrImage>>,
    ) -> anyhow::Result<()> {
        self.write_batch(vec![SnapshotBatchItem {
            snap_path,
            thumb_path,
            payload: SnapshotPayload::RawBgr(frame.into()),
        }])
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
        self.write_batch(vec![SnapshotBatchItem {
            snap_path,
            thumb_path,
            payload: SnapshotPayload::Precompressed {
                snap_jpeg,
                thumb_jpeg,
            },
        }])
    }

    /// Publish a batch of full and thumbnail snapshots via atomic `.jpg.partial` renames,
    /// followed by a single `sync_all` per parent directory.
    /// Called on the persistence worker, never on the inference thread.
    pub fn write_batch(&self, items: Vec<SnapshotBatchItem>) -> anyhow::Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let tx = {
            self.tx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .cloned()
        }
        .ok_or_else(|| anyhow::anyhow!("snapshot writer stopped"))?;
        let (reply, done) = bounded(1);
        tx.try_send(SnapshotBatchJob { items, reply })
            .map_err(|_| anyhow::anyhow!("snapshot writer unavailable or busy"))?;
        done.recv()?
    }
}

impl Drop for AsyncSnapshotWriter {
    fn drop(&mut self) {
        let _ = self.shutdown_and_join(Duration::from_secs(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "aavin_snapshots_unit_{tag}_{}_{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    #[test]
    fn snapshot_index_deduplicates_overwrites_and_tracks_bytes() {
        let mut idx = SnapshotIndex::default();
        let t1 = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let t2 = SystemTime::UNIX_EPOCH + Duration::from_secs(200);
        let p = PathBuf::from("/tmp/crate_1.jpg");

        idx.insert(p.clone(), t1, 1_000);
        assert_eq!(idx.total_bytes, 1_000);
        assert_eq!(idx.by_time.len(), 1);
        assert_eq!(idx.by_path.len(), 1);

        idx.insert(p, t2, 2_500);
        assert_eq!(idx.total_bytes, 2_500);
        assert_eq!(idx.by_time.len(), 1);
        assert_eq!(idx.by_path.len(), 1);
        assert_eq!(idx.by_time.first().unwrap().0, t2);
    }

    fn jpg_total_bytes(dir: &Path) -> u64 {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("jpg"))
            .filter_map(|e| e.metadata().ok().map(|m| m.len()))
            .sum()
    }

    fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if cond() {
                return true;
            }
            thread::sleep(Duration::from_millis(15));
        }
        cond()
    }

    #[test]
    fn periodic_reconciliation_prunes_externally_added_and_aged_files() {
        let dir = test_dir("reconcile");
        let max_bytes = 20 * 1024;
        let target_85 = (max_bytes as f64 * PRUNE_TARGET_RATIO) as u64;

        let writer = AsyncSnapshotWriter::start_with_config(
            &dir,
            Duration::from_secs(60),
            max_bytes,
            Duration::from_millis(150),
        )
        .expect("start snapshot writer");

        // Stage 6 files of 5 KiB each (30 KiB > 20 KiB cap) outside the `.jpg` filter,
        // then rename them together so a periodic tick cannot prune half the batch early.
        let base_time = SystemTime::now() - Duration::from_secs(30);
        for i in 0..6u64 {
            let tmp = dir.join(format!("external_{i:02}.tmp"));
            fs::write(&tmp, vec![0x77u8; 5 * 1024]).expect("write external file");
            let f = fs::OpenOptions::new().write(true).open(&tmp).expect("open");
            f.set_modified(base_time + Duration::from_secs(i))
                .expect("set mtime");
        }
        for i in 0..6u64 {
            fs::rename(
                dir.join(format!("external_{i:02}.tmp")),
                dir.join(format!("external_{i:02}.jpg")),
            )
            .expect("publish external jpg");
        }

        let converged = wait_until(Duration::from_secs(10), || {
            jpg_total_bytes(&dir) <= target_85
        });

        assert!(
            converged,
            "periodic reconciliation did not prune externally added files down to <= 85% cap (remaining={}B)",
            jpg_total_bytes(&dir)
        );
        assert!(!dir.join("external_00.jpg").exists());
        assert!(dir.join("external_05.jpg").exists());

        drop(writer);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dirty_flag_triggers_reconciliation_after_dropped_notifications() {
        let dir = test_dir("dirty");
        let dirty = Arc::new(AtomicBool::new(true));
        let shutdown = Arc::new(AtomicBool::new(false));
        let (tx, rx) = bounded::<PruneEvent>(1);

        let pruner_dir = dir.clone();
        let pruner_dirty = Arc::clone(&dirty);
        let pruner_shutdown = Arc::clone(&shutdown);
        let handle = thread::spawn(move || {
            run_pruner_loop(
                pruner_dir,
                rx,
                pruner_dirty,
                pruner_shutdown,
                Duration::from_secs(3600),
                10 * 1024,
                Duration::from_secs(300),
            );
        });

        // Wait until the pruner has finished its initial startup scan and entered the event loop.
        tx.send(PruneEvent {
            files: [
                WrittenFile {
                    path: dir.join("warmup_snap.tmp"),
                    mtime: SystemTime::now(),
                    size: 0,
                },
                WrittenFile {
                    path: dir.join("warmup_thumb.tmp"),
                    mtime: SystemTime::now(),
                    size: 0,
                },
            ],
        })
        .unwrap();
        assert!(
            wait_until(Duration::from_secs(10), || !dirty.load(Ordering::Acquire)),
            "pruner did not complete startup warmup"
        );

        // Write external files exceeding 10 KiB cap, then send a single notification while dirty=true.
        let base_time = SystemTime::now() - Duration::from_secs(60);
        for i in 0..4u64 {
            let p = dir.join(format!("missed_{i}.jpg"));
            fs::write(&p, vec![0x99u8; 4 * 1024]).expect("write missed file");
            let f = fs::OpenOptions::new().write(true).open(&p).expect("open");
            f.set_modified(base_time + Duration::from_secs(i))
                .expect("set mtime");
        }
        let trigger_snap = dir.join("crate_trigger.jpg");
        let trigger_thumb = dir.join("thumb_trigger.jpg");
        fs::write(&trigger_snap, vec![0x11u8; 512]).unwrap();
        fs::write(&trigger_thumb, vec![0x22u8; 128]).unwrap();
        dirty.store(true, Ordering::Release);
        tx.send(PruneEvent {
            files: [
                WrittenFile {
                    path: trigger_snap,
                    mtime: SystemTime::now(),
                    size: 512,
                },
                WrittenFile {
                    path: trigger_thumb,
                    mtime: SystemTime::now(),
                    size: 128,
                },
            ],
        })
        .unwrap();

        let target_85 = ((10 * 1024) as f64 * PRUNE_TARGET_RATIO) as u64;
        let reconciled = wait_until(Duration::from_secs(10), || {
            jpg_total_bytes(&dir) <= target_85 && !dirty.load(Ordering::Acquire)
        });

        shutdown.store(true, Ordering::Release);
        drop(tx);
        handle.join().unwrap();

        assert!(
            reconciled,
            "dirty flag did not trigger reconciliation and pruning (remaining={}B, dirty={})",
            jpg_total_bytes(&dir),
            dirty.load(Ordering::Acquire)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_batch_publishes_all_files_with_single_directory_sync() {
        let dir = test_dir("batch_sync");
        let writer = AsyncSnapshotWriter::start(&dir, 7, 5 * 1024 * 1024 * 1024)
            .expect("start snapshot writer");
        assert_eq!(writer.dir_sync_count(), 0);

        let items: Vec<SnapshotBatchItem> = (0..16)
            .map(|i| SnapshotBatchItem {
                snap_path: dir.join(format!("crate_CR-BATCH-{i:04}.jpg")),
                thumb_path: dir.join(format!("thumb_CR-BATCH-{i:04}.jpg")),
                payload: SnapshotPayload::Precompressed {
                    snap_jpeg: vec![0xFF, 0xD8, 0xFF, 0xE0, i as u8, 0xFF, 0xD9],
                    thumb_jpeg: vec![0xFF, 0xD8, 0xFF, 0xE0, (i + 16) as u8, 0xFF, 0xD9],
                },
            })
            .collect();

        writer.write_batch(items).unwrap();
        assert_eq!(
            writer.dir_sync_count(),
            1,
            "16-item batch in one directory must execute exactly 1 directory sync_all"
        );
        assert_eq!(writer.failure_count(), 0);

        for i in 0..16 {
            assert!(dir.join(format!("crate_CR-BATCH-{i:04}.jpg")).is_file());
            assert!(dir.join(format!("thumb_CR-BATCH-{i:04}.jpg")).is_file());
            assert!(
                !dir.join(format!("crate_CR-BATCH-{i:04}.jpg.partial"))
                    .exists()
            );
            assert!(
                !dir.join(format!("thumb_CR-BATCH-{i:04}.jpg.partial"))
                    .exists()
            );
        }

        drop(writer);
        let _ = fs::remove_dir_all(&dir);
    }
}
