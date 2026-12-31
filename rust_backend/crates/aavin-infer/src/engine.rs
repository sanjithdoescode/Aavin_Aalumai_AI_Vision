use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use aavin_core::{BgrImage, is_crate_class};
use aavin_track::{Detections, postprocess_detections};
use anyhow::{Context, Result, bail};
use cudarc::driver::{
    CudaContext, CudaSlice, CudaStream, DevicePtr, LaunchConfig, PinnedHostSlice, PushKernelArg,
};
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
pub const MOTION_GRAY_W: usize = 160;
pub const MOTION_GRAY_H: usize = 120;
pub const MOTION_GRAY_LEN: usize = MOTION_GRAY_W * MOTION_GRAY_H;

/// Controls which host readbacks are piggybacked onto `predict_nv12_device`'s
/// Pass-1 `BoundIo::run` synchronization barrier on the single CUDA stream.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Nv12ReadbackOptions {
    /// Enqueue `nv12_to_gray_area_u8` and its async DtoH transfer into the
    /// reusable 19.2 KB pinned `host_gray_160` buffer before Pass-1 syncs.
    pub readback_motion_gray: bool,
    /// Enqueue the working-resolution BGR async DtoH transfer into the reusable
    /// pinned `host_bgr_out` buffer before Pass-1 syncs (directly from the
    /// Pass-1 `dev_bgr_out` buffer on oversized frames, or via
    /// `nv12_to_bgr_resize_u8` on non-oversized frames).
    pub readback_work_bgr: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkBgrState {
    /// `dev_bgr_out` holds `(width, height)` BGR on GPU; no host DtoH queued yet.
    OnDevice { width: usize, height: usize },
    /// Async DtoH into `host_bgr_out` has been enqueued on `self.stream`, awaiting sync.
    PendingHostPinned { width: usize, height: usize },
    /// `host_bgr_out` holds synchronized `(width, height)` BGR bytes ready for CPU read.
    OnHostPinned { width: usize, height: usize },
}

/// Pure state machine tracking NV12 readback lifecycle and stream sync accounting.
#[derive(Debug, Default)]
struct Nv12ReadbackTracker {
    work_bgr: Option<WorkBgrState>,
    motion_gray_ready: bool,
    stream_sync_count: u64,
}

impl Nv12ReadbackTracker {
    fn on_stream_synchronized(&mut self, ok: bool) {
        self.stream_sync_count = self.stream_sync_count.saturating_add(1);
        if let Some(WorkBgrState::PendingHostPinned { width, height }) = self.work_bgr {
            self.work_bgr = if ok {
                Some(WorkBgrState::OnHostPinned { width, height })
            } else {
                None
            };
        }
    }

    fn has_pending_transfer(&self) -> bool {
        matches!(self.work_bgr, Some(WorkBgrState::PendingHostPinned { .. }))
    }

    fn clear_all(&mut self) {
        self.work_bgr = None;
        self.motion_gray_ready = false;
    }
}

fn alloc_pinned_u8(ctx: &Arc<CudaContext>, len: usize) -> Result<PinnedHostSlice<u8>> {
    // CPU reads grayscale and BGR pixels directly after synchronization, so use
    // cacheable pinned host memory (flags = 0), matching BoundIo::host_output.
    unsafe {
        let mut host = ctx.alloc_pinned_with_flags::<u8>(len, 0)?;
        host.as_mut_ptr()?.write_bytes(0, len);
        Ok(host)
    }
}

/// Helper that runs `enqueue`, guarantees `sync` is called on error (or always
/// if `always_sync` is true) so in-flight GPU work on the single stream is
/// drained before NVDEC surfaces or pinned staging buffers are released.
fn run_with_stream_drain<C, T, EFn, SFn>(
    ctx: &mut C,
    enqueue: EFn,
    mut sync: SFn,
    always_sync: bool,
) -> Result<T>
where
    EFn: FnOnce(&mut C) -> Result<T>,
    SFn: FnMut(&mut C) -> Result<()>,
{
    match enqueue(ctx) {
        Ok(val) => {
            if always_sync {
                sync(ctx)?;
            }
            Ok(val)
        }
        Err(err) => {
            let _ = sync(ctx);
            Err(err)
        }
    }
}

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

// Matches OpenCV cv2.VideoCapture default studio-range BT.601 decode (`full_range: false, bt709: false`) on untagged MKV.
#[derive(Debug, Clone, Copy, Default)]
pub struct Nv12ColorSpec {
    pub full_range: bool,
    pub bt709: bool,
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

impl EngineConfig {
    /// Locate `libonnxruntime.so*` from `AAVIN_ORT_LIB`, the default venv path, or venv discovery.
    pub fn discover_ort_lib(project_root: &Path) -> PathBuf {
        if let Ok(override_path) = std::env::var("AAVIN_ORT_LIB")
            && !override_path.trim().is_empty()
        {
            return PathBuf::from(override_path);
        }
        let default = project_root.join(
            ".venv_linux/lib/python3.11/site-packages/onnxruntime/capi/libonnxruntime.so.1.31.0",
        );
        if default.exists() {
            return default;
        }
        let venv_lib = project_root.join(".venv_linux/lib");
        if let Ok(py_dirs) = std::fs::read_dir(&venv_lib) {
            let mut candidates = Vec::new();
            for py_dir in py_dirs.flatten() {
                let capi = py_dir.path().join("site-packages/onnxruntime/capi");
                if let Ok(entries) = std::fs::read_dir(&capi) {
                    for ent in entries.flatten() {
                        let name = ent.file_name();
                        let name_s = name.to_string_lossy();
                        if name_s.starts_with("libonnxruntime.so") && ent.path().is_file() {
                            candidates.push(ent.path());
                        }
                    }
                }
            }
            candidates.sort();
            if let Some(found) = candidates.pop() {
                return found;
            }
        }
        default
    }

    /// Resolve inference paths, cache locations, CUDA device, and batched-TTA settings using
    /// the production environment precedence rules (`AAVIN_ORT_LIB`, `AAVIN_MODEL_PATH`,
    /// `AAVIN_TRT_CACHE`, `AAVIN_BATCHED_TTA`, `AAVIN_DYN_PASS2_ONNX`, `AAVIN_DYN_PASS2_CACHE`,
    /// `AAVIN_CUDA_DEVICE_ID`), with optional caller override for batched TTA.
    pub fn resolve_for_root(project_root: &Path, batched_tta_override: Option<bool>) -> Self {
        let ort_lib_path = Self::discover_ort_lib(project_root);
        let onnx_path = std::env::var("AAVIN_MODEL_PATH")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| project_root.join("model/rfdetr-nano-544.onnx"));
        let trt_cache_dir = std::env::var("AAVIN_TRT_CACHE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| project_root.join("model/trt_cache"));
        let default_dyn_onnx = std::env::var("AAVIN_DYN_PASS2_ONNX")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| project_root.join("model/dyn_test/rfdetr-nano-544-dyn.onnx"));
        let default_dyn_cache = std::env::var("AAVIN_DYN_PASS2_CACHE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| project_root.join("model/dyn_test/trt_cache"));

        let batched_tta =
            batched_tta_override.unwrap_or_else(|| match std::env::var("AAVIN_BATCHED_TTA") {
                Ok(v) => {
                    aavin_core::parse_env_bool(&v).unwrap_or_else(|| default_dyn_onnx.exists())
                }
                Err(_) => default_dyn_onnx.exists(),
            });
        let (dyn_pass2_onnx, dyn_pass2_cache_dir) = if batched_tta {
            (Some(default_dyn_onnx), Some(default_dyn_cache))
        } else {
            (None, None)
        };
        let device_id = match std::env::var("AAVIN_CUDA_DEVICE_ID") {
            Ok(s) => s.trim().parse::<i32>().unwrap_or(-1),
            Err(std::env::VarError::NotPresent) => 0,
            Err(_) => -1,
        };

        Self {
            ort_lib_path,
            onnx_path,
            trt_cache_dir,
            dyn_pass2_onnx,
            dyn_pass2_cache_dir,
            device_id,
        }
    }

    /// Returns true when a dynamic batch=2 Pass-2 ONNX model is configured.
    pub fn batched_tta_enabled(&self) -> bool {
        self.dyn_pass2_onnx.is_some()
    }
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

pub fn filter_raw_packet_detections(
    raw: Detections,
    orig_w: f32,
    orig_h: f32,
    conf_thresh: f32,
) -> Detections {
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

pub fn postprocess_with_thresholds(
    raw: Detections,
    orig_w: usize,
    orig_h: usize,
    conf_thresh: f32,
) -> Detections {
    if raw.is_empty() {
        return raw;
    }
    let crate_thresh = conf_thresh.min((conf_thresh * 0.72).max(0.28));
    postprocess_detections(
        &raw.boxes,
        &raw.scores,
        &raw.classes,
        orig_w,
        orig_h,
        conf_thresh,
        crate_thresh,
    )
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
            let session =
                build(vec![cuda]).context("CUDA execution provider required for device I/O")?;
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
            let _outputs = session
                .run_binding_with_options(&self.binding, opts)
                .map_err(|e| anyhow::anyhow!("ORT binding failed: {e}"))?;
            // The binding owns both CUDA tensors. Their shapes exactly match
            // the pinned destinations allocated in new().
            unsafe {
                cudarc::driver::result::memcpy_dtoh_async(
                    self.dets_host.as_mut_slice()?,
                    self.dets_ptr,
                    stream.cu_stream(),
                )?;
                cudarc::driver::result::memcpy_dtoh_async(
                    self.labels_host.as_mut_slice()?,
                    self.labels_ptr,
                    stream.cu_stream(),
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

    fn new(
        ctx: &Arc<CudaContext>,
        session: &Session,
        cuda_alloc: &Allocator,
        batch: usize,
    ) -> Result<Self> {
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

fn init_cuda_runtime(
    device_id: usize,
    trt_cache_dir: &Path,
) -> Result<(Arc<CudaContext>, Arc<CudaStream>, CudaKernels)> {
    let cache_dir = trt_cache_dir.to_path_buf();
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || -> Result<_> {
        let ctx = CudaContext::new(device_id).context("CudaContext::new failed")?;
        let stream = ctx.new_stream().context("ctx.new_stream failed")?;
        let kernels = CudaKernels::load_or_compile(&ctx, Some(&cache_dir))?;
        Ok((ctx, stream, kernels))
    }));
    match res {
        Ok(inner) => inner,
        Err(payload) => {
            let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "CUDA dynamic library loader panicked".to_string()
            };
            bail!("CUDA/NVRTC initialization unavailable: {msg}");
        }
    }
}

/// Scoped handle proving a full packed BGR frame was uploaded into `dev_bgr_stage`
/// for the current monotonic generation and exact frame dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadedBgrFrame {
    generation: u64,
    width: usize,
    height: usize,
}

pub struct InferenceEngine {
    // Drop bindings and pinned/device buffers before their sessions and keep
    // the borrowed ORT compute stream alive until all device resources are released.
    pass1_io: BoundIo,
    pass2_io_b2: Option<BoundIo>,
    pass1_session: Session,
    pass2_session: Option<Session>,
    pub kernels: CudaKernels,
    pub provider: ActiveProvider,
    run_opts: RunOptions,
    dev_bgr_stage: Option<CudaSlice<u8>>,
    host_bgr_upload: Option<PinnedHostSlice<u8>>,
    bgr_upload_next_gen: u64,
    active_bgr_upload: Option<UploadedBgrFrame>,
    bgr_upload_calls: u64,
    bgr_upload_bytes: u64,
    tta_pairs: u64,
    tta_rechecks: u64,
    dev_bgr_out: Option<CudaSlice<u8>>,
    host_bgr_out: Option<PinnedHostSlice<u8>>,
    dev_gray_160: CudaSlice<u8>,
    host_gray_160: PinnedHostSlice<u8>,
    readback: Nv12ReadbackTracker,
    pub stream: Arc<CudaStream>,
    pub ctx: Arc<CudaContext>,
}

impl InferenceEngine {
    pub fn new(cfg: &EngineConfig) -> Result<Self> {
        anyhow::ensure!(
            cfg.device_id == 0,
            "Only AAVIN_CUDA_DEVICE_ID=0 is supported by the shared decoder and inference pipeline"
        );
        if let Some(devices) = std::env::var_os("CUDA_VISIBLE_DEVICES") {
            anyhow::ensure!(
                devices == "0" || devices.is_empty(),
                "CUDA_VISIBLE_DEVICES remapping is unsupported with the shared decoder"
            );
        }
        let _ = CUDA_KERNEL_SRC;
        // Validate ORT and model paths before loading CUDA/NVRTC so missing runtime files fail fast cleanly.
        let env = init_ort_env(&cfg.ort_lib_path)?;
        anyhow::ensure!(
            cfg.onnx_path.exists(),
            "Missing ONNX model at {}",
            cfg.onnx_path.display()
        );
        // `cudarc` panics inside dynamic library loading when libcuda/libnvrtc are absent;
        // convert loader panics into Err so VisionPipeline degrades /healthz cleanly instead of crashing.
        let (ctx, stream, kernels) = init_cuda_runtime(cfg.device_id as usize, &cfg.trt_cache_dir)?;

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
        let dev_gray_160 = stream.alloc_zeros::<u8>(MOTION_GRAY_LEN)?;
        let host_gray_160 = alloc_pinned_u8(&ctx, MOTION_GRAY_LEN)?;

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
            host_bgr_upload: None,
            bgr_upload_next_gen: 0,
            active_bgr_upload: None,
            bgr_upload_calls: 0,
            bgr_upload_bytes: 0,
            tta_pairs: 0,
            tta_rechecks: 0,
            dev_bgr_out: None,
            host_bgr_out: None,
            dev_gray_160,
            host_gray_160,
            readback: Nv12ReadbackTracker::default(),
        })
    }

    pub(crate) fn record_tta_check(&mut self, rechecked: bool) {
        self.tta_pairs = self.tta_pairs.saturating_add(1);
        self.tta_rechecks = self.tta_rechecks.saturating_add(u64::from(rechecked));
    }

    /// Successful batched refinement pairs and the subset checked on the primary model.
    pub fn tta_stats(&self) -> (u64, u64) {
        (self.tta_pairs, self.tta_rechecks)
    }

    pub fn has_batched_tta(&self) -> bool {
        self.pass2_session.is_some() && self.pass2_io_b2.is_some()
    }

    /// Cumulative `(upload_calls, upload_bytes)` performed by `upload_bgr_staged`.
    pub fn bgr_upload_stats(&self) -> (u64, u64) {
        (self.bgr_upload_calls, self.bgr_upload_bytes)
    }

    /// Reset cumulative BGR HtoD upload telemetry counters.
    pub fn reset_bgr_upload_stats(&mut self) {
        self.bgr_upload_calls = 0;
        self.bgr_upload_bytes = 0;
    }

    /// Invalidate any active scoped BGR frame handle (used on kernel/session fault recovery).
    pub fn invalidate_bgr_upload(&mut self) {
        self.active_bgr_upload = None;
    }

    /// Return current `(device_bgr_stage_bytes, pinned_host_upload_bytes)` staging capacities.
    pub fn bgr_staging_capacities(&self) -> (usize, usize) {
        let dev = self.dev_bgr_stage.as_ref().map_or(0, |b| b.len());
        let host = self.host_bgr_upload.as_ref().map_or(0, |b| b.len());
        (dev, host)
    }

    /// Cumulative number of `stream.synchronize()` calls issued by this engine.
    pub fn stream_sync_count(&self) -> u64 {
        self.readback.stream_sync_count
    }

    /// Reset the cumulative `stream.synchronize()` counter (useful for per-clip benchmarks).
    pub fn reset_stream_sync_count(&mut self) {
        self.readback.stream_sync_count = 0;
    }

    fn synchronize_stream(&mut self) -> Result<()> {
        let res = self.stream.synchronize();
        self.readback.on_stream_synchronized(res.is_ok());
        if res.is_err() {
            self.active_bgr_upload = None;
        }
        res.map_err(Into::into)
    }

    /// Drain `self.stream` if any piggybacked async NV12 readback is still in flight.
    /// Must be called before releasing `MappedCudaNv12` if an enqueued readback was
    /// not consumed by `take_nv12_work_bgr` or a subsequent Pass-2 sync.
    pub fn finish_nv12_frame(&mut self) -> Result<()> {
        if self.readback.has_pending_transfer() {
            self.synchronize_stream()?;
        }
        Ok(())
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

    fn ensure_host_bgr_out(&mut self, needed: usize) -> Result<()> {
        let realloc = self
            .host_bgr_out
            .as_ref()
            .map(|b| b.len() < needed)
            .unwrap_or(true);
        if realloc {
            self.host_bgr_out = Some(alloc_pinned_u8(&self.ctx, needed)?);
        }
        Ok(())
    }

    fn ensure_host_bgr_upload(&mut self, needed: usize) -> Result<()> {
        let realloc = self
            .host_bgr_upload
            .as_ref()
            .map(|b| b.len() < needed)
            .unwrap_or(true);
        if realloc {
            self.host_bgr_upload = Some(alloc_pinned_u8(&self.ctx, needed)?);
        }
        Ok(())
    }

    fn upload_bgr_staged(&mut self, frame: &BgrImage) -> Result<u64> {
        self.finish_nv12_frame()?;
        self.readback.clear_all();
        self.active_bgr_upload = None;
        let needed = frame.data.len();
        anyhow::ensure!(
            frame.width > 0
                && frame.height > 0
                && needed <= i32::MAX as usize
                && frame
                    .width
                    .checked_mul(frame.height)
                    .and_then(|v| v.checked_mul(3))
                    == Some(needed),
            "invalid packed BGR dimensions"
        );
        let realloc = self
            .dev_bgr_stage
            .as_ref()
            .map(|b| b.len() < needed)
            .unwrap_or(true);
        if realloc {
            self.dev_bgr_stage = Some(self.stream.alloc_zeros::<u8>(needed)?);
        }
        self.ensure_host_bgr_upload(needed)?;
        let staged = self.host_bgr_upload.as_mut().unwrap();
        staged.as_mut_slice()?[..needed].copy_from_slice(&frame.data);
        let (ptr, _guard) = self
            .dev_bgr_stage
            .as_ref()
            .unwrap()
            .device_ptr(&self.stream);
        unsafe {
            cudarc::driver::result::memcpy_htod_async(
                ptr,
                &staged.as_slice()?[..needed],
                self.stream.cu_stream(),
            )?;
        }
        self.bgr_upload_calls = self.bgr_upload_calls.saturating_add(1);
        self.bgr_upload_bytes = self.bgr_upload_bytes.saturating_add(needed as u64);
        Ok(ptr)
    }

    /// Upload a packed BGR frame once onto the GPU staging buffer and return a scoped
    /// generation-tagged handle that later crop/TTA passes can reuse without another HtoD copy.
    pub fn begin_bgr_frame(&mut self, frame: &BgrImage) -> Result<UploadedBgrFrame> {
        self.upload_bgr_staged(frame)?;
        self.bgr_upload_next_gen = self.bgr_upload_next_gen.saturating_add(1);
        let handle = UploadedBgrFrame {
            generation: self.bgr_upload_next_gen,
            width: frame.width,
            height: frame.height,
        };
        self.active_bgr_upload = Some(handle);
        Ok(handle)
    }

    fn resolve_bgr_ptr_with_upload(
        &mut self,
        frame: &BgrImage,
        uploaded: Option<&UploadedBgrFrame>,
    ) -> Result<(u64, UploadedBgrFrame)> {
        let needed = frame.width.saturating_mul(frame.height).saturating_mul(3);
        if let Some(&req) = uploaded
            && Some(req) == self.active_bgr_upload
            && req.width == frame.width
            && req.height == frame.height
            && frame.data.len() == needed
            && self
                .dev_bgr_stage
                .as_ref()
                .is_some_and(|b| b.len() >= needed)
        {
            let (ptr, _guard) = self
                .dev_bgr_stage
                .as_ref()
                .unwrap()
                .device_ptr(&self.stream);
            return Ok((ptr, req));
        }
        let handle = self.begin_bgr_frame(frame)?;
        let (ptr, _guard) = self
            .dev_bgr_stage
            .as_ref()
            .unwrap()
            .device_ptr(&self.stream);
        Ok((ptr, handle))
    }

    fn launch_cfg_2d(w: usize, h: usize) -> LaunchConfig {
        LaunchConfig {
            grid_dim: ((w as u32).div_ceil(16), (h as u32).div_ceil(16), 1),
            block_dim: (16, 16, 1),
            shared_mem_bytes: 0,
        }
    }

    fn run_pass1_bound(&mut self) -> Result<()> {
        let res = self
            .pass1_io
            .run(&mut self.pass1_session, &self.run_opts, &self.stream);
        self.readback.on_stream_synchronized(res.is_ok());
        if res.is_err() {
            self.active_bgr_upload = None;
        }
        res
    }

    fn run_pass2_b2_bound(&mut self) -> Result<()> {
        let session = self
            .pass2_session
            .as_mut()
            .context("batched pass2 session not loaded")?;
        let res = self
            .pass2_io_b2
            .as_mut()
            .context("batched pass2 io not loaded")?
            .run(session, &self.run_opts, &self.stream);
        self.readback.on_stream_synchronized(res.is_ok());
        if res.is_err() {
            self.active_bgr_upload = None;
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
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
        anyhow::ensure!(
            src_w > 0 && src_h > 0 && crop_w > 0 && crop_h > 0,
            "invalid BGR crop dimensions"
        );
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
        anyhow::ensure!(
            src_w >= 2 && src_h >= 2 && crop_w > 0 && crop_h > 0,
            "invalid NV12 crop dimensions"
        );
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
        let io2 = self
            .pass2_io_b2
            .as_ref()
            .context("batched pass2 io not loaded")?;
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

    #[allow(clippy::too_many_arguments)]
    fn run_bgr_crop_from_ptr(
        &mut self,
        src_ptr: u64,
        src_w: i32,
        src_h: i32,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        flip_mode: i32,
        conf_thresh: f32,
    ) -> Result<Detections> {
        let out_ptr = self.pass1_io.input_ptr;
        if let Err(err) = self.launch_bgr_crop_kernel(
            src_ptr, out_ptr, src_w, src_h, crop_x1, crop_y1, crop_w, crop_h, flip_mode, true,
        ) {
            self.active_bgr_upload = None;
            let _ = self.synchronize_stream();
            return Err(err);
        }
        self.run_pass1_bound()?;
        self.decode_pass1_crop(conf_thresh).inspect_err(|_| {
            self.active_bgr_upload = None;
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn predict_bgr_crop_with_upload(
        &mut self,
        frame: &BgrImage,
        uploaded: Option<&UploadedBgrFrame>,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        conf_thresh: f32,
    ) -> Result<Detections> {
        let (src_ptr, _) = self.resolve_bgr_ptr_with_upload(frame, uploaded)?;
        self.run_bgr_crop_from_ptr(
            src_ptr,
            frame.width as i32,
            frame.height as i32,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            0,
            conf_thresh,
        )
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
        self.predict_bgr_crop_with_upload(
            frame,
            None,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            conf_thresh,
        )
    }

    /// Run Pass-2 H-flip crop prediction directly on GPU after crop resizing,
    /// reusing `uploaded` when still active on the CUDA staging buffer.
    #[allow(clippy::too_many_arguments)]
    pub fn predict_bgr_crop_flipped_with_upload(
        &mut self,
        frame: &BgrImage,
        uploaded: Option<&UploadedBgrFrame>,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        conf_thresh: f32,
    ) -> Result<Detections> {
        let (src_ptr, _) = self.resolve_bgr_ptr_with_upload(frame, uploaded)?;
        self.run_bgr_crop_from_ptr(
            src_ptr,
            frame.width as i32,
            frame.height as i32,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            2,
            conf_thresh,
        )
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
        self.predict_bgr_crop_flipped_with_upload(
            frame,
            None,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            conf_thresh,
        )
    }

    /// Run Pass-2 orig + H-flip TTA from an already-uploaded or newly uploaded frame.
    #[allow(clippy::too_many_arguments)]
    pub fn predict_bgr_crop_tta_pair_with_upload(
        &mut self,
        frame: &BgrImage,
        uploaded: Option<&UploadedBgrFrame>,
        crop_x1: i32,
        crop_y1: i32,
        crop_w: i32,
        crop_h: i32,
        conf_thresh: f32,
    ) -> Result<(Detections, Detections)> {
        let (src_ptr, _) = self.resolve_bgr_ptr_with_upload(frame, uploaded)?;
        if self.has_batched_tta() {
            let out_ptr = self.pass2_io_b2.as_ref().unwrap().input_ptr;
            if let Err(err) = self.launch_bgr_crop_kernel(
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
            ) {
                self.active_bgr_upload = None;
                let _ = self.synchronize_stream();
                return Err(err);
            }
            self.run_pass2_b2_bound()?;
            return self.decode_pass2_b2_pair(conf_thresh).inspect_err(|_| {
                self.active_bgr_upload = None;
            });
        }

        let orig = self.run_bgr_crop_from_ptr(
            src_ptr,
            frame.width as i32,
            frame.height as i32,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            0,
            conf_thresh,
        )?;
        let flip = self.run_bgr_crop_from_ptr(
            src_ptr,
            frame.width as i32,
            frame.height as i32,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            2,
            conf_thresh,
        )?;
        Ok((orig, flip))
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
        self.predict_bgr_crop_tta_pair_with_upload(
            frame,
            None,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            conf_thresh,
        )
    }

    /// Run Pass-1 inference on `frame` and return a scoped `UploadedBgrFrame` handle so
    /// downstream Pass-2 crops against the same base frame avoid re-uploading bytes.
    pub fn predict_bgr_scoped(
        &mut self,
        frame: &BgrImage,
        conf_thresh: f32,
    ) -> Result<(Detections, UploadedBgrFrame)> {
        let crate_thresh = conf_thresh.min((conf_thresh * 0.72).max(0.28));
        let query_thresh = conf_thresh.min(crate_thresh);
        let (src_ptr, handle) = self.resolve_bgr_ptr_with_upload(frame, None)?;
        let out_ptr = self.pass1_io.input_ptr;
        if let Err(err) = self.launch_bgr_crop_kernel(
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
        ) {
            self.active_bgr_upload = None;
            let _ = self.synchronize_stream();
            return Err(err);
        }
        self.run_pass1_bound()?;
        let raw = try_decode_raw_slice(
            self.pass1_io.dets_host.as_slice()?,
            self.pass1_io.labels_host.as_slice()?,
            frame.width as f32,
            frame.height as f32,
            query_thresh,
        )
        .inspect_err(|_| {
            self.active_bgr_upload = None;
        })?;
        Ok((
            postprocess_with_thresholds(raw, frame.width, frame.height, conf_thresh),
            handle,
        ))
    }

    pub fn predict_bgr(&mut self, frame: &BgrImage, conf_thresh: f32) -> Result<Detections> {
        self.predict_bgr_scoped(frame, conf_thresh).map(|(d, _)| d)
    }

    #[allow(clippy::too_many_arguments)]
    fn launch_nv12_to_bgr_u8(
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
        dst_w: usize,
        dst_h: usize,
        color: Nv12ColorSpec,
    ) -> Result<()> {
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
        Ok(())
    }

    fn enqueue_nv12_motion_gray_pinned(
        &mut self,
        y_ptr: u64,
        y_stride: i32,
        src_w: i32,
        src_h: i32,
        full_range: bool,
    ) -> Result<()> {
        let roi_x0 = (src_w as f64 * 0.2) as i32;
        let roi_y0 = (src_h as f64 * 0.2) as i32;
        let roi_w = ((src_w as f64 * 0.8) as i32 - roi_x0).max(1);
        let roi_h = ((src_h as f64 * 0.8) as i32 - roi_y0).max(1);
        let (out_ptr, _guard) = self.dev_gray_160.device_ptr(&self.stream);
        let cfg = Self::launch_cfg_2d(MOTION_GRAY_W, MOTION_GRAY_H);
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
                .arg(&(MOTION_GRAY_W as i32))
                .arg(&(MOTION_GRAY_H as i32))
                .arg(&(if full_range { 1i32 } else { 0i32 }))
                .launch(cfg)?;
            cudarc::driver::result::memcpy_dtoh_async(
                &mut self.host_gray_160.as_mut_slice()?[..MOTION_GRAY_LEN],
                out_ptr,
                self.stream.cu_stream(),
            )?;
        }
        Ok(())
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
        readback: Nv12ReadbackOptions,
    ) -> Result<Detections> {
        self.finish_nv12_frame()?;
        self.readback.clear_all();
        anyhow::ensure!(
            src_w >= 2 && src_h >= 2 && out_w >= 2 && out_h >= 2,
            "invalid NV12 frame dimensions"
        );
        let crate_thresh = conf_thresh.min((conf_thresh * 0.72).max(0.28));
        let query_thresh = conf_thresh.min(crate_thresh);
        let out_ptr = self.pass1_io.input_ptr;

        let work_state = run_with_stream_drain(
            self,
            |eng| {
                let mut work_state = None;
                if src_w > out_w as i32 && src_h > out_h as i32 {
                    // Downscale oversized NV12 frames (e.g. 5MP -> 1280x720) with INTER_AREA into
                    // reusable GPU working memory before bilinear 544x544 Pass-1 inference.
                    let needed = out_w
                        .checked_mul(out_h)
                        .and_then(|n| n.checked_mul(3))
                        .filter(|&n| n > 0 && n <= i32::MAX as usize)
                        .context("invalid work BGR dimensions")?;
                    let work_bgr_ptr = eng.ensure_dev_bgr_out(needed)?;
                    eng.launch_nv12_to_bgr_u8(
                        y_ptr,
                        y_stride,
                        uv_ptr,
                        uv_stride,
                        work_bgr_ptr,
                        src_w,
                        src_h,
                        0,
                        0,
                        src_w,
                        src_h,
                        out_w,
                        out_h,
                        color,
                    )?;
                    eng.launch_bgr_crop_kernel(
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
                    if readback.readback_work_bgr {
                        eng.ensure_host_bgr_out(needed)?;
                        let host_bgr = eng.host_bgr_out.as_mut().unwrap();
                        unsafe {
                            cudarc::driver::result::memcpy_dtoh_async(
                                &mut host_bgr.as_mut_slice()?[..needed],
                                work_bgr_ptr,
                                eng.stream.cu_stream(),
                            )?;
                        }
                        work_state = Some(WorkBgrState::PendingHostPinned {
                            width: out_w,
                            height: out_h,
                        });
                    } else {
                        work_state = Some(WorkBgrState::OnDevice {
                            width: out_w,
                            height: out_h,
                        });
                    }
                } else {
                    eng.launch_nv12_crop_kernel(
                        y_ptr, y_stride, uv_ptr, uv_stride, out_ptr, src_w, src_h, 0, 0, src_w,
                        src_h, color, 0, false,
                    )?;
                    if readback.readback_work_bgr {
                        let needed = out_w
                            .checked_mul(out_h)
                            .and_then(|n| n.checked_mul(3))
                            .filter(|&n| n > 0 && n <= i32::MAX as usize)
                            .context("invalid work BGR dimensions")?;
                        let work_bgr_ptr = eng.ensure_dev_bgr_out(needed)?;
                        eng.launch_nv12_to_bgr_u8(
                            y_ptr,
                            y_stride,
                            uv_ptr,
                            uv_stride,
                            work_bgr_ptr,
                            src_w,
                            src_h,
                            0,
                            0,
                            src_w,
                            src_h,
                            out_w,
                            out_h,
                            color,
                        )?;
                        eng.ensure_host_bgr_out(needed)?;
                        let host_bgr = eng.host_bgr_out.as_mut().unwrap();
                        unsafe {
                            cudarc::driver::result::memcpy_dtoh_async(
                                &mut host_bgr.as_mut_slice()?[..needed],
                                work_bgr_ptr,
                                eng.stream.cu_stream(),
                            )?;
                        }
                        work_state = Some(WorkBgrState::PendingHostPinned {
                            width: out_w,
                            height: out_h,
                        });
                    }
                }

                if readback.readback_motion_gray {
                    eng.enqueue_nv12_motion_gray_pinned(
                        y_ptr,
                        y_stride,
                        src_w,
                        src_h,
                        color.full_range,
                    )?;
                }
                Ok(work_state)
            },
            |eng| eng.synchronize_stream(),
            false,
        )?;

        self.readback.work_bgr = work_state;
        // BoundIo::run always synchronizes self.stream on both success and error.
        if let Err(err) = self.run_pass1_bound() {
            self.readback.clear_all();
            return Err(err);
        }
        self.readback.motion_gray_ready = readback.readback_motion_gray;

        let raw = try_decode_raw_slice(
            self.pass1_io.dets_host.as_slice()?,
            self.pass1_io.labels_host.as_slice()?,
            out_w as f32,
            out_h as f32,
            query_thresh,
        )?;
        Ok(postprocess_with_thresholds(raw, out_w, out_h, conf_thresh))
    }

    /// Consume the 160x120 motion grayscale frame already transferred into the
    /// reusable pinned `host_gray_160` buffer during `predict_nv12_device` with
    /// zero additional CUDA synchronizations.
    pub fn take_nv12_motion_gray_160x120(&mut self) -> Result<Option<Vec<u8>>> {
        let mut dst = Vec::with_capacity(MOTION_GRAY_LEN);
        if self.take_nv12_motion_gray_into(&mut dst)? {
            Ok(Some(dst))
        } else {
            Ok(None)
        }
    }

    /// Borrow the already-synchronized 160x120 motion grayscale slice directly from pinned
    /// host memory without allocating a `Vec<u8>`.
    pub fn nv12_motion_gray_slice(&self) -> Result<Option<&[u8]>> {
        if !self.readback.motion_gray_ready {
            return Ok(None);
        }
        Ok(Some(&self.host_gray_160.as_slice()?[..MOTION_GRAY_LEN]))
    }

    /// Copy the 160x120 motion grayscale frame into caller-owned reusable `dst`,
    /// preserving `dst`'s existing heap allocation across frames.
    pub fn take_nv12_motion_gray_into(&mut self, dst: &mut Vec<u8>) -> Result<bool> {
        if !self.readback.motion_gray_ready {
            return Ok(false);
        }
        self.readback.motion_gray_ready = false;
        dst.clear();
        dst.extend_from_slice(&self.host_gray_160.as_slice()?[..MOTION_GRAY_LEN]);
        Ok(true)
    }

    /// Enqueue an asynchronous working-resolution BGR readback into the reusable
    /// pinned `host_bgr_out` buffer without synchronizing `self.stream`.
    ///
    /// Used when `need_stream` is false and Pass-1 produces detections: enqueueing
    /// before Pass-2 lets Pass-2's `BoundIo::run` barrier satisfy the readback
    /// with zero extra syncs; if Pass-2 does not run, `take_nv12_work_bgr` syncs once.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_nv12_work_bgr_readback(
        &mut self,
        y_ptr: u64,
        y_stride: i32,
        uv_ptr: u64,
        uv_stride: i32,
        src_w: i32,
        src_h: i32,
        dst_w: usize,
        dst_h: usize,
        color: Nv12ColorSpec,
    ) -> Result<()> {
        match self.readback.work_bgr {
            Some(WorkBgrState::OnHostPinned { width, height })
            | Some(WorkBgrState::PendingHostPinned { width, height })
                if (width, height) == (dst_w, dst_h) =>
            {
                return Ok(());
            }
            Some(WorkBgrState::PendingHostPinned { .. }) => {
                self.synchronize_stream()?;
                self.readback.work_bgr = None;
            }
            _ => {}
        }

        let needed = dst_w
            .checked_mul(dst_h)
            .and_then(|n| n.checked_mul(3))
            .filter(|&n| n > 0 && n <= i32::MAX as usize)
            .context("invalid work BGR dimensions")?;

        let enqueue_res = (|| -> Result<()> {
            let out_ptr = match self.readback.work_bgr {
                Some(WorkBgrState::OnDevice { width, height })
                    if (width, height) == (dst_w, dst_h) =>
                {
                    let buf = self
                        .dev_bgr_out
                        .as_ref()
                        .context("missing work BGR buffer")?;
                    anyhow::ensure!(buf.len() >= needed, "work BGR buffer smaller than expected");
                    let (ptr, _guard) = buf.device_ptr(&self.stream);
                    ptr
                }
                _ => {
                    let ptr = self.ensure_dev_bgr_out(needed)?;
                    self.launch_nv12_to_bgr_u8(
                        y_ptr, y_stride, uv_ptr, uv_stride, ptr, src_w, src_h, 0, 0, src_w, src_h,
                        dst_w, dst_h, color,
                    )?;
                    ptr
                }
            };
            self.ensure_host_bgr_out(needed)?;
            let host_bgr = self.host_bgr_out.as_mut().unwrap();
            unsafe {
                cudarc::driver::result::memcpy_dtoh_async(
                    &mut host_bgr.as_mut_slice()?[..needed],
                    out_ptr,
                    self.stream.cu_stream(),
                )?;
            }
            Ok(())
        })();

        if let Err(err) = enqueue_res {
            let _ = self.synchronize_stream();
            self.readback.work_bgr = None;
            return Err(err);
        }
        self.readback.work_bgr = Some(WorkBgrState::PendingHostPinned {
            width: dst_w,
            height: dst_h,
        });
        Ok(())
    }

    /// Copy the working-resolution BGR image already generated on GPU (and
    /// optionally already transferred into reusable pinned host memory) during
    /// the immediately preceding `predict_nv12_device` call into `dst`, reusing
    /// `dst`'s existing heap allocation when its capacity is sufficient.
    ///
    /// Returns `Ok(true)` if a matching working BGR image was copied into `dst`,
    /// or `Ok(false)` if none was available (or dimensions did not match).
    pub fn take_nv12_work_bgr_into(
        &mut self,
        dst_w: usize,
        dst_h: usize,
        dst: &mut Vec<u8>,
    ) -> Result<bool> {
        let Some(state) = self.readback.work_bgr.take() else {
            return Ok(false);
        };
        let (w, h) = match state {
            WorkBgrState::OnDevice { width, height }
            | WorkBgrState::PendingHostPinned { width, height }
            | WorkBgrState::OnHostPinned { width, height } => (width, height),
        };
        if (w, h) != (dst_w, dst_h) {
            if matches!(state, WorkBgrState::PendingHostPinned { .. }) {
                self.synchronize_stream()?;
            }
            return Ok(false);
        }
        let needed = w
            .checked_mul(h)
            .and_then(|n| n.checked_mul(3))
            .context("invalid work BGR dimensions")?;

        match state {
            WorkBgrState::OnHostPinned { .. } => {
                let host_bgr = self
                    .host_bgr_out
                    .as_ref()
                    .context("missing pinned work BGR buffer")?;
                anyhow::ensure!(
                    host_bgr.len() >= needed,
                    "pinned work BGR buffer smaller than expected"
                );
                copy_into_bgr_buf(&host_bgr.as_slice()?[..needed], dst);
                Ok(true)
            }
            WorkBgrState::PendingHostPinned { .. } => {
                self.synchronize_stream()?;
                let host_bgr = self
                    .host_bgr_out
                    .as_ref()
                    .context("missing pinned work BGR buffer")?;
                anyhow::ensure!(
                    host_bgr.len() >= needed,
                    "pinned work BGR buffer smaller than expected"
                );
                copy_into_bgr_buf(&host_bgr.as_slice()?[..needed], dst);
                Ok(true)
            }
            WorkBgrState::OnDevice { .. } => {
                let out_ptr = {
                    let buf = self
                        .dev_bgr_out
                        .as_ref()
                        .context("missing work BGR buffer")?;
                    anyhow::ensure!(buf.len() >= needed, "work BGR buffer smaller than expected");
                    let (ptr, _guard) = buf.device_ptr(&self.stream);
                    ptr
                };
                self.ensure_host_bgr_out(needed)?;
                let copy_res = {
                    let host_bgr = self.host_bgr_out.as_mut().unwrap();
                    unsafe {
                        cudarc::driver::result::memcpy_dtoh_async(
                            &mut host_bgr.as_mut_slice()?[..needed],
                            out_ptr,
                            self.stream.cu_stream(),
                        )
                    }
                };
                if let Err(err) = copy_res {
                    let _ = self.synchronize_stream();
                    return Err(err.into());
                }
                self.synchronize_stream()?;
                let host_bgr = self.host_bgr_out.as_ref().unwrap();
                copy_into_bgr_buf(&host_bgr.as_slice()?[..needed], dst);
                Ok(true)
            }
        }
    }

    /// Consume the working-resolution BGR image already generated on GPU (and
    /// optionally already transferred into reusable pinned host memory) during
    /// the immediately preceding `predict_nv12_device` call.
    pub fn take_nv12_work_bgr(&mut self, dst_w: usize, dst_h: usize) -> Result<Option<BgrImage>> {
        let mut data = Vec::new();
        if self.take_nv12_work_bgr_into(dst_w, dst_h, &mut data)? {
            Ok(Some(BgrImage {
                width: dst_w,
                height: dst_h,
                data,
            }))
        } else {
            Ok(None)
        }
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
        if let Err(err) = self.launch_nv12_crop_kernel(
            y_ptr, y_stride, uv_ptr, uv_stride, out_ptr, src_w, src_h, crop_x1, crop_y1, crop_w,
            crop_h, color, 0, true,
        ) {
            let _ = self.synchronize_stream();
            return Err(err);
        }
        self.run_pass1_bound()?;
        self.decode_pass1_crop(conf_thresh).inspect_err(|_| {
            self.active_bgr_upload = None;
        })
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
        if let Err(err) = self.launch_nv12_crop_kernel(
            y_ptr, y_stride, uv_ptr, uv_stride, out_ptr, src_w, src_h, crop_x1, crop_y1, crop_w,
            crop_h, color, 2, true,
        ) {
            let _ = self.synchronize_stream();
            return Err(err);
        }
        self.run_pass1_bound()?;
        self.decode_pass1_crop(conf_thresh).inspect_err(|_| {
            self.active_bgr_upload = None;
        })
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
            if let Err(err) = self.launch_nv12_crop_kernel(
                y_ptr, y_stride, uv_ptr, uv_stride, out_ptr, src_w, src_h, crop_x1, crop_y1,
                crop_w, crop_h, color, 1, true,
            ) {
                let _ = self.synchronize_stream();
                return Err(err);
            }
            self.run_pass2_b2_bound()?;
            return self.decode_pass2_b2_pair(conf_thresh).inspect_err(|_| {
                self.active_bgr_upload = None;
            });
        }
        let orig = self.predict_nv12_crop_raw(
            y_ptr,
            y_stride,
            uv_ptr,
            uv_stride,
            src_w,
            src_h,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            color,
            conf_thresh,
        )?;
        let flip = self.predict_nv12_crop_flipped_raw(
            y_ptr,
            y_stride,
            uv_ptr,
            uv_stride,
            src_w,
            src_h,
            crop_x1,
            crop_y1,
            crop_w,
            crop_h,
            color,
            conf_thresh,
        )?;
        Ok((orig, flip))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn extract_nv12_bgr_crop_into(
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
        dst: &mut Vec<u8>,
    ) -> Result<()> {
        self.finish_nv12_frame()?;
        self.readback.work_bgr = None;
        anyhow::ensure!(crop_w > 0 && crop_h > 0, "invalid NV12 BGR crop dimensions");
        let needed = dst_w
            .checked_mul(dst_h)
            .and_then(|n| n.checked_mul(3))
            .filter(|&n| n > 0 && n <= i32::MAX as usize)
            .context("invalid BGR output dimensions")?;
        run_with_stream_drain(
            self,
            |eng| {
                let out_ptr = eng.ensure_dev_bgr_out(needed)?;
                eng.launch_nv12_to_bgr_u8(
                    y_ptr, y_stride, uv_ptr, uv_stride, out_ptr, src_w, src_h, crop_x1, crop_y1,
                    crop_w, crop_h, dst_w, dst_h, color,
                )?;
                eng.ensure_host_bgr_out(needed)?;
                let host_bgr = eng.host_bgr_out.as_mut().unwrap();
                unsafe {
                    cudarc::driver::result::memcpy_dtoh_async(
                        &mut host_bgr.as_mut_slice()?[..needed],
                        out_ptr,
                        eng.stream.cu_stream(),
                    )?;
                }
                Ok(())
            },
            |eng| eng.synchronize_stream(),
            true,
        )?;
        let host_bgr = self.host_bgr_out.as_ref().unwrap();
        copy_into_bgr_buf(&host_bgr.as_slice()?[..needed], dst);
        Ok(())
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
        let mut data = Vec::new();
        self.extract_nv12_bgr_crop_into(
            y_ptr, y_stride, uv_ptr, uv_stride, src_w, src_h, crop_x1, crop_y1, crop_w, crop_h,
            dst_w, dst_h, color, &mut data,
        )?;
        Ok(BgrImage {
            width: dst_w,
            height: dst_h,
            data,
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
        self.readback.motion_gray_ready = false;
        run_with_stream_drain(
            self,
            |eng| eng.enqueue_nv12_motion_gray_pinned(y_ptr, y_stride, src_w, src_h, full_range),
            |eng| eng.synchronize_stream(),
            true,
        )?;
        Ok(self.host_gray_160.as_slice()?[..MOTION_GRAY_LEN].to_vec())
    }
}

#[inline]
fn copy_into_bgr_buf(src: &[u8], dst: &mut Vec<u8>) {
    dst.clear();
    dst.extend_from_slice(src);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_into_bgr_buf_reuses_pointer_and_capacity_across_frames() {
        const FRAME_BYTES: usize = 1280 * 720 * 3;
        let frame_a = vec![0x2Au8; FRAME_BYTES];
        let frame_b = vec![0x7Fu8; FRAME_BYTES];
        let mut dst = Vec::with_capacity(FRAME_BYTES);
        let initial_ptr = dst.as_ptr();
        let initial_cap = dst.capacity();

        copy_into_bgr_buf(&frame_a, &mut dst);
        assert_eq!(dst.len(), FRAME_BYTES);
        assert_eq!(
            dst.as_ptr(),
            initial_ptr,
            "must reuse allocation on first copy"
        );
        assert_eq!(dst.capacity(), initial_cap);
        assert_eq!(dst[0], 0x2A);
        assert_eq!(dst[FRAME_BYTES - 1], 0x2A);

        copy_into_bgr_buf(&frame_b, &mut dst);
        assert_eq!(dst.len(), FRAME_BYTES);
        assert_eq!(
            dst.as_ptr(),
            initial_ptr,
            "must reuse allocation on subsequent frames"
        );
        assert_eq!(dst.capacity(), initial_cap);
        assert_eq!(dst[0], 0x7F);
        assert_eq!(dst[FRAME_BYTES - 1], 0x7F);

        // Smaller resolution reuses existing capacity without reallocating.
        let small = vec![0x11u8; 640 * 360 * 3];
        copy_into_bgr_buf(&small, &mut dst);
        assert_eq!(dst.len(), small.len());
        assert_eq!(dst.as_ptr(), initial_ptr);
        assert_eq!(dst[0], 0x11);

        // Larger resolution grows cleanly to fit.
        let large = vec![0x99u8; FRAME_BYTES + 1024];
        copy_into_bgr_buf(&large, &mut dst);
        assert_eq!(dst.len(), large.len());
        assert!(dst.capacity() >= large.len());
        assert_eq!(dst[large.len() - 1], 0x99);
    }

    #[test]
    fn nv12_readback_tracker_sync_counts_with_viewer_skip_and_batched_pass2() {
        // Scenario 1: Active MJPEG viewer (need_stream = true), Pass-2 skipped -> 1 sync
        let mut tracker = Nv12ReadbackTracker::default();
        tracker.clear_all();
        tracker.work_bgr = Some(WorkBgrState::PendingHostPinned {
            width: 1280,
            height: 720,
        });
        tracker.on_stream_synchronized(true); // Pass-1 BoundIo::run
        tracker.motion_gray_ready = true;
        assert_eq!(tracker.stream_sync_count, 1);
        assert_eq!(
            tracker.work_bgr,
            Some(WorkBgrState::OnHostPinned {
                width: 1280,
                height: 720,
            })
        );
        assert!(!tracker.has_pending_transfer());

        // Scenario 2: Active MJPEG viewer (need_stream = true), batched Pass-2 runs -> 2 syncs
        tracker.on_stream_synchronized(true); // Pass-2 BoundIo::run
        assert_eq!(tracker.stream_sync_count, 2);
        assert!(!tracker.has_pending_transfer());
    }

    #[test]
    fn nv12_readback_tracker_headless_empty_and_detection_piggyback() {
        // Headless empty frame: Pass-1 + motion gray only -> 1 sync, BGR stays OnDevice
        let mut tracker = Nv12ReadbackTracker {
            work_bgr: Some(WorkBgrState::OnDevice {
                width: 1280,
                height: 720,
            }),
            ..Default::default()
        };
        tracker.on_stream_synchronized(true); // Pass-1
        tracker.motion_gray_ready = true;
        assert_eq!(tracker.stream_sync_count, 1);
        assert_eq!(
            tracker.work_bgr,
            Some(WorkBgrState::OnDevice {
                width: 1280,
                height: 720,
            })
        );
        assert!(!tracker.has_pending_transfer());

        // Headless with detections + batched Pass-2: enqueue BGR before Pass-2 -> 2 syncs total
        tracker.work_bgr = Some(WorkBgrState::PendingHostPinned {
            width: 1280,
            height: 720,
        });
        assert!(tracker.has_pending_transfer());
        tracker.on_stream_synchronized(true); // Pass-2 BoundIo::run completes BGR too
        assert_eq!(tracker.stream_sync_count, 2);
        assert_eq!(
            tracker.work_bgr,
            Some(WorkBgrState::OnHostPinned {
                width: 1280,
                height: 720,
            })
        );
        assert!(!tracker.has_pending_transfer());
    }

    #[test]
    fn nv12_readback_tracker_clears_pending_on_sync_error() {
        let mut tracker = Nv12ReadbackTracker {
            work_bgr: Some(WorkBgrState::PendingHostPinned {
                width: 1280,
                height: 720,
            }),
            ..Default::default()
        };
        tracker.on_stream_synchronized(false);
        assert_eq!(tracker.stream_sync_count, 1);
        assert_eq!(tracker.work_bgr, None);
        assert!(!tracker.has_pending_transfer());
    }

    #[test]
    fn run_with_stream_drain_always_syncs_on_error_before_releasing_surface() {
        let mut synced = 0usize;
        let res: Result<()> = run_with_stream_drain(
            &mut synced,
            |_s| Err(anyhow::anyhow!("simulated kernel launch failure")),
            |s| {
                *s += 1;
                Ok(())
            },
            false,
        );
        assert!(res.is_err());
        assert_eq!(synced, 1, "stream must drain on error before returning");

        let mut synced_ok = 0usize;
        let ok_res = run_with_stream_drain(
            &mut synced_ok,
            |_s| Ok(42usize),
            |s| {
                *s += 1;
                Ok(())
            },
            true,
        );
        assert_eq!(ok_res.unwrap(), 42);
        assert_eq!(
            synced_ok, 1,
            "always_sync must sync exactly once on success"
        );
    }

    #[test]
    fn inference_engine_init_fails_gracefully_without_panicking() {
        let tmp = std::env::temp_dir().join(format!("aavin_infer_missing_{}", std::process::id()));
        let cfg = EngineConfig {
            ort_lib_path: tmp.join("missing_libonnxruntime.so"),
            onnx_path: tmp.join("missing_model.onnx"),
            trt_cache_dir: tmp.join("trt_cache"),
            dyn_pass2_onnx: None,
            dyn_pass2_cache_dir: None,
            device_id: 0,
        };
        let err = InferenceEngine::new(&cfg)
            .err()
            .expect("missing ORT must return Err, not Ok or panic");
        assert!(
            err.to_string().contains("Missing libonnxruntime"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn resolve_for_root_discovers_ort_and_honors_batched_override() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("aavin_eng_cfg_{}_{}", std::process::id(), nanos));
        let capi = root.join(".venv_linux/lib/python3.12/site-packages/onnxruntime/capi");
        let dyn_dir = root.join("model/dyn_test");
        std::fs::create_dir_all(&capi).unwrap();
        std::fs::create_dir_all(&dyn_dir).unwrap();
        let alt_ort = capi.join("libonnxruntime.so.1.99.0");
        let dyn_onnx = dyn_dir.join("rfdetr-nano-544-dyn.onnx");
        std::fs::write(&alt_ort, b"ort").unwrap();
        std::fs::write(&dyn_onnx, b"dyn").unwrap();

        let auto_cfg = EngineConfig::resolve_for_root(&root, None);
        assert_eq!(auto_cfg.ort_lib_path, alt_ort);
        assert_eq!(auto_cfg.dyn_pass2_onnx.as_deref(), Some(dyn_onnx.as_path()));

        let disabled_cfg = EngineConfig::resolve_for_root(&root, Some(false));
        assert!(!disabled_cfg.batched_tta_enabled());

        let _ = std::fs::remove_dir_all(&root);
    }
}
