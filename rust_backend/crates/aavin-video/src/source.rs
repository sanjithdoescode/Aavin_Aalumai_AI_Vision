use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use gstreamer as gst;
use gstreamer_video as gst_video;

pub enum FramePayload {
    CudaNv12 {
        sample: gst::Sample,
        info: gst_video::VideoInfo,
    },
    HostBgr {
        frame: BgrImage,
        hq_frame: Option<BgrImage>,
    },
}

pub struct CapturedVideoFrame {
    pub payload: FramePayload,
    pub captured_at: Instant,
    pub frame_id: u64,
    pub loop_epoch: u64,
    pub reconnect_epoch: u64,
}

#[derive(Default)]
struct SlotInner {
    latest: Option<CapturedVideoFrame>,
    closed: bool,
    reconnect_seq: u64,
}

/// Thread-safe latest-frame mailbox (zero frame queue buildup on live streams).
pub struct LatestFrameSlot {
    inner: Mutex<SlotInner>,
    cv: Condvar,
}

impl Default for LatestFrameSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl LatestFrameSlot {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(SlotInner::default()),
            cv: Condvar::new(),
        }
    }

    pub fn publish(&self, mut frame: CapturedVideoFrame) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        frame.reconnect_epoch = g.reconnect_seq;
        g.latest = Some(frame);
        self.cv.notify_all();
    }

    pub fn notify_reconnect(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.latest = None;
        g.reconnect_seq += 1;
        self.cv.notify_all();
    }

    pub fn close(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.closed = true;
        self.cv.notify_all();
    }

    pub fn take_newer_than(&self, last_id: u64, timeout: Duration) -> Option<CapturedVideoFrame> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(ref f) = g.latest
                && f.frame_id > last_id
            {
                return g.latest.take();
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
}
