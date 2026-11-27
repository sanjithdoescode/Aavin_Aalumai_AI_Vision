"""Evaluate the trained Aavin RF-DETR model on val and test splits."""

from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path

if sys.platform == "win32":
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    if hasattr(sys.stderr, "reconfigure"):
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")

import torch
from rfdetr import RFDETRNano


PROJECT_DIR = Path(__file__).resolve().parent.parent
DATASET_DIR = PROJECT_DIR / "dataset"
DEFAULT_CHECKPOINT = PROJECT_DIR / "runs" / "rfdetr_nano_v2" / "checkpoint_best_total.pth"


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Evaluate fine-tuned RF-DETR model.")
    parser.add_argument(
        "--checkpoint",
        type=Path,
        default=DEFAULT_CHECKPOINT,
        help="Path to checkpoint .pth file.",
    )
    parser.add_argument(
        "--split",
        type=str,
        default="test",
        choices=["val", "test", "all"],
        help="Dataset split to evaluate ('val', 'test', or 'all').",
    )
    return parser.parse_args()


def evaluate_split(model: RFDETRNano, split: str) -> dict:
    print(f"\n==========================================")
    print(f"Evaluating split: {split}")
    print(f"==========================================")
    metrics = model.evaluate(
        dataset_dir=str(DATASET_DIR),
        dataset_file="yolo",
        split=split,
    )
    return metrics


def main() -> None:
    args = parse_args()
    checkpoint_path = args.checkpoint.resolve()
    if not checkpoint_path.exists():
        ema_path = checkpoint_path.parent / "checkpoint_best_ema.pth"
        if ema_path.exists():
            print(f"Notice: Using EMA checkpoint {ema_path.name}")
            checkpoint_path = ema_path
        else:
            raise FileNotFoundError(f"Checkpoint not found at: {checkpoint_path}")

    print(f"Device: {torch.cuda.get_device_name(0) if torch.cuda.is_available() else 'CPU'}")
    print(f"Loading weights from: {checkpoint_path}")
    model = RFDETRNano(pretrain_weights=str(checkpoint_path))

    splits_to_eval = ["val", "test"] if args.split == "all" else [args.split]
    results = {}
    for s in splits_to_eval:
        res = evaluate_split(model, s)
        results[s] = res
        print(f"\nResults for split '{s}':")
        for k, v in res.items():
            print(f"  {k}: {v}")


if __name__ == "__main__":
    main()
