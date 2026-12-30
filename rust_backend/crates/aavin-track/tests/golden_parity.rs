use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aavin_core::{BgrImage, evaluate_crate_fields};
use aavin_track::{
    ConveyorMotionDetector, CrateAccuracyRegulator, CrateTrackRecord, Detections, KalmanBoxTracker,
    RoiObservation, bilinear_resize_half_pixel, dedup_packet_detections,
    enhance_crate_crop_for_inference, fuse_tta_packet_views, nms_indices, postprocess_detections,
    segment_crates_and_packets,
};
use base64::Engine;
use serde::Deserialize;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("fixtures")
}

fn decode_b64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .expect("valid base64")
}

fn decode_f32_b64(s: &str) -> Vec<f32> {
    decode_b64(s)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect()
}

#[derive(Deserialize)]
struct CapDedupFixture {
    smart_dedup: DedupCase,
    postprocess: PostprocessCase,
    tta_fusion: TtaCase,
}

#[derive(Deserialize)]
struct DedupCase {
    boxes: Vec<[f32; 4]>,
    scores: Vec<f32>,
    classes: Vec<i32>,
    expected_boxes: Vec<[f32; 4]>,
    expected_scores: Vec<f32>,
    expected_classes: Vec<i32>,
}

#[derive(Deserialize)]
struct PostprocessCase {
    boxes: Vec<[f32; 4]>,
    scores: Vec<f32>,
    classes: Vec<i32>,
    img_w: usize,
    img_h: usize,
    conf_thresh: f32,
    crate_thresh: f32,
    expected_boxes: Vec<[f32; 4]>,
    expected_scores: Vec<f32>,
    expected_classes: Vec<i32>,
    tied_nms_boxes: Vec<[f32; 4]>,
    tied_nms_expected_indices: Vec<usize>,
}

#[derive(Deserialize)]
struct TtaCase {
    orig_boxes: Vec<[f32; 4]>,
    orig_scores: Vec<f32>,
    orig_classes: Vec<i32>,
    flip_boxes: Vec<[f32; 4]>,
    flip_scores: Vec<f32>,
    flip_classes: Vec<i32>,
    img_w: f32,
    high_conf: f32,
    rescue_conf: f32,
    expected_boxes: Vec<[f32; 4]>,
    expected_scores: Vec<f32>,
    expected_classes: Vec<i32>,
}

fn assert_dets_eq(got: &Detections, eb: &[[f32; 4]], es: &[f32], ec: &[i32], label: &str) {
    assert_eq!(got.classes, ec, "{label} classes mismatch");
    assert_eq!(got.boxes.len(), eb.len(), "{label} box count mismatch");
    for (i, (gb, b)) in got.boxes.iter().zip(eb.iter()).enumerate() {
        for c in 0..4 {
            assert!(
                (gb[c] - b[c]).abs() < 1e-4,
                "{label} box[{i}][{c}]: {} vs {}",
                gb[c],
                b[c]
            );
        }
        assert!(
            (got.scores[i] - es[i]).abs() < 1e-5,
            "{label} score[{i}]: {} vs {}",
            got.scores[i],
            es[i]
        );
    }
}

#[test]
fn golden_dedup_postprocess_nms_and_tta() {
    let f: CapDedupFixture = serde_json::from_str(
        &std::fs::read_to_string(fixtures_dir().join("capacity_and_dedup.json")).unwrap(),
    )
    .unwrap();

    let dd = dedup_packet_detections(
        &f.smart_dedup.boxes,
        &f.smart_dedup.scores,
        &f.smart_dedup.classes,
        0.58,
        0.80,
    );
    assert_dets_eq(
        &dd,
        &f.smart_dedup.expected_boxes,
        &f.smart_dedup.expected_scores,
        &f.smart_dedup.expected_classes,
        "smart_dedup",
    );

    let pp = postprocess_detections(
        &f.postprocess.boxes,
        &f.postprocess.scores,
        &f.postprocess.classes,
        f.postprocess.img_w,
        f.postprocess.img_h,
        f.postprocess.conf_thresh,
        f.postprocess.crate_thresh,
    );
    assert_dets_eq(
        &pp,
        &f.postprocess.expected_boxes,
        &f.postprocess.expected_scores,
        &f.postprocess.expected_classes,
        "postprocess",
    );

    let tied_scores = vec![1.0f32; f.postprocess.tied_nms_boxes.len()];
    let tied_idx = nms_indices(&f.postprocess.tied_nms_boxes, &tied_scores, 0.5);
    assert_eq!(
        tied_idx, f.postprocess.tied_nms_expected_indices,
        "tied_nms"
    );

    let orig = Detections {
        boxes: f.tta_fusion.orig_boxes,
        scores: f.tta_fusion.orig_scores,
        classes: f.tta_fusion.orig_classes,
    };
    let flip = Detections {
        boxes: f.tta_fusion.flip_boxes,
        scores: f.tta_fusion.flip_scores,
        classes: f.tta_fusion.flip_classes,
    };
    let fused = fuse_tta_packet_views(
        &orig,
        &flip,
        f.tta_fusion.img_w,
        f.tta_fusion.high_conf,
        f.tta_fusion.rescue_conf,
        0.35,
    );
    assert_dets_eq(
        &fused,
        &f.tta_fusion.expected_boxes,
        &f.tta_fusion.expected_scores,
        &f.tta_fusion.expected_classes,
        "tta_fusion",
    );
}

#[derive(Deserialize)]
struct TrackingFixture {
    kalman_trace: Vec<KalmanStep>,
    merged_crate_split: MergedSplitCase,
    consensus_cases: Vec<ConsensusCase>,
    sequences: BTreeMap<String, SequenceCase>,
}

#[derive(Deserialize)]
struct KalmanStep {
    step: usize,
    pred_bbox: [i32; 4],
    meas_bbox: [i32; 4],
    post_bbox: [i32; 4],
    center: [f64; 2],
    velocity: [f64; 2],
    x: [f32; 6],
}

#[derive(Deserialize)]
struct MergedSplitCase {
    img_w: usize,
    img_h: usize,
    divider_x_range: [usize; 2],
    divider_y_range: [usize; 2],
    bg_val: u8,
    divider_val: u8,
    boxes: Vec<[f32; 4]>,
    scores: Vec<f32>,
    classes: Vec<i32>,
    expected_crates: Vec<ExpectedCrate>,
}

#[derive(Deserialize)]
struct ExpectedCrate {
    bbox: [i32; 4],
    raw_bbox: [i32; 4],
    total_optical_packets: i64,
    variant_counts: BTreeMap<String, i64>,
}

#[derive(Deserialize)]
struct ConsensusObsJson {
    raw_count: i64,
    variant_counts_weighted: BTreeMap<String, f64>,
    variant_counts: BTreeMap<String, i64>,
    cx_norm: f64,
    cy_norm: f64,
    conf_sum: f64,
}

#[derive(Deserialize)]
struct ConsensusExpected {
    dominant_id: String,
    stabilized_pkts: i64,
    temporal_smoothed_packets: i64,
    verified_packets: i64,
    expected_packets: i64,
    is_compensated: bool,
    compensation_type: String,
    regulation_note: String,
    regulation_confidence: f64,
    variant_counts: BTreeMap<String, i64>,
    raw_optical_packets: i64,
}

#[derive(Deserialize)]
struct ConsensusCase {
    name: String,
    error_correction: bool,
    observations: Vec<ConsensusObsJson>,
    expected: ConsensusExpected,
}

#[derive(Deserialize)]
struct SequenceStep {
    boxes: Vec<[f32; 4]>,
    scores: Vec<f32>,
    classes: Vec<i32>,
}

#[derive(Deserialize)]
struct ExpectedSeqFrame {
    step: usize,
    dominant_id: String,
    verified_packets: i64,
    verdict: String,
    verdict_level: String,
    active_in_roi: bool,
    active_is_scanning: bool,
}

#[derive(Deserialize)]
struct ExpectedSeqLogged {
    dominant_id: String,
    verified_packets: i64,
    expected_packets: i64,
    verdict: String,
    verdict_level: String,
}

#[derive(Deserialize)]
struct SequenceCase {
    steps: Vec<SequenceStep>,
    expected_frames: Vec<ExpectedSeqFrame>,
    expected_logged: Vec<ExpectedSeqLogged>,
}

#[test]
fn golden_kalman_split_consensus_and_sequences() {
    let f: TrackingFixture = serde_json::from_str(
        &std::fs::read_to_string(fixtures_dir().join("tracking_and_consensus.json")).unwrap(),
    )
    .unwrap();

    // 1. Kalman exact trace
    let mut kf = KalmanBoxTracker::new([100, 150, 420, 510]);
    for s in &f.kalman_trace {
        assert_eq!(kf.predict(), s.pred_bbox, "kalman step {} pred", s.step);
        kf.update(s.meas_bbox);
        assert_eq!(kf.get_bbox(), s.post_bbox, "kalman step {} post", s.step);
        assert!((kf.center().0 - s.center[0]).abs() < 1e-3);
        assert!((kf.center().1 - s.center[1]).abs() < 1e-3);
        assert!((kf.velocity().0 - s.velocity[0]).abs() < 1e-3);
        assert!((kf.velocity().1 - s.velocity[1]).abs() < 1e-3);
        for i in 0..6 {
            assert!(
                (kf.x[i] - s.x[i]).abs() < 1e-3,
                "kalman x[{i}] step {}",
                s.step
            );
        }
    }

    // 2. Merged crate 3-tier split
    let ms = &f.merged_crate_split;
    let mut frame = BgrImage::new(ms.img_w, ms.img_h, ms.bg_val);
    for y in ms.divider_y_range[0]..ms.divider_y_range[1] {
        for x in ms.divider_x_range[0]..ms.divider_x_range[1] {
            frame.set_pixel(x, y, [ms.divider_val; 3]);
        }
    }
    let got_crates = segment_crates_and_packets(
        &ms.boxes,
        &ms.scores,
        &ms.classes,
        ms.img_w,
        ms.img_h,
        56,
        "horizontal",
        None,
        None,
        Some(&frame),
        None,
    );
    assert_eq!(
        got_crates.len(),
        ms.expected_crates.len(),
        "merged split count"
    );
    for (i, (gc, ec)) in got_crates.iter().zip(ms.expected_crates.iter()).enumerate() {
        assert_eq!(gc.bbox, ec.bbox, "split[{i}] bbox");
        assert_eq!(gc.raw_bbox, ec.raw_bbox, "split[{i}] raw_bbox");
        assert_eq!(
            gc.total_optical_packets, ec.total_optical_packets,
            "split[{i}] pkts"
        );
        assert_eq!(gc.variant_counts, ec.variant_counts, "split[{i}] variants");
    }

    // 3. Consensus cases
    let reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    for c in &f.consensus_cases {
        let mut tr = CrateTrackRecord::new(1, [100, 100, 500, 500], (300.0, 300.0));
        tr.roi_observations = c
            .observations
            .iter()
            .map(|o| RoiObservation {
                raw_count: o.raw_count,
                variant_counts_weighted: o.variant_counts_weighted.clone(),
                variant_counts: o.variant_counts.clone(),
                cx_norm: o.cx_norm,
                cy_norm: o.cy_norm,
                conf_sum: o.conf_sum,
            })
            .collect();
        let got = reg.compute_pass_consensus(&tr, "blue_500", c.error_correction);
        assert_eq!(
            got.dominant_id, c.expected.dominant_id,
            "consensus {} dom",
            c.name
        );
        assert_eq!(
            got.stabilized_pkts, c.expected.stabilized_pkts,
            "consensus {} stab",
            c.name
        );
        assert_eq!(
            got.temporal_smoothed_packets, c.expected.temporal_smoothed_packets,
            "consensus {} smooth",
            c.name
        );
        assert_eq!(
            got.verified_packets, c.expected.verified_packets,
            "consensus {} verif",
            c.name
        );
        assert_eq!(
            got.expected_packets, c.expected.expected_packets,
            "consensus {} exp",
            c.name
        );
        assert_eq!(
            got.is_compensated, c.expected.is_compensated,
            "consensus {} comp",
            c.name
        );
        assert_eq!(
            got.compensation_type, c.expected.compensation_type,
            "consensus {} comp_type",
            c.name
        );
        assert_eq!(
            got.regulation_note, c.expected.regulation_note,
            "consensus {} note",
            c.name
        );
        assert!((got.regulation_confidence - c.expected.regulation_confidence).abs() < 1e-6);
        assert_eq!(
            got.variant_counts, c.expected.variant_counts,
            "consensus {} vc",
            c.name
        );
        assert_eq!(
            got.raw_optical_packets, c.expected.raw_optical_packets,
            "consensus {} raw",
            c.name
        );
    }

    // 4. Full multi-frame tracking sequences
    for (name, seq) in &f.sequences {
        let mut r = CrateAccuracyRegulator::new(12, 0.25, 3);
        let mut logged = Vec::new();
        for (idx, st) in seq.steps.iter().enumerate() {
            let (ref_w, ref_h) = r.get_reference_crate_size();
            let pred = r.get_predicted_crate_centers();
            let mut crates = segment_crates_and_packets(
                &st.boxes,
                &st.scores,
                &st.classes,
                1280,
                720,
                56,
                "auto",
                ref_w,
                ref_h,
                None,
                Some(&pred),
            );
            let (_d, _v) = r.update_and_regulate(&mut crates, 1280, 720, "auto", 0.20, false);

            // Evaluate active crate matching app.py primary selection
            let active = if !crates.is_empty() {
                let evals: Vec<_> = crates
                    .iter()
                    .map(|cr| {
                        let ev = evaluate_crate_fields(
                            &cr.variant_counts,
                            if cr.dominant_id.is_empty() {
                                None
                            } else {
                                Some(&cr.dominant_id)
                            },
                            cr.verified_packets,
                            cr.expected_packets,
                            cr.is_compensated,
                            &cr.regulation_note,
                            cr.is_scanning,
                        );
                        (cr, ev)
                    })
                    .collect();
                let axis = r.motion_axis.as_str();
                let gate_x = 1280.0 * 0.50;
                let gate_y = 720.0 * 0.52;
                let gate_rank = |c: &aavin_track::SegmentedCrate| -> (u8, f64) {
                    let rank = if c.in_roi && !c.is_passed_locked {
                        0
                    } else if c.in_roi {
                        1
                    } else if !c.is_scanning {
                        2
                    } else {
                        3
                    };
                    let dist = if axis == "horizontal" {
                        (c.center.0 - gate_x).abs()
                    } else if axis == "vertical" {
                        (c.center.1 - gate_y).abs()
                    } else {
                        (c.center.0 - gate_x).hypot(c.center.1 - gate_y)
                    };
                    (rank, dist)
                };
                let best = evals
                    .iter()
                    .min_by(|(ca, _), (cb, _)| {
                        let ra = gate_rank(ca);
                        let rb = gate_rank(cb);
                        ra.0.cmp(&rb.0).then_with(|| ra.1.total_cmp(&rb.1))
                    })
                    .unwrap();
                Some((best.0.clone(), best.1.clone()))
            } else {
                None
            };

            let ef = &seq.expected_frames[idx];
            if let Some((cr, ev)) = &active {
                assert_eq!(
                    ev.dominant_id, ef.dominant_id,
                    "seq {name} step {} dom",
                    ef.step
                );
                assert_eq!(
                    ev.verified_packets, ef.verified_packets,
                    "seq {name} step {} verif",
                    ef.step
                );
                assert_eq!(
                    ev.verdict, ef.verdict,
                    "seq {name} step {} verdict",
                    ef.step
                );
                assert_eq!(
                    ev.verdict_level, ef.verdict_level,
                    "seq {name} step {} level",
                    ef.step
                );
                assert_eq!(
                    cr.in_roi, ef.active_in_roi,
                    "seq {name} step {} in_roi",
                    ef.step
                );
                assert_eq!(
                    cr.is_scanning, ef.active_is_scanning,
                    "seq {name} step {} scanning",
                    ef.step
                );
            }

            for ex in r.collect_exited_crates(1280, 720, "auto", 6) {
                let ev = evaluate_crate_fields(
                    &ex.variant_counts,
                    Some(&ex.dominant_id),
                    ex.verified_packets,
                    ex.expected_packets,
                    ex.is_compensated,
                    &ex.regulation_note,
                    false,
                );
                r.mark_logged(Some(ex.track_id));
                logged.push(ev);
            }
        }
        assert_eq!(
            logged.len(),
            seq.expected_logged.len(),
            "seq {name} logged count"
        );
        for (i, (gl, el)) in logged.iter().zip(seq.expected_logged.iter()).enumerate() {
            assert_eq!(gl.dominant_id, el.dominant_id, "seq {name} log[{i}] dom");
            assert_eq!(
                gl.verified_packets, el.verified_packets,
                "seq {name} log[{i}] verif"
            );
            assert_eq!(
                gl.expected_packets, el.expected_packets,
                "seq {name} log[{i}] exp"
            );
            assert_eq!(gl.verdict, el.verdict, "seq {name} log[{i}] verdict");
            assert_eq!(
                gl.verdict_level, el.verdict_level,
                "seq {name} log[{i}] level"
            );
        }
    }
}

#[derive(Deserialize)]
struct CvParityFixture {
    bilinear: BilinearCase,
    clahe_cases: Vec<ClaheCase>,
    optical_flow_cases: Vec<FlowCase>,
}

#[derive(Deserialize)]
struct BilinearCase {
    src_shape: [usize; 3],
    src_u8_b64: String,
    down_shape: [usize; 3],
    down_f32_b64: String,
    up_shape: [usize; 3],
    up_f32_b64: String,
}

#[derive(Deserialize)]
struct ClaheCase {
    name: String,
    shape: [usize; 3],
    did_enhance: bool,
    input_bgr_b64: String,
    expected_bgr_b64: String,
}

#[derive(Deserialize)]
struct FlowStep {
    idx: usize,
    roi_gray_160x120_b64: String,
    state: String,
    current_speed_px: f64,
    dominant_axis: String,
    last_history_speed: f64,
    frame_bgr_b64: Option<String>,
}

#[derive(Deserialize)]
struct FlowCase {
    name: String,
    shape: [usize; 3],
    dt: f64,
    steps: Vec<FlowStep>,
}

#[test]
fn golden_cv_bilinear_clahe_and_optical_flow_parity() {
    let f: CvParityFixture = serde_json::from_str(
        &std::fs::read_to_string(fixtures_dir().join("cv_parity.json")).unwrap(),
    )
    .unwrap();

    // 1. Bilinear half-pixel resize (downscale and upscale)
    let src = decode_b64(&f.bilinear.src_u8_b64);
    let [sh, sw, _] = f.bilinear.src_shape;
    for (shape, b64, label) in [
        (f.bilinear.down_shape, &f.bilinear.down_f32_b64, "down"),
        (f.bilinear.up_shape, &f.bilinear.up_f32_b64, "up"),
    ] {
        let got = bilinear_resize_half_pixel(&src, sw, sh, shape[2], shape[1]);
        let exp = decode_f32_b64(b64);
        let max_diff = got
            .iter()
            .zip(exp.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_diff < 1e-6, "bilinear {label} max_diff={max_diff}");
    }

    // 2. OpenCV CLAHE parity (pure-Rust CIE Lab + 8x8 CLAHE + gamma LUT)
    for c in &f.clahe_cases {
        let [h, w, _] = c.shape;
        let inp = BgrImage::from_raw(w, h, decode_b64(&c.input_bgr_b64)).unwrap();
        let exp = decode_b64(&c.expected_bgr_b64);
        let (got, did) = enhance_crate_crop_for_inference(&inp);
        assert_eq!(did, c.did_enhance, "clahe {} did_enhance mismatch", c.name);
        let diffs: Vec<u8> = got
            .data
            .iter()
            .zip(exp.iter())
            .map(|(a, b)| a.abs_diff(*b))
            .collect();
        let mean_abs = diffs.iter().map(|&d| d as f64).sum::<f64>() / diffs.len() as f64;
        let max_abs = *diffs.iter().max().unwrap_or(&0);
        println!(
            "CLAHE parity [{}]: did={} mean_abs={:.3} max_abs={}",
            c.name, did, mean_abs, max_abs
        );
        if !c.did_enhance {
            assert_eq!(
                max_abs, 0,
                "clahe {} unenhanced should be bit-identical",
                c.name
            );
        } else {
            // Pure-Rust sRGB->CIE Lab->CLAHE(8x8)->Lab->sRGB vs OpenCV integer Lab lookup tables
            assert!(
                mean_abs <= 6.0,
                "clahe {} mean_abs={mean_abs:.3} exceeded 6.0",
                c.name
            );
        }
    }

    // 3. OpenCV 160x120 Shi-Tomasi + Pyramidal LK Optical Flow parity
    for c in &f.optical_flow_cases {
        let [h, w, _] = c.shape;
        let mut det = ConveyorMotionDetector::new(1.2, 10);
        for st in &c.steps {
            let state = if let Some(bgr_b64) = &st.frame_bgr_b64 {
                let frame = BgrImage::from_raw(w, h, decode_b64(bgr_b64)).unwrap();
                det.update(&frame, &[], Some(c.dt), None)
            } else {
                let gray = decode_b64(&st.roi_gray_160x120_b64);
                det.update_gray_160x120(gray, w, h, &[], Some(c.dt), None)
            };
            let speed_err = (det.current_speed_px - st.current_speed_px).abs();
            println!(
                "LK Flow [{} step {}]: state={} (exp {}), speed={:.3} (exp {:.3}, err {:.3}), axis={} (exp {})",
                c.name,
                st.idx,
                state.as_str(),
                st.state,
                det.current_speed_px,
                st.current_speed_px,
                speed_err,
                det.dominant_axis,
                st.dominant_axis
            );
            assert_eq!(
                state.as_str(),
                st.state,
                "flow {} step {} state mismatch",
                c.name,
                st.idx
            );
            let _ = st.last_history_speed;
            if st.current_speed_px > 0.0 {
                let tol = (0.35 * st.current_speed_px).max(0.5);
                assert!(
                    speed_err <= tol,
                    "flow {} step {} speed err={speed_err:.3} > tol={tol:.3}",
                    c.name,
                    st.idx
                );
            }
            assert_eq!(
                det.dominant_axis, st.dominant_axis,
                "flow {} step {} axis mismatch",
                c.name, st.idx
            );
        }
    }
}
