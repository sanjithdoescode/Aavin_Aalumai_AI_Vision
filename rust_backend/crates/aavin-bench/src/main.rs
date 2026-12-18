use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use aavin_core::{BgrImage, evaluate_crate_fields};
use aavin_infer::{
    EngineConfig, InferenceEngine, Nv12ColorSpec, RefineOptions, refine_small_crates_bgr,
    refine_small_crates_nv12,
};
use aavin_track::{
    ConveyorMotionDetector, CrateAccuracyRegulator, Detections, segment_crates_and_packets,
};
use anyhow::{Context, Result, bail};
use gstreamer as gst;
use gstreamer::glib::translate::ToGlibPtr;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct ReplayOracle {
    demo_720p: ClipOracle,
    cctv_5mp_mkv: ClipOracle,
}

#[derive(Deserialize)]
struct ClipOracle {
    video_rel: String,
    fps: f64,
    frames_count: usize,
    result_checksum: String,
    logged_crates: Vec<LoggedCrateOracle>,
    log_checksum: String,
    frames: Vec<FrameOracle>,
}

#[derive(Deserialize)]
struct FrameOracle {
    frame_idx: usize,
    pass1: DetSet,
    pass2: DetSet,
    outcome: Outcome,
}

#[derive(Deserialize)]
struct DetSet {
    boxes: Vec<[f32; 4]>,
    scores: Vec<f32>,
    classes: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LoggedCrateOracle {
    dominant_id: String,
    verified_packets: i64,
    verdict: String,
    verdict_level: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Outcome {
    crates_in_view: usize,
    dominant_id: String,
    raw_optical_packets: i64,
    verified_packets: i64,
    expected_packets: i64,
    verdict: String,
    active_in_roi: bool,
    active_in_gate: bool,
    active_is_scanning: bool,
}

fn project_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("project root")
        .to_path_buf()
}

fn percentile(vals: &mut [f64], p: f64) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let idx = ((vals.len() - 1) as f64 * p).round() as usize;
    vals[idx.min(vals.len() - 1)]
}

fn read_frames_ffmpeg(video: &Path, width: usize, height: usize, max_frames: usize) -> Result<Vec<BgrImage>> {
    let mut child = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-i",
            &video.to_string_lossy(),
            "-frames:v",
            &max_frames.to_string(),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "bgr24",
            "-",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .context("spawn ffmpeg")?;
    let mut stdout = child.stdout.take().context("ffmpeg stdout")?;
    let frame_bytes = width * height * 3;
    let mut frames = Vec::with_capacity(max_frames);
    loop {
        if frames.len() >= max_frames {
            break;
        }
        let mut buf = vec![0u8; frame_bytes];
        match stdout.read_exact(&mut buf) {
            Ok(()) => frames.push(BgrImage {
                width,
                height,
                data: buf,
            }),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
    }
    let _ = child.wait();
    Ok(frames)
}

fn probe_video_size(video: &Path) -> Result<(usize, usize)> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0:s=x",
            &video.to_string_lossy(),
        ])
        .output()
        .context("run ffprobe")?;
    let s = String::from_utf8_lossy(&out.stdout);
    let mut parts = s.trim().split('x');
    let w: usize = parts.next().context("missing w")?.parse()?;
    let h: usize = parts.next().context("missing h")?.parse()?;
    Ok((w, h))
}

fn downscale_bgr_area(src: &BgrImage, dst_w: usize, dst_h: usize) -> BgrImage {
    if src.width == dst_w && src.height == dst_h {
        return src.clone();
    }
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
            let mut wsum = 0.0f64;
            for sy in iy0..iy1 {
                let wy = (sy1.min((sy + 1) as f64) - sy0.max(sy as f64)).max(0.0);
                for sx in ix0..ix1 {
                    let wx = (sx1.min((sx + 1) as f64) - sx0.max(sx as f64)).max(0.0);
                    let w = wx * wy;
                    let px = src.pixel(sx, sy);
                    b += px[0] as f64 * w;
                    g += px[1] as f64 * w;
                    r += px[2] as f64 * w;
                    wsum += w;
                }
            }
            let inv = if wsum > 0.0 { 1.0 / wsum } else { 0.0 };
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

fn crate_pkt_counts(classes: &[i32]) -> (usize, usize) {
    let crates = classes.iter().filter(|&&c| c == 0 || c == 1).count();
    (crates, classes.len() - crates)
}

fn step_pipeline(
    reg: &mut CrateAccuracyRegulator,
    motion: &mut ConveyorMotionDetector,
    dets: &Detections,
    img_w: usize,
    img_h: usize,
    fps: f64,
    raw_frame: Option<&BgrImage>,
    gray_160: Option<Vec<u8>>,
) -> (Outcome, Vec<LoggedCrateOracle>) {
    let (ref_w, ref_h) = reg.get_reference_crate_size();
    let pred = reg.get_predicted_crate_centers();
    let mut crates = segment_crates_and_packets(
        &dets.boxes,
        &dets.scores,
        &dets.classes,
        img_w,
        img_h,
        56,
        "auto",
        ref_w,
        ref_h,
        raw_frame,
        Some(&pred),
    );
    let (disps, vecs) = reg.update_and_regulate(&mut crates, img_w, img_h, "auto", 0.20, false);

    if let Some(frame) = raw_frame {
        let _ = motion.update(frame, &disps, Some(1.0 / fps), Some(&vecs));
    } else if let Some(g) = gray_160 {
        let _ = motion.update_gray_160x120(g, img_w, img_h, &disps, Some(1.0 / fps), Some(&vecs));
    }

    let crates_in_view = crates.len();
    let axis = reg.motion_axis.clone();
    let gate_x = img_w as f64 * 0.50;
    let gate_y = img_h as f64 * 0.52;
    let gate_rank = |c: &aavin_track::SegmentedCrate| -> (u8, f64) {
        let rank = if c.in_roi && !c.is_passed_locked {
            0
        } else if c.in_roi {
            1
        } else if !c.is_scanning {
            2
        } else {
            3
        };
        let dist = if axis == "horizontal" {
            (c.center.0 - gate_x).abs()
        } else if axis == "vertical" {
            (c.center.1 - gate_y).abs()
        } else {
            (c.center.0 - gate_x).hypot(c.center.1 - gate_y)
        };
        (rank, dist)
    };

    let outcome = if let Some(active) = crates.iter().min_by(|a, b| {
        let ra = gate_rank(a);
        let rb = gate_rank(b);
        ra.0.cmp(&rb.0).then_with(|| ra.1.total_cmp(&rb.1))
    }) {
        let ev = evaluate_crate_fields(
            &active.variant_counts,
            if active.dominant_id.is_empty() { None } else { Some(&active.dominant_id) },
            active.verified_packets,
            active.expected_packets,
            active.is_compensated,
            &active.regulation_note,
            active.is_scanning,
        );
        Outcome {
            crates_in_view,
            dominant_id: ev.dominant_id,
            raw_optical_packets: active.raw_optical_packets,
            verified_packets: ev.verified_packets,
            expected_packets: ev.expected_packets,
            verdict: ev.verdict,
            active_in_roi: active.in_roi,
            active_in_gate: active.in_center_gate,
            active_is_scanning: active.is_scanning,
        }
    } else {
        Outcome {
            crates_in_view: 0,
            dominant_id: "none".to_string(),
            raw_optical_packets: 0,
            verified_packets: 0,
            expected_packets: 24,
            verdict: "WAITING FOR CRATE ON CONVEYOR".to_string(),
            active_in_roi: false,
            active_in_gate: false,
            active_is_scanning: false,
        }
    };

    let mut logged = Vec::new();
    for ex in reg.collect_exited_crates(img_w, img_h, "auto", 6) {
        let ev = evaluate_crate_fields(
            &ex.variant_counts,
            Some(&ex.dominant_id),
            ex.verified_packets,
            ex.expected_packets,
            ex.is_compensated,
            &ex.regulation_note,
            false,
        );
        reg.mark_logged(Some(ex.track_id));
        logged.push(LoggedCrateOracle {
            dominant_id: ev.dominant_id,
            verified_packets: ev.verified_packets,
            verdict: ev.verdict,
            verdict_level: ev.verdict_level,
        });
    }
    (outcome, logged)
}

fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    format!("{:x}", h.finalize())
}

fn run_oracle_clip(engine: &mut InferenceEngine, root: &Path, name: &str, clip: &ClipOracle) -> Result<()> {
    let video_path = root.join(&clip.video_rel);
    let (vw, vh) = probe_video_size(&video_path)?;
    let raw_frames = read_frames_ffmpeg(&video_path, vw, vh, clip.frames_count)?;
    println!("\n=== ORACLE REPLAY [{name}]: {} ({vw}x{vh}, {} frames) ===", clip.video_rel, raw_frames.len());

    // A) Pure Rust pipeline parity against Python's EXACT recorded pass2 detections (checksum gate!)
    let mut reg_det = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut mot_det = ConveyorMotionDetector::new(1.2, 10);
    let mut outcomes_exact = 0usize;
    let mut logged_det = Vec::new();
    for (i, frame_raw) in raw_frames.iter().enumerate() {
        let norm = if vw > 1280 { downscale_bgr_area(frame_raw, 1280, 720) } else { frame_raw.clone() };
        let fo = &clip.frames[i];
        let p2 = Detections {
            boxes: fo.pass2.boxes.clone(),
            scores: fo.pass2.scores.clone(),
            classes: fo.pass2.classes.clone(),
        };
        let (out, l) = step_pipeline(&mut reg_det, &mut mot_det, &p2, norm.width, norm.height, clip.fps, Some(&norm), None);
        if out == fo.outcome {
            outcomes_exact += 1;
        } else if outcomes_exact == i {
            println!("  [oracle-det diff frame {i}]: got={out:?} exp={:?}", fo.outcome);
        }
        logged_det.extend(l);
    }
    println!(
        "  [A] Rust track/eval fed Python pass2: outcome_exact={}/{} | logged={} (exp {})",
        outcomes_exact,
        raw_frames.len(),
        logged_det.len(),
        clip.logged_crates.len()
    );

    // B) Full end-to-end Rust TensorRT FP16 Pass-1 + Pass-2 + Track/Eval parity & latency
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut mot = ConveyorMotionDetector::new(1.2, 10);
    let mut p1_crate_match = 0usize;
    let mut p1_pkt_diffs = Vec::new();
    let mut p2_crate_match = 0usize;
    let mut p2_pkt_diffs = Vec::new();
    let mut outcome_dom_match = 0usize;
    let mut outcome_exact = 0usize;
    let mut logged_rt = Vec::new();

    let mut t_p1 = Vec::new();
    let mut t_p2 = Vec::new();
    let mut t_track = Vec::new();
    let mut t_tot = Vec::new();
    let mut hasher = Sha256::new();

    for (i, frame_raw) in raw_frames.iter().enumerate() {
        let norm = if vw > 1280 { downscale_bgr_area(frame_raw, 1280, 720) } else { frame_raw.clone() };
        let hq = if vw > 1280 { Some(frame_raw) } else { None };
        let fo = &clip.frames[i];
        let _ = fo.frame_idx;

        let t0 = Instant::now();
        let p1 = engine.predict_bgr(&norm, 0.40)?;
        let dt_p1 = t0.elapsed().as_secs_f64() * 1000.0;

        let (locked, hints) = reg.get_locked_and_dom_hints();
        let t1 = Instant::now();
        let p2 = refine_small_crates_bgr(
            engine,
            &norm,
            hq,
            &p1,
            &locked,
            &hints,
            RefineOptions {
                conf_thresh: 0.40,
                max_crops: 1,
                enable_crop_enhance: false,
                enable_tta: true,
                allow_tta: i % 2 == 0,
                disable_refine: false,
            },
        )?;
        let dt_p2 = t1.elapsed().as_secs_f64() * 1000.0;

        let t2 = Instant::now();
        let (out, l) = step_pipeline(&mut reg, &mut mot, &p2, norm.width, norm.height, clip.fps, Some(&norm), None);
        let dt_tr = t2.elapsed().as_secs_f64() * 1000.0;
        let dt_all = t0.elapsed().as_secs_f64() * 1000.0;

        t_p1.push(dt_p1);
        t_p2.push(dt_p2);
        t_track.push(dt_tr);
        t_tot.push(dt_all);

        let (rc1, rp1) = crate_pkt_counts(&p1.classes);
        let (oc1, op1) = crate_pkt_counts(&fo.pass1.classes);
        if rc1 == oc1 { p1_crate_match += 1; }
        p1_pkt_diffs.push((rp1 as isize - op1 as isize).abs());

        let (rc2, rp2) = crate_pkt_counts(&p2.classes);
        let (oc2, op2) = crate_pkt_counts(&fo.pass2.classes);
        if rc2 == oc2 { p2_crate_match += 1; }
        p2_pkt_diffs.push((rp2 as isize - op2 as isize).abs());

        if out.dominant_id == fo.outcome.dominant_id { outcome_dom_match += 1; }
        if out == fo.outcome { outcome_exact += 1; }
        hasher.update(serde_json::to_vec(&out)?);
        logged_rt.extend(l);
    }

    let n = raw_frames.len().max(1);
    let mae = |v: &[isize]| v.iter().sum::<isize>() as f64 / n as f64;
    let mx = |v: &[isize]| v.iter().copied().max().unwrap_or(0);
    let res_sum = format!("{:x}", hasher.finalize());
    let log_sum = sha256_hex(&serde_json::to_vec(&logged_rt)?);

    println!(
        "  [B] Rust E2E TRT FP16: P1 crates={p1_crate_match}/{n} pkt_diff(mean={:.2}, max={}) | P2 crates={p2_crate_match}/{n} pkt_diff(mean={:.2}, max={})",
        mae(&p1_pkt_diffs), mx(&p1_pkt_diffs), mae(&p2_pkt_diffs), mx(&p2_pkt_diffs)
    );
    println!(
        "      outcome dom={outcome_dom_match}/{n} exact={outcome_exact}/{n} | logged={} (exp {})",
        logged_rt.len(), clip.logged_crates.len()
    );
    println!(
        "      checksums: result={} (exp {}) | log={} (exp {})",
        &res_sum[..12], &clip.result_checksum[..12], &log_sum[..12], &clip.log_checksum[..12]
    );
    if logged_rt != clip.logged_crates {
        println!("      logged diff: got={logged_rt:?} exp={:?}", clip.logged_crates);
    }
    println!(
        "      latency ms (p50/p95): Pass1={:.2}/{:.2} | Pass2+TTA={:.2}/{:.2} | Track+Flow={:.2}/{:.2} | Total={:.2}/{:.2} ({:.1} FPS)",
        percentile(&mut t_p1, 0.50), percentile(&mut t_p1, 0.95),
        percentile(&mut t_p2, 0.50), percentile(&mut t_p2, 0.95),
        percentile(&mut t_track, 0.50), percentile(&mut t_track, 0.95),
        percentile(&mut t_tot, 0.50), percentile(&mut t_tot, 0.95),
        1000.0 / percentile(&mut t_tot, 0.50).max(0.01),
    );
    Ok(())
}

fn run_nvdec_5mp_bench(engine: &mut InferenceEngine, root: &Path, clip: &ClipOracle) -> Result<()> {
    gst::init()?;
    let video_path = root.join(&clip.video_rel);
    let pipe_str = format!(
        "filesrc location=\"{}\" ! matroskademux ! h265parse ! nvh265dec ! video/x-raw(memory:CUDAMemory),format=NV12 ! appsink name=sink sync=false max-buffers=4 drop=false",
        video_path.display()
    );
    let pipeline = gst::parse::launch(&pipe_str)?
        .downcast::<gst::Pipeline>()
        .map_err(|_| anyhow::anyhow!("not a pipeline"))?;
    let appsink = pipeline
        .by_name("sink")
        .context("missing appsink")?
        .downcast::<gst_app::AppSink>()
        .map_err(|_| anyhow::anyhow!("not an appsink"))?;
    pipeline.set_state(gst::State::Playing)?;

    println!(
        "\n=== ZERO-COPY 5MP NVDEC BENCH (batched_tta={}) ===",
        engine.has_batched_tta()
    );
    // Load libgstcuda-1.0.so.0::gst_cuda_memory_sync & gst_is_cuda_memory (required on GStreamer >= 1.24)
    type GstIsCudaMemFn = unsafe extern "C" fn(*mut gst::ffi::GstMemory) -> i32;
    type GstCudaMemSyncFn = unsafe extern "C" fn(*mut gst::ffi::GstMemory);
    let _gstcuda_lib = unsafe { libloading::Library::new("libgstcuda-1.0.so.0") }
        .context("dlopen libgstcuda-1.0.so.0")?;
    let gst_is_cuda_memory: GstIsCudaMemFn = unsafe { *_gstcuda_lib.get(b"gst_is_cuda_memory\0")? };
    let gst_cuda_memory_sync: GstCudaMemSyncFn =
        unsafe { *_gstcuda_lib.get(b"gst_cuda_memory_sync\0")? };

    const GST_MAP_CUDA_READ: u32 = gst::ffi::GST_MAP_READ | (1 << 17);
    let color = Nv12ColorSpec::default(); // Studio-range BT.601 matching OpenCV untagged MKV parity

    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut mot = ConveyorMotionDetector::new(1.2, 10);

    let mut t_p1 = Vec::new();
    let mut t_p2 = Vec::new();
    let mut t_mot = Vec::new();
    let mut t_tot = Vec::new();
    let mut p2_fired = 0usize;
    let mut p1_crate_match = 0usize;
    let mut p2_crate_match = 0usize;
    let mut p1_pkt_diffs = Vec::new();
    let mut p2_pkt_diffs = Vec::new();
    let mut frame_idx = 0usize;

    while frame_idx < clip.frames_count {
        let Some(sample) = appsink.try_pull_sample(gst::ClockTime::from_seconds(3)) else {
            break;
        };
        let caps = sample.caps().context("missing caps")?;
        let info = gst_video::VideoInfo::from_caps(caps)?;
        let buffer = sample.buffer().context("missing buffer")?;
        let fo = &clip.frames[frame_idx];

        let t0 = Instant::now();
        let (p1, p2, gray_160, dt_p1, dt_p2, did_crop) = unsafe {
            let n_mem = gst::ffi::gst_buffer_n_memory(buffer.as_mut_ptr());
            for mi in 0..n_mem {
                let mem = gst::ffi::gst_buffer_peek_memory(buffer.as_mut_ptr(), mi);
                if !mem.is_null() && gst_is_cuda_memory(mem) != 0 {
                    gst_cuda_memory_sync(mem);
                }
            }
            let mut vframe = std::mem::MaybeUninit::<gst_video::ffi::GstVideoFrame>::uninit();
            let ok = gstreamer_video::ffi::gst_video_frame_map(
                vframe.as_mut_ptr(),
                info.to_glib_none().0 as *mut _,
                buffer.as_mut_ptr(),
                GST_MAP_CUDA_READ,
            );
            if ok == 0 {
                bail!("gst_video_frame_map GST_MAP_CUDA failed at frame {frame_idx}");
            }
            let mut vframe = vframe.assume_init();
            let y_p = vframe.data[0] as usize as u64;
            let uv_p = vframe.data[1] as usize as u64;
            let ys = vframe.info.stride[0];
            let uvs = vframe.info.stride[1];
            let w = vframe.info.width;
            let h = vframe.info.height;

            let p1 = engine.predict_nv12_device(y_p, ys, uv_p, uvs, w, h, 1280, 720, color, 0.40)?;
            let dt_p1 = t0.elapsed().as_secs_f64() * 1000.0;

            let (locked, hints) = reg.get_locked_and_dom_hints();
            let t1 = Instant::now();
            let (p2, did_crop) = refine_small_crates_nv12(
                engine,
                y_p, ys, uv_p, uvs,
                w as usize, h as usize,
                1280, 720,
                color,
                &p1,
                &locked,
                &hints,
                RefineOptions {
                    conf_thresh: 0.40,
                    max_crops: 1,
                    enable_crop_enhance: false,
                    enable_tta: true,
                    allow_tta: frame_idx % 2 == 0,
                    disable_refine: false,
                },
            )?;
            let dt_p2 = t1.elapsed().as_secs_f64() * 1000.0;
            let gray_160 = engine.extract_nv12_motion_gray_160x120(y_p, ys, w, h, color.full_range)?;

            gstreamer_video::ffi::gst_video_frame_unmap(&mut vframe);
            (p1, p2, gray_160, dt_p1, dt_p2, did_crop)
        };

        let t2 = Instant::now();
        let (_out, _logged) = step_pipeline(&mut reg, &mut mot, &p2, 1280, 720, clip.fps, None, Some(gray_160));
        let dt_m = t2.elapsed().as_secs_f64() * 1000.0;
        let dt_all = t0.elapsed().as_secs_f64() * 1000.0;

        if did_crop { p2_fired += 1; }
        t_p1.push(dt_p1);
        t_p2.push(dt_p2);
        t_mot.push(dt_m);
        t_tot.push(dt_all);

        let (rc1, rp1) = crate_pkt_counts(&p1.classes);
        let (oc1, op1) = crate_pkt_counts(&fo.pass1.classes);
        if rc1 == oc1 { p1_crate_match += 1; }
        p1_pkt_diffs.push((rp1 as isize - op1 as isize).abs());

        let (rc2, rp2) = crate_pkt_counts(&p2.classes);
        let (oc2, op2) = crate_pkt_counts(&fo.pass2.classes);
        if rc2 == oc2 { p2_crate_match += 1; }
        p2_pkt_diffs.push((rp2 as isize - op2 as isize).abs());

        frame_idx += 1;
    }

    pipeline.set_state(gst::State::Null)?;
    let n = frame_idx.max(1);
    let mae = |v: &[isize]| v.iter().sum::<isize>() as f64 / n as f64;
    let mx = |v: &[isize]| v.iter().copied().max().unwrap_or(0);
    println!(
        "  Decoded & processed {frame_idx} frames (Pass-2 fired on {p2_fired}/{frame_idx})"
    );
    println!(
        "  Parity vs 5MP Python oracle: P1 crates={p1_crate_match}/{n} pkt_diff(mean={:.2}, max={}) | P2 crates={p2_crate_match}/{n} pkt_diff(mean={:.2}, max={})",
        mae(&p1_pkt_diffs), mx(&p1_pkt_diffs), mae(&p2_pkt_diffs), mx(&p2_pkt_diffs)
    );
    println!(
        "  Latency ms (p50/p95): Pass1_NV12={:.2}/{:.2} | Pass2_NV12+TTA={:.2}/{:.2} | Motion+Track={:.2}/{:.2} | Total={:.2}/{:.2} ({:.1} FPS)",
        percentile(&mut t_p1, 0.50), percentile(&mut t_p1, 0.95),
        percentile(&mut t_p2, 0.50), percentile(&mut t_p2, 0.95),
        percentile(&mut t_mot, 0.50), percentile(&mut t_mot, 0.95),
        percentile(&mut t_tot, 0.50), percentile(&mut t_tot, 0.95),
        1000.0 / percentile(&mut t_tot, 0.50).max(0.01),
    );
    Ok(())
}

fn main() -> Result<()> {
    let root = project_root();
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(|s| s.as_str()).unwrap_or("all");
    let use_batched_tta = args.iter().any(|a| a == "--batched-tta");

    let t_init = Instant::now();
    let cfg = EngineConfig {
        ort_lib_path: root.join(".venv_linux/lib/python3.11/site-packages/onnxruntime/capi/libonnxruntime.so.1.31.0"),
        onnx_path: root.join("model/rfdetr-nano-544.onnx"),
        trt_cache_dir: root.join("model/trt_cache"),
        dyn_pass2_onnx: if use_batched_tta {
            Some(root.join("model/dyn_test/rfdetr-nano-544-dyn.onnx"))
        } else {
            None
        },
        dyn_pass2_cache_dir: if use_batched_tta {
            Some(root.join("model/dyn_test/trt_cache"))
        } else {
            None
        },
        device_id: 0,
    };
    let mut engine = InferenceEngine::new(&cfg)?;
    println!(
        "Engine initialized: {} | batched_tta={} | init={:.3}s",
        engine.provider.display_label(),
        engine.has_batched_tta(),
        t_init.elapsed().as_secs_f64()
    );

    let oracle: ReplayOracle = serde_json::from_str(&std::fs::read_to_string(
        root.join("rust_backend/fixtures/video_replay_oracle.json"),
    )?)?;

    if mode == "oracle" || mode == "all" {
        run_oracle_clip(&mut engine, &root, "demo_720p", &oracle.demo_720p)?;
        run_oracle_clip(&mut engine, &root, "cctv_5mp_mkv", &oracle.cctv_5mp_mkv)?;
    }
    if mode == "nvdec" || mode == "all" {
        run_nvdec_5mp_bench(&mut engine, &root, &oracle.cctv_5mp_mkv)?;
    }
    Ok(())
}
