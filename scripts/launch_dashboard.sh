#!/usr/bin/env bash
# ===============================================================================
#   AAVIN DAIRY VISION AI - PRODUCTION DASHBOARD LAUNCHER (UBUNTU / LINUX)
# ===============================================================================
# Launches the compiled Rust `aavin-server` production backend (single-camera
# 5MP zero-copy NVDEC + TensorRT FP16) and ensures the React + Vite frontend
# bundle (`web_dashboard/frontend/dist`) is compiled and up to date.
#
# Optional flags:
#   --rust    (or AAVIN_BACKEND=rust)    Explicitly confirm Rust backend (default)
#   Any remaining arguments are forwarded directly to `aavin-server`.

set -e

CYAN='\033[0;36m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
BOLD='\033[1m'
NC='\033[0m'

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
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
if [[ "${1:-}" == "--python" || "${1:-}" == "--dev" ]]; then
    echo -e "${RED}[ERROR] $1 has been removed: the legacy Python/Flask backend is retired. Use Rust (default).${NC}" >&2
    exit 1
elif [[ "${1:-}" == "--rust" ]]; then
    BACKEND="rust"
    shift
fi

if [[ "$BACKEND" != "rust" ]]; then
    echo -e "${RED}[ERROR] Unsupported AAVIN_BACKEND='$BACKEND'. Only the Rust backend ('rust') is supported.${NC}" >&2
    exit 1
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

# Auto-build React + Vite frontend when dist/ is missing or older than source inputs
FRONTEND_DIR="$SCRIPT_DIR/web_dashboard/frontend"
DIST_DIR="$FRONTEND_DIR/dist"
NEEDS_FRONTEND_BUILD=0

if [[ ! -f "$DIST_DIR/index.html" || ! -f "$DIST_DIR/monitor.html" ]]; then
    NEEDS_FRONTEND_BUILD=1
else
    watch_paths=()
    for candidate in \
        "$FRONTEND_DIR/src" \
        "$FRONTEND_DIR/index.html" \
        "$FRONTEND_DIR/monitor.html" \
        "$FRONTEND_DIR/package.json" \
        "$FRONTEND_DIR/package-lock.json" \
        "$FRONTEND_DIR/vite.config.ts" \
        "$FRONTEND_DIR/tsconfig.json"; do
        if [[ -e "$candidate" ]]; then
            watch_paths+=("$candidate")
        fi
    done
    if [[ ${#watch_paths[@]} -gt 0 ]] && [[ -n "$(find "${watch_paths[@]}" -type f \( -newer "$DIST_DIR/index.html" -o -newer "$DIST_DIR/monitor.html" \) -print -quit 2>/dev/null)" ]]; then
        NEEDS_FRONTEND_BUILD=1
    fi
fi

if [[ "$NEEDS_FRONTEND_BUILD" -eq 1 ]]; then
    if command -v npm >/dev/null 2>&1; then
        echo -e "${CYAN}[*] Compiling optimized React + TypeScript UI bundle...${NC}"
        (
            cd "$FRONTEND_DIR"
            if [[ ! -d "$FRONTEND_DIR/node_modules" ]]; then
                npm ci
            fi
            npm run build
        )
    elif [[ ! -f "$DIST_DIR/index.html" || ! -f "$DIST_DIR/monitor.html" ]]; then
        echo -e "${RED}[ERROR] Frontend bundle missing in $DIST_DIR and npm is not installed.${NC}" >&2
        exit 1
    else
        echo -e "${YELLOW}[WARNING] Frontend sources look newer than $DIST_DIR, but npm is not installed; serving existing bundle.${NC}" >&2
    fi
fi

RUST_BIN="${AAVIN_RUST_BIN:-$SCRIPT_DIR/rust_backend/target/release/aavin-server}"
SITE_PKGS="$SCRIPT_DIR/.venv_linux/lib/python3.11/site-packages"
DATA_DIR_CHECK="${AAVIN_DATA_DIR:-$SCRIPT_DIR/web_dashboard}"

if [[ -e "$DATA_DIR_CHECK/.restore_swap_plan.json" ]]; then
    echo -e "${RED}[ERROR] Incomplete database restore swap plan found at $DATA_DIR_CHECK/.restore_swap_plan.json.${NC}" >&2
    echo -e "${RED}[ERROR] Run ./scripts/backup_and_cutover.sh --recover-swap before starting any backend.${NC}" >&2
    exit 1
fi

if [[ ! -x "$RUST_BIN" ]]; then
    echo -e "${RED}[ERROR] Rust binary missing/not executable: $RUST_BIN${NC}" >&2
    echo -e "${RED}[ERROR] Build with: cargo build --manifest-path rust_backend/Cargo.toml --release --bin aavin-server --locked${NC}" >&2
    exit 1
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

LD_LIBS="$SITE_PKGS/nvidia/cu13/lib:$SITE_PKGS/nvidia/cudnn/lib:$SITE_PKGS/tensorrt_libs:$SITE_PKGS/onnxruntime/capi:$SITE_PKGS/nvidia/cusparselt/lib:$SITE_PKGS/nvidia/nccl/lib:/usr/lib/x86_64-linux-gnu"
export LD_LIBRARY_PATH="$LD_LIBS:${LD_LIBRARY_PATH:-}"
export AAVIN_PROJECT_ROOT="$SCRIPT_DIR"
export AAVIN_DATA_DIR="${AAVIN_DATA_DIR:-$SCRIPT_DIR/web_dashboard}"
export AAVIN_CAMERA_SOURCE="${AAVIN_CAMERA_SOURCE:-cctv}"
echo -e "${GREEN}${BOLD}[*] Launching Rust Production Backend (aavin-server)...${NC}"
exec "$RUST_BIN" "$@"
