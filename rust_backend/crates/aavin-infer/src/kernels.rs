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
    out_nchw[base]             = (r01 - 0.485f) / 0.229f;
    out_nchw[base + plane]     = (g01 - 0.456f) / 0.224f;
    out_nchw[base + 2 * plane] = (b01 - 0.406f) / 0.225f;
}

__device__ __forceinline__ void write_with_flip_mode(
    float* __restrict__ out_nchw,
    int dst_w,
    int dst_h,
    int x,
    int y,
    int flip_mode,
    float r01,
    float g01,
    float b01
) {
    if (flip_mode == 2) {
        write_nchw_norm(out_nchw, 0, dst_w, dst_h, (dst_w - 1) - x, y, r01, g01, b01);
    } else {
        write_nchw_norm(out_nchw, 0, dst_w, dst_h, x, y, r01, g01, b01);
        if (flip_mode == 1) {
            write_nchw_norm(out_nchw, 1, dst_w, dst_h, (dst_w - 1) - x, y, r01, g01, b01);
        }
    }
}

__device__ __forceinline__ void nv12_sample_bgr_u8(
    const unsigned char* __restrict__ y_plane, int y_stride,
    const unsigned char* __restrict__ uv_plane, int uv_stride,
    int w, int h, int px, int py,
    int full_range, int bt709,
    int& b_out, int& g_out, int& r_out
) {
    px = min(max(px, 0), w - 1);
    py = min(max(py, 0), h - 1);
    int yv = (int)y_plane[py * y_stride + px];
    int cw = max(w >> 1, 1);
    int ch = max(h >> 1, 1);

    if (!full_range && !bt709) {
        // Match FFmpeg/OpenCV libswscale unscaled yuv420p -> bgr24 studio-range BT.601 path.
        int cx = min(px >> 1, cw - 1);
        int cy = min(py >> 1, ch - 1);
        const unsigned char* uvr = uv_plane + cy * uv_stride;
        int u = (int)uvr[cx * 2];
        int v = (int)uvr[cx * 2 + 1];
        int yy = ((yv - 16) * 8 * 9539) >> 16;
        int cb = (u - 128) * 8;
        int cr = (v - 128) * 8;
        b_out = min(max(yy + ((cb * 16525) >> 16), 0), 255);
        g_out = min(max(yy + ((cb * -3209) >> 16) + ((cr * -6660) >> 16), 0), 255);
        r_out = min(max(yy + ((cr * 13075) >> 16), 0), 255);
        return;
    }

    float y_val = (float)yv;
    float ux = ((float)px + 0.5f) * 0.5f - 0.5f;
    float uy = ((float)py + 0.5f) * 0.5f - 0.5f;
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
    float rf, gf, bf;
    if (full_range) {
        if (bt709) {
            rf = y_val + 1.5748f * cr;
            gf = y_val - 0.187324f * cb - 0.468124f * cr;
            bf = y_val + 1.8556f * cb;
        } else {
            rf = y_val + 1.402f * cr;
            gf = y_val - 0.344136f * cb - 0.714136f * cr;
            bf = y_val + 1.772f * cb;
        }
    } else {
        float yy = 1.16438356f * (y_val - 16.0f);
        rf = yy + 1.79274107f * cr;
        gf = yy - 0.21324861f * cb - 0.53290933f * cr;
        bf = yy + 2.11240179f * cb;
    }
    r_out = min(max((int)rintf(rf), 0), 255);
    g_out = min(max((int)rintf(gf), 0), 255);
    b_out = min(max((int)rintf(bf), 0), 255);
}

__device__ __forceinline__ void cv_area_span(
    int d_idx, double scale, int ssize,
    int& start_idx, int& end_idx_excl, double& fs_start, double& fs_end, double& cell
) {
    fs_start = (double)d_idx * scale;
    fs_end = fs_start + scale;
    cell = fmax(fmin(scale, (double)ssize - fs_start), 1e-6);
    int s1 = (int)ceil(fs_start);
    int s2 = min((int)floor(fs_end), ssize - 1);
    s1 = min(s1, s2);
    start_idx = ((double)s1 - fs_start > 1e-3) ? (s1 - 1) : s1;
    end_idx_excl = (fs_end - (double)s2 > 1e-3) ? (s2 + 1) : s2;
}

__device__ __forceinline__ float cv_area_weight(
    int s_idx, double fs_start, double fs_end, double cell
) {
    double ov = fmin(fs_end, (double)(s_idx + 1)) - fmax(fs_start, (double)s_idx);
    return (float)(fmin(fmax(ov, 0.0), cell) / cell);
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
    int flip_mode
) {
    int x = blockIdx.x * blockDim.x + threadIdx.x;
    int y = blockIdx.y * blockDim.y + threadIdx.y;
    if (x >= dst_w || y >= dst_h) return;

    float scale_x = (float)crop_w / (float)dst_w;
    float scale_y = (float)crop_h / (float)dst_h;
    float sx = (float)crop_x1 + ((x + 0.5f) * scale_x - 0.5f);
    float sy = (float)crop_y1 + ((y + 0.5f) * scale_y - 0.5f);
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
    float w1 = sx - (float)x0;
    float w0 = 1.0f - w1;
    float h1 = sy - (float)y0;
    float h0 = 1.0f - h1;

    int i00 = (y0 * src_w + x0) * 3;
    int i01 = (y0 * src_w + x1) * 3;
    int i10 = (y1 * src_w + x0) * 3;
    int i11 = (y1 * src_w + x1) * 3;

    const float inv255 = 1.0f / 255.0f;
    float b00 = (float)bgr[i00]     * inv255, g00 = (float)bgr[i00 + 1] * inv255, r00 = (float)bgr[i00 + 2] * inv255;
    float b01 = (float)bgr[i01]     * inv255, g01 = (float)bgr[i01 + 1] * inv255, r01 = (float)bgr[i01 + 2] * inv255;
    float b10 = (float)bgr[i10]     * inv255, g10 = (float)bgr[i10 + 1] * inv255, r10 = (float)bgr[i10 + 2] * inv255;
    float b11 = (float)bgr[i11]     * inv255, g11 = (float)bgr[i11 + 1] * inv255, r11 = (float)bgr[i11 + 2] * inv255;

    float r = h0 * (w0 * r00 + w1 * r01) + h1 * (w0 * r10 + w1 * r11);
    float g = h0 * (w0 * g00 + w1 * g01) + h1 * (w0 * g10 + w1 * g11);
    float b = h0 * (w0 * b00 + w1 * b01) + h1 * (w0 * b10 + w1 * b11);

    write_with_flip_mode(out_nchw, dst_w, dst_h, x, y, flip_mode, r, g, b);
}

extern "C" __global__ void bgr_crop_resize_area_nchw_norm(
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
    int flip_mode
) {
    int x = blockIdx.x * blockDim.x + threadIdx.x;
    int y = blockIdx.y * blockDim.y + threadIdx.y;
    if (x >= dst_w || y >= dst_h) return;

    int ix0, ix1, iy0, iy1;
    double fsx0, fsx1, cell_x, fsy0, fsy1, cell_y;
    cv_area_span(x, (double)crop_w / (double)dst_w, crop_w, ix0, ix1, fsx0, fsx1, cell_x);
    cv_area_span(y, (double)crop_h / (double)dst_h, crop_h, iy0, iy1, fsy0, fsy1, cell_y);

    int x_count = ix1 - ix0;
    float wx_buf[16];
    if (x_count <= 16) {
        for (int k = 0; k < x_count; ++k) {
            wx_buf[k] = cv_area_weight(ix0 + k, fsx0, fsx1, cell_x);
        }
    }

    float b_acc = 0.0f, g_acc = 0.0f, r_acc = 0.0f;
    for (int cy = iy0; cy < iy1; ++cy) {
        float wy = cv_area_weight(cy, fsy0, fsy1, cell_y);
        int py = min(max(crop_y1 + cy, 0), src_h - 1);
        float rb = 0.0f, rg = 0.0f, rr = 0.0f;
        for (int k = 0; k < x_count; ++k) {
            int cx = ix0 + k;
            float wx = (x_count <= 16) ? wx_buf[k] : cv_area_weight(cx, fsx0, fsx1, cell_x);
            int px = min(max(crop_x1 + cx, 0), src_w - 1);
            int idx = (py * src_w + px) * 3;
            rb = __fadd_rn(rb, __fmul_rn((float)bgr[idx], wx));
            rg = __fadd_rn(rg, __fmul_rn((float)bgr[idx + 1], wx));
            rr = __fadd_rn(rr, __fmul_rn((float)bgr[idx + 2], wx));
        }
        b_acc = __fadd_rn(b_acc, __fmul_rn(rb, wy));
        g_acc = __fadd_rn(g_acc, __fmul_rn(rg, wy));
        r_acc = __fadd_rn(r_acc, __fmul_rn(rr, wy));
    }

    const float inv255 = 1.0f / 255.0f;
    float r = __fmul_rn((float)min(max((int)rintf(r_acc), 0), 255), inv255);
    float g = __fmul_rn((float)min(max((int)rintf(g_acc), 0), 255), inv255);
    float b = __fmul_rn((float)min(max((int)rintf(b_acc), 0), 255), inv255);
    write_with_flip_mode(out_nchw, dst_w, dst_h, x, y, flip_mode, r, g, b);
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
    int flip_mode
) {
    int x = blockIdx.x * blockDim.x + threadIdx.x;
    int y = blockIdx.y * blockDim.y + threadIdx.y;
    if (x >= dst_w || y >= dst_h) return;

    float scale_x = (float)crop_w / (float)dst_w;
    float scale_y = (float)crop_h / (float)dst_h;
    float sx = (float)crop_x1 + ((x + 0.5f) * scale_x - 0.5f);
    float sy = (float)crop_y1 + ((y + 0.5f) * scale_y - 0.5f);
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
    float w1 = sx - (float)x0;
    float w0 = 1.0f - w1;
    float h1 = sy - (float)y0;
    float h0 = 1.0f - h1;

    int b00, g00, r00, b01, g01, r01, b10, g10, r10, b11, g11, r11;
    nv12_sample_bgr_u8(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x0, y0, full_range, bt709, b00, g00, r00);
    nv12_sample_bgr_u8(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x1, y0, full_range, bt709, b01, g01, r01);
    nv12_sample_bgr_u8(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x0, y1, full_range, bt709, b10, g10, r10);
    nv12_sample_bgr_u8(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x1, y1, full_range, bt709, b11, g11, r11);

    const float inv255 = 1.0f / 255.0f;
    float r = h0 * (w0 * ((float)r00 * inv255) + w1 * ((float)r01 * inv255)) + h1 * (w0 * ((float)r10 * inv255) + w1 * ((float)r11 * inv255));
    float g = h0 * (w0 * ((float)g00 * inv255) + w1 * ((float)g01 * inv255)) + h1 * (w0 * ((float)g10 * inv255) + w1 * ((float)g11 * inv255));
    float b = h0 * (w0 * ((float)b00 * inv255) + w1 * ((float)b01 * inv255)) + h1 * (w0 * ((float)b10 * inv255) + w1 * ((float)b11 * inv255));

    write_with_flip_mode(out_nchw, dst_w, dst_h, x, y, flip_mode, r, g, b);
}

extern "C" __global__ void nv12_crop_area_nchw_norm(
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
    int flip_mode
) {
    int x = blockIdx.x * blockDim.x + threadIdx.x;
    int y = blockIdx.y * blockDim.y + threadIdx.y;
    if (x >= dst_w || y >= dst_h) return;

    int ix0, ix1, iy0, iy1;
    double fsx0, fsx1, cell_x, fsy0, fsy1, cell_y;
    cv_area_span(x, (double)crop_w / (double)dst_w, crop_w, ix0, ix1, fsx0, fsx1, cell_x);
    cv_area_span(y, (double)crop_h / (double)dst_h, crop_h, iy0, iy1, fsy0, fsy1, cell_y);

    int x_count = ix1 - ix0;
    float wx_buf[16];
    if (x_count <= 16) {
        for (int k = 0; k < x_count; ++k) {
            wx_buf[k] = cv_area_weight(ix0 + k, fsx0, fsx1, cell_x);
        }
    }

    float b_acc = 0.0f, g_acc = 0.0f, r_acc = 0.0f;
    for (int cy = iy0; cy < iy1; ++cy) {
        float wy = cv_area_weight(cy, fsy0, fsy1, cell_y);
        int py = min(max(crop_y1 + cy, 0), src_h - 1);
        float rb = 0.0f, rg = 0.0f, rr = 0.0f;
        for (int k = 0; k < x_count; ++k) {
            int cx = ix0 + k;
            float wx = (x_count <= 16) ? wx_buf[k] : cv_area_weight(cx, fsx0, fsx1, cell_x);
            int px = min(max(crop_x1 + cx, 0), src_w - 1);
            int b, g, r;
            nv12_sample_bgr_u8(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, px, py, full_range, bt709, b, g, r);
            rb = __fadd_rn(rb, __fmul_rn((float)b, wx));
            rg = __fadd_rn(rg, __fmul_rn((float)g, wx));
            rr = __fadd_rn(rr, __fmul_rn((float)r, wx));
        }
        b_acc = __fadd_rn(b_acc, __fmul_rn(rb, wy));
        g_acc = __fadd_rn(g_acc, __fmul_rn(rg, wy));
        r_acc = __fadd_rn(r_acc, __fmul_rn(rr, wy));
    }

    const float inv255 = 1.0f / 255.0f;
    float r = __fmul_rn((float)min(max((int)rintf(r_acc), 0), 255), inv255);
    float g = __fmul_rn((float)min(max((int)rintf(g_acc), 0), 255), inv255);
    float b = __fmul_rn((float)min(max((int)rintf(b_acc), 0), 255), inv255);
    write_with_flip_mode(out_nchw, dst_w, dst_h, x, y, flip_mode, r, g, b);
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

    int b00, g00, r00, b01, g01, r01, b10, g10, r10, b11, g11, r11;
    nv12_sample_bgr_u8(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x0, y0, full_range, bt709, b00, g00, r00);
    nv12_sample_bgr_u8(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x1, y0, full_range, bt709, b01, g01, r01);
    nv12_sample_bgr_u8(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x0, y1, full_range, bt709, b10, g10, r10);
    nv12_sample_bgr_u8(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, x1, y1, full_range, bt709, b11, g11, r11);

    float r = (1.0f - dy) * ((1.0f - dx) * (float)r00 + dx * (float)r01) + dy * ((1.0f - dx) * (float)r10 + dx * (float)r11);
    float g = (1.0f - dy) * ((1.0f - dx) * (float)g00 + dx * (float)g01) + dy * ((1.0f - dx) * (float)g10 + dx * (float)g11);
    float b = (1.0f - dy) * ((1.0f - dx) * (float)b00 + dx * (float)b01) + dy * ((1.0f - dx) * (float)b10 + dx * (float)b11);

    int out_idx = (y * dst_w + x) * 3;
    out_bgr[out_idx]     = (unsigned char)min(max((int)rintf(b), 0), 255);
    out_bgr[out_idx + 1] = (unsigned char)min(max((int)rintf(g), 0), 255);
    out_bgr[out_idx + 2] = (unsigned char)min(max((int)rintf(r), 0), 255);
}

extern "C" __global__ void nv12_area_crop_to_bgr_u8(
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

    int ix0, ix1, iy0, iy1;
    double fsx0, fsx1, cell_x, fsy0, fsy1, cell_y;
    cv_area_span(x, (double)crop_w / (double)dst_w, crop_w, ix0, ix1, fsx0, fsx1, cell_x);
    cv_area_span(y, (double)crop_h / (double)dst_h, crop_h, iy0, iy1, fsy0, fsy1, cell_y);

    int x_count = ix1 - ix0;
    float wx_buf[16];
    if (x_count <= 16) {
        for (int k = 0; k < x_count; ++k) {
            wx_buf[k] = cv_area_weight(ix0 + k, fsx0, fsx1, cell_x);
        }
    }

    float b_acc = 0.0f, g_acc = 0.0f, r_acc = 0.0f;
    for (int cy = iy0; cy < iy1; ++cy) {
        float wy = cv_area_weight(cy, fsy0, fsy1, cell_y);
        int py = min(max(crop_y1 + cy, 0), src_h - 1);
        float rb = 0.0f, rg = 0.0f, rr = 0.0f;
        for (int k = 0; k < x_count; ++k) {
            int cx = ix0 + k;
            float wx = (x_count <= 16) ? wx_buf[k] : cv_area_weight(cx, fsx0, fsx1, cell_x);
            int px = min(max(crop_x1 + cx, 0), src_w - 1);
            int b, g, r;
            nv12_sample_bgr_u8(y_plane, y_stride, uv_plane, uv_stride, src_w, src_h, px, py, full_range, bt709, b, g, r);
            rb = __fadd_rn(rb, __fmul_rn((float)b, wx));
            rg = __fadd_rn(rg, __fmul_rn((float)g, wx));
            rr = __fadd_rn(rr, __fmul_rn((float)r, wx));
        }
        b_acc = __fadd_rn(b_acc, __fmul_rn(rb, wy));
        g_acc = __fadd_rn(g_acc, __fmul_rn(rg, wy));
        r_acc = __fadd_rn(r_acc, __fmul_rn(rr, wy));
    }

    int out_idx = (y * dst_w + x) * 3;
    out_bgr[out_idx]     = (unsigned char)min(max((int)rintf(b_acc), 0), 255);
    out_bgr[out_idx + 1] = (unsigned char)min(max((int)rintf(g_acc), 0), 255);
    out_bgr[out_idx + 2] = (unsigned char)min(max((int)rintf(r_acc), 0), 255);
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
    pub bgr_crop_resize_area_nchw_norm: CudaFunction,
    pub nv12_crop_resize_nchw_norm: CudaFunction,
    pub nv12_crop_area_nchw_norm: CudaFunction,
    pub nv12_to_bgr_resize_u8: CudaFunction,
    pub nv12_area_crop_to_bgr_u8: CudaFunction,
    pub nv12_to_gray_area_u8: CudaFunction,
}

const fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(0x100000001b3);
        i += 1;
    }
    h
}

const KERNEL_PTX_NAME: u64 = fnv1a_64(CUDA_KERNEL_SRC.as_bytes());

fn write_ptx_atomically(ptx_path: &Path, src: &str) -> Result<()> {
    if let Some(parent) = ptx_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp_path = ptx_path.with_extension(format!("ptx.tmp.{}", std::process::id()));
    std::fs::write(&tmp_path, src)?;
    std::fs::rename(&tmp_path, ptx_path)?;
    Ok(())
}

impl CudaKernels {
    pub fn load_or_compile(ctx: &Arc<CudaContext>, cache_dir: Option<&Path>) -> Result<Self> {
        let module = if let Some(dir) = cache_dir {
            let ptx_path = dir.join(format!("aavin_kernels_{KERNEL_PTX_NAME:016x}.ptx"));
            let cached_module = if ptx_path.exists() {
                match std::fs::read_to_string(&ptx_path) {
                    Ok(bytes) => ctx.load_module(Ptx::from_src(bytes)).ok(),
                    Err(_) => None,
                }
            } else {
                None
            };
            if let Some(m) = cached_module {
                m
            } else {
                if ptx_path.exists() {
                    eprintln!(
                        "[CUDA] Removing invalid cached PTX and recompiling: {}",
                        ptx_path.display()
                    );
                    let _ = std::fs::remove_file(&ptx_path);
                }
                let compiled = compile_ptx(CUDA_KERNEL_SRC).context("NVRTC compile_ptx failed")?;
                let _ = write_ptx_atomically(&ptx_path, &compiled.to_src());
                ctx.load_module(compiled)
                    .context("load compiled CUDA PTX module")?
            }
        } else {
            let compiled = compile_ptx(CUDA_KERNEL_SRC).context("NVRTC compile_ptx failed")?;
            ctx.load_module(compiled).context("load CUDA PTX module")?
        };

        Ok(Self {
            bgr_crop_resize_nchw_norm: module.load_function("bgr_crop_resize_nchw_norm")?,
            bgr_crop_resize_area_nchw_norm: module
                .load_function("bgr_crop_resize_area_nchw_norm")?,
            nv12_crop_resize_nchw_norm: module.load_function("nv12_crop_resize_nchw_norm")?,
            nv12_crop_area_nchw_norm: module.load_function("nv12_crop_area_nchw_norm")?,
            nv12_to_bgr_resize_u8: module.load_function("nv12_to_bgr_resize_u8")?,
            nv12_area_crop_to_bgr_u8: module.load_function("nv12_area_crop_to_bgr_u8")?,
            nv12_to_gray_area_u8: module.load_function("nv12_to_gray_area_u8")?,
            _module: module,
        })
    }
}
