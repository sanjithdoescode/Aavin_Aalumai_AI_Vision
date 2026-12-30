use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::time::Duration;

use aavin_server::{
    AppState, PipelineCmd, ServerConfig, SseEvent, VisionPipeline, build_router, spawn_gpu_poller,
};
use aavin_video::MjpegEncoder;
use anyhow::{Context, Result};
use crossbeam_channel::bounded;
use tokio::net::{TcpListener, UnixListener};

fn main() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let mut deadline = None;
    let result = runtime.block_on(run(&mut deadline));
    runtime.shutdown_timeout(
        deadline
            .map(|d| d.saturating_duration_since(std::time::Instant::now()))
            .unwrap_or_default(),
    );
    result
}

async fn run(deadline: &mut Option<std::time::Instant>) -> Result<()> {
    let cfg = ServerConfig::from_env_and_args();
    let encoder = MjpegEncoder::start(cfg.jpeg_quality).context("MjpegEncoder init failed")?;
    let jpeg_hub = encoder.hub();
    let (cmd_tx, cmd_rx) = bounded::<PipelineCmd>(32);

    let state = AppState::init(cfg.clone(), jpeg_hub, cmd_tx.clone())?;
    enum Endpoint {
        Unix(UnixListener),
        Tcp(TcpListener),
    }
    let endpoint = if cfg.use_socket {
        if let Some(parent) = cfg.socket_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if let Ok(meta) = cfg.socket_path.symlink_metadata() {
            anyhow::ensure!(
                meta.file_type().is_socket(),
                "refusing to unlink a non-socket"
            );
            match tokio::net::UnixStream::connect(&cfg.socket_path).await {
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(&cfg.socket_path)?;
                }
                _ => anyhow::bail!("socket already in use or inaccessible"),
            }
        }
        let listener = UnixListener::bind(&cfg.socket_path)
            .with_context(|| format!("bind Unix socket {}", cfg.socket_path.display()))?;
        std::fs::set_permissions(&cfg.socket_path, std::fs::Permissions::from_mode(0o660))?;
        Endpoint::Unix(listener)
    } else {
        let addr = format!("{}:{}", cfg.host, cfg.port);
        let listener = TcpListener::bind(&addr)
            .await
            .with_context(|| format!("bind TCP {addr}"))?;
        Endpoint::Tcp(listener)
    };

    let pipeline = VisionPipeline::start(state.clone(), cmd_rx, encoder)?;

    let worker_state = state.clone();
    let persistence = std::thread::Builder::new()
        .name("InspectionWriter".into())
        .spawn(move || worker_state.run_persistence_worker())?;

    // 5-second background NVML GPU telemetry poller (stops on shutdown_tx)
    let gpu_poller_task = spawn_gpu_poller(state.clone(), Duration::from_secs(5));

    // 4 Hz SSE telemetry tick publisher
    let tick_state = state.clone();
    let tick_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(250));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            if tick_state.sse_tx.receiver_count() == 0 {
                continue;
            }
            let payload = tick_state.build_stats_payload();
            if let Ok(json) = serde_json::to_string(&payload) {
                let _ = tick_state.sse_tx.send(SseEvent::tick(json));
            }
        }
    });

    let app = build_router(state.clone());

    println!("\n======================================================================");
    println!("   AAVIN VISION AI — RUST PRODUCTION BACKEND (SINGLE-CAMERA 5MP)");
    if cfg.use_socket {
        println!("   Unix Socket:          {}", cfg.socket_path.display());
    } else {
        println!("   Localhost Dashboard:  http://{}:{}", cfg.host, cfg.port);
        println!(
            "   Overhead Kiosk View:  http://{}:{}/monitor",
            cfg.host, cfg.port
        );
    }
    println!("   Data Directory:       {}", cfg.data_dir.display());
    println!("   Frontend Dist:        {}", cfg.frontend_dist.display());
    println!(
        "   Initial Source:       {}",
        aavin_video::mask_rtsp_url(&cfg.initial_camera_source)
    );
    println!(
        "   Operator Token File:  {}",
        cfg.data_dir.join(".aavin_api_token").display()
    );
    println!("======================================================================\n");

    let (serve_res, stop_deadline) = match endpoint {
        Endpoint::Unix(listener) => {
            aavin_server::shutdown::serve_with_shutdown(
                listener,
                app,
                &state,
                shutdown_signal(),
                aavin_server::shutdown::DEFAULT_STOP_BUDGET,
            )
            .await
        }
        Endpoint::Tcp(listener) => {
            aavin_server::shutdown::serve_with_shutdown(
                listener,
                app,
                &state,
                shutdown_signal(),
                aavin_server::shutdown::DEFAULT_STOP_BUDGET,
            )
            .await
        }
    };

    *deadline = Some(stop_deadline);
    aavin_server::shutdown::coordinate_shutdown(
        state,
        &cfg,
        tick_task,
        gpu_poller_task,
        pipeline,
        persistence,
        stop_deadline,
        serve_res,
    )
    .await?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
