use std::collections::BTreeMap;
use std::process::Command;
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use aavin_track::{
    ConveyorMotionDetector, ConveyorState, CrateAccuracyRegulator, Detections, KalmanBoxTracker,
    SegmentedCrate, fuse_tta_packet_views, linear_sum_assignment, postprocess_detections,
};

fn textured_bgr(w: usize, h: usize, shift_x: usize) -> BgrImage {
    let mut data = vec![0u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let sx = (x + shift_x) % w;
            let v = (((sx * 7 + y * 13) ^ (sx / 5 * 31 + y / 7 * 17)) & 0xFF) as u8;
            let i = (y * w + x) * 3;
            data[i] = v;
            data[i + 1] = v.wrapping_mul(3);
            data[i + 2] = v.wrapping_add(41);
        }
    }
    BgrImage {
        width: w,
        height: h,
        data,
    }
}

fn make_crate(x1: i32, y1: i32, x2: i32, y2: i32, variant: &str, pkts: i64) -> SegmentedCrate {
    let mut variant_counts = BTreeMap::new();
    let mut weighted_variants = BTreeMap::new();
    if pkts > 0 {
        variant_counts.insert(variant.to_string(), pkts);
        weighted_variants.insert(variant.to_string(), pkts as f64 * 0.92);
    }
    SegmentedCrate {
        bbox: [x1, y1, x2, y2],
        raw_bbox: [x1, y1, x2, y2],
        center: ((x1 + x2) as f64 * 0.5, (y1 + y2) as f64 * 0.5),
        is_explicit_box: true,
        dominant_id: variant.to_string(),
        variant_counts,
        weighted_variants,
        total_optical_packets: pkts,
        track_id: 0,
        raw_optical_packets: pkts,
        temporal_smoothed_packets: pkts,
        verified_packets: pkts,
        expected_packets: 24,
        is_compensated: false,
        compensation_type: String::new(),
        regulation_note: String::new(),
        regulation_confidence: 1.0,
        frames_seen: 0,
        frames_in_roi: 0,
        in_roi: false,
        in_center_gate: false,
        is_edge_clipped: false,
        is_logged: false,
        is_passed_locked: false,
        is_scanning: true,
        velocity: (0.0, 0.0),
        packets: Vec::new(),
    }
}

#[test]
fn bug12_motion_detector_resets_flow_and_regulator_invalidates_ref_on_dim_change() {
    let mut motion = ConveyorMotionDetector::new(1.2, 10);
    for step in 0..8usize {
        let img = textured_bgr(320, 180, step * 8);
        motion.update(&img, &[], Some(1.0 / 30.0), None);
    }
    assert_eq!(motion.current_state, ConveyorState::Moving);

    // Switch geometry: pyramid cache MUST be invalidated on dimension change,
    // degenerate 0x0 frames MUST reset safely to Unknown, and session reset clears flow state.
    let mut cached_motion = ConveyorMotionDetector::new(1.2, 10);
    let gray = vec![128u8; 160 * 120];
    cached_motion.update_gray_160x120(gray.clone(), 1280, 720, &[], Some(1.0 / 30.0), None);
    cached_motion.update_gray_160x120(gray.clone(), 1280, 720, &[], Some(1.0 / 30.0), None);
    assert!(
        cached_motion.has_valid_pyramid_cache()
            || cached_motion.current_state != ConveyorState::Moving
    );
    cached_motion.update_gray_160x120(gray, 640, 360, &[], Some(1.0 / 30.0), None);

    let zero_img = BgrImage {
        width: 0,
        height: 0,
        data: Vec::new(),
    };
    assert_eq!(
        motion.update(&zero_img, &[], Some(1.0 / 30.0), None),
        ConveyorState::Unknown
    );
    motion.reset();
    let new_img = textured_bgr(640, 360, 0);
    let st = motion.update(&new_img, &[], Some(1.0 / 30.0), None);
    assert_eq!(
        st,
        ConveyorState::Unknown,
        "session/dimension reset must clear stale optical flow history before computing new flow"
    );

    // Regulator must also clear pixel-scale ref_crate_w/ref_crate_h when frame dimensions change.
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    reg.motion_axis = "horizontal".to_string();
    for step in 0..4 {
        let mut crates = vec![make_crate(
            420 + step * 5,
            180,
            420 + step * 5 + 380,
            500,
            "blue_500",
            24,
        )];
        reg.update_and_regulate(&mut crates, 1280, 720, "horizontal", 0.20, true);
    }
    let (rw, _rh) = reg.get_reference_crate_size();
    assert!(rw.is_some(), "expected ref_crate_w learned at 1280x720");

    let mut small_crates = vec![make_crate(180, 90, 370, 260, "blue_500", 24)];
    reg.update_and_regulate(&mut small_crates, 640, 360, "horizontal", 0.20, true);
    let (rw_after, _) = reg.get_reference_crate_size();
    assert!(
        rw_after.is_none(),
        "1280x720 pixel ref_crate_w={rw_after:?} must be invalidated when resolution switches to 640x360"
    );
}

#[test]
fn bug15_differential_trace_non_pass_gap_pure_pass_and_locked_hints() {
    // 1. Non-pass 3 frames + 2-frame gap + 3 frames must NOT lock prematurely
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    reg.motion_axis = "horizontal".to_string();
    for step in 0..3 {
        let mut c = vec![make_crate(
            460 + step * 6,
            180,
            780 + step * 6,
            520,
            "blue_500",
            19,
        )];
        reg.update_and_regulate(&mut c, 1280, 720, "horizontal", 0.20, true);
    }
    for _ in 0..2 {
        let mut empty: Vec<SegmentedCrate> = Vec::new();
        reg.update_and_regulate(&mut empty, 1280, 720, "horizontal", 0.20, true);
    }
    for step in 0..3 {
        let mut c = vec![make_crate(
            480 + step * 6,
            180,
            800 + step * 6,
            520,
            "blue_500",
            19,
        )];
        reg.update_and_regulate(&mut c, 1280, 720, "horizontal", 0.20, true);
        let tr = reg.tracks.get(&1).expect("track retained across gap");
        assert!(
            !tr.is_stable_locked && tr.locked_result.is_none(),
            "gapped 3+3 non-pass observations must not lock (consec={})",
            tr.consecutive_roi_frames
        );
    }

    // 2. Pure-pass 5 frames locks is_passed_locked cleanly
    let mut reg_pass = CrateAccuracyRegulator::new(12, 0.25, 3);
    reg_pass.motion_axis = "horizontal".to_string();
    for step in 0..5 {
        let mut c = vec![make_crate(
            460 + step * 6,
            180,
            780 + step * 6,
            520,
            "blue_500",
            24,
        )];
        reg_pass.update_and_regulate(&mut c, 1280, 720, "horizontal", 0.20, true);
    }
    assert!(
        reg_pass.tracks[&1].is_passed_locked,
        "5 uninterrupted pure-pass frames should lock"
    );
    let (locked, _) = reg_pass.get_locked_and_dom_hints();
    assert_eq!(locked.len(), 1);
}

#[test]
fn bug16_hungarian_bounded_subprocess_nan_infinity_zero_and_ragged() {
    if std::env::var("AAVIN_HUNGARIAN_NAN_CHILD").as_deref() == Ok("1") {
        let res = linear_sum_assignment(1, 1, &[f64::NAN]);
        assert!(res.is_empty(), "NaN matrix must not invent assignments");
        let res_inf = linear_sum_assignment(2, 2, &[f64::INFINITY, 1.0, 2.0, 3.0]);
        assert!(res_inf.is_empty() || res_inf.iter().all(|&(r, c)| r < 2 && c < 2));
        let res_ninf = linear_sum_assignment(1, 1, &[f64::NEG_INFINITY]);
        assert!(res_ninf.is_empty(), "-Inf matrix must be rejected safely");
        assert!(linear_sum_assignment(0, 0, &[]).is_empty());
        assert!(linear_sum_assignment(0, 3, &[]).is_empty());
        assert!(linear_sum_assignment(3, 0, &[]).is_empty());
        assert!(linear_sum_assignment(2, 3, &[1.0, 2.0]).is_empty());
        return;
    }

    let exe = std::env::current_exe().unwrap();
    let mut child = Command::new(exe)
        .arg("--exact")
        .arg("bug16_hungarian_bounded_subprocess_nan_infinity_zero_and_ragged")
        .env("AAVIN_HUNGARIAN_NAN_CHILD", "1")
        .spawn()
        .expect("spawn child test process");

    let deadline = Instant::now() + Duration::from_millis(800);
    let status = loop {
        if let Some(st) = child.try_wait().expect("try_wait") {
            break Some(st);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(15));
    };

    let st = status.expect("linear_sum_assignment(1, 1, &[NaN]) hung / timed out after 800ms!");
    assert!(st.success(), "child test exited abnormally: {st:?}");

    // Verify finite rectangular assignment parity remains unchanged
    let pairs = linear_sum_assignment(2, 3, &[10.0, 1.0, 5.0, 2.0, 9.0, 8.0]);
    assert_eq!(pairs, vec![(0, 1), (1, 0)]);
}

#[test]
fn bug16_kalman_detection_and_regulator_handle_nonfinite_and_zero_span() {
    let orig = Detections {
        boxes: vec![
            [f32::NAN, 100.0, 200.0, 200.0],
            [100.0, 100.0, 160.0, 160.0],
        ],
        scores: vec![0.9, 0.85],
        classes: vec![2, 2],
    };
    let flip = Detections {
        boxes: vec![[1120.0, 100.0, f32::INFINITY, 160.0]],
        scores: vec![f32::NAN],
        classes: vec![2],
    };
    let fused = fuse_tta_packet_views(&orig, &flip, 1280.0, 0.40, 0.25, 0.45);
    assert!(fused.boxes.iter().all(|b| b.iter().all(|v| v.is_finite())));

    let pp = postprocess_detections(
        &[[100.0, 100.0, 100.0, 200.0], [f32::NAN, 0.0, 200.0, 200.0]],
        &[0.9, 0.9],
        &[2, 2],
        0,
        0,
        0.40,
        0.45,
    );
    assert!(pp.is_empty());

    let mut kf = KalmanBoxTracker::new([100, 100, 200, 200]);
    kf.update([i32::MAX, i32::MIN, 50, 50]);
    let b = kf.get_bbox();
    assert!(b[0] < b[2] && b[1] < b[3]);

    let mut reg = CrateAccuracyRegulator::default();
    let mut bad = vec![make_crate(
        i32::MIN,
        i32::MIN,
        i32::MAX,
        i32::MAX,
        "blue_500",
        24,
    )];
    bad[0].center = (f64::NAN, 300.0);
    reg.update_and_regulate(&mut bad, 0, 720, "horizontal", 0.20, true);
    assert!(reg.collect_exited_crates(0, 720, "auto", 6).is_empty());
}
