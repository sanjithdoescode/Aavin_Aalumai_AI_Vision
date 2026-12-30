# Aavin Vision AI (`Aavin-RFDETR`) — Engineering & Maintainer Handover Guide

> **Audience:** Software, ML, DevOps, and Sustaining Engineers taking over ownership of the **Aavin Aalumai AI Vision** codebase (`sanjithdoescode/Aavin_Aalumai_AI_Vision`).  
> **System Version:** `2.1.0-rs` (Rust production server + React 19 / TypeScript frontend + Python ML/Ops tooling).  
> **For Plant-Floor Operators:** See the separate [User Manual](USER_MANUAL.md).

---

## Table of Contents

1. [System Architecture & Crate Topology](#1-system-architecture--crate-topology)
2. [Repository Map & File Inventory](#2-repository-map--file-inventory)
3. [Domain Model, SKUs & Non-Negotiable Invariants](#3-domain-model-skus--non-negotiable-invariants)
4. [Vision, Inference & Tracking Pipeline Deep Dive](#4-vision-inference--tracking-pipeline-deep-dive)
5. [Storage, Durability & Crash-Recovery Architecture](#5-storage-durability--crash-recovery-architecture)
6. [HTTP API, Streaming, Security & Auth Model](#6-http-api-streaming-security--auth-model)
7. [Frontend Architecture (`web_dashboard/frontend/`)](#7-frontend-architecture-web_dashboardfrontend)
8. [Configuration Reference (Environment Variables & CLI)](#8-configuration-reference-environment-variables--cli)
9. [Build, Test, CI/CD & Release Engineering](#9-build-test-cicd--release-engineering)
10. [ML Model Training, Evaluation & ONNX Export](#10-ml-model-training-evaluation--onnx-export)
11. [Operational Runbooks & Incident Recovery](#11-operational-runbooks--incident-recovery)
12. [Known Technical Debt, Documentation Drift & Handover Notes](#12-known-technical-debt-documentation-drift--handover-notes)

---

## 1. System Architecture & Crate Topology

Aavin Vision AI is a **single-camera 5MP real-time industrial inspection system** running in production on Ubuntu Linux with an NVIDIA GPU (primary target: RTX 3050 8 GB / RTX 5060 Ti 16 GB).

Originally prototyped as a Python/Flask/Gunicorn server (`web_dashboard/app.py`), the serving stack was completely rewritten in **Rust (Edition 2024)** for deterministic low-latency zero-copy GPU decoding, lock-free tracking, and crash-safe persistence. The legacy Python web server has been retired and removed from `main` (see [REPO_HYGIENE_AND_LEGACY_RETIREMENT.md](REPO_HYGIENE_AND_LEGACY_RETIREMENT.md)).

### End-to-End Runtime Pipeline

```mermaid
flowchart LR
    subgraph Ingest["1. Video Ingest (aavin-video)"]
        RTSP["GstRTSPReader\n(rtspsrc + nvh265dec/nvh264dec)"]
        FILE["VideoFileReader\n(MP4/MKV NVDEC or SW)"]
        WEBCAM["WebcamReader\n(V4L2 /dev/video*)"]
        SIM["SimulationSource\n(Synthetic test loop)"]
    end

    subgraph Infer["2. GPU Inference (aavin-infer)"]
        KERN["CUDA NVRTC Kernels\n(NV12 -> 544x544 NCHW\n+ 160x120 Motion Gray)"]
        P1["Pass 1: RF-DETR Nano\n(TensorRT FP16 / CUDA EP)"]
        P2["Pass 2: Small-Crate Crop\nRefinement + Optional TTA"]
    end

    subgraph Track["3. Tracking & Rules (aavin-track)"]
        SEG["Segmentation & 3-Tier\nMerged-Crate Splitter"]
        KHM["Kalman + Hungarian\nMulti-Crate Tracker"]
        REG["CrateAccuracyRegulator\n(ROI 4.5% Margin, Center Gate,\nConsensus Ring, Pass Lock)"]
    end

    subgraph Persist["4. Durable Persistence (aavin-store)"]
        STAGE["Staging Channel (cap 32)\n-> InspectionWriter"]
        OUTBOX["InspectionOutbox\n(pending_inspections.db, cap 128)"]
        SNAP["AsyncSnapshotWriter\n(TurboJPEG full + thumb)"]
        PRODDB["ProductionDB (WAL SQLite)\n+ Shift CSV Audit Logs"]
    end

    subgraph Serve["5. Serving & UI (aavin-server + React)"]
        AXUM["Axum HTTP / Unix Socket\n(/run/aavin-vision/gunicorn.sock)"]
        SSE["4 Hz SSE (/api/v1/stream)"]
        MJPEG["MJPEG (/video_feed)\n+ HudRenderer"]
        UI["Operator Dashboard (/)\n& Overhead Kiosk (/monitor)"]
    end

    Ingest -->|"GstCudaMemory NV12\nor Host BGR24"| Infer
    KERN --> P1 --> P2 --> Track
    SEG --> KHM --> REG
    REG -->|"On gate exit"| STAGE --> OUTBOX --> SNAP --> PRODDB
    REG -->|"Live FrameStatus"| AXUM
    AXUM --> SSE --> UI
    AXUM --> MJPEG --> UI
```

### Rust Workspace Crates (`rust_backend/`)

| Crate | Path | Responsibility | Key Entrypoints / Modules |
| :--- | :--- | :--- | :--- |
| **`aavin-core`** | `crates/aavin-core/` | Canonical SKU/variant definitions, 12L capacity rules (`resolve_crate_capacity`), `py_round`, `BgrImage`, shared DTOs (`FrameStatus`, `ProductionStats`, `CrateRecord`, `LogsHierarchy`, `DiagnosticsData`) | [lib.rs](../rust_backend/crates/aavin-core/src/lib.rs), [dto.rs](../rust_backend/crates/aavin-core/src/dto.rs) |
| **`aavin-infer`** | `crates/aavin-infer/` | Dynamic-loaded `libonnxruntime` (`ort`), TensorRT FP16 + CUDA EP sessions, NVRTC-compiled CUDA NV12/BGR preprocessing kernels + PTX disk cache, Pass-2 dynamic crop refinement & TTA | [engine.rs](../rust_backend/crates/aavin-infer/src/engine.rs), [kernels.rs](../rust_backend/crates/aavin-infer/src/kernels.rs), [refine.rs](../rust_backend/crates/aavin-infer/src/refine.rs) |
| **`aavin-track`** | `crates/aavin-track/` | Role-separated NMS, packet clustering, 3-tier merged-crate splitting, Kalman filter (`nalgebra`), Hungarian assignment, optical flow conveyor motion detection, `CrateAccuracyRegulator` & `RoiObservationRing` | [segment.rs](../rust_backend/crates/aavin-track/src/segment.rs), [regulator.rs](../rust_backend/crates/aavin-track/src/regulator.rs), [kalman.rs](../rust_backend/crates/aavin-track/src/kalman.rs), [hungarian.rs](../rust_backend/crates/aavin-track/src/hungarian.rs), [cv.rs](../rust_backend/crates/aavin-track/src/cv.rs) |
| **`aavin-store`** | `crates/aavin-store/` | `ProductionDB` (SQLite WAL + 4-reader pool), `InspectionOutbox` (`pending_inspections.db` FIFO + quarantine + unresolved exits), `AsyncSnapshotWriter` (TurboJPEG), `shift_logs` hierarchical CSVs + summary cache, `DataDirLock` (`flock`), `ShutdownControl` | [db.rs](../rust_backend/crates/aavin-store/src/db.rs), [outbox.rs](../rust_backend/crates/aavin-store/src/outbox.rs), [shift_logs.rs](../rust_backend/crates/aavin-store/src/shift_logs.rs), [snapshots.rs](../rust_backend/crates/aavin-store/src/snapshots.rs), [data_lock.rs](../rust_backend/crates/aavin-store/src/data_lock.rs) |
| **`aavin-video`** | `crates/aavin-video/` | GStreamer RTSP (`rtspsrc` + `nvh265dec`/`nvh264dec` + 4s watchdog), video file reader, V4L2 webcam reader, simulation source, `MjpegEncoder` / `JpegStreamHub` (TurboJPEG), `HudRenderer` (cached `ab_glyph` DejaVu fonts), RTSP credential masking | [rtsp.rs](../rust_backend/crates/aavin-video/src/rtsp.rs), [file.rs](../rust_backend/crates/aavin-video/src/file.rs), [webcam.rs](../rust_backend/crates/aavin-video/src/webcam.rs), [jpeg.rs](../rust_backend/crates/aavin-video/src/jpeg.rs), [overlay.rs](../rust_backend/crates/aavin-video/src/overlay.rs), [diagnostics.rs](../rust_backend/crates/aavin-video/src/diagnostics.rs) |
| **`aavin-server`** | `crates/aavin-server/` | Main production binary (`aavin-server`), Axum router, token/cookie/CSRF auth (`OperatorAuth`), `VisionPipeline` thread, `InspectionWriter` thread, `AlertWriter`, NVML GPU telemetry poller, `HdrHistogram` stage timings & Prometheus `/metrics`, graceful shutdown coordinator | [main.rs](../rust_backend/crates/aavin-server/src/main.rs), [config.rs](../rust_backend/crates/aavin-server/src/config.rs), [routes.rs](../rust_backend/crates/aavin-server/src/routes.rs), [state.rs](../rust_backend/crates/aavin-server/src/state.rs), [pipeline.rs](../rust_backend/crates/aavin-server/src/pipeline.rs), [auth.rs](../rust_backend/crates/aavin-server/src/auth.rs), [telemetry.rs](../rust_backend/crates/aavin-server/src/telemetry.rs), [shutdown.rs](../rust_backend/crates/aavin-server/src/shutdown.rs) |
| **`aavin-bench`** | `crates/aavin-bench/` | Offline replay & hardware verification CLI (`replay`, `all --strict`) verifying Rust inference/tracking against Python golden fixtures (`rust_backend/fixtures/`) | [main.rs](../rust_backend/crates/aavin-bench/src/main.rs) |
| **`phase0-spikes`** | `crates/phase0-spikes/` | Historical Phase-0 Rust prototype / spike binary (GStreamer/ORT/CUDA bring-up) | [main.rs](../rust_backend/crates/phase0-spikes/src/main.rs) |

---

## 2. Repository Map & File Inventory

```text
Aavin-RFDETR/
├── rust_backend/                  # Production Rust backend workspace (Edition 2024)
│   ├── Cargo.toml                 # Workspace & locked dependency pins
│   ├── Cargo.lock                 # Exact dependency lockfile (CI uses --locked)
│   ├── .cargo/config.toml         # Sets target-cpu=native (build on target host!)
│   ├── fixtures/                  # Golden parity & replay oracle JSON fixtures
│   └── crates/                    # 8 workspace crates (see Section 1)
├── web_dashboard/                 # Frontend SPA + active Python DB/log modules + runtime data dir
│   ├── db.py                      # Python SQLite + outbox library (used by tools & tests)
│   ├── shift_logs.py              # Python hierarchical CSV log parser/reconciler
│   ├── frontend/                  # React 19 + TypeScript 7 + Vite 8 + Tailwind 4
│   │   ├── index.html             # Operator Dashboard entrypoint (/)
│   │   ├── monitor.html           # Overhead Kiosk entrypoint (/monitor)
│   │   ├── src/                   # Views, components, hooks, types, __tests__
│   │   └── dist/                  # Gitignored; built by launch_dashboard.sh / npm run build
│   ├── aavin_production.db        # Live SQLite production database (gitignored)
│   ├── pending_inspections.db     # Live SQLite outbox journal (gitignored)
│   ├── .aavin_api_token           # Auto-generated 64-hex operator token (0600, gitignored)
│   ├── .aavin_data_dir.lock       # Advisory flock preventing dual-owner corruption (gitignored)
│   ├── snapshots/                 # Full & thumb JPEGs (crate_<id>.jpg, thumb_<id>.jpg)
│   ├── uploads/                   # Uploaded test videos (bounded by AAVIN_MAX_UPLOAD_DIR_BYTES)
│   └── logs/                      # Hierarchical shift CSVs: YYYY-MM/Week-WW/YYYY-MM-DD/<Shift>/
├── scripts/                       # Training, export, backup/cutover, soak, verification scripts
│   ├── backup_and_cutover.sh      # Safe DB backup, frontend check, systemd cutover & /healthz verify
│   ├── db_backup_tool.py          # Crash-recoverable SQLite online backup, watermark & swap restore
│   ├── verify_release_readiness.sh# Unified CI/local gate + JSON evidence manifest generator
│   ├── shadow_run_rust.sh         # Isolated soak harness on port 5001 (refuses prod DATA_DIR)
│   ├── record_cctv.sh & recorder.py# Raw H.265 MKV CCTV recorder (uses system /usr/bin/python3 gi)
│   ├── stop_recording_at_limit.sh # Recording disk cap watcher
│   ├── aavin_inspector.py         # Standalone OpenCV/ONNX/PyTorch desktop inspector
│   ├── conveyor_crate_tracker.py  # Standalone Python tracker module
│   ├── cctv_stream.py & gst_worker.py # Standalone Python RTSP/GStreamer utilities
│   ├── train_rfdetr_nano.py / _v2.py  # RF-DETR Nano training scripts
│   ├── evaluate_rfdetr.py         # Val/Test mAP evaluation
│   ├── export_rfdetr.py           # PyTorch .pth -> ONNX (opset 17, 544x544)
│   └── deploy_aavin_inspector.py  # Standalone inspector deployment packager
├── AAVIN_TRAINED_MODEL_CORE/      # Model metadata, minimal example, HF weight target
│   ├── model/                     # Gitignored weights (.onnx, .pth) from Hugging Face
│   ├── metadata/                  # class_labels.yaml, model_metadata.json, aavin_logo.jpg
│   └── minimal_inference_example/ # run_inference_standalone.py + sample_crate.jpg
├── model/                         # Default runtime location for rfdetr-nano-544.onnx & trt_cache/
├── deploy/                        # Production TLS reverse-proxy templates (nginx, Caddyfile)
├── tests/                         # Python pytest suite (parity, security, shift logs, ops)
├── docs/                          # Engineering, audit, CCTV spec, and user manual docs
│   ├── USER_MANUAL.md             # Operator-facing manual with UI screenshots
│   ├── ENGINEERING_MAINTAINER_GUIDE.md # This document
│   ├── PRODUCTION_READINESS_AUDIT.md
│   ├── PRODUCTION_REMEDIATION_REPORT.md
│   ├── REPO_HYGIENE_AND_LEGACY_RETIREMENT.md
│   ├── DEEP_AUDIT_AND_IMPROVEMENT_HANDOFF.md
│   └── cctv_network_spec/         # HTML/PDF spec builder for dairy CCTV network
├── aavin_launch_video/            # Remotion promo/launch video project (React + MP3 generator)
├── .github/workflows/             # ci.yml, security.yml, codeql.yml, gpu-hardware-tests.yml
├── launch_dashboard.sh            # Primary Linux launcher (builds frontend dist + execs aavin-server)
├── install_dependencies.sh        # Automated Linux Python 3.11 + CUDA/CPU venv setup via uv
├── system_doctor.sh               # Interactive pre-flight diagnostics & auto-fix script
├── launch_webcam_test.{sh,bat,ps1}# Desktop OpenCV quick-test launchers
├── aavin-vision.service           # Production systemd unit (Unix socket mode)
├── .env.example                   # Template for /etc/aavin-vision/aavin-vision.env
├── CONTRIBUTING.md / SECURITY.md / RELEASE.md / SYSTEM_MITIGATIONS.md
```

---

## 3. Domain Model, SKUs & Non-Negotiable Invariants

### 7-Class Model Mapping (`aavin-core/src/lib.rs`)

| Class ID | Raw Model Label | Canonical `id` | Commercial Name | Volume (L) | Price (₹) | 12L Crate Target |
| :---: | :--- | :--- | :--- | :---: | :---: | :---: |
| `0` | `Blue_Crater` | `blue_crater` | Blue Crate (Outer) | — | — | Container (`is_crate=true`) |
| `1` | `Orange_Crater` | `orange_crater` | Orange Crate (Outer) | — | — | Container (`is_crate=true`) |
| `2` | `Purple_Packet` | `blue_500` | Aavin Delite 500ml | `0.5` | `22.0` | **24** packets |
| `3` | `Purple_Packet_200` | `blue_200` | Aavin Delite 200ml | `0.2` | `10.0` | **60** packets |
| `4` | `Red_Packet` | `red_1000` | Aavin TeaMate 1000ml | `1.0` | `68.0` | **12** packets |
| `5` | `Red_Packet_500` | `red_500` | Aavin TeaMate 500ml | `0.5` | `34.0` | **24** packets |
| `6` | `Yellow_Packet` | `gold_500` | Aavin Gold 500ml | `0.5` | `28.0` | **24** packets |

### Capacity Resolution Rules (`resolve_crate_capacity`)

Implemented identically in [aavin-core/src/lib.rs](../rust_backend/crates/aavin-core/src/lib.rs) and [scripts/aavin_inspector.py](../scripts/aavin_inspector.py), and verified by `golden_capacity` and `tests/test_c01_c02_capacity_parity.py`:

1. **200ml Layer-Stack Rule (`blue_200`):** Because 200ml pouches are packed 60 per crate in multiple vertical layers, an overhead camera cannot see the bottom layers. Whenever `raw_count > 0`, `resolve_crate_capacity` resolves `verified = 60` (`is_compensated = (raw_count != 60)`). If `raw_count == 0`, it returns `0` (empty crate).
2. **Exact Optical Match:** When `raw_count == expected` (12 for 1L, 24 for 500ml), verdict is `PASSED`, `is_compensated = false`.
3. **`±1` Precision Mode (`error_correction && !strict_mode`):** When `raw_count > 0` and `|raw_count - expected| == 1`, the crate resolves to `verified = expected`, `is_compensated = true` (`±1 Precision Pass`).
   - **Strict Counting Override:** If `AAVIN_STRICT_COUNTING=1` (persisted in `app_settings` and enforced on startup), `effective_error_correction` is forced `false` and the UI locks the `±1 Precision` button off.
4. **Overfill / Underfill / Mixed:** Counts outside tolerance become `OVERFILLED` (warning/defect) or `UNDERFILLED` (defect). Mixed SKU contamination within a single crate is flagged as `MIXED` / `MISMATCH`.

### Four Non-Negotiable Operational Invariants

1. **Deterministic Crate Capacities:** Never alter `200ml -> 60`, `500ml -> 24`, `1000ml -> 12` without synchronized updates across `aavin-core`, `scripts/aavin_inspector.py`, `AAVIN_TRAINED_MODEL_CORE/metadata/class_labels.yaml`, and frontend `src/lib/variants.ts`.
2. **Production Replay Isolation (`logging_eligible`):** Offline file replays (`file:...`) and simulation mode (`-1`/`sim`) must **never** write to production shift totals or `web_dashboard/logs/`. `ServerConfig` explicitly refuses `AAVIN_ALLOW_REPLAY_PERSISTENCE=1` whenever `data_dir` points inside `web_dashboard/` (`is_isolated_data_dir`).
3. **Single-Owner Data Directory Lock (`DataDirLock`):** Never run two server processes or offline backup/restore tools against the same `AAVIN_DATA_DIR`. Both Rust (`aavin-store/src/data_lock.rs`) and Python (`scripts/db_backup_tool.py`) acquire an exclusive non-blocking `flock` on `<data_dir>/.aavin_data_dir.lock`.
4. **RTSP Credential Masking:** Never log, serialize to `/healthz`, `/api/v1/diagnostics`, `/api/cameras`, or Prometheus labels raw RTSP passwords. Always route URLs through `aavin_video::mask_rtsp_url`.

---

## 4. Vision, Inference & Tracking Pipeline Deep Dive

### Zero-Copy GPU Video + Inference Path (`aavin-video` + `aavin-infer`)

1. **Capture:**
   - **RTSP (`GstRTSPReader`):** Uses GStreamer `rtspsrc` (TCP transport, SHA-256 Digest auth) -> `rtph265depay`/`rtph264depay` -> `h265parse`/`h264parse` -> `nvh265dec`/`nvh264dec` outputting `memory:GstCudaMemory` (NV12) directly in GPU VRAM. Includes a **4-second frame-age watchdog** and 1.5s automatic reconnect with H.265/H.264 decoder fallback (`select_rtsp_decoder`).
   - **Video File (`VideoFileReader`):** Supports NVDEC hardware decode or software decode; frames above `MAX_WORK_WIDTH` x `MAX_WORK_HEIGHT` are normalized cleanly (`compute_work_dimensions`).
2. **CUDA NVRTC Preprocessing (`kernels.rs`):**
   - On first startup, `CudaKernels` compiles CUDA C kernels via NVRTC and caches PTX on disk. If a cached PTX is corrupt or incompatible, `aavin-infer` atomically recompiles and replaces the cache (`m5_invalid_cached_ptx_recovers_via_atomic_recompile_and_reuses_valid_cache`).
   - Single CUDA stream converts NV12 (using studio-range BT.601 matching `cv2.VideoCapture` by default, or `full_range`/`bt709` if signaled) into normalized `544x544` NCHW FP32 tensors (`ImageNet` mean/std) AND simultaneously generates a `160x120` grayscale frame (`host_gray_160`) for optical flow, plus optional working-resolution BGR readback (`host_bgr_out`) only when needed.
3. **Two-Pass RF-DETR Inference (`engine.rs`, `refine.rs`):**
   - **Pass 1:** Full-frame `544x544` inference via ORT `TensorRtFp16` (with engine cache in `model/trt_cache/`) or `Cuda` EP fallback. Outputs `[1, 300, 4]` boxes (`cx, cy, w, h`) and `[1, 300, 8]` class logits (7 classes + background slot 7).
   - **Pass 2 (`refine_small_crates_*`):** If a non-locked crate inside the active ROI has ambiguous/small packet detections (`max_crops = 1` by default), crops the crate region and runs a second `544x544` pass (optionally fused with horizontal-flip Test-Time Augmentation on even frames `should_allow_tta`). When `model/dyn_test/rfdetr-nano-544-dyn.onnx` is present and `AAVIN_BATCHED_TTA` is enabled, Pass-2 + flip TTA execute in a single `batch=2` inference call.
4. **Prolonged Inference Failure Recovery (`InferenceRecoveryTracker`):**
   - Tracks consecutive inference failures in `pipeline.rs`. After hitting the prolonged-failure threshold, it attempts bounded engine re-initialization; if recovery attempts are exhausted, it sets `fatal_inference_exit` and triggers coordinated graceful shutdown so `systemd` (`Restart=always`) can restart clean.

### Segmentation, Splitting & `CrateAccuracyRegulator` (`aavin-track`)

1. **Role-Separated NMS:** Outer crates (`iou_thr = 0.55`) and inner packets (`iou_thr = 0.45`) are NMS-filtered separately so crate containers never suppress packets. Oversized packet boxes (`> 32%` crate area or `> 62% w && > 50% h`) are dropped via `is_crate_sized_packet_box`.
2. **Tightened Assignment & Clustering:** Packets are claimed exclusively by the closest enclosing crate (2% outward margin). Unassigned packets (`>= 3`) are clustered separately.
3. **3-Tier Oversized/Merged Crate Splitter (`segment.rs`):**
   - Triggered when a crate exceeds `1.42x` learned median reference width/height (with `>= 8` packets) or aspect/packet thresholds.
   - Splits along the travel axis using: (1) Kalman predicted crate centers, (2) 1D grayscale valley + wall-edge gradient profile, or (3) largest packet-center gap.
4. **Kalman + Hungarian Tracking (`kalman.rs`, `hungarian.rs`):** Associates segmented crates across frames without ID swaps.
5. **Border Clearance & Center-Gate Stabilization (`regulator.rs`):**
   - **4.5% Border Margin:** Any crate touching the outer `4.5%` border (`is_edge_clipped`) is held in `SCANNING` (`in_roi = false`) to prevent premature `UNDERFILLED` logs during entry.
   - **Entry-Edge Flicker Reset:** If `in_roi` drops before `entered_center_gate` is reached, `frames_in_roi` and `roi_history` reset cleanly.
   - **Consecutive ROI & `RoiConsensusAccumulator`:** Requires `consecutive_roi_frames >= 6` (and center within `[0.26, 0.68]` along travel axis for center-gate readiness) before locking/logging. `RoiObservationRing` tracks every mutation via `(buffer_id, edit_gen)` so the cached consensus never goes stale.
   - **Pass Locked:** Once a crate meets expected capacity inside the gate (with `±1` precision enabled), it locks (`active_is_passed_locked = true`) so brief hand/glare occlusion on exit cannot turn a valid crate into a false defect.

---

## 5. Storage, Durability & Crash-Recovery Architecture

### Dual-SQLite WAL + Outbox Journal Pattern

The system isolates fast real-time vision processing from disk/SQLite stalls using a **staged write-ahead outbox pattern** across two separate SQLite databases in `AAVIN_DATA_DIR` (`web_dashboard/` by default):

1. **`pending_inspections.db` (`InspectionOutbox`):**
   - Owned exclusively by `aavin-server`.
   - When a crate exits the gate (or manual `Inspect crate` is triggered), `VisionPipeline` pushes the exit into an in-memory bounded staging channel (`STAGING_CAPACITY = 32`).
   - Background thread `InspectionWriter` encodes the full + thumbnail JPEGs in-memory using TurboJPEG and atomically inserts the row into `pending` (`OUTBOX_CAPACITY = 128`, warning at `OUTBOX_WARN_THRESHOLD = 96`). Once `128` rows accumulate or storage fails, `journal_blocked` / `journal_paused` activates and automated tracking pauses rather than silently dropping crates.
   - On `SIGTERM`/`SIGINT`, `coordinate_shutdown` drains the 32-slot staging channel into `pending_inspections.db` within the 8-second stop budget (`DEFAULT_STOP_BUDGET`, leaving >= 2s headroom before systemd's 10s `SIGKILL`). Any item that cannot be admitted during shutdown is written to `unresolved_exits` and sets `shutdown_admission_failed`.
2. **`aavin_production.db` (`ProductionDB`):**
   - Uses `PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;` with a 4-connection read-only `ReaderPool` (`query_only=ON`) and a single serialized writer mutex + `ShutdownControl` busy handler.
   - `InspectionWriter` drains `pending` in bounded batches (`PERSISTENCE_DRAIN_BATCH_SIZE = 16`, max `8 MiB` payload), writes `crate_<id>.jpg` + `thumb_<id>.jpg` atomically via `AsyncSnapshotWriter`, commits the crate + shift totals + alert in **one SQLite transaction**, appends to the hierarchical shift CSV, and only then deletes the row from `pending`.
   - Replaying an already-committed `crate_id` is idempotent (trigger `trg_crates_unique_new_id` / duplicate check skips double-counting).
   - Malformed rows in `pending` are moved to `quarantined_pending` (up to `32` per batch) so a single corrupt row never head-of-line blocks the conveyor outbox.

> **Critical Maintenance Rule:** `aavin_production.db` and `pending_inspections.db` are a **coupled pair**. Never restore or copy one without the other. Always run backups and restores via [scripts/db_backup_tool.py](../scripts/db_backup_tool.py) / [scripts/backup_and_cutover.sh](../scripts/backup_and_cutover.sh).

### Database Schemas

**`aavin_production.db`:**
- `shifts`: `id`, `started_at`, `is_active`, `total_crates`, `passed_crates`, `defect_crates`, `total_packets`, `total_liters`, `total_value_rs`, `crate_variant_counts` (JSON), `variant_counts` (JSON).
- `crates`: `id`, `shift_id`, `crate_id`, `created_at`, `timestamp_str`, `dominant_id`, `dominant_name`, `raw_optical_packets`, `verified_packets`, `expected_packets`, `total_liters`, `total_value_rs`, `is_compensated`, `overlap_note`, `verdict`, `verdict_level`, `breakdown_json`, `snapshot_url`, `thumbnail_url`.
- `alerts`: `id`, `shift_id`, `created_at`, `timestamp_str`, `message`, `level`, `crate_id`.
- `booth_state`: singleton row (`id = 1`) holding booth ID, name, vehicle no, requirements, loaded counts.
- `app_settings`: persisted `confidence_threshold`, `auto_log_enabled`, `error_correction_enabled`, `strict_counting`, etc.

**`pending_inspections.db`:**
- `pending`: `id`, `crate_id` (UNIQUE), `shift_id`, `observed`, `record` (JSON), `width`, `height`, `bgr`, `snap_jpeg`, `thumb_jpeg`.
- `quarantined_pending`: `id`, `crate_id`, `shift_id`, `observed`, `raw_record`, `width`, `height`, `bgr`, `snap_jpeg`, `thumb_jpeg`, `reason`, `quarantined_at`, `resolved_at`, `resolution`.
- `unresolved_exits`: `id`, `crate_id`, `shift_id`, `observed`, `reason`, `created_at`, `resolved_at` (+ payload for reconciliation).

### Shift Classification & CSV Audit Hierarchy (`shift_logs.rs`)

Logs live under `<AAVIN_DATA_DIR>/logs/YYYY-MM/Week-WW/YYYY-MM-DD/<ShiftFolder>/`:

| Shift Folder | Label | Local Time Window | Day Attribution |
| :--- | :--- | :--- | :--- |
| `Morning_Shift` | Morning Shift | `09:00 - 14:00` | Current calendar date |
| `Evening_Shift` | Evening Shift | `14:00 - 21:00` | Current calendar date |
| `Night_Shift` | Night Shift | `21:00 - 06:00` | `21:00-23:59` -> today; `00:00-05:59` -> yesterday |
| `Off_Shift` | Off-Shift | `06:00 - 09:00` | Current calendar date |

An in-memory `CSV_SUMMARY_CACHE` keyed by `(path, mtime, size)` prevents rescanning historical CSVs on every `/api/logs/hierarchy` call.

---

## 6. HTTP API, Streaming, Security & Auth Model

### Route Table (`aavin-server/src/routes.rs`)

| Endpoint | Method | Auth Tier | Purpose |
| :--- | :---: | :--- | :--- |
| `/`, `/monitor`, `/assets/{*filename}` | `GET` | Public | Serves built React SPA (`index.html`, `monitor.html`, Vite assets) |
| `/livez` | `GET` | Public | Liveness probe + `server_boot_id` (used by kiosk auto-reload) |
| `/readyz`, `/healthz` | `GET` | Public | Readiness & full pipeline health JSON (`status`, `inference_provider`, `source_frame_id`, `pending_inspections`, `persistence_ok`, `stage_timings_ms`). Redacts raw quarantine details (`SEC-01`) |
| `/api/auth/status` | `GET` | Public | Returns `{authenticated, auth_required, kiosk_public_reads}` |
| `/api/auth/login` | `POST` | CSRF + Rate Limit | Validates operator token against `AAVIN_API_TOKEN` / `.aavin_api_token` (constant-time eq); sets `aavin_session` `HttpOnly; SameSite=Strict` cookie (10-year TTL). Rate limit: **10 failures / 60s** per `LoginPeer` |
| `/api/auth/logout` | `POST` | CSRF | Clears `aavin_session` cookie |
| `/api/stats`, `/api/crates`, `/api/alerts` | `GET` | Kiosk Read | Shift totals, recent 50 crates, recent 40 alerts |
| `/api/v1/stream` | `GET` | Kiosk Read | Server-Sent Events (`tick` at 4 Hz, plus `crate`, `alert`, `reset`) |
| `/video_feed`, `/snapshots/{filename}` | `GET` | Kiosk Read | Live MJPEG stream (`HudRenderer`-annotated) & inspection JPEG snapshots |
| `/api/cameras` | `GET` | Operator Auth | Lists hardware `/dev/video*`, CCTV (with online probe), simulation, uploaded videos |
| `/api/v1/diagnostics` | `GET` | Operator Auth | GStreamer capabilities, 100-line log ring, GPU VRAM, stage timings, DB latency |
| `/api/logs/hierarchy`, `/api/logs/records`, `/api/logs/export`, `/api/export_csv` | `GET` | Operator Auth | Shift folder tree, up to 500 records/folder, streaming CSV downloads |
| `/api/outbox/quarantine` | `GET` | Operator Auth | Lists quarantined outbox rows |
| `/metrics` | `GET` | Operator Auth | Prometheus text-format metrics (FPS, counts, `HdrHistogram` inference latency buckets) |
| `/api/settings` | `POST` | Operator Write + CSRF | Updates `confidence_threshold`, `auto_log_enabled`, `error_correction_enabled`, `camera_index` |
| `/api/trigger_crate` | `POST` | Operator Write + CSRF | Manual inspection of the crate currently in the gate |
| `/api/reset_shift` | `POST` | Operator Write + CSRF | Starts a new shift in `ProductionDB` (blocked `409`/busy if `pending_inspections > 0`) |
| `/api/upload_video` | `POST` | Operator Write + CSRF | Multipart video upload (`512 MiB` max, bounded by `AAVIN_MAX_UPLOAD_DIR_BYTES` & `AAVIN_MIN_FREE_DISK_BYTES`), activates uploaded clip |
| `/api/outbox/quarantine/{crate_id}/resolve`, `/api/outbox/unresolved/{crate_id}/resolve` | `POST` | Operator Write + CSRF | Operator resolution of quarantined or shutdown-unresolved exits |

### Security Controls (`auth.rs`, `routes.rs`)

- **Kiosk Read Policy (`AAVIN_KIOSK_PUBLIC_READS`):** Defaults to `false` (authenticated) on Unix sockets and non-loopback binds (`0.0.0.0`), and `true` only on loopback TCP (`127.0.0.1` / `::1` / `localhost`). Because production Nginx connects over `/run/aavin-vision/gunicorn.sock`, **kiosk reads require sign-in by default** unless `AAVIN_KIOSK_PUBLIC_READS=1` is explicitly set in `/etc/aavin-vision/aavin-vision.env` for an isolated plant-floor VLAN.
- **Auth Mechanisms:** Browser sessions use HMAC-SHA256 signed `aavin_session` cookies (`10-year` TTL; `AAVIN_COOKIE_SECURE=1` behind HTTPS). The frontend also stores the verified operator token in `localStorage` (`aavin_operator_token`) and automatically re-authenticates via `tryAutoLoginOperator()` on reload if the session cookie is missing or expired (cleared on explicit `Lock` / logout or `401`). Scripts/automation can pass `Authorization: Bearer <token>` or `X-Aavin-Token: <token>`.
- **CSRF Protection:** Cookie-authenticated writes validate `Sec-Fetch-Site`, `Origin`, and `Referer` against `Host` and `AAVIN_CORS_ORIGINS`. Reverse proxies **must** forward `Host $http_host`.
- **HTTP Headers:** Every response carries `X-Content-Type-Options: nosniff`, `X-Frame-Options: SAMEORIGIN`, `Referrer-Policy: strict-origin-when-cross-origin`, `Permissions-Policy: camera=(), microphone=(), geolocation=()`, and a strict `Content-Security-Policy`.

---

## 7. Frontend Architecture (`web_dashboard/frontend/`)

- **Stack:** React 19, TypeScript 7, Vite 8 (multi-page build: `index.html` + `monitor.html`), Tailwind CSS v4, Radix UI (`@radix-ui/react-dialog`), `lucide-react`, `motion`, `sonner`.
- **State & Rendering Optimization (`src/hooks/useSSE.ts`):**
  - `createStatsStore` implements a `useSyncExternalStore` external store with `stabilizeStats` and `shallowEqual` reference preservation so 4 Hz SSE ticks only re-render components whose selected slice actually changed.
  - Lazy code-splitting (`React.lazy`) for `/quality`, `/audit`, `/analytics`, `/settings`, and `NotificationStack` keeps the initial `/` and `/monitor` JS bundles small.
- **Camera Feed Resilience (`src/hooks/useCameraFeed.ts`):** Manages MJPEG `<img>` reconnection on stall/error and disables fetching while unauthenticated.
- **Kiosk Auto-Reload (`src/hooks/useKioskAutoReload.ts`):** Polls `/livez` and automatically reloads `/monitor` if `server_boot_id` changes across server upgrades/restarts.
- **Frontend Unit & Bundle Tests (`src/__tests__/`):** Run via `npm test` (Vitest) covering `animatedCounter`, `auditLog`, `authSessionSafety`, `bundle.test.mjs`, `deferredOverlays`, `kioskAutoReload`, `profiler.bench`, `statsStore.memoization`, and `streamRecovery`.

---

## 8. Configuration Reference (Environment Variables & CLI)

`launch_dashboard.sh` sources `/etc/aavin-vision/aavin-vision.env` (or `AAVIN_ENV_FILE`, falling back to `.env` in repo root) before exec'ing `aavin-server`.

### Key Environment Variables

| Variable | Default | Notes |
| :--- | :--- | :--- |
| `AAVIN_PROJECT_ROOT` | Auto-detected | Repository root |
| `AAVIN_DATA_DIR` | `<root>/web_dashboard` | Holds DBs, snapshots, uploads, logs, `.aavin_api_token`, `.aavin_data_dir.lock` |
| `AAVIN_FRONTEND_DIST` | `<root>/web_dashboard/frontend/dist` | Built Vite bundle |
| `AAVIN_MODEL_PATH` | `model/rfdetr-nano-544.onnx` | Primary ONNX model path |
| `AAVIN_TRT_CACHE` | `model/trt_cache` | TensorRT compiled engine cache directory |
| `AAVIN_ORT_LIB` | `.venv_linux/.../libonnxruntime.so.1.31.0` | Path to `libonnxruntime.so*` |
| `AAVIN_BATCHED_TTA` | Auto (`1` if `model/dyn_test/rfdetr-nano-544-dyn.onnx` exists) | Set `0` to force sequential `batch=1` Pass-2 TTA |
| `AAVIN_HOST` / `AAVIN_PORT` | `127.0.0.1` / `5000` | TCP listener address when `AAVIN_USE_SOCKET=0` |
| `AAVIN_USE_SOCKET` / `AAVIN_SOCKET_PATH` | `0` / `/run/aavin-vision/gunicorn.sock` | Unix socket mode (`0660`), used by `aavin-vision.service` |
| `AAVIN_CAMERA_SOURCE` | `cctv` (launcher) / `-1` (binary) | `cctv`, V4L2 index (`0`, `1`), `sim`, or `file:<filename>` |
| `AAVIN_CCTV_RTSP` or `USER/PASS/HOST/PORT/PATH` | `admin@192.168.1.2:554/live/ch0` | Credentials for Hi-Focus RTSP camera |
| `AAVIN_API_TOKEN` | Auto-generated in `.aavin_api_token` | Operator bearer/login token |
| `AAVIN_COOKIE_SECURE` | `0` | **Must be `1`** behind HTTPS reverse proxy |
| `AAVIN_KIOSK_PUBLIC_READS` | Auto (`1` loopback TCP, `0` socket/non-loopback) | Explicitly set `1` only on isolated floor VLANs |
| `AAVIN_CORS_ORIGINS` | Empty (same-origin only) | Comma-separated explicit origins (`*` rejected) |
| `AAVIN_STRICT_COUNTING` | `0` | `1` disables `±1` error correction globally |
| `AAVIN_ERROR_CORRECTION` | `1` | Default `±1` error correction when not strict |
| `AAVIN_ROI_MARGIN` | `0.20` | Clamped `[0.08, 0.35]` |
| `AAVIN_CONVEYOR_AXIS` / `AAVIN_BELT_DIRECTION` | `auto` / `auto` | Axis: `auto\|horizontal\|vertical`; Dir: `auto\|ltr\|rtl\|ttb\|btt` |
| `AAVIN_MAX_FPS` / `AAVIN_JPEG_QUALITY` | Unset / `82` | Optional FPS cap and MJPEG quality |
| `AAVIN_MIN_FREE_DISK_BYTES` / `AAVIN_MAX_UPLOAD_DIR_BYTES` | `2 GiB` / `4 GiB` | Disk & upload quota guardrails |
| `AAVIN_ALLOW_REPLAY_PERSISTENCE` | `0` | Only honored when `AAVIN_DATA_DIR` is isolated outside `web_dashboard/` |
| `AAVIN_NO_INFER` / `AAVIN_NO_BROWSER` | `0` / `0` | Disable inference (API tests) / skip `xdg-open` |

**CLI flags (`aavin-server`):** `--host`, `--port`, `--socket [path]`, `--source`, `--no-infer`, `--batched-tta`, `--no-batched-tta`, `--max-fps`.

---

## 9. Build, Test, CI/CD & Release Engineering

### System Prerequisites (Ubuntu)

- **Rust:** Stable toolchain (`edition = "2024"`, `clippy` component).
- **Node.js:** v22+ with `npm`.
- **Python:** 3.11 managed via `uv` (`./install_dependencies.sh --auto`), plus system `/usr/bin/python3` with `python3-gi` and `gir1.2-gstreamer-1.0` for `scripts/recorder.py`.
- **Native Libraries:** `pkg-config`, `libgstreamer1.0-dev`, `libgstreamer-plugins-base1.0-dev`, `gstreamer1.0-plugins-{base,good,bad}`, `gstreamer1.0-libav`, `fonts-dejavu-core`, `ffmpeg`, and **`libturbojpeg0-dev >= 3.0`** (Ubuntu 22.04/24.04 ships 2.x; CI installs `libjpeg-turbo-official_3.1.3_amd64.deb` to `/opt/libjpeg-turbo/lib64` if `< 3.0`).
- **Build Target Warning:** `rust_backend/.cargo/config.toml` sets `-C target-cpu=native`. **Compile `aavin-server` on the target deployment CPU** (or override `RUSTFLAGS` when cross-building).

### Local Build Commands

```bash
# 1. Frontend production bundle (also auto-built by launch_dashboard.sh if stale)
cd web_dashboard/frontend && npm ci && npm run build && cd ../..

# 2. Rust release server binary
cargo build --manifest-path rust_backend/Cargo.toml --release --bin aavin-server --locked
```

### Software CI Gate (`.github/workflows/ci.yml`)

Every PR and push to `main` must pass `CI Required Gate`:

```bash
# Python lint, bytecode compile & pytest
.venv_linux/bin/ruff check --select E9,F63,F7,F82,B023 web_dashboard/*.py tests/*.py scripts/*.py
.venv_linux/bin/python -m compileall -q web_dashboard scripts tests
.venv_linux/bin/python -m pytest -v tests/

# Rust clippy & CPU/software tests
cargo clippy --manifest-path rust_backend/Cargo.toml --workspace --all-targets --locked -- -D warnings
cargo test --manifest-path rust_backend/Cargo.toml --locked -p aavin-core -p aavin-track -p aavin-store -p aavin-server --all-targets
cargo test --manifest-path rust_backend/Cargo.toml --locked -p aavin-infer --lib
cargo test --manifest-path rust_backend/Cargo.toml --locked -p aavin-infer --test audit_remediation
cargo test --manifest-path rust_backend/Cargo.toml --locked -p aavin-bench
cargo test --manifest-path rust_backend/Cargo.toml --locked -p aavin-video --lib
cargo test --manifest-path rust_backend/Cargo.toml --locked -p aavin-video --test video_tests -- \
  --skip diagnostics_masking_parsing_and_ring_bound \
  --skip rtsp_reconnect_and_watchdog_stress \
  --skip video_file_5mp_nvdec_multi_loop_soak

# Frontend build & Vitest
cd web_dashboard/frontend && npm run build && npm test && cd ../..

# Shell & config validation
bash -n *.sh scripts/*.sh && shellcheck -S error *.sh scripts/*.sh
```

### Security & CodeQL Gates (`.github/workflows/security.yml`, `codeql.yml`)

- `cargo audit --file rust_backend/Cargo.lock`
- `uvx pip-audit -r requirements.txt -r requirements-dev.txt --ignore-vuln CVE-2026-137940` (Pillow `ImageMath` unused; review periodically for upstream patch)
- `npm audit --audit-level=high` (both `web_dashboard/frontend` and `aavin_launch_video`)
- `uvx bandit -r web_dashboard scripts -lll`
- `gitleaks` secret scan (`.gitleaks.toml`) & GitHub CodeQL (`python`, `javascript-typescript`).

### GPU & Hardware Gate (`.github/workflows/gpu-hardware-tests.yml`)

Triggered on `v*` tags or `workflow_dispatch` on `[self-hosted, linux, gpu]`, or locally via `./scripts/verify_release_readiness.sh --with-gpu` (writes `/tmp/aavin-release-evidence-<sha>.json`):
- `aavin-infer`: `kernel_parity` + `gpu_hardware_tests` (PTX corrupt recovery, BGR upload reuse & fault fencing).
- `aavin-video`: `diagnostics_masking_parsing_and_ring_bound`, `rtsp_reconnect_and_watchdog_stress`, `video_file_5mp_nvdec_multi_loop_soak` under **both warm and cold** `GST_REGISTRY_1_0`.
- `aavin-bench`: `all --strict --no-batched-tta` and `all --strict --batched-tta` (validates frame-level inference + NVDEC parity against `rust_backend/fixtures/`).

See [RELEASE.md](../RELEASE.md) for the full release-candidate tagging and cutover procedure.

---

## 10. ML Model Training, Evaluation & ONNX Export

- **Model Artifacts (Hugging Face):** `sanjithkarthik/aavin-detr-nano-544` (`rfdetr-nano-544.onnx`, `checkpoint_best_total.pth`, `checkpoint_best_ema.pth`).
- **Dataset (Hugging Face):** `sanjithkarthik/aavin-detr-nano-544-dataset` (YOLO format, 7 classes, local split counts: `train=1,371`, `valid=103`, `test=53`).
- **ONNX Tensor Contract (`AAVIN_TRAINED_MODEL_CORE/metadata/model_metadata.json`):**
  - Input `input.1`: `[1, 3, 544, 544]` `float32`, NCHW RGB `[0, 1]` ImageNet-normalized, bilinear half-pixel center resize without antialiasing.
  - Outputs: `dets` `[1, 300, 4]` normalized `[cx, cy, w, h]`; `labels` `[1, 300, 8]` logits (7 classes + background at index `7`).

### Retraining Workflow

```bash
# 1. Download dataset
hf download sanjithkarthik/aavin-detr-nano-544-dataset --repo-type dataset --local-dir ./dataset

# 2. Train (requires CUDA GPU; default 100 epochs, batch_size=8 for 8GB VRAM)
./.venv_linux/bin/python scripts/train_rfdetr_nano_v2.py --epochs 30 --batch-size 8

# 3. Evaluate on val/test
./.venv_linux/bin/python scripts/evaluate_rfdetr.py \
  --checkpoint runs/rfdetr_nano_v2/checkpoint_best_total.pth --split all

# 4. Export to ONNX (Opset 17, 544x544)
./.venv_linux/bin/python scripts/export_rfdetr.py \
  --checkpoint runs/rfdetr_nano_v2/checkpoint_best_total.pth \
  --output-dir runs/rfdetr_nano_v2/exported_onnx --opset 17 --size 544
```

After updating `model/rfdetr-nano-544.onnx`, clear `model/trt_cache/` so TensorRT rebuilds its FP16 engine cleanly on next startup, and re-run `aavin-bench` + `verify_release_readiness.sh --with-gpu`.

---

## 11. Operational Runbooks & Incident Recovery

### A. Production Service Management & Reverse Proxy

- **Systemd Unit:** [aavin-vision.service](../aavin-vision.service) executes `launch_dashboard.sh` in Unix socket mode (`AAVIN_USE_SOCKET=1`, `/run/aavin-vision/gunicorn.sock`, `UMask=0007`, `TimeoutStopSec=10`).
- **Reverse Proxy:** Reference configs live in [deploy/nginx-aavin-vision.conf](../deploy/nginx-aavin-vision.conf) and [deploy/Caddyfile](../deploy/Caddyfile). Ensure `www-data` (or `caddy`) is in the `aavin` group, `proxy_buffering off` is set for `/api/v1/stream` and `/video_feed`, `client_max_body_size 520M` is set for `/api/upload_video`, and `AAVIN_COOKIE_SECURE=1` is set when TLS is enabled.

```bash
sudo systemctl status aavin-vision.service
sudo journalctl -u aavin-vision.service -f
sudo systemctl restart aavin-vision.service
```

### B. Database Backup, Cutover & Crash-Safe Restore

Never `cp` live SQLite WAL files manually while the server is running. Always use [scripts/backup_and_cutover.sh](../scripts/backup_and_cutover.sh) (which wraps [scripts/db_backup_tool.py](../scripts/db_backup_tool.py)):

```bash
# Dry-run preflight check
./scripts/backup_and_cutover.sh --dry-run

# Create verified backup pair (aavin_production.db + pending_inspections.db + backup_manifest.json)
# Note: Stop aavin-vision.service first if backing up the live web_dashboard/ dir!
./scripts/backup_and_cutover.sh --backup

# Full cutover (backup + install unit + restart + healthz frame-progress verification)
./scripts/backup_and_cutover.sh --apply

# Restore a backup (atomic swap with crash-recovery plan)
sudo systemctl stop aavin-vision.service
./scripts/backup_and_cutover.sh --restore-backup backups/<dir> --confirm-restore --target-backend rust

# If launch_dashboard.sh refuses to start due to .restore_swap_plan.json:
./scripts/backup_and_cutover.sh --recover-swap
```

### C. Resolving Quarantined Outbox Rows or `unresolved_exits`

If `/healthz` reports `quarantined_outbox_count > 0` or `unresolved_exits > 0`:

```bash
TOKEN=$(cat web_dashboard/.aavin_api_token)

# Inspect quarantined items
curl -s -H "X-Aavin-Token: $TOKEN" --unix-socket /run/aavin-vision/gunicorn.sock \
  http://localhost/api/outbox/quarantine | jq .

# Mark a quarantined or unresolved crate resolved after manual verification
curl -s -X POST -H "X-Aavin-Token: $TOKEN" -H "Content-Type: application/json" \
  -d '{"resolution":"manually_verified"}' \
  --unix-socket /run/aavin-vision/gunicorn.sock \
  "http://localhost/api/outbox/quarantine/<CRATE_ID>/resolve"
```

### D. Shadow / Overnight Soak Testing (Safe Alongside Production)

Run a test instance on port `5001` with an isolated temp `AAVIN_DATA_DIR` (the script refuses to target `web_dashboard/`):

```bash
./scripts/shadow_run_rust.sh --hours 8 --source file:part001_170914_00000.mkv
```

### E. Continuous Raw CCTV Recording

To record raw H.265 MKV segments without re-encoding (enforces `recorder.lock`, `50 GiB` default cap, `5 GiB` free disk reserve):

```bash
./scripts/record_cctv.sh 300   # 300s segments -> recordings/session_*/
```

### F. Common Incident Diagnosis

| Symptom | Root Cause | Action |
| :--- | :--- | :--- |
| `launch_dashboard.sh` exits citing `.restore_swap_plan.json` | Interrupted DB restore | Run `./scripts/backup_and_cutover.sh --recover-swap` |
| `/healthz` shows `journal_blocked: true` or `pending_inspections >= 128` | Disk full, permission error, or DB lock | Stop conveyor immediately! Check `df -h`, permissions on `web_dashboard/`, and `journalctl -u aavin-vision.service` |
| `Camera standby` / RTSP reconnect loop | Camera IP unreachable (`192.168.1.2:554`) or bad creds in `.env` | Test ping/RTSP, run `./system_doctor.sh`, inspect `/api/v1/diagnostics` GStreamer logs |
| `aavin-server` crashes on startup in ORT/TensorRT | Stale `model/trt_cache/` or wrong `AAVIN_ORT_LIB` | Clear `model/trt_cache/*` and verify `.venv_linux` CUDA/TensorRT libs |
| `reset_shift` returns busy / conflict | Unflushed items in `pending_inspections.db` | Wait for `pending_inspections == 0` on `/healthz` before resetting shift |

---

## 12. Known Technical Debt, Documentation Drift & Handover Notes

1. **Documentation Drift in [SYSTEM_MITIGATIONS.md](../SYSTEM_MITIGATIONS.md):** That document still cites `web_dashboard/app.py` (the retired Python server) for function names. The canonical implementations now live in `rust_backend/crates/aavin-infer/src/engine.rs`, `aavin-track/src/segment.rs`, `aavin-track/src/regulator.rs`, and `aavin-core/src/lib.rs`.
2. **Audit & Handoff Trails in `docs/`:**
   - [PRODUCTION_READINESS_AUDIT.md](PRODUCTION_READINESS_AUDIT.md) & [PRODUCTION_REMEDIATION_REPORT.md](PRODUCTION_REMEDIATION_REPORT.md) document the 30 production readiness findings (`C1`–`C5`, `H1`–`H11`, `M1`–`M15`, `L1`–`L3`) and their implemented fixes.
   - [DEEP_AUDIT_AND_IMPROVEMENT_HANDOFF.md](DEEP_AUDIT_AND_IMPROVEMENT_HANDOFF.md) (audit handoff note) catalogs deep reliability/perf/code-health follow-ups (`BUG-*`, `SEC-*`, `PERF-*`, `HEALTH-*`); recent commits (`1c805be`–`3eb9dca`) have already addressed several (`H01`, crash-safe restore, GPU qualification, deterministic Vite build ID, SQLite shutdown bounds). Check git log before picking up items from it.
3. **Media & Git LFS Consideration:** Promotional Remotion launch video sources (`aavin_launch_video/`) and `Aavin_Aalumai_CCTV_Network_Spec.pdf` (`docs/cctv_network_spec/`) remain in Git because `git-lfs` is not installed on the host. See [REPO_HYGIENE_AND_LEGACY_RETIREMENT.md](REPO_HYGIENE_AND_LEGACY_RETIREMENT.md) Section 4 if moving large media to Git LFS later.
4. **Pillow Security Waiver:** `.github/workflows/security.yml` currently ignores `CVE-2026-137940` (`ImageMath`, unused in codebase). Re-test `pip-audit` periodically and remove the `--ignore-vuln` flag once an upstream Pillow fix is released.
