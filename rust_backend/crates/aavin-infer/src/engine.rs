use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use aavin_core::{BgrImage, is_crate_class};
use aavin_track::{Detections, postprocess_detections};
use anyhow::{Context, Result, bail};
use cudarc::driver::{CudaContext, CudaSlice, CudaStream, DevicePtr, LaunchConfig, PushKernelArg};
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
    Cpu,
}

impl ActiveProvider {
    pub fn display_label(self) -> &'static str {
        match self {
            Self::TensorRtFp16 => "TensorRT FP16 (CUDA zero-copy)",
            Self::Cuda => "CUDA EP (FP32)",
            Self::Cpu => "CPU EP",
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

/// Decode `[300, 4]` boxes + `[300, 8]` logits into pre-NMS xyxy detections.
pub fn decode_raw_slice(
    dets: &[f32],
    labels: &[f32],
    orig_w: f32,
    orig_h: f32,
    query_thresh: f32,
) -> Detections {
    let mut boxes = Vec::new();
    let mut scores = Vec::new();
    let mut classes = Vec::new();

    for q in 0..NUM_QUERIES {
        let l_off = q * NUM_CLASSES_TOTAL;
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
        if best_s <= query_thresh {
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

    // Attempt TensorRT FP16 -> CUDA -> CPU fallback
    if let Ok(sess) = Session::builder(env)
        .map_err(|e| anyhow::anyhow!("{e}"))
        .and_then(|b| b.with_intra_threads(1).map_err(|e| anyhow::anyhow!("{e}")))
        .and_then(|b| b.with_inter_threads(1).map_err(|e| anyhow::anyhow!("{e}")))
        .and_then(|b| b.with_execution_providers([trt.build(), cuda.clone().build()]).map_err(|e| anyhow::anyhow!("{e}")))
        .and_then(|mut b| b.commit_from_file(onnx_path).map_err(|e| anyhow::anyhow!("{e}")))
    {
        return Ok((sess, ActiveProvider::TensorRtFp16));
    }

    if let Ok(sess) = Session::builder(env)
        .map_err(|e| anyhow::anyhow!("{e}"))
        .and_then(|b| b.with_intra_threads(1).map_err(|e| anyhow::anyhow!("{e}")))
        .and_then(|b| b.with_inter_threads(1).map_err(|e| anyhow::anyhow!("{e}")))
        .and_then(|b| b.with_execution_providers([cuda.build()]).map_err(|e| anyhow::anyhow!("{e}")))
        .and_then(|mut b| b.commit_from_file(onnx_path).map_err(|e| anyhow::anyhow!("{e}")))
    {
        return Ok((sess, ActiveProvider::Cuda));
    }

    let sess = Session::builder(env)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .with_intra_threads(2)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .with_inter_threads(1)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .commit_from_file(onnx_path)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((sess, ActiveProvider::Cpu))
}

struct BoundIo {
    input_ptr: u64,
    dets_ptr: u64,
    labels_ptr: u64,
    binding: IoBinding,
    dets_host: Vec<f32>,
    labels_host: Vec<f32>,
    _input: Tensor<f32>,
}

impl BoundIo {
    fn new(session: &Session, cuda_alloc: &Allocator, batch: usize) -> Result<Self> {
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
            dets_host: vec![0.0f32; batch * NUM_QUERIES * 4],
            labels_host: vec![0.0f32; batch * NUM_QUERIES * NUM_CLASSES_TOTAL],
            _input: input,
        })
    }
}

pub struct InferenceEngine {
    pub ctx: Arc<CudaContext>,
    pub stream: Arc<CudaStream>,
    pub kernels: CudaKernels,
    pub provider: ActiveProvider,
    pass1_session: Session,
    pass1_io: BoundIo,
    pass2_session: Option<Session>,
    pass2_io_b2: Option<BoundIo>,
    run_opts: RunOptions,
    dev_bgr_stage: Option<CudaSlice<u8>>,
    dev_bgr_out: Option<CudaSlice<u8>>,
    dev_gray_160: CudaSlice<u8>,
    _dummy_src_keep: usize,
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
        let pass1_io = BoundIo::new(&pass1_session, &cuda_alloc, 1)?;

        let mut pass2_session = None;
        let mut pass2_io_b2 = None;
        if let Some(dyn_path) = &cfg.dyn_pass2_onnx
            && dyn_path.exists()
        {
            let p2_cache = cfg
                .dyn_pass2_cache_dir
                .as_deref()
                .unwrap_or(cfg.trt_cache_dir.as_path());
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
            let io2 = BoundIo::new(&s2, &alloc2, 2)?;
            pass2_session = Some(s2);
            pass2_io_b2 = Some(io2);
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
            dev_gray_160,
            _dummy_src_keep: 0,
        })
    }

    pub fn has_batched_tta(&self) -> bool {
        self.pass2_session.is_some() && self.pass2_io_b2.is_some()
    }

    fn upload_bgr_staged(&mut self, frame: &BgrImage) -> Result<u64> {
        let needed = frame.data.len();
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
        let _outs = self
            .pass1_session
            .run_binding_with_options(&self.pass1_io.binding, &self.run_opts)
            .map_err(|e| anyhow::anyhow!("pass1 run_binding: {e}"))?;
        unsafe {
            cudarc::driver::result::memcpy_dtoh_async(
                &mut self.pass1_io.dets_host,
                self.pass1_io.dets_ptr,
                self.stream.cu_stream(),
            )?;
            cudarc::driver::result::memcpy_dtoh_async(
                &mut self.pass1_io.labels_host,
                self.pass1_io.labels_ptr,
                self.stream.cu_stream(),
            )?;
        }
        self.stream.synchronize()?;
        Ok(())
    }

    fn run_pass2_b2_bound(&mut self) -> Result<()> {
        let s2 = self
            .pass2_session
            .as_mut()
            .context("batched pass2 session not loaded")?;
        let io2 = self
            .pass2_io_b2
            .as_mut()
            .context("batched pass2 io not loaded")?;
        let _outs = s2
            .run_binding_with_options(&io2.binding, &self.run_opts)
            .map_err(|e| anyhow::anyhow!("pass2 b2 run_binding: {e}"))?;
        unsafe {
            cudarc::driver::result::memcpy_dtoh_async(
                &mut io2.dets_host,
                io2.dets_ptr,
                self.stream.cu_stream(),
            )?;
            cudarc::driver::result::memcpy_dtoh_async(
                &mut io2.labels_host,
                io2.labels_ptr,
                self.stream.cu_stream(),
            )?;
        }
        self.stream.synchronize()?;
        Ok(())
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
        let cfg = Self::launch_cfg_2d(MODEL_IN_W, MODEL_IN_H);
        unsafe {
            self.stream
                .launch_builder(&self.kernels.bgr_crop_resize_nchw_norm)
                .arg(&src_ptr)
                .arg(&out_ptr)
                .arg(&(frame.width as i32))
                .arg(&(frame.height as i32))
                .arg(&crop_x1)
                .arg(&crop_y1)
                .arg(&crop_w)
                .arg(&crop_h)
                .arg(&(MODEL_IN_W as i32))
                .arg(&(MODEL_IN_H as i32))
                .arg(&0i32)
                .launch(cfg)?;
        }
        self.run_pass1_bound()?;
        let raw = decode_raw_slice(
            &self.pass1_io.dets_host,
            &self.pass1_io.labels_host,
            MODEL_IN_W as f32,
            MODEL_IN_H as f32,
            conf_thresh,
        );
        Ok(filter_raw_packet_detections(
            raw,
            MODEL_IN_W as f32,
            MODEL_IN_H as f32,
            conf_thresh,
        ))
    }

    /// Run Pass-2 orig + H-flip TTA in ONE batched `batch=2` TensorRT call when configured,
    /// otherwise falls back to two sequential `batch=1` calls on `pass1_session`.
    pub fn predict_bgr_crop_tta_pair_raw(
        &mut self,
        frame: &BgrImage,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        conf_thresh: f32,
    ) -> Result<(Detections, Detections)> {
        if self.has_batched_tta() {
            let src_ptr = self.upload_bgr_staged(frame)?;
            let out_ptr = self.pass2_io_b2.as_ref().unwrap().input_ptr;
            let cfg = Self::launch_cfg_2d(MODEL_IN_W, MODEL_IN_H);
            unsafe {
                self.stream
                    .launch_builder(&self.kernels.bgr_crop_resize_nchw_norm)
                    .arg(&src_ptr)
                    .arg(&out_ptr)
                    .arg(&(frame.width as i32))
                    .arg(&(frame.height as i32))
                    .arg(&crop_x1)
                    .arg(&crop_y1)
                    .arg(&crop_w)
                    .arg(&crop_h)
                    .arg(&(MODEL_IN_W as i32))
                    .arg(&(MODEL_IN_H as i32))
                    .arg(&1i32)
                    .launch(cfg)?;
            }
            self.run_pass2_b2_bound()?;
            let io2 = self.pass2_io_b2.as_ref().unwrap();
            let d_stride = NUM_QUERIES * 4;
            let l_stride = NUM_QUERIES * NUM_CLASSES_TOTAL;
            let orig = filter_raw_packet_detections(
                decode_raw_slice(&io2.dets_host[..d_stride], &io2.labels_host[..l_stride], MODEL_IN_W as f32, MODEL_IN_H as f32, conf_thresh),
                MODEL_IN_W as f32,
                MODEL_IN_H as f32,
                conf_thresh,
            );
            let flip = filter_raw_packet_detections(
                decode_raw_slice(&io2.dets_host[d_stride..], &io2.labels_host[l_stride..], MODEL_IN_W as f32, MODEL_IN_H as f32, conf_thresh),
                MODEL_IN_W as f32,
                MODEL_IN_H as f32,
                conf_thresh,
            );
            return Ok((orig, flip));
        }

        let orig = self.predict_bgr_crop_raw(frame, crop_x1, crop_y1, crop_w, crop_h, conf_thresh)?;
        let crop = frame.crop(
            crop_x1.max(0) as usize,
            crop_y1.max(0) as usize,
            (crop_x1 + crop_w).max(0) as usize,
            (crop_y1 + crop_h).max(0) as usize,
        );
        let mut flipped = BgrImage::new(crop.width, crop.height, 0);
        for y in 0..crop.height {
            for x in 0..crop.width {
                flipped.set_pixel(crop.width - 1 - x, y, crop.pixel(x, y));
            }
        }
        let flip = self.predict_bgr_crop_raw(&flipped, 0, 0, flipped.width as i32, flipped.height as i32, conf_thresh)?;
        Ok((orig, flip))
    }

    pub fn predict_bgr(&mut self, frame: &BgrImage, conf_thresh: f32) -> Result<Detections> {
        let crate_thresh = conf_thresh.min((conf_thresh * 0.72).max(0.28));
        let query_thresh = conf_thresh.min(crate_thresh);
        let src_ptr = self.upload_bgr_staged(frame)?;
        let out_ptr = self.pass1_io.input_ptr;
        let cfg = Self::launch_cfg_2d(MODEL_IN_W, MODEL_IN_H);
        unsafe {
            self.stream
                .launch_builder(&self.kernels.bgr_crop_resize_nchw_norm)
                .arg(&src_ptr)
                .arg(&out_ptr)
                .arg(&(frame.width as i32))
                .arg(&(frame.height as i32))
                .arg(&0i32)
                .arg(&0i32)
                .arg(&(frame.width as i32))
                .arg(&(frame.height as i32))
                .arg(&(MODEL_IN_W as i32))
                .arg(&(MODEL_IN_H as i32))
                .arg(&0i32)
                .launch(cfg)?;
        }
        self.run_pass1_bound()?;
        let raw = decode_raw_slice(
            &self.pass1_io.dets_host,
            &self.pass1_io.labels_host,
            frame.width as f32,
            frame.height as f32,
            query_thresh,
        );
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
        let crate_thresh = conf_thresh.min((conf_thresh * 0.72).max(0.28));
        let query_thresh = conf_thresh.min(crate_thresh);
        let out_ptr = self.pass1_io.input_ptr;
        let cfg = Self::launch_cfg_2d(MODEL_IN_W, MODEL_IN_H);
        unsafe {
            self.stream
                .launch_builder(&self.kernels.nv12_crop_resize_nchw_norm)
                .arg(&y_ptr)
                .arg(&y_stride)
                .arg(&uv_ptr)
                .arg(&uv_stride)
                .arg(&out_ptr)
                .arg(&src_w)
                .arg(&src_h)
                .arg(&0i32)
                .arg(&0i32)
                .arg(&src_w)
                .arg(&src_h)
                .arg(&(MODEL_IN_W as i32))
                .arg(&(MODEL_IN_H as i32))
                .arg(&(if color.full_range { 1i32 } else { 0i32 }))
                .arg(&(if color.bt709 { 1i32 } else { 0i32 }))
                .arg(&0i32)
                .launch(cfg)?;
        }
        self.run_pass1_bound()?;
        let raw = decode_raw_slice(
            &self.pass1_io.dets_host,
            &self.pass1_io.labels_host,
            out_w as f32,
            out_h as f32,
            query_thresh,
        );
        Ok(postprocess_with_thresholds(raw, out_w, out_h, conf_thresh))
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
        let cfg = Self::launch_cfg_2d(MODEL_IN_W, MODEL_IN_H);
        unsafe {
            self.stream
                .launch_builder(&self.kernels.nv12_crop_resize_nchw_norm)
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
                .arg(&0i32)
                .launch(cfg)?;
        }
        self.run_pass1_bound()?;
        let raw = decode_raw_slice(
            &self.pass1_io.dets_host,
            &self.pass1_io.labels_host,
            MODEL_IN_W as f32,
            MODEL_IN_H as f32,
            conf_thresh,
        );
        Ok(filter_raw_packet_detections(raw, MODEL_IN_W as f32, MODEL_IN_H as f32, conf_thresh))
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
            let cfg = Self::launch_cfg_2d(MODEL_IN_W, MODEL_IN_H);
            unsafe {
                self.stream
                    .launch_builder(&self.kernels.nv12_crop_resize_nchw_norm)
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
                    .arg(&1i32)
                    .launch(cfg)?;
            }
            self.run_pass2_b2_bound()?;
            let io2 = self.pass2_io_b2.as_ref().unwrap();
            let d_stride = NUM_QUERIES * 4;
            let l_stride = NUM_QUERIES * NUM_CLASSES_TOTAL;
            let orig = filter_raw_packet_detections(
                decode_raw_slice(&io2.dets_host[..d_stride], &io2.labels_host[..l_stride], MODEL_IN_W as f32, MODEL_IN_H as f32, conf_thresh),
                MODEL_IN_W as f32,
                MODEL_IN_H as f32,
                conf_thresh,
            );
            let flip = filter_raw_packet_detections(
                decode_raw_slice(&io2.dets_host[d_stride..], &io2.labels_host[l_stride..], MODEL_IN_W as f32, MODEL_IN_H as f32, conf_thresh),
                MODEL_IN_W as f32,
                MODEL_IN_H as f32,
                conf_thresh,
            );
            return Ok((orig, flip));
        }
        let bgr_crop = self.extract_nv12_bgr_crop(y_ptr, y_stride, uv_ptr, uv_stride, src_w, src_h, crop_x1, crop_y1, crop_w, crop_h, crop_w as usize, crop_h as usize, color)?;
        self.predict_bgr_crop_tta_pair_raw(&bgr_crop, 0, 0, crop_w, crop_h, conf_thresh)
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
        let needed = dst_w * dst_h * 3;
        let realloc = self.dev_bgr_out.as_ref().map(|b| b.len() < needed).unwrap_or(true);
        if realloc {
            self.dev_bgr_out = Some(self.stream.alloc_zeros::<u8>(needed)?);
        }
        let (out_ptr, _guard) = self.dev_bgr_out.as_ref().unwrap().device_ptr(&self.stream);
        let cfg = Self::launch_cfg_2d(dst_w, dst_h);
        unsafe {
            self.stream
                .launch_builder(&self.kernels.nv12_to_bgr_resize_u8)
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
