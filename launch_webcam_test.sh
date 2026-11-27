#!/usr/bin/env bash
# ===============================================================================
#   AAVIN LIVE WEBCAM & PACKET INSPECTION TEST (UBUNTU / LINUX)
# ===============================================================================

set -e

# Terminal Colors
CYAN='\033[0;36m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
BOLD='\033[1m'
NC='\033[0m'

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

echo -e "${CYAN}${BOLD}"
echo "==============================================================================="
echo "       AAVIN MILK PACKET & CRATE INSPECTION — LIVE WEBCAM / VIDEO TEST         "
echo "==============================================================================="
echo -e "${NC}"

# Find Python in .venv_linux or .venv
PYTHON_BIN=""
if [ -f "$SCRIPT_DIR/.venv_linux/bin/python" ]; then
    PYTHON_BIN="$SCRIPT_DIR/.venv_linux/bin/python"
    VENV_DIR="$SCRIPT_DIR/.venv_linux"
elif [ -f "$SCRIPT_DIR/.venv/bin/python" ]; then
    PYTHON_BIN="$SCRIPT_DIR/.venv/bin/python"
    VENV_DIR="$SCRIPT_DIR/.venv"
else
    echo -e "${RED}[ERROR] Python virtual environment not found! Run ./install_dependencies.sh first.${NC}"
    exit 1
fi

# Configure CUDA & cuDNN libraries for ONNX & PyTorch
NV_LIBS=$(find "$VENV_DIR" -type d -name "lib" 2>/dev/null | grep -E 'nvidia/(cu|cudnn|cublas)' | paste -sd ":" - || true)
if [ -n "$NV_LIBS" ]; then
    export LD_LIBRARY_PATH="$NV_LIBS:${LD_LIBRARY_PATH:-}"
fi

# Detect Cameras
echo -e "${CYAN}Detected Video Capture Devices on this Linux PC:${NC}"
CAM_DEVICES=(/dev/video*)
if [ -e "${CAM_DEVICES[0]}" ]; then
    for dev in "${CAM_DEVICES[@]}"; do
        echo -e "   - Device: ${BOLD}$dev${NC}"
    done
else
    echo -e "   ${YELLOW}[Notice] No physical /dev/video* webcam found. You can test sample images or video files.${NC}"
fi

echo ""
echo "Select Mode to Run:"
echo "  [1] High-Speed GPU FP16 Mode (PyTorch ~60–200 FPS) [RECOMMENDED]"
echo "  [2] Standalone ONNX Mode (CUDA / CPU Accelerated)"
echo ""
read -r -p "Enter choice [1 or 2, default is 1]: " MODE
MODE=${MODE:-1}

echo ""
echo "Select Input Source:"
echo "  [c] Hi-Focus CCTV Camera (HIPC-T4515-ADLS-I2 @ 192.168.1.2) [RTSP / H.265]"
echo "  [0] Camera index 0 (/dev/video0 or default webcam)"
echo "  [1] Camera index 1 (/dev/video1 or external industrial camera)"
echo "  [s] Sample Test Image (sample_purple_crate_40pkts.jpg)"
echo ""
read -r -p "Enter source [default: c]: " SOURCE_CHOICE
SOURCE_CHOICE=${SOURCE_CHOICE:-c}

if [ "$SOURCE_CHOICE" = "s" ] || [ "$SOURCE_CHOICE" = "S" ]; then
    SOURCE="$SCRIPT_DIR/aavin_deployment_package/test_samples/sample_purple_crate_40pkts.jpg"
elif [ "$SOURCE_CHOICE" = "c" ] || [ "$SOURCE_CHOICE" = "C" ]; then
    SOURCE="cctv"
else
    SOURCE="$SOURCE_CHOICE"
fi

OUTPUT_DIR="$SCRIPT_DIR/aavin_deployment_package/inspection_results"
mkdir -p "$OUTPUT_DIR"

echo ""
echo -e "${CYAN}Interactive Keyboard Controls in the Camera Window:${NC}"
echo "  [q] or [ESC] : Quit inspection"
echo "  [s]          : Save snapshot to inspection_results and log to CSV"
echo "  [c]          : Toggle camera"
echo "  [+] or [-]   : Adjust detection confidence threshold live"
echo ""

if [ "$MODE" = "2" ]; then
    echo -e "${GREEN}Starting Standalone ONNX Mode...${NC}"
    ONNX_FILE="$SCRIPT_DIR/AAVIN_TRAINED_MODEL_CORE/model/rfdetr-nano-544.onnx"
    if [ ! -f "$ONNX_FILE" ]; then
        ONNX_FILE="$SCRIPT_DIR/aavin_deployment_package/rfdetr-nano-544.onnx"
    fi
    exec "$PYTHON_BIN" "$SCRIPT_DIR/aavin_deployment_package/aavin_inspector.py" \
        --model "$ONNX_FILE" \
        --source "$SOURCE" \
        --output-dir "$OUTPUT_DIR" \
        --conf 0.40
else
    echo -e "${GREEN}Starting High-Speed GPU FP16 Mode...${NC}"
    PTH_FILE="$SCRIPT_DIR/AAVIN_TRAINED_MODEL_CORE/model/checkpoint_best_total.pth"
    if [ ! -f "$PTH_FILE" ]; then
        PTH_FILE="$SCRIPT_DIR/runs/rfdetr_nano_v2/checkpoint_best_total.pth"
    fi
    exec "$PYTHON_BIN" "$SCRIPT_DIR/aavin_deployment_package/aavin_inspector.py" \
        --model "$PTH_FILE" \
        --source "$SOURCE" \
        --output-dir "$OUTPUT_DIR" \
        --conf 0.40
fi
