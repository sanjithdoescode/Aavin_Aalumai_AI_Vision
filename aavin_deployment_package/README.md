# Aavin Milk Packet Counting & Crate Inspection (Edge Deployment Package)

This package contains the trained **RF-DETR Nano (544x544)** ONNX model and the standalone inference runner for the Aavin conveyor milk packet inspection system.

---

## 📦 What's Inside This Folder

- `rfdetr-nano-544.onnx` (113 MB) — High-accuracy trained ONNX model (96.4% mAP@50).
- `aavin_inspector.py` — Standalone Python inspection script with crate verification logic (PASSED / UNDERFILLED / OVERFILLED).
- `requirements.txt` — Minimal dependencies (**NO PyTorch or CUDA needed**).
- `test_samples/` — Sample crate images for instant validation.
- `run_demo.bat` — 1-click test launcher for Windows.

---

## 🚀 Setup on the Conveyor / Target PC

### Step 1: Transfer
Copy the entire `aavin_deployment_package` folder to your target PC using a **USB Pendrive** or local network share (e.g. `C:\Aavin_Conveyor\` or `E:\Aavin Protect\models\`).

### Step 2: Install Minimal Requirements
Open Command Prompt / PowerShell inside the transferred folder and run:
```bash
pip install -r requirements.txt
```
*(Or manually: `pip install onnxruntime opencv-python numpy pillow`)*

> **Note:** If the target PC has an NVIDIA GPU and CUDA installed, you can optionally run:
> `pip install onnxruntime-gpu` for sub-20ms inference. Otherwise, CPU inference (~180ms) works out of the box!

---

## 🔍 How to Run

### Option 1: One-Click Demo
Double-click `run_demo.bat`. It will test the sample images in `test_samples/` and generate annotated images in `inspection_results/`.

### Option 2: Inspect a Single Image
```bash
python aavin_inspector.py --source crate_test.jpg
```

### Option 3: Conveyor Camera Drop Folder
If your conveyor camera hardware drops a frame each time a crate triggers a photo-sensor:
```bash
python aavin_inspector.py --source "C:\ConveyorCaptures" --output-dir "C:\ConveyorAudit"
```

### Option 4: Live USB Webcam or Conveyor IP Camera (RTSP)
- **USB Webcam (Camera 0):**
  ```bash
  python aavin_inspector.py --source 0
  ```
- **RTSP IP Camera:**
  ```bash
  python aavin_inspector.py --source "rtsp://admin:password@192.168.1.100:554/stream1"
  ```
  *(Press `s` to save an audit snapshot, or `q` to exit)*

---

## 📊 Crate Compliance Standards Configured

| SKU Name | Packet Volume | Standard Count per Crate |
| :--- | :--- | :--- |
| **Purple_Packet** | 500 ml Standard | **40 packets** |
| **Yellow_Packet** | 500 ml Gold | **24 packets** |
| **Red_Packet_500** | 500 ml Full Cream | **24 packets** |
| **Red_Packet** | 1000 ml (1 Liter) | **12 packets** |

- **Green Banner**: `PASSED` (Exact count matches crate standard)
- **Red Banner**: `UNDERFILLED` (Count is below crate capacity)
- **Orange Banner**: `OVERFILLED` (Count exceeds standard)

Every inspection is automatically timestamped and logged in `inspection_results/crate_audit_log.csv`.
