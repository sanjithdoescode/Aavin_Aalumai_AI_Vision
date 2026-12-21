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
DB_SRC="$PROJECT_ROOT/web_dashboard/aavin_production.db"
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
assert ok == "ok", f"Backup quick_check failed: {ok}"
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
    local sleep_s="${AAVIN_VERIFY_INTERVAL_SEC:-1}"
    local first_json=""
    local second_json=""

    for ((i=1; i<=attempts; i++)); do
        if first_json="$(fetch_health_json 2>/dev/null)"; then
            if python3 - "$expected" "$first_json" <<'PY'
import json, sys
expected, raw = sys.argv[1], sys.argv[2]
d = json.loads(raw)
assert d.get("status") == "ok", f"status={d.get('status')}"
ver = str(d.get("app_version", ""))
prov = str(d.get("inference_provider", ""))
pstat = str(d.get("pipeline_status", ""))
if expected == "rust":
    assert ver.endswith("-rs"), f"expected rust app_version, got {ver!r}"
    assert prov in ("TensorRtFp16", "Cuda", "Cpu", "disabled"), f"unexpected provider={prov!r}"
    if prov != "disabled":
        assert d.get("inference_ready", True) is True, "inference_ready is false"
else:
    assert not ver.endswith("-rs"), f"expected python app_version, got {ver!r}"
assert pstat in ("LIVE", "SIM", "STANDBY"), f"pipeline_status={pstat!r}"
PY
            then
                sleep "$sleep_s"
                second_json="$(fetch_health_json 2>/dev/null || true)"
                python3 - "$expected" "$first_json" "$second_json" <<'PY'
import json, sys
expected, raw1, raw2 = sys.argv[1], sys.argv[2], sys.argv[3]
d1 = json.loads(raw1)
d2 = json.loads(raw2) if raw2 else d1
pstat = str(d2.get("pipeline_status", ""))
assert d2.get("status") == "ok", f"health dropped to {d2.get('status')}"
if pstat in ("LIVE", "SIM"):
    f1 = d1.get("source_frame_id")
    f2 = d2.get("source_frame_id")
    fps = float(d2.get("processed_fps") or 0.0)
    assert (f1 is not None and f2 is not None and int(f2) > int(f1)) or fps > 0.0, (
        f"no frame progress observed for {expected}: f1={f1}, f2={f2}, fps={fps}"
    )
print(
    f"[OK] Verified {expected} backend: app_version={d2.get('app_version')}, "
    f"provider={d2.get('inference_provider')}, status={pstat}, "
    f"source_frame_id={d2.get('source_frame_id')}, processed_fps={d2.get('processed_fps')}"
)
PY
                return 0
            fi
        fi
        sleep "$sleep_s"
    done

    echo "[ERROR] Backend verification failed for expected='$expected' after $attempts attempts." >&2
    if [[ -n "$first_json" ]]; then
        echo "Last /healthz response: $first_json" >&2
    fi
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
