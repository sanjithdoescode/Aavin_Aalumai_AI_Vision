#!/usr/bin/env bash
# ===============================================================================
#   AAVIN DAIRY VISION AI - PRODUCTION WEB DASHBOARD LAUNCHER (UBUNTU / LINUX)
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

# Find Python in .venv_linux or .venv
PYTHON_BIN=""
if [ -f "$SCRIPT_DIR/.venv_linux/bin/python" ]; then
    PYTHON_BIN="$SCRIPT_DIR/.venv_linux/bin/python"
    VENV_DIR="$SCRIPT_DIR/.venv_linux"
elif [ -f "$SCRIPT_DIR/.venv/bin/python" ]; then
    PYTHON_BIN="$SCRIPT_DIR/.venv/bin/python"
    VENV_DIR="$SCRIPT_DIR/.venv"
else
    echo -e "${RED}[ERROR] Python virtual environment not found!${NC}"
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
export PYTORCH_CUDA_ALLOC_CONF="expandable_segments:True"

# Automatically configure CUDA and cuDNN runtime libraries for ONNX & PyTorch
NV_LIBS=$(find "$VENV_DIR" -type d -name "lib" 2>/dev/null | grep -E 'nvidia/(cu|cudnn|cublas)' | paste -sd ":" - || true)
if [ -n "$NV_LIBS" ]; then
    export LD_LIBRARY_PATH="$NV_LIBS:${LD_LIBRARY_PATH:-}"
fi

if command -v nvidia-smi >/dev/null 2>&1 && nvidia-smi >/dev/null 2>&1; then
    GPU_INFO=$(nvidia-smi --query-gpu=name,memory.total --format=csv,noheader | head -n 1)
    echo -e "Hardware Acceleration: ${GREEN}${BOLD}$GPU_INFO${NC} [Ampere FP16 Tensor Cores Active]"
    echo -e "CPU Compute Threading:  ${GREEN}${BOLD}$CPU_CORES Cores ($OPTIMAL_THREADS Worker Threads Assigned)${NC}"
    if (exec 3<>/dev/tcp/192.168.1.2/554) 2>/dev/null; then
        exec 3<&- 3>&-
        echo -e "CCTV IP Camera Stream:  ${GREEN}${BOLD}192.168.1.2:554 [Hi-Focus HIPC-T4515-ADLS-I2 ONLINE]${NC}"
    else
        echo -e "CCTV IP Camera Stream:  ${YELLOW}192.168.1.2:554 [Awaiting Ethernet Link]${NC}"
    fi
    echo ""
fi

echo -e "${CYAN}[*] Starting Vision AI Server...${NC}"

# Auto-build React + Vite frontend if dist is missing
if [ ! -d "$SCRIPT_DIR/web_dashboard/frontend/dist" ] && command -v npm >/dev/null 2>&1; then
    echo -e "${CYAN}[*] Compiling optimized React + TypeScript UI bundle...${NC}"
    (cd "$SCRIPT_DIR/web_dashboard/frontend" && npm run build)
fi

echo -e "${CYAN}[*] Opening web browser to http://localhost:5000...${NC}"

# Open browser in background after short delay
(
    sleep 2
    if command -v xdg-open >/dev/null 2>&1; then
        xdg-open "http://localhost:5000" >/dev/null 2>&1 || true
    elif command -v gio >/dev/null 2>&1; then
        gio open "http://localhost:5000" >/dev/null 2>&1 || true
    fi
) &

# Production WSGI Server Launch (Gunicorn with gthread worker pool)
# Run with '--dev' to use fallback Flask development server
if [[ "$1" == "--dev" ]]; then
    echo -e "${YELLOW}[*] Launching development Flask server (--dev flag requested)...${NC}"
    exec "$PYTHON_BIN" -u "$SCRIPT_DIR/web_dashboard/app.py"
fi

# Ensure Gunicorn is available in the virtual environment
if ! "$PYTHON_BIN" -c "import gunicorn" >/dev/null 2>&1; then
    echo -e "${YELLOW}[*] Installing Gunicorn WSGI server into $VENV_DIR...${NC}"
    if command -v uv >/dev/null 2>&1; then
        uv pip install --python "$PYTHON_BIN" gunicorn
    else
        "$PYTHON_BIN" -m pip install gunicorn
    fi
fi

echo -e "${GREEN}${BOLD}[*] Launching Production WSGI Server (Gunicorn gthread pool)...${NC}"
cd "$SCRIPT_DIR/web_dashboard"
exec "$PYTHON_BIN" -m gunicorn -c "$SCRIPT_DIR/web_dashboard/gunicorn.conf.py" app:app
