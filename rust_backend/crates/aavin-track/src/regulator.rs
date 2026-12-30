use std::collections::{BTreeMap, VecDeque};
use std::iter::FromIterator;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use aavin_core::{BgrImage, PACKET_VARIANT_IDS, expected_crate_pkts, resolve_crate_capacity};

use crate::hungarian::{HungarianWorkspace, try_linear_sum_assignment_with_scratch};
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

impl LockedResult {
    #[inline]
    fn matches_consensus(&self, c: &ConsensusResult) -> bool {
        self.dominant_id == c.dominant_id
            && self.raw_optical_packets == c.raw_optical_packets
            && self.temporal_smoothed_packets == c.temporal_smoothed_packets
            && self.verified_packets == c.verified_packets
            && self.expected_packets == c.expected_packets
            && self.is_compensated == c.is_compensated
            && self.compensation_type == c.compensation_type
            && self.regulation_note == c.regulation_note
            && self.regulation_confidence.to_bits() == c.regulation_confidence.to_bits()
            && self.variant_counts == c.variant_counts
    }
}

const KNOWN_VARIANT_COUNT: usize = PACKET_VARIANT_IDS.len();
const BLUE_200_IDX: usize = 1;
/// Lexicographical iteration order of `PACKET_VARIANT_IDS` to preserve `BTreeMap` sum order:
/// "blue_200" (1), "blue_500" (0), "gold_500" (4), "red_1000" (2), "red_500" (3).
const KNOWN_VARIANT_LEX_ORDER: [usize; KNOWN_VARIANT_COUNT] = [1, 0, 4, 2, 3];
const ROI_RING_CAPACITY: usize = 300;
const FLOAT_RESYNC_INTERVAL: u32 = 64;

#[inline]
fn known_variant_idx(name: &str) -> Option<usize> {
    match name {
        "blue_500" => Some(0),
        "blue_200" => Some(1),
        "red_1000" => Some(2),
        "red_500" => Some(3),
        "gold_500" => Some(4),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MotionAxis {
    Auto,
    Horizontal,
    Vertical,
}

impl MotionAxis {
    #[inline]
    fn from_str(s: &str) -> Self {
        match s {
            "horizontal" => Self::Horizontal,
            "vertical" => Self::Vertical,
            _ => Self::Auto,
        }
    }

    #[inline]
    fn is_in_core(self, obs: &RoiObservation) -> bool {
        match self {
            Self::Horizontal => obs.cx_norm >= 0.22 && obs.cx_norm <= 0.78,
            Self::Vertical => obs.cy_norm >= 0.22 && obs.cy_norm <= 0.78,
            Self::Auto => false,
        }
    }
}

static NEXT_OBS_BUFFER_ID: AtomicU64 = AtomicU64::new(1);

#[inline]
fn next_obs_buffer_id() -> u64 {
    NEXT_OBS_BUFFER_ID.fetch_add(1, Ordering::Relaxed)
}

/// `VecDeque<RoiObservation>` wrapper that tracks every external or internal mutable access
/// in O(1) via `(buffer_id, edit_gen)` so `RoiConsensusAccumulator` never serves stale results
/// after same-length in-place edits, interior swaps, or variant-map updates.
#[derive(Debug)]
pub struct RoiObservationRing {
    inner: VecDeque<RoiObservation>,
    buffer_id: u64,
    edit_gen: u64,
}

impl RoiObservationRing {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: VecDeque::with_capacity(capacity),
            buffer_id: next_obs_buffer_id(),
            edit_gen: 0,
        }
    }

    #[inline]
    pub(crate) fn sync_stamp(&self) -> (u64, u64) {
        (self.buffer_id, self.edit_gen)
    }
}

impl Default for RoiObservationRing {
    fn default() -> Self {
        Self {
            inner: VecDeque::new(),
            buffer_id: next_obs_buffer_id(),
            edit_gen: 0,
        }
    }
}

impl Clone for RoiObservationRing {
    fn clone(&self) -> Self {
        // Assign a fresh `buffer_id` so mutations to one clone cannot collide with another.
        Self {
            inner: self.inner.clone(),
            buffer_id: next_obs_buffer_id(),
            edit_gen: 0,
        }
    }
}

impl Deref for RoiObservationRing {
    type Target = VecDeque<RoiObservation>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for RoiObservationRing {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.edit_gen = self.edit_gen.wrapping_add(1);
        &mut self.inner
    }
}

impl From<VecDeque<RoiObservation>> for RoiObservationRing {
    fn from(inner: VecDeque<RoiObservation>) -> Self {
        Self {
            inner,
            buffer_id: next_obs_buffer_id(),
            edit_gen: 0,
        }
    }
}

impl FromIterator<RoiObservation> for RoiObservationRing {
    fn from_iter<T: IntoIterator<Item = RoiObservation>>(iter: T) -> Self {
        Self::from(VecDeque::from_iter(iter))
    }
}

impl<'a> IntoIterator for &'a RoiObservationRing {
    type Item = &'a RoiObservation;
    type IntoIter = std::collections::vec_deque::Iter<'a, RoiObservation>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.inner.iter()
    }
}

impl<'a> IntoIterator for &'a mut RoiObservationRing {
    type Item = &'a mut RoiObservation;
    type IntoIter = std::collections::vec_deque::IterMut<'a, RoiObservation>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.deref_mut().iter_mut()
    }
}

#[derive(Debug, Clone, Copy)]
struct BestObsEntry {
    count: i64,
    conf_sum: f64,
    seq: u64,
}

impl BestObsEntry {
    #[inline]
    fn is_better_or_equal(&self, other: &Self) -> bool {
        match self.count.cmp(&other.count) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal => match self.conf_sum.total_cmp(&other.conf_sum) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Less => false,
                std::cmp::Ordering::Equal => self.seq >= other.seq,
            },
        }
    }
}

#[inline]
fn update_best_obs(slot: &mut Option<BestObsEntry>, cand: BestObsEntry) {
    if slot.is_none_or(|cur| cand.is_better_or_equal(&cur)) {
        *slot = Some(cand);
    }
}

#[inline]
fn intern_extra_variant(extra_variants: &mut Vec<String>, name: &str) -> usize {
    if let Some(pos) = extra_variants.iter().position(|s| s == name) {
        pos
    } else {
        let pos = extra_variants.len();
        extra_variants.push(name.to_string());
        pos
    }
}

#[inline]
fn find_extra_variant(extra_variants: &[String], name: &str) -> Option<usize> {
    extra_variants.iter().position(|s| s == name)
}

#[derive(Debug, Clone, Default)]
struct CountBucket {
    freq: usize,
    conf_sum: f64,
    weighted_sums: [f64; KNOWN_VARIANT_COUNT],
    weighted_present: [u32; KNOWN_VARIANT_COUNT],
    /// Non-standard variant weighted sums: (extra_idx, present_count, weighted_sum)
    extra_weighted: Vec<(usize, u32, f64)>,
    b200_strong_frames: usize,
    best_obs_by_variant: [Option<BestObsEntry>; KNOWN_VARIANT_COUNT],
    best_obs_zero: Option<BestObsEntry>,
    /// Non-standard variant best_obs: (extra_idx, BestObsEntry)
    extra_best_obs: Vec<(usize, BestObsEntry)>,
}

impl CountBucket {
    fn update_best_entries(
        &mut self,
        obs: &RoiObservation,
        seq: u64,
        extra_variants: &mut Vec<String>,
    ) {
        let mut known_counts = [0i64; KNOWN_VARIANT_COUNT];
        for (k, &cnt) in &obs.variant_counts {
            if let Some(idx) = known_variant_idx(k) {
                known_counts[idx] = cnt;
            } else {
                let extra_idx = intern_extra_variant(extra_variants, k);
                let cand = BestObsEntry {
                    count: cnt,
                    conf_sum: obs.conf_sum,
                    seq,
                };
                if let Some((_, existing)) = self
                    .extra_best_obs
                    .iter_mut()
                    .find(|(i, _)| *i == extra_idx)
                {
                    if cand.is_better_or_equal(existing) {
                        *existing = cand;
                    }
                } else {
                    self.extra_best_obs.push((extra_idx, cand));
                }
            }
        }
        for (idx, &cnt) in known_counts.iter().enumerate() {
            update_best_obs(
                &mut self.best_obs_by_variant[idx],
                BestObsEntry {
                    count: cnt,
                    conf_sum: obs.conf_sum,
                    seq,
                },
            );
        }
        update_best_obs(
            &mut self.best_obs_zero,
            BestObsEntry {
                count: 0,
                conf_sum: obs.conf_sum,
                seq,
            },
        );
    }

    fn best_obs_for(&self, dom_id: &str, extra_variants: &[String]) -> Option<BestObsEntry> {
        if let Some(idx) = known_variant_idx(dom_id) {
            self.best_obs_by_variant[idx]
        } else if let Some(extra_idx) = find_extra_variant(extra_variants, dom_id) {
            let extra_entry = self
                .extra_best_obs
                .iter()
                .find(|(i, _)| *i == extra_idx)
                .map(|(_, e)| *e);
            match (extra_entry, self.best_obs_zero) {
                (Some(e), Some(z)) => {
                    if e.is_better_or_equal(&z) {
                        Some(e)
                    } else {
                        Some(z)
                    }
                }
                (Some(e), None) => Some(e),
                (None, z) => z,
            }
        } else {
            self.best_obs_zero
        }
    }
}

#[derive(Debug, Clone, Default)]
struct BucketTable {
    buckets: BTreeMap<i64, CountBucket>,
    total_obs: usize,
}

impl BucketTable {
    fn clear(&mut self) {
        self.buckets.clear();
        self.total_obs = 0;
    }

    fn add_observation(
        &mut self,
        obs: &RoiObservation,
        seq: u64,
        extra_variants: &mut Vec<String>,
    ) {
        self.total_obs += 1;
        let bucket = self.buckets.entry(obs.raw_count).or_default();
        bucket.freq += 1;
        bucket.conf_sum += obs.conf_sum;
        for (k, &w) in &obs.variant_counts_weighted {
            if let Some(idx) = known_variant_idx(k) {
                bucket.weighted_sums[idx] += w;
                bucket.weighted_present[idx] += 1;
            } else {
                let extra_idx = intern_extra_variant(extra_variants, k);
                if let Some((_, present, sum)) = bucket
                    .extra_weighted
                    .iter_mut()
                    .find(|(i, _, _)| *i == extra_idx)
                {
                    *present += 1;
                    *sum += w;
                } else {
                    bucket.extra_weighted.push((extra_idx, 1, w));
                }
            }
        }
        if obs.variant_counts.get("blue_200").copied().unwrap_or(0) >= 3 {
            bucket.b200_strong_frames += 1;
        }
        bucket.update_best_entries(obs, seq, extra_variants);
    }

    /// Evict an observation from its bucket. Returns `true` if the bucket still has
    /// remaining entries and its `best_obs` cache needs recomputation.
    fn evict_observation(
        &mut self,
        obs: &RoiObservation,
        evicted_seq: u64,
        extra_variants: &[String],
    ) -> bool {
        self.total_obs = self.total_obs.saturating_sub(1);
        let Some(bucket) = self.buckets.get_mut(&obs.raw_count) else {
            return false;
        };
        if bucket.freq <= 1 {
            self.buckets.remove(&obs.raw_count);
            return false;
        }
        bucket.freq -= 1;
        bucket.conf_sum -= obs.conf_sum;
        for (k, &w) in &obs.variant_counts_weighted {
            if let Some(idx) = known_variant_idx(k) {
                bucket.weighted_present[idx] = bucket.weighted_present[idx].saturating_sub(1);
                if bucket.weighted_present[idx] == 0 {
                    bucket.weighted_sums[idx] = 0.0;
                } else {
                    bucket.weighted_sums[idx] -= w;
                }
            } else if let Some(extra_idx) = find_extra_variant(extra_variants, k)
                && let Some(pos) = bucket
                    .extra_weighted
                    .iter()
                    .position(|(i, _, _)| *i == extra_idx)
            {
                let entry = &mut bucket.extra_weighted[pos];
                entry.1 = entry.1.saturating_sub(1);
                if entry.1 == 0 {
                    bucket.extra_weighted.swap_remove(pos);
                } else {
                    entry.2 -= w;
                }
            }
        }
        if obs.variant_counts.get("blue_200").copied().unwrap_or(0) >= 3 {
            bucket.b200_strong_frames = bucket.b200_strong_frames.saturating_sub(1);
        }

        bucket
            .best_obs_by_variant
            .iter()
            .any(|slot| slot.is_some_and(|e| e.seq == evicted_seq))
            || bucket.best_obs_zero.is_some_and(|e| e.seq == evicted_seq)
            || bucket
                .extra_best_obs
                .iter()
                .any(|(_, e)| e.seq == evicted_seq)
    }

    fn recompute_bucket_best_obs(
        &mut self,
        raw_count: i64,
        obs_deque: &VecDeque<RoiObservation>,
        base_seq: u64,
        filter_axis: Option<MotionAxis>,
        extra_variants: &mut Vec<String>,
    ) {
        let Some(bucket) = self.buckets.get_mut(&raw_count) else {
            return;
        };
        bucket.best_obs_by_variant = [None; KNOWN_VARIANT_COUNT];
        bucket.best_obs_zero = None;
        bucket.extra_best_obs.clear();
        for (i, obs) in obs_deque.iter().enumerate() {
            if obs.raw_count != raw_count {
                continue;
            }
            if let Some(axis) = filter_axis
                && !axis.is_in_core(obs)
            {
                continue;
            }
            bucket.update_best_entries(obs, base_seq + i as u64, extra_variants);
        }
    }

    fn zero_float_sums(&mut self) {
        for bucket in self.buckets.values_mut() {
            bucket.conf_sum = 0.0;
            bucket.weighted_sums = [0.0; KNOWN_VARIANT_COUNT];
            for (_, _, sum) in &mut bucket.extra_weighted {
                *sum = 0.0;
            }
        }
    }

    fn add_float_sums(&mut self, obs: &RoiObservation, extra_variants: &[String]) {
        let Some(bucket) = self.buckets.get_mut(&obs.raw_count) else {
            return;
        };
        bucket.conf_sum += obs.conf_sum;
        for (k, &w) in &obs.variant_counts_weighted {
            if let Some(idx) = known_variant_idx(k) {
                bucket.weighted_sums[idx] += w;
            } else if let Some(extra_idx) = find_extra_variant(extra_variants, k)
                && let Some((_, _, sum)) = bucket
                    .extra_weighted
                    .iter_mut()
                    .find(|(i, _, _)| *i == extra_idx)
            {
                *sum += w;
            }
        }
    }
}

#[derive(Debug, Clone)]
struct RoiConsensusAccumulator {
    all: BucketTable,
    core: BucketTable,
    extra_variants: Vec<String>,
    next_seq: u64,
    evictions_since_resync: u32,
    synced_axis: MotionAxis,
    synced_stamp: (u64, u64),
}

impl RoiConsensusAccumulator {
    fn new() -> Self {
        Self {
            all: BucketTable::default(),
            core: BucketTable::default(),
            extra_variants: Vec::new(),
            next_seq: 0,
            evictions_since_resync: 0,
            synced_axis: MotionAxis::Auto,
            synced_stamp: (0, 0),
        }
    }

    fn clear(&mut self, axis: MotionAxis, ring: &RoiObservationRing) {
        self.all.clear();
        self.core.clear();
        self.extra_variants.clear();
        self.next_seq = 0;
        self.evictions_since_resync = 0;
        self.synced_axis = axis;
        self.synced_stamp = ring.sync_stamp();
    }

    #[inline]
    fn is_synced(&self, obs: &RoiObservationRing, axis: MotionAxis) -> bool {
        self.synced_axis == axis && self.synced_stamp == obs.sync_stamp()
    }

    #[inline]
    fn update_sync_meta(&mut self, obs: &RoiObservationRing, axis: MotionAxis) {
        self.synced_axis = axis;
        self.synced_stamp = obs.sync_stamp();
    }

    fn from_observations(obs_deque: &RoiObservationRing, axis: MotionAxis) -> Self {
        let mut acc = Self::new();
        for (i, obs) in obs_deque.iter().enumerate() {
            let seq = i as u64;
            acc.all.add_observation(obs, seq, &mut acc.extra_variants);
            if axis != MotionAxis::Auto && axis.is_in_core(obs) {
                acc.core.add_observation(obs, seq, &mut acc.extra_variants);
            }
        }
        acc.next_seq = obs_deque.len() as u64;
        acc.update_sync_meta(obs_deque, axis);
        acc
    }

    fn push_observation(
        &mut self,
        obs_deque: &mut RoiObservationRing,
        new_obs: RoiObservation,
        axis: MotionAxis,
    ) {
        if !self.is_synced(obs_deque, axis) {
            *self = Self::from_observations(obs_deque, axis);
        }

        if obs_deque.len() >= ROI_RING_CAPACITY
            && let Some(evicted) = obs_deque.inner.pop_front()
        {
            let evicted_seq = self.next_seq.saturating_sub(ROI_RING_CAPACITY as u64);
            let base_seq = evicted_seq + 1;
            if self
                .all
                .evict_observation(&evicted, evicted_seq, &self.extra_variants)
            {
                self.all.recompute_bucket_best_obs(
                    evicted.raw_count,
                    &obs_deque.inner,
                    base_seq,
                    None,
                    &mut self.extra_variants,
                );
            }
            if axis != MotionAxis::Auto
                && axis.is_in_core(&evicted)
                && self
                    .core
                    .evict_observation(&evicted, evicted_seq, &self.extra_variants)
            {
                self.core.recompute_bucket_best_obs(
                    evicted.raw_count,
                    &obs_deque.inner,
                    base_seq,
                    Some(axis),
                    &mut self.extra_variants,
                );
            }
            self.evictions_since_resync += 1;
        }

        let seq = self.next_seq;
        self.next_seq += 1;
        self.all
            .add_observation(&new_obs, seq, &mut self.extra_variants);
        if axis != MotionAxis::Auto && axis.is_in_core(&new_obs) {
            self.core
                .add_observation(&new_obs, seq, &mut self.extra_variants);
        }
        obs_deque.inner.push_back(new_obs);

        if self.evictions_since_resync >= FLOAT_RESYNC_INTERVAL {
            self.resync_float_sums(obs_deque, axis);
        }

        self.update_sync_meta(obs_deque, axis);
    }

    fn resync_float_sums(&mut self, obs_deque: &VecDeque<RoiObservation>, axis: MotionAxis) {
        self.evictions_since_resync = 0;
        self.all.zero_float_sums();
        if axis != MotionAxis::Auto {
            self.core.zero_float_sums();
        }
        for obs in obs_deque {
            self.all.add_float_sums(obs, &self.extra_variants);
            if axis != MotionAxis::Auto && axis.is_in_core(obs) {
                self.core.add_float_sums(obs, &self.extra_variants);
            }
        }
    }
}

fn median_from_upper_buckets(
    buckets: &BTreeMap<i64, CountBucket>,
    min_val: f64,
    total_count: usize,
) -> f64 {
    if total_count == 0 {
        return 0.0;
    }
    let target_hi = total_count / 2;
    let target_lo = if total_count % 2 == 1 {
        target_hi
    } else {
        target_hi - 1
    };
    let mut cum = 0usize;
    let mut val_lo = 0.0f64;
    let mut got_lo = false;
    for (&cnt, b) in buckets {
        if (cnt as f64) < min_val {
            continue;
        }
        cum += b.freq;
        if !got_lo && cum > target_lo {
            val_lo = cnt as f64;
            got_lo = true;
        }
        if cum > target_hi {
            let val_hi = cnt as f64;
            return if total_count % 2 == 1 {
                val_hi
            } else {
                0.5 * (val_lo + val_hi)
            };
        }
    }
    val_lo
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

pub type LockedAndDomHints = (Vec<[i32; 4]>, BTreeMap<(i32, i32), String>);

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
    pub roi_observations: RoiObservationRing,
    pub entry_center: Option<(f64, f64)>,
    pub frames_seen: i64,
    pub frames_in_roi: i64,
    pub consecutive_roi_frames: i64,
    pub max_consecutive_roi_frames: i64,
    pub frames_since_seen: i64,
    pub in_roi: bool,
    pub entered_center_gate: bool,
    pub is_stable_locked: bool,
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
    consensus_acc: RoiConsensusAccumulator,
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
            roi_variant_history: VecDeque::new(),
            roi_observations: RoiObservationRing::with_capacity(300),
            entry_center: Some(center),
            frames_seen: 1,
            frames_in_roi: 0,
            consecutive_roi_frames: 0,
            max_consecutive_roi_frames: 0,
            frames_since_seen: 0,
            in_roi: false,
            entered_center_gate: false,
            is_stable_locked: false,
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
            consensus_acc: RoiConsensusAccumulator::new(),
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
    vals.sort_unstable_by(|a, b| a.total_cmp(b));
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
    pub is_stable_locked: bool,
    pub is_passed_locked: bool,
    pub max_consecutive_roi_frames: i64,
    pub locked_result: Option<LockedResult>,
    pub was_stall: bool,
}

#[derive(Default)]
struct RegulatorScratch {
    track_ids: Vec<i64>,
    track_boxes: Vec<([i32; 4], [i32; 4])>,
    cost_mat: Vec<f64>,
    pairs: Vec<(usize, usize)>,
    crate_to_tid: Vec<Option<i64>>,
    matched_cols: Vec<bool>,
    hungarian: HungarianWorkspace,
    ref_sort: Vec<f64>,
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
    last_img_dims: Option<(usize, usize)>,
    roi_span_reject_streak: usize,
    scratch: RegulatorScratch,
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
            last_img_dims: None,
            roi_span_reject_streak: 0,
            scratch: RegulatorScratch::default(),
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
        self.last_img_dims = None;
        self.roi_span_reject_streak = 0;
    }

    /// Preserve bounded logged occupancy across live camera stalls/reconnects while
    /// discarding transient unlogged tracks and keeping monotonic track IDs.
    pub fn on_camera_reconnect_or_stall(
        &mut self,
        img_w: usize,
        img_h: usize,
        belt_direction: &str,
    ) {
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
            is_stable_locked: tr.is_stable_locked,
            is_passed_locked: tr.is_passed_locked,
            max_consecutive_roi_frames: tr.max_consecutive_roi_frames,
            locked_result: tr.locked_result.clone(),
            was_stall,
        }
    }

    pub fn get_reference_crate_size(&self) -> (Option<f64>, Option<f64>) {
        (self.ref_crate_w, self.ref_crate_h)
    }

    pub fn get_predicted_crate_centers(&self) -> Vec<(i64, (f64, f64))> {
        let mut out = Vec::with_capacity(self.tracks.len());
        self.fill_predicted_crate_centers(&mut out);
        out
    }

    pub fn fill_predicted_crate_centers(&self, out: &mut Vec<(i64, (f64, f64))>) {
        out.clear();
        for (&tid, tr) in &self.tracks {
            let c = if let Some(kf) = &tr.kf {
                let b = kf.get_bbox();
                ((b[0] + b[2]) as f64 / 2.0, (b[1] + b[3]) as f64 / 2.0)
            } else {
                tr.center
            };
            out.push((tid, c));
        }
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

    pub fn get_locked_and_dom_hints(&self) -> LockedAndDomHints {
        let mut locked = Vec::new();
        let mut hints = BTreeMap::new();
        for tr in self.tracks.values() {
            if tr.frames_since_seen > 2 {
                continue;
            }
            let b = tr.kf.as_ref().map(|k| k.get_bbox()).unwrap_or(tr.bbox);
            let cx = ((b[0] + b[2]) as f64 * 0.5) as i32;
            let cy = ((b[1] + b[3]) as f64 * 0.5) as i32;
            if tr.is_passed_locked || tr.is_logged {
                locked.push(b);
            }
            if let Some(lr) = &tr.locked_result
                && lr.dominant_id != "none"
                && lr.dominant_id != "empty_crate"
            {
                hints.insert((cx, cy), lr.dominant_id.clone());
            } else if !tr.roi_observations.is_empty() {
                let mut agg_known = [0.0f64; KNOWN_VARIANT_COUNT];
                let mut present_known = [false; KNOWN_VARIANT_COUNT];
                let mut agg_extra: BTreeMap<&str, f64> = BTreeMap::new();
                let start = tr.roi_observations.len().saturating_sub(5);
                for obs in tr.roi_observations.iter().skip(start) {
                    for (k, &v) in &obs.variant_counts_weighted {
                        if let Some(idx) = known_variant_idx(k) {
                            agg_known[idx] += v;
                            present_known[idx] = true;
                        } else {
                            *agg_extra.entry(k.as_str()).or_insert(0.0) += v;
                        }
                    }
                }
                let mut best: Option<(&str, f64)> = None;
                for &idx in &KNOWN_VARIANT_LEX_ORDER {
                    if present_known[idx] {
                        let name = PACKET_VARIANT_IDS[idx];
                        let val = agg_known[idx];
                        let replace = best.is_none_or(|(bn, bv)| {
                            val.total_cmp(&bv).then_with(|| name.cmp(bn)).is_gt()
                        });
                        if replace {
                            best = Some((name, val));
                        }
                    }
                }
                for (name, val) in agg_extra {
                    let replace = best.is_none_or(|(bn, bv)| {
                        val.total_cmp(&bv).then_with(|| name.cmp(bn)).is_gt()
                    });
                    if replace {
                        best = Some((name, val));
                    }
                }
                if let Some((best_name, _)) = best {
                    hints.insert((cx, cy), best_name.to_string());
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
                tr.is_stable_locked = false;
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

        let axis = MotionAxis::from_str(&self.motion_axis);
        if track.consensus_acc.is_synced(&track.roi_observations, axis) {
            Self::evaluate_consensus_from_acc(
                &track.consensus_acc,
                &track.roi_observations,
                track.raw_optical_packets,
                axis,
                fallback_dom_id,
                error_correction,
            )
        } else {
            let temp_acc =
                RoiConsensusAccumulator::from_observations(&track.roi_observations, axis);
            Self::evaluate_consensus_from_acc(
                &temp_acc,
                &track.roi_observations,
                track.raw_optical_packets,
                axis,
                fallback_dom_id,
                error_correction,
            )
        }
    }

    fn evaluate_consensus_from_acc(
        acc: &RoiConsensusAccumulator,
        roi_observations: &VecDeque<RoiObservation>,
        track_raw_optical_packets: i64,
        axis: MotionAxis,
        fallback_dom_id: &str,
        error_correction: bool,
    ) -> ConsensusResult {
        let target_table = if axis != MotionAxis::Auto && acc.core.total_obs >= 4 {
            &acc.core
        } else {
            &acc.all
        };

        let n_obs = target_table.total_obs;
        let min_sustain = if n_obs >= 5 {
            3
        } else if n_obs >= 2 {
            2
        } else {
            1
        };

        let min_raw = target_table.buckets.keys().next().copied().unwrap_or(0);
        let max_raw = target_table
            .buckets
            .keys()
            .next_back()
            .copied()
            .unwrap_or(0);

        let clean_min_threshold: Option<f64> = if max_raw >= 16 {
            let upper_cut = max_raw as f64 * 0.65;
            let upper_len: usize = target_table
                .buckets
                .iter()
                .filter(|&(&c, _)| (c as f64) >= upper_cut)
                .map(|(_, b)| b.freq)
                .sum();
            if upper_len >= min_sustain {
                let upper_med =
                    median_from_upper_buckets(&target_table.buckets, upper_cut, upper_len);
                let low_cut = 0.55 * upper_med;
                if (min_raw as f64) < low_cut
                    && target_table.buckets.keys().any(|&c| (c as f64) >= low_cut)
                {
                    Some(low_cut)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let is_clean_bucket =
            |cnt: i64| -> bool { clean_min_threshold.is_none_or(|cut| (cnt as f64) >= cut) };

        let n_clean: usize = if clean_min_threshold.is_none() {
            n_obs
        } else {
            target_table
                .buckets
                .iter()
                .filter(|&(&c, _)| is_clean_bucket(c))
                .map(|(_, b)| b.freq)
                .sum()
        };

        let sustain_req = if n_clean >= 5 {
            3usize.max((0.12 * n_clean as f64).round_ties_even() as usize)
        } else if n_clean >= 2 {
            2
        } else {
            1
        };

        let mode_pkts = target_table
            .buckets
            .iter()
            .filter(|&(&c, _)| is_clean_bucket(c))
            .max_by(|&(&c1, b1), &(&c2, b2)| {
                b1.freq
                    .cmp(&b2.freq)
                    .then_with(|| b1.conf_sum.total_cmp(&b2.conf_sum))
                    .then_with(|| c1.cmp(&c2))
            })
            .map(|(&c, _)| c)
            .unwrap_or(0);

        let mut stabilized_pkts = target_table
            .buckets
            .iter()
            .filter(|&(&c, b)| is_clean_bucket(c) && b.freq >= sustain_req)
            .map(|(&cnt, _)| cnt)
            .max()
            .unwrap_or(mode_pkts);

        let fallback_clean = if fallback_dom_id != "none" {
            fallback_dom_id
        } else {
            "blue_500"
        };

        // Summarize weighted variants for a given packet count without allocating or cloning Strings.
        let summarize_variants = |pkts: i64| -> (&str, f64, f64) {
            if is_clean_bucket(pkts)
                && let Some(bucket) = target_table.buckets.get(&pkts)
            {
                let mut best: Option<(&str, f64)> = None;
                let mut total_weight = 0.0f64;
                for &idx in &KNOWN_VARIANT_LEX_ORDER {
                    if bucket.weighted_present[idx] > 0 {
                        let name = PACKET_VARIANT_IDS[idx];
                        let w = bucket.weighted_sums[idx];
                        total_weight += w;
                        if best.is_none_or(|(bn, bw)| {
                            w.total_cmp(&bw).then_with(|| name.cmp(bn)).is_gt()
                        }) {
                            best = Some((name, w));
                        }
                    }
                }
                if !bucket.extra_weighted.is_empty() {
                    for &(extra_idx, present, w) in &bucket.extra_weighted {
                        if present > 0 {
                            let name = acc.extra_variants[extra_idx].as_str();
                            total_weight += w;
                            if best.is_none_or(|(bn, bw)| {
                                w.total_cmp(&bw).then_with(|| name.cmp(bn)).is_gt()
                            }) {
                                best = Some((name, w));
                            }
                        }
                    }
                }
                let b200_weight = if bucket.weighted_present[BLUE_200_IDX] > 0 {
                    bucket.weighted_sums[BLUE_200_IDX]
                } else {
                    0.0
                };
                let dom = best.map(|(n, _)| n).unwrap_or(fallback_clean);
                return (dom, total_weight, b200_weight);
            }

            // Fallback: aggregate across all clean buckets.
            let mut known_sums = [0.0f64; KNOWN_VARIANT_COUNT];
            let mut known_present = [false; KNOWN_VARIANT_COUNT];
            let mut extra_sums: Vec<(usize, f64)> = Vec::new();
            for (&c, b) in &target_table.buckets {
                if !is_clean_bucket(c) {
                    continue;
                }
                for i in 0..KNOWN_VARIANT_COUNT {
                    if b.weighted_present[i] > 0 {
                        known_sums[i] += b.weighted_sums[i];
                        known_present[i] = true;
                    }
                }
                for &(extra_idx, present, w) in &b.extra_weighted {
                    if present > 0 {
                        if let Some((_, sum)) = extra_sums.iter_mut().find(|(i, _)| *i == extra_idx)
                        {
                            *sum += w;
                        } else {
                            extra_sums.push((extra_idx, w));
                        }
                    }
                }
            }
            let mut best: Option<(&str, f64)> = None;
            let mut total_weight = 0.0f64;
            for &idx in &KNOWN_VARIANT_LEX_ORDER {
                if known_present[idx] {
                    let name = PACKET_VARIANT_IDS[idx];
                    let w = known_sums[idx];
                    total_weight += w;
                    if best
                        .is_none_or(|(bn, bw)| w.total_cmp(&bw).then_with(|| name.cmp(bn)).is_gt())
                    {
                        best = Some((name, w));
                    }
                }
            }
            for (extra_idx, w) in extra_sums {
                let name = acc.extra_variants[extra_idx].as_str();
                total_weight += w;
                if best.is_none_or(|(bn, bw)| w.total_cmp(&bw).then_with(|| name.cmp(bn)).is_gt()) {
                    best = Some((name, w));
                }
            }
            let b200_weight = if known_present[BLUE_200_IDX] {
                known_sums[BLUE_200_IDX]
            } else {
                0.0
            };
            let dom = best.map(|(n, _)| n).unwrap_or(fallback_clean);
            (dom, total_weight, b200_weight)
        };

        let (mut weighted_dom, mut total_weight, mut b200_weight) =
            summarize_variants(stabilized_pkts);

        let expected_cap = expected_crate_pkts(weighted_dom);
        if weighted_dom != "blue_200" && stabilized_pkts > expected_cap {
            let overfill_req = if n_clean >= 6 {
                (sustain_req + 1).max((0.42 * n_clean as f64).ceil() as usize)
            } else if n_clean >= 5 {
                (sustain_req + 1).max((0.25 * n_clean as f64).round_ties_even() as usize)
            } else {
                sustain_req
            };
            let exp_freq = if is_clean_bucket(expected_cap) {
                target_table
                    .buckets
                    .get(&expected_cap)
                    .map(|b| b.freq)
                    .unwrap_or(0)
            } else {
                0
            };
            let cur_freq = if is_clean_bucket(stabilized_pkts) {
                target_table
                    .buckets
                    .get(&stabilized_pkts)
                    .map(|b| b.freq)
                    .unwrap_or(0)
            } else {
                0
            };
            if cur_freq < overfill_req || (n_clean >= 6 && cur_freq <= exp_freq) {
                stabilized_pkts = target_table
                    .buckets
                    .iter()
                    .filter(|&(&cnt, b)| {
                        is_clean_bucket(cnt)
                            && b.freq >= overfill_req
                            && (cnt <= expected_cap || b.freq > exp_freq || n_clean < 6)
                    })
                    .map(|(&cnt, _)| cnt)
                    .max()
                    .unwrap_or(mode_pkts);
                (weighted_dom, total_weight, b200_weight) = summarize_variants(stabilized_pkts);
            }
        }

        let b200_share = if total_weight > 0.0 {
            b200_weight / total_weight
        } else {
            0.0
        };
        let b200_strong_frames: usize = target_table
            .buckets
            .iter()
            .filter(|&(&c, _)| is_clean_bucket(c))
            .map(|(_, b)| b.b200_strong_frames)
            .sum();
        let b200_min_frames = if n_clean >= 3 { 2 } else { 1 };

        let dom_id = if stabilized_pkts > 0
            && (weighted_dom == "blue_200"
                || (b200_share >= 0.40 && b200_strong_frames >= b200_min_frames))
        {
            "blue_200".to_string()
        } else if stabilized_pkts == 0 {
            "empty_crate".to_string()
        } else {
            weighted_dom.to_string()
        };

        let (verif_pkts, exp_pkts, is_comp, overlap_note, v_counts_locked) =
            if dom_id == "empty_crate" {
                (0, 24, false, "Empty Container".to_string(), BTreeMap::new())
            } else {
                let best_entry = if is_clean_bucket(stabilized_pkts)
                    && let Some(bucket) = target_table.buckets.get(&stabilized_pkts)
                {
                    bucket.best_obs_for(&dom_id, &acc.extra_variants)
                } else {
                    let mut best: Option<BestObsEntry> = None;
                    for (&c, b) in &target_table.buckets {
                        if !is_clean_bucket(c) {
                            continue;
                        }
                        if let Some(cand) = b.best_obs_for(&dom_id, &acc.extra_variants) {
                            update_best_obs(&mut best, cand);
                        }
                    }
                    best
                }
                .expect("non-empty score_pool");

                let base_seq = acc.next_seq - roi_observations.len() as u64;
                let best_idx = (best_entry.seq - base_seq) as usize;
                let best_obs = &roi_observations[best_idx];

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

        let support_count = if is_clean_bucket(stabilized_pkts) {
            target_table
                .buckets
                .get(&stabilized_pkts)
                .map(|b| b.freq)
                .unwrap_or(1)
        } else {
            1
        };
        let reg_conf = (roi_observations.len() as f64 / 6.0)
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
                track_raw_optical_packets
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

    pub fn is_track_qualified_for_exit(
        &self,
        track: &CrateTrackRecord,
        min_clean_frames: i64,
    ) -> bool {
        !track.is_logged
            && (track.entered_center_gate || track.is_passed_locked)
            && (track.is_passed_locked
                || (track.is_stable_locked && track.max_consecutive_roi_frames >= min_clean_frames))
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
            dominant_id: lr
                .map(|l| l.dominant_id.clone())
                .unwrap_or_else(|| "blue_500".to_string()),
            raw_optical_packets: lr
                .map(|l| l.raw_optical_packets)
                .unwrap_or(track.raw_optical_packets),
            temporal_smoothed_packets: lr
                .map(|l| l.temporal_smoothed_packets)
                .unwrap_or(track.temporal_smoothed_packets),
            verified_packets: lr
                .map(|l| l.verified_packets)
                .unwrap_or(track.verified_packets),
            expected_packets: lr
                .map(|l| l.expected_packets)
                .unwrap_or(track.expected_packets),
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
        if img_w < 2 || img_h < 2 {
            return Vec::new();
        }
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

        let is_full_frame = Self::is_full_frame_bbox(bbox, img_w, img_h, is_explicit_box);
        if is_full_frame {
            let in_band = cx >= 0.15 * fw && cx <= 0.85 * fw && cy >= 0.15 * fh && cy <= 0.85 * fh;
            return (in_band, false);
        }
        let is_clipped = clipped_x || clipped_y;
        let in_band = cx >= roi_margin * fw
            && cx <= (1.0 - roi_margin) * fw
            && cy >= roi_margin * fh
            && cy <= (1.0 - roi_margin) * fh;
        let min_span_ok = is_explicit_box || (bw >= 0.25 * fw && bh >= 0.25 * fh);
        (in_band && !is_clipped && min_span_ok, is_clipped)
    }

    fn is_full_frame_bbox(
        bbox: [i32; 4],
        img_w: usize,
        img_h: usize,
        is_explicit_box: bool,
    ) -> bool {
        if !is_explicit_box || img_w == 0 || img_h == 0 {
            return false;
        }
        let bw = (bbox[2] - bbox[0]).max(1) as f64;
        let bh = (bbox[3] - bbox[1]).max(1) as f64;
        bw >= 0.72 * img_w as f64 && bh >= 0.72 * img_h as f64
    }

    fn is_in_physical_center_band(
        &self,
        cx: f64,
        cy: f64,
        bbox: [i32; 4],
        is_explicit_box: bool,
        img_w: usize,
        img_h: usize,
    ) -> bool {
        let fw = img_w as f64;
        let fh = img_h as f64;
        if self.motion_axis == "horizontal" {
            cx >= 0.26 * fw && cx <= 0.68 * fw
        } else if self.motion_axis == "vertical" {
            cy >= 0.26 * fh && cy <= 0.68 * fh
        } else {
            Self::is_full_frame_bbox(bbox, img_w, img_h, is_explicit_box)
                || (cx >= 0.26 * fw && cx <= 0.68 * fw && cy >= 0.26 * fh && cy <= 0.68 * fh)
        }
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
        if !(0.50..=1.75).contains(&aspect) || bw < 0.22 * fw || bw > 0.58 * fw || bh > 0.68 * fh {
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
        let xa = a[0].max(b[0]) as i64;
        let ya = a[1].max(b[1]) as i64;
        let xb = a[2].min(b[2]) as i64;
        let yb = a[3].min(b[3]) as i64;
        let inter = (xb - xa).max(0) * (yb - ya).max(0);
        let area_a =
            ((a[2] as i64 - a[0] as i64).max(0) * (a[3] as i64 - a[1] as i64).max(0)).max(1);
        let area_b =
            ((b[2] as i64 - b[0] as i64).max(0) * (b[3] as i64 - b[1] as i64).max(0)).max(1);
        let union = (area_a + area_b - inter).max(1);
        inter as f64 / union as f64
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
        if img_w < 2 || img_h < 2 {
            return (Vec::new(), Vec::new());
        }
        if let Some((prev_w, prev_h)) = self.last_img_dims
            && (prev_w, prev_h) != (img_w, img_h)
        {
            self.on_camera_reconnect_or_stall(prev_w, prev_h, "auto");
            self.ref_w_samples.clear();
            self.ref_h_samples.clear();
            self.ref_crate_w = None;
            self.ref_crate_h = None;
            self.roi_span_reject_streak = 0;
        }
        self.last_img_dims = Some((img_w, img_h));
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

        // Step 1: Kalman predict all active tracks into reusable contiguous scratch buffers.
        self.scratch.track_ids.clear();
        self.scratch.track_boxes.clear();
        for (&tid, tr) in &mut self.tracks {
            let pred = if let Some(kf) = &mut tr.kf {
                kf.predict()
            } else {
                tr.bbox
            };
            self.scratch.track_ids.push(tid);
            self.scratch.track_boxes.push((pred, tr.bbox));
        }

        // Step 2: Exact Hungarian matching with zero per-frame matrix/map allocations.
        let n_crates = segmented_crates.len();
        let n_tracks = self.scratch.track_ids.len();
        self.scratch.crate_to_tid.clear();
        self.scratch.crate_to_tid.resize(n_crates, None);
        self.scratch.matched_cols.clear();
        self.scratch.matched_cols.resize(n_tracks, false);

        if n_crates > 0 && n_tracks > 0 {
            self.scratch.cost_mat.clear();
            self.scratch.cost_mat.resize(n_crates * n_tracks, 1e6);

            for (c_idx, cr) in segmented_crates.iter().enumerate() {
                let c_box = cr.bbox;
                let (cx, cy) = cr.center;
                if !cx.is_finite()
                    || !cy.is_finite()
                    || c_box[2] <= c_box[0]
                    || c_box[3] <= c_box[1]
                {
                    continue;
                }
                let c_diag = ((c_box[2] as f64 - c_box[0] as f64)
                    .hypot(c_box[3] as f64 - c_box[1] as f64))
                .max(40.0);
                if !c_diag.is_finite() {
                    continue;
                }

                let row_off = c_idx * n_tracks;
                for (t_col, &(pred_box, tr_bbox)) in self.scratch.track_boxes.iter().enumerate() {
                    let pred_cx = (pred_box[0] as f64 + pred_box[2] as f64) * 0.5;
                    let pred_cy = (pred_box[1] as f64 + pred_box[3] as f64) * 0.5;

                    let iou =
                        Self::compute_iou(c_box, pred_box).max(Self::compute_iou(c_box, tr_bbox));
                    let dist = (cx - pred_cx).hypot(cy - pred_cy);
                    let norm_dist = dist / c_diag;
                    if iou.is_finite()
                        && norm_dist.is_finite()
                        && (iou >= self.iou_thresh || norm_dist <= 0.45)
                    {
                        let cost = (1.0 - iou) + 0.5 * norm_dist.min(1.0);
                        if cost.is_finite() {
                            self.scratch.cost_mat[row_off + t_col] = cost;
                        }
                    }
                }
            }

            if try_linear_sum_assignment_with_scratch(
                n_crates,
                n_tracks,
                &self.scratch.cost_mat,
                &mut self.scratch.hungarian,
                &mut self.scratch.pairs,
            )
            .is_ok()
            {
                for &(r, c) in &self.scratch.pairs {
                    if self.scratch.cost_mat[r * n_tracks + c] < 1e5 {
                        self.scratch.matched_cols[c] = true;
                        self.scratch.crate_to_tid[r] = Some(self.scratch.track_ids[c]);
                    }
                }
            }
        }

        let mut displacements = Vec::with_capacity(n_crates);
        let mut vectors = Vec::with_capacity(n_crates);

        for (c_idx, cr) in segmented_crates.iter_mut().enumerate() {
            let c_box = cr.bbox;
            let (cx, cy) = cr.center;

            let tid = if let Some(matched_tid) = self.scratch.crate_to_tid[c_idx] {
                let tr = self.tracks.get_mut(&matched_tid).unwrap();
                let gap = (tr.frames_since_seen + 1).max(1) as f64;
                let raw_dx = if cx.is_finite() && tr.center.0.is_finite() {
                    (cx - tr.center.0) / gap
                } else {
                    0.0
                };
                let raw_dy = if cy.is_finite() && tr.center.1.is_finite() {
                    (cy - tr.center.1) / gap
                } else {
                    0.0
                };
                let disp = raw_dx.hypot(raw_dy);
                if disp.is_finite() {
                    displacements.push(disp);
                    vectors.push((raw_dx, raw_dy));
                }

                if c_box[2] > c_box[0] && c_box[3] > c_box[1] {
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
                                if self.axis_votes.len() >= 25
                                    && mean_vy >= mean_vx * 2.2
                                    && mean_vy >= 2.5
                                {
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
                        let distinct_origin = (entry_c.0 - occ.center.0)
                            .hypot(entry_c.1 - occ.center.1)
                            >= 0.45 * diag_c;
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
                    new_tr.is_stable_locked = occ.is_stable_locked;
                    new_tr.is_passed_locked = occ.is_passed_locked;
                    new_tr.max_consecutive_roi_frames = occ.max_consecutive_roi_frames;
                    new_tr.locked_result = occ.locked_result;
                    new_tr.entry_center = Some(occ.entry_center);
                    new_tr.velocity = occ.velocity;
                }
                self.tracks.insert(new_tid, new_tr);
                new_tid
            };

            let roi_box = cr.raw_bbox;
            let (in_roi, is_clipped) =
                self.is_crate_in_roi(roi_box, img_w, img_h, cr.is_explicit_box, roi_margin);

            let raw_pkt_count = cr.total_optical_packets;
            let in_center_band_for_crate =
                self.is_in_physical_center_band(cx, cy, roi_box, cr.is_explicit_box, img_w, img_h);

            // Pre-compute consensus if needed (borrow checker separation).
            // Once pass-locked with a locked_result, skip redundant weighted_variant clones.
            {
                let current_axis = MotionAxis::from_str(&self.motion_axis);
                let tr = self.tracks.get_mut(&tid).unwrap();
                tr.in_roi = in_roi;
                tr.is_edge_clipped = is_clipped;
                push_bounded(&mut tr.raw_history, raw_pkt_count, 15);
                tr.raw_optical_packets = raw_pkt_count;

                let is_locked_complete = tr.is_passed_locked && tr.locked_result.is_some();
                if in_roi {
                    tr.frames_in_roi += 1;
                    tr.consecutive_roi_frames += 1;
                    tr.max_consecutive_roi_frames =
                        tr.max_consecutive_roi_frames.max(tr.consecutive_roi_frames);
                    if !is_locked_complete {
                        let weighted_variants: BTreeMap<String, f64> =
                            if !cr.weighted_variants.is_empty() {
                                cr.weighted_variants.clone()
                            } else {
                                cr.variant_counts
                                    .iter()
                                    .map(|(k, &v)| (k.clone(), v as f64))
                                    .collect()
                            };
                        if tr.roi_observations.is_empty() {
                            push_bounded(&mut tr.variant_history, weighted_variants.clone(), 15);
                        }
                        push_bounded(&mut tr.roi_history, raw_pkt_count, ROI_RING_CAPACITY);
                        let conf_sum = weighted_variants.values().sum();
                        let obs = RoiObservation {
                            raw_count: raw_pkt_count,
                            variant_counts_weighted: weighted_variants,
                            variant_counts: cr.variant_counts.clone(),
                            cx_norm: cx / (img_w.max(1) as f64),
                            cy_norm: cy / (img_h.max(1) as f64),
                            conf_sum,
                        };
                        tr.consensus_acc.push_observation(
                            &mut tr.roi_observations,
                            obs,
                            current_axis,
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
                            self.scratch.ref_sort.clear();
                            self.scratch
                                .ref_sort
                                .extend(self.ref_w_samples.iter().copied());
                            self.ref_crate_w = Some(median_f64(&mut self.scratch.ref_sort));
                            self.scratch.ref_sort.clear();
                            self.scratch
                                .ref_sort
                                .extend(self.ref_h_samples.iter().copied());
                            self.ref_crate_h = Some(median_f64(&mut self.scratch.ref_sort));
                        }
                    }
                    self.roi_span_reject_streak = 0;
                    // Only geometry may establish center-gate entry.
                    if in_center_band_for_crate && tr.consecutive_roi_frames >= 3 {
                        tr.entered_center_gate = true;
                    }
                } else {
                    if !is_locked_complete && tr.roi_observations.is_empty() {
                        let weighted_variants: BTreeMap<String, f64> =
                            if !cr.weighted_variants.is_empty() {
                                cr.weighted_variants.clone()
                            } else {
                                cr.variant_counts
                                    .iter()
                                    .map(|(k, &v)| (k.clone(), v as f64))
                                    .collect()
                            };
                        push_bounded(&mut tr.variant_history, weighted_variants, 15);
                    }
                    tr.consecutive_roi_frames = 0;
                    if !tr.entered_center_gate && !tr.is_passed_locked {
                        tr.frames_in_roi = 0;
                        tr.max_consecutive_roi_frames = 0;
                        tr.is_stable_locked = false;
                        tr.roi_history.clear();
                        tr.roi_variant_history.clear();
                        tr.roi_observations.clear();
                        tr.consensus_acc.clear(current_axis, &tr.roi_observations);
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
                let lr = tr.locked_result.as_ref().unwrap();
                if is_strict_pass_lock {
                    tr.raw_optical_packets = lr.raw_optical_packets;
                }
                tr.temporal_smoothed_packets = lr.temporal_smoothed_packets;
                tr.verified_packets = lr.verified_packets;
                tr.expected_packets = lr.expected_packets;
                tr.is_compensated = lr.is_compensated;
                tr.compensation_type.clone_from(&lr.compensation_type);
                tr.regulation_note.clone_from(&lr.regulation_note);
                tr.regulation_confidence = lr.regulation_confidence;
                cr.is_scanning = false;
                if cr.dominant_id != lr.dominant_id {
                    cr.dominant_id.clone_from(&lr.dominant_id);
                }
                if cr.variant_counts != lr.variant_counts {
                    cr.variant_counts.clone_from(&lr.variant_counts);
                }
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
                if tr.regulation_note != consensus.regulation_note {
                    tr.regulation_note.clone_from(&consensus.regulation_note);
                }
                tr.regulation_confidence = consensus.regulation_confidence;
                if tr.compensation_type != consensus.compensation_type {
                    tr.compensation_type
                        .clone_from(&consensus.compensation_type);
                }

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
                    && (tr.consecutive_roi_frames >= 6 || tr.is_stable_locked);
                let pass_lock_ready = in_roi
                    && tr.entered_center_gate
                    && consensus.dominant_id != "empty_crate"
                    && is_pure_cons
                    && consensus.verified_packets == consensus.expected_packets
                    && tr.pass_confirm_frames >= 5
                    && tr.frames_in_roi >= 5;

                if lock_ready || pass_lock_ready {
                    let unchanged = tr
                        .locked_result
                        .as_ref()
                        .is_some_and(|lr| lr.matches_consensus(&consensus));
                    if !unchanged {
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
                    }
                    if lock_ready {
                        tr.is_stable_locked = true;
                    }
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
                cr.dominant_id.clone_from(&lr.dominant_id);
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
                    || (cur_b200 >= 3
                        && cur_total > 0
                        && (cur_b200 as f64 / cur_total as f64) >= 0.40)
                {
                    "blue_200".to_string()
                } else {
                    weighted_lead
                };
                let cap = resolve_crate_capacity(&dom_id, raw_pkt_count, false, false);
                tr.temporal_smoothed_packets = if dom_id == "blue_200" {
                    cap.verified
                } else {
                    raw_pkt_count
                };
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
            cr.compensation_type.clone_from(&tr.compensation_type);
            cr.regulation_note.clone_from(&tr.regulation_note);
            cr.regulation_confidence = tr.regulation_confidence;
            cr.frames_seen = tr.frames_seen;
            cr.frames_in_roi = tr.frames_in_roi;
            cr.in_roi = tr.in_roi;
            cr.is_edge_clipped = tr.is_edge_clipped;
            cr.is_logged = tr.is_logged;
            cr.is_passed_locked = tr.is_passed_locked;
            cr.velocity = tr.velocity;

            let exiting_with_lock =
                !tr.in_roi && tr.entered_center_gate && tr.locked_result.is_some();
            cr.in_center_gate =
                (in_center_band_for_crate && tr.in_roi && tr.consecutive_roi_frames >= 3)
                    || exiting_with_lock;
        }

        // Age unmatched tracks and prune disappeared tracks using O(1) matched_cols flags.
        for t_col in 0..n_tracks {
            if !self.scratch.matched_cols[t_col] {
                let tid = self.scratch.track_ids[t_col];
                let mut should_delete = false;
                let mut exit_to_add = None;
                {
                    let tr = self.tracks.get_mut(&tid).unwrap();
                    tr.frames_since_seen += 1;
                    tr.in_roi = false;
                    tr.consecutive_roi_frames = 0;
                    if !tr.entered_center_gate && !tr.is_passed_locked {
                        tr.frames_in_roi = 0;
                        tr.max_consecutive_roi_frames = 0;
                        tr.is_stable_locked = false;
                        tr.roi_history.clear();
                        tr.roi_variant_history.clear();
                        tr.roi_observations.clear();
                        tr.consensus_acc.clear(
                            MotionAxis::from_str(&self.motion_axis),
                            &tr.roi_observations,
                        );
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
                        let last_seen_step =
                            self.frame_step.saturating_sub(tr.frames_since_seen as u64);
                        let occ =
                            Self::build_logged_occupancy(tr, last_seen_step, now_instant, false);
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
                let forward_dot = (cr.center.0 - occ.center.0) * occ.velocity.0
                    + (cr.center.1 - occ.center.1) * occ.velocity.1;
                (iou_pred >= 0.25 || dist_pred <= 0.45 * diag)
                    && forward_dot >= -0.15 * diag * v_mag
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
        assert_eq!(
            locked.len(),
            2,
            "expected only pass-locked and logged tracks in locked skip list"
        );
        assert!(locked.contains(&[420, 200, 720, 500]));
        assert!(locked.contains(&[460, 200, 760, 500]));
        assert!(
            !locked.contains(&[440, 200, 740, 500]),
            "un-passed stabilized defect track must remain eligible for Pass-2 occlusion recovery"
        );
        assert!(
            !locked.contains(&[400, 200, 700, 500]),
            "active un-locked track must remain eligible"
        );
        assert!(
            !locked.contains(&[480, 200, 780, 500]),
            "stale track must be omitted"
        );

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
                center: (
                    (bbox[0] + bbox[2]) as f64 * 0.5,
                    (bbox[1] + bbox[3]) as f64 * 0.5,
                ),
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

        // Frame 6 inside ROI center gate: consensus stabilizes, while remaining un-passed and
        // therefore eligible for Pass-2 occlusion recovery (never exported as pass-locked).
        let mut crates = vec![make_defect_crate(460)];
        reg.update_and_regulate(&mut crates, 1280, 720, "horizontal", 0.20, true);
        let (locked, hints) = reg.get_locked_and_dom_hints();
        assert!(
            reg.tracks[&1].is_stable_locked,
            "frame 6: defect track must lock consensus"
        );
        assert!(
            locked.is_empty(),
            "frame 6: un-passed defect track must stay eligible for Pass-2 recovery"
        );
        assert_eq!(hints.values().next().map(String::as_str), Some("blue_500"));
        assert!(
            !crates[0].is_passed_locked,
            "defect track should not be pass-locked"
        );
    }
}
