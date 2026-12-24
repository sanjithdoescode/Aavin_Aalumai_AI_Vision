use aavin_infer::{CudaKernels, decode_raw_slice, try_decode_raw_slice};
use cudarc::driver::CudaContext;

#[test]
fn m3_decode_raw_slice_rejects_nan_infinity_and_bad_shapes() {
    // Audit M3 probe: 300x8 logits initialized to -30, first logit NaN, 300 normalized boxes centered at 0.5 with width 0.25
    let mut logits = vec![-30.0f32; 300 * 8];
    logits[0] = f32::NAN;
    let mut boxes = Vec::with_capacity(300 * 4);
    for _ in 0..300 {
        boxes.extend_from_slice(&[0.5, 0.5, 0.25, 0.25]);
    }

    // Legacy infallible wrapper must drop non-finite queries cleanly
    let safe = decode_raw_slice(&boxes, &logits, 1280.0, 720.0, 0.40);
    assert_eq!(safe.len(), 0, "NaN logit must not survive decode_raw_slice");

    // Strict checked decoder must surface non-finite / malformed dimensions as an error
    assert!(try_decode_raw_slice(&boxes, &logits, 1280.0, 720.0, 0.40).is_err());

    let mut inf_boxes = boxes.clone();
    inf_boxes[0] = f32::INFINITY;
    let clean_logits = vec![10.0f32; 8]
        .into_iter()
        .chain(vec![-30.0f32; 299 * 8])
        .collect::<Vec<_>>();
    assert!(try_decode_raw_slice(&inf_boxes, &clean_logits, 1280.0, 720.0, 0.40).is_err());
    assert!(try_decode_raw_slice(&boxes[..10], &clean_logits, 1280.0, 720.0, 0.40).is_err());

    // Valid normalized detections pass cleanly
    let ok = try_decode_raw_slice(&boxes, &clean_logits, 1280.0, 720.0, 0.40).unwrap();
    assert_eq!(ok.len(), 1);
    assert!(ok.scores[0].is_finite());
    assert!(ok.boxes[0].iter().all(|v| v.is_finite()));
}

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
