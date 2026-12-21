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

/// Reject truncated and invalid buffers before they can turn into black rows
/// and advance the tracker with an artificial empty observation.
pub(crate) fn unpack_bgr(src: &[u8], w: usize, h: usize, stride: i32) -> Option<BgrImage> {
    let stride = usize::try_from(stride).ok()?;
    let row = w.checked_mul(3)?;
    let size = row.checked_mul(h)?;
    if w < 2
        || h < 2
        || stride < row
        || size > i32::MAX as usize
        || (h - 1).checked_mul(stride)?.checked_add(row)? > src.len()
    {
        return None;
    }
    let mut data = Vec::with_capacity(size);
    for line in src.chunks(stride).take(h) {
        data.extend_from_slice(&line[..row]);
    }
    Some(BgrImage {
        width: w,
        height: h,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_and_truncated_bgr() {
        let bytes: Vec<u8> = (0..14).collect();
        let image = unpack_bgr(&bytes, 2, 2, 8).unwrap();
        assert_eq!(image.data, [0, 1, 2, 3, 4, 5, 8, 9, 10, 11, 12, 13]);
        assert!(unpack_bgr(&bytes[..13], 2, 2, 8).is_none());
        assert!(unpack_bgr(&bytes, 2, 2, 5).is_none());
        assert!(unpack_bgr(&bytes, 2, 2, -1).is_none());
        assert!(unpack_bgr(&bytes, usize::MAX, 2, 8).is_none());
    }
}
