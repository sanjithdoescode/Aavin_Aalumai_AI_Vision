<p align="center">
  <img src="Aavin_dairy_logo.svg" alt="Aavin" width="108">
</p>

<h1 align="center">Aavin Aalumai</h1>

<p align="center">
  <strong>Milk crate inspection for Aavin dairy conveyors</strong><br>
  <a href="docs/handover/Aavin_Aalumai_Operator_Manual.pdf">Operator manual</a> ·
  <a href="docs/handover/Aavin_Aalumai_Engineering_Handover.pdf">Engineering handover</a> ·
  <a href="#live-deployment">Deployment</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="#development">Development</a>
</p>

Aavin Aalumai uses an overhead camera and RF-DETR Nano to count milk pouches as each crate passes the inspection zone. It checks each crate against a **12 L target** and flags shortages, overfills and mixed varieties. Operators can review the photos behind a verdict and export the shift audit as CSV.

![A 12 L crate holds 60 × 200 mL, 24 × 500 mL or 12 × 1000 mL pouches. The grids illustrate counts, not packing layouts.](docs/images/crate-capacity.svg)

| Start here | What you can do |
| :--- | :--- |
| [Sample inspection](#inspect-a-sample-image) | Run the model on a CPU and save an annotated photo and CSV. |
| [Dashboard demo](#run-the-dashboard) | Try the Linux dashboard and kiosk without a camera or GPU. |
| [Counting rules](#read-an-inspection) | See why the verified count can differ from the camera count. |
| [Model and dataset](#model-and-dataset) | Review the V3 results, train a model or export a checkpoint. |

## Inspect a sample image

Clone the repository and run the examples from its root. The sample photo is included. You only need the dataset for training or evaluation. Windows users can follow the PowerShell steps below.

```bash
git clone https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision.git
cd Aavin_Aalumai_AI_Vision
```

On Linux with [uv](https://docs.astral.sh/uv/), download just the [V3 ONNX model](https://huggingface.co/sanjithkarthik/aavin-detr-nano-544) (114 MB). The same file works with the Linux dashboard.

```bash
uvx --from huggingface_hub hf download sanjithkarthik/aavin-detr-nano-544 \
  model/rfdetr-nano-544.onnx --revision 099893daf9f8f7dbea83bcb74d3c26fe72e6a544 \
  --local-dir AAVIN_TRAINED_MODEL_CORE
```

Run the [standalone inspector](scripts/aavin_inspector.py) on the [sample photo](AAVIN_TRAINED_MODEL_CORE/minimal_inference_example/sample_crate.jpg). This runs on the CPU without a camera, display, PyTorch or the dashboard.

```bash
uv run --no-project --python 3.11 --with onnxruntime --with opencv-python-headless \
  --with numpy --with pillow python scripts/aavin_inspector.py \
  --model AAVIN_TRAINED_MODEL_CORE/model/rfdetr-nano-544.onnx \
  --source AAVIN_TRAINED_MODEL_CORE/minimal_inference_example/sample_crate.jpg \
  --output-dir inspection_results
```

The centre crate should pass with **12 of 12 pouches**. Check the result in three places.

- **Terminal** — `12 packets (Red_Packet: 12) -> PASSED (12/12)`
- **Photo** — Compare the JPEG in `inspection_results/` with the [annotated reference](docs/handover/source/screens/inspected_sample_crate.jpg).
- **Audit** — Each run appends a row to `inspection_results/crate_audit_log.csv`.

The [minimal ONNX example](AAVIN_TRAINED_MODEL_CORE/minimal_inference_example/run_inference_standalone.py) counts detections across the entire photo, including neighbouring crates. Use the inspector above to check the centre crate.

<details>
<summary><strong>Windows and desktop webcam inspection</strong></summary>

On Windows, use PowerShell with Python 3.11 from the repository root. The webcam launcher looks for the local `.venv` interpreter.

```powershell
py -3.11 -m venv .venv
$python = ".\.venv\Scripts\python.exe"
& $python -m pip install huggingface_hub onnxruntime opencv-python numpy pillow
.\.venv\Scripts\hf.exe download sanjithkarthik/aavin-detr-nano-544 `
  model/rfdetr-nano-544.onnx --revision 099893daf9f8f7dbea83bcb74d3c26fe72e6a544 `
  --local-dir AAVIN_TRAINED_MODEL_CORE
& $python scripts/aavin_inspector.py `
  --model AAVIN_TRAINED_MODEL_CORE/model/rfdetr-nano-544.onnx `
  --source AAVIN_TRAINED_MODEL_CORE/minimal_inference_example/sample_crate.jpg
```

For a webcam, run `.\launch_webcam_test.bat` and select **2** for ONNX.

On Linux with a display, install the desktop OpenCV profile and choose **2** for ONNX, then **0** for the first webcam or **s** for the sample.

```bash
AAVIN_OPENCV_PROFILE=desktop ./install_dependencies.sh
./launch_webcam_test.sh
```

Press `s` to save a snapshot, `c` to switch cameras, `+` or `-` to change confidence, or **Esc** to exit.

</details>

## Run the dashboard

After [cloning the repository](#inspect-a-sample-image), you can run the Linux dashboard in simulation without a GPU, model download or camera. The Rust binary `aavin-server` hosts both React pages. Live inference requires CUDA.

### Build both pages and the server

Use stable Rust with edition 2024 support, Node.js 22 with npm, a C compiler and `pkg-config`. Install GStreamer development libraries and plugins, FFmpeg, DejaVu fonts and libjpeg-turbo 3 or newer.

<details>
<summary><strong>Ubuntu packages and library checks</strong></summary>

```bash
sudo apt-get update
sudo apt-get install -y build-essential pkg-config curl ffmpeg fonts-dejavu-core \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libturbojpeg0-dev \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad \
  gstreamer1.0-libav
pkg-config --modversion gstreamer-1.0 gstreamer-app-1.0 libturbojpeg
pkg-config --atleast-version=3.0 libturbojpeg
```

If the last check fails, follow the verified libjpeg-turbo fallback in the [Rust CI job](.github/workflows/ci.yml) and set `PKG_CONFIG_PATH` in your build shell. The Linux recorder also requires `python3-gi` and `gir1.2-gstreamer-1.0` for the system Python interpreter.

</details>

```bash
npm --prefix web_dashboard/frontend ci
npm --prefix web_dashboard/frontend run build
cargo build --manifest-path rust_backend/Cargo.toml --locked --release --bin aavin-server
```

The [launcher](launch_dashboard.sh) can rebuild missing or stale web pages when npm is available. It expects an executable at `rust_backend/target/release/aavin-server` or `AAVIN_RUST_BIN`.

### Start an isolated simulation

This command skips the site environment files, binds to loopback and creates a private data directory. Keep the printed path for sign-in. Use a free port if 58146 is taken.

```bash
LAB=$(mktemp -d) || exit 1
printf 'Demo data directory: %s\n' "$LAB"
env -i PATH="$PATH" HOME="$HOME" AAVIN_ENV_FILE=/dev/null \
  AAVIN_DATA_DIR="$LAB" AAVIN_PORT=58146 AAVIN_KIOSK_PUBLIC_READS=0 \
  ./launch_dashboard.sh --source -1 --no-infer --max-fps 6
```

1. Open the [operator dashboard](http://127.0.0.1:58146/) and unlock it with the token in `.aavin_api_token` inside the printed directory. Keep the token private.
2. Open the [overhead kiosk](http://127.0.0.1:58146/monitor) and check that the simulated feed advances.
3. Check [health](http://127.0.0.1:58146/healthz) twice. Expect `source_kind=sim`, `pipeline_status=SIM` and an increasing `source_frame_id`. Both `inference_ready` and `logging_eligible` should be `false`.
4. Press **Ctrl+C** in the launcher terminal to stop. The temporary directory retains the demo databases and token until removed.

> [!IMPORTANT]
> `--no-infer` disables detection. Use `--source -1` to select simulation. A plain `./launch_dashboard.sh` defaults to CCTV. Keep simulation and recorded video separate from live data and leave `AAVIN_ALLOW_REPLAY_PERSISTENCE` unset on production hosts.

## Read an inspection

![Live Operations shows a tracked Delite crate, 23 optical detections and a verified count of 24 after correction.](docs/images/user_manual/02_live_operations.png)

In this example, **Pure Vision** counted 23 Delite pouches. With **±1 Precision** enabled, the system recorded 24 × 500 mL and passed the crate at 12 L. Review the optical count, adjustment note and snapshot together when investigating a disputed pass.

| Pouch size | Target per crate | Dashboard variety | Detector class and label |
| --- | ---: | --- | --- |
| 200 mL | **60** | Delite | 3 · `Purple_Packet_200` |
| 500 mL | **24** | Delite | 2 · `Purple_Packet` |
| 500 mL | **24** | TeaMate | 5 · `Red_Packet_500` |
| 500 mL | **24** | Gold | 6 · `Yellow_Packet` |
| 1000 mL | **12** | TeaMate | 4 · `Red_Packet` |

Classes 0 and 1 identify blue and orange crates. Only pouch classes contribute to the volume. The [counting rules](rust_backend/crates/aavin-core/src/lib.rs) distinguish underfills, overfills and mixed varieties.

> [!NOTE]
> Strict counting disables the one-pouch correction. The **200 mL** rule is separate. Once the system selects Delite 200 mL, any positive count resolves to 60, even in strict mode. The camera cannot confirm every pouch in hidden layers.

For shift review, open **Audit Log**, select the date and shift, then inspect the [saved record and photos](docs/images/user_manual/06_audit_snapshot_modal.png) before exporting CSV. For night shifts, use the date the shift started. The [operator guide](docs/USER_MANUAL.md) covers alerts, shift handover and resets.

## Live deployment

Use a qualified Linux workstation with an NVIDIA GPU, compatible drivers, CUDA and ONNX Runtime GPU. The server tries TensorRT FP16 first and can fall back to CUDA. The [release checklist](RELEASE.md) covers storage timing, NVDEC, RTSP recovery and the 5 MP video tests.

1. **Build a matching release.** [Build the frontend and server](#build-both-pages-and-the-server), then run `./install_dependencies.sh` in GPU mode. It creates `.venv_linux/` with Python 3.11 and the ML dependencies. Provision the matching TensorRT libraries for FP16 inference.
2. **Stage the model.** Use the [ONNX download](#inspect-a-sample-image) above. Set `AAVIN_MODEL_PATH` to the absolute path of the downloaded file, or put it at the server default `model/rfdetr-nano-544.onnx`. Record its checksum with the release.
3. **Configure the host.** Adapt [the systemd unit](aavin-vision.service) to the service account and installation paths. Use [the environment template](.env.example) for `/etc/aavin-vision/aavin-vision.env` with mode `0600`. Use the [CCTV network specification](Aavin_Aalumai_CCTV_Network_Spec.pdf) to configure the camera. Keep credentials out of commands, logs and screenshots.
4. **Configure HTTPS.** The template selects a Unix socket and secure cookies. Use the [Nginx](deploy/nginx-aavin-vision.conf) or [Caddy](deploy/Caddyfile) example and preserve the original `Host` header. Review [access controls](SECURITY.md) before enabling kiosk access.
5. **Verify before cutover.** Follow the [engineering handover](docs/handover/Aavin_Aalumai_Engineering_Handover.pdf) for backup, commissioning and rollback. For an existing installation, run `./scripts/backup_and_cutover.sh --dry-run` with the intended paths exported in the shell. It expects an existing database and creates no backup.

<details>
<summary><strong>Configuration reference</strong></summary>

The launcher reads the file named by `AAVIN_ENV_FILE` (default `/etc/aavin-vision/aavin-vision.env`). If that file is missing or unreadable, it tries the repository `.env`. It sources the file as shell code. Use trusted files only. Set `AAVIN_ENV_FILE=/dev/null` to skip both.

| Setting | Default or behaviour |
| --- | --- |
| `AAVIN_DATA_DIR` | `web_dashboard/` holds databases, snapshots, logs and uploads. |
| `AAVIN_FRONTEND_DIST` | `web_dashboard/frontend/dist/` must contain both `index.html` and `monitor.html`. |
| `AAVIN_CAMERA_SOURCE` | Launcher defaults to `cctv`. Use `-1` for simulation or a numeric webcam index. Set `AAVIN_CCTV_RTSP` or the separate camera fields from the template. |
| `AAVIN_HOST`, `AAVIN_PORT` | TCP defaults to `127.0.0.1:5000`. The operator page is at `/` and the kiosk at `/monitor`. |
| `AAVIN_USE_SOCKET`, `AAVIN_SOCKET_PATH` | The service uses `/run/aavin-vision/gunicorn.sock`. TCP settings apply when socket mode is off. |
| `AAVIN_API_TOKEN` | If unset, the server uses a private `.aavin_api_token` in the data directory and creates it if absent. |
| `AAVIN_COOKIE_SECURE`, `AAVIN_KIOSK_PUBLIC_READS` | Set secure cookies to `1` behind HTTPS. Kiosk reads default to public only on loopback TCP. Set public reads to `0` to require kiosk sign-in. |
| `AAVIN_ORT_LIB`, `AAVIN_TRT_CACHE` | The engine looks for ONNX Runtime under `.venv_linux/` and uses `model/trt_cache/` for TensorRT. |
| `AAVIN_BATCHED_TTA`, `AAVIN_DYN_PASS2_ONNX` | The second pass uses batching by default when `model/dyn_test/rfdetr-nano-544-dyn.onnx` exists. Set batching to `0` for sequential inference. |
| `AAVIN_CUDA_DEVICE_ID` | Only logical device `0` is supported. |
| `AAVIN_MAX_FPS`, `AAVIN_JPEG_QUALITY` | Capture polling has no configured limit by default. Preview JPEG quality defaults to `82`. |
| `AAVIN_NO_BROWSER`, `AAVIN_NO_INFER` | Set to `1` to suppress automatic browser launch or disable inference, respectively. |

See the [server configuration](rust_backend/crates/aavin-server/src/config.rs) for CLI flags and [inference engine](rust_backend/crates/aavin-infer/src/engine.rs) for model and library discovery.

</details>

### Health and recovery

When a tracked crate exits, the server stages the inspection on disk before handing it to the [SQLite journal](rust_backend/crates/aavin-store/src/outbox.rs). The worker saves the available evidence and commits the inspection and totals together. Recovery skips IDs already committed, so retrying a saved exit does not count it twice.

| Check | What to verify |
| --- | --- |
| `/livez` | The process and pipeline are running. |
| `/readyz` or `/healthz` | For CCTV, look for `LIVE`, advancing frame IDs, `inference_ready=true` and a provider of `TensorRtFp16` or `Cuda`. |
| `/healthz` | Check `persistence_ok`, `journal_paused` and `pending_inspections` separately. Video can continue while logging is paused. |
| `/metrics` | Prometheus metrics require operator authentication. |

The [cutover verifier](scripts/backup_and_cutover.sh) checks two health samples six seconds apart by default. Run `./scripts/backup_and_cutover.sh --verify rust` for CCTV. Set `AAVIN_VERIFY_SOURCE_KIND=video` only for an explicit recorded-video test.

> [!WARNING]
> If logging pauses, persistence fails or the queue reaches 128 inspections, have the operator stop the conveyor under the site procedure. Record the last confirmed crate ID and time. Preserve outstanding work and reconcile the gap before resuming.

- **One writer per data directory.** The server holds an exclusive `flock` on `.aavin_data_dir.lock`. Never remove an active lock.
- **Before backup or rollback**, stop capture, let pending work drain to zero and stop the service. Keep `aavin_production.db` and `pending_inspections.db` together with their backup manifest. Preserve `admission/`, `unresolved_exits.jsonl`, snapshots and audit logs, including each `audit_counts_v1.db`.
- **After an interrupted restore**, follow the [recovery procedure](RELEASE.md#recovery-and-recording) and use `./scripts/backup_and_cutover.sh --recover-swap` against the affected directory before restarting. Leave unfinished admission files in place for startup recovery.

## Model and dataset

The [RF-DETR Nano V3 model](AAVIN_TRAINED_MODEL_CORE/README.md) accepts 544 × 544 RGB images. The [tensor specification and evaluation record](AAVIN_TRAINED_MODEL_CORE/metadata/model_metadata.json) describe seven foreground classes and a background slot. The [published YOLO split](https://huggingface.co/datasets/sanjithkarthik/aavin-detr-nano-544-dataset/blob/35677ec42095efa2098ff8d3d16d39fae4d5627e/dataset_stats.json) contains **826 training**, **157 validation** and **158 test** images.

| Detection metric | V3 test result |
| :--- | ---: |
| mAP@50 | **89.26%** |
| mAP@50–95 | **65.34%** |
| mAP@75 | 69.37% |
| Precision | 86.37% |
| Recall | 86.62% |
| F1 | 86.31% |

These figures measure detection on held-out images. Use the [hardware workflow](.github/workflows/gpu-hardware-tests.yml) to validate conveyor tracking, inference parity and storage on the target machine.

<details>
<summary><strong>Train, evaluate and export a checkpoint</strong></summary>

Run `./install_dependencies.sh` in GPU mode first. Training requires CUDA. Download the [dataset](https://huggingface.co/datasets/sanjithkarthik/aavin-detr-nano-544-dataset) into a fresh `dataset/` directory. Check `data.yaml` against the [class map](AAVIN_TRAINED_MODEL_CORE/metadata/class_labels.yaml).

```bash
uvx --from huggingface_hub hf download sanjithkarthik/aavin-detr-nano-544-dataset \
  --repo-type dataset --revision 35677ec42095efa2098ff8d3d16d39fae4d5627e \
  --local-dir dataset
```

The V2 training script writes a new run under `runs/rfdetr_nano_v2/`. Choose a fresh `--output-dir` or use `--resume PATH` for an existing run.

```bash
./.venv_linux/bin/python scripts/train_rfdetr_nano_v2.py --epochs 30 --batch-size 8

./.venv_linux/bin/python scripts/evaluate_rfdetr.py \
  --checkpoint runs/rfdetr_nano_v2/checkpoint_best_total.pth --split test

./.venv_linux/bin/python scripts/export_rfdetr.py \
  --checkpoint runs/rfdetr_nano_v2/checkpoint_best_total.pth \
  --output-dir runs/rfdetr_nano_v2/exported_onnx --opset 17 --size 544
```

Evaluation accepts `val`, `test` or `all`. Evaluation and export try the sibling `checkpoint_best_ema.pth` if the requested checkpoint is missing. Record the file actually loaded. The dynamic graph for batched inference is a separate artifact.

</details>

## Troubleshooting

| Symptom | First check |
| --- | --- |
| Dashboard does not open on localhost | Check the selected port and `AAVIN_USE_SOCKET`. The site template enables socket mode. Try the [isolated simulation](#start-an-isolated-simulation). |
| Server binary or page missing | [Rebuild both components](#build-both-pages-and-the-server). The launcher cannot compile Rust. |
| Sample works but live inference is unavailable | Check `AAVIN_MODEL_PATH`, GPU drivers and `AAVIN_ORT_LIB`. The CPU inspector and Rust server use different default model paths. |
| Webcam preview fails | Check access to `/dev/video*`, a graphical display and the desktop OpenCV profile. Headless OpenCV supports image inspection. |
| Data directory is busy | Identify the owning service. Give the test process a fresh directory and leave the live lock untouched. |

**Keep [system_doctor.sh](system_doctor.sh) off a running line.** It can install packages, copy weights and forcibly stop the process on port 5000 if its prompt times out after five seconds.

## Development

The [engineering guide](docs/ENGINEERING_MAINTAINER_GUIDE.md) maps the path from camera frames to audit records and documents the HTTP API.

| Area | Entry points |
| --- | --- |
| Capture and inference | [GStreamer and NVDEC](rust_backend/crates/aavin-video) · [ONNX Runtime and CUDA](rust_backend/crates/aavin-infer) |
| Inspection | [Tracking and gate logic](rust_backend/crates/aavin-track) · [Capacity and verdicts](rust_backend/crates/aavin-core) |
| Persistence and serving | [SQLite and journal](rust_backend/crates/aavin-store) · [Axum server](rust_backend/crates/aavin-server) · [React dashboard](web_dashboard/frontend) |
| Verification | [Python tests](tests) · [Replay benchmarks](rust_backend/crates/aavin-bench) · [Software CI](.github/workflows/ci.yml) |

Follow [CONTRIBUTING.md](CONTRIBUTING.md) for prerequisites and individual checks. Run `./scripts/verify_release_readiness.sh` for the local software checks. For CUDA, TensorRT, ONNX inference, NVDEC, RTSP or 5 MP pipeline changes, also run [hardware validation](RELEASE.md#mandatory-release-gates) on the GPU runner or use `./scripts/verify_release_readiness.sh --with-gpu` on a qualified workstation.

<details>
<summary><strong>Replay a tracking regression</strong></summary>

Use FFmpeg and the two approved clips to check tracking and crate decisions independently of GPU inference. In a test checkout, put `conveyor_inspection_demo.mp4` and `part001_170914_00000.mkv` in `web_dashboard/uploads/`. The [replay fixture](rust_backend/fixtures/video_replay_oracle.json) supplies the recorded detections and expected outcomes.

```bash
cargo run --manifest-path rust_backend/Cargo.toml --release --locked -p aavin-bench -- replay
```

Expect `outcome_exact=120/120` for the demo and `90/90` for the 5 MP clip. Use the [hardware workflow](.github/workflows/gpu-hardware-tests.yml) for strict inference comparisons in both sequential and batched modes.

</details>

---

**Internal use only.** The [proprietary licence](LICENSE) covers authorised deployment and maintenance for Aavin and the Department of Dairy Development, Government of Tamil Nadu. Model weights and datasets have separate terms. Report security issues [privately](SECURITY.md#reporting-a-vulnerability).
