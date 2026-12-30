use aavin_infer::{CudaKernels, MODEL_IN_H, MODEL_IN_W};
use cudarc::driver::{CudaContext, DevicePtr, LaunchConfig, PushKernelArg};

fn make_test_bgr(w: usize, h: usize) -> Vec<u8> {
    let mut bgr = vec![0u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 3;
            bgr[i] = ((x * 7 + y * 13) % 256) as u8;
            bgr[i + 1] = ((x * 11 + y * 5 + 37) % 256) as u8;
            bgr[i + 2] = ((x * 3 + y * 19 + 91) % 256) as u8;
        }
    }
    bgr
}

fn cv_area_weights(d_idx: usize, scale: f64, ssize: usize) -> Vec<(usize, f32)> {
    let fs_start = d_idx as f64 * scale;
    let fs_end = fs_start + scale;
    let cell = scale.min(ssize as f64 - fs_start).max(1e-6);
    let s1 = fs_start.ceil() as isize;
    let s2 = (fs_end.floor() as isize).min(ssize as isize - 1);
    let s1 = s1.min(s2);
    let start_idx = if s1 as f64 - fs_start > 1e-3 {
        (s1 - 1) as usize
    } else {
        s1 as usize
    };
    let end_idx_excl = if fs_end - s2 as f64 > 1e-3 {
        (s2 + 1) as usize
    } else {
        s2 as usize
    };
    (start_idx..end_idx_excl)
        .map(|s_idx| {
            let ov = fs_end.min((s_idx + 1) as f64) - fs_start.max(s_idx as f64);
            (s_idx, (ov.clamp(0.0, cell) / cell) as f32)
        })
        .collect()
}

fn sws_nv12_pixel_to_bgr(y: u8, u: u8, v: u8) -> [u8; 3] {
    let yy = ((y as i32 - 16) * 8 * 9539) >> 16;
    let cb = (u as i32 - 128) * 8;
    let cr = (v as i32 - 128) * 8;
    let b = (yy + ((cb * 16525) >> 16)).clamp(0, 255) as u8;
    let g = (yy + ((cb * -3209) >> 16) + ((cr * -6660) >> 16)).clamp(0, 255) as u8;
    let r = (yy + ((cr * 13075) >> 16)).clamp(0, 255) as u8;
    [b, g, r]
}

#[test]
fn bgr_bilinear_kernel_matches_pytorch_bound_gpu_inference() {
    let ctx = CudaContext::new(0).expect("CUDA device 0");
    let stream = ctx.new_stream().expect("CUDA stream");
    let kernels = CudaKernels::load_or_compile(&ctx, None).expect("compile kernels");

    let w = 1280usize;
    let h = 720usize;
    let bgr = make_test_bgr(w, h);

    let dev_bgr = stream.clone_htod(&bgr).expect("htod");
    let dev_out = stream
        .alloc_zeros::<f32>(3 * MODEL_IN_H * MODEL_IN_W)
        .expect("alloc");
    let cfg = LaunchConfig {
        grid_dim: (
            (MODEL_IN_W as u32).div_ceil(16),
            (MODEL_IN_H as u32).div_ceil(16),
            1,
        ),
        block_dim: (16, 16, 1),
        shared_mem_bytes: 0,
    };
    unsafe {
        let (src_ptr, _g1) = dev_bgr.device_ptr(&stream);
        let (out_ptr, _g2) = dev_out.device_ptr(&stream);
        stream
            .launch_builder(&kernels.bgr_crop_resize_nchw_norm)
            .arg(&src_ptr)
            .arg(&out_ptr)
            .arg(&(w as i32))
            .arg(&(h as i32))
            .arg(&0i32)
            .arg(&0i32)
            .arg(&(w as i32))
            .arg(&(h as i32))
            .arg(&(MODEL_IN_W as i32))
            .arg(&(MODEL_IN_H as i32))
            .arg(&0i32)
            .launch(cfg)
            .expect("launch kernel");
    }
    let got = stream.clone_dtoh(&dev_out).expect("dtoh");

    // BoundGpuInference reference: convert u8 -> f32 * (1/255) before interpolation,
    // use f32 scale = src / dst with FMA half-pixel indexing, and divide by std.
    let inv255 = 1.0f32 / 255.0;
    let scale_x = w as f32 / MODEL_IN_W as f32;
    let scale_y = h as f32 / MODEL_IN_H as f32;
    let mean = [0.485f32, 0.456, 0.406];
    let std = [0.229f32, 0.224, 0.225];
    let plane = MODEL_IN_W * MODEL_IN_H;
    let mut max_diff = 0.0f32;
    for y in 0..MODEL_IN_H {
        let sy = (y as f32 + 0.5)
            .mul_add(scale_y, -0.5)
            .clamp(0.0, (h - 1) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(h - 1);
        let h1 = sy - y0 as f32;
        let h0 = 1.0 - h1;
        for x in 0..MODEL_IN_W {
            let sx = (x as f32 + 0.5)
                .mul_add(scale_x, -0.5)
                .clamp(0.0, (w - 1) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(w - 1);
            let w1 = sx - x0 as f32;
            let w0 = 1.0 - w1;
            let i00 = (y0 * w + x0) * 3;
            let i01 = (y0 * w + x1) * 3;
            let i10 = (y1 * w + x0) * 3;
            let i11 = (y1 * w + x1) * 3;
            let out_idx = y * MODEL_IN_W + x;
            for c in 0..3 {
                let bc = 2 - c;
                let v00 = bgr[i00 + bc] as f32 * inv255;
                let v01 = bgr[i01 + bc] as f32 * inv255;
                let v10 = bgr[i10 + bc] as f32 * inv255;
                let v11 = bgr[i11 + bc] as f32 * inv255;
                let val = h0 * (w0 * v00 + w1 * v01) + h1 * (w0 * v10 + w1 * v11);
                let expected = (val - mean[c]) / std[c];
                max_diff = max_diff.max((got[c * plane + out_idx] - expected).abs());
            }
        }
    }
    assert!(
        max_diff < 1e-6,
        "CUDA bilinear kernel differs from PyTorch BoundGpuInference reference by {max_diff}"
    );
}

#[test]
fn area_crop_and_post_resize_flip_kernels_match_reference() {
    let ctx = CudaContext::new(0).expect("CUDA device 0");
    let stream = ctx.new_stream().expect("CUDA stream");
    let kernels = CudaKernels::load_or_compile(&ctx, None).expect("compile kernels");

    let src_w = 1280usize;
    let src_h = 960usize;
    let crop_x1 = 115usize;
    let crop_y1 = 73usize;
    let crop_w = 1032usize;
    let crop_h = 840usize;
    let bgr = make_test_bgr(src_w, src_h);

    let dev_bgr = stream.clone_htod(&bgr).expect("htod");
    let dev_orig = stream
        .alloc_zeros::<f32>(3 * MODEL_IN_H * MODEL_IN_W)
        .expect("alloc orig");
    let dev_flip = stream
        .alloc_zeros::<f32>(3 * MODEL_IN_H * MODEL_IN_W)
        .expect("alloc flip");
    let cfg = LaunchConfig {
        grid_dim: (
            (MODEL_IN_W as u32).div_ceil(16),
            (MODEL_IN_H as u32).div_ceil(16),
            1,
        ),
        block_dim: (16, 16, 1),
        shared_mem_bytes: 0,
    };
    for (flip_mode, target) in [(0i32, &dev_orig), (2i32, &dev_flip)] {
        unsafe {
            let (src_ptr, _g1) = dev_bgr.device_ptr(&stream);
            let (out_ptr, _g2) = target.device_ptr(&stream);
            stream
                .launch_builder(&kernels.bgr_crop_resize_area_nchw_norm)
                .arg(&src_ptr)
                .arg(&out_ptr)
                .arg(&(src_w as i32))
                .arg(&(src_h as i32))
                .arg(&(crop_x1 as i32))
                .arg(&(crop_y1 as i32))
                .arg(&(crop_w as i32))
                .arg(&(crop_h as i32))
                .arg(&(MODEL_IN_W as i32))
                .arg(&(MODEL_IN_H as i32))
                .arg(&flip_mode)
                .launch(cfg)
                .expect("launch area kernel");
        }
    }
    let got_orig = stream.clone_dtoh(&dev_orig).expect("dtoh orig");
    let got_flip = stream.clone_dtoh(&dev_flip).expect("dtoh flip");

    let mean = [0.485f32, 0.456, 0.406];
    let std = [0.229f32, 0.224, 0.225];
    let inv255 = 1.0f32 / 255.0;
    let scale_x = crop_w as f64 / MODEL_IN_W as f64;
    let scale_y = crop_h as f64 / MODEL_IN_H as f64;
    let plane = MODEL_IN_W * MODEL_IN_H;
    let x_tabs: Vec<Vec<(usize, f32)>> = (0..MODEL_IN_W)
        .map(|x| cv_area_weights(x, scale_x, crop_w))
        .collect();

    let mut max_diff = 0.0f32;
    for y in 0..MODEL_IN_H {
        let y_tab = cv_area_weights(y, scale_y, crop_h);
        for (x, x_tab) in x_tabs.iter().enumerate() {
            let mut acc = [0.0f32; 3];
            for &(cy, wy) in &y_tab {
                let py = (crop_y1 + cy).min(src_h - 1);
                let mut row = [0.0f32; 3];
                for &(cx, wx) in x_tab {
                    let px = (crop_x1 + cx).min(src_w - 1);
                    let idx = (py * src_w + px) * 3;
                    for c in 0..3 {
                        row[c] += bgr[idx + c] as f32 * wx;
                    }
                }
                for c in 0..3 {
                    acc[c] += row[c] * wy;
                }
            }
            for c in 0..3 {
                let u8_val = (acc[2 - c].round_ties_even() as i32).clamp(0, 255) as f32;
                let expected = (u8_val * inv255 - mean[c]) / std[c];
                let idx_orig = c * plane + y * MODEL_IN_W + x;
                let idx_flip = c * plane + y * MODEL_IN_W + (MODEL_IN_W - 1 - x);
                max_diff = max_diff.max((got_orig[idx_orig] - expected).abs());
                assert!(
                    (got_orig[idx_orig] - got_flip[idx_flip]).abs() == 0.0,
                    "post-resize flip_mode=2 mismatch at ({x},{y},{c})"
                );
            }
        }
    }
    assert!(
        max_diff < 1e-6,
        "CUDA area kernel differs from OpenCV-exact reference by {max_diff}"
    );
}

#[test]
fn nv12_sws_area_kernels_match_bgr_equivalent() {
    let ctx = CudaContext::new(0).expect("CUDA device 0");
    let stream = ctx.new_stream().expect("CUDA stream");
    let kernels = CudaKernels::load_or_compile(&ctx, None).expect("compile kernels");

    let src_w = 1280usize;
    let src_h = 960usize;
    let y_stride = 1536usize;
    let uv_stride = 1536usize;
    let mut y_plane = vec![0u8; y_stride * src_h];
    let mut uv_plane = vec![128u8; uv_stride * (src_h / 2)];
    for py in 0..src_h {
        for px in 0..src_w {
            y_plane[py * y_stride + px] = (16 + ((px * 5 + py * 9) % 219)) as u8;
        }
    }
    for cy in 0..(src_h / 2) {
        for cx in 0..(src_w / 2) {
            uv_plane[cy * uv_stride + cx * 2] = (64 + ((cx * 7 + cy * 3) % 128)) as u8;
            uv_plane[cy * uv_stride + cx * 2 + 1] = (64 + ((cx * 3 + cy * 11) % 128)) as u8;
        }
    }

    let mut bgr_ref = vec![0u8; src_w * src_h * 3];
    for py in 0..src_h {
        for px in 0..src_w {
            let yv = y_plane[py * y_stride + px];
            let u = uv_plane[(py / 2) * uv_stride + (px / 2) * 2];
            let v = uv_plane[(py / 2) * uv_stride + (px / 2) * 2 + 1];
            let px_bgr = sws_nv12_pixel_to_bgr(yv, u, v);
            let idx = (py * src_w + px) * 3;
            bgr_ref[idx..idx + 3].copy_from_slice(&px_bgr);
        }
    }

    let dev_y = stream.clone_htod(&y_plane).expect("htod y");
    let dev_uv = stream.clone_htod(&uv_plane).expect("htod uv");
    let dev_bgr = stream.clone_htod(&bgr_ref).expect("htod bgr");

    let dst_w = 640usize;
    let dst_h = 480usize;
    let dev_u8_nv12 = stream
        .alloc_zeros::<u8>(dst_w * dst_h * 3)
        .expect("alloc u8");
    let dev_nchw_nv12 = stream
        .alloc_zeros::<f32>(3 * MODEL_IN_H * MODEL_IN_W)
        .expect("alloc nchw nv12");
    let dev_nchw_bgr = stream
        .alloc_zeros::<f32>(3 * MODEL_IN_H * MODEL_IN_W)
        .expect("alloc nchw bgr");

    let cfg_u8 = LaunchConfig {
        grid_dim: ((dst_w as u32).div_ceil(16), (dst_h as u32).div_ceil(16), 1),
        block_dim: (16, 16, 1),
        shared_mem_bytes: 0,
    };
    let cfg_544 = LaunchConfig {
        grid_dim: (
            (MODEL_IN_W as u32).div_ceil(16),
            (MODEL_IN_H as u32).div_ceil(16),
            1,
        ),
        block_dim: (16, 16, 1),
        shared_mem_bytes: 0,
    };

    unsafe {
        let (yp, _gy) = dev_y.device_ptr(&stream);
        let (uvp, _guv) = dev_uv.device_ptr(&stream);
        let (bp, _gb) = dev_bgr.device_ptr(&stream);
        let (u8p, _gu8) = dev_u8_nv12.device_ptr(&stream);
        let (np, _gn) = dev_nchw_nv12.device_ptr(&stream);
        let (bgp, _gbn) = dev_nchw_bgr.device_ptr(&stream);

        stream
            .launch_builder(&kernels.nv12_area_crop_to_bgr_u8)
            .arg(&yp)
            .arg(&(y_stride as i32))
            .arg(&uvp)
            .arg(&(uv_stride as i32))
            .arg(&u8p)
            .arg(&(src_w as i32))
            .arg(&(src_h as i32))
            .arg(&0i32)
            .arg(&0i32)
            .arg(&(src_w as i32))
            .arg(&(src_h as i32))
            .arg(&(dst_w as i32))
            .arg(&(dst_h as i32))
            .arg(&0i32)
            .arg(&0i32)
            .launch(cfg_u8)
            .expect("launch nv12_area_crop_to_bgr_u8");

        stream
            .launch_builder(&kernels.nv12_crop_area_nchw_norm)
            .arg(&yp)
            .arg(&(y_stride as i32))
            .arg(&uvp)
            .arg(&(uv_stride as i32))
            .arg(&np)
            .arg(&(src_w as i32))
            .arg(&(src_h as i32))
            .arg(&64i32)
            .arg(&48i32)
            .arg(&960i32)
            .arg(&800i32)
            .arg(&(MODEL_IN_W as i32))
            .arg(&(MODEL_IN_H as i32))
            .arg(&0i32)
            .arg(&0i32)
            .arg(&2i32)
            .launch(cfg_544)
            .expect("launch nv12_crop_area_nchw_norm");

        stream
            .launch_builder(&kernels.bgr_crop_resize_area_nchw_norm)
            .arg(&bp)
            .arg(&bgp)
            .arg(&(src_w as i32))
            .arg(&(src_h as i32))
            .arg(&64i32)
            .arg(&48i32)
            .arg(&960i32)
            .arg(&800i32)
            .arg(&(MODEL_IN_W as i32))
            .arg(&(MODEL_IN_H as i32))
            .arg(&2i32)
            .launch(cfg_544)
            .expect("launch bgr_crop_resize_area_nchw_norm");
    }

    let got_u8 = stream.clone_dtoh(&dev_u8_nv12).expect("dtoh u8");
    let got_nchw_nv12 = stream.clone_dtoh(&dev_nchw_nv12).expect("dtoh nchw nv12");
    let got_nchw_bgr = stream.clone_dtoh(&dev_nchw_bgr).expect("dtoh nchw bgr");

    assert_eq!(got_u8.len(), dst_w * dst_h * 3);
    assert!(got_u8.iter().any(|&v| v > 0));
    assert_eq!(
        got_nchw_nv12, got_nchw_bgr,
        "NV12 studio-range BT.601 area+flip must match BGR reference bit-for-bit"
    );
}
