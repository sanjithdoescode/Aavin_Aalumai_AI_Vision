use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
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

/// Linux V4L2 camera reader backed by GStreamer `v4l2src` with automatic 2.5 s standby re-probe.
pub struct WebcamReader {
    running: Arc<AtomicBool>,
    slot: Arc<LatestFrameSlot>,
    frame_id: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

impl WebcamReader {
    pub fn start(device_index: u32, width: u32, height: u32) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let slot = Arc::new(LatestFrameSlot::new());
        let frame_id = Arc::new(AtomicU64::new(0));

        let r_run = Arc::clone(&running);
        let r_slot = Arc::clone(&slot);
        let r_fid = Arc::clone(&frame_id);

        let worker = thread::Builder::new()
            .name("WebcamReader".to_string())
            .spawn(move || {
                let dev = format!("/dev/video{device_index}");
                while r_run.load(Ordering::Acquire) {
                    if !std::path::Path::new(&dev).exists() {
                        sleep_interruptible(&r_run, Duration::from_millis(2500));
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
                        sleep_interruptible(&r_run, Duration::from_millis(2500));
                        continue;
                    };
                    let Ok(pipeline) = elem.downcast::<gst::Pipeline>() else {
                        sleep_interruptible(&r_run, Duration::from_millis(2500));
                        continue;
                    };
                    let Some(appsink) = pipeline
                        .by_name("sink")
                        .and_then(|e| e.downcast::<gst_app::AppSink>().ok())
                    else {
                        sleep_interruptible(&r_run, Duration::from_millis(2500));
                        continue;
                    };
                    if pipeline.set_state(gst::State::Playing).is_err() {
                        let _ = pipeline.set_state(gst::State::Null);
                        sleep_interruptible(&r_run, Duration::from_millis(2500));
                        continue;
                    }

                    let mut last_ok = Instant::now();
                    while r_run.load(Ordering::Acquire) {
                        if let Some(sample) = appsink.try_pull_sample(gst::ClockTime::from_mseconds(250))
                            && let Some(caps) = sample.caps()
                            && let Ok(info) = gst_video::VideoInfo::from_caps(caps)
                            && let Some(buf) = sample.buffer()
                            && let Ok(map) = buf.map_readable()
                        {
                            let w = info.width() as usize;
                            let h = info.height() as usize;
                            let stride = info.stride()[0].max(0) as usize;
                            let src = map.as_slice();
                            let mut tight = vec![0u8; w * h * 3];
                            for r in 0..h {
                                let s0 = r * stride;
                                let d0 = r * w * 3;
                                if s0 + w * 3 <= src.len() {
                                    tight[d0..d0 + w * 3].copy_from_slice(&src[s0..s0 + w * 3]);
                                }
                            }
                            let fid = r_fid.fetch_add(1, Ordering::AcqRel) + 1;
                            last_ok = Instant::now();
                            r_slot.publish(CapturedVideoFrame {
                                payload: FramePayload::HostBgr {
                                    frame: BgrImage { width: w, height: h, data: tight },
                                    hq_frame: None,
                                },
                                captured_at: last_ok,
                                frame_id: fid,
                                loop_epoch: 0,
                                reconnect_epoch: 0,
                            });
                        } else if last_ok.elapsed() > Duration::from_millis(2500) {
                            break;
                        }
                    }
                    let _ = pipeline.set_state(gst::State::Null);
                    r_slot.notify_reconnect();
                    if r_run.load(Ordering::Acquire) {
                        sleep_interruptible(&r_run, Duration::from_millis(2500));
                    }
                }
            })
            .ok();

        Self {
            running,
            slot,
            frame_id,
            worker,
        }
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
