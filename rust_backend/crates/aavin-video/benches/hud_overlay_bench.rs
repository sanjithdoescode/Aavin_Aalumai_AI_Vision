use std::fs;
use std::time::Instant;

use aavin_core::{BgrImage, VARIANTS, variant_by_class};
use aavin_video::{
    CrateOverlayItem, DEFAULT_HUD_HEIGHT, HudOverlayInput, HudRenderer, PacketOverlayItem,
};
use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use image::{ImageBuffer, Rgb};
use imageproc::drawing::{draw_filled_rect_mut, draw_hollow_rect_mut, draw_line_segment_mut};
use imageproc::rect::Rect;

const DEJAVU_BOLD_PATH: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf";
const DEJAVU_REGULAR_PATH: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf";

/// Uncached scalar-f32 baseline mirroring the previous `HudRenderer` implementation.
struct BaselineHudRenderer {
    font_bold: Option<FontVec>,
    font_regular: Option<FontVec>,
}

impl BaselineHudRenderer {
    fn new() -> Self {
        let load = |p: &str| fs::read(p).ok().and_then(|b| FontVec::try_from_vec(b).ok());
        Self {
            font_bold: load(DEJAVU_BOLD_PATH),
            font_regular: load(DEJAVU_REGULAR_PATH),
        }
    }

    fn pick_font(&self, bold: bool) -> Option<&FontVec> {
        if bold {
            self.font_bold.as_ref().or(self.font_regular.as_ref())
        } else {
            self.font_regular.as_ref().or(self.font_bold.as_ref())
        }
    }

    fn measure_text(&self, bold: bool, px_size: f32, text: &str) -> (i32, i32) {
        let Some(font) = self.pick_font(bold) else {
            return ((text.len() as f32 * px_size * 0.56) as i32, px_size as i32);
        };
        let scaled = font.as_scaled(PxScale::from(px_size));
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
                        frame.data[idx + 1] = (color_bgr[1] as f32 * a
                            + frame.data[idx + 1] as f32 * inv)
                            .round() as u8;
                        frame.data[idx + 2] = (color_bgr[2] as f32 * a
                            + frame.data[idx + 2] as f32 * inv)
                            .round() as u8;
                    }
                });
            }
            caret_x += scaled.h_advance(gid);
            prev = Some(gid);
        }
    }

    fn draw(&self, frame: &mut BgrImage, input: &HudOverlayInput<'_>) {
        let w = frame.width;
        let h = frame.height;
        let hud_h = input.hud_height.min(h);
        let wi = w as i32;
        let hi = h as i32;

        fn make_canvas(f: &mut BgrImage) -> ImageBuffer<Rgb<u8>, &mut [u8]> {
            ImageBuffer::<Rgb<u8>, &mut [u8]>::from_raw(
                f.width as u32,
                f.height as u32,
                f.data.as_mut_slice(),
            )
            .unwrap()
        }

        {
            let mut img = make_canvas(frame);
            let rx1 = ((w as f64) * 0.16) as i32;
            let rx2 = ((w as f64) * 0.84) as i32;
            let gx = input.gate_x.clamp(0.0, (w.saturating_sub(1)) as f32);
            draw_line_segment_mut(
                &mut img,
                (gx, (hud_h + 2).min(h.saturating_sub(1)) as f32),
                (gx, h.saturating_sub(4) as f32),
                Rgb([100, 116, 139]),
            );
            draw_hollow_rect_mut(
                &mut img,
                Rect::at(rx1, hud_h as i32 + 6).of_size(
                    (rx2 - rx1 + 1) as u32,
                    (hi - 6 - (hud_h as i32 + 6) + 1) as u32,
                ),
                Rgb([71, 85, 105]),
            );
        }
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

        for c in input.crates {
            let [bx1, by1, bx2, by2] = c.bbox;
            let color = if c.is_active {
                c.color_bgr
            } else {
                [148, 163, 184]
            };
            {
                let mut img = make_canvas(frame);
                draw_hollow_rect_mut(
                    &mut img,
                    Rect::at(bx1, by1).of_size((bx2 - bx1 + 1) as u32, (by2 - by1 + 1) as u32),
                    Rgb(color),
                );
            }
            if c.is_active {
                let tid_str = c.track_id.map(|id| format!("#{id} ")).unwrap_or_default();
                let label = format!(
                    "[ACTIVE {tid_str}] {}: {} Pkts | {}",
                    c.dominant_name, c.verified_packets, c.verdict
                );
                let (lw, lh) = self.measure_text(false, 13.0, &label);
                let lbl_y = (hud_h as i32 + lh + 4).max(by1 - 6);
                {
                    let mut img = make_canvas(frame);
                    draw_filled_rect_mut(
                        &mut img,
                        Rect::at(bx1, lbl_y - lh - 4).of_size((lw + 8) as u32, (lh + 8) as u32),
                        Rgb(color),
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
                        let mut img = make_canvas(frame);
                        draw_hollow_rect_mut(
                            &mut img,
                            Rect::at(px1, py1)
                                .of_size((px2 - px1 + 1) as u32, (py2 - py1 + 1) as u32),
                            Rgb(p_col),
                        );
                        draw_filled_rect_mut(
                            &mut img,
                            Rect::at(px1, py1).of_size((tw + 4) as u32, (th + 4) as u32),
                            Rgb(p_col),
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
                {
                    let mut img = make_canvas(frame);
                    draw_filled_rect_mut(
                        &mut img,
                        Rect::at(bx1, lbl_y - lh - 4).of_size((lw + 6) as u32, (lh + 8) as u32),
                        Rgb([16, 160, 24]),
                    );
                }
                self.draw_text(frame, false, 12.0, bx1 + 3, lbl_y, &q_lbl, [255, 255, 255]);
            }
        }

        // Scalar f32 top banner blend
        let alpha = 0.92f32;
        let inv = 1.0 - alpha;
        let cb = input.banner_color_bgr[0] as f32 * alpha;
        let cg = input.banner_color_bgr[1] as f32 * alpha;
        let cr = input.banner_color_bgr[2] as f32 * alpha;
        let end = hud_h * w * 3;
        for px in frame.data[..end].as_chunks_mut::<3>().0 {
            px[0] = (cb + px[0] as f32 * inv).round().clamp(0.0, 255.0) as u8;
            px[1] = (cg + px[1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
            px[2] = (cr + px[2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
        }

        let title = format!("AAVIN VISION: {}", input.verdict);
        self.draw_text(frame, true, 16.5, 12, 24, &title, [255, 255, 255]);
        let breakdown = format!(
            "Crate: {} pkts | Vol: {:.1}L | Val: Rs.{:.0} | Latency: {:.1}ms | Total Crates in View: {}",
            input.verified_packets,
            input.verified_liters,
            input.verified_value,
            input.latency_ms,
            input.crates.len()
        );
        self.draw_text(frame, false, 12.0, 12, 46, &breakdown, [226, 232, 240]);
        let belt_lbl = format!("BELT: {}", input.conveyor_state);
        self.draw_text(frame, true, 13.5, wi - 172, 32, &belt_lbl, [255, 255, 255]);
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn main() {
    const WARMUP: usize = 5;
    const FRAMES: usize = 100;

    let packets: Vec<PacketOverlayItem> = (0..24)
        .map(|i| {
            let col = (i % 6) as f32;
            let row = (i / 6) as f32;
            PacketOverlayItem {
                bbox: [
                    330.0 + col * 62.0,
                    195.0 + row * 85.0,
                    388.0 + col * 62.0,
                    272.0 + row * 85.0,
                ],
                score: 0.90 + (i % 9) as f32 * 0.01,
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
        is_stalled: false,
    };

    let base_img = BgrImage::new(1280, 720, 48);
    let baseline = BaselineHudRenderer::new();
    let optimized = HudRenderer::new();

    for _ in 0..WARMUP {
        let mut f1 = base_img.clone();
        baseline.draw(&mut f1, &input);
        let mut f2 = base_img.clone();
        optimized.draw(&mut f2, &input);
    }

    let (_, rasters_before) = optimized.glyph_cache_stats();

    let mut base_ms = Vec::with_capacity(FRAMES);
    let mut opt_ms = Vec::with_capacity(FRAMES);
    let mut work = base_img.clone();

    for _ in 0..FRAMES {
        work.data.copy_from_slice(&base_img.data);
        let t0 = Instant::now();
        baseline.draw(&mut work, &input);
        base_ms.push(t0.elapsed().as_secs_f64() * 1e3);

        work.data.copy_from_slice(&base_img.data);
        let t1 = Instant::now();
        optimized.draw(&mut work, &input);
        opt_ms.push(t1.elapsed().as_secs_f64() * 1e3);
    }

    let (cache_len, rasters_after) = optimized.glyph_cache_stats();
    assert_eq!(
        rasters_after, rasters_before,
        "expected zero glyph rasterizations during steady-state benchmark"
    );

    base_ms.sort_by(|a, b| a.total_cmp(b));
    opt_ms.sort_by(|a, b| a.total_cmp(b));
    let base_mean = base_ms.iter().sum::<f64>() / FRAMES as f64;
    let opt_mean = opt_ms.iter().sum::<f64>() / FRAMES as f64;
    let base_p95 = percentile(&base_ms, 0.95);
    let opt_p95 = percentile(&opt_ms, 0.95);
    let speedup = base_mean / opt_mean.max(1e-9);

    println!("HUD Overlay Benchmark (1280x720, 2 crates, 24 packet pills, {FRAMES} frames)");
    println!(
        "{:<28} | {:>10} | {:>10}",
        "Implementation", "Mean (ms)", "P95 (ms)"
    );
    println!("{}", "-".repeat(56));
    println!(
        "{:<28} | {:>10.3} | {:>10.3}",
        "BEFORE (uncached + f32)", base_mean, base_p95
    );
    println!(
        "{:<28} | {:>10.3} | {:>10.3}",
        "AFTER  (cached + int LUT)", opt_mean, opt_p95
    );
    println!(
        "Speedup: {speedup:.2}x | Glyph cache entries: {cache_len} | Steady-state rasterizations: {}",
        rasters_after - rasters_before
    );

    if let Ok(out_path) = std::env::var("HUD_PREVIEW_OUT") {
        let jpeg = aavin_video::encode_bgr_jpeg(&work, 95).expect("encode HUD preview JPEG");
        fs::write(&out_path, &jpeg).expect("save HUD preview JPEG");
        println!("Saved HUD preview to {out_path} ({} bytes)", jpeg.len());
    }
}
