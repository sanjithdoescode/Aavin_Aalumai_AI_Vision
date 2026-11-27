"""Train a reproducible RF-DETR Nano packet-detector baseline.

The dataset uses normal YOLO detection rows plus a small number of YOLO polygon
rows.  RF-DETR's detection loader derives bounding boxes from those polygons,
so all annotations participate without modifying the exported dataset.
"""

from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path
from typing import Any

# Force UTF-8 encoding on Windows to prevent charmap encoding errors when
# rich renders Unicode table borders and metric symbols.
if sys.platform == "win32":
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    if hasattr(sys.stderr, "reconfigure"):
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")

import torch
import yaml
from rfdetr import RFDETRNano
from rfdetr.datasets.yolo import is_valid_yolo_dataset


PROJECT_DIR = Path(__file__).resolve().parent.parent
DATASET_DIR = PROJECT_DIR / "dataset"
EXPECTED_CLASSES = ["Purple_Packet", "Red_Packet", "Red_Packet_500", "Yellow_Packet"]

# Hardware Environment Optimization for Target Hardware:
# - GPU: NVIDIA GeForce RTX 3050 (8GB VRAM - Ampere Architecture)
# - CPU: AMD Ryzen 5 5500 (6 Cores / 12 Threads)
# - RAM: 16GB System RAM
os.environ.setdefault("PYTORCH_CUDA_ALLOC_CONF", "expandable_segments:True")
os.environ.setdefault("RF_HOME", str(PROJECT_DIR / "runs" / "rf_home"))

if torch.cuda.is_available():
    torch.backends.cuda.matmul.allow_tf32 = True
    torch.backends.cudnn.allow_tf32 = True
    torch.backends.cudnn.benchmark = True
    try:
        # Prevent CUDA OOM by reserving safety buffer for OS/desktop compositor
        torch.cuda.set_per_process_memory_fraction(0.88, 0)
    except Exception:
        pass

# Ryzen 5 5500 CPU intra-op thread allocation (6 physical cores)
torch.set_num_threads(6)


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Fine-tune RF-DETR Nano on the Aavin packet dataset (Hardware Optimized).")
    parser.add_argument("--epochs", type=int, default=100, help="Training epochs (default: 100).")
    parser.add_argument(
        "--batch-size",
        type=int,
        default=8,
        help="GPU micro-batch size (default: 8, optimized for 8GB VRAM on RTX 3050).",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=PROJECT_DIR / "runs" / "rfdetr_nano_v1",
        help="Directory for this run; it must not already exist unless resuming.",
    )
    parser.add_argument(
        "--resume",
        type=str,
        default=None,
        help="Path to full checkpoint to resume training from (e.g. runs/rfdetr_nano_v1/last.ckpt).",
    )
    return parser.parse_args()


def preflight(output_dir: Path, resume: str | None = None) -> None:
    if not torch.cuda.is_available():
        raise RuntimeError("CUDA is unavailable; refusing to start a GPU training run.")
    if output_dir.exists() and not resume:
        raise FileExistsError(f"Refusing to overwrite an existing run directory: {output_dir}")
    if resume and not Path(resume).exists():
        raise FileNotFoundError(f"Checkpoint for resume not found: {resume}")
    if not is_valid_yolo_dataset(str(DATASET_DIR)):
        raise ValueError(f"RF-DETR does not recognise a valid YOLO dataset at {DATASET_DIR}")

    config = yaml.safe_load((DATASET_DIR / "data.yaml").read_text(encoding="utf-8-sig"))
    if config.get("nc") != 4 or config.get("names") != EXPECTED_CLASSES:
        raise ValueError("data.yaml class count or ordered class names no longer match the verified dataset.")


def main() -> None:
    args = parse_args()
    output_dir = args.output_dir.resolve()
    preflight(output_dir, resume=args.resume)

    print(f"GPU: {torch.cuda.get_device_name(0)}")
    print(f"Dataset: {DATASET_DIR}")
    print(f"Output: {output_dir}")
    print(f"Epochs: {args.epochs}")
    print(f"Batch size: {args.batch_size}")
    if args.resume:
        print(f"Resuming from: {args.resume}")

    # Do not set num_classes here: RF-DETR reads the verified YOLO class list
    # at train time and adapts its pretrained COCO head to the four classes.
    model = RFDETRNano()
    train_kwargs: dict[str, Any] = {
        "dataset_dir": str(DATASET_DIR),
        "dataset_file": "yolo",
        "output_dir": str(output_dir),
        "epochs": args.epochs,
        "batch_size": args.batch_size,
        "lr": 1e-4,
        "num_workers": 4,
        "seed": 42,
        "run_test": True,
        "notes": {
            "project": "Aavin packet detection",
            "dataset": "Roboflow theft-detection-2hg79 v4",
            "classes": EXPECTED_CLASSES,
            "annotation_handling": "Detection boxes; RF-DETR derives boxes from any YOLO polygons.",
        },
    }
    if args.resume:
        train_kwargs["resume"] = str(Path(args.resume).resolve())

    model.train(**train_kwargs)


if __name__ == "__main__":
    main()
