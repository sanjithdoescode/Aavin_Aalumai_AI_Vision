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
  <img src="https://cdn.simpleicons.org/flask/3BABC3" alt="Flask" title="Flask" height="32" />&nbsp;&nbsp;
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
- **Rust toolchain (optional, recommended on Linux):** Rust edition 2024 (`cargo`, `rustc`) to compile `aavin-server` (`rust_backend/`). Without it, `launch_dashboard.sh` falls back to the legacy Python Gunicorn server.
- **NVIDIA GPU (optional, recommended):** CUDA-capable GPU with current drivers for real-time FP16/TensorRT inference. Rust inference requires CUDA. CPU-only ONNX Runtime is available through the Python backend.
- **System libraries (Linux):**
  - OpenCV / GUI: `libgl1`, `libglib2.0-0`, `libsm6`, `libxext6`, `libxrender-dev`
  - Rust backend build: `pkg-config`, GStreamer development libraries (`gstreamer`, `gstreamer-app`, `gstreamer-video`), and `turbojpeg` development libraries
  - The Linux recorder and Python CCTV worker use the system Python interpreter with Debian packages `python3-gi` and `gir1.2-gstreamer-1.0`.
  - Utilities: `curl` (or `wget`) for installing `uv`

### Python Packages

Installed by `./install_dependencies.sh` into `.venv_linux/`:

- `torch`, `torchvision` (CUDA `cu130` index for GPU mode, or CPU index for CPU mode)
- `onnxruntime-gpu` (GPU mode) or `onnxruntime` (CPU mode)
- `rfdetr`
- `flask>=3.0.0`
- `gunicorn>=21.0.0`
- `opencv-python>=4.8.0`
- `pillow>=10.0.0`
- `numpy>=1.24.0,<2.0.0`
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

Run the automated installer. It creates `.venv_linux/` with Python 3.11 (via `uv`), detects NVIDIA GPUs, installs PyTorch (CUDA or CPU), ONNX Runtime, OpenCV, Flask, Gunicorn, and `rfdetr`, and runs a quick self-test.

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

### 5. Build the Rust backend (recommended)

`launch_dashboard.sh` uses the compiled Rust binary (`rust_backend/target/release/aavin-server`) by default when present:

```bash
cd rust_backend
cargo build --release --bin aavin-server
cd ..
```

Note: `rust_backend/.cargo/config.toml` sets `target-cpu=native`, so build on the target machine (or override `RUSTFLAGS` when cross-compiling). If you skip this step, `launch_dashboard.sh` automatically falls back to the legacy Python Gunicorn server.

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

The repository root does not include an automated `install_dependencies.bat`. To run on Windows 10/11:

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
   pip install torch torchvision flask gunicorn opencv-python pillow numpy<2.0 onnxruntime rfdetr
   ```

   For NVIDIA GPU acceleration, install the CUDA-enabled PyTorch wheel and `onnxruntime-gpu` instead of the CPU packages.

3. Build the frontend (if Node.js is installed):

   ```bat
   cd web_dashboard\frontend
   npm ci
   npm run build
   cd ..\..
   ```

4. Update the hardcoded path in `launch_dashboard.bat` (currently `D:\Aavin-RFDETR\.venv\Scripts\python.exe`) to match your clone directory, or launch directly:

   ```bat
   .venv\Scripts\python.exe web_dashboard\app.py
   ```

For a self-contained Windows/Linux USB bundle that includes its own `install_dependencies.bat`, see `Aavin_Vision_Portable/`.

---

## Running the Application

### 1. Web Dashboard

On Linux:

```bash
# Default: Rust backend (aavin-server), falls back to Python if binary is missing
./launch_dashboard.sh

# Force legacy Python Gunicorn backend
./launch_dashboard.sh --python

# Launch legacy Flask development server
./launch_dashboard.sh --dev
```

Features:
- Live video feed with crate isolation zones, confidence scores, and conveyor gate state.
- On-the-fly camera source switching (RTSP CCTV, USB/UVC webcams, uploaded MP4 files).
- Vehicle number and milk booth route dispatch assignment.
- Shift audit log with pass/fail verdicts, snapshot previews, and CSV export.

### 2. Live Webcam & CCTV RTSP Tester

Lightweight OpenCV desktop utility for quick camera or sample image checks:

- Linux: `./launch_webcam_test.sh`
- Windows: `launch_webcam_test.bat`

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
    --source aavin_deployment_package/test_samples/sample_purple_crate_40pkts.jpg \
    --conf 0.50
```

### 4. Systemd Service (Linux Production)

`aavin-vision.service` provides a template systemd unit that runs `launch_dashboard.sh` in Unix socket mode (`/run/aavin-vision/gunicorn.sock`). Update `User`, `Group`, `WorkingDirectory`, `ExecStart`, and `AAVIN_DATA_DIR` to match your host before installing:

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
| `AAVIN_BACKEND` | `rust` | Used by `launch_dashboard.sh`: `rust`, `python`, or `dev` |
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
| `AAVIN_BATCHED_TTA` | `0` | Set `1` to enable batched pass-2 dynamic model |
| `AAVIN_MAX_FPS` | Unset | Optional frame rate cap |
| `AAVIN_JPEG_QUALITY` | `82` | Preview JPEG quality |

CLI flags accepted by `aavin-server`: `--host`, `--port`, `--socket [path]`, `--source`, `--no-infer`, `--batched-tta`, `--max-fps`.

### Python backend (legacy / rollback)

- `AAVIN_GPU_PIPELINE`: `legacy` (default), `bound` (reusable GPU buffers and I/O bindings), or `graph` (bound path with CUDA Graph replay).
- `AAVIN_STREAM_WIDTH`, `AAVIN_STREAM_FPS`, `AAVIN_STREAM_QUALITY`: Browser MJPEG preview resolution, FPS (default `30`), and JPEG quality (default `82`).
- `AAVIN_DATA_DIR`, `AAVIN_FRONTEND_DIST`: Override database and frontend build locations for isolated validation.

---

## Training, Evaluation & Export

Ensure the dataset is downloaded into `dataset/` before running training or evaluation.

### Train RF-DETR Nano V2

```bash
./.venv_linux/bin/python scripts/train_rfdetr_nano_v2.py \
    --epochs 30 \
    --batch-size 8 \
    --img-size 544 \
    --device cuda
```

Checkpoints and metrics are written to `runs/rfdetr_nano_v2/`.

### Evaluate on Test Split

```bash
./.venv_linux/bin/python scripts/evaluate_rfdetr.py \
    --checkpoint runs/rfdetr_nano_v2/checkpoint_best_total.pth \
    --data dataset/data.yaml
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
├── web_dashboard/                 # Legacy Python backend, React frontend, runtime data
│   ├── app.py                     # Legacy Flask server & API
│   ├── gunicorn.conf.py           # Legacy Gunicorn config
│   ├── frontend/                  # React + Vite + TypeScript dashboard and /monitor UI
│   ├── templates/                 # Legacy HTML templates
│   └── static/                    # Static assets
├── scripts/                       # Training, evaluation, export, inspection, cutover tools
│   ├── aavin_inspector.py         # Standalone OpenCV/ONNX inspector
│   ├── conveyor_crate_tracker.py  # Tracking, spatial clustering, and gate logic
│   ├── cctv_stream.py             # RTSP capture worker
│   ├── benchmark_gpu_replay.py    # GPU replay benchmark script
│   ├── train_rfdetr_nano_v2.py    # RF-DETR training script
│   ├── evaluate_rfdetr.py         # mAP evaluation utility
│   └── export_rfdetr.py           # PyTorch-to-ONNX exporter
├── model/                         # Default ONNX & TensorRT cache path for Rust backend
├── AAVIN_TRAINED_MODEL_CORE/      # Model metadata, standalone example, downloaded weights
│   ├── model/                     # Gitignored; populated via Hugging Face download
│   ├── metadata/                  # model_metadata.json, class_labels.yaml
│   └── minimal_inference_example/ # Minimal standalone ONNX inference script
├── dataset/                       # Annotated dataset (YOLO format; also on Hugging Face)
├── aavin_deployment_package/      # Packaged deployment utilities and test samples
├── Aavin_Vision_Portable/         # Self-contained portable distribution (~230 MB)
├── install_dependencies.sh        # Automated Linux Python/ML environment installer
├── launch_dashboard.sh            # Linux dashboard launcher (Rust default, Python fallback)
├── launch_dashboard.bat           # Windows launcher (edit hardcoded path before use)
├── launch_dashboard.ps1           # PowerShell launcher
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
- Health endpoint: `/healthz` reports active inference provider, pipeline mode, source/processed FPS, skipped frames, and stage timings.

### GPU Replay Benchmark

Replay a recorded video across TensorRT pipeline modes (add `--paced` to replay at recorded frame timing):

```bash
for pipeline in legacy bound graph; do
  .venv_linux/bin/python scripts/benchmark_gpu_replay.py \
    web_dashboard/uploads/conveyor_inspection_demo.mp4 --pipeline "$pipeline"
done
```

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

4. **Rust backend falls back to Python:**

   Verify `rust_backend/target/release/aavin-server` exists and is executable. If not, build it with `cargo build --release --bin aavin-server` inside `rust_backend/`.

---

## License & Compliance

Developed for internal deployment across Aavin milk processing dairies and packing plants under the authority of the Department of Dairy Development, Government of Tamil Nadu.
