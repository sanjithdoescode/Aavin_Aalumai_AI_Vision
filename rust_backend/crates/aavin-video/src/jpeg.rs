use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use anyhow::Result;
use bytes::Bytes;

use crate::diagnostics::record_gst_diagnostic;

pub const DEFAULT_JPEG_QUALITY: i32 = 82;

#[derive(Debug, Clone)]
pub struct EncodedFrame {
    pub bytes: Bytes,
    pub seq: u64,
    pub width: usize,
    pub height: usize,
    pub captured_at: Instant,
}

#[derive(Default)]
struct HubState {
    latest: Option<EncodedFrame>,
    seq: u64,
    encode_fps: f64,
    last_encode_at: Option<Instant>,
    closed: bool,
}

/// Shared zero-copy MJPEG broadcast hub (`bytes::Bytes`) with RAII subscriber gating.
pub struct JpegStreamHub {
    subscribers: AtomicUsize,
    state: Mutex<HubState>,
    cv: Condvar,
}

/// RAII guard that keeps `stream_subscribers` accurate across Axum client disconnects.
pub struct SubscriberGuard {
    hub: Arc<JpegStreamHub>,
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
        Self {
            subscribers: AtomicUsize::new(0),
            state: Mutex::new(HubState::default()),
            cv: Condvar::new(),
        }
    }

    pub fn subscribe(self: &Arc<Self>) -> SubscriberGuard {
        self.subscribers.fetch_add(1, Ordering::AcqRel);
        SubscriberGuard {
            hub: Arc::clone(self),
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
        self.state.lock().unwrap_or_else(|e| e.into_inner()).encode_fps
    }

    pub fn latest(&self) -> Option<EncodedFrame> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .latest
            .clone()
    }

    pub fn publish(&self, bytes: Bytes, width: usize, height: usize, captured_at: Instant) {
        let now = Instant::now();
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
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
        g.latest = Some(EncodedFrame {
            bytes,
            seq: g.seq,
            width,
            height,
            captured_at,
        });
        self.cv.notify_all();
    }

    pub fn wait_next(&self, after_seq: u64, timeout: Duration) -> Option<EncodedFrame> {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(ref f) = g.latest
                && f.seq > after_seq
            {
                return Some(f.clone());
            }
            if g.closed {
                return None;
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (ng, _) = self
                .cv
                .wait_timeout(g, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        }
    }

    pub fn close(&self) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.closed = true;
        self.cv.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).closed
    }
}

struct PendingFrame {
    frame: BgrImage,
    captured_at: Instant,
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
    worker: Option<JoinHandle<()>>,
}

impl MjpegEncoder {
    pub fn start(quality: i32) -> Self {
        let q = quality.clamp(10, 100);
        let running = Arc::new(AtomicBool::new(true));
        let mailbox = Arc::new((Mutex::new(MailboxState::default()), Condvar::new()));
        let hub = Arc::new(JpegStreamHub::new());

        let r_run = Arc::clone(&running);
        let r_mb = Arc::clone(&mailbox);
        let r_hub = Arc::clone(&hub);

        let worker = thread::Builder::new()
            .name("MjpegEncoder".to_string())
            .spawn(move || {
                let mut compressor = match turbojpeg::Compressor::new() {
                    Ok(mut c) => {
                        if let Err(e) = c.set_quality(q) {
                            record_gst_diagnostic(format!("turbojpeg set_quality({q}) failed: {e}"));
                        }
                        if let Err(e) = c.set_subsamp(turbojpeg::Subsamp::Sub2x2) {
                            record_gst_diagnostic(format!("turbojpeg set_subsamp failed: {e}"));
                        }
                        c
                    }
                    Err(e) => {
                        record_gst_diagnostic(format!("turbojpeg Compressor::new failed: {e}"));
                        return;
                    }
                };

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
                    let img = turbojpeg::Image {
                        pixels: item.frame.data.as_slice(),
                        width: item.frame.width,
                        pitch: item.frame.width * 3,
                        height: item.frame.height,
                        format: turbojpeg::PixelFormat::BGR,
                    };
                    match compressor.compress_to_vec(img) {
                        Ok(buf) => {
                            r_hub.publish(
                                Bytes::from(buf),
                                item.frame.width,
                                item.frame.height,
                                item.captured_at,
                            );
                        }
                        Err(e) => {
                            record_gst_diagnostic(format!("turbojpeg encode failed: {e}"));
                        }
                    }
                }
            })
            .ok();

        Self {
            running,
            mailbox,
            hub,
            worker,
        }
    }

    pub fn hub(&self) -> Arc<JpegStreamHub> {
        Arc::clone(&self.hub)
    }

    pub fn submit(&self, frame: BgrImage, captured_at: Instant) {
        let (lock, cv) = &*self.mailbox;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.pending = Some(PendingFrame { frame, captured_at });
        cv.notify_one();
    }

    /// Clones & enqueues `frame` only when active MJPEG subscribers exist or `force_snapshot` is set.
    pub fn submit_if_needed(
        &self,
        frame: &BgrImage,
        captured_at: Instant,
        force_snapshot: bool,
    ) -> bool {
        if !self.hub.should_encode(force_snapshot) {
            return false;
        }
        self.submit(frame.clone(), captured_at);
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
    Ok(Bytes::from(compressor.compress_to_vec(img)?))
}
