"""Aavin Milk Packet Detection & Crate Counting Deployment Script.

Runs standalone on CPU or GPU using either ONNX Runtime or RF-DETR PyTorch checkpoint.
Inspects conveyor camera frames, counts milk packets per SKU, verifies crate quantities,
and annotates images with bounding boxes and counts.
"""

from __future__ import annotations

import argparse
from pathlib import Path
import tempfile
from typing import Any

from PIL import Image
import supervision as sv


if __package__:
    from .aavin_inspector import CLASS_NAMES, evaluate_crate_detections
else:
    from aavin_inspector import CLASS_NAMES, evaluate_crate_detections


PROJECT_DIR = Path(__file__).resolve().parent.parent


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Aavin Milk Packet Inspection & Counting.")
    parser.add_argument(
        "--model",
        type=Path,
        default=PROJECT_DIR / "runs" / "rfdetr_nano_v2" / "checkpoint_best_total.pth",
        help="Path to .pth PyTorch checkpoint or .onnx model file.",
    )
    parser.add_argument(
        "--source",
        type=str,
        default=str(PROJECT_DIR / "dataset" / "test" / "images"),
        help="Path to image file or directory of images.",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=PROJECT_DIR / "runs" / "inspection_results",
        help="Directory to save annotated inspection images.",
    )
    parser.add_argument(
        "--conf",
        type=float,
        default=0.40,
        help="Detection confidence threshold (default: 0.40).",
    )
    return parser.parse_args()


class PacketInspector:
    def __init__(self, model_path: Path, confidence: float = 0.40):
        self.model_path = model_path.resolve()
        self.confidence = confidence
        self.is_onnx = self.model_path.suffix.lower() == ".onnx"

        print(f"Initializing PacketInspector with model: {self.model_path.name}")
        if self.is_onnx:
            from rfdetr.export._onnx.inference import _create_onnx_session
            self.session = _create_onnx_session(str(self.model_path))
            print("Running in ONNX Runtime mode.")
        else:
            from rfdetr import RFDETRNano
            self.model = RFDETRNano(pretrain_weights=str(self.model_path))
            print("Running in PyTorch RF-DETR mode.")

        # Supervision annotators for professional visualization
        self.box_annotator = sv.BoxAnnotator(thickness=2)
        self.label_annotator = sv.LabelAnnotator(text_scale=0.5, text_thickness=1)

    def inspect_image(self, image_path: Path) -> dict[str, Any]:
        """Detect and count packets in a single image."""
        if self.is_onnx:
            from rfdetr.export._onnx.inference import _run_inference
            detections, pil_img = _run_inference(self.session, str(image_path), threshold=self.confidence)
        else:
            pil_img = Image.open(image_path).convert("RGB")
            detections = self.model.predict(pil_img, threshold=self.confidence)

        classes = detections.class_id
        if classes is None or any(cid < 0 or cid >= len(CLASS_NAMES) for cid in classes):
            raise ValueError("Expected Aavin seven-class detector output")
        detections.data["class_name"] = [CLASS_NAMES[cid] for cid in classes]
        sku_counts, dominant, verified, expected, _, _ = evaluate_crate_detections(
            detections.xyxy, detections.confidence, classes, *pil_img.size,
        )

        # Annotate image
        annotated_image = pil_img.copy()
        labels = [f"{name} {conf:.2f}" for name, conf in zip(detections.data["class_name"], detections.confidence, strict=True)]
        annotated_image = self.box_annotator.annotate(annotated_image, detections=detections)
        annotated_image = self.label_annotator.annotate(annotated_image, detections=detections, labels=labels)

        return {
            "image_path": image_path,
            "total_count": verified,
            "raw_optical_packets": sum(sku_counts.values()),
            "expected_packets": expected,
            "dominant_sku": dominant,
            "sku_counts": dict(sku_counts),
            "annotated_image": annotated_image,
        }


def main() -> None:
    args = parse_args()
    args.output_dir.mkdir(parents=True, exist_ok=True)

    inspector = PacketInspector(args.model, confidence=args.conf)

    source_path = Path(args.source)
    if source_path.is_file():
        image_paths = [source_path]
    elif source_path.is_dir():
        image_paths = sorted([p for p in source_path.glob("*") if p.suffix.lower() in {".jpg", ".jpeg", ".png", ".bmp", ".webp"}])
    else:
        raise FileNotFoundError(f"Source not found: {source_path}")

    print(f"\nProcessing {len(image_paths)} images from {source_path}...")
    for idx, img_path in enumerate(image_paths, start=1):
        result = inspector.inspect_image(img_path)
        stream = tempfile.NamedTemporaryFile(
            dir=args.output_dir, prefix=f"inspected_{img_path.stem}_",
            suffix=img_path.suffix, delete=False,
        )
        out_file = Path(stream.name)
        try:
            with stream:
                result["annotated_image"].save(stream)
        except Exception:
            out_file.unlink(missing_ok=True)
            raise

        counts_str = ", ".join(f"{k}: {v}" for k, v in result["sku_counts"].items()) or "None"
        print(f"[{idx}/{len(image_paths)}] {img_path.name}: Total={result['total_count']} ({counts_str}) -> Saved: {out_file.name}")

    print(f"\nInspection complete! Annotated results saved to: {args.output_dir}")


if __name__ == "__main__":
    main()
