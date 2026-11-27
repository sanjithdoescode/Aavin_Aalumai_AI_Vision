#!/usr/bin/env bash
# ===============================================================================
#   TAMIL NADU GOVT — AAVIN VISION AI PORTABLE UBUNTU / LINUX INSTALLER
#   Supports: NVIDIA RTX 5060 Ti / RTX 40 / 30 / 20 / GTX & CPU-only PCs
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
echo "       TAMIL NADU GOVT — AAVIN VISION AI PORTABLE UBUNTU INSTALLER             "
echo "==============================================================================="
echo -e "${NC}"

ARCH=$(uname -m)
echo -e "${CYAN}[*] Detecting System Architecture:${NC} $ARCH"

# Detect NVIDIA GPU
HAS_NVIDIA_SMI=false
GPU_NAME="Unknown"
if command -v nvidia-smi >/dev/null 2>&1 && nvidia-smi >/dev/null 2>&1; then
    HAS_NVIDIA_SMI=true
    GPU_NAME=$(nvidia-smi --query-gpu=name --format=csv,noheader | head -n 1)
    echo -e "    ${GREEN}[OK] NVIDIA GPU Detected: ${BOLD}$GPU_NAME${NC}"
fi

DEFAULT_MODE=1
if [ "$HAS_NVIDIA_SMI" = true ]; then
    DEFAULT_MODE=1
else
    DEFAULT_MODE=2
fi

if [ -t 0 ] && [ "$1" != "--auto" ]; then
    echo ""
    echo "Select Hardware Deployment Mode:"
    echo "  [1] NVIDIA GPU PC (RTX / GTX graphics card) - High-speed CUDA FP16 (60-200 FPS)"
    echo "  [2] Standard PC / Office Laptop (CPU / Any PC) - Lightweight ONNX Mode"
    echo ""
    read -r -p "Select mode [1 or 2, default: $DEFAULT_MODE]: " USER_MODE
    MODE=${USER_MODE:-$DEFAULT_MODE}
else
    MODE=$DEFAULT_MODE
fi

# Ensure uv package manager
export PATH="$HOME/.local/bin:$PATH"
if ! command -v uv >/dev/null 2>&1; then
    echo -e "    Installing standalone Python environment manager (uv)..."
    if command -v curl >/dev/null 2>&1; then
        curl -LsSf https://astral.sh/uv/install.sh | sh
    elif command -v wget >/dev/null 2>&1; then
        wget -qO- https://astral.sh/uv/install.sh | sh
    else
        echo -e "${RED}[ERROR] Neither 'curl' nor 'wget' found. Run: sudo apt install curl${NC}"
        exit 1
    fi
    export PATH="$HOME/.local/bin:$PATH"
fi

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

echo ""
echo -e "${CYAN}[*] Installing Production Dependencies...${NC}"

if [ "$MODE" = "1" ]; then
    echo -e "    Installing PyTorch with CUDA 13.0 support..."
    $PIP_CMD torch torchvision --index-url https://download.pytorch.org/whl/cu130
    echo -e "    Installing Vision Dashboard requirements, ONNX GPU, and RF-DETR..."
    $PIP_CMD -r "$SCRIPT_DIR/requirements.txt" onnxruntime-gpu rfdetr
else
    echo -e "    Installing lightweight CPU requirements (ONNX Runtime)..."
    $PIP_CMD -r "$SCRIPT_DIR/requirements.txt"
fi

# Make scripts executable
chmod +x "$SCRIPT_DIR"/*.sh 2>/dev/null || true

echo ""
echo -e "${GREEN}${BOLD}==============================================================================="
echo "   [SUCCESS] AAVIN VISION AI PORTABLE ENVIRONMENT IS READY!"
echo "===============================================================================${NC}"
echo ""
echo "To start the production dashboard:"
echo -e "   Run:  ${CYAN}${BOLD}./launch_dashboard.sh${NC}"
echo ""
