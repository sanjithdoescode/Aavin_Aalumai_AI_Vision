use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;

use crate::diagnostics::record_gst_diagnostic;
use crate::source::{CapturedVideoFrame, FramePayload, LatestFrameSlot};

/// Scan `/dev/video*` on Ubuntu Linux and return `(index_str, display_name)`.
pub fn detect_hardware_cameras() -> Vec<(String, String)> {
    let Ok(rd) = fs::read_dir("/dev") else {
        return Vec::new();
    };
    let mut found: Vec<(u32, String)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let suffix = name.strip_prefix("video")?;
            let idx: u32 = suffix.parse().ok()?;
            Some((idx, format!("/dev/{name}")))
        })
        .collect();
    found.sort_by_key(|(idx, _)| *idx);
    found
        .into_iter()
        .map(|(idx, dev)| (idx.to_string(), format!("Hardware Camera {idx} ({dev})")))
        .collect()
}

/// Watchdog tracking valid-frame freshness on webcam streams across truncated or failed reads.
pub struct WebcamWatchdog {
    timeout: Duration,
    last_ok: Instant,
}

impl WebcamWatchdog {
    pub fn new(timeout: Duration, now: Instant) -> Self {
        Self {
            timeout,
            last_ok: now,
        }
    }

    pub fn on_valid_frame(&mut self, now: Instant) {
        self.last_ok = now;
    }

    pub fn on_invalid_or_empty(&mut self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_ok) >= self.timeout
    }
}

/// Linux V4L2 camera reader backed by GStreamer `v4l2src` with automatic 2.5 s standby re-probe.
pub struct WebcamReader {
    running: Arc<AtomicBool>,
    slot: Arc<LatestFrameSlot>,
    frame_id: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

impl WebcamReader {
    pub fn start(device_index: u32, width: u32, height: u32) -> anyhow::Result<Self> {
        Self::start_with_spawn_control(device_index, width, height, false)
    }

    #[doc(hidden)]
    pub fn start_with_spawn_failure_for_test(
        device_index: u32,
        width: u32,
        height: u32,
    ) -> anyhow::Result<Self> {
        Self::start_with_spawn_control(device_index, width, height, true)
    }

    fn start_with_spawn_control(
        device_index: u32,
        width: u32,
        height: u32,
        fail_spawn: bool,
    ) -> anyhow::Result<Self> {
        gst::init().map_err(|e| anyhow::anyhow!("gst::init failed: {e}"))?;
        let running = Arc::new(AtomicBool::new(true));
        let slot = Arc::new(LatestFrameSlot::new());
        let frame_id = Arc::new(AtomicU64::new(0));

        let r_run = Arc::clone(&running);
        let r_slot = Arc::clone(&slot);
        let r_fid = Arc::clone(&frame_id);

        if fail_spawn {
            anyhow::bail!("injected WebcamReader spawn failure");
        }

        let worker = thread::Builder::new()
            .name("WebcamReader".to_string())
            .spawn(move || {
                let dev = format!("/dev/video{device_index}");
                let mut backoff_ms = 500u64;
                while r_run.load(Ordering::Acquire) {
                    if !std::path::Path::new(&dev).exists() {
                        sleep_interruptible(&r_run, Duration::from_millis(backoff_ms));
                        backoff_ms = (backoff_ms * 2).min(2500);
                        continue;
                    }
                    let _ = gst::init();
                    let desc = format!(
                        "v4l2src device={dev} ! videoconvert ! videoscale ! \
                         video/x-raw,format=BGR,width={width},height={height} ! \
                         appsink name=sink sync=false max-buffers=2 drop=true"
                    );
                    let Ok(elem) = gst::parse::launch(&desc) else {
                        record_gst_diagnostic(format!("WebcamReader parse failed for {dev}"));
                        sleep_interruptible(&r_run, Duration::from_millis(backoff_ms));
                        backoff_ms = (backoff_ms * 2).min(2500);
                        continue;
                    };
                    let Ok(pipeline) = elem.downcast::<gst::Pipeline>() else {
                        sleep_interruptible(&r_run, Duration::from_millis(backoff_ms));
                        backoff_ms = (backoff_ms * 2).min(2500);
                        continue;
                    };
                    let Some(appsink) = pipeline
                        .by_name("sink")
                        .and_then(|e| e.downcast::<gst_app::AppSink>().ok())
                    else {
                        sleep_interruptible(&r_run, Duration::from_millis(backoff_ms));
                        backoff_ms = (backoff_ms * 2).min(2500);
                        continue;
                    };
                    if pipeline.set_state(gst::State::Playing).is_err() {
                        let _ = pipeline.set_state(gst::State::Null);
                        sleep_interruptible(&r_run, Duration::from_millis(backoff_ms));
                        backoff_ms = (backoff_ms * 2).min(2500);
                        continue;
                    }

                    let bus = pipeline.bus();
                    let mut wd = WebcamWatchdog::new(Duration::from_millis(2500), Instant::now());
                    while r_run.load(Ordering::Acquire) {
                        if let Some(bus_ref) = bus.as_ref() {
                            let mut bus_fatal = false;
                            while let Some(msg) = bus_ref.pop() {
                                match msg.view() {
                                    gst::MessageView::Error(err) => {
                                        record_gst_diagnostic(format!(
                                            "WebcamReader bus error on {dev}: {}",
                                            err.error()
                                        ));
                                        bus_fatal = true;
                                        break;
                                    }
                                    gst::MessageView::Eos(_) => {
                                        bus_fatal = true;
                                        break;
                                    }
                                    _ => {}
                                }
                            }
                            if bus_fatal {
                                break;
                            }
                        }
                        let mut published = false;
                        if let Some(sample) =
                            appsink.try_pull_sample(gst::ClockTime::from_mseconds(250))
                            && let Some(caps) = sample.caps()
                            && let Ok(info) = gst_video::VideoInfo::from_caps(caps)
                            && let Some(buf) = sample.buffer()
                            && let Ok(map) = buf.map_readable()
                        {
                            let w = info.width() as usize;
                            let h = info.height() as usize;
                            if let Some(full) =
                                crate::source::unpack_bgr(map.as_slice(), w, h, info.stride()[0])
                            {
                                drop(map);
                                let now = Instant::now();
                                wd.on_valid_frame(now);
                                backoff_ms = 500;
                                let fid = r_fid.fetch_add(1, Ordering::AcqRel) + 1;
                                r_slot.publish(CapturedVideoFrame {
                                    payload: FramePayload::HostBgr {
                                        frame: full,
                                        hq_frame: None,
                                    },
                                    captured_at: now,
                                    frame_id: fid,
                                    loop_epoch: 0,
                                    reconnect_epoch: 0,
                                });
                                published = true;
                            } else {
                                record_gst_diagnostic("Invalid or truncated BGR frame");
                            }
                        }
                        if !published && wd.on_invalid_or_empty(Instant::now()) {
                            break;
                        }
                    }
                    let _ = pipeline.set_state(gst::State::Null);
                    r_slot.notify_reconnect();
                    if r_run.load(Ordering::Acquire) {
                        sleep_interruptible(&r_run, Duration::from_millis(backoff_ms));
                        backoff_ms = (backoff_ms * 2).min(2500);
                    }
                }
            })
            .map_err(|e| anyhow::anyhow!("failed to spawn WebcamReader thread: {e}"))?;

        Ok(Self {
            running,
            slot,
            frame_id,
            worker: Some(worker),
        })
    }

    pub fn wait_for_frame(&self, last_id: u64, timeout: Duration) -> Option<CapturedVideoFrame> {
        self.slot.take_newer_than(last_id, timeout)
    }

    pub fn frame_id(&self) -> u64 {
        self.frame_id.load(Ordering::Acquire)
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Release);
        self.slot.close();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

impl Drop for WebcamReader {
    fn drop(&mut self) {
        self.stop();
    }
}

fn sleep_interruptible(running: &AtomicBool, dur: Duration) {
    let deadline = Instant::now() + dur;
    while running.load(Ordering::Acquire) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(50)));
    }
}
