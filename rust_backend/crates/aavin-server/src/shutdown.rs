use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::Router;
use tokio::sync::watch;

use crate::config::ServerConfig;
use crate::pipeline::VisionPipeline;
use crate::routes::LoginPeer;
use crate::state::AppState;

/// Default total stop budget leaving >= 2s headroom before systemd's 10s SIGKILL.
pub const DEFAULT_STOP_BUDGET: Duration = Duration::from_secs(8);

/// Maximum slice of the stop budget spent waiting on HTTP/keepalive drain so persistence
/// and pipeline flush always retain sufficient time within the single monotonic budget.
pub const MAX_HTTP_DRAIN_BUDGET: Duration = Duration::from_secs(2);

pub async fn wait_for_app_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    while !*shutdown_rx.borrow() {
        if shutdown_rx.changed().await.is_err() {
            break;
        }
    }
}

/// Serve `app` on `listener` until either `ext_shutdown` fires, `state.shutdown_tx`
/// transitions (e.g., fatal inference initialization/recovery exhaustion), or the listener stops.
/// Returns `(serve_result, stop_deadline)` anchored once shutdown begins so all remaining cleanup
/// shares one monotonic budget.
pub async fn serve_with_shutdown<L, Fut>(
    listener: L,
    app: Router,
    state: &Arc<AppState>,
    ext_shutdown: Fut,
    stop_budget: Duration,
) -> (std::io::Result<()>, Instant)
where
    L: axum::serve::Listener + Send,
    L::Addr: std::fmt::Debug + Send,
    for<'a> LoginPeer: axum::extract::connect_info::Connected<axum::serve::IncomingStream<'a, L>>,
    Fut: Future<Output = ()> + Send,
{
    use std::future::IntoFuture;
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<LoginPeer>(),
    )
    .with_graceful_shutdown(async {
        let _ = rx.await;
    })
    .into_future();
    tokio::pin!(server);
    let mut app_shutdown = state.shutdown_tx.subscribe();
    let stop_deadline;
    tokio::select! {
        result = &mut server => {
            return (result, Instant::now() + stop_budget);
        }
        _ = ext_shutdown => {
            stop_deadline = Instant::now() + stop_budget;
            state.set_shutdown_deadline(stop_deadline);
            state.request_shutdown();
        }
        _ = wait_for_app_shutdown(&mut app_shutdown) => {
            stop_deadline = Instant::now() + stop_budget;
            state.set_shutdown_deadline(stop_deadline);
        }
    }
    let _ = tx.send(());
    let http_drain_budget = stop_deadline
        .saturating_duration_since(Instant::now())
        .min(MAX_HTTP_DRAIN_BUDGET);
    let serve_res = match tokio::time::timeout(http_drain_budget, server).await {
        Ok(res) => res,
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "HTTP drain timed out",
        )),
    };
    (serve_res, stop_deadline)
}

/// Complete coordinated shutdown under a single monotonic `stop_deadline`:
/// wakes background workers, stops GPU polling, joins `VisionPipeline`, flushes persistence,
/// stops & joins `AsyncSnapshotWriter`, unlinks Unix sockets, and propagates fatal exits.
#[allow(clippy::too_many_arguments)]
pub async fn coordinate_shutdown(
    state: Arc<AppState>,
    cfg: &ServerConfig,
    tick_task: tokio::task::JoinHandle<()>,
    gpu_poller_task: tokio::task::JoinHandle<()>,
    mut pipeline: VisionPipeline,
    persistence: JoinHandle<()>,
    stop_deadline: Instant,
    serve_res: std::io::Result<()>,
) -> Result<()> {
    tick_task.abort();
    state.set_shutdown_deadline(stop_deadline);
    state.request_shutdown();

    let gpu_wait = stop_deadline
        .saturating_duration_since(Instant::now())
        .min(Duration::from_millis(500));
    if !gpu_wait.is_zero() {
        let _ = tokio::time::timeout(gpu_wait, gpu_poller_task).await;
    } else {
        gpu_poller_task.abort();
    }

    let join_budget = stop_deadline.saturating_duration_since(Instant::now());
    let shutdown_state = Arc::clone(&state);
    // A timed-out Tokio blocking task would still hold runtime teardown open.
    let (done, join_fut) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("ShutdownJoin".into())
        .spawn(move || {
            let result = (|| -> Result<()> {
                let pipe_res = pipeline.join();
                shutdown_state.wake_persistence_worker();
                persistence
                    .join()
                    .map_err(|_| anyhow::anyhow!("inspection writer panicked"))?;
                let snap_rem = stop_deadline
                    .saturating_duration_since(Instant::now())
                    .saturating_sub(Duration::from_millis(300));
                shutdown_state.snapshot_writer.shutdown_and_join(snap_rem)?;
                let flush_res = shutdown_state.final_shutdown_flush();
                let alert_wait = stop_deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(500));
                shutdown_state.shutdown_alert_writer(alert_wait);
                flush_res?;
                pipe_res
            })();
            let _ = done.send(result);
        })?;

    let join_res = if join_budget.is_zero() {
        Err(())
    } else {
        tokio::time::timeout(join_budget, join_fut)
            .await
            .map_err(|_| ())
    };

    if cfg.use_socket {
        let _ = std::fs::remove_file(&cfg.socket_path);
    }

    serve_res.context("axum::serve error")?;
    match join_res {
        Ok(Ok(inner)) => inner?,
        Ok(Err(join_err)) => return Err(join_err).context("pipeline shutdown task failed"),
        Err(()) => anyhow::bail!("server stop deadline exceeded"),
    }

    if state.shutdown_admission_failed.load(Ordering::Acquire) {
        anyhow::bail!(
            "Server exiting with unresolved inspections. Check emergency storage and reconcile before restarting"
        );
    }
    if state.fatal_inference_exit.load(Ordering::Acquire) {
        anyhow::bail!("Server exiting after exhausting inference recovery attempts");
    }

    if state.pipeline_exited.load(Ordering::Acquire) {
        anyhow::bail!("Vision pipeline terminated unexpectedly");
    }
    Ok(())
}
