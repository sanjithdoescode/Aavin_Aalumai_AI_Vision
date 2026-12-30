<p align="left">
  <img src="Aavin_dairy_logo.svg" alt="Aavin Logo" height="64" />
</p>

# Aavin Vision AI

Real-time milk packet and crate inspection system built for the Tamil Nadu Co-operative Milk Producers' Federation Limited (AAVIN).

It uses a fine-tuned **RF-DETR Nano** (544x544) object detector to classify milk packets and plastic crates on a conveyor line, enforce 12-liter crate capacity rules, flag shortages/overfills/mismatches, and record dispatch audits through a web dashboard and overhead kiosk display.

### Project Resources

| Resource | Location |
| :--- | :--- |
| **Source Code (GitHub)** | [sanjithdoescode/Aavin_Aalumai_AI_Vision](https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision) |
| **Trained Model Weights (Hugging Face)** | [sanjithkarthik/aavin-detr-nano-544](https://huggingface.co/sanjithkarthik/aavin-detr-nano-544) |
| **Dataset (Hugging Face)** | [sanjithkarthik/aavin-detr-nano-544-dataset](https://huggingface.co/datasets/sanjithkarthik/aavin-detr-nano-544-dataset) |

### Tech Stack

<p align="left">
  <img src="https://cdn.simpleicons.org/rust/CE422B" alt="Rust" title="Rust" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.jsdelivr.net/gh/devicons/devicon@latest/icons/python/python-original.svg" alt="Python" title="Python" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.jsdelivr.net/gh/devicons/devicon@latest/icons/pytorch/pytorch-original.svg" alt="PyTorch" title="PyTorch" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.simpleicons.org/onnx/005CED" alt="ONNX Runtime" title="ONNX Runtime" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.simpleicons.org/nvidia/76B900" alt="NVIDIA CUDA / TensorRT" title="NVIDIA CUDA / TensorRT" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.jsdelivr.net/gh/devicons/devicon@latest/icons/opencv/opencv-original.svg" alt="OpenCV" title="OpenCV" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.simpleicons.org/gstreamer/2C6EB5" alt="GStreamer" title="GStreamer" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.jsdelivr.net/gh/devicons/devicon@latest/icons/typescript/typescript-original.svg" alt="TypeScript" title="TypeScript" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.jsdelivr.net/gh/devicons/devicon@latest/icons/react/react-original.svg" alt="React" title="React" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.jsdelivr.net/gh/devicons/devicon@latest/icons/vitejs/vitejs-original.svg" alt="Vite" title="Vite" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.jsdelivr.net/gh/devicons/devicon@latest/icons/tailwindcss/tailwindcss-original.svg" alt="Tailwind CSS" title="Tailwind CSS" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.simpleicons.org/rust/000000" alt="Rust" title="Rust" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.jsdelivr.net/gh/devicons/devicon@latest/icons/sqlite/sqlite-original.svg" alt="SQLite" title="SQLite" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.simpleicons.org/huggingface/FFD21E" alt="Hugging Face" title="Hugging Face" height="32" />&nbsp;&nbsp;
  <img src="https://cdn.jsdelivr.net/gh/devicons/devicon@latest/icons/linux/linux-original.svg" alt="Linux" title="Linux" height="32" />
</p>

## Table of Contents

1. [Model & Weights](#model--weights)
2. [Dataset](#dataset)
3. [Class Definitions & 12L Crate Rules](#class-definitions--12l-crate-rules)
4. [Dependencies & Requirements](#dependencies--requirements)
5. [Setup Instructions (Linux)](#setup-instructions-linux)
6. [Setup Instructions (Windows)](#setup-instructions-windows)
7. [Running the Application](#running-the-application)
8. [Configuration & Environment Variables](#configuration--environment-variables)
9. [Training, Evaluation & Export](#training-evaluation--export)
10. [Repository Layout](#repository-layout)
11. [Hardware Requirements & Benchmarking](#hardware-requirements--benchmarking)
12. [Troubleshooting](#troubleshooting)
13. [License & Compliance](#license--compliance)

---

## Model & Weights

Trained weights (`.onnx`, `.pth`) are not committed to Git. The production model (`Aavin_RFDETR_Nano_544_CCTV_V3`) is hosted on Hugging Face:

- **Repository:** [sanjithkarthik/aavin-detr-nano-544](https://huggingface.co/sanjithkarthik/aavin-detr-nano-544)
- **Architecture:** RF-DETR Nano (DINOv2 backbone, multi-scale deformable attention, DETR decoder)
- **Input:** `input.1` — `[1, 3, 544, 544]` (`float32`, NCHW, RGB scaled `[0.0, 1.0]`, ImageNet mean/std normalized)
- **Outputs:**
  - `dets` — `[1, 300, 4]` (normalized `[cx, cy, w, h]`)
  - `labels` — `[1, 300, 8]` (logits for 7 classes plus background at index `7`)

### Published Artifacts

| File | Format | Size | Purpose |
| :--- | :--- | :---: | :--- |
| `model/rfdetr-nano-544.onnx` | ONNX (Opset 17) | ~109 MB | CPU, CUDA, TensorRT, or DirectML inference |
| `model/checkpoint_best_total.pth` | PyTorch `.pth` | ~117 MB | PyTorch GPU inference and fine-tuning |
| `model/checkpoint_best_ema.pth` | PyTorch `.pth` | ~117 MB | Exponential Moving Average weights |
| `metadata/model_metadata.json` | JSON | ~3.4 KB | Tensor shapes, SKU pricing, V3 benchmarks |
| `metadata/class_labels.yaml` | YAML | ~1 KB | Class index mapping and 12L crate rules |

### V3 Evaluation Benchmarks (158-Image Unseen Test Split)

| Metric | Score |
| :--- | :---: |
| mAP @ 50 | 89.26% (`0.8926`) |
| mAP @ 50:95 | 65.34% (`0.6534`) |
| mAP @ 75 | 69.37% (`0.6937`) |
| Precision / Recall / F1 | 86.37% / 86.62% / 86.31% |
| Crate Exact Frame Rate | 97.32% (0 empty false positives) |
| ONNX DirectML Latency | 20.57 ms (~48.6 FPS) |

---

## Dataset

The annotated milk packet and crate dataset is hosted on Hugging Face:

- **Repository:** [sanjithkarthik/aavin-detr-nano-544-dataset](https://huggingface.co/datasets/sanjithkarthik/aavin-detr-nano-544-dataset)
- **Format:** YOLO detection format (`images/` + `labels/` splits with `data.yaml`)
- **Classes:** 7 (matching the model class table below)
- **Local split counts (`dataset/`):**
  - `train`: 1,371 images
  - `valid`: 103 images
  - `test`: 53 images
- **License (upstream export):** CC BY 4.0

### Downloading the Dataset

Required only for training, fine-tuning, or evaluation (not needed to run inference with the pre-trained model):

```bash
pip install -U huggingface_hub
hf download sanjithkarthik/aavin-detr-nano-544-dataset \
    --repo-type dataset \
    --local-dir ./dataset
```

---

## Class Definitions & 12L Crate Rules

| Class ID | Model Label | Commercial Name | Volume | MRP | 12L Standard Crate Capacity |
| :---: | :--- | :--- | :---: | :---: | :---: |
| 0 | `Blue_Crater` | Blue Plastic Crate (Outer Box) | — | — | 1 Container Unit |
| 1 | `Orange_Crater` | Orange Plastic Crate (Outer Box) | — | — | 1 Container Unit |
| 2 | `Purple_Packet` | Blue (Standard Toned Milk) | 500 ml | Rs. 22 | 24 packets (12.0 L) |
| 3 | `Purple_Packet_200` | Blue (Standard Toned Milk) | 200 ml | Rs. 10 | 60 packets (12.0 L) |
| 4 | `Red_Packet` | Red (Full Cream Milk 1L) | 1000 ml | Rs. 68 | 12 packets (12.0 L) |
| 5 | `Red_Packet_500` | Red (Full Cream Milk 500ml) | 500 ml | Rs. 34 | 24 packets (12.0 L) |
| 6 | `Yellow_Packet` | Gold (Rich Special Milk) | 500 ml | Rs. 28 | 24 packets (12.0 L) |

Each crate passing through the virtual conveyor gate is evaluated against these rules and marked `PASS`, `SHORTAGE`, `OVERFILLED`, or `MISMATCH`.

---

## Dependencies & Requirements

### System Prerequisites

- **OS:** Ubuntu 20.04 / 22.04 / 24.04 LTS (primary production target) or Windows 10/11
- **Python:** 3.11 (managed automatically on Linux via `uv` in `./install_dependencies.sh`)
- **Node.js & npm:** Required to build the React + Vite frontend (`web_dashboard/frontend/`)
- **Dashboard backend** requires a Rust `aavin-server` executable (`rust_backend/`). Build from the locked Rust 2024 workspace or supply a compatible executable with `AAVIN_RUST_BIN`. There is no Python/Flask fallback (`--python` and `--dev` are rejected by `launch_dashboard.sh`). Standalone Python utilities run separately.
- **NVIDIA GPU (optional, recommended):** CUDA-capable GPU with current drivers for real-time FP16/TensorRT inference. Rust inference requires CUDA; for UI/API testing without GPU inference, pass `--no-infer` (or set `AAVIN_NO_INFER=1`). CPU-only ONNX Runtime is available only through standalone Python utilities (`scripts/aavin_inspector.py`, `AAVIN_TRAINED_MODEL_CORE/minimal_inference_example/run_inference_standalone.py`), not as a dashboard backend fallback.
- **System libraries (Linux):**
  - OpenCV / GUI: `libgl1`, `libglib2.0-0`, `libsm6`, `libxext6`, `libxrender-dev`
  - Rust backend build & runtime: `pkg-config`, GStreamer development/plugin libraries (`libgstreamer1.0-dev`, `libgstreamer-plugins-base1.0-dev`, `gstreamer1.0-plugins-{base,good,bad}`, `gstreamer1.0-libav`), `libturbojpeg0-dev` (`libturbojpeg >= 3.0`), `fonts-dejavu-core`, and `ffmpeg`
  - The Linux recorder requires the system Python interpreter with Debian packages `python3-gi` and `gir1.2-gstreamer-1.0`.
  - Utilities: `curl` (or `wget`) for installing `uv`

### Python Packages

Installed by `./install_dependencies.sh` into `.venv_linux/` for offline evaluation, training, ONNX export, standalone inspection, and CUDA/TensorRT runtime libraries:

- `torch`, `torchvision` (CUDA `cu130` index for GPU mode, or CPU index for CPU mode)
- `onnxruntime-gpu` (GPU mode) or `onnxruntime` (CPU mode)
- `rfdetr`
- `opencv-python-headless>=4.8.0`
- `pillow>=13.0.0`
- `numpy>=1.24.0,<2.0.0`
- `scipy>=1.11.0`, `supervision>=0.34.2`
- `huggingface_hub` (for downloading the model and dataset)

### Rust Backend Crates

Key workspace dependencies in `rust_backend/Cargo.toml` (edition 2024):

- Web & async runtime: `axum 0.8`, `tokio 1`, `tower-http 0.6`, `futures-util 0.3`
- Inference & GPU: `ort 2.0.0-rc.15` (CUDA + TensorRT, dynamic loading), `cudarc 0.19` (`cuda-13000`), `nvml-wrapper 0.11`
- Video & imaging: `gstreamer 0.25`, `gstreamer-app 0.25`, `gstreamer-video 0.25`, `turbojpeg 1.6`, `fast_image_resize 5`, `image 0.25`, `imageproc 0.25`
- Tracking & storage: `nalgebra 0.33`, `rusqlite 0.32` (bundled SQLite), `csv 1`, `serde 1`, `serde_json 1`

### Frontend Packages

Key packages in `web_dashboard/frontend/package.json`:

- `react 19`, `react-dom 19`
- `typescript 7`
- `vite 8`, `@vitejs/plugin-react`
- `tailwindcss 4`, `@tailwindcss/vite`
- `@radix-ui/*`, `lucide-react`, `motion`, `sonner`

---

## Setup Instructions (Linux)

### 1. Clone the repository

```bash
git clone https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision.git
cd Aavin_Aalumai_AI_Vision
chmod +x *.sh scripts/*.sh
```

### 2. Download the model weights (and optional dataset)

Download the published model artifacts from Hugging Face into `AAVIN_TRAINED_MODEL_CORE/`:

```bash
pip install -U huggingface_hub
hf download sanjithkarthik/aavin-detr-nano-544 --local-dir ./AAVIN_TRAINED_MODEL_CORE
```

The Python scripts automatically find weights in `AAVIN_TRAINED_MODEL_CORE/model/`.

The Rust backend looks for `model/rfdetr-nano-544.onnx` by default. Symlink or copy the ONNX file into `model/` (or set `AAVIN_MODEL_PATH`):

```bash
mkdir -p model
ln -s "$(pwd)/AAVIN_TRAINED_MODEL_CORE/model/rfdetr-nano-544.onnx" model/rfdetr-nano-544.onnx
```

Direct download URLs:
- ONNX: `https://huggingface.co/sanjithkarthik/aavin-detr-nano-544/resolve/main/model/rfdetr-nano-544.onnx`
- PyTorch: `https://huggingface.co/sanjithkarthik/aavin-detr-nano-544/resolve/main/model/checkpoint_best_total.pth`

If you plan to train or evaluate the model, also download the dataset:

```bash
hf download sanjithkarthik/aavin-detr-nano-544-dataset \
    --repo-type dataset \
    --local-dir ./dataset
```

### 3. Install Python dependencies

Run the automated installer. It creates `.venv_linux/` with Python 3.11 (via `uv`), detects NVIDIA GPUs, installs PyTorch (CUDA or CPU), ONNX Runtime, headless OpenCV, and `rfdetr`, and runs a quick self-test.

```bash
./install_dependencies.sh
```

Pass `--auto` to skip the interactive hardware mode prompt.

### 4. Build the web frontend

```bash
cd web_dashboard/frontend
npm ci
npm run build
cd ../..
```

This outputs the production bundle to `web_dashboard/frontend/dist/`, serving both `/` (operator dashboard) and `/monitor` (overhead kiosk). For active frontend development, run `npm run dev` alongside the backend on port `5000`.

### 5. Build or provision the Rust dashboard backend

Building (or provisioning) `aavin-server` is mandatory; `./launch_dashboard.sh` does not fall back to Python/Flask. Build from the repository root with:

```bash
cargo build --manifest-path rust_backend/Cargo.toml --locked --release --bin aavin-server
```

The launcher defaults to `rust_backend/target/release/aavin-server` (override with `AAVIN_RUST_BIN`) and rebuilds `web_dashboard/frontend/dist/` automatically if missing or stale when `npm` is installed. If either frontend page (`index.html`, `monitor.html`) is absent and `npm` is unavailable, build both with the npm commands above. Python dependencies support standalone tools, training/export, and inference libraries only.

Rust uses the selected target’s portable baseline from either directory. For local profiling only, opt into `RUSTFLAGS="-C target-cpu=native"`. Clear that setting before building deployment artifacts.

### 6. Run diagnostics (optional)

```bash
./system_doctor.sh
```

### 7. Start the dashboard

```bash
./launch_dashboard.sh
```

Open:
- **Operator Dashboard:** `http://localhost:5000`
- **Overhead Kiosk View:** `http://localhost:5000/monitor`

---

## Setup Instructions (Windows)

The production web dashboard (`launch_dashboard.sh` / `aavin-server`) targets Ubuntu/Linux; Windows does not include `install_dependencies.bat` or a dashboard server launcher. Supported Windows workflows are **standalone Python/ONNX inspection** (`launch_webcam_test.bat`, `launch_webcam_test.ps1`, `scripts/aavin_inspector.py`, and `AAVIN_TRAINED_MODEL_CORE/minimal_inference_example/run_inference_standalone.py`) and optional frontend UI development:

1. Clone the repository and download the weights:

   ```bat
   git clone https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision.git
   cd Aavin_Aalumai_AI_Vision
   pip install -U huggingface_hub
   hf download sanjithkarthik/aavin-detr-nano-544 --local-dir .\AAVIN_TRAINED_MODEL_CORE
   ```

2. Create a Python 3.11 virtual environment and install dependencies:

   ```bat
   py -3.11 -m venv .venv
   .venv\Scripts\activate
   pip install --upgrade pip
   pip install torch torchvision opencv-python pillow "numpy<2.0" onnxruntime rfdetr
   ```

   For NVIDIA GPU acceleration, install the CUDA-enabled PyTorch wheel and `onnxruntime-gpu` instead of the CPU packages.

3. (Optional) Build or test the React frontend UI (if Node.js is installed):

   ```bat
   cd web_dashboard\frontend
   npm ci
   npm run build
   cd ..\..
   ```

---

## Running the Application

### 1. Web Dashboard

On Linux:

```bash
# Builds web_dashboard/frontend/dist automatically if missing or stale and launches aavin-server
./launch_dashboard.sh

# Launch without CUDA inference for UI/API verification
./launch_dashboard.sh --no-infer
```

(`--python` and `--dev` are retired and rejected; Rust `aavin-server` is the sole dashboard backend.)

Features:
- Live video feed with crate isolation zones, confidence scores, and conveyor gate state.
- On-the-fly camera source switching (RTSP CCTV, USB/UVC webcams, uploaded MP4 files).
- Vehicle number and milk booth route dispatch assignment.
- Shift audit log with pass/fail verdicts, snapshot previews, and CSV export.

### 2. Live Webcam & CCTV RTSP Tester

Lightweight OpenCV desktop utility for quick camera or sample image checks:

- Linux: `./launch_webcam_test.sh`
- Windows: `launch_webcam_test.bat` or `launch_webcam_test.ps1`. Both use PowerShell and the project’s `.venv` interpreter.
- Linux live preview requires a display. Run `AAVIN_OPENCV_PROFILE=desktop ./install_dependencies.sh` to create `.venv_desktop` before using `launch_webcam_test.sh`. Use image or directory inputs in the headless environment.

Keyboard controls:

| Key | Action |
| :---: | :--- |
| `q` or `ESC` | Exit inspection window |
| `s` | Save full-resolution snapshot and log to CSV |
| `c` | Switch active camera source |
| `+` / `-` | Adjust confidence threshold (`0.1` to `0.9`) |

### 3. Standalone Minimal ONNX Inference

Run inference without PyTorch or CUDA:

```bash
pip install onnxruntime opencv-python numpy pillow
python AAVIN_TRAINED_MODEL_CORE/minimal_inference_example/run_inference_standalone.py
```

Or inspect a specific image/video with `scripts/aavin_inspector.py`:

```bash
python scripts/aavin_inspector.py \
    --model AAVIN_TRAINED_MODEL_CORE/model/rfdetr-nano-544.onnx \
    --source AAVIN_TRAINED_MODEL_CORE/minimal_inference_example/sample_crate.jpg \
    --conf 0.50
```

### 4. Systemd Service & TLS Reverse Proxy (Linux Production)

`aavin-vision.service` provides a template systemd unit that runs `launch_dashboard.sh` in Unix socket mode (`/run/aavin-vision/gunicorn.sock`). Reference reverse-proxy configs for TLS termination (preserving `Host`, emitting HSTS, and setting `AAVIN_COOKIE_SECURE=1`) live in `deploy/nginx-aavin-vision.conf` and `deploy/Caddyfile`. Update `User`, `Group`, `WorkingDirectory`, `ExecStart`, and `AAVIN_DATA_DIR` to match your host before installing:

```bash
sudo cp aavin-vision.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now aavin-vision.service
```

---

## Inspection recovery and release checks

Run one backend per data directory. Rust and Python share the inspection journal
`pending_inspections.db` alongside the production database. Keep the two databases
together across upgrades and rollbacks. For a consistent pair, take the SQLite
online backups while the conveyor is idle and pending inspections are zero.

The tracker releases an automatic exit after the journal stores its original
time, shift, ID and available BGR evidence. A worker saves the JPEG pair, then
commits the crate, totals, booth and alert in one SQLite transaction. Replaying
a committed ID skips the count. Shift reset requires an empty journal. Check
`pending_inspections` and `persistence_ok` on `/healthz`. If storage is unavailable
or 128 records accumulate, stop the conveyor and restore storage. Tracking pauses
when a new exit cannot be journaled. A camera can keep moving while tracking is
paused. An exit still in memory at shutdown cannot be recovered.

Build the frontend and server together. The manual inspection control needs the
server's `inspection_ready` field. Login throttling uses transport peers, so clients
behind one proxy or Unix socket share a bucket. The cutover script expects live CCTV
by default. Set `AAVIN_VERIFY_SOURCE_KIND=video` for an explicit recorded-video test.
It checks two health samples six seconds apart for advancing source frames.

From `rust_backend`, run `cargo run --release -p aavin-bench -- replay` for the
recorded Python detection gate with FFmpeg and the two reference clips. Use
`all --strict` to additionally require frame-level inference parity on GPU.
The regular GPU run reports frame differences and fails on changed logged crates.

## Configuration & Environment Variables

### Rust backend (`aavin-server`)

| Variable | Default | Description |
| :--- | :--- | :--- |
| `AAVIN_BACKEND` | `rust` | Used by `launch_dashboard.sh` (only `rust` is supported) |
| `AAVIN_PROJECT_ROOT` | Auto-detected | Repository root path |
| `AAVIN_DATA_DIR` | `web_dashboard/` | Directory for SQLite DB (`aavin_production.db`), snapshots, uploads, logs |
| `AAVIN_FRONTEND_DIST` | `web_dashboard/frontend/dist` | Built frontend directory |
| `AAVIN_MODEL_PATH` | `model/rfdetr-nano-544.onnx` | Path to ONNX model |
| `AAVIN_TRT_CACHE` | `model/trt_cache` | TensorRT engine cache directory |
| `AAVIN_ORT_LIB` | `.venv_linux/.../libonnxruntime.so.1.31.0` | Path to `libonnxruntime` shared library |
| `AAVIN_HOST` | `127.0.0.1` | Bind host |
| `AAVIN_PORT` | `5000` | HTTP port |
| `AAVIN_USE_SOCKET` | `0` | Set `1` to listen on a Unix domain socket |
| `AAVIN_SOCKET_PATH` | `/run/aavin-vision/gunicorn.sock` (or `<data_dir>/aavin_vision.sock`) | Unix socket path |
| `AAVIN_CAMERA_SOURCE` | `cctv` (in launcher) / `-1` (binary default) | Initial camera source (`cctv`, webcam index, or path) |
| `AAVIN_NO_BROWSER` | `0` | Set `1` to skip auto-opening the browser on launch |
| `AAVIN_NO_INFER` | `0` | Set `1` to disable inference (UI/API testing) |
| `AAVIN_BATCHED_TTA` | Auto | Uses the resolved dynamic ONNX file when present. Set `0` to disable or `1` to request batching. CLI `--batched-tta` and `--no-batched-tta` override the environment. |
| `AAVIN_DYN_PASS2_ONNX` | `model/dyn_test/rfdetr-nano-544-dyn.onnx` | Dynamic Pass-2 model. Use `aavin-bench --json-report PATH` to record requested and actual mode and active model hashes. |
| `AAVIN_CUDA_DEVICE_ID` | `0` | Only logical device zero is supported. Avoid CUDA ordinal remapping. GPU telemetry is unknown when NVML cannot unambiguously identify a single device. |
| `AAVIN_MAX_FPS` | Unset | Positive, finite capture-loop limit. Real inputs are polled at up to the selected rate (0.1–1000 Hz). Decoder ingestion runs independently. Simulation is paced at 1–60 Hz. |
| `AAVIN_JPEG_QUALITY` | `82` | Preview JPEG quality |
| `AAVIN_COOKIE_SECURE` | `0` | Set `1` behind HTTPS/TLS reverse proxy (`deploy/nginx-aavin-vision.conf` or `deploy/Caddyfile`) |
| `AAVIN_KIOSK_PUBLIC_READS` | Auto (`1` on loopback TCP, `0` on Unix socket or non-loopback host) | Set `1` only to opt in to unauthenticated kiosk reads (`/api/stats`, `/api/crates`, `/api/alerts`, `/api/v1/stream`, `/video_feed`) on non-loopback/socket listeners |

CLI flags accepted by `aavin-server`: `--host`, `--port`, `--socket [path]`, `--source`, `--no-infer`, `--batched-tta`, `--no-batched-tta`, `--max-fps`.

Operational endpoints: `/livez`, `/readyz`, `/healthz`, and Prometheus `/metrics` (operator-authenticated).

---

## Training, Evaluation & Export

Ensure the dataset is downloaded into `dataset/` before running training or evaluation.

### Train RF-DETR Nano V2

```bash
./.venv_linux/bin/python scripts/train_rfdetr_nano_v2.py \
    --epochs 30 \
    --batch-size 8
```

The script configures the Nano model and requires CUDA. Checkpoints and metrics are written to `runs/rfdetr_nano_v2/`. Supply `--resume PATH` for an existing run.

### Evaluate on Test Split

Evaluation uses the project’s `dataset/` YOLO directory. Choose `--split test`, `val` or `all`. If the selected checkpoint is absent the evaluator tries the sibling `checkpoint_best_ema.pth`.

```bash
./.venv_linux/bin/python scripts/evaluate_rfdetr.py \
    --checkpoint runs/rfdetr_nano_v2/checkpoint_best_total.pth \
    --split test
```

### Export Checkpoint to ONNX

```bash
./.venv_linux/bin/python scripts/export_rfdetr.py \
    --checkpoint runs/rfdetr_nano_v2/checkpoint_best_total.pth \
    --output-dir runs/rfdetr_nano_v2/exported_onnx \
    --opset 17 \
    --size 544
```

---

## Repository Layout

```text
Aavin-RFDETR/
├── rust_backend/                  # Default production backend (Rust / Axum / ORT / GStreamer)
│   ├── Cargo.toml                 # Workspace definition
│   └── crates/                    # aavin-core, aavin-track, aavin-store, aavin-infer,
│                                  # aavin-video, aavin-server, aavin-bench, phase0-spikes
├── web_dashboard/                 # React frontend + SQLite/CSV storage utilities & runtime data
│   ├── db.py                      # SQLite schema, outbox journal, and restore safety
│   ├── shift_logs.py              # Shift audit CSV hierarchy and reconciliation
│   └── frontend/                  # React + Vite + TypeScript dashboard and /monitor UI (dist/ built automatically)
├── deploy/                        # Production TLS reverse-proxy examples (Nginx, Caddy)
├── scripts/                       # Training, evaluation, export, inspection, cutover tools
│   ├── aavin_inspector.py         # Standalone OpenCV/ONNX inspector
│   ├── conveyor_crate_tracker.py  # Tracking, spatial clustering, and gate logic
│   ├── cctv_stream.py             # RTSP capture worker
│   ├── train_rfdetr_nano_v2.py    # RF-DETR training script
│   ├── evaluate_rfdetr.py         # mAP evaluation utility
│   └── export_rfdetr.py           # PyTorch-to-ONNX exporter
├── model/                         # Default ONNX & TensorRT cache path for Rust backend
├── AAVIN_TRAINED_MODEL_CORE/      # Model metadata, standalone example, downloaded weights
│   ├── model/                     # Gitignored; populated via Hugging Face download
│   ├── metadata/                  # model_metadata.json, class_labels.yaml
│   └── minimal_inference_example/ # Minimal standalone ONNX inference script
├── dataset/                       # Annotated dataset (YOLO format; also on Hugging Face)
├── install_dependencies.sh        # Automated Linux Python/ML environment installer
├── launch_dashboard.sh            # Linux dashboard launcher (Rust backend + auto frontend build)
├── launch_webcam_test.sh          # Linux webcam/CCTV interactive test launcher
├── launch_webcam_test.bat         # Windows webcam/CCTV interactive test launcher
├── aavin-vision.service           # Sample systemd unit file
└── system_doctor.sh               # Pre-flight system diagnostics
```

---

## Hardware Requirements & Benchmarking

| Target | Minimum | Recommended | Typical Inference Speed |
| :--- | :--- | :--- | :---: |
| GPU Acceleration | NVIDIA GTX 1060 / 1650 (4 GB VRAM) | NVIDIA RTX 3050 / 3060 / 4060 / 5060 Ti | ~16 ms (60–200 FPS) |
| CPU / Edge PC | Intel Core i3 / AMD Ryzen 3 (8 GB RAM) | Intel Core i5 / AMD Ryzen 5 5500 (16 GB RAM) | ~35–50 ms (20–30 FPS) |

- Default input resolution: `544 x 544` pixels.
- Tested network camera: Hi-Focus `HIPC-T4515-ADLS-I2` over RTSP (`rtsp://192.168.1.2:554`).
- Health endpoint: `/healthz` reports active inference provider, pipeline mode, source/processed FPS, skipped frames, and stage timings; `/metrics` exports Prometheus metrics (operator-authenticated).

---

## Troubleshooting

1. **Run diagnostics:**

   ```bash
   ./system_doctor.sh
   ```

   Checks GPU drivers (`nvidia-smi`), CUDA/cuDNN visibility, Python virtual environment, `/dev/video*` devices, RTSP camera reachability, and OpenCV GUI bindings.

2. **OpenCV / GUI library errors (`libGL.so.1` or `libgthread`):**

   ```bash
   sudo apt update
   sudo apt install -y libgl1 libglib2.0-0 libsm6 libxext6 libxrender-dev
   ```

3. **Webcam permission denied:**

   ```bash
   sudo usermod -aG video "$USER"
   # Log out and log back in for the group change to take effect
   ```

4. **Rust backend fails to launch (`aavin-server` missing):**

   Verify `rust_backend/target/release/aavin-server` (or `AAVIN_RUST_BIN`) exists and is executable. If not, build it from the repository root with:

   ```bash
   cargo build --manifest-path rust_backend/Cargo.toml --locked --release --bin aavin-server
   ```

---

## License & Compliance

Developed for internal deployment across Aavin milk processing dairies and packing plants under the authority of the Department of Dairy Development, Government of Tamil Nadu.
