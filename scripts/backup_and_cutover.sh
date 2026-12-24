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
RESTORE_DIR=""
FORCE_RESTORE=0
if [[ $# -gt 0 ]]; then
    case "$1" in
        --dry-run) MODE="dry-run" ;;
        --backup) MODE="backup" ;;
        --apply) MODE="apply" ;;
        --rollback) MODE="rollback" ;;
        --restore-backup)
            MODE="restore-backup"
            RESTORE_DIR="${2:-}"
            [[ -n "$RESTORE_DIR" ]] || { echo "Usage: $0 --restore-backup DIR [--force]" >&2; exit 1; }
            if [[ "${3:-}" == "--force" ]]; then
                FORCE_RESTORE=1
            fi
            ;;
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
BACKUP_ROOT="${AAVIN_BACKUP_ROOT:-$PROJECT_ROOT/backups}"
BACKUP_DIR="$BACKUP_ROOT/pre_rust_cutover_$TS"

do_backup() {
    if [[ "${AAVIN_ALLOW_LIVE_BACKUP:-0}" != "1" ]]; then
        if LIVE_HZ="$(fetch_health_json 2>/dev/null)"; then
            python3 - "$LIVE_HZ" <<'CHK'
import json, sys
hz = json.loads(sys.argv[1])
if int(hz.get("pending_inspections") or 0) > 0:
    sys.exit("Refusing backup while running backend has pending_inspections > 0; drain journal first")
CHK
        fi
    fi
    mkdir -p "$BACKUP_DIR"
    echo "[*] Backing up SQLite WAL database + journal consistently -> $BACKUP_DIR"
    if ! python3 - "$DB_SRC" "$BACKUP_DIR/aavin_production.db" "$DIST_SRC" "$RUST_BIN" "$SERVICE_REPO" <<'PY'
import hashlib, json, os, sqlite3, sys
from datetime import datetime, timezone
from pathlib import Path

src_path, dst_path, dist_dir, rust_bin, svc_repo = sys.argv[1:]
src_db = Path(src_path)
journal_src = src_db.with_name("pending_inspections.db")
dst_db = Path(dst_path)
dst_journal = dst_db.with_name("pending_inspections.db")

def _db_watermark(db_file: Path, table: str):
    if not db_file.is_file():
        return (0, 0)
    c = sqlite3.connect(f"file:{db_file}?mode=ro", uri=True)
    cnt, mx = c.execute(f"SELECT COUNT(*), COALESCE(MAX(id), 0) FROM {table}").fetchone()
    c.close()
    return (int(cnt), int(mx))

pre_pending_cnt, pre_pending_max = _db_watermark(journal_src, "pending")
if os.environ.get("AAVIN_ALLOW_NONEMPTY_JOURNAL_BACKUP", "0") != "1" and pre_pending_cnt > 0:
    sys.exit(f"Refusing backup with {pre_pending_cnt} un-drained pending_inspections; drain before cutover")
pre_crates = _db_watermark(src_db, "crates")

src = sqlite3.connect(f"file:{src_db}?mode=ro", uri=True)
dst = sqlite3.connect(str(dst_db))
with dst:
    src.backup(dst)
cnt = dst.execute("SELECT COUNT(*) FROM crates").fetchone()[0]
max_crate_id = dst.execute("SELECT COALESCE(MAX(id), 0) FROM crates").fetchone()[0]
ok = dst.execute("PRAGMA integrity_check").fetchone()[0]
dst.close()
src.close()
print(f"    Backup verified: crates={cnt}, integrity_check={ok}")
if ok != "ok":
    sys.exit("Production database backup verification failed")

journal_cnt = 0
if journal_src.is_file():
    jsrc = sqlite3.connect(f"file:{journal_src}?mode=ro", uri=True)
    jdst = sqlite3.connect(str(dst_journal))
    with jdst:
        jsrc.backup(jdst)
    if jdst.execute("PRAGMA integrity_check").fetchone()[0] != "ok":
        sys.exit("Inspection journal backup verification failed")
    journal_cnt = int(jdst.execute("SELECT COUNT(*) FROM pending").fetchone()[0])
    jdst.close()
    jsrc.close()
    print("    Pending inspections backed up:", journal_cnt)

# Detect any commit / acknowledgement race occurring between the two backups
post_crates = _db_watermark(src_db, "crates")
post_pending = _db_watermark(journal_src, "pending")
if post_crates != pre_crates or post_pending != (pre_pending_cnt, pre_pending_max):
    sys.exit("Detected database/journal mutation during snapshot window; aborting inconsistent backup")

def _sha256(p: Path):
    if not p.is_file():
        return None
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()

manifest = {
    "created_at": datetime.now(timezone.utc).isoformat(),
    "data_dir": str(src_db.parent),
    "crates_count": int(cnt),
    "max_crate_row_id": int(max_crate_id),
    "pending_inspections": journal_cnt,
    "db_sha256": _sha256(dst_db),
    "journal_sha256": _sha256(dst_journal),
    "rust_bin_sha256": _sha256(Path(rust_bin)),
    "frontend_index_sha256": _sha256(Path(dist_dir) / "index.html"),
    "service_unit_sha256": _sha256(Path(svc_repo)),
}
(dst_db.parent / "backup_manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
PY
    then
        rm -rf "$BACKUP_DIR"
        return 1
    fi
    if [[ -d "$DIST_SRC" ]]; then
        echo "[*] Backing up frontend/dist -> $BACKUP_DIR/frontend_dist"
        cp -a "$DIST_SRC" "$BACKUP_DIR/frontend_dist"
    fi
    if [[ -f "$SERVICE_SYS" ]]; then
        cp -a "$SERVICE_SYS" "$BACKUP_DIR/aavin-vision.service.prev"
    fi
    echo "[+] Backup complete: $BACKUP_DIR"
}

restore_backup() {
    local bdir="$1"
    python3 - "$bdir" "$DB_SRC" "$FORCE_RESTORE" <<'PY'
import json, shutil, sqlite3, sys
from datetime import datetime
from pathlib import Path

bdir = Path(sys.argv[1])
live_db = Path(sys.argv[2])
force = sys.argv[3] == "1"
manifest_path = bdir / "backup_manifest.json"
if not manifest_path.is_file():
    sys.exit(f"Missing backup_manifest.json in {bdir}")
manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
bak_db = bdir / "aavin_production.db"
if not bak_db.is_file():
    sys.exit(f"Missing backup DB in {bdir}")

if live_db.is_file():
    c = sqlite3.connect(f"file:{live_db}?mode=ro", uri=True)
    live_cnt, live_max = c.execute("SELECT COUNT(*), COALESCE(MAX(id), 0) FROM crates").fetchone()
    c.close()
    if (int(live_cnt) > int(manifest["crates_count"]) or int(live_max) > int(manifest["max_crate_row_id"])) and not force:
        sys.exit(
            f"Refusing to overwrite live DB containing newer rows (live={live_cnt}/max_id={live_max} > backup={manifest['crates_count']}/max_id={manifest['max_crate_row_id']}); pass --force to archive newer DB first"
        )
    if force:
        arch = live_db.with_name(f"aavin_production.db.pre_restore_{datetime.now().strftime('%Y%m%d_%H%M%S')}")
        shutil.copy2(live_db, arch)

shutil.copy2(bak_db, live_db)
bak_j = bdir / "pending_inspections.db"
if bak_j.is_file():
    shutil.copy2(bak_j, live_db.with_name("pending_inspections.db"))
print("[OK] Verified backup restored cleanly")
PY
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
        verify_backend_health "rust" || {
            echo "[ERROR] Rust verification failed; rolling back to previous Python service selection" >&2
            sudo mkdir -p "$OVERRIDE_DIR"
            printf '[Service]\nEnvironment=AAVIN_BACKEND=python\n' | sudo tee "$ROLLBACK_CONF" >/dev/null
            sudo systemctl daemon-reload
            sudo systemctl restart aavin-vision.service
            exit 1
        }
        ;;
    rollback)
        echo "[*] Rolling back aavin-vision.service to Python Gunicorn via systemd override (databases preserved)..."
        sudo mkdir -p "$OVERRIDE_DIR"
        printf '[Service]\nEnvironment=AAVIN_BACKEND=python\n' | sudo tee "$ROLLBACK_CONF" >/dev/null
        sudo systemctl daemon-reload
        sudo systemctl restart aavin-vision.service
        verify_backend_health "python"
        ;;
    restore-backup)
        restore_backup "$RESTORE_DIR"
        ;;
    verify)
        verify_backend_health "$VERIFY_TARGET"
        ;;
esac
