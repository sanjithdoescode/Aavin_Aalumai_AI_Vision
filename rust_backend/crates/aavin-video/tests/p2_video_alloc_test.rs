use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use aavin_core::BgrImage;
use aavin_video::{
    CrateOverlayItem, DEFAULT_HUD_HEIGHT, HudOverlayInput, HudRenderer, JpegStreamHub,
    PacketOverlayItem,
};

struct CountingAlloc;

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static TRACK_THREAD: Cell<bool> = const { Cell::new(false) };
}

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACK_THREAD.with(|flag| flag.get()) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if TRACK_THREAD.with(|flag| flag.get()) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(new_size, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

struct TrackGuard;

impl TrackGuard {
    fn start() -> Self {
        ALLOC_COUNT.store(0, Ordering::Relaxed);
        ALLOC_BYTES.store(0, Ordering::Relaxed);
        TRACK_THREAD.with(|flag| flag.set(true));
        Self
    }

    fn stats() -> (usize, usize) {
        (
            ALLOC_COUNT.load(Ordering::Relaxed),
            ALLOC_BYTES.load(Ordering::Relaxed),
        )
    }
}

impl Drop for TrackGuard {
    fn drop(&mut self) {
        TRACK_THREAD.with(|flag| flag.set(false));
    }
}

#[test]
fn perf10_hud_overlay_draw_steady_state_is_zero_alloc() {
    let hud = HudRenderer::new();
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
            color_bgr: [16, 160, 20],
            packets: Vec::new(),
        },
    ];
    let mut frame = BgrImage::new(1280, 720, 64);

    // Warm up glyph cache and reusable formatting buffer across all decimal digits too.
    for tick in 0..10usize {
        frame.data.fill(64);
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
            latency_ms: 8.5 + (tick as f64) * 0.1,
            banner_color_bgr: [16, 180, 20],
            conveyor_state: "MOVING",
            is_stalled: false,
        };
        hud.draw(&mut frame, &input);
    }

    let mut max_allocs = 0usize;
    for tick in 0..30usize {
        frame.data.fill(64);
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
            latency_ms: 9.1 + (tick % 10) as f64 * 0.1,
            banner_color_bgr: [16, 180, 20],
            conveyor_state: "MOVING",
            is_stalled: false,
        };
        let guard = TrackGuard::start();
        hud.draw(&mut frame, &input);
        let (allocs, _) = TrackGuard::stats();
        drop(guard);
        max_allocs = max_allocs.max(allocs);
    }

    assert_eq!(
        max_allocs, 0,
        "steady-state HudRenderer::draw should perform 0 heap allocations per frame, got {max_allocs}"
    );
}

#[test]
fn perf10_hub_publish_slice_allocates_only_single_multipart_buffer() {
    let hub = JpegStreamHub::new();
    let jpeg = vec![0xABu8; 64 * 1024];

    // Warm up watch channel / metrics state.
    assert!(hub.publish_slice_for_session(1, &jpeg, 1280, 720, Instant::now()));

    let guard = TrackGuard::start();
    assert!(hub.publish_slice_for_session(1, &jpeg, 1280, 720, Instant::now()));
    let (allocs, bytes) = TrackGuard::stats();
    drop(guard);

    // BytesMut allocates the combined frame buffer once + Bytes Shared metadata node on freeze().
    assert!(
        allocs <= 2,
        "publish_slice_for_session must allocate at most 1 frame buffer + Shared header, got {allocs}"
    );
    assert!(
        bytes <= jpeg.len() + 256,
        "publish_slice_for_session allocated extra payload copy: bytes={bytes}, jpeg={}",
        jpeg.len()
    );
}
