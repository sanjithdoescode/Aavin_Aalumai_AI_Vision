#!/usr/bin/env bash
# ===============================================================================
#   AAVIN VISION AI - RUST SHADOW RUN / OVERNIGHT SOAK HARNESS (PORT 5001)
# ===============================================================================
# Runs `aavin-server` against an isolated AAVIN_DATA_DIR so live :5000 Python
# production and web_dashboard/aavin_production.db remain completely untouched.
#
# Examples:
#   ./scripts/shadow_run_rust.sh --seconds 30 --source file:part001_170914_00000.mkv
#   ./scripts/shadow_run_rust.sh --hours 8    --source file:part001_170914_00000.mkv
#   ./scripts/shadow_run_rust.sh --hours 24   --source cctv --port 5001

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BIN="$PROJECT_ROOT/rust_backend/target/release/aavin-server"

PORT="${AAVIN_SHADOW_PORT:-5001}"
HOST="127.0.0.1"
SOURCE="file:part001_170914_00000.mkv"
DURATION_SECS=28800 # 8 hours default
SAMPLE_SECS=60
DATA_DIR=""
KEEP_DATA=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --port) PORT="$2"; shift 2 ;;
        --host) HOST="$2"; shift 2 ;;
        --source) SOURCE="$2"; shift 2 ;;
        --hours) DURATION_SECS="$(awk "BEGIN { printf \"%d\", $2 * 3600 }")"; shift 2 ;;
        --seconds) DURATION_SECS="$2"; shift 2 ;;
        --sample-interval) SAMPLE_SECS="$2"; shift 2 ;;
        --data-dir) DATA_DIR="$2"; KEEP_DATA=1; shift 2 ;;
        --keep-data) KEEP_DATA=1; shift ;;
        --help|-h)
            sed -n '2,12p' "$0"
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            exit 1
            ;;
    esac
done

if [[ ! -x "$BIN" ]]; then
    echo "[ERROR] Missing release binary: $BIN" >&2
    echo "Build it with: (cd \"$PROJECT_ROOT/rust_backend\" && cargo build --release --bin aavin-server)" >&2
    exit 1
fi

if [[ -z "$DATA_DIR" ]]; then
    DATA_DIR="$(mktemp -d /tmp/aavin_shadow_XXXXXX)"
fi
mkdir -p "$DATA_DIR/uploads" "$DATA_DIR/snapshots" "$DATA_DIR/logs"

# Copy local video fixture into isolated uploads/ (symlinks escaping uploads/ are rejected by server security checks)
if [[ "$SOURCE" == file:* ]]; then
    FNAME="${SOURCE#file:}"
    if [[ ! -f "$DATA_DIR/uploads/$FNAME" ]]; then
        SRC_FILE="$PROJECT_ROOT/web_dashboard/uploads/$FNAME"
        if [[ ! -f "$SRC_FILE" ]]; then
            echo "[ERROR] Video file not found: $SRC_FILE" >&2
            exit 1
        fi
        echo "[*] Copying $FNAME into isolated shadow uploads dir..."
        cp "$SRC_FILE" "$DATA_DIR/uploads/$FNAME"
    fi
fi

SITE_PKGS="$PROJECT_ROOT/.venv_linux/lib/python3.11/site-packages"
LD_LIBS="$SITE_PKGS/nvidia/cu13/lib:$SITE_PKGS/nvidia/cudnn/lib:$SITE_PKGS/tensorrt_libs:$SITE_PKGS/onnxruntime/capi:$SITE_PKGS/nvidia/cusparselt/lib:$SITE_PKGS/nvidia/nccl/lib:/usr/lib/x86_64-linux-gnu"
METRICS_CSV="$DATA_DIR/shadow_metrics.csv"
SRV_LOG="$DATA_DIR/shadow_server.log"

echo "ts,elapsed_s,status,decode_mode,capture_fps,inference_fps,pass1_p50_ms,pass1_p95_ms,pass2_p50_ms,track_p50_ms,db_write_ms,gpu_vram_mb,vm_rss_kb,vm_hwm_kb,threads,capture_errors,audit_errors,rtsp_reconnects" > "$METRICS_CSV"

echo "[*] Starting Rust shadow server on http://$HOST:$PORT (source=$SOURCE, duration=${DURATION_SECS}s)"
echo "[*] Isolated AAVIN_DATA_DIR: $DATA_DIR"
echo "[*] Metrics CSV: $METRICS_CSV"

LD_LIBRARY_PATH="$LD_LIBS:${LD_LIBRARY_PATH:-}" \
AAVIN_DATA_DIR="$DATA_DIR" \
AAVIN_PROJECT_ROOT="$PROJECT_ROOT" \
"$BIN" --host "$HOST" --port "$PORT" --source "$SOURCE" >"$SRV_LOG" 2>&1 &
SRV_PID=$!

cleanup() {
    if kill -0 "$SRV_PID" 2>/dev/null; then
        kill -TERM "$SRV_PID" 2>/dev/null || true
        for _ in $(seq 1 40); do
            kill -0 "$SRV_PID" 2>/dev/null || break
            sleep 0.1
        done
        kill -KILL "$SRV_PID" 2>/dev/null || true
    fi
    if [[ "$KEEP_DATA" -eq 0 ]]; then
        rm -rf "$DATA_DIR"
    fi
}
trap cleanup EXIT

for _ in $(seq 1 60); do
    if curl -sf "http://$HOST:$PORT/healthz" >/dev/null 2>&1; then
        break
    fi
    sleep 0.25
done

if ! curl -sf "http://$HOST:$PORT/healthz" >/dev/null 2>&1; then
    echo "[ERROR] Shadow server failed to become healthy. Log:" >&2
    cat "$SRV_LOG" >&2
    exit 1
fi

START_TS=$(date +%s)
END_TS=$((START_TS + DURATION_SECS))
FIRST_RSS=""
LAST_RSS=""

sample_once() {
    local now elapsed health rss hwm threads
    now=$(date +%Y-%m-%dT%H:%M:%S)
    elapsed=$(( $(date +%s) - START_TS ))
    health=$(curl -sS --max-time 5 "http://$HOST:$PORT/healthz" || echo '{}')
    rss=$(awk '/^VmRSS:/ {print $2}' "/proc/$SRV_PID/status" 2>/dev/null || echo 0)
    hwm=$(awk '/^VmHWM:/ {print $2}' "/proc/$SRV_PID/status" 2>/dev/null || echo 0)
    threads=$(awk '/^Threads:/ {print $2}' "/proc/$SRV_PID/status" 2>/dev/null || echo 0)
    [[ -z "$FIRST_RSS" && "$rss" -gt 0 ]] && FIRST_RSS="$rss"
    [[ "$rss" -gt 0 ]] && LAST_RSS="$rss"
    python3 - "$now" "$elapsed" "$rss" "$hwm" "$threads" "$health" <<'PY' >> "$METRICS_CSV"
import json, sys
now, elapsed, rss, hwm, threads, raw = sys.argv[1:7]
d = json.loads(raw) if raw.strip() else {}
st = d.get("stage_timings_ms") or {}
def g(k, f):
    return (st.get(k) or {}).get(f, 0.0)
row = [
    now, elapsed, d.get("status", "err"), d.get("decode_mode", "UNK"),
    d.get("capture_fps", 0.0), d.get("inference_fps", 0.0),
    g("pass1", "p50"), g("pass1", "p95"), g("pass2", "p50"), g("track", "p50"),
    d.get("db_write_ms", 0.0), d.get("gpu_vram_mb", 0),
    rss, hwm, threads,
    d.get("capture_errors", 0), d.get("audit_errors", 0), d.get("rtsp_reconnect_count", 0),
]
print(",".join(str(x) for x in row))
PY
    tail -n 1 "$METRICS_CSV"
}

sleep 2
sample_once
while [[ $(date +%s) -lt "$END_TS" ]]; do
    remaining=$(( END_TS - $(date +%s) ))
    wait_s="$SAMPLE_SECS"
    [[ "$remaining" -lt "$wait_s" ]] && wait_s="$remaining"
    [[ "$wait_s" -gt 0 ]] && sleep "$wait_s"
    if ! kill -0 "$SRV_PID" 2>/dev/null; then
        echo "[ERROR] Shadow server exited unexpectedly!" >&2
        tail -n 40 "$SRV_LOG" >&2
        exit 1
    fi
    sample_once
done

if [[ -n "$FIRST_RSS" && -n "$LAST_RSS" && "$FIRST_RSS" -gt 0 ]]; then
    DRIFT=$(awk "BEGIN { printf \"%.2f\", (($LAST_RSS - $FIRST_RSS) / $FIRST_RSS) * 100.0 }")
    echo "[*] Shadow run complete: first_rss=${FIRST_RSS}kB last_rss=${LAST_RSS}kB drift=${DRIFT}%"
fi
echo "[*] Saved metrics CSV: $METRICS_CSV (kept=$KEEP_DATA)"
