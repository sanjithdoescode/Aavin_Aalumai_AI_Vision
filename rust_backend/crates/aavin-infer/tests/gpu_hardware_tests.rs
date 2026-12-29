use std::collections::BTreeMap;
use std::path::Path;

use aavin_core::BgrImage;
use aavin_infer::{
    CudaKernels, EngineConfig, InferenceEngine, MotionAxis, RefineOptions,
    refine_small_crates_bgr_with_upload,
};
use cudarc::driver::CudaContext;

#[test]
fn m5_invalid_cached_ptx_recovers_via_atomic_recompile_and_reuses_valid_cache() {
    let ctx = CudaContext::new(0).expect("CUDA device 0 required");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let cache_dir = std::env::temp_dir().join(format!("aavin_ptx_m5_{}_{}", std::process::id(), nanos));
    std::fs::create_dir_all(&cache_dir).unwrap();

    // Compile once to discover exact hash filename, then corrupt the cached PTX entry
    let _k1 = CudaKernels::load_or_compile(&ctx, Some(&cache_dir)).unwrap();
    let ptx_file = std::fs::read_dir(&cache_dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("ptx"))
        .expect("cached ptx written");
    std::fs::write(&ptx_file, "NOT VALID PTX SYNTAX ::: BROKEN").unwrap();

    // Must recover automatically by rebuilding valid PTX atomically
    let _k2 = CudaKernels::load_or_compile(&ctx, Some(&cache_dir))
        .expect("corrupt cached PTX must recover cleanly");
    let repaired = std::fs::read_to_string(&ptx_file).unwrap();
    assert!(!repaired.contains("NOT VALID PTX"));
    assert!(repaired.contains(".entry bgr_crop_resize_nchw_norm"));

    // Subsequent load reuses repaired valid cache without error
    let _k3 = CudaKernels::load_or_compile(&ctx, Some(&cache_dir)).unwrap();
    let _ = std::fs::remove_dir_all(&cache_dir);
}

#[test]
fn perf04_scoped_bgr_upload_reuses_pass1_transfer_and_fences_dimension_change() {
    let _ctx = CudaContext::new(0).expect("CUDA device 0 required for perf04");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("project root");
    let cfg = EngineConfig::resolve_for_root(root, Some(false));
    assert!(
        cfg.ort_lib_path.is_file(),
        "GPU prerequisite missing ORT shared library at {}",
        cfg.ort_lib_path.display()
    );
    assert!(
        cfg.onnx_path.is_file(),
        "GPU prerequisite missing ONNX model at {}",
        cfg.onnx_path.display()
    );

    let mut engine = InferenceEngine::new(&cfg).expect("init GPU engine");
    let img_720 = BgrImage::from_raw(1280, 720, vec![96u8; 1280 * 720 * 3]).unwrap();
    engine.reset_bgr_upload_stats();

    let (p1, base_handle) = engine.predict_bgr_scoped(&img_720, 0.40).unwrap();
    assert_eq!(engine.bgr_upload_stats(), (1, 1280 * 720 * 3));

    // Synthesize an in-ROI candidate crate so Pass-2 + TTA flip run against the same base frame.
    let mut synth_p1 = p1;
    synth_p1.boxes.push([380.0, 140.0, 880.0, 560.0]);
    synth_p1.scores.push(0.95);
    synth_p1.classes.push(0);
    // Add 16 in-crate packets so may_tta triggers flip pass too!
    for i in 0..16 {
        let px = 420.0 + (i % 4) as f32 * 90.0;
        let py = 180.0 + (i / 4) as f32 * 80.0;
        synth_p1.boxes.push([px, py, px + 50.0, py + 50.0]);
        synth_p1.scores.push(0.90);
        synth_p1.classes.push(2);
    }

    let _p2 = refine_small_crates_bgr_with_upload(
        &mut engine,
        &img_720,
        None,
        Some(&base_handle),
        &synth_p1,
        &[],
        &BTreeMap::new(),
        RefineOptions {
            conf_thresh: 0.40,
            max_crops: 1,
            enable_crop_enhance: false,
            enable_tta: true,
            allow_tta: true,
            disable_refine: false,
            roi_margin: 0.20,
            motion_axis: MotionAxis::Horizontal,
        },
    )
    .unwrap();

    // Still only 1 HtoD upload of 1280x720 BGR across Pass-1 + Pass-2 crop + optional TTA flip!
    assert_eq!(
        engine.bgr_upload_stats(),
        (1, 1280 * 720 * 3),
        "Pass-2 must reuse Pass-1 BGR upload without redundant full-frame HtoD transfers"
    );

    // Passing stale/mismatched-dimension handle with a differently sized frame MUST re-upload cleanly
    let img_small = BgrImage::from_raw(640, 480, vec![64u8; 640 * 480 * 3]).unwrap();
    let _p_small = engine
        .predict_bgr_crop_with_upload(&img_small, Some(&base_handle), 64, 48, 320, 240, 0.40)
        .unwrap();
    assert_eq!(
        engine.bgr_upload_stats(),
        (2, (1280 * 720 * 3 + 640 * 480 * 3) as u64),
        "mismatched frame extent must trigger a fresh upload instead of aliasing prior frame"
    );
}

#[test]
fn perf05_bgr_upload_fault_fences_stale_handle_and_recovers_cleanly() {
    let _ctx = CudaContext::new(0).expect("CUDA device 0 required for perf05");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("project root");
    let cfg = EngineConfig::resolve_for_root(root, Some(false));
    assert!(
        cfg.ort_lib_path.is_file(),
        "GPU prerequisite missing ORT shared library at {}",
        cfg.ort_lib_path.display()
    );
    assert!(
        cfg.onnx_path.is_file(),
        "GPU prerequisite missing ONNX model at {}",
        cfg.onnx_path.display()
    );

    let mut engine = InferenceEngine::new(&cfg).expect("init GPU engine");
    let img_720 = BgrImage::from_raw(1280, 720, vec![80u8; 1280 * 720 * 3]).unwrap();

    // Warm up 5 frames and verify host/device staging capacities plateau without growth over 120 frames.
    let (_p0, handle_before) = engine.predict_bgr_scoped(&img_720, 0.40).unwrap();
    let plateau_caps = engine.bgr_staging_capacities();
    assert!(plateau_caps.0 >= 1280 * 720 * 3);
    assert!(plateau_caps.1 >= 1280 * 720 * 3);

    for _ in 0..120 {
        let _ = engine.predict_bgr_scoped(&img_720, 0.40).unwrap();
        assert_eq!(
            engine.bgr_staging_capacities(),
            plateau_caps,
            "pinned host + device staging capacities must remain constant across 120 steady frames"
        );
    }

    // Trigger a kernel launch fault on an invalid crop while holding a prior scoped handle,
    // confirming active upload generation is fenced and subsequent valid inference recovers cleanly.
    let (_ok_p1, scoped_handle) = engine.predict_bgr_scoped(&img_720, 0.40).unwrap();
    let err = engine.predict_bgr_crop_with_upload(
        &img_720,
        Some(&scoped_handle),
        0,
        0,
        0,
        0,
        0.40,
    );
    assert!(err.is_err(), "zero-sized crop must return Err cleanly");

    engine.reset_bgr_upload_stats();
    let _ = engine
        .predict_bgr_crop_with_upload(&img_720, Some(&scoped_handle), 100, 100, 400, 400, 0.40)
        .unwrap();
    assert_eq!(
        engine.bgr_upload_stats(),
        (1, (1280 * 720 * 3) as u64),
        "faulted scoped upload must be invalidated so stale handle forces a fresh upload rather than aliasing"
    );
    assert_ne!(
        handle_before, scoped_handle,
        "monotonically advancing upload handles must distinguish frame generations"
    );
}
