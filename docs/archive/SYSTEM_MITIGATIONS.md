# Aavin Vision AI maintenance reference

> [!NOTE]
> Historical record. For current operational instructions, use the [documentation index](../README.md).

## Rust references at the time of archival

- [Server pipeline](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/0a5dfa64a8df3b00d0e3dc322be1ecfdf4a9fea3/rust_backend/crates/aavin-server/src/pipeline.rs) and [application state](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/0a5dfa64a8df3b00d0e3dc322be1ecfdf4a9fea3/rust_backend/crates/aavin-server/src/state.rs) own capture, sessions and production admission.
- [Durable admission](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/0a5dfa64a8df3b00d0e3dc322be1ecfdf4a9fea3/rust_backend/crates/aavin-server/src/admission.rs) writes the raw exit to disk before marking the track. [Outbox recovery](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/0a5dfa64a8df3b00d0e3dc322be1ecfdf4a9fea3/rust_backend/crates/aavin-store/src/outbox.rs) handles pending records and unresolved evidence.
- [Capacity rules](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/0a5dfa64a8df3b00d0e3dc322be1ecfdf4a9fea3/rust_backend/crates/aavin-core/src/lib.rs) have an immutable oracle in [golden_capacity_resolution_240_cases](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/0a5dfa64a8df3b00d0e3dc322be1ecfdf4a9fea3/rust_backend/crates/aavin-core/tests/golden_capacity.rs).
- [Server regressions](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/0a5dfa64a8df3b00d0e3dc322be1ecfdf4a9fea3/rust_backend/crates/aavin-server/tests/audit_remediation.rs) include `c1_live_file_replay_reports_replay_status_and_blocks_writes`. [Staging tests](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/0a5dfa64a8df3b00d0e3dc322be1ecfdf4a9fea3/rust_backend/crates/aavin-server/tests/staging_and_lock_tests.rs) include `staged_before_writer`.
- [Release criteria](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision/blob/0a5dfa64a8df3b00d0e3dc322be1ecfdf4a9fea3/RELEASE.md) identify hardware tests that require separate qualification.

## Historical Python implementation

The remainder describes a retired architecture. File names, commands, test names and claims of coverage below are archival and may no longer exist. Use the [engineering guide](../ENGINEERING_MAINTAINER_GUIDE.md) for the running service.

## 1. System Overview & Relevant Files

- **Core Inference, Segmentation, Tracking & Lifecycle Engine:** `web_dashboard/app.py`
- **Standalone CLI / Edge Inspector:** `scripts/aavin_inspector.py`
- **Conveyor Motion & Gate Tracker:** `scripts/conveyor_crate_tracker.py`
- **Class Definitions (7-Class RF-DETR Model):** `AAVIN_TRAINED_MODEL_CORE/metadata/class_labels.yaml`
  - Crates: `0: Blue_Crater`, `1: Orange_Crater`
  - Packets: `2: Purple_Packet` (Blue 500ml, 24/crate), `3: Purple_Packet_200` (Blue 200ml, 60/crate), `4: Red_Packet` (Red 1000ml, 12/crate), `5: Red_Packet_500` (Red 500ml, 24/crate), `6: Yellow_Packet` (Gold 500ml, 24/crate)
- **Automated Regression Tests:** `tests/test_production_pipeline.py`

---

## 2. Issue 1: Adjacent Crates Merging & Cross-Crate Packet Counting

### Problem Observed
When crates travel closely together or touch on the conveyor belt:
1. RF-DETR occasionally outputs a single oversized outer crate bounding box spanning two adjacent crates (or misses one crate box entirely).
2. The spatial packet-clustering fallback bridges across the thin plastic divider wall between touching crates because neighboring packets across the wall can be closer than the clustering threshold.
3. Packet-to-crate assignment with an outward bounding-box margin pulls border packets from an adjacent crate, causing two crates' packets to be summed into one `OVERFILLED` event (e.g., `36/24`).

### Implemented Mitigations (`web_dashboard/app.py`)
1. **Role-Separated Post-Processing & NMS (`AIModelEngine._postprocess_detections`):**
   - Runs class-agnostic NMS separately for outer crates (`iou_thr = 0.55`) vs. inner packets (`iou_thr = 0.45`) so crate boxes never suppress packet boxes.
   - Caps packet area at `<= 0.35 * img_area` while allowing crate boxes of arbitrary span.
2. **Tightened Packet-to-Crate Assignment (`VideoCameraStream._segment_crates_and_packets`):**
   - Reduced outward crate box claim margin from `5%` to `2%` (`margin_x = cw * 0.02`, `margin_y = ch * 0.02`).
   - Each packet center `(px, py)` is assigned exclusively to the **closest** enclosing crate box (no duplicate assignment across crates).
   - Unassigned packets (`>= 3`) are clustered separately via `_cluster_packets` with linkage thresholds `max_dx = med_w * 1.65`, `max_dy = med_h * 1.65` instead of dumping all unassigned packets into one blob.
3. **Oversized / Merged Crate Splitting (`VideoCameraStream._split_oversized_crate` & `_find_split_coord`):**
   - **Reference Size Learning (`CrateAccuracyRegulator`):** Learns running median single-crate dimensions (`ref_crate_w`, `ref_crate_h` over a 30-sample window) from unclipped explicit crate detections with aspect ratio `0.50 <= bw/bh <= 1.75` and `raw_pkt_count <= 32`.
   - **Split Triggers:** A segmented crate or cluster is flagged for splitting (up to recursion depth `2`) if any of the following hold:
     - `oversized_by_ref`: `ref_span` is calibrated, `curr_span > 1.42 * ref_span`, and `n_pkts >= 8`.
     - `oversized_by_geom`: `aspect > 1.65` along the split axis and `n_pkts > max(26, int(exp_cap * 1.12))`.
     - `oversized_by_pkts`: `n_pkts > int(exp_cap * 1.32)` and `aspect > 1.20`.
   - **3-Tier Split Coordinate Selection (`_find_split_coord`):**
     1. *Kalman Track-Guided Prior:* If 2+ predicted crate centers from `CrateAccuracyRegulator.get_predicted_crate_centers()` fall inside the oversized box separated by `>= 0.52 * ref_span` (or `0.32 * span`), splits at the midpoint between the most separated adjacent pair within `[0.22, 0.78]` of the box span.
     2. *Visual Divider Valley Detection:* Computes 1D mean grayscale intensity and perpendicular gradient profiles across the crop in `[0.28, 0.72]` of the split axis, smoothed with a box kernel, and selects the strongest dark-gap + wall-edge peak (`score >= 0.75`).
     3. *Packet-Gap Fallback:* Finds the largest gap between sorted packet centers along the split axis within `[0.25, 0.75]` of the span (falling back to `0.5 * span` if needed).
   - Packets are partitioned strictly on either side of `split_coord` (requiring `>= 2` packets per side) and rebuilt into separate crate dicts via `_build_crate_dict`.

---

## 3. Issue 2: Premature Counting & False `UNDERFILLED` Events Before Full Crate Entry

### Problem Observed
Before a crate fully enters the camera frame, partial detections caused the system to immediately transition out of scanning, evaluate the partial packet count against full crate capacity, and log false `UNDERFILLED` defect events—even though the full crate counted accurately once completely inside the frame.

### Implemented Mitigations (`web_dashboard/app.py`)
1. **Strict Border Clearance & Physical Span Gate (`CrateAccuracyRegulator._is_crate_in_roi`):**
   - Increased frame-border clearance from `1.5%` to **`4.5%`** (`mx = max(24, int(img_w * 0.045))`, `my = max(20, int(img_h * 0.045))`).
   - Removed the `bw < 0.85 * img_w` clipping bypass on moving conveyors: any crate touching `mx` (horizontal) or `my` (vertical) is marked `is_edge_clipped = True` and `in_roi = False`.
   - Enforced minimum physical span when reference size is calibrated: `bw >= 0.78 * ref_crate_w` (horizontal) or `bh >= 0.78 * ref_crate_h` (vertical); otherwise packet-cluster fallbacks require `>= 0.25 * img_w` (or `img_h`).
   - Full-frame static photos are only accepted in `"auto"` axis mode when `is_explicit_box` is true and both `bw >= 0.72 * img_w` and `bh >= 0.72 * img_h`.
2. **Entry-Edge Flicker Reset & Consecutive ROI Stabilization (`CrateAccuracyRegulator.update_and_regulate`):**
   - Added `consecutive_roi_frames` and `entered_center_gate` fields to `CrateTrackRecord`.
   - If `in_roi` drops to `False` **before** `entered_center_gate` becomes `True` (entry-edge flicker), `frames_in_roi`, `roi_history`, `roi_variant_history`, and `locked_result` are cleared and the crate returns cleanly to `SCANNING`.
   - Replaced instantaneous single-frame `raw_pkt_count` with the **temporal mode** across `roi_history` (breaking ties in favor of the higher count).
   - Raised result locking threshold from `3` total ROI frames to **`consecutive_roi_frames >= 6`**.
   - Center-gate readiness (`in_center_gate`) on moving conveyors requires the crate center to be inside `[0.26, 0.68]` along the travel axis **and** `in_roi == True` **and** `consecutive_roi_frames >= 3` (or `exiting_with_lock` only if `entered_center_gate` was already reached).
3. **Increased Auto-Log Stabilization Thresholds (`VideoCameraStream._handle_crate_lifecycle`):**
   - Increased minimum ROI frames before logging from `(4 exiting / 10 moving / 3 stopped)` to **`(6 exiting / 12 moving / 6 stopped)`**, and raised required `regulation_confidence` from `0.55` to **`0.70`**.
   - Crates with `active_is_scanning == True`, `active_in_gate == False`, or `active_is_logged == True` are never logged.

---

## 4. Issue 3: 200ml Multi-Layer Packet Occlusion & Jitter Filtration

### Problem Observed
1. For `Purple_Packet_200` (`blue_200`, 200ml pouches), crates are stacked in multiple layers (60 packets total per 12L crate), so an overhead camera can only see the top layer and never optically detects all 60 packets.
2. Artificial "jitter filtration" / heuristic approximation on standard 500ml/1000ml SKUs masked real optical counts.

### Implemented Mitigations (`web_dashboard/app.py` & `scripts/aavin_inspector.py`)
- **`resolve_crate_capacity`:**
  - **200ml Auto-Resolution (`blue_200` / `Purple_Packet_200`):** Once any 200ml packet is detected (`raw_count > 0`, or prioritized in `variant_counts` when `blue_200 > 0`), the crate is automatically resolved to **`60` packets** (`expected = 60`), flagged as `is_compensated = True` (`OCCLUSION_RESOLVED`) when `raw_count != 60`, with note `"Layer Stack: <raw> visible -> 60 Packets (Full Crate)"`.
  - **Direct Optical Reporting for All Other SKUs:** Standard SKUs (`red_1000`: 12, `red_500`: 24, `gold_500`: 24, `blue_500`: 24) report exact optical detections without heuristic approximation.

---

## 5. Verification Coverage

Regression tests in `tests/test_production_pipeline.py` validate:
- `test_kalman_hungarian_tracking_no_id_swaps`: Track ID stability across multi-crate horizontal motion.
- `test_adjacent_merged_crates_separation`: Splitting a single merged `880px`-wide `Orange_Crater` detection containing 48 packets into 2 crates of 24 packets each.
- `test_partial_entry_crate_stays_scanning_no_premature_underfill`: Ensuring a partially entered, edge-clipped crate remains in `SCANNING` (`in_roi=False`, `in_center_gate=False`) until fully inside safe margins, then locks at `EXACT_OPTICAL`.
- `test_direct_optical_capacity_mode`: Direct optical capacity resolution and `blue_200` 60-packet layer-stack resolution.
- `test_conveyor_crate_tracker_anti_duplicate`: Single-count enforcement across belt stoppage/transit.
