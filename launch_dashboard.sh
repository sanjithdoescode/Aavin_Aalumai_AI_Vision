#!/usr/bin/env bash
# ===============================================================================
#   AAVIN DAIRY VISION AI - PRODUCTION DASHBOARD LAUNCHER (UBUNTU / LINUX)
# ===============================================================================
# Defaults to the compiled Rust `aavin-server` release binary (single-camera
# 5MP zero-copy NVDEC + TensorRT FP16).
#
# Rollback / fallback flags (retained for 1-week post-cutover window):
#   --python  (or AAVIN_BACKEND=python)  Launch legacy Python Gunicorn server
#   --dev     (or AAVIN_BACKEND=dev)     Launch legacy Python Flask dev server
#   --rust    (or AAVIN_BACKEND=rust)    Force Rust backend

set -e

CYAN='\033[0;36m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
BOLD='\033[1m'
NC='\033[0m'

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

# Load operator-managed environment file if present and readable (never sourced when /dev/null)
ENV_CANDIDATE="${AAVIN_ENV_FILE:-/etc/aavin-vision/aavin-vision.env}"
if [[ "$ENV_CANDIDATE" != "/dev/null" && -f "$ENV_CANDIDATE" && -r "$ENV_CANDIDATE" ]]; then
    set -a
    # shellcheck disable=SC1090
    source "$ENV_CANDIDATE"
    set +a
elif [[ "${AAVIN_ENV_FILE:-}" != "/dev/null" && -f "$SCRIPT_DIR/.env" && -r "$SCRIPT_DIR/.env" ]]; then
    set -a
    # shellcheck disable=SC1091
    source "$SCRIPT_DIR/.env"
    set +a
fi

BACKEND="${AAVIN_BACKEND:-rust}"
if [[ "${1:-}" == "--python" ]]; then
    BACKEND="python"
    shift
elif [[ "${1:-}" == "--dev" ]]; then
    BACKEND="dev"
    shift
elif [[ "${1:-}" == "--rust" ]]; then
    BACKEND="rust"
    shift
fi

echo -e "${CYAN}${BOLD}"
echo "==============================================================================="
echo "       AAVIN MILK VISION AI - QUALITY CONTROL & CRATE MONITOR SERVER           "
echo "==============================================================================="
echo -e "${NC}"
echo "Server URLs:"
echo -e "  - Localhost Dashboard:  ${BOLD}http://localhost:${AAVIN_PORT:-5000}${NC}"
echo -e "  - Overhead Kiosk View:  ${BOLD}http://localhost:${AAVIN_PORT:-5000}/monitor${NC}"
echo ""

# Auto-build React + Vite frontend if dist is missing
if [ ! -d "$SCRIPT_DIR/web_dashboard/frontend/dist" ] && command -v npm >/dev/null 2>&1; then
    echo -e "${CYAN}[*] Compiling optimized React + TypeScript UI bundle...${NC}"
    (cd "$SCRIPT_DIR/web_dashboard/frontend" && npm run build)
fi

RUST_BIN="${AAVIN_RUST_BIN:-$SCRIPT_DIR/rust_backend/target/release/aavin-server}"
SITE_PKGS="$SCRIPT_DIR/.venv_linux/lib/python3.11/site-packages"
DATA_DIR_CHECK="${AAVIN_DATA_DIR:-$SCRIPT_DIR/web_dashboard}"

if [[ -e "$DATA_DIR_CHECK/.restore_swap_plan.json" ]]; then
    echo -e "${RED}[ERROR] Incomplete database restore swap plan found at $DATA_DIR_CHECK/.restore_swap_plan.json.${NC}" >&2
    echo -e "${RED}[ERROR] Run ./scripts/backup_and_cutover.sh --recover-swap before starting any backend.${NC}" >&2
    exit 1
fi

if [[ "$BACKEND" == "rust" ]]; then
    if [[ ! -x "$RUST_BIN" ]]; then
        echo -e "${RED}[ERROR] BACKEND=rust requested, but Rust binary missing/not executable: $RUST_BIN${NC}" >&2
        echo -e "${RED}[ERROR] Refusing automatic fallback to Python backend to protect shared journal compatibility.${NC}" >&2
        exit 1
    fi
fi

# Restrict newly created database, upload, log, and runtime file modes
umask 0007

# Open browser only for interactive desktop launches (skip under systemd / Unix socket mode)
if [[ "${AAVIN_USE_SOCKET:-0}" != "1" && -n "${DISPLAY:-${WAYLAND_DISPLAY:-}}" && "${AAVIN_NO_BROWSER:-0}" != "1" ]]; then
    (
        sleep 2
        if command -v xdg-open >/dev/null 2>&1; then
            xdg-open "http://localhost:${AAVIN_PORT:-5000}" >/dev/null 2>&1 || true
        elif command -v gio >/dev/null 2>&1; then
            gio open "http://localhost:${AAVIN_PORT:-5000}" >/dev/null 2>&1 || true
        fi
    ) &
fi

if [[ "$BACKEND" == "rust" ]]; then
    LD_LIBS="$SITE_PKGS/nvidia/cu13/lib:$SITE_PKGS/nvidia/cudnn/lib:$SITE_PKGS/tensorrt_libs:$SITE_PKGS/onnxruntime/capi:$SITE_PKGS/nvidia/cusparselt/lib:$SITE_PKGS/nvidia/nccl/lib:/usr/lib/x86_64-linux-gnu"
    export LD_LIBRARY_PATH="$LD_LIBS:${LD_LIBRARY_PATH:-}"
    export AAVIN_PROJECT_ROOT="$SCRIPT_DIR"
    export AAVIN_DATA_DIR="${AAVIN_DATA_DIR:-$SCRIPT_DIR/web_dashboard}"
    export AAVIN_CAMERA_SOURCE="${AAVIN_CAMERA_SOURCE:-cctv}"
    echo -e "${GREEN}${BOLD}[*] Launching Rust Production Backend (aavin-server)...${NC}"
    exec "$RUST_BIN" "$@"
fi

# Legacy Python rollback path (--python / AAVIN_BACKEND=python / --dev)
PYTHON_BIN=""
if [ -f "$SCRIPT_DIR/.venv_linux/bin/python" ]; then
    PYTHON_BIN="$SCRIPT_DIR/.venv_linux/bin/python"
    VENV_DIR="$SCRIPT_DIR/.venv_linux"
elif [ -f "$SCRIPT_DIR/.venv/bin/python" ]; then
    PYTHON_BIN="$SCRIPT_DIR/.venv/bin/python"
    VENV_DIR="$SCRIPT_DIR/.venv"
else
    echo -e "${RED}[ERROR] Python virtual environment not found!${NC}"
    exit 1
fi

CPU_CORES=$(nproc 2>/dev/null || echo 6)
OPTIMAL_THREADS=$(( CPU_CORES > 4 ? 4 : 2 ))
export OMP_NUM_THREADS=$OPTIMAL_THREADS
export MKL_NUM_THREADS=$OPTIMAL_THREADS
export OPENBLAS_NUM_THREADS=1
export NUMEXPR_NUM_THREADS=$OPTIMAL_THREADS
export OMP_WAIT_POLICY=PASSIVE
export PYTORCH_CUDA_ALLOC_CONF="expandable_segments:True"

NV_LIBS=$(find "$VENV_DIR" -type d -name "lib" 2>/dev/null | grep -E 'nvidia/(cu|cudnn|cublas)' | paste -sd ":" - || true)
if [ -n "$NV_LIBS" ]; then
    export LD_LIBRARY_PATH="$NV_LIBS:${LD_LIBRARY_PATH:-}"
fi

if [[ "$BACKEND" == "dev" ]]; then
    echo -e "${YELLOW}[*] Launching legacy Flask development server (--dev)...${NC}"
    exec "$PYTHON_BIN" -u "$SCRIPT_DIR/web_dashboard/app.py"
fi

echo -e "${YELLOW}${BOLD}[*] Launching legacy Python WSGI Server (Gunicorn rollback path)...${NC}"
cd "$SCRIPT_DIR/web_dashboard"
exec "$PYTHON_BIN" -m gunicorn -c "$SCRIPT_DIR/web_dashboard/gunicorn.conf.py" app:app
