use std::collections::BTreeMap;

use aavin_core::{
    BgrImage, expected_crate_pkts, is_crate_class, is_crate_sized_packet_box, variant_by_class,
};

#[derive(Debug, Clone)]
pub struct PacketDet {
    pub bbox: [f32; 4],
    pub score: f32,
    pub class_id: i32,
}

#[derive(Debug, Clone)]
pub struct SegmentedCrate {
    pub bbox: [i32; 4],
    pub raw_bbox: [i32; 4],
    pub center: (f64, f64),
    pub packets: Vec<PacketDet>,
    pub variant_counts: BTreeMap<String, i64>,
    pub weighted_variants: BTreeMap<String, f64>,
    pub total_optical_packets: i64,
    pub is_explicit_box: bool,
    // Populated by CrateAccuracyRegulator
    pub track_id: i64,
    pub is_scanning: bool,
    pub dominant_id: String,
    pub raw_optical_packets: i64,
    pub temporal_smoothed_packets: i64,
    pub verified_packets: i64,
    pub expected_packets: i64,
    pub is_compensated: bool,
    pub compensation_type: String,
    pub regulation_note: String,
    pub regulation_confidence: f64,
    pub frames_seen: i64,
    pub frames_in_roi: i64,
    pub in_roi: bool,
    pub is_edge_clipped: bool,
    pub is_logged: bool,
    pub is_passed_locked: bool,
    pub velocity: (f64, f64),
    pub in_center_gate: bool,
}

#[derive(Debug, Clone)]
struct CrateRectScratch {
    raw_bbox: [i32; 4],
    center: (f64, f64),
    margin_x: f64,
    margin_y: f64,
    packets: Vec<PacketDet>,
}

/// Reusable scratch buffers for packet clustering and merged-crate visual split detection.
#[derive(Debug, Clone, Default)]
pub struct SegmentationWorkspace {
    raw_crates: Vec<([f32; 4], f32, i32)>,
    raw_packets: Vec<PacketDet>,
    rects: Vec<CrateRectScratch>,
    unassigned: Vec<PacketDet>,
    left_pkts: Vec<PacketDet>,
    right_pkts: Vec<PacketDet>,
    widths: Vec<f64>,
    heights: Vec<f64>,
    centers: Vec<(f64, f64)>,
    visited: Vec<bool>,
    unvisited: Vec<usize>,
    pos_in_unvisited: Vec<usize>,
    queue: Vec<usize>,
    comp: Vec<usize>,
    clusters: Vec<Vec<usize>>,
    prev_line: Vec<f32>,
    prof_int: Vec<f32>,
    prof_grad: Vec<f32>,
    conv_int: Vec<f32>,
    conv_grad: Vec<f32>,
    split_coords: Vec<f64>,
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

pub fn build_crate_dict(
    raw_bbox: [i32; 4],
    packets: Vec<PacketDet>,
    img_w: usize,
    img_h: usize,
    hud_height: i32,
    is_explicit_box: bool,
) -> SegmentedCrate {
    let w = img_w as i32;
    let h = img_h as i32;
    let bx1 = raw_bbox[0].clamp(0, (w - 1).max(0));
    let bx2 = raw_bbox[2].clamp((bx1 + 1).min(w.max(1)), w.max(1));
    let by1_raw = raw_bbox[1].clamp(0, (h - 1).max(0));
    let by2 = raw_bbox[3].clamp((by1_raw + 1).min(h.max(1)), h.max(1));
    let by1_disp = by1_raw.max(hud_height + 2);

    let mut variant_counts = BTreeMap::new();
    let mut weighted_variants = BTreeMap::new();
    for p in &packets {
        if let Some(v) = variant_by_class(p.class_id) {
            *variant_counts.entry(v.id.to_string()).or_insert(0) += 1;
            *weighted_variants.entry(v.id.to_string()).or_insert(0.0) += p.score as f64;
        }
    }
    let total = packets.len() as i64;
    let center = ((bx1 + bx2) as f64 / 2.0, (by1_raw + by2) as f64 / 2.0);
    SegmentedCrate {
        bbox: [bx1, by1_disp, bx2, by2],
        raw_bbox: [bx1, by1_raw, bx2, by2],
        center,
        packets,
        variant_counts,
        weighted_variants,
        total_optical_packets: total,
        is_explicit_box,
        track_id: 0,
        is_scanning: false,
        dominant_id: String::new(),
        raw_optical_packets: total,
        temporal_smoothed_packets: total,
        verified_packets: total,
        expected_packets: 24,
        is_compensated: false,
        compensation_type: "DIRECT".to_string(),
        regulation_note: String::new(),
        regulation_confidence: 1.0,
        frames_seen: 0,
        frames_in_roi: 0,
        in_roi: false,
        is_edge_clipped: false,
        is_logged: false,
        is_passed_locked: false,
        velocity: (0.0, 0.0),
        in_center_gate: false,
    }
}

pub fn cluster_packets(
    packets: &[PacketDet],
    img_w: usize,
    img_h: usize,
    hud_height: i32,
    require_min_cluster: bool,
) -> Vec<SegmentedCrate> {
    let mut ws = SegmentationWorkspace::default();
    cluster_packets_with_scratch(
        packets,
        img_w,
        img_h,
        hud_height,
        require_min_cluster,
        &mut ws,
    )
}

pub fn cluster_packets_with_scratch(
    packets: &[PacketDet],
    img_w: usize,
    img_h: usize,
    hud_height: i32,
    require_min_cluster: bool,
    ws: &mut SegmentationWorkspace,
) -> Vec<SegmentedCrate> {
    if packets.is_empty() {
        return Vec::new();
    }
    ws.widths.clear();
    ws.heights.clear();
    ws.centers.clear();
    for p in packets {
        ws.widths.push((p.bbox[2] - p.bbox[0]) as f64);
        ws.heights.push((p.bbox[3] - p.bbox[1]) as f64);
        ws.centers.push((
            0.5 * (p.bbox[0] + p.bbox[2]) as f64,
            0.5 * (p.bbox[1] + p.bbox[3]) as f64,
        ));
    }
    let med_w = median_f64(&mut ws.widths).max(16.0);
    let med_h = median_f64(&mut ws.heights).max(16.0);

    let max_dx = med_w * 1.65;
    let max_dy = med_h * 1.65;
    let n = packets.len();
    ws.visited.clear();
    ws.visited.resize(n, false);
    ws.unvisited.clear();
    ws.pos_in_unvisited.clear();
    for idx in 0..n {
        ws.unvisited.push(idx);
        ws.pos_in_unvisited.push(idx);
    }
    let mut num_clusters = 0usize;

    let remove_unvisited = |idx: usize, unvisited: &mut Vec<usize>, pos: &mut [usize]| {
        let p = pos[idx];
        let last = unvisited.pop().unwrap();
        if p < unvisited.len() {
            unvisited[p] = last;
            pos[last] = p;
        }
    };

    for i in 0..n {
        if ws.visited[i] {
            continue;
        }
        ws.comp.clear();
        ws.queue.clear();
        ws.visited[i] = true;
        remove_unvisited(i, &mut ws.unvisited, &mut ws.pos_in_unvisited);
        ws.queue.push(i);
        while let Some(curr) = ws.queue.pop() {
            ws.comp.push(curr);
            let (cx, cy) = ws.centers[curr];
            let mut k = ws.unvisited.len();
            while k > 0 {
                k -= 1;
                let j = ws.unvisited[k];
                let dx = (cx - ws.centers[j].0).abs() / max_dx;
                let dy = (cy - ws.centers[j].1).abs() / max_dy;
                if dx * dx + dy * dy <= 1.0 {
                    ws.visited[j] = true;
                    remove_unvisited(j, &mut ws.unvisited, &mut ws.pos_in_unvisited);
                    ws.queue.push(j);
                }
            }
        }
        ws.comp.sort_unstable();
        if num_clusters < ws.clusters.len() {
            ws.clusters[num_clusters].clear();
            ws.clusters[num_clusters].extend_from_slice(&ws.comp);
        } else {
            ws.clusters.push(ws.comp.clone());
        }
        num_clusters += 1;
    }

    let keep_min3 = require_min_cluster
        && num_clusters > 1
        && ws.clusters[..num_clusters].iter().any(|c| c.len() >= 3);

    let pad_x = (med_w * 0.16) as i32;
    let pad_y = (med_h * 0.16) as i32;
    let mut out = Vec::with_capacity(num_clusters);
    for comp in &ws.clusters[..num_clusters] {
        if keep_min3 && comp.len() < 3 {
            continue;
        }
        let comp_pkts: Vec<PacketDet> = comp.iter().map(|&idx| packets[idx].clone()).collect();
        let bx1 = (comp_pkts
            .iter()
            .map(|p| p.bbox[0])
            .fold(f32::INFINITY, f32::min) as i32
            - pad_x)
            .max(0);
        let by1 = (comp_pkts
            .iter()
            .map(|p| p.bbox[1])
            .fold(f32::INFINITY, f32::min) as i32
            - pad_y)
            .max(0);
        let bx2 = (comp_pkts
            .iter()
            .map(|p| p.bbox[2])
            .fold(f32::NEG_INFINITY, f32::max) as i32
            + pad_x)
            .min(img_w as i32);
        let by2 = (comp_pkts
            .iter()
            .map(|p| p.bbox[3])
            .fold(f32::NEG_INFINITY, f32::max) as i32
            + pad_y)
            .min(img_h as i32);
        out.push(build_crate_dict(
            [bx1, by1, bx2, by2],
            comp_pkts,
            img_w,
            img_h,
            hud_height,
            false,
        ));
    }
    out
}

/// 1D `np.convolve(data, ones(k)/k, mode="same")` parity helper reusing `out`.
fn convolve_same_box_into(data: &[f32], k: usize, out: &mut Vec<f32>) {
    let n = data.len();
    let half = k / 2;
    let inv_k = 1.0 / k as f32;
    out.clear();
    out.resize(n, 0.0);
    for (i, slot) in out.iter_mut().enumerate() {
        let mut sum = 0.0f32;
        for m in 0..k {
            let idx = i as isize + m as isize - half as isize;
            if idx >= 0 && (idx as usize) < n {
                sum += data[idx as usize];
            }
        }
        *slot = sum * inv_k;
    }
}

#[inline]
fn bgr_to_gray_u8(b: u8, g: u8, r: u8) -> f32 {
    // OpenCV exact BT.601 integer coefficients scaled via (114*B + 587*G + 299*R + 500)/1000
    // using OpenCV fixed-point (4899*R + 9617*G + 1868*B + 8192) >> 14.
    let y = (4899u32 * r as u32 + 9617u32 * g as u32 + 1868u32 * b as u32 + 8192u32) >> 14;
    y.min(255) as f32
}

/// Exact port of `VideoCameraStream._find_split_coord` (3-tier split logic).
pub fn find_split_coord(
    raw_bbox: [i32; 4],
    packets: &[PacketDet],
    split_axis: &str,
    raw_frame_bgr: Option<&BgrImage>,
    predicted_centers: Option<&[(i64, (f64, f64))]>,
    ref_span: Option<f64>,
) -> Option<f64> {
    let mut ws = SegmentationWorkspace::default();
    find_split_coord_with_scratch(
        raw_bbox,
        packets,
        split_axis,
        raw_frame_bgr,
        predicted_centers,
        ref_span,
        &mut ws,
    )
}

fn find_split_coord_with_scratch(
    raw_bbox: [i32; 4],
    packets: &[PacketDet],
    split_axis: &str,
    raw_frame_bgr: Option<&BgrImage>,
    predicted_centers: Option<&[(i64, (f64, f64))]>,
    ref_span: Option<f64>,
    ws: &mut SegmentationWorkspace,
) -> Option<f64> {
    let [bx1, by1, bx2, by2] = raw_bbox;
    let (lo, hi) = if split_axis == "horizontal" {
        (bx1 as f64, bx2 as f64)
    } else {
        (by1 as f64, by2 as f64)
    };
    let span = hi - lo;
    if span < 80.0 {
        return None;
    }

    // Tier 1: track-guided prior
    if let Some(centers) = predicted_centers {
        let min_sep = ref_span.map(|r| 0.52 * r).unwrap_or(0.32 * span);
        ws.split_coords.clear();
        for (_, c) in centers {
            if c.0 >= bx1 as f64 && c.0 <= bx2 as f64 && c.1 >= by1 as f64 && c.1 <= by2 as f64 {
                ws.split_coords
                    .push(if split_axis == "horizontal" { c.0 } else { c.1 });
            }
        }
        ws.split_coords.sort_unstable_by(|a, b| a.total_cmp(b));
        if ws.split_coords.len() >= 2
            && (ws.split_coords[ws.split_coords.len() - 1] - ws.split_coords[0]) >= min_sep
        {
            let mut best_pair = None;
            let mut best_gap = -1.0f64;
            for w in ws.split_coords.windows(2) {
                let (a, b) = (w[0], w[1]);
                let mid = 0.5 * (a + b);
                if mid >= lo + 0.22 * span && mid <= lo + 0.78 * span && (b - a) > best_gap {
                    best_gap = b - a;
                    best_pair = Some(mid);
                }
            }
            if best_pair.is_some() {
                return best_pair;
            }
        }
    }

    // Tier 2: visual crate-divider valley (dark gap + strong wall edge) in [0.28, 0.72]
    // Computed directly with a 1D line scratch buffer to avoid allocating cw * ch * 4 bytes.
    if let Some(frame) = raw_frame_bgr
        && frame.width > 0
        && frame.height > 0
    {
        let rx1 = bx1.max(0) as usize;
        let ry1 = by1.max(0) as usize;
        let rx2 = (bx2.max(0) as usize).min(frame.width);
        let ry2 = (by2.max(0) as usize).min(frame.height);
        if rx2 >= rx1 + 40 && ry2 >= ry1 + 40 {
            let cw = rx2 - rx1;
            let ch = ry2 - ry1;
            let offset = if split_axis == "horizontal" {
                ws.prof_int.clear();
                ws.prof_int.resize(cw, 0.0);
                ws.prof_grad.clear();
                ws.prof_grad.resize(cw, 0.0);
                ws.prev_line.clear();
                ws.prev_line.resize(ch, 0.0);
                for c in 0..cw {
                    let mut si = 0.0f32;
                    let mut sg = 0.0f32;
                    for (r, prev_slot) in ws.prev_line.iter_mut().enumerate().take(ch) {
                        let p = frame.pixel(rx1 + c, ry1 + r);
                        let v = bgr_to_gray_u8(p[0], p[1], p[2]);
                        si += v;
                        if c > 0 {
                            sg += (v - *prev_slot).abs();
                        }
                        *prev_slot = v;
                    }
                    ws.prof_int[c] = si / ch as f32;
                    ws.prof_grad[c] = sg / ch as f32;
                }
                rx1
            } else {
                ws.prof_int.clear();
                ws.prof_int.resize(ch, 0.0);
                ws.prof_grad.clear();
                ws.prof_grad.resize(ch, 0.0);
                ws.prev_line.clear();
                ws.prev_line.resize(cw, 0.0);
                for r in 0..ch {
                    let mut si = 0.0f32;
                    let mut sg = 0.0f32;
                    for (c, prev_slot) in ws.prev_line.iter_mut().enumerate().take(cw) {
                        let p = frame.pixel(rx1 + c, ry1 + r);
                        let v = bgr_to_gray_u8(p[0], p[1], p[2]);
                        si += v;
                        if r > 0 {
                            sg += (v - *prev_slot).abs();
                        }
                        *prev_slot = v;
                    }
                    ws.prof_int[r] = si / cw as f32;
                    ws.prof_grad[r] = sg / cw as f32;
                }
                ry1
            };

            let s0 = (0.28 * ws.prof_int.len() as f64) as usize;
            let s1 = (0.72 * ws.prof_int.len() as f64) as usize;
            if s1 > s0 + 4 {
                let k = (((s1 - s0) / 12) | 1).clamp(3, 11);
                convolve_same_box_into(&ws.prof_int, k, &mut ws.conv_int);
                convolve_same_box_into(&ws.prof_grad, k, &mut ws.conv_grad);
                let sm_int = &ws.conv_int[s0..s1];
                let sm_grad = &ws.conv_grad[s0..s1];
                let mean = sm_int.iter().sum::<f32>() / sm_int.len() as f32;
                let var = sm_int.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>()
                    / sm_int.len() as f32;
                if var.sqrt() > 2.0 {
                    let max_i = sm_int.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    let min_i = sm_int.iter().copied().fold(f32::INFINITY, f32::min);
                    let max_g = sm_grad.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    let denom_i = (max_i - min_i).max(1e-3);
                    let denom_g = max_g.max(1e-3);
                    let mut best_idx = 0usize;
                    let mut best_score = f32::NEG_INFINITY;
                    for i in 0..sm_int.len() {
                        let score = (max_i - sm_int[i]) / denom_i + 0.5 * (sm_grad[i] / denom_g);
                        if score > best_score {
                            best_score = score;
                            best_idx = i;
                        }
                    }
                    if best_score >= 0.75 {
                        return Some((offset + s0 + best_idx) as f64);
                    }
                }
            }
        }
    }

    // Tier 3: packet-gap fallback in [0.25, 0.75]
    if packets.len() >= 6 {
        ws.split_coords.clear();
        for p in packets {
            ws.split_coords.push(if split_axis == "horizontal" {
                0.5 * (p.bbox[0] + p.bbox[2]) as f64
            } else {
                0.5 * (p.bbox[1] + p.bbox[3]) as f64
            });
        }
        ws.split_coords.sort_unstable_by(|a, b| a.total_cmp(b));
        let mut best_mid = None;
        let mut best_gap = -1.0f64;
        for w in ws.split_coords.windows(2) {
            let (a, b) = (w[0], w[1]);
            let mid = 0.5 * (a + b);
            if mid >= lo + 0.25 * span && mid <= lo + 0.75 * span && (b - a) > best_gap {
                best_gap = b - a;
                best_mid = Some(mid);
            }
        }
        if best_mid.is_some() {
            return best_mid;
        }
    }

    Some(lo + 0.5 * span)
}

#[allow(clippy::too_many_arguments)]
pub fn split_oversized_crate(
    crate_rec: SegmentedCrate,
    img_w: usize,
    img_h: usize,
    hud_height: i32,
    axis_hint: &str,
    ref_w: Option<f64>,
    ref_h: Option<f64>,
    raw_frame_bgr: Option<&BgrImage>,
    predicted_centers: Option<&[(i64, (f64, f64))]>,
    depth: usize,
) -> Vec<SegmentedCrate> {
    let mut ws = SegmentationWorkspace::default();
    split_oversized_crate_with_scratch(
        crate_rec,
        img_w,
        img_h,
        hud_height,
        axis_hint,
        ref_w,
        ref_h,
        raw_frame_bgr,
        predicted_centers,
        depth,
        &mut ws,
    )
}

#[allow(clippy::too_many_arguments)]
fn split_oversized_crate_with_scratch(
    crate_rec: SegmentedCrate,
    img_w: usize,
    img_h: usize,
    hud_height: i32,
    axis_hint: &str,
    ref_w: Option<f64>,
    ref_h: Option<f64>,
    raw_frame_bgr: Option<&BgrImage>,
    predicted_centers: Option<&[(i64, (f64, f64))]>,
    depth: usize,
    ws: &mut SegmentationWorkspace,
) -> Vec<SegmentedCrate> {
    if depth >= 2 {
        return vec![crate_rec];
    }

    let [bx1, by1, bx2, by2] = crate_rec.raw_bbox;
    let bw = ((bx2 - bx1) as f64).max(1.0);
    let bh = ((by2 - by1) as f64).max(1.0);
    let n_pkts = crate_rec.packets.len();

    let split_axis = if axis_hint == "horizontal" || axis_hint == "vertical" {
        axis_hint
    } else if bw >= bh * 1.15 {
        "horizontal"
    } else {
        "vertical"
    };

    let (ref_span, curr_span, aspect) = if split_axis == "horizontal" {
        (ref_w, bw, bw / bh)
    } else {
        (ref_h, bh, bh / bw)
    };

    let dom_id = crate_rec
        .variant_counts
        .iter()
        .max_by_key(|(_, v)| **v)
        .map(|(k, _)| k.as_str())
        .unwrap_or("blue_500");
    let exp_cap = expected_crate_pkts(dom_id) as f64;

    let plausible_merged = aspect >= 1.35 || n_pkts > (26usize).max((exp_cap * 1.10) as usize);
    let oversized_by_ref =
        ref_span.is_some_and(|r| curr_span > 1.42 * r) && n_pkts >= 8 && plausible_merged;
    let oversized_by_geom = aspect > 1.65 && n_pkts > (26usize).max((exp_cap * 1.12) as usize);
    let oversized_by_pkts = n_pkts > (exp_cap * 1.32) as usize && aspect > 1.20;

    if !(oversized_by_ref || oversized_by_geom || oversized_by_pkts) {
        return vec![crate_rec];
    }

    let Some(split_coord) = find_split_coord_with_scratch(
        crate_rec.raw_bbox,
        &crate_rec.packets,
        split_axis,
        raw_frame_bgr,
        predicted_centers,
        ref_span,
        ws,
    ) else {
        return vec![crate_rec];
    };

    let mut left_pkts = std::mem::take(&mut ws.left_pkts);
    let mut right_pkts = std::mem::take(&mut ws.right_pkts);
    left_pkts.clear();
    right_pkts.clear();
    for p in &crate_rec.packets {
        let pc = if split_axis == "horizontal" {
            0.5 * (p.bbox[0] + p.bbox[2]) as f64
        } else {
            0.5 * (p.bbox[1] + p.bbox[3]) as f64
        };
        if pc <= split_coord {
            left_pkts.push(p.clone());
        } else {
            right_pkts.push(p.clone());
        }
    }
    if left_pkts.len() < 2 || right_pkts.len() < 2 {
        ws.left_pkts = left_pkts;
        ws.right_pkts = right_pkts;
        return vec![crate_rec];
    }

    let left_owned = std::mem::take(&mut left_pkts);
    let right_owned = std::mem::take(&mut right_pkts);
    ws.left_pkts = left_pkts;
    ws.right_pkts = right_pkts;

    let sc = split_coord.round_ties_even() as i32;
    let (box_a, box_b) = if split_axis == "horizontal" {
        ([bx1, by1, sc, by2], [sc, by1, bx2, by2])
    } else {
        ([bx1, by1, bx2, sc], [bx1, sc, bx2, by2])
    };
    let c_a = build_crate_dict(
        box_a,
        left_owned,
        img_w,
        img_h,
        hud_height,
        crate_rec.is_explicit_box,
    );
    let c_b = build_crate_dict(
        box_b,
        right_owned,
        img_w,
        img_h,
        hud_height,
        crate_rec.is_explicit_box,
    );

    let mut out = Vec::new();
    for sub in [c_a, c_b] {
        out.extend(split_oversized_crate_with_scratch(
            sub,
            img_w,
            img_h,
            hud_height,
            axis_hint,
            ref_w,
            ref_h,
            raw_frame_bgr,
            predicted_centers,
            depth + 1,
            ws,
        ));
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn segment_crates_and_packets(
    boxes: &[[f32; 4]],
    scores: &[f32],
    classes: &[i32],
    img_w: usize,
    img_h: usize,
    hud_height: i32,
    axis_hint: &str,
    ref_w: Option<f64>,
    ref_h: Option<f64>,
    raw_frame_bgr: Option<&BgrImage>,
    predicted_centers: Option<&[(i64, (f64, f64))]>,
) -> Vec<SegmentedCrate> {
    let mut ws = SegmentationWorkspace::default();
    segment_crates_and_packets_with_workspace(
        boxes,
        scores,
        classes,
        img_w,
        img_h,
        hud_height,
        axis_hint,
        ref_w,
        ref_h,
        raw_frame_bgr,
        predicted_centers,
        &mut ws,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn segment_crates_and_packets_with_workspace(
    boxes: &[[f32; 4]],
    scores: &[f32],
    classes: &[i32],
    img_w: usize,
    img_h: usize,
    hud_height: i32,
    axis_hint: &str,
    ref_w: Option<f64>,
    ref_h: Option<f64>,
    raw_frame_bgr: Option<&BgrImage>,
    predicted_centers: Option<&[(i64, (f64, f64))]>,
    ws: &mut SegmentationWorkspace,
) -> Vec<SegmentedCrate> {
    if img_w < 2 || img_h < 2 {
        return Vec::new();
    }
    ws.raw_crates.clear();
    ws.raw_packets.clear();
    for i in 0..boxes.len().min(scores.len()).min(classes.len()) {
        if !scores[i].is_finite()
            || !boxes[i].iter().all(|v| v.is_finite())
            || boxes[i][2] <= boxes[i][0]
            || boxes[i][3] <= boxes[i][1]
        {
            continue;
        }
        let cl = classes[i];
        if is_crate_class(cl) {
            ws.raw_crates.push((boxes[i], scores[i], cl));
        } else if variant_by_class(cl).is_some() {
            ws.raw_packets.push(PacketDet {
                bbox: boxes[i],
                score: scores[i],
                class_id: cl,
            });
        }
    }
    if ws.raw_crates.is_empty() && ws.raw_packets.is_empty() {
        return Vec::new();
    }

    let mut crates_data = Vec::with_capacity(ws.raw_crates.len().max(1));
    if !ws.raw_crates.is_empty() {
        let prev_rect_len = ws.rects.len();
        for r in &mut ws.rects {
            r.packets.clear();
        }
        for (idx, (b, _, _)) in ws.raw_crates.iter().enumerate() {
            let cx1 = b[0] as i32;
            let cy1 = b[1] as i32;
            let cx2 = b[2] as i32;
            let cy2 = b[3] as i32;
            let cw = (cx2 - cx1).max(1) as f64;
            let ch = (cy2 - cy1).max(1) as f64;
            let rect = CrateRectScratch {
                raw_bbox: [cx1, cy1, cx2, cy2],
                center: ((cx1 + cx2) as f64 / 2.0, (cy1 + cy2) as f64 / 2.0),
                margin_x: cw * 0.02,
                margin_y: ch * 0.02,
                packets: Vec::new(),
            };
            if idx < prev_rect_len {
                let mut reused_pkts = std::mem::take(&mut ws.rects[idx].packets);
                reused_pkts.clear();
                ws.rects[idx] = CrateRectScratch {
                    packets: reused_pkts,
                    ..rect
                };
            } else {
                ws.rects.push(rect);
            }
        }
        let rect_count = ws.raw_crates.len();
        ws.rects.truncate(rect_count);

        let mut raw_packets = std::mem::take(&mut ws.raw_packets);
        let mut rects = std::mem::take(&mut ws.rects);
        let mut unassigned = std::mem::take(&mut ws.unassigned);
        unassigned.clear();
        for p in raw_packets.drain(..) {
            let px = 0.5 * (p.bbox[0] + p.bbox[2]) as f64;
            let py = 0.5 * (p.bbox[1] + p.bbox[3]) as f64;
            let mut best_idx = None;
            let mut best_dist = f64::INFINITY;
            for (idx, cr) in rects.iter().enumerate() {
                let [bx1, by1, bx2, by2] = cr.raw_bbox;
                if px >= bx1 as f64 - cr.margin_x
                    && px <= bx2 as f64 + cr.margin_x
                    && py >= by1 as f64 - cr.margin_y
                    && py <= by2 as f64 + cr.margin_y
                {
                    let d = (px - cr.center.0).hypot(py - cr.center.1);
                    if d < best_dist {
                        best_dist = d;
                        best_idx = Some(idx);
                    }
                }
            }
            if let Some(idx) = best_idx {
                let [bx1, by1, bx2, by2] = rects[idx].raw_bbox;
                if is_crate_sized_packet_box(
                    p.bbox,
                    [bx1 as f32, by1 as f32, bx2 as f32, by2 as f32],
                ) {
                    continue;
                }
                rects[idx].packets.push(p);
            } else {
                unassigned.push(p);
            }
        }

        for cr in &mut rects {
            let pkts = std::mem::take(&mut cr.packets);
            crates_data.push(build_crate_dict(
                cr.raw_bbox,
                pkts,
                img_w,
                img_h,
                hud_height,
                true,
            ));
        }
        ws.raw_packets = raw_packets;
        ws.rects = rects;
        if unassigned.len() >= 3 {
            crates_data.extend(cluster_packets_with_scratch(
                &unassigned,
                img_w,
                img_h,
                hud_height,
                true,
                ws,
            ));
        }
        ws.unassigned = unassigned;
    } else {
        let raw_packets = std::mem::take(&mut ws.raw_packets);
        crates_data.extend(cluster_packets_with_scratch(
            &raw_packets,
            img_w,
            img_h,
            hud_height,
            true,
            ws,
        ));
        ws.raw_packets = raw_packets;
    }

    let mut separated = Vec::with_capacity(crates_data.len());
    for cr in crates_data {
        separated.extend(split_oversized_crate_with_scratch(
            cr,
            img_w,
            img_h,
            hud_height,
            axis_hint,
            ref_w,
            ref_h,
            raw_frame_bgr,
            predicted_centers,
            0,
            ws,
        ));
    }
    separated
}
