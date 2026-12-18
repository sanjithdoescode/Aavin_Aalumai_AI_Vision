use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use cudarc::driver::{CudaContext, CudaFunction, CudaModule};
use cudarc::nvrtc::{Ptx, compile_ptx};

pub const CUDA_KERNEL_SRC: &str = r#"
__device__ __forceinline__ void write_nchw_norm(
    float* __restrict__ out_nchw,
    int batch_idx,
    int dst_w,
    int dst_h,
    int x,
    int y,
    float r01,
    float g01,
    float b01
) {
    int plane = dst_w * dst_h;
    int base = batch_idx * 3 * plane + y * dst_w + x;
    out_nchw[base]             = (r01 - 0.485f) * (1.0f / 0.229f);
    out_nchw[base + plane]     = (g01 - 0.456f) * (1.0f / 0.224f);
    out_nchw[base + 2 * plane] = (b01 - 0.406f) * (1.0f / 0.225f);
}

__device__ __forceinline__ void nv12_sample_rgb(
    const unsigned char* __restrict__ y_plane, int y_stride,
    const unsigned char* __restrict__ uv_plane, int uv_stride,
    int w, int h, int px, int py,
    int full_range, int bt709,
    float& r_out, float& g_out, float& b_out
) {
    px = min(max(px, 0), w - 1);
    py = min(max(py, 0), h - 1);
    float y_val = (float)y_plane[py * y_stride + px];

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

    float cb = u - 128.0f;
    float cr = v - 128.0f;
    if (full_range) {
        if (bt709) {
            r_out = fminf(fmaxf(y_val + 1.5748f * cr, 0.0f), 255.0f);
            g_out = fminf(fmaxf(y_val - 0.187324f * cb - 0.468124f * cr, 0.0f), 255.0f);
            b_out = fminf(fmaxf(y_val + 1.8556f * cb, 0.0f), 255.0f);
        } else {
            r_out = fminf(fmaxf(y_val + 1.402f * cr, 0.0f), 255.0f);
            g_out = fminf(fmaxf(y_val - 0.344136f * cb - 0.714136f * cr, 0.0f), 255.0f);
            b_out = fminf(fmaxf(y_val + 1.772f * cb, 0.0f), 255.0f);
        }
    } else {
        float yy = 1.16438356f * (y_val - 16.0f);
        if (bt709) {
            r_out = fminf(fmaxf(yy + 1.79274107f * cr, 0.0f), 255.0f);
            g_out = fminf(fmaxf(yy - 0.21324861f * cb - 0.53290933f * cr, 0.0f), 255.0f);
            b_out = fminf(fmaxf(yy + 2.11240179f * cb, 0.0f), 255.0f);
        } else {
            r_out = fminf(fmaxf(yy + 1.59602679f * cr, 0.0f), 255.0f);
            g_out = fminf(fmaxf(yy - 0.39176229f * cb - 0.81296765f * cr, 0.0f), 255.0f);
            b_out = fminf(fmaxf(yy + 2.01723214f * cb, 0.0f), 255.0f);
        }
    }
}

extern "C" __global__ void bgr_crop_resize_nchw_norm(
    const unsigned char* __restrict__ bgr,
    float* __restrict__ out_nchw,
    int src_w,
    int src_h,
    int crop_x1,
    int crop_y1,
    int crop_w,
    int crop_h,
    int dst_w,
    int dst_h,
    int write_flip
) {
    int x = blockIdx.x * blockDim.x + threadIdx.x;
    int y = blockIdx.y * blockDim.y + threadIdx.y;
    if (x >= dst_w || y >= dst_h) return;

    float sx = (float)crop_x1 + (x + 0.5f) * ((float)crop_w / (float)dst_w) - 0.5f;
    float sy = (float)crop_y1 + (y + 0.5f) * ((float)crop_h / (float)dst_h) - 0.5f;
    float min_x = (float)crop_x1;
    float max_x = (float)min(crop_x1 + crop_w - 1, src_w - 1);
    float min_y = (float)crop_y1;
    float max_y = (float)min(crop_y1 + crop_h - 1, src_h - 1);
    sx = fminf(fmaxf(sx, min_x), max_x);
    sy = fminf(fmaxf(sy, min_y), max_y);

    int x0 = (int)floorf(sx);
    int y0 = (int)floorf(sy);
    int x1 = min(x0 + 1, (int)max_x);
    int y1 = min(y0 + 1, (int)max_y);
    float dx = sx - (float)x0;
    float dy = sy - (float)y0;

    int i00 = (y0 * src_w + x0) * 3;
    int i01 = (y0 * src_w + x1) * 3;
    int i10 = (y1 * src_w + x0) * 3;
    int i11 = (y1 * src_w + x1) * 3;

    float b = ((1.0f - dy) * ((1.0f - dx) * bgr[i00]     + dx * bgr[i01])     + dy * ((1.0f - dx) * bgr[i10]     + dx * bgr[i11]))     * (1.0f / 255.0f);
    float g = ((1.0f - dy) * ((1.0f - dx) * bgr[i00 + 1] + dx * bgr[i01 + 1]) + dy * ((1.0f - dx) * bgr[i10 + 1] + dx * bgr[i11 + 1])) * (1.0f / 255.0f);
    float r = ((1.0f - dy) * ((1.0f - dx) * bgr[i00 + 2] + dx * bgr[i01 + 2]) + dy * ((1.0f - dx) * bgr[i10 + 2] + dx * bgr[i11 + 2])) * (1.0f / 255.0f);

    write_nchw_norm(out_nchw, 0, dst_w, dst_h, x, y, r, g, b);
    if (write_flip) {
        write_nchw_norm(out_nchw, 1, dst_w, dst_h, (dst_w - 1) - x, y, r, g, b);
    }
}

extern "C" __global__ void nv12_crop_resize_nchw_norm(
    const unsigned char* __restrict__ y_plane,
    int y_stride,
    const unsigned char* __restrict__ uv_plane,
    int uv_stride,
    float* __restrict__ out_nchw,
    int src_w,
    int src_h,
    int crop_x1,
    int crop_y1,
    int crop_w,
    int crop_h,
    int dst_w,
    int dst_h,
    int full_range,
    int bt709,
    int write_flip
) {
    int x = blockIdx.x * blockDim.x + threadIdx.x;
    int y = blockIdx.y * blockDim.y + threadIdx.y;
    if (x >= dst_w || y >= dst_h) return;

    float sx = (float)crop_x1 + (x + 0.5f) * ((float)crop_w / (float)dst_w) - 0.5f;
    float sy = (float)crop_y1 + (y + 0.5f) * ((float)crop_h / (float)dst_h) - 0.5f;
    float min_x = (float)crop_x1;
    float max_x = (float)min(crop_x1 + crop_w - 1, src_w - 1);
    float min_y = (float)crop_y1;
    float max_y = (float)min(crop_y1 + crop_h - 1, src_h - 1);
    sx = fminf(fmaxf(sx, min_x), max_x);
    sy = fminf(fmaxf(sy, min_y), max_y);

    int x0 = (int)floorf(sx);
    int y0 = (int)floorf(sy);
    int x1 = min(x0 + 1, (int)max_x);
    int y1 = min(y0 + 1, (int)max_y);
    float dx = sx - (float)x0;
    float dy = sy - (float)y0;

    float r00, g00, b00, r01, g01, b01, r10, g10, b10, r11, g11, b11;
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x0, y0, full_range, bt709, r00, g00, b00);
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x1, y0, full_range, bt709, r01, g01, b01);
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x0, y1, full_range, bt709, r10, g10, b10);
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x1, y1, full_range, bt709, r11, g11, b11);

    float r = ((1.0f - dy) * ((1.0f - dx) * r00 + dx * r01) + dy * ((1.0f - dx) * r10 + dx * r11)) * (1.0f / 255.0f);
    float g = ((1.0f - dy) * ((1.0f - dx) * g00 + dx * g01) + dy * ((1.0f - dx) * g10 + dx * g11)) * (1.0f / 255.0f);
    float b = ((1.0f - dy) * ((1.0f - dx) * b00 + dx * b01) + dy * ((1.0f - dx) * b10 + dx * b11)) * (1.0f / 255.0f);

    write_nchw_norm(out_nchw, 0, dst_w, dst_h, x, y, r, g, b);
    if (write_flip) {
        write_nchw_norm(out_nchw, 1, dst_w, dst_h, (dst_w - 1) - x, y, r, g, b);
    }
}

extern "C" __global__ void nv12_to_bgr_resize_u8(
    const unsigned char* __restrict__ y_plane,
    int y_stride,
    const unsigned char* __restrict__ uv_plane,
    int uv_stride,
    unsigned char* __restrict__ out_bgr,
    int src_w,
    int src_h,
    int crop_x1,
    int crop_y1,
    int crop_w,
    int crop_h,
    int dst_w,
    int dst_h,
    int full_range,
    int bt709
) {
    int x = blockIdx.x * blockDim.x + threadIdx.x;
    int y = blockIdx.y * blockDim.y + threadIdx.y;
    if (x >= dst_w || y >= dst_h) return;

    float sx = (float)crop_x1 + (x + 0.5f) * ((float)crop_w / (float)dst_w) - 0.5f;
    float sy = (float)crop_y1 + (y + 0.5f) * ((float)crop_h / (float)dst_h) - 0.5f;
    float max_x = (float)min(crop_x1 + crop_w - 1, src_w - 1);
    float max_y = (float)min(crop_y1 + crop_h - 1, src_h - 1);
    sx = fminf(fmaxf(sx, (float)crop_x1), max_x);
    sy = fminf(fmaxf(sy, (float)crop_y1), max_y);
    int x0 = (int)floorf(sx);
    int y0 = (int)floorf(sy);
    int x1 = min(x0 + 1, (int)max_x);
    int y1 = min(y0 + 1, (int)max_y);
    float dx = sx - (float)x0;
    float dy = sy - (float)y0;

    float r00, g00, b00, r01, g01, b01, r10, g10, b10, r11, g11, b11;
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x0, y0, full_range, bt709, r00, g00, b00);
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x1, y0, full_range, bt709, r01, g01, b01);
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x0, y1, full_range, bt709, r10, g10, b10);
    nv12_sample_rgb(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x1, y1, full_range, bt709, r11, g11, b11);

    float r = (1.0f - dy) * ((1.0f - dx) * r00 + dx * r01) + dy * ((1.0f - dx) * r10 + dx * r11);
    float g = (1.0f - dy) * ((1.0f - dx) * g00 + dx * g01) + dy * ((1.0f - dx) * g10 + dx * g11);
    float b = (1.0f - dy) * ((1.0f - dx) * b00 + dx * b01) + dy * ((1.0f - dx) * b10 + dx * b11);

    int out_idx = (y * dst_w + x) * 3;
    out_bgr[out_idx]     = (unsigned char)fminf(fmaxf(b + 0.5f, 0.0f), 255.0f);
    out_bgr[out_idx + 1] = (unsigned char)fminf(fmaxf(g + 0.5f, 0.0f), 255.0f);
    out_bgr[out_idx + 2] = (unsigned char)fminf(fmaxf(r + 0.5f, 0.0f), 255.0f);
}

extern "C" __global__ void nv12_to_gray_area_u8(
    const unsigned char* __restrict__ y_plane,
    int y_stride,
    unsigned char* __restrict__ out_gray,
    int src_w,
    int src_h,
    int roi_x0,
    int roi_y0,
    int roi_w,
    int roi_h,
    int dst_w,
    int dst_h,
    int full_range
) {
    int dx = blockIdx.x * blockDim.x + threadIdx.x;
    int dy = blockIdx.y * blockDim.y + threadIdx.y;
    if (dx >= dst_w || dy >= dst_h) return;

    float sx0 = (float)dx * ((float)roi_w / (float)dst_w);
    float sx1 = (float)(dx + 1) * ((float)roi_w / (float)dst_w);
    float sy0 = (float)dy * ((float)roi_h / (float)dst_h);
    float sy1 = (float)(dy + 1) * ((float)roi_h / (float)dst_h);
    int ix0 = (int)floorf(sx0);
    int ix1 = min((int)ceilf(sx1), roi_w);
    int iy0 = (int)floorf(sy0);
    int iy1 = min((int)ceilf(sy1), roi_h);

    float sum = 0.0f;
    float wsum = 0.0f;
    for (int sy = iy0; sy < iy1; ++sy) {
        float wy = fmaxf(0.0f, fminf(sy1, (float)(sy + 1)) - fmaxf(sy0, (float)sy));
        int py = min(roi_y0 + sy, src_h - 1);
        const unsigned char* row = y_plane + py * y_stride;
        for (int sx = ix0; sx < ix1; ++sx) {
            float wx = fmaxf(0.0f, fminf(sx1, (float)(sx + 1)) - fmaxf(sx0, (float)sx));
            float w = wx * wy;
            int px = min(roi_x0 + sx, src_w - 1);
            float yv = (float)row[px];
            if (!full_range) {
                yv = fminf(fmaxf(1.16438356f * (yv - 16.0f), 0.0f), 255.0f);
            }
            sum += yv * w;
            wsum += w;
        }
    }
    float val = (wsum > 0.0f) ? (sum / wsum) : 0.0f;
    out_gray[dy * dst_w + dx] = (unsigned char)fminf(fmaxf(val + 0.5f, 0.0f), 255.0f);
}
"#;

pub struct CudaKernels {
    _module: Arc<CudaModule>,
    pub bgr_crop_resize_nchw_norm: CudaFunction,
    pub nv12_crop_resize_nchw_norm: CudaFunction,
    pub nv12_to_bgr_resize_u8: CudaFunction,
    pub nv12_to_gray_area_u8: CudaFunction,
}

impl CudaKernels {
    pub fn load_or_compile(ctx: &Arc<CudaContext>, cache_dir: Option<&Path>) -> Result<Self> {
        let ptx = if let Some(dir) = cache_dir {
            let ptx_path = dir.join("aavin_kernels_v1.ptx");
            if ptx_path.exists() {
                let bytes = std::fs::read_to_string(&ptx_path)
                    .with_context(|| format!("read cached PTX {}", ptx_path.display()))?;
                Ptx::from_src(bytes)
            } else {
                let compiled = compile_ptx(CUDA_KERNEL_SRC).context("NVRTC compile_ptx failed")?;
                let _ = std::fs::create_dir_all(dir);
                let _ = std::fs::write(&ptx_path, compiled.to_src());
                compiled
            }
        } else {
            compile_ptx(CUDA_KERNEL_SRC).context("NVRTC compile_ptx failed")?
        };

        let module = ctx.load_module(ptx).context("load CUDA PTX module")?;
        Ok(Self {
            bgr_crop_resize_nchw_norm: module.load_function("bgr_crop_resize_nchw_norm")?,
            nv12_crop_resize_nchw_norm: module.load_function("nv12_crop_resize_nchw_norm")?,
            nv12_to_bgr_resize_u8: module.load_function("nv12_to_bgr_resize_u8")?,
            nv12_to_gray_area_u8: module.load_function("nv12_to_gray_area_u8")?,
            _module: module,
        })
    }
}
