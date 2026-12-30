use std::collections::VecDeque;

use aavin_core::BgrImage;

/// Exact port of `web_dashboard/app.py:bilinear_resize_half_pixel`.
/// Input: tightly packed RGB/BGR u8 `(src_h, src_w, 3)`.
/// Output: CHW f32 in `[0.0, 1.0]` matching PyTorch `interpolate(..., align_corners=False)`.
pub fn bilinear_resize_half_pixel(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> Vec<f32> {
    let plane = dst_w * dst_h;
    let mut out = vec![0.0f32; 3 * plane];
    let scale_x = src_w as f32 / dst_w as f32;
    let scale_y = src_h as f32 / dst_h as f32;

    for y in 0..dst_h {
        let sy = ((y as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (src_h - 1) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let dy = sy - y0 as f32;
        for x in 0..dst_w {
            let sx = ((x as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (src_w - 1) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let dx = sx - x0 as f32;

            let i00 = (y0 * src_w + x0) * 3;
            let i01 = (y0 * src_w + x1) * 3;
            let i10 = (y1 * src_w + x0) * 3;
            let i11 = (y1 * src_w + x1) * 3;
            let out_idx = y * dst_w + x;

            for c in 0..3 {
                let top = (1.0 - dx) * src[i00 + c] as f32 + dx * src[i01 + c] as f32;
                let bot = (1.0 - dx) * src[i10 + c] as f32 + dx * src[i11 + c] as f32;
                out[c * plane + out_idx] = ((1.0 - dy) * top + dy * bot) * (1.0 / 255.0);
            }
        }
    }
    out
}

#[inline]
fn bgr_to_gray_pixel(b: u8, g: u8, r: u8) -> u8 {
    // OpenCV exact fixed-point BT.601 conversion
    (((4899u32 * r as u32 + 9617u32 * g as u32 + 1868u32 * b as u32 + 8192u32) >> 14).min(255))
        as u8
}

#[inline]
fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

#[inline]
fn lab_f(t: f32) -> f32 {
    const T_THR: f32 = 0.008_856_452; // (6/29)^3
    if t > T_THR {
        t.cbrt()
    } else {
        7.787037 * t + 16.0 / 116.0
    }
}

#[inline]
fn lab_f_inv(t: f32) -> f32 {
    const D: f32 = 6.0 / 29.0;
    if t > D {
        t * t * t
    } else {
        3.0 * D * D * (t - 16.0 / 116.0)
    }
}

/// Convert BGR u8 to OpenCV 8-bit CIE Lab `(L in 0..255, a in 0..255, b in 0..255)`.
pub fn bgr_to_lab_u8(src: &BgrImage) -> Vec<[u8; 3]> {
    let mut out = Vec::with_capacity(src.width * src.height);
    for px in src.data.as_chunks::<3>().0 {
        let b = srgb_to_linear(px[0] as f32 / 255.0);
        let g = srgb_to_linear(px[1] as f32 / 255.0);
        let r = srgb_to_linear(px[2] as f32 / 255.0);

        // OpenCV D65 RGB->XYZ normalized by Xn=0.950456, Yn=1.0, Zn=1.088754
        let x = (0.412453 * r + 0.357580 * g + 0.180423 * b) / 0.950456;
        let y = 0.212671 * r + 0.715160 * g + 0.072169 * b;
        let z = (0.019334 * r + 0.119193 * g + 0.950227 * b) / 1.088754;

        let fx = lab_f(x);
        let fy = lab_f(y);
        let fz = lab_f(z);

        let l = (116.0 * fy - 16.0).clamp(0.0, 100.0);
        let a = 500.0 * (fx - fy);
        let bb = 200.0 * (fy - fz);

        out.push([
            (l * 2.55).round().clamp(0.0, 255.0) as u8,
            (a + 128.0).round().clamp(0.0, 255.0) as u8,
            (bb + 128.0).round().clamp(0.0, 255.0) as u8,
        ]);
    }
    out
}

/// Convert OpenCV 8-bit CIE Lab back to BGR u8.
pub fn lab_u8_to_bgr(lab: &[[u8; 3]], width: usize, height: usize) -> BgrImage {
    let mut data = Vec::with_capacity(width * height * 3);
    for &[l_u8, a_u8, b_u8] in lab {
        let l = l_u8 as f32 * (100.0 / 255.0);
        let a = a_u8 as f32 - 128.0;
        let bb = b_u8 as f32 - 128.0;

        let fy = (l + 16.0) / 116.0;
        let fx = fy + a / 500.0;
        let fz = fy - bb / 200.0;

        let x = lab_f_inv(fx) * 0.950456;
        let y = lab_f_inv(fy);
        let z = lab_f_inv(fz) * 1.088754;

        let r = linear_to_srgb(3.240479 * x - 1.537_15 * y - 0.498535 * z);
        let g = linear_to_srgb(-0.969256 * x + 1.875992 * y + 0.041556 * z);
        let b = linear_to_srgb(0.055648 * x - 0.204043 * y + 1.057311 * z);

        data.push((b * 255.0).round().clamp(0.0, 255.0) as u8);
        data.push((g * 255.0).round().clamp(0.0, 255.0) as u8);
        data.push((r * 255.0).round().clamp(0.0, 255.0) as u8);
    }
    BgrImage {
        width,
        height,
        data,
    }
}

/// Pure-Rust CLAHE matching OpenCV's `cv2.createCLAHE(clipLimit, (tiles_x, tiles_y))`.
pub fn apply_clahe_u8(
    src: &[u8],
    width: usize,
    height: usize,
    clip_limit: f64,
    tiles_x: usize,
    tiles_y: usize,
) -> Vec<u8> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let hist_size = 256usize;
    let tile_w = width.div_ceil(tiles_x);
    let tile_h = height.div_ceil(tiles_y);
    let pad_w = tile_w * tiles_x;
    let pad_h = tile_h * tiles_y;
    let tile_area = (tile_w * tile_h) as i32;

    // Reflect-101 helper matching OpenCV copyMakeBorder(..., BORDER_REFLECT_101)
    let reflect = |idx: usize, len: usize| -> usize {
        if len <= 1 {
            return 0;
        }
        if idx < len {
            idx
        } else {
            let over = idx - (len - 1);
            (len - 1).saturating_sub(over % (len - 1).max(1))
        }
    };

    let clip_val = if clip_limit > 0.0 {
        ((clip_limit * tile_area as f64 / hist_size as f64) as i32).max(1)
    } else {
        i32::MAX
    };
    let lut_scale = 255.0f32 / (tile_area.max(1) as f32);

    let mut luts = vec![[0u8; 256]; tiles_x * tiles_y];
    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            let mut hist = [0i32; 256];
            let y0 = ty * tile_h;
            let x0 = tx * tile_w;
            for r in y0..(y0 + tile_h) {
                let rr = reflect(r, height);
                for c in x0..(x0 + tile_w) {
                    let cc = reflect(c, width);
                    hist[src[rr * width + cc] as usize] += 1;
                }
            }

            if clip_val < i32::MAX {
                let mut clipped = 0i32;
                for h in &mut hist {
                    if *h > clip_val {
                        clipped += *h - clip_val;
                        *h = clip_val;
                    }
                }
                let redist_batch = clipped / hist_size as i32;
                let mut residual = clipped - redist_batch * hist_size as i32;
                for h in &mut hist {
                    *h += redist_batch;
                }
                if residual > 0 {
                    let step = (hist_size as i32 / residual).max(1) as usize;
                    let mut i = 0usize;
                    while i < hist_size && residual > 0 {
                        hist[i] += 1;
                        residual -= 1;
                        i += step;
                    }
                }
            }

            let mut sum = 0i32;
            let lut = &mut luts[ty * tiles_x + tx];
            for i in 0..hist_size {
                sum += hist[i];
                lut[i] = (sum as f32 * lut_scale).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    let _ = (pad_w, pad_h);
    let mut dst = vec![0u8; width * height];
    let inv_tw = 1.0f32 / tile_w as f32;
    let inv_th = 1.0f32 / tile_h as f32;

    for y in 0..height {
        let tyf = y as f32 * inv_th - 0.5;
        let ty1_raw = tyf.floor() as isize;
        let ya = tyf - ty1_raw as f32;
        let ty1 = ty1_raw.clamp(0, tiles_y as isize - 1) as usize;
        let ty2 = (ty1_raw + 1).clamp(0, tiles_y as isize - 1) as usize;
        let wy1 = 1.0 - ya;

        for x in 0..width {
            let txf = x as f32 * inv_tw - 0.5;
            let tx1_raw = txf.floor() as isize;
            let xa = txf - tx1_raw as f32;
            let tx1 = tx1_raw.clamp(0, tiles_x as isize - 1) as usize;
            let tx2 = (tx1_raw + 1).clamp(0, tiles_x as isize - 1) as usize;
            let wx1 = 1.0 - xa;

            let v = src[y * width + x] as usize;
            let v11 = luts[ty1 * tiles_x + tx1][v] as f32;
            let v12 = luts[ty1 * tiles_x + tx2][v] as f32;
            let v21 = luts[ty2 * tiles_x + tx1][v] as f32;
            let v22 = luts[ty2 * tiles_x + tx2][v] as f32;

            let top = wx1 * v11 + xa * v12;
            let bot = wx1 * v21 + xa * v22;
            dst[y * width + x] = (wy1 * top + ya * bot).round().clamp(0.0, 255.0) as u8;
        }
    }
    dst
}

fn gamma_lut(gamma: f64) -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        *slot = (((i as f64 / 255.0).powf(gamma) * 255.0 + 0.5) as i32).clamp(0, 255) as u8;
    }
    lut
}

/// Exact port of `web_dashboard/app.py:enhance_crate_crop_for_inference`.
pub fn enhance_crate_crop_for_inference(crop: &BgrImage) -> (BgrImage, bool) {
    if crop.width < 16 || crop.height < 16 || crop.data.is_empty() {
        return (crop.clone(), false);
    }
    let mut sum = 0u64;
    let mut bright = 0u64;
    let mut count = 0u64;
    for y in (0..crop.height).step_by(2) {
        for x in (0..crop.width).step_by(2) {
            let [b, g, r] = crop.pixel(x, y);
            let gv = bgr_to_gray_pixel(b, g, r);
            sum += gv as u64;
            if gv >= 230 {
                bright += 1;
            }
            count += 1;
        }
    }
    let mean_gray = sum as f64 / count.max(1) as f64;
    let pct_bright = bright as f64 / count.max(1) as f64;
    if mean_gray < 165.0 && pct_bright < 0.15 {
        return (crop.clone(), false);
    }

    let gamma = if mean_gray >= 185.0 || pct_bright >= 0.25 {
        1.6
    } else {
        1.35
    };
    let lut = gamma_lut(gamma);
    let mut lab = bgr_to_lab_u8(crop);
    let l_plane: Vec<u8> = lab.iter().map(|p| p[0]).collect();
    let l_clahe = apply_clahe_u8(&l_plane, crop.width, crop.height, 3.0, 8, 8);
    for (pix, &lv) in lab.iter_mut().zip(l_clahe.iter()) {
        pix[0] = lut[lv as usize];
    }
    (lab_u8_to_bgr(&lab, crop.width, crop.height), true)
}

#[derive(Default)]
struct AreaResizeScratch {
    x_spans: Vec<(usize, usize, u64, u64)>,
    v_acc: Vec<u64>,
    last_x_params: (usize, usize),
}

#[inline]
fn bgr_to_luma_q14(b: u8, g: u8, r: u8) -> u32 {
    4899u32 * r as u32 + 9617u32 * g as u32 + 1868u32 * b as u32
}

/// Area-averaging downsample of a BGR crop directly to grayscale `(dst_w x dst_h)` into a
/// reusable output buffer, using exact separable fixed-point integer area averaging.
#[allow(clippy::too_many_arguments)]
fn crop_resize_area_gray_into(
    frame: &BgrImage,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    dst_w: usize,
    dst_h: usize,
    scratch: &mut AreaResizeScratch,
    out: &mut Vec<u8>,
) {
    let out_len = dst_w * dst_h;
    out.resize(out_len, 0);
    if out_len == 0
        || frame.width == 0
        || frame.height == 0
        || frame.data.len() < frame.width * frame.height * 3
    {
        out.fill(0);
        return;
    }

    let cx0 = x0.min(frame.width - 1);
    let cy0 = y0.min(frame.height - 1);
    let cx1 = x1.clamp(cx0 + 1, frame.width);
    let cy1 = y1.clamp(cy0 + 1, frame.height);
    let roi_w = cx1 - cx0;
    let roi_h = cy1 - cy0;

    if scratch.last_x_params != (roi_w, dst_w) || scratch.x_spans.len() != dst_w {
        scratch.x_spans.clear();
        scratch.x_spans.reserve(dst_w);
        for dx in 0..dst_w {
            let x_start = dx * roi_w;
            let x_end = (dx + 1) * roi_w;
            let ix0 = x_start / dst_w;
            let ix1 = x_end.div_ceil(dst_w).min(roi_w);
            let w_first = (((ix0 + 1) * dst_w).min(x_end) - x_start) as u64;
            let w_last = if ix1 > ix0 + 1 {
                (x_end - (ix1 - 1) * dst_w) as u64
            } else {
                0
            };
            scratch.x_spans.push((ix0, ix1, w_first, w_last));
        }
        scratch.last_x_params = (roi_w, dst_w);
    }

    scratch.v_acc.resize(dst_w, 0);
    let dst_w_u64 = dst_w as u64;
    let total_w = (roi_w as u64) * (roi_h as u64) * 16384u64;
    let half_w = total_w / 2;
    let stride = frame.width * 3;
    let x_spans = &scratch.x_spans;
    let v_acc = &mut scratch.v_acc[..dst_w];

    for dy in 0..dst_h {
        let y_start = dy * roi_h;
        let y_end = (dy + 1) * roi_h;
        let iy0 = y_start / dst_h;
        let iy1 = y_end.div_ceil(dst_h).min(roi_h);

        v_acc.fill(0);
        for sy in iy0..iy1 {
            let wy = (y_end.min((sy + 1) * dst_h) - y_start.max(sy * dst_h)) as u64;
            let row_base = (cy0 + sy) * stride + cx0 * 3;
            let row = &frame.data[row_base..row_base + roi_w * 3];

            for (dx, &(ix0, ix1, w_first, w_last)) in x_spans.iter().enumerate() {
                let p0 = ix0 * 3;
                let mut h_acc = bgr_to_luma_q14(row[p0], row[p0 + 1], row[p0 + 2]) as u64 * w_first;
                if ix1 > ix0 + 2 {
                    let mut mid_sum = 0u64;
                    for px in row[(ix0 + 1) * 3..(ix1 - 1) * 3].as_chunks::<3>().0 {
                        mid_sum += bgr_to_luma_q14(px[0], px[1], px[2]) as u64;
                    }
                    h_acc += mid_sum * dst_w_u64;
                }
                if ix1 > ix0 + 1 {
                    let pl = (ix1 - 1) * 3;
                    h_acc += bgr_to_luma_q14(row[pl], row[pl + 1], row[pl + 2]) as u64 * w_last;
                }
                v_acc[dx] += h_acc * wy;
            }
        }

        let out_row = &mut out[dy * dst_w..(dy + 1) * dst_w];
        for (slot, &acc) in out_row.iter_mut().zip(v_acc.iter()) {
            *slot = ((acc + half_w) / total_w).min(255) as u8;
        }
    }
}

/// Area-averaging downsample of a BGR crop directly to grayscale `(dst_w x dst_h)`,
/// matching OpenCV `cv2.cvtColor(cv2.resize(roi, (160, 120), INTER_AREA), BGR2GRAY)`.
pub fn crop_resize_area_gray(
    frame: &BgrImage,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    dst_w: usize,
    dst_h: usize,
) -> Vec<u8> {
    let mut scratch = AreaResizeScratch::default();
    let mut out = Vec::new();
    crop_resize_area_gray_into(frame, x0, y0, x1, y1, dst_w, dst_h, &mut scratch, &mut out);
    out
}

#[derive(Default)]
struct ShiTomasiScratch {
    ix: Vec<f32>,
    iy: Vec<f32>,
    eig: Vec<f32>,
    candidates: Vec<(f32, usize, usize)>,
    last_dims: (usize, usize),
}

#[allow(clippy::too_many_arguments)]
fn good_features_to_track_into(
    gray: &[u8],
    w: usize,
    h: usize,
    max_corners: usize,
    quality_level: f32,
    min_distance: f32,
    scratch: &mut ShiTomasiScratch,
    kept: &mut Vec<[f32; 2]>,
) {
    kept.clear();
    if w < 6 || h < 6 || gray.len() != w * h {
        return;
    }
    let n = w * h;
    if scratch.last_dims != (w, h) || scratch.ix.len() != n {
        scratch.ix.resize(n, 0.0);
        scratch.iy.resize(n, 0.0);
        scratch.eig.resize(n, 0.0);
        scratch.ix.fill(0.0);
        scratch.iy.fill(0.0);
        scratch.eig.fill(0.0);
        scratch.last_dims = (w, h);
    }

    let ix = &mut scratch.ix;
    let iy = &mut scratch.iy;
    // 3x3 Sobel gradients (scaled by 1/8 to match OpenCV cornerMinEigenVal normalization)
    for y in 1..(h - 1) {
        let r_prev = &gray[(y - 1) * w..(y - 1) * w + w];
        let r_curr = &gray[y * w..y * w + w];
        let r_next = &gray[(y + 1) * w..(y + 1) * w + w];
        let ix_row = &mut ix[y * w..y * w + w];
        let iy_row = &mut iy[y * w..y * w + w];
        for x in 1..(w - 1) {
            let tl = r_prev[x - 1] as f32;
            let tc = r_prev[x] as f32;
            let tr = r_prev[x + 1] as f32;
            let ml = r_curr[x - 1] as f32;
            let mr = r_curr[x + 1] as f32;
            let bl = r_next[x - 1] as f32;
            let bc = r_next[x] as f32;
            let br = r_next[x + 1] as f32;
            ix_row[x] = ((tr + 2.0 * mr + br) - (tl + 2.0 * ml + bl)) * (1.0 / (4.0 * 255.0));
            iy_row[x] = ((bl + 2.0 * bc + br) - (tl + 2.0 * tc + tr)) * (1.0 / (4.0 * 255.0));
        }
    }

    let eig = &mut scratch.eig;
    let mut max_eig = 0.0f32;
    for y in 2..(h - 2) {
        for x in 2..(w - 2) {
            let mut a = 0.0f32;
            let mut b = 0.0f32;
            let mut c = 0.0f32;
            for dy in -1isize..=1 {
                let row = (y as isize + dy) as usize * w;
                for dx in -1isize..=1 {
                    let idx = row + (x as isize + dx) as usize;
                    let gx = ix[idx];
                    let gy = iy[idx];
                    a += gx * gx;
                    b += gx * gy;
                    c += gy * gy;
                }
            }
            let diff = a - c;
            let lambda_min = 0.5 * (a + c - (diff * diff + 4.0 * b * b).sqrt());
            eig[y * w + x] = lambda_min;
            if lambda_min > max_eig {
                max_eig = lambda_min;
            }
        }
    }

    let thresh = max_eig * quality_level;
    if thresh <= 0.0 {
        return;
    }

    scratch.candidates.clear();
    for y in 2..(h - 2) {
        for x in 2..(w - 2) {
            let v = eig[y * w + x];
            if v <= thresh {
                continue;
            }
            let mut is_max = true;
            'nbr: for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nv = eig[(y as isize + dy) as usize * w + (x as isize + dx) as usize];
                    if nv > v {
                        is_max = false;
                        break 'nbr;
                    }
                }
            }
            if is_max {
                scratch.candidates.push((v, x, y));
            }
        }
    }

    scratch.candidates.sort_unstable_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.1.cmp(&b.1))
    });
    let min_dist_sq = min_distance * min_distance;
    if kept.capacity() < max_corners {
        kept.reserve(max_corners - kept.capacity());
    }
    for &(_, x, y) in &scratch.candidates {
        let fx = x as f32;
        let fy = y as f32;
        let too_close = kept.iter().any(|p| {
            let dx = p[0] - fx;
            let dy = p[1] - fy;
            dx * dx + dy * dy < min_dist_sq
        });
        if !too_close {
            kept.push([fx, fy]);
            if kept.len() >= max_corners {
                break;
            }
        }
    }
}

/// Pure-Rust Shi-Tomasi corner detector (`cv2.goodFeaturesToTrack` equivalent).
pub fn good_features_to_track(
    gray: &[u8],
    w: usize,
    h: usize,
    max_corners: usize,
    quality_level: f32,
    min_distance: f32,
) -> Vec<[f32; 2]> {
    let mut scratch = ShiTomasiScratch::default();
    let mut kept = Vec::with_capacity(max_corners);
    good_features_to_track_into(
        gray,
        w,
        h,
        max_corners,
        quality_level,
        min_distance,
        &mut scratch,
        &mut kept,
    );
    kept
}

#[derive(Default)]
struct PyramidLevel {
    data: Vec<f32>,
    w: usize,
    h: usize,
}

#[derive(Default)]
struct ImagePyramid {
    levels: Vec<PyramidLevel>,
    num_levels: usize,
}

#[derive(Default)]
struct PyramidDerivs {
    levels: Vec<(Vec<f32>, Vec<f32>)>,
}

#[derive(Default)]
struct LkScratch {
    patch_prev: Vec<f32>,
    patch_dx: Vec<f32>,
    patch_dy: Vec<f32>,
    x0_buf: Vec<usize>,
    x1_buf: Vec<usize>,
    wx0_buf: Vec<f32>,
    wx1_buf: Vec<f32>,
}

#[inline]
fn fill_clamped_x_coords(
    cx: f32,
    lw: usize,
    win_half: isize,
    x0_buf: &mut [usize],
    x1_buf: &mut [usize],
    wx0_buf: &mut [f32],
    wx1_buf: &mut [f32],
) {
    let max_x = (lw - 1) as f32;
    let last_x = lw - 1;
    let win_half_f = win_half as f32;
    for (i, ((x0_s, x1_s), (wx0_s, wx1_s))) in x0_buf
        .iter_mut()
        .zip(x1_buf.iter_mut())
        .zip(wx0_buf.iter_mut().zip(wx1_buf.iter_mut()))
        .enumerate()
    {
        let sx = (cx - win_half_f + i as f32).clamp(0.0, max_x);
        let x0 = sx.floor() as usize;
        let x1 = (x0 + 1).min(last_x);
        let dx = sx - x0 as f32;
        *x0_s = x0;
        *x1_s = x1;
        *wx0_s = 1.0 - dx;
        *wx1_s = dx;
    }
}

fn build_pyramid_into(
    gray_u8: &[u8],
    w: usize,
    h: usize,
    max_level: usize,
    pyr: &mut ImagePyramid,
    tmp: &mut Vec<f32>,
) {
    if pyr.levels.len() < max_level + 1 {
        pyr.levels.resize_with(max_level + 1, PyramidLevel::default);
    }
    {
        let lvl0 = &mut pyr.levels[0];
        lvl0.w = w;
        lvl0.h = h;
        lvl0.data.resize(w * h, 0.0);
        for (dst, &src) in lvl0.data.iter_mut().zip(gray_u8.iter()) {
            *dst = src as f32;
        }
    }

    let mut built = 1usize;
    for _ in 0..max_level {
        let pw = pyr.levels[built - 1].w;
        let ph = pyr.levels[built - 1].h;
        let nw = pw.div_ceil(2);
        let nh = ph.div_ceil(2);
        if nw < 6 || nh < 6 {
            break;
        }

        let (head, tail) = pyr.levels.split_at_mut(built);
        let prev = &head[built - 1].data;
        let down_lvl = &mut tail[0];
        down_lvl.w = nw;
        down_lvl.h = nh;
        down_lvl.data.resize(nw * nh, 0.0);
        let down = &mut down_lvl.data;

        // Horizontal 5-tap Gaussian blur only on columns retained by 2x decimation (x = 2*nx).
        tmp.resize(nw * ph, 0.0);
        let tmp_slice = &mut tmp[..nw * ph];
        for y in 0..ph {
            let row = &prev[y * pw..y * pw + pw];
            let tmp_row = &mut tmp_slice[y * nw..y * nw + nw];
            for (nx, slot) in tmp_row.iter_mut().enumerate() {
                let x = (nx * 2).min(pw - 1);
                *slot = if x >= 2 && x + 2 < pw {
                    (row[x - 2] + 4.0 * row[x - 1] + 6.0 * row[x] + 4.0 * row[x + 1] + row[x + 2])
                        * (1.0 / 16.0)
                } else {
                    let x_m2 = x.saturating_sub(2);
                    let x_m1 = x.saturating_sub(1);
                    let x_p1 = (x + 1).min(pw - 1);
                    let x_p2 = (x + 2).min(pw - 1);
                    (row[x_m2] + 4.0 * row[x_m1] + 6.0 * row[x] + 4.0 * row[x_p1] + row[x_p2])
                        * (1.0 / 16.0)
                };
            }
        }

        // Vertical 5-tap Gaussian blur on even rows (sy_c = 2*ny).
        for ny in 0..nh {
            let sy_c = (ny * 2).min(ph - 1);
            let y_m2 = sy_c.saturating_sub(2) * nw;
            let y_m1 = sy_c.saturating_sub(1) * nw;
            let y_0 = sy_c * nw;
            let y_p1 = (sy_c + 1).min(ph - 1) * nw;
            let y_p2 = (sy_c + 2).min(ph - 1) * nw;
            let r_m2 = &tmp_slice[y_m2..y_m2 + nw];
            let r_m1 = &tmp_slice[y_m1..y_m1 + nw];
            let r_0 = &tmp_slice[y_0..y_0 + nw];
            let r_p1 = &tmp_slice[y_p1..y_p1 + nw];
            let r_p2 = &tmp_slice[y_p2..y_p2 + nw];
            let out_row = &mut down[ny * nw..ny * nw + nw];
            for nx in 0..nw {
                out_row[nx] =
                    (r_m2[nx] + 4.0 * r_m1[nx] + 6.0 * r_0[nx] + 4.0 * r_p1[nx] + r_p2[nx])
                        * (1.0 / 16.0);
            }
        }
        built += 1;
    }
    pyr.num_levels = built;
}

fn compute_scharr_derivs_into(pyr: &ImagePyramid, derivs: &mut PyramidDerivs) {
    let levels = pyr.num_levels;
    if derivs.levels.len() < levels {
        derivs
            .levels
            .resize_with(levels, || (Vec::new(), Vec::new()));
    }
    for l in 0..levels {
        let lvl = &pyr.levels[l];
        let img = &lvl.data;
        let lw = lvl.w;
        let lh = lvl.h;
        let (dx, dy) = &mut derivs.levels[l];
        dx.resize(lw * lh, 0.0);
        dy.resize(lw * lh, 0.0);
        for y in 0..lh {
            let ym = y.saturating_sub(1) * lw;
            let y0 = y * lw;
            let yp = (y + 1).min(lh - 1) * lw;
            let rm = &img[ym..ym + lw];
            let r0 = &img[y0..y0 + lw];
            let rp = &img[yp..yp + lw];
            let dx_row = &mut dx[y0..y0 + lw];
            let dy_row = &mut dy[y0..y0 + lw];
            for x in 0..lw {
                let xm = x.saturating_sub(1);
                let xp = (x + 1).min(lw - 1);
                dx_row[x] = (3.0 * rm[xp] + 10.0 * r0[xp] + 3.0 * rp[xp]
                    - (3.0 * rm[xm] + 10.0 * r0[xm] + 3.0 * rp[xm]))
                    * (1.0 / 32.0);
                dy_row[x] = (3.0 * rp[xm] + 10.0 * rp[x] + 3.0 * rp[xp]
                    - (3.0 * rm[xm] + 10.0 * rm[x] + 3.0 * rm[xp]))
                    * (1.0 / 32.0);
            }
        }
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn eval_ssd_window(
    ic: &[f32],
    lw: usize,
    lh: usize,
    cx: f32,
    cy: f32,
    win_half: isize,
    patch_prev: &[f32],
    x0_buf: &mut [usize],
    x1_buf: &mut [usize],
    wx0_buf: &mut [f32],
    wx1_buf: &mut [f32],
) -> f32 {
    let win_size = (2 * win_half + 1) as usize;
    let win_half_f = win_half as f32;
    let x_min = cx - win_half_f;
    let y_min = cy - win_half_f;
    let max_x = (lw - 1) as f32;
    let max_y = (lh - 1) as f32;

    if x_min >= 0.0 && y_min >= 0.0 && (cx + win_half_f) < max_x && (cy + win_half_f) < max_y {
        let bx0 = x_min.floor() as usize;
        let by0 = y_min.floor() as usize;
        let fx = x_min - bx0 as f32;
        let fy = y_min - by0 as f32;
        let w00 = (1.0 - fy) * (1.0 - fx);
        let w01 = (1.0 - fy) * fx;
        let w10 = fy * (1.0 - fx);
        let w11 = fy * fx;
        let mut ssd4 = [0.0f32; 4];
        let mut ssd_rem = 0.0f32;
        for wy in 0..win_size {
            let r0 = &ic[(by0 + wy) * lw + bx0..(by0 + wy) * lw + bx0 + win_size + 1];
            let r1 = &ic[(by0 + wy + 1) * lw + bx0..(by0 + wy + 1) * lw + bx0 + win_size + 1];
            let p_row = &patch_prev[wy * win_size..(wy + 1) * win_size];
            let chunks = win_size / 4;
            for c in 0..chunks {
                let wx = c * 4;
                for (lane, acc) in ssd4.iter_mut().enumerate() {
                    let j = wx + lane;
                    let cv = w00 * r0[j] + w01 * r0[j + 1] + w10 * r1[j] + w11 * r1[j + 1];
                    let d = p_row[j] - cv;
                    *acc += d * d;
                }
            }
            for wx in (chunks * 4)..win_size {
                let cv = w00 * r0[wx] + w01 * r0[wx + 1] + w10 * r1[wx] + w11 * r1[wx + 1];
                let d = p_row[wx] - cv;
                ssd_rem += d * d;
            }
        }
        return (ssd4[0] + ssd4[1]) + (ssd4[2] + ssd4[3]) + ssd_rem;
    }

    fill_clamped_x_coords(cx, lw, win_half, x0_buf, x1_buf, wx0_buf, wx1_buf);
    let mut ssd4 = [0.0f32; 4];
    let mut ssd_rem = 0.0f32;
    let chunks = win_size / 4;
    for wy in 0..win_size {
        let sy = (cy - win_half_f + wy as f32).clamp(0.0, max_y);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(lh - 1);
        let dy = sy - y0 as f32;
        let wy0 = 1.0 - dy;
        let r0 = &ic[y0 * lw..y0 * lw + lw];
        let r1 = &ic[y1 * lw..y1 * lw + lw];
        let p_row = &patch_prev[wy * win_size..(wy + 1) * win_size];
        for c in 0..chunks {
            let wx = c * 4;
            for (lane, acc) in ssd4.iter_mut().enumerate() {
                let j = wx + lane;
                let x0 = x0_buf[j];
                let x1 = x1_buf[j];
                let wx0 = wx0_buf[j];
                let wx1 = wx1_buf[j];
                let cv = wy0 * (wx0 * r0[x0] + wx1 * r0[x1]) + dy * (wx0 * r1[x0] + wx1 * r1[x1]);
                let d = p_row[j] - cv;
                *acc += d * d;
            }
        }
        for wx in (chunks * 4)..win_size {
            let x0 = x0_buf[wx];
            let x1 = x1_buf[wx];
            let wx0 = wx0_buf[wx];
            let wx1 = wx1_buf[wx];
            let cv = wy0 * (wx0 * r0[x0] + wx1 * r0[x1]) + dy * (wx0 * r1[x0] + wx1 * r1[x1]);
            let d = p_row[wx] - cv;
            ssd_rem += d * d;
        }
    }
    (ssd4[0] + ssd4[1]) + (ssd4[2] + ssd4[3]) + ssd_rem
}

#[allow(clippy::too_many_arguments)]
fn calc_optical_flow_pyr_lk_with_pyramids(
    pyr_prev: &ImagePyramid,
    derivs: &PyramidDerivs,
    pyr_curr: &ImagePyramid,
    w: usize,
    h: usize,
    p0: &[[f32; 2]],
    win_half: isize,
    max_iters: usize,
    eps: f32,
    scratch: &mut LkScratch,
    p1: &mut Vec<[f32; 2]>,
    status: &mut Vec<bool>,
) {
    let levels = pyr_prev.num_levels.min(pyr_curr.num_levels);
    p1.clear();
    p1.extend_from_slice(p0);
    status.clear();
    status.resize(p0.len(), true);

    let eps_sq = eps * eps;
    let win_size = (2 * win_half + 1) as usize;
    let win_len = win_size * win_size;
    let win_area = win_len as f32;
    let win_half_f = win_half as f32;
    let min_eig_thr = 1e-4f32;

    scratch.patch_prev.resize(win_len, 0.0);
    scratch.patch_dx.resize(win_len, 0.0);
    scratch.patch_dy.resize(win_len, 0.0);
    scratch.x0_buf.resize(win_size, 0);
    scratch.x1_buf.resize(win_size, 0);
    scratch.wx0_buf.resize(win_size, 0.0);
    scratch.wx1_buf.resize(win_size, 0.0);

    let patch_prev = &mut scratch.patch_prev[..win_len];
    let patch_dx = &mut scratch.patch_dx[..win_len];
    let patch_dy = &mut scratch.patch_dy[..win_len];
    let x0_buf = &mut scratch.x0_buf[..win_size];
    let x1_buf = &mut scratch.x1_buf[..win_size];
    let wx0_buf = &mut scratch.wx0_buf[..win_size];
    let wx1_buf = &mut scratch.wx1_buf[..win_size];
    let chunks = win_size / 4;

    for (i, &[ox, oy]) in p0.iter().enumerate() {
        let mut gx = 0.0f32;
        let mut gy = 0.0f32;
        let mut ok = true;

        for l in (0..levels).rev() {
            let scale = 1.0f32 / (1u32 << l) as f32;
            let px = ox * scale;
            let py = oy * scale;
            if l == levels - 1 {
                gx = 0.0;
                gy = 0.0;
            } else {
                gx *= 2.0;
                gy *= 2.0;
            }

            let prev_lvl = &pyr_prev.levels[l];
            let lw = prev_lvl.w;
            let lh = prev_lvl.h;
            let ip = &prev_lvl.data;
            let ic = &pyr_curr.levels[l].data;
            let (idx_img, idy_img) = &derivs.levels[l];
            let max_x = (lw - 1) as f32;
            let max_y = (lh - 1) as f32;

            // Spatial gradient matrix G inside window around (px, py)
            let mut gxx = 0.0f32;
            let mut gxy = 0.0f32;
            let mut gyy = 0.0f32;

            let px_min = px - win_half_f;
            let py_min = py - win_half_f;
            if px_min >= 0.0
                && py_min >= 0.0
                && (px + win_half_f) < max_x
                && (py + win_half_f) < max_y
            {
                let bx0 = px_min.floor() as usize;
                let by0 = py_min.floor() as usize;
                let fx = px_min - bx0 as f32;
                let fy = py_min - by0 as f32;
                let w00 = (1.0 - fy) * (1.0 - fx);
                let w01 = (1.0 - fy) * fx;
                let w10 = fy * (1.0 - fx);
                let w11 = fy * fx;
                let mut k = 0usize;
                for wy in 0..win_size {
                    let row0 = (by0 + wy) * lw + bx0;
                    let row1 = (by0 + wy + 1) * lw + bx0;
                    let ip0 = &ip[row0..row0 + win_size + 1];
                    let ip1 = &ip[row1..row1 + win_size + 1];
                    let dx0 = &idx_img[row0..row0 + win_size + 1];
                    let dx1 = &idx_img[row1..row1 + win_size + 1];
                    let dy0 = &idy_img[row0..row0 + win_size + 1];
                    let dy1 = &idy_img[row1..row1 + win_size + 1];
                    for wx in 0..win_size {
                        let pv =
                            w00 * ip0[wx] + w01 * ip0[wx + 1] + w10 * ip1[wx] + w11 * ip1[wx + 1];
                        let dxv =
                            w00 * dx0[wx] + w01 * dx0[wx + 1] + w10 * dx1[wx] + w11 * dx1[wx + 1];
                        let dyv =
                            w00 * dy0[wx] + w01 * dy0[wx + 1] + w10 * dy1[wx] + w11 * dy1[wx + 1];
                        patch_prev[k] = pv;
                        patch_dx[k] = dxv;
                        patch_dy[k] = dyv;
                        gxx += dxv * dxv;
                        gxy += dxv * dyv;
                        gyy += dyv * dyv;
                        k += 1;
                    }
                }
            } else {
                fill_clamped_x_coords(px, lw, win_half, x0_buf, x1_buf, wx0_buf, wx1_buf);
                let mut k = 0usize;
                for wy in 0..win_size {
                    let sy = (py - win_half_f + wy as f32).clamp(0.0, max_y);
                    let y0 = sy.floor() as usize;
                    let y1 = (y0 + 1).min(lh - 1);
                    let dy = sy - y0 as f32;
                    let wy0 = 1.0 - dy;
                    let ip0 = &ip[y0 * lw..y0 * lw + lw];
                    let ip1 = &ip[y1 * lw..y1 * lw + lw];
                    let dx0 = &idx_img[y0 * lw..y0 * lw + lw];
                    let dx1 = &idx_img[y1 * lw..y1 * lw + lw];
                    let dy0 = &idy_img[y0 * lw..y0 * lw + lw];
                    let dy1 = &idy_img[y1 * lw..y1 * lw + lw];
                    for wx in 0..win_size {
                        let x0 = x0_buf[wx];
                        let x1 = x1_buf[wx];
                        let wx0 = wx0_buf[wx];
                        let wx1 = wx1_buf[wx];
                        let pv = wy0 * (wx0 * ip0[x0] + wx1 * ip0[x1])
                            + dy * (wx0 * ip1[x0] + wx1 * ip1[x1]);
                        let dxv = wy0 * (wx0 * dx0[x0] + wx1 * dx0[x1])
                            + dy * (wx0 * dx1[x0] + wx1 * dx1[x1]);
                        let dyv = wy0 * (wx0 * dy0[x0] + wx1 * dy0[x1])
                            + dy * (wx0 * dy1[x0] + wx1 * dy1[x1]);
                        patch_prev[k] = pv;
                        patch_dx[k] = dxv;
                        patch_dy[k] = dyv;
                        gxx += dxv * dxv;
                        gxy += dxv * dyv;
                        gyy += dyv * dyv;
                        k += 1;
                    }
                }
            }

            let trace = gxx + gyy;
            let det = gxx * gyy - gxy * gxy;
            let min_eig =
                (trace - ((gxx - gyy) * (gxx - gyy) + 4.0 * gxy * gxy).sqrt()) * 0.5 / win_area;
            if det.abs() < 1e-6 || min_eig < min_eig_thr {
                if l == 0 {
                    ok = false;
                }
                continue;
            }
            let inv_det = 1.0 / det;
            let (orig_gx, orig_gy) = (gx, gy);
            let orig_ssd = if l > 0 {
                eval_ssd_window(
                    ic,
                    lw,
                    lh,
                    px + orig_gx,
                    py + orig_gy,
                    win_half,
                    patch_prev,
                    x0_buf,
                    x1_buf,
                    wx0_buf,
                    wx1_buf,
                )
            } else {
                0.0
            };

            for _ in 0..max_iters {
                let cx = px + gx;
                let cy = py + gy;
                if cx < -win_half_f
                    || cy < -win_half_f
                    || cx > (lw as f32 + win_half_f)
                    || cy > (lh as f32 + win_half_f)
                {
                    if l > 0 {
                        gx = orig_gx;
                        gy = orig_gy;
                    } else {
                        ok = false;
                    }
                    break;
                }
                let mut bx4 = [0.0f32; 4];
                let mut by4 = [0.0f32; 4];
                let mut bx_rem = 0.0f32;
                let mut by_rem = 0.0f32;
                let cx_min = cx - win_half_f;
                let cy_min = cy - win_half_f;
                if cx_min >= 0.0
                    && cy_min >= 0.0
                    && (cx + win_half_f) < max_x
                    && (cy + win_half_f) < max_y
                {
                    let bx0 = cx_min.floor() as usize;
                    let by0 = cy_min.floor() as usize;
                    let fx = cx_min - bx0 as f32;
                    let fy = cy_min - by0 as f32;
                    let w00 = (1.0 - fy) * (1.0 - fx);
                    let w01 = (1.0 - fy) * fx;
                    let w10 = fy * (1.0 - fx);
                    let w11 = fy * fx;
                    for wy in 0..win_size {
                        let r0 = &ic[(by0 + wy) * lw + bx0..(by0 + wy) * lw + bx0 + win_size + 1];
                        let r1 = &ic
                            [(by0 + wy + 1) * lw + bx0..(by0 + wy + 1) * lw + bx0 + win_size + 1];
                        let p_row = &patch_prev[wy * win_size..(wy + 1) * win_size];
                        let dx_row = &patch_dx[wy * win_size..(wy + 1) * win_size];
                        let dy_row = &patch_dy[wy * win_size..(wy + 1) * win_size];
                        for c in 0..chunks {
                            let wx = c * 4;
                            for lane in 0..4 {
                                let j = wx + lane;
                                let cv =
                                    w00 * r0[j] + w01 * r0[j + 1] + w10 * r1[j] + w11 * r1[j + 1];
                                let diff = p_row[j] - cv;
                                bx4[lane] += diff * dx_row[j];
                                by4[lane] += diff * dy_row[j];
                            }
                        }
                        for wx in (chunks * 4)..win_size {
                            let cv =
                                w00 * r0[wx] + w01 * r0[wx + 1] + w10 * r1[wx] + w11 * r1[wx + 1];
                            let diff = p_row[wx] - cv;
                            bx_rem += diff * dx_row[wx];
                            by_rem += diff * dy_row[wx];
                        }
                    }
                } else {
                    fill_clamped_x_coords(cx, lw, win_half, x0_buf, x1_buf, wx0_buf, wx1_buf);
                    for wy in 0..win_size {
                        let sy = (cy - win_half_f + wy as f32).clamp(0.0, max_y);
                        let y0 = sy.floor() as usize;
                        let y1 = (y0 + 1).min(lh - 1);
                        let dy = sy - y0 as f32;
                        let wy0 = 1.0 - dy;
                        let r0 = &ic[y0 * lw..y0 * lw + lw];
                        let r1 = &ic[y1 * lw..y1 * lw + lw];
                        let p_row = &patch_prev[wy * win_size..(wy + 1) * win_size];
                        let dx_row = &patch_dx[wy * win_size..(wy + 1) * win_size];
                        let dy_row = &patch_dy[wy * win_size..(wy + 1) * win_size];
                        for c in 0..chunks {
                            let wx = c * 4;
                            for lane in 0..4 {
                                let j = wx + lane;
                                let x0 = x0_buf[j];
                                let x1 = x1_buf[j];
                                let wx0 = wx0_buf[j];
                                let wx1 = wx1_buf[j];
                                let cv = wy0 * (wx0 * r0[x0] + wx1 * r0[x1])
                                    + dy * (wx0 * r1[x0] + wx1 * r1[x1]);
                                let diff = p_row[j] - cv;
                                bx4[lane] += diff * dx_row[j];
                                by4[lane] += diff * dy_row[j];
                            }
                        }
                        for wx in (chunks * 4)..win_size {
                            let x0 = x0_buf[wx];
                            let x1 = x1_buf[wx];
                            let wx0 = wx0_buf[wx];
                            let wx1 = wx1_buf[wx];
                            let cv = wy0 * (wx0 * r0[x0] + wx1 * r0[x1])
                                + dy * (wx0 * r1[x0] + wx1 * r1[x1]);
                            let diff = p_row[wx] - cv;
                            bx_rem += diff * dx_row[wx];
                            by_rem += diff * dy_row[wx];
                        }
                    }
                }
                let bx = (bx4[0] + bx4[1]) + (bx4[2] + bx4[3]) + bx_rem;
                let by = (by4[0] + by4[1]) + (by4[2] + by4[3]) + by_rem;
                let vx = (gyy * bx - gxy * by) * inv_det;
                let vy = (gxx * by - gxy * bx) * inv_det;
                gx += vx;
                gy += vy;
                if vx * vx + vy * vy < eps_sq {
                    break;
                }
                if gx.abs() > lw as f32 || gy.abs() > lh as f32 {
                    if l > 0 {
                        gx = orig_gx;
                        gy = orig_gy;
                    } else {
                        ok = false;
                    }
                    break;
                }
            }

            if ok && l > 0 {
                let final_ssd = eval_ssd_window(
                    ic,
                    lw,
                    lh,
                    px + gx,
                    py + gy,
                    win_half,
                    patch_prev,
                    x0_buf,
                    x1_buf,
                    wx0_buf,
                    wx1_buf,
                );
                if !final_ssd.is_finite() || final_ssd > orig_ssd * 1.05 {
                    gx = orig_gx;
                    gy = orig_gy;
                }
            }

            if !ok {
                break;
            }
        }

        let fx = ox + gx;
        let fy = oy + gy;
        if ok && fx >= 0.0 && fy >= 0.0 && fx < w as f32 && fy < h as f32 {
            p1[i] = [fx, fy];
            status[i] = true;
        } else {
            p1[i] = [ox, oy];
            status[i] = false;
        }
    }
}

/// Pure-Rust 3-level pyramidal Lucas-Kanade optical flow (`cv2.calcOpticalFlowPyrLK` equivalent).
/// Returns `(p1, status)` for each input point in `p0`.
#[allow(clippy::too_many_arguments)]
pub fn calc_optical_flow_pyr_lk(
    prev_gray: &[u8],
    curr_gray: &[u8],
    w: usize,
    h: usize,
    p0: &[[f32; 2]],
    win_half: isize,
    max_level: usize,
    max_iters: usize,
    eps: f32,
) -> (Vec<[f32; 2]>, Vec<bool>) {
    let expected = w.saturating_mul(h);
    if w == 0 || h == 0 || prev_gray.len() < expected || curr_gray.len() < expected {
        return (p0.to_vec(), vec![false; p0.len()]);
    }
    let mut pyr_prev = ImagePyramid::default();
    let mut pyr_curr = ImagePyramid::default();
    let mut derivs = PyramidDerivs::default();
    let mut tmp = Vec::new();
    let mut scratch = LkScratch::default();
    let mut p1 = Vec::with_capacity(p0.len());
    let mut status = Vec::with_capacity(p0.len());

    build_pyramid_into(prev_gray, w, h, max_level, &mut pyr_prev, &mut tmp);
    build_pyramid_into(curr_gray, w, h, max_level, &mut pyr_curr, &mut tmp);
    compute_scharr_derivs_into(&pyr_prev, &mut derivs);

    calc_optical_flow_pyr_lk_with_pyramids(
        &pyr_prev,
        &derivs,
        &pyr_curr,
        w,
        h,
        p0,
        win_half,
        max_iters,
        eps,
        &mut scratch,
        &mut p1,
        &mut status,
    );
    (p1, status)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConveyorState {
    Unknown,
    Moving,
    Stopped,
}

impl ConveyorState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "UNKNOWN",
            Self::Moving => "MOVING",
            Self::Stopped => "STOPPED",
        }
    }
}

fn median_f64(vals: &mut [f64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_unstable_by(|a, b| a.total_cmp(b));
    let n = vals.len();
    if n % 2 == 1 {
        vals[n / 2]
    } else {
        0.5 * (vals[n / 2 - 1] + vals[n / 2])
    }
}

/// Exact port of `scripts/conveyor_crate_tracker.py:ConveyorMotionDetector`.
pub struct ConveyorMotionDetector {
    pub speed_threshold: f64,
    pub history_len: usize,
    history: VecDeque<f64>,
    vx_history: VecDeque<f64>,
    vy_history: VecDeque<f64>,
    prev_gray: Option<Vec<u8>>,
    last_frame_dims: Option<(usize, usize)>,
    prev_pyr: ImagePyramid,
    curr_pyr: ImagePyramid,
    prev_derivs: PyramidDerivs,
    pyr_tmp: Vec<f32>,
    prev_pyr_valid: bool,
    prev_derivs_valid: bool,
    shi_tomasi_scratch: ShiTomasiScratch,
    lk_scratch: LkScratch,
    p0_buf: Vec<[f32; 2]>,
    p1_buf: Vec<[f32; 2]>,
    st_buf: Vec<bool>,
    disps_buf: Vec<f64>,
    dxs_buf: Vec<f64>,
    dys_buf: Vec<f64>,
    area_resize_scratch: AreaResizeScratch,
    gray_roi_buf: Vec<u8>,
    pub current_state: ConveyorState,
    pub current_speed_px: f64,
    pub dominant_axis: String,
}

impl Default for ConveyorMotionDetector {
    fn default() -> Self {
        Self::new(1.2, 10)
    }
}

impl ConveyorMotionDetector {
    pub fn new(speed_threshold: f64, history_len: usize) -> Self {
        Self {
            speed_threshold,
            history_len,
            history: VecDeque::with_capacity(history_len),
            vx_history: VecDeque::with_capacity(history_len),
            vy_history: VecDeque::with_capacity(history_len),
            prev_gray: None,
            last_frame_dims: None,
            prev_pyr: ImagePyramid::default(),
            curr_pyr: ImagePyramid::default(),
            prev_derivs: PyramidDerivs::default(),
            pyr_tmp: Vec::new(),
            prev_pyr_valid: false,
            prev_derivs_valid: false,
            shi_tomasi_scratch: ShiTomasiScratch::default(),
            lk_scratch: LkScratch::default(),
            p0_buf: Vec::with_capacity(30),
            p1_buf: Vec::with_capacity(30),
            st_buf: Vec::with_capacity(30),
            disps_buf: Vec::with_capacity(30),
            dxs_buf: Vec::with_capacity(30),
            dys_buf: Vec::with_capacity(30),
            area_resize_scratch: AreaResizeScratch::default(),
            gray_roi_buf: Vec::new(),
            current_state: ConveyorState::Unknown,
            current_speed_px: 0.0,
            dominant_axis: "auto".to_string(),
        }
    }

    fn invalidate_pyramid_cache(&mut self) {
        self.prev_pyr_valid = false;
        self.prev_derivs_valid = false;
    }

    pub fn has_valid_pyramid_cache(&self) -> bool {
        self.prev_pyr_valid
    }

    pub fn reset(&mut self) {
        self.history.clear();
        self.vx_history.clear();
        self.vy_history.clear();
        self.prev_gray = None;
        self.last_frame_dims = None;
        self.invalidate_pyramid_cache();
        self.current_state = ConveyorState::Unknown;
        self.current_speed_px = 0.0;
        self.dominant_axis = "auto".to_string();
    }

    fn update_gray_160x120_core(
        &mut self,
        roi_curr: &[u8],
        orig_w: usize,
        orig_h: usize,
        crate_displacements: &[f64],
        dt: Option<f64>,
        crate_vectors: Option<&[(f64, f64)]>,
    ) -> ConveyorState {
        if orig_w < 2 || orig_h < 2 {
            self.reset();
            return ConveyorState::Unknown;
        }
        if self.last_frame_dims != Some((orig_w, orig_h)) {
            self.invalidate_pyramid_cache();
            self.last_frame_dims = Some((orig_w, orig_h));
        }

        let mut frame_speed = 0.0;
        let mut dx_med = 0.0;
        let mut dy_med = 0.0;
        let dt_scale = match dt {
            Some(d) if d > 0.0 => (d * 30.0).max(1e-3),
            _ => 1.0,
        };

        if !crate_displacements.is_empty() {
            self.disps_buf.clear();
            self.disps_buf.extend_from_slice(crate_displacements);
            frame_speed = median_f64(&mut self.disps_buf) / dt_scale;
            if let Some(vecs) = crate_vectors
                && !vecs.is_empty()
            {
                self.dxs_buf.clear();
                self.dys_buf.clear();
                self.dxs_buf.extend(vecs.iter().map(|v| v.0.abs()));
                self.dys_buf.extend(vecs.iter().map(|v| v.1.abs()));
                dx_med = median_f64(&mut self.dxs_buf) / dt_scale;
                dy_med = median_f64(&mut self.dys_buf) / dt_scale;
            }
        }

        // Stationary/edge-parked crates yield 0.0 displacement; fall back to belt optical flow
        // so moving conveyor chains are not masked into false BELT: STOPPED states.
        let mut promoted_curr_pyr = false;
        if (crate_displacements.is_empty() || frame_speed < self.speed_threshold)
            && let Some(prev) = self.prev_gray.as_deref()
            && prev.len() == 160 * 120
            && roi_curr.len() == 160 * 120
        {
            good_features_to_track_into(
                prev,
                160,
                120,
                30,
                0.03,
                8.0,
                &mut self.shi_tomasi_scratch,
                &mut self.p0_buf,
            );
            if self.p0_buf.len() > 4 {
                if !self.prev_pyr_valid {
                    build_pyramid_into(prev, 160, 120, 3, &mut self.prev_pyr, &mut self.pyr_tmp);
                    self.prev_pyr_valid = true;
                    self.prev_derivs_valid = false;
                }
                if !self.prev_derivs_valid {
                    compute_scharr_derivs_into(&self.prev_pyr, &mut self.prev_derivs);
                    self.prev_derivs_valid = true;
                }
                build_pyramid_into(roi_curr, 160, 120, 3, &mut self.curr_pyr, &mut self.pyr_tmp);

                calc_optical_flow_pyr_lk_with_pyramids(
                    &self.prev_pyr,
                    &self.prev_derivs,
                    &self.curr_pyr,
                    160,
                    120,
                    &self.p0_buf,
                    10,
                    30,
                    0.01,
                    &mut self.lk_scratch,
                    &mut self.p1_buf,
                    &mut self.st_buf,
                );

                // Promote current pyramid to prev for the next fallback frame.
                std::mem::swap(&mut self.prev_pyr, &mut self.curr_pyr);
                self.prev_pyr_valid = true;
                self.prev_derivs_valid = false;
                promoted_curr_pyr = true;

                let roi_w = ((orig_w as f64 * 0.6) as usize).max(1) as f64;
                let roi_h = ((orig_h as f64 * 0.6) as usize).max(1) as f64;
                self.disps_buf.clear();
                self.dxs_buf.clear();
                self.dys_buf.clear();
                for i in 0..self.p0_buf.len() {
                    if self.st_buf[i] {
                        let dx = (self.p1_buf[i][0] - self.p0_buf[i][0]) as f64 * (roi_w / 160.0);
                        let dy = (self.p1_buf[i][1] - self.p0_buf[i][1]) as f64 * (roi_h / 120.0);
                        self.disps_buf.push(dx.hypot(dy));
                        self.dxs_buf.push(dx.abs());
                        self.dys_buf.push(dy.abs());
                    }
                }
                if self.disps_buf.len() > 3 {
                    let flow_speed = median_f64(&mut self.disps_buf) / dt_scale;
                    if flow_speed > frame_speed {
                        frame_speed = flow_speed;
                        dx_med = median_f64(&mut self.dxs_buf) / dt_scale;
                        dy_med = median_f64(&mut self.dys_buf) / dt_scale;
                    }
                }
            }
        }

        if !promoted_curr_pyr {
            self.invalidate_pyramid_cache();
        }

        if self.history.len() >= self.history_len {
            self.history.pop_front();
        }
        self.history.push_back(frame_speed);
        if dx_med > 0.0 || dy_med > 0.0 {
            if self.vx_history.len() >= self.history_len {
                self.vx_history.pop_front();
                self.vy_history.pop_front();
            }
            self.vx_history.push_back(dx_med);
            self.vy_history.push_back(dy_med);
        }

        if self.vx_history.len() >= 3 {
            let mean_vx = self.vx_history.iter().sum::<f64>() / self.vx_history.len() as f64;
            let mean_vy = self.vy_history.iter().sum::<f64>() / self.vy_history.len() as f64;
            if mean_vx.max(mean_vy) >= 0.4 {
                let axis = if mean_vx >= mean_vy * 1.15 {
                    "horizontal"
                } else {
                    "vertical"
                };
                if self.dominant_axis != axis {
                    self.dominant_axis.clear();
                    self.dominant_axis.push_str(axis);
                }
            }
        }

        if self.history.len() >= 4 {
            self.current_speed_px = self.history.iter().sum::<f64>() / self.history.len() as f64;
            self.current_state = if self.current_speed_px >= self.speed_threshold {
                ConveyorState::Moving
            } else {
                ConveyorState::Stopped
            };
        } else {
            self.current_state = ConveyorState::Unknown;
        }
        self.current_state
    }

    pub fn update_gray_160x120(
        &mut self,
        roi_curr: Vec<u8>,
        orig_w: usize,
        orig_h: usize,
        crate_displacements: &[f64],
        dt: Option<f64>,
        crate_vectors: Option<&[(f64, f64)]>,
    ) -> ConveyorState {
        let state = self.update_gray_160x120_core(
            &roi_curr,
            orig_w,
            orig_h,
            crate_displacements,
            dt,
            crate_vectors,
        );
        self.prev_gray = Some(roi_curr);
        state
    }

    /// Borrow a 160x120 grayscale buffer and update the internal previous-frame
    /// buffer in place with zero per-frame heap allocations in steady state.
    pub fn update_gray_160x120_slice(
        &mut self,
        roi_curr: &[u8],
        orig_w: usize,
        orig_h: usize,
        crate_displacements: &[f64],
        dt: Option<f64>,
        crate_vectors: Option<&[(f64, f64)]>,
    ) -> ConveyorState {
        let state = self.update_gray_160x120_core(
            roi_curr,
            orig_w,
            orig_h,
            crate_displacements,
            dt,
            crate_vectors,
        );
        let prev = self
            .prev_gray
            .get_or_insert_with(|| Vec::with_capacity(roi_curr.len()));
        prev.clear();
        prev.extend_from_slice(roi_curr);
        state
    }

    pub fn update(
        &mut self,
        frame: &BgrImage,
        crate_displacements: &[f64],
        dt: Option<f64>,
        crate_vectors: Option<&[(f64, f64)]>,
    ) -> ConveyorState {
        let x0 = (frame.width as f64 * 0.2) as usize;
        let x1 = (frame.width as f64 * 0.8) as usize;
        let y0 = (frame.height as f64 * 0.2) as usize;
        let y1 = (frame.height as f64 * 0.8) as usize;
        let mut roi_curr = std::mem::take(&mut self.gray_roi_buf);
        crop_resize_area_gray_into(
            frame,
            x0,
            y0,
            x1,
            y1,
            160,
            120,
            &mut self.area_resize_scratch,
            &mut roi_curr,
        );
        let state = self.update_gray_160x120_core(
            &roi_curr,
            frame.width,
            frame.height,
            crate_displacements,
            dt,
            crate_vectors,
        );
        if let Some(old_prev) = self.prev_gray.replace(roi_curr) {
            self.gray_roi_buf = old_prev;
        }
        state
    }
}
