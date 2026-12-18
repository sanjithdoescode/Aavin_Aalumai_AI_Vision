use std::fs;

use aavin_core::{BgrImage, VARIANTS, variant_by_class};
use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use image::{ImageBuffer, Rgb};
use imageproc::drawing::{draw_filled_rect_mut, draw_hollow_rect_mut, draw_line_segment_mut};
use imageproc::rect::Rect;

pub const DEFAULT_HUD_HEIGHT: usize = 56;
const DEJAVU_BOLD_PATH: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf";
const DEJAVU_REGULAR_PATH: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf";

#[derive(Debug, Clone)]
pub struct PacketOverlayItem {
    pub bbox: [f32; 4],
    pub score: f32,
    pub class_id: i32,
}

#[derive(Debug, Clone)]
pub struct CrateOverlayItem {
    pub bbox: [i32; 4],
    pub is_active: bool,
    pub is_passed_locked: bool,
    pub track_id: Option<u64>,
    pub dominant_name: String,
    pub verified_packets: i64,
    pub verdict: String,
    pub gate_status: String,
    pub color_bgr: [u8; 3],
    pub packets: Vec<PacketOverlayItem>,
}

#[derive(Debug, Clone)]
pub struct HudOverlayInput<'a> {
    pub axis: &'a str,
    pub gate_x: f32,
    pub gate_y: f32,
    pub hud_height: usize,
    pub crates: &'a [CrateOverlayItem],
    pub verdict: &'a str,
    pub verified_packets: i64,
    pub verified_liters: f64,
    pub verified_value: f64,
    pub latency_ms: f64,
    pub banner_color_bgr: [u8; 3],
    pub conveyor_state: &'a str,
    pub is_stalled: bool,
}

/// Zero-copy BGR24 HUD renderer backed by `imageproc` + `ab_glyph`.
///
/// NOTE: Wraps `BgrImage::data` in-place as `ImageBuffer<Rgb<u8>, &mut [u8]>` so
/// `imageproc` primitives draw with zero allocation/copy; `bgr_px([b, g, r])` maps
/// channels verbatim to preserve OpenCV BGR byte order.
pub struct HudRenderer {
    font_bold: Option<FontVec>,
    font_regular: Option<FontVec>,
}

#[inline]
fn bgr_px(bgr: [u8; 3]) -> Rgb<u8> {
    Rgb(bgr)
}

fn load_font(path: &str) -> Option<FontVec> {
    let bytes = fs::read(path).ok()?;
    FontVec::try_from_vec(bytes).ok()
}

impl Default for HudRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl HudRenderer {
    pub fn new() -> Self {
        let font_bold = load_font(DEJAVU_BOLD_PATH);
        let font_regular = load_font(DEJAVU_REGULAR_PATH);
        Self {
            font_bold,
            font_regular,
        }
    }

    pub fn has_fonts(&self) -> bool {
        self.font_bold.is_some() || self.font_regular.is_some()
    }

    #[inline]
    fn pick_font(&self, bold: bool) -> Option<&FontVec> {
        if bold {
            self.font_bold.as_ref().or(self.font_regular.as_ref())
        } else {
            self.font_regular.as_ref().or(self.font_bold.as_ref())
        }
    }

    pub fn draw(&self, frame: &mut BgrImage, input: &HudOverlayInput<'_>) {
        let w = frame.width;
        let h = frame.height;
        if w == 0 || h == 0 {
            return;
        }
        let hud_h = input.hud_height.min(h);
        let wi = w as i32;
        let hi = h as i32;

        // 1. Axis-aware Conveyor Inspection Gate & ROI zone guide
        {
            let mut img = make_bgr_canvas(frame);
            if input.axis == "horizontal" {
                let rx1 = ((w as f64) * 0.16) as i32;
                let rx2 = ((w as f64) * 0.84) as i32;
                let gx = input.gate_x.clamp(0.0, (w.saturating_sub(1)) as f32);
                draw_line_segment_mut(
                    &mut img,
                    (gx, (hud_h + 2).min(h.saturating_sub(1)) as f32),
                    (gx, h.saturating_sub(4) as f32),
                    bgr_px([100, 116, 139]),
                );
                draw_thick_rect(&mut img, rx1, hud_h as i32 + 6, rx2, hi - 6, [71, 85, 105], 1);
            } else {
                let gy = input
                    .gate_y
                    .clamp(hud_h as f32, h.saturating_sub(1) as f32);
                draw_line_segment_mut(
                    &mut img,
                    (10.0, gy),
                    (w.saturating_sub(10) as f32, gy),
                    bgr_px([100, 116, 139]),
                );
            }
        }
        if input.axis == "horizontal" {
            let rx1 = ((w as f64) * 0.16) as i32;
            self.draw_text(
                frame,
                false,
                11.5,
                rx1 + 8,
                hud_h as i32 + 20,
                "INSPECTION ROI",
                [148, 163, 184],
            );
        } else {
            let gy = input.gate_y.clamp(hud_h as f32 + 12.0, h.saturating_sub(1) as f32) as i32;
            self.draw_text(
                frame,
                false,
                10.5,
                wi - 195,
                gy - 6,
                "CONVEYOR INSPECTION GATE",
                [148, 163, 184],
            );
        }

        // 2. Render crates & packets (strict crate-by-crate separation)
        for c in input.crates {
            let [bx1, by1, bx2, by2] = c.bbox;
            let color = if c.is_active {
                c.color_bgr
            } else {
                [148, 163, 184]
            };
            let thickness = if c.is_active { 3 } else { 1 };

            {
                let mut img = make_bgr_canvas(frame);
                draw_thick_rect(&mut img, bx1, by1, bx2, by2, color, thickness);
                if c.is_active {
                    let cw = (bx2 - bx1).max(0);
                    let ch = (by2 - by1).max(0);
                    let blen = 24.min(cw / 4).min(ch / 4);
                    if blen > 0 {
                        draw_corner_brackets(&mut img, bx1, by1, bx2, by2, blen, [255, 255, 255], 4);
                    }
                }
            }

            if c.is_active {
                let tid_str = c
                    .track_id
                    .map(|id| format!("#{id} "))
                    .unwrap_or_default();
                let act_prefix = if c.is_passed_locked {
                    format!("PASS LOCKED {tid_str}")
                } else {
                    format!("ACTIVE {tid_str}")
                };
                let label = format!(
                    "[{act_prefix}] {}: {} Pkts | {}",
                    c.dominant_name, c.verified_packets, c.verdict
                );
                let (lw, lh) = self.measure_text(false, 13.0, &label);
                let lbl_y = (hud_h as i32 + lh + 4).max(by1 - 6);
                {
                    let mut img = make_bgr_canvas(frame);
                    fill_rect_clamped(
                        &mut img,
                        bx1,
                        lbl_y - lh - 4,
                        bx1 + lw + 8,
                        lbl_y + 4,
                        color,
                    );
                }
                self.draw_text(frame, false, 13.0, bx1 + 4, lbl_y, &label, [255, 255, 255]);

                for p in &c.packets {
                    let px1 = p.bbox[0] as i32;
                    let py1 = (p.bbox[1] as i32).max(hud_h as i32 + 2);
                    let px2 = p.bbox[2] as i32;
                    let py2 = p.bbox[3] as i32;
                    let p_info = variant_by_class(p.class_id).unwrap_or(&VARIANTS[2]);
                    let p_col = p_info.color_bgr;
                    let tag = p_info.name.split_whitespace().next().unwrap_or("Pkt");
                    let p_txt = format!("{tag} {:.2}", p.score);
                    let (tw, th) = self.measure_text(false, 10.8, &p_txt);
                    {
                        let mut img = make_bgr_canvas(frame);
                        draw_thick_rect(&mut img, px1, py1, px2, py2, p_col, 2);
                        fill_rect_clamped(
                            &mut img,
                            px1,
                            py1,
                            px1 + tw + 4,
                            py1 + th + 4,
                            p_col,
                        );
                    }
                    self.draw_text(
                        frame,
                        false,
                        10.8,
                        px1 + 2,
                        py1 + th + 1,
                        &p_txt,
                        [255, 255, 255],
                    );
                }
            } else {
                let q_lbl = format!(
                    "[{}] {}: {} Pkts",
                    c.gate_status, c.dominant_name, c.verified_packets
                );
                let (lw, lh) = self.measure_text(false, 12.0, &q_lbl);
                let lbl_y = (hud_h as i32 + lh + 4).max(by1 - 6);
                let (q_bg, q_fg) = if c.is_passed_locked {
                    ([16, 160, 24], [255, 255, 255])
                } else {
                    ([51, 65, 85], [226, 232, 240])
                };
                {
                    let mut img = make_bgr_canvas(frame);
                    fill_rect_clamped(
                        &mut img,
                        bx1,
                        lbl_y - lh - 4,
                        bx1 + lw + 6,
                        lbl_y + 4,
                        q_bg,
                    );
                }
                self.draw_text(frame, false, 12.0, bx1 + 3, lbl_y, &q_lbl, q_fg);

                let mut img = make_bgr_canvas(frame);
                for p in &c.packets {
                    draw_thick_rect(
                        &mut img,
                        p.bbox[0] as i32,
                        p.bbox[1] as i32,
                        p.bbox[2] as i32,
                        p.bbox[3] as i32,
                        [100, 116, 139],
                        1,
                    );
                }
            }
        }

        // 3. Top banner (alpha blend 0.92 banner / 0.08 frame on top hud_height rows only)
        blend_top_banner(frame, hud_h, input.banner_color_bgr, 0.92);
        {
            let mut img = make_bgr_canvas(frame);
            if hud_h < h {
                draw_line_segment_mut(
                    &mut img,
                    (0.0, hud_h as f32),
                    (w.saturating_sub(1) as f32, hud_h as f32),
                    bgr_px([255, 255, 255]),
                );
            }
            let motion_bg = if input.conveyor_state == "MOVING" {
                [16, 150, 20]
            } else {
                [200, 110, 0]
            };
            fill_rect_clamped(&mut img, wi - 180, 8, wi - 10, 46, motion_bg);
        }

        let title = format!("AAVIN VISION: {}", input.verdict);
        self.draw_text(frame, true, 16.5, 12, 24, &title, [255, 255, 255]);

        let crate_count_str = if input.crates.len() > 1 {
            format!(" | Total Crates in View: {}", input.crates.len())
        } else {
            String::new()
        };
        let breakdown = format!(
            "Crate: {} pkts | Vol: {:.1}L | Val: Rs.{:.0} | Latency: {:.1}ms{}",
            input.verified_packets,
            input.verified_liters,
            input.verified_value,
            input.latency_ms,
            crate_count_str
        );
        self.draw_text(frame, false, 12.0, 12, 46, &breakdown, [226, 232, 240]);

        let belt_lbl = format!("BELT: {}", input.conveyor_state);
        self.draw_text(frame, true, 13.5, wi - 172, 32, &belt_lbl, [255, 255, 255]);

        // 4. Stalled feed banner
        if input.is_stalled {
            let banner_y = hi / 2;
            {
                let mut img = make_bgr_canvas(frame);
                fill_rect_clamped(
                    &mut img,
                    20,
                    banner_y - 28,
                    wi - 20,
                    banner_y + 28,
                    [15, 23, 42],
                );
                draw_thick_rect(
                    &mut img,
                    20,
                    banner_y - 28,
                    wi - 20,
                    banner_y + 28,
                    [0, 140, 255],
                    2,
                );
            }
            self.draw_text(
                frame,
                true,
                18.5,
                40,
                banner_y - 2,
                "VIDEO ENDED / FEED PAUSED",
                [255, 255, 255],
            );
            self.draw_text(
                frame,
                false,
                12.5,
                40,
                banner_y + 18,
                "Waiting for stream reconnect or video source restart.",
                [200, 200, 200],
            );
        }
    }

    fn measure_text(&self, bold: bool, px_size: f32, text: &str) -> (i32, i32) {
        let Some(font) = self.pick_font(bold) else {
            return ((text.len() as f32 * px_size * 0.56) as i32, px_size as i32);
        };
        let scale = PxScale::from(px_size);
        let scaled = font.as_scaled(scale);
        let mut width = 0.0f32;
        let mut prev = None;
        for ch in text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                width += scaled.kern(p, gid);
            }
            width += scaled.h_advance(gid);
            prev = Some(gid);
        }
        (width.ceil() as i32, (scaled.ascent() * 0.92).ceil() as i32)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &self,
        frame: &mut BgrImage,
        bold: bool,
        px_size: f32,
        x: i32,
        baseline_y: i32,
        text: &str,
        color_bgr: [u8; 3],
    ) {
        let Some(font) = self.pick_font(bold) else {
            return;
        };
        let scale = PxScale::from(px_size);
        let scaled = font.as_scaled(scale);
        let mut caret_x = x as f32;
        let mut prev = None;
        let w = frame.width as i32;
        let h = frame.height as i32;

        for ch in text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                caret_x += scaled.kern(p, gid);
            }
            let glyph = gid.with_scale_and_position(scale, point(caret_x, baseline_y as f32));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                outlined.draw(|gx, gy, cov| {
                    if cov <= 0.01 {
                        return;
                    }
                    let px = bounds.min.x as i32 + gx as i32;
                    let py = bounds.min.y as i32 + gy as i32;
                    if px >= 0 && px < w && py >= 0 && py < h {
                        let a = cov.clamp(0.0, 1.0);
                        let inv = 1.0 - a;
                        let idx = (py as usize * frame.width + px as usize) * 3;
                        frame.data[idx] =
                            (color_bgr[0] as f32 * a + frame.data[idx] as f32 * inv).round() as u8;
                        frame.data[idx + 1] =
                            (color_bgr[1] as f32 * a + frame.data[idx + 1] as f32 * inv).round()
                                as u8;
                        frame.data[idx + 2] =
                            (color_bgr[2] as f32 * a + frame.data[idx + 2] as f32 * inv).round()
                                as u8;
                    }
                });
            }
            caret_x += scaled.h_advance(gid);
            prev = Some(gid);
        }
    }
}

fn make_bgr_canvas(frame: &mut BgrImage) -> ImageBuffer<Rgb<u8>, &mut [u8]> {
    ImageBuffer::from_raw(frame.width as u32, frame.height as u32, frame.data.as_mut_slice())
        .expect("BgrImage buffer length matches width * height * 3")
}

fn blend_top_banner(frame: &mut BgrImage, hud_h: usize, color_bgr: [u8; 3], alpha: f32) {
    let inv = 1.0 - alpha;
    let cb = color_bgr[0] as f32 * alpha;
    let cg = color_bgr[1] as f32 * alpha;
    let cr = color_bgr[2] as f32 * alpha;
    let end = hud_h.min(frame.height) * frame.width * 3;
    for px in frame.data[..end].chunks_exact_mut(3) {
        px[0] = (cb + px[0] as f32 * inv).round().clamp(0.0, 255.0) as u8;
        px[1] = (cg + px[1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
        px[2] = (cr + px[2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    }
}

fn fill_rect_clamped(
    img: &mut ImageBuffer<Rgb<u8>, &mut [u8]>,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    color_bgr: [u8; 3],
) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let lx = x1.clamp(0, w);
    let rx = x2.clamp(0, w);
    let ty = y1.clamp(0, h);
    let by = y2.clamp(0, h);
    if rx > lx && by > ty {
        draw_filled_rect_mut(
            img,
            Rect::at(lx, ty).of_size((rx - lx) as u32, (by - ty) as u32),
            bgr_px(color_bgr),
        );
    }
}

fn draw_thick_rect(
    img: &mut ImageBuffer<Rgb<u8>, &mut [u8]>,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    color_bgr: [u8; 3],
    thickness: i32,
) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let px = bgr_px(color_bgr);
    for t in 0..thickness.max(1) {
        let lx = (x1 + t).clamp(0, w.saturating_sub(1));
        let ty = (y1 + t).clamp(0, h.saturating_sub(1));
        let rx = (x2 - t).clamp(0, w.saturating_sub(1));
        let by = (y2 - t).clamp(0, h.saturating_sub(1));
        if rx > lx && by > ty {
            draw_hollow_rect_mut(
                img,
                Rect::at(lx, ty).of_size((rx - lx + 1) as u32, (by - ty + 1) as u32),
                px,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_corner_brackets(
    img: &mut ImageBuffer<Rgb<u8>, &mut [u8]>,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    blen: i32,
    color_bgr: [u8; 3],
    thickness: i32,
) {
    let h = thickness / 2;
    // Top-left
    fill_rect_clamped(img, x1 - h, y1 - h, x1 + blen, y1 - h + thickness, color_bgr);
    fill_rect_clamped(img, x1 - h, y1 - h, x1 - h + thickness, y1 + blen, color_bgr);
    // Top-right
    fill_rect_clamped(img, x2 - blen, y1 - h, x2 + h, y1 - h + thickness, color_bgr);
    fill_rect_clamped(img, x2 - h, y1 - h, x2 - h + thickness, y1 + blen, color_bgr);
    // Bottom-left
    fill_rect_clamped(img, x1 - h, y2 - h, x1 + blen, y2 - h + thickness, color_bgr);
    fill_rect_clamped(img, x1 - h, y2 - blen, x1 - h + thickness, y2 + h, color_bgr);
    // Bottom-right
    fill_rect_clamped(img, x2 - blen, y2 - h, x2 + h, y2 - h + thickness, color_bgr);
    fill_rect_clamped(img, x2 - h, y2 - blen, x2 - h + thickness, y2 + h, color_bgr);
}
