use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use aavin_infer::Nv12ColorSpec;
use aavin_video::{
    CrateOverlayItem, DEFAULT_HUD_HEIGHT, DEFAULT_JPEG_QUALITY, FramePayload, GstRTSPReader,
    HudOverlayInput, HudRenderer, MappedCudaNv12, MjpegEncoder, PacketOverlayItem, RtspConfig,
    SimulationSource, VideoFileConfig, VideoFileReader, check_cctv_online,
    check_gstreamer_capabilities, encode_bgr_jpeg, get_gst_diagnostics, mask_rtsp_url,
    parse_rtsp_host_port, record_gst_diagnostic,
};

fn read_vm_rss_kb() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb_str = rest.split_whitespace().next().unwrap_or("0");
            return kb_str.parse::<u64>().unwrap_or(0);
        }
    }
    0
}

fn find_5mp_mkv() -> PathBuf {
    if let Ok(explicit) = std::env::var("AAVIN_5MP_TEST_MKV")
        && !explicit.trim().is_empty()
    {
        let p = PathBuf::from(explicit.trim());
        assert!(
            p.is_file(),
            "AAVIN_5MP_TEST_MKV does not exist: {}",
            p.display()
        );
        verify_optional_mkv_sha256(&p);
        return p;
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // crates/aavin-video -> rust_backend -> Aavin-RFDETR
    let root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .expect("workspace root");
    let candidates = [
        root.join("web_dashboard/uploads/part001_170914_00000.mkv"),
        root.join("recordings/session_2026-12-15_17-09-14/part001_170914_00000.mkv"),
    ];
    for c in &candidates {
        if c.is_file() {
            verify_optional_mkv_sha256(c);
            return c.clone();
        }
    }
    panic!("5MP test MKV not found in AAVIN_5MP_TEST_MKV or expected locations: {candidates:?}");
}

fn verify_optional_mkv_sha256(path: &PathBuf) {
    let Ok(expected) = std::env::var("AAVIN_5MP_TEST_MKV_SHA256") else {
        return;
    };
    let expected = expected.trim().to_ascii_lowercase();
    if expected.is_empty() {
        return;
    }
    let out = std::process::Command::new("sha256sum")
        .arg(path)
        .output()
        .expect("run sha256sum on 5MP MKV");
    assert!(
        out.status.success(),
        "sha256sum failed on {}",
        path.display()
    );
    let actual = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    assert_eq!(
        actual,
        expected,
        "checksum mismatch on {}: expected {expected}, got {actual}",
        path.display()
    );
}

#[test]
fn diagnostics_masking_parsing_and_ring_bound() {
    assert_eq!(
        mask_rtsp_url("rtsp://user:pass@host/live?token=hidden"),
        "rtsp://user:****@host/live"
    );
    assert_eq!(mask_rtsp_url("file:abc@xyz://test"), "file:abc@xyz://test");
    record_gst_diagnostic("connection failed rtsp://user:private@host/live?token=hidden");
    assert!(
        !get_gst_diagnostics()
            .iter()
            .any(|l| l.contains("private") || l.contains("hidden"))
    );
    assert_eq!(
        mask_rtsp_url("rtsp://admin:supersecret@192.168.1.2:554/live/ch0"),
        "rtsp://admin:****@192.168.1.2:554/live/ch0"
    );
    assert_eq!(
        mask_rtsp_url("rtsp://admin:p@ss:word@192.168.1.2:554/live/ch0"),
        "rtsp://admin:****@192.168.1.2:554/live/ch0"
    );
    assert_eq!(
        mask_rtsp_url("rtsp://192.168.1.2:554/live/ch0"),
        "rtsp://192.168.1.2:554/live/ch0"
    );

    assert_eq!(
        parse_rtsp_host_port("rtsp://u:p@10.0.0.5:8554/stream", "192.168.1.2", 554),
        ("10.0.0.5".to_string(), 8554)
    );
    assert_eq!(
        parse_rtsp_host_port("rtsp://10.0.0.9/live/ch0", "192.168.1.2", 554),
        ("10.0.0.9".to_string(), 554)
    );

    for i in 0..120 {
        record_gst_diagnostic(format!("ring-bound-entry-{i:03}"));
    }
    let lines = get_gst_diagnostics();
    assert_eq!(lines.len(), 100, "diagnostic ring must cap at 100 entries");
    assert!(
        lines.last().unwrap().contains("ring-bound-entry-119"),
        "latest entry missing: {:?}",
        lines.last()
    );
    assert!(
        !lines.iter().any(|l| l.contains("ring-bound-entry-019")),
        "old entry 019 should have been evicted"
    );

    let caps = check_gstreamer_capabilities();
    assert_eq!(caps.get("gst_available").copied(), Some(true));
    assert_eq!(caps.get("nvh265dec").copied(), Some(true));
    assert_eq!(caps.get("rtspsrc").copied(), Some(true));
    assert_eq!(caps.get("hevc_cuvid").copied(), Some(false));

    // Closed ephemeral localhost port must time out / fail quickly
    let closed_port = {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        l.local_addr().unwrap().port()
    };
    let t0 = Instant::now();
    assert!(!check_cctv_online(
        &format!("rtsp://127.0.0.1:{closed_port}/live/ch0"),
        Duration::from_millis(250)
    ));
    assert!(t0.elapsed() < Duration::from_secs(2));
}

#[test]
fn rtsp_reconnect_and_watchdog_stress() {
    // 1. Closed port fast error -> reconnect cycle
    let closed_port = {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        l.local_addr().unwrap().port()
    };
    let url = format!("rtsp://user:hiddenpass@127.0.0.1:{closed_port}/live/ch0");
    let mut reader = GstRTSPReader::start(
        url,
        RtspConfig {
            watchdog_timeout: Duration::from_millis(600),
            reconnect_delay: Duration::from_millis(120),
            use_h264: false,
        },
    )
    .expect("start GstRTSPReader");
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline && reader.telemetry().reconnect_count < 2 {
        thread::sleep(Duration::from_millis(50));
    }
    let tel = reader.telemetry();
    assert!(
        tel.reconnect_count >= 2,
        "expected >= 2 reconnects on closed port, got {}",
        tel.reconnect_count
    );
    assert!(!tel.connected);
    assert!(tel.target_url.contains("user:****@"));
    assert!(!tel.target_url.contains("hiddenpass"));
    let t_stop = Instant::now();
    reader.stop();
    assert!(
        t_stop.elapsed() < Duration::from_secs(3),
        "GstRTSPReader::stop hung: {:?}",
        t_stop.elapsed()
    );

    // 2. Silent TCP server -> verifies frame-age watchdog triggers reconnect cleanly
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind silent tcp listener");
    listener
        .set_nonblocking(true)
        .expect("set_nonblocking listener");
    let port = listener.local_addr().unwrap().port();
    let keep_server = Arc::new(AtomicBool::new(true));
    let ks = Arc::clone(&keep_server);
    let srv = thread::spawn(move || {
        let mut sockets = Vec::new();
        while ks.load(Ordering::Acquire) {
            if let Ok((sock, _)) = listener.accept() {
                sockets.push(sock);
            }
            thread::sleep(Duration::from_millis(20));
        }
        drop(sockets);
    });

    let mut wd_reader = GstRTSPReader::start(
        format!("rtsp://127.0.0.1:{port}/live/ch0"),
        RtspConfig {
            watchdog_timeout: Duration::from_millis(500),
            reconnect_delay: Duration::from_millis(120),
            use_h264: false,
        },
    )
    .expect("start GstRTSPReader watchdog");
    let wd_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < wd_deadline && wd_reader.telemetry().reconnect_count < 2 {
        thread::sleep(Duration::from_millis(50));
    }
    let wd_tel = wd_reader.telemetry();
    println!(
        "RTSP watchdog stress: reconnects={} decode_mode={} age_ms={:.1}",
        wd_tel.reconnect_count, wd_tel.decode_mode, wd_tel.frame_age_ms
    );
    assert!(
        wd_tel.reconnect_count >= 2,
        "expected >= 2 watchdog/error reconnects on silent TCP socket, got {}",
        wd_tel.reconnect_count
    );
    let diag = get_gst_diagnostics();
    assert!(
        !diag.iter().any(|l| l.contains("hiddenpass")),
        "masked RTSP password leaked into diagnostic ring buffer!"
    );
    let t_wd_stop = Instant::now();
    wd_reader.stop();
    keep_server.store(false, Ordering::Release);
    let _ = srv.join();
    assert!(
        t_wd_stop.elapsed() < Duration::from_secs(3),
        "silent-server GstRTSPReader::stop hung: {:?}",
        t_wd_stop.elapsed()
    );
}

#[test]
fn simulation_hud_overlay_and_turbojpeg_gating() {
    let mut sim = SimulationSource::new(1280, 720, 60.0);
    let (base_frame, fid) = sim.next_frame();
    assert_eq!(fid, 1);
    let mut overlaid = base_frame.clone();

    let hud = HudRenderer::new();
    assert!(
        hud.has_fonts(),
        "expected DejaVu fonts present on Ubuntu host"
    );

    let crates = vec![
        CrateOverlayItem {
            bbox: [320, 180, 720, 560],
            is_active: true,
            is_passed_locked: false,
            track_id: Some(7),
            dominant_name: "Aavin Gold 500ml".to_string(),
            verified_packets: 24,
            verdict: "PASSED (12.0L / 24 Pkts)".to_string(),
            gate_status: "ACTIVE".to_string(),
            color_bgr: [16, 180, 20],
            packets: vec![PacketOverlayItem {
                bbox: [350.0, 210.0, 420.0, 280.0],
                score: 0.94,
                class_id: 6,
            }],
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
            color_bgr: [16, 180, 20],
            packets: vec![PacketOverlayItem {
                bbox: [850.0, 230.0, 910.0, 290.0],
                score: 0.88,
                class_id: 2,
            }],
        },
    ];

    hud.draw(
        &mut overlaid,
        &HudOverlayInput {
            axis: "horizontal",
            gate_x: 640.0,
            gate_y: 360.0,
            hud_height: DEFAULT_HUD_HEIGHT,
            crates: &crates,
            verdict: "PASSED (12.0L / 24 Pkts)",
            verified_packets: 24,
            verified_liters: 12.0,
            verified_value: 672.0,
            latency_ms: 10.6,
            banner_color_bgr: [16, 180, 20],
            conveyor_state: "MOVING",
            is_stalled: true,
        },
    );

    let changed_px = base_frame
        .data
        .iter()
        .zip(overlaid.data.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        changed_px > 100_000,
        "expected substantial HUD + crate + stalled banner draw diff, got {changed_px} bytes"
    );

    // One-shot JPEG check
    let one_shot = encode_bgr_jpeg(&overlaid, DEFAULT_JPEG_QUALITY).expect("encode_bgr_jpeg");
    assert!(one_shot.len() > 5_000);
    assert_eq!(&one_shot[..2], &[0xFF, 0xD8]);
    assert_eq!(&one_shot[one_shot.len() - 2..], &[0xFF, 0xD9]);

    // Subscriber-gated MjpegEncoder check
    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).expect("start MjpegEncoder");
    let hub = enc.hub();
    assert_eq!(hub.subscriber_count(), 0);
    assert!(!enc.submit_if_needed(&overlaid, Instant::now(), false));
    assert!(hub.latest().is_none());

    // Forced snapshot works with 0 subscribers
    assert!(enc.submit_if_needed(&overlaid, Instant::now(), true));
    let f1 = hub
        .wait_next(0, Duration::from_secs(2))
        .expect("forced snapshot jpeg");
    assert_eq!(f1.seq, 1);
    assert_eq!(f1.width, 1280);
    assert_eq!(f1.height, 720);
    assert_eq!(&f1.bytes[..2], &[0xFF, 0xD8]);
    assert_eq!(&f1.bytes[f1.bytes.len() - 2..], &[0xFF, 0xD9]);

    // RAII subscriber guard enables & disables encoding cleanly
    {
        let _sub = hub.subscribe();
        assert_eq!(hub.subscriber_count(), 1);
        assert!(enc.submit_if_needed(&overlaid, Instant::now(), false));
        let f2 = hub
            .wait_next(f1.seq, Duration::from_secs(2))
            .expect("subscribed jpeg");
        assert!(f2.seq > f1.seq);
    }
    assert_eq!(hub.subscriber_count(), 0);
    assert!(!enc.submit_if_needed(&overlaid, Instant::now(), false));

    let t_stop = Instant::now();
    enc.stop();
    assert!(t_stop.elapsed() < Duration::from_secs(2));
}

fn assert_nvdec_multi_loop_decode(
    mkv_path: PathBuf,
    label: &str,
    expected_w: u32,
    expected_h: u32,
    min_frames_per_loop: usize,
) {
    let max_loops = 3u64;
    let mut reader = VideoFileReader::start(
        mkv_path,
        VideoFileConfig {
            paced: false,
            max_loops: Some(max_loops),
            prefer_nvdec: true,
        },
    )
    .expect("start VideoFileReader");

    let mut frames_per_loop = vec![0usize; max_loops as usize];
    let mut rss_per_loop = vec![0u64; max_loops as usize];
    let mut total_cuda_frames = 0usize;
    let mut seen_epochs = Vec::new();
    let color = Nv12ColorSpec::default();
    let t_start = Instant::now();

    loop {
        let Some(frame) = reader.next_frame(Duration::from_secs(5)) else {
            if reader.loop_epoch() >= max_loops {
                break;
            }
            if t_start.elapsed() > Duration::from_secs(60) {
                panic!(
                    "{label} NVDEC soak timed out at epoch={} total={}",
                    reader.loop_epoch(),
                    total_cuda_frames
                );
            }
            continue;
        };

        let ep = frame.loop_epoch as usize;
        if seen_epochs.last().copied() != Some(frame.loop_epoch) {
            seen_epochs.push(frame.loop_epoch);
        }
        match frame.payload {
            FramePayload::CudaNv12 { sample, info } => {
                let mapped =
                    MappedCudaNv12::map(&sample, &info, color).expect("MappedCudaNv12::map failed");
                assert_eq!(mapped.width, expected_w as i32);
                assert_eq!(mapped.height, expected_h as i32);
                assert_ne!(mapped.y_ptr, 0);
                assert_ne!(mapped.uv_ptr, 0);
                assert!(mapped.y_stride >= expected_w as i32);
                total_cuda_frames += 1;
            }
            FramePayload::HostBgr { .. } => {
                panic!(
                    "expected zero-copy CudaNv12 from NVDEC on {label}, got HostBgr (mode={})",
                    reader.decode_mode()
                );
            }
        }
        if ep < frames_per_loop.len() {
            frames_per_loop[ep] += 1;
            rss_per_loop[ep] = read_vm_rss_kb();
        }
    }

    let mode = reader.decode_mode();
    let final_epoch = reader.loop_epoch();
    reader.stop();

    println!(
        "{label} NVDEC soak: mode={mode} epochs={seen_epochs:?} final_epoch={final_epoch} total_cuda={total_cuda_frames} frames_per_loop={frames_per_loop:?} rss_kb_per_loop={rss_per_loop:?} elapsed={:.2}s",
        t_start.elapsed().as_secs_f64()
    );

    assert_eq!(mode, "NVDEC");
    assert_eq!(final_epoch, max_loops);
    assert_eq!(seen_epochs, vec![0, 1, 2]);
    assert!(
        frames_per_loop.iter().all(|&n| n >= min_frames_per_loop),
        "expected >= {min_frames_per_loop} frames per loop, got {frames_per_loop:?}"
    );
    assert_eq!(
        frames_per_loop[0], frames_per_loop[1],
        "loop 0 and 1 frame counts differed"
    );
    assert_eq!(
        frames_per_loop[1], frames_per_loop[2],
        "loop 1 and 2 frame counts differed"
    );

    let rss_loop1 = rss_per_loop[0] as f64;
    let rss_loop3 = rss_per_loop[(max_loops - 1) as usize] as f64;
    assert!(rss_loop1 > 0.0 && rss_loop3 > 0.0);
    let drift_pct = ((rss_loop3 - rss_loop1) / rss_loop1) * 100.0;
    println!("{label} NVDEC soak RSS drift (loop 1 -> loop 3): {drift_pct:+.2}%");
    assert!(
        drift_pct < 5.0,
        "RSS drift {drift_pct:+.2}% exceeded 5% budget (loop1={rss_loop1} KB, loop3={rss_loop3} KB)"
    );
}

#[test]
fn video_file_5mp_nvdec_multi_loop_soak() {
    let mkv_path = find_5mp_mkv();
    assert_nvdec_multi_loop_decode(mkv_path, "5MP Real", 2880, 1620, 90);
}

#[test]
#[ignore = "synthetic decoder smoke test separate from real 5MP oracle/soak; requires ffmpeg and nvh265dec"]
fn synthetic_nvdec_multi_loop_decode_smoke() {
    let dir = std::env::temp_dir().join(format!(
        "aavin_synth_nvdec_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let synth_mkv = dir.join("synthetic_5mp.mkv");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=gray:size=2880x1620:rate=25",
            "-frames:v",
            "45",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
            "-x265-params",
            "pools=1:frame-threads=1:log-level=error",
            "-y",
        ])
        .arg(&synth_mkv)
        .status()
        .expect("run ffmpeg to build synthetic HEVC smoke clip");
    assert!(status.success(), "ffmpeg synthetic HEVC generation failed");
    assert_nvdec_multi_loop_decode(synth_mkv, "5MP Synthetic Smoke", 2880, 1620, 45);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn work_dimensions_preserve_small_and_scale_oversized_proportionally() {
    use aavin_video::compute_work_dimensions;

    assert_eq!(compute_work_dimensions(0, 480), None);
    assert_eq!(compute_work_dimensions(640, 1), None);
    assert_eq!(compute_work_dimensions(640, 480), Some((640, 480)));
    assert_eq!(compute_work_dimensions(1280, 720), Some((1280, 720)));
    assert_eq!(compute_work_dimensions(1920, 1080), Some((1280, 720)));
    assert_eq!(compute_work_dimensions(2592, 1944), Some((960, 720)));
    assert_eq!(compute_work_dimensions(1280, 960), Some((960, 720)));
    assert_eq!(compute_work_dimensions(720, 1280), Some((405, 720)));
}

#[test]
fn m14_rtsp_decoder_fallback_handles_all_plugin_combinations() {
    use aavin_video::select_rtsp_decoder;
    use std::collections::BTreeMap;

    let caps_both = BTreeMap::from([
        ("rtspsrc".to_string(), true),
        ("nvh265dec".to_string(), true),
        ("nvh264dec".to_string(), true),
    ]);
    let caps_h264_only = BTreeMap::from([
        ("rtspsrc".to_string(), true),
        ("nvh265dec".to_string(), false),
        ("nvh264dec".to_string(), true),
    ]);
    let caps_h265_only = BTreeMap::from([
        ("rtspsrc".to_string(), true),
        ("nvh265dec".to_string(), true),
        ("nvh264dec".to_string(), false),
    ]);
    let caps_neither = BTreeMap::from([
        ("rtspsrc".to_string(), true),
        ("nvh265dec".to_string(), false),
        ("nvh264dec".to_string(), false),
    ]);
    let caps_no_src = BTreeMap::from([
        ("rtspsrc".to_string(), false),
        ("nvh265dec".to_string(), true),
        ("nvh264dec".to_string(), true),
    ]);

    assert_eq!(select_rtsp_decoder(&caps_both, false, false), Some(false));
    assert_eq!(select_rtsp_decoder(&caps_both, true, false), Some(true));
    assert_eq!(
        select_rtsp_decoder(&caps_h264_only, false, false),
        Some(true)
    );
    assert_eq!(
        select_rtsp_decoder(&caps_h265_only, true, false),
        Some(false)
    );
    assert_eq!(select_rtsp_decoder(&caps_neither, false, false), None);
    assert_eq!(select_rtsp_decoder(&caps_neither, true, false), None);
    assert_eq!(select_rtsp_decoder(&caps_no_src, false, false), None);
}

#[test]
fn m13_webcam_watchdog_expires_on_endless_truncated_buffers() {
    use aavin_video::webcam::WebcamWatchdog;

    let t0 = Instant::now();
    let mut wd = WebcamWatchdog::new(Duration::from_millis(250), t0);
    // Repeated truncated/invalid buffers within 100ms do not trip yet
    assert!(!wd.on_invalid_or_empty(t0 + Duration::from_millis(100)));
    // Valid frame refreshes deadline
    wd.on_valid_frame(t0 + Duration::from_millis(120));
    assert!(!wd.on_invalid_or_empty(t0 + Duration::from_millis(300)));
    // Endless truncated buffers without any valid frame past 250ms MUST trip recovery!
    assert!(wd.on_invalid_or_empty(t0 + Duration::from_millis(400)));
}

#[test]
fn jpeg_stream_hub_preframed_bytes_zero_copy_slice() {
    use aavin_video::JpegStreamHub;
    use bytes::Bytes;
    use std::sync::Arc;

    let hub = Arc::new(JpegStreamHub::new());
    let mut raw = vec![0xFF, 0xD8, 0xFF, 0xE0];
    raw.extend_from_slice(&[0x42; 1024]);
    raw.extend_from_slice(&[0xFF, 0xD9]);
    let expected_len = raw.len();

    hub.publish(Bytes::from(raw.clone()), 640, 360, Instant::now());
    let frame = hub.latest().expect("published frame");
    assert_eq!(frame.seq, 1);
    assert_eq!(frame.bytes.as_ref(), raw.as_slice());

    let expected_header =
        format!("--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {expected_len}\r\n\r\n");
    assert!(
        frame
            .multipart_chunk
            .starts_with(expected_header.as_bytes())
    );
    assert!(frame.multipart_chunk.ends_with(b"\r\n"));
    assert_eq!(
        frame.multipart_chunk.len(),
        expected_header.len() + expected_len + 2
    );

    // Verify `frame.bytes` is a zero-copy sub-slice inside `frame.multipart_chunk`.
    let chunk_start = frame.multipart_chunk.as_ptr() as usize;
    let chunk_end = chunk_start + frame.multipart_chunk.len();
    let jpeg_start = frame.bytes.as_ptr() as usize;
    let jpeg_end = jpeg_start + frame.bytes.len();
    assert!(
        jpeg_start >= chunk_start && jpeg_end <= chunk_end,
        "expected frame.bytes to be a zero-copy slice of frame.multipart_chunk"
    );
}

#[tokio::test]
async fn jpeg_stream_hub_watch_slow_subscriber_skips_superseded_and_wakes_on_close() {
    use aavin_video::JpegStreamHub;
    use bytes::Bytes;
    use std::sync::Arc;

    let hub = Arc::new(JpegStreamHub::new());
    assert_eq!(hub.subscriber_count(), 0);
    assert!(!hub.should_encode(false));

    let mut sub_fast = hub.subscribe();
    let mut sub_slow = hub.subscribe();
    assert_eq!(hub.subscriber_count(), 2);
    assert!(hub.should_encode(false));

    // Publish 4 frames before slow subscriber reads: slow must skip 1..=3 and get seq=4.
    for i in 1u8..=4u8 {
        hub.publish(
            Bytes::from(vec![0xFF, 0xD8, i, 0xFF, 0xD9]),
            320,
            180,
            Instant::now(),
        );
    }
    let slow_frame = tokio::time::timeout(Duration::from_millis(500), sub_slow.recv())
        .await
        .expect("slow recv timed out")
        .expect("slow frame");
    assert_eq!(slow_frame.seq, 4);
    assert_eq!(slow_frame.bytes.as_ref(), &[0xFF, 0xD8, 4, 0xFF, 0xD9]);

    let fast_frame = tokio::time::timeout(Duration::from_millis(500), sub_fast.recv())
        .await
        .expect("fast recv timed out")
        .expect("fast frame");
    assert_eq!(fast_frame.seq, 4);
    // Both subscribers share the exact same underlying multipart allocation.
    assert_eq!(
        slow_frame.multipart_chunk.as_ptr(),
        fast_frame.multipart_chunk.as_ptr()
    );

    // Waiting subscriber wakes immediately on hub.close() without polling.
    let waiter = tokio::spawn(async move {
        let res = sub_fast.recv().await;
        (res, sub_fast)
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let t_close = Instant::now();
    hub.close();
    assert!(hub.is_closed());

    let (closed_res, sub_fast) = tokio::time::timeout(Duration::from_millis(500), waiter)
        .await
        .expect("close wake timed out")
        .expect("waiter join");
    assert!(closed_res.is_none(), "expected None after hub.close()");
    assert!(
        t_close.elapsed() < Duration::from_millis(200),
        "close wake took too long: {:?}",
        t_close.elapsed()
    );
    assert!(sub_slow.recv().await.is_none());

    drop(sub_fast);
    assert_eq!(hub.subscriber_count(), 1);
    drop(sub_slow);
    assert_eq!(hub.subscriber_count(), 0);
    assert!(!hub.should_encode(false));
}

#[test]
fn bug10_zero_frame_corrupt_file_bounds_empty_passes_without_infinite_spin() {
    let dir = std::env::temp_dir().join(format!(
        "aavin_bug10_empty_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let corrupt_mkv = dir.join("empty_corrupt.mkv");
    std::fs::write(&corrupt_mkv, b"").unwrap();

    let mut reader = VideoFileReader::start(
        corrupt_mkv.clone(),
        VideoFileConfig {
            paced: false,
            max_loops: Some(1),
            prefer_nvdec: false,
        },
    )
    .expect("start VideoFileReader");

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && reader.loop_epoch() < 1 {
        let _ = reader.next_frame(Duration::from_millis(50));
    }
    let epoch = reader.loop_epoch();
    let t_stop = Instant::now();
    reader.stop();
    let _ = std::fs::remove_dir_all(&dir);

    assert!(
        epoch >= 1,
        "zero-frame corrupt video with max_loops=Some(1) spun indefinitely without advancing loop_epoch (epoch={epoch})"
    );
    assert!(
        t_stop.elapsed() < Duration::from_secs(1),
        "VideoFileReader::stop took too long: {:?}",
        t_stop.elapsed()
    );
}

#[test]
fn bug08_video_workers_and_encoder_propagate_spawn_failures() {
    use aavin_video::WebcamReader;

    assert!(MjpegEncoder::start_with_spawn_failure_for_test(DEFAULT_JPEG_QUALITY).is_err());
    assert!(
        VideoFileReader::start_with_spawn_failure_for_test(
            PathBuf::from("/nonexistent/video.mkv"),
            VideoFileConfig::default(),
        )
        .is_err()
    );
    assert!(
        GstRTSPReader::start_with_spawn_failure_for_test(
            "rtsp://127.0.0.1:554/live/ch0".to_string(),
            RtspConfig::default(),
        )
        .is_err()
    );
    assert!(WebcamReader::start_with_spawn_failure_for_test(0, 640, 480).is_err());
}

#[test]
fn bug10_ffprobe_timeout_kills_and_reaps_hung_child() {
    use aavin_video::file::probe_codec_and_fps_with_bin_timeout;
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!(
        "aavin_bug10_ffprobe_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("child.pid");
    let script = dir.join("hung_ffprobe.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho $$ > \"{}\"\nexec sleep 30\n",
            pid_file.display()
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();

    let dummy_vid = dir.join("clip.mkv");
    std::fs::write(&dummy_vid, b"dummy").unwrap();

    let t0 = Instant::now();
    let (codec, fps) = probe_codec_and_fps_with_bin_timeout(
        &dummy_vid,
        script.as_os_str(),
        Duration::from_millis(120),
    );
    let elapsed = t0.elapsed();
    assert_eq!(codec, "");
    assert_eq!(fps, 25.0);
    assert!(
        elapsed < Duration::from_secs(1),
        "hung ffprobe exceeded timeout significantly: {elapsed:?}"
    );

    if let Ok(pid_str) = std::fs::read_to_string(&pid_file) {
        let pid = pid_str.trim();
        let proc_dir = PathBuf::from(format!("/proc/{pid}"));
        let gone = !proc_dir.exists()
            || std::fs::read_to_string(proc_dir.join("stat"))
                .map(|s| !s.contains(" R ") && !s.contains(" S ") && !s.contains(" Z "))
                .unwrap_or(true);
        assert!(
            gone,
            "hung ffprobe child pid {pid} was not killed and reaped cleanly"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bug10_hundred_start_stop_cycles_do_not_hang_or_leak_fds() {
    let dir = std::env::temp_dir().join(format!(
        "aavin_bug10_cycles_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let dummy = dir.join("nonexistent_clip.mkv");

    let count_open_fds = || -> usize {
        std::fs::read_dir("/proc/self/fd")
            .map(|rd| rd.count())
            .unwrap_or(0)
    };
    // Warm up GStreamer once before measuring baseline FDs
    {
        let mut warm = VideoFileReader::start(
            dummy.clone(),
            VideoFileConfig {
                paced: false,
                max_loops: Some(1),
                prefer_nvdec: false,
            },
        )
        .unwrap();
        warm.stop();
    }
    let fd_before = count_open_fds();
    let t0 = Instant::now();
    for _ in 0..100 {
        let mut r = VideoFileReader::start(
            dummy.clone(),
            VideoFileConfig {
                paced: false,
                max_loops: Some(1),
                prefer_nvdec: false,
            },
        )
        .expect("start cycle");
        r.stop();
    }
    let elapsed = t0.elapsed();
    let fd_after = count_open_fds();
    let _ = std::fs::remove_dir_all(&dir);

    assert!(
        elapsed < Duration::from_secs(10),
        "100 VideoFileReader start/stop cycles took too long: {elapsed:?}"
    );
    assert!(
        fd_after <= fd_before + 16,
        "FD leak across 100 VideoFileReader start/stop cycles: before={fd_before}, after={fd_after}"
    );
}

#[tokio::test]
async fn bug11_session_fence_blocks_stale_frames_and_gates_zero_subscribers() {
    use aavin_core::BgrImage;
    use bytes::Bytes;

    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).expect("start MjpegEncoder");
    let hub = enc.hub();
    let img_s1 = Arc::new(BgrImage::new(160, 120, 10));
    let img_s2 = Arc::new(BgrImage::new(160, 120, 200));

    // Zero subscribers -> encoding suppressed
    assert!(!enc.submit_if_needed_for_session(&img_s1, Instant::now(), false, 1));
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(
        hub.latest().is_none(),
        "zero subscribers must suppress encoding"
    );

    // Subscribe in session 1 and receive frame 1
    let mut sub_active = hub.subscribe();
    let mut sub_slow = hub.subscribe();
    enc.submit_for_session(Arc::clone(&img_s1), Instant::now(), 1);
    let f1 = tokio::time::timeout(Duration::from_secs(2), sub_active.recv())
        .await
        .expect("s1 frame timeout")
        .expect("s1 frame");
    assert_eq!(f1.session_id, 1);

    // Switch session 1 -> 2 BEFORE sub_slow reads session 1's frame
    hub.set_active_session(2);
    // Attempt late/stale session 1 publish directly and via encoder
    assert!(
        !hub.publish_for_session(
            1,
            Bytes::from_static(b"\xff\xd8\xff\xd9"),
            160,
            120,
            Instant::now()
        ),
        "hub must reject direct publication for superseded session 1"
    );
    enc.submit_for_session(Arc::clone(&img_s1), Instant::now(), 1);

    // New viewer attaching right after session switch must NOT see session 1
    let mut sub_new = hub.subscribe();
    assert!(
        tokio::time::timeout(Duration::from_millis(80), sub_new.recv())
            .await
            .is_err(),
        "newly attached viewer must not receive cached session 1 frame"
    );

    // Now publish valid session 2 frame
    enc.submit_for_session(Arc::clone(&img_s2), Instant::now(), 2);
    let f_slow = tokio::time::timeout(Duration::from_secs(2), sub_slow.recv())
        .await
        .expect("slow sub s2 timeout")
        .expect("slow sub s2 frame");
    let f_new = tokio::time::timeout(Duration::from_secs(2), sub_new.recv())
        .await
        .expect("new sub s2 timeout")
        .expect("new sub s2 frame");
    assert_eq!(
        f_slow.session_id, 2,
        "slow viewer must skip stale session 1 frame"
    );
    assert_eq!(
        f_new.session_id, 2,
        "new viewer must receive session 2 frame"
    );

    drop(sub_active);
    drop(sub_slow);
    drop(sub_new);
    enc.stop();
}

#[tokio::test]
async fn perf10_mjpeg_encoder_tracks_metrics_and_reuses_worker_buffer() {
    use aavin_core::BgrImage;

    let mut enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).expect("start MjpegEncoder");
    let hub = enc.hub();
    let mut sub = hub.subscribe();
    let img = Arc::new(BgrImage::new(640, 480, 96));

    // Rapidly submit several frames for session 1 so drop-oldest mailbox backpressure triggers
    // and ensure a stale session 0 submission increments superseded_drops.
    enc.submit_for_session(Arc::clone(&img), Instant::now(), 0);
    for _ in 0..8 {
        enc.submit_for_session(Arc::clone(&img), Instant::now(), 1);
    }

    let frame = tokio::time::timeout(Duration::from_secs(2), sub.recv())
        .await
        .expect("encoded frame timeout")
        .expect("encoded frame");
    assert_eq!(frame.session_id, 1);
    assert!(frame.bytes.starts_with(&[0xff, 0xd8]));
    assert!(frame.bytes.ends_with(&[0xff, 0xd9]));

    // Verify zero-copy subslice relationship: `bytes` resides directly inside `multipart_chunk`
    // immediately before the trailing `\r\n`.
    let chunk_start = frame.multipart_chunk.as_ptr() as usize;
    let chunk_end = chunk_start + frame.multipart_chunk.len();
    let bytes_start = frame.bytes.as_ptr() as usize;
    let bytes_end = bytes_start + frame.bytes.len();
    assert!(
        bytes_start > chunk_start && bytes_end + 2 == chunk_end,
        "frame.bytes must be an interior zero-copy subslice of frame.multipart_chunk"
    );

    let metrics = enc.metrics();
    assert!(metrics.encoded_frames >= 1);
    assert_eq!(metrics.encode_errors, 0);
    assert!(metrics.superseded_drops >= 1);
    assert_eq!(metrics.last_jpeg_bytes, frame.bytes.len());
    assert!(metrics.total_jpeg_bytes >= frame.bytes.len() as u64);
    assert!(hub.metrics().published_frames >= 1);

    drop(sub);
    enc.stop();
}
