use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use aavin_core::BgrImage;
use aavin_track::ConveyorMotionDetector;

struct CountingAllocator;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn make_textured_gray_160x120(shift_x: usize) -> Vec<u8> {
    let (w, h) = (160usize, 120usize);
    let mut gray = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let px = x + shift_x;
            let checker = ((px / 8) ^ (y / 8)) & 1;
            let ridge = ((px.wrapping_mul(17) ^ y.wrapping_mul(31)) & 0x3f) as u8;
            let base = if checker == 0 { 45u8 } else { 185u8 };
            gray[y * w + x] = base.saturating_add(ridge / 2);
        }
    }
    gray
}

fn make_textured_bgr(w: usize, h: usize, shift_x: usize) -> BgrImage {
    let mut data = vec![0u8; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let sx = x + shift_x;
            let v = if ((sx / 24) ^ (y / 24)) & 1 == 0 {
                40u8
            } else {
                200u8
            };
            let noise = ((sx.wrapping_mul(13) ^ y.wrapping_mul(29)) & 0x1f) as u8;
            let idx = (y * w + x) * 3;
            data[idx] = v.saturating_add(noise);
            data[idx + 1] = v.saturating_sub(noise / 2);
            data[idx + 2] = v;
        }
    }
    BgrImage::from_raw(w, h, data).unwrap()
}

#[test]
fn steady_state_fallback_frames_make_fewer_than_20_heap_allocations() {
    let mut det = ConveyorMotionDetector::new(1.2, 10);
    let dt = Some(1.0 / 25.0);

    // Pre-generate frames outside the counting window so we only measure detector allocations.
    let frames: Vec<Vec<u8>> = (0..15).map(|i| make_textured_gray_160x120(i * 2)).collect();
    let mut iter = frames.into_iter();

    // Warm up caches and scratch buffers across the first 5 frames.
    for _ in 0..5 {
        let g = iter.next().unwrap();
        let _ = det.update_gray_160x120(g, 1280, 720, &[], dt, None);
    }

    // Measure steady-state fallback frames.
    let mut max_allocs_per_frame = 0usize;
    for g in iter {
        ALLOC_COUNT.store(0, Ordering::SeqCst);
        COUNTING.store(true, Ordering::SeqCst);
        let _ = det.update_gray_160x120(g, 1280, 720, &[], dt, None);
        COUNTING.store(false, Ordering::SeqCst);
        let allocs = ALLOC_COUNT.load(Ordering::SeqCst);
        max_allocs_per_frame = max_allocs_per_frame.max(allocs);
    }

    println!("steady-state update_gray_160x120 max heap allocations/frame: {max_allocs_per_frame}");
    assert!(
        max_allocs_per_frame < 20,
        "expected < 20 heap allocations per steady-state update_gray_160x120 fallback frame, got {max_allocs_per_frame}"
    );

    // Also verify ConveyorMotionDetector::update on 1280x720 BGR frames reuses buffers cleanly.
    let mut det_bgr = ConveyorMotionDetector::new(1.2, 10);
    let bgr_frames: Vec<BgrImage> = (0..10)
        .map(|i| make_textured_bgr(1280, 720, i * 6))
        .collect();
    for frame in &bgr_frames[..5] {
        let _ = det_bgr.update(frame, &[], dt, None);
    }
    let mut max_bgr_allocs = 0usize;
    for frame in &bgr_frames[5..] {
        ALLOC_COUNT.store(0, Ordering::SeqCst);
        COUNTING.store(true, Ordering::SeqCst);
        let _ = det_bgr.update(frame, &[], dt, None);
        COUNTING.store(false, Ordering::SeqCst);
        let allocs = ALLOC_COUNT.load(Ordering::SeqCst);
        max_bgr_allocs = max_bgr_allocs.max(allocs);
    }
    println!(
        "steady-state ConveyorMotionDetector::update max heap allocations/frame: {max_bgr_allocs}"
    );
    assert!(
        max_bgr_allocs < 20,
        "expected < 20 heap allocations per steady-state ConveyorMotionDetector::update fallback frame, got {max_bgr_allocs}"
    );

    // Verify borrowed 160x120 slice path performs zero heap allocations in steady state.
    let mut det_slice = ConveyorMotionDetector::new(1.2, 10);
    let slice_frames: Vec<Vec<u8>> = (0..12).map(|i| make_textured_gray_160x120(i * 3)).collect();
    for g in &slice_frames[..5] {
        let _ = det_slice.update_gray_160x120_slice(g, 1280, 720, &[], dt, None);
    }
    let mut max_slice_allocs = 0usize;
    for g in &slice_frames[5..] {
        ALLOC_COUNT.store(0, Ordering::SeqCst);
        COUNTING.store(true, Ordering::SeqCst);
        let _ = det_slice.update_gray_160x120_slice(g, 1280, 720, &[], dt, None);
        COUNTING.store(false, Ordering::SeqCst);
        let allocs = ALLOC_COUNT.load(Ordering::SeqCst);
        max_slice_allocs = max_slice_allocs.max(allocs);
    }
    println!(
        "steady-state update_gray_160x120_slice max heap allocations/frame: {max_slice_allocs}"
    );
    assert_eq!(
        max_slice_allocs, 0,
        "update_gray_160x120_slice must allocate 0 heap buffers per steady-state frame, got {max_slice_allocs}"
    );
}
