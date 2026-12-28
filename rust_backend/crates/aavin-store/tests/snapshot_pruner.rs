use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use aavin_store::AsyncSnapshotWriter;

fn scratch_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "aavin_snap_pruner_{tag}_{}_{nanos}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn prepopulate_jpegs(dir: &Path, count: usize, payload: &[u8]) {
    for i in 0..count {
        let p = dir.join(format!("seed_{i:06}.jpg"));
        fs::write(&p, payload).expect("write seed jpg");
    }
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    assert!(!sorted.is_empty());
    let idx = (((sorted.len() - 1) as f64) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    cond()
}

fn jpg_files_and_bytes(dir: &Path) -> (usize, u64) {
    let mut count = 0usize;
    let mut bytes = 0u64;
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("jpg")
                && let Ok(meta) = entry.metadata()
            {
                count += 1;
                bytes += meta.len();
            }
        }
    }
    (count, bytes)
}

#[test]
fn writes_25_and_26_do_not_stall_with_5000_existing_jpegs() {
    let dir = scratch_dir("latency_5k");
    let seed_bytes = vec![0xFFu8; 256];
    prepopulate_jpegs(&dir, 5_000, &seed_bytes);

    // Use a generous cap so the 5,000 seed files remain in the directory during the test.
    let writer = AsyncSnapshotWriter::start(&dir, 7, 5 * 1024 * 1024 * 1024).unwrap();

    // Give the background pruner a brief moment to finish its initial startup seed
    // so we measure steady-state writes without startup I/O contention.
    std::thread::sleep(Duration::from_millis(200));

    let snap_bytes = vec![0xABu8; 4096];
    let thumb_bytes = vec![0xCDu8; 512];

    let total_writes = 35usize;
    let mut latencies = Vec::with_capacity(total_writes);

    for i in 1..=total_writes {
        let snap = dir.join(format!("crate_{i:04}.jpg"));
        let thumb = dir.join(format!("thumb_{i:04}.jpg"));
        let t0 = Instant::now();
        writer
            .write_precompressed(snap, thumb, snap_bytes.clone(), thumb_bytes.clone())
            .expect("write_precompressed should succeed");
        latencies.push(t0.elapsed());
    }

    let w25 = latencies[24];
    let w26 = latencies[25];
    let mut sorted = latencies.clone();
    sorted.sort();
    let p50 = percentile(&sorted, 0.50);
    let p95 = percentile(&sorted, 0.95);
    let p99 = percentile(&sorted, 0.99);
    let max = *sorted.last().unwrap();

    eprintln!(
        "[snapshot_pruner] 5000 files | w25={:?} w26={:?} p50={:?} p95={:?} p99={:?} max={:?}",
        w25, w26, p50, p95, p99, max
    );

    // Without synchronous prune_old_files on SnapshotWriter, the 25th and 26th writes
    // should not experience a multi-tens-of-milliseconds O(N_files) stall.
    // Allow generous headroom for fsync variance on slow CI disks while still catching
    // a synchronous 5,000-file read_dir + stat scan.
    let baseline_p50_ms = p50.as_secs_f64() * 1000.0;
    let w26_ms = w26.as_secs_f64() * 1000.0;
    let allowed_w26_ms = (baseline_p50_ms * 8.0).max(25.0);
    assert!(
        w26_ms <= allowed_w26_ms,
        "26th write stalled: w26={:.2}ms vs p50={:.2}ms (allowed <= {:.2}ms, p99={:?})",
        w26_ms,
        baseline_p50_ms,
        allowed_w26_ms,
        p99
    );

    drop(writer);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn background_pruner_evicts_expired_and_over_cap_files_to_85_percent() {
    let dir = scratch_dir("retention");

    // 1. Age-based eviction: create 4 expired files (10 days old) and 2 fresh files.
    let expired_time = SystemTime::now() - Duration::from_secs(10 * 86_400);
    let mut expired_paths = Vec::new();
    for i in 0..4 {
        let p = dir.join(format!("expired_{i}.jpg"));
        let f = fs::File::create(&p).expect("create expired file");
        fs::write(&p, vec![0x11u8; 1024]).expect("write expired");
        f.set_modified(expired_time).expect("set expired mtime");
        expired_paths.push(p);
    }

    // 2. Byte-cap eviction: create 20 files of 10 KiB each = 200 KiB with staggered mtimes
    //    under a 150 KiB cap -> should evict oldest files down to <= 85% of 150 KiB (127.5 KiB).
    let max_bytes: u64 = 150 * 1024;
    let target_85: u64 = (max_bytes as f64 * 0.85) as u64;
    let base_time = SystemTime::now() - Duration::from_secs(3600);
    let mut ordered_paths = Vec::new();
    for i in 0..20u64 {
        let p = dir.join(format!("cap_{i:02}.jpg"));
        fs::write(&p, vec![0x22u8; 10 * 1024]).expect("write cap file");
        let f = fs::OpenOptions::new().write(true).open(&p).expect("open");
        f.set_modified(base_time + Duration::from_secs(i * 10))
            .expect("set mtime");
        ordered_paths.push(p);
    }

    let writer = AsyncSnapshotWriter::start(&dir, 7, max_bytes).unwrap();

    // Wait for background pruner to evict expired files and trim bytes down to <= 85% of max_bytes.
    let pruned = wait_until(Duration::from_secs(5), || {
        let all_expired_gone = expired_paths.iter().all(|p| !p.exists());
        let (_, total_bytes) = jpg_files_and_bytes(&dir);
        all_expired_gone && total_bytes <= target_85
    });
    assert!(
        pruned,
        "background pruner did not evict expired / over-cap files in time: {:?}",
        jpg_files_and_bytes(&dir)
    );

    // Oldest cap files should be removed, newest cap files should remain.
    assert!(!ordered_paths[0].exists(), "oldest file should be evicted");
    assert!(
        ordered_paths.last().unwrap().exists(),
        "newest file should be retained"
    );

    // Now write 6 new pairs (14 KiB each): write #3 crosses 150 KiB and trims to ~122 KiB,
    // writes #4-#5 reach 150 KiB, and write #6 crosses 150 KiB again (164 KiB) to trigger
    // incremental eviction down to <= 85% of max_bytes.
    for i in 0..6 {
        let snap = dir.join(format!("crate_new_{i:02}.jpg"));
        let thumb = dir.join(format!("thumb_new_{i:02}.jpg"));
        writer
            .write_precompressed(snap, thumb, vec![0x33u8; 12 * 1024], vec![0x44u8; 2 * 1024])
            .expect("write_precompressed");
    }

    let incremental_pruned = wait_until(Duration::from_secs(5), || {
        let (_, total_bytes) = jpg_files_and_bytes(&dir);
        total_bytes <= target_85
    });
    assert!(
        incremental_pruned,
        "incremental pruner did not trim new writes down to <= 85% of max_bytes: {:?}",
        jpg_files_and_bytes(&dir)
    );
    assert!(
        dir.join("crate_new_05.jpg").exists(),
        "most recent written snapshot should be retained"
    );

    drop(writer);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dropping_writer_exits_both_threads_promptly() {
    let dir = scratch_dir("shutdown");
    prepopulate_jpegs(&dir, 1_000, &[0x55u8; 128]);

    let writer = AsyncSnapshotWriter::start(&dir, 7, 5 * 1024 * 1024 * 1024).unwrap();
    writer
        .write_precompressed(
            dir.join("crate_shutdown.jpg"),
            dir.join("thumb_shutdown.jpg"),
            vec![0xAAu8; 512],
            vec![0xBBu8; 128],
        )
        .expect("write before drop");

    let t0 = Instant::now();
    drop(writer);
    let elapsed = t0.elapsed();

    assert!(
        elapsed < Duration::from_secs(2),
        "dropping AsyncSnapshotWriter took too long: {elapsed:?}"
    );
    assert!(dir.join("crate_shutdown.jpg").exists());
    assert!(dir.join("thumb_shutdown.jpg").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bug08_snapshot_writer_propagates_spawn_failure_and_stops_cleanly() {
    let dir = scratch_dir("bug08_spawn_fail");
    assert!(
        AsyncSnapshotWriter::start_with_spawn_failure_for_test(&dir, true, false).is_err(),
        "SnapshotPruner spawn failure must return Err"
    );
    assert!(
        AsyncSnapshotWriter::start_with_spawn_failure_for_test(&dir, false, true).is_err(),
        "SnapshotWriter spawn failure must return Err and join pruner"
    );
    let writer = AsyncSnapshotWriter::start(&dir, 7, 5 * 1024 * 1024 * 1024).unwrap();
    writer
        .shutdown_and_join(Duration::from_secs(2))
        .expect("shutdown_and_join should complete cleanly within deadline");
    let _ = fs::remove_dir_all(&dir);
}
