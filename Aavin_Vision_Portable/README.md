# தமிழ்நாடு அரசு — ஆவின் ஆளுமை (AAVIN AALUMAAI)
## Portable Production Vision AI Deployment Package

This is the **ultra-compact, pocket-sized production distribution** of the Aavin Milk Packet & Crate Vision AI System.

It contains everything needed to run on any plant floor PC or laptop without training overhead or multi-gigabyte dataset artifacts.

---

### Folder Contents (~230 MB Total)

```text
Aavin_Vision_Portable/
│
├── model/
│   ├── checkpoint_best_total.pth   (PyTorch GPU FP16 Model - 120 MB)
│   └── rfdetr-nano-544.onnx        (Universal ONNX Model - 114 MB)
│
├── web_dashboard/                  (Production Web UI & API Server)
│   ├── app.py
│   ├── templates/                  (Dashboard & Overhead Kiosk Monitor)
│   ├── static/                     (CSS, JS, Logos)
│   └── snapshots/                  (Saved Crate Inspection Records)
│
├── scripts/
│   └── conveyor_crate_tracker.py   (Conveyor Belt Motion & Gate Engine)
│
├── install_dependencies.bat        (1-Click Automated Environment Installer)
├── launch_dashboard.bat            (1-Click Server & Browser Launcher)
└── requirements.txt                (Clean Production Python Dependencies)
```

---

### How to Install on Any New Computer (Windows or Ubuntu Linux)

#### Step 1: Copy this folder
Copy or extract `Aavin_Vision_Portable` to any directory on the new computer (e.g. `~/Aavin_Vision_Portable` on Ubuntu, or `C:\Aavin_Vision_Portable` on Windows).

#### Step 2: Run the Automated Dependency Installer
- **On Ubuntu / Linux:**
  Open a terminal in the folder and run:
  ```bash
  chmod +x *.sh
  ./install_dependencies.sh
  ```
- **On Windows:**
  Double-click **`install_dependencies.bat`**.

The installer automatically detects hardware, provisions the isolated Python environment, and configures the optimal PyTorch + CUDA / ONNX runtime for your GPU or CPU.

#### Step 3: Launch the Vision Dashboard
- **On Ubuntu / Linux:**
  ```bash
  ./launch_dashboard.sh
  ```
- **On Windows:**
  Double-click **`launch_dashboard.bat`**.

The server starts and automatically opens your web browser to:
- **Plant Floor Dashboard:** `http://localhost:5000`
- **Overhead Shop-Floor Kiosk (TV Mode):** `http://localhost:5000/monitor`

---

### Hardware Support

| Mode | Minimum Requirements | Recommended | Inference Speed |
| :--- | :--- | :--- | :--- |
| **GPU Mode** | NVIDIA GTX 1060 / 1650 (4GB VRAM) | NVIDIA RTX 3060 / 4060 / 5060 Ti | **60 FPS (~16 ms)** |
| **CPU / ONNX Mode** | Intel Core i3 / AMD Ryzen 3 (8GB RAM) | Intel Core i5 / i7 / Ryzen 5 (16GB RAM) | **20–30 FPS (~40 ms)** |

---

### Features Included
- **Adaptive Spatial Clustering**: Crate-by-crate packet isolation (never mixes adjacent crates).
- **Virtual Conveyor Inspection Gate**: Real-time pass/defect evaluation.
- **5-Variant Compliance Engine**: 12L capacity checks (12 × 1L, 24 × 500ml, 60 × 200ml).
- **Smart Occlusion Resolver**: Resolves layered 200ml packets and folded 500ml corners.
- **Camera Hot-Switching**: Integrated webcam, Industrial USB camera, OBS Virtual Camera, simulation loop, or uploaded videos.
- **Audit Logging**: Saves inspection photos to `snapshots/` and logs CSV records.
