use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use base64::Engine;
use cudarc::driver::{CudaContext, CudaStream, DevicePtr, LaunchConfig, PushKernelArg};
use cudarc::nvrtc::compile_ptx;
use gstreamer as gst;
use gstreamer::glib::translate::ToGlibPtr;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use ort::environment::Environment;
use ort::ep;
use ort::memory::{AllocationDevice, Allocator, AllocatorType, MemoryInfo, MemoryType};
use ort::session::{RunOptions, Session};
use ort::value::Tensor;
use serde::Deserialize;

const CUDA_KERNELS: &str = r#"
extern "C" __global__ void bgr_to_nchw_bilinear_norm(
    const unsigned char* __restrict__ bgr,
    float* __restrict__ out_nchw,
    int src_w,
    int src_h,
    int dst_w,
    int dst_h
) {
    int x = blockIdx.x * blockDim.x + threadIdx.x;
    int y = blockIdx.y * blockDim.y + threadIdx.y;
    if (x >= dst_w || y >= dst_h) return;

    float sx = (x + 0.5f) * ((float)src_w / (float)dst_w) - 0.5f;
    float sy = (y + 0.5f) * ((float)src_h / (float)dst_h) - 0.5f;
    sx = fminf(fmaxf(sx, 0.0f), (float)(src_w - 1));
    sy = fminf(fmaxf(sy, 0.0f), (float)(src_h - 1));

    int x0 = (int)floorf(sx);
    int y0 = (int)floorf(sy);
    int x1 = min(x0 + 1, src_w - 1);
    int y1 = min(y0 + 1, src_h - 1);
    float dx = sx - (float)x0;
    float dy = sy - (float)y0;

    int i00 = (y0 * src_w + x0) * 3;
    int i01 = (y0 * src_w + x1) * 3;
    int i10 = (y1 * src_w + x0) * 3;
    int i11 = (y1 * src_w + x1) * 3;

    // Input is BGR uint8; output is RGB NCHW normalized by ImageNet mean/std.
    const float mean[3] = {0.485f, 0.456f, 0.406f};
    const float inv_std[3] = {1.0f / 0.229f, 1.0f / 0.224f, 1.0f / 0.225f};

    int plane = dst_w * dst_h;
    int out_idx = y * dst_w + x;

    #pragma unroll
    for (int c = 0; c < 3; ++c) {
        int bgr_c = 2 - c;
        float v00 = (float)bgr[i00 + bgr_c];
        float v01 = (float)bgr[i01 + bgr_c];
        float v10 = (float)bgr[i10 + bgr_c];
        float v11 = (float)bgr[i11 + bgr_c];
        float top = (1.0f - dx) * v00 + dx * v01;
        float bot = (1.0f - dx) * v10 + dx * v11;
        float val = ((1.0f - dy) * top + dy * bot) * (1.0f / 255.0f);
        out_nchw[c * plane + out_idx] = (val - mean[c]) * inv_std[c];
    }
}

__device__ __forceinline__ void nv12_sample_rgb(
    const unsigned char* __restrict__ y_plane, int y_stride,
    const unsigned char* __restrict__ uv_plane, int uv_stride,
    int w, int h, int px, int py, int full_range,
    float& r_out, float& g_out, float& b_out
) {
    px = min(max(px, 0), w - 1);
    py = min(max(py, 0), h - 1);
    float y_val = (float)y_plane[py * y_stride + px];

    // Bilinear chroma sample matching 4:2:0 subsampled UV plane
    float ux = ((float)px + 0.5f) * 0.5f - 0.5f;
    float uy = ((float)py + 0.5f) * 0.5f - 0.5f;
    int cw = w >> 1;
    int ch = h >> 1;
    ux = fminf(fmaxf(ux, 0.0f), (float)(cw - 1));
    uy = fminf(fmaxf(uy, 0.0f), (float)(ch - 1));
    int ux0 = (int)floorf(ux);
    int uy0 = (int)floorf(uy);
    int ux1 = min(ux0 + 1, cw - 1);
    int uy1 = min(uy0 + 1, ch - 1);
    float udx = ux - (float)ux0;
    float udy = uy - (float)uy0;

    const unsigned char* r0 = uv_plane + uy0 * uv_stride;
    const unsigned char* r1 = uv_plane + uy1 * uv_stride;
    float u = (1.0f - udy) * ((1.0f - udx) * (float)r0[ux0 * 2]     + udx * (float)r0[ux1 * 2])
            +         udy  * ((1.0f - udx) * (float)r1[ux0 * 2]     + udx * (float)r1[ux1 * 2]);
    float v = (1.0f - udy) * ((1.0f - udx) * (float)r0[ux0 * 2 + 1] + udx * (float)r0[ux1 * 2 + 1])
            +         udy  * ((1.0f - udx) * (float)r1[ux0 * 2 + 1] + udx * (float)r1[ux1 * 2 + 1]);

    if (full_range) {
        float cb = u - 128.0f;
        float cr = v - 128.0f;
        r_out = fminf(fmaxf(y_val + 1.402f * cr, 0.0f), 255.0f);
        g_out = fminf(fmaxf(y_val - 0.344136f * cb - 0.714136f * cr, 0.0f), 255.0f);
        b_out = fminf(fmaxf(y_val + 1.772f * cb, 0.0f), 255.0f);
    } else {
        float yy = 1.16438356f * (y_val - 16.0f);
        float cb = u - 128.0f;
        float cr = v - 128.0f;
        r_out = fminf(fmaxf(yy + 1.59602679f * cr, 0.0f), 255.0f);
        g_out = fminf(fmaxf(yy - 0.39176229f * cb - 0.81296765f * cr, 0.0f), 255.0f);
        b_out = fminf(fmaxf(yy + 2.01723214f * cb, 0.0f), 255.0f);
    }
}

extern "C" __global__ void nv12_to_nchw_bilinear_norm(
    const unsigned char* __restrict__ y_plane,
    int y_stride,
    const unsigned char* __restrict__ uv_plane,
    int uv_stride,
    float* __restrict__ out_nchw,
    int src_w,
    int src_h,
    int dst_w,
    int dst_h,
    int full_range
) {
    int x = blockIdx.x * blockDim.x + threadIdx.x;
    int y = blockIdx.y * blockDim.y + threadIdx.y;
    if (x >= dst_w || y >= dst_h) return;

    float sx = (x + 0.5f) * ((float)src_w / (float)dst_w) - 0.5f;
    float sy = (y + 0.5f) * ((float)src_h / (float)dst_h) - 0.5f;
    sx = fminf(fmaxf(sx, 0.0f), (float)(src_w - 1));
    sy = fminf(fmaxf(sy, 0.0f), (float)(src_h - 1));
    int x0 = (int)floorf(sx);
    int y0 = (int)floorf(sy);
    int x1 = min(x0 + 1, src_w - 1);
    int y1 = min(y0 + 1, src_h - 1);
    float dx = sx - (float)x0;
    float dy = sy - (float)y0;

    float r00, g00, b00, r01, g01, b01, r10, g10, b10, r11, g11, b11;
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x0, y0, full_range, r00, g00, b00);
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x1, y0, full_range, r01, g01, b01);
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x0, y1, full_range, r10, g10, b10);
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x1, y1, full_range, r11, g11, b11);

    float r = ((1.0f - dy) * ((1.0f - dx) * r00 + dx * r01) + dy * ((1.0f - dx) * r10 + dx * r11)) * (1.0f / 255.0f);
    float g = ((1.0f - dy) * ((1.0f - dx) * g00 + dx * g01) + dy * ((1.0f - dx) * g10 + dx * g11)) * (1.0f / 255.0f);
    float b = ((1.0f - dy) * ((1.0f - dx) * b00 + dx * b01) + dy * ((1.0f - dx) * b10 + dx * b11)) * (1.0f / 255.0f);

    int plane = dst_w * dst_h;
    int idx = y * dst_w + x;
    out_nchw[0 * plane + idx] = (r - 0.485f) * (1.0f / 0.229f);
    out_nchw[1 * plane + idx] = (g - 0.456f) * (1.0f / 0.224f);
    out_nchw[2 * plane + idx] = (b - 0.406f) * (1.0f / 0.225f);
}
"#;

#[derive(Deserialize)]
struct CvParity {
    bilinear: BilinearFixture,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct BilinearFixture {
    src_shape: [usize; 3],
    src_u8_b64: String,
    down_shape: [usize; 3],
    down_f32_b64: String,
    up_shape: [usize; 3],
    up_f32_b64: String,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct ReplayOracle {
    demo_720p: ClipOracle,
    cctv_5mp_mkv: ClipOracle,
}

#[derive(Deserialize)]
struct ClipOracle {
    video_rel: String,
    frames_count: usize,
    frames: Vec<FrameOracle>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct FrameOracle {
    frame_idx: usize,
    pass1: DetSet,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct DetSet {
    boxes: Vec<[f32; 4]>,
    scores: Vec<f32>,
    classes: Vec<i32>,
}

fn project_root() -> PathBuf {
    // rust_backend/crates/phase0-spikes -> project root
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("project root")
        .to_path_buf()
}

static ORT_ENV: OnceLock<Environment> = OnceLock::new();

fn get_ort_env(root: &Path) -> Result<&'static Environment> {
    if let Some(env) = ORT_ENV.get() {
        return Ok(env);
    }
    let ort_lib = root
        .join(".venv_linux/lib/python3.11/site-packages/onnxruntime/capi/libonnxruntime.so.1.31.0");
    if !ort_lib.exists() {
        bail!("Missing ORT library at {}", ort_lib.display());
    }
    let env = ort::init_from(&ort_lib)
        .context("ort::init_from failed")?
        .with_name("aavin_phase0")
        .build()
        .map_err(|e| anyhow::anyhow!("ort::Environment build failed: {e}"))?;
    let _ = ORT_ENV.set(env);
    Ok(ORT_ENV.get().expect("ORT_ENV initialized"))
}

fn init_ort_and_session(
    root: &Path,
    onnx_path: &Path,
    trt_cache_dir: &Path,
    stream: &CudaStream,
) -> Result<Session> {
    let env = get_ort_env(root)?;
    std::fs::create_dir_all(trt_cache_dir)?;

    let trt = unsafe {
        ep::TensorRT::default()
            .with_device_id(0)
            .with_fp16(true)
            .with_engine_cache(true)
            .with_engine_cache_path(trt_cache_dir.to_string_lossy())
            .with_timing_cache(true)
            .with_timing_cache_path(trt_cache_dir.to_string_lossy())
            .with_compute_stream(stream.cu_stream() as *mut ())
    };
    let cuda = unsafe {
        ep::CUDA::default()
            .with_device_id(0)
            .with_compute_stream(stream.cu_stream() as *mut ())
    };

    let session = Session::builder(env)
        .map_err(|e| anyhow::anyhow!("Session::builder failed: {e}"))?
        .with_intra_threads(1)
        .map_err(|e| anyhow::anyhow!("with_intra_threads failed: {e}"))?
        .with_inter_threads(1)
        .map_err(|e| anyhow::anyhow!("with_inter_threads failed: {e}"))?
        .with_execution_providers([trt.build(), cuda.build()])
        .map_err(|e| anyhow::anyhow!("with_execution_providers failed: {e}"))?
        .commit_from_file(onnx_path)
        .map_err(|e| anyhow::anyhow!("commit_from_file failed: {e}"))?;
    Ok(session)
}

fn run_spike_a(root: &Path) -> Result<()> {
    println!("=== SPIKE A: ort v2 + TensorRT FP16 + cudarc PTX + IoBinding + turbojpeg ===");
    let t_init = Instant::now();
    let ctx = CudaContext::new(0)?;
    let stream = ctx.new_stream()?;
    let ptx = compile_ptx(CUDA_KERNELS).context("NVRTC compile_ptx failed")?;
    let module = ctx.load_module(ptx)?;
    let k_bgr = module.load_function("bgr_to_nchw_bilinear_norm")?;

    let onnx_path = root.join("model/rfdetr-nano-544.onnx");
    let trt_cache = root.join("model/trt_cache");
    let mut session = init_ort_and_session(root, &onnx_path, &trt_cache, &stream)?;
    println!(
        "Session + TRT init time: {:.3}s",
        t_init.elapsed().as_secs_f64()
    );

    for inp in session.inputs() {
        println!("  Input: {} {:?}", inp.name(), inp.dtype());
    }
    for out in session.outputs() {
        println!("  Output: {} {:?}", out.name(), out.dtype());
    }

    // 1. Verify CUDA bilinear half-pixel kernel against Python fixture (accounting for BGR->RGB + ImageNet norm)
    let cv_raw = std::fs::read_to_string(root.join("rust_backend/fixtures/cv_parity.json"))?;
    let cv_fix: CvParity = serde_json::from_str(&cv_raw)?;
    let src_rgb = base64::engine::general_purpose::STANDARD.decode(&cv_fix.bilinear.src_u8_b64)?;
    let [sh, sw, _] = cv_fix.bilinear.src_shape;
    // Python fixture is RGB; swap to BGR for our bgr_to_nchw kernel
    let mut src_bgr = src_rgb.clone();
    for px in src_bgr.as_chunks_mut::<3>().0 {
        px.swap(0, 2);
    }
    let dev_bgr = stream.clone_htod(&src_bgr)?;
    let [_, dh, dw] = cv_fix.bilinear.up_shape;
    let dev_out = stream.alloc_zeros::<f32>(3 * dh * dw)?;
    let cfg = LaunchConfig {
        grid_dim: ((dw as u32).div_ceil(16), (dh as u32).div_ceil(16), 1),
        block_dim: (16, 16, 1),
        shared_mem_bytes: 0,
    };
    unsafe {
        let (bgr_ptr, _g1) = dev_bgr.device_ptr(&stream);
        let (out_ptr, _g2) = dev_out.device_ptr(&stream);
        stream
            .launch_builder(&k_bgr)
            .arg(&bgr_ptr)
            .arg(&out_ptr)
            .arg(&(sw as i32))
            .arg(&(sh as i32))
            .arg(&(dw as i32))
            .arg(&(dh as i32))
            .launch(cfg)?;
    }
    let cuda_nchw = stream.clone_dtoh(&dev_out)?;
    let py_bytes = base64::engine::general_purpose::STANDARD.decode(&cv_fix.bilinear.up_f32_b64)?;
    let py_f32: Vec<f32> = py_bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect();
    let mean = [0.485f32, 0.456, 0.406];
    let std = [0.229f32, 0.224, 0.225];
    let plane = dh * dw;
    let mut max_diff = 0.0f32;
    for c in 0..3 {
        for i in 0..plane {
            let expected = (py_f32[c * plane + i] - mean[c]) / std[c];
            let got = cuda_nchw[c * plane + i];
            max_diff = max_diff.max((expected - got).abs());
        }
    }
    println!(
        "CUDA bgr_to_nchw_bilinear_norm max_abs_diff vs Python reference: {:.6}",
        max_diff
    );
    assert!(max_diff < 1e-4, "CUDA resize/norm mismatch: {max_diff}");

    // 2. Bind ORT-allocated zero-copy CUDA input buffer + CUDA_PINNED outputs via IoBinding & benchmark 120 runs
    let cuda_alloc = Allocator::new(
        &session,
        MemoryInfo::new(
            AllocationDevice::CUDA,
            0,
            AllocatorType::Device,
            MemoryType::Default,
        )?,
    )?;
    let mut input_tensor = Tensor::<f32>::new(&cuda_alloc, [1usize, 3, 544, 544])?;
    let in_ptr = input_tensor.data_ptr_mut() as usize as u64;

    let mut dets_out = Tensor::<f32>::new(&cuda_alloc, [1usize, 300, 4])?;
    let mut labels_out = Tensor::<f32>::new(&cuda_alloc, [1usize, 300, 8])?;
    let dets_ptr = dets_out.data_ptr_mut() as usize as u64;
    let labels_ptr = labels_out.data_ptr_mut() as usize as u64;
    eprintln!("[info] in=0x{in_ptr:x} dets=0x{dets_ptr:x} labels=0x{labels_ptr:x}");

    let mut io_binding = session.create_binding()?;
    io_binding.bind_input("input", &input_tensor)?;
    io_binding.bind_output("dets", dets_out)?;
    io_binding.bind_output("labels", labels_out)?;

    let mut run_opts = RunOptions::new()?;
    run_opts.disable_device_sync()?;

    // Pre-allocated host output buffers copied asynchronously on the same CUDA stream
    let mut dets_host = vec![0.0f32; 300 * 4];
    let mut labels_host = vec![0.0f32; 300 * 8];

    // Benchmark 1280x720 synthetic frame -> CUDA preprocess + TRT bound inference
    let dummy_720p = vec![128u8; 1280 * 720 * 3];
    let dev_720p = stream.clone_htod(&dummy_720p)?;
    let cfg_544 = LaunchConfig {
        grid_dim: (544u32.div_ceil(16), 544u32.div_ceil(16), 1),
        block_dim: (16, 16, 1),
        shared_mem_bytes: 0,
    };

    // Warmup
    for _ in 0..10 {
        unsafe {
            let (src_ptr, _g) = dev_720p.device_ptr(&stream);
            stream
                .launch_builder(&k_bgr)
                .arg(&src_ptr)
                .arg(&in_ptr)
                .arg(&1280i32)
                .arg(&720i32)
                .arg(&544i32)
                .arg(&544i32)
                .launch(cfg_544)?;
        }
        let _outs = session.run_binding_with_options(&io_binding, &run_opts)?;
        stream.synchronize()?;
    }

    let mut lat_ms = Vec::with_capacity(120);
    for _ in 0..120 {
        let t0 = Instant::now();
        unsafe {
            let (src_ptr, _g) = dev_720p.device_ptr(&stream);
            stream
                .launch_builder(&k_bgr)
                .arg(&src_ptr)
                .arg(&in_ptr)
                .arg(&1280i32)
                .arg(&720i32)
                .arg(&544i32)
                .arg(&544i32)
                .launch(cfg_544)?;
        }
        let _outs = session.run_binding_with_options(&io_binding, &run_opts)?;
        unsafe {
            cudarc::driver::result::memcpy_dtoh_async(
                &mut dets_host,
                dets_ptr,
                stream.cu_stream(),
            )?;
            cudarc::driver::result::memcpy_dtoh_async(
                &mut labels_host,
                labels_ptr,
                stream.cu_stream(),
            )?;
        }
        stream.synchronize()?;
        lat_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    lat_ms.sort_by(|a, b| a.total_cmp(b));
    let p50 = lat_ms[lat_ms.len() / 2];
    let p95 = lat_ms[(lat_ms.len() as f64 * 0.95) as usize];
    println!(
        "Rust CUDA-Preprocess + TRT IoBinding (120 iters): p50={:.2} ms | p95={:.2} ms",
        p50, p95
    );

    // 3. Benchmark turbojpeg on 1280x720 BGR
    let mut compressor = turbojpeg::Compressor::new()?;
    compressor.set_quality(82)?;
    let img = turbojpeg::Image {
        pixels: dummy_720p.as_slice(),
        width: 1280,
        pitch: 1280 * 3,
        height: 720,
        format: turbojpeg::PixelFormat::BGR,
    };
    let mut jpg_ms = Vec::with_capacity(60);
    for _ in 0..60 {
        let t0 = Instant::now();
        let _jpg = compressor.compress_to_vec(img)?;
        jpg_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    jpg_ms.sort_by(|a, b| a.total_cmp(b));
    println!(
        "turbojpeg 1280x720 Q82 (60 iters): p50={:.2} ms | p95={:.2} ms",
        jpg_ms[30], jpg_ms[57]
    );

    Ok(())
}

fn postprocess_raw_detections(
    dets: &[f32],
    labels: &[f32],
    orig_w: f32,
    orig_h: f32,
    conf_thresh: f32,
) -> (Vec<[f32; 4]>, Vec<f32>, Vec<i32>) {
    let crate_thresh = conf_thresh.min((conf_thresh * 0.72).max(0.28));
    let query_thresh = conf_thresh.min(crate_thresh);
    let mut boxes = Vec::new();
    let mut scores = Vec::new();
    let mut classes = Vec::new();

    for q in 0..300 {
        let l_off = q * 8;
        let mut best_c = 0i32;
        let mut best_s = 0.0f32;
        for c in 0..7 {
            let logit = labels[l_off + c].clamp(-88.0, 88.0);
            let s = 1.0 / (1.0 + (-logit).exp());
            if s > best_s {
                best_s = s;
                best_c = c as i32;
            }
        }
        if best_s <= query_thresh {
            continue;
        }
        let is_crate = best_c == 0 || best_c == 1;
        let thr = if is_crate { crate_thresh } else { conf_thresh };
        if best_s < thr {
            continue;
        }
        let d_off = q * 4;
        let cx = dets[d_off];
        let cy = dets[d_off + 1];
        let bw = dets[d_off + 2];
        let bh = dets[d_off + 3];
        let x1 = ((cx - bw * 0.5) * orig_w).clamp(0.0, orig_w);
        let y1 = ((cy - bh * 0.5) * orig_h).clamp(0.0, orig_h);
        let x2 = ((cx + bw * 0.5) * orig_w).clamp(0.0, orig_w);
        let y2 = ((cy + bh * 0.5) * orig_h).clamp(0.0, orig_h);
        if (x2 - x1) >= 8.0 && (y2 - y1) >= 8.0 {
            let area = (x2 - x1) * (y2 - y1);
            if is_crate || area <= 0.35 * orig_w * orig_h {
                boxes.push([x1, y1, x2, y2]);
                scores.push(best_s);
                classes.push(best_c);
            }
        }
    }
    role_separated_nms(boxes, scores, classes, 0.45)
}

fn iou_xyxy(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let x1 = a[0].max(b[0]);
    let y1 = a[1].max(b[1]);
    let x2 = a[2].min(b[2]);
    let y2 = a[3].min(b[3]);
    let w = (x2 - x1).max(0.0);
    let h = (y2 - y1).max(0.0);
    let inter = w * h;
    if inter <= 0.0 {
        return 0.0;
    }
    let area_a = (a[2] - a[0]).max(0.0) * (a[3] - a[1]).max(0.0);
    let area_b = (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0);
    let union = area_a + area_b - inter;
    if union > 1e-6 { inter / union } else { 0.0 }
}

fn role_separated_nms(
    boxes: Vec<[f32; 4]>,
    scores: Vec<f32>,
    classes: Vec<i32>,
    iou_thresh: f32,
) -> (Vec<[f32; 4]>, Vec<f32>, Vec<i32>) {
    let mut keep_indices = Vec::new();
    for want_crate in [true, false] {
        let mut idxs: Vec<usize> = (0..boxes.len())
            .filter(|&i| (classes[i] == 0 || classes[i] == 1) == want_crate)
            .collect();
        idxs.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
        let mut kept_group: Vec<usize> = Vec::new();
        for i in idxs {
            let suppressed = kept_group
                .iter()
                .any(|&k| iou_xyxy(&boxes[i], &boxes[k]) > iou_thresh);
            if !suppressed {
                kept_group.push(i);
                keep_indices.push(i);
            }
        }
    }
    keep_indices.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
    let out_b = keep_indices.iter().map(|&i| boxes[i]).collect();
    let out_s = keep_indices.iter().map(|&i| scores[i]).collect();
    let out_c = keep_indices.iter().map(|&i| classes[i]).collect();
    (out_b, out_s, out_c)
}

fn run_spike_c(root: &Path) -> Result<()> {
    println!(
        "=== SPIKE C: gstreamer-rs nvh265dec GstCudaMemory -> cudarc NV12->NCHW -> TRT Pass-1 ==="
    );
    gst::init()?;

    let ctx = CudaContext::new(0)?;
    let stream = ctx.new_stream()?;
    let ptx = compile_ptx(CUDA_KERNELS)?;
    let module = ctx.load_module(ptx)?;
    let k_nv12 = module.load_function("nv12_to_nchw_bilinear_norm")?;

    let onnx_path = root.join("model/rfdetr-nano-544.onnx");
    let trt_cache = root.join("model/trt_cache");
    let mut session = init_ort_and_session(root, &onnx_path, &trt_cache, &stream)?;

    let cuda_alloc = Allocator::new(
        &session,
        MemoryInfo::new(
            AllocationDevice::CUDA,
            0,
            AllocatorType::Device,
            MemoryType::Default,
        )?,
    )?;
    let mut input_tensor = Tensor::<f32>::new(&cuda_alloc, [1usize, 3, 544, 544])?;
    let in_ptr = input_tensor.data_ptr_mut() as usize as u64;

    let mut dets_out = Tensor::<f32>::new(&cuda_alloc, [1usize, 300, 4])?;
    let mut labels_out = Tensor::<f32>::new(&cuda_alloc, [1usize, 300, 8])?;
    let dets_ptr = dets_out.data_ptr_mut() as usize as u64;
    let labels_ptr = labels_out.data_ptr_mut() as usize as u64;
    let mut io_binding = session.create_binding()?;
    io_binding.bind_input("input", &input_tensor)?;
    io_binding.bind_output("dets", dets_out)?;
    io_binding.bind_output("labels", labels_out)?;
    let mut run_opts = RunOptions::new()?;
    run_opts.disable_device_sync()?;
    let mut dets_host = vec![0.0f32; 300 * 4];
    let mut labels_host = vec![0.0f32; 300 * 8];

    // Load oracle for parity comparison on 5MP MKV
    let oracle: ReplayOracle = serde_json::from_str(&std::fs::read_to_string(
        root.join("rust_backend/fixtures/video_replay_oracle.json"),
    )?)?;
    let video_path = root.join(&oracle.cctv_5mp_mkv.video_rel);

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

    const GST_MAP_CUDA_READ: u32 = gst::ffi::GST_MAP_READ | (1 << 17);
    let cfg_544 = LaunchConfig {
        grid_dim: (544u32.div_ceil(16), 544u32.div_ceil(16), 1),
        block_dim: (16, 16, 1),
        shared_mem_bytes: 0,
    };

    let mut frame_idx = 0usize;
    let mut pull_ms = Vec::new();
    let mut gpu_ms = Vec::new();
    let mut crate_match = 0usize;
    let mut pkt_count_diffs = Vec::new();

    while frame_idx < oracle.cctv_5mp_mkv.frames_count {
        let t_pull = Instant::now();
        let Some(sample) = appsink.try_pull_sample(gst::ClockTime::from_seconds(3)) else {
            break;
        };
        let pull_elapsed = t_pull.elapsed().as_secs_f64() * 1000.0;

        let caps = sample.caps().context("sample missing caps")?;
        let info = gst_video::VideoInfo::from_caps(caps)?;
        let buffer = sample.buffer().context("sample missing buffer")?;

        let t_gpu = Instant::now();
        let (y_ptr, y_stride, uv_ptr, uv_stride, w, h, classes) = unsafe {
            let mut vframe = std::mem::MaybeUninit::<gst_video::ffi::GstVideoFrame>::uninit();
            let ok = gstreamer_video::ffi::gst_video_frame_map(
                vframe.as_mut_ptr(),
                info.to_glib_none().0 as *mut _,
                buffer.as_mut_ptr(),
                GST_MAP_CUDA_READ,
            );
            if ok == 0 {
                bail!("gst_video_frame_map with GST_MAP_CUDA failed at frame {frame_idx}");
            }
            let mut vframe = vframe.assume_init();
            let y_p = vframe.data[0] as usize as u64;
            let uv_p = vframe.data[1] as usize as u64;
            let ys = vframe.info.stride[0];
            let uvs = vframe.info.stride[1];
            let w = vframe.info.width;
            let h = vframe.info.height;

            // Launch CUDA NV12->NCHW kernel directly on GstCudaMemory pointers while mapped
            stream
                .launch_builder(&k_nv12)
                .arg(&y_p)
                .arg(&ys)
                .arg(&uv_p)
                .arg(&uvs)
                .arg(&in_ptr)
                .arg(&w)
                .arg(&h)
                .arg(&544i32)
                .arg(&544i32)
                .arg(&0i32)
                .launch(cfg_544)?;

            let _outs = session.run_binding_with_options(&io_binding, &run_opts)?;
            cudarc::driver::result::memcpy_dtoh_async(
                &mut dets_host,
                dets_ptr,
                stream.cu_stream(),
            )?;
            cudarc::driver::result::memcpy_dtoh_async(
                &mut labels_host,
                labels_ptr,
                stream.cu_stream(),
            )?;
            stream.synchronize()?;

            let (_boxes, _scores, classes) =
                postprocess_raw_detections(&dets_host, &labels_host, 1280.0, 720.0, 0.40);

            gstreamer_video::ffi::gst_video_frame_unmap(&mut vframe);
            (y_p, ys, uv_p, uvs, w, h, classes)
        };
        let gpu_elapsed = t_gpu.elapsed().as_secs_f64() * 1000.0;
        if frame_idx == 0 {
            println!(
                "Frame 0 mapped GstCudaMemory: {}x{} Y=0x{:x} (stride {}) UV=0x{:x} (stride {}) colorimetry={:?}",
                w,
                h,
                y_ptr,
                y_stride,
                uv_ptr,
                uv_stride,
                info.colorimetry()
            );
        }

        let oracle_cls = &oracle.cctv_5mp_mkv.frames[frame_idx].pass1.classes;
        let r_crates = classes.iter().filter(|&&c| c == 0 || c == 1).count();
        let o_crates = oracle_cls.iter().filter(|&&c| c == 0 || c == 1).count();
        let r_pkts = classes.len() - r_crates;
        let o_pkts = oracle_cls.len() - o_crates;
        if r_crates == o_crates {
            crate_match += 1;
        }
        if frame_idx == 0 {
            println!(
                "  Frame 0: Rust crates={r_crates} pkts={r_pkts} | Oracle crates={o_crates} pkts={o_pkts}"
            );
        }
        pkt_count_diffs.push((r_pkts as isize - o_pkts as isize).abs());
        pull_ms.push(pull_elapsed);
        gpu_ms.push(gpu_elapsed);
        frame_idx += 1;
    }

    pipeline.set_state(gst::State::Null)?;
    pull_ms.sort_by(|a, b| a.total_cmp(b));
    gpu_ms.sort_by(|a, b| a.total_cmp(b));
    let mean_pkt_diff = if pkt_count_diffs.is_empty() {
        0.0
    } else {
        pkt_count_diffs.iter().sum::<isize>() as f64 / pkt_count_diffs.len() as f64
    };
    let max_pkt_diff = pkt_count_diffs.iter().copied().max().unwrap_or(0);
    println!(
        "5MP NVDEC GstCudaMemory ({} frames): pull p50={:.2}ms | CUDA+TRT p50={:.2}ms p95={:.2}ms",
        frame_idx,
        pull_ms[pull_ms.len() / 2],
        gpu_ms[gpu_ms.len() / 2],
        gpu_ms[(gpu_ms.len() as f64 * 0.95) as usize],
    );
    println!(
        "Pass-1 parity vs 5MP Python OpenCV oracle: crate_count_match={}/{} | pkt_count_diff mean={:.2} max={}",
        crate_match, frame_idx, mean_pkt_diff, max_pkt_diff
    );
    Ok(())
}

fn run_spike_b(root: &Path) -> Result<()> {
    println!(
        "=== SPIKE B: Dynamic Batch TRT FP16 (min=1, opt=2, max=4) for Pass-2 + H-flip TTA ==="
    );
    let ctx = CudaContext::new(0)?;
    let stream = ctx.new_stream()?;
    let env = get_ort_env(root)?;

    let dyn_onnx = root.join("model/dyn_test/rfdetr-nano-544-dyn.onnx");
    let trt_cache = root.join("model/dyn_test/trt_cache");
    std::fs::create_dir_all(&trt_cache)?;

    let t_init = Instant::now();
    let trt = unsafe {
        ep::TensorRT::default()
            .with_device_id(0)
            .with_fp16(true)
            .with_engine_cache(true)
            .with_engine_cache_path(trt_cache.to_string_lossy())
            .with_timing_cache(true)
            .with_timing_cache_path(trt_cache.to_string_lossy())
            .with_profile_min_shapes("input:1x3x544x544")
            .with_profile_opt_shapes("input:2x3x544x544")
            .with_profile_max_shapes("input:4x3x544x544")
            .with_compute_stream(stream.cu_stream() as *mut ())
    };
    let cuda = unsafe {
        ep::CUDA::default()
            .with_device_id(0)
            .with_compute_stream(stream.cu_stream() as *mut ())
    };

    let mut session = Session::builder(env)
        .map_err(|e| anyhow::anyhow!("Session::builder failed: {e}"))?
        .with_intra_threads(1)
        .map_err(|e| anyhow::anyhow!("with_intra_threads failed: {e}"))?
        .with_inter_threads(1)
        .map_err(|e| anyhow::anyhow!("with_inter_threads failed: {e}"))?
        .with_execution_providers([trt.build(), cuda.build()])
        .map_err(|e| anyhow::anyhow!("with_execution_providers failed: {e}"))?
        .commit_from_file(&dyn_onnx)
        .map_err(|e| anyhow::anyhow!("commit_from_file failed: {e}"))?;
    println!(
        "Dynamic Session + TRT init/build time: {:.3}s",
        t_init.elapsed().as_secs_f64()
    );

    let cuda_alloc = Allocator::new(
        &session,
        MemoryInfo::new(
            AllocationDevice::CUDA,
            0,
            AllocatorType::Device,
            MemoryType::Default,
        )?,
    )?;
    let mut run_opts = RunOptions::new()?;
    run_opts.disable_device_sync()?;

    let bench_batch =
        |session: &mut Session, batch: usize, repeat_calls: usize, label: &str| -> Result<()> {
            let input_tensor = Tensor::<f32>::new(&cuda_alloc, [batch, 3, 544, 544])?;
            let mut dets_out = Tensor::<f32>::new(&cuda_alloc, [batch, 300, 4])?;
            let mut labels_out = Tensor::<f32>::new(&cuda_alloc, [batch, 300, 8])?;
            let dets_ptr = dets_out.data_ptr_mut() as usize as u64;
            let labels_ptr = labels_out.data_ptr_mut() as usize as u64;
            let mut dets_host = vec![0.0f32; batch * 300 * 4];
            let mut labels_host = vec![0.0f32; batch * 300 * 8];

            let mut io_binding = session.create_binding()?;
            io_binding.bind_input("input", &input_tensor)?;
            io_binding.bind_output("dets", dets_out)?;
            io_binding.bind_output("labels", labels_out)?;

            for _ in 0..10 {
                for _ in 0..repeat_calls {
                    let _outs = session.run_binding_with_options(&io_binding, &run_opts)?;
                    unsafe {
                        cudarc::driver::result::memcpy_dtoh_async(
                            &mut dets_host,
                            dets_ptr,
                            stream.cu_stream(),
                        )?;
                        cudarc::driver::result::memcpy_dtoh_async(
                            &mut labels_host,
                            labels_ptr,
                            stream.cu_stream(),
                        )?;
                    }
                }
                stream.synchronize()?;
            }

            let mut lat = Vec::with_capacity(100);
            for _ in 0..100 {
                let t0 = Instant::now();
                for _ in 0..repeat_calls {
                    let _outs = session.run_binding_with_options(&io_binding, &run_opts)?;
                    unsafe {
                        cudarc::driver::result::memcpy_dtoh_async(
                            &mut dets_host,
                            dets_ptr,
                            stream.cu_stream(),
                        )?;
                        cudarc::driver::result::memcpy_dtoh_async(
                            &mut labels_host,
                            labels_ptr,
                            stream.cu_stream(),
                        )?;
                    }
                }
                stream.synchronize()?;
                lat.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            lat.sort_by(|a, b| a.total_cmp(b));
            println!(
                "  {label:28}: p50={:.2} ms | p95={:.2} ms ({:.2} ms/img)",
                lat[50],
                lat[95],
                lat[50] / (batch * repeat_calls) as f64,
            );
            Ok(())
        };

    bench_batch(&mut session, 1, 1, "dyn batch=1 (1x call)")?;
    bench_batch(&mut session, 1, 2, "dyn 2x batch=1 (sequential)")?;
    bench_batch(&mut session, 2, 1, "dyn batch=2 (1x call TTA)")?;
    bench_batch(&mut session, 4, 1, "dyn batch=4 (1x call)")?;

    Ok(())
}

fn main() -> Result<()> {
    let root = project_root();
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(|s| s.as_str()).unwrap_or("all");
    if mode == "a" || mode == "all" {
        run_spike_a(&root)?;
    }
    if mode == "b" {
        run_spike_b(&root)?;
    }
    if mode == "c" || mode == "all" {
        run_spike_c(&root)?;
    }
    Ok(())
}
