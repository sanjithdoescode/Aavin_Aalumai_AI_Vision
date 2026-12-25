use std::collections::{BTreeMap, VecDeque};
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

struct RollingStage {
    samples: VecDeque<u64>,
}

impl Default for RollingStage {
    fn default() -> Self {
        Self {
            samples: VecDeque::with_capacity(ROLLING_STAGE_WINDOW),
        }
    }
}

impl RollingStage {
    fn push_ms(&mut self, ms: f64) {
        if !ms.is_finite() || ms < 0.0 {
            return;
        }
        let us = (ms * 1000.0).round().clamp(1.0, 60_000_000.0) as u64;
        if self.samples.len() >= ROLLING_STAGE_WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back(us);
    }

    fn summary(&self, scratch: &mut Histogram<u64>) -> serde_json::Value {
        if self.samples.is_empty() {
            return serde_json::json!({
                "p50": 0.0,
                "p95": 0.0,
                "p99": 0.0,
                "count": 0,
                "window_size": ROLLING_STAGE_WINDOW,
            });
        }
        scratch.reset();
        for &us in &self.samples {
            let _ = scratch.record(us);
        }
        let round2 = |us: u64| ((us as f64 / 1000.0) * 100.0).round() / 100.0;
        serde_json::json!({
            "p50": round2(scratch.value_at_quantile(0.50)),
            "p95": round2(scratch.value_at_quantile(0.95)),
            "p99": round2(scratch.value_at_quantile(0.99)),
            "count": self.samples.len(),
            "window_size": ROLLING_STAGE_WINDOW,
        })
    }
}

struct HistSet {
    queue_wait: RollingStage,
    decode: RollingStage,
    inference: RollingStage,
    pass1: RollingStage,
    pass2: RollingStage,
    track: RollingStage,
    overlay: RollingStage,
    total: RollingStage,
    scratch: Histogram<u64>,
}

impl Default for HistSet {
    fn default() -> Self {
        Self {
            queue_wait: RollingStage::default(),
            decode: RollingStage::default(),
            inference: RollingStage::default(),
            pass1: RollingStage::default(),
            pass2: RollingStage::default(),
            track: RollingStage::default(),
            overlay: RollingStage::default(),
            total: RollingStage::default(),
            scratch: new_hist(),
        }
    }
}

/// Rolling HDRHistogram stage timing collector (bounded 240-frame window) for `/healthz` and `/api/v1/diagnostics`.
pub struct StageTimings {
    inner: Mutex<HistSet>,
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

    pub fn snapshot(&self) -> BTreeMap<String, serde_json::Value> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut scratch = new_hist();
        std::mem::swap(&mut g.scratch, &mut scratch);
        let mut out = BTreeMap::new();
        out.insert("queue_wait".to_string(), g.queue_wait.summary(&mut scratch));
        out.insert("decode".to_string(), g.decode.summary(&mut scratch));
        out.insert("inference".to_string(), g.inference.summary(&mut scratch));
        out.insert("pass1".to_string(), g.pass1.summary(&mut scratch));
        out.insert("pass2".to_string(), g.pass2.summary(&mut scratch));
        out.insert("track".to_string(), g.track.summary(&mut scratch));
        out.insert("overlay".to_string(), g.overlay.summary(&mut scratch));
        out.insert("total".to_string(), g.total.summary(&mut scratch));
        g.scratch = scratch;
        out
    }

    pub fn inference_p50_p95(&self) -> (f64, f64) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.inference.samples.is_empty() {
            return (0.0, 0.0);
        }
        let mut scratch = new_hist();
        std::mem::swap(&mut g.scratch, &mut scratch);
        scratch.reset();
        for &us in &g.inference.samples {
            let _ = scratch.record(us);
        }
        let round2 = |us: u64| ((us as f64 / 1000.0) * 100.0).round() / 100.0;
        let res = (
            round2(scratch.value_at_quantile(0.50)),
            round2(scratch.value_at_quantile(0.95)),
        );
        g.scratch = scratch;
        res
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
}
