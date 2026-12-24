use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use aavin_core::{BgrImage, is_crate_class};
use aavin_track::{Detections, postprocess_detections};
use anyhow::{Context, Result, bail};
use cudarc::driver::{CudaContext, CudaSlice, CudaStream, DevicePtr, LaunchConfig, PinnedHostSlice, PushKernelArg};
use ort::environment::Environment;
use ort::ep;
use ort::memory::{AllocationDevice, Allocator, AllocatorType, MemoryInfo, MemoryType};
use ort::session::{IoBinding, RunOptions, Session};
use ort::value::Tensor;

use crate::kernels::CUDA_KERNEL_SRC;
use crate::kernels::CudaKernels;

pub const MODEL_IN_W: usize = 544;
pub const MODEL_IN_H: usize = 544;
pub const NUM_QUERIES: usize = 300;
pub const NUM_CLASSES_TOTAL: usize = 8; // 7 foreground + 1 background slot
pub const NUM_FG_CLASSES: usize = 7;

static ORT_ENV: OnceLock<Environment> = OnceLock::new();

pub fn init_ort_env(ort_lib_path: &Path) -> Result<&'static Environment> {
    if let Some(env) = ORT_ENV.get() {
        return Ok(env);
    }
    if !ort_lib_path.exists() {
        bail!("Missing libonnxruntime at {}", ort_lib_path.display());
    }
    let env = ort::init_from(ort_lib_path)
        .with_context(|| format!("ort::init_from({}) failed", ort_lib_path.display()))?
        .with_name("aavin_vision_rs")
        .build()
        .map_err(|e| anyhow::anyhow!("ORT Environment build failed: {e}"))?;
    let _ = ORT_ENV.set(env);
    Ok(ORT_ENV.get().expect("ORT_ENV initialized"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveProvider {
    TensorRtFp16,
    Cuda,
}

impl ActiveProvider {
    pub fn display_label(self) -> &'static str {
        match self {
            Self::TensorRtFp16 => "TensorRT FP16 (CUDA zero-copy)",
            Self::Cuda => "CUDA EP (FP32)",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Nv12ColorSpec {
    pub full_range: bool,
    pub bt709: bool,
}

impl Default for Nv12ColorSpec {
    fn default() -> Self {
        // Matches OpenCV cv2.VideoCapture default studio-range BT.601 decode on untagged MKV.
        Self {
            full_range: false,
            bt709: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub ort_lib_path: PathBuf,
    pub onnx_path: PathBuf,
    pub trt_cache_dir: PathBuf,
    pub dyn_pass2_onnx: Option<PathBuf>,
    pub dyn_pass2_cache_dir: Option<PathBuf>,
    pub device_id: i32,
}

/// Decode `[300, 4]` boxes + `[300, 8]` logits into pre-NMS xyxy detections, failing cleanly
/// on shape mismatches or any non-finite (`NaN`/`Inf`) coordinate/logit.
pub fn try_decode_raw_slice(
    dets: &[f32],
    labels: &[f32],
    orig_w: f32,
    orig_h: f32,
    query_thresh: f32,
) -> Result<Detections> {
    anyhow::ensure!(
        dets.len() == NUM_QUERIES * 4,
        "invalid dets tensor length {} (expected {})",
        dets.len(),
        NUM_QUERIES * 4
    );
    anyhow::ensure!(
        labels.len() == NUM_QUERIES * NUM_CLASSES_TOTAL,
        "invalid labels tensor length {} (expected {})",
        labels.len(),
        NUM_QUERIES * NUM_CLASSES_TOTAL
    );
    anyhow::ensure!(
        orig_w.is_finite() && orig_w > 0.0 && orig_h.is_finite() && orig_h > 0.0,
        "invalid decode frame dimensions ({orig_w}x{orig_h})"
    );
    if dets.iter().any(|v| !v.is_finite()) || labels.iter().any(|v| !v.is_finite()) {
        anyhow::bail!("Non-finite inference output tensor");
    }
    Ok(decode_raw_slice(dets, labels, orig_w, orig_h, query_thresh))
}

/// Decode `[300, 4]` boxes + `[300, 8]` logits into pre-NMS xyxy detections, skipping
/// any query containing non-finite logits or box coordinates.
pub fn decode_raw_slice(
    dets: &[f32],
    labels: &[f32],
    orig_w: f32,
    orig_h: f32,
    query_thresh: f32,
) -> Detections {
    if dets.len() < NUM_QUERIES * 4
        || labels.len() < NUM_QUERIES * NUM_CLASSES_TOTAL
        || !orig_w.is_finite()
        || !orig_h.is_finite()
        || orig_w <= 0.0
        || orig_h <= 0.0
    {
        return Detections::empty();
    }
    let mut boxes = Vec::new();
    let mut scores = Vec::new();
    let mut classes = Vec::new();

    for q in 0..NUM_QUERIES {
        let l_off = q * NUM_CLASSES_TOTAL;
        if labels[l_off..l_off + NUM_FG_CLASSES]
            .iter()
            .any(|v| !v.is_finite())
        {
            continue;
        }
        let mut best_c = 0i32;
        let mut best_s = 0.0f32;
        for c in 0..NUM_FG_CLASSES {
            let logit = labels[l_off + c].clamp(-88.0, 88.0);
            let s = 1.0 / (1.0 + (-logit).exp());
            if c == 0 || s > best_s {
                best_s = s;
                best_c = c as i32;
            }
        }
        if !best_s.is_finite() || best_s <= query_thresh {
            continue;
        }
        let d_off = q * 4;
        let cx = dets[d_off];
        let cy = dets[d_off + 1];
        let bw = dets[d_off + 2];
        let bh = dets[d_off + 3];
        if !cx.is_finite() || !cy.is_finite() || !bw.is_finite() || !bh.is_finite() {
            continue;
        }
        let x1 = ((cx - bw * 0.5) * orig_w).clamp(0.0, orig_w);
        let y1 = ((cy - bh * 0.5) * orig_h).clamp(0.0, orig_h);
        let x2 = ((cx + bw * 0.5) * orig_w).clamp(0.0, orig_w);
        let y2 = ((cy + bh * 0.5) * orig_h).clamp(0.0, orig_h);
        boxes.push([x1, y1, x2, y2]);
        scores.push(best_s);
        classes.push(best_c);
    }

    Detections {
        boxes,
        scores,
        classes,
    }
}

pub fn filter_raw_packet_detections(raw: Detections, orig_w: f32, orig_h: f32, conf_thresh: f32) -> Detections {
    let max_area = 0.35 * (orig_w * orig_h).max(1.0);
    let mut boxes = Vec::new();
    let mut scores = Vec::new();
    let mut classes = Vec::new();
    for i in 0..raw.len() {
        let cl = raw.classes[i];
        if is_crate_class(cl) {
            continue;
        }
        let b = raw.boxes[i];
        let bw = b[2] - b[0];
        let bh = b[3] - b[1];
        if bw >= 8.0 && bh >= 8.0 && bw * bh <= max_area && raw.scores[i] >= conf_thresh {
            boxes.push(b);
            scores.push(raw.scores[i]);
            classes.push(cl);
        }
    }
    Detections {
        boxes,
        scores,
        classes,
    }
}

pub fn postprocess_with_thresholds(raw: Detections, orig_w: usize, orig_h: usize, conf_thresh: f32) -> Detections {
    if raw.is_empty() {
        return raw;
    }
    let crate_thresh = conf_thresh.min((conf_thresh * 0.72).max(0.28));
    postprocess_detections(&raw.boxes, &raw.scores, &raw.classes, orig_w, orig_h, conf_thresh, crate_thresh)
}

fn create_trt_session(
    env: &Environment,
    onnx_path: &Path,
    trt_cache_dir: &Path,
    device_id: i32,
    stream: &CudaStream,
    dynamic_opt_max: Option<(usize, usize)>,
) -> Result<(Session, ActiveProvider)> {
    std::fs::create_dir_all(trt_cache_dir)?;

    let mut trt = ep::TensorRT::default()
        .with_device_id(device_id)
        .with_fp16(true)
        .with_engine_cache(true)
        .with_engine_cache_path(trt_cache_dir.to_string_lossy())
        .with_timing_cache(true)
        .with_timing_cache_path(trt_cache_dir.to_string_lossy());
    if let Some((opt_b, max_b)) = dynamic_opt_max {
        trt = trt
            .with_profile_min_shapes("input:1x3x544x544")
            .with_profile_opt_shapes(format!("input:{opt_b}x3x544x544"))
            .with_profile_max_shapes(format!("input:{max_b}x3x544x544"));
    }
    let trt = unsafe { trt.with_compute_stream(stream.cu_stream() as *mut ()) };
    let cuda = unsafe {
        ep::CUDA::default()
            .with_device_id(device_id)
            .with_compute_stream(stream.cu_stream() as *mut ())
    };

    // All models use CUDA device buffers. Never advertise an ignored EP registration.
    let build = |providers: Vec<ep::ExecutionProviderDispatch>| {
        Session::builder(env)
            .and_then(|b| b.with_intra_threads(1).map_err(Into::into))
            .and_then(|b| b.with_inter_threads(1).map_err(Into::into))
            .and_then(|b| b.with_execution_providers(providers).map_err(Into::into))
            .and_then(|mut b| b.commit_from_file(onnx_path))
            .map_err(|e| anyhow::anyhow!("{e}"))
    };
    let cuda = cuda.build().error_on_failure();
    match build(vec![trt.build().error_on_failure(), cuda.clone()]) {
        Ok(session) => Ok((session, ActiveProvider::TensorRtFp16)),
        Err(trt_error) => {
            eprintln!("TensorRT session failed, attempting CUDA EP: {trt_error}");
            let session = build(vec![cuda]).context("CUDA execution provider required for device I/O")?;
            Ok((session, ActiveProvider::Cuda))
        }
    }
}

struct BoundIo {
    input_ptr: u64,
    dets_ptr: u64,
    labels_ptr: u64,
    binding: IoBinding,
    dets_host: PinnedHostSlice<f32>,
    labels_host: PinnedHostSlice<f32>,
    _input: Tensor<f32>,
}

impl BoundIo {
    fn run(&mut self, session: &mut Session, opts: &RunOptions, stream: &CudaStream) -> Result<()> {
        let result = (|| -> Result<()> {
            let _outputs = session.run_binding_with_options(&self.binding, opts)
                .map_err(|e| anyhow::anyhow!("ORT binding failed: {e}"))?;
            // The binding owns both CUDA tensors. Their shapes exactly match
            // the pinned destinations allocated in new().
            unsafe {
                cudarc::driver::result::memcpy_dtoh_async(
                    self.dets_host.as_mut_slice()?, self.dets_ptr, stream.cu_stream(),
                )?;
                cudarc::driver::result::memcpy_dtoh_async(
                    self.labels_host.as_mut_slice()?, self.labels_ptr, stream.cu_stream(),
                )?;
            }
            Ok(())
        })();
        // Also drain preprocessing and any first copy if ORT or the second
        // transfer fails, before the caller releases its NVDEC sample.
        stream.synchronize()?;
        result
    }

    fn host_output(ctx: &Arc<CudaContext>, len: usize) -> Result<PinnedHostSlice<f32>> {
        // CPU reads logits directly, so use cacheable memory. Initialize the
        // allocation before exposing any slice of f32 to Rust or the DMA API.
        unsafe {
            let mut host = ctx.alloc_pinned_with_flags::<f32>(len, 0)?;
            host.as_mut_ptr()?.write_bytes(0, len);
            Ok(host)
        }
    }

    fn new(ctx: &Arc<CudaContext>, session: &Session, cuda_alloc: &Allocator, batch: usize) -> Result<Self> {
        let mut input = Tensor::<f32>::new(cuda_alloc, [batch, 3, MODEL_IN_H, MODEL_IN_W])
            .map_err(|e| anyhow::anyhow!("alloc CUDA input batch={batch}: {e}"))?;
        let input_ptr = input.data_ptr_mut() as usize as u64;

        let mut dets = Tensor::<f32>::new(cuda_alloc, [batch, NUM_QUERIES, 4])
            .map_err(|e| anyhow::anyhow!("alloc CUDA dets batch={batch}: {e}"))?;
        let dets_ptr = dets.data_ptr_mut() as usize as u64;

        let mut labels = Tensor::<f32>::new(cuda_alloc, [batch, NUM_QUERIES, NUM_CLASSES_TOTAL])
            .map_err(|e| anyhow::anyhow!("alloc CUDA labels batch={batch}: {e}"))?;
        let labels_ptr = labels.data_ptr_mut() as usize as u64;

        let mut binding = session
            .create_binding()
            .map_err(|e| anyhow::anyhow!("create_binding: {e}"))?;
        binding
            .bind_input("input", &input)
            .map_err(|e| anyhow::anyhow!("bind_input: {e}"))?;
        binding
            .bind_output("dets", dets)
            .map_err(|e| anyhow::anyhow!("bind_output dets: {e}"))?;
        binding
            .bind_output("labels", labels)
            .map_err(|e| anyhow::anyhow!("bind_output labels: {e}"))?;

        Ok(Self {
            input_ptr,
            dets_ptr,
            labels_ptr,
            binding,
            dets_host: Self::host_output(ctx, batch * NUM_QUERIES * 4)?,
            labels_host: Self::host_output(ctx, batch * NUM_QUERIES * NUM_CLASSES_TOTAL)?,
            _input: input,
        })
    }
}

pub struct InferenceEngine {
    // Drop bindings before their sessions and keep the borrowed ORT
    // compute stream alive until all device resources are released.
    pass1_io: BoundIo,
    pass2_io_b2: Option<BoundIo>,
    pass1_session: Session,
    pass2_session: Option<Session>,
    pub kernels: CudaKernels,
    pub provider: ActiveProvider,
    run_opts: RunOptions,
    dev_bgr_stage: Option<CudaSlice<u8>>,
    dev_bgr_out: Option<CudaSlice<u8>>,
    last_nv12_work_bgr: Option<(usize, usize)>,
    dev_gray_160: CudaSlice<u8>,
    pub stream: Arc<CudaStream>,
    pub ctx: Arc<CudaContext>,
}

impl InferenceEngine {
    pub fn new(cfg: &EngineConfig) -> Result<Self> {
        let _ = CUDA_KERNEL_SRC;
        let ctx = CudaContext::new(cfg.device_id as usize).context("CudaContext::new failed")?;
        let stream = ctx.new_stream().context("ctx.new_stream failed")?;
        let kernels = CudaKernels::load_or_compile(&ctx, Some(&cfg.trt_cache_dir))?;
        let env = init_ort_env(&cfg.ort_lib_path)?;

        let (pass1_session, provider) = create_trt_session(
            env,
            &cfg.onnx_path,
            &cfg.trt_cache_dir,
            cfg.device_id,
            &stream,
            None,
        )?;
        let cuda_alloc = Allocator::new(
            &pass1_session,
            MemoryInfo::new(
                AllocationDevice::CUDA,
                cfg.device_id,
                AllocatorType::Device,
                MemoryType::Default,
            )
            .map_err(|e| anyhow::anyhow!("{e}"))?,
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        let pass1_io = BoundIo::new(&ctx, &pass1_session, &cuda_alloc, 1)?;

        let mut pass2_session = None;
        let mut pass2_io_b2 = None;
        if let Some(dyn_path) = &cfg.dyn_pass2_onnx {
            if dyn_path.exists() {
                let p2_cache = cfg
                    .dyn_pass2_cache_dir
                    .as_deref()
                    .unwrap_or(cfg.trt_cache_dir.as_path());
                let init_b2 = (|| -> Result<(Session, BoundIo)> {
                    let (s2, _p2) = create_trt_session(
                        env,
                        dyn_path,
                        p2_cache,
                        cfg.device_id,
                        &stream,
                        Some((2, 2)),
                    )?;
                    let alloc2 = Allocator::new(
                        &s2,
                        MemoryInfo::new(
                            AllocationDevice::CUDA,
                            cfg.device_id,
                            AllocatorType::Device,
                            MemoryType::Default,
                        )
                        .map_err(|e| anyhow::anyhow!("{e}"))?,
                    )
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                    let io2 = BoundIo::new(&ctx, &s2, &alloc2, 2)?;
                    Ok((s2, io2))
                })();
                match init_b2 {
                    Ok((s2, io2)) => {
                        pass2_session = Some(s2);
                        pass2_io_b2 = Some(io2);
                    }
                    Err(e) => {
                        eprintln!(
                            "[WARN] Dynamic batch=2 TTA session init failed for {}; falling back to sequential batch=1 TTA: {e:#}",
                            dyn_path.display()
                        );
                    }
                }
            } else {
                eprintln!(
                    "[WARN] Dynamic batch=2 TTA model not found at {}; falling back to sequential batch=1 TTA",
                    dyn_path.display()
                );
            }
        }

        let mut run_opts = RunOptions::new().map_err(|e| anyhow::anyhow!("{e}"))?;
        run_opts
            .disable_device_sync()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let dev_gray_160 = stream.alloc_zeros::<u8>(160 * 120)?;

        Ok(Self {
            ctx,
            stream,
            kernels,
            provider,
            pass1_session,
            pass1_io,
            pass2_session,
            pass2_io_b2,
            run_opts,
            dev_bgr_stage: None,
            dev_bgr_out: None,
            last_nv12_work_bgr: None,
            dev_gray_160,
        })
    }

    pub fn has_batched_tta(&self) -> bool {
        self.pass2_session.is_some() && self.pass2_io_b2.is_some()
    }

    fn ensure_dev_bgr_out(&mut self, needed: usize) -> Result<u64> {
        let realloc = self
            .dev_bgr_out
            .as_ref()
            .map(|b| b.len() < needed)
            .unwrap_or(true);
        if realloc {
            self.dev_bgr_out = Some(self.stream.alloc_zeros::<u8>(needed)?);
        }
        let (ptr, _guard) = self.dev_bgr_out.as_ref().unwrap().device_ptr(&self.stream);
        Ok(ptr)
    }

    fn upload_bgr_staged(&mut self, frame: &BgrImage) -> Result<u64> {
        self.last_nv12_work_bgr = None;
        let needed = frame.data.len();
        anyhow::ensure!(frame.width > 0 && frame.height > 0 && needed <= i32::MAX as usize
            && frame.width.checked_mul(frame.height).and_then(|v| v.checked_mul(3)) == Some(needed),
            "invalid packed BGR dimensions");
        let realloc = self
            .dev_bgr_stage
            .as_ref()
            .map(|b| b.len() < needed)
            .unwrap_or(true);
        if realloc {
            self.dev_bgr_stage = Some(self.stream.alloc_zeros::<u8>(needed)?);
        }
        let buf = self.dev_bgr_stage.as_mut().unwrap();
        let slice = &mut buf.slice_mut(0..needed);
        self.stream.memcpy_htod(&frame.data, slice)?;
        let (ptr, _guard) = buf.device_ptr(&self.stream);
        Ok(ptr)
    }

    fn launch_cfg_2d(w: usize, h: usize) -> LaunchConfig {
        LaunchConfig {
            grid_dim: ((w as u32).div_ceil(16), (h as u32).div_ceil(16), 1),
            block_dim: (16, 16, 1),
            shared_mem_bytes: 0,
        }
    }

    fn run_pass1_bound(&mut self) -> Result<()> {
        self.pass1_io.run(&mut self.pass1_session, &self.run_opts, &self.stream)
    }

    fn run_pass2_b2_bound(&mut self) -> Result<()> {
        let session = self.pass2_session.as_mut().context("batched pass2 session not loaded")?;
        self.pass2_io_b2.as_mut().context("batched pass2 io not loaded")?
            .run(session, &self.run_opts, &self.stream)
    }

    fn launch_bgr_crop_kernel(
        &self,
        src_ptr: u64,
        out_ptr: u64,
        src_w: i32,
        src_h: i32,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        flip_mode: i32,
        allow_area: bool,
    ) -> Result<()> {
        anyhow::ensure!(src_w > 0 && src_h > 0 && crop_w > 0 && crop_h > 0, "invalid BGR crop dimensions");
        let use_area = allow_area && crop_w > MODEL_IN_W as i32 && crop_h > MODEL_IN_H as i32;
        let func = if use_area {
            &self.kernels.bgr_crop_resize_area_nchw_norm
        } else {
            &self.kernels.bgr_crop_resize_nchw_norm
        };
        let cfg = Self::launch_cfg_2d(MODEL_IN_W, MODEL_IN_H);
        unsafe {
            self.stream
                .launch_builder(func)
                .arg(&src_ptr)
                .arg(&out_ptr)
                .arg(&src_w)
                .arg(&src_h)
                .arg(&crop_x1)
                .arg(&crop_y1)
                .arg(&crop_w)
                .arg(&crop_h)
                .arg(&(MODEL_IN_W as i32))
                .arg(&(MODEL_IN_H as i32))
                .arg(&flip_mode)
                .launch(cfg)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn launch_nv12_crop_kernel(
        &self,
        y_ptr: u64,
        y_stride: i32,
        uv_ptr: u64,
        uv_stride: i32,
        out_ptr: u64,
        src_w: i32,
        src_h: i32,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        color: Nv12ColorSpec,
        flip_mode: i32,
        allow_area: bool,
    ) -> Result<()> {
        anyhow::ensure!(src_w >= 2 && src_h >= 2 && crop_w > 0 && crop_h > 0, "invalid NV12 crop dimensions");
        let use_area = allow_area && crop_w > MODEL_IN_W as i32 && crop_h > MODEL_IN_H as i32;
        let func = if use_area {
            &self.kernels.nv12_crop_area_nchw_norm
        } else {
            &self.kernels.nv12_crop_resize_nchw_norm
        };
        let cfg = Self::launch_cfg_2d(MODEL_IN_W, MODEL_IN_H);
        unsafe {
            self.stream
                .launch_builder(func)
                .arg(&y_ptr)
                .arg(&y_stride)
                .arg(&uv_ptr)
                .arg(&uv_stride)
                .arg(&out_ptr)
                .arg(&src_w)
                .arg(&src_h)
                .arg(&crop_x1)
                .arg(&crop_y1)
                .arg(&crop_w)
                .arg(&crop_h)
                .arg(&(MODEL_IN_W as i32))
                .arg(&(MODEL_IN_H as i32))
                .arg(&(if color.full_range { 1i32 } else { 0i32 }))
                .arg(&(if color.bt709 { 1i32 } else { 0i32 }))
                .arg(&flip_mode)
                .launch(cfg)?;
        }
        Ok(())
    }

    fn decode_pass1_crop(&self, conf_thresh: f32) -> Result<Detections> {
        let raw = try_decode_raw_slice(
            self.pass1_io.dets_host.as_slice()?,
            self.pass1_io.labels_host.as_slice()?,
            MODEL_IN_W as f32,
            MODEL_IN_H as f32,
            conf_thresh,
        )?;
        Ok(filter_raw_packet_detections(
            raw,
            MODEL_IN_W as f32,
            MODEL_IN_H as f32,
            conf_thresh,
        ))
    }

    fn decode_pass2_b2_pair(&self, conf_thresh: f32) -> Result<(Detections, Detections)> {
        let io2 = self.pass2_io_b2.as_ref().context("batched pass2 io not loaded")?;
        let d_stride = NUM_QUERIES * 4;
        let l_stride = NUM_QUERIES * NUM_CLASSES_TOTAL;
        let orig = filter_raw_packet_detections(
            try_decode_raw_slice(
                &io2.dets_host.as_slice()?[..d_stride],
                &io2.labels_host.as_slice()?[..l_stride],
                MODEL_IN_W as f32,
                MODEL_IN_H as f32,
                conf_thresh,
            )?,
            MODEL_IN_W as f32,
            MODEL_IN_H as f32,
            conf_thresh,
        );
        let flip = filter_raw_packet_detections(
            try_decode_raw_slice(
                &io2.dets_host.as_slice()?[d_stride..],
                &io2.labels_host.as_slice()?[l_stride..],
                MODEL_IN_W as f32,
                MODEL_IN_H as f32,
                conf_thresh,
            )?,
            MODEL_IN_W as f32,
            MODEL_IN_H as f32,
            conf_thresh,
        );
        Ok((orig, flip))
    }

    pub fn predict_bgr_crop_raw(
        &mut self,
        frame: &BgrImage,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        conf_thresh: f32,
    ) -> Result<Detections> {
        let src_ptr = self.upload_bgr_staged(frame)?;
        let out_ptr = self.pass1_io.input_ptr;
        self.launch_bgr_crop_kernel(
            src_ptr,
            out_ptr,
            frame.width as i32,
            frame.height as i32,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            0,
            true,
        )?;
        self.run_pass1_bound()?;
        self.decode_pass1_crop(conf_thresh)
    }

    /// Run Pass-2 H-flip crop prediction directly on GPU after crop resizing.
    pub fn predict_bgr_crop_flipped_raw(
        &mut self,
        frame: &BgrImage,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        conf_thresh: f32,
    ) -> Result<Detections> {
        let src_ptr = self.upload_bgr_staged(frame)?;
        let out_ptr = self.pass1_io.input_ptr;
        self.launch_bgr_crop_kernel(
            src_ptr,
            out_ptr,
            frame.width as i32,
            frame.height as i32,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            2,
            true,
        )?;
        self.run_pass1_bound()?;
        self.decode_pass1_crop(conf_thresh)
    }

    /// Run Pass-2 orig + H-flip TTA in ONE batched `batch=2` TensorRT call when configured,
    /// otherwise falls back to two sequential `batch=1` calls on `pass1_session` from one upload.
    pub fn predict_bgr_crop_tta_pair_raw(
        &mut self,
        frame: &BgrImage,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        conf_thresh: f32,
    ) -> Result<(Detections, Detections)> {
        let src_ptr = self.upload_bgr_staged(frame)?;
        if self.has_batched_tta() {
            let out_ptr = self.pass2_io_b2.as_ref().unwrap().input_ptr;
            self.launch_bgr_crop_kernel(
                src_ptr,
                out_ptr,
                frame.width as i32,
                frame.height as i32,
                crop_x1,
                crop_y1,
                crop_w,
                crop_h,
                1,
                true,
            )?;
            self.run_pass2_b2_bound()?;
            return self.decode_pass2_b2_pair(conf_thresh);
        }

        let out_ptr = self.pass1_io.input_ptr;
        self.launch_bgr_crop_kernel(
            src_ptr,
            out_ptr,
            frame.width as i32,
            frame.height as i32,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            0,
            true,
        )?;
        self.run_pass1_bound()?;
        let orig = self.decode_pass1_crop(conf_thresh)?;

        self.launch_bgr_crop_kernel(
            src_ptr,
            out_ptr,
            frame.width as i32,
            frame.height as i32,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            2,
            true,
        )?;
        self.run_pass1_bound()?;
        let flip = self.decode_pass1_crop(conf_thresh)?;
        Ok((orig, flip))
    }

    pub fn predict_bgr(&mut self, frame: &BgrImage, conf_thresh: f32) -> Result<Detections> {
        let crate_thresh = conf_thresh.min((conf_thresh * 0.72).max(0.28));
        let query_thresh = conf_thresh.min(crate_thresh);
        let src_ptr = self.upload_bgr_staged(frame)?;
        let out_ptr = self.pass1_io.input_ptr;
        self.launch_bgr_crop_kernel(
            src_ptr,
            out_ptr,
            frame.width as i32,
            frame.height as i32,
            0,
            0,
            frame.width as i32,
            frame.height as i32,
            0,
            false,
        )?;
        self.run_pass1_bound()?;
        let raw = try_decode_raw_slice(
            self.pass1_io.dets_host.as_slice()?,
            self.pass1_io.labels_host.as_slice()?,
            frame.width as f32,
            frame.height as f32,
            query_thresh,
        )?;
        Ok(postprocess_with_thresholds(raw, frame.width, frame.height, conf_thresh))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn predict_nv12_device(
        &mut self,
        y_ptr: u64,
        y_stride: i32,
        uv_ptr: u64,
        uv_stride: i32,
        src_w: i32,
        src_h: i32,
        out_w: usize,
        out_h: usize,
        color: Nv12ColorSpec,
        conf_thresh: f32,
    ) -> Result<Detections> {
        self.last_nv12_work_bgr = None;
        anyhow::ensure!(src_w >= 2 && src_h >= 2 && out_w >= 2 && out_h >= 2, "invalid NV12 frame dimensions");
        let crate_thresh = conf_thresh.min((conf_thresh * 0.72).max(0.28));
        let query_thresh = conf_thresh.min(crate_thresh);
        let out_ptr = self.pass1_io.input_ptr;

        if src_w > out_w as i32 && src_h > out_h as i32 {
            // Downscale oversized NV12 frames (e.g. 5MP -> 1280x720) with INTER_AREA into
            // reusable GPU working memory before bilinear 544x544 Pass-1 inference.
            let needed = out_w.checked_mul(out_h).and_then(|n| n.checked_mul(3))
                .filter(|&n| n > 0 && n <= i32::MAX as usize).context("invalid work BGR dimensions")?;
            let work_bgr_ptr = self.ensure_dev_bgr_out(needed)?;
            let cfg_work = Self::launch_cfg_2d(out_w, out_h);
            unsafe {
                self.stream
                    .launch_builder(&self.kernels.nv12_area_crop_to_bgr_u8)
                    .arg(&y_ptr)
                    .arg(&y_stride)
                    .arg(&uv_ptr)
                    .arg(&uv_stride)
                    .arg(&work_bgr_ptr)
                    .arg(&src_w)
                    .arg(&src_h)
                    .arg(&0i32)
                    .arg(&0i32)
                    .arg(&src_w)
                    .arg(&src_h)
                    .arg(&(out_w as i32))
                    .arg(&(out_h as i32))
                    .arg(&(if color.full_range { 1i32 } else { 0i32 }))
                    .arg(&(if color.bt709 { 1i32 } else { 0i32 }))
                    .launch(cfg_work)?;
            }
            self.launch_bgr_crop_kernel(
                work_bgr_ptr,
                out_ptr,
                out_w as i32,
                out_h as i32,
                0,
                0,
                out_w as i32,
                out_h as i32,
                0,
                false,
            )?;
            self.run_pass1_bound()?;
            self.last_nv12_work_bgr = Some((out_w, out_h));
        } else {
            self.launch_nv12_crop_kernel(
                y_ptr,
                y_stride,
                uv_ptr,
                uv_stride,
                out_ptr,
                src_w,
                src_h,
                0,
                0,
                src_w,
                src_h,
                color,
                0,
                false,
            )?;
            self.run_pass1_bound()?;
        }

        let raw = try_decode_raw_slice(
            self.pass1_io.dets_host.as_slice()?,
            self.pass1_io.labels_host.as_slice()?,
            out_w as f32,
            out_h as f32,
            query_thresh,
        )?;
        Ok(postprocess_with_thresholds(raw, out_w, out_h, conf_thresh))
    }

    /// Consume the working-resolution BGR image already generated on GPU during the immediately
    /// preceding `predict_nv12_device` call, avoiding a redundant NV12->BGR kernel launch.
    pub fn take_nv12_work_bgr(&mut self, dst_w: usize, dst_h: usize) -> Result<Option<BgrImage>> {
        let Some((w, h)) = self.last_nv12_work_bgr.take() else {
            return Ok(None);
        };
        if (w, h) != (dst_w, dst_h) {
            return Ok(None);
        }
        let needed = w.checked_mul(h).and_then(|n| n.checked_mul(3))
            .context("invalid work BGR dimensions")?;
        let buf = self.dev_bgr_out.as_ref().context("missing work BGR buffer")?;
        anyhow::ensure!(buf.len() >= needed, "work BGR buffer smaller than expected");
        let (out_ptr, _guard) = buf.device_ptr(&self.stream);
        let mut host = vec![0u8; needed];
        unsafe {
            cudarc::driver::result::memcpy_dtoh_async(&mut host, out_ptr, self.stream.cu_stream())?;
        }
        self.stream.synchronize()?;
        Ok(Some(BgrImage {
            width: w,
            height: h,
            data: host,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn predict_nv12_crop_raw(
        &mut self,
        y_ptr: u64,
        y_stride: i32,
        uv_ptr: u64,
        uv_stride: i32,
        src_w: i32,
        src_h: i32,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        color: Nv12ColorSpec,
        conf_thresh: f32,
    ) -> Result<Detections> {
        let out_ptr = self.pass1_io.input_ptr;
        self.launch_nv12_crop_kernel(
            y_ptr,
            y_stride,
            uv_ptr,
            uv_stride,
            out_ptr,
            src_w,
            src_h,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            color,
            0,
            true,
        )?;
        self.run_pass1_bound()?;
        self.decode_pass1_crop(conf_thresh)
    }

    /// Run Pass-2 H-flip crop prediction directly from NV12 CUDA memory after crop resizing.
    #[allow(clippy::too_many_arguments)]
    pub fn predict_nv12_crop_flipped_raw(
        &mut self,
        y_ptr: u64,
        y_stride: i32,
        uv_ptr: u64,
        uv_stride: i32,
        src_w: i32,
        src_h: i32,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        color: Nv12ColorSpec,
        conf_thresh: f32,
    ) -> Result<Detections> {
        let out_ptr = self.pass1_io.input_ptr;
        self.launch_nv12_crop_kernel(
            y_ptr,
            y_stride,
            uv_ptr,
            uv_stride,
            out_ptr,
            src_w,
            src_h,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            color,
            2,
            true,
        )?;
        self.run_pass1_bound()?;
        self.decode_pass1_crop(conf_thresh)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn predict_nv12_crop_tta_pair_raw(
        &mut self,
        y_ptr: u64,
        y_stride: i32,
        uv_ptr: u64,
        uv_stride: i32,
        src_w: i32,
        src_h: i32,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        color: Nv12ColorSpec,
        conf_thresh: f32,
    ) -> Result<(Detections, Detections)> {
        if self.has_batched_tta() {
            let out_ptr = self.pass2_io_b2.as_ref().unwrap().input_ptr;
            self.launch_nv12_crop_kernel(
                y_ptr,
                y_stride,
                uv_ptr,
                uv_stride,
                out_ptr,
                src_w,
                src_h,
                crop_x1,
                crop_y1,
                crop_w,
                crop_h,
                color,
                1,
                true,
            )?;
            self.run_pass2_b2_bound()?;
            return self.decode_pass2_b2_pair(conf_thresh);
        }
        let orig = self.predict_nv12_crop_raw(
            y_ptr, y_stride, uv_ptr, uv_stride, src_w, src_h, crop_x1, crop_y1, crop_w, crop_h,
            color, conf_thresh,
        )?;
        let flip = self.predict_nv12_crop_flipped_raw(
            y_ptr, y_stride, uv_ptr, uv_stride, src_w, src_h, crop_x1, crop_y1, crop_w, crop_h,
            color, conf_thresh,
        )?;
        Ok((orig, flip))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn extract_nv12_bgr_crop(
        &mut self,
        y_ptr: u64,
        y_stride: i32,
        uv_ptr: u64,
        uv_stride: i32,
        src_w: i32,
        src_h: i32,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        dst_w: usize,
        dst_h: usize,
        color: Nv12ColorSpec,
    ) -> Result<BgrImage> {
        self.last_nv12_work_bgr = None;
        anyhow::ensure!(crop_w > 0 && crop_h > 0, "invalid NV12 BGR crop dimensions");
        let needed = dst_w.checked_mul(dst_h).and_then(|n| n.checked_mul(3))
            .filter(|&n| n > 0 && n <= i32::MAX as usize).context("invalid BGR output dimensions")?;
        let out_ptr = self.ensure_dev_bgr_out(needed)?;
        let func = if crop_w > dst_w as i32 && crop_h > dst_h as i32 {
            &self.kernels.nv12_area_crop_to_bgr_u8
        } else {
            &self.kernels.nv12_to_bgr_resize_u8
        };
        let cfg = Self::launch_cfg_2d(dst_w, dst_h);
        unsafe {
            self.stream
                .launch_builder(func)
                .arg(&y_ptr)
                .arg(&y_stride)
                .arg(&uv_ptr)
                .arg(&uv_stride)
                .arg(&out_ptr)
                .arg(&src_w)
                .arg(&src_h)
                .arg(&crop_x1)
                .arg(&crop_y1)
                .arg(&crop_w)
                .arg(&crop_h)
                .arg(&(dst_w as i32))
                .arg(&(dst_h as i32))
                .arg(&(if color.full_range { 1i32 } else { 0i32 }))
                .arg(&(if color.bt709 { 1i32 } else { 0i32 }))
                .launch(cfg)?;
        }
        let mut host = vec![0u8; needed];
        unsafe {
            cudarc::driver::result::memcpy_dtoh_async(&mut host, out_ptr, self.stream.cu_stream())?;
        }
        self.stream.synchronize()?;
        Ok(BgrImage {
            width: dst_w,
            height: dst_h,
            data: host,
        })
    }

    pub fn extract_nv12_motion_gray_160x120(
        &mut self,
        y_ptr: u64,
        y_stride: i32,
        src_w: i32,
        src_h: i32,
        full_range: bool,
    ) -> Result<Vec<u8>> {
        let roi_x0 = (src_w as f64 * 0.2) as i32;
        let roi_y0 = (src_h as f64 * 0.2) as i32;
        let roi_w = ((src_w as f64 * 0.8) as i32 - roi_x0).max(1);
        let roi_h = ((src_h as f64 * 0.8) as i32 - roi_y0).max(1);
        let (out_ptr, _guard) = self.dev_gray_160.device_ptr(&self.stream);
        let cfg = Self::launch_cfg_2d(160, 120);
        unsafe {
            self.stream
                .launch_builder(&self.kernels.nv12_to_gray_area_u8)
                .arg(&y_ptr)
                .arg(&y_stride)
                .arg(&out_ptr)
                .arg(&src_w)
                .arg(&src_h)
                .arg(&roi_x0)
                .arg(&roi_y0)
                .arg(&roi_w)
                .arg(&roi_h)
                .arg(&160i32)
                .arg(&120i32)
                .arg(&(if full_range { 1i32 } else { 0i32 }))
                .launch(cfg)?;
        }
        let mut gray = vec![0u8; 160 * 120];
        unsafe {
            cudarc::driver::result::memcpy_dtoh_async(&mut gray, out_ptr, self.stream.cu_stream())?;
        }
        self.stream.synchronize()?;
        Ok(gray)
    }
}
