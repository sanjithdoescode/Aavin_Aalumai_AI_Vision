use std::collections::{BTreeMap, BTreeSet};

use aavin_core::{BgrImage, is_crate_class, is_crate_sized_packet_box, variant_by_class};
use aavin_track::{
    Detections, dedup_packet_detections, enhance_crate_crop_for_inference, fuse_tta_packet_views,
};
use anyhow::Result;

use crate::engine::{InferenceEngine, MODEL_IN_H, MODEL_IN_W, Nv12ColorSpec, UploadedBgrFrame};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MotionAxis {
    #[default]
    Auto,
    Horizontal,
    Vertical,
}

impl MotionAxis {
    pub fn from_axis_str(axis: &str) -> Self {
        match axis.trim().to_ascii_lowercase().as_str() {
            "horizontal" => Self::Horizontal,
            "vertical" => Self::Vertical,
            _ => Self::Auto,
        }
    }
}

/// Resolve the Pass-2 ROI gating axis identically to production (`aavin-server` / Python):
/// explicit horizontal/vertical overrides win, live CCTV/RTSP defaults to horizontal,
/// otherwise fall back to the tracker's detected axis.
pub fn resolve_refine_motion_axis(
    cfg_axis: &str,
    is_live_cctv: bool,
    tracker_axis: &str,
) -> MotionAxis {
    let trimmed = cfg_axis.trim();
    if trimmed.eq_ignore_ascii_case("horizontal") || trimmed.eq_ignore_ascii_case("vertical") {
        MotionAxis::from_axis_str(trimmed)
    } else if is_live_cctv {
        MotionAxis::Horizontal
    } else {
        MotionAxis::from_axis_str(tracker_axis)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RefineOptions {
    pub conf_thresh: f32,
    pub max_crops: usize,
    pub enable_crop_enhance: bool,
    pub enable_tta: bool,
    pub allow_tta: bool,
    pub disable_refine: bool,
    pub roi_margin: f64,
    pub motion_axis: MotionAxis,
}

impl Default for RefineOptions {
    fn default() -> Self {
        Self {
            conf_thresh: 0.40,
            max_crops: 1,
            enable_crop_enhance: false,
            enable_tta: true,
            allow_tta: true,
            disable_refine: false,
            roi_margin: 0.20,
            motion_axis: MotionAxis::Auto,
        }
    }
}

fn is_crate_passed_locked(cb: [f32; 4], locked_boxes: &[[i32; 4]]) -> bool {
    let ca = ((cb[2] - cb[0]) * (cb[3] - cb[1])).max(1.0);
    for lb in locked_boxes {
        let ix1 = cb[0].max(lb[0] as f32);
        let iy1 = cb[1].max(lb[1] as f32);
        let ix2 = cb[2].min(lb[2] as f32);
        let iy2 = cb[3].min(lb[3] as f32);
        let inter = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
        if inter <= 0.0 {
            continue;
        }
        let la = (((lb[2] - lb[0]) * (lb[3] - lb[1])) as f32).max(1.0);
        if inter / (ca + la - inter).max(1e-6) >= 0.35 {
            return true;
        }
    }
    false
}

fn get_dom_hint(cb: [f32; 4], hints: &BTreeMap<(i32, i32), String>) -> Option<String> {
    if hints.is_empty() {
        return None;
    }
    let cpx = (cb[0] + cb[2]) * 0.5;
    let cpy = (cb[1] + cb[3]) * 0.5;
    let mut best_d = (cb[2] - cb[0]).max(1.0) * 0.45;
    let mut best_dom = None;
    for (&(hx, hy), dom) in hints {
        let d = (cpx - hx as f32).hypot(cpy - hy as f32);
        if d < best_d {
            best_d = d;
            best_dom = Some(dom.clone());
        }
    }
    best_dom
}

#[allow(clippy::too_many_arguments)]
fn map_and_filter(
    dets: &Detections,
    src_cw: usize,
    src_ch: usize,
    sx1: usize,
    sy1: usize,
    scale_x: f64,
    scale_y: f64,
    cb: [f32; 4],
) -> Vec<([f32; 4], f32, i32)> {
    let map_sx = (src_cw as f64 / MODEL_IN_W as f64) / scale_x;
    let map_sy = (src_ch as f64 / MODEL_IN_H as f64) / scale_y;
    let off_x = sx1 as f64 / scale_x;
    let off_y = sy1 as f64 / scale_y;

    let mut out = Vec::new();
    for i in 0..dets.len() {
        let cl = dets.classes[i];
        if is_crate_class(cl) || variant_by_class(cl).is_none() {
            continue;
        }
        let rb = dets.boxes[i];
        let mx1 = (rb[0] as f64 * map_sx + off_x) as f32;
        let my1 = (rb[1] as f64 * map_sy + off_y) as f32;
        let mx2 = (rb[2] as f64 * map_sx + off_x) as f32;
        let my2 = (rb[3] as f64 * map_sy + off_y) as f32;
        let mpx = (mx1 + mx2) * 0.5;
        let mpy = (my1 + my2) * 0.5;
        if !(cb[0] <= mpx && mpx <= cb[2] && cb[1] <= mpy && mpy <= cb[3]) {
            continue;
        }
        let mapped = [mx1, my1, mx2, my2];
        if is_crate_sized_packet_box(mapped, cb) {
            continue;
        }
        out.push((mapped, dets.scores[i], cl));
    }
    out
}

fn filter_high_conf(raw: &Detections, crop_conf: f32) -> Detections {
    let mut b = Vec::new();
    let mut s = Vec::new();
    let mut c = Vec::new();
    for i in 0..raw.len() {
        if raw.scores[i] >= crop_conf {
            b.push(raw.boxes[i]);
            s.push(raw.scores[i]);
            c.push(raw.classes[i]);
        }
    }
    dedup_packet_detections(&b, &s, &c, 0.58, 0.80)
}

type Packet = ([f32; 4], f32, i32);

fn sku_counts(packets: &[Packet]) -> [usize; aavin_core::VARIANTS.len()] {
    let mut counts = [0; aavin_core::VARIANTS.len()];
    // map_and_filter has rejected unknown classes and crate boxes.
    for &(_, _, class) in packets {
        counts[class as usize] += 1;
    }
    counts
}

fn can_fuse(packets: &[Packet]) -> bool {
    let counts = sku_counts(packets);
    counts[4] < 6 && counts[3] < 6 && (15..24).contains(&packets.len())
}

/// Dynamic FP16 and primary exports can straddle different confidence and
/// overlap thresholds. A change in the SKU histogram from fusion needs
/// confirmation before it becomes a temporal observation. Never choose a
/// result based on which count is larger or closer to a passing crate.
fn resolve_crop(
    pair: Option<(Detections, Detections)>,
    may_tta: bool,
    crop_conf: f32,
    rescue_conf: f32,
    map: impl Fn(&Detections) -> Vec<Packet>,
    mut primary: impl FnMut(bool) -> Result<Detections>,
) -> Result<(Vec<Packet>, bool)> {
    let high = |raw: &Detections| map(&filter_high_conf(raw, crop_conf));
    let fuse = |raw: &Detections, flip: &Detections, original: Vec<Packet>| {
        let merged = map(&fuse_tta_packet_views(
            raw,
            flip,
            MODEL_IN_W as f32,
            crop_conf,
            rescue_conf,
            0.35,
        ));
        if merged.len() >= original.len() {
            merged
        } else {
            original
        }
    };

    let batched = pair.is_some();
    if let Some((raw, flip)) = pair {
        let original = high(&raw);
        let before = sku_counts(&original);
        let selected = if can_fuse(&original) {
            fuse(&raw, &flip, original)
        } else {
            original
        };
        // Reflect the second view back before checking crate membership.
        let mut mirrored = flip;
        for b in &mut mirrored.boxes {
            (b[0], b[2]) = (MODEL_IN_W as f32 - b[2], MODEL_IN_W as f32 - b[0]);
        }
        if before == sku_counts(&selected) && before == sku_counts(&high(&mirrored)) {
            return Ok((selected, false));
        }
    }

    // Use the very same crop, thresholds and frame as sequential mode.
    let raw = primary(false)?;
    let original = high(&raw);
    let reference = if may_tta && can_fuse(&original) {
        fuse(&raw, &primary(true)?, original)
    } else {
        original
    };
    // Keep the reference geometry and scores too. Even matching totals
    // can assign packets differently at the tracking boundary.
    Ok((reference, batched))
}

fn is_candidate_in_roi(
    cb: [f32; 4],
    img_w: usize,
    img_h: usize,
    roi_margin: f64,
    motion_axis: MotionAxis,
) -> bool {
    let fw = img_w as f64;
    let fh = img_h as f64;
    let cx = (cb[0] + cb[2]) as f64 * 0.5;
    let cy = (cb[1] + cb[3]) as f64 * 0.5;
    let roi_margin = if roi_margin.is_finite() {
        roi_margin.clamp(0.08, 0.35)
    } else {
        0.20
    };
    let mx = ((fw * 0.045) as i32).max(24) as f64;
    let my = ((fh * 0.045) as i32).max(20) as f64;
    let clipped_x = (cb[0] as f64) <= mx || (cb[2] as f64) >= fw - mx;
    let clipped_y = (cb[1] as f64) <= my || (cb[3] as f64) >= fh - my;

    match motion_axis {
        MotionAxis::Horizontal => {
            let in_band = cx >= roi_margin * fw && cx <= (1.0 - roi_margin) * fw;
            in_band && !clipped_x
        }
        MotionAxis::Vertical => {
            let in_band = cy >= roi_margin * fh && cy <= (1.0 - roi_margin) * fh;
            in_band && !clipped_y
        }
        MotionAxis::Auto => {
            let bw = (cb[2] - cb[0]).max(1.0) as f64;
            let bh = (cb[3] - cb[1]).max(1.0) as f64;
            let is_full_frame = bw >= 0.72 * fw && bh >= 0.72 * fh;
            if is_full_frame {
                cx >= 0.15 * fw && cx <= 0.85 * fw && cy >= 0.15 * fh && cy <= 0.85 * fh
            } else {
                let in_band = cx >= roi_margin * fw
                    && cx <= (1.0 - roi_margin) * fw
                    && cy >= roi_margin * fh
                    && cy <= (1.0 - roi_margin) * fh;
                in_band && !(clipped_x || clipped_y)
            }
        }
    }
}

type CandidateSelection = (
    Vec<usize>,
    Vec<usize>,
    BTreeMap<usize, usize>,
    BTreeMap<usize, Vec<usize>>,
    BTreeSet<usize>,
    Vec<(usize, Option<String>)>,
);

#[allow(clippy::too_many_arguments)]
fn select_candidates(
    pass1: &Detections,
    img_w: usize,
    img_h: usize,
    locked_boxes: &[[i32; 4]],
    dom_hints: &BTreeMap<(i32, i32), String>,
    max_crops: usize,
    roi_margin: f64,
    motion_axis: MotionAxis,
) -> CandidateSelection {
    let crate_indices: Vec<usize> = (0..pass1.len())
        .filter(|&i| is_crate_class(pass1.classes[i]))
        .collect();
    let pkt_indices: Vec<usize> = (0..pass1.len())
        .filter(|&i| {
            !is_crate_class(pass1.classes[i]) && variant_by_class(pass1.classes[i]).is_some()
        })
        .collect();

    let mut pkt_assigned: BTreeMap<usize, usize> = BTreeMap::new();
    let mut crate_p1_pkts: BTreeMap<usize, Vec<usize>> =
        crate_indices.iter().map(|&ci| (ci, Vec::new())).collect();
    let mut dropped_p1 = BTreeSet::new();

    for &pi in &pkt_indices {
        let pb = pass1.boxes[pi];
        let px = (pb[0] + pb[2]) * 0.5;
        let py = (pb[1] + pb[3]) * 0.5;
        let mut best_ci = None;
        let mut best_dist = f32::INFINITY;
        for &ci in &crate_indices {
            let cb = pass1.boxes[ci];
            let cw = (cb[2] - cb[0]).max(1.0);
            let ch = (cb[3] - cb[1]).max(1.0);
            if px >= cb[0] - 0.02 * cw
                && px <= cb[2] + 0.02 * cw
                && py >= cb[1] - 0.02 * ch
                && py <= cb[3] + 0.02 * ch
            {
                let d = (px - (cb[0] + cb[2]) * 0.5).hypot(py - (cb[1] + cb[3]) * 0.5);
                if d < best_dist {
                    best_dist = d;
                    best_ci = Some(ci);
                }
            }
        }
        if let Some(ci) = best_ci {
            if is_crate_sized_packet_box(pb, pass1.boxes[ci]) {
                dropped_p1.insert(pi);
            } else {
                pkt_assigned.insert(pi, ci);
                crate_p1_pkts.get_mut(&ci).unwrap().push(pi);
            }
        }
    }

    let fw = img_w as f32;
    let fh = img_h as f32;

    let mut cands: Vec<(f32, usize, Option<String>)> = Vec::new();
    for &ci in &crate_indices {
        let cb = pass1.boxes[ci];
        let cw = cb[2] - cb[0];
        let ch = cb[3] - cb[1];
        if cw < 64.0 || ch < 64.0 {
            continue;
        }
        if cw >= 0.65 * fw || ch >= 0.65 * fh {
            continue;
        }
        if cw < 0.10 * fw || ch < 0.10 * fh {
            continue;
        }
        if !is_candidate_in_roi(cb, img_w, img_h, roi_margin, motion_axis) {
            continue;
        }
        if is_crate_passed_locked(cb, locked_boxes) {
            continue;
        }
        let p1_list = &crate_p1_pkts[&ci];
        let n_r1l = p1_list.iter().filter(|&&pi| pass1.classes[pi] == 4).count();
        let dom_hint = get_dom_hint(cb, dom_hints);
        if (n_r1l >= 8 && n_r1l as f64 >= 0.65 * p1_list.len().max(1) as f64)
            || (dom_hint.as_deref() == Some("red_1000") && n_r1l >= 4)
        {
            continue;
        }
        let dist_center = ((cb[0] + cb[2]) * 0.5 - fw * 0.5).abs();
        cands.push((dist_center, ci, dom_hint));
    }

    cands.sort_by(|a, b| a.0.total_cmp(&b.0));
    let selected = cands
        .into_iter()
        .take(max_crops)
        .map(|(_, ci, dh)| (ci, dh))
        .collect();
    (
        crate_indices,
        pkt_indices,
        pkt_assigned,
        crate_p1_pkts,
        dropped_p1,
        selected,
    )
}

fn finalize_refined(
    pass1: &Detections,
    crate_indices: &[usize],
    pkt_indices: &[usize],
    pkt_assigned: &BTreeMap<usize, usize>,
    dropped_p1: &BTreeSet<usize>,
    replaced_crates: &BTreeSet<usize>,
    p2_added: Vec<([f32; 4], f32, i32)>,
) -> Detections {
    if replaced_crates.is_empty() && dropped_p1.is_empty() {
        return pass1.clone();
    }
    let mut out_b = Vec::new();
    let mut out_s = Vec::new();
    let mut out_c = Vec::new();
    for &ci in crate_indices {
        out_b.push(pass1.boxes[ci]);
        out_s.push(pass1.scores[ci]);
        out_c.push(pass1.classes[ci]);
    }

    let mut pb = Vec::new();
    let mut ps = Vec::new();
    let mut pc = Vec::new();
    for &pi in pkt_indices {
        if dropped_p1.contains(&pi) {
            continue;
        }
        if let Some(&assigned) = pkt_assigned.get(&pi)
            && replaced_crates.contains(&assigned)
        {
            continue;
        }
        pb.push(pass1.boxes[pi]);
        ps.push(pass1.scores[pi]);
        pc.push(pass1.classes[pi]);
    }
    for (b, s, c) in p2_added {
        pb.push(b);
        ps.push(s);
        pc.push(c);
    }
    if !pb.is_empty() {
        let dd = dedup_packet_detections(&pb, &ps, &pc, 0.58, 0.80);
        out_b.extend(dd.boxes);
        out_s.extend(dd.scores);
        out_c.extend(dd.classes);
    }

    let mut order: Vec<usize> = (0..out_s.len()).collect();
    order.sort_by(|&a, &b| out_s[b].total_cmp(&out_s[a]));
    Detections {
        boxes: order.iter().map(|&i| out_b[i]).collect(),
        scores: order.iter().map(|&i| out_s[i]).collect(),
        classes: order.iter().map(|&i| out_c[i]).collect(),
    }
}

/// Exact port of `VideoCameraStream._refine_small_crates` for host BGR frames (+ optional 5MP hq frame).
pub fn refine_small_crates_bgr(
    engine: &mut InferenceEngine,
    frame_bgr: &BgrImage,
    hq_frame_bgr: Option<&BgrImage>,
    pass1: &Detections,
    locked_boxes: &[[i32; 4]],
    dom_hints: &BTreeMap<(i32, i32), String>,
    opts: RefineOptions,
) -> Result<Detections> {
    refine_small_crates_bgr_with_upload(
        engine,
        frame_bgr,
        hq_frame_bgr,
        None,
        pass1,
        locked_boxes,
        dom_hints,
        opts,
    )
}

/// Same Pass-2 refinement as `refine_small_crates_bgr`, optionally reusing `uploaded_base`
/// from Pass-1 so 720p/1080p crops and H-flip TTA perform zero redundant HtoD uploads.
#[allow(clippy::too_many_arguments)]
pub fn refine_small_crates_bgr_with_upload(
    engine: &mut InferenceEngine,
    frame_bgr: &BgrImage,
    hq_frame_bgr: Option<&BgrImage>,
    uploaded_base: Option<&UploadedBgrFrame>,
    pass1: &Detections,
    locked_boxes: &[[i32; 4]],
    dom_hints: &BTreeMap<(i32, i32), String>,
    opts: RefineOptions,
) -> Result<Detections> {
    if opts.disable_refine || pass1.is_empty() || frame_bgr.data.is_empty() {
        return Ok(pass1.clone());
    }
    let img_w = frame_bgr.width;
    let img_h = frame_bgr.height;
    let (src_img, use_hq) = match hq_frame_bgr {
        Some(hq) if !hq.data.is_empty() && hq.width > img_w && hq.height > img_h => (hq, true),
        _ => (frame_bgr, false),
    };
    let scale_x = if use_hq {
        src_img.width as f64 / img_w.max(1) as f64
    } else {
        1.0
    };
    let scale_y = if use_hq {
        src_img.height as f64 / img_h.max(1) as f64
    } else {
        1.0
    };

    let (crate_indices, pkt_indices, pkt_assigned, crate_p1_pkts, dropped_p1, selected) =
        select_candidates(
            pass1,
            img_w,
            img_h,
            locked_boxes,
            dom_hints,
            opts.max_crops,
            opts.roi_margin,
            opts.motion_axis,
        );
    if selected.is_empty() && dropped_p1.is_empty() {
        return Ok(pass1.clone());
    }

    let mut owned_src_upload: Option<UploadedBgrFrame> = if !use_hq {
        uploaded_base.copied()
    } else {
        None
    };

    let mut replaced_crates = BTreeSet::new();
    let mut p2_added = Vec::new();

    for (rank_idx, (ci, dom_hint)) in selected.into_iter().enumerate() {
        let cb = pass1.boxes[ci];
        let cw = (cb[2] - cb[0]).max(1.0);
        let ch = (cb[3] - cb[1]).max(1.0);
        let cx1 = (cb[0] - cw * 0.05).max(0.0);
        let cy1 = (cb[1] - ch * 0.05).max(0.0);
        let cx2 = (cb[2] + cw * 0.05).min(img_w as f32);
        let cy2 = (cb[3] + ch * 0.05).min(img_h as f32);

        let sx1 = ((cx1 as f64 * scale_x).floor() as i32).max(0) as usize;
        let sy1 = ((cy1 as f64 * scale_y).floor() as i32).max(0) as usize;
        let sx2 = ((cx2 as f64 * scale_x).ceil() as usize).min(src_img.width);
        let sy2 = ((cy2 as f64 * scale_y).ceil() as usize).min(src_img.height);
        let src_cw = sx2.saturating_sub(sx1);
        let src_ch = sy2.saturating_sub(sy1);
        if src_cw < 32 || src_ch < 32 {
            continue;
        }

        let (did_enh, enh_crop_opt) = if opts.enable_crop_enhance {
            let crop = src_img.crop(sx1, sy1, sx2, sy2);
            let (enh, did) = enhance_crate_crop_for_inference(&crop);
            (did, if did { Some(enh) } else { None })
        } else {
            (false, None)
        };

        let crop_conf = if did_enh {
            0.32f32.max(opts.conf_thresh * 0.85)
        } else {
            0.36f32.max(opts.conf_thresh * 0.90)
        };
        let rescue_conf = 0.22f32.max(crop_conf - 0.14);

        let (active_img, active_upload, ax1, ay1, aw, ah) = if let Some(ref enh) = enh_crop_opt {
            (enh, None, 0i32, 0i32, enh.width as i32, enh.height as i32)
        } else {
            if owned_src_upload.is_none() {
                owned_src_upload = Some(engine.begin_bgr_frame(src_img)?);
            }
            (
                src_img,
                owned_src_upload,
                sx1 as i32,
                sy1 as i32,
                src_cw as i32,
                src_ch as i32,
            )
        };

        let may_tta = opts.enable_tta
            && opts.allow_tta
            && rank_idx == 0
            && !matches!(dom_hint.as_deref(), Some("red_1000") | Some("blue_200"));

        let pair = if may_tta && engine.has_batched_tta() {
            Some(engine.predict_bgr_crop_tta_pair_with_upload(
                active_img,
                active_upload.as_ref(),
                ax1,
                ay1,
                aw,
                ah,
                rescue_conf,
            )?)
        } else {
            None
        };
        let batched = pair.is_some();
        let (valid_p2, rechecked) = resolve_crop(
            pair,
            may_tta,
            crop_conf,
            rescue_conf,
            |dets| map_and_filter(dets, src_cw, src_ch, sx1, sy1, scale_x, scale_y, cb),
            |flip| {
                let predict = if flip {
                    InferenceEngine::predict_bgr_crop_flipped_with_upload
                } else {
                    InferenceEngine::predict_bgr_crop_with_upload
                };
                predict(
                    engine,
                    active_img,
                    active_upload.as_ref(),
                    ax1,
                    ay1,
                    aw,
                    ah,
                    rescue_conf,
                )
            },
        )?;
        if batched {
            engine.record_tta_check(rechecked);
        }
        let p1_list = &crate_p1_pkts[&ci];
        let p1_count = p1_list.len();

        let p1_r1l = p1_list.iter().filter(|&&pi| pass1.classes[pi] == 4).count();
        let p2_r1l = valid_p2.iter().filter(|x| x.2 == 4).count();
        let p2_r500 = valid_p2.iter().filter(|x| x.2 == 5).count();
        if (p1_r1l >= 3 || dom_hint.as_deref() == Some("red_1000")) && p2_r500 > p2_r1l {
            continue;
        }

        if !valid_p2.is_empty()
            && (valid_p2.len() >= p1_count
                || (did_enh && valid_p2.len() >= p1_count.saturating_sub(1).max(2)))
        {
            replaced_crates.insert(ci);
            p2_added.extend(valid_p2);
        }
    }

    Ok(finalize_refined(
        pass1,
        &crate_indices,
        &pkt_indices,
        &pkt_assigned,
        &dropped_p1,
        &replaced_crates,
        p2_added,
    ))
}

/// Zero-copy 5MP NV12 VRAM refinement using `GstCudaMemory` pointers directly.
/// Batched crops and any required primary-model checks use the same NV12 planes.
#[allow(clippy::too_many_arguments)]
pub fn refine_small_crates_nv12(
    engine: &mut InferenceEngine,
    y_ptr: u64,
    y_stride: i32,
    uv_ptr: u64,
    uv_stride: i32,
    src_w: usize,
    src_h: usize,
    logical_w: usize,
    logical_h: usize,
    color: Nv12ColorSpec,
    pass1: &Detections,
    locked_boxes: &[[i32; 4]],
    dom_hints: &BTreeMap<(i32, i32), String>,
    opts: RefineOptions,
) -> Result<(Detections, bool)> {
    if opts.disable_refine || pass1.is_empty() {
        return Ok((pass1.clone(), false));
    }
    let scale_x = src_w as f64 / logical_w.max(1) as f64;
    let scale_y = src_h as f64 / logical_h.max(1) as f64;

    let (crate_indices, pkt_indices, pkt_assigned, crate_p1_pkts, dropped_p1, selected) =
        select_candidates(
            pass1,
            logical_w,
            logical_h,
            locked_boxes,
            dom_hints,
            opts.max_crops,
            opts.roi_margin,
            opts.motion_axis,
        );
    if selected.is_empty() && dropped_p1.is_empty() {
        return Ok((pass1.clone(), false));
    }

    let mut replaced_crates = BTreeSet::new();
    let mut p2_added = Vec::new();
    let mut did_run_crop = false;

    for (rank_idx, (ci, dom_hint)) in selected.into_iter().enumerate() {
        let cb = pass1.boxes[ci];
        let cw = (cb[2] - cb[0]).max(1.0);
        let ch = (cb[3] - cb[1]).max(1.0);
        let cx1 = (cb[0] - cw * 0.05).max(0.0);
        let cy1 = (cb[1] - ch * 0.05).max(0.0);
        let cx2 = (cb[2] + cw * 0.05).min(logical_w as f32);
        let cy2 = (cb[3] + ch * 0.05).min(logical_h as f32);

        let sx1 = ((cx1 as f64 * scale_x).floor() as i32).max(0) as usize;
        let sy1 = ((cy1 as f64 * scale_y).floor() as i32).max(0) as usize;
        let sx2 = ((cx2 as f64 * scale_x).ceil() as usize).min(src_w);
        let sy2 = ((cy2 as f64 * scale_y).ceil() as usize).min(src_h);
        let src_cw = sx2.saturating_sub(sx1);
        let src_ch = sy2.saturating_sub(sy1);
        if src_cw < 32 || src_ch < 32 {
            continue;
        }
        did_run_crop = true;

        let crop_conf = 0.36f32.max(opts.conf_thresh * 0.90);
        let rescue_conf = 0.22f32.max(crop_conf - 0.14);

        let may_tta = opts.enable_tta
            && opts.allow_tta
            && rank_idx == 0
            && !matches!(dom_hint.as_deref(), Some("red_1000") | Some("blue_200"));

        let pair = if may_tta && engine.has_batched_tta() {
            Some(engine.predict_nv12_crop_tta_pair_raw(
                y_ptr,
                y_stride,
                uv_ptr,
                uv_stride,
                src_w as i32,
                src_h as i32,
                sx1 as i32,
                sy1 as i32,
                src_cw as i32,
                src_ch as i32,
                color,
                rescue_conf,
            )?)
        } else {
            None
        };
        let batched = pair.is_some();
        let (valid_p2, rechecked) = resolve_crop(
            pair,
            may_tta,
            crop_conf,
            rescue_conf,
            |dets| map_and_filter(dets, src_cw, src_ch, sx1, sy1, scale_x, scale_y, cb),
            |flip| {
                let predict = if flip {
                    InferenceEngine::predict_nv12_crop_flipped_raw
                } else {
                    InferenceEngine::predict_nv12_crop_raw
                };
                predict(
                    engine,
                    y_ptr,
                    y_stride,
                    uv_ptr,
                    uv_stride,
                    src_w as i32,
                    src_h as i32,
                    sx1 as i32,
                    sy1 as i32,
                    src_cw as i32,
                    src_ch as i32,
                    color,
                    rescue_conf,
                )
            },
        )?;
        if batched {
            engine.record_tta_check(rechecked);
        }
        let p1_list = &crate_p1_pkts[&ci];
        let p1_count = p1_list.len();

        let p1_r1l = p1_list.iter().filter(|&&pi| pass1.classes[pi] == 4).count();
        let p2_r1l = valid_p2.iter().filter(|x| x.2 == 4).count();
        let p2_r500 = valid_p2.iter().filter(|x| x.2 == 5).count();
        if (p1_r1l >= 3 || dom_hint.as_deref() == Some("red_1000")) && p2_r500 > p2_r1l {
            continue;
        }
        if !valid_p2.is_empty() && valid_p2.len() >= p1_count {
            replaced_crates.insert(ci);
            p2_added.extend(valid_p2);
        }
    }

    Ok((
        finalize_refined(
            pass1,
            &crate_indices,
            &pkt_indices,
            &pkt_assigned,
            &dropped_p1,
            &replaced_crates,
            p2_added,
        ),
        did_run_crop,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packets(count: usize, class: i32, flipped: bool) -> Detections {
        let boxes = (0..count)
            .map(|i| {
                let x = 10.0 + 20.0 * i as f32;
                let left = if flipped {
                    MODEL_IN_W as f32 - x - 10.0
                } else {
                    x
                };
                [left, 20.0, left + 10.0, 32.0]
            })
            .collect();
        Detections {
            boxes,
            scores: vec![0.9; count],
            classes: vec![class; count],
        }
    }

    fn map_test_crop(d: &Detections) -> Vec<Packet> {
        map_and_filter(d, 544, 544, 0, 0, 1.0, 1.0, [0., 0., 544., 544.])
    }

    #[test]
    fn agreeing_views_use_the_batch_without_primary_inference() {
        let pair = (packets(19, 2, false), packets(19, 2, true));
        let (chosen, checked) = resolve_crop(Some(pair), true, 0.5, 0.3, map_test_crop, |_| {
            panic!("unexpected primary inference")
        })
        .unwrap();
        assert!(!checked);
        assert_eq!(chosen.len(), 19);
    }

    #[test]
    fn conflicting_views_keep_primary_geometry_even_when_counts_match() {
        for expected in [19, 24] {
            let pair = (packets(19, 2, false), packets(24, 2, true));
            let primary = |flip| {
                let mut d = packets(expected, 2, flip);
                for b in &mut d.boxes {
                    b[1] += 3.;
                    b[3] += 3.;
                }
                Ok(d)
            };
            let (chosen, checked) =
                resolve_crop(Some(pair), true, 0.5, 0.3, map_test_crop, primary).unwrap();
            let (reference, _) =
                resolve_crop(None, true, 0.5, 0.3, map_test_crop, primary).unwrap();
            assert!(checked);
            assert_eq!(chosen.len(), expected);
            assert_eq!(chosen, reference);
        }
    }

    #[test]
    fn same_total_different_skus_propagates_primary_failure() {
        let pair = (packets(24, 2, false), packets(24, 5, true));
        let err = resolve_crop(Some(pair), true, 0.5, 0.3, map_test_crop, |_| {
            anyhow::bail!("primary failed")
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "primary failed");
    }

    fn crate_det(boxes: Vec<[f32; 4]>) -> Detections {
        let n = boxes.len();
        Detections {
            boxes,
            scores: vec![0.95; n],
            classes: vec![0; n], // class 0 = explicit crate
        }
    }

    #[test]
    fn select_candidates_enforces_horizontal_roi_band_and_border() {
        let w = 1280usize;
        let h = 720usize;
        let hints = BTreeMap::new();

        // Out-of-ROI left: cx = 190 < 0.20 * 1280 (256), even though x1 = 90 > 57 (not clipped)
        let left_out = crate_det(vec![[90.0, 180.0, 290.0, 480.0]]);
        let (_, _, _, _, _, sel) = select_candidates(
            &left_out,
            w,
            h,
            &[],
            &hints,
            1,
            0.20,
            MotionAxis::Horizontal,
        );
        assert!(sel.is_empty(), "left out-of-ROI crate must be rejected");

        // Out-of-ROI right: cx = 1090 > 0.80 * 1280 (1024), even though x2 = 1190 < 1223
        let right_out = crate_det(vec![[990.0, 180.0, 1190.0, 480.0]]);
        let (_, _, _, _, _, sel) = select_candidates(
            &right_out,
            w,
            h,
            &[],
            &hints,
            1,
            0.20,
            MotionAxis::Horizontal,
        );
        assert!(sel.is_empty(), "right out-of-ROI crate must be rejected");

        // Clipped on left edge (x1 = 50 <= mx = 57) even if cx is inside ROI (cx = 260 >= 256)
        let clipped = crate_det(vec![[50.0, 180.0, 470.0, 480.0]]);
        let (_, _, _, _, _, sel) =
            select_candidates(&clipped, w, h, &[], &hints, 1, 0.20, MotionAxis::Horizontal);
        assert!(sel.is_empty(), "left-clipped crate must be rejected");

        // Inside horizontal ROI band (cx = 640 in [256, 1024], not clipped_x) -> accepted
        let inside = crate_det(vec![[480.0, 180.0, 800.0, 480.0]]);
        let (_, _, _, _, _, sel) =
            select_candidates(&inside, w, h, &[], &hints, 1, 0.20, MotionAxis::Horizontal);
        assert_eq!(sel.len(), 1, "in-ROI horizontal crate must be selected");

        // Tighter roi_margin = 0.35 rejects cx = 400 (< 0.35 * 1280 = 448)
        let tighter = crate_det(vec![[260.0, 180.0, 540.0, 480.0]]);
        let (_, _, _, _, _, sel) =
            select_candidates(&tighter, w, h, &[], &hints, 1, 0.35, MotionAxis::Horizontal);
        assert!(
            sel.is_empty(),
            "crate outside tighter 0.35 margin must be rejected"
        );

        // Clamping: roi_margin = 0.01 clamps to 0.08 (0.08 * 1280 = 102.4);
        // roi_margin = 0.90 clamps to 0.35 (0.35 * 1280 = 448), so center crate (cx=640) still passes.
        let (_, _, _, _, _, sel) =
            select_candidates(&inside, w, h, &[], &hints, 1, 0.90, MotionAxis::Horizontal);
        assert_eq!(
            sel.len(),
            1,
            "clamped roi_margin=0.90->0.35 must still allow centered crate"
        );
    }

    #[test]
    fn select_candidates_enforces_vertical_roi_band_and_border() {
        let w = 1280usize;
        let h = 720usize;
        let hints = BTreeMap::new();

        // Out-of-ROI top: cy = 120 < 0.20 * 720 (144), y1 = 40 > my (32)
        let top_out = crate_det(vec![[480.0, 40.0, 800.0, 200.0]]);
        let (_, _, _, _, _, sel) =
            select_candidates(&top_out, w, h, &[], &hints, 1, 0.20, MotionAxis::Vertical);
        assert!(sel.is_empty(), "top out-of-ROI crate must be rejected");

        // Out-of-ROI bottom: cy = 600 > 0.80 * 720 (576), y2 = 680 < 688
        let bot_out = crate_det(vec![[480.0, 520.0, 800.0, 680.0]]);
        let (_, _, _, _, _, sel) =
            select_candidates(&bot_out, w, h, &[], &hints, 1, 0.20, MotionAxis::Vertical);
        assert!(sel.is_empty(), "bottom out-of-ROI crate must be rejected");

        // Inside vertical ROI band (cy = 360 in [144, 576], not clipped_y) -> accepted
        let inside = crate_det(vec![[480.0, 210.0, 800.0, 510.0]]);
        let (_, _, _, _, _, sel) =
            select_candidates(&inside, w, h, &[], &hints, 1, 0.20, MotionAxis::Vertical);
        assert_eq!(sel.len(), 1, "in-ROI vertical crate must be selected");
    }

    #[test]
    fn select_candidates_enforces_auto_roi_band_and_rejects_locked_tracks() {
        let w = 1280usize;
        let h = 720usize;
        let hints = BTreeMap::new();

        // Auto mode requires cx in [0.15*w, 0.85*w] ([192, 1088]) and cy in [0.15*h, 0.85*h] ([108, 612])
        let out_x = crate_det(vec![[70.0, 220.0, 280.0, 500.0]]); // cx = 175 < 192
        let (_, _, _, _, _, sel) =
            select_candidates(&out_x, w, h, &[], &hints, 1, 0.20, MotionAxis::Auto);
        assert!(
            sel.is_empty(),
            "auto mode must reject crate outside 15% x-band"
        );

        let out_y = crate_det(vec![[480.0, 40.0, 800.0, 170.0]]); // cy = 105 < 108
        let (_, _, _, _, _, sel) =
            select_candidates(&out_y, w, h, &[], &hints, 1, 0.20, MotionAxis::Auto);
        assert!(
            sel.is_empty(),
            "auto mode must reject crate outside 15% y-band"
        );

        let inside = crate_det(vec![[480.0, 210.0, 800.0, 510.0]]);
        let (_, _, _, _, _, sel) =
            select_candidates(&inside, w, h, &[], &hints, 1, 0.20, MotionAxis::Auto);
        assert_eq!(sel.len(), 1, "auto mode must select centered crate");

        // Overlapping locked track (IoU >= 0.35) -> rejected
        let locked_overlap = vec![[500, 220, 810, 520]];
        let (_, _, _, _, _, sel) = select_candidates(
            &inside,
            w,
            h,
            &locked_overlap,
            &hints,
            1,
            0.20,
            MotionAxis::Auto,
        );
        assert!(
            sel.is_empty(),
            "crate overlapping exported locked track must be rejected"
        );

        // Non-overlapping locked track -> still selected
        let locked_far = vec![[100, 100, 300, 300]];
        let (_, _, _, _, _, sel) = select_candidates(
            &inside,
            w,
            h,
            &locked_far,
            &hints,
            1,
            0.20,
            MotionAxis::Auto,
        );
        assert_eq!(
            sel.len(),
            1,
            "non-overlapping locked track must not block active crate"
        );
    }

    #[test]
    fn bug15_candidate_selection_boundary_trace() {
        let hints = BTreeMap::new();
        // Horizontal 1280x720: [50, 150, 350, 430] is clipped at left 4.5% edge (57.6) and cx=200 < 256
        let edge_box = crate_det(vec![[50.0, 150.0, 350.0, 430.0]]);
        let (_, _, _, _, _, sel) = select_candidates(
            &edge_box,
            1280,
            720,
            &[],
            &hints,
            1,
            0.20,
            MotionAxis::Horizontal,
        );
        assert!(
            sel.is_empty(),
            "[50,150,350,430] must fail horizontal edge & ROI band check"
        );

        let center_box = crate_det(vec![[450.0, 150.0, 750.0, 450.0]]);
        let (_, _, _, _, _, sel_ok) = select_candidates(
            &center_box,
            1280,
            720,
            &[],
            &hints,
            1,
            0.20,
            MotionAxis::Horizontal,
        );
        assert_eq!(sel_ok.len(), 1);
    }

    #[test]
    fn resolve_refine_motion_axis_matches_production_precedence() {
        assert_eq!(
            resolve_refine_motion_axis("vertical", true, "horizontal"),
            MotionAxis::Vertical
        );
        assert_eq!(
            resolve_refine_motion_axis("auto", true, "auto"),
            MotionAxis::Horizontal
        );
        assert_eq!(
            resolve_refine_motion_axis("auto", false, "vertical"),
            MotionAxis::Vertical
        );
        assert_eq!(
            resolve_refine_motion_axis("auto", false, "auto"),
            MotionAxis::Auto
        );
    }
}
