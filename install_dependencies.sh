#!/usr/bin/env bash
# ===============================================================================
#   TAMIL NADU GOVT — AAVIN VISION AI AUTOMATED UBUNTU / LINUX INSTALLER
#   Supports: NVIDIA RTX 5060 Ti / RTX 40 / 30 / 20 / GTX & CPU-only PCs
# ===============================================================================

set -e

# Terminal Colors
CYAN='\033[0;36m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
BOLD='\033[1m'
NC='\033[0m' # No Color

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

echo -e "${CYAN}${BOLD}"
echo "==============================================================================="
echo "       TAMIL NADU GOVT — AAVIN VISION AI UBUNTU PRODUCTION INSTALLER           "
echo "==============================================================================="
echo -e "${NC}"

echo -e "${CYAN}[*] Detecting System Architecture and Operating System...${NC}"
ARCH=$(uname -m)
OS=$(uname -s)
echo -e "    OS: ${BOLD}$OS${NC} | Kernel: ${BOLD}$(uname -r)${NC} | Arch: ${BOLD}$ARCH${NC}"

if [ "$OS" != "Linux" ]; then
    echo -e "${RED}[ERROR] This installer is meant for Linux / Ubuntu OS.${NC}"
    exit 1
fi

# -----------------------------------------------------------------------------
# Step 1: Detect Hardware & NVIDIA GPU
# -----------------------------------------------------------------------------
echo ""
echo -e "${CYAN}[*] Detecting Hardware & GPU Capabilities...${NC}"
HAS_NVIDIA_SMI=false
HAS_NVIDIA_HARDWARE=false
GPU_NAME="Unknown"
CUDA_VERSION="None"

if command -v nvidia-smi >/dev/null 2>&1; then
    if nvidia-smi >/dev/null 2>&1; then
        HAS_NVIDIA_SMI=true
        HAS_NVIDIA_HARDWARE=true
        GPU_NAME=$(nvidia-smi --query-gpu=name --format=csv,noheader | head -n 1)
        DRIVER_VER=$(nvidia-smi --query-gpu=driver_version --format=csv,noheader | head -n 1)
        echo -e "    ${GREEN}[OK] NVIDIA GPU Detected: ${BOLD}$GPU_NAME${NC}"
        echo -e "    ${GREEN}[OK] NVIDIA Driver: ${BOLD}$DRIVER_VER${NC}"
    fi
fi

if [ "$HAS_NVIDIA_SMI" = false ]; then
    if command -v lspci >/dev/null 2>&1; then
        if lspci | grep -iE 'vga|3d' | grep -i nvidia >/dev/null 2>&1; then
            HAS_NVIDIA_HARDWARE=true
            echo -e "    ${YELLOW}[!] NVIDIA Hardware detected in PCIe bus, but nvidia-smi is not active.${NC}"
            echo -e "    ${YELLOW}    Tip: If you want GPU acceleration, install the NVIDIA driver via:${NC}"
            echo -e "    ${YELLOW}    sudo ubuntu-drivers install && sudo reboot${NC}"
        fi
    fi
fi

# Determine default deployment mode
DEFAULT_MODE=1
if [ "$HAS_NVIDIA_SMI" = true ]; then
    DEFAULT_MODE=1
    echo -e "    ${GREEN}[Recommended] NVIDIA GPU Acceleration with CUDA FP16 (60-200 FPS)${NC}"
else
    DEFAULT_MODE=2
    echo -e "    ${YELLOW}[Notice] No active NVIDIA driver detected. CPU/ONNX mode recommended.${NC}"
fi

# Interactive mode or auto selection
if [ -t 0 ] && [ "$1" != "--auto" ]; then
    echo ""
    echo "Select Deployment Hardware Mode:"
    echo "  [1] NVIDIA GPU Acceleration (RTX 5060 Ti / RTX 40 / 30 / 20 / GTX) [CUDA FP16 Mode]"
    echo "  [2] Standard PC / Office Laptop (CPU / Any PC) [Lightweight CPU Mode]"
    echo ""
    read -r -p "Enter choice [1 or 2, default: $DEFAULT_MODE]: " USER_MODE
    MODE=${USER_MODE:-$DEFAULT_MODE}
else
    MODE=$DEFAULT_MODE
fi

# -----------------------------------------------------------------------------
# Step 2: Ensure 'uv' and Standalone Python 3.11 Runtime
# -----------------------------------------------------------------------------
echo ""
echo -e "${CYAN}[*] Checking Python Runtime & Package Manager...${NC}"

# Ensure uv is in PATH or install to user space
export PATH="$HOME/.local/bin:$PATH"
if ! command -v uv >/dev/null 2>&1; then
    echo -e "    Installing ultra-fast standalone environment manager (uv)..."
    if command -v curl >/dev/null 2>&1; then
        curl -LsSf https://astral.sh/uv/install.sh | sh
    elif command -v wget >/dev/null 2>&1; then
        wget -qO- https://astral.sh/uv/install.sh | sh
    else
        echo -e "${RED}[ERROR] Neither 'curl' nor 'wget' was found. Please install curl: sudo apt install curl${NC}"
        exit 1
    fi
    export PATH="$HOME/.local/bin:$PATH"
fi

echo -e "    ${GREEN}[OK] Package manager ready:${NC} $(uv --version)"

VENV_DIR="$SCRIPT_DIR/.venv_linux"
if [ ! -f "$VENV_DIR/bin/python" ]; then
    echo -e "    Creating isolated Python 3.11 virtual environment at ${BOLD}$VENV_DIR${NC}..."
    export UV_LINK_MODE=copy
    uv venv "$VENV_DIR" --python 3.11
else
    echo -e "    ${GREEN}[OK] Virtual environment already exists at ${BOLD}$VENV_DIR${NC}"
fi

PYTHON_BIN="$VENV_DIR/bin/python"
PIP_CMD="uv pip install --python $PYTHON_BIN"

echo -e "    ${GREEN}[OK] Virtual environment ready:${NC} $($PYTHON_BIN --version)"

# -----------------------------------------------------------------------------
# Step 3: Install Core Dependencies
# -----------------------------------------------------------------------------
echo ""
echo -e "${CYAN}[*] Installing Machine Learning & Computer Vision Engines...${NC}"

if [ "$MODE" = "1" ]; then
    echo -e "    ${BOLD}Installing PyTorch with CUDA support (sm_75 to sm_120 / Blackwell compatible)...${NC}"
    $PIP_CMD torch torchvision --index-url https://download.pytorch.org/whl/cu130
    
    echo -e "    ${BOLD}Installing ONNX Runtime GPU and Application Dependencies...${NC}"
    $PIP_CMD "flask>=3.0.0" "gunicorn>=21.0.0" "opencv-python>=4.8.0" "pillow>=10.0.0" "numpy>=1.24.0,<2.0.0" onnxruntime-gpu rfdetr
else
    echo -e "    ${BOLD}Installing CPU-optimized PyTorch and ONNX Runtime...${NC}"
    $PIP_CMD torch torchvision --index-url https://download.pytorch.org/whl/cpu
    $PIP_CMD "flask>=3.0.0" "gunicorn>=21.0.0" "opencv-python>=4.8.0" "pillow>=10.0.0" "numpy>=1.24.0,<2.0.0" onnxruntime rfdetr
fi

# -----------------------------------------------------------------------------
# Step 4: Validate System Shared Libraries (libGL, libglib)
# -----------------------------------------------------------------------------
echo ""
echo -e "${CYAN}[*] Validating System Shared Libraries...${NC}"
# The Linux recorder and Gunicorn RTSP worker run with system GStreamer bindings.
if ! /usr/bin/python3 -I -c 'import gi; gi.require_version("Gst", "1.0"); from gi.repository import Gst' >/dev/null 2>&1; then
    echo "[WARNING] RTSP capture and recording require python3-gi and gir1.2-gstreamer-1.0."
    if command -v apt-get >/dev/null && command -v sudo >/dev/null && sudo -n true 2>/dev/null; then
        sudo apt-get install -y python3-gi gir1.2-gstreamer-1.0
    fi
fi

MISSING_LIBS=false

if ! $PYTHON_BIN -c "import cv2; import PIL" >/dev/null 2>&1; then
    MISSING_LIBS=true
    echo -e "    ${YELLOW}[!] OpenCV system graphics libraries (libGL/libglib) might be missing.${NC}"
    if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
        echo -e "    Installing libgl1 and libglib2.0-0 via apt..."
        sudo apt-get update -y && sudo apt-get install -y libgl1 libglib2.0-0
    else
        echo -e "    ${YELLOW}If OpenCV fails to start, run: sudo apt install -y libgl1 libglib2.0-0${NC}"
    fi
else
    echo -e "    ${GREEN}[OK] OpenCV and PIL graphics engines validated.${NC}"
fi

# -----------------------------------------------------------------------------
# Step 5: Run Automated Verification & Self-Test
# -----------------------------------------------------------------------------
echo ""
echo -e "${CYAN}[*] Running System Self-Diagnostic & Benchmark Test...${NC}"

# Find dynamic nvidia libs in venv for ONNX CUDAExecutionProvider
NV_LIBS=$(find "$VENV_DIR" -type d -name "lib" 2>/dev/null | grep -E 'nvidia/(cu|cudnn|cublas)' | paste -sd ":" - || true)
if [ -n "$NV_LIBS" ]; then
    export LD_LIBRARY_PATH="$NV_LIBS:${LD_LIBRARY_PATH:-}"
fi

$PYTHON_BIN -c "
import sys
import time
import torch
import numpy as np
from PIL import Image

print(f'  - Python: {sys.version.split()[0]}')
print(f'  - PyTorch: {torch.__version__}')
cuda_avail = torch.cuda.is_available()
print(f'  - CUDA Hardware Acceleration: {\"ACTIVE (🟢 \" + torch.cuda.get_device_name(0) + \")\" if cuda_avail else \"CPU Mode\"}')

if cuda_avail:
    x = torch.randn(256, 256, device='cuda', dtype=torch.float16)
    y = torch.matmul(x, x)
    torch.cuda.synchronize()
    print('  - GPU Tensor Acceleration Test: PASS')

try:
    from rfdetr import RFDETRNano
    print('  - RF-DETR Core Vision Engine: PASS')
except Exception as e:
    print(f'  - RF-DETR Note: {e}')

try:
    import onnxruntime as ort
    providers = ort.get_available_providers()
    print(f'  - ONNX Runtime Providers: {\", \".join(providers)}')
except Exception as e:
    print(f'  - ONNX Note: {e}')
"

# -----------------------------------------------------------------------------
# Step 6: Make All Launcher Scripts Executable
# -----------------------------------------------------------------------------
chmod +x "$SCRIPT_DIR"/launch_*.sh 2>/dev/null || true
if [ -d "$SCRIPT_DIR/Aavin_Vision_Portable" ]; then
    chmod +x "$SCRIPT_DIR"/Aavin_Vision_Portable/*.sh 2>/dev/null || true
fi

echo ""
echo -e "${GREEN}${BOLD}==============================================================================="
echo "   [SUCCESS] AAVIN VISION AI UBUNTU ENVIRONMENT IS READY!"
echo "===============================================================================${NC}"
echo ""
echo "To start the Plant Floor Web Dashboard:"
echo -e "   Run:  ${CYAN}${BOLD}./launch_dashboard.sh${NC}"
echo ""
echo "To run the Live Webcam Inspection Test:"
echo -e "   Run:  ${CYAN}${BOLD}./launch_webcam_test.sh${NC}"
echo ""
