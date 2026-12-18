# தமிழ்நாடு அரசு — ஆவின் ஆளுமை (AAVIN AALUMAAI)
# Aavin Vision AI — Real-Time Milk Packet & Crate Inspection System

[![Model on Hugging Face](https://img.shields.io/badge/%F0%9F%A4%97%20Hugging%20Face-aavin--detr--nano--544-yellow.svg)](https://huggingface.co/sanjithkarthik/aavin-detr-nano-544)
[![Model Architecture](https://img.shields.io/badge/Model-RF--DETR--Nano--544-orange.svg)](https://huggingface.co/sanjithkarthik/aavin-detr-nano-544)
[![Runtime](https://img.shields.io/badge/Runtime-PyTorch%20%7C%20ONNX%20Runtime-blue.svg)](#3-standalone-minimal-onnx-inference-zero-heavy-dependencies)
[![Python](https://img.shields.io/badge/Python-3.11-green.svg)](#quick-start-fast-track)
[![Platform](https://img.shields.io/badge/Platform-Ubuntu%20Linux%20%7C%20Windows%2010%2F11-blueviolet.svg)](#quick-start-fast-track)
[![Production Status](https://img.shields.io/badge/Status-Production%20Grade-success.svg)](#-model--weights-hugging-face)

Industrial-grade Computer Vision Quality Control and Automated Conveyor Audit system developed for **Tamil Nadu Co-operative Milk Producers' Federation Limited (AAVIN)**. 

The system leverages a fine-tuned **RF-DETR Nano** (Real-Time DEtection TRansformer with DINOv2 backbone and deformable multi-scale attention) to classify milk packets, isolate them inside outer plastic crates, detect volume compliance against 12-Liter standard capacities, identify shortages or color mismatches, and log real-time dispatch audits for milk booths and delivery vehicles.

---

## 📋 Table of Contents
1. [Model & Weights (Hugging Face)](#-model--weights-hugging-face)
2. [Core Features](#-core-features)
3. [Class Definitions & 12L Crate Rules](#-class-definitions--12l-crate-rules)
4. [Quick Start (Fast Track)](#-quick-start-fast-track)
5. [Running the Application](#-running-the-application)
   - [1. Production Web Dashboard](#1-production-web-dashboard-recommended)
   - [2. Live Webcam & CCTV RTSP Tester](#2-live-webcam--cctv-rtsp-tester)
   - [3. Standalone Minimal ONNX Inference](#3-standalone-minimal-onnx-inference-zero-heavy-dependencies)
   - [4. Ultra-Compact Portable Distribution](#4-ultra-compact-portable-distribution)
6. [Model Training, Evaluation & Export](#-model-training-evaluation--export)
7. [Repository Architecture](#-repository-architecture)
8. [Hardware Requirements & Performance](#-hardware-requirements--performance)
9. [Troubleshooting & System Doctor](#-troubleshooting--system-doctor)

---

## 🤖 Model & Weights (Hugging Face)

Because trained weight files (`.onnx`, `.pth`) exceed GitHub's standard file limits and are excluded via `.gitignore`, the official production weights are published publicly on Hugging Face:

- **Hugging Face Model Hub:** [`sanjithkarthik/aavin-detr-nano-544`](https://huggingface.co/sanjithkarthik/aavin-detr-nano-544)
- **Model Version:** `Aavin_RFDETR_Nano_544_CCTV_V3` (trained 2026-12-17 on 5MP CCTV footage using an NVIDIA RTX 5060 Ti 16GB)
- **Architecture:** RF-DETR Nano (DINOv2 backbone + multi-scale deformable attention + DETR decoder)
- **Input / Output Spec:**
  - **Input:** `input.1` — `[1, 3, 544, 544]` (`float32`, NCHW, RGB scaled `[0.0, 1.0]`, ImageNet mean/std normalized)
  - **Outputs:** `dets` `[1, 300, 4]` (normalized `[cx, cy, w, h]`) and `labels` `[1, 300, 8]` (raw logits for 7 classes + background at index `7`)

### Published Model Artifacts

| File | Format | Size | Purpose |
| :--- | :--- | :---: | :--- |
| `model/rfdetr-nano-544.onnx` | ONNX (Opset 17) | ~109 MB | Universal CPU/GPU/DirectML inference (no PyTorch required) |
| `model/checkpoint_best_total.pth` | PyTorch `.pth` | ~117 MB | PyTorch GPU inference & fine-tuning |
| `model/checkpoint_best_ema.pth` | PyTorch `.pth` | ~117 MB | Exponential Moving Average (EMA) weights |
| `metadata/model_metadata.json` | JSON | ~3.4 KB | Tensor shapes, SKU pricing & V3 evaluation benchmarks |
| `metadata/class_labels.yaml` | YAML | ~1 KB | Class index mapping & 12L crate capacity rules |

### Download & Access the Model

**Option 1 — Hugging Face CLI (`hf`, recommended after cloning this repo):**
```bash
pip install -U huggingface_hub
hf download sanjithkarthik/aavin-detr-nano-544 --local-dir ./AAVIN_TRAINED_MODEL_CORE
```
`web_dashboard/app.py`, `scripts/aavin_inspector.py`, and the standalone ONNX runner automatically detect the weights in `AAVIN_TRAINED_MODEL_CORE/model/` (or `model/`).

**Option 2 — Python (`huggingface_hub`):**
```python
from huggingface_hub import hf_hub_download
import onnxruntime as ort

onnx_path = hf_hub_download(
    repo_id="sanjithkarthik/aavin-detr-nano-544",
    filename="model/rfdetr-nano-544.onnx",
)
session = ort.InferenceSession(onnx_path, providers=["CPUExecutionProvider"])
```

**Option 3 — Direct Download URLs:**
- ONNX model: `https://huggingface.co/sanjithkarthik/aavin-detr-nano-544/resolve/main/model/rfdetr-nano-544.onnx`
- PyTorch checkpoint: `https://huggingface.co/sanjithkarthik/aavin-detr-nano-544/resolve/main/model/checkpoint_best_total.pth`

### V3 Evaluation Benchmarks (158-Image Unseen Test Split)

| Metric | Score |
| :--- | :---: |
| **mAP @ 50** | **89.26%** (`0.8926`) |
| **mAP @ 50:95** | **65.34%** (`0.6534`) |
| **mAP @ 75** | **69.37%** (`0.6937`) |
| **Precision / Recall / F1** | **86.37%** / **86.62%** / **86.31%** |
| **Crate Exact Frame Rate** | **97.32%** (0 empty false positives) |
| **ONNX DirectML Latency** | **20.57 ms (~48.6 FPS)** |

---

## 🚀 Core Features

- **7-Class Precision Object Detection**: Accurately detects and classifies all 5 retail milk packet variants and 2 outer crate types simultaneously.
- **Adaptive Spatial Clustering**: Dynamically clusters milk packets strictly inside their bounding crate perimeter to avoid cross-contamination of counts between closely spaced crates on conveyor lines.
- **Virtual Conveyor Inspection Gate**: Automated enter/in-gate/exit state engine with conveyor motion detection (`MOVING` vs `STOPPED / IDLE`) to prevent duplicate counts during line pauses.
- **12-Liter Capacity Compliance Engine**: Instantly flags `PASS`, `SHORTAGE` (underfilled crate), `OVERFILLED`, or `MISMATCH` (wrong milk variant mixed into crate).
- **Dual Inference Backends**:
  - **PyTorch FP16 CUDA**: 60–200 FPS on NVIDIA RTX GPUs.
  - **Standalone ONNX Runtime**: CPU and GPU accelerated, runnable without PyTorch or CUDA toolkits.
- **Live Industrial Web Dashboard & Overhead Kiosk**:
  - Operator control panel (`/`) with live video, SKU distribution, shift metrics, CSV audit exports, and vehicle booth dispatch.
  - Overhead shop-floor kiosk TV mode (`/monitor`) optimized for large wall displays.
- **Versatile Camera Input**: Plug-and-play support for RTSP CCTV IP cameras (Hi-Focus industrial cameras), local USB/UVC webcams (`/dev/video0`), recorded video files, and mock conveyor loops.

---

## 🏷️ Class Definitions & 12L Crate Rules

The production model inspects 7 classes corresponding to official Aavin SKUs:

| Class ID | Model Label | Commercial Name | Volume | MRP | 12L Standard Crate Capacity |
| :---: | :--- | :--- | :---: | :---: | :---: |
| **0** | `Blue_Crater` | Blue Plastic Crate (Outer Box) | — | — | **1 Container Unit** |
| **1** | `Orange_Crater` | Orange Plastic Crate (Outer Box) | — | — | **1 Container Unit** |
| **2** | `Purple_Packet` | Blue (Standard Toned Milk) | 500 ml | ₹22 | **24 packets (12.0 L)** |
| **3** | `Purple_Packet_200` | Blue (Standard Toned Milk) | 200 ml | ₹10 | **60 packets (12.0 L)** |
| **4** | `Red_Packet` | Red (Full Cream Milk 1L) | 1000 ml | ₹68 | **12 packets (12.0 L)** |
| **5** | `Red_Packet_500` | Red (Full Cream Milk 500ml) | 500 ml | ₹34 | **24 packets (12.0 L)** |
| **6** | `Yellow_Packet` | Gold (Rich Special Milk) | 500 ml | ₹28 | **24 packets (12.0 L)** |

---

## ⚡ Quick Start (Fast Track)

### On Linux (Ubuntu 20.04 / 22.04 / 24.04)

```bash
# 1. Clone and enter the project root
git clone https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision.git
cd Aavin_Aalumai_AI_Vision

# 2. Download the trained model weights from Hugging Face
pip install -U huggingface_hub
hf download sanjithkarthik/aavin-detr-nano-544 --local-dir ./AAVIN_TRAINED_MODEL_CORE

# 3. Grant executable permissions to all scripts
chmod +x *.sh scripts/*.py

# 4. Run automated pre-flight diagnostics
./system_doctor.sh

# 5. Install dependencies (Automated Python 3.11 + PyTorch/ONNX setup via uv)
./install_dependencies.sh

# 6. Launch the Web Dashboard
./launch_dashboard.sh
```

### On Windows 10 / 11

```bat
:: 1. Clone and enter the project directory
git clone https://github.com/sanjithdoescode/Aavin_Aalumai_AI_Vision.git
cd Aavin_Aalumai_AI_Vision

:: 2. Download the trained model weights from Hugging Face
pip install -U huggingface_hub
hf download sanjithkarthik/aavin-detr-nano-544 --local-dir .\AAVIN_TRAINED_MODEL_CORE

:: 3. Run the 1-click automated installer
install_dependencies.bat

:: 4. Launch the Web Dashboard
launch_dashboard.bat
```

Once launched, open your web browser:
- **Main Dashboard:** [http://localhost:5000](http://localhost:5000)
- **Overhead Kiosk Mode:** [http://localhost:5000/monitor](http://localhost:5000/monitor)

---

## 🖥️ Running the Application

### 1. Production Web Dashboard (Recommended)

Starts the background vision pipeline, conveyor tracking engine, and the Flask REST/MJPEG streaming server:

- **Linux:**
  ```bash
  ./launch_dashboard.sh
  ```
- **Windows:**
  ```bat
  launch_dashboard.bat
  ```

#### Features accessible in the dashboard:
- **Live Stream View**: Interactive feed displaying crate isolation zones, confidence indicators, and conveyor gate state.
- **Camera Source Switcher**: Switch on-the-fly between Hi-Focus CCTV (RTSP), Laptop Webcams (`/dev/video0`), external USB cameras, or MP4 video uploads.
- **Vehicle Dispatch Tracking**: Assign inspected crates to specific delivery vehicle numbers and milk booth routes.
- **Shift Audit Log**: Real-time table of inspected crates with pass/fail badges, timestamped snapshot previews, and 1-click CSV export.

#### Build and pilot the Aavin Madurai frontend

From `web_dashboard/frontend`, run `npm ci` and `npm run build`. Flask serves the two built entry points at `/` and `/monitor`. Both use locally served assets. Use `npm run dev` alongside Flask on port 5000 when developing the frontend.

Before a plant rollout, save the previous `dist` directory for rollback. Pilot the new bundle on one operator station and one overhead screen for a shift. Check camera and telemetry recovery, crate verdicts, dispatch saves, and audit export. Check the overhead verdict from its intended viewing distance. Deploy both HTML files with their matching assets and keep the previous hashed assets available through the pilot so open operator sessions can still load them.

---

### 2. Live Webcam & CCTV RTSP Tester

A lightweight OpenCV desktop window utility to inspect a camera feed or test sample crate images without opening a web browser:

- **Linux:**
  ```bash
  ./launch_webcam_test.sh
  ```
- **Windows:**
  ```bat
  launch_webcam_test.bat
  ```

#### Interactive Keyboard Controls:
| Key | Action |
| :---: | :--- |
| `q` or `ESC` | Exit inspection window |
| `s` | Capture full-resolution snapshot and log to CSV |
| `c` | Switch active camera source |
| `+` / `-` | Dynamically adjust detection confidence threshold (0.1 to 0.9) |

---

### 3. Standalone Minimal ONNX Inference (Zero Heavy Dependencies)

If you need to run inference on a low-spec PC or edge device without PyTorch or CUDA:

```bash
# Install only the minimal lightweight runtime
pip install onnxruntime opencv-python numpy pillow

# Run the standalone example
python AAVIN_TRAINED_MODEL_CORE/minimal_inference_example/run_inference_standalone.py
```

Or run the edge inspector on an image or video:
```bash
python scripts/aavin_inspector.py \
    --model AAVIN_TRAINED_MODEL_CORE/model/rfdetr-nano-544.onnx \
    --source aavin_deployment_package/test_samples/sample_purple_crate_40pkts.jpg \
    --conf 0.50
```

---

### 4. Ultra-Compact Portable Distribution

The folder [`Aavin_Vision_Portable/`](file:///home/aavin/Downloads/Aavin-RFDETR/Aavin_Vision_Portable) contains a self-contained ~230 MB package suitable for copying onto a USB thumb drive and running on plant floor PCs without transferring the full dataset or training artifacts.

---

## 🛠️ Model Training, Evaluation & Export

The repository includes complete workflows to retrain, validate, and export the RF-DETR model:

### 1. Training RF-DETR Nano V2
```bash
./.venv_linux/bin/python scripts/train_rfdetr_nano_v2.py \
    --epochs 30 \
    --batch-size 8 \
    --img-size 544 \
    --device cuda
```
*Trained checkpoints and metrics will be saved in `runs/rfdetr_nano_v2/`.*

### 2. Model Evaluation on Test Dataset
```bash
./.venv_linux/bin/python scripts/evaluate_rfdetr.py \
    --checkpoint runs/rfdetr_nano_v2/checkpoint_best_total.pth \
    --data dataset/data.yaml
```

### 3. Export Checkpoint to ONNX
```bash
./.venv_linux/bin/python scripts/export_rfdetr.py \
    --checkpoint runs/rfdetr_nano_v2/checkpoint_best_total.pth \
    --output-dir runs/rfdetr_nano_v2/exported_onnx \
    --opset 17 \
    --size 544
```

---

## 📁 Repository Architecture

```text
Aavin-RFDETR/
│
├── AAVIN_TRAINED_MODEL_CORE/        # Core production model bundle (weights downloaded from HF)
│   ├── model/                       # Gitignored; populated via `hf download sanjithkarthik/aavin-detr-nano-544`
│   │   ├── checkpoint_best_total.pth # PyTorch state dict (~117 MB)
│   │   ├── checkpoint_best_ema.pth   # PyTorch EMA weights (~117 MB)
│   │   └── rfdetr-nano-544.onnx      # Universal ONNX Model (~109 MB, Opset 17)
│   ├── metadata/
│   │   ├── model_metadata.json       # Input/Output tensor specs & benchmark records
│   │   └── class_labels.yaml         # SKU labels, MRP, and 12L capacity rules
│   └── minimal_inference_example/    # Minimal standalone Python inference script
│
├── web_dashboard/                    # Industrial Web Application & API
│   ├── app.py                        # Flask server, conveyor state manager & API
│   ├── templates/                    # Dashboard UI and /monitor kiosk views
│   ├── static/                       # Custom CSS, JS, plant logos
│   ├── snapshots/                    # Visual inspection audit records
│   └── aavin_production_audit.csv    # Live audit database
│
├── scripts/                          # Automation, training, and testing tools
│   ├── aavin_inspector.py            # Standalone OpenCV/ONNX visual inspector
│   ├── conveyor_crate_tracker.py     # Motion tracking, spatial clustering & gate logic
│   ├── cctv_stream.py                # Hi-Focus RTSP camera capture worker
│   ├── deploy_aavin_inspector.py     # Batch folder inspection script
│   ├── train_rfdetr_nano_v2.py       # RF-DETR training pipeline on Aavin dataset
│   ├── evaluate_rfdetr.py            # Validation and mAP evaluation utility
│   └── export_rfdetr.py              # PyTorch to ONNX exporter
│
├── dataset/                          # Annotated dataset (Roboflow YOLO format)
│   ├── train/                        # Training split images & labels
│   ├── valid/                        # Validation split
│   ├── test/                         # Unseen test split
│   └── data.yaml                     # Class names and dataset configuration
│
├── Aavin_Vision_Portable/            # Minimal thumb-drive distribution (~230 MB)
├── aavin_deployment_package/         # Packaged deployment utilities and test samples
├── inspection_results/               # Saved inspection snapshots and CSV logs
├── runs/                             # Training checkpoints, loss plots & metrics
│
├── install_dependencies.sh           # Automated Linux installer
├── install_dependencies.bat          # Automated Windows installer
├── launch_dashboard.sh               # Linux 1-click web dashboard launcher
├── launch_dashboard.bat              # Windows 1-click web dashboard launcher
├── launch_dashboard.ps1              # PowerShell dashboard launcher
├── launch_webcam_test.sh             # Linux webcam/CCTV interactive test launcher
├── launch_webcam_test.bat             # Windows webcam/CCTV interactive test launcher
├── system_doctor.sh                  # Comprehensive system health check & diagnostics
└── Aavin-Vision-AI.desktop           # Linux Desktop application shortcut
```

---

## ⚡ Hardware Requirements & Performance

| Deployment Target | Minimum Hardware | Recommended Hardware | Inference Speed |
| :--- | :--- | :--- | :---: |
| **GPU Acceleration** | NVIDIA GTX 1060 / 1650 (4GB VRAM) | NVIDIA RTX 3050 / 3060 / 4060 / 5060 Ti | **~16 ms (60–200 FPS)** |
| **CPU / Edge PC** | Intel Core i3 / AMD Ryzen 3 (8GB RAM) | Intel Core i5 / AMD Ryzen 5 5500 (16GB RAM) | **~35–50 ms (20–30 FPS)** |

- **Default Input Resolution**: `544 x 544` pixels (normalized with ImageNet mean and std).
- **Network CCTV Camera**: Tested with Hi-Focus `HIPC-T4515-ADLS-I2` over RTSP (`rtsp://192.168.1.2:554`).

### GPU and preview benchmarking

`/healthz` reports the active inference provider, TensorRT pipeline, source and processed FPS, skipped live frames, and rolling stage timings. Capture timing starts when a decoded frame reaches the reader. The preview timing ends when the server has encoded the frame for delivery.

Replay the same frames with each TensorRT variant on the target GPU. Add `--paced` to replay at the recorded frame times. Each run reports detection and result latency, FPS, and checksums for inspection summaries and accepted crate records.

```bash
for pipeline in legacy bound graph; do
  .venv_linux/bin/python scripts/benchmark_gpu_replay.py \
    web_dashboard/uploads/conveyor_inspection_demo.mp4 --pipeline "$pipeline"
done
```

- `AAVIN_GPU_PIPELINE` selects `legacy` (default), `bound` (reusable GPU buffers and I/O bindings), or `graph` (the bound path with CUDA Graph replay).
- `AAVIN_STREAM_WIDTH=960 AAVIN_STREAM_FPS=15 AAVIN_STREAM_QUALITY=75` enables a smaller MJPEG preview. The defaults are the source working width, 30 FPS, and JPEG quality 82. These settings apply to the browser preview.
- The kiosk uses MJPEG. The optional NVENC H.264 stream is available at `/stream/hls/stream.m3u8`.
- Build the React frontend with `npm run build` from `web_dashboard/frontend` before deployment. For isolated validation, set `AAVIN_DATA_DIR` and `AAVIN_FRONTEND_DIST` to the test database directory and test frontend build.

---

## 🩺 Troubleshooting & System Doctor

If you encounter any issues with camera access, CUDA drivers, or missing libraries:

1. **Run the Diagnostic Health Utility**:
   ```bash
   ./system_doctor.sh
   ```
   This will automatically test:
   - Linux kernel and GPU driver status (`nvidia-smi`)
   - CUDA & cuDNN library visibility
   - Python virtual environment integrity
   - Video capture devices (`/dev/video*`)
   - CCTV network ping (`192.168.1.2:554`)
   - OpenCV GUI and X11 display bindings

2. **OpenCV / GUI Library Errors (`libGL.so.1` or `libgthread`)**:
   ```bash
   sudo apt update
   sudo apt install -y libgl1 libglib2.0-0 libsm6 libxext6 libxrender-dev
   ```

3. **Camera Device Permissions**:
   If the webcam cannot be accessed:
   ```bash
   sudo usermod -aG video $USER
   # Log out and log back in for changes to take effect
   ```

---

## 📜 License & Compliance

Developed for internal deployment across Aavin milk processing dairies and packing plants under the authority of the **Department of Dairy Development, Government of Tamil Nadu**.
