use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use aavin_video::JpegStreamHub;
use bytes::Bytes;
use tokio::sync::Barrier;

struct CountingAlloc;

static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOC_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if new_size > layout.size() {
            ALLOC_BYTES.fetch_add(new_size - layout.size(), Ordering::Relaxed);
        }
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn reset_alloc_stats() {
    ALLOC_BYTES.store(0, Ordering::SeqCst);
    ALLOC_COUNT.store(0, Ordering::SeqCst);
}

fn read_alloc_stats() -> (usize, usize) {
    (
        ALLOC_BYTES.load(Ordering::SeqCst),
        ALLOC_COUNT.load(Ordering::SeqCst),
    )
}

/// Legacy baseline mirroring the previous `std::sync::Condvar` + `spawn_blocking` +
/// per-subscriber `Vec` multipart framing design.
#[derive(Clone)]
struct LegacyFrame {
    bytes: Bytes,
    seq: u64,
}

#[derive(Default)]
struct LegacyState {
    latest: Option<LegacyFrame>,
    seq: u64,
    closed: bool,
}

struct LegacyHub {
    state: Mutex<LegacyState>,
    cv: Condvar,
}

impl LegacyHub {
    fn new() -> Self {
        Self {
            state: Mutex::new(LegacyState::default()),
            cv: Condvar::new(),
        }
    }

    fn publish(&self, bytes: Bytes) {
        let mut g = self.state.lock().unwrap();
        g.seq += 1;
        g.latest = Some(LegacyFrame { bytes, seq: g.seq });
        self.cv.notify_all();
    }

    fn wait_next(&self, after_seq: u64, timeout: Duration) -> Option<LegacyFrame> {
        let mut g = self.state.lock().unwrap();
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(ref f) = g.latest
                && f.seq > after_seq
            {
                return Some(f.clone());
            }
            if g.closed {
                return None;
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (ng, _) = self.cv.wait_timeout(g, deadline - now).unwrap();
            g = ng;
        }
    }

    fn close(&self) {
        let mut g = self.state.lock().unwrap();
        g.closed = true;
        self.cv.notify_all();
    }
}

struct BenchResult {
    mean_us: f64,
    p95_us: f64,
    bytes_per_frame: usize,
    allocs_per_frame: f64,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

async fn bench_legacy(subscribers: usize, frames: usize, payload: &Bytes) -> BenchResult {
    let hub = Arc::new(LegacyHub::new());
    let done_barrier = Arc::new(Barrier::new(subscribers + 1));

    let mut handles = Vec::with_capacity(subscribers);
    for _ in 0..subscribers {
        let h = Arc::clone(&hub);
        let b = Arc::clone(&done_barrier);
        handles.push(tokio::spawn(async move {
            let mut after_seq = 0u64;
            let mut checksum = 0usize;
            for _ in 0..frames {
                let h2 = Arc::clone(&h);
                let frame = tokio::task::spawn_blocking(move || {
                    h2.wait_next(after_seq, Duration::from_secs(2))
                })
                .await
                .unwrap()
                .expect("legacy frame");
                after_seq = frame.seq;

                // Per-subscriber multipart Vec allocation + copy (previous routes.rs behavior)
                let mut part = Vec::with_capacity(96 + frame.bytes.len());
                let header_bytes = format!(
                    "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                    frame.bytes.len()
                );
                part.extend_from_slice(header_bytes.as_bytes());
                part.extend_from_slice(&frame.bytes);
                part.extend_from_slice(b"\r\n");
                let chunk = Bytes::from(part);
                checksum = checksum.wrapping_add(chunk.len());
                b.wait().await;
            }
            checksum
        }));
    }

    // Give subscribers a moment to enter wait_next before measuring.
    tokio::time::sleep(Duration::from_millis(20)).await;
    reset_alloc_stats();

    let mut latencies_us = Vec::with_capacity(frames);
    for _ in 0..frames {
        let t0 = Instant::now();
        hub.publish(payload.clone());
        done_barrier.wait().await;
        latencies_us.push(t0.elapsed().as_secs_f64() * 1e6);
    }

    let (bytes, allocs) = read_alloc_stats();
    hub.close();
    for h in handles {
        let _ = h.await;
    }

    latencies_us.sort_by(|a, b| a.total_cmp(b));
    let mean_us = latencies_us.iter().sum::<f64>() / latencies_us.len() as f64;
    BenchResult {
        mean_us,
        p95_us: percentile(&latencies_us, 0.95),
        bytes_per_frame: bytes / frames,
        allocs_per_frame: allocs as f64 / frames as f64,
    }
}

async fn bench_watch(subscribers: usize, frames: usize, payload: &Bytes) -> BenchResult {
    let hub = Arc::new(JpegStreamHub::new());
    let done_barrier = Arc::new(Barrier::new(subscribers + 1));

    let mut handles = Vec::with_capacity(subscribers);
    for _ in 0..subscribers {
        let mut sub = hub.subscribe();
        let b = Arc::clone(&done_barrier);
        handles.push(tokio::spawn(async move {
            let mut checksum = 0usize;
            for _ in 0..frames {
                let frame = sub.recv().await.expect("watch frame");
                let chunk = frame.multipart_chunk;
                checksum = checksum.wrapping_add(chunk.len());
                b.wait().await;
            }
            checksum
        }));
    }

    tokio::time::sleep(Duration::from_millis(20)).await;
    reset_alloc_stats();

    let mut latencies_us = Vec::with_capacity(frames);
    for _ in 0..frames {
        let t0 = Instant::now();
        hub.publish(payload.clone(), 1280, 720, t0);
        done_barrier.wait().await;
        latencies_us.push(t0.elapsed().as_secs_f64() * 1e6);
    }

    let (bytes, allocs) = read_alloc_stats();
    hub.close();
    for h in handles {
        let _ = h.await;
    }

    latencies_us.sort_by(|a, b| a.total_cmp(b));
    let mean_us = latencies_us.iter().sum::<f64>() / latencies_us.len() as f64;
    BenchResult {
        mean_us,
        p95_us: percentile(&latencies_us, 0.95),
        bytes_per_frame: bytes / frames,
        allocs_per_frame: allocs as f64 / frames as f64,
    }
}

fn main() {
    const FRAME_SIZE: usize = 64 * 1024;
    const FRAMES: usize = 100;

    let mut raw = vec![0xAAu8; FRAME_SIZE];
    raw[0] = 0xFF;
    raw[1] = 0xD8;
    raw[FRAME_SIZE - 2] = 0xFF;
    raw[FRAME_SIZE - 1] = 0xD9;
    let payload = Bytes::from(raw);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("build benchmark runtime");

    println!(
        "JPEG Fan-Out Benchmark ({FRAMES} frames x {} KiB payload)",
        FRAME_SIZE / 1024
    );
    println!(
        "{:<6} | {:<18} | {:>10} | {:>10} | {:>14} | {:>10}",
        "Subs", "Implementation", "Mean (us)", "P95 (us)", "Bytes / frame", "Allocs/fr"
    );
    println!("{}", "-".repeat(82));

    let mut watch_bytes_1 = 0usize;
    let mut watch_bytes_32 = 0usize;

    for &subs in &[1usize, 8, 32] {
        let legacy = rt.block_on(bench_legacy(subs, FRAMES, &payload));
        let watch = rt.block_on(bench_watch(subs, FRAMES, &payload));

        println!(
            "{:<6} | {:<18} | {:>10.1} | {:>10.1} | {:>14} | {:>10.2}",
            subs,
            "BEFORE (Condvar)",
            legacy.mean_us,
            legacy.p95_us,
            legacy.bytes_per_frame,
            legacy.allocs_per_frame
        );
        println!(
            "{:<6} | {:<18} | {:>10.1} | {:>10.1} | {:>14} | {:>10.2}",
            subs,
            "AFTER  (watch)",
            watch.mean_us,
            watch.p95_us,
            watch.bytes_per_frame,
            watch.allocs_per_frame
        );
        println!("{}", "-".repeat(82));

        if subs == 1 {
            watch_bytes_1 = watch.bytes_per_frame;
        }
        if subs == 32 {
            watch_bytes_32 = watch.bytes_per_frame;
        }
    }

    // Confirm O(1) allocation per published frame: 32 subscribers must stay within ~1 frame
    // (plus small Tokio task/waker slack) rather than scaling by 32x (~2 MiB/frame).
    assert!(
        watch_bytes_32 < watch_bytes_1 + FRAME_SIZE / 2,
        "expected O(1) allocation per frame across subscribers, got 1-sub={watch_bytes_1} B vs 32-sub={watch_bytes_32} B"
    );
    println!(
        "PASS: O(1) allocation verified (1 sub: {watch_bytes_1} B/frame, 32 subs: {watch_bytes_32} B/frame)"
    );
}
