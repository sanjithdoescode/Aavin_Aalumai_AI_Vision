use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, bounded};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;

use crate::diagnostics::{check_gstreamer_capabilities, record_gst_diagnostic};
use crate::source::{CapturedVideoFrame, FramePayload};

pub const MAX_WORK_WIDTH: usize = 1280;
pub const MAX_WORK_HEIGHT: usize = 720;

/// Compute working resolution bounded by `1280x720`, preserving aspect ratio
/// while leaving smaller frames at their native dimensions.
pub fn compute_work_dimensions(src_w: usize, src_h: usize) -> Option<(usize, usize)> {
    if src_w < 2 || src_h < 2 {
        return None;
    }
    if src_w <= MAX_WORK_WIDTH && src_h <= MAX_WORK_HEIGHT {
        return Some((src_w, src_h));
    }
    let scale = (MAX_WORK_WIDTH as f64 / src_w as f64).min(MAX_WORK_HEIGHT as f64 / src_h as f64);
    let nw = ((src_w as f64 * scale).round() as usize).clamp(2, MAX_WORK_WIDTH);
    let nh = ((src_h as f64 * scale).round() as usize).clamp(2, MAX_WORK_HEIGHT);
    Some((nw, nh))
}

#[derive(Debug, Clone)]
pub struct VideoFileConfig {
    pub paced: bool,
    pub max_loops: Option<u64>,
    pub prefer_nvdec: bool,
}

impl Default for VideoFileConfig {
    fn default() -> Self {
        Self {
            paced: true,
            max_loops: None,
            prefer_nvdec: true,
        }
    }
}

pub struct VideoFileReader {
    running: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    rx: Receiver<CapturedVideoFrame>,
    decode_mode: Arc<Mutex<String>>,
    loop_epoch: Arc<AtomicU64>,
    frame_id: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

fn probe_codec_and_fps(path: &Path) -> (String, f64) {
    probe_codec_and_fps_with_bin_timeout(
        path,
        std::ffi::OsStr::new("ffprobe"),
        Duration::from_secs(3),
    )
}

#[doc(hidden)]
pub fn probe_codec_and_fps_with_bin_timeout(
    path: &Path,
    bin: &std::ffi::OsStr,
    timeout: Duration,
) -> (String, f64) {
    let mut cmd = Command::new(bin);
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=codec_name,r_frame_rate",
        "-of",
        "csv=p=0",
    ])
    .arg(path)
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return (String::new(), 25.0);
    };
    let stdout_pipe = child.stdout.take();
    let reader = std::thread::spawn(move || {
        use std::io::Read as _;
        let mut buf = Vec::with_capacity(256);
        if let Some(out) = stdout_pipe {
            let _ = out.take(64 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    let exited_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    record_gst_diagnostic("ffprobe timed out and was terminated cleanly");
                    return (String::new(), 25.0);
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return (String::new(), 25.0);
            }
        }
    };
    let raw = reader.join().unwrap_or_default();
    if !exited_ok {
        return (String::new(), 25.0);
    }
    let s = String::from_utf8_lossy(&raw);
    let mut parts = s.trim().split(',');
    let codec = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let fps_str = parts.next().unwrap_or("25/1").trim();
    let fps = if let Some((num, den)) = fps_str.split_once('/') {
        let n: f64 = num.parse().unwrap_or(25.0);
        let d: f64 = den.parse().unwrap_or(1.0);
        if d > 0.0 { n / d } else { 25.0 }
    } else {
        fps_str.parse().unwrap_or(25.0)
    };
    let clamped = if fps > 1.0 {
        fps.clamp(10.0, 60.0)
    } else {
        25.0
    };
    (codec, clamped)
}

fn downscale_bgr(src: &BgrImage, dst_w: usize, dst_h: usize) -> BgrImage {
    let scale_x = src.width as f64 / dst_w as f64;
    let scale_y = src.height as f64 / dst_h as f64;
    let mut data = vec![0u8; dst_w * dst_h * 3];
    for dy in 0..dst_h {
        let sy0 = dy as f64 * scale_y;
        let sy1 = (dy + 1) as f64 * scale_y;
        let iy0 = sy0.floor() as usize;
        let iy1 = (sy1.ceil() as usize).min(src.height);
        for dx in 0..dst_w {
            let sx0 = dx as f64 * scale_x;
            let sx1 = (dx + 1) as f64 * scale_x;
            let ix0 = sx0.floor() as usize;
            let ix1 = (sx1.ceil() as usize).min(src.width);
            let mut b = 0.0f64;
            let mut g = 0.0f64;
            let mut r = 0.0f64;
            let mut ws = 0.0f64;
            for sy in iy0..iy1 {
                let wy = (sy1.min((sy + 1) as f64) - sy0.max(sy as f64)).max(0.0);
                for sx in ix0..ix1 {
                    let wx = (sx1.min((sx + 1) as f64) - sx0.max(sx as f64)).max(0.0);
                    let w = wx * wy;
                    let px = src.pixel(sx, sy);
                    b += px[0] as f64 * w;
                    g += px[1] as f64 * w;
                    r += px[2] as f64 * w;
                    ws += w;
                }
            }
            let inv = if ws > 0.0 { 1.0 / ws } else { 0.0 };
            let i = (dy * dst_w + dx) * 3;
            data[i] = (b * inv).round().clamp(0.0, 255.0) as u8;
            data[i + 1] = (g * inv).round().clamp(0.0, 255.0) as u8;
            data[i + 2] = (r * inv).round().clamp(0.0, 255.0) as u8;
        }
    }
    BgrImage {
        width: dst_w,
        height: dst_h,
        data,
    }
}

fn build_file_pipeline_desc(path: &Path, codec: &str, use_nvdec: bool) -> (String, bool) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let caps = check_gstreamer_capabilities();

    if use_nvdec {
        let demux = match ext.as_str() {
            "mkv" | "webm" => Some("matroskademux"),
            "mp4" | "mov" | "m4v" => Some("qtdemux"),
            "ts" | "mts" => Some("tsdemux"),
            _ => None,
        };
        if let Some(dmx) = demux {
            if codec == "hevc" && caps.get("nvh265dec").copied().unwrap_or(false) {
                return (
                    format!(
                        "filesrc name=input ! {dmx} ! h265parse ! nvh265dec ! \
                         video/x-raw(memory:CUDAMemory),format=NV12 ! appsink name=sink sync=false max-buffers=4 drop=false"
                    ),
                    true,
                );
            }
            if codec == "h264" && caps.get("nvh264dec").copied().unwrap_or(false) {
                return (
                    format!(
                        "filesrc name=input ! {dmx} ! h264parse ! nvh264dec ! \
                         video/x-raw(memory:CUDAMemory),format=NV12 ! appsink name=sink sync=false max-buffers=4 drop=false"
                    ),
                    true,
                );
            }
        }
    }

    (
        String::from(
            "filesrc name=input ! decodebin ! videoconvert ! \
             video/x-raw,format=BGR ! appsink name=sink sync=false max-buffers=4 drop=false",
        ),
        false,
    )
}

const DEFAULT_FILE_NO_PROGRESS_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_EMPTY_FILE_PASSES: u32 = 3;

impl VideoFileReader {
    pub fn start(path: PathBuf, cfg: VideoFileConfig) -> Result<Self> {
        Self::start_with_spawn_control(path, cfg, DEFAULT_FILE_NO_PROGRESS_TIMEOUT, false)
    }

    #[doc(hidden)]
    pub fn start_with_spawn_failure_for_test(path: PathBuf, cfg: VideoFileConfig) -> Result<Self> {
        Self::start_with_spawn_control(path, cfg, DEFAULT_FILE_NO_PROGRESS_TIMEOUT, true)
    }

    #[doc(hidden)]
    pub fn start_with_no_progress_timeout(
        path: PathBuf,
        cfg: VideoFileConfig,
        no_progress_timeout: Duration,
    ) -> Result<Self> {
        Self::start_with_spawn_control(path, cfg, no_progress_timeout, false)
    }

    fn start_with_spawn_control(
        path: PathBuf,
        cfg: VideoFileConfig,
        no_progress_timeout: Duration,
        fail_spawn: bool,
    ) -> Result<Self> {
        gst::init().context("gst::init failed")?;
        let running = Arc::new(AtomicBool::new(true));
        let finished = Arc::new(AtomicBool::new(false));
        let (tx, rx) = bounded::<CapturedVideoFrame>(4);
        let decode_mode = Arc::new(Mutex::new("PROBING".to_string()));
        let loop_epoch = Arc::new(AtomicU64::new(0));
        let frame_id = Arc::new(AtomicU64::new(0));

        let r_run = Arc::clone(&running);
        let r_fin = Arc::clone(&finished);
        let r_mode = Arc::clone(&decode_mode);
        let r_epoch = Arc::clone(&loop_epoch);
        let r_fid = Arc::clone(&frame_id);

        if fail_spawn {
            anyhow::bail!("injected VideoFileReader spawn failure");
        }

        let worker = thread::Builder::new()
            .name("VideoFileReader".to_string())
            .spawn(move || {
                struct MarkFinishedOnDrop(Arc<AtomicBool>);
                impl Drop for MarkFinishedOnDrop {
                    fn drop(&mut self) {
                        self.0.store(true, Ordering::Release);
                    }
                }
                let _fin_guard = MarkFinishedOnDrop(r_fin);
                let (codec, fps) = probe_codec_and_fps(&path);
                let frame_interval = Duration::from_secs_f64(1.0 / fps);
                let mut nvdec_allowed = cfg.prefer_nvdec;
                let mut loops_done = 0u64;
                let mut consecutive_empty = 0u32;
                let mut total_produced = 0u64;

                while r_run.load(Ordering::Acquire) {
                    if let Some(max_l) = cfg.max_loops
                        && loops_done >= max_l
                    {
                        break;
                    }
                    let (desc, is_nvdec) = build_file_pipeline_desc(&path, &codec, nvdec_allowed);
                    *r_mode.lock().unwrap_or_else(|e| e.into_inner()) = if is_nvdec {
                        "NVDEC".to_string()
                    } else {
                        "VIDEO".to_string()
                    };

                    let (produced, pass_had_frames) = run_one_file_pass(
                        &path,
                        &desc,
                        is_nvdec,
                        cfg.paced,
                        frame_interval,
                        no_progress_timeout,
                        &r_run,
                        &tx,
                        &r_fid,
                        &r_epoch,
                        cfg.max_loops,
                    )
                    .unwrap_or_else(|e| {
                        record_gst_diagnostic(format!("VideoFileReader error: {e:#}"));
                        (0, false)
                    });

                    total_produced += produced;
                    if !pass_had_frames {
                        if nvdec_allowed {
                            nvdec_allowed = false;
                            record_gst_diagnostic("NVDEC file pass produced 0 frames; falling back to software decodebin");
                            continue;
                        }
                        consecutive_empty = consecutive_empty.saturating_add(1);
                        record_gst_diagnostic(format!(
                            "VideoFileReader pass produced 0 frames ({consecutive_empty}/{MAX_EMPTY_FILE_PASSES})"
                        ));
                        if let Some(max_l) = cfg.max_loops {
                            loops_done = r_epoch.fetch_add(1, Ordering::AcqRel) + 1;
                            if loops_done >= max_l || consecutive_empty >= MAX_EMPTY_FILE_PASSES {
                                break;
                            }
                        } else if total_produced == 0 && consecutive_empty >= MAX_EMPTY_FILE_PASSES {
                            r_epoch.fetch_max(1, Ordering::AcqRel);
                            break;
                        }
                        sleep_interruptible(&r_run, Duration::from_millis(100));
                        continue;
                    }
                    consecutive_empty = 0;
                    loops_done = r_epoch.fetch_add(1, Ordering::AcqRel) + 1;
                }
            })
            .context("failed to spawn VideoFileReader thread")?;

        Ok(Self {
            running,
            finished,
            rx,
            decode_mode,
            loop_epoch,
            frame_id,
            worker: Some(worker),
        })
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    pub fn next_frame(&self, timeout: Duration) -> Option<CapturedVideoFrame> {
        self.rx.recv_timeout(timeout).ok()
    }

    pub fn decode_mode(&self) -> String {
        self.decode_mode
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn loop_epoch(&self) -> u64 {
        self.loop_epoch.load(Ordering::Acquire)
    }

    pub fn frame_id(&self) -> u64 {
        self.frame_id.load(Ordering::Acquire)
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Release);
        while self.rx.try_recv().is_ok() {}
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        while self.rx.try_recv().is_ok() {}
    }
}

fn sleep_interruptible(running: &AtomicBool, dur: Duration) {
    let deadline = Instant::now() + dur;
    while running.load(Ordering::Acquire) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(25)));
    }
}

impl Drop for VideoFileReader {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_one_file_pass(
    path: &Path,
    desc: &str,
    is_nvdec: bool,
    paced: bool,
    frame_interval: Duration,
    no_progress_timeout: Duration,
    running: &AtomicBool,
    tx: &Sender<CapturedVideoFrame>,
    frame_id: &AtomicU64,
    loop_epoch: &AtomicU64,
    max_loops: Option<u64>,
) -> Result<(u64, bool)> {
    gst::init().context("gst::init failed")?;
    let pipeline = gst::parse::launch(desc)
        .with_context(|| format!("parse file pipeline: {desc}"))?
        .downcast::<gst::Pipeline>()
        .map_err(|_| anyhow::anyhow!("not a pipeline"))?;
    pipeline
        .by_name("input")
        .context("missing file source")?
        .set_property("location", path.to_str().context("invalid filename")?);
    let appsink = pipeline
        .by_name("sink")
        .context("missing appsink")?
        .downcast::<gst_app::AppSink>()
        .map_err(|_| anyhow::anyhow!("not an appsink"))?;
    let bus = pipeline.bus().context("missing bus")?;

    struct PipelineResetGuard(gst::Pipeline);
    impl Drop for PipelineResetGuard {
        fn drop(&mut self) {
            let _ = self.0.set_state(gst::State::Null);
        }
    }
    let _reset_guard = PipelineResetGuard(pipeline.clone());

    pipeline.set_state(gst::State::Playing)?;
    let mut produced = 0u64;
    let mut total_in_pass = 0u64;
    let mut had_any_frame = false;
    let mut next_emit = Instant::now();
    let mut last_progress = Instant::now();

    while running.load(Ordering::Acquire) {
        while let Some(msg) = bus.pop_filtered(&[gst::MessageType::Error]) {
            if let gst::MessageView::Error(err) = msg.view() {
                record_gst_diagnostic(format!("[file-gst-error] {}", err.error()));
                let _ = pipeline.set_state(gst::State::Null);
                return Ok((total_in_pass, had_any_frame));
            }
        }

        let Some(sample) = appsink.try_pull_sample(gst::ClockTime::from_mseconds(200)) else {
            if appsink.is_eos() {
                // Drain the sink before seeking. Reuse the decoder and its surface pool.
                let next = loop_epoch.load(Ordering::Acquire) + 1;
                if produced == 0
                    || max_loops.is_some_and(|limit| next >= limit)
                    || pipeline
                        .seek_simple(
                            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                            gst::ClockTime::ZERO,
                        )
                        .is_err()
                {
                    break;
                }
                loop_epoch.store(next, Ordering::Release);
                next_emit = Instant::now();
                last_progress = Instant::now();
                produced = 0;
            } else if last_progress.elapsed() >= no_progress_timeout {
                record_gst_diagnostic(
                    "VideoFileReader stalled with no frame progress; resetting pipeline",
                );
                let _ = pipeline.set_state(gst::State::Null);
                return Ok((total_in_pass, had_any_frame));
            }
            continue;
        };
        let Some(caps) = sample.caps() else {
            continue;
        };
        let Ok(info) = gst_video::VideoInfo::from_caps(caps) else {
            continue;
        };

        let payload = if is_nvdec {
            FramePayload::CudaNv12 { sample, info }
        } else {
            let Some(buf) = sample.buffer() else {
                continue;
            };
            let Ok(map) = buf.map_readable() else {
                continue;
            };
            let w = info.width() as usize;
            let h = info.height() as usize;
            let Some((work_w, work_h)) = compute_work_dimensions(w, h) else {
                continue;
            };
            let Some(full) = crate::source::unpack_bgr(map.as_slice(), w, h, info.stride()[0])
            else {
                record_gst_diagnostic("Invalid or truncated BGR frame");
                continue;
            };
            drop(map);
            if (work_w, work_h) != (w, h) {
                let norm = downscale_bgr(&full, work_w, work_h);
                FramePayload::HostBgr {
                    frame: norm,
                    hq_frame: Some(full),
                }
            } else {
                FramePayload::HostBgr {
                    frame: full,
                    hq_frame: None,
                }
            }
        };

        if paced {
            while running.load(Ordering::Acquire) && Instant::now() < next_emit {
                thread::sleep(
                    next_emit
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(50)),
                );
            }
            next_emit = Instant::now().max(next_emit + frame_interval);
        }

        let fid = frame_id.fetch_add(1, Ordering::AcqRel) + 1;
        let epoch = loop_epoch.load(Ordering::Acquire);
        let mut msg = CapturedVideoFrame {
            payload,
            captured_at: Instant::now(),
            frame_id: fid,
            loop_epoch: epoch,
            reconnect_epoch: 0,
        };
        while running.load(Ordering::Acquire) {
            match tx.send_timeout(msg, Duration::from_millis(100)) {
                Ok(()) => break,
                Err(crossbeam_channel::SendTimeoutError::Timeout(returned)) => msg = returned,
                Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => {
                    let _ = pipeline.set_state(gst::State::Null);
                    return Ok((total_in_pass, had_any_frame));
                }
            }
        }
        last_progress = Instant::now();
        produced += 1;
        total_in_pass += 1;
        had_any_frame = true;
    }

    let _ = pipeline.set_state(gst::State::Null);
    Ok((total_in_pass, had_any_frame))
}
