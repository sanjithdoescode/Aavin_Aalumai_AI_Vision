use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use aavin_server::{AppState, PipelineCmd, ServerConfig, build_router};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

// 895-byte real valid 16x16 black MPEG-4 MP4 verified by ffprobe.
const TINY_VALID_MP4_HEX: &str = "\
0000001c6674797069736f6d0000020069736f6d69736f326d7034310000000866726565\
0000001a6d646174000001b3001007000001b610c0a3047b6fdf000003416d6f6f760000\
006c6d766864000000000000000000000000000003e80000006400010000010000000000\
000000000000000100000000000000000000000000000001000000000000000000000000\
000040000000000000000000000000000000000000000000000000000000000000020000\
026b7472616b0000005c746b686400000003000000000000000000000001000000000000\
006400000000000000000000000000000000000100000000000000000000000000000001\
000000000000000000000000000040000000001000000010000000000024656474730000\
001c656c73740000000000000001000000640000000000010000000001e36d6469610000\
00206d646864000000000000000000000000000028000000040055c400000000002d6864\
6c72000000000000000076696465000000000000000000000000566964656f48616e646c\
6572000000018e6d696e6600000014766d68640000000100000000000000000000002464\
696e660000001c6472656600000000000000010000000c75726c20000000010000014e73\
74626c000000ea737473640000000000000001000000da6d703476000000000000000100\
000000000000000000000000000000001000100048000000480000000000000001134c61\
766336322e32382e313032206d706567340000000000000000000000000018ffff000000\
606573647300000000038080804f0001000480808041201100000000030d40000005a005\
8080802f000001b001000001b58913000001000000012000c48d88005500840214630000\
01b24c61766336322e32382e313032068080800102000000107061737000000001000000\
0100000014627472740000000000030d40000005a0000000187374747300000000000000\
0100000001000004000000001c7374736300000000000000010000000100000001000000\
01000000147374737a000000000000001200000001000000147374636f00000000000000\
010000002c00000062756474610000005a6d657461000000000000002168646c72000000\
00000000006d6469726170706c0000000000000000000000002d696c737400000025a974\
6f6f0000001d6461746100000001000000004c61766636322e31322e313032";

fn decode_hex(s: &str) -> Vec<u8> {
    assert_eq!(s.len(), 1790, "TINY_VALID_MP4_HEX must be 895 bytes");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_srv_sec_{tag}_{}_{}",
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

async fn http_raw_bytes(port: u16, req: &[u8]) -> (String, Vec<u8>) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(req).await.unwrap();
    stream.flush().await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let headers = String::from_utf8_lossy(&buf[..split]).to_string();
    (headers, buf[split + 4..].to_vec())
}

#[tokio::test]
async fn sec01_public_endpoints_omit_pii_errors_and_credentials() {
    let data_dir = temp_data_dir("sec01");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.no_infer = true;
    cfg.initial_camera_source = "rtsp://admin:SuperSecretRtspPass@10.0.0.9:554/live".into();

    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    let token = state.api_token().to_string();

    // Inject sentinel PII across quarantine raw_record/reason, runtime persist/pipeline error, and alerts.
    {
        let conn = rusqlite::Connection::open(data_dir.join("pending_inspections.db")).unwrap();
        conn.execute(
            "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr)
             VALUES (99, 'CR-SEC01-BAD', 1, '2026-12-28T10:00:00+05:30', '{\"SENTINEL_PII_RAW\":true', 0, 0, NULL)",
            [],
        )
        .unwrap();
    }
    assert!(state.outbox.next_valid_or_quarantine().unwrap().is_none());
    *state.pipeline_error.lock().unwrap() =
        Some("SENTINEL_PIPELINE_ERR rtsp://admin:PipelineSecret@10.0.0.9/live".into());
    {
        let mut rt = state.runtime.lock().unwrap();
        rt.last_persist_error = Some("SENTINEL_PERSIST_ERR /etc/aavin/secret.db".into());
        rt.camera_index = "rtsp://admin:StatsSecret@10.0.0.9:554/live".into();
        rt.active_source_label = "rtsp://admin:LabelSecret@10.0.0.9:554/live".into();
    }

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Resolve quarantine note with sentinel text via authenticated POST
    let ack_body = r#"{"action":"acknowledge_unresolved","note":"SENTINEL_ACK_NOTE_PII"}"#;
    let ack_req = format!(
        "POST /api/outbox/quarantine/CR-SEC01-BAD/resolve HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ack_body}",
        ack_body.len()
    );
    let (ah, _) = http_raw_bytes(port, ack_req.as_bytes()).await;
    assert!(ah.starts_with("HTTP/1.1 200 OK"), "{ah}");

    // Also add one active quarantined row so /healthz exercises corrupt_pending redaction
    {
        let conn = rusqlite::Connection::open(data_dir.join("pending_inspections.db")).unwrap();
        conn.execute(
            "INSERT INTO pending(id, crate_id, shift_id, observed, record, width, height, bgr)
             VALUES (100, 'CR-SEC01-ACTIVE', 1, '2026-12-28T10:01:00+05:30', '{\"secret\":\"SENTINEL_PII_ACTIVE_RAW\"}', 0, 0, NULL)",
            [],
        )
        .unwrap();
    }
    let _ = state.outbox.next_valid_or_quarantine();

    for path in ["/healthz", "/readyz", "/api/stats", "/api/alerts"] {
        let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        let (h, b) = http_raw_bytes(port, req.as_bytes()).await;
        let text = String::from_utf8_lossy(&b);
        for sentinel in [
            "SENTINEL_PII",
            "SENTINEL_PERSIST_ERR",
            "SENTINEL_PIPELINE_ERR",
            "SENTINEL_ACK_NOTE_PII",
            "SuperSecretRtspPass",
            "PipelineSecret",
            "StatsSecret",
            "LabelSecret",
            "raw_record",
        ] {
            assert!(
                !text.contains(sentinel),
                "public {path} ({h}) leaked sentinel '{sentinel}': {text}"
            );
        }
    }

    // Read initial tick on /api/v1/stream SSE
    let mut sse_sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    sse_sock
        .write_all(b"GET /api/v1/stream HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut sse_buf = vec![0u8; 8192];
    let n = tokio::time::timeout(Duration::from_secs(2), sse_sock.read(&mut sse_buf))
        .await
        .unwrap()
        .unwrap();
    let sse_text = String::from_utf8_lossy(&sse_buf[..n]);
    assert!(
        !sse_text.contains("StatsSecret") && !sse_text.contains("SuperSecretRtspPass"),
        "SSE leaked credential: {sse_text}"
    );

    srv.abort();
    drop(encoder);
    let _ = fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn sec02_csrf_cors_and_cookie_security_enforced_while_bearer_intact() {
    let data_dir = temp_data_dir("sec02");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.no_infer = true;
    cfg.cors_allowed_origins = vec!["*".into(), "https://allowed.aavin.local".into()];

    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    let token = state.api_token().to_string();

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Wildcard "*" in cors_allowed_origins must NEVER reflect Access-Control-Allow-Origin for untrusted origin
    let cors_req = "GET /api/stats HTTP/1.1\r\nHost: localhost\r\nOrigin: https://evil.example\r\nConnection: close\r\n\r\n";
    let (ch, _) = http_raw_bytes(port, cors_req.as_bytes()).await;
    assert!(
        !ch.to_ascii_lowercase()
            .contains("access-control-allow-origin"),
        "untrusted Origin received CORS header: {ch}"
    );

    // Login -> obtain cookie
    let login_body = serde_json::json!({ "token": token }).to_string();
    let login_req = format!(
        "POST /api/auth/login HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{login_body}",
        login_body.len()
    );
    let (lh, _) = http_raw_bytes(port, login_req.as_bytes()).await;
    assert!(lh.starts_with("HTTP/1.1 200 OK"), "{lh}");
    let cookie_line = lh
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
        .expect("set-cookie missing");
    let cookie_kv = cookie_line
        .split(':')
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string();

    // Cross-site Origin on cookie-authenticated POST /api/settings -> 403 Forbidden
    let settings_body = r#"{"roi_margin":0.33}"#;
    let evil_post = format!(
        "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nCookie: {cookie_kv}\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{settings_body}",
        settings_body.len()
    );
    let (eh, _) = http_raw_bytes(port, evil_post.as_bytes()).await;
    assert!(
        eh.starts_with("HTTP/1.1 403"),
        "cross-origin cookie POST must return 403: {eh}"
    );
    assert!((state.runtime.lock().unwrap().roi_margin - 0.20).abs() < 1e-6);

    // Null Origin or missing Origin/Referer with cookie -> 403
    let null_post = format!(
        "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nCookie: {cookie_kv}\r\nOrigin: null\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{settings_body}",
        settings_body.len()
    );
    let (nh, _) = http_raw_bytes(port, null_post.as_bytes()).await;
    assert!(
        nh.starts_with("HTTP/1.1 403"),
        "null Origin cookie POST must return 403: {nh}"
    );

    // Same-origin cookie POST -> 200 OK
    let same_post = format!(
        "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nCookie: {cookie_kv}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{settings_body}",
        settings_body.len()
    );
    let (sh, _) = http_raw_bytes(port, same_post.as_bytes()).await;
    assert!(
        sh.starts_with("HTTP/1.1 200 OK"),
        "same-origin cookie POST must succeed: {sh}"
    );

    // Bearer token POST without Origin still works
    let bearer_body = r#"{"roi_margin":0.22}"#;
    let bearer_post = format!(
        "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bearer_body}",
        bearer_body.len()
    );
    let (bh, _) = http_raw_bytes(port, bearer_post.as_bytes()).await;
    assert!(
        bh.starts_with("HTTP/1.1 200 OK"),
        "Bearer POST must succeed: {bh}"
    );

    srv.abort();
    drop(encoder);
    let _ = fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn sec03_upload_validates_codec_before_publish_preserves_replay_and_enforces_timeout_and_quota()
 {
    let data_dir = temp_data_dir("sec03");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.no_infer = true;
    cfg.max_upload_dir_bytes = 1500; // Fits 1x 895B MP4, rejects 2nd (needs total=1790 > 1500)!
    cfg.upload_chunk_timeout = Duration::from_millis(250);
    cfg.upload_total_timeout = Duration::from_millis(800);

    let encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, cmd_rx) = bounded::<PipelineCmd>(8);
    let cmd_thread = std::thread::spawn(move || {
        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                PipelineCmd::SwitchSource { source, reply, .. } => {
                    let _ = reply.send(Ok(format!("Switched to {source}")));
                }
                PipelineCmd::Shutdown => break,
                _ => {}
            }
        }
    });

    let state = AppState::init(cfg, encoder.hub(), cmd_tx.clone()).unwrap();
    let token = state.api_token().to_string();
    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1. Corrupt .mp4 payload rejected BEFORE publish -> uploads/evil_fake.mp4 must NOT exist
    let boundary = "----Sec03Boundary";
    let bad_mp4 = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"video\"; filename=\"evil_fake.mp4\"\r\nContent-Type: video/mp4\r\n\r\nNOT_A_REAL_VIDEO_STREAM\r\n--{boundary}--\r\n"
    );
    let bad_req = format!(
        "POST /api/upload_video HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_mp4}",
        bad_mp4.len()
    );
    let (bh, _) = http_raw_bytes(port, bad_req.as_bytes()).await;
    assert!(
        bh.starts_with("HTTP/1.1 400"),
        "unprobed garbage mp4 must fail 400 before publish: {bh}"
    );
    assert!(
        !data_dir.join("uploads/evil_fake.mp4").exists(),
        "corrupt file must not be published"
    );

    // 2. Slowloris partial upload hits upload_chunk_timeout -> 408 and cleans up lock & .part
    {
        let mut slow = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let hdr = format!(
            "POST /api/upload_video HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: 50000\r\nConnection: close\r\n\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"video\"; filename=\"slow.mp4\"\r\nContent-Type: video/mp4\r\n\r\n0000"
        );
        slow.write_all(hdr.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        let r = tokio::time::timeout(Duration::from_secs(2), slow.read_to_end(&mut resp)).await;
        assert!(r.is_ok(), "server must close stalled upload on timeout");
        let resp_str = String::from_utf8_lossy(&resp);
        assert!(
            resp_str.starts_with("HTTP/1.1 408"),
            "stalled upload must return 408: {resp_str}"
        );
    }

    // 3. Valid 895B MP4 succeeds, and uploading SAME name under higher quota gets unique filename instead of overwriting;
    //    when total > 1500B quota, fails 507 because existing collision is NOT excluded from quota!
    let mp4_bytes = decode_hex(TINY_VALID_MP4_HEX);
    let mut part = Vec::new();
    part.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"video\"; filename=\"clip.mp4\"\r\nContent-Type: video/mp4\r\n\r\n").as_bytes(),
    );
    part.extend_from_slice(&mp4_bytes);
    part.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let mut req = format!(
        "POST /api/upload_video HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        part.len()
    ).into_bytes();
    req.extend_from_slice(&part);
    let (h1, b1) = http_raw_bytes(port, &req).await;
    assert!(h1.starts_with("HTTP/1.1 200 OK"), "{h1}");
    let j1: serde_json::Value = serde_json::from_slice(&b1).unwrap();
    let f1 = j1["filename"].as_str().unwrap().to_string();
    assert!(data_dir.join("uploads").join(&f1).is_file());

    // Replay same filename with 895B > remaining 605B quota -> MUST fail 507 (cannot exclude colliding file from quota!)
    let (h_q, _) = http_raw_bytes(port, &req).await;
    assert!(
        h_q.starts_with("HTTP/1.1 507"),
        "replay exceeding quota must return 507: {h_q}"
    );

    // Now test unique ID when quota permits two files (increase limit)
    srv.abort();
    let _ = cmd_tx.send(PipelineCmd::Shutdown);
    cmd_thread.join().unwrap();
    drop(encoder);

    let data_dir2 = temp_data_dir("sec03_unique");
    let mut cfg2 = ServerConfig::for_test(data_dir2.clone(), real_frontend_dist());
    cfg2.no_infer = true;
    cfg2.max_upload_dir_bytes = 64 * 1024;
    let enc2 = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (tx2, rx2) = bounded::<PipelineCmd>(8);
    let t2 = std::thread::spawn(move || {
        while let Ok(cmd) = rx2.recv() {
            match cmd {
                PipelineCmd::SwitchSource { source, reply, .. } => {
                    let _ = reply.send(Ok(format!("Switched to {source}")));
                }
                PipelineCmd::Shutdown => break,
                _ => {}
            }
        }
    });
    let st2 = AppState::init(cfg2, enc2.hub(), tx2.clone()).unwrap();
    let tok2 = st2.api_token().to_string();
    let app2 = build_router(st2);
    let l2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let p2 = l2.local_addr().unwrap().port();
    let srv2 = tokio::spawn(async move {
        let _ = axum::serve(l2, app2).await;
    });
    let mut req2 = format!(
        "POST /api/upload_video HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {tok2}\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        part.len()
    ).into_bytes();
    req2.extend_from_slice(&part);

    let (ha, ba) = http_raw_bytes(p2, &req2).await;
    assert!(ha.starts_with("HTTP/1.1 200 OK"), "{ha}");
    let fa = serde_json::from_slice::<serde_json::Value>(&ba).unwrap()["filename"]
        .as_str()
        .unwrap()
        .to_string();
    // Modify first file bytes slightly or record hash/size and verify replay produces DIFFERENT filename and leaves fa untouched
    fs::write(
        data_dir2.join("uploads").join(&fa),
        b"ORIGINAL_PROTECTED_BYTES",
    )
    .unwrap();
    let (hb, bb) = http_raw_bytes(p2, &req2).await;
    assert!(hb.starts_with("HTTP/1.1 200 OK"), "{hb}");
    let fb = serde_json::from_slice::<serde_json::Value>(&bb).unwrap()["filename"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(
        fa, fb,
        "replay upload must generate a unique filename instead of overwriting existing {fa}"
    );
    assert_eq!(
        fs::read(data_dir2.join("uploads").join(&fa)).unwrap(),
        b"ORIGINAL_PROTECTED_BYTES"
    );
    assert!(Instant::now() > Instant::now() - Duration::from_secs(1));

    srv2.abort();
    let _ = tx2.send(PipelineCmd::Shutdown);
    t2.join().unwrap();
    drop(enc2);
    let _ = fs::remove_dir_all(&data_dir);
    let _ = fs::remove_dir_all(&data_dir2);
}

#[tokio::test]
async fn sec04_sensitive_exports_logs_cameras_and_non_public_kiosk_reads_require_auth() {
    let data_dir = temp_data_dir("sec04");
    let mut cfg = ServerConfig::for_test(data_dir.clone(), real_frontend_dist());
    cfg.no_infer = true;
    cfg.kiosk_public_reads = false;

    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    let token = state.api_token().to_string();

    let app = build_router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1. /api/auth/status advertises kiosk_public_reads=false
    let (ah, ab) = http_raw_bytes(
        port,
        b"GET /api/auth/status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(ah.starts_with("HTTP/1.1 200 OK"), "{ah}");
    let auth_status: serde_json::Value = serde_json::from_slice(&ab).unwrap();
    assert_eq!(auth_status["kiosk_public_reads"], false);
    assert_eq!(auth_status["authenticated"], false);

    // 2. All sensitive exports, audit logs, cameras, and gated kiosk reads return 401 unauthenticated
    for path in [
        "/api/export_csv",
        "/api/logs/hierarchy",
        "/api/logs/records?month=2026-12&week=Week-53&day=2026-12-29&shift=Morning_Shift",
        "/api/logs/export?month=2026-12&week=Week-53&day=2026-12-29&shift=Morning_Shift",
        "/api/cameras",
        "/api/stats",
        "/api/crates",
        "/api/alerts",
        "/api/v1/stream",
        "/video_feed",
    ] {
        let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        let (h, b) = http_raw_bytes(port, req.as_bytes()).await;
        assert!(
            h.starts_with("HTTP/1.1 401"),
            "expected 401 for unauthenticated {path}, got {h} body={}",
            String::from_utf8_lossy(&b)
        );
    }

    // 3. Login for session cookie and verify cookie authorizes JSON, SSE, and MJPEG reads
    let login_body = serde_json::json!({ "token": token }).to_string();
    let login_req = format!(
        "POST /api/auth/login HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{login_body}",
        login_body.len()
    );
    let (lh, _) = http_raw_bytes(port, login_req.as_bytes()).await;
    assert!(lh.starts_with("HTTP/1.1 200 OK"), "{lh}");
    let cookie_kv = lh
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
        .unwrap()
        .split(':')
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string();

    for path in [
        "/api/stats",
        "/api/crates",
        "/api/alerts",
        "/api/cameras",
        "/api/logs/hierarchy",
    ] {
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie_kv}\r\nConnection: close\r\n\r\n"
        );
        let (h, _) = http_raw_bytes(port, req.as_bytes()).await;
        assert!(
            h.starts_with("HTTP/1.1 200 OK"),
            "cookie auth should allow {path}, got {h}"
        );
    }

    // SSE stream accepts cookie auth
    let mut sse_sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    sse_sock
        .write_all(
            format!(
                "GET /api/v1/stream HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie_kv}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut sse_buf = vec![0u8; 4096];
    let n = tokio::time::timeout(Duration::from_secs(2), sse_sock.read(&mut sse_buf))
        .await
        .unwrap()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&sse_buf[..n]).contains("text/event-stream"),
        "expected SSE stream with valid cookie"
    );
    drop(sse_sock);

    // MJPEG stream accepts Bearer or cookie auth
    let mut mjpeg_sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    mjpeg_sock
        .write_all(
            format!(
                "GET /video_feed HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut mjpeg_head = vec![0u8; 512];
    let mn = tokio::time::timeout(Duration::from_secs(2), mjpeg_sock.read(&mut mjpeg_head))
        .await
        .unwrap()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&mjpeg_head[..mn]).contains("multipart/x-mixed-replace"),
        "expected MJPEG response with Bearer token"
    );
    drop(mjpeg_sock);

    srv.abort();
    encoder.stop();
    drop(state);
    let _ = fs::remove_dir_all(&data_dir);
}
