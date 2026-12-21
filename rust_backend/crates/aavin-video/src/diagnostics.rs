use std::collections::{BTreeMap, VecDeque};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use chrono::Local;
use gstreamer as gst;

const MAX_DIAG_LINES: usize = 100;

static GST_LOG_RING: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
static GST_CAPS_CACHE: OnceLock<BTreeMap<String, bool>> = OnceLock::new();

fn log_ring() -> &'static Mutex<VecDeque<String>> {
    GST_LOG_RING.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_DIAG_LINES)))
}

pub fn record_gst_diagnostic(line: impl AsRef<str>) {
    let clean = line.as_ref().trim();
    if clean.is_empty() {
        return;
    }
    // Media-library debug messages may include an entire URI or a query token.
    let clean = if clean.to_ascii_lowercase().contains("rtsp://") {
        "[RTSP source details redacted]"
    } else { clean };
    let ts = Local::now().format("%H:%M:%S");
    let mut ring = log_ring().lock().unwrap_or_else(|e| e.into_inner());
    if ring.len() >= MAX_DIAG_LINES {
        ring.pop_front();
    }
    ring.push_back(format!("[{ts}] {clean}"));
}

pub fn get_gst_diagnostics() -> Vec<String> {
    let ring = log_ring().lock().unwrap_or_else(|e| e.into_inner());
    ring.iter().cloned().collect()
}

pub fn check_gstreamer_capabilities() -> BTreeMap<String, bool> {
    GST_CAPS_CACHE
        .get_or_init(|| {
            let gst_ok = gst::init().is_ok();
            let has = |elem: &str| {
                gst_ok && gst::ElementFactory::find(elem).is_some()
            };
            let mut caps = BTreeMap::new();
            caps.insert("gst_available".to_string(), gst_ok);
            caps.insert("nvh265dec".to_string(), has("nvh265dec"));
            caps.insert("nvh264dec".to_string(), has("nvh264dec"));
            caps.insert("rtspsrc".to_string(), has("rtspsrc"));
            caps.insert("v4l2src".to_string(), has("v4l2src"));
            // Direct GstCudaMemory replaces the legacy Python PyAV hevc_cuvid stdout pipe.
            caps.insert("hevc_cuvid".to_string(), false);
            record_gst_diagnostic(format!(
                "Capability probe: gst={gst_ok} nvh265dec={} nvh264dec={} rtspsrc={} v4l2src={}",
                caps["nvh265dec"], caps["nvh264dec"], caps["rtspsrc"], caps["v4l2src"]
            ));
            caps
        })
        .clone()
}

/// Mask credentials in `rtsp://user:pass@host:port/path` for logs and diagnostics.
pub fn mask_rtsp_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_owned() };
    let base = rest.split(['?', '#']).next().unwrap_or_default();
    let Some((userinfo, host)) = base.rsplit_once('@') else {
        return format!("{scheme}://{base}");
    };
    let user = userinfo.split_once(':').map_or("", |(user, _)| user);
    format!("{scheme}://{user}:****@{host}")
}

pub fn parse_rtsp_host_port(url: &str, default_host: &str, default_port: u16) -> (String, u16) {
    let after_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let host_part = after_scheme
        .rsplit_once('@')
        .map(|(_, right)| right)
        .unwrap_or(after_scheme);
    let authority = host_part.split('/').next().unwrap_or(host_part);
    if let Some((host, port_str)) = authority.rsplit_once(':')
        && let Ok(port) = port_str.parse::<u16>()
        && !host.is_empty()
    {
        return (host.to_string(), port);
    }
    if !authority.is_empty() {
        (authority.to_string(), default_port)
    } else {
        (default_host.to_string(), default_port)
    }
}

pub fn check_cctv_online(url: &str, timeout: Duration) -> bool {
    let (host, port) = parse_rtsp_host_port(url, "192.168.1.2", 554);
    let Ok(mut addrs) = format!("{host}:{port}").to_socket_addrs() else {
        return false;
    };
    let Some(addr) = addrs.next() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, timeout).is_ok()
}

pub fn default_cctv_rtsp() -> String {
    if let Ok(full) = std::env::var("AAVIN_CCTV_RTSP")
        && !full.trim().is_empty()
    {
        return full.trim().to_string();
    }
    let user = std::env::var("AAVIN_CCTV_USER").unwrap_or_else(|_| "admin".to_string());
    let pass = std::env::var("AAVIN_CCTV_PASS").unwrap_or_default();
    let host = std::env::var("AAVIN_CCTV_HOST").unwrap_or_else(|_| "192.168.1.2".to_string());
    let port = std::env::var("AAVIN_CCTV_PORT").unwrap_or_else(|_| "554".to_string());
    let path = std::env::var("AAVIN_CCTV_PATH").unwrap_or_else(|_| "live/ch0".to_string());
    if pass.trim().is_empty() {
        format!("rtsp://{host}:{port}/{path}")
    } else {
        format!("rtsp://{user}:{pass}@{host}:{port}/{path}")
    }
}

pub fn has_cctv_credentials(url: &str) -> bool {
    if let Ok(full) = std::env::var("AAVIN_CCTV_RTSP")
        && !full.trim().is_empty()
    {
        return true;
    }
    if let Ok(pass) = std::env::var("AAVIN_CCTV_PASS")
        && !pass.trim().is_empty()
    {
        return true;
    }
    let after = url.split("://").nth(1).unwrap_or(url);
    after.contains('@')
}
