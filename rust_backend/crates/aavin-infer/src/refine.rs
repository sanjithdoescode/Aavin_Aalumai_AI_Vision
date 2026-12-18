use std::collections::{BTreeMap, BTreeSet};

use aavin_core::{BgrImage, is_crate_class, is_crate_sized_packet_box, variant_by_class};
use aavin_track::{
    Detections, dedup_packet_detections, enhance_crate_crop_for_inference, fuse_tta_packet_views,
};
use anyhow::Result;

use crate::engine::{InferenceEngine, MODEL_IN_H, MODEL_IN_W, Nv12ColorSpec};

#[derive(Debug, Clone, Copy)]
pub struct RefineOptions {
    pub conf_thresh: f32,
    pub max_crops: usize,
    pub enable_crop_enhance: bool,
    pub enable_tta: bool,
    pub allow_tta: bool,
    pub disable_refine: bool,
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

fn select_candidates(
    pass1: &Detections,
    img_w: usize,
    img_h: usize,
    locked_boxes: &[[i32; 4]],
    dom_hints: &BTreeMap<(i32, i32), String>,
    max_crops: usize,
) -> (
    Vec<usize>,
    Vec<usize>,
    BTreeMap<usize, usize>,
    BTreeMap<usize, Vec<usize>>,
    BTreeSet<usize>,
    Vec<(usize, Option<String>)>,
) {
    let crate_indices: Vec<usize> = (0..pass1.len())
        .filter(|&i| is_crate_class(pass1.classes[i]))
        .collect();
    let pkt_indices: Vec<usize> = (0..pass1.len())
        .filter(|&i| !is_crate_class(pass1.classes[i]) && variant_by_class(pass1.classes[i]).is_some())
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
    let edge_x = 16.0f32.max(fw * 0.03);
    let edge_y = 16.0f32.max(fh * 0.03);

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
        if cb[0] <= edge_x || cb[2] >= fw - edge_x || cb[1] <= edge_y || cb[3] >= fh - edge_y {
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
    (crate_indices, pkt_indices, pkt_assigned, crate_p1_pkts, dropped_p1, selected)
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
    if opts.disable_refine || pass1.is_empty() || frame_bgr.data.is_empty() {
        return Ok(pass1.clone());
    }
    let img_w = frame_bgr.width;
    let img_h = frame_bgr.height;
    let (src_img, use_hq) = match hq_frame_bgr {
        Some(hq) if !hq.data.is_empty() && hq.width > img_w && hq.height > img_h => (hq, true),
        _ => (frame_bgr, false),
    };
    let scale_x = if use_hq { src_img.width as f64 / img_w.max(1) as f64 } else { 1.0 };
    let scale_y = if use_hq { src_img.height as f64 / img_h.max(1) as f64 } else { 1.0 };

    let (crate_indices, pkt_indices, pkt_assigned, crate_p1_pkts, dropped_p1, selected) =
        select_candidates(pass1, img_w, img_h, locked_boxes, dom_hints, opts.max_crops);
    if selected.is_empty() && dropped_p1.is_empty() {
        return Ok(pass1.clone());
    }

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

        let (active_img, ax1, ay1, aw, ah) = if let Some(ref enh) = enh_crop_opt {
            (enh, 0i32, 0i32, enh.width as i32, enh.height as i32)
        } else {
            (src_img, sx1 as i32, sy1 as i32, src_cw as i32, src_ch as i32)
        };

        let raw = engine.predict_bgr_crop_raw(active_img, ax1, ay1, aw, ah, rescue_conf)?;
        let hi = filter_high_conf(&raw, crop_conf);
        let mut valid_p2 = map_and_filter(&hi, src_cw, src_ch, sx1, sy1, scale_x, scale_y, cb);

        let p2_r1l_pre = valid_p2.iter().filter(|x| x.2 == 4).count();
        let p2_b200_pre = valid_p2.iter().filter(|x| x.2 == 3).count();
        let p1_list = &crate_p1_pkts[&ci];
        let p1_count = p1_list.len();

        if opts.enable_tta
            && opts.allow_tta
            && rank_idx == 0
            && !matches!(dom_hint.as_deref(), Some("red_1000") | Some("blue_200"))
            && p2_r1l_pre < 6
            && p2_b200_pre < 6
            && (15..24).contains(&valid_p2.len())
        {
            let flip = {
                let c_orig = active_img.crop(
                    ax1.max(0) as usize,
                    ay1.max(0) as usize,
                    (ax1 + aw).max(0) as usize,
                    (ay1 + ah).max(0) as usize,
                );
                let mut f = BgrImage::new(c_orig.width, c_orig.height, 0);
                for y in 0..c_orig.height {
                    for x in 0..c_orig.width {
                        f.set_pixel(c_orig.width - 1 - x, y, c_orig.pixel(x, y));
                    }
                }
                engine.predict_bgr_crop_raw(&f, 0, 0, f.width as i32, f.height as i32, rescue_conf)?
            };
            let fused = fuse_tta_packet_views(&raw, &flip, MODEL_IN_W as f32, crop_conf, rescue_conf, 0.35);
            let valid_tta = map_and_filter(&fused, src_cw, src_ch, sx1, sy1, scale_x, scale_y, cb);
            if valid_tta.len() >= valid_p2.len() {
                valid_p2 = valid_tta;
            }
        }

        let p1_r1l = p1_list.iter().filter(|&&pi| pass1.classes[pi] == 4).count();
        let p2_r1l = valid_p2.iter().filter(|x| x.2 == 4).count();
        let p2_r500 = valid_p2.iter().filter(|x| x.2 == 5).count();
        if (p1_r1l >= 3 || dom_hint.as_deref() == Some("red_1000")) && p2_r500 > p2_r1l {
            continue;
        }

        if !valid_p2.is_empty()
            && (valid_p2.len() >= p1_count || (did_enh && valid_p2.len() >= p1_count.saturating_sub(1).max(2)))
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
/// When `engine.has_batched_tta()` is enabled, Pass-2 + H-flip TTA execute in a single
/// `batch=2` TensorRT call directly from NV12 VRAM planes.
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
        select_candidates(pass1, logical_w, logical_h, locked_boxes, dom_hints, opts.max_crops);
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

        let (raw, tta_flip_opt) = if may_tta && engine.has_batched_tta() {
            let (orig, flip) = engine.predict_nv12_crop_tta_pair_raw(
                y_ptr, y_stride, uv_ptr, uv_stride,
                src_w as i32, src_h as i32,
                sx1 as i32, sy1 as i32, src_cw as i32, src_ch as i32,
                color, rescue_conf,
            )?;
            (orig, Some(flip))
        } else {
            let orig = engine.predict_nv12_crop_raw(
                y_ptr, y_stride, uv_ptr, uv_stride,
                src_w as i32, src_h as i32,
                sx1 as i32, sy1 as i32, src_cw as i32, src_ch as i32,
                color, rescue_conf,
            )?;
            (orig, None)
        };

        let hi = filter_high_conf(&raw, crop_conf);
        let mut valid_p2 = map_and_filter(&hi, src_cw, src_ch, sx1, sy1, scale_x, scale_y, cb);
        let p2_r1l_pre = valid_p2.iter().filter(|x| x.2 == 4).count();
        let p2_b200_pre = valid_p2.iter().filter(|x| x.2 == 3).count();
        let p1_list = &crate_p1_pkts[&ci];
        let p1_count = p1_list.len();

        if may_tta && p2_r1l_pre < 6 && p2_b200_pre < 6 && (15..24).contains(&valid_p2.len()) {
            let flip = if let Some(precomputed) = tta_flip_opt {
                precomputed
            } else {
                let (_o, f) = engine.predict_nv12_crop_tta_pair_raw(
                    y_ptr, y_stride, uv_ptr, uv_stride,
                    src_w as i32, src_h as i32,
                    sx1 as i32, sy1 as i32, src_cw as i32, src_ch as i32,
                    color, rescue_conf,
                )?;
                f
            };
            let fused = fuse_tta_packet_views(&raw, &flip, MODEL_IN_W as f32, crop_conf, rescue_conf, 0.35);
            let valid_tta = map_and_filter(&fused, src_cw, src_ch, sx1, sy1, scale_x, scale_y, cb);
            if valid_tta.len() >= valid_p2.len() {
                valid_p2 = valid_tta;
            }
        }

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
