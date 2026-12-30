use std::collections::VecDeque;

use aavin_core::BgrImage;
use aavin_track::{
    ConveyorMotionDetector, ConveyorState, calc_optical_flow_pyr_lk, crop_resize_area_gray,
    good_features_to_track,
};

fn make_textured_gray_160x120(shift_x: usize, shift_y: usize) -> Vec<u8> {
    let (w, h) = (160usize, 120usize);
    let mut gray = vec![0u8; w * h];
    for y in 0..h {
        let py = y + shift_y;
        for x in 0..w {
            let px = x + shift_x;
            let checker = ((px / 8) ^ (py / 8)) & 1;
            let ridge = ((px.wrapping_mul(17) ^ py.wrapping_mul(31)) & 0x3f) as u8;
            let base = if checker == 0 { 45u8 } else { 185u8 };
            gray[y * w + x] = base.saturating_add(ridge / 2);
        }
    }
    gray
}

fn make_textured_bgr(w: usize, h: usize, shift_x: usize) -> BgrImage {
    let mut data = vec![0u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let sx = x + shift_x;
            let v = if ((sx / 24) ^ (y / 24)) & 1 == 0 {
                40u8
            } else {
                200u8
            };
            let noise = ((sx.wrapping_mul(13) ^ y.wrapping_mul(29)) & 0x1f) as u8;
            let idx = (y * w + x) * 3;
            data[idx] = v.saturating_add(noise);
            data[idx + 1] = v.saturating_sub(noise / 2);
            data[idx + 2] = v;
        }
    }
    BgrImage::from_raw(w, h, data).unwrap()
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

/// Uncached reference implementation using standalone `good_features_to_track` and
/// `calc_optical_flow_pyr_lk` on every fallback frame.
struct UncachedMotionReference {
    speed_threshold: f64,
    history_len: usize,
    history: VecDeque<f64>,
    prev_gray: Option<Vec<u8>>,
    current_state: ConveyorState,
    current_speed_px: f64,
}

impl UncachedMotionReference {
    fn new(speed_threshold: f64, history_len: usize) -> Self {
        Self {
            speed_threshold,
            history_len,
            history: VecDeque::with_capacity(history_len),
            prev_gray: None,
            current_state: ConveyorState::Unknown,
            current_speed_px: 0.0,
        }
    }

    fn update_gray_160x120(
        &mut self,
        roi_curr: Vec<u8>,
        orig_w: usize,
        orig_h: usize,
        crate_displacements: &[f64],
        dt: Option<f64>,
    ) -> ConveyorState {
        let mut frame_speed = 0.0;
        let dt_scale = match dt {
            Some(d) if d > 0.0 => (d * 30.0).max(1e-3),
            _ => 1.0,
        };
        if !crate_displacements.is_empty() {
            let mut d = crate_displacements.to_vec();
            frame_speed = median_f64(&mut d) / dt_scale;
        }
        if (crate_displacements.is_empty() || frame_speed < self.speed_threshold)
            && let Some(prev) = &self.prev_gray
            && prev.len() == 160 * 120
            && roi_curr.len() == 160 * 120
        {
            let p0 = good_features_to_track(prev, 160, 120, 30, 0.03, 8.0);
            if p0.len() > 4 {
                let (p1, st) =
                    calc_optical_flow_pyr_lk(prev, &roi_curr, 160, 120, &p0, 10, 3, 30, 0.01);
                let roi_w = ((orig_w as f64 * 0.6) as usize).max(1) as f64;
                let roi_h = ((orig_h as f64 * 0.6) as usize).max(1) as f64;
                let mut disps = Vec::new();
                for i in 0..p0.len() {
                    if st[i] {
                        let dx = (p1[i][0] - p0[i][0]) as f64 * (roi_w / 160.0);
                        let dy = (p1[i][1] - p0[i][1]) as f64 * (roi_h / 120.0);
                        disps.push(dx.hypot(dy));
                    }
                }
                if disps.len() > 3 {
                    let flow_speed = median_f64(&mut disps) / dt_scale;
                    if flow_speed > frame_speed {
                        frame_speed = flow_speed;
                    }
                }
            }
        }
        self.prev_gray = Some(roi_curr);
        if self.history.len() >= self.history_len {
            self.history.pop_front();
        }
        self.history.push_back(frame_speed);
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
}

#[test]
fn crate_driven_and_fallback_transitions_match_uncached_reference() {
    let mut cached = ConveyorMotionDetector::new(1.2, 10);
    let mut reference = UncachedMotionReference::new(1.2, 10);
    let dt = Some(1.0 / 25.0);

    // Exercise:
    //  0..6   : fallback optical flow on moving belt
    //  6..11  : crate-driven bypass (invalidates cached pyramid)
    // 11..17  : fallback optical flow again (lazy rebuild from prev_gray, then cached promotion)
    // 17..22  : stationary crate (disp=0.0 < speed_threshold -> triggers fallback optical flow)
    // 22..26  : crate-driven bypass again
    // 26..32  : fallback optical flow on stopped belt
    let mut shift = 0usize;
    for step in 0..32 {
        if step < 26 {
            shift += 2;
        }
        let gray = make_textured_gray_160x120(shift, 0);
        let crate_disps: &[f64] = match step {
            6..=10 | 22..=25 => &[8.5],
            17..=21 => &[0.0],
            _ => &[],
        };

        let got_state = cached.update_gray_160x120(gray.clone(), 1280, 720, crate_disps, dt, None);
        let exp_state = reference.update_gray_160x120(gray, 1280, 720, crate_disps, dt);

        assert_eq!(
            got_state, exp_state,
            "step {step}: ConveyorState mismatch (got={got_state:?}, exp={exp_state:?})"
        );
        assert!(
            (cached.current_speed_px - reference.current_speed_px).abs() < 1e-9,
            "step {step}: current_speed_px mismatch (got={:.9}, exp={:.9})",
            cached.current_speed_px,
            reference.current_speed_px
        );
    }
}

#[test]
fn dimension_change_resets_cached_pyramid_cleanly() {
    let mut cached = ConveyorMotionDetector::new(1.2, 10);
    let mut reference = UncachedMotionReference::new(1.2, 10);
    let dt = Some(1.0 / 30.0);

    for step in 0..12 {
        let (w, h) = if step < 6 { (1280, 720) } else { (1920, 1080) };
        let gray = make_textured_gray_160x120(step * 2, 0);
        let got_state = cached.update_gray_160x120(gray.clone(), w, h, &[], dt, None);
        let exp_state = reference.update_gray_160x120(gray, w, h, &[], dt);

        assert_eq!(
            got_state, exp_state,
            "step {step}: state mismatch after dim change"
        );
        assert!(
            (cached.current_speed_px - reference.current_speed_px).abs() < 1e-9,
            "step {step}: speed mismatch after dim change"
        );
    }
}

#[test]
fn crop_resize_area_gray_handles_standard_and_edge_crops() {
    let frame = make_textured_bgr(1280, 720, 4);
    let out = crop_resize_area_gray(&frame, 256, 144, 1024, 576, 160, 120);
    assert_eq!(out.len(), 160 * 120);
    assert!(out.iter().any(|&v| v > 150) && out.iter().any(|&v| v < 80));

    // Degenerate/empty crop should not panic
    let empty = BgrImage::new(0, 0, 0);
    let out_empty = crop_resize_area_gray(&empty, 0, 0, 10, 10, 16, 12);
    assert_eq!(out_empty.len(), 16 * 12);
    assert!(out_empty.iter().all(|&v| v == 0));
}

#[test]
#[ignore = "release performance benchmark"]
fn bench_100_synthetic_textured_frames() {
    use std::hint::black_box;
    use std::time::Instant;

    let dt = Some(1.0 / 25.0);

    // 1. update_gray_160x120 across 100 textured fallback frames
    let gray_frames: Vec<Vec<u8>> = (0..105)
        .map(|i| make_textured_gray_160x120(i * 2, 0))
        .collect();
    let mut det_gray = ConveyorMotionDetector::new(1.2, 10);
    for g in gray_frames.iter().take(5) {
        black_box(det_gray.update_gray_160x120(g.clone(), 1280, 720, &[], dt, None));
    }
    let gray_bench: Vec<Vec<u8>> = gray_frames.into_iter().skip(5).collect();
    let t0 = Instant::now();
    for g in gray_bench {
        black_box(det_gray.update_gray_160x120(g, 1280, 720, &[], dt, None));
    }
    let gray_ms_per_frame = t0.elapsed().as_secs_f64() * 1000.0 / 100.0;

    // 2. ConveyorMotionDetector::update on 1280x720 BGR across 100 textured fallback frames
    let bgr_frames: Vec<BgrImage> = (0..105)
        .map(|i| make_textured_bgr(1280, 720, i * 6))
        .collect();
    let mut det_bgr = ConveyorMotionDetector::new(1.2, 10);
    for f in bgr_frames.iter().take(5) {
        black_box(det_bgr.update(f, &[], dt, None));
    }
    let t1 = Instant::now();
    for f in bgr_frames.iter().skip(5) {
        black_box(det_bgr.update(f, &[], dt, None));
    }
    let bgr_ms_per_frame = t1.elapsed().as_secs_f64() * 1000.0 / 100.0;

    println!("update_gray_160x120: {gray_ms_per_frame:.3} ms/frame (target < 6.0 ms)");
    println!(
        "ConveyorMotionDetector::update (1280x720 BGR): {bgr_ms_per_frame:.3} ms/frame (target < 7.0 ms)"
    );

    assert!(
        gray_ms_per_frame < 6.0,
        "update_gray_160x120 took {gray_ms_per_frame:.3} ms/frame, expected < 6.0 ms"
    );
    assert!(
        bgr_ms_per_frame < 7.0,
        "ConveyorMotionDetector::update took {bgr_ms_per_frame:.3} ms/frame, expected < 7.0 ms"
    );
}
