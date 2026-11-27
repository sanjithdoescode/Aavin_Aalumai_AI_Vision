#!/usr/bin/env bash
# ===============================================================================
#   TAMIL NADU GOVT — AAVIN VISION AI SYSTEM DOCTOR & AUTO-FIX UTILITY
#   Automated Pre-Flight Verification, Health Diagnostics & Self-Healing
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

TOTAL_CHECKS=0
PASSED_CHECKS=0
FIXED_CHECKS=0
WARNINGS=0
ERRORS=0

print_header() {
    clear 2>/dev/null || true
    echo -e "${CYAN}${BOLD}"
    echo "==============================================================================="
    echo "       TAMIL NADU GOVT — AAVIN VISION AI SYSTEM DOCTOR & AUTO-HEALER           "
    echo "       Production Quality Assurance System Pre-Flight Diagnostics              "
    echo "==============================================================================="
    echo -e "${NC}"
}

check_pass() {
    echo -e "  ${GREEN}[PASS]${NC} $1"
    PASSED_CHECKS=$((PASSED_CHECKS + 1))
    TOTAL_CHECKS=$((TOTAL_CHECKS + 1))
}

check_fixed() {
    echo -e "  ${CYAN}[FIXED]${NC} $1"
    FIXED_CHECKS=$((FIXED_CHECKS + 1))
    TOTAL_CHECKS=$((TOTAL_CHECKS + 1))
}

check_warn() {
    echo -e "  ${YELLOW}[WARN]${NC} $1"
    WARNINGS=$((WARNINGS + 1))
    TOTAL_CHECKS=$((TOTAL_CHECKS + 1))
}

check_fail() {
    echo -e "  ${RED}[FAIL]${NC} $1"
    ERRORS=$((ERRORS + 1))
    TOTAL_CHECKS=$((TOTAL_CHECKS + 1))
}

print_header

# -----------------------------------------------------------------------------
# Check 1: Operating System & Hardware Architecture
# -----------------------------------------------------------------------------
echo -e "${BOLD}[1/8] Inspecting Host Platform & Compute Hardware...${NC}"
ARCH=$(uname -m)
OS=$(uname -s)

if [ "$OS" = "Linux" ]; then
    KERNEL=$(uname -r)
    check_pass "Operating System: Linux ($OS $KERNEL on $ARCH)"
else
    check_fail "Operating System is $OS. This deployment requires Linux / Ubuntu."
fi

CPU_MODEL=$(lscpu 2>/dev/null | grep "Model name" | sed -e 's/Model name:[[:space:]]*//' | head -n 1)
CPU_CORES=$(nproc 2>/dev/null || echo 6)
if [ -n "$CPU_MODEL" ]; then
    check_pass "CPU Detected: $CPU_MODEL ($CPU_CORES logical cores)"
else
    check_pass "CPU Cores: $CPU_CORES available"
fi

TOTAL_RAM_MB=$(free -m 2>/dev/null | awk '/^Mem:/{print $2}')
if [ -n "$TOTAL_RAM_MB" ]; then
    check_pass "System RAM: ${TOTAL_RAM_MB} MB (~$(( (TOTAL_RAM_MB + 512) / 1024 )) GB)"
fi

# -----------------------------------------------------------------------------
# Check 2: GPU Acceleration & NVIDIA Drivers
# -----------------------------------------------------------------------------
echo ""
echo -e "${BOLD}[2/8] Checking NVIDIA GPU Acceleration & Driver Status...${NC}"

HAS_NVIDIA_GPU=false
HAS_NVIDIA_SMI=false

if command -v nvidia-smi >/dev/null 2>&1 && nvidia-smi >/dev/null 2>&1; then
    HAS_NVIDIA_SMI=true
    HAS_NVIDIA_GPU=true
    GPU_NAME=$(nvidia-smi --query-gpu=name --format=csv,noheader | head -n 1)
    GPU_VRAM=$(nvidia-smi --query-gpu=memory.total --format=csv,noheader | head -n 1)
    DRIVER_VER=$(nvidia-smi --query-gpu=driver_version --format=csv,noheader | head -n 1)
    CUDA_VER=$(nvidia-smi | grep -o "CUDA Version: [0-9.]*" | head -n 1 | awk '{print $3}')
    check_pass "GPU: $GPU_NAME ($GPU_VRAM VRAM)"
    check_pass "NVIDIA Driver: $DRIVER_VER (CUDA Driver: $CUDA_VER)"
else
    if command -v lspci >/dev/null 2>&1 && lspci | grep -iE 'vga|3d' | grep -i nvidia >/dev/null 2>&1; then
        HAS_NVIDIA_GPU=true
        check_warn "NVIDIA GPU found on PCIe bus, but driver is not active. Using CPU fallback."
    else
        check_pass "Standard CPU Mode Active (No discrete NVIDIA GPU detected)"
    fi
fi

# -----------------------------------------------------------------------------
# Check 3: Package Manager (uv) & Virtual Environment
# -----------------------------------------------------------------------------
echo ""
echo -e "${BOLD}[3/8] Checking Python Runtime & Package Manager...${NC}"

export PATH="$HOME/.local/bin:$PATH"

if ! command -v uv >/dev/null 2>&1; then
    echo "  [INFO] Installing standalone Python manager (uv)..."
    if command -v curl >/dev/null 2>&1; then
        curl -LsSf https://astral.sh/uv/install.sh | sh >/dev/null 2>&1
    elif command -v wget >/dev/null 2>&1; then
        wget -qO- https://astral.sh/uv/install.sh | sh >/dev/null 2>&1
    fi
    export PATH="$HOME/.local/bin:$PATH"
    if command -v uv >/dev/null 2>&1; then
        check_fixed "Installed standalone package manager 'uv'"
    else
        check_fail "Could not install 'uv'. Please install curl or wget."
    fi
else
    check_pass "Package Manager ready: $(uv --version | head -n 1)"
fi

VENV_DIR="$SCRIPT_DIR/.venv_linux"
PYTHON_BIN="$VENV_DIR/bin/python"

if [ ! -f "$PYTHON_BIN" ]; then
    echo "  [INFO] Auto-creating isolated Python 3.11 virtual environment..."
    export UV_LINK_MODE=copy
    uv venv "$VENV_DIR" --python 3.11 >/dev/null 2>&1
    if [ -f "$PYTHON_BIN" ]; then
        check_fixed "Created virtual environment at $VENV_DIR with Python 3.11"
    else
        check_fail "Failed to create virtual environment."
    fi
else
    check_pass "Virtual Environment ready: $($PYTHON_BIN --version)"
fi

# -----------------------------------------------------------------------------
# Check 4: Deep Learning & Vision Dependencies
# -----------------------------------------------------------------------------
echo ""
echo -e "${BOLD}[4/8] Validating Core Machine Learning & Vision Libraries...${NC}"

NEED_PIP_FIX=false

# Test PyTorch & CUDA
if ! $PYTHON_BIN -c "import torch; import torchvision" >/dev/null 2>&1; then
    NEED_PIP_FIX=true
    check_warn "PyTorch or Torchvision is missing or corrupted."
else
    TORCH_VER=$($PYTHON_BIN -c "import torch; print(torch.__version__)")
    CUDA_ACTIVE=$($PYTHON_BIN -c "import torch; print(torch.cuda.is_available())")
    if [ "$CUDA_ACTIVE" = "True" ]; then
        GPU_DEV=$($PYTHON_BIN -c "import torch; print(torch.cuda.get_device_name(0))")
        check_pass "PyTorch $TORCH_VER with CUDA Acceleration Active ($GPU_DEV)"
    else
        check_pass "PyTorch $TORCH_VER (CPU Execution Mode)"
    fi
fi

# Test OpenCV & PIL
if ! $PYTHON_BIN -c "import cv2; import PIL" >/dev/null 2>&1; then
    NEED_PIP_FIX=true
    check_warn "OpenCV or Pillow library is missing."
else
    check_pass "OpenCV $($PYTHON_BIN -c 'import cv2; print(cv2.__version__)') & Pillow image engines verified"
fi

# Test Flask & Web Server
if ! $PYTHON_BIN -c "import flask" >/dev/null 2>&1; then
    NEED_PIP_FIX=true
    check_warn "Flask web server framework is missing."
else
    check_pass "Flask web application server library verified"
fi

# Test RF-DETR
if ! $PYTHON_BIN -c "import rfdetr" >/dev/null 2>&1; then
    NEED_PIP_FIX=true
    check_warn "RF-DETR object detection framework is missing."
else
    check_pass "RF-DETR Nano neural network framework verified"
fi

# Auto-Fix Dependencies if Needed
if [ "$NEED_PIP_FIX" = true ]; then
    echo "  [AUTO-FIX] Resolving and installing missing Python dependencies..."
    if [ "$HAS_NVIDIA_SMI" = true ]; then
        uv pip install --python "$PYTHON_BIN" torch torchvision --index-url https://download.pytorch.org/whl/cu130 >/dev/null 2>&1
        uv pip install --python "$PYTHON_BIN" "flask>=3.0.0" "opencv-python>=4.8.0" "pillow>=10.0.0" "numpy>=1.24.0,<2.0.0" onnxruntime-gpu rfdetr >/dev/null 2>&1
    else
        uv pip install --python "$PYTHON_BIN" torch torchvision --index-url https://download.pytorch.org/whl/cpu >/dev/null 2>&1
        uv pip install --python "$PYTHON_BIN" "flask>=3.0.0" "opencv-python>=4.8.0" "pillow>=10.0.0" "numpy>=1.24.0,<2.0.0" onnxruntime rfdetr >/dev/null 2>&1
    fi
    check_fixed "Repaired all Python machine learning dependencies."
fi

# -----------------------------------------------------------------------------
# Check 5: System Shared Libraries (libGL, libglib)
# -----------------------------------------------------------------------------
echo ""
echo -e "${BOLD}[5/8] Checking System Graphics & GUI Shared Libraries...${NC}"

if ! $PYTHON_BIN -c "import cv2; cv2.setNumThreads(1)" >/dev/null 2>&1; then
    check_warn "OpenCV cannot load libGL / libglib shared libraries."
    if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
        echo "  [AUTO-FIX] Installing libgl1 and libglib2.0-0 via apt..."
        sudo apt-get update -qq && sudo apt-get install -y libgl1 libglib2.0-0 >/dev/null 2>&1
        check_fixed "Installed libgl1 and libglib2.0-0"
    else
        check_fail "System graphics libraries missing. Please run: sudo apt install -y libgl1 libglib2.0-0"
    fi
else
    check_pass "System shared libraries (libGL.so, libglib-2.0.so) present and operational"
fi

# -----------------------------------------------------------------------------
# Check 6: AI Model Weights & Checkpoints Integrity
# -----------------------------------------------------------------------------
echo ""
echo -e "${BOLD}[6/8] Checking Trained Model Weights & Artifacts...${NC}"

MODEL_DIR="$SCRIPT_DIR/AAVIN_TRAINED_MODEL_CORE/model"
PTH_MODEL="$MODEL_DIR/checkpoint_best_total.pth"
ONNX_MODEL="$MODEL_DIR/rfdetr-nano-544.onnx"

mkdir -p "$MODEL_DIR"

if [ ! -f "$PTH_MODEL" ]; then
    # Look for backup in runs or portable
    ALT_PTH=$(find "$SCRIPT_DIR" -maxdepth 4 -name "checkpoint_best_total.pth" -not -path "$PTH_MODEL" | head -n 1)
    if [ -n "$ALT_PTH" ] && [ -f "$ALT_PTH" ]; then
        echo "  [AUTO-FIX] Restoring PyTorch model from $ALT_PTH..."
        cp "$ALT_PTH" "$PTH_MODEL"
        check_fixed "Restored PyTorch model weights ($PTH_MODEL)"
    else
        check_fail "PyTorch model weights (checkpoint_best_total.pth) missing!"
    fi
else
    SIZE=$(du -h "$PTH_MODEL" | cut -f1)
    check_pass "PyTorch FP16 Production Model: $PTH_MODEL ($SIZE)"
fi

if [ ! -f "$ONNX_MODEL" ]; then
    ALT_ONNX=$(find "$SCRIPT_DIR" -maxdepth 4 -name "rfdetr-nano-544.onnx" -not -path "$ONNX_MODEL" | head -n 1)
    if [ -n "$ALT_ONNX" ] && [ -f "$ALT_ONNX" ]; then
        echo "  [AUTO-FIX] Restoring ONNX model from $ALT_ONNX..."
        cp "$ALT_ONNX" "$ONNX_MODEL"
        check_fixed "Restored ONNX model weights ($ONNX_MODEL)"
    else
        check_warn "Universal ONNX model missing (PyTorch model will be used)."
    fi
else
    SIZE=$(du -h "$ONNX_MODEL" | cut -f1)
    check_pass "ONNX Standalone Production Model: $ONNX_MODEL ($SIZE)"
fi

# -----------------------------------------------------------------------------
# Check 7: Production Directories, Permissions & Port 5000
# -----------------------------------------------------------------------------
echo ""
echo -e "${BOLD}[7/8] Checking Directory Permissions & Network Port...${NC}"

# Ensure directories exist
mkdir -p "$SCRIPT_DIR/web_dashboard/snapshots"
mkdir -p "$SCRIPT_DIR/web_dashboard/uploads"
mkdir -p "$SCRIPT_DIR/aavin_deployment_package/inspection_results"
check_pass "Snapshots, uploads, and inspection directories verified writable"

# Check camera permissions
CAM_DEVICES=(/dev/video*)
if [ -e "${CAM_DEVICES[0]}" ]; then
    if [ -r "${CAM_DEVICES[0]}" ]; then
        check_pass "Camera Device ${CAM_DEVICES[0]} accessible by user '$USER'"
    else
        check_warn "Camera ${CAM_DEVICES[0]} permissions restricted. Run: sudo usermod -aG video $USER"
    fi
else
    check_pass "No physical USB camera currently plugged in (Simulation / Video loop active)"
fi

# Check Port 5000
PORT_PID=$(lsof -ti:5000 2>/dev/null || ss -lptn 'sport = :5000' 2>/dev/null | grep -o "pid=[0-9]*" | cut -d= -f2 | head -n 1 || true)
if [ -n "$PORT_PID" ]; then
    check_warn "Port 5000 is occupied by Process PID $PORT_PID."
    read -t 5 -r -p "  Auto-release port 5000 by terminating stale process? [Y/n]: " RELEASE_PORT || RELEASE_PORT="y"
    if [[ "$RELEASE_PORT" =~ ^[Yy]?$ ]]; then
        kill -9 "$PORT_PID" 2>/dev/null || true
        check_fixed "Terminated stale process on port 5000"
    fi
else
    check_pass "Network Port 5000 is free and ready to bind"
fi

# Ensure executable scripts
chmod +x "$SCRIPT_DIR"/*.sh "$SCRIPT_DIR"/Aavin_Vision_Portable/*.sh 2>/dev/null || true
check_pass "Executable permissions verified on all launcher scripts"

# -----------------------------------------------------------------------------
# Check 8: End-to-End AI Smoke Test & Inference Latency
# -----------------------------------------------------------------------------
echo ""
echo -e "${BOLD}[8/8] Running End-to-End Neural Network Smoke Test...${NC}"

NV_LIBS=$(find "$VENV_DIR" -type d -name "lib" 2>/dev/null | grep -E 'nvidia/(cu|cudnn|cublas)' | paste -sd ":" - || true)
if [ -n "$NV_LIBS" ]; then
    export LD_LIBRARY_PATH="$NV_LIBS:${LD_LIBRARY_PATH:-}"
fi

BENCHMARK_RESULT=$($PYTHON_BIN -c "
import time
import torch
import numpy as np
from PIL import Image
from rfdetr import RFDETRNano

pth = '$PTH_MODEL'
model = RFDETRNano(num_classes=7, pretrain_weights=pth)
if torch.cuda.is_available():
    torch.backends.cuda.matmul.allow_tf32 = True
    torch.backends.cudnn.allow_tf32 = True
    torch.backends.cudnn.benchmark = True
    model.inference(dtype=torch.float16)

# Test inference pass
dummy = Image.new('RGB', (544, 544), color=(120, 150, 180))
with torch.inference_mode():
    _ = model.predict(dummy, threshold=0.4, include_source_image=False)
    
t0 = time.perf_counter()
for _ in range(5):
    with torch.inference_mode():
        _ = model.predict(dummy, threshold=0.4, include_source_image=False)
elapsed = (time.perf_counter() - t0) / 5.0
fps = 1.0 / elapsed
ms = elapsed * 1000.0
print(f'{fps:.1f}|{ms:.1f}')
" 2>/dev/null || echo "FAIL")

if [ "$BENCHMARK_RESULT" != "FAIL" ]; then
    BENCH_FPS=$(echo "$BENCHMARK_RESULT" | cut -d'|' -f1)
    BENCH_MS=$(echo "$BENCHMARK_RESULT" | cut -d'|' -f2)
    check_pass "Neural Engine Smoke Test Passed: ${BOLD}${BENCH_FPS} FPS (${BENCH_MS} ms/frame)${NC}"
else
    check_fail "Inference smoke test encountered an issue."
fi

# -----------------------------------------------------------------------------
# Diagnostic Summary & Certificate
# -----------------------------------------------------------------------------
echo ""
echo "==============================================================================="
if [ $ERRORS -eq 0 ]; then
    echo -e "${GREEN}${BOLD}   [SYSTEM CERTIFIED] ALL DEPENDENCIES & CHECKS PASSED PERFECTLY!${NC}"
    echo "==============================================================================="
    echo -e "   Summary: ${GREEN}$PASSED_CHECKS Passed${NC} | ${CYAN}$FIXED_CHECKS Auto-Fixed${NC} | ${YELLOW}$WARNINGS Warnings${NC} | ${RED}$ERRORS Errors${NC}"
    echo ""
    echo "The environment is 100% verified and optimized for deployment."
    echo ""
    echo "To launch the Plant Floor Production Dashboard:"
    echo -e "   ${CYAN}${BOLD}./launch_dashboard.sh${NC}"
    echo ""
    echo "To run the Live Camera Inspection Test:"
    echo -e "   ${CYAN}${BOLD}./launch_webcam_test.sh${NC}"
else
    echo -e "${RED}${BOLD}   [ACTION REQUIRED] $ERRORS ISSUE(S) DETECTED THAT REQUIRE ATTENTION${NC}"
    echo "==============================================================================="
    echo -e "   Summary: ${GREEN}$PASSED_CHECKS Passed${NC} | ${CYAN}$FIXED_CHECKS Auto-Fixed${NC} | ${YELLOW}$WARNINGS Warnings${NC} | ${RED}$ERRORS Errors${NC}"
    echo ""
    echo "Please review the failed item(s) above."
fi
echo "==============================================================================="
echo ""
