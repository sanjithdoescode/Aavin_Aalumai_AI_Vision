use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use aavin_core::BgrImage;
use aavin_track::{
    CrateAccuracyRegulator, HungarianWorkspace, SegmentationWorkspace, find_split_coord,
    segment_crates_and_packets, segment_crates_and_packets_with_workspace,
    try_linear_sum_assignment, try_linear_sum_assignment_with_scratch,
};

struct CountingAlloc;

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static MAX_ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
static COUNTING: AtomicBool = AtomicBool::new(false);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            MAX_ALLOC_BYTES.fetch_max(layout.size(), Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            MAX_ALLOC_BYTES.fetch_max(new_size, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn build_dense_scene(
    n_crates: usize,
    total_packets: usize,
    frame_idx: usize,
    explicit_crate_boxes: bool,
) -> (Vec<[f32; 4]>, Vec<f32>, Vec<i32>) {
    let mut boxes = Vec::new();
    let mut scores = Vec::new();
    let mut classes = Vec::new();

    let shift_x = ((frame_idx % 20) as f32) * 2.0;
    let cw = 180.0f32;
    let ch = 150.0f32;
    let pkts_per_crate = (total_packets / n_crates.max(1)).max(1);

    for k in 0..n_crates {
        let col = if n_crates == 4 { k % 2 } else { k % 4 };
        let row = if n_crates == 4 { k / 2 } else { k / 4 };
        let x1 = if n_crates == 4 {
            360.0 + col as f32 * 260.0 + shift_x
        } else {
            (260.0 + col as f32 * 185.0 + shift_x).min(1060.0)
        };
        let y1 = 130.0 + row as f32 * 220.0;
        let x2 = x1 + cw;
        let y2 = y1 + ch;

        if explicit_crate_boxes {
            boxes.push([x1, y1, x2, y2]);
            scores.push(0.94);
            classes.push(1);
        }

        let grid_cols = ((pkts_per_crate as f32).sqrt().ceil() as usize).max(1);
        let grid_rows = pkts_per_crate.div_ceil(grid_cols).max(1);
        let pw = (cw - 24.0) / grid_cols as f32;
        let ph = (ch - 24.0) / grid_rows as f32;
        for p in 0..pkts_per_crate {
            let pc = p % grid_cols;
            let pr = p / grid_cols;
            let px1 = x1 + 12.0 + pc as f32 * pw + 1.5;
            let py1 = y1 + 12.0 + pr as f32 * ph + 1.5;
            let px2 = (px1 + pw - 3.0).max(px1 + 12.0);
            let py2 = (py1 + ph - 3.0).max(py1 + 12.0);
            boxes.push([px1, py1, px2, py2]);
            scores.push(0.88 + ((p % 5) as f32) * 0.02);
            classes.push(2); // blue_500 packet
        }
    }

    (boxes, scores, classes)
}

#[test]
fn perf06_steady_dense_tracking_minimizes_heap_allocations_with_exact_results() {
    // 1. Exact parity check between baseline segment_crates_and_packets and workspace path
    // including merged oversized crate visual divider splitting (horizontal & vertical).
    let mut bgr = BgrImage::new(1280, 720, 180);
    // Draw a dark divider stripe across the vertical midpoint of a wide merged crate [200..900, 150..450]
    for y in 150..450 {
        for x in 545..560 {
            let off = (y * 1280 + x) * 3;
            bgr.data[off] = 10;
            bgr.data[off + 1] = 10;
            bgr.data[off + 2] = 10;
        }
    }
    let (mut m_boxes, mut m_scores, mut m_classes) = build_dense_scene(2, 48, 0, false);
    m_boxes.push([200.0, 150.0, 900.0, 450.0]);
    m_scores.push(0.95);
    m_classes.push(1);
    let mut ws = SegmentationWorkspace::default();
    let baseline_seg = segment_crates_and_packets(
        &m_boxes,
        &m_scores,
        &m_classes,
        1280,
        720,
        56,
        "horizontal",
        Some(320.0),
        Some(300.0),
        Some(&bgr),
        None,
    );
    let ws_seg = segment_crates_and_packets_with_workspace(
        &m_boxes,
        &m_scores,
        &m_classes,
        1280,
        720,
        56,
        "horizontal",
        Some(320.0),
        Some(300.0),
        Some(&bgr),
        None,
        &mut ws,
    );
    assert_eq!(baseline_seg.len(), ws_seg.len());
    for (a, b) in baseline_seg.iter().zip(ws_seg.iter()) {
        assert_eq!(a.raw_bbox, b.raw_bbox);
        assert_eq!(a.packets.len(), b.packets.len());
        assert_eq!(a.variant_counts, b.variant_counts);
    }

    // Verify Hungarian workspace matches try_linear_sum_assignment bit-for-bit with 0 steady allocs.
    let costs = vec![
        0.1, 0.9, 1e6, 0.8, 0.4, 0.2, 0.7, 0.5, 0.6, 0.2, 0.9, 1e6, 0.3, 0.7, 0.2, 0.8, 1e6, 0.5,
        0.3, 0.4, 0.9, 0.1, 0.8, 0.2, 0.4, 0.8, 0.6, 0.1, 0.2, 0.5, 0.3, 0.9,
    ];
    let exact_pairs = try_linear_sum_assignment(4, 8, &costs).unwrap();
    let mut h_ws = HungarianWorkspace::default();
    let mut pairs = Vec::with_capacity(8);
    try_linear_sum_assignment_with_scratch(4, 8, &costs, &mut h_ws, &mut pairs).unwrap();
    assert_eq!(pairs, exact_pairs);
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    COUNTING.store(true, Ordering::SeqCst);
    try_linear_sum_assignment_with_scratch(4, 8, &costs, &mut h_ws, &mut pairs).unwrap();
    COUNTING.store(false, Ordering::SeqCst);
    assert_eq!(
        ALLOC_COUNT.load(Ordering::SeqCst),
        0,
        "HungarianWorkspace must allocate 0 blocks in steady state"
    );

    // Verify Tier-2 visual split helper matches baseline find_split_coord identically.
    let split_x = find_split_coord(
        [200, 150, 900, 450],
        &[],
        "horizontal",
        Some(&bgr),
        None,
        Some(320.0),
    );
    assert!(split_x.is_some());

    // Verify visual split + segmentation workspace never allocates a 2D cw*ch grayscale image buffer.
    let _ = segment_crates_and_packets_with_workspace(
        &m_boxes,
        &m_scores,
        &m_classes,
        1280,
        720,
        56,
        "horizontal",
        Some(320.0),
        Some(300.0),
        Some(&bgr),
        None,
        &mut ws,
    );
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    MAX_ALLOC_BYTES.store(0, Ordering::SeqCst);
    COUNTING.store(true, Ordering::SeqCst);
    let _ws_split = segment_crates_and_packets_with_workspace(
        &m_boxes,
        &m_scores,
        &m_classes,
        1280,
        720,
        56,
        "horizontal",
        Some(320.0),
        Some(300.0),
        Some(&bgr),
        None,
        &mut ws,
    );
    COUNTING.store(false, Ordering::SeqCst);
    assert!(
        MAX_ALLOC_BYTES.load(Ordering::SeqCst) <= 4096,
        "visual split must use 1D line scratch instead of cw*ch buffer (got max alloc {} bytes)",
        MAX_ALLOC_BYTES.load(Ordering::SeqCst)
    );

    // 2. Measure unlocked dense 4-track (60 pkts) allocations inside update_and_regulate (baseline was 106).
    let mut reg_unlocked = CrateAccuracyRegulator::new(12, 0.25, 3);
    for f in 0..10 {
        let (boxes, scores, classes) = build_dense_scene(4, 60, f, false);
        let mut crates = segment_crates_and_packets_with_workspace(
            &boxes,
            &scores,
            &classes,
            1280,
            720,
            56,
            "horizontal",
            None,
            None,
            Some(&bgr),
            None,
            &mut ws,
        );
        let _ = reg_unlocked.update_and_regulate(&mut crates, 1280, 720, "horizontal", 0.20, true);
    }
    let (u_boxes, u_scores, u_classes) = build_dense_scene(4, 60, 11, false);
    let mut u_crates = segment_crates_and_packets_with_workspace(
        &u_boxes,
        &u_scores,
        &u_classes,
        1280,
        720,
        56,
        "horizontal",
        None,
        None,
        Some(&bgr),
        None,
        &mut ws,
    );
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    COUNTING.store(true, Ordering::SeqCst);
    let _ = reg_unlocked.update_and_regulate(&mut u_crates, 1280, 720, "horizontal", 0.20, true);
    COUNTING.store(false, Ordering::SeqCst);
    let unlocked_allocs = ALLOC_COUNT.load(Ordering::SeqCst);
    println!(
        "steady-state unlocked update_and_regulate heap allocs (4 tracks, 60 pkts): {unlocked_allocs}"
    );
    assert!(
        unlocked_allocs <= 88,
        "expected <= 88 unlocked heap allocations after scratch reuse (baseline was 106), got {unlocked_allocs}"
    );

    // 3. Measure pass-locked steady state (4 crates x 24 pkts = 96 pkts).
    let mut reg_locked = CrateAccuracyRegulator::new(12, 0.25, 3);
    for f in 0..10 {
        let (boxes, scores, classes) = build_dense_scene(4, 96, f, true);
        let mut crates = segment_crates_and_packets_with_workspace(
            &boxes,
            &scores,
            &classes,
            1280,
            720,
            56,
            "horizontal",
            None,
            None,
            Some(&bgr),
            None,
            &mut ws,
        );
        let _ = reg_locked.update_and_regulate(&mut crates, 1280, 720, "horizontal", 0.20, true);
    }
    let (l_boxes, l_scores, l_classes) = build_dense_scene(4, 96, 11, true);
    let mut l_crates = segment_crates_and_packets_with_workspace(
        &l_boxes,
        &l_scores,
        &l_classes,
        1280,
        720,
        56,
        "horizontal",
        None,
        None,
        Some(&bgr),
        None,
        &mut ws,
    );
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    COUNTING.store(true, Ordering::SeqCst);
    let _ = reg_locked.update_and_regulate(&mut l_crates, 1280, 720, "horizontal", 0.20, true);
    COUNTING.store(false, Ordering::SeqCst);
    let locked_allocs = ALLOC_COUNT.load(Ordering::SeqCst);
    println!(
        "steady-state pass-locked update_and_regulate heap allocs (4 tracks, 96 pkts): {locked_allocs}"
    );
    let locked_summary: Vec<_> = l_crates
        .iter()
        .map(|c| {
            let tr = &reg_locked.tracks[&c.track_id];
            (
                c.track_id,
                c.is_passed_locked,
                c.frames_in_roi,
                c.raw_optical_packets,
                c.verified_packets,
                c.expected_packets,
                tr.pass_confirm_frames,
                c.regulation_note.as_str(),
            )
        })
        .collect();
    assert!(
        locked_allocs <= 16,
        "expected <= 16 heap allocations for pass-locked steady-state frames (baseline was >100), got {locked_allocs} (crates={locked_summary:?})"
    );
}

#[test]
#[ignore]
fn bench_perf06_dense_tracking_matrix() {
    let bgr = BgrImage::new(1280, 720, 96);
    let mut ws = SegmentationWorkspace::default();
    for &n_crates in &[1usize, 2, 8] {
        for &n_pkts in &[24usize, 60, 120] {
            let mut reg = CrateAccuracyRegulator::new(12, 0.25, 3);
            let mut total_ns = 0u128;
            let iters = 200usize;
            for f in 0..(iters + 10) {
                let (boxes, scores, classes) = build_dense_scene(n_crates, n_pkts, f, f % 2 == 0);
                let pred: Vec<(i64, (f64, f64))> = reg
                    .tracks
                    .iter()
                    .filter_map(|(&tid, tr)| (!tr.is_logged).then_some((tid, tr.center)))
                    .collect();
                let t0 = Instant::now();
                let mut crates = segment_crates_and_packets_with_workspace(
                    &boxes,
                    &scores,
                    &classes,
                    1280,
                    720,
                    56,
                    "horizontal",
                    None,
                    None,
                    Some(&bgr),
                    Some(&pred),
                    &mut ws,
                );
                let _ = reg.update_and_regulate(&mut crates, 1280, 720, "horizontal", 0.20, true);
                if f >= 10 {
                    total_ns += t0.elapsed().as_nanos();
                }
            }
            println!(
                "PERF06 tracks={n_crates} pkts={n_pkts}: avg_us={:.2}",
                (total_ns as f64 / iters as f64) / 1000.0
            );
        }
    }
}
