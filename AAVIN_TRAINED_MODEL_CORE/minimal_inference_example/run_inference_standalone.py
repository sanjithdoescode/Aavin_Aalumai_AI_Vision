"""Minimal Standalone Inference Script for Aavin RF-DETR ONNX Model.

This script demonstrates how to load `rfdetr-nano-544.onnx` and detect
milk packets on ANY computer using ONLY onnxruntime, numpy, and Pillow.
NO PyTorch, NO CUDA, NO Roboflow libraries required!

Requirements:
    pip install onnxruntime numpy pillow
"""

from pathlib import Path
import numpy as np
import onnxruntime as ort
from PIL import Image

# 7 Aavin Classes (Outer Crates & Milk Packets)
CLASS_NAMES = [
    "Blue Crate (Outer Box)",             # Index 0: Blue_Crater
    "Orange Crate (Outer Box)",           # Index 1: Orange_Crater
    "Blue Milk (500ml, Rs. 22)",          # Index 2: Purple_Packet
    "Blue Milk (200ml, Rs. 10)",          # Index 3: Purple_Packet_200
    "Red Milk (1000ml / 1L, Rs. 68)",     # Index 4: Red_Packet
    "Red Milk (500ml, Rs. 34)",           # Index 5: Red_Packet_500
    "Gold Milk (500ml, Rs. 28)",          # Index 6: Yellow_Packet
]

# ImageNet normalization statistics
MEAN = np.array([0.485, 0.456, 0.406], dtype=np.float32)[:, None, None]
STD = np.array([0.229, 0.224, 0.225], dtype=np.float32)[:, None, None]


def preprocess(image_path: str, target_h: int = 544, target_w: int = 544):
    """Open and normalize image to [1, 3, 544, 544] NCHW Float32 tensor."""
    with Image.open(image_path) as img:
        orig_w, orig_h = img.size
        # Resize using bilinear half-pixel center convention
        resized = img.convert("RGB").resize((target_w, target_h), Image.Resampling.BILINEAR)
        arr = np.asarray(resized, dtype=np.float32) / 255.0
        chw = arr.transpose(2, 0, 1)  # HWC to CHW
        chw = (chw - MEAN) / STD
        tensor = np.expand_dims(chw, axis=0).astype(np.float32)
        return tensor, orig_w, orig_h


def run_detection(model_path: str, image_path: str, conf_threshold: float = 0.40):
    """Run ONNX model and return detected bounding boxes, scores, and class IDs."""
    # 1. Load the ONNX model (Auto-select GPU CUDA if available, fallback to CPU)
    available_providers = ort.get_available_providers()
    providers = [p for p in ["CUDAExecutionProvider", "CPUExecutionProvider"] if p in available_providers] or ["CPUExecutionProvider"]
    print(f"Loading ONNX Model using: {providers[0]}")
    session = ort.InferenceSession(model_path, providers=providers)
    input_name = session.get_inputs()[0].name

    # 2. Preprocess image
    inp_tensor, orig_w, orig_h = preprocess(image_path)

    # 3. Model forward pass
    outputs = session.run(None, {input_name: inp_tensor})
    dets, logits = outputs[0][0], outputs[1][0]  # dets: (300, 4), logits: (300, 8)

    # 4. Sigmoid activation & exclude last background slot dynamically
    scores = 1.0 / (1.0 + np.exp(-np.clip(logits, -88, 88)))
    fg_scores = scores[:, :-1]

    # 5. Top-k ranking across classes
    num_queries, num_classes = fg_scores.shape
    flat_scores = fg_scores.reshape(-1)
    flat_idx = np.arange(flat_scores.shape[0])
    sort_order = np.lexsort((flat_idx, -flat_scores))
    top_idx = sort_order[:num_queries]

    top_scores = flat_scores[top_idx]
    top_queries = top_idx // num_classes
    top_classes = top_idx % num_classes

    # 6. Confidence threshold filter
    keep = top_scores > conf_threshold
    kept_scores = top_scores[keep]
    kept_classes = top_classes[keep]
    kept_queries = top_queries[keep]

    # 7. Convert normalized cx,cy,w,h to pixel x1,y1,x2,y2
    kept_boxes = dets[kept_queries]
    cx, cy, bw, bh = kept_boxes[:, 0], kept_boxes[:, 1], kept_boxes[:, 2], kept_boxes[:, 3]
    x1 = np.clip((cx - bw / 2.0) * orig_w, 0, orig_w)
    y1 = np.clip((cy - bh / 2.0) * orig_h, 0, orig_h)
    x2 = np.clip((cx + bw / 2.0) * orig_w, 0, orig_w)
    y2 = np.clip((cy + bh / 2.0) * orig_h, 0, orig_h)
    boxes_xyxy = np.stack([x1, y1, x2, y2], axis=1)

    return boxes_xyxy, kept_scores, kept_classes


if __name__ == "__main__":
    base_dir = Path(__file__).resolve().parent
    model_file = base_dir.parent / "model" / "rfdetr-nano-544.onnx"
    test_image = base_dir / "sample_crate.jpg"

    print(f"Loading model: {model_file.name}")
    print(f"Testing on image: {test_image.name}")

    boxes, scores, classes = run_detection(str(model_file), str(test_image), conf_threshold=0.40)

    crates = [c for c in classes if c in (0, 1)]
    packets = [c for c in classes if c not in (0, 1)]

    print("\n================ DETECTION REPORT ================")
    print(f"Crates Identified (Outer Boxes): {len(crates)}")
    print(f"Total Milk Packets Detected:     {len(packets)}")

    counts = {}
    for cls_id in classes:
        name = CLASS_NAMES[cls_id]
        counts[name] = counts.get(name, 0) + 1

    print("\nBreakdown by Item:")
    for name, cnt in counts.items():
        print(f"  • {name}: {cnt}")

    # Volume & Crate Capacity Analysis (12L standard)
    total_l = 0.0
    for cls_id in packets:
        if cls_id == 3:      # Blue 200ml
            total_l += 0.2
        elif cls_id == 4:    # Red 1L
            total_l += 1.0
        else:                # 500ml packets
            total_l += 0.5

    print(f"\nCalculated Volume: {total_l:.1f} Liters (12.0L Target Crate Capacity)")
    print("==================================================")
