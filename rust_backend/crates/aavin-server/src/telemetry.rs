use std::collections::BTreeMap;
use std::sync::Mutex;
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

/// Cached NVML GPU telemetry reader with graceful fallback when NVML is unavailable.
pub struct GpuTelemetry {
    nvml: Option<Nvml>,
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
            cache: Mutex::new(initial),
            ttl: Duration::from_secs(5),
        }
    }

    pub fn sample(&self, force: bool) -> GpuSample {
        {
            let g = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if !force && g.sampled_at.elapsed() < self.ttl {
                return g.clone();
            }
        }
        if let Some(fresh) = query_nvml(self.nvml.as_ref()) {
            let mut g = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            *g = fresh.clone();
            return fresh;
        }
        let g = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        g.clone()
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

fn new_hist() -> Histogram<u64> {
    // 1 us to 60 s, 3 significant digits
    Histogram::<u64>::new_with_bounds(1, 60_000_000, 3).expect("valid hdrhistogram bounds")
}

struct HistSet {
    decode: Histogram<u64>,
    inference: Histogram<u64>,
    pass1: Histogram<u64>,
    pass2: Histogram<u64>,
    track: Histogram<u64>,
    overlay: Histogram<u64>,
    total: Histogram<u64>,
}

impl Default for HistSet {
    fn default() -> Self {
        Self {
            decode: new_hist(),
            inference: new_hist(),
            pass1: new_hist(),
            pass2: new_hist(),
            track: new_hist(),
            overlay: new_hist(),
            total: new_hist(),
        }
    }
}

fn record_ms(h: &mut Histogram<u64>, ms: f64) {
    if !ms.is_finite() || ms < 0.0 {
        return;
    }
    let us = (ms * 1000.0).round().clamp(1.0, 60_000_000.0) as u64;
    let _ = h.record(us);
}

fn hist_summary(h: &Histogram<u64>) -> serde_json::Value {
    if h.is_empty() {
        return serde_json::json!({ "p50": 0.0, "p95": 0.0, "p99": 0.0, "count": 0 });
    }
    let round2 = |us: u64| ((us as f64 / 1000.0) * 100.0).round() / 100.0;
    serde_json::json!({
        "p50": round2(h.value_at_quantile(0.50)),
        "p95": round2(h.value_at_quantile(0.95)),
        "p99": round2(h.value_at_quantile(0.99)),
        "count": h.len(),
    })
}

/// Rolling HDRHistogram stage timing collector for `/healthz` and `/api/v1/diagnostics`.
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
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        record_ms(&mut g.decode, decode_ms);
        record_ms(&mut g.inference, pass1_ms + pass2_ms.unwrap_or(0.0));
        record_ms(&mut g.pass1, pass1_ms);
        if let Some(p2) = pass2_ms {
            record_ms(&mut g.pass2, p2);
        }
        record_ms(&mut g.track, track_ms);
        if let Some(ov) = overlay_ms {
            record_ms(&mut g.overlay, ov);
        }
        record_ms(&mut g.total, total_ms);
    }

    pub fn snapshot(&self) -> BTreeMap<String, serde_json::Value> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = BTreeMap::new();
        out.insert("decode".to_string(), hist_summary(&g.decode));
        out.insert("inference".to_string(), hist_summary(&g.inference));
        out.insert("pass1".to_string(), hist_summary(&g.pass1));
        out.insert("pass2".to_string(), hist_summary(&g.pass2));
        out.insert("track".to_string(), hist_summary(&g.track));
        out.insert("overlay".to_string(), hist_summary(&g.overlay));
        out.insert("total".to_string(), hist_summary(&g.total));
        out
    }

    pub fn inference_p50_p95(&self) -> (f64, f64) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.inference.is_empty() {
            return (0.0, 0.0);
        }
        let round2 = |us: u64| ((us as f64 / 1000.0) * 100.0).round() / 100.0;
        (
            round2(g.inference.value_at_quantile(0.50)),
            round2(g.inference.value_at_quantile(0.95)),
        )
    }

    pub fn reset(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        *g = HistSet::default();
    }
}
