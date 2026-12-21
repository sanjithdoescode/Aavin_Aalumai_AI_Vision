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
    (((4899u32 * r as u32 + 9617u32 * g as u32 + 1868u32 * b as u32 + 8192u32) >> 14).min(255)) as u8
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
    const T_THR: f32 = 0.008856451679035631; // (6/29)^3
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
    for px in src.data.chunks_exact(3) {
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

        let r = linear_to_srgb(3.240479 * x - 1.537150 * y - 0.498535 * z);
        let g = linear_to_srgb(-0.969256 * x + 1.875992 * y + 0.041556 * z);
        let b = linear_to_srgb(0.055648 * x - 0.204043 * y + 1.057311 * z);

        data.push((b * 255.0).round().clamp(0.0, 255.0) as u8);
        data.push((g * 255.0).round().clamp(0.0, 255.0) as u8);
        data.push((r * 255.0).round().clamp(0.0, 255.0) as u8);
    }
    BgrImage { width, height, data }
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
    let roi_w = x1.saturating_sub(x0).max(1);
    let roi_h = y1.saturating_sub(y0).max(1);
    let scale_x = roi_w as f64 / dst_w as f64;
    let scale_y = roi_h as f64 / dst_h as f64;
    let mut out = vec![0u8; dst_w * dst_h];

    for dy in 0..dst_h {
        let sy0 = dy as f64 * scale_y;
        let sy1 = (dy + 1) as f64 * scale_y;
        let iy0 = sy0.floor() as usize;
        let iy1 = (sy1.ceil() as usize).min(roi_h);
        for dx in 0..dst_w {
            let sx0 = dx as f64 * scale_x;
            let sx1 = (dx + 1) as f64 * scale_x;
            let ix0 = sx0.floor() as usize;
            let ix1 = (sx1.ceil() as usize).min(roi_w);

            let mut acc_b = 0.0f64;
            let mut acc_g = 0.0f64;
            let mut acc_r = 0.0f64;
            let mut wsum = 0.0f64;
            for sy in iy0..iy1 {
                let wy = (sy1.min((sy + 1) as f64) - sy0.max(sy as f64)).max(0.0);
                let fy = (y0 + sy).min(frame.height - 1);
                for sx in ix0..ix1 {
                    let wx = (sx1.min((sx + 1) as f64) - sx0.max(sx as f64)).max(0.0);
                    let w = wx * wy;
                    let fx = (x0 + sx).min(frame.width - 1);
                    let [b, g, r] = frame.pixel(fx, fy);
                    acc_b += b as f64 * w;
                    acc_g += g as f64 * w;
                    acc_r += r as f64 * w;
                    wsum += w;
                }
            }
            let inv = if wsum > 0.0 { 1.0 / wsum } else { 0.0 };
            let b = (acc_b * inv).round().clamp(0.0, 255.0) as u8;
            let g = (acc_g * inv).round().clamp(0.0, 255.0) as u8;
            let r = (acc_r * inv).round().clamp(0.0, 255.0) as u8;
            out[dy * dst_w + dx] = bgr_to_gray_pixel(b, g, r);
        }
    }
    out
}

#[inline]
fn sample_bilinear_f32(img: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let dx = x - x0 as f32;
    let dy = y - y0 as f32;
    let v00 = img[y0 * w + x0];
    let v01 = img[y0 * w + x1];
    let v10 = img[y1 * w + x0];
    let v11 = img[y1 * w + x1];
    (1.0 - dy) * ((1.0 - dx) * v00 + dx * v01) + dy * ((1.0 - dx) * v10 + dx * v11)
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
    if w < 6 || h < 6 || gray.len() != w * h {
        return Vec::new();
    }
    let mut ix = vec![0.0f32; w * h];
    let mut iy = vec![0.0f32; w * h];
    // 3x3 Sobel gradients (scaled by 1/8 to match OpenCV cornerMinEigenVal normalization)
    for y in 1..(h - 1) {
        for x in 1..(w - 1) {
            let tl = gray[(y - 1) * w + (x - 1)] as f32;
            let tc = gray[(y - 1) * w + x] as f32;
            let tr = gray[(y - 1) * w + (x + 1)] as f32;
            let ml = gray[y * w + (x - 1)] as f32;
            let mr = gray[y * w + (x + 1)] as f32;
            let bl = gray[(y + 1) * w + (x - 1)] as f32;
            let bc = gray[(y + 1) * w + x] as f32;
            let br = gray[(y + 1) * w + (x + 1)] as f32;
            ix[y * w + x] = ((tr + 2.0 * mr + br) - (tl + 2.0 * ml + bl)) * (1.0 / (4.0 * 255.0));
            iy[y * w + x] = ((bl + 2.0 * bc + br) - (tl + 2.0 * tc + tr)) * (1.0 / (4.0 * 255.0));
        }
    }

    let mut eig = vec![0.0f32; w * h];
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
        return Vec::new();
    }

    let mut candidates: Vec<(f32, usize, usize)> = Vec::new();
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
                candidates.push((v, x, y));
            }
        }
    }

    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    let min_dist_sq = min_distance * min_distance;
    let mut kept: Vec<[f32; 2]> = Vec::with_capacity(max_corners);
    for (_, x, y) in candidates {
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
    kept
}

fn build_pyramid(gray_u8: &[u8], w: usize, h: usize, max_level: usize) -> Vec<(Vec<f32>, usize, usize)> {
    let mut levels = Vec::with_capacity(max_level + 1);
    levels.push((gray_u8.iter().map(|&v| v as f32).collect::<Vec<_>>(), w, h));

    const K: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];
    for _ in 0..max_level {
        let (prev, pw, ph) = levels.last().unwrap();
        let nw = (*pw + 1) / 2;
        let nh = (*ph + 1) / 2;
        if nw < 6 || nh < 6 {
            break;
        }
        let mut tmp = vec![0.0f32; *pw * *ph];
        for y in 0..*ph {
            for x in 0..*pw {
                let mut s = 0.0f32;
                for (ki, &kv) in K.iter().enumerate() {
                    let sx = (x as isize + ki as isize - 2).clamp(0, *pw as isize - 1) as usize;
                    s += prev[y * *pw + sx] * kv;
                }
                tmp[y * *pw + x] = s;
            }
        }
        let mut down = vec![0.0f32; nw * nh];
        for ny in 0..nh {
            let sy_c = (ny * 2).min(*ph - 1);
            for nx in 0..nw {
                let sx_c = (nx * 2).min(*pw - 1);
                let mut s = 0.0f32;
                for (ki, &kv) in K.iter().enumerate() {
                    let sy = (sy_c as isize + ki as isize - 2).clamp(0, *ph as isize - 1) as usize;
                    s += tmp[sy * *pw + sx_c] * kv;
                }
                down[ny * nw + nx] = s;
            }
        }
        levels.push((down, nw, nh));
    }
    levels
}

/// Pure-Rust 3-level pyramidal Lucas-Kanade optical flow (`cv2.calcOpticalFlowPyrLK` equivalent).
/// Returns `(p1, status)` for each input point in `p0`.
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
    let pyr_prev = build_pyramid(prev_gray, w, h, max_level);
    let pyr_curr = build_pyramid(curr_gray, w, h, max_level);
    let levels = pyr_prev.len().min(pyr_curr.len());

    let mut p1 = p0.to_vec();
    let mut status = vec![true; p0.len()];
    let eps_sq = eps * eps;
    let win_area = ((2 * win_half + 1) * (2 * win_half + 1)) as f32;
    let min_eig_thr = 1e-4f32;

    // Precompute Scharr derivatives per level on prev pyramid
    let mut derivs = Vec::with_capacity(levels);
    for l in 0..levels {
        let (img, lw, lh) = &pyr_prev[l];
        let mut dx = vec![0.0f32; lw * lh];
        let mut dy = vec![0.0f32; lw * lh];
        for y in 0..*lh {
            let ym = y.saturating_sub(1);
            let yp = (y + 1).min(lh - 1);
            for x in 0..*lw {
                let xm = x.saturating_sub(1);
                let xp = (x + 1).min(lw - 1);
                dx[y * lw + x] = (3.0 * img[ym * lw + xp] + 10.0 * img[y * lw + xp] + 3.0 * img[yp * lw + xp]
                    - (3.0 * img[ym * lw + xm] + 10.0 * img[y * lw + xm] + 3.0 * img[yp * lw + xm]))
                    * (1.0 / 32.0);
                dy[y * lw + x] = (3.0 * img[yp * lw + xm] + 10.0 * img[yp * lw + x] + 3.0 * img[yp * lw + xp]
                    - (3.0 * img[ym * lw + xm] + 10.0 * img[ym * lw + x] + 3.0 * img[ym * lw + xp]))
                    * (1.0 / 32.0);
            }
        }
        derivs.push((dx, dy));
    }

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

            let (ip, lw, lh) = &pyr_prev[l];
            let (ic, _, _) = &pyr_curr[l];
            let (idx_img, idy_img) = &derivs[l];

            // Spatial gradient matrix G inside window around (px, py)
            let mut gxx = 0.0f32;
            let mut gxy = 0.0f32;
            let mut gyy = 0.0f32;
            let mut patch_prev = Vec::with_capacity(((2 * win_half + 1) * (2 * win_half + 1)) as usize);
            let mut patch_dx = Vec::with_capacity(patch_prev.capacity());
            let mut patch_dy = Vec::with_capacity(patch_prev.capacity());

            for wy in -win_half..=win_half {
                for wx in -win_half..=win_half {
                    let sx = px + wx as f32;
                    let sy = py + wy as f32;
                    let pv = sample_bilinear_f32(ip, *lw, *lh, sx, sy);
                    let dxv = sample_bilinear_f32(idx_img, *lw, *lh, sx, sy);
                    let dyv = sample_bilinear_f32(idy_img, *lw, *lh, sx, sy);
                    patch_prev.push(pv);
                    patch_dx.push(dxv);
                    patch_dy.push(dyv);
                    gxx += dxv * dxv;
                    gxy += dxv * dyv;
                    gyy += dyv * dyv;
                }
            }

            let trace = gxx + gyy;
            let det = gxx * gyy - gxy * gxy;
            let min_eig = (trace - ((gxx - gyy) * (gxx - gyy) + 4.0 * gxy * gxy).sqrt()) * 0.5 / win_area;
            if det.abs() < 1e-6 || min_eig < min_eig_thr {
                if l == 0 {
                    ok = false;
                }
                continue;
            }
            let inv_det = 1.0 / det;
            let (orig_gx, orig_gy) = (gx, gy);
            let eval_ssd = |cx: f32, cy: f32| -> f32 {
                let mut ssd = 0.0f32;
                let mut k = 0usize;
                for wy in -win_half..=win_half {
                    for wx in -win_half..=win_half {
                        let cv = sample_bilinear_f32(ic, *lw, *lh, cx + wx as f32, cy + wy as f32);
                        let d = patch_prev[k] - cv;
                        ssd += d * d;
                        k += 1;
                    }
                }
                ssd
            };
            let orig_ssd = eval_ssd(px + orig_gx, py + orig_gy);

            for _ in 0..max_iters {
                let cx = px + gx;
                let cy = py + gy;
                if cx < -win_half as f32
                    || cy < -win_half as f32
                    || cx > (*lw as f32 + win_half as f32)
                    || cy > (*lh as f32 + win_half as f32)
                {
                    if l > 0 {
                        gx = orig_gx;
                        gy = orig_gy;
                    } else {
                        ok = false;
                    }
                    break;
                }
                let mut bx = 0.0f32;
                let mut by = 0.0f32;
                let mut k = 0usize;
                for wy in -win_half..=win_half {
                    for wx in -win_half..=win_half {
                        let cv = sample_bilinear_f32(ic, *lw, *lh, cx + wx as f32, cy + wy as f32);
                        let diff = patch_prev[k] - cv;
                        bx += diff * patch_dx[k];
                        by += diff * patch_dy[k];
                        k += 1;
                    }
                }
                let vx = (gyy * bx - gxy * by) * inv_det;
                let vy = (gxx * by - gxy * bx) * inv_det;
                gx += vx;
                gy += vy;
                if vx * vx + vy * vy < eps_sq {
                    break;
                }
                if gx.abs() > *lw as f32 || gy.abs() > *lh as f32 {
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
                let final_ssd = eval_ssd(px + gx, py + gy);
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
    vals.sort_by(|a, b| a.total_cmp(b));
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
            current_state: ConveyorState::Unknown,
            current_speed_px: 0.0,
            dominant_axis: "auto".to_string(),
        }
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
        let mut frame_speed = 0.0;
        let mut dx_med = 0.0;
        let mut dy_med = 0.0;
        let dt_scale = match dt {
            Some(d) if d > 0.0 => (d * 30.0).max(1e-3),
            _ => 1.0,
        };

        if !crate_displacements.is_empty() {
            let mut d = crate_displacements.to_vec();
            frame_speed = median_f64(&mut d) / dt_scale;
            if let Some(vecs) = crate_vectors
                && !vecs.is_empty()
            {
                let mut vxs: Vec<f64> = vecs.iter().map(|v| v.0.abs()).collect();
                let mut vys: Vec<f64> = vecs.iter().map(|v| v.1.abs()).collect();
                dx_med = median_f64(&mut vxs) / dt_scale;
                dy_med = median_f64(&mut vys) / dt_scale;
            }
        }
        // Stationary/edge-parked crates yield 0.0 displacement; fall back to belt optical flow
        // so moving conveyor chains are not masked into false BELT: STOPPED states.
        if (crate_displacements.is_empty() || frame_speed < self.speed_threshold)
            && let Some(prev) = &self.prev_gray
            && prev.len() == 160 * 120
            && roi_curr.len() == 160 * 120
        {
            let p0 = good_features_to_track(prev, 160, 120, 30, 0.03, 8.0);
            if p0.len() > 4 {
                let (p1, st) = calc_optical_flow_pyr_lk(prev, &roi_curr, 160, 120, &p0, 10, 3, 30, 0.01);
                let roi_w = ((orig_w as f64 * 0.6) as usize).max(1) as f64;
                let roi_h = ((orig_h as f64 * 0.6) as usize).max(1) as f64;
                let mut disps = Vec::new();
                let mut dxs = Vec::new();
                let mut dys = Vec::new();
                for i in 0..p0.len() {
                    if st[i] {
                        let dx = (p1[i][0] - p0[i][0]) as f64 * (roi_w / 160.0);
                        let dy = (p1[i][1] - p0[i][1]) as f64 * (roi_h / 120.0);
                        disps.push(dx.hypot(dy));
                        dxs.push(dx.abs());
                        dys.push(dy.abs());
                    }
                }
                if disps.len() > 3 {
                    let flow_speed = median_f64(&mut disps) / dt_scale;
                    if flow_speed > frame_speed {
                        frame_speed = flow_speed;
                        dx_med = median_f64(&mut dxs) / dt_scale;
                        dy_med = median_f64(&mut dys) / dt_scale;
                    }
                }
            }
        }

        self.prev_gray = Some(roi_curr);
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
                self.dominant_axis = if mean_vx >= mean_vy * 1.15 {
                    "horizontal"
                } else {
                    "vertical"
                }
                .to_string();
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
        let roi_curr = crop_resize_area_gray(frame, x0, y0, x1, y1, 160, 120);
        self.update_gray_160x120(roi_curr, frame.width, frame.height, crate_displacements, dt, crate_vectors)
    }
}
