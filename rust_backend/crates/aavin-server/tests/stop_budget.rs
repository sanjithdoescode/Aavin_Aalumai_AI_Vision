use aavin_server::{
    AppState, PipelineCmd, ServerConfig, VisionPipeline, shutdown::coordinate_shutdown,
};
use aavin_video::{DEFAULT_JPEG_QUALITY, MjpegEncoder};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};
#[test]
fn stop_budget() {
    let dir = std::env::temp_dir().join(format!("aavin_stop_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .unwrap();
    let started = rt.block_on(async {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap()
            .to_owned();
        let mut cfg = ServerConfig::for_test(dir.clone(), root.join("web_dashboard/frontend/dist"));
        cfg.use_socket = false;
        cfg.no_infer = true;
        cfg.initial_camera_source = "sim".into();
        let enc = MjpegEncoder::start(DEFAULT_JPEG_QUALITY).unwrap();
        let (tx, rx) = crossbeam_channel::bounded::<PipelineCmd>(16);
        let s = AppState::init(cfg.clone(), enc.hub(), tx).unwrap();
        let p = VisionPipeline::start(s.clone(), rx, enc).unwrap();
        let worker = thread::spawn(|| thread::sleep(Duration::from_millis(1300)));
        let start = Instant::now();
        let res = coordinate_shutdown(
            s,
            &cfg,
            tokio::spawn(async {}),
            tokio::spawn(async {}),
            p,
            worker,
            start + Duration::from_millis(150),
            Ok(()),
        )
        .await;
        assert!(res.is_err());
        start
    });
    drop(rt);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "runtime teardown waited for stuck worker"
    );
}
