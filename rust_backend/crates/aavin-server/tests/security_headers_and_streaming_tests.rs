use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use aavin_server::{AppState, PipelineCmd, ServerConfig, build_router};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use crossbeam_channel::bounded;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const EXPECTED_CSP: &str = "default-src 'self'; img-src 'self' data: blob:; connect-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'self'";

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "aavin_hdr_stream_{tag}_{}_{}",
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

fn assert_security_headers(headers: &HashMap<String, String>, context: &str) {
    assert_eq!(
        headers.get("x-content-type-options").map(String::as_str),
        Some("nosniff"),
        "{context}: missing or mismatched X-Content-Type-Options: {headers:?}"
    );
    assert_eq!(
        headers.get("x-frame-options").map(String::as_str),
        Some("SAMEORIGIN"),
        "{context}: missing or mismatched X-Frame-Options: {headers:?}"
    );
    assert_eq!(
        headers.get("referrer-policy").map(String::as_str),
        Some("strict-origin-when-cross-origin"),
        "{context}: missing or mismatched Referrer-Policy: {headers:?}"
    );
    assert_eq!(
        headers.get("permissions-policy").map(String::as_str),
        Some("camera=(), microphone=(), geolocation=()"),
        "{context}: missing or mismatched Permissions-Policy: {headers:?}"
    );
    assert_eq!(
        headers.get("content-security-policy").map(String::as_str),
        Some(EXPECTED_CSP),
        "{context}: missing or mismatched Content-Security-Policy: {headers:?}"
    );
}

#[tokio::test]
async fn security_headers_present_on_html_api_static_and_error_responses() {
    let root = temp_dir("sec_headers");
    let data_dir = root.join("data");
    let dist = root.join("dist");
    fs::create_dir_all(dist.join("assets")).unwrap();
    fs::write(
        dist.join("index.html"),
        b"<!doctype html><html><body>index</body></html>",
    )
    .unwrap();
    fs::write(
        dist.join("monitor.html"),
        b"<!doctype html><html><body>monitor</body></html>",
    )
    .unwrap();
    fs::write(dist.join("assets/main.js"), b"export const ok = true;").unwrap();

    let cfg = ServerConfig::for_test(data_dir.clone(), dist);
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    fs::write(
        state.cfg.snapshot_dir.join("crate_test.jpg"),
        b"\xff\xd8\xff\xd9",
    )
    .unwrap();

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

    for (path, expected_status) in [
        ("/", "HTTP/1.1 200 OK"),
        ("/monitor", "HTTP/1.1 200 OK"),
        ("/quality", "HTTP/1.1 200 OK"),
        ("/assets/main.js", "HTTP/1.1 200 OK"),
        ("/snapshots/crate_test.jpg", "HTTP/1.1 200 OK"),
        ("/livez", "HTTP/1.1 200 OK"),
        ("/healthz", "HTTP/1.1 200 OK"),
        ("/api/auth/status", "HTTP/1.1 200 OK"),
        ("/api/v1/diagnostics", "HTTP/1.1 401"),
        ("/api/does-not-exist", "HTTP/1.1 404"),
    ] {
        let (status, headers, _) = http_raw(
            port,
            &format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert!(
            status.starts_with(expected_status),
            "{path}: expected {expected_status}, got {status}"
        );
        assert_security_headers(&headers, path);
    }

    // Also verify built frontend HTML entrypoints (if present) contain no inline scripts or external origins
    // that would violate the strict Content-Security-Policy.
    let built_dist = real_frontend_dist();
    for entry in ["index.html", "monitor.html"] {
        let p = built_dist.join(entry);
        if p.is_file() {
            let html = fs::read_to_string(&p).unwrap();
            assert!(
                !html.contains("http://") && !html.contains("https://"),
                "{entry} must only reference same-origin assets under CSP"
            );
            for script_open in html.match_indices("<script") {
                let rest = &html[script_open.0..];
                let tag_end = rest.find('>').unwrap();
                let open_tag = &rest[..tag_end];
                assert!(
                    open_tag.contains("src=\"/assets/") || open_tag.contains("src='/assets/"),
                    "{entry} contains non-external/inline script tag incompatible with script-src 'self': {open_tag}"
                );
            }
        }
    }

    let _ = sd_tx.send(());
    let _ = srv.await;
    encoder.stop();
    drop(state);
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn static_assets_and_snapshots_stream_chunks_preserve_mime_cache_and_block_traversal() {
    let root = temp_dir("stream_static");
    let data_dir = root.join("data");
    let dist = root.join("dist");
    fs::create_dir_all(dist.join("assets")).unwrap();
    fs::create_dir_all(dist.join("assets/nested")).unwrap();

    // Multi-chunk payloads (> 64 KiB chunk size) to prove chunked streaming works end-to-end
    let large_js: Vec<u8> = (0..200_000).map(|i| b'a' + (i % 26) as u8).collect();
    let large_css: Vec<u8> = (0..150_000).map(|i| b'A' + (i % 26) as u8).collect();
    let large_snap: Vec<u8> = (0..180_000).map(|i| (i % 251) as u8).collect();
    fs::write(dist.join("index.html"), b"<html>dashboard</html>").unwrap();
    fs::write(dist.join("monitor.html"), b"<html>kiosk</html>").unwrap();
    fs::write(dist.join("assets/app-123.js"), &large_js).unwrap();
    fs::write(dist.join("assets/styles-123.css"), &large_css).unwrap();
    fs::write(dist.join("assets/empty.js"), b"").unwrap();
    fs::write(dist.join("logo.svg"), b"<svg></svg>").unwrap();

    let outside_secret = root.join("secret.txt");
    fs::write(&outside_secret, b"DO_NOT_SERVE").unwrap();
    symlink(&outside_secret, dist.join("assets/escape.js")).unwrap();

    let cfg = ServerConfig::for_test(data_dir.clone(), dist);
    let mut encoder = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
    let (cmd_tx, _cmd_rx) = bounded::<PipelineCmd>(8);
    let state = AppState::init(cfg, encoder.hub(), cmd_tx).unwrap();
    fs::write(state.cfg.snapshot_dir.join("crate_big.jpg"), &large_snap).unwrap();
    symlink(&outside_secret, state.cfg.snapshot_dir.join("escape.jpg")).unwrap();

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

    // 1. HTML entrypoints
    for (path, expected_body) in [
        ("/", b"<html>dashboard</html>".as_slice()),
        ("/monitor", b"<html>kiosk</html>".as_slice()),
    ] {
        let (st, hdrs, body) = http_raw(
            port,
            &format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert!(st.starts_with("HTTP/1.1 200 OK"), "{path}: {st}");
        assert!(
            hdrs.get("content-type").unwrap().contains("text/html"),
            "{hdrs:?}"
        );
        assert_eq!(
            hdrs.get("cache-control").map(String::as_str),
            Some("no-cache, no-store, must-revalidate")
        );
        assert_eq!(
            hdrs.get("content-length").map(String::as_str),
            Some(expected_body.len().to_string().as_str())
        );
        assert_eq!(body, expected_body);
    }

    // 2. Multi-chunk JS & CSS assets + HEAD check (used by kiosk auto-reload)
    let (st, hdrs, body) = http_raw(
        port,
        "GET /assets/app-123.js HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(st.starts_with("HTTP/1.1 200 OK"), "{st}");
    assert!(
        hdrs.get("content-type").unwrap().contains("javascript"),
        "{hdrs:?}"
    );
    assert_eq!(
        hdrs.get("cache-control").map(String::as_str),
        Some("public, max-age=31536000, immutable")
    );
    assert_eq!(
        hdrs.get("content-length").map(String::as_str),
        Some("200000")
    );
    assert_eq!(body, large_js);

    let (st_head, hdrs_head, body_head) = http_raw(
        port,
        "HEAD /assets/app-123.js HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(st_head.starts_with("HTTP/1.1 200 OK"), "{st_head}");
    assert!(
        hdrs_head
            .get("content-type")
            .unwrap()
            .contains("javascript")
    );
    assert_eq!(
        hdrs_head.get("content-length").map(String::as_str),
        Some("200000")
    );
    assert!(body_head.is_empty());

    let (st_css, hdrs_css, body_css) = http_raw(
        port,
        "GET /assets/styles-123.css HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(st_css.starts_with("HTTP/1.1 200 OK"), "{st_css}");
    assert!(
        hdrs_css.get("content-type").unwrap().contains("text/css"),
        "{hdrs_css:?}"
    );
    assert_eq!(body_css, large_css);

    // 3. Empty file & SVG via SPA fallback
    let (st_empty, hdrs_empty, body_empty) = http_raw(
        port,
        "GET /assets/empty.js HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(st_empty.starts_with("HTTP/1.1 200 OK"), "{st_empty}");
    assert_eq!(
        hdrs_empty.get("content-length").map(String::as_str),
        Some("0")
    );
    assert!(body_empty.is_empty());

    let (st_svg, hdrs_svg, body_svg) = http_raw(
        port,
        "GET /logo.svg HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(st_svg.starts_with("HTTP/1.1 200 OK"), "{st_svg}");
    assert!(
        hdrs_svg
            .get("content-type")
            .unwrap()
            .contains("image/svg+xml"),
        "{hdrs_svg:?}"
    );
    assert_eq!(
        hdrs_svg.get("cache-control").map(String::as_str),
        Some("public, max-age=3600")
    );
    assert_eq!(body_svg, b"<svg></svg>");

    // 4. Multi-chunk snapshot streaming
    let (st_snap, hdrs_snap, body_snap) = http_raw(
        port,
        "GET /snapshots/crate_big.jpg HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(st_snap.starts_with("HTTP/1.1 200 OK"), "{st_snap}");
    assert_eq!(
        hdrs_snap.get("content-type").map(String::as_str),
        Some("image/jpeg")
    );
    assert_eq!(
        hdrs_snap.get("cache-control").map(String::as_str),
        Some("public, max-age=86400")
    );
    assert_eq!(
        hdrs_snap.get("content-length").map(String::as_str),
        Some("180000")
    );
    assert_eq!(body_snap, large_snap);

    // 5. Missing files, directory paths, and path-traversal / symlink escapes return 404
    for bad in [
        "/assets/missing.js",
        "/assets/nested",
        "/assets/escape.js",
        "/assets/..%2Findex.html",
        "/snapshots/missing.jpg",
        "/snapshots/escape.jpg",
        "/snapshots/..%2Foutside.txt",
        "/snapshots/sub%2Fcrate_big.jpg",
    ] {
        let (st_bad, hdrs_bad, _) = http_raw(
            port,
            &format!("GET {bad} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert!(
            st_bad.starts_with("HTTP/1.1 404"),
            "{bad}: expected 404, got {st_bad}"
        );
        assert_security_headers(&hdrs_bad, bad);
    }

    let _ = sd_tx.send(());
    let _ = srv.await;
    encoder.stop();
    drop(state);
    let _ = fs::remove_dir_all(&root);
}
