use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;

use crate::diagnostics::{check_gstreamer_capabilities, mask_rtsp_url, record_gst_diagnostic};
use crate::source::{CapturedVideoFrame, FramePayload, LatestFrameSlot};

#[derive(Debug, Clone)]
pub struct RtspTelemetry {
    pub connected: bool,
    pub decode_mode: String,
    pub frame_id: u64,
    pub frame_age_ms: f64,
    pub reconnect_count: u64,
    pub nvdec_available: bool,
    pub target_url: String,
}

#[derive(Debug, Clone, Copy)]
pub struct RtspConfig {
    pub watchdog_timeout: Duration,
    pub reconnect_delay: Duration,
    pub use_h264: bool,
}

impl Default for RtspConfig {
    fn default() -> Self {
        Self {
            watchdog_timeout: Duration::from_secs(4),
            reconnect_delay: Duration::from_millis(1500),
            use_h264: false,
        }
    }
}

/// Native in-process `gstreamer-rs` RTSP reader using `rtspsrc` (TCP + SHA-256 Digest)
/// + `nvh265dec` / `nvh264dec` zero-copy `GstCudaMemory` output.
///
/// Features a 4 s frame-age watchdog, bounded 100-line diagnostic log ring, and 1.5 s reconnect.
pub struct GstRTSPReader {
    rtsp_url: String,
    running: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    frame_id: Arc<AtomicU64>,
    reconnect_count: Arc<AtomicU64>,
    last_frame_ms_epoch: Arc<Mutex<Option<Instant>>>,
    decode_mode: Arc<Mutex<String>>,
    slot: Arc<LatestFrameSlot>,
    worker: Option<JoinHandle<()>>,
}

/// Select an installed RTSP NVDEC decoder, falling back cleanly when preferred
/// decoder plugin is absent, or returning `None` if neither plugin or `rtspsrc` exists.
pub fn select_rtsp_decoder(
    caps: &std::collections::BTreeMap<String, bool>,
    try_h264: bool,
    alternate_already_failed: bool,
) -> Option<bool> {
    if !caps.get("rtspsrc").copied().unwrap_or(false) {
        return None;
    }
    let has_265 = caps.get("nvh265dec").copied().unwrap_or(false);
    let has_264 = caps.get("nvh264dec").copied().unwrap_or(false);
    let desired_ok = if try_h264 { has_264 } else { has_265 };
    if desired_ok && !alternate_already_failed {
        return Some(try_h264);
    }
    let alt_h264 = !try_h264;
    let alt_ok = if alt_h264 { has_264 } else { has_265 };
    if alt_ok {
        return Some(alt_h264);
    }
    if desired_ok {
        return Some(try_h264);
    }
    None
}

impl GstRTSPReader {
    pub fn start(rtsp_url: String, cfg: RtspConfig) -> Result<Self> {
        Self::start_with_spawn_control(rtsp_url, cfg, false)
    }

    #[doc(hidden)]
    pub fn start_with_spawn_failure_for_test(rtsp_url: String, cfg: RtspConfig) -> Result<Self> {
        Self::start_with_spawn_control(rtsp_url, cfg, true)
    }

    fn start_with_spawn_control(
        rtsp_url: String,
        cfg: RtspConfig,
        fail_spawn: bool,
    ) -> Result<Self> {
        gst::init().context("gst::init failed")?;
        let caps = check_gstreamer_capabilities();
        let running = Arc::new(AtomicBool::new(true));
        let connected = Arc::new(AtomicBool::new(false));
        let frame_id = Arc::new(AtomicU64::new(0));
        let reconnect_count = Arc::new(AtomicU64::new(0));
        let last_frame_ms_epoch = Arc::new(Mutex::new(None));
        let initial_mode = if select_rtsp_decoder(&caps, cfg.use_h264, false).is_some() {
            "PROBING".to_string()
        } else {
            "UNSUPPORTED".to_string()
        };
        let decode_mode = Arc::new(Mutex::new(initial_mode));
        let slot = Arc::new(LatestFrameSlot::new());

        let r_run = Arc::clone(&running);
        let r_conn = Arc::clone(&connected);
        let r_fid = Arc::clone(&frame_id);
        let r_rec = Arc::clone(&reconnect_count);
        let r_last = Arc::clone(&last_frame_ms_epoch);
        let r_mode = Arc::clone(&decode_mode);
        let r_slot = Arc::clone(&slot);
        let url_clone = rtsp_url.clone();

        if fail_spawn {
            anyhow::bail!("injected GstRTSPReader spawn failure");
        }

        let worker = thread::Builder::new()
            .name("GstRTSPReader".to_string())
            .spawn(move || {
                let mut try_h264 = cfg.use_h264;
                let mut logged_unsupported = false;
                while r_run.load(Ordering::Acquire) {
                    let caps = check_gstreamer_capabilities();
                    let Some(selected_h264) = select_rtsp_decoder(&caps, try_h264, false) else {
                        *r_mode.lock().unwrap_or_else(|e| e.into_inner()) = "UNSUPPORTED".to_string();
                        if !logged_unsupported {
                            logged_unsupported = true;
                            record_gst_diagnostic(
                                "Unsupported RTSP decoder configuration: neither nvh265dec nor nvh264dec (or rtspsrc) is installed",
                            );
                        }
                        sleep_interruptible(&r_run, cfg.reconnect_delay.max(Duration::from_secs(2)));
                        continue;
                    };
                    logged_unsupported = false;
                    try_h264 = selected_h264;

                    *r_mode.lock().unwrap_or_else(|e| e.into_inner()) = if try_h264 {
                        "NVDEC-H264".to_string()
                    } else {
                        "NVDEC".to_string()
                    };
                    record_gst_diagnostic(format!(
                        "Starting native GstRTSPReader ({}) -> {}",
                        if try_h264 { "nvh264dec" } else { "nvh265dec" },
                        mask_rtsp_url(&url_clone)
                    ));

                    let produced = run_rtsp_session(
                        &url_clone,
                        try_h264,
                        cfg.watchdog_timeout,
                        &r_run,
                        &r_conn,
                        &r_fid,
                        &r_last,
                        &r_slot,
                    )
                    .unwrap_or_else(|e| {
                        record_gst_diagnostic(format!("RTSP session error: {e:#}"));
                        0
                    });

                    r_conn.store(false, Ordering::Release);
                    *r_last.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    r_slot.notify_reconnect();
                    r_rec.fetch_add(1, Ordering::AcqRel);

                    if produced == 0 && !try_h264 && caps.get("nvh264dec").copied().unwrap_or(false) {
                        // One quick fallback probe for H.264 cameras before returning to H.265.
                        try_h264 = true;
                    } else if produced == 0 && try_h264 && !cfg.use_h264 {
                        try_h264 = false;
                    }

                    if r_run.load(Ordering::Acquire) {
                        sleep_interruptible(&r_run, cfg.reconnect_delay);
                    }
                }
            })
            .context("failed to spawn GstRTSPReader thread")?;

        Ok(Self {
            rtsp_url,
            running,
            connected,
            frame_id,
            reconnect_count,
            last_frame_ms_epoch,
            decode_mode,
            slot,
            worker: Some(worker),
        })
    }

    pub fn wait_for_frame(&self, last_id: u64, timeout: Duration) -> Option<CapturedVideoFrame> {
        self.slot.take_newer_than(last_id, timeout)
    }

    pub fn telemetry(&self) -> RtspTelemetry {
        let age_ms = self
            .last_frame_ms_epoch
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|t| t.elapsed().as_secs_f64() * 1000.0)
            .unwrap_or(999_000.0);
        let conn = self.connected.load(Ordering::Acquire) && age_ms < 2500.0;
        RtspTelemetry {
            connected: conn,
            decode_mode: self
                .decode_mode
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            frame_id: self.frame_id.load(Ordering::Acquire),
            frame_age_ms: age_ms,
            reconnect_count: self.reconnect_count.load(Ordering::Acquire),
            nvdec_available: check_gstreamer_capabilities()
                .get("nvh265dec")
                .copied()
                .unwrap_or(false),
            target_url: mask_rtsp_url(&self.rtsp_url),
        }
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Release);
        self.slot.close();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

impl Drop for GstRTSPReader {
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

#[allow(clippy::too_many_arguments)]
fn run_rtsp_session(
    rtsp_url: &str,
    use_h264: bool,
    watchdog_timeout: Duration,
    running: &AtomicBool,
    connected: &AtomicBool,
    frame_id: &AtomicU64,
    last_frame_at: &Mutex<Option<Instant>>,
    slot: &LatestFrameSlot,
) -> Result<u64> {
    gst::init().context("gst::init failed")?;
    let (depay, parse, dec) = if use_h264 {
        ("rtph264depay", "h264parse", "nvh264dec")
    } else {
        ("rtph265depay", "h265parse", "nvh265dec")
    };
    let pipe_desc = format!(
        "rtspsrc name=camera protocols=tcp latency=50 drop-on-latency=true \
         tcp-timeout=5000000 retry=10 ! {depay} ! {parse} ! {dec} ! \
         video/x-raw(memory:CUDAMemory),format=NV12 ! \
         appsink name=sink sync=false max-buffers=2 drop=true"
    );
    let pipeline = gst::parse::launch(&pipe_desc)
        .context("gst parse RTSP pipeline")?
        .downcast::<gst::Pipeline>()
        .map_err(|_| anyhow::anyhow!("parsed element is not a Pipeline"))?;
    pipeline
        .by_name("camera")
        .context("missing RTSP source")?
        .set_property("location", rtsp_url);
    let appsink = pipeline
        .by_name("sink")
        .context("missing appsink")?
        .downcast::<gst_app::AppSink>()
        .map_err(|_| anyhow::anyhow!("sink is not AppSink"))?;
    let bus = pipeline.bus().context("missing pipeline bus")?;

    pipeline
        .set_state(gst::State::Playing)
        .context("set RTSP pipeline Playing")?;
    connected.store(true, Ordering::Release);

    let session_start = Instant::now();
    let mut last_ok = session_start;
    let mut produced = 0u64;

    while running.load(Ordering::Acquire) {
        // Drain bus errors/warnings into the 100-line diagnostic ring buffer
        while let Some(msg) = bus.pop_filtered(&[
            gst::MessageType::Error,
            gst::MessageType::Warning,
            gst::MessageType::Eos,
        ]) {
            match msg.view() {
                gst::MessageView::Error(err) => {
                    record_gst_diagnostic(format!("[gst-error] {:?}", err.error().domain()));
                    let _ = pipeline.set_state(gst::State::Null);
                    return Ok(produced);
                }
                gst::MessageView::Warning(w) => {
                    record_gst_diagnostic(format!("[gst-warn] {:?}", w.error().domain()));
                }
                gst::MessageView::Eos(_) => {
                    record_gst_diagnostic("RTSP stream EOS received; reconnecting");
                    let _ = pipeline.set_state(gst::State::Null);
                    return Ok(produced);
                }
                _ => {}
            }
        }

        if let Some(sample) = appsink.try_pull_sample(gst::ClockTime::from_mseconds(200))
            && let Some(caps) = sample.caps()
            && let Ok(info) = gst_video::VideoInfo::from_caps(caps)
        {
            let now = Instant::now();
            last_ok = now;
            *last_frame_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
            let fid = frame_id.fetch_add(1, Ordering::AcqRel) + 1;
            slot.publish(CapturedVideoFrame {
                payload: FramePayload::CudaNv12 { sample, info },
                captured_at: now,
                frame_id: fid,
                loop_epoch: 0,
                reconnect_epoch: 0,
            });
            produced += 1;
            continue;
        }

        // Active frame-age watchdog (default 4 s)
        if last_ok.elapsed() > watchdog_timeout {
            record_gst_diagnostic(format!(
                "RTSP frame age stall (>{:.1}s) - watchdog initiating reconnect",
                watchdog_timeout.as_secs_f64()
            ));
            break;
        }
    }

    let _ = pipeline.set_state(gst::State::Null);
    Ok(produced)
}
