use std::collections::{HashMap, VecDeque};
use std::fs;
use std::sync::Mutex;

use aavin_core::{BgrImage, VARIANTS, variant_by_class};
use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont, point};
use image::{ImageBuffer, Rgb};
use imageproc::drawing::{draw_filled_rect_mut, draw_hollow_rect_mut, draw_line_segment_mut};
use imageproc::rect::Rect;

pub const DEFAULT_HUD_HEIGHT: usize = 56;
pub const MAX_GLYPH_CACHE_ENTRIES: usize = 2048;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphCacheKey {
    bold: bool,
    px_size_tenths: u16,
    glyph_id: GlyphId,
}

#[derive(Debug, Clone)]
struct CachedGlyph {
    min_x: i32,
    min_y: i32,
    width: u32,
    height: u32,
    /// Row-major `u8` alpha coverage mask (`0..=255`), length = `width * height`.
    coverage: Vec<u8>,
}

struct GlyphCache {
    max_entries: usize,
    entries: HashMap<GlyphCacheKey, CachedGlyph>,
    order: VecDeque<GlyphCacheKey>,
    rasterizations: u64,
}

impl GlyphCache {
    fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(1);
        Self {
            max_entries: cap,
            entries: HashMap::with_capacity(cap.min(512)),
            order: VecDeque::with_capacity(cap.min(512)),
            rasterizations: 0,
        }
    }

    fn get_or_rasterize(
        &mut self,
        font: &FontVec,
        key: GlyphCacheKey,
        scale: PxScale,
    ) -> &CachedGlyph {
        if !self.entries.contains_key(&key) {
            self.rasterizations += 1;
            let glyph = key.glyph_id.with_scale_and_position(scale, point(0.0, 0.0));
            let cached = if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                let width = bounds.width().ceil().max(0.0) as u32;
                let height = bounds.height().ceil().max(0.0) as u32;
                if width == 0 || height == 0 {
                    CachedGlyph {
                        min_x: 0,
                        min_y: 0,
                        width: 0,
                        height: 0,
                        coverage: Vec::new(),
                    }
                } else {
                    let mut coverage = vec![0u8; (width * height) as usize];
                    outlined.draw(|gx, gy, cov| {
                        if cov > 0.01 && gx < width && gy < height {
                            coverage[(gy * width + gx) as usize] =
                                (cov.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        }
                    });
                    CachedGlyph {
                        min_x: bounds.min.x as i32,
                        min_y: bounds.min.y as i32,
                        width,
                        height,
                        coverage,
                    }
                }
            } else {
                CachedGlyph {
                    min_x: 0,
                    min_y: 0,
                    width: 0,
                    height: 0,
                    coverage: Vec::new(),
                }
            };
            while self.entries.len() >= self.max_entries {
                if let Some(evicted) = self.order.pop_front() {
                    self.entries.remove(&evicted);
                } else {
                    break;
                }
            }
            self.order.push_back(key);
            self.entries.insert(key, cached);
        }
        self.entries
            .get(&key)
            .expect("glyph was just inserted or already present")
    }
}

/// Zero-copy BGR24 HUD renderer backed by `imageproc` + `ab_glyph`.
///
/// NOTE: Wraps `BgrImage::data` in-place as `ImageBuffer<Rgb<u8>, &mut [u8]>` so
/// `imageproc` primitives draw with zero allocation/copy; `bgr_px([b, g, r])` maps
/// channels verbatim to preserve OpenCV BGR byte order.
pub struct HudRenderer {
    font_bold: Option<FontVec>,
    font_regular: Option<FontVec>,
    glyph_cache: Mutex<GlyphCache>,
}

#[inline]
fn quantize_px_size_tenths(px_size: f32) -> u16 {
    let clamped = if px_size.is_finite() {
        px_size.clamp(1.0, 512.0)
    } else {
        12.0
    };
    (clamped * 10.0).round() as u16
}

#[inline]
fn blend_channel_u8(fg: u8, bg: u8, alpha: u8) -> u8 {
    let a = u16::from(alpha);
    let inv = 255u16 - a;
    let v = u16::from(fg) * a + u16::from(bg) * inv + 128;
    ((v + (v >> 8)) >> 8) as u8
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
        Self::with_cache_capacity(MAX_GLYPH_CACHE_ENTRIES)
    }

    pub fn with_cache_capacity(max_entries: usize) -> Self {
        let font_bold = load_font(DEJAVU_BOLD_PATH);
        let font_regular = load_font(DEJAVU_REGULAR_PATH);
        Self {
            font_bold,
            font_regular,
            glyph_cache: Mutex::new(GlyphCache::new(max_entries)),
        }
    }

    pub fn has_fonts(&self) -> bool {
        self.font_bold.is_some() || self.font_regular.is_some()
    }

    /// Returns `(cached_entry_count, total_outline_rasterizations)`.
    pub fn glyph_cache_stats(&self) -> (usize, u64) {
        let g = self.glyph_cache.lock().unwrap_or_else(|e| e.into_inner());
        (g.entries.len(), g.rasterizations)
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

        let mut cache = self.glyph_cache.lock().unwrap_or_else(|e| e.into_inner());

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
                draw_thick_rect(
                    &mut img,
                    rx1,
                    hud_h as i32 + 6,
                    rx2,
                    hi - 6,
                    [71, 85, 105],
                    1,
                );
            } else {
                let gy = input.gate_y.clamp(hud_h as f32, h.saturating_sub(1) as f32);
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
            self.draw_text_with_cache(
                &mut cache,
                frame,
                false,
                11.5,
                rx1 + 8,
                hud_h as i32 + 20,
                "INSPECTION ROI",
                [148, 163, 184],
            );
        } else {
            let gy = input
                .gate_y
                .clamp(hud_h as f32 + 12.0, h.saturating_sub(1) as f32) as i32;
            self.draw_text_with_cache(
                &mut cache,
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
                        draw_corner_brackets(
                            &mut img,
                            bx1,
                            by1,
                            bx2,
                            by2,
                            blen,
                            [255, 255, 255],
                            4,
                        );
                    }
                }
            }

            if c.is_active {
                with_hud_text_scratch(
                    |s| {
                        let _ = std::fmt::Write::write_str(
                            s,
                            if c.is_passed_locked {
                                "[PASS LOCKED "
                            } else {
                                "[ACTIVE "
                            },
                        );
                        if let Some(id) = c.track_id {
                            let _ = std::fmt::Write::write_fmt(s, format_args!("#{id} "));
                        }
                        let _ = std::fmt::Write::write_fmt(
                            s,
                            format_args!(
                                "] {}: {} Pkts | {}",
                                c.dominant_name, c.verified_packets, c.verdict
                            ),
                        );
                    },
                    |label| {
                        let (lw, lh) = self.measure_text(false, 13.0, label);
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
                        self.draw_text_with_cache(
                            &mut cache,
                            frame,
                            false,
                            13.0,
                            bx1 + 4,
                            lbl_y,
                            label,
                            [255, 255, 255],
                        );
                    },
                );

                for p in &c.packets {
                    let px1 = p.bbox[0] as i32;
                    let py1 = (p.bbox[1] as i32).max(hud_h as i32 + 2);
                    let px2 = p.bbox[2] as i32;
                    let py2 = p.bbox[3] as i32;
                    let p_info = variant_by_class(p.class_id).unwrap_or(&VARIANTS[2]);
                    let p_col = p_info.color_bgr;
                    let tag = p_info.name.split_whitespace().next().unwrap_or("Pkt");
                    with_hud_text_scratch(
                        |s| {
                            let _ =
                                std::fmt::Write::write_fmt(s, format_args!("{tag} {:.2}", p.score));
                        },
                        |p_txt| {
                            let (tw, th) = self.measure_text(false, 10.8, p_txt);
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
                            self.draw_text_with_cache(
                                &mut cache,
                                frame,
                                false,
                                10.8,
                                px1 + 2,
                                py1 + th + 1,
                                p_txt,
                                [255, 255, 255],
                            );
                        },
                    );
                }
            } else {
                with_hud_text_scratch(
                    |s| {
                        let _ = std::fmt::Write::write_fmt(
                            s,
                            format_args!(
                                "[{}] {}: {} Pkts",
                                c.gate_status, c.dominant_name, c.verified_packets
                            ),
                        );
                    },
                    |q_lbl| {
                        let (lw, lh) = self.measure_text(false, 12.0, q_lbl);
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
                        self.draw_text_with_cache(
                            &mut cache,
                            frame,
                            false,
                            12.0,
                            bx1 + 3,
                            lbl_y,
                            q_lbl,
                            q_fg,
                        );
                    },
                );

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

        with_hud_text_scratch(
            |s| {
                let _ =
                    std::fmt::Write::write_fmt(s, format_args!("AAVIN VISION: {}", input.verdict));
            },
            |title| {
                self.draw_text_with_cache(
                    &mut cache,
                    frame,
                    true,
                    16.5,
                    12,
                    24,
                    title,
                    [255, 255, 255],
                );
            },
        );

        with_hud_text_scratch(
            |s| {
                let _ = std::fmt::Write::write_fmt(
                    s,
                    format_args!(
                        "Crate: {} pkts | Vol: {:.1}L | Val: Rs.{:.0} | Latency: {:.1}ms",
                        input.verified_packets,
                        input.verified_liters,
                        input.verified_value,
                        input.latency_ms
                    ),
                );
                if input.crates.len() > 1 {
                    let _ = std::fmt::Write::write_fmt(
                        s,
                        format_args!(" | Total Crates in View: {}", input.crates.len()),
                    );
                }
            },
            |breakdown| {
                self.draw_text_with_cache(
                    &mut cache,
                    frame,
                    false,
                    12.0,
                    12,
                    46,
                    breakdown,
                    [226, 232, 240],
                );
            },
        );

        with_hud_text_scratch(
            |s| {
                let _ =
                    std::fmt::Write::write_fmt(s, format_args!("BELT: {}", input.conveyor_state));
            },
            |belt_lbl| {
                self.draw_text_with_cache(
                    &mut cache,
                    frame,
                    true,
                    13.5,
                    wi - 172,
                    32,
                    belt_lbl,
                    [255, 255, 255],
                );
            },
        );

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
            self.draw_text_with_cache(
                &mut cache,
                frame,
                true,
                18.5,
                40,
                banner_y - 2,
                "VIDEO ENDED / FEED PAUSED",
                [255, 255, 255],
            );
            self.draw_text_with_cache(
                &mut cache,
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
    fn draw_text_with_cache(
        &self,
        cache: &mut GlyphCache,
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
        let px_size_tenths = quantize_px_size_tenths(px_size);
        let scale = PxScale::from(f32::from(px_size_tenths) / 10.0);
        let scaled = font.as_scaled(scale);
        let mut caret_x = x as f32;
        let mut prev = None;
        let w = frame.width as i32;
        let h = frame.height as i32;
        let frame_w = frame.width;

        for ch in text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(p) = prev {
                caret_x += scaled.kern(p, gid);
            }
            let key = GlyphCacheKey {
                bold,
                px_size_tenths,
                glyph_id: gid,
            };
            let cached = cache.get_or_rasterize(font, key, scale);
            if cached.width > 0 && cached.height > 0 {
                let origin_x = caret_x.round() as i32 + cached.min_x;
                let origin_y = baseline_y + cached.min_y;
                let x_start = (-origin_x).max(0) as u32;
                let y_start = (-origin_y).max(0) as u32;
                let x_end = (w - origin_x).clamp(0, cached.width as i32) as u32;
                let y_end = (h - origin_y).clamp(0, cached.height as i32) as u32;
                let gw = cached.width as usize;

                for gy in y_start..y_end {
                    let py = (origin_y + gy as i32) as usize;
                    let row_cov_off = gy as usize * gw;
                    let row_dst_off = py * frame_w;
                    for gx in x_start..x_end {
                        let alpha = cached.coverage[row_cov_off + gx as usize];
                        if alpha == 0 {
                            continue;
                        }
                        let px = (origin_x + gx as i32) as usize;
                        let idx = (row_dst_off + px) * 3;
                        if alpha == 255 {
                            frame.data[idx] = color_bgr[0];
                            frame.data[idx + 1] = color_bgr[1];
                            frame.data[idx + 2] = color_bgr[2];
                        } else {
                            frame.data[idx] =
                                blend_channel_u8(color_bgr[0], frame.data[idx], alpha);
                            frame.data[idx + 1] =
                                blend_channel_u8(color_bgr[1], frame.data[idx + 1], alpha);
                            frame.data[idx + 2] =
                                blend_channel_u8(color_bgr[2], frame.data[idx + 2], alpha);
                        }
                    }
                }
            }
            caret_x += scaled.h_advance(gid);
            prev = Some(gid);
        }
    }
}

fn make_bgr_canvas(frame: &mut BgrImage) -> ImageBuffer<Rgb<u8>, &mut [u8]> {
    ImageBuffer::from_raw(
        frame.width as u32,
        frame.height as u32,
        frame.data.as_mut_slice(),
    )
    .expect("BgrImage buffer length matches width * height * 3")
}

fn with_hud_text_scratch<R>(fill: impl FnOnce(&mut String), use_text: impl FnOnce(&str) -> R) -> R {
    thread_local! {
        static HUD_TEXT_SCRATCH: std::cell::RefCell<String> =
            std::cell::RefCell::new(String::with_capacity(256));
    }
    HUD_TEXT_SCRATCH.with(|cell| {
        let mut scratch = cell.borrow_mut();
        scratch.clear();
        fill(&mut scratch);
        use_text(&scratch)
    })
}

fn build_banner_lut(channel: u8, alpha_q: u32, inv_q: u32) -> [u8; 256] {
    let mut lut = [0u8; 256];
    let base = u32::from(channel) * alpha_q + 128;
    for (v, slot) in lut.iter_mut().enumerate() {
        *slot = ((base + (v as u32) * inv_q) >> 8) as u8;
    }
    lut
}

fn blend_top_banner(frame: &mut BgrImage, hud_h: usize, color_bgr: [u8; 3], alpha: f32) {
    let end = hud_h.min(frame.height) * frame.width * 3;
    if end == 0 {
        return;
    }
    let alpha_q = (alpha.clamp(0.0, 1.0) * 256.0).round() as u32;
    let inv_q = 256 - alpha_q;
    let lut_b = build_banner_lut(color_bgr[0], alpha_q, inv_q);
    let lut_g = build_banner_lut(color_bgr[1], alpha_q, inv_q);
    let lut_r = build_banner_lut(color_bgr[2], alpha_q, inv_q);
    for px in frame.data[..end].as_chunks_mut::<3>().0 {
        px[0] = lut_b[px[0] as usize];
        px[1] = lut_g[px[1] as usize];
        px[2] = lut_r[px[2] as usize];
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
    fill_rect_clamped(
        img,
        x1 - h,
        y1 - h,
        x1 + blen,
        y1 - h + thickness,
        color_bgr,
    );
    fill_rect_clamped(
        img,
        x1 - h,
        y1 - h,
        x1 - h + thickness,
        y1 + blen,
        color_bgr,
    );
    // Top-right
    fill_rect_clamped(
        img,
        x2 - blen,
        y1 - h,
        x2 + h,
        y1 - h + thickness,
        color_bgr,
    );
    fill_rect_clamped(
        img,
        x2 - h,
        y1 - h,
        x2 - h + thickness,
        y1 + blen,
        color_bgr,
    );
    // Bottom-left
    fill_rect_clamped(
        img,
        x1 - h,
        y2 - h,
        x1 + blen,
        y2 - h + thickness,
        color_bgr,
    );
    fill_rect_clamped(
        img,
        x1 - h,
        y2 - blen,
        x1 - h + thickness,
        y2 + h,
        color_bgr,
    );
    // Bottom-right
    fill_rect_clamped(
        img,
        x2 - blen,
        y2 - h,
        x2 + h,
        y2 - h + thickness,
        color_bgr,
    );
    fill_rect_clamped(
        img,
        x2 - h,
        y2 - blen,
        x2 - h + thickness,
        y2 + h,
        color_bgr,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_top_banner_matches_f32_within_one_unit() {
        for &alpha in &[0.0f32, 0.5, 0.92, 1.0] {
            let inv = 1.0 - alpha;
            for c in 0u8..=255 {
                let mut frame = BgrImage {
                    width: 256,
                    height: 1,
                    data: Vec::with_capacity(256 * 3),
                };
                for v in 0u8..=255 {
                    frame
                        .data
                        .extend_from_slice(&[v, v.wrapping_add(37), 255 - v]);
                }
                let orig = frame.data.clone();
                let color = [c, c.wrapping_mul(3), 255 - c];
                blend_top_banner(&mut frame, 1, color, alpha);

                for (px_orig, px_out) in orig
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .zip(frame.data.as_chunks::<3>().0.iter())
                {
                    for ch in 0..3 {
                        let expected = (color[ch] as f32 * alpha + px_orig[ch] as f32 * inv)
                            .round()
                            .clamp(0.0, 255.0) as i32;
                        let actual = i32::from(px_out[ch]);
                        assert!(
                            (actual - expected).abs() <= 1,
                            "alpha={alpha} ch={ch} color={} bg={} expected={expected} actual={actual}",
                            color[ch],
                            px_orig[ch]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn blend_channel_u8_matches_f32_within_one_unit() {
        for alpha in (0u8..=255).step_by(3) {
            let a = f32::from(alpha) / 255.0;
            let inv = 1.0 - a;
            for fg in (0u8..=255).step_by(5) {
                for bg in (0u8..=255).step_by(5) {
                    let expected = (f32::from(fg) * a + f32::from(bg) * inv).round() as i32;
                    let actual = i32::from(blend_channel_u8(fg, bg, alpha));
                    assert!(
                        (actual - expected).abs() <= 1,
                        "fg={fg} bg={bg} alpha={alpha} expected={expected} actual={actual}"
                    );
                }
            }
        }
    }

    #[test]
    fn hud_renderer_caches_ascii_glyphs_with_zero_re_rasterizations() {
        let hud = HudRenderer::new();
        if !hud.has_fonts() {
            return;
        }
        let packets: Vec<PacketOverlayItem> = (0..24)
            .map(|i| {
                let col = (i % 6) as f32;
                let row = (i / 6) as f32;
                PacketOverlayItem {
                    bbox: [
                        340.0 + col * 60.0,
                        200.0 + row * 80.0,
                        395.0 + col * 60.0,
                        270.0 + row * 80.0,
                    ],
                    score: 0.91 + (i % 5) as f32 * 0.01,
                    class_id: i % 8,
                }
            })
            .collect();
        let crates = vec![
            CrateOverlayItem {
                bbox: [320, 180, 720, 560],
                is_active: true,
                is_passed_locked: false,
                track_id: Some(7),
                dominant_name: "Aavin Gold 500ml".to_string(),
                verified_packets: 24,
                verdict: "PASSED (12.0L / 24 Pkts)".to_string(),
                gate_status: "IN ROI".to_string(),
                color_bgr: [16, 180, 20],
                packets,
            },
            CrateOverlayItem {
                bbox: [820, 200, 1140, 520],
                is_active: false,
                is_passed_locked: true,
                track_id: Some(6),
                dominant_name: "Aavin Delite 500ml".to_string(),
                verified_packets: 24,
                verdict: "PASSED".to_string(),
                gate_status: "PASSED LOCKED".to_string(),
                color_bgr: [16, 180, 20],
                packets: vec![],
            },
        ];
        let input = HudOverlayInput {
            axis: "horizontal",
            gate_x: 640.0,
            gate_y: 360.0,
            hud_height: DEFAULT_HUD_HEIGHT,
            crates: &crates,
            verdict: "PASSED (12.0L / 24 Pkts)",
            verified_packets: 24,
            verified_liters: 12.0,
            verified_value: 672.0,
            latency_ms: 10.6,
            banner_color_bgr: [16, 180, 20],
            conveyor_state: "MOVING",
            is_stalled: true,
        };

        let mut warmup = BgrImage::new(1280, 720, 40);
        hud.draw(&mut warmup, &input);
        let (entries_after_warmup, rasters_after_warmup) = hud.glyph_cache_stats();
        assert!(entries_after_warmup > 0);
        assert_eq!(entries_after_warmup as u64, rasters_after_warmup);

        for _ in 0..5 {
            let mut frame = BgrImage::new(1280, 720, 40);
            hud.draw(&mut frame, &input);
            assert_eq!(
                frame.data, warmup.data,
                "cached HUD output must be deterministic"
            );
        }
        let (entries_after_repeat, rasters_after_repeat) = hud.glyph_cache_stats();
        assert_eq!(
            rasters_after_repeat, rasters_after_warmup,
            "repeated ASCII HUD draws must perform zero outline_glyph calls after warmup"
        );
        assert_eq!(entries_after_repeat, entries_after_warmup);
    }

    #[test]
    fn hud_renderer_glyph_cache_stays_bounded() {
        let hud = HudRenderer::with_cache_capacity(32);
        if !hud.has_fonts() {
            return;
        }
        let mut frame = BgrImage::new(320, 120, 0);
        let mut cache = hud.glyph_cache.lock().unwrap();
        let text = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!@#$%^&*()";
        hud.draw_text_with_cache(
            &mut cache,
            &mut frame,
            false,
            12.0,
            4,
            30,
            text,
            [255, 255, 255],
        );
        hud.draw_text_with_cache(
            &mut cache,
            &mut frame,
            true,
            16.5,
            4,
            60,
            text,
            [255, 255, 255],
        );
        assert!(
            cache.entries.len() <= 32,
            "glyph cache exceeded configured bound: {}",
            cache.entries.len()
        );
        assert!(cache.rasterizations > 32);
    }
}
