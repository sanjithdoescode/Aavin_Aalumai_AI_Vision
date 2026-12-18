---
license: other
pipeline_tag: object-detection
library_name: onnxruntime
tags:
  - rf-detr
  - object-detection
  - onnx
  - pytorch
  - dinov2
  - industrial-inspection
  - dairy
  - aavin
  - cctv
  - computer-vision
model-index:
  - name: Aavin_RFDETR_Nano_544_CCTV_V3
    results:
      - task:
          type: object-detection
        dataset:
          name: Aavin 5MP CCTV Dairy Conveyor Test Split (158 images)
          type: custom
        metrics:
          - type: mAP@50
            value: 0.8926
          - type: mAP@50:95
            value: 0.6534
          - type: mAP@75
            value: 0.6937
          - type: precision
            value: 0.8637
          - type: recall
            value: 0.8662
          - type: f1
            value: 0.8631
---

# Aavin RF-DETR Nano 544 (`sanjithkarthik/aavin-detr-nano-544`)

**Aavin Milk Packet & Crate Inspection — Trained Model Core Package (V3, 7-Class Vision AI)**

This repository contains the production-ready **RF-DETR Nano (544×544)** vision model trained on 5MP CCTV footage for automated dairy conveyor inspection under the **Aavin Aalumaai ("ஆவின் ஆளுமை")** system.

Key capabilities:
1. **All 5 Aavin Milk Variants** (including **Blue 200ml** @ ₹10, **Blue 500ml** @ ₹22, **Gold 500ml** @ ₹28, **Red 500ml** @ ₹34, and **Red 1000ml** @ ₹68).
2. **Outer Crate Detection** (`Blue_Crater` & `Orange_Crater`) for 12L standard crate capacity verification.
3. **Standalone ONNX Deployment** (`model/rfdetr-nano-544.onnx`) with zero PyTorch/CUDA runtime dependencies required, alongside PyTorch checkpoints (`checkpoint_best_total.pth` and `checkpoint_best_ema.pth`).

---

## Model Details

| Property | Value |
| :--- | :--- |
| **Model Name** | `Aavin_RFDETR_Nano_544_CCTV_V3` |
| **Architecture** | RF-DETR Nano (DINOv2 backbone + deformable attention + DETR decoder) |
| **Input Tensor** | `input.1` — `[1, 3, 544, 544]`, `float32`, NCHW, RGB scaled `[0.0, 1.0]`, ImageNet normalized (`mean=[0.485, 0.456, 0.406]`, `std=[0.229, 0.224, 0.225]`) |
| **Output Tensors** | `dets`: `[1, 300, 4]` normalized `[cx, cy, w, h]` in `[0.0, 1.0]`; `labels`: `[1, 300, 8]` raw logits (classes `0–6`, background slot `7`) |
| **Primary ONNX File** | [`model/rfdetr-nano-544.onnx`](./model/rfdetr-nano-544.onnx) (Opset 17) |
| **PyTorch Checkpoints** | [`model/checkpoint_best_total.pth`](./model/checkpoint_best_total.pth), [`model/checkpoint_best_ema.pth`](./model/checkpoint_best_ema.pth) |
| **Training Hardware** | NVIDIA GeForce RTX 5060 Ti (16GB VRAM) |
| **Date Trained** | 2026-12-17 |

---

## Repository Structure

```text
.
├── README.md
├── model/
│   ├── rfdetr-nano-544.onnx              # Universal ONNX model (CPU / GPU / DirectML)
│   ├── checkpoint_best_total.pth         # PyTorch checkpoint (best total loss/mAP)
│   └── checkpoint_best_ema.pth           # PyTorch EMA weights checkpoint
├── metadata/
│   ├── model_metadata.json               # Input/output specs, SKUs, MRP & V3 benchmarks
│   ├── class_labels.yaml                 # Class IDs & 12L crate capacity rules
│   └── aavin_logo.jpg                    # Project branding asset
└── minimal_inference_example/
    ├── run_inference_standalone.py       # Self-contained ONNX inference script
    └── sample_crate.jpg                  # Sample test image
```

---

## Class Index Mapping (7 Classes)

The model outputs class IDs `0`–`6` (index `7` is the background slot):

| Index | Label | Commercial Description | Volume | MRP (INR) | 12L Crate Capacity |
| :---: | :--- | :--- | :---: | :---: | :---: |
| `0` | `Blue_Crater` | Blue Plastic Crate (Outer Box) | — | — | 1 Container Unit |
| `1` | `Orange_Crater` | Orange Plastic Crate (Outer Box) | — | — | 1 Container Unit |
| `2` | `Purple_Packet` | Blue (Standard Toned Milk 500ml) | 500 ml | ₹22 | 24 packets (12.0L) |
| `3` | `Purple_Packet_200` | Blue (Standard Toned Milk 200ml) | 200 ml | ₹10 | 60 packets (12.0L) |
| `4` | `Red_Packet` | Red (Full Cream Milk 1 Liter) | 1000 ml | ₹68 | 12 packets (12.0L) |
| `5` | `Red_Packet_500` | Red (Full Cream Milk 500ml) | 500 ml | ₹34 | 24 packets (12.0L) |
| `6` | `Yellow_Packet` | Gold (Rich Special Milk 500ml) | 500 ml | ₹28 | 24 packets (12.0L) |

---

## Quick Start

### 1. Download from Hugging Face

```bash
hf download sanjithkarthik/aavin-detr-nano-544 --local-dir ./aavin-detr-nano-544
```

### 2. Install Dependencies & Run Standalone Inference

```bash
pip install onnxruntime numpy pillow
python aavin-detr-nano-544/minimal_inference_example/run_inference_standalone.py
```

### 3. Load Directly in Python (`onnxruntime`)

```python
import onnxruntime as ort
from huggingface_hub import hf_hub_download

model_path = hf_hub_download(
    repo_id="sanjithkarthik/aavin-detr-nano-544",
    filename="model/rfdetr-nano-544.onnx",
)

session = ort.InferenceSession(model_path, providers=["CPUExecutionProvider"])
# Input:  'input.1' -> [1, 3, 544, 544] float32 (ImageNet normalized)
# Output: 'dets' [1, 300, 4], 'labels' [1, 300, 8]
```

---

## Evaluation Benchmarks (V3 — Unseen Test Split, 158 Images)

| Metric | Score |
| :--- | :---: |
| **mAP @ 50** | **89.26%** (`0.8926`) |
| **mAP @ 50:95** | **65.34%** (`0.6534`) |
| **mAP @ 75** | **69.37%** (`0.6937`) |
| **mAR @ 500** | **75.32%** (`0.7532`) |
| **Precision** | **86.37%** (`0.8637`) |
| **Recall** | **86.62%** (`0.8662`) |
| **F1 Score** | **86.31%** (`0.8631`) |
| **Crate Exact Frame Rate** | **97.32%** (`0.9732`) |
| **Empty False Positives** | **0** |
| **Inference Latency (ONNX DirectML)** | **20.57 ms (~48.6 FPS)** |

---

## License & Compliance

Developed for deployment across Aavin milk processing dairies and packing plants under the authority of the **Department of Dairy Development, Government of Tamil Nadu**.
