use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use aavin_core::{BgrImage, expected_crate_pkts, resolve_crate_capacity};

use crate::hungarian::linear_sum_assignment;
use crate::kalman::KalmanBoxTracker;
use crate::segment::SegmentedCrate;

#[derive(Debug, Clone)]
pub struct RoiObservation {
    pub raw_count: i64,
    pub variant_counts_weighted: BTreeMap<String, f64>,
    pub variant_counts: BTreeMap<String, i64>,
    pub cx_norm: f64,
    pub cy_norm: f64,
    pub conf_sum: f64,
}

#[derive(Debug, Clone)]
pub struct ConsensusResult {
    pub dominant_id: String,
    pub stabilized_pkts: i64,
    pub temporal_smoothed_packets: i64,
    pub verified_packets: i64,
    pub expected_packets: i64,
    pub is_compensated: bool,
    pub compensation_type: String,
    pub regulation_note: String,
    pub regulation_confidence: f64,
    pub variant_counts: BTreeMap<String, i64>,
    pub raw_optical_packets: i64,
}

#[derive(Debug, Clone)]
pub struct LockedResult {
    pub dominant_id: String,
    pub raw_optical_packets: i64,
    pub temporal_smoothed_packets: i64,
    pub verified_packets: i64,
    pub expected_packets: i64,
    pub is_compensated: bool,
    pub compensation_type: String,
    pub regulation_note: String,
    pub regulation_confidence: f64,
    pub variant_counts: BTreeMap<String, i64>,
}

#[derive(Debug, Clone)]
pub struct ExitRecord {
    pub track_id: i64,
    pub center: [f64; 2],
    pub crate_height: f64,
    pub frames_in_roi: i64,
    pub dominant_id: String,
    pub raw_optical_packets: i64,
    pub temporal_smoothed_packets: i64,
    pub verified_packets: i64,
    pub expected_packets: i64,
    pub is_compensated: bool,
    pub compensation_type: String,
    pub regulation_note: String,
    pub regulation_confidence: f64,
    pub variant_counts: BTreeMap<String, i64>,
    pub snapshot_frame: Option<Arc<BgrImage>>,
}

#[derive(Debug, Clone)]
pub struct CrateTrackRecord {
    pub track_id: i64,
    pub bbox: [i32; 4],
    pub center: (f64, f64),
    pub kf: Option<KalmanBoxTracker>,
    pub velocity: (f64, f64),
    pub raw_history: VecDeque<i64>,
    pub variant_history: VecDeque<BTreeMap<String, f64>>,
    pub roi_history: VecDeque<i64>,
    pub roi_variant_history: VecDeque<BTreeMap<String, f64>>,
    pub roi_observations: VecDeque<RoiObservation>,
    pub entry_center: Option<(f64, f64)>,
    pub frames_seen: i64,
    pub frames_in_roi: i64,
    pub consecutive_roi_frames: i64,
    pub frames_since_seen: i64,
    pub in_roi: bool,
    pub entered_center_gate: bool,
    pub is_edge_clipped: bool,
    pub is_logged: bool,
    pub is_passed_locked: bool,
    pub pass_confirm_frames: i64,
    pub ref_samples_pushed: u8,
    pub raw_optical_packets: i64,
    pub temporal_smoothed_packets: i64,
    pub verified_packets: i64,
    pub expected_packets: i64,
    pub is_compensated: bool,
    pub compensation_type: String,
    pub regulation_note: String,
    pub regulation_confidence: f64,
    pub locked_result: Option<LockedResult>,
    pub best_snapshot_frame: Option<Arc<BgrImage>>,
    pub best_snapshot_score: (i64, i64, i64, i64, f64),
}

impl CrateTrackRecord {
    pub fn new(track_id: i64, bbox: [i32; 4], center: (f64, f64)) -> Self {
        Self {
            track_id,
            bbox,
            center,
            kf: Some(KalmanBoxTracker::new(bbox)),
            velocity: (0.0, 0.0),
            raw_history: VecDeque::with_capacity(15),
            variant_history: VecDeque::with_capacity(15),
            roi_history: VecDeque::with_capacity(300),
            roi_variant_history: VecDeque::with_capacity(300),
            roi_observations: VecDeque::with_capacity(300),
            entry_center: Some(center),
            frames_seen: 1,
            frames_in_roi: 0,
            consecutive_roi_frames: 0,
            frames_since_seen: 0,
            in_roi: false,
            entered_center_gate: false,
            is_edge_clipped: false,
            is_logged: false,
            is_passed_locked: false,
            pass_confirm_frames: 0,
            ref_samples_pushed: 0,
            raw_optical_packets: 0,
            temporal_smoothed_packets: 0,
            verified_packets: 0,
            expected_packets: 24,
            is_compensated: false,
            compensation_type: "DIRECT".to_string(),
            regulation_note: "Standard Inspection".to_string(),
            regulation_confidence: 1.0,
            locked_result: None,
            best_snapshot_frame: None,
            best_snapshot_score: (-1, -1, -1, -1, -1e9),
        }
    }
}

fn push_bounded<T>(dq: &mut VecDeque<T>, val: T, max_len: usize) {
    if dq.len() >= max_len {
        dq.pop_front();
    }
    dq.push_back(val);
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

#[derive(Debug, Clone)]
pub struct LoggedOccupancy {
    pub track_id: i64,
    pub bbox: [i32; 4],
    pub center: (f64, f64),
    pub entry_center: (f64, f64),
    pub velocity: (f64, f64),
    pub dominant_id: String,
    pub packet_count: i64,
    pub last_seen_step: u64,
    pub last_seen_at: Instant,
    pub entered_center_gate: bool,
    pub is_passed_locked: bool,
    pub locked_result: Option<LockedResult>,
    pub was_stall: bool,
}

/// Exact port of `web_dashboard/app.py:CrateAccuracyRegulator`.
pub struct CrateAccuracyRegulator {
    pub next_id: i64,
    pub tracks: BTreeMap<i64, CrateTrackRecord>,
    pub pending_exits: BTreeMap<i64, ExitRecord>,
    pub logged_occupancy: VecDeque<LoggedOccupancy>,
    pub frame_step: u64,
    pub max_disappeared: i64,
    pub exit_disappear_frames: i64,
    pub iou_thresh: f64,
    pub motion_axis: String,
    axis_votes: VecDeque<(f64, f64)>,
    ref_w_samples: VecDeque<f64>,
    ref_h_samples: VecDeque<f64>,
    pub ref_crate_w: Option<f64>,
    pub ref_crate_h: Option<f64>,
    roi_span_reject_streak: usize,
}

impl Default for CrateAccuracyRegulator {
    fn default() -> Self {
        Self::new(12, 0.25, 3)
    }
}

impl CrateAccuracyRegulator {
    pub fn new(max_disappeared: i64, iou_thresh: f64, exit_disappear_frames: i64) -> Self {
        Self {
            next_id: 1,
            tracks: BTreeMap::new(),
            pending_exits: BTreeMap::new(),
            logged_occupancy: VecDeque::with_capacity(32),
            frame_step: 0,
            max_disappeared,
            exit_disappear_frames: exit_disappear_frames.max(1),
            iou_thresh,
            motion_axis: "auto".to_string(),
            axis_votes: VecDeque::with_capacity(40),
            ref_w_samples: VecDeque::with_capacity(30),
            ref_h_samples: VecDeque::with_capacity(30),
            ref_crate_w: None,
            ref_crate_h: None,
            roi_span_reject_streak: 0,
        }
    }

    pub fn reset(&mut self) {
        self.next_id = 1;
        self.tracks.clear();
        self.pending_exits.clear();
        self.logged_occupancy.clear();
        self.frame_step = 0;
        self.motion_axis = "auto".to_string();
        self.axis_votes.clear();
        self.ref_w_samples.clear();
        self.ref_h_samples.clear();
        self.ref_crate_w = None;
        self.ref_crate_h = None;
        self.roi_span_reject_streak = 0;
    }

    /// Preserve bounded logged occupancy across live camera stalls/reconnects while
    /// discarding transient unlogged tracks and keeping monotonic track IDs.
    pub fn on_camera_reconnect_or_stall(&mut self, img_w: usize, img_h: usize, belt_direction: &str) {
        let now = Instant::now();
        let mut to_archive = Vec::new();
        for tr in self.tracks.values() {
            if tr.is_logged && !self.has_track_exited_frame(tr, img_w, img_h, belt_direction) {
                to_archive.push(Self::build_logged_occupancy(tr, self.frame_step, now, true));
            }
        }
        for occ in to_archive {
            push_bounded(&mut self.logged_occupancy, occ, 32);
        }
        self.tracks.clear();
        self.pending_exits.clear();
        self.roi_span_reject_streak = 0;
    }

    fn build_logged_occupancy(
        tr: &CrateTrackRecord,
        last_seen_step: u64,
        last_seen_at: Instant,
        was_stall: bool,
    ) -> LoggedOccupancy {
        let dom = tr
            .locked_result
            .as_ref()
            .map(|l| l.dominant_id.clone())
            .unwrap_or_else(|| "none".to_string());
        let pkts = tr
            .locked_result
            .as_ref()
            .map(|l| l.verified_packets)
            .unwrap_or(tr.raw_optical_packets);
        LoggedOccupancy {
            track_id: tr.track_id,
            bbox: tr.bbox,
            center: tr.center,
            entry_center: tr.entry_center.unwrap_or(tr.center),
            velocity: tr.velocity,
            dominant_id: dom,
            packet_count: pkts,
            last_seen_step,
            last_seen_at,
            entered_center_gate: tr.entered_center_gate,
            is_passed_locked: tr.is_passed_locked,
            locked_result: tr.locked_result.clone(),
            was_stall,
        }
    }

    pub fn get_reference_crate_size(&self) -> (Option<f64>, Option<f64>) {
        (self.ref_crate_w, self.ref_crate_h)
    }

    pub fn get_predicted_crate_centers(&self) -> Vec<(i64, (f64, f64))> {
        self.tracks
            .iter()
            .map(|(&tid, tr)| {
                let c = if let Some(kf) = &tr.kf {
                    let b = kf.get_bbox();
                    ((b[0] + b[2]) as f64 / 2.0, (b[1] + b[3]) as f64 / 2.0)
                } else {
                    tr.center
                };
                (tid, c)
            })
            .collect()
    }

    pub fn mark_logged(&mut self, track_id: Option<i64>) {
        if let Some(tid) = track_id {
            self.pending_exits.remove(&tid);
            if let Some(tr) = self.tracks.get_mut(&tid) {
                tr.is_logged = true;
                tr.best_snapshot_frame = None;
            }
        }
    }

    pub fn get_locked_and_dom_hints(&self) -> (Vec<[i32; 4]>, BTreeMap<(i32, i32), String>) {
        let mut locked = Vec::new();
        let mut hints = BTreeMap::new();
        for tr in self.tracks.values() {
            if tr.frames_since_seen > 2 {
                continue;
            }
            let b = tr.kf.as_ref().map(|k| k.get_bbox()).unwrap_or(tr.bbox);
            let cx = ((b[0] + b[2]) as f64 * 0.5) as i32;
            let cy = ((b[1] + b[3]) as f64 * 0.5) as i32;
            if tr.is_passed_locked || tr.is_logged || tr.locked_result.is_some() {
                locked.push(b);
            }
            if let Some(lr) = &tr.locked_result
                && lr.dominant_id != "none"
                && lr.dominant_id != "empty_crate"
            {
                hints.insert((cx, cy), lr.dominant_id.clone());
            } else if !tr.roi_variant_history.is_empty() {
                let mut agg: BTreeMap<String, f64> = BTreeMap::new();
                let start = tr.roi_variant_history.len().saturating_sub(5);
                for vh in tr.roi_variant_history.iter().skip(start) {
                    for (k, &v) in vh {
                        *agg.entry(k.clone()).or_insert(0.0) += v;
                    }
                }
                if let Some((best, _)) = agg.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
                    hints.insert((cx, cy), best);
                }
            }
        }
        (locked, hints)
    }

    pub fn unlock_tolerance_tracks(&mut self) {
        for tr in self.tracks.values_mut() {
            if tr.is_logged {
                continue;
            }
            if tr.is_passed_locked && tr.compensation_type == "TOLERANCE_PASS" {
                tr.is_passed_locked = false;
                tr.pass_confirm_frames = 0;
                tr.locked_result = None;
            }
        }
    }

    pub fn compute_pass_consensus(
        &self,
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
        let core_obs: Vec<&RoiObservation> = match self.motion_axis.as_str() {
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

        let target_obs = if core_obs.len() >= 4 { &core_obs } else { &all_obs };
        let n_obs = target_obs.len();
        let min_sustain = if n_obs >= 5 { 3 } else if n_obs >= 2 { 2 } else { 1 };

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
                let upper_med = median_f64(&mut upper);
                if (min_raw as f64) < 0.55 * upper_med {
                    let filtered: Vec<&RoiObservation> = target_obs
                        .iter()
                        .copied()
                        .filter(|o| (o.raw_count as f64) >= 0.55 * upper_med)
                        .collect();
                    if !filtered.is_empty() { filtered } else { target_obs.clone() }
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
            let pool = if matching.is_empty() { &clean_obs } else { &matching };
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

        let (verif_pkts, exp_pkts, is_comp, overlap_note, v_counts_locked) = if dom_id == "empty_crate" {
            (0, 24, false, "Empty Container".to_string(), BTreeMap::new())
        } else {
            let matching: Vec<&RoiObservation> = clean_obs
                .iter()
                .copied()
                .filter(|o| o.raw_count == stabilized_pkts)
                .collect();
            let score_pool = if matching.is_empty() { &clean_obs } else { &matching };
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
            let cap = resolve_crate_capacity(&dom_id, stabilized_pkts, false, error_correction && is_pure_obs);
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
            temporal_smoothed_packets: if dom_id == "blue_200" { verif_pkts } else { stabilized_pkts },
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

    pub fn is_track_qualified_for_exit(&self, track: &CrateTrackRecord, min_clean_frames: i64) -> bool {
        !track.is_logged
            && (track.entered_center_gate || track.is_passed_locked)
            && (track.frames_in_roi >= min_clean_frames || track.is_passed_locked)
            && track.locked_result.is_some()
    }

    pub fn has_track_exited_frame(
        &self,
        track: &CrateTrackRecord,
        img_w: usize,
        img_h: usize,
        belt_direction: &str,
    ) -> bool {
        let fw = img_w as f64;
        let fh = img_h as f64;
        let mx = (fw * 0.045) as i32;
        let mx = mx.max(24);
        let my = ((fh * 0.045) as i32).max(20);
        let [bx1, by1, bx2, by2] = track.bbox;
        let (cx, cy) = track.center;
        let (_vx, _vy) = track.velocity;
        let (entry_cx, entry_cy) = track.entry_center.unwrap_or(track.center);
        let net_dx = cx - entry_cx;
        let net_dy = cy - entry_cy;

        if self.motion_axis == "horizontal" {
            let dir = if belt_direction == "ltr" || belt_direction == "rtl" {
                belt_direction
            } else if net_dx >= 0.08 * fw && entry_cx <= 0.62 * fw {
                "ltr"
            } else if net_dx <= -0.08 * fw && entry_cx >= 0.38 * fw {
                "rtl"
            } else {
                return false;
            };
            if dir == "ltr" {
                if entry_cx > 0.68 * fw {
                    return false;
                }
                let at_exit = bx2 >= img_w as i32 - mx || cx >= 0.74 * fw;
                let cleared = track.frames_since_seen >= self.exit_disappear_frames && at_exit;
                let far = bx1 as f64 >= 0.88 * fw || cx >= 0.92 * fw;
                return (cleared || far) && net_dx >= 0.0;
            }
            if entry_cx < 0.32 * fw {
                return false;
            }
            let at_exit = bx1 <= mx || cx <= 0.26 * fw;
            let cleared = track.frames_since_seen >= self.exit_disappear_frames && at_exit;
            let far = bx2 as f64 <= 0.12 * fw || cx <= 0.08 * fw;
            return (cleared || far) && net_dx <= 0.0;
        }

        if self.motion_axis == "vertical" {
            let dir = if belt_direction == "ttb" || belt_direction == "btt" {
                belt_direction
            } else if net_dy >= 0.08 * fh && entry_cy <= 0.62 * fh {
                "ttb"
            } else if net_dy <= -0.08 * fh && entry_cy >= 0.38 * fh {
                "btt"
            } else {
                return false;
            };
            if dir == "ttb" {
                if entry_cy > 0.68 * fh {
                    return false;
                }
                let at_exit = by2 >= img_h as i32 - my || cy >= 0.74 * fh;
                let cleared = track.frames_since_seen >= self.exit_disappear_frames && at_exit;
                let far = by1 as f64 >= 0.88 * fh || cy >= 0.92 * fh;
                return (cleared || far) && net_dy >= 0.0;
            }
            if entry_cy < 0.32 * fh {
                return false;
            }
            let at_exit = by1 <= my || cy <= 0.26 * fh;
            let cleared = track.frames_since_seen >= self.exit_disappear_frames && at_exit;
            let far = by2 as f64 <= 0.12 * fh || cy <= 0.08 * fh;
            return (cleared || far) && net_dy <= 0.0;
        }

        let bw = (bx2 - bx1).max(1) as f64;
        let bh = (by2 - by1).max(1) as f64;
        bw >= 0.72 * fw && bh >= 0.72 * fh && track.frames_in_roi >= 12
    }

    fn build_exit_record(track: &CrateTrackRecord) -> ExitRecord {
        let lr = track.locked_result.as_ref();
        ExitRecord {
            track_id: track.track_id,
            center: [track.center.0, track.center.1],
            crate_height: (track.bbox[3] - track.bbox[1]).max(1) as f64,
            frames_in_roi: track.frames_in_roi,
            dominant_id: lr.map(|l| l.dominant_id.clone()).unwrap_or_else(|| "blue_500".to_string()),
            raw_optical_packets: lr.map(|l| l.raw_optical_packets).unwrap_or(track.raw_optical_packets),
            temporal_smoothed_packets: lr
                .map(|l| l.temporal_smoothed_packets)
                .unwrap_or(track.temporal_smoothed_packets),
            verified_packets: lr.map(|l| l.verified_packets).unwrap_or(track.verified_packets),
            expected_packets: lr.map(|l| l.expected_packets).unwrap_or(track.expected_packets),
            is_compensated: lr.map(|l| l.is_compensated).unwrap_or(track.is_compensated),
            compensation_type: lr
                .map(|l| l.compensation_type.clone())
                .unwrap_or_else(|| track.compensation_type.clone()),
            regulation_note: lr
                .map(|l| l.regulation_note.clone())
                .unwrap_or_else(|| track.regulation_note.clone()),
            regulation_confidence: lr
                .map(|l| l.regulation_confidence)
                .unwrap_or(track.regulation_confidence),
            variant_counts: lr.map(|l| l.variant_counts.clone()).unwrap_or_default(),
            snapshot_frame: track.best_snapshot_frame.clone(),
        }
    }

    fn insert_pending_exit(&mut self, tid: i64, rec: ExitRecord) {
        self.pending_exits.entry(tid).or_insert(rec);
    }

    pub fn collect_exited_crates(
        &mut self,
        img_w: usize,
        img_h: usize,
        belt_direction: &str,
        min_clean_frames: i64,
    ) -> Vec<ExitRecord> {
        let tids: Vec<i64> = self.tracks.keys().copied().collect();
        for tid in tids {
            let track = &self.tracks[&tid];
            if !self.is_track_qualified_for_exit(track, min_clean_frames) {
                continue;
            }
            if self.has_track_exited_frame(track, img_w, img_h, belt_direction)
                && !self.pending_exits.contains_key(&tid)
            {
                let rec = Self::build_exit_record(track);
                self.insert_pending_exit(tid, rec);
            }
        }
        self.pending_exits.values().cloned().collect()
    }

    pub fn is_crate_in_roi(
        &self,
        bbox: [i32; 4],
        img_w: usize,
        img_h: usize,
        is_explicit_box: bool,
        roi_margin: f64,
    ) -> (bool, bool) {
        let [bx1, by1, bx2, by2] = bbox;
        let cx = (bx1 + bx2) as f64 / 2.0;
        let cy = (by1 + by2) as f64 / 2.0;
        let bw = (bx2 - bx1).max(1) as f64;
        let bh = (by2 - by1).max(1) as f64;
        let fw = img_w as f64;
        let fh = img_h as f64;

        let roi_margin = roi_margin.clamp(0.08, 0.35);
        let mx = ((fw * 0.045) as i32).max(24);
        let my = ((fh * 0.045) as i32).max(20);
        let clipped_x = bx1 <= mx || bx2 >= img_w as i32 - mx;
        let clipped_y = by1 <= my || by2 >= img_h as i32 - my;

        if self.motion_axis == "horizontal" {
            let in_band = cx >= roi_margin * fw && cx <= (1.0 - roi_margin) * fw;
            let mut min_span_ok = is_explicit_box || bw >= 0.25 * fw;
            if let Some(rw) = self.ref_crate_w
                && bw < 0.78 * rw
            {
                min_span_ok = false;
            }
            return (in_band && !clipped_x && min_span_ok, clipped_x);
        }

        if self.motion_axis == "vertical" {
            let in_band = cy >= roi_margin * fh && cy <= (1.0 - roi_margin) * fh;
            let mut is_clipped = clipped_y;
            let mut min_span_ok = is_explicit_box || bh >= 0.25 * fh;
            if let Some(rh) = self.ref_crate_h
                && bh < 0.78 * rh
            {
                min_span_ok = false;
            }
            if let Some(rw) = self.ref_crate_w
                && bw < 0.78 * rw
            {
                min_span_ok = false;
                if clipped_x {
                    is_clipped = true;
                }
            }
            return (in_band && !is_clipped && min_span_ok, is_clipped);
        }

        let is_full_frame = is_explicit_box && bw >= 0.72 * fw && bh >= 0.72 * fh;
        let in_band = cx >= 0.15 * fw && cx <= 0.85 * fw && cy >= 0.15 * fh && cy <= 0.85 * fh;
        if is_full_frame {
            return (in_band, false);
        }
        let is_clipped = clipped_x || clipped_y;
        (in_band && !is_clipped, is_clipped)
    }

    fn is_center_crate_rejected_only_by_ref(
        &self,
        bbox: [i32; 4],
        img_w: usize,
        img_h: usize,
        is_explicit_box: bool,
        roi_margin: f64,
        raw_pkt_count: i64,
    ) -> bool {
        if !is_explicit_box
            || raw_pkt_count < 8
            || (self.ref_crate_w.is_none() && self.ref_crate_h.is_none())
        {
            return false;
        }
        let [bx1, by1, bx2, by2] = bbox;
        let cx = (bx1 + bx2) as f64 / 2.0;
        let cy = (by1 + by2) as f64 / 2.0;
        let bw = (bx2 - bx1).max(1) as f64;
        let bh = (by2 - by1).max(1) as f64;
        let fw = img_w.max(1) as f64;
        let fh = img_h.max(1) as f64;
        let aspect = bw / bh;
        if !(0.50..=1.75).contains(&aspect)
            || bw < 0.22 * fw
            || bw > 0.58 * fw
            || bh > 0.68 * fh
        {
            return false;
        }

        let roi_margin = roi_margin.clamp(0.08, 0.35);
        let mx = ((fw * 0.045) as i32).max(24);
        let my = ((fh * 0.045) as i32).max(20);
        let clipped_x = bx1 <= mx || bx2 >= img_w as i32 - mx;
        let clipped_y = by1 <= my || by2 >= img_h as i32 - my;
        if clipped_x || clipped_y {
            return false;
        }

        match self.motion_axis.as_str() {
            "horizontal" => {
                let in_band = cx >= roi_margin * fw && cx <= (1.0 - roi_margin) * fw;
                in_band && self.ref_crate_w.is_some_and(|rw| bw < 0.78 * rw)
            }
            "vertical" => {
                let in_band = cy >= roi_margin * fh && cy <= (1.0 - roi_margin) * fh;
                in_band
                    && (self.ref_crate_h.is_some_and(|rh| bh < 0.78 * rh)
                        || self.ref_crate_w.is_some_and(|rw| bw < 0.78 * rw))
            }
            _ => false,
        }
    }

    pub fn compute_iou(a: [i32; 4], b: [i32; 4]) -> f64 {
        let xa = a[0].max(b[0]);
        let ya = a[1].max(b[1]);
        let xb = a[2].min(b[2]);
        let yb = a[3].min(b[3]);
        let inter = (xb - xa).max(0) as i64 * (yb - ya).max(0) as i64;
        let area_a = ((a[2] - a[0]) as i64 * (a[3] - a[1]) as i64).max(1);
        let area_b = ((b[2] - b[0]) as i64 * (b[3] - b[1]) as i64).max(1);
        inter as f64 / (area_a + area_b - inter) as f64
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_and_regulate(
        &mut self,
        segmented_crates: &mut [SegmentedCrate],
        img_w: usize,
        img_h: usize,
        axis_hint: &str,
        roi_margin: f64,
        error_correction_enabled: bool,
    ) -> (Vec<f64>, Vec<(f64, f64)>) {
        if axis_hint == "horizontal" || axis_hint == "vertical" {
            self.motion_axis = axis_hint.to_string();
        }
        self.frame_step += 1;
        let now_instant = Instant::now();
        self.logged_occupancy.retain(|occ| {
            let max_frames = if occ.was_stall { 180 } else { 150 };
            self.frame_step.saturating_sub(occ.last_seen_step) <= max_frames
                && now_instant.duration_since(occ.last_seen_at).as_secs_f64() <= 15.0
        });

        // Step 1: Kalman predict all active tracks
        let track_ids: Vec<i64> = self.tracks.keys().copied().collect();
        let mut predicted_boxes = BTreeMap::new();
        for &tid in &track_ids {
            let tr = self.tracks.get_mut(&tid).unwrap();
            let pred = if let Some(kf) = &mut tr.kf {
                kf.predict()
            } else {
                tr.bbox
            };
            predicted_boxes.insert(tid, pred);
        }

        // Step 2: Hungarian matching
        let mut crate_to_tid = BTreeMap::new();
        let mut matched_track_ids = std::collections::BTreeSet::new();

        if !segmented_crates.is_empty() && !track_ids.is_empty() {
            let n_crates = segmented_crates.len();
            let n_tracks = track_ids.len();
            let mut cost_mat = vec![1e6f64; n_crates * n_tracks];

            for (c_idx, cr) in segmented_crates.iter().enumerate() {
                let c_box = cr.bbox;
                let (cx, cy) = cr.center;
                let c_diag = ((c_box[2] - c_box[0]) as f64)
                    .hypot((c_box[3] - c_box[1]) as f64)
                    .max(40.0);

                for (t_col, &tid) in track_ids.iter().enumerate() {
                    let tr = &self.tracks[&tid];
                    let pred_box = predicted_boxes[&tid];
                    let pred_cx = (pred_box[0] + pred_box[2]) as f64 / 2.0;
                    let pred_cy = (pred_box[1] + pred_box[3]) as f64 / 2.0;

                    let iou = Self::compute_iou(c_box, pred_box).max(Self::compute_iou(c_box, tr.bbox));
                    let dist = (cx - pred_cx).hypot(cy - pred_cy);
                    let norm_dist = dist / c_diag;
                    if iou >= self.iou_thresh || norm_dist <= 0.45 {
                        cost_mat[c_idx * n_tracks + t_col] = (1.0 - iou) + 0.5 * norm_dist.min(1.0);
                    }
                }
            }

            for (r, c) in linear_sum_assignment(n_crates, n_tracks, &cost_mat) {
                if cost_mat[r * n_tracks + c] < 1e5 {
                    let tid = track_ids[c];
                    matched_track_ids.insert(tid);
                    crate_to_tid.insert(r, tid);
                }
            }
        }

        let mut displacements = Vec::new();
        let mut vectors = Vec::new();

        for (c_idx, cr) in segmented_crates.iter_mut().enumerate() {
            let c_box = cr.bbox;
            let (cx, cy) = cr.center;

            let tid = if let Some(&matched_tid) = crate_to_tid.get(&c_idx) {
                let tr = self.tracks.get_mut(&matched_tid).unwrap();
                let gap = (tr.frames_since_seen + 1).max(1) as f64;
                let raw_dx = (cx - tr.center.0) / gap;
                let raw_dy = (cy - tr.center.1) / gap;
                let disp = raw_dx.hypot(raw_dy);
                displacements.push(disp);
                vectors.push((raw_dx, raw_dy));

                if let Some(kf) = &mut tr.kf {
                    kf.update(c_box);
                    tr.velocity = kf.velocity();
                } else if tr.frames_seen >= 1 {
                    let alpha = 0.45;
                    tr.velocity = (
                        alpha * raw_dx + (1.0 - alpha) * tr.velocity.0,
                        alpha * raw_dy + (1.0 - alpha) * tr.velocity.1,
                    );
                }

                if axis_hint == "auto" && disp >= 1.5 {
                    push_bounded(&mut self.axis_votes, (raw_dx.abs(), raw_dy.abs()), 40);
                    if self.axis_votes.len() >= 5 {
                        let mean_vx = self.axis_votes.iter().map(|v| v.0).sum::<f64>()
                            / self.axis_votes.len() as f64;
                        let mean_vy = self.axis_votes.iter().map(|v| v.1).sum::<f64>()
                            / self.axis_votes.len() as f64;
                        if mean_vx.max(mean_vy) >= 1.5 {
                            if self.motion_axis == "auto" {
                                self.motion_axis = if mean_vx >= mean_vy * 1.2 {
                                    "horizontal"
                                } else {
                                    "vertical"
                                }
                                .to_string();
                            } else if self.motion_axis == "horizontal" {
                                if self.axis_votes.len() >= 25 && mean_vy >= mean_vx * 2.2 && mean_vy >= 2.5 {
                                    self.motion_axis = "vertical".to_string();
                                }
                            } else if self.motion_axis == "vertical"
                                && self.axis_votes.len() >= 25
                                && mean_vx >= mean_vy * 2.2
                                && mean_vx >= 2.5
                            {
                                self.motion_axis = "horizontal".to_string();
                            }
                        }
                    }
                }

                tr.bbox = c_box;
                tr.center = (cx, cy);
                tr.frames_seen += 1;
                tr.frames_since_seen = 0;

                // If a genuinely new unlogged track from upstream traverses into an old logged
                // occupancy zone, clear that old occupancy so consecutive crates are never masked.
                if !tr.is_logged && tr.frames_seen >= 3 {
                    let entry_c = tr.entry_center.unwrap_or(tr.center);
                    let diag_c = ((c_box[2] - c_box[0]) as f64)
                        .hypot((c_box[3] - c_box[1]) as f64)
                        .max(40.0);
                    self.logged_occupancy.retain(|occ| {
                        let overlaps = Self::compute_iou(c_box, occ.bbox) >= 0.30
                            || (cx - occ.center.0).hypot(cy - occ.center.1) <= 0.35 * diag_c;
                        let distinct_origin =
                            (entry_c.0 - occ.center.0).hypot(entry_c.1 - occ.center.1) >= 0.45 * diag_c;
                        !(overlaps && distinct_origin)
                    });
                }
                matched_tid
            } else {
                let matched_occ_idx = self.find_matching_logged_occupancy(cr, now_instant);
                let new_tid = self.next_id;
                self.next_id += 1;
                let mut new_tr = CrateTrackRecord::new(new_tid, c_box, (cx, cy));
                if let Some(occ_idx) = matched_occ_idx
                    && let Some(occ) = self.logged_occupancy.remove(occ_idx)
                {
                    new_tr.is_logged = true;
                    new_tr.entered_center_gate = occ.entered_center_gate;
                    new_tr.is_passed_locked = occ.is_passed_locked;
                    new_tr.locked_result = occ.locked_result;
                    new_tr.entry_center = Some(occ.entry_center);
                    new_tr.velocity = occ.velocity;
                }
                self.tracks.insert(new_tid, new_tr);
                matched_track_ids.insert(new_tid);
                new_tid
            };

            let roi_box = cr.raw_bbox;
            let (in_roi, is_clipped) = self.is_crate_in_roi(
                roi_box,
                img_w,
                img_h,
                cr.is_explicit_box,
                roi_margin,
            );

            let raw_pkt_count = cr.total_optical_packets;
            let weighted_variants: BTreeMap<String, f64> = if !cr.weighted_variants.is_empty() {
                cr.weighted_variants.clone()
            } else {
                cr.variant_counts.iter().map(|(k, &v)| (k.clone(), v as f64)).collect()
            };

            // Pre-compute consensus if needed (borrow checker separation)
            {
                let tr = self.tracks.get_mut(&tid).unwrap();
                tr.in_roi = in_roi;
                tr.is_edge_clipped = is_clipped;
                push_bounded(&mut tr.raw_history, raw_pkt_count, 15);
                push_bounded(&mut tr.variant_history, weighted_variants.clone(), 15);
                tr.raw_optical_packets = raw_pkt_count;

                if in_roi {
                    tr.frames_in_roi += 1;
                    tr.consecutive_roi_frames += 1;
                    if !(tr.is_passed_locked && tr.locked_result.is_some()) {
                        push_bounded(&mut tr.roi_history, raw_pkt_count, 300);
                        push_bounded(&mut tr.roi_variant_history, weighted_variants.clone(), 300);
                        let conf_sum = weighted_variants.values().sum();
                        push_bounded(
                            &mut tr.roi_observations,
                            RoiObservation {
                                raw_count: raw_pkt_count,
                                variant_counts_weighted: weighted_variants.clone(),
                                variant_counts: cr.variant_counts.clone(),
                                cx_norm: cx / (img_w.max(1) as f64),
                                cy_norm: cy / (img_h.max(1) as f64),
                                conf_sum,
                            },
                            300,
                        );
                    }

                    let bw_c = (roi_box[2] - roi_box[0]).max(1) as f64;
                    let bh_c = (roi_box[3] - roi_box[1]).max(1) as f64;
                    let fw_c = img_w.max(1) as f64;
                    let fh_c = img_h.max(1) as f64;
                    let aspect_c = bw_c / bh_c;
                    let plausible_single_crate = bw_c >= 0.24 * fw_c
                        && bw_c <= 0.58 * fw_c
                        && bh_c >= 0.25 * fh_c
                        && bh_c <= 0.68 * fh_c;
                    let within_ref_band = self
                        .ref_crate_w
                        .is_none_or(|rw| (0.74 * rw..=1.35 * rw).contains(&bw_c))
                        && self
                            .ref_crate_h
                            .is_none_or(|rh| (0.74 * rh..=1.35 * rh).contains(&bh_c));
                    if cr.is_explicit_box
                        && !is_clipped
                        && (0.72..=1.75).contains(&aspect_c)
                        && (6..=32).contains(&raw_pkt_count)
                        && plausible_single_crate
                        && within_ref_band
                        && tr.ref_samples_pushed < 3
                    {
                        tr.ref_samples_pushed += 1;
                        push_bounded(&mut self.ref_w_samples, bw_c, 30);
                        push_bounded(&mut self.ref_h_samples, bh_c, 30);
                        if self.ref_w_samples.len() >= 3 {
                            let mut ws: Vec<f64> = self.ref_w_samples.iter().copied().collect();
                            let mut hs: Vec<f64> = self.ref_h_samples.iter().copied().collect();
                            self.ref_crate_w = Some(median_f64(&mut ws));
                            self.ref_crate_h = Some(median_f64(&mut hs));
                        }
                    }
                    self.roi_span_reject_streak = 0;
                    // Only geometry may establish center-gate entry.
                    let in_center_band = if self.motion_axis == "horizontal" {
                        cx >= 0.26 * img_w as f64 && cx <= 0.68 * img_w as f64
                    } else if self.motion_axis == "vertical" {
                        cy >= 0.26 * img_h as f64 && cy <= 0.68 * img_h as f64
                    } else {
                        true
                    };
                    if in_center_band && tr.consecutive_roi_frames >= 3 {
                        tr.entered_center_gate = true;
                    }
                } else {
                    tr.consecutive_roi_frames = 0;
                    if !tr.entered_center_gate && !tr.is_passed_locked {
                        tr.frames_in_roi = 0;
                        tr.roi_history.clear();
                        tr.roi_variant_history.clear();
                        tr.roi_observations.clear();
                        tr.locked_result = None;
                        tr.pass_confirm_frames = 0;
                        tr.best_snapshot_frame = None;
                        tr.best_snapshot_score = (-1, -1, -1, -1, -1e9);
                    }
                }
            }

            if !in_roi
                && self.is_center_crate_rejected_only_by_ref(
                    roi_box,
                    img_w,
                    img_h,
                    cr.is_explicit_box,
                    roi_margin,
                    raw_pkt_count,
                )
            {
                self.roi_span_reject_streak += 1;
                if self.roi_span_reject_streak >= 18 {
                    self.ref_w_samples.clear();
                    self.ref_h_samples.clear();
                    self.ref_crate_w = None;
                    self.ref_crate_h = None;
                    self.roi_span_reject_streak = 0;
                }
            }

            let is_passed_locked_with_result = {
                let tr = &self.tracks[&tid];
                (tr.is_passed_locked || tr.is_logged) && tr.locked_result.is_some()
            };
            let has_roi_obs = !self.tracks[&tid].roi_observations.is_empty();
            let has_locked_result = self.tracks[&tid].locked_result.is_some();

            if is_passed_locked_with_result {
                let is_strict_pass_lock = self.tracks[&tid].is_passed_locked;
                let tr = self.tracks.get_mut(&tid).unwrap();
                let lr = tr.locked_result.as_ref().unwrap().clone();
                if is_strict_pass_lock {
                    tr.raw_optical_packets = lr.raw_optical_packets;
                }
                tr.temporal_smoothed_packets = lr.temporal_smoothed_packets;
                tr.verified_packets = lr.verified_packets;
                tr.expected_packets = lr.expected_packets;
                tr.is_compensated = lr.is_compensated;
                tr.compensation_type = lr.compensation_type;
                tr.regulation_note = lr.regulation_note;
                tr.regulation_confidence = lr.regulation_confidence;
                cr.is_scanning = false;
                cr.dominant_id = lr.dominant_id;
                cr.variant_counts = lr.variant_counts;
            } else if has_roi_obs && (in_roi || !has_locked_result) {
                let fallback_dom = if cr.dominant_id.is_empty() {
                    "blue_500"
                } else {
                    cr.dominant_id.as_str()
                };
                let consensus = self.compute_pass_consensus(
                    &self.tracks[&tid],
                    fallback_dom,
                    error_correction_enabled,
                );
                let tr = self.tracks.get_mut(&tid).unwrap();
                tr.temporal_smoothed_packets = consensus.temporal_smoothed_packets;
                tr.verified_packets = consensus.verified_packets;
                tr.expected_packets = consensus.expected_packets;
                tr.is_compensated = consensus.is_compensated;
                tr.regulation_note = consensus.regulation_note.clone();
                tr.regulation_confidence = consensus.regulation_confidence;
                tr.compensation_type = consensus.compensation_type.clone();

                let sig_cons = consensus
                    .variant_counts
                    .iter()
                    .filter(|(k, v)| **v >= 2 || k.as_str() == consensus.dominant_id)
                    .count();
                let is_pure_cons = sig_cons <= 1;
                let frame_agrees_pass = in_roi
                    && consensus.dominant_id != "empty_crate"
                    && is_pure_cons
                    && consensus.verified_packets == consensus.expected_packets
                    && ((consensus.dominant_id == "blue_200" && raw_pkt_count > 0)
                        || raw_pkt_count == consensus.expected_packets
                        || (error_correction_enabled
                            && raw_pkt_count > 0
                            && (raw_pkt_count - consensus.expected_packets).abs() == 1));
                if frame_agrees_pass {
                    tr.pass_confirm_frames += 1;
                } else if in_roi {
                    tr.pass_confirm_frames = (tr.pass_confirm_frames - 1).max(0);
                }

                let lock_ready = tr.entered_center_gate
                    && (tr.consecutive_roi_frames >= 6 || tr.frames_in_roi >= 6);
                let pass_lock_ready = in_roi
                    && tr.entered_center_gate
                    && consensus.dominant_id != "empty_crate"
                    && is_pure_cons
                    && consensus.verified_packets == consensus.expected_packets
                    && tr.pass_confirm_frames >= 5
                    && tr.frames_in_roi >= 5;

                if lock_ready || pass_lock_ready {
                    tr.locked_result = Some(LockedResult {
                        dominant_id: consensus.dominant_id.clone(),
                        raw_optical_packets: consensus.raw_optical_packets,
                        temporal_smoothed_packets: tr.temporal_smoothed_packets,
                        verified_packets: consensus.verified_packets,
                        expected_packets: consensus.expected_packets,
                        is_compensated: consensus.is_compensated,
                        compensation_type: tr.compensation_type.clone(),
                        regulation_note: tr.regulation_note.clone(),
                        regulation_confidence: tr.regulation_confidence,
                        variant_counts: consensus.variant_counts.clone(),
                    });
                    if pass_lock_ready {
                        tr.is_passed_locked = true;
                    }
                }

                cr.is_scanning = false;
                cr.dominant_id = consensus.dominant_id;
                cr.variant_counts = consensus.variant_counts;
            } else if has_locked_result && self.tracks[&tid].entered_center_gate {
                let tr = self.tracks.get_mut(&tid).unwrap();
                let lr = tr.locked_result.as_ref().unwrap().clone();
                tr.temporal_smoothed_packets = lr.temporal_smoothed_packets;
                tr.verified_packets = lr.verified_packets;
                tr.expected_packets = lr.expected_packets;
                tr.is_compensated = lr.is_compensated;
                tr.compensation_type = lr.compensation_type;
                tr.regulation_note = lr.regulation_note;
                tr.regulation_confidence = lr.regulation_confidence;
                cr.is_scanning = false;
                cr.dominant_id = lr.dominant_id;
                cr.variant_counts = lr.variant_counts;
            } else {
                let tr = self.tracks.get_mut(&tid).unwrap();
                let mut combined = BTreeMap::new();
                for vd in &tr.variant_history {
                    for (k, &v) in vd {
                        *combined.entry(k.clone()).or_insert(0.0) += v;
                    }
                }
                let cur_total: i64 = cr.variant_counts.values().sum();
                let cur_b200 = cr.variant_counts.get("blue_200").copied().unwrap_or(0);
                let fallback = if cr.dominant_id.is_empty() {
                    "blue_500"
                } else {
                    cr.dominant_id.as_str()
                };
                let weighted_lead = combined
                    .iter()
                    .max_by(|a, b| a.1.total_cmp(b.1))
                    .map(|(k, _)| k.clone())
                    .unwrap_or_else(|| fallback.to_string());
                let dom_id = if weighted_lead == "blue_200"
                    || (cur_b200 >= 3 && cur_total > 0 && (cur_b200 as f64 / cur_total as f64) >= 0.40)
                {
                    "blue_200".to_string()
                } else {
                    weighted_lead
                };
                let cap = resolve_crate_capacity(&dom_id, raw_pkt_count, false, false);
                tr.temporal_smoothed_packets = if dom_id == "blue_200" { cap.verified } else { raw_pkt_count };
                tr.verified_packets = cap.verified;
                tr.expected_packets = cap.expected;
                tr.is_compensated = cap.is_compensated;
                tr.compensation_type = "SCANNING".to_string();
                tr.regulation_note = "Entering Inspection Zone".to_string();
                tr.regulation_confidence = 1.0;
                cr.is_scanning = true;
                cr.dominant_id = dom_id.clone();
                if dom_id == "blue_200" && cap.verified == 60 {
                    cr.variant_counts.insert("blue_200".to_string(), 60);
                }
            }

            let tr = self.tracks.get_mut(&tid).unwrap();
            cr.track_id = tr.track_id;
            cr.raw_optical_packets = tr.raw_optical_packets;
            cr.temporal_smoothed_packets = tr.temporal_smoothed_packets;
            cr.verified_packets = tr.verified_packets;
            cr.expected_packets = tr.expected_packets;
            cr.is_compensated = tr.is_compensated;
            cr.compensation_type = tr.compensation_type.clone();
            cr.regulation_note = tr.regulation_note.clone();
            cr.regulation_confidence = tr.regulation_confidence;
            cr.frames_seen = tr.frames_seen;
            cr.frames_in_roi = tr.frames_in_roi;
            cr.in_roi = tr.in_roi;
            cr.is_edge_clipped = tr.is_edge_clipped;
            cr.is_logged = tr.is_logged;
            cr.is_passed_locked = tr.is_passed_locked;
            cr.velocity = tr.velocity;

            if self.motion_axis == "horizontal" {
                let in_band = cx >= 0.26 * img_w as f64 && cx <= 0.68 * img_w as f64;
                let exiting_with_lock = !tr.in_roi && tr.entered_center_gate && tr.locked_result.is_some();
                cr.in_center_gate = (in_band && tr.in_roi && tr.consecutive_roi_frames >= 3) || exiting_with_lock;
            } else if self.motion_axis == "vertical" {
                let in_band = cy >= 0.26 * img_h as f64 && cy <= 0.68 * img_h as f64;
                let exiting_with_lock = !tr.in_roi && tr.entered_center_gate && tr.locked_result.is_some();
                cr.in_center_gate = (in_band && tr.in_roi && tr.consecutive_roi_frames >= 3) || exiting_with_lock;
            } else {
                cr.in_center_gate = tr.in_roi && tr.consecutive_roi_frames >= 3;
            }
        }

        // Age unmatched tracks and prune disappeared tracks
        let all_tids: Vec<i64> = self.tracks.keys().copied().collect();
        for tid in all_tids {
            if !matched_track_ids.contains(&tid) {
                let mut should_delete = false;
                let mut exit_to_add = None;
                {
                    let tr = self.tracks.get_mut(&tid).unwrap();
                    tr.frames_since_seen += 1;
                    tr.in_roi = false;
                    tr.consecutive_roi_frames = 0;
                    if !tr.entered_center_gate && !tr.is_passed_locked {
                        tr.frames_in_roi = 0;
                        tr.roi_history.clear();
                        tr.roi_variant_history.clear();
                        tr.roi_observations.clear();
                        tr.locked_result = None;
                        tr.pass_confirm_frames = 0;
                        tr.best_snapshot_frame = None;
                        tr.best_snapshot_score = (-1, -1, -1, -1, -1e9);
                    }
                    if tr.frames_since_seen > self.max_disappeared {
                        should_delete = true;
                    }
                }
                if should_delete {
                    let tr = &self.tracks[&tid];
                    if tr.is_logged && !self.has_track_exited_frame(tr, img_w, img_h, "auto") {
                        let last_seen_step = self.frame_step.saturating_sub(tr.frames_since_seen as u64);
                        let occ = Self::build_logged_occupancy(tr, last_seen_step, now_instant, false);
                        push_bounded(&mut self.logged_occupancy, occ, 32);
                    } else if self.is_track_qualified_for_exit(tr, 6)
                        && self.has_track_exited_frame(tr, img_w, img_h, "auto")
                        && !self.pending_exits.contains_key(&tid)
                    {
                        exit_to_add = Some(Self::build_exit_record(tr));
                    }
                    self.tracks.remove(&tid);
                    if let Some(rec) = exit_to_add {
                        self.insert_pending_exit(tid, rec);
                    }
                }
            }
        }

        // The producer drains every frame and applies backpressure at the durable
        // journal. Evicting here could drop a qualified exit before it is staged.

        (displacements, vectors)
    }

    fn find_matching_logged_occupancy(&self, cr: &SegmentedCrate, now: Instant) -> Option<usize> {
        let cr_w = (cr.bbox[2] - cr.bbox[0]).max(1) as f64;
        let cr_h = (cr.bbox[3] - cr.bbox[1]).max(1) as f64;
        let diag = cr_w.hypot(cr_h).max(40.0);
        let cr_dom = if !cr.dominant_id.is_empty() {
            cr.dominant_id.as_str()
        } else {
            cr.variant_counts
                .iter()
                .max_by_key(|&(_, v)| *v)
                .map(|(k, _)| k.as_str())
                .unwrap_or("none")
        };

        let mut best: Option<(usize, f64)> = None;
        for (idx, occ) in self.logged_occupancy.iter().enumerate() {
            let occ_w = (occ.bbox[2] - occ.bbox[0]).max(1) as f64;
            let occ_h = (occ.bbox[3] - occ.bbox[1]).max(1) as f64;
            let w_ratio = cr_w / occ_w;
            let h_ratio = cr_h / occ_h;
            if !(0.55..=1.80).contains(&w_ratio) || !(0.55..=1.80).contains(&h_ratio) {
                continue;
            }
            let appearance_ok = occ.dominant_id == "none"
                || occ.dominant_id == "empty_crate"
                || cr_dom == "none"
                || cr.total_optical_packets < 3
                || occ.dominant_id == cr_dom;
            if !appearance_ok {
                continue;
            }

            let dt_frames = self.frame_step.saturating_sub(occ.last_seen_step) as f64;
            let dt_secs = now.duration_since(occ.last_seen_at).as_secs_f64();
            let v_mag = occ.velocity.0.hypot(occ.velocity.1);
            let iou_static = Self::compute_iou(cr.bbox, occ.bbox);
            let dist_static = (cr.center.0 - occ.center.0).hypot(cr.center.1 - occ.center.1);

            let matched = if occ.was_stall {
                if iou_static >= 0.45 || dist_static <= 0.30 * diag {
                    dt_secs <= 15.0
                } else if v_mag >= 1.5 && dt_secs <= 2.5 {
                    let dx = cr.center.0 - occ.center.0;
                    let dy = cr.center.1 - occ.center.1;
                    let forward_dot = dx * occ.velocity.0 + dy * occ.velocity.1;
                    let perp = ((dx * occ.velocity.1 - dy * occ.velocity.0).abs()) / v_mag;
                    forward_dot > 0.0 && dist_static <= 0.85 * diag && perp <= 0.30 * diag
                } else {
                    false
                }
            } else if v_mag < 2.5 {
                dt_frames <= 150.0 && (iou_static >= 0.35 || dist_static <= 0.40 * diag)
            } else if dt_frames <= 45.0 {
                let pred_cx = occ.center.0 + occ.velocity.0 * dt_frames;
                let pred_cy = occ.center.1 + occ.velocity.1 * dt_frames;
                let sx = (pred_cx - occ.center.0).round() as i32;
                let sy = (pred_cy - occ.center.1).round() as i32;
                let pred_box = [
                    occ.bbox[0] + sx,
                    occ.bbox[1] + sy,
                    occ.bbox[2] + sx,
                    occ.bbox[3] + sy,
                ];
                let iou_pred = Self::compute_iou(cr.bbox, pred_box);
                let dist_pred = (cr.center.0 - pred_cx).hypot(cr.center.1 - pred_cy);
                let forward_dot =
                    (cr.center.0 - occ.center.0) * occ.velocity.0 + (cr.center.1 - occ.center.1) * occ.velocity.1;
                (iou_pred >= 0.25 || dist_pred <= 0.45 * diag) && forward_dot >= -0.15 * diag * v_mag
            } else {
                false
            };

            if matched {
                let score = dist_static - iou_static * diag;
                if best.is_none_or(|(_, best_score)| score < best_score) {
                    best = Some((idx, score));
                }
            }
        }
        best.map(|(idx, _)| idx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_locked_result(dominant_id: &str, verified: i64, expected: i64) -> LockedResult {
        let mut variant_counts = BTreeMap::new();
        variant_counts.insert(dominant_id.to_string(), verified);
        LockedResult {
            dominant_id: dominant_id.to_string(),
            raw_optical_packets: verified,
            temporal_smoothed_packets: verified,
            verified_packets: verified,
            expected_packets: expected,
            is_compensated: false,
            compensation_type: "DIRECT".to_string(),
            regulation_note: "Test".to_string(),
            regulation_confidence: 1.0,
            variant_counts,
        }
    }

    #[test]
    fn get_locked_and_dom_hints_exports_terminal_tracks_and_keeps_active_eligible() {
        let mut reg = CrateAccuracyRegulator::default();

        // 1. Active un-locked ROI track -> must NOT be exported as locked.
        let mut active = CrateTrackRecord::new(1, [400, 200, 700, 500], (550.0, 350.0));
        active.in_roi = true;
        active.frames_in_roi = 3;
        active.consecutive_roi_frames = 3;
        reg.tracks.insert(1, active);

        // 2. Pass-locked track -> must be exported.
        let mut pass_locked = CrateTrackRecord::new(2, [420, 200, 720, 500], (570.0, 350.0));
        pass_locked.is_passed_locked = true;
        pass_locked.locked_result = Some(sample_locked_result("blue_500", 24, 24));
        reg.tracks.insert(2, pass_locked);

        // 3. Stabilized locked-defect track (not pass-locked, not logged yet) -> must be exported.
        let mut defect_locked = CrateTrackRecord::new(3, [440, 200, 740, 500], (590.0, 350.0));
        defect_locked.entered_center_gate = true;
        defect_locked.frames_in_roi = 6;
        defect_locked.locked_result = Some(sample_locked_result("blue_500", 20, 24));
        reg.tracks.insert(3, defect_locked);

        // 4. Logged non-passed track (even without locked_result) -> must be exported.
        let mut logged_only = CrateTrackRecord::new(4, [460, 200, 760, 500], (610.0, 350.0));
        logged_only.is_logged = true;
        reg.tracks.insert(4, logged_only);

        // 5. Stale track (frames_since_seen > 2) -> must NOT be exported.
        let mut stale = CrateTrackRecord::new(5, [480, 200, 780, 500], (630.0, 350.0));
        stale.is_passed_locked = true;
        stale.frames_since_seen = 3;
        reg.tracks.insert(5, stale);

        let (locked, hints) = reg.get_locked_and_dom_hints();
        assert_eq!(locked.len(), 3, "expected pass-locked, defect-locked, and logged tracks");
        assert!(locked.contains(&[420, 200, 720, 500]));
        assert!(locked.contains(&[440, 200, 740, 500]));
        assert!(locked.contains(&[460, 200, 760, 500]));
        assert!(!locked.contains(&[400, 200, 700, 500]), "active un-locked track must remain eligible");
        assert!(!locked.contains(&[480, 200, 780, 500]), "stale track must be omitted");

        // Dominant hints should still be emitted for tracks with locked_result.
        assert_eq!(hints.get(&(570, 350)).map(String::as_str), Some("blue_500"));
        assert_eq!(hints.get(&(590, 350)).map(String::as_str), Some("blue_500"));
    }

    #[test]
    fn defect_track_remains_eligible_until_consensus_locks_at_six_roi_frames() {
        let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
        reg.motion_axis = "horizontal".to_string();

        let make_defect_crate = |x1: i32| -> SegmentedCrate {
            let mut variant_counts = BTreeMap::new();
            variant_counts.insert("blue_500".to_string(), 19);
            let mut weighted_variants = BTreeMap::new();
            weighted_variants.insert("blue_500".to_string(), 19.0 * 0.9);
            let bbox = [x1, 180, x1 + 320, 520];
            SegmentedCrate {
                bbox,
                raw_bbox: bbox,
                center: ((bbox[0] + bbox[2]) as f64 * 0.5, (bbox[1] + bbox[3]) as f64 * 0.5),
                is_explicit_box: true,
                dominant_id: "blue_500".to_string(),
                variant_counts,
                weighted_variants,
                total_optical_packets: 19,
                track_id: 0,
                raw_optical_packets: 19,
                temporal_smoothed_packets: 19,
                verified_packets: 19,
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
        };

        // Frames 1..=5 inside ROI center gate: consensus not locked yet -> track stays eligible.
        for step in 0..5 {
            let mut crates = vec![make_defect_crate(420 + step * 8)];
            reg.update_and_regulate(&mut crates, 1280, 720, "horizontal", 0.20, true);
            let (locked, _) = reg.get_locked_and_dom_hints();
            assert!(
                locked.is_empty(),
                "frame {}: active un-locked defect track must remain eligible for Pass-2",
                step + 1
            );
        }

        // Frame 6 inside ROI center gate: locked_result stabilizes -> track is now exported.
        let mut crates = vec![make_defect_crate(460)];
        reg.update_and_regulate(&mut crates, 1280, 720, "horizontal", 0.20, true);
        let (locked, _) = reg.get_locked_and_dom_hints();
        assert_eq!(locked.len(), 1, "frame 6: stabilized locked-defect track must be exported");
        assert!(!crates[0].is_passed_locked, "defect track should not be pass-locked");
    }
}
