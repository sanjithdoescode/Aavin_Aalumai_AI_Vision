#!/bin/bash
# Aavin Aalumai Launch Video - 1-Click GPU Renderer
# Renders 90-second 1080p 60 FPS Apple-style launch video using local NVIDIA RTX GPU

set -e

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
VIDEO_DIR="$DIR/aavin_launch_video"

echo "=========================================================="
echo "  AAVIN AALUMAI (EMS) — PRODUCT LAUNCH VIDEO RENDERER"
echo "  Hardware Acceleration: NVIDIA NVENC (RTX 3050)"
echo "  Target: 1080p @ 60 FPS (40 Seconds / 2,400 Frames)"
echo "=========================================================="

cd "$VIDEO_DIR"

# Ensure output directory exists
mkdir -p out

echo ""
echo "[1/2] Verifying audio soundtrack..."
if [ ! -f "public/audio/aavin_instrumental_soundtrack.mp3" ]; then
    echo "Synthesizing 90-second master soundtrack..."
    "$DIR/.venv_linux/bin/python" generate_soundtrack.py
fi

echo ""
echo "[2/2] Rendering Master Video via Remotion (GPU NVENC)..."
npx remotion render src/index.ts AavinAalumaiLaunch out/Aavin_Aalumai_Launch_Master.mp4 \
    --hardware-acceleration=if-possible \
    --concurrency=6

echo ""
echo "=========================================================="
echo "  Render Complete!"
echo "  Output Video: $VIDEO_DIR/out/Aavin_Aalumai_Launch_Master.mp4"
echo "=========================================================="
