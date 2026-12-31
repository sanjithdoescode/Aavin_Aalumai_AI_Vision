#!/usr/bin/env bash
# ===============================================================================
#   AAVIN VISION AI - SAFE BACKUP & RUST DEPLOYMENT HELPER (DRY-RUN BY DEFAULT)
# ===============================================================================
# Safely creates a verified SQLite WAL backup pair (aavin_production.db +
# pending_inspections.db + backup_manifest.json via sqlite3 online backup)
# and validates the separately built web_dashboard/frontend/dist bundle before
# installing or updating aavin-vision.service for the Rust `aavin-server` binary.
#
# Usage:
#   ./scripts/backup_and_cutover.sh --dry-run          # default: verify preflight plan
#   ./scripts/backup_and_cutover.sh --backup           # write verified offline backup to backups/
#   ./scripts/backup_and_cutover.sh --apply            # backup + install unit + verify Rust
#   ./scripts/backup_and_cutover.sh --restore-backup DIR --confirm-restore [--force] [--target-backend rust|python]
#   ./scripts/backup_and_cutover.sh --recover-swap     # finish interrupted restore swap on DATA_DIR
#   ./scripts/backup_and_cutover.sh --verify rust      # verify active Rust backend health/version

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
DATA_DIR="${AAVIN_DATA_DIR:-$PROJECT_ROOT/web_dashboard}"
DB_SRC="$DATA_DIR/aavin_production.db"
DIST_SRC="${AAVIN_DIST_SRC:-$PROJECT_ROOT/web_dashboard/frontend/dist}"
RUST_BIN="${AAVIN_RUST_BIN:-$PROJECT_ROOT/rust_backend/target/release/aavin-server}"
BACKUP_TOOL="$SCRIPT_DIR/db_backup_tool.py"
SERVICE_REPO="$PROJECT_ROOT/deploy/aavin-vision.service"
SERVICE_SYS="${AAVIN_SERVICE_SYS:-/etc/systemd/system/aavin-vision.service}"
OVERRIDE_DIR="${AAVIN_OVERRIDE_DIR:-/etc/systemd/system/aavin-vision.service.d}"
ROLLBACK_CONF="$OVERRIDE_DIR/rollback-python.conf"
HEALTH_SOCKET="${AAVIN_SOCKET_PATH:-/run/aavin-vision/gunicorn.sock}"
HEALTH_URL="${AAVIN_HEALTH_URL:-http://127.0.0.1:5000/healthz}"

MODE="dry-run"
VERIFY_TARGET="rust"
RESTORE_DIR=""
CONFIRM_RESTORE=0
FORCE_RESTORE=0
TARGET_BACKEND="any"
if [[ $# -gt 0 ]]; then
    case "$1" in
        --dry-run) MODE="dry-run" ;;
        --backup) MODE="backup" ;;
        --apply) MODE="apply" ;;
        --recover-swap) MODE="recover-swap" ;;
        --restore-backup)
            MODE="restore-backup"
            shift
            RESTORE_DIR="${1:-}"
            [[ -n "$RESTORE_DIR" ]] || { echo "Usage: $0 --restore-backup DIR --confirm-restore [--force] [--target-backend rust|python]" >&2; exit 1; }
            shift || true
            while [[ $# -gt 0 ]]; do
                case "$1" in
                    --confirm-restore) CONFIRM_RESTORE=1 ;;
                    --force) FORCE_RESTORE=1 ;;
                    --target-backend)
                        shift || true
                        TARGET_BACKEND="${1:-}"
                        [[ "$TARGET_BACKEND" == "rust" || "$TARGET_BACKEND" == "python" || "$TARGET_BACKEND" == "any" ]] || {
                            echo "Invalid --target-backend: $TARGET_BACKEND" >&2; exit 1;
                        }
                        ;;
                    *) echo "Unknown restore option: $1" >&2; exit 1 ;;
                esac
                shift || true
            done
            ;;
        --verify)
            MODE="verify"
            VERIFY_TARGET="${2:-rust}"
            if [[ "$VERIFY_TARGET" != "rust" ]]; then
                echo "Usage: $0 --verify rust" >&2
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
BACKUP_ROOT="${AAVIN_BACKUP_ROOT:-$PROJECT_ROOT/backups}"

validate_frontend_dist() {
    python3 - "$DIST_SRC" <<'PY'
import pathlib, re, sys
dist = pathlib.Path(sys.argv[1])
for name in ("index.html", "monitor.html"):
    html_path = dist / name
    if not html_path.is_file():
        sys.exit(f"Missing frontend entry HTML: {html_path}")
    html = html_path.read_text(encoding="utf-8")
    refs = re.findall(r'(?:src|href)="(/assets/[^"]+)"', html)
    if not refs:
        sys.exit(f"No built asset references found in {html_path}")
    for ref in refs:
        asset = dist / ref.lstrip("/")
        if not asset.is_file():
            sys.exit(f"Missing referenced frontend asset {asset} from {name}")
PY
}

do_backup() {
    local out bak_dir
    out="$(python3 "$BACKUP_TOOL" --data-dir "$DATA_DIR" --backup-root "$BACKUP_ROOT" backup)"
    printf '%s\n' "$out"
    bak_dir="${out#Backup written to: }"
    bak_dir="${bak_dir%% (*}"
    if [[ -z "$bak_dir" || ! -d "$bak_dir" ]]; then
        echo "[ERROR] Backup output did not report a valid archive directory: $out" >&2
        return 1
    fi
    python3 "$BACKUP_TOOL" --data-dir "$DATA_DIR" --backup-root "$BACKUP_ROOT" verify-backup "$bak_dir" --target-backend rust
}

restore_backup() {
    local bdir="$1"
    local -a args=("--data-dir" "$DATA_DIR" "--backup-root" "$BACKUP_ROOT" "restore-backup" "$bdir" "--target-backend" "$TARGET_BACKEND")
    if [[ "$CONFIRM_RESTORE" -eq 1 ]]; then
        args+=("--confirm-restore")
    fi
    if [[ "$FORCE_RESTORE" -eq 1 ]]; then
        args+=("--force")
    fi
    python3 "$BACKUP_TOOL" "${args[@]}"
}

recover_swap() {
    python3 "$BACKUP_TOOL" --data-dir "$DATA_DIR" --backup-root "$BACKUP_ROOT" recover-swap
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
    expected_pipe_status = "REPLAY" if source == "video" else "LIVE"
    if (not version or version.endswith("-rs") != (expected == "rust")
            or sample.get("status") != "ok" or sample.get("pipeline_status") != expected_pipe_status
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
        check_preflight_item "$(validate_frontend_dist >/dev/null 2>&1 && echo 1 || echo 0)" "Frontend dist: $DIST_SRC"
        MODEL_CHECK="${AAVIN_MODEL_PATH:-$PROJECT_ROOT/model/rfdetr-nano-544.onnx}"
        check_preflight_item "$([[ -f "$MODEL_CHECK" ]] && echo 1 || echo 0)" "ONNX model present: $MODEL_CHECK"
        check_preflight_item "$([[ -f "$SERVICE_REPO" ]] && echo 1 || echo 0)" "Repo unit file: $SERVICE_REPO"
        echo ""
        echo "Dry-run made NO changes and created NO backup. Steps that '--apply' will execute:"
        echo "  1. Validate frontend dist bundle ($DIST_SRC) and create verified SQLite backup pair (aavin_production.db + pending_inspections.db + backup_manifest.json) under $BACKUP_ROOT/pre_rust_cutover_${TS} (via --backup)"
        echo "  2. sudo rm -f \"$ROLLBACK_CONF\""
        echo "  3. sudo install -m 0644 \"$SERVICE_REPO\" \"$SERVICE_SYS\""
        echo "  4. sudo systemctl daemon-reload && sudo systemctl restart aavin-vision.service"
        echo "  5. Verify /healthz via socket '$HEALTH_SOCKET' (or '$HEALTH_URL') for Rust backend + frame progress"
        ;;
    backup)
        do_backup
        ;;
    apply)
        [[ -x "$RUST_BIN" ]] || { echo "[ERROR] Build release binary first: $RUST_BIN" >&2; exit 1; }
        [[ ! -e "$DATA_DIR/.restore_swap_plan.json" ]] || { echo "[ERROR] Incomplete swap plan present; run --recover-swap first" >&2; exit 1; }
        validate_frontend_dist
        do_backup
        sudo rm -f "$ROLLBACK_CONF"
        sudo install -m 0644 "$SERVICE_REPO" "$SERVICE_SYS"
        sudo systemctl daemon-reload
        sudo systemctl restart aavin-vision.service
        verify_backend_health "rust" || {
            echo "[ERROR] Rust verification failed; check journalctl -u aavin-vision.service or restore from backup via --restore-backup." >&2
            exit 1
        }
        ;;
    restore-backup)
        restore_backup "$RESTORE_DIR"
        ;;
    recover-swap)
        recover_swap
        ;;
    verify)
        verify_backend_health "$VERIFY_TARGET"
        ;;
esac
