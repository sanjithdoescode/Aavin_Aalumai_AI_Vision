use aavin_core::is_crate_class;

use crate::hungarian::linear_sum_assignment;

#[derive(Debug, Clone)]
pub struct Detections {
    pub boxes: Vec<[f32; 4]>,
    pub scores: Vec<f32>,
    pub classes: Vec<i32>,
}

impl Detections {
    pub fn empty() -> Self {
        Self {
            boxes: Vec::new(),
            scores: Vec::new(),
            classes: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.boxes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }
}

#[inline]
fn box_is_valid(b: [f32; 4]) -> bool {
    b.iter().all(|v| v.is_finite()) && b[2] > b[0] && b[3] > b[1]
}

#[inline]
fn box_area(b: [f32; 4]) -> f32 {
    if !box_is_valid(b) {
        return 0.0;
    }
    (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0)
}

#[inline]
fn box_inter(a: [f32; 4], b: [f32; 4]) -> f32 {
    if !box_is_valid(a) || !box_is_valid(b) {
        return 0.0;
    }
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let inter = w * h;
    if inter.is_finite() { inter } else { 0.0 }
}

/// Stable descending score sort (`mergesort` parity with NumPy `argsort(-scores, kind="mergesort")`).
fn mergesort_desc_indices(scores: &[f32]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..scores.len()).collect();
    // Rust slice::sort_by is stable (drift/timsort), preserving tie order identically to mergesort.
    order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
    order
}

/// Exact port of `AIModelEngine._nms_indices`.
pub fn nms_indices(boxes: &[[f32; 4]], scores: &[f32], iou_thresh: f32) -> Vec<usize> {
    nms_indices_with_iomin(boxes, scores, iou_thresh, None)
}

fn nms_indices_with_iomin(
    boxes: &[[f32; 4]],
    scores: &[f32],
    iou_thresh: f32,
    iomin_thresh: Option<f32>,
) -> Vec<usize> {
    let n = boxes.len();
    if n <= 1 {
        return (0..n).collect();
    }
    let order = mergesort_desc_indices(scores);
    let mut keep = vec![true; n];
    let mut out = Vec::new();
    for i in 0..n {
        if !keep[i] {
            continue;
        }
        let oi = order[i];
        out.push(oi);
        let bi = boxes[oi];
        let ai = box_area(bi);
        for j in (i + 1)..n {
            if !keep[j] {
                continue;
            }
            let oj = order[j];
            let bj = boxes[oj];
            let inter = box_inter(bi, bj);
            let aj = box_area(bj);
            let union = ai + aj - inter;
            let min_a = ai.min(aj);
            let iou = if union > 0.0 { inter / union } else { 0.0 };
            let iomin = if min_a > 0.0 { inter / min_a } else { 0.0 };
            if iou > iou_thresh || iomin_thresh.is_some_and(|thr| iomin >= thr) {
                keep[j] = false;
            }
        }
    }
    out
}

fn median_f32(vals: &[f32]) -> f32 {
    let mut s = vals.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let n = s.len();
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        s[n / 2]
    } else {
        0.5 * (s[n / 2 - 1] + s[n / 2])
    }
}

/// Exact port of `web_dashboard/app.py:dedup_packet_detections`.
pub fn dedup_packet_detections(
    boxes: &[[f32; 4]],
    scores: &[f32],
    classes: &[i32],
    iou_thr: f32,
    iomin_thr: f32,
) -> Detections {
    if boxes.is_empty() {
        return Detections::empty();
    }

    let mut b = Vec::with_capacity(boxes.len());
    let mut s = Vec::with_capacity(boxes.len());
    let mut c = Vec::with_capacity(boxes.len());
    for i in 0..boxes.len().min(scores.len()).min(classes.len()) {
        if box_is_valid(boxes[i]) && scores[i].is_finite() {
            b.push(boxes[i]);
            s.push(scores[i]);
            c.push(classes[i]);
        }
    }
    if b.is_empty() {
        return Detections::empty();
    }
    let mut areas: Vec<f32> = b.iter().copied().map(box_area).collect();

    if b.len() >= 6 {
        let med_area = median_f32(&areas);
        if med_area > 0.0 {
            let valid: Vec<usize> = (0..b.len())
                .filter(|&i| {
                    let score_gate = if c[i] == 4 { 0.55f32 } else { 0.72f32 };
                    areas[i] <= 2.6 * med_area && (areas[i] <= 2.0 * med_area || s[i] >= score_gate)
                })
                .collect();
            if !valid.is_empty() {
                b = valid.iter().map(|&i| b[i]).collect();
                s = valid.iter().map(|&i| s[i]).collect();
                c = valid.iter().map(|&i| c[i]).collect();
                areas = valid.iter().map(|&i| areas[i]).collect();
            }
        }
    }

    if b.len() <= 1 {
        return Detections {
            boxes: b,
            scores: s,
            classes: c,
        };
    }

    let order = mergesort_desc_indices(&s);
    let b: Vec<[f32; 4]> = order.iter().map(|&i| b[i]).collect();
    let s: Vec<f32> = order.iter().map(|&i| s[i]).collect();
    let c: Vec<i32> = order.iter().map(|&i| c[i]).collect();
    let areas: Vec<f32> = order.iter().map(|&i| areas[i]).collect();

    let n = b.len();
    let mut keep = vec![true; n];
    for i in 0..n {
        if !keep[i] {
            continue;
        }
        for j in (i + 1)..n {
            if !keep[j] {
                continue;
            }
            let inter = box_inter(b[i], b[j]);
            let union = areas[i] + areas[j] - inter;
            let min_a = areas[i].min(areas[j]);
            let iou = if union > 0.0 { inter / union } else { 0.0 };
            let iomin = if min_a > 0.0 { inter / min_a } else { 0.0 };
            if iou >= iou_thr || iomin >= iomin_thr {
                keep[j] = false;
            }
        }
    }

    Detections {
        boxes: (0..n).filter(|&i| keep[i]).map(|i| b[i]).collect(),
        scores: (0..n).filter(|&i| keep[i]).map(|i| s[i]).collect(),
        classes: (0..n).filter(|&i| keep[i]).map(|i| c[i]).collect(),
    }
}

/// Exact port of `AIModelEngine._postprocess_detections`.
pub fn postprocess_detections(
    boxes: &[[f32; 4]],
    scores: &[f32],
    classes: &[i32],
    img_w: usize,
    img_h: usize,
    conf_thresh: f32,
    crate_thresh: f32,
) -> Detections {
    if boxes.is_empty() || img_w == 0 || img_h == 0 {
        return Detections::empty();
    }
    let img_area = img_w.saturating_mul(img_h).max(1) as f32;

    let mut cb = Vec::new();
    let mut cs = Vec::new();
    let mut cc = Vec::new();
    let mut pb = Vec::new();
    let mut ps = Vec::new();
    let mut pc = Vec::new();

    for i in 0..boxes.len().min(scores.len()).min(classes.len()) {
        let bx = boxes[i];
        let sc = scores[i];
        let cl = classes[i];
        if !sc.is_finite() || !bx.iter().all(|v| v.is_finite()) {
            continue;
        }
        let bw = bx[2] - bx[0];
        let bh = bx[3] - bx[1];
        if !bw.is_finite() || !bh.is_finite() || bw < 8.0 || bh < 8.0 {
            continue;
        }
        let crate_flag = is_crate_class(cl);
        if !crate_flag && bw * bh > 0.35 * img_area {
            continue;
        }
        let thr = if crate_flag {
            crate_thresh
        } else {
            conf_thresh
        };
        if sc < thr {
            continue;
        }
        if crate_flag {
            cb.push(bx);
            cs.push(sc);
            cc.push(cl);
        } else {
            pb.push(bx);
            ps.push(sc);
            pc.push(cl);
        }
    }

    let mut out_b = Vec::new();
    let mut out_s = Vec::new();
    let mut out_c = Vec::new();

    if !cb.is_empty() {
        let idx = nms_indices_with_iomin(&cb, &cs, 0.55, Some(0.75));
        for i in idx {
            out_b.push(cb[i]);
            out_s.push(cs[i]);
            out_c.push(cc[i]);
        }
    }
    if !pb.is_empty() {
        let p = dedup_packet_detections(&pb, &ps, &pc, 0.58, 0.80);
        out_b.extend(p.boxes);
        out_s.extend(p.scores);
        out_c.extend(p.classes);
    }

    if out_b.is_empty() {
        return Detections::empty();
    }

    let order = mergesort_desc_indices(&out_s);
    Detections {
        boxes: order.iter().map(|&i| out_b[i]).collect(),
        scores: order.iter().map(|&i| out_s[i]).collect(),
        classes: order.iter().map(|&i| out_c[i]).collect(),
    }
}

/// Exact port of `web_dashboard/app.py:fuse_tta_packet_views`.
pub fn fuse_tta_packet_views(
    orig: &Detections,
    flip: &Detections,
    img_w: f32,
    high_conf: f32,
    rescue_conf: f32,
    match_iou: f32,
) -> Detections {
    if !img_w.is_finite() || img_w <= 0.0 {
        return Detections::empty();
    }
    let mut ob = Vec::new();
    let mut os = Vec::new();
    let mut oc = Vec::new();
    for i in 0..orig.len() {
        if orig.scores[i].is_finite()
            && orig.scores[i] >= rescue_conf
            && box_is_valid(orig.boxes[i])
        {
            ob.push(orig.boxes[i]);
            os.push(orig.scores[i]);
            oc.push(orig.classes[i]);
        }
    }

    let mut fb = Vec::new();
    let mut fs = Vec::new();
    let mut fc = Vec::new();
    for i in 0..flip.len() {
        let b = flip.boxes[i];
        if flip.scores[i].is_finite() && flip.scores[i] >= rescue_conf && box_is_valid(b) {
            let flipped = [img_w - b[2], b[1], img_w - b[0], b[3]];
            if box_is_valid(flipped) {
                fb.push(flipped);
                fs.push(flip.scores[i]);
                fc.push(flip.classes[i]);
            }
        }
    }

    let mut fused_b = Vec::new();
    let mut fused_s = Vec::new();
    let mut fused_c = Vec::new();
    let mut matched_o = vec![false; ob.len()];
    let mut matched_f = vec![false; fb.len()];

    if !ob.is_empty() && !fb.is_empty() {
        let rows = ob.len();
        let cols = fb.len();
        let mut iou_mat = vec![0.0f32; rows * cols];
        let mut neg_iou = vec![0.0f64; rows * cols];
        for r in 0..rows {
            let oa = box_area(ob[r]);
            for c in 0..cols {
                let inter = box_inter(ob[r], fb[c]);
                let union = oa + box_area(fb[c]) - inter;
                let iou = if union > 0.0 { inter / union } else { 0.0 };
                iou_mat[r * cols + c] = iou;
                neg_iou[r * cols + c] = -(iou as f64);
            }
        }
        for (r, c) in linear_sum_assignment(rows, cols, &neg_iou) {
            if iou_mat[r * cols + c] >= match_iou {
                matched_o[r] = true;
                matched_f[c] = true;
                let s1 = os[r];
                let s2 = fs[c];
                let w_sum = (s1 + s2).max(1e-6);
                let b_fused = [
                    (s1 * ob[r][0] + s2 * fb[c][0]) / w_sum,
                    (s1 * ob[r][1] + s2 * fb[c][1]) / w_sum,
                    (s1 * ob[r][2] + s2 * fb[c][2]) / w_sum,
                    (s1 * ob[r][3] + s2 * fb[c][3]) / w_sum,
                ];
                let c_fused = if s1 >= s2 { oc[r] } else { fc[c] };
                let s_fused = if s1.max(s2) >= high_conf {
                    s1.max(s2)
                } else {
                    (0.5 * (s1 + s2) + 0.12).min(0.95)
                };
                fused_b.push(b_fused);
                fused_s.push(s_fused);
                fused_c.push(c_fused);
            }
        }
    }

    for i in 0..ob.len() {
        if !matched_o[i] && os[i] >= high_conf {
            fused_b.push(ob[i]);
            fused_s.push(os[i]);
            fused_c.push(oc[i]);
        }
    }

    let flip_solo_min = 0.46f32.max(high_conf + 0.10);
    for j in 0..fb.len() {
        if !matched_f[j] && fs[j] >= flip_solo_min {
            fused_b.push(fb[j]);
            fused_s.push(fs[j]);
            fused_c.push(fc[j]);
        }
    }

    if fused_b.is_empty() {
        return Detections::empty();
    }
    dedup_packet_detections(&fused_b, &fused_s, &fused_c, 0.58, 0.80)
}
