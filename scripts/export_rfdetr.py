"""Export fine-tuned RF-DETR model to ONNX for deployment."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

if sys.platform == "win32":
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    if hasattr(sys.stderr, "reconfigure"):
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")

from rfdetr import RFDETRNano


PROJECT_DIR = Path(__file__).resolve().parent.parent
DEFAULT_CHECKPOINT = PROJECT_DIR / "runs" / "rfdetr_nano_v2" / "checkpoint_best_total.pth"
DEFAULT_OUTPUT_DIR = PROJECT_DIR / "runs" / "rfdetr_nano_v2" / "exported_onnx"


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Export RF-DETR model to ONNX.")
    parser.add_argument(
        "--checkpoint",
        type=Path,
        default=DEFAULT_CHECKPOINT,
        help="Path to checkpoint .pth file.",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=DEFAULT_OUTPUT_DIR,
        help="Directory to save exported ONNX model.",
    )
    parser.add_argument(
        "--opset",
        type=int,
        default=17,
        help="ONNX opset version (default: 17).",
    )
    parser.add_argument(
        "--size",
        type=int,
        default=544,
        help="Input spatial dimension (default: 544).",
    )
    return parser.parse_args()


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

    output_dir = args.output_dir.resolve()
    output_dir.mkdir(parents=True, exist_ok=True)

    print(f"Loading checkpoint: {checkpoint_path}")
    model = RFDETRNano(pretrain_weights=str(checkpoint_path))

    print(f"Exporting ONNX model to: {output_dir} at shape ({args.size}, {args.size})...")
    export_path = model.export(
        output_dir=str(output_dir),
        format="onnx",
        opset_version=args.opset,
        shape=(args.size, args.size),
    )
    print(f"\nSUCCESS: Exported ONNX model to: {export_path}")


if __name__ == "__main__":
    main()
