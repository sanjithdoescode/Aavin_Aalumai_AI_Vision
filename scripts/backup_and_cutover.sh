#!/usr/bin/env bash
# ===============================================================================
#   AAVIN VISION AI - SAFE BACKUP & RUST CUTOVER HELPER (DRY-RUN BY DEFAULT)
# ===============================================================================
# Safely snapshots SQLite WAL DB (using sqlite3 online backup via Python stdlib)
# and web_dashboard/frontend/dist before cutting over aavin-vision.service from
# Python Gunicorn to the Rust `aavin-server` binary.
#
# Usage:
#   ./scripts/backup_and_cutover.sh --dry-run   # default: verify backup plan only
#   ./scripts/backup_and_cutover.sh --backup    # write timestamped backup to backups/
#   ./scripts/backup_and_cutover.sh --apply     # backup + install systemd unit + restart
#   ./scripts/backup_and_cutover.sh --rollback  # switch service back to Python (AAVIN_BACKEND=python)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
DB_SRC="$PROJECT_ROOT/web_dashboard/aavin_production.db"
DIST_SRC="$PROJECT_ROOT/web_dashboard/frontend/dist"
RUST_BIN="$PROJECT_ROOT/rust_backend/target/release/aavin-server"
SERVICE_REPO="$PROJECT_ROOT/aavin-vision.service"
SERVICE_SYS="/etc/systemd/system/aavin-vision.service"

MODE="dry-run"
if [[ $# -gt 0 ]]; then
    case "$1" in
        --dry-run) MODE="dry-run" ;;
        --backup) MODE="backup" ;;
        --apply) MODE="apply" ;;
        --rollback) MODE="rollback" ;;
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
assert ok == "ok", f"Backup quick_check failed: {ok}"
PY
    echo "[*] Backing up frontend/dist -> $BACKUP_DIR/frontend_dist"
    cp -a "$DIST_SRC" "$BACKUP_DIR/frontend_dist"
    if [[ -f "$SERVICE_SYS" ]]; then
        cp -a "$SERVICE_SYS" "$BACKUP_DIR/aavin-vision.service.prev"
    fi
    echo "[+] Backup complete: $BACKUP_DIR"
}

case "$MODE" in
    dry-run)
        echo "=== DRY RUN: Rust Cutover Preflight ==="
        [[ -x "$RUST_BIN" ]] && echo "[OK] Rust binary: $RUST_BIN ($(du -h "$RUST_BIN" | cut -f1))" || { echo "[MISSING] $RUST_BIN"; exit 1; }
        [[ -f "$DB_SRC" ]] && echo "[OK] Live DB: $DB_SRC ($(du -h "$DB_SRC" | cut -f1))" || { echo "[MISSING] $DB_SRC"; exit 1; }
        [[ -f "$DIST_SRC/index.html" && -f "$DIST_SRC/monitor.html" ]] && echo "[OK] Frontend dist: $DIST_SRC" || { echo "[MISSING] $DIST_SRC"; exit 1; }
        [[ -f "$PROJECT_ROOT/model/rfdetr-nano-544.onnx" ]] && echo "[OK] ONNX model present" || { echo "[MISSING] model/rfdetr-nano-544.onnx"; exit 1; }
        [[ -f "$SERVICE_REPO" ]] && echo "[OK] Repo unit file: $SERVICE_REPO" || { echo "[MISSING] $SERVICE_REPO"; exit 1; }
        echo ""
        echo "Steps that '--apply' will execute:"
        echo "  1. Online SQLite backup + frontend/dist snapshot -> $BACKUP_DIR"
        echo "  2. sudo install -m 0644 \"$SERVICE_REPO\" \"$SERVICE_SYS\""
        echo "  3. sudo systemctl daemon-reload && sudo systemctl restart aavin-vision.service"
        echo "  4. Verify /healthz on http://127.0.0.1:5000/healthz (reports decode_mode, TensorRtFp16, app_version=2.1.0-rs)"
        echo ""
        echo "Instant rollback command (keeps Python runtime available for 1 week):"
        echo "  ./scripts/backup_and_cutover.sh --rollback"
        ;;
    backup)
        do_backup
        ;;
    apply)
        [[ -x "$RUST_BIN" ]] || { echo "[ERROR] Build release binary first: $RUST_BIN" >&2; exit 1; }
        do_backup
        sudo install -m 0644 "$SERVICE_REPO" "$SERVICE_SYS"
        sudo systemctl daemon-reload
        sudo systemctl restart aavin-vision.service
        sleep 4
        curl -sf http://127.0.0.1:5000/healthz | head -c 600; echo ""
        ;;
    rollback)
        echo "[*] Rolling back aavin-vision.service to Python Gunicorn via systemd override..."
        sudo mkdir -p /etc/systemd/system/aavin-vision.service.d
        printf '[Service]\nEnvironment=AAVIN_BACKEND=python\n' | sudo tee /etc/systemd/system/aavin-vision.service.d/rollback-python.conf >/dev/null
        sudo systemctl daemon-reload
        sudo systemctl restart aavin-vision.service
        sleep 4
        curl -sf http://127.0.0.1:5000/healthz | head -c 600; echo ""
        ;;
esac
