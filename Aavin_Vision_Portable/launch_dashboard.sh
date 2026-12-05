#!/usr/bin/env bash
# ===============================================================================
#   AAVIN DAIRY VISION AI - PORTABLE WEB DASHBOARD LAUNCHER (UBUNTU / LINUX)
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
echo "       AAVIN MILK VISION AI - QUALITY CONTROL & CRATE MONITOR SERVER           "
echo "==============================================================================="
echo -e "${NC}"
echo "Server URLs:"
echo -e "  - Localhost Dashboard:  ${BOLD}http://localhost:5000${NC}"
echo -e "  - Overhead Kiosk View:  ${BOLD}http://localhost:5000/monitor${NC}"
echo ""

PYTHON_BIN=""
if [ -f "$SCRIPT_DIR/.venv_linux/bin/python" ]; then
    PYTHON_BIN="$SCRIPT_DIR/.venv_linux/bin/python"
    VENV_DIR="$SCRIPT_DIR/.venv_linux"
elif [ -f "$SCRIPT_DIR/.venv/bin/python" ]; then
    PYTHON_BIN="$SCRIPT_DIR/.venv/bin/python"
    VENV_DIR="$SCRIPT_DIR/.venv"
else
    echo -e "${RED}[ERROR] Python virtual environment (.venv_linux) not found!${NC}"
    echo -e "${YELLOW}Please run './install_dependencies.sh' first to set up the environment.${NC}"
    echo ""
    read -r -p "Run installer now? [Y/n]: " RUN_INSTALL
    if [[ "$RUN_INSTALL" =~ ^[Yy]?$ ]]; then
        exec "$SCRIPT_DIR/install_dependencies.sh"
    else
        exit 1
    fi
fi

# Optimized thread allocation for AMD Ryzen 5 5500 (6 Cores / 12 Threads) & 16GB RAM
CPU_CORES=$(nproc 2>/dev/null || echo 6)
OPTIMAL_THREADS=$(( CPU_CORES > 4 ? 4 : 2 ))

export OMP_NUM_THREADS=$OPTIMAL_THREADS
export MKL_NUM_THREADS=$OPTIMAL_THREADS
# Keep OpenBLAS single-threaded: OpenBLAS ignores OMP_WAIT_POLICY=PASSIVE and its
# pthread pool spin-waits (~70ms per call), pegging 3 cores at 100% at 25-30 FPS.
export OPENBLAS_NUM_THREADS=1
export NUMEXPR_NUM_THREADS=$OPTIMAL_THREADS
export OMP_WAIT_POLICY=PASSIVE

# Configure CUDA & cuDNN runtime libraries
NV_LIBS=$(find "$VENV_DIR" -type d -name "lib" 2>/dev/null | grep -E 'nvidia/(cu|cudnn|cublas)' | paste -sd ":" - || true)
if [ -n "$NV_LIBS" ]; then
    export LD_LIBRARY_PATH="$NV_LIBS:${LD_LIBRARY_PATH:-}"
fi

if command -v nvidia-smi >/dev/null 2>&1 && nvidia-smi >/dev/null 2>&1; then
    GPU_INFO=$(nvidia-smi --query-gpu=name,memory.total --format=csv,noheader | head -n 1)
    echo -e "Hardware Acceleration: ${GREEN}${BOLD}$GPU_INFO${NC} [Ampere FP16 Tensor Cores Active]"
    echo -e "CPU Compute Threading:  ${GREEN}${BOLD}$CPU_CORES Cores ($OPTIMAL_THREADS Worker Threads Assigned)${NC}"
    echo ""
fi

echo -e "${CYAN}[*] Starting Vision AI Server...${NC}"
echo -e "${CYAN}[*] Opening web browser to http://localhost:5000...${NC}"

# Open browser in background
(
    sleep 2
    if command -v xdg-open >/dev/null 2>&1; then
        xdg-open "http://localhost:5000" >/dev/null 2>&1 || true
    elif command -v gio >/dev/null 2>&1; then
        gio open "http://localhost:5000" >/dev/null 2>&1 || true
    fi
) &

exec "$PYTHON_BIN" -u "$SCRIPT_DIR/web_dashboard/app.py"
