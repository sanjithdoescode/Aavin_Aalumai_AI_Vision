use std::mem::MaybeUninit;
use std::sync::OnceLock;

use aavin_infer::Nv12ColorSpec;
use anyhow::{Context, Result, bail};
use gstreamer as gst;
use gstreamer::glib::translate::ToGlibPtr;
use gstreamer_video as gst_video;

type GstIsCudaMemFn = unsafe extern "C" fn(*mut gst::ffi::GstMemory) -> i32;
type GstCudaMemSyncFn = unsafe extern "C" fn(*mut gst::ffi::GstMemory);

struct GstCudaApi {
    _lib: libloading::Library,
    is_cuda_memory: GstIsCudaMemFn,
    memory_sync: GstCudaMemSyncFn,
}

unsafe impl Send for GstCudaApi {}
unsafe impl Sync for GstCudaApi {}

static GST_CUDA_API: OnceLock<Result<GstCudaApi, String>> = OnceLock::new();

fn gst_cuda_api() -> Result<&'static GstCudaApi> {
    let res = GST_CUDA_API.get_or_init(|| unsafe {
        let lib = libloading::Library::new("libgstcuda-1.0.so.0")
            .map_err(|e| format!("dlopen libgstcuda-1.0.so.0 failed: {e}"))?;
        let is_cuda_memory = *lib
            .get::<GstIsCudaMemFn>(b"gst_is_cuda_memory\0")
            .map_err(|e| format!("missing gst_is_cuda_memory: {e}"))?;
        let memory_sync = *lib
            .get::<GstCudaMemSyncFn>(b"gst_cuda_memory_sync\0")
            .map_err(|e| format!("missing gst_cuda_memory_sync: {e}"))?;
        Ok(GstCudaApi {
            _lib: lib,
            is_cuda_memory,
            memory_sync,
        })
    });
    match res {
        Ok(api) => Ok(api),
        Err(msg) => bail!("{msg}"),
    }
}

pub const GST_MAP_CUDA_READ: u32 = gst::ffi::GST_MAP_READ | (1 << 17);

/// RAII wrapper for a mapped `GstCudaMemory` NV12 video frame.
/// Calls `gst_cuda_memory_sync` before mapping (mandatory on GStreamer >= 1.24)
/// and guarantees `gst_video_frame_unmap` on drop.
pub struct MappedCudaNv12 {
    vframe: gst_video::ffi::GstVideoFrame,
    _sample: gst::Sample,
    pub y_ptr: u64,
    pub uv_ptr: u64,
    pub y_stride: i32,
    pub uv_stride: i32,
    pub width: i32,
    pub height: i32,
    pub color: Nv12ColorSpec,
}

impl MappedCudaNv12 {
    pub fn map(sample: &gst::Sample, info: &gst_video::VideoInfo, color: Nv12ColorSpec) -> Result<Self> {
        let buffer = sample.buffer().context("sample missing buffer")?;
        let api = gst_cuda_api()?;
        let mut vframe = MaybeUninit::<gst_video::ffi::GstVideoFrame>::uninit();

        let (y_ptr, uv_ptr, y_stride, uv_stride, width, height) = unsafe {
            let buf_ptr = buffer.as_mut_ptr();
            let n_mem = gst::ffi::gst_buffer_n_memory(buf_ptr);
            for i in 0..n_mem {
                let mem = gst::ffi::gst_buffer_peek_memory(buf_ptr, i);
                if !mem.is_null() && (api.is_cuda_memory)(mem) != 0 {
                    (api.memory_sync)(mem);
                }
            }
            let ok = gst_video::ffi::gst_video_frame_map(
                vframe.as_mut_ptr(),
                info.to_glib_none().0 as *mut _,
                buf_ptr,
                GST_MAP_CUDA_READ,
            );
            if ok == 0 {
                bail!("gst_video_frame_map(GST_MAP_CUDA_READ) failed");
            }
            let vf = vframe.assume_init();
            (
                vf.data[0] as usize as u64,
                vf.data[1] as usize as u64,
                vf.info.stride[0],
                vf.info.stride[1],
                vf.info.width,
                vf.info.height,
            )
        };

        Ok(Self {
            vframe: unsafe { vframe.assume_init() },
            _sample: sample.clone(),
            y_ptr,
            uv_ptr,
            y_stride,
            uv_stride,
            width,
            height,
            color,
        })
    }
}

impl Drop for MappedCudaNv12 {
    fn drop(&mut self) {
        unsafe {
            gst_video::ffi::gst_video_frame_unmap(&mut self.vframe);
        }
    }
}
