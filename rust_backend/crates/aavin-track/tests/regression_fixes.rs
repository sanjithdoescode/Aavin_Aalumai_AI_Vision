use std::collections::BTreeMap;

use aavin_core::BgrImage;
use aavin_track::{
    ConveyorMotionDetector, ConveyorState, CrateAccuracyRegulator, SegmentedCrate,
    segment_crates_and_packets,
};

fn make_explicit_crate(
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    n_pkts: i64,
    class_id: i32,
) -> (Vec<[f32; 4]>, Vec<f32>, Vec<i32>) {
    let mut boxes = vec![[x1 as f32, y1 as f32, x2 as f32, y2 as f32]];
    let mut scores = vec![0.92f32];
    let mut classes = vec![1i32];
    let cols = 6;
    let cw = (x2 - x1).max(60) as f32;
    let ch = (y2 - y1).max(60) as f32;
    for i in 0..n_pkts {
        let c = (i % cols) as f32;
        let r = (i / cols) as f32;
        let px1 = x1 as f32 + 12.0 + c * ((cw - 24.0) / cols as f32);
        let py1 = y1 as f32 + 12.0 + r * ((ch - 24.0) / 4.0);
        boxes.push([px1, py1, px1 + 36.0, py1 + 48.0]);
        scores.push(0.85);
        classes.push(class_id);
    }
    (boxes, scores, classes)
}

fn make_textured_belt_frame(width: usize, height: usize, offset_x: usize) -> BgrImage {
    let mut img = BgrImage::new(width, height, 20);
    // Repeating bright chain links across the central conveyor strip (y in 200..500)
    for y in (210..500).step_by(64) {
        for x in (0..width).step_by(48) {
            let sx = (x + offset_x) % width;
            for dy in 0..24 {
                for dx in 0..20 {
                    let px = (sx + dx) % width;
                    let py = y + dy;
                    if py < height {
                        img.set_pixel(px, py, [225, 225, 225]);
                    }
                }
            }
        }
    }
    img
}

#[test]
fn oversized_or_stationary_wide_crate_cannot_poison_ref_size_and_deadlock_roi() {
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let img_w = 1280;
    let img_h = 720;

    // 1. Calibrate on normal 430x360 crates moving horizontally
    for step in 0..10 {
        let x1 = 220 + step * 35;
        let (b, s, c) = make_explicit_crate(x1, 160, x1 + 430, 520, 24, 2);
        let (rw, rh) = reg.get_reference_crate_size();
        let pred = reg.get_predicted_crate_centers();
        let mut crates = segment_crates_and_packets(
            &b,
            &s,
            &c,
            img_w,
            img_h,
            56,
            "horizontal",
            rw,
            rh,
            None,
            Some(&pred),
        );
        reg.update_and_regulate(&mut crates, img_w, img_h, "horizontal", 0.20, true);
    }
    assert!(reg.ref_crate_w.is_some());

    // 2. Simulate an unsplit wide merged/stacked detection (700x440, <8 pkts so splitter keeps it)
    // lingering inside ROI for 35 frames (> 30-sample window)
    for _ in 0..35 {
        let (b, s, c) = make_explicit_crate(250, 120, 950, 560, 5, 2);
        let (rw, rh) = reg.get_reference_crate_size();
        let pred = reg.get_predicted_crate_centers();
        let mut crates = segment_crates_and_packets(
            &b,
            &s,
            &c,
            img_w,
            img_h,
            56,
            "horizontal",
            rw,
            rh,
            None,
            Some(&pred),
        );
        reg.update_and_regulate(&mut crates, img_w, img_h, "horizontal", 0.20, true);
    }

    // Clear tracks before next normal crate arrives
    for _ in 0..14 {
        let mut empty: Vec<SegmentedCrate> = Vec::new();
        reg.update_and_regulate(&mut empty, img_w, img_h, "horizontal", 0.20, true);
    }

    // 3. Subsequent normal 430x360 crate transits ROI and exits on right -> must inspect, lock, and log
    let mut saw_in_roi = false;
    let mut saw_locked = false;
    let mut logged = Vec::new();
    for step in 0..24 {
        let x1 = 120 + step * 45;
        let x2 = (x1 + 430).min(img_w as i32);
        if x1 >= img_w as i32 - 30 {
            break;
        }
        let n_pkts = if x1 >= 150 && x2 <= 1200 { 24 } else { 10 };
        let (b, s, c) = make_explicit_crate(x1, 160, x2, 520, n_pkts, 2);
        let (rw, rh) = reg.get_reference_crate_size();
        let pred = reg.get_predicted_crate_centers();
        let mut crates = segment_crates_and_packets(
            &b,
            &s,
            &c,
            img_w,
            img_h,
            56,
            "horizontal",
            rw,
            rh,
            None,
            Some(&pred),
        );
        reg.update_and_regulate(&mut crates, img_w, img_h, "horizontal", 0.20, true);
        if let Some(cr) = crates.first() {
            if cr.in_roi {
                saw_in_roi = true;
            }
            if cr.is_passed_locked {
                saw_locked = true;
            }
        }
        for ex in reg.collect_exited_crates(img_w, img_h, "auto", 6) {
            reg.mark_logged(Some(ex.track_id));
            logged.push(ex);
        }
    }
    for _ in 0..5 {
        let mut empty: Vec<SegmentedCrate> = Vec::new();
        reg.update_and_regulate(&mut empty, img_w, img_h, "horizontal", 0.20, true);
        for ex in reg.collect_exited_crates(img_w, img_h, "auto", 6) {
            reg.mark_logged(Some(ex.track_id));
            logged.push(ex);
        }
    }

    assert!(
        saw_in_roi,
        "normal 430px crate was locked out of ROI by poisoned ref_crate_w"
    );
    assert!(saw_locked, "normal 430px crate failed to pass-lock");
    assert_eq!(logged.len(), 1, "expected 1 exited crate logged");
    assert_eq!(logged[0].verified_packets, 24);
}

#[test]
fn nested_half_crate_does_not_steal_packets_or_split_subsequent_full_crates() {
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let img_w = 1280;
    let img_h = 720;

    // 1. Nested low-score half-crate inside full crate (IoU ~ 0.54 < 0.55, IoMin ~ 0.97)
    // must be suppressed in postprocess_detections instead of stealing packets/poisoning ref_crate_w.
    let (mut b, mut s, mut c) = make_explicit_crate(464, 143, 916, 502, 24, 2);
    s[0] = 0.779;
    c[0] = 0;
    b.push([459.0, 147.0, 714.0, 506.0]);
    s.push(0.298);
    c.push(0);
    let pp = aavin_track::postprocess_detections(&b, &s, &c, img_w, img_h, 0.40, 0.288);
    let pp_crates: Vec<[f32; 4]> = pp
        .boxes
        .iter()
        .zip(pp.classes.iter())
        .filter(|(_, cl)| **cl == 0 || **cl == 1)
        .map(|(bx, _)| *bx)
        .collect();
    assert_eq!(
        pp_crates.len(),
        1,
        "nested half-crate must be suppressed: {pp_crates:?}"
    );

    // 2. Even if narrow boxes (255x359) appear repeatedly in ROI, ref_crate_w must not shrink below
    // plausible crate width or split a subsequent compact 24-packet crate (420x355, dark center divider).
    for _ in 0..8 {
        let (nb, ns, nc) = make_explicit_crate(459, 147, 714, 506, 10, 2);
        let (rw, rh) = reg.get_reference_crate_size();
        let pred = reg.get_predicted_crate_centers();
        let mut crates = segment_crates_and_packets(
            &nb,
            &ns,
            &nc,
            img_w,
            img_h,
            56,
            "horizontal",
            rw,
            rh,
            None,
            Some(&pred),
        );
        reg.update_and_regulate(&mut crates, img_w, img_h, "horizontal", 0.20, true);
    }

    let mut frame_with_divider = BgrImage::new(img_w, img_h, 190);
    for y in 145..500 {
        for x in 635..645 {
            frame_with_divider.set_pixel(x, y, [20, 20, 20]);
        }
    }
    let (fb, fs, fc) = make_explicit_crate(430, 145, 850, 500, 24, 2);
    let (rw, rh) = reg.get_reference_crate_size();
    let pred = reg.get_predicted_crate_centers();
    let full_segs = segment_crates_and_packets(
        &fb,
        &fs,
        &fc,
        img_w,
        img_h,
        56,
        "horizontal",
        rw,
        rh,
        Some(&frame_with_divider),
        Some(&pred),
    );
    assert_eq!(
        full_segs.len(),
        1,
        "single 24-packet full crate must never be split in half"
    );
    assert_eq!(full_segs[0].total_optical_packets, 24);
}

#[test]
fn poisoned_ref_crate_w_self_heals_when_normal_crates_traverse_center() {
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    reg.motion_axis = "horizontal".to_string();
    // Simulate a process whose ref_crate_w already drifted to 720px (> 430 / 0.78)
    reg.ref_crate_w = Some(720.0);
    reg.ref_crate_h = Some(460.0);

    let img_w = 1280;
    let img_h = 720;
    let mut logged = Vec::new();

    // Send 3 normal 430x360 crates sequentially through the ROI
    for crate_idx in 0..3 {
        for step in 0..22 {
            let x1 = 120 + step * 45;
            let x2 = (x1 + 430).min(img_w as i32);
            if x1 >= img_w as i32 - 30 {
                break;
            }
            let n_pkts = if x1 >= 150 && x2 <= 1200 { 24 } else { 10 };
            let (b, s, c) = make_explicit_crate(x1, 160, x2, 520, n_pkts, 2);
            let (rw, rh) = reg.get_reference_crate_size();
            let pred = reg.get_predicted_crate_centers();
            let mut crates = segment_crates_and_packets(
                &b,
                &s,
                &c,
                img_w,
                img_h,
                56,
                "horizontal",
                rw,
                rh,
                None,
                Some(&pred),
            );
            reg.update_and_regulate(&mut crates, img_w, img_h, "horizontal", 0.20, true);
            for ex in reg.collect_exited_crates(img_w, img_h, "auto", 6) {
                reg.mark_logged(Some(ex.track_id));
                logged.push(ex);
            }
        }
        for _ in 0..5 {
            let mut empty: Vec<SegmentedCrate> = Vec::new();
            reg.update_and_regulate(&mut empty, img_w, img_h, "horizontal", 0.20, true);
            for ex in reg.collect_exited_crates(img_w, img_h, "auto", 6) {
                reg.mark_logged(Some(ex.track_id));
                logged.push(ex);
            }
        }
        let _ = crate_idx;
    }

    assert!(
        !logged.is_empty(),
        "poisoned ref_crate_w never self-healed across 3 normal crates"
    );
    assert!(
        reg.ref_crate_w
            .is_some_and(|w| (400.0..=460.0).contains(&w)),
        "expected ref_crate_w to recalibrate near 430px, got {:?}",
        reg.ref_crate_w
    );
}

#[test]
fn stationary_crate_does_not_force_belt_stopped_while_conveyor_chains_move() {
    // 1. Moving textured conveyor belt (6 px/frame shift) with a stationary crate (disp=0.0)
    let mut det = ConveyorMotionDetector::new(1.2, 10);
    for step in 0..10 {
        let frame = make_textured_belt_frame(1280, 720, step * 6);
        let state = det.update(&frame, &[0.0], Some(1.0 / 25.0), Some(&[(0.0, 0.0)]));
        if step >= 4 {
            assert_eq!(
                state,
                ConveyorState::Moving,
                "step {step}: belt is physically moving (6 px/frame), stationary crate disp=0.0 must not force STOPPED (speed={:.2})",
                det.current_speed_px
            );
        }
    }

    // 2. Truly stopped textured belt (0 px/frame shift) with stationary crate -> must report STOPPED
    let mut det_stopped = ConveyorMotionDetector::new(1.2, 10);
    for step in 0..10 {
        let frame = make_textured_belt_frame(1280, 720, 0);
        let state = det_stopped.update(&frame, &[0.0], Some(1.0 / 25.0), Some(&[(0.0, 0.0)]));
        if step >= 4 {
            assert_eq!(
                state,
                ConveyorState::Stopped,
                "step {step}: belt is truly stopped, must report STOPPED (speed={:.2})",
                det_stopped.current_speed_px
            );
        }
    }

    // 3. Blank synthetic frame with moving crate disp=10.0 -> must still report MOVING via crate disp
    let blank = BgrImage::new(1280, 720, 128);
    let mut det_blank = ConveyorMotionDetector::new(1.2, 10);
    for step in 0..6 {
        let state = det_blank.update(&blank, &[10.0], Some(1.0 / 30.0), Some(&[(10.0, 0.0)]));
        if step >= 4 {
            assert_eq!(state, ConveyorState::Moving);
        }
    }
    let _ = BTreeMap::<String, i64>::new();
}
