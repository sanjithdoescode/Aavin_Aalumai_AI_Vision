use std::fmt::Write as _;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use anyhow::Result;
use bytes::{BufMut, Bytes, BytesMut};
use tokio::sync::watch;

use crate::diagnostics::record_gst_diagnostic;

pub const DEFAULT_JPEG_QUALITY: i32 = 82;

#[derive(Debug, Clone)]
pub struct EncodedFrame {
    /// Raw JPEG payload (zero-copy sub-slice of `multipart_chunk`).
    pub bytes: Bytes,
    /// Pre-framed HTTP `multipart/x-mixed-replace` chunk ready to stream directly.
    pub multipart_chunk: Bytes,
    pub seq: u64,
    pub session_id: u64,
    pub width: usize,
    pub height: usize,
    pub captured_at: Instant,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JpegStreamMetrics {
    pub published_frames: u64,
    pub encoded_frames: u64,
    pub dropped_mailbox_frames: u64,
    pub superseded_drops: u64,
    pub encode_errors: u64,
    pub last_jpeg_bytes: usize,
    pub total_jpeg_bytes: u64,
    pub last_encode_us: u64,
    pub last_publish_age_us: u64,
}

#[derive(Default)]
struct HubMetrics {
    seq: u64,
    encode_fps: f64,
    last_encode_at: Option<Instant>,
}

#[derive(Default)]
struct HubAtomics {
    published_frames: AtomicU64,
    superseded_drops: AtomicU64,
    last_jpeg_bytes: AtomicUsize,
    total_jpeg_bytes: AtomicU64,
    last_publish_age_us: AtomicU64,
}

#[derive(Default)]
struct EncoderAtomics {
    encoded_frames: AtomicU64,
    dropped_mailbox_frames: AtomicU64,
    superseded_drops: AtomicU64,
    encode_errors: AtomicU64,
    last_encode_us: AtomicU64,
}

#[derive(Debug, Clone)]
struct WatchState {
    latest: Option<EncodedFrame>,
    active_session: u64,
    closed: bool,
}

impl Default for WatchState {
    fn default() -> Self {
        Self {
            latest: None,
            active_session: 1,
            closed: false,
        }
    }
}

struct ThreadWaker(thread::Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Shared zero-copy MJPEG broadcast hub (`tokio::sync::watch` + pre-framed `bytes::Bytes`)
/// with RAII subscriber gating.
pub struct JpegStreamHub {
    subscribers: AtomicUsize,
    active_session: AtomicU64,
    metrics: Mutex<HubMetrics>,
    atomics: HubAtomics,
    encoder_metrics: Mutex<Option<Arc<EncoderAtomics>>>,
    tx: watch::Sender<WatchState>,
}

/// RAII guard and async receiver that keeps `stream_subscribers` accurate across
/// Axum client disconnects.
pub struct SubscriberGuard {
    hub: Arc<JpegStreamHub>,
    rx: watch::Receiver<WatchState>,
    last_seq: u64,
}

impl SubscriberGuard {
    /// Asynchronously wait for the next unpublished frame without blocking OS threads.
    ///
    /// Slow subscribers automatically skip superseded frames and receive only the latest
    /// published frame for the active source session. Returns `None` immediately when
    /// `JpegStreamHub::close` is called.
    pub async fn recv(&mut self) -> Option<EncodedFrame> {
        loop {
            {
                let state = self.rx.borrow_and_update();
                if state.closed {
                    return None;
                }
                if let Some(ref frame) = state.latest
                    && frame.session_id == state.active_session
                    && frame.seq > self.last_seq
                {
                    self.last_seq = frame.seq;
                    return Some(frame.clone());
                }
            }
            if self.rx.changed().await.is_err() {
                return None;
            }
        }
    }
}

impl Drop for SubscriberGuard {
    fn drop(&mut self) {
        self.hub.subscribers.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Default for JpegStreamHub {
    fn default() -> Self {
        Self::new()
    }
}

impl JpegStreamHub {
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(WatchState::default());
        Self {
            subscribers: AtomicUsize::new(0),
            active_session: AtomicU64::new(1),
            metrics: Mutex::new(HubMetrics::default()),
            atomics: HubAtomics::default(),
            encoder_metrics: Mutex::new(None),
            tx,
        }
    }

    pub fn metrics(&self) -> JpegStreamMetrics {
        let mut m = JpegStreamMetrics {
            published_frames: self.atomics.published_frames.load(Ordering::Relaxed),
            superseded_drops: self.atomics.superseded_drops.load(Ordering::Relaxed),
            last_jpeg_bytes: self.atomics.last_jpeg_bytes.load(Ordering::Relaxed),
            total_jpeg_bytes: self.atomics.total_jpeg_bytes.load(Ordering::Relaxed),
            last_publish_age_us: self.atomics.last_publish_age_us.load(Ordering::Relaxed),
            ..Default::default()
        };
        if let Some(ref em) = *self
            .encoder_metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            m.encoded_frames = em.encoded_frames.load(Ordering::Relaxed);
            m.dropped_mailbox_frames = em.dropped_mailbox_frames.load(Ordering::Relaxed);
            m.superseded_drops = m
                .superseded_drops
                .saturating_add(em.superseded_drops.load(Ordering::Relaxed));
            m.encode_errors = em.encode_errors.load(Ordering::Relaxed);
            m.last_encode_us = em.last_encode_us.load(Ordering::Relaxed);
        }
        m
    }

    #[inline]
    pub fn active_session(&self) -> u64 {
        self.active_session.load(Ordering::Acquire)
    }

    /// Fence subsequent MJPEG publications to `session_id` and discard any cached
    /// frame from a previous session so slow or new viewers never observe stale frames.
    pub fn set_active_session(&self, session_id: u64) {
        self.active_session.store(session_id, Ordering::Release);
        self.tx.send_modify(|s| {
            s.active_session = session_id;
            if s.latest
                .as_ref()
                .is_some_and(|f| f.session_id != session_id)
            {
                s.latest = None;
            }
        });
    }

    pub fn subscribe(self: &Arc<Self>) -> SubscriberGuard {
        self.subscribers.fetch_add(1, Ordering::AcqRel);
        let rx = self.tx.subscribe();
        SubscriberGuard {
            hub: Arc::clone(self),
            rx,
            last_seq: 0,
        }
    }

    #[inline]
    pub fn subscriber_count(&self) -> usize {
        self.subscribers.load(Ordering::Acquire)
    }

    #[inline]
    pub fn should_encode(&self, force_snapshot: bool) -> bool {
        force_snapshot || self.subscriber_count() > 0
    }

    pub fn encode_fps(&self) -> f64 {
        self.metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .encode_fps
    }

    pub fn latest(&self) -> Option<EncodedFrame> {
        let state = self.tx.borrow();
        state
            .latest
            .as_ref()
            .filter(|f| f.session_id == state.active_session)
            .cloned()
    }

    pub fn publish(&self, bytes: Bytes, width: usize, height: usize, captured_at: Instant) {
        let session_id = self.active_session();
        let _ = self.publish_for_session(session_id, bytes, width, height, captured_at);
    }

    /// Publish a pre-encoded JPEG payload slice for `session_id`, packing the HTTP multipart
    /// framing header, payload, and trailing CRLF into one exact-sized `Bytes` allocation.
    pub fn publish_slice_for_session(
        &self,
        session_id: u64,
        jpeg_bytes: &[u8],
        width: usize,
        height: usize,
        captured_at: Instant,
    ) -> bool {
        if self.active_session.load(Ordering::Acquire) != session_id || self.is_closed() {
            self.atomics
                .superseded_drops
                .fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let (raw_jpeg, multipart_chunk) = build_multipart_frame(jpeg_bytes);
        self.publish_parts_for_session(
            session_id,
            raw_jpeg,
            multipart_chunk,
            width,
            height,
            captured_at,
        )
    }

    /// Publish an encoded frame only if `session_id` still matches the hub's active session.
    pub fn publish_for_session(
        &self,
        session_id: u64,
        bytes: Bytes,
        width: usize,
        height: usize,
        captured_at: Instant,
    ) -> bool {
        self.publish_slice_for_session(session_id, &bytes, width, height, captured_at)
    }

    fn publish_parts_for_session(
        &self,
        session_id: u64,
        raw_jpeg: Bytes,
        multipart_chunk: Bytes,
        width: usize,
        height: usize,
        captured_at: Instant,
    ) -> bool {
        if self.active_session.load(Ordering::Acquire) != session_id || self.is_closed() {
            self.atomics
                .superseded_drops
                .fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let jpeg_len = raw_jpeg.len();
        let now = Instant::now();
        let seq = {
            let mut g = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(prev) = g.last_encode_at {
                let dt = now.duration_since(prev).as_secs_f64();
                if dt > 0.0 {
                    let inst_fps = 1.0 / dt;
                    g.encode_fps = if g.encode_fps <= 0.0 {
                        inst_fps
                    } else {
                        g.encode_fps * 0.8 + inst_fps * 0.2
                    };
                }
            }
            g.last_encode_at = Some(now);
            g.seq += 1;
            g.seq
        };
        let frame = EncodedFrame {
            bytes: raw_jpeg,
            multipart_chunk,
            seq,
            session_id,
            width,
            height,
            captured_at,
        };
        let mut accepted = false;
        self.tx.send_if_modified(|s| {
            if s.closed || s.active_session != session_id {
                return false;
            }
            s.latest = Some(frame);
            accepted = true;
            true
        });
        if accepted {
            let age_us = now
                .saturating_duration_since(captured_at)
                .as_micros()
                .min(u128::from(u64::MAX)) as u64;
            self.atomics
                .published_frames
                .fetch_add(1, Ordering::Relaxed);
            self.atomics
                .last_jpeg_bytes
                .store(jpeg_len, Ordering::Relaxed);
            self.atomics
                .total_jpeg_bytes
                .fetch_add(jpeg_len as u64, Ordering::Relaxed);
            self.atomics
                .last_publish_age_us
                .store(age_us, Ordering::Relaxed);
        } else {
            self.atomics
                .superseded_drops
                .fetch_add(1, Ordering::Relaxed);
        }
        accepted
    }

    /// Synchronous helper for non-async callers and tests, backed by `tokio::sync::watch`.
    pub fn wait_next(&self, after_seq: u64, timeout: Duration) -> Option<EncodedFrame> {
        let mut rx = self.tx.subscribe();
        let deadline = Instant::now() + timeout;
        let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
        let mut cx = Context::from_waker(&waker);
        loop {
            {
                let state = rx.borrow_and_update();
                if let Some(ref f) = state.latest
                    && f.session_id == state.active_session
                    && f.seq > after_seq
                {
                    return Some(f.clone());
                }
                if state.closed {
                    return None;
                }
            }
            let mut fut = std::pin::pin!(rx.changed());
            loop {
                match fut.as_mut().poll(&mut cx) {
                    Poll::Ready(Ok(())) => break,
                    Poll::Ready(Err(_)) => return None,
                    Poll::Pending => {
                        let now = Instant::now();
                        if now >= deadline {
                            return None;
                        }
                        thread::park_timeout(deadline - now);
                    }
                }
            }
        }
    }

    pub fn close(&self) {
        self.tx.send_modify(|s| {
            s.closed = true;
        });
    }

    pub fn is_closed(&self) -> bool {
        self.tx.borrow().closed
    }
}

struct PendingFrame {
    frame: Arc<BgrImage>,
    captured_at: Instant,
    session_id: u64,
}

#[derive(Default)]
struct MailboxState {
    pending: Option<PendingFrame>,
    closed: bool,
}

/// Background `libjpeg-turbo` encoder with a drop-oldest single-slot mailbox.
///
/// Always keeps only the newest pending BGR frame so encoding never stalls the
/// GPU inference loop or accumulates stale latency.
pub struct MjpegEncoder {
    running: Arc<AtomicBool>,
    mailbox: Arc<(Mutex<MailboxState>, Condvar)>,
    hub: Arc<JpegStreamHub>,
    encoder_metrics: Arc<EncoderAtomics>,
    worker: Option<JoinHandle<()>>,
}

impl MjpegEncoder {
    pub fn start(quality: i32) -> Result<Self> {
        Self::start_with_spawn_control(quality, false)
    }

    #[doc(hidden)]
    pub fn start_with_spawn_failure_for_test(quality: i32) -> Result<Self> {
        Self::start_with_spawn_control(quality, true)
    }

    fn start_with_spawn_control(quality: i32, fail_spawn: bool) -> Result<Self> {
        let q = quality.clamp(10, 100);
        // Fail fast if libjpeg-turbo cannot initialize in this environment.
        let mut probe = turbojpeg::Compressor::new()
            .map_err(|e| anyhow::anyhow!("turbojpeg Compressor::new failed: {e}"))?;
        probe
            .set_quality(q)
            .map_err(|e| anyhow::anyhow!("turbojpeg set_quality({q}) failed: {e}"))?;
        probe
            .set_subsamp(turbojpeg::Subsamp::Sub2x2)
            .map_err(|e| anyhow::anyhow!("turbojpeg set_subsamp failed: {e}"))?;
        drop(probe);

        let running = Arc::new(AtomicBool::new(true));
        let mailbox = Arc::new((Mutex::new(MailboxState::default()), Condvar::new()));
        let hub = Arc::new(JpegStreamHub::new());
        let encoder_metrics = Arc::new(EncoderAtomics::default());
        *hub.encoder_metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&encoder_metrics));

        let r_run = Arc::clone(&running);
        let r_mb = Arc::clone(&mailbox);
        let r_hub = Arc::clone(&hub);
        let r_metrics = Arc::clone(&encoder_metrics);

        if fail_spawn {
            anyhow::bail!("injected MjpegEncoder spawn failure");
        }

        let (init_tx, init_rx) = std::sync::mpsc::sync_channel::<Result<()>>(1);
        let worker = thread::Builder::new()
            .name("MjpegEncoder".to_string())
            .spawn(move || {
                let mut compressor = match turbojpeg::Compressor::new() {
                    Ok(mut c) => {
                        if let Err(e) = c.set_quality(q) {
                            let _ = init_tx.send(Err(anyhow::anyhow!(
                                "turbojpeg set_quality({q}) failed: {e}"
                            )));
                            return;
                        }
                        if let Err(e) = c.set_subsamp(turbojpeg::Subsamp::Sub2x2) {
                            let _ = init_tx
                                .send(Err(anyhow::anyhow!("turbojpeg set_subsamp failed: {e}")));
                            return;
                        }
                        let _ = init_tx.send(Ok(()));
                        c
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(anyhow::anyhow!(
                            "turbojpeg Compressor::new failed: {e}"
                        )));
                        record_gst_diagnostic(format!("turbojpeg Compressor::new failed: {e}"));
                        return;
                    }
                };

                // Reuse worker compression buffer across frames to eliminate per-frame tj3Alloc/Vec churn.
                let mut scratch: Vec<u8> = Vec::new();
                while r_run.load(Ordering::Acquire) {
                    let pending = {
                        let (lock, cv) = &*r_mb;
                        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while g.pending.is_none() && !g.closed && r_run.load(Ordering::Acquire) {
                            let (ng, _) = cv
                                .wait_timeout(g, Duration::from_millis(200))
                                .unwrap_or_else(|e| e.into_inner());
                            g = ng;
                        }
                        g.pending.take()
                    };
                    let Some(item) = pending else {
                        continue;
                    };
                    if item.session_id != r_hub.active_session() {
                        r_metrics.superseded_drops.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    let img = turbojpeg::Image {
                        pixels: item.frame.data.as_slice(),
                        width: item.frame.width,
                        pitch: item.frame.width * 3,
                        height: item.frame.height,
                        format: turbojpeg::PixelFormat::BGR,
                    };
                    let needed = turbojpeg::compressed_buf_len(
                        item.frame.width,
                        item.frame.height,
                        turbojpeg::Subsamp::Sub2x2,
                    )
                    .unwrap_or_else(|_| item.frame.data.len().saturating_add(4096));
                    if scratch.len() < needed {
                        scratch.resize(needed, 0);
                    }
                    let t_enc = Instant::now();
                    let publish_ok = match compressor.compress_to_slice(img, &mut scratch) {
                        Ok(jpeg_len) => {
                            let encode_us =
                                t_enc.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
                            r_metrics.encoded_frames.fetch_add(1, Ordering::Relaxed);
                            r_metrics.last_encode_us.store(encode_us, Ordering::Relaxed);
                            r_hub.publish_slice_for_session(
                                item.session_id,
                                &scratch[..jpeg_len],
                                item.frame.width,
                                item.frame.height,
                                item.captured_at,
                            )
                        }
                        Err(slice_err) => match compressor.compress_to_owned(img) {
                            Ok(owned) => {
                                let encode_us =
                                    t_enc.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
                                r_metrics.encoded_frames.fetch_add(1, Ordering::Relaxed);
                                r_metrics.last_encode_us.store(encode_us, Ordering::Relaxed);
                                r_hub.publish_slice_for_session(
                                    item.session_id,
                                    &owned,
                                    item.frame.width,
                                    item.frame.height,
                                    item.captured_at,
                                )
                            }
                            Err(e) => {
                                r_metrics.encode_errors.fetch_add(1, Ordering::Relaxed);
                                record_gst_diagnostic(format!(
                                    "turbojpeg encode failed ({slice_err}): {e}"
                                ));
                                continue;
                            }
                        },
                    };
                    if !publish_ok {
                        r_metrics.superseded_drops.fetch_add(1, Ordering::Relaxed);
                    }
                }
            })
            .map_err(|e| anyhow::anyhow!("failed to spawn MjpegEncoder thread: {e}"))?;

        match init_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                running.store(false, Ordering::Release);
                let _ = worker.join();
                return Err(e);
            }
            Err(e) => {
                running.store(false, Ordering::Release);
                let _ = worker.join();
                return Err(anyhow::anyhow!(
                    "MjpegEncoder exited during initialization: {e}"
                ));
            }
        }

        Ok(Self {
            running,
            mailbox,
            hub,
            encoder_metrics,
            worker: Some(worker),
        })
    }

    pub fn metrics(&self) -> JpegStreamMetrics {
        self.hub.metrics()
    }

    pub fn hub(&self) -> Arc<JpegStreamHub> {
        Arc::clone(&self.hub)
    }

    pub fn submit(&self, frame: impl Into<Arc<BgrImage>>, captured_at: Instant) {
        let session_id = self.hub.active_session();
        self.submit_for_session(frame, captured_at, session_id);
    }

    /// Submit a frame tagged with `session_id`; frames from superseded sessions are dropped.
    pub fn submit_for_session(
        &self,
        frame: impl Into<Arc<BgrImage>>,
        captured_at: Instant,
        session_id: u64,
    ) {
        if session_id != self.hub.active_session() || self.hub.is_closed() {
            self.encoder_metrics
                .superseded_drops
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        let (lock, cv) = &*self.mailbox;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if g.closed {
            return;
        }
        if g.pending.is_some() {
            self.encoder_metrics
                .dropped_mailbox_frames
                .fetch_add(1, Ordering::Relaxed);
        }
        g.pending = Some(PendingFrame {
            frame: frame.into(),
            captured_at,
            session_id,
        });
        cv.notify_one();
    }

    /// Clones & enqueues `frame` only when active MJPEG subscribers exist or `force_snapshot` is set.
    pub fn submit_if_needed(
        &self,
        frame: &BgrImage,
        captured_at: Instant,
        force_snapshot: bool,
    ) -> bool {
        let session_id = self.hub.active_session();
        self.submit_if_needed_for_session(frame, captured_at, force_snapshot, session_id)
    }

    pub fn submit_if_needed_for_session(
        &self,
        frame: &BgrImage,
        captured_at: Instant,
        force_snapshot: bool,
        session_id: u64,
    ) -> bool {
        if !self.hub.should_encode(force_snapshot)
            || session_id != self.hub.active_session()
            || self.hub.is_closed()
        {
            return false;
        }
        self.submit_for_session(Arc::new(frame.clone()), captured_at, session_id);
        true
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Release);
        {
            let (lock, cv) = &*self.mailbox;
            let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
            g.closed = true;
            g.pending = None;
            cv.notify_all();
        }
        self.hub.close();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

impl Drop for MjpegEncoder {
    fn drop(&mut self) {
        self.stop();
    }
}

/// One-shot BGR24 -> JPEG compression via `libjpeg-turbo`.
pub fn encode_bgr_jpeg(frame: &BgrImage, quality: i32) -> Result<Bytes> {
    let mut compressor = turbojpeg::Compressor::new()?;
    compressor.set_quality(quality.clamp(10, 100))?;
    compressor.set_subsamp(turbojpeg::Subsamp::Sub2x2)?;
    let img = turbojpeg::Image {
        pixels: frame.data.as_slice(),
        width: frame.width,
        pitch: frame.width * 3,
        height: frame.height,
        format: turbojpeg::PixelFormat::BGR,
    };
    let owned = compressor.compress_to_owned(img)?;
    Ok(Bytes::copy_from_slice(&owned))
}

fn build_multipart_frame(jpeg_bytes: &[u8]) -> (Bytes, Bytes) {
    let jpeg_len = jpeg_bytes.len();
    // "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: " (51) + decimal len (<=20) + "\r\n\r\n" (4) + "\r\n" (2) = <=77 bytes.
    let mut buf = BytesMut::with_capacity(80 + jpeg_len);
    buf.put_slice(b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: ");
    let _ = write!(&mut buf, "{jpeg_len}");
    buf.put_slice(b"\r\n\r\n");
    let jpeg_start = buf.len();
    buf.put_slice(jpeg_bytes);
    let jpeg_end = buf.len();
    buf.put_slice(b"\r\n");

    let multipart_chunk = buf.freeze();
    let raw_jpeg = multipart_chunk.slice(jpeg_start..jpeg_end);
    (raw_jpeg, multipart_chunk)
}
