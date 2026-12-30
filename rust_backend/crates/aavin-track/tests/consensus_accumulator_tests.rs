use std::collections::{BTreeMap, VecDeque};
use std::time::Instant;

use aavin_core::{expected_crate_pkts, resolve_crate_capacity};
use aavin_track::{
    ConsensusResult, CrateAccuracyRegulator, CrateTrackRecord, RoiObservation, SegmentedCrate,
};

fn ref_median_f64(vals: &mut [f64]) -> f64 {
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

/// Exact reference full-scan implementation of `CrateAccuracyRegulator::compute_pass_consensus`
/// before the incremental accumulator optimization.
fn reference_compute_pass_consensus(
    motion_axis: &str,
    track: &CrateTrackRecord,
    fallback_dom_id: &str,
    error_correction: bool,
) -> ConsensusResult {
    if track.roi_observations.is_empty() {
        return ConsensusResult {
            dominant_id: fallback_dom_id.to_string(),
            stabilized_pkts: 0,
            verified_packets: 0,
            expected_packets: 24,
            is_compensated: false,
            compensation_type: "DEFECT".to_string(),
            regulation_note: "No Clean ROI Observations".to_string(),
            regulation_confidence: 0.0,
            temporal_smoothed_packets: 0,
            variant_counts: BTreeMap::new(),
            raw_optical_packets: track.raw_optical_packets,
        };
    }

    let all_obs: Vec<&RoiObservation> = track.roi_observations.iter().collect();
    let core_obs: Vec<&RoiObservation> = match motion_axis {
        "horizontal" => all_obs
            .iter()
            .copied()
            .filter(|o| o.cx_norm >= 0.22 && o.cx_norm <= 0.78)
            .collect(),
        "vertical" => all_obs
            .iter()
            .copied()
            .filter(|o| o.cy_norm >= 0.22 && o.cy_norm <= 0.78)
            .collect(),
        _ => all_obs.clone(),
    };

    let target_obs = if core_obs.len() >= 4 {
        &core_obs
    } else {
        &all_obs
    };
    let n_obs = target_obs.len();
    let min_sustain = if n_obs >= 5 {
        3
    } else if n_obs >= 2 {
        2
    } else {
        1
    };

    let raw_counts: Vec<i64> = target_obs.iter().map(|o| o.raw_count).collect();
    let max_raw = raw_counts.iter().copied().max().unwrap_or(0);
    let min_raw = raw_counts.iter().copied().min().unwrap_or(0);
    let clean_obs: Vec<&RoiObservation> = if max_raw >= 16 {
        let mut upper: Vec<f64> = raw_counts
            .iter()
            .copied()
            .filter(|&c| c as f64 >= max_raw as f64 * 0.65)
            .map(|c| c as f64)
            .collect();
        if upper.len() >= min_sustain {
            let upper_med = ref_median_f64(&mut upper);
            if (min_raw as f64) < 0.55 * upper_med {
                let filtered: Vec<&RoiObservation> = target_obs
                    .iter()
                    .copied()
                    .filter(|o| (o.raw_count as f64) >= 0.55 * upper_med)
                    .collect();
                if !filtered.is_empty() {
                    filtered
                } else {
                    target_obs.clone()
                }
            } else {
                target_obs.clone()
            }
        } else {
            target_obs.clone()
        }
    } else {
        target_obs.clone()
    };

    let mut hist_counts: BTreeMap<i64, usize> = BTreeMap::new();
    let mut conf_by_count: BTreeMap<i64, f64> = BTreeMap::new();
    for o in &clean_obs {
        *hist_counts.entry(o.raw_count).or_insert(0) += 1;
        *conf_by_count.entry(o.raw_count).or_insert(0.0) += o.conf_sum;
    }

    let n_clean = clean_obs.len();
    let sustain_req = if n_clean >= 5 {
        3usize.max((0.12 * n_clean as f64).round_ties_even() as usize)
    } else if n_clean >= 2 {
        2
    } else {
        1
    };

    let mode_pkts = hist_counts
        .iter()
        .max_by(|&(&c1, &f1), &(&c2, &f2)| {
            f1.cmp(&f2)
                .then_with(|| {
                    conf_by_count
                        .get(&c1)
                        .copied()
                        .unwrap_or(0.0)
                        .total_cmp(&conf_by_count.get(&c2).copied().unwrap_or(0.0))
                })
                .then_with(|| c1.cmp(&c2))
        })
        .map(|(&c, _)| c)
        .unwrap_or(0);

    let mut stabilized_pkts = hist_counts
        .iter()
        .filter(|(_, freq)| **freq >= sustain_req)
        .map(|(&cnt, _)| cnt)
        .max()
        .unwrap_or(mode_pkts);

    let aggregate_variants = |pkts: i64| -> BTreeMap<String, f64> {
        let matching: Vec<&RoiObservation> = clean_obs
            .iter()
            .copied()
            .filter(|o| o.raw_count == pkts)
            .collect();
        let pool = if matching.is_empty() {
            &clean_obs
        } else {
            &matching
        };
        let mut combined = BTreeMap::new();
        for o in pool {
            for (k, &v) in &o.variant_counts_weighted {
                *combined.entry(k.clone()).or_insert(0.0) += v;
            }
        }
        combined
    };

    let mut combined_variants = aggregate_variants(stabilized_pkts);
    let fallback_clean = if fallback_dom_id != "none" {
        fallback_dom_id
    } else {
        "blue_500"
    };
    let mut weighted_dom = combined_variants
        .iter()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(k, _)| k.clone())
        .unwrap_or_else(|| fallback_clean.to_string());

    let expected_cap = expected_crate_pkts(&weighted_dom);
    if weighted_dom != "blue_200" && stabilized_pkts > expected_cap {
        let overfill_req = if n_clean >= 6 {
            (sustain_req + 1).max((0.42 * n_clean as f64).ceil() as usize)
        } else if n_clean >= 5 {
            (sustain_req + 1).max((0.25 * n_clean as f64).round_ties_even() as usize)
        } else {
            sustain_req
        };
        let exp_freq = hist_counts.get(&expected_cap).copied().unwrap_or(0);
        let cur_freq = hist_counts.get(&stabilized_pkts).copied().unwrap_or(0);
        if cur_freq < overfill_req || (n_clean >= 6 && cur_freq <= exp_freq) {
            stabilized_pkts = hist_counts
                .iter()
                .filter(|&(&cnt, &freq)| {
                    freq >= overfill_req && (cnt <= expected_cap || freq > exp_freq || n_clean < 6)
                })
                .map(|(&cnt, _)| cnt)
                .max()
                .unwrap_or(mode_pkts);
            combined_variants = aggregate_variants(stabilized_pkts);
            weighted_dom = combined_variants
                .iter()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|(k, _)| k.clone())
                .unwrap_or_else(|| fallback_clean.to_string());
        }
    }

    let total_weight: f64 = combined_variants.values().sum();
    let b200_weight = combined_variants.get("blue_200").copied().unwrap_or(0.0);
    let b200_share = if total_weight > 0.0 {
        b200_weight / total_weight
    } else {
        0.0
    };
    let b200_strong_frames = clean_obs
        .iter()
        .filter(|o| o.variant_counts.get("blue_200").copied().unwrap_or(0) >= 3)
        .count();
    let b200_min_frames = if clean_obs.len() >= 3 { 2 } else { 1 };

    let dom_id = if stabilized_pkts > 0
        && (weighted_dom == "blue_200"
            || (b200_share >= 0.40 && b200_strong_frames >= b200_min_frames))
    {
        "blue_200".to_string()
    } else if stabilized_pkts == 0 {
        "empty_crate".to_string()
    } else {
        weighted_dom
    };

    let (verif_pkts, exp_pkts, is_comp, overlap_note, v_counts_locked) = if dom_id == "empty_crate"
    {
        (0, 24, false, "Empty Container".to_string(), BTreeMap::new())
    } else {
        let matching: Vec<&RoiObservation> = clean_obs
            .iter()
            .copied()
            .filter(|o| o.raw_count == stabilized_pkts)
            .collect();
        let score_pool = if matching.is_empty() {
            &clean_obs
        } else {
            &matching
        };
        let best_obs = score_pool
            .iter()
            .max_by(|a, b| {
                let av = a.variant_counts.get(&dom_id).copied().unwrap_or(0);
                let bv = b.variant_counts.get(&dom_id).copied().unwrap_or(0);
                av.cmp(&bv).then_with(|| a.conf_sum.total_cmp(&b.conf_sum))
            })
            .expect("non-empty score_pool");
        let mut vc = best_obs.variant_counts.clone();
        let sig_count = vc
            .iter()
            .filter(|(k, v)| **v >= 2 || k.as_str() == dom_id)
            .count();
        let is_pure_obs = sig_count <= 1;
        let cap = resolve_crate_capacity(
            &dom_id,
            stabilized_pkts,
            false,
            error_correction && is_pure_obs,
        );
        if dom_id == "blue_200" && cap.verified == 60 {
            vc.retain(|k, v| k != "blue_500" && *v >= 4);
            vc.insert("blue_200".to_string(), 60);
        } else if cap.is_compensated && dom_id != "blue_200" {
            vc.clear();
            vc.insert(dom_id.clone(), cap.verified);
        }
        (cap.verified, cap.expected, cap.is_compensated, cap.note, vc)
    };

    let comp_type = if is_comp {
        if dom_id != "blue_200" && verif_pkts != stabilized_pkts {
            "TOLERANCE_PASS"
        } else {
            "OCCLUSION_RESOLVED"
        }
    } else if verif_pkts == exp_pkts {
        "EXACT_OPTICAL"
    } else if verif_pkts < exp_pkts {
        "DEFECT"
    } else {
        "OVERFILLED"
    };

    let support_count = hist_counts.get(&stabilized_pkts).copied().unwrap_or(1);
    let reg_conf = (all_obs.len() as f64 / 6.0)
        .max(support_count as f64 / min_sustain.max(1) as f64)
        .min(1.0);

    ConsensusResult {
        temporal_smoothed_packets: if dom_id == "blue_200" {
            verif_pkts
        } else {
            stabilized_pkts
        },
        raw_optical_packets: if dom_id != "blue_200" {
            stabilized_pkts
        } else {
            track.raw_optical_packets
        },
        dominant_id: dom_id,
        stabilized_pkts,
        verified_packets: verif_pkts,
        expected_packets: exp_pkts,
        is_compensated: is_comp,
        compensation_type: comp_type.to_string(),
        regulation_note: overlap_note,
        regulation_confidence: reg_conf,
        variant_counts: v_counts_locked,
    }
}

fn assert_consensus_eq(got: &ConsensusResult, exp: &ConsensusResult, ctx: &str) {
    assert_eq!(got.dominant_id, exp.dominant_id, "{ctx}: dominant_id");
    assert_eq!(
        got.stabilized_pkts, exp.stabilized_pkts,
        "{ctx}: stabilized_pkts"
    );
    assert_eq!(
        got.temporal_smoothed_packets, exp.temporal_smoothed_packets,
        "{ctx}: temporal_smoothed_packets"
    );
    assert_eq!(
        got.verified_packets, exp.verified_packets,
        "{ctx}: verified_packets"
    );
    assert_eq!(
        got.expected_packets, exp.expected_packets,
        "{ctx}: expected_packets"
    );
    assert_eq!(
        got.is_compensated, exp.is_compensated,
        "{ctx}: is_compensated"
    );
    assert_eq!(
        got.compensation_type, exp.compensation_type,
        "{ctx}: compensation_type"
    );
    assert_eq!(
        got.regulation_note, exp.regulation_note,
        "{ctx}: regulation_note"
    );
    assert!(
        (got.regulation_confidence - exp.regulation_confidence).abs() < 1e-12,
        "{ctx}: regulation_confidence got={} exp={}",
        got.regulation_confidence,
        exp.regulation_confidence
    );
    assert_eq!(
        got.variant_counts, exp.variant_counts,
        "{ctx}: variant_counts"
    );
    assert_eq!(
        got.raw_optical_packets, exp.raw_optical_packets,
        "{ctx}: raw_optical_packets"
    );
}

/// Deterministic xorshift64 PRNG so parity tests are 100% reproducible.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range_usize(&mut self, lo: usize, hi: usize) -> usize {
        lo + (self.next_u64() as usize % (hi - lo))
    }

    fn f64_unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }
}

fn make_segmented_crate(
    bbox: [i32; 4],
    variant_counts: BTreeMap<String, i64>,
    weighted_variants: BTreeMap<String, f64>,
    dominant_id: &str,
) -> SegmentedCrate {
    let total: i64 = variant_counts.values().sum();
    SegmentedCrate {
        bbox,
        raw_bbox: bbox,
        center: (
            (bbox[0] + bbox[2]) as f64 * 0.5,
            (bbox[1] + bbox[3]) as f64 * 0.5,
        ),
        is_explicit_box: true,
        dominant_id: dominant_id.to_string(),
        variant_counts,
        weighted_variants,
        total_optical_packets: total,
        track_id: 0,
        raw_optical_packets: total,
        temporal_smoothed_packets: total,
        verified_packets: total,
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
fn randomized_parity_1_to_600_frames_matches_reference_exact() {
    let mut rng = Rng(0x5eed_cafe_1234_5678);
    let scenarios = [
        "defective_mixed",
        "overfilled_mixed",
        "blue_200_promotion",
        "unknown_variant_mix",
        "axis_switching",
    ];

    for (s_idx, scenario) in scenarios.iter().enumerate() {
        let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
        reg.motion_axis = if s_idx % 2 == 0 {
            "horizontal".to_string()
        } else {
            "vertical".to_string()
        };

        for frame in 1..=600usize {
            let axis_hint = if *scenario == "axis_switching" {
                match (frame / 120) % 3 {
                    0 => "horizontal",
                    1 => "vertical",
                    _ => "auto",
                }
            } else if s_idx % 2 == 0 {
                "horizontal"
            } else {
                "vertical"
            };
            if *scenario == "axis_switching" && axis_hint == "auto" {
                reg.motion_axis = "auto".to_string();
            }

            // Keep bbox inside ROI (1280x720) with slight jitter so it hits both core and non-core
            let x1 = 220 + (rng.range_usize(0, 500) as i32).min(480);
            let y1 = 160 + (rng.range_usize(0, 200) as i32);
            let bbox = [x1, y1, x1 + 320, y1 + 260];

            let mut vc = BTreeMap::new();
            let mut wv = BTreeMap::new();

            match *scenario {
                "defective_mixed" => {
                    // Occasionally inject low outlier to exercise upper_med filtering
                    let b500 = if frame % 17 == 0 {
                        rng.range_usize(4, 8) as i64
                    } else {
                        rng.range_usize(14, 19) as i64
                    };
                    let g500 = rng.range_usize(2, 5) as i64;
                    vc.insert("blue_500".to_string(), b500);
                    vc.insert("gold_500".to_string(), g500);
                    wv.insert(
                        "blue_500".to_string(),
                        b500 as f64 * (0.75 + 0.2 * rng.f64_unit()),
                    );
                    wv.insert(
                        "gold_500".to_string(),
                        g500 as f64 * (0.75 + 0.2 * rng.f64_unit()),
                    );
                }
                "overfilled_mixed" => {
                    // Alternate between 24 and 26-27 to exercise overfill_req re-evaluation
                    let r500 = if frame % 3 == 0 {
                        22
                    } else if frame % 5 == 0 {
                        24
                    } else {
                        23
                    };
                    let g500 = rng.range_usize(2, 5) as i64;
                    vc.insert("red_500".to_string(), r500);
                    vc.insert("gold_500".to_string(), g500);
                    wv.insert(
                        "red_500".to_string(),
                        r500 as f64 * (0.80 + 0.15 * rng.f64_unit()),
                    );
                    wv.insert(
                        "gold_500".to_string(),
                        g500 as f64 * (0.80 + 0.15 * rng.f64_unit()),
                    );
                }
                "blue_200_promotion" => {
                    // Mixed blue_500 and blue_200 near the 0.40 share threshold
                    let b200 = rng.range_usize(2, 12) as i64;
                    let b500 = rng.range_usize(8, 14) as i64;
                    let r1000 = rng.range_usize(0, 3) as i64;
                    vc.insert("blue_200".to_string(), b200);
                    vc.insert("blue_500".to_string(), b500);
                    if r1000 > 0 {
                        vc.insert("red_1000".to_string(), r1000);
                    }
                    wv.insert(
                        "blue_200".to_string(),
                        b200 as f64 * (0.82 + 0.15 * rng.f64_unit()),
                    );
                    wv.insert(
                        "blue_500".to_string(),
                        b500 as f64 * (0.78 + 0.15 * rng.f64_unit()),
                    );
                    if r1000 > 0 {
                        wv.insert(
                            "red_1000".to_string(),
                            r1000 as f64 * (0.70 + 0.2 * rng.f64_unit()),
                        );
                    }
                }
                "unknown_variant_mix" => {
                    let custom = rng.range_usize(10, 16) as i64;
                    let b500 = rng.range_usize(3, 6) as i64;
                    vc.insert("custom_milk_250".to_string(), custom);
                    vc.insert("blue_500".to_string(), b500);
                    wv.insert(
                        "custom_milk_250".to_string(),
                        custom as f64 * (0.80 + 0.18 * rng.f64_unit()),
                    );
                    wv.insert(
                        "blue_500".to_string(),
                        b500 as f64 * (0.75 + 0.20 * rng.f64_unit()),
                    );
                }
                _ => {
                    // axis_switching
                    let b500 = rng.range_usize(12, 18) as i64;
                    let r500 = rng.range_usize(2, 6) as i64;
                    let g500 = rng.range_usize(1, 4) as i64;
                    vc.insert("blue_500".to_string(), b500);
                    vc.insert("red_500".to_string(), r500);
                    vc.insert("gold_500".to_string(), g500);
                    wv.insert(
                        "blue_500".to_string(),
                        b500 as f64 * (0.75 + 0.22 * rng.f64_unit()),
                    );
                    wv.insert(
                        "red_500".to_string(),
                        r500 as f64 * (0.75 + 0.22 * rng.f64_unit()),
                    );
                    wv.insert(
                        "gold_500".to_string(),
                        g500 as f64 * (0.75 + 0.22 * rng.f64_unit()),
                    );
                }
            }

            let mut crates = vec![make_segmented_crate(bbox, vc, wv, "blue_500")];
            let err_corr = frame % 2 == 0;
            reg.update_and_regulate(&mut crates, 1280, 720, axis_hint, 0.20, err_corr);

            // Compare incremental compute_pass_consensus against reference full-scan on every frame.
            for tr in reg.tracks.values() {
                let got = reg.compute_pass_consensus(tr, "blue_500", err_corr);
                let exp =
                    reference_compute_pass_consensus(&reg.motion_axis, tr, "blue_500", err_corr);
                assert_consensus_eq(&got, &exp, &format!("{scenario} frame={frame}"));
            }
        }
    }
}

#[test]
fn get_locked_and_dom_hints_uses_last_5_roi_observations_without_roi_variant_history() {
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    reg.motion_axis = "horizontal".to_string();

    // Feed 5 frames inside ROI (before lock_ready at frame 6) so locked_result is still None:
    // Frames 1..=2 strongly blue_500, frames 3..=5 strongly gold_500.
    //Wait: last 5 frames include all 5; let's feed 3 frames of blue_500, then 5 frames where
    // gold_500 dominates, while staying below lock_ready by keeping entered_center_gate = false
    // (or checking on frame 5 before frame 6 lock).
    // Even cleaner: place crate near x=320..440 (cx=380 -> cx/1280 = 0.296, inside center band)
    // and feed 5 frames: frames 1..=2 have blue_500=10.0, frames 3..=5 have gold_500=12.0.
    // On frame 5, locked_result is None, sum over last 5 = blue_500: 20.0, gold_500: 36.0 -> gold_500.
    // Also test a track with 8 roi_observations (not yet entered_center_gate):
    // frames 1..=3 have red_1000=100.0 (outside last 5!), frames 4..=8 have red_500=5.0 -> red_500.
    let bbox = [260, 180, 580, 520]; // cx = 420 (in ROI, x_norm = 0.328)
    for step in 0..5 {
        let mut vc = BTreeMap::new();
        let mut wv = BTreeMap::new();
        if step < 2 {
            vc.insert("blue_500".to_string(), 10);
            wv.insert("blue_500".to_string(), 10.0);
        } else {
            vc.insert("gold_500".to_string(), 12);
            wv.insert("gold_500".to_string(), 12.0);
        }
        let mut crates = vec![make_segmented_crate(bbox, vc, wv, "blue_500")];
        reg.update_and_regulate(&mut crates, 1280, 720, "horizontal", 0.20, false);
    }

    let tr = reg.tracks.values().next().expect("active track");
    assert!(
        tr.roi_variant_history.is_empty(),
        "roi_variant_history must not be populated with duplicate clones"
    );
    assert_eq!(tr.roi_observations.len(), 5);
    assert!(tr.locked_result.is_none());

    let (_locked, hints) = reg.get_locked_and_dom_hints();
    assert_eq!(
        hints.values().next().map(String::as_str),
        Some("gold_500"),
        "dominant hint must come from last 5 roi_observations"
    );

    // Verify strictly only the last 5 roi_observations are summed (older observations ignored).
    let mut reg2 = CrateAccuracyRegulator::new(12, 0.25, 3);
    let mut tr2 = CrateTrackRecord::new(1, [400, 200, 700, 500], (550.0, 350.0));
    for i in 0..8 {
        let mut wv = BTreeMap::new();
        if i < 3 {
            wv.insert("red_1000".to_string(), 500.0);
        } else {
            wv.insert("red_500".to_string(), 4.0);
        }
        tr2.roi_observations.push_back(RoiObservation {
            raw_count: 10,
            variant_counts_weighted: wv,
            variant_counts: BTreeMap::new(),
            cx_norm: 0.5,
            cy_norm: 0.5,
            conf_sum: 4.0,
        });
    }
    reg2.tracks.insert(1, tr2);
    let (_locked2, hints2) = reg2.get_locked_and_dom_hints();
    assert_eq!(
        hints2.get(&(550, 350)).map(String::as_str),
        Some("red_500"),
        "hints must only aggregate the last 5 roi_observations"
    );
}

#[test]
fn compute_pass_consensus_handles_external_roi_observations_mutation_and_axis_change() {
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    reg.motion_axis = "horizontal".to_string();

    let mut tr = CrateTrackRecord::new(1, [400, 200, 720, 500], (560.0, 350.0));
    // Populate roi_observations directly (external mutation like golden_parity.rs)
    let mut obs = VecDeque::new();
    for i in 0..8 {
        let mut vc = BTreeMap::new();
        vc.insert("red_500".to_string(), 20);
        vc.insert("gold_500".to_string(), 2);
        let mut wv = BTreeMap::new();
        wv.insert("red_500".to_string(), 17.5 + i as f64 * 0.1);
        wv.insert("gold_500".to_string(), 1.6);
        obs.push_back(RoiObservation {
            raw_count: 22,
            variant_counts_weighted: wv,
            variant_counts: vc,
            cx_norm: 0.45,
            cy_norm: 0.50,
            conf_sum: 19.1 + i as f64 * 0.1,
        });
    }
    tr.roi_observations = obs.into();

    let got = reg.compute_pass_consensus(&tr, "blue_500", true);
    let exp = reference_compute_pass_consensus(&reg.motion_axis, &tr, "blue_500", true);
    assert_consensus_eq(&got, &exp, "external_direct_populate");

    // Mutate roi_observations again and switch motion_axis externally
    reg.motion_axis = "vertical".to_string();
    tr.roi_observations.back_mut().unwrap().raw_count = 24;
    let got2 = reg.compute_pass_consensus(&tr, "blue_500", false);
    let exp2 = reference_compute_pass_consensus(&reg.motion_axis, &tr, "blue_500", false);
    assert_consensus_eq(&got2, &exp2, "external_mutate_and_axis_switch");
}

#[test]
fn bug26_same_length_observation_edits_invalidate_consensus_cache() {
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    reg.motion_axis = "horizontal".to_string();

    let make_obs = |raw_count: i64, dom: &str, cx_norm: f64, w: f64| {
        let mut vc = BTreeMap::new();
        vc.insert(dom.to_string(), raw_count);
        let mut wv = BTreeMap::new();
        wv.insert(dom.to_string(), w);
        RoiObservation {
            raw_count,
            variant_counts_weighted: wv,
            variant_counts: vc,
            cx_norm,
            cy_norm: 0.50,
            conf_sum: 20.0,
        }
    };

    // Build an initial 6-element core window synchronized via push_observation/compute_pass_consensus.
    let mut tr = CrateTrackRecord::new(1, [400, 200, 720, 500], (560.0, 350.0));
    tr.roi_observations = VecDeque::from(vec![
        make_obs(24, "gold_500", 0.50, 21.6),
        make_obs(24, "gold_500", 0.50, 21.6),
        make_obs(24, "gold_500", 0.50, 21.6),
        make_obs(24, "gold_500", 0.50, 21.6),
        make_obs(24, "gold_500", 0.50, 21.6),
        make_obs(24, "gold_500", 0.50, 21.6),
    ])
    .into();
    let seed = reg.compute_pass_consensus(&tr, "gold_500", true);
    let seed_exp = reference_compute_pass_consensus(&reg.motion_axis, &tr, "gold_500", true);
    assert_consensus_eq(&seed, &seed_exp, "seed");

    // 1. Prime `tr.consensus_acc` on frame via `update_and_regulate`-equivalent state by calling
    // compute after building from_observations (use update_and_regulate directly to populate acc).
    let mut cr = make_segmented_crate(
        [450, 200, 750, 500],
        [("gold_500".to_string(), 20)].into_iter().collect(),
        [("gold_500".to_string(), 17.6)].into_iter().collect(),
        "gold_500",
    );
    for _ in 0..10 {
        reg.update_and_regulate(
            std::slice::from_mut(&mut cr),
            1280,
            720,
            "horizontal",
            0.20,
            true,
        );
    }
    let tid = *reg.tracks.keys().next().expect("active track");

    // Verify synced baseline on track
    {
        let tracked = &reg.tracks[&tid];
        let base_got = reg.compute_pass_consensus(tracked, "gold_500", true);
        let base_exp =
            reference_compute_pass_consensus(&reg.motion_axis, tracked, "gold_500", true);
        assert_consensus_eq(&base_got, &base_exp, "synced_baseline");
    }

    // Case A: Interior (middle element) raw_count edit keeping len, front, and back identical.
    {
        let tracked = reg.tracks.get_mut(&tid).unwrap();
        let len = tracked.roi_observations.len();
        assert!(len >= 6);
        for mid in 1..len - 1 {
            tracked.roi_observations[mid].raw_count = 18;
            tracked.roi_observations[mid].variant_counts.clear();
            tracked.roi_observations[mid]
                .variant_counts
                .insert("gold_500".to_string(), 18);
            tracked.roi_observations[mid]
                .variant_counts_weighted
                .clear();
            tracked.roi_observations[mid]
                .variant_counts_weighted
                .insert("gold_500".to_string(), 15.0);
        }
    }
    {
        let tracked = &reg.tracks[&tid];
        let got = reg.compute_pass_consensus(tracked, "gold_500", true);
        let exp = reference_compute_pass_consensus(&reg.motion_axis, tracked, "gold_500", true);
        assert_consensus_eq(&got, &exp, "same_length_interior_raw_count_edit");
    }

    // Case B: Variant-map edit on front/middle/back keeping raw_count, conf_sum, cx_norm, cy_norm identical!
    {
        let tracked = reg.tracks.get_mut(&tid).unwrap();
        for obs in &mut tracked.roi_observations {
            obs.variant_counts.clear();
            obs.variant_counts
                .insert("blue_500".to_string(), obs.raw_count);
            obs.variant_counts_weighted.clear();
            obs.variant_counts_weighted
                .insert("blue_500".to_string(), 25.0);
        }
    }
    {
        let tracked = &reg.tracks[&tid];
        let got = reg.compute_pass_consensus(tracked, "gold_500", true);
        let exp = reference_compute_pass_consensus(&reg.motion_axis, tracked, "gold_500", true);
        assert_consensus_eq(&got, &exp, "same_length_variant_map_only_edit");
    }

    // Case C: Also ensure subsequent `update_and_regulate` push rebuilds stale accumulator cleanly.
    let mut cr_next = make_segmented_crate(
        [460, 200, 760, 500],
        [("blue_500".to_string(), 18)].into_iter().collect(),
        [("blue_500".to_string(), 19.0)].into_iter().collect(),
        "blue_500",
    );
    reg.update_and_regulate(
        std::slice::from_mut(&mut cr_next),
        1280,
        720,
        "horizontal",
        0.20,
        true,
    );
    let tracked = &reg.tracks[&tid];
    let got_after_push = reg.compute_pass_consensus(tracked, "gold_500", true);
    let exp_after_push =
        reference_compute_pass_consensus(&reg.motion_axis, tracked, "gold_500", true);
    assert_consensus_eq(
        &got_after_push,
        &exp_after_push,
        "push_after_same_length_edit",
    );
}

fn run_multi_crate_benchmark(n_crates: usize, n_frames: usize) -> std::time::Duration {
    let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
    reg.motion_axis = "horizontal".to_string();

    let start = Instant::now();
    for frame in 0..n_frames {
        let mut crates = Vec::with_capacity(n_crates);
        for c in 0..n_crates {
            // Place crates in non-overlapping ROI slots
            let x1 = 300 + (c as i32) * 140;
            let y1 = 150 + ((c % 2) as i32) * 200;
            let bbox = [x1, y1, x1 + 120, y1 + 180];

            // Mixed 4-variant defective crate so it never pass-locks
            let mut vc = BTreeMap::new();
            let b500 = 10 + (frame as i64 % 3);
            let g500 = 4 + ((frame + c) as i64 % 2);
            let r500 = 3;
            let r1000 = 2;
            vc.insert("blue_500".to_string(), b500);
            vc.insert("gold_500".to_string(), g500);
            vc.insert("red_500".to_string(), r500);
            vc.insert("red_1000".to_string(), r1000);

            let mut wv = BTreeMap::new();
            wv.insert("blue_500".to_string(), b500 as f64 * 0.88);
            wv.insert("gold_500".to_string(), g500 as f64 * 0.85);
            wv.insert("red_500".to_string(), r500 as f64 * 0.82);
            wv.insert("red_1000".to_string(), r1000 as f64 * 0.79);

            crates.push(make_segmented_crate(bbox, vc, wv, "blue_500"));
        }
        reg.update_and_regulate(&mut crates, 1280, 720, "horizontal", 0.20, false);
    }
    start.elapsed()
}

#[test]
#[ignore = "release performance benchmark"]
fn benchmark_300_roi_frames_1_to_4_crates_4_variants() {
    for n_crates in 1..=4 {
        let d50 = run_multi_crate_benchmark(n_crates, 50);
        let d150 = run_multi_crate_benchmark(n_crates, 150);
        let d300 = run_multi_crate_benchmark(n_crates, 300);
        let ratio_300_to_50 = d300.as_secs_f64() / d50.as_secs_f64().max(1e-9);
        println!(
            "crates={n_crates}: F=50 -> {:.3}ms, F=150 -> {:.3}ms, F=300 -> {:.3}ms (300/50 ratio={:.2}x)",
            d50.as_secs_f64() * 1000.0,
            d150.as_secs_f64() * 1000.0,
            d300.as_secs_f64() * 1000.0,
            ratio_300_to_50
        );
    }
}
