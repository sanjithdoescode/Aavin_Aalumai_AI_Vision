use aavin_track::{CrateAccuracyRegulator, Detections, SegmentedCrate, segment_crates_and_packets};
use std::collections::BTreeMap;

fn make_crate_det(x1: i32, y1: i32, x2: i32, y2: i32, n_pkts: i64, pkt_cls: i32) -> Detections {
    let mut boxes = vec![[x1 as f32, y1 as f32, x2 as f32, y2 as f32]];
    let mut scores = vec![0.92f32];
    let mut classes = vec![1i32];
    let cols = if n_pkts > 12 { 6 } else { 3 };
    let cw = (x2 - x1).max(60) as f32;
    let ch = (y2 - y1).max(60) as f32;
    for i in 0..n_pkts {
        let c = (i % cols) as f32;
        let r = (i / cols) as f32;
        let px1 = x1 as f32 + 10.0 + c * ((cw - 20.0) / cols as f32);
        let py1 = y1 as f32 + 10.0 + r * ((ch - 20.0) / 4.0);
        boxes.push([px1, py1, px1 + 32.0, py1 + 40.0]);
        scores.push(0.88);
        classes.push(pkt_cls);
    }
    Detections {
        boxes,
        scores,
        classes,
    }
}

fn step_reg(reg: &mut CrateAccuracyRegulator, dets: &Detections, ec: bool) -> Vec<SegmentedCrate> {
    let (rw, rh) = reg.get_reference_crate_size();
    let pred = reg.get_predicted_crate_centers();
    let mut crates = segment_crates_and_packets(
        &dets.boxes,
        &dets.scores,
        &dets.classes,
        1280,
        720,
        56,
        "horizontal",
        rw,
        rh,
        None,
        Some(&pred),
    );
    reg.update_and_regulate(&mut crates, 1280, 720, "horizontal", 0.20, ec);
    crates
}

#[test]
fn c2_pass_lock_never_invents_center_gate_entry_and_blocks_reverse_exit() {
    // Exact C2 probe: 1280x720, horizontal, ROI margin 0.20, 320x360 box at y=150, 12 red_1000 pkts.
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    for _ in 0..5 {
        let dets = make_crate_det(120, 150, 440, 510, 12, 4);
        let crates = step_reg(&mut reg, &dets, false);
        assert_eq!(crates.len(), 1);
        assert!(
            !crates[0].is_passed_locked,
            "must not pass-lock outside center gate"
        );
        assert!(
            !crates[0].in_center_gate,
            "center=280 is outside [332.8, 870.4]"
        );
    }
    assert!(
        !reg.tracks[&1].entered_center_gate,
        "pass lock must not invent entered_center_gate at x1=120"
    );

    for x1 in [80, 40, 10, 0] {
        let dets = make_crate_det(x1, 150, x1 + 320, 510, 12, 4);
        step_reg(&mut reg, &dets, false);
    }
    for _ in 0..3 {
        step_reg(&mut reg, &Detections::empty(), false);
    }
    assert!(
        reg.collect_exited_crates(1280, 720, "auto", 6).is_empty(),
        "withdrawing crate that never entered center gate must not emit an exit"
    );

    // Also: crate that enters from left, reaches center gate briefly, then reverses out the left entry edge
    let mut reg2 = CrateAccuracyRegulator::new(12, 0.25, 3);
    for x1 in [120, 150, 180, 210, 240, 270, 270, 270, 270, 270] {
        let dets = make_crate_det(x1, 150, x1 + 320, 510, 12, 4);
        step_reg(&mut reg2, &dets, false);
    }
    for x1 in [210, 150, 90, 40, 0] {
        let dets = make_crate_det(x1, 150, x1 + 320, 510, 12, 4);
        step_reg(&mut reg2, &dets, false);
    }
    for _ in 0..4 {
        step_reg(&mut reg2, &Detections::empty(), false);
    }
    assert!(
        reg2.collect_exited_crates(1280, 720, "auto", 6).is_empty(),
        "reverse-entry withdrawal out the entry edge must not count"
    );
}

#[test]
fn m1_interrupted_observations_do_not_accumulate_consecutive_roi_frames() {
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let dets = make_crate_det(480, 150, 800, 510, 12, 4);

    // Alternating: seen, missing, seen, missing, seen
    step_reg(&mut reg, &dets, false);
    step_reg(&mut reg, &Detections::empty(), false);
    step_reg(&mut reg, &dets, false);
    step_reg(&mut reg, &Detections::empty(), false);
    let last = step_reg(&mut reg, &dets, false);

    assert_eq!(reg.tracks[&1].consecutive_roi_frames, 1);
    assert!(!reg.tracks[&1].entered_center_gate);
    assert!(!last[0].in_center_gate);
}

#[test]
fn c3_lost_logged_track_cannot_count_again_across_13_and_30_frame_losses() {
    for loss_frames in [3usize, 12, 13, 30] {
        let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
        let parked = make_crate_det(490, 150, 810, 510, 12, 4);

        for _ in 0..8 {
            step_reg(&mut reg, &parked, false);
        }
        assert!(reg.tracks.contains_key(&1));
        reg.mark_logged(Some(1));

        for _ in 0..loss_frames {
            step_reg(&mut reg, &Detections::empty(), false);
        }

        // Restore same box for 8 frames, then advance by 40 px for 15 frames and omit 4 frames
        for _ in 0..8 {
            step_reg(&mut reg, &parked, false);
        }
        let mut exited = Vec::new();
        for step in 1..=15 {
            let x1 = 490 + step * 40;
            if x1 < 1260 {
                let d = make_crate_det(x1, 150, (x1 + 320).min(1280), 510, 12, 4);
                step_reg(&mut reg, &d, false);
            }
            for ex in reg.collect_exited_crates(1280, 720, "auto", 6) {
                reg.mark_logged(Some(ex.track_id));
                exited.push(ex);
            }
        }
        for _ in 0..4 {
            step_reg(&mut reg, &Detections::empty(), false);
            for ex in reg.collect_exited_crates(1280, 720, "auto", 6) {
                reg.mark_logged(Some(ex.track_id));
                exited.push(ex);
            }
        }
        assert!(
            exited.is_empty(),
            "C3 failed for loss_frames={loss_frames}: lost logged track counted again ({} exits)",
            exited.len()
        );
    }
}

#[test]
fn c5_strict_mode_overrides_error_correction_in_consensus_and_regulator() {
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let dets = make_crate_det(480, 150, 800, 510, 11, 4);
    for _ in 0..7 {
        let crates = step_reg(&mut reg, &dets, false); // strict=true => effective_correction=false
        assert_eq!(crates[0].verified_packets, 11);
        assert!(!crates[0].is_passed_locked);
    }

    // Mid-track strict activation unlocks tolerance-locked tracks
    let mut reg2 = CrateAccuracyRegulator::new(12, 0.25, 3);
    for _ in 0..5 {
        let crates = step_reg(&mut reg2, &dets, true);
        assert_eq!(crates[0].verified_packets, 12);
    }
    assert!(reg2.tracks[&1].is_passed_locked);
    reg2.unlock_tolerance_tracks();
    let crates_after = step_reg(&mut reg2, &dets, false);
    assert_eq!(crates_after[0].verified_packets, 11);
    assert!(!crates_after[0].is_passed_locked);
}

#[test]
fn c5_all_four_mode_combinations_and_blue_200_invariant() {
    use aavin_core::resolve_crate_capacity;

    for (strict, ec) in [(false, true), (false, false), (true, true), (true, false)] {
        let eff = ec && !strict;

        // red_1000 (12 expected)
        assert_eq!(
            resolve_crate_capacity("red_1000", 12, strict, ec).verified,
            12
        );
        let r11 = resolve_crate_capacity("red_1000", 11, strict, ec);
        assert_eq!(r11.verified, if eff { 12 } else { 11 });
        let r13 = resolve_crate_capacity("red_1000", 13, strict, ec);
        assert_eq!(r13.verified, if eff { 12 } else { 13 });

        // gold_500 (24 expected)
        let g23 = resolve_crate_capacity("gold_500", 23, strict, ec);
        assert_eq!(g23.verified, if eff { 24 } else { 23 });
        let g25 = resolve_crate_capacity("gold_500", 25, strict, ec);
        assert_eq!(g25.verified, if eff { 24 } else { 25 });

        // Empty crate must stay 0 across all modes
        let empty = resolve_crate_capacity("red_1000", 0, strict, ec);
        assert_eq!(empty.verified, 0);
        assert!(!empty.is_compensated);

        // Mandatory 200ml invariant: always resolves to 60 in all 4 combinations incl. strict=true
        let b200 = resolve_crate_capacity("blue_200", 14, strict, ec);
        assert_eq!(b200.verified, 60);
        assert_eq!(b200.expected, 60);
        assert!(b200.is_compensated);
    }
}

#[test]
fn c2_rtl_pass_entry_flicker_and_hand_occlusion_preservation() {
    // 1. Legitimate RTL traversal enters center gate and counts once exiting left edge
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    for step in 0..18 {
        let x1 = 920 - step * 50;
        let x2 = (x1 + 320).min(1280);
        if x2 <= 40 {
            break;
        }
        let dets = make_crate_det(x1.max(0), 150, x2, 510, 12, 4);
        step_reg(&mut reg, &dets, false);
    }
    for _ in 0..4 {
        step_reg(&mut reg, &Detections::empty(), false);
    }
    let exits = reg.collect_exited_crates(1280, 720, "rtl", 6);
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0].verified_packets, 12);

    // 2. Entry flicker on right side without entering center gate
    let mut reg_flicker = CrateAccuracyRegulator::new(12, 0.25, 3);
    for x1 in [920, 900, 940, 960] {
        let dets = make_crate_det(x1, 150, (x1 + 320).min(1280), 510, 12, 4);
        step_reg(&mut reg_flicker, &dets, false);
    }
    for _ in 0..4 {
        step_reg(&mut reg_flicker, &Detections::empty(), false);
    }
    assert!(
        reg_flicker
            .collect_exited_crates(1280, 720, "rtl", 6)
            .is_empty()
    );

    // 3. Hand occlusion after legitimate pass lock inside center gate preserves 12-packet lock
    let mut reg_occ = CrateAccuracyRegulator::new(12, 0.25, 3);
    for x1 in [240, 320, 420, 480, 520, 540, 560] {
        let dets = make_crate_det(x1, 150, x1 + 320, 510, 12, 4);
        step_reg(&mut reg_occ, &dets, false);
    }
    assert!(reg_occ.tracks[&1].entered_center_gate);
    assert!(reg_occ.tracks[&1].is_passed_locked);
    // Simulate hand blocking 10 of 12 pouches
    for x1 in [620, 720, 820, 920] {
        let dets = make_crate_det(x1, 150, (x1 + 320).min(1280), 510, 2, 4);
        let crates = step_reg(&mut reg_occ, &dets, false);
        assert!(crates[0].is_passed_locked);
        assert_eq!(crates[0].verified_packets, 12);
    }
    for _ in 0..4 {
        step_reg(&mut reg_occ, &Detections::empty(), false);
    }
    let occ_exits = reg_occ.collect_exited_crates(1280, 720, "ltr", 6);
    assert_eq!(occ_exits.len(), 1);
    assert_eq!(occ_exits[0].verified_packets, 12);
}

#[test]
fn c3_stall_reconnect_and_two_distinct_crates() {
    // 1. Stationary reconnect preserves logged state while new upstream crate still counts
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let parked = make_crate_det(490, 150, 810, 510, 12, 4);
    for _ in 0..6 {
        step_reg(&mut reg, &parked, false);
    }
    reg.mark_logged(Some(1));
    reg.on_camera_reconnect_or_stall(1280, 720, "ltr");
    // Reappearing previously logged crate exits -> 0 exits
    for step in 0..14 {
        let x1 = 490 + step * 50;
        if x1 >= 1240 {
            break;
        }
        let d = make_crate_det(x1, 150, (x1 + 320).min(1280), 510, 12, 4);
        step_reg(&mut reg, &d, false);
    }
    for _ in 0..4 {
        step_reg(&mut reg, &Detections::empty(), false);
    }
    assert!(reg.collect_exited_crates(1280, 720, "ltr", 6).is_empty());

    // Genuinely new upstream crate enters at left, traverses center gate, and exits -> counts 1
    for step in 0..22 {
        let x1 = 120 + step * 50;
        if x1 >= 1240 {
            break;
        }
        let d = make_crate_det(x1, 150, (x1 + 320).min(1280), 510, 12, 4);
        step_reg(&mut reg, &d, false);
    }
    for _ in 0..4 {
        step_reg(&mut reg, &Detections::empty(), false);
    }
    assert_eq!(reg.collect_exited_crates(1280, 720, "ltr", 6).len(), 1);

    // 2. Two distinct sequential identical crates (first logged, second directly following) -> second counts
    let mut reg_seq = CrateAccuracyRegulator::new(12, 0.25, 3);
    // Crate A traverses and is marked logged on exit
    for step in 0..20 {
        let x1 = 120 + step * 55;
        if x1 >= 1240 {
            break;
        }
        let d = make_crate_det(x1, 150, (x1 + 320).min(1280), 510, 12, 4);
        step_reg(&mut reg_seq, &d, false);
        for ex in reg_seq.collect_exited_crates(1280, 720, "ltr", 6) {
            reg_seq.mark_logged(Some(ex.track_id));
        }
    }
    for _ in 0..4 {
        step_reg(&mut reg_seq, &Detections::empty(), false);
        for ex in reg_seq.collect_exited_crates(1280, 720, "ltr", 6) {
            reg_seq.mark_logged(Some(ex.track_id));
        }
    }
    // Identical Crate B enters upstream and traverses -> MUST count as 1 new crate
    let mut b_exits = 0usize;
    for step in 0..20 {
        let x1 = 120 + step * 55;
        if x1 >= 1240 {
            break;
        }
        let d = make_crate_det(x1, 150, (x1 + 320).min(1280), 510, 12, 4);
        step_reg(&mut reg_seq, &d, false);
        for ex in reg_seq.collect_exited_crates(1280, 720, "ltr", 6) {
            reg_seq.mark_logged(Some(ex.track_id));
            b_exits += 1;
        }
    }
    for _ in 0..4 {
        step_reg(&mut reg_seq, &Detections::empty(), false);
        for ex in reg_seq.collect_exited_crates(1280, 720, "ltr", 6) {
            reg_seq.mark_logged(Some(ex.track_id));
            b_exits += 1;
        }
    }
    assert_eq!(
        b_exits, 1,
        "second distinct crate entering upstream must count"
    );
}

#[test]
fn m1_clean_reentry_after_flicker_enters_center_gate() {
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let dets = make_crate_det(480, 150, 800, 510, 12, 4);
    step_reg(&mut reg, &dets, false);
    step_reg(&mut reg, &Detections::empty(), false);
    assert_eq!(reg.tracks[&1].consecutive_roi_frames, 0);
    // Now 3 consecutive frames cleanly enter center gate
    for _ in 0..3 {
        step_reg(&mut reg, &dets, false);
    }
    assert_eq!(reg.tracks[&1].consecutive_roi_frames, 3);
    assert!(reg.tracks[&1].entered_center_gate);
}

#[test]
fn m3_non_finite_detections_filtered_before_nms() {
    use aavin_track::postprocess_detections;

    let boxes = [
        [f32::NAN, 100.0, 400.0, 400.0],
        [f32::INFINITY, 100.0, 400.0, 400.0],
        [100.0, 100.0, 420.0, 460.0],
    ];
    let scores = [f32::NAN, f32::INFINITY, 0.91];
    let classes = [0, 1, 1];
    let out = postprocess_detections(&boxes, &scores, &classes, 1280, 720, 0.40, 0.25);
    assert_eq!(
        out.len(),
        1,
        "only the finite detection may survive: {out:?}"
    );
    assert!(out.scores[0].is_finite());
    assert!(out.boxes[0].iter().all(|v| v.is_finite()));
}

#[allow(clippy::too_many_arguments)]
fn step_explicit_class2_trace(
    reg: &mut CrateAccuracyRegulator,
    x1: Option<i32>,
    y1: i32,
    w: i32,
    h: i32,
    n_pkts: i64,
    axis_hint: &str,
    roi_margin: f64,
) -> Vec<SegmentedCrate> {
    let mut crates = if let Some(x) = x1 {
        let mut variant_counts = BTreeMap::new();
        let mut weighted_variants = BTreeMap::new();
        if n_pkts > 0 {
            variant_counts.insert("blue_500".to_string(), n_pkts);
            weighted_variants.insert("blue_500".to_string(), n_pkts as f64 * 0.95);
        }
        let bbox = [x, y1, (x + w).min(1280), (y1 + h).min(720)];
        vec![SegmentedCrate {
            bbox,
            raw_bbox: bbox,
            center: (
                (bbox[0] + bbox[2]) as f64 * 0.5,
                (bbox[1] + bbox[3]) as f64 * 0.5,
            ),
            is_explicit_box: true,
            dominant_id: if n_pkts > 0 {
                "blue_500".to_string()
            } else {
                "empty_crate".to_string()
            },
            variant_counts,
            weighted_variants,
            total_optical_packets: n_pkts,
            track_id: 0,
            raw_optical_packets: n_pkts,
            temporal_smoothed_packets: n_pkts,
            verified_packets: n_pkts,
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
        }]
    } else {
        Vec::new()
    };
    reg.update_and_regulate(&mut crates, 1280, 720, axis_hint, roi_margin, false);
    crates
}

#[test]
fn bug24_gapped_non_pass_history_cannot_lock_or_emit_before_six_consecutive() {
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut emitted = Vec::new();
    let xs = [
        Some(680),
        Some(680),
        Some(680),
        None,
        Some(680),
        Some(680),
        Some(680),
        Some(780),
        Some(880),
        Some(940),
        None,
        None,
        None,
    ];
    for (idx, x_opt) in xs.iter().enumerate() {
        step_explicit_class2_trace(&mut reg, *x_opt, 150, 340, 340, 1, "horizontal", 0.20);
        if let Some(tr) = reg.tracks.get(&1) {
            assert!(
                tr.locked_result.is_none(),
                "step {}: ordinary lock must NOT latch without 6 consecutive clean frames (consec={}, cum={})",
                idx + 1,
                tr.consecutive_roi_frames,
                tr.frames_in_roi
            );
            assert!(
                !reg.is_track_qualified_for_exit(tr, 6),
                "step {}: gapped history must not qualify for exit",
                idx + 1
            );
        }
        emitted.extend(reg.collect_exited_crates(1280, 720, "ltr", 6));
    }
    assert!(
        emitted.is_empty(),
        "BUG-24 gapped trace (max consecutive <= 4) must emit 0 exits, got {}",
        emitted.len()
    );
}

#[test]
fn bug24_positive_control_six_clean_frames_pure_pass_and_occlusion_emit_exit() {
    // 1. Positive control: 6 clean consecutive frames then departure emits 1 defect exit
    let mut reg_pos = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut pos_exits = Vec::new();
    for x in [680, 680, 680, 680, 680, 680, 780, 880, 940] {
        step_explicit_class2_trace(&mut reg_pos, Some(x), 150, 340, 340, 1, "horizontal", 0.20);
        pos_exits.extend(reg_pos.collect_exited_crates(1280, 720, "ltr", 6));
    }
    for _ in 0..3 {
        step_explicit_class2_trace(&mut reg_pos, None, 150, 340, 340, 0, "horizontal", 0.20);
        pos_exits.extend(reg_pos.collect_exited_crates(1280, 720, "ltr", 6));
    }
    assert_eq!(
        pos_exits.len(),
        1,
        "6 clean frames before departure must emit 1 exit"
    );
    assert_eq!(pos_exits[0].verified_packets, 1);

    // 2. Pure-pass (5 clean 24-pkt frames) + occlusion during departure preserves lock and emits 1 exit
    let mut reg_pass = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut pass_exits = Vec::new();
    for step in 0..9 {
        let (x1, n_pkts) = match step {
            0..=4 => (460 + step * 20, 24),
            5..=8 => (660 + (step - 5) * 90, 2),
            _ => unreachable!(),
        };
        let dets = make_crate_det(x1, 150, (x1 + 340).min(1280), 490, n_pkts, 2);
        let crates = step_reg(&mut reg_pass, &dets, false);
        if step >= 4 {
            assert!(crates[0].is_passed_locked);
            assert_eq!(crates[0].verified_packets, 24);
        }
        pass_exits.extend(reg_pass.collect_exited_crates(1280, 720, "ltr", 6));
    }
    for _ in 0..3 {
        step_reg(&mut reg_pass, &Detections::empty(), false);
        pass_exits.extend(reg_pass.collect_exited_crates(1280, 720, "ltr", 6));
    }
    assert_eq!(
        pass_exits.len(),
        1,
        "pure-pass + departure occlusion must emit 1 exit"
    );
    assert_eq!(pass_exits[0].verified_packets, 24);
}

#[test]
fn bug25_unknown_axis_outside_center_bands_never_latches_until_axis_or_center() {
    for axis in ["horizontal", "vertical", "auto"] {
        for margin in [0.20, 0.15] {
            let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
            for frame in 0..6 {
                let crates =
                    step_explicit_class2_trace(&mut reg, Some(70), 55, 300, 180, 1, axis, margin);
                let tr = &reg.tracks[&1];
                assert!(
                    !tr.entered_center_gate,
                    "axis={axis} margin={margin} frame={frame}: corner box outside both 0.26..0.68 center bands must not latch gate"
                );
                assert!(
                    !crates[0].in_center_gate,
                    "axis={axis} margin={margin} frame={frame}: must not expose manual eligibility outside center band"
                );
                assert!(
                    tr.locked_result.is_none(),
                    "axis={axis} margin={margin} frame={frame}: must not lock outside center band"
                );
                assert!(
                    !reg.is_track_qualified_for_exit(tr, 6),
                    "axis={axis} margin={margin} frame={frame}: must not qualify for exit outside center band"
                );
            }
        }
    }

    // Deliberate full-frame static crate remains allowed under auto
    let mut reg_full = CrateAccuracyRegulator::new(12, 0.25, 3);
    for _ in 0..12 {
        step_explicit_class2_trace(&mut reg_full, Some(40), 20, 1200, 680, 24, "auto", 0.20);
    }
    assert_eq!(
        reg_full.collect_exited_crates(1280, 720, "auto", 6).len(),
        1
    );

    // Start stationary off-center in corner [70, 55, 370, 235] under auto, then move horizontally
    // across true center to acquire horizontal axis and emit one valid eventual exit.
    let mut reg_move = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut move_exits = Vec::new();
    for x in [
        70, 70, 70, 70, 70, 70, 150, 230, 310, 390, 460, 510, 560, 610, 720, 840, 950,
    ] {
        let crates =
            step_explicit_class2_trace(&mut reg_move, Some(x), 55, 300, 180, 1, "auto", 0.20);
        if x == 70 {
            assert!(!crates[0].in_center_gate);
        }
        move_exits.extend(reg_move.collect_exited_crates(1280, 720, "auto", 6));
    }
    for _ in 0..3 {
        step_explicit_class2_trace(&mut reg_move, None, 55, 300, 180, 0, "auto", 0.20);
        move_exits.extend(reg_move.collect_exited_crates(1280, 720, "auto", 6));
    }
    assert_eq!(reg_move.motion_axis, "horizontal");
    assert_eq!(
        move_exits.len(),
        1,
        "one valid exit expected after crossing center"
    );
}
