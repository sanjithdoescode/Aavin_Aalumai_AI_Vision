#!/bin/bash
# Aavin Aalumai Launch Video - 1-Click GPU Renderer
# Render the registered launch composition with optional hardware acceleration.

set -e

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VIDEO_DIR="$DIR/aavin_launch_video"

echo "=========================================================="
echo "  AAVIN AALUMAI (EMS) — PRODUCT LAUNCH VIDEO RENDERER"
echo "  Requesting hardware acceleration when supported"
node "$VIDEO_DIR/check-composition.mjs"
echo "=========================================================="

cd "$VIDEO_DIR"

# Ensure output directory exists
mkdir -p out

echo ""
echo "[1/2] Verifying audio soundtrack..."
if [ ! -f "public/audio/aavin_instrumental_soundtrack.mp3" ]; then
    echo "Synthesizing the master soundtrack..."
    "$DIR/.venv_linux/bin/python" generate_soundtrack.py
fi

echo ""
echo "[2/2] Rendering master video via Remotion..."
npx remotion render src/index.ts AavinAalumaiLaunch out/Aavin_Aalumai_Launch_Master.mp4 \
    --hardware-acceleration=if-possible \
    --concurrency=6

echo ""
echo "=========================================================="
echo "  Render Complete!"
echo "  Output Video: $VIDEO_DIR/out/Aavin_Aalumai_Launch_Master.mp4"
echo "=========================================================="
