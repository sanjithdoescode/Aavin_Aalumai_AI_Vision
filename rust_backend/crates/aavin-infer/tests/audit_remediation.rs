use aavin_infer::{decode_raw_slice, try_decode_raw_slice};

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
fn nv12_readbacks_use_reusable_pinned_buffers_instead_of_pageable_dma() {
    let engine_src = include_str!("../src/engine.rs");

    // Extract the body of a method from engine.rs up to the next `pub fn` or `#[cfg(test)]`.
    let extract_fn = |sig: &str| -> &str {
        let start = engine_src
            .find(sig)
            .unwrap_or_else(|| panic!("missing function signature: {sig}"));
        let rest = &engine_src[start + sig.len()..];
        let end = rest
            .find("\n    pub fn ")
            .or_else(|| rest.find("\n    #[allow(clippy::too_many_arguments)]\n    pub fn "))
            .or_else(|| rest.find("\n#[cfg(test)]"))
            .unwrap_or(rest.len());
        &rest[..end]
    };

    for sig in [
        "pub fn take_nv12_work_bgr(",
        "pub fn extract_nv12_bgr_crop(",
        "pub fn extract_nv12_motion_gray_160x120(",
    ] {
        let body = extract_fn(sig);
        assert!(
            !body.contains("vec![0u8;"),
            "{sig} must not allocate per-call zeroed pageable Vec<u8> buffers for DMA"
        );
        assert!(
            !body.contains("memcpy_dtoh_async(&mut host")
                && !body.contains("memcpy_dtoh_async(&mut gray"),
            "{sig} must not issue memcpy_dtoh_async into pageable Vec<u8>"
        );
    }

    let upload_body = extract_fn("fn upload_bgr_staged(");
    assert!(
        upload_body.contains("host_bgr_upload") && upload_body.contains("memcpy_htod_async"),
        "upload_bgr_staged must stage HostBgr uploads through reusable pinned memory"
    );
    assert!(
        !upload_body.contains("memcpy_htod(&frame.data"),
        "upload_bgr_staged must not copy directly from pageable frame.data"
    );
}
