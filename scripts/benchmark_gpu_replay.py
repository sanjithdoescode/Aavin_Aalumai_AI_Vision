"""Replay a recording through the dashboard detector and tracker in isolation."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import time
from unittest.mock import patch


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("video", type=Path)
    parser.add_argument("--pipeline", choices=("legacy", "bound", "graph"), default="legacy")
    parser.add_argument("--paced", action="store_true", help="Wait for the source frame timestamps.")
    parser.add_argument("--frames", type=int, default=240)
    parser.add_argument("--start-frame", type=int, default=0)
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if args.frames < 1 or args.repeats < 1 or args.start_frame < 0:
        parser.error("Use positive frame and repeat counts and a nonnegative start frame")

    with tempfile.TemporaryDirectory(prefix="aavin-gpu-replay-") as scratch:
        os.environ["AAVIN_DATA_DIR"] = scratch
        os.environ["AAVIN_DISABLE_CAPTURE_START"] = "1"
        os.environ["AAVIN_CAMERA_SOURCE"] = "sim"
        os.environ["AAVIN_GPU_PIPELINE"] = args.pipeline
        sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "web_dashboard"))
        from app import ai_engine, camera_stream, CameraThreadReader, nvenc_hls, snapshot_writer, state, cv2, np

        try:
            if ai_engine.provider != "TensorrtExecutionProvider" or ai_engine.gpu_pipeline != args.pipeline:
                raise RuntimeError(f"Requested {args.pipeline}, got {ai_engine.provider}/{ai_engine.gpu_pipeline}")
            cap = cv2.VideoCapture(str(args.video))
            frames = []
            try:
                fps = cap.get(cv2.CAP_PROP_FPS)
                if fps <= 0:
                    raise RuntimeError(f"Cannot determine frame rate for {args.video}")
                if args.start_frame:
                    cap.set(cv2.CAP_PROP_POS_FRAMES, args.start_frame)
                for _ in range(args.frames):
                    ok, image = cap.read()
                    if not ok:
                        break
                    timestamp = cap.get(cv2.CAP_PROP_POS_MSEC) / 1000
                    if frames and timestamp <= frames[-1][0]:
                        timestamp = frames[-1][0] + 1 / fps
                    frames.append((timestamp, CameraThreadReader._normalize_frame(image)))
            finally:
                cap.release()
            if not frames:
                raise RuntimeError(f"No frames decoded from {args.video}")
            for _, image in frames[: min(len(frames), 20)]:
                ai_engine.predict_bgr(image, 0.4)
            for run in range(1, args.repeats + 1):
                camera_stream._reset_motion_detector()
                state.last_logged_time = 0.0
                checksum = hashlib.sha256()
                logged = []
                detector = []
                latency = []
                start = time.perf_counter()
                last_timestamp = frames[0][0] - 1 / fps

                def record_inspection(summary, _frame, out=logged):
                    out.append((summary["dominant_id"], summary["verified_packets"], summary["verdict"]))

                with patch.object(camera_stream, "log_crate", record_inspection):
                    for timestamp, image in frames:
                        due = start + timestamp - frames[0][0]
                        if args.paced:
                            time.sleep(max(0, due - time.perf_counter()))
                        t0 = time.perf_counter()
                        boxes, scores, classes = ai_engine.predict_bgr(image, 0.4)
                        detector.append((time.perf_counter() - t0) * 1000)
                        annotated, result = camera_stream._process_detections(
                            image.copy(), boxes, scores, classes, fps, detector[-1],
                            motion_dt=timestamp - last_timestamp, raw_frame_bgr=image,
                        )
                        latency.append((time.perf_counter() - (due if args.paced else t0)) * 1000)
                        last_timestamp = timestamp
                        outcome = {
                            key: result[key] for key in (
                                "crates_in_view", "dominant_id", "raw_optical_packets",
                                "verified_packets", "expected_packets", "verdict",
                                "active_in_roi", "active_in_gate", "active_is_scanning",
                            )
                        }
                        checksum.update(json.dumps(outcome).encode())
                        camera_stream._handle_crate_lifecycle(result, annotated, now=1 + timestamp - frames[0][0])
                print(json.dumps({
                    "run": run, "pipeline": args.pipeline, "paced": args.paced, "frames": len(frames),
                    "fps": round(len(frames) / (time.perf_counter() - start), 2),
                    "detector_p50_p95_ms": np.percentile(detector, [50, 95]).round(2).tolist(),
                    "result_p50_p95_ms": np.percentile(latency, [50, 95]).round(2).tolist(),
                    "result_checksum": checksum.hexdigest(),
                    "logged_crates": len(logged),
                    "log_checksum": hashlib.sha256(json.dumps(logged).encode()).hexdigest(),
                }), flush=True)
        finally:
            camera_stream.stop()
            snapshot_writer.stop()
            nvenc_hls.stop()


if __name__ == "__main__":
    main()
