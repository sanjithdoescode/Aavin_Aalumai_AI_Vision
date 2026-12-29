use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aavin_core::{GPU_NAME_DEFAULT, GPU_TOTAL_MB_DEFAULT};
use hdrhistogram::Histogram;
use nvml_wrapper::Nvml;

#[derive(Debug, Clone)]
pub struct GpuSample {
    pub used_mb: i64,
    pub total_mb: i64,
    pub name: String,
    sampled_at: Instant,
}

impl GpuSample {
    pub fn new(used_mb: i64, total_mb: i64, name: String) -> Self {
        Self {
            used_mb,
            total_mb,
            name,
            sampled_at: Instant::now(),
        }
    }
}

type GpuProbeFn = Arc<dyn Fn() -> Option<GpuSample> + Send + Sync>;

/// Cached NVML GPU telemetry reader with graceful fallback when NVML is unavailable.
pub struct GpuTelemetry {
    nvml: Option<Nvml>,
    probe: Mutex<Option<GpuProbeFn>>,
    cache: Mutex<GpuSample>,
    ttl: Duration,
}

impl Default for GpuTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuTelemetry {
    pub fn new() -> Self {
        let nvml = Nvml::init().ok();
        let initial = query_nvml(nvml.as_ref()).unwrap_or_else(|| GpuSample {
            used_mb: 0,
            total_mb: GPU_TOTAL_MB_DEFAULT,
            name: GPU_NAME_DEFAULT.to_string(),
            sampled_at: Instant::now() - Duration::from_secs(60),
        });
        Self {
            nvml,
            probe: Mutex::new(None),
            cache: Mutex::new(initial),
            ttl: Duration::from_secs(5),
        }
    }

    #[doc(hidden)]
    pub fn with_probe(
        initial: GpuSample,
        ttl: Duration,
        probe: impl Fn() -> Option<GpuSample> + Send + Sync + 'static,
    ) -> Self {
        Self {
            nvml: None,
            probe: Mutex::new(Some(Arc::new(probe))),
            cache: Mutex::new(initial),
            ttl,
        }
    }

    #[doc(hidden)]
    pub fn set_probe_for_test(
        &self,
        probe: impl Fn() -> Option<GpuSample> + Send + Sync + 'static,
    ) {
        *self.probe.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(probe));
    }

    /// Return the latest cached GPU sample without invoking any NVML FFI calls.
    pub fn cached_sample(&self) -> GpuSample {
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Query NVML (or custom test probe) synchronously and update the cached sample.
    /// Intended for background polling or `tokio::task::spawn_blocking` contexts.
    pub fn refresh(&self) -> GpuSample {
        let probe = self
            .probe
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let fresh = if let Some(probe) = probe {
            probe()
        } else {
            query_nvml(self.nvml.as_ref())
        };
        if let Some(fresh) = fresh {
            let mut g = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            *g = fresh.clone();
            return fresh;
        }
        self.cached_sample()
    }

    pub fn sample(&self, force: bool) -> GpuSample {
        if !force {
            let g = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if g.sampled_at.elapsed() < self.ttl {
                return g.clone();
            }
        }
        self.refresh()
    }
}

fn query_nvml(nvml: Option<&Nvml>) -> Option<GpuSample> {
    let dev = nvml?.device_by_index(0).ok()?;
    let mem = dev.memory_info().ok()?;
    let name = dev.name().unwrap_or_else(|_| GPU_NAME_DEFAULT.to_string());
    Some(GpuSample {
        used_mb: (mem.used / (1024 * 1024)) as i64,
        total_mb: (mem.total / (1024 * 1024)) as i64,
        name,
        sampled_at: Instant::now(),
    })
}

pub const ROLLING_STAGE_WINDOW: usize = 240;

fn new_hist() -> Histogram<u64> {
    // 1 us to 60 s, 3 significant digits
    Histogram::<u64>::new_with_bounds(1, 60_000_000, 3).expect("valid hdrhistogram bounds")
}

#[derive(Clone, Copy)]
struct RollingStage {
    samples: [u64; ROLLING_STAGE_WINDOW],
    head: usize,
    len: usize,
}

impl Default for RollingStage {
    fn default() -> Self {
        Self {
            samples: [0u64; ROLLING_STAGE_WINDOW],
            head: 0,
            len: 0,
        }
    }
}

impl RollingStage {
    fn push_ms(&mut self, ms: f64) {
        if !ms.is_finite() || ms < 0.0 {
            return;
        }
        let us = (ms * 1000.0).round().clamp(1.0, 60_000_000.0) as u64;
        self.samples[self.head] = us;
        self.head = (self.head + 1) % ROLLING_STAGE_WINDOW;
        if self.len < ROLLING_STAGE_WINDOW {
            self.len += 1;
        }
    }

    fn summary(&self, scratch: &mut Histogram<u64>) -> (f64, f64, serde_json::Value) {
        if self.len == 0 {
            return (
                0.0,
                0.0,
                serde_json::json!({
                    "p50": 0.0,
                    "p95": 0.0,
                    "p99": 0.0,
                    "count": 0,
                    "window_size": ROLLING_STAGE_WINDOW,
                }),
            );
        }
        scratch.reset();
        for &us in self.iter_samples() {
            let _ = scratch.record(us);
        }
        let round2 = |us: u64| ((us as f64 / 1000.0) * 100.0).round() / 100.0;
        let p50 = round2(scratch.value_at_quantile(0.50));
        let p95 = round2(scratch.value_at_quantile(0.95));
        let p99 = round2(scratch.value_at_quantile(0.99));
        let val = serde_json::json!({
            "p50": p50,
            "p95": p95,
            "p99": p99,
            "count": self.len,
            "window_size": ROLLING_STAGE_WINDOW,
        });
        (p50, p95, val)
    }

    fn iter_samples(&self) -> &[u64] {
        // Every recorded element lies in `0..self.len` when unfilled, and across `0..ROLLING_STAGE_WINDOW`
        // once full (order is irrelevant for histogram quantiles).
        &self.samples[..self.len]
    }
}

#[derive(Clone, Copy, Default)]
struct HistSet {
    queue_wait: RollingStage,
    decode: RollingStage,
    inference: RollingStage,
    pass1: RollingStage,
    pass2: RollingStage,
    track: RollingStage,
    overlay: RollingStage,
    total: RollingStage,
}

/// Reusable HDRHistogram scratch kept completely outside `StageTimings::inner`.
pub struct StageTimingScratch {
    hist: Histogram<u64>,
}

impl Default for StageTimingScratch {
    fn default() -> Self {
        Self::new()
    }
}

impl StageTimingScratch {
    pub fn new() -> Self {
        Self { hist: new_hist() }
    }
}

/// Rolling HDRHistogram stage timing collector (bounded 240-frame window) for `/healthz` and `/api/v1/diagnostics`.
pub struct StageTimings {
    inner: Mutex<HistSet>,
    eval_scratch: Mutex<Histogram<u64>>,
}

impl Default for StageTimings {
    fn default() -> Self {
        Self::new()
    }
}

impl StageTimings {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HistSet::default()),
            eval_scratch: Mutex::new(new_hist()),
        }
    }

    pub fn record(
        &self,
        decode_ms: f64,
        pass1_ms: f64,
        pass2_ms: Option<f64>,
        track_ms: f64,
        overlay_ms: Option<f64>,
        total_ms: f64,
    ) {
        self.record_with_queue(0.0, decode_ms, pass1_ms, pass2_ms, track_ms, overlay_ms, total_ms);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_with_queue(
        &self,
        queue_wait_ms: f64,
        decode_ms: f64,
        pass1_ms: f64,
        pass2_ms: Option<f64>,
        track_ms: f64,
        overlay_ms: Option<f64>,
        total_ms: f64,
    ) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.queue_wait.push_ms(queue_wait_ms);
        g.decode.push_ms(decode_ms);
        g.inference.push_ms(pass1_ms + pass2_ms.unwrap_or(0.0));
        g.pass1.push_ms(pass1_ms);
        if let Some(p2) = pass2_ms {
            g.pass2.push_ms(p2);
        }
        g.track.push_ms(track_ms);
        if let Some(ov) = overlay_ms {
            g.overlay.push_ms(ov);
        }
        g.total.push_ms(total_ms);
    }

    fn format_samples(
        copied: HistSet,
        scratch: &mut Histogram<u64>,
    ) -> ((f64, f64), BTreeMap<String, serde_json::Value>) {
        let mut out = BTreeMap::new();
        out.insert("queue_wait".to_string(), copied.queue_wait.summary(scratch).2);
        out.insert("decode".to_string(), copied.decode.summary(scratch).2);
        let (inf_p50, inf_p95, inf_val) = copied.inference.summary(scratch);
        out.insert("inference".to_string(), inf_val);
        out.insert("pass1".to_string(), copied.pass1.summary(scratch).2);
        out.insert("pass2".to_string(), copied.pass2.summary(scratch).2);
        out.insert("track".to_string(), copied.track.summary(scratch).2);
        out.insert("overlay".to_string(), copied.overlay.summary(scratch).2);
        out.insert("total".to_string(), copied.total.summary(scratch).2);
        ((inf_p50, inf_p95), out)
    }

    /// Capture one coherent point-in-time copy of all rolling stage buffers under a brief
    /// lock, then evaluate HDRHistogram quantiles completely outside `self.inner`.
    pub fn snapshot_with_inference_using(
        &self,
        scratch: &mut StageTimingScratch,
    ) -> ((f64, f64), BTreeMap<String, serde_json::Value>) {
        let copied = *self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::format_samples(copied, &mut scratch.hist)
    }

    /// Capture one coherent snapshot returning `(inference_p50_p95, all_stage_timings)` in a
    /// single lock acquisition while reusing internal HDRHistogram scratch outside `self.inner`.
    pub fn snapshot_with_inference(&self) -> ((f64, f64), BTreeMap<String, serde_json::Value>) {
        let copied = *self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut scratch = self.eval_scratch.lock().unwrap_or_else(|e| e.into_inner());
        Self::format_samples(copied, &mut scratch)
    }

    pub fn snapshot(&self) -> BTreeMap<String, serde_json::Value> {
        self.snapshot_with_inference().1
    }

    pub fn inference_p50_p95(&self) -> (f64, f64) {
        let inf = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.inference
        };
        if inf.len == 0 {
            return (0.0, 0.0);
        }
        let mut scratch = self.eval_scratch.lock().unwrap_or_else(|e| e.into_inner());
        let (p50, p95, _) = inf.summary(&mut scratch);
        (p50, p95)
    }

    pub fn reset(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        *g = HistSet::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn cached_sample_never_invokes_probe_and_refresh_updates_cache() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_clone = calls.clone();
        let initial = GpuSample {
            used_mb: 128,
            total_mb: 8192,
            name: "Initial GPU".to_string(),
            sampled_at: Instant::now() - Duration::from_secs(60),
        };
        let gpu = GpuTelemetry::with_probe(initial, Duration::from_secs(5), move || {
            let n = calls_clone.fetch_add(1, Ordering::SeqCst) + 1;
            if n == 2 {
                // Simulate transient NVML failure: cache must be retained
                None
            } else {
                Some(GpuSample::new(
                    256 * n as i64,
                    8192,
                    format!("Refreshed GPU #{n}"),
                ))
            }
        });

        // cached_sample must never invoke the probe even when TTL is expired
        let cached = gpu.cached_sample();
        assert_eq!(cached.used_mb, 128);
        assert_eq!(cached.name, "Initial GPU");
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // refresh invokes the probe and updates cache
        let first = gpu.refresh();
        assert_eq!(first.used_mb, 256);
        assert_eq!(first.name, "Refreshed GPU #1");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(gpu.cached_sample().used_mb, 256);

        // transient None preserves previous cached sample
        let fallback = gpu.refresh();
        assert_eq!(fallback.used_mb, 256);
        assert_eq!(fallback.name, "Refreshed GPU #1");
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        // sample(true) forces a fresh probe
        let forced = gpu.sample(true);
        assert_eq!(forced.used_mb, 768);
        assert_eq!(forced.name, "Refreshed GPU #3");
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn perf08_stage_timings_snapshot_releases_writer_lock_before_histogram_work() {
        let timings = StageTimings::new();
        for i in 0..240 {
            let base = 5.0 + (i % 15) as f64 * 0.25;
            timings.record_with_queue(0.4, 1.2, base, Some(1.5), 0.7, Some(0.3), base + 3.7);
        }

        // Hold external reader `eval_scratch` lock while calling `record_with_queue` on writer path:
        // writer must NEVER block on HDRHistogram calculation.
        let held_eval = timings.eval_scratch.lock().unwrap();
        timings.record_with_queue(0.5, 1.3, 6.5, Some(1.6), 0.8, Some(0.4), 10.6);
        drop(held_eval);

        let ((p50, p95), map) = timings.snapshot_with_inference();
        assert_eq!(map["inference"]["p50"].as_f64(), Some(p50));
        assert_eq!(map["inference"]["p95"].as_f64(), Some(p95));
        assert_eq!(map["inference"]["count"].as_u64(), Some(240));

        let mut ext_scratch = StageTimingScratch::new();
        let ((ep50, ep95), emap) = timings.snapshot_with_inference_using(&mut ext_scratch);
        assert_eq!((ep50, ep95), (p50, p95));
        assert_eq!(emap, map);
    }
}
