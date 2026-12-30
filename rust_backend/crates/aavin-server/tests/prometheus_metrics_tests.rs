use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use aavin_core::BgrImage;
use aavin_server::telemetry::GpuSample;
use aavin_server::{AppState, PipelineCmd, ServerConfig, build_router};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_prom_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn real_frontend_dist() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("web_dashboard/frontend/dist")
}

async fn http_raw(port: u16, req: &str) -> (String, HashMap<String, String>, Vec<u8>) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect test server");
    stream.write_all(req.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("http header separator");
    let raw_headers = String::from_utf8_lossy(&buf[..split]).to_string();
    let mut lines = raw_headers.lines();
    let status = lines.next().unwrap_or("").to_string();
    let mut map = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            map.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    (status, map, buf[split + 4..].to_vec())
}

#[tokio::test]
async fn prometheus_metrics_gated_and_exposes_valid_text_exposition() {
    let data_dir = temp_dir("metrics");
    let cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let jpeg_hub = encoder.hub();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, jpeg_hub.clone(), cmd_tx).unwrap();
    let token = state.api_token().to_string();

    // Seed stage timings, GPU telemetry (including label-escaping chars), FPS, processed/dropped,
    // outbox pending + quarantine, MJPEG encode, and SSE subscriber.
    state
        .timings
        .record_with_queue(0.4, 1.1, 8.5, Some(2.0), 0.7, Some(0.3), 13.0);
    state
        .timings
        .record_with_queue(0.5, 1.2, 16.0, None, 0.8, Some(0.4), 18.9);
    state.gpu.set_probe_for_test(|| {
        Some(GpuSample::new(
            1536,
            8192,
            "NVIDIA \"RTX\" 4060\nTest".to_string(),
        ))
    });
    state.gpu.refresh();
    state.processed_frames.store(42, Ordering::Relaxed);
    {
        let mut rt = state.runtime.lock().unwrap();
        rt.current_frame.capture_fps = 25.0;
        rt.current_frame.inference_fps = 24.8;
        rt.skipped_live_frames = 3;
        rt.total_crates = 12;
        rt.passed_crates = 11;
        rt.defect_crates = 1;
    }

    // Quarantine 1 row and keep 1 valid pending row in SQLite outbox.
    {
        let conn = rusqlite::Connection::open(data_dir.join("pending_inspections.db")).unwrap();
        conn.execute(
            "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr)
             VALUES (1, 'CR-PROM-BAD', 1, '2026-12-29T09:00:00+05:30', '{bad-json', 0, 0, NULL)",
            [],
        )
        .unwrap();
    }
    assert!(state.outbox.next_valid_or_quarantine().unwrap().is_none());
    let pending_rec = aavin_core::CrateRecord {
        crate_id: "CR-PROM-PEND".to_string(),
        timestamp: "09:00:01".to_string(),
        dominant_name: "Aavin Delite 500ml".to_string(),
        dominant_id: "blue_500".to_string(),
        raw_optical_packets: 24,
        verified_packets: 24,
        total_packets: 24,
        is_compensated: false,
        overlap_note: String::new(),
        expected_packets: 24,
        total_liters: 12.0,
        total_value_rs: 528.0,
        verdict: "PASSED".to_string(),
        verdict_level: "pass".to_string(),
        breakdown: BTreeMap::from([("blue_500".to_string(), 24)]),
        snapshot_url: String::new(),
        thumbnail_url: String::new(),
        db_row_id: None,
        id_ambiguous: None,
    };
    state
        .outbox
        .push(&aavin_store::PendingInspection {
            shift_id: 1,
            observed: chrono::Local::now(),
            record: pending_rec,
            frame: None,
        })
        .unwrap();

    // Hold 1 active SSE subscriber + 1 active MJPEG subscriber and trigger 1 JPEG encode.
    let _sse_sub = state.sse_tx.subscribe();
    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sd_tx, sd_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = sd_rx.await;
            })
            .await
            .unwrap();
    });

    let mut mjpeg_sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    mjpeg_sock
        .write_all(b"GET /video_feed HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while jpeg_hub.subscriber_count() < 1 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    encoder.submit(BgrImage::new(64, 64, 128), Instant::now());
    let wait_enc = Instant::now() + Duration::from_secs(2);
    while jpeg_hub.metrics().encoded_frames < 1 && Instant::now() < wait_enc {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // 1. Unauthenticated /metrics -> 401
    let (unauth_st, _, _) = http_raw(
        port,
        "GET /metrics HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(unauth_st.starts_with("HTTP/1.1 401"), "{unauth_st}");

    // 2. Authenticated /metrics -> 200 with Prometheus 0.0.4 Content-Type
    let (st, hdrs, body) = http_raw(
        port,
        &format!(
            "GET /metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(st.starts_with("HTTP/1.1 200 OK"), "{st}");
    assert_eq!(
        hdrs.get("content-type").map(String::as_str),
        Some("text/plain; version=0.0.4; charset=utf-8")
    );
    assert!(
        hdrs.get("cache-control")
            .is_some_and(|v| v.contains("no-store")),
        "{hdrs:?}"
    );

    let text = String::from_utf8(body).unwrap();
    assert!(text.ends_with('\n'));

    // Validate line-by-line Prometheus 0.0.4 structure
    let mut help_families = std::collections::HashSet::new();
    let mut type_families = std::collections::HashSet::new();
    for line in text.lines() {
        assert!(
            !line.is_empty(),
            "unexpected blank line in Prometheus exposition"
        );
        if let Some(rest) = line.strip_prefix("# HELP ") {
            let name = rest.split_whitespace().next().unwrap();
            assert!(
                help_families.insert(name.to_string()),
                "duplicate HELP for {name}"
            );
        } else if let Some(rest) = line.strip_prefix("# TYPE ") {
            let mut parts = rest.split_whitespace();
            let name = parts.next().unwrap();
            let kind = parts.next().unwrap();
            assert!(
                matches!(kind, "counter" | "gauge" | "histogram" | "summary"),
                "invalid Prometheus type {kind} for {name}"
            );
            assert!(
                type_families.insert(name.to_string()),
                "duplicate TYPE for {name}"
            );
        } else {
            assert!(!line.starts_with('#'), "unexpected comment line: {line}");
            let (metric_part, val_part) = line.rsplit_once(' ').expect("metric value pair");
            assert!(!metric_part.is_empty());
            let parsed: f64 = val_part.parse().unwrap_or_else(|_| {
                panic!("non-numeric metric value in line: {line}");
            });
            assert!(
                parsed.is_finite(),
                "non-finite metric value in line: {line}"
            );
        }
    }
    assert_eq!(help_families, type_families);

    // Verify expected metric values
    assert!(text.contains("# TYPE aavin_admission_write_seconds_total counter\n"));
    assert!(text.contains("aavin_admission_write_seconds_total 0.000000000\n"));
    assert!(
        text.contains("aavin_inference_duration_seconds_bucket{le=\"0.025\"} 2\n"),
        "{text}"
    );
    assert!(
        text.contains("aavin_inference_duration_seconds_bucket{le=\"+Inf\"} 2\n"),
        "{text}"
    );
    assert!(
        text.contains("aavin_inference_duration_seconds_count 2\n"),
        "{text}"
    );
    assert!(
        text.contains("aavin_stage_latency_ms{stage=\"inference\",quantile=\"0.95\"}"),
        "{text}"
    );
    assert!(
        text.contains("aavin_pipeline_capture_fps 25.00\n"),
        "{text}"
    );
    assert!(
        text.contains("aavin_pipeline_inference_fps 24.80\n"),
        "{text}"
    );
    assert!(
        text.contains("aavin_pipeline_processed_frames_total 42\n"),
        "{text}"
    );
    assert!(
        text.contains("aavin_pipeline_dropped_frames_total 3\n"),
        "{text}"
    );
    assert!(
        text.contains("aavin_mjpeg_encoded_frames_total 1\n"),
        "{text}"
    );
    assert!(
        text.contains("aavin_mjpeg_encode_errors_total 0\n"),
        "{text}"
    );
    assert!(
        text.contains("aavin_mjpeg_dropped_mailbox_frames_total 0\n"),
        "{text}"
    );
    assert!(
        text.contains(
            "aavin_gpu_memory_used_bytes{gpu=\"NVIDIA \\\"RTX\\\" 4060\\nTest\"} 1610612736\n"
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "aavin_gpu_memory_total_bytes{gpu=\"NVIDIA \\\"RTX\\\" 4060\\nTest\"} 8589934592\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("aavin_outbox_pending_inspections 1\n"),
        "{text}"
    );
    assert!(
        text.contains("aavin_outbox_quarantined_total 1\n"),
        "{text}"
    );
    assert!(text.contains("aavin_sse_subscribers 1\n"), "{text}");
    assert!(text.contains("aavin_mjpeg_subscribers 1\n"), "{text}");
    assert!(text.contains("aavin_shift_crates_total 12\n"), "{text}");

    drop(mjpeg_sock);
    let _ = sd_tx.send(());
    let _ = srv.await;
    jpeg_hub.close();
    encoder.stop();
    drop(state);
    let _ = fs::remove_dir_all(&data_dir);
}
