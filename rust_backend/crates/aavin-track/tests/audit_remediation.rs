use aavin_track::{CrateAccuracyRegulator, Detections, SegmentedCrate, segment_crates_and_packets};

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
    Detections { boxes, scores, classes }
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
        assert!(!crates[0].is_passed_locked, "must not pass-lock outside center gate");
        assert!(!crates[0].in_center_gate, "center=280 is outside [332.8, 870.4]");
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
        assert_eq!(resolve_crate_capacity("red_1000", 12, strict, ec).verified, 12);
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
    assert!(reg_flicker.collect_exited_crates(1280, 720, "rtl", 6).is_empty());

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
    assert_eq!(b_exits, 1, "second distinct crate entering upstream must count");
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
    assert_eq!(out.len(), 1, "only the finite detection may survive: {out:?}");
    assert!(out.scores[0].is_finite());
    assert!(out.boxes[0].iter().all(|v| v.is_finite()));
}
