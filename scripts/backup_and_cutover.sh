#!/usr/bin/env bash
# ===============================================================================
#   AAVIN VISION AI - SAFE BACKUP & RUST CUTOVER HELPER (DRY-RUN BY DEFAULT)
# ===============================================================================
# Safely snapshots SQLite WAL DB (using sqlite3 online backup via Python stdlib)
# and web_dashboard/frontend/dist before cutting over aavin-vision.service from
# Python Gunicorn to the Rust `aavin-server` binary.
#
# Usage:
#   ./scripts/backup_and_cutover.sh --dry-run          # default: verify preflight plan
#   ./scripts/backup_and_cutover.sh --backup           # write timestamped backup to backups/
#   ./scripts/backup_and_cutover.sh --apply            # backup + clear rollback + install + verify Rust
#   ./scripts/backup_and_cutover.sh --rollback         # switch service to Python + verify Python
#   ./scripts/backup_and_cutover.sh --verify rust|python  # verify active backend health/version

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
DATA_DIR="${AAVIN_DATA_DIR:-$PROJECT_ROOT/web_dashboard}"
DB_SRC="$DATA_DIR/aavin_production.db"
DIST_SRC="$PROJECT_ROOT/web_dashboard/frontend/dist"
RUST_BIN="$PROJECT_ROOT/rust_backend/target/release/aavin-server"
SERVICE_REPO="$PROJECT_ROOT/aavin-vision.service"
SERVICE_SYS="${AAVIN_SERVICE_SYS:-/etc/systemd/system/aavin-vision.service}"
OVERRIDE_DIR="${AAVIN_OVERRIDE_DIR:-/etc/systemd/system/aavin-vision.service.d}"
ROLLBACK_CONF="$OVERRIDE_DIR/rollback-python.conf"
HEALTH_SOCKET="${AAVIN_SOCKET_PATH:-/run/aavin-vision/gunicorn.sock}"
HEALTH_URL="${AAVIN_HEALTH_URL:-http://127.0.0.1:5000/healthz}"

MODE="dry-run"
VERIFY_TARGET="rust"
if [[ $# -gt 0 ]]; then
    case "$1" in
        --dry-run) MODE="dry-run" ;;
        --backup) MODE="backup" ;;
        --apply) MODE="apply" ;;
        --rollback) MODE="rollback" ;;
        --verify)
            MODE="verify"
            VERIFY_TARGET="${2:-rust}"
            if [[ "$VERIFY_TARGET" != "rust" && "$VERIFY_TARGET" != "python" ]]; then
                echo "Usage: $0 --verify [rust|python]" >&2
                exit 1
            fi
            ;;
        --help|-h)
            sed -n '2,15p' "$0"
            exit 0
            ;;
        *) echo "Unknown flag: $1" >&2; exit 1 ;;
    esac
fi

TS="$(date +%Y%m%d_%H%M%S)"
BACKUP_DIR="$PROJECT_ROOT/backups/pre_rust_cutover_$TS"

do_backup() {
    mkdir -p "$BACKUP_DIR"
    echo "[*] Backing up SQLite WAL database via online backup API -> $BACKUP_DIR/aavin_production.db"
    python3 - "$DB_SRC" "$BACKUP_DIR/aavin_production.db" <<'PY'
import sqlite3, sys
src_path, dst_path = sys.argv[1], sys.argv[2]
src = sqlite3.connect(f"file:{src_path}?mode=ro", uri=True)
dst = sqlite3.connect(dst_path)
with dst:
    src.backup(dst)
cnt = dst.execute("SELECT COUNT(*) FROM crates").fetchone()[0]
ok = dst.execute("PRAGMA quick_check").fetchone()[0]
dst.close()
src.close()
print(f"    Backup verified: crates={cnt}, quick_check={ok}")
if ok != "ok":
    sys.exit("Production database backup verification failed")
from pathlib import Path
journal = Path(src_path).with_name("pending_inspections.db")
if journal.is_file():
    src = sqlite3.connect(f"file:{journal}?mode=ro", uri=True)
    dst = sqlite3.connect(Path(dst_path).with_name(journal.name))
    src.backup(dst)
    if dst.execute("PRAGMA quick_check").fetchone()[0] != "ok":
        sys.exit("Inspection journal backup verification failed")
    print("    Pending inspections backed up:", dst.execute("SELECT COUNT(*) FROM pending").fetchone()[0])
    dst.close()
    src.close()
PY
    echo "[*] Backing up frontend/dist -> $BACKUP_DIR/frontend_dist"
    cp -a "$DIST_SRC" "$BACKUP_DIR/frontend_dist"
    if [[ -f "$SERVICE_SYS" ]]; then
        cp -a "$SERVICE_SYS" "$BACKUP_DIR/aavin-vision.service.prev"
    fi
    echo "[+] Backup complete: $BACKUP_DIR"
}

fetch_health_json() {
    if [[ -n "${AAVIN_HEALTH_URL:-}" ]]; then
        curl -sf --max-time 3 "$AAVIN_HEALTH_URL"
    elif [[ -S "$HEALTH_SOCKET" ]]; then
        curl -sf --max-time 3 --unix-socket "$HEALTH_SOCKET" http://localhost/healthz
    else
        curl -sf --max-time 3 "$HEALTH_URL"
    fi
}

verify_backend_health() {
    local expected="$1"
    local attempts="${AAVIN_VERIFY_ATTEMPTS:-20}"
    local sleep_s="${AAVIN_VERIFY_INTERVAL_SEC:-6}"
    local source="${AAVIN_VERIFY_SOURCE_KIND:-cctv}"
    local first_json="" second_json=""

    for ((i=1; i<=attempts; i++)); do
        if first_json="$(fetch_health_json 2>/dev/null)" &&
            sleep "$sleep_s" &&
            second_json="$(fetch_health_json 2>/dev/null)" &&
            python3 - "$expected" "$source" "$first_json" "$second_json" <<'VERIFY'
import json, sys
expected, source, *samples = sys.argv[1:]
first, second = map(json.loads, samples)
for sample in (first, second):
    version = str(sample.get("app_version", ""))
    provider = sample.get("inference_provider")
    if (not version or version.endswith("-rs") != (expected == "rust")
            or sample.get("status") != "ok" or sample.get("pipeline_status") != "LIVE"
            or sample.get("source_kind") != source
            or not isinstance(provider, str) or provider.lower() in ("", "none", "disabled", "initializing", "error", "unavailable")
            or (expected == "rust" and provider not in ("TensorRtFp16", "Cuda"))
            or not sample.get("inference_ready", False)
            or type(sample.get("source_frame_id")) is not int):
        sys.exit("Backend, source or inference is not ready")
if second["source_frame_id"] <= first["source_frame_id"]:
    sys.exit("No frame progress")
print(f"[OK] Verified {expected} backend: {version}, {provider}, {source}, frame={second['source_frame_id']}")
VERIFY
        then
            return 0
        fi
        sleep 1
    done
    echo "[ERROR] Backend verification failed for expected='$expected' after $attempts attempts." >&2
    return 1
}

check_preflight_item() {
    local ok="$1"
    local label="$2"
    if [[ "$ok" == "1" ]]; then
        echo "[OK] $label"
    else
        echo "[MISSING] $label"
        return 1
    fi
}

case "$MODE" in
    dry-run)
        echo "=== DRY RUN: Rust Cutover Preflight ==="
        check_preflight_item "$([[ -x "$RUST_BIN" ]] && echo 1 || echo 0)" "Rust binary: $RUST_BIN"
        check_preflight_item "$([[ -f "$DB_SRC" ]] && echo 1 || echo 0)" "Live DB: $DB_SRC"
        check_preflight_item "$([[ -f "$DIST_SRC/index.html" && -f "$DIST_SRC/monitor.html" ]] && echo 1 || echo 0)" "Frontend dist: $DIST_SRC"
        check_preflight_item "$([[ -f "$PROJECT_ROOT/model/rfdetr-nano-544.onnx" ]] && echo 1 || echo 0)" "ONNX model present"
        check_preflight_item "$([[ -f "$SERVICE_REPO" ]] && echo 1 || echo 0)" "Repo unit file: $SERVICE_REPO"
        echo ""
        echo "Steps that '--apply' will execute:"
        echo "  1. Online SQLite backup + frontend/dist snapshot -> $BACKUP_DIR"
        echo "  2. sudo rm -f \"$ROLLBACK_CONF\""
        echo "  3. sudo install -m 0644 \"$SERVICE_REPO\" \"$SERVICE_SYS\""
        echo "  4. sudo systemctl daemon-reload && sudo systemctl restart aavin-vision.service"
        echo "  5. Verify /healthz via socket '$HEALTH_SOCKET' (or '$HEALTH_URL') for Rust backend + frame progress"
        echo ""
        echo "Instant rollback command (keeps Python runtime available):"
        echo "  ./scripts/backup_and_cutover.sh --rollback"
        ;;
    backup)
        do_backup
        ;;
    apply)
        [[ -x "$RUST_BIN" ]] || { echo "[ERROR] Build release binary first: $RUST_BIN" >&2; exit 1; }
        do_backup
        sudo rm -f "$ROLLBACK_CONF"
        sudo install -m 0644 "$SERVICE_REPO" "$SERVICE_SYS"
        sudo systemctl daemon-reload
        sudo systemctl restart aavin-vision.service
        verify_backend_health "rust"
        ;;
    rollback)
        echo "[*] Rolling back aavin-vision.service to Python Gunicorn via systemd override..."
        sudo mkdir -p "$OVERRIDE_DIR"
        printf '[Service]\nEnvironment=AAVIN_BACKEND=python\n' | sudo tee "$ROLLBACK_CONF" >/dev/null
        sudo systemctl daemon-reload
        sudo systemctl restart aavin-vision.service
        verify_backend_health "python"
        ;;
    verify)
        verify_backend_health "$VERIFY_TARGET"
        ;;
esac
